//! API 키별·모델별 토큰 사용량(표 `key_usage`·`key_usage_day`, migration 345) — 턴 끝 토큰 기록을 키 연결 × 모델 × 날로 모으고
//! **키 주인에게만** 보여 준다.
//!
//! 모으기([`fold`])
//! - 재료는 측정 줄(`measure_event` 의 `turn.tokens`) 하나다. 커서를 옮기며 새 줄만 접어 넣고, 커서와 합계를 한 트랜잭션에서 고친다 —
//!   되풀이하거나 끊겨도 두 번 세지 않는다. 지난 값 채우기도, 옛 서버가 함께 떠 있던 동안의 줄도 같은 길로 들어온다.
//! - 어느 연결인지는 서버가 임대에서 읽어 붙인 꼬리표(`measure::tag_turn_tokens`)만 본다. 러너가 보낸 연결·키 칸은 거기까지 오지 않는다.
//!   연결이 없는 턴(기기에만 둔 키)은 세지 않는다.
//! - 주인은 접는 때의 비밀 주인이다. 지금 있는 연결의 줄만 센다 — 이미 지운 연결의 옛 기록은 주인을 확인할 수 없어 넣지 않는다.
//! - 같은 시도(에이전트, `attemptId`)는 한 번만 센다. `attemptId` 가 없는 옛 러너의 줄은 줄마다 센다: 한 임대에 줄이 여럿이면
//!   다시 시도한 것이라, 임대 id 로 거르면 쓴 양이 빠진다.
//! - 임대가 끝나고 하루 안에 온 보고만 센다([`ROWS_SQL`]).
//!
//! 보기([`mine`])
//! - 사람이 로그인한 세션만. 에이전트·기기 토큰은 403 이고 MCP 도구는 없다. 관리자 예외도 없다 — SQL 이 매번 주인 = 나를 본다.
//!
//! 수는 러너가 말한 값이라 꾸밀 수 있다 — **화면 표시에만 쓰고 권한·제한·과금 판단에 쓰지 않는다.** 키 연결 이름과 모델 이름은 로그·감사·
//! 이벤트에 싣지 않고, DB 오류는 종류만 적는다.
use super::operator::OperatorCore;
use super::operator_hub::iso_from_ms;
use super::provider_usage::{clean_text, no_store, person};
use crate::auth::Auth;
use crate::directory::{internal, json_err};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 보고 하나에서 받는 모델 줄 수.
pub const MAX_MODELS: usize = 16;
/// 한 연결의 하루에 따로 두는 모델 수. 넘는 이름은 「이름 모름」에 더한다 — 이름을 지어 보내도 줄이 끝없이 늘지 않는다.
pub const MAX_MODELS_PER_DAY: i64 = 64;
/// 한 번에 접어 넣는 줄 수의 상한(같은 시각의 줄은 나누지 않아 조금 넘을 수 있다). 접는 동안 키 주인의 계정 줄을 `for share` 로 잡으므로
/// 짧게 끊는다. 30초마다 스무 번 도니(`loops::key_usage`) 한 회차에 6,000줄까지 따라간다.
const MAX_ROWS: i64 = 300;
/// 합계 한 칸의 상한(`bigint` 를 넘지 않게).
const SUM_MAX: i64 = 1_000_000_000_000_000;

