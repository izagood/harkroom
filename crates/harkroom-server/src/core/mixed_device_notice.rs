//! 샌드박스 안의 일과 밖의 일이 **섞이기 시작한 기기**를 그 주인에게 한 번 알린다.
//!
//! - 때: 기기의 박동이 `mixedTurns: true` 일 때([`super::operator_hub`]). `false`·모름·없음이면 아무것도 하지 않는다.
//! - 한 번뿐: 알린 기기를 `operator_mixed_notice`(migration 350)에 적는다. 표시가 사라졌다가 다시 섞여도 또 알리지 않는다. 다시 등록한 기기도
//!   같은 기기로 본다(`operator.first_operator_id`).
//! - 받는 곳: 기기 주인과, 그 기기에서 도는 **주인의** 에이전트 하나의 DM. 에이전트 이름의 시스템 줄이고 부름은 싣지 않는다.
//!   그런 에이전트가 없으면 미룬다 — 다음 박동이 다시 본다.
//! - 본문: 기기 이름뿐이다. 누구의 일이 도는지는 서버도 모르고 적지도 않는다.
//! - 순서: 글을 먼저 쓰고 알렸다고 적는다. 사이에 실패하면 다음 박동이 같은 멱등 열쇠로 다시 쓰므로 빠지지도 겹치지도 않는다.
//! - 권한이 없으면 `main.rs` 가 켜지 않는다. 기기 목록의 표시는 이 알림과 상관없이 나온다.
use super::msg_post::{Origin, Outcome, PostBody, PostState, channel_is_dm, post_in_tx};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// 알림이 더 읽고 쓰는 것 — DM·글 쓰기 칸은 각자의 검사가 본다.
pub const NOTICE_PRIVILEGES: &[(&str, &str)] = &[
    ("operator_mixed_notice", "SELECT"),
    ("operator_mixed_notice", "INSERT"),
    ("operator", "SELECT"),
    ("agent_assignment", "SELECT"),
];

pub const I18N_KEY: &str = "system.operator.sandboxMixed";

/// 본문에 싣는 기기 이름의 상한(UTF-16 단위).
const NAME_MAX: usize = 80;

const LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('mixed-device-notice:' || lower($1::text), 0))";

/// (이름 — 사람이 붙인 것 먼저, 주인, 같은 기기의 첫 등록, 이미 알렸는가). 폐기된 기기는 0줄이다.
const WHO_SQL: &str = "select coalesce(nullif(o.label, ''), o.name), o.owner_account_id::text, \
            coalesce(o.first_operator_id, o.id)::text, \
            exists (select 1 from operator_mixed_notice n where n.device_id = coalesce(o.first_operator_id, o.id)) \
       from operator o where o.id = $1::uuid and o.revoked_at is null";

/// 말할 에이전트 — 주인(`$2`)의 켜진 에이전트 가운데 이 기기(`$1`)에서 도는 것. 도는 기기를 줄에서 정하면 그 셈(`$3`)을, 아니면 배정을 본다.
const SPEAKER_SQL: &str = "select ac.id::text from account ac \
       join agent_config c on c.account_id = ac.id and c.owner_account_id = $2::uuid \
       left join agent_assignment a on a.agent_id = ac.id and a.operator_id = $1::uuid \
      where ac.kind = 'agent' and ac.deleted_at is null and ac.disabled_at is null \
        and case when $3::text[] is null then a.agent_id is not null else ac.id::text = any($3::text[]) end \
      order by a.assigned_at nulls last, ac.id limit 1";

const SAVE_SQL: &str = "insert into operator_mixed_notice (device_id) values ($1::uuid) on conflict (device_id) do nothing";

static POST: OnceLock<PostState> = OnceLock::new();
/// 이 프로세스가 더 볼 것 없다고 아는 기기 — 박동마다 DB 를 묻지 않게 한다.
static SETTLED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
/// 미룬 기기를 다시 보기까지.
const RECHECK: Duration = Duration::from_secs(60);
/// 기기마다 마지막으로 본 때. 더 볼 것이 없어지면 지운다.
static LOOKED: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Mutex::default);
/// 한 프로세스의 알림은 한 번에 하나 — 잠금을 쥔 연결과 글 쓰기 연결, 둘만 쓴다.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 켠다(프로세스에 한 번).
pub fn enable(post: PostState) {
    let _ = POST.set(post);
}

fn looked() -> std::sync::MutexGuard<'static, HashMap<String, Instant>> {
    LOOKED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn settled() -> std::sync::MutexGuard<'static, HashSet<String>> {
    SETTLED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 섞였다는 박동이 왔다 — 기다리지 않는다. 꺼져 있거나 이미 알린 기기면 아무것도 안 한다.
