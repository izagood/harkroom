//! 최소 판 아래라 새 잡기가 거절된 기기([`super::thread_home::gate`])의 소유자에게 알린다.
//!
//! - 자리: 거절 응답 **밖**(기다리지 않는다). 실패해도 거절은 그대로이고 로그 한 줄뿐이다.
//! - 받는 곳: 그 기기 소유자와 거절된 에이전트의 DM(없으면 만든다 — [`super::decide_owner_notice::get_or_create_dm`]).
//!   에이전트 이름의 시스템 줄(`serverNotice`)이고 부름은 싣지 않는다 — DM 이라 상대에게 그대로 닿는다.
//! - 본문은 서버 값뿐이다: 기기 이름·그 기기가 알린 판·최소 판. 스레드·채널·글 내용은 싣지 않는다.
//! - 되풀이: 글 쓰기의 멱등 열쇠([`idem_key`] — 기기·최소 판)가 같은 DM 에 한 줄만 세운다. 열쇠는 보존 기간(7일)이
//!   지나면 지워지므로 그때까지 판을 올리지 않은 기기는 한 번 더 알린다. 최소 판을 올리면 새 열쇠다.
//! - 권한: 글 쓰기 칸(`PostState`) + DM 칸([`super::decide_owner_notice::OWNER_NOTICE_PRIVILEGES`]) + [`NOTICE_PRIVILEGES`].
//!   없으면 `main.rs` 가 켜지 않는다 — 거절은 알림 없이 돈다.
use super::msg_post::{Origin, Outcome, PostBody, PostState, channel_is_dm, post_in_tx};
use super::thread_home::Refused;
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

/// 알림이 더 읽는 것 — 기기 이름·소유자.
pub const NOTICE_PRIVILEGES: &[(&str, &str)] = &[("operator", "SELECT")];

/// 본문에 싣는 기기 이름·판 글자의 상한(UTF-16 단위).
const NAME_MAX: usize = 80;
const VERSION_MAX: usize = 40;

static POST: OnceLock<PostState> = OnceLock::new();

/// 켠다(프로세스에 한 번).
pub fn enable(post: PostState) {
    let _ = POST.set(post);
}

/// 기기 이름과 소유자 — 폐기된 기기는 알리지 않는다.
const WHO_SQL: &str = "select o.name, o.owner_account_id::text from operator o \
     where o.id = $1::uuid and o.revoked_at is null";

/// 멱등 열쇠 — 같은 기기·같은 최소 판은 같은 DM 에 한 줄.
pub fn idem_key(operator: &str, min: &str) -> String {
    format!("operator-outdated:{operator}:{min}")
}