/// 쓰기 역할에 있어야 하는 권한. 없으면 이 기능만 꺼진다. `account.deleted_at` UPDATE 는 `for share` 가 요구한다(고치지 않는다).
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("key_usage", "SELECT"),
    ("key_usage", "INSERT"),
    ("key_usage", "UPDATE"),
    ("key_usage", "DELETE"),
    ("key_usage_day", "SELECT"),
    ("key_usage_day", "INSERT"),
    ("key_usage_day", "UPDATE"),
    ("key_usage_day", "DELETE"),
    ("key_usage_seen", "SELECT"),
    ("key_usage_seen", "INSERT"),
    ("key_usage_seen", "DELETE"),
    ("key_usage_cursor", "SELECT"),
    ("key_usage_cursor", "UPDATE"),
    ("measure_event.id", "SELECT"),
    ("measure_event.kind", "SELECT"),
    ("measure_event.account_id", "SELECT"),
    ("measure_event.detail", "SELECT"),
    ("measure_event.created_at", "SELECT"),
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("exec_credential", "SELECT"),
    ("exec_key_link", "SELECT"),
    ("secret.id", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    ("account.id", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("account.deleted_at", "UPDATE"),
];

// ---- 읽어 들이기(순수) ----

/// 입력 · 출력 · 캐시 읽기 · 캐시 쓰기.
pub type Counts = [i64; 4];
const KEYS: [&str; 4] = ["input", "output", "cacheRead", "cacheWrite"];

/// 측정 줄 하나의 모델별 토큰. 토큰이 모두 0 인 모델은 뺀다. 이름을 모르면 빈 글자다.
/// 모델별 칸(`models`)이 없는 옛 러너의 줄은 맨 위의 합계를 마지막 모델 하나로 본다.
pub fn model_rows(detail: &Value) -> Vec<(String, Counts)> {
    let one = |v: &Value| {
        let name = v
            .get("model")
            .and_then(Value::as_str)
            .and_then(|m| clean_text(m, super::measure::MODEL_ID_MAX_CHARS))
            .unwrap_or_default();
        let n = KEYS.map(|k| {
            v.get(k)
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .clamp(0, super::measure::TOKEN_COUNT_MAX)
        });
        (name.clone(), without_double_input(&name, n))
    };
    let rows: Vec<_> = match detail.get("models").and_then(Value::as_array) {
        Some(list) => list.iter().take(MAX_MODELS).map(one).collect(),
        None => vec![one(detail)],
    };
    let mut by_name: BTreeMap<String, Counts> = BTreeMap::new();
    for (name, n) in rows {
        if n.iter().any(|x| *x > 0) {
            let sum = by_name.entry(name).or_default();
            for (a, b) in sum.iter_mut().zip(n) {
                *a = a.saturating_add(b);
            }
        }
    }
    by_name.into_iter().collect()
}

/// MiniMax 는 캐시에서 읽은 토큰을 입력 칸에도 똑같이 적는다 — 두 값이 같으면 입력을 0 으로 본다. 기록을 본 바로 그렇다는 추정이고,
/// 측정 줄에는 하네스가 적은 수를 그대로 둔다.
fn without_double_input(model: &str, mut n: Counts) -> Counts {
    if n[0] == n[2] && model.to_ascii_lowercase().contains("minimax") {
        n[0] = 0;
    }
    n
}

// ---- 모으기 ----

const CURSOR_SQL: &str = "select upto::text from key_usage_cursor for update";
/// 다음 끝 — 여섯 시간씩, 1분 전까지만(적히는 중인 줄을 건너뛰지 않게). 줄이 많으면 [`MAX_ROWS`] 번째 줄에서 끊는다.
/// 끝이 지금을 따라 움직이므로, 10초도 못 나아갈 때는 다 접은 것으로 본다(아니면 부를 때마다 조금씩 나아가 끝나지 않는다).
const NEXT_SQL: &str = "with e as (select least($1::timestamptz + interval '6 hours', now() - interval '1 minute') as at) \
     select coalesce((select m.created_at from measure_event m \
                       where m.kind = 'turn.tokens' and m.created_at > $1::timestamptz and m.created_at <= e.at \
                       order by m.created_at offset $2 limit 1), e.at)::text \
       from e where e.at > $1::timestamptz + interval '10 seconds'";
/// 접어 넣을 줄. 날은 임대가 난 때로 센다 — 「토큰 기록이 없는 턴」을 셀 때와 같은 기준이다.
///
/// 임대가 끝나고 하루 안에 온 보고만 센다. 끝은 끝낸 때와 만료 중 이른 쪽이다(`least` 는 빈 `ended_at` 을 건너뛴다). 러너는 시도가 끝나면
/// 바로 한 번 보내고 임대는 길어야 70분이라 하루면 넉넉하다. 지금 시각이 아니라 보고가 온 때와 견주므로 지난 값을 채울 때도 같다.
pub const ROWS_SQL: &str = "select m.account_id::text, l.id::text, m.detail->>'attemptId', m.detail::text, \
       (extract(epoch from m.created_at) * 1000)::bigint, (l.created_at at time zone 'Asia/Seoul')::date::text, \
       c.id::text, s.owner_account_id::text \
     from measure_event m \
     join exec_credential c on c.id::text = m.detail->>'credentialId' and c.kind = 'key' \
     join exec_key_link k on k.id = c.key_link_id \
     join secret s on s.id = k.secret_id \
     join secret_turn_lease l on l.id = (m.detail->>'turnLeaseId')::uuid and l.agent_id = m.account_id \
    where m.kind = 'turn.tokens' and m.detail->>'credentialKind' = 'key' \
      and m.created_at <= least(l.ended_at, l.expires_at) + interval '1 day' \
      and m.created_at > $1::timestamptz and m.created_at <= $2::timestamptz \
    order by m.created_at, m.id";
type Row = (
    String,
    String,
    Option<String>,
    String,
    i64,
    String,
    String,
    String,
);

/// 계정 삭제와 줄 선다 — 먼저 지우면 여기서 빠지고, 먼저 적으면 삭제의 트리거가 그 줄까지 지운다.
const OWNERS_SQL: &str = "select id::text from account where id = any($1::uuid[]) and deleted_at is null order by id for share";
const SEEN_SQL: &str = "insert into key_usage_seen (agent_id, ref, part) values ($1::uuid, $2::uuid, $3) on conflict do nothing";
const ROOM_SQL: &str = "select count(*) < $5 or coalesce(bool_or(model = $4), false) from key_usage \
     where owner_account_id = $1::uuid and credential_id = $2::uuid and day = $3::date and model <> ''";
const ADD_MODEL_SQL: &str = "insert into key_usage as t \
       (owner_account_id, credential_id, day, model, input, output, cache_read, cache_write, turns, last_used_at) \
     values ($1::uuid, $2::uuid, $3::date, $4, $5, $6, $7, $8, $9, to_timestamp($10::float8 / 1000)) \
     on conflict (owner_account_id, credential_id, day, model) do update set \
       input = least(t.input + excluded.input, $11), output = least(t.output + excluded.output, $11), \
       cache_read = least(t.cache_read + excluded.cache_read, $11), \
       cache_write = least(t.cache_write + excluded.cache_write, $11), \
       turns = t.turns + excluded.turns, last_used_at = greatest(t.last_used_at, excluded.last_used_at)";
const ADD_DAY_SQL: &str = "insert into key_usage_day as t (owner_account_id, credential_id, day, turns, reported) \
     values ($1::uuid, $2::uuid, $3::date, $4, $5) \
     on conflict (owner_account_id, credential_id, day) do update set \
       turns = t.turns + excluded.turns, reported = t.reported + excluded.reported";

/// 처음 보는 것인가.
async fn first(
    tx: &mut sqlx::PgConnection,
    agent: &str,
    id: &str,
    part: &str,
) -> sqlx::Result<bool> {
    let r = sqlx::query(SEEN_SQL)
        .bind(agent)
        .bind(id)
        .bind(part)
        .execute(tx)
        .await?;
    Ok(r.rows_affected() == 1)
}

/// 한 구간을 접어 넣는다(한 트랜잭션). 더 접을 것이 없으면 `false`.
pub async fn fold(pool: &PgPool) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let from: String = sqlx::query_scalar(CURSOR_SQL).fetch_one(&mut *tx).await?;
    let Some(to) = sqlx::query_scalar::<_, String>(NEXT_SQL)
        .bind(&from)
        .bind(MAX_ROWS - 1)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(false);
    };
    let rows: Vec<Row> = sqlx::query_as(ROWS_SQL)
        .bind(&from)
        .bind(&to)
        .fetch_all(&mut *tx)
        .await?;
    let owners: HashSet<&str> = rows.iter().map(|r| r.7.as_str()).collect();
    let owners: Vec<&str> = owners.into_iter().collect();
    let alive: HashSet<String> = sqlx::query_scalar(OWNERS_SQL)
        .bind(&owners)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
    for (agent, lease, attempt, detail, at, day, cred, owner) in &rows {
        if !alive.contains(owner) {
            continue;
        }
        if let Some(a) = attempt
            && !first(&mut tx, agent, a, "attempt").await?
        {
            continue;
        }
        let models = model_rows(&serde_json::from_str(detail).unwrap_or(Value::Null));
        let reported = first(&mut tx, agent, lease, "lease").await?;
        let used = !models.is_empty() && first(&mut tx, agent, lease, "used").await?;
        if reported || used {
            sqlx::query(ADD_DAY_SQL)
                .bind(owner)
                .bind(cred)
                .bind(day)
                .bind(i32::from(used))
                .bind(i32::from(reported))
                .execute(&mut *tx)
                .await?;
        }
        for (name, n) in models {
            let room: bool = name.is_empty()
                || sqlx::query_scalar(ROOM_SQL)
                    .bind(owner)
                    .bind(cred)
                    .bind(day)
                    .bind(&name)
                    .bind(MAX_MODELS_PER_DAY)
                    .fetch_one(&mut *tx)
                    .await?;
            let name = if room { name } else { String::new() };
            let turn = first(&mut tx, agent, lease, &format!("model:{name}")).await?;
            sqlx::query(ADD_MODEL_SQL)
                .bind(owner)
                .bind(cred)
                .bind(day)
                .bind(&name)
                .bind(n[0])
                .bind(n[1])
                .bind(n[2])
                .bind(n[3])
                .bind(i32::from(turn))
                .bind(*at)
                .bind(SUM_MAX)
                .execute(&mut *tx)
                .await?;
        }
    }
    sqlx::query("update key_usage_cursor set upto = $1::timestamptz")
        .bind(&to)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// 90일이 지난 날과 3일이 지난 표지를 지운다. 지운 키의 줄도 같다.
