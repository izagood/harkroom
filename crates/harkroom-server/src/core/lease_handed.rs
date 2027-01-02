//! 기기를 넘겨받은 턴이 앞 기기의 「이번 한 번」 승인을 이어 쓰는 규칙(소유자 결정).
//!
//! - 넘겨받음은 서버가 임대를 낼 때 적은 `reissue_of` 로만 안다. 요청이 보낸 값은 보지 않는다.
//! - 걸음마다 오퍼레이터가 바뀌었고, 앞 임대가 끝났고, 에이전트·부른 글·채널·스레드·시킨 사람이 모두 같아야 한다. 한쪽이라도
//!   비면 같지 않은 것으로 친다. 같은 기기에 다시 준 임대와 새로 깨운 임대(`reissue_of` 가 빔)는 잇지 않는다.
//! - 두 기기를 합쳐 한 번이다: 승인 줄은 하나이고 `used_at` 이 빈 줄만 쓴다.
//! - 기다리는 카드는 파일 지문이 같을 때만 새 임대로 옮겨 묶는다([`adopt`]). 그 뒤의 승인은 새 임대의 것이다.
//! - 못 읽으면 잇지 않는다(카드를 새로 청하는 지금 동작).
use sqlx::PgPool;

/// 임대(`$1`)가 넘겨받은 앞 임대들. `$2` 는 거슬러 올라갈 걸음 수(부름당 다시 주기 한도)다.
pub const HANDED_FROM_SQL: &str = "with recursive c as ( \
       select l.id, l.reissue_of, l.operator_id, l.agent_id, l.cause_message_id, l.channel_id, l.thread_root_id, \
              l.principal_account_id, 0 as hop \
         from secret_turn_lease l where l.id = $1::uuid \
       union all \
       select p.id, p.reissue_of, p.operator_id, p.agent_id, p.cause_message_id, p.channel_id, p.thread_root_id, \
              p.principal_account_id, c.hop + 1 \
         from c join secret_turn_lease p on p.id = c.reissue_of \
        where c.hop < $2::int8 and p.ended_at is not null and p.operator_id <> c.operator_id \
          and p.agent_id = c.agent_id and p.cause_message_id = c.cause_message_id \
          and p.channel_id = c.channel_id and p.thread_root_id = c.thread_root_id \
          and p.principal_account_id = c.principal_account_id) \
     select id::text from c where hop > 0 order by hop";

/// 이 에이전트(`$1`)·부른 글(`$2`)로 묻는 오퍼레이터(`$3`)가 쥔 살아 있는 임대.
pub const LIVE_LEASE_SQL: &str = "select id::text from secret_turn_lease \
     where agent_id = $1::uuid and cause_message_id = $2::uuid and operator_id = $3::uuid \
       and ended_at is null and expires_at > now() \
     order by created_at desc limit 1";

/// 앞 임대(`$6`)에 묶인, 아직 안 쓴 1회 승인 중 파일 지문(`$7`)까지 같고 준 사람이 지금도 정할 수 있는 것들(긴 것부터).
fn live_once_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let giver = super::merge_checks::may_decide_sql(
            "command_grant.agent_id",
            "command_grant.granted_by",
            "command_grant.channel_id",
        );
        format!("{LIVE_ONCE_SQL} and {giver} order by expires_at desc")
    })
}

const LIVE_ONCE_SQL: &str = "select id::text, (extract(epoch from expires_at) * 1000)::bigint from command_grant \
     where agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid and command = $4 \
       and expires_at > $5::timestamptz and single_use and used_at is null \
       and lease_id = any($6::uuid[]) and file_digests = $7::jsonb";

/// 기다리는 요청(`$1`)이 앞 임대(`$2`)의 것이고 파일 지문(`$3`)이 같은가. 지문은 요청을 세울 때 한 번만 적힌다.
pub const SAME_FILES_SQL: &str = "select 1 from permission_request \
     where id = $1::uuid and kind = 'command' and origin_lease_id = any($2::uuid[]) and file_digests = $3::jsonb";

/// 기다리는 요청(`$1`)을 앞 임대(`$2`)에서 새 임대(`$3`)로 옮겨 묶는다. 승인이 먼저 커밋됐으면 0줄이다.
pub const ADOPT_SQL: &str = "update permission_request set origin_lease_id = $3::uuid \
     where id = $1::uuid and status = 'pending' and origin_lease_id = any($2::uuid[])";

/// 이 임대가 넘겨받은 앞 임대 id(가까운 것부터). 넘겨받지 않았거나 못 읽으면 비어 있다.
pub async fn handed_from(read: &PgPool, lease_id: &str) -> Vec<String> {
    sqlx::query_scalar(HANDED_FROM_SQL)
        .bind(lease_id)
        .bind(super::turn_lease::max_reissues())
        .fetch_all(read)
        .await
        .unwrap_or_default()
}

/// 넘겨받은 턴: 지금 임대와 앞 임대들.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handed {
    pub lease_id: String,
    pub from: Vec<String>,
}

/// 묻는 오퍼레이터의 살아 있는 임대가 다른 기기에서 넘겨받은 것이면 그 사슬. 아니면 None.
pub async fn of_turn(read: &PgPool, agent: &str, cause: &str, operator: &str) -> Option<Handed> {
    let lease_id: String = sqlx::query_scalar(LIVE_LEASE_SQL)
        .bind(agent)
        .bind(cause)
        .bind(operator)
        .fetch_optional(read)
        .await
        .ok()??;
    let from = handed_from(read, &lease_id).await;
    (!from.is_empty()).then_some(Handed { lease_id, from })
}

/// 넘겨받은 턴이 이 명령에 쓸 수 있는 1회 승인의 기한(epoch ms). 쓰는 것은 `match` 가 한다. `at` 이
/// 있으면 그 위치에서 청한 승인만 본다(안쪽이 `None` 이면 지금 위치를 모른다).
#[allow(clippy::too_many_arguments)]
pub async fn live_once(
    read: &PgPool,
    h: &Handed,
    agent: &str,
    channel: &str,
    thread: &str,
    command: &str,
    now: &str,
    digests: &str,
    at: Option<Option<&super::grant_place::Place>>,
) -> Option<i64> {
    let rows: Vec<(String, i64)> = sqlx::query_as(super::decide_stage::pick(
        agent,
        live_once_sql(),
        super::decide_stage::Use::CommandHeld,
    ))
    .bind(agent)
    .bind(channel)
    .bind(thread)
    .bind(command)
    .bind(now)
    .bind(&h.from)
    .bind(digests)
    .fetch_all(read)
    .await
    .ok()?;
    let Some(place) = at else {
        return rows.first().map(|r| r.1);
    };
    let ids: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    let asked = super::grant_place::asked(read, &ids, place).await.ok()?;
    rows.iter()
        .find(|r| asked.get(&r.0) == Some(&super::grant_place::Asked::Here))
        .map(|r| r.1)
}

/// 앞 기기가 세운 기다리는 카드를 이 턴으로 옮겨 묶는다. 옮겼으면 참.
pub async fn adopt(
    read: &PgPool,
    write: &PgPool,
    h: &Handed,
    request_id: &str,
    digests: &str,
) -> bool {
    let same = sqlx::query(SAME_FILES_SQL)
        .bind(request_id)
        .bind(&h.from)
        .bind(digests)
        .fetch_optional(read)
        .await
        .is_ok_and(|r| r.is_some());
    same && sqlx::query(ADOPT_SQL)
        .bind(request_id)
        .bind(&h.from)
        .bind(&h.lease_id)
        .execute(write)
        .await
        .is_ok_and(|r| r.rows_affected() == 1)
}
