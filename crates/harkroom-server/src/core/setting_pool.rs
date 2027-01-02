//! 에이전트의 「쓰는 차례」(풀·키·기기 로그인 줄)를 설정 변경([`super::setting_apply`])이 읽고 바꾸는 곳.
//!
//! - 차례는 언제나 **통째로** 받는다. 목록에 없는 줄은 빠지고, 새 줄은 REST 의 [추가]와 같은 문장으로 든다 — 지정한 사람이 앱에서 넣을 수 없는
//!   줄은 여기서도 거절이다.
//! - 「키 넣기」로 만든 줄은 넣지도 빼지도 않는다: 넣으면 비밀 허락이 서고, 마지막 목록에서 빼면 키가 지워진다. 순서만 바꾼다.
//! - 회사·개인을 넘나드는지([`super::account_side::crosses`])는 부르는 쪽이 같은 트랜잭션에서 먼저 묻는다.
//! - 새 하네스가 들면 비밀 허락의 정지 기록(`secret.grant.suspended`, 칸 `harnesses`)을 같은 트랜잭션에 남긴다.
//! - 풀 이름과 회사/개인 표시는 지정한 사람이 주인인 줄에만 싣는다. 이 값은 그 사람의 요청으로 도는 턴과 그 사람의 카드로만 나간다.
use super::account_side::crosses;
use super::exec_combo::ComboError;
use super::exec_credential as xc;
use super::exec_key_central::KeyGrant;
use super::shared_instructions_apply::{Actor, suspended_audit};
use crate::auth::Account;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::collections::BTreeSet;

/// 이 길이 더 쓰는 권한 — 표시의 UPDATE 는 [`crosses`] 의 줄 잠금에 든다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("exec_credential.account_side", "UPDATE"),
    ("agent_exec_credential", "INSERT"),
    ("agent_exec_credential", "UPDATE"),
    ("agent_exec_credential", "DELETE"),
    ("agent_exec_credential_set", "SELECT"),
    ("agent_exec_credential_set", "INSERT"),
];

/// 줄 `c` 의 주인이 `$2` 인가.
macro_rules! mine {
    () => {
        "(case when c.kind = 'key' then exists (select 1 from exec_key_link k join secret s on s.id = k.secret_id \
             where k.id = c.key_link_id and s.owner_account_id = $2::uuid) \
           else coalesce(c.owner_account_id = $2::uuid, false) end)"
    };
}

/// 에이전트 `$1` 의 차례. `$3` 이면 단계가 먼저다.
const CHAIN_SQL: &str = concat!(
    "select c.id::text, c.name, c.kind, c.pool_name, c.account_side, ",
    mine!(),
    ", a.tier, c.kind = 'local' and cardinality(c.harnesses) = 0 from agent_exec_credential a join exec_credential c on c.id = a.credential_id \
      where a.agent_id = $1::uuid \
      order by case when $3::boolean then a.tier end, a.position, a.is_default desc, a.added_at, a.credential_id"
);

/// `$2` 가 에이전트에 넣을 수 있는 줄. `$1` 은 쓰지 않는다([`CHAIN_SQL`] 과 바인드를 맞춘다).
const OFFER_SQL: &str = concat!(
    "select c.id::text, c.name, c.kind, c.pool_name, c.account_side, true, 0::smallint, c.kind = 'local' and cardinality(c.harnesses) = 0 \
       from exec_credential c where $1::uuid is not null and $3::boolean is not null \
        and ((c.kind = 'local' and c.operator_id is null) or ",
    mine!(),
    ") and not exists (select 1 from exec_key_link k join secret s on s.id = k.secret_id \
         where k.id = c.key_link_id and s.exec_entered) \
      order by c.kind, c.name limit 200"
);

type Row = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    bool,
    i16,
    bool,
);

fn shown(r: &Row) -> Value {
    let (id, name, kind, pool, side, mine, _, any_device) = r;
    let mut v = json!({ "id": id, "name": name, "kind": kind });
    if *mine {
        v["side"] = json!(side);
        if let Some(p) = pool {
            v["pool"] = json!(p);
        }
    }
    // 기기를 정하지 않은 로그인 줄 — 이름이 어느 기기인지 말해 주지 않으므로 화면이 바꿔 적는다.
    if *any_device {
        v["anyDevice"] = json!(true);
    }
    v
}

