//! 자격 시스템 줄의 글 경로와, 키가 하루 상한에 닿아 **같은 턴에서** 다른 키 줄로 바뀐 때의 한 줄(`cred.failover`).
//!
//! 단계·선호가 바뀐 줄은 [`super::cred_route`] 가 같은 글 경로([`line_post`])로 올린다.
use super::cred_limit::Limit;

/// 넘긴 것 — 어느 줄(`from`)이 왜(`reason`) 막혀 어느 줄(`to`)을 쓰나. 줄 id 뿐이다(이름·주소 없음).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Over {
    pub from: String,
    pub to: String,
    pub reason: Limit,
}

/// 줄의 기계 종류(`meta.credFailover.kind`).
pub const LINE_KIND: &str = "cred.failover";

/// 줄에 싣는 자격 이름의 길이 상한(UTF-16 단위).
const LABEL_MAX: usize = 60;

/// 줄이 더 쓰는 권한 — 글 경로의 칸은 글 경로가 본다. 여기는 이름을 읽는 칸뿐이다.
pub const LINE_PRIVILEGES: &[(&str, &str)] =
    &[("exec_credential", "SELECT"), ("account", "SELECT")];

/// 두 줄(`$1`·`$2`)의 이름과 종류 — 스레드 자격 줄(`thread_credential::change_line`)이 이미 스레드에 적는 이름이다.
/// 주소·비밀 id·풀 계정 이름·기기 이름은 읽지 않는다.
pub const LABELS_SQL: &str = "select c.id::text, c.name, c.kind from exec_credential c \
      where c.id in ($1::uuid, $2::uuid)";

pub const HANDLE_SQL: &str = "select handle from account where id = $1::uuid";

static LINE_POST: std::sync::OnceLock<super::msg_post::PostState> = std::sync::OnceLock::new();

/// 넘김 줄을 켠다(프로세스에 한 번) — `main.rs` 가 글 경로와 권한을 본 뒤 부른다.
pub fn enable_line(post: super::msg_post::PostState) {
    let _ = LINE_POST.set(post);
}

/// 넘김 줄을 올릴 글 경로(P2 — 단계·선호 줄 [`super::cred_route`] 도 같은 길로 올린다).
pub fn line_post() -> Option<&'static super::msg_post::PostState> {
    LINE_POST.get()
}

/// 넘김 줄이 켜졌는가.
pub fn line_enabled() -> bool {
    LINE_POST.get().is_some()
}

/// 넘김 줄 멱등 열쇠의 머리 — 서버만 쓴다. 글 쓰기 HTTP 길은 이 머리로 시작하는 열쇠를 거절한다(`msg_post`).
pub const LINE_KEY_PREFIX: &str = "cred-failover:";

/// 멱등 열쇠 — 같은 턴(임대)의 같은 넘김(`from` → `to`)은 한 줄이다. 턴 답을 여러 번 물어도 줄은 하나다.
pub fn line_key(lease_id: &str, over: &Over) -> String {
    format!("{LINE_KEY_PREFIX}{lease_id}:{}:{}", over.from, over.to)
}