pub async fn prune(pool: &PgPool) -> sqlx::Result<u64> {
    let mut n = 0;
    for sql in [
        "delete from key_usage where day <= (now() at time zone 'Asia/Seoul')::date - 90",
        "delete from key_usage_day where day <= (now() at time zone 'Asia/Seoul')::date - 90",
        "delete from key_usage_seen where seen_at < now() - interval '3 days'",
    ] {
        n += sqlx::query(sql).execute(pool).await?.rows_affected();
    }
    Ok(n)
}

// ---- 보기 ----

static ON: AtomicBool = AtomicBool::new(false);

/// 권한이 다 있는가. 한 번 있었으면 다시 묻지 않는다.
async fn on(write: &PgPool) -> sqlx::Result<bool> {
    if !ON.load(Ordering::Relaxed)
        && crate::write::missing_in(write, PRIVILEGES, &[])
            .await?
            .is_empty()
    {
        ON.store(true, Ordering::Relaxed);
    }
    Ok(ON.load(Ordering::Relaxed))
}

/// 지금 있는 내 키 연결.
pub const LIVE_SQL: &str = "select c.id::text, c.name from exec_credential c \
     join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
    where c.kind = 'key' and s.owner_account_id = $1::uuid order by c.created_at, c.id";
/// 내 기록 — 모델마다. 합계는 고른 기간만, 마지막 사용은 보관 중인 전부에서.
pub const MODELS_SQL: &str = "select credential_id::text, model, \
       coalesce(sum(input) filter (where r), 0)::int8, coalesce(sum(output) filter (where r), 0)::int8, \
       coalesce(sum(cache_read) filter (where r), 0)::int8, coalesce(sum(cache_write) filter (where r), 0)::int8, \
       coalesce(sum(turns) filter (where r), 0)::int8, (extract(epoch from max(last_used_at)) * 1000)::bigint, bool_or(r) \
     from (select u.*, u.day >= $2::date as r from key_usage u \
            where u.owner_account_id = $1::uuid and u.day > (now() at time zone 'Asia/Seoul')::date - 90) u \
    group by credential_id, model \
    order by sum(input + output) filter (where r) desc nulls last, model";