/// 지금 차례 — 줄마다 `order`(1 부터, 같은 묶음은 같은 수).
pub(super) struct Chain {
    ids: Vec<String>,
    orders: Vec<i16>,
    pub(super) json: Value,
}

pub(crate) async fn chain_json(
    conn: &mut PgConnection,
    agent: &str,
    person: &str,
) -> sqlx::Result<Value> {
    Ok(chain(conn, agent, person).await?.json)
}

pub(super) async fn chain(
    conn: &mut PgConnection,
    agent: &str,
    person: &str,
) -> sqlx::Result<Chain> {
    let tiered = xc::tier_on();
    let rows: Vec<Row> = sqlx::query_as(CHAIN_SQL)
        .bind(agent)
        .bind(person)
        .bind(tiered)
        .fetch_all(conn)
        .await?;
    let mut orders: Vec<i16> = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        let same = tiered && i > 0 && rows[i - 1].6 == r.6;
        orders.push(orders.last().map_or(1, |n| n + i16::from(!same)));
    }
    let list: Vec<Value> = rows
        .iter()
        .zip(&orders)
        .map(|(r, n)| {
            let mut v = shown(r);
            v["order"] = json!(n);
            v
        })
        .collect();
    Ok(Chain {
        ids: rows.into_iter().map(|r| r.0).collect(),
        orders,
        json: json!(list),
    })
}

/// 지정한 사람이 에이전트에 넣을 수 있는 줄들.
pub(crate) async fn offers(conn: &mut PgConnection, person: &str) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<Row> = sqlx::query_as(OFFER_SQL)
        .bind(person)
        .bind(person)
        .bind(false)
        .fetch_all(conn)
        .await?;
    Ok(rows.iter().map(shown).collect())
}

/// 모델을 바꾸면 도는 계정이 회사와 개인을 넘나들 수 있나. 쓸 수 있는 줄이 구독 풀이나 키 하나뿐이면 모델이 무엇이든 그 줄로 돈다.
/// 여럿이면 모델에 맞는 줄로 옮겨 갈 수 있으므로 모두 같은 쪽으로 표시됐을 때만 넘지 않는다. 기기 로그인 줄은 모델에 따라 다른 로그인을
/// 쓸 수 있어 표시가 있어도 모른다.
pub(super) async fn model_crosses(
    conn: &mut PgConnection,
    agent: &str,
    person: &str,
) -> sqlx::Result<Option<bool>> {
    // 읽은 목록이 판정 사이에 바뀌지 않게 먼저 잠근다.
    sqlx::query(xc::ALLOW_LOCK_SQL)
        .bind(agent)
        .execute(&mut *conn)
        .await?;
    let lines: Vec<(String, String)> = sqlx::query_as(
        "select c.id::text, c.kind from agent_exec_credential a join exec_credential c on c.id = a.credential_id \
          where a.agent_id = $1::uuid",
    )
    .bind(agent)
    .fetch_all(&mut *conn)
    .await?;
    if !lines.iter().all(|l| l.1 == "pool" || l.1 == "key") {
        return Ok(None);
    }
    if lines.len() == 1 {
        return Ok(Some(false));
    }
    let ids: Vec<String> = lines.into_iter().map(|l| l.0).collect();
    crosses(conn, agent, person, &ids).await
}

const ENTERED_SQL: &str = "select exists (select 1 from exec_credential c join exec_key_link k on k.id = c.key_link_id \
       join secret s on s.id = k.secret_id where c.id = any ($1::uuid[]) and s.exec_entered)";

const DROP_SQL: &str = "delete from agent_exec_credential a where a.agent_id = $2::uuid and a.credential_id <> all ($3::uuid[]) \
        and exists (select 1 from agent_config g where g.account_id = a.agent_id and g.owner_account_id = $1::uuid)";

const LIVE_GRANTS_SQL: &str =
    "select count(*) from secret_grant where agent_id = $1::uuid and suspended_at is null";