/// 사람이 붙인 글자를 본문에 실을 꼴로 — 줄바꿈을 걷고 `@` 를 무력화하고 자른다.
fn plain(s: &str, max: usize) -> String {
    let one: String = s
        .chars()
        .map(|c| match c {
            '@' => '＠',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    super::api_results::js_slice(one.trim(), max)
}

/// 본문과 meta(순수). 판을 모르면(`unknown`) 판 글자 없이 쓴다.
pub fn notice_line(operator: &str, name: &str, r: &Refused) -> (String, Map<String, Value>) {
    let name = plain(name, NAME_MAX);
    let version = r.version.as_deref().map(|v| plain(v, VERSION_MAX));
    let (key, body) = match version.as_deref().filter(|v| !v.is_empty()) {
        Some(v) => (
            "system.operator.outdated",
            format!(
                "⬆️ 기기 「{name}」의 오퍼레이터({v})가 이 서버의 최소 판({})보다 낮아 새 턴을 맡지 못한다 — 그 기기에서 앱을 업데이트하면 다시 맡는다.",
                r.min
            ),
        ),
        None => (
            "system.operator.outdatedUnknown",
            format!(
                "⬆️ 기기 「{name}」의 오퍼레이터가 판을 알리지 않아 새 턴을 맡지 못한다(최소 판 {}) — 그 기기에서 앱을 업데이트하면 다시 맡는다.",
                r.min
            ),
        ),
    };
    let mut meta = Map::new();
    meta.insert(
        "operatorOutdated".into(),
        json!({ "operatorId": operator, "reason": r.reason, "version": version, "min": r.min }),
    );
    let mut args = json!({ "operatorName": name, "min": r.min });
    if key == "system.operator.outdated" {
        args["version"] = json!(version);
    }
    meta.insert("i18n".into(), json!({ "key": key, "args": args }));
    (body, meta)
}

/// 알림 한 번(기다린다) — [`notify`] 가 요청 밖에서 부른다. 폐기된 기기·없는 기기는 아무것도 안 쓴다.
pub async fn send(post: &PostState, agent: &str, operator: &str, r: &Refused) -> sqlx::Result<()> {
    let who: Option<(String, String)> = sqlx::query_as(WHO_SQL)
        .bind(operator)
        .fetch_optional(&post.write)
        .await?;
    let Some((name, owner)) = who else {
        return Ok(());
    };
    let dm = super::decide_owner_notice::get_or_create_dm(&post.write, agent, &owner).await?;
    let (body, meta) = notice_line(operator, &name, r);
    let audience = super::audience::audience_for(&post.write, &dm)
        .await?
        .to_json();
    let is_dm = channel_is_dm(&post.write, &dm).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: None,
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta,
        system: true,
        server_notice: true,
        no_mentions: true,
        ..Origin::default()
    };
    let key = idem_key(operator, &r.min);
    let out = post_in_tx(
        post,
        &dm,
        agent,
        true,
        &input,
        Some(&key),
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    if !matches!(out, Outcome::Posted { .. } | Outcome::Replayed(_)) {
        eprintln!("front: operator outdated notice not posted");
    }
    Ok(())
}

/// 거절 하나를 알린다 — 기다리지 않는다. 꺼져 있으면 아무것도 안 한다.
pub fn notify(agent: &str, operator: &str, refused: &Refused) {
    let Some(post) = POST.get() else {
        return;
    };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let (agent, operator, refused) = (agent.to_owned(), operator.to_owned(), refused.clone());
    rt.spawn(async move {
        if let Err(e) = send(post, &agent, &operator, &refused).await {
            eprintln!(
                "front: operator outdated notice failed ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(version: Option<&str>) -> Refused {
        Refused {
            reason: if version.is_some() {
                "below"
            } else {
                "unknown"
            },
            version: version.map(str::to_owned),
            min: "0.5.290".into(),
        }
    }

    #[test]
    fn line_carries_only_device_name_and_versions() {
        let (body, meta) = notice_line("op", "작업실 맥", &refused(Some("0.5.100")));
        assert_eq!(
            body,
            "⬆️ 기기 「작업실 맥」의 오퍼레이터(0.5.100)가 이 서버의 최소 판(0.5.290)보다 낮아 새 턴을 맡지 못한다 — 그 기기에서 앱을 업데이트하면 다시 맡는다."
        );
        assert_eq!(meta["i18n"]["key"], "system.operator.outdated");
        assert_eq!(meta["i18n"]["args"]["operatorName"], "작업실 맥");
        assert_eq!(meta["i18n"]["args"]["version"], "0.5.100");
        assert_eq!(meta["i18n"]["args"]["min"], "0.5.290");
        assert_eq!(meta["operatorOutdated"]["operatorId"], "op");
        assert_eq!(meta["operatorOutdated"]["reason"], "below");
    }

    #[test]
    fn unknown_version_uses_its_own_key() {
        for v in [None, Some("  ")] {
            let (body, meta) = notice_line("op", "mac", &refused(v));
            assert!(body.contains("판을 알리지 않아"));
            assert_eq!(meta["i18n"]["key"], "system.operator.outdatedUnknown");
            assert!(meta["i18n"]["args"].get("version").is_none());
        }
    }

    #[test]
    fn device_name_cannot_mention_or_break_the_line() {
        let long = format!("@all\n{}", "x".repeat(200));
        let (body, meta) = notice_line("op", &long, &refused(Some("@v\n1")));
        assert!(!body.contains('@') && !body.contains('\n'));
        let name = meta["i18n"]["args"]["operatorName"].as_str().unwrap();
        assert_eq!(name.encode_utf16().count(), NAME_MAX);
        assert!(name.starts_with("＠all x"));
        assert_eq!(meta["i18n"]["args"]["version"], "＠v 1");
    }

    #[test]
    fn key_is_per_device_and_min() {
        assert_eq!(idem_key("op", "0.5.290"), "operator-outdated:op:0.5.290");
        assert_ne!(idem_key("op", "0.5.290"), idem_key("op", "0.5.291"));
        assert_ne!(idem_key("op", "0.5.290"), idem_key("op2", "0.5.290"));
    }
}