/// 내 기록 — 키마다의 턴 수와 가장 이른 날.
pub const DAYS_SQL: &str = "select credential_id::text, coalesce(sum(turns) filter (where day >= $2::date), 0)::int8, \
       coalesce(sum(reported) filter (where day >= $2::date), 0)::int8, min(day)::text \
     from key_usage_day where owner_account_id = $1::uuid and day > (now() at time zone 'Asia/Seoul')::date - 90 \
    group by credential_id";
/// 내 키를 받고 끝난 턴 수. 아직 접어 넣지 않은 턴은 세지 않는다 — 기록이 없는 것이 아니라 덜 온 것이다.
/// 키를 받기 전에 막힌 턴(접근 기록에 그 임대의 `granted` 가 없다)은 토큰을 쓸 수 없었으므로 뺀다. 한 턴이 여러 번 받을 수 있어 줄이 아니라
/// 있는지만 본다. 접근 기록의 시각은 색인을 좁히려고 본다 — 받은 때는 임대가 생긴 뒤이고, 한 시간은 시계 차이를 위한 여유다.
/// 키 연결이 다른 비밀을 가리키게 바뀌면 그 전 턴은 세지 못한다.
pub const ENDED_SQL: &str = "select l.credential_id::text, count(*)::int8 from secret_turn_lease l \
     join exec_credential c on c.id = l.credential_id and c.kind = 'key' \
     join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
    where s.owner_account_id = $1::uuid and l.created_at >= ($2::date::timestamp at time zone 'Asia/Seoul') \
      and coalesce(l.ended_at, l.expires_at) < (select upto from key_usage_cursor) - interval '3 minutes' \
      and exists (select 1 from secret_access_log a \
                   where a.secret_id = s.id and a.turn_id = l.id and a.result = 'granted' \
                     and a.at >= ($2::date::timestamp at time zone 'Asia/Seoul') - interval '1 hour') \
    group by l.credential_id";