/// 바꾼 결과.
#[derive(Debug, Default)]
pub(super) struct Written {
    /// 넣거나 뺀 줄.
    pub moved: Vec<String>,
    pub harnesses: Vec<String>,
    /// 새 하네스인지 읽지 못한 줄이 있다.
    pub harness_unknown: bool,
    /// 새 하네스가 들어 멈춘 비밀 허락의 수와, 알림이 켜져 있을 때의 id.
    pub paused: u64,
    pub stopped: Vec<String>,
}

/// 차례를 `ids`(와 같은 자리의 묶음 번호 `tiers`)로 바꾼다. `person` 은 에이전트의 소유자, `me` 는 바꾸는 이다. 오류 코드면 부르는 쪽이 트랜잭션을 되돌린다.
/// 이미 그 차례면 `None`. `session` 은 그 요청이 사람의 로그인 세션인가다.
pub(super) async fn write(
    conn: &mut PgConnection,
    (me, session): (&Account, bool),
    person: &str,
    agent: &str,
    now: &Chain,
    ids: &[String],
    tiers: &[i16],
) -> sqlx::Result<Result<Option<Written>, &'static str>> {
    let same_order = match xc::tier_on() {
        true => now.orders == tiers,
        false => true,
    };
    if now.ids == ids && same_order {
        return Ok(Ok(None));
    }
    let have: BTreeSet<&String> = now.ids.iter().collect();
    let want: BTreeSet<&String> = ids.iter().collect();
    let moved: Vec<String> = have
        .symmetric_difference(&want)
        .map(|s| (*s).clone())
        .collect();
    let entered: bool = sqlx::query_scalar(ENTERED_SQL)
        .bind(&moved)
        .fetch_one(&mut *conn)
        .await?;
    if entered {
        return Ok(Err("key_needs_person"));
    }
    let live = async |conn: &mut PgConnection| {
        sqlx::query_scalar::<_, i64>(LIVE_GRANTS_SQL)
            .bind(agent)
            .fetch_one(conn)
            .await
    };
    let before = live(conn).await?;
    let mut out = Written::default();
    let wide = xc::wide_devices();
    let by = (me.id.as_str(), session);
    for id in ids.iter().filter(|id| !have.contains(id)) {
        let added =
            xc::allow_add_in_harness(conn, person, agent, id, wide, KeyGrant::Denied, by).await?;
        match added {
            Ok(a) => {
                out.harnesses.extend(a.new_harness);
                out.harness_unknown |= a.harness_unknown;
                out.stopped = a.stopped;
            }
            Err(xc::AddRefused::Line) => {
                return Ok(Err(
                    match xc::allow_add_refused(conn, person, agent, id, wide).await {
                        ComboError::PoolNotOnDevice => "pool_not_on_device",
                        _ => "line_not_allowed",
                    },
                ));
            }
            Err(_) => return Ok(Err("key_needs_person")),
        }
    }
    // 처음 설정하는 에이전트에는 넣기가 로컬 줄을 함께 심는다 — 청하지 않은 줄은 그것까지 뺀다.
    sqlx::query(DROP_SQL)
        .bind(person)
        .bind(agent)
        .bind(ids)
        .execute(&mut *conn)
        .await?;
    sqlx::query(xc::TIER_SET_SQL)
        .bind(person)
        .bind(agent)
        .bind(ids)
        .bind(tiers)
        .execute(&mut *conn)
        .await?;
    for sql in [xc::ORDER_CLEAR_SQL, xc::ORDER_SET_SQL] {
        sqlx::query(sql)
            .bind(person)
            .bind(agent)
            .bind(ids)
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query(xc::ALLOW_MARK_SQL)
        .bind(person)
        .bind(agent)
        .execute(&mut *conn)
        .await?;
    out.paused = u64::try_from(before - live(conn).await?).unwrap_or(0);
    // 새 하네스가 들었거나(읽지 못했을 때도) 이번에 멈춘 허락이 있으면 적는다.
    if !out.harnesses.is_empty() || out.harness_unknown || out.paused > 0 {
        let who = Actor { me, ip: None };
        suspended_audit(conn, who, agent, None, &["harnesses"], out.paused).await?;
    }
    out.moved = moved;
    Ok(Ok(Some(out)))
}