/// 사람이 붙인 이름을 줄에 실을 꼴로 — 줄바꿈을 걷고 `@` 를 무력화하고 자른다. 잘렸으면 끝이 `…` 다(상한 안에서).
pub fn plain_label(s: &str) -> String {
    let one: String = s
        .chars()
        .map(|c| match c {
            '@' => '＠',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let one = one.trim();
    if one.encode_utf16().count() <= LABEL_MAX {
        return one.to_owned();
    }
    let mut cut = super::api_results::js_slice(one, LABEL_MAX - 1);
    cut.push('…');
    cut
}

/// 줄에 보이는 자격 한 줄 — 이름과 종류(`pool`·`key`·`none`)뿐이다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    pub kind: String,
}

/// 넘김 줄의 본문과 meta(순수). 본문은 옛 앱·알림이 읽는 한국어 문장이고, 새 앱은 `meta.i18n` 으로 제 언어로 적는다.
/// 싣는 것: 까닭 · 두 줄의 이름과 종류 · 에이전트 계정 id. 자격 줄 id·비밀·주소·기기는 싣지 않는다.
pub fn failover_line(
    agent: &str,
    handle: &str,
    reason: Limit,
    from: &Label,
    to: &Label,
) -> (String, serde_json::Map<String, serde_json::Value>) {
    use serde_json::json;
    let (from_name, to_name) = (plain_label(&from.name), plain_label(&to.name));
    let (key, why) = match reason {
        Limit::Quota => ("system.credFailover.quota", "사용 한도 도달"),
        Limit::KeyCap => ("system.credFailover.keyCap", "키 예산 상한 도달"),
        Limit::Unreachable => ("system.credFailover.unreachable", "모델 서버에 닿지 못함"),
    };
    let mut meta = serde_json::Map::new();
    meta.insert("accountId".into(), json!(agent));
    meta.insert(
        "credFailover".into(),
        json!({
            "kind": LINE_KIND,
            "reason": reason.tag(),
            "agentId": agent,
            "from": { "name": from_name, "kind": from.kind },
            "to": { "name": to_name, "kind": to.kind },
        }),
    );
    meta.insert(
        "i18n".into(),
        json!({ "key": key, "args": { "agentId": agent, "from": from_name, "to": to_name } }),
    );
    let body = format!(
        "↪ {}: 「{from_name}」 {why} → 이 턴은 「{to_name}」(으)로 실행",
        plain_label(handle)
    );
    (body, meta)
}

/// 넘긴 턴의 스레드에 시스템 줄 하나를 남긴다(그 턴이 그 줄을 실제로 받은 뒤에 부른다).
/// 같은 (임대, `from` → `to`)는 한 줄이다([`line_key`]). **실패해도 턴의 답을 바꾸지 않는다** — 흔적만 남긴다.
pub async fn announce(agent_id: &str, lease_id: &str, channel: &str, root: &str, over: &Over) {
    let Some(post) = LINE_POST.get() else {
        eprintln!("front: credential failover line off — turn failed over without a thread line");
        return;
    };
    match announce_on(post, agent_id, lease_id, channel, root, over).await {
        Ok(true) => {}
        Ok(false) => eprintln!("front: credential failover line not posted"),
        Err(e) => eprintln!(
            "front: credential failover line failed ({})",
            crate::db_trace::kind(&e)
        ),
    }
}

/// [`announce`] 의 몸 — 줄이 섰으면(지금 올렸거나 이미 있으면) `true`.
pub async fn announce_on(
    post: &super::msg_post::PostState,
    agent_id: &str,
    lease_id: &str,
    channel: &str,
    root: &str,
    over: &Over,
) -> sqlx::Result<bool> {
    use super::msg_post::{Origin, Outcome, PostBody, channel_is_dm, post_in_tx};
    let rows: Vec<(String, String, String)> = sqlx::query_as(LABELS_SQL)
        .bind(&over.from)
        .bind(&over.to)
        .fetch_all(&post.write)
        .await?;
    let label = |id: &str| {
        rows.iter()
            .find(|(i, _, _)| i == id)
            .map(|(_, name, kind)| Label {
                name: name.clone(),
                kind: kind.clone(),
            })
    };
    // 그 사이 줄이 지워졌으면 이름을 지어내지 않는다 — 줄 없이 흔적만 남긴다.
    let (Some(from), Some(to)) = (label(&over.from), label(&over.to)) else {
        return Ok(false);
    };
    let handle: Option<String> = sqlx::query_scalar(HANDLE_SQL)
        .bind(agent_id)
        .fetch_optional(&post.write)
        .await?;
    let (body, meta) = failover_line(
        agent_id,
        handle.as_deref().unwrap_or(""),
        over.reason,
        &from,
        &to,
    );
    let audience = super::audience::audience_for(&post.write, channel)
        .await?
        .to_json();
    let is_dm = channel_is_dm(&post.write, channel).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(root.to_owned()),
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
    let key = line_key(lease_id, over);
    let out = post_in_tx(
        post,
        channel,
        agent_id,
        true,
        &input,
        Some(&key),
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    Ok(matches!(out, Outcome::Posted { .. } | Outcome::Replayed(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failover_line_carries_names_kinds_and_reason_only() {
        const AGENT: &str = "00000000-0000-4000-8000-0000000000a1";
        let from = Label {
            name: "work\nsub @all".into(),
            kind: "pool".into(),
        };
        let to = Label {
            name: "team key".into(),
            kind: "key".into(),
        };
        let (body, meta) = failover_line(AGENT, "helper", Limit::Quota, &from, &to);
        assert_eq!(
            body,
            "↪ helper: 「work sub ＠all」 사용 한도 도달 → 이 턴은 「team key」(으)로 실행"
        );
        assert_eq!(meta["accountId"], AGENT);
        let m = &meta["credFailover"];
        assert_eq!(m["kind"], LINE_KIND);
        assert_eq!(m["reason"], "quota");
        assert_eq!(m["agentId"], AGENT);
        assert_eq!(
            m["from"],
            serde_json::json!({ "name": "work sub ＠all", "kind": "pool" })
        );
        assert_eq!(
            m["to"],
            serde_json::json!({ "name": "team key", "kind": "key" })
        );
        assert_eq!(m.as_object().unwrap().len(), 5);
        assert_eq!(meta["i18n"]["key"], "system.credFailover.quota");
        assert_eq!(
            meta["i18n"]["args"],
            serde_json::json!({ "agentId": AGENT, "from": "work sub ＠all", "to": "team key" })
        );
        assert_eq!(meta.len(), 3);

        let (body, meta) = failover_line(AGENT, "helper", Limit::KeyCap, &to, &from);
        assert!(body.contains("「team key」 키 예산 상한 도달 → 이 턴은"));
        assert_eq!(meta["credFailover"]["reason"], "key_cap");
        assert_eq!(meta["i18n"]["key"], "system.credFailover.keyCap");

        // 긴 이름은 자른다.
        let long = Label {
            name: "가".repeat(200),
            kind: "key".into(),
        };
        let (_, meta) = failover_line(AGENT, "helper", Limit::Quota, &long, &to);
        let cut = meta["i18n"]["args"]["from"].as_str().unwrap();
        assert_eq!(cut.chars().count(), LABEL_MAX);
        // 잘린 이름은 끝이 `…` 다. 상한에 꼭 맞는 이름은 그대로다.
        assert!(cut.ends_with('…'));
        assert_eq!(plain_label(&"가".repeat(LABEL_MAX)), "가".repeat(LABEL_MAX));
    }

    #[test]
    fn line_key_is_one_per_lease_and_pair() {
        let over = |from: &str, to: &str| Over {
            from: from.into(),
            to: to.into(),
            reason: Limit::Quota,
        };
        assert_eq!(line_key("L", &over("a", "b")), "cred-failover:L:a:b");
        assert_eq!(
            line_key("L", &over("a", "b")),
            line_key("L", &over("a", "b"))
        );
        assert_ne!(
            line_key("L", &over("a", "b")),
            line_key("L", &over("a", "c"))
        );
        assert_ne!(
            line_key("L", &over("a", "b")),
            line_key("M", &over("a", "b"))
        );
        // 까닭은 열쇠에 없다 — 같은 턴의 같은 넘김은 까닭이 달리 읽혀도 한 줄이다.
        let cap = Over {
            reason: Limit::KeyCap,
            ..over("a", "b")
        };
        assert_eq!(line_key("L", &cap), line_key("L", &over("a", "b")));
        // 줄은 이름·종류만 읽는다.
        for banned in ["base_url", "secret", "pool_name", "operator"] {
            assert!(!LABELS_SQL.contains(banned), "{banned}");
        }
    }
}