type ModelRow = (String, String, i64, i64, i64, i64, i64, i64, bool);

/// `?days=` 는 1·7·30 만. 없으면 7.
fn days_of(query: Option<&str>) -> Option<i32> {
    match query
        .unwrap_or("")
        .split('&')
        .find_map(|p| p.strip_prefix("days="))
    {
        None => Some(7),
        Some("1") => Some(1),
        Some("7") => Some(7),
        Some("30") => Some(30),
        Some(_) => None,
    }
}

async fn read(pool: &PgPool, me: &str, days: i32) -> sqlx::Result<Value> {
    let (from, to, now): (String, String, i64) = sqlx::query_as(
        "select (d - ($1 - 1))::text, d::text, (extract(epoch from now()) * 1000)::bigint \
           from (select (now() at time zone 'Asia/Seoul')::date as d) x",
    )
    .bind(days)
    .fetch_one(pool)
    .await?;
    let live: Vec<(String, String)> = sqlx::query_as(LIVE_SQL).bind(me).fetch_all(pool).await?;
    let models: Vec<ModelRow> = sqlx::query_as(MODELS_SQL)
        .bind(me)
        .bind(&from)
        .fetch_all(pool)
        .await?;
    let turns: Vec<(String, i64, i64, String)> = sqlx::query_as(DAYS_SQL)
        .bind(me)
        .bind(&from)
        .fetch_all(pool)
        .await?;
    let ended: HashMap<String, i64> = sqlx::query_as::<_, (String, i64)>(ENDED_SQL)
        .bind(me)
        .bind(&from)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();
    let since = turns.iter().map(|t| t.3.as_str()).min();
    let turns: HashMap<&str, (i64, i64)> =
        turns.iter().map(|t| (t.0.as_str(), (t.1, t.2))).collect();
    let mut by_key: HashMap<&str, (i64, Vec<Value>)> = HashMap::new();
    for (cred, model, input, output, cache_read, cache_write, n, last, in_range) in &models {
        let k = by_key.entry(cred).or_default();
        k.0 = k.0.max(*last);
        if *in_range {
            k.1.push(json!({
                "model": (!model.is_empty()).then_some(model), "input": input, "output": output,
                "cacheRead": cache_read, "cacheWrite": cache_write, "turns": n, "lastUsedAt": iso_from_ms(*last),
            }));
        }
    }
    let mut keys: Vec<Value> = vec![];
    for (id, name) in &live {
        let (last, list) = by_key.remove(id.as_str()).unwrap_or_default();
        let (used, reported) = turns.get(id.as_str()).copied().unwrap_or_default();
        let ended = ended.get(id).copied().unwrap_or(0);
        keys.push(json!({
            "credentialId": id, "name": name, "deleted": false,
            "lastUsedAt": (last > 0).then(|| iso_from_ms(last)), "turns": used,
            "turnsWithoutTokens": (ended - reported).max(0), "models": list,
        }));
    }
    // 남은 것은 지운 연결이다. 이름은 두지 않았고, 임대에서 연결 칸이 비워져 기록 없는 턴도 셀 수 없다.
    let mut gone: Vec<(&str, (i64, Vec<Value>))> = by_key.into_iter().collect();
    gone.sort_by_key(|(id, (last, _))| (std::cmp::Reverse(*last), *id));
    let recent = gone
        .first()
        .is_some_and(|(_, (last, _))| *last > now - 30 * 86_400_000);
    for (id, (last, list)) in gone {
        if !list.is_empty() {
            keys.push(json!({
                "credentialId": id, "name": null, "deleted": true, "lastUsedAt": iso_from_ms(last),
                "turns": turns.get(id).map_or(0, |t| t.0), "turnsWithoutTokens": null, "models": list,
            }));
        }
    }
    Ok(json!({
        "enabled": true, "days": days, "from": from, "to": to, "timeZone": "Asia/Seoul", "countedSince": since,
        "deletedKeyUsedRecently": recent, "keys": keys, "now": iso_from_ms(now),
    }))
}