/// 다른 확인이 도는 중이거나 이 기기를 방금 봤으면 줄 서지 않고 버린다 — 다음 박동이 다시 본다.
pub fn heard(operator: &str) {
    let (Some(post), Ok(rt)) = (POST.get(), tokio::runtime::Handle::try_current()) else {
        return;
    };
    if settled().contains(operator) {
        return;
    }
    let now = Instant::now();
    if looked()
        .get(operator)
        .is_some_and(|at| now.duration_since(*at) < RECHECK)
    {
        return;
    }
    let Ok(one) = ONE_AT_A_TIME.try_lock() else {
        return;
    };
    let operator = operator.to_owned();
    looked().insert(operator.clone(), now);
    rt.spawn(async move {
        let _one = one;
        match look(post, &operator).await {
            Ok(true) => {
                settled().insert(operator.clone());
                looked().remove(&operator);
            }
            Ok(false) => {}
            Err(e) => eprintln!(
                "core: mixed device notice failed ({})",
                crate::db_trace::kind(&e)
            ),
        }
    });
}

/// 사람이 붙인 글자를 본문에 실을 꼴로 — 줄바꿈을 걷고 `@` 를 무력화하고 자른다.
fn plain(s: &str) -> String {
    let one: String = s
        .chars()
        .map(|c| match c {
            '@' => '＠',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    super::api_results::js_slice(one.trim(), NAME_MAX)
}

/// 본문과 meta(순수). 글은 앱의 `system.operator.sandboxMixed`(ko)와 같다.
pub fn notice_line(operator: &str, name: &str) -> (String, Map<String, Value>) {
    let name = plain(name);
    let body = format!(
        "기기 「{name}」에 샌드박스 없이 도는 일이 섞이기 시작했다. 샌드박스는 에이전트가 자기 작업 폴더 밖을 고치지 못하게 막는데, 샌드박스 없이 도는 일은 다른 일의 작업 폴더도 고칠 수 있다. 고장이 아니고, 따로 할 것도 없다. 이 기기에 대해서는 다시 알리지 않는다."
    );
    let mut meta = Map::new();
    meta.insert("operatorMixed".into(), json!({ "operatorId": operator }));
    meta.insert(
        "i18n".into(),
        json!({ "key": I18N_KEY, "args": { "operatorName": name } }),
    );
    (body, meta)
}

/// 아직이면 알리고 적는다. 더 볼 것이 없으면 `true`, 말할 에이전트가 없어 미뤘으면 `false`.
pub async fn check(post: &PostState, operator: &str) -> sqlx::Result<bool> {
    let _one = ONE_AT_A_TIME.lock().await;
    look(post, operator).await
}

/// [`ONE_AT_A_TIME`] 을 쥐고 부른다.
async fn look(post: &PostState, operator: &str) -> sqlx::Result<bool> {
    // 보기·적기를 줄 세우는 트랜잭션(서버가 여럿이어도) — 글은 `post_in_tx` 가 제 트랜잭션으로 쓴다.
    let mut held = post.write.begin().await?;
    sqlx::query(LOCK_SQL)
        .bind(operator)
        .execute(&mut *held)
        .await?;
    let who: Option<(String, String, String, bool)> = sqlx::query_as(WHO_SQL)
        .bind(operator)
        .fetch_optional(&mut *held)
        .await?;
    let Some((name, owner, device, false)) = who else {
        held.commit().await?;
        return Ok(true);
    };
    let runs = super::run_device::agents_now(operator).await?;
    let speaker: Option<String> = sqlx::query_scalar(SPEAKER_SQL)
        .bind(operator)
        .bind(&owner)
        .bind(runs)
        .fetch_optional(&mut *held)
        .await?;
    let Some(agent) = speaker else {
        held.commit().await?;
        return Ok(false);
    };
    let key = format!("mixed-device:{device}");
    let line = notice_line(operator, &name);
    tell(post, &agent, &owner, &key, line).await?;
    sqlx::query(SAVE_SQL)
        .bind(&device)
        .execute(&mut *held)
        .await?;
    held.commit().await?;
    Ok(true)
}

async fn tell(
    post: &PostState,
    agent: &str,
    owner: &str,
    key: &str,
    (body, meta): (String, Map<String, Value>),
) -> sqlx::Result<()> {
    let dm = super::decide_owner_notice::get_or_create_dm(&post.write, agent, owner).await?;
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
    let out = post_in_tx(
        post,
        &dm,
        agent,
        true,
        &input,
        Some(key),
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    // 못 쓴 것을 알린 것으로 적지 않는다 — 다음 박동이 다시 한다.
    match out {
        Outcome::Posted { .. } | Outcome::Replayed(_) => Ok(()),
        _ => Err(sqlx::Error::Protocol("notice not posted".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_carries_only_the_device_name() {
        let (body, meta) = notice_line("op-1", " my\nmac @all ");
        assert!(body.starts_with("기기 「my mac ＠all」에 샌드박스 없이"));
        assert_eq!(meta["i18n"]["key"], I18N_KEY);
        assert_eq!(
            meta["i18n"]["args"],
            json!({ "operatorName": "my mac ＠all" })
        );
        assert_eq!(meta["operatorMixed"], json!({ "operatorId": "op-1" }));
        assert_eq!(meta.len(), 2);
    }
}