/// `GET /accounts/me/key-usage?days=1|7|30` — 권한이 없어 꺼져 있으면 `{"enabled": false}`, 읽지 못했으면 500 이다.
pub async fn mine(State(core): State<Arc<OperatorCore>>, req: Request) -> Response {
    let auth = req.extensions().get::<Auth>().cloned().unwrap_or_default();
    let me = match person(&auth) {
        Ok(m) => m,
        Err(r) => return no_store(r),
    };
    let Some(days) = days_of(req.uri().query()) else {
        return no_store(json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "days: must be 1, 7 or 30",
        ));
    };
    let v = match on(&core.write).await {
        Ok(true) => read(&core.pool, &me.id, days).await,
        Ok(false) => Ok(json!({ "enabled": false })),
        Err(e) => Err(e),
    };
    no_store(match v {
        Ok(v) => super::operator_rest::json_text(v.to_string()),
        Err(e) => internal(e),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_split_by_model_and_drop_empty_ones() {
        let d = json!({ "model": "last", "input": 9, "output": 9, "models": [
            { "model": "b", "input": 1, "output": 2, "cacheRead": 3, "cacheWrite": 4 },
            { "model": "b\u{202E}\n", "input": 10 },
            { "model": "zero", "input": 0 },
            { "output": 5, "cacheRead": -1 },
        ]});
        assert_eq!(
            model_rows(&d),
            vec![(String::new(), [0, 5, 0, 0]), ("b".into(), [11, 2, 3, 4])]
        );
        // 옛 러너 — 맨 위의 합계 하나.
        assert_eq!(
            model_rows(&json!({ "model": "m", "input": 1 })),
            vec![("m".into(), [1, 0, 0, 0])]
        );
        assert!(model_rows(&json!({ "input": 0, "output": 0 })).is_empty());
        assert!(model_rows(&json!({ "input": 3, "models": [] })).is_empty());
        let many: Vec<_> = (0..40)
            .map(|i| json!({ "model": format!("m{i}"), "input": 1 }))
            .collect();
        assert_eq!(model_rows(&json!({ "models": many })).len(), MAX_MODELS);
    }

    #[test]
    fn minimax_input_equal_to_cache_read_is_counted_once() {
        let one = |m: &str, i: i64| {
            model_rows(&json!({ "model": m, "input": i, "cacheRead": 7, "output": 1 }))[0].1
        };
        assert_eq!(one("MiniMaxAI/MiniMax-M2.7", 7), [0, 1, 7, 0]);
        assert_eq!(one("MiniMaxAI/MiniMax-M2.7", 8), [8, 1, 7, 0]);
        assert_eq!(one("other", 7), [7, 1, 7, 0]);
    }

    #[test]
    fn days_are_one_of_three() {
        assert_eq!(days_of(None), Some(7));
        assert_eq!(days_of(Some("a=1&days=30")), Some(30));
        assert_eq!(days_of(Some("days=90")), None);
    }
}
