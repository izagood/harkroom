//! 모델 중계가 센 사용량을 서버가 받는 자리 — 표 `model_relay_usage`(290).
//!
//! - 내줄 때([`open`]): 소유자가 시키지 않은 턴에 키 값을 내주기 직전에 (임대, 비밀, 오늘) 0 인 줄을 만든다. 실패하면 부르는 쪽이
//!   키를 내주지 않는다.
//! - 받을 때(`POST /agent/model-relay/usage`): 오퍼레이터를 거친 에이전트만. 몸은 셈 번호마다의 **누적값** 줄들이다.
//!   서버가 내준 (임대, 비밀)이고 그 임대가 이 에이전트·이 오퍼레이터의 것일 때만 받는다. 끝난 임대도 받는다 — 마지막 값은
//!   임대가 끝난 뒤에 온다.
//!   앞날까지의 합을 뺀 만큼을 오늘(KST) 줄에 적고 칸마다 큰 값만 남긴다 — 다시 보내도 두 번 더해지지 않는다.
//!   오퍼레이터는 0 부터 세기 시작할 때마다 새 셈 번호(`counterId`)를 붙인다. 번호가 다른 값은 서로 덮지 않고 다 더해진다.
//!   (임대, 비밀) 하나에 받는 셈 번호는 [`COUNTERS_MAX`] 개까지다. 이미 센 줄의 자격 줄은 바꾸지 않는다.
//! - 답 `{"received": [참·거짓, …]}` 는 보낸 줄과 같은 순서다. 거짓은 서버가 내준 적 없거나 셈 번호가 넘친 줄이라 다시 보내도 같다.
//!   같은 순서의 `left` 는 그 값이 적힌 자격 줄이 오늘 남긴 가중 토큰([`super::key_budget::left`])이고, 상한이 없거나 안 받은 줄이면 `null` 이다.
//! - 러너 코어 소켓의 전달 목록(오퍼레이터 `forward::REST_ALLOW`)에는 없다 — 오퍼레이터가 직접 부른다.
//! - 하루 합에 넣는 것은 [`super::key_budget`] 이 한다. **비용 상한이지 보안 경계가 아니다** — 값은 오퍼레이터가 센 것이다.
use super::agent_combo_credential::through_operator_json;
use super::agent_secret_reveal::{AgentSecretRevealState, no_store};
use crate::directory::{internal, json_err, json_ok};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::Arc;

/// 받는 길.
pub const PATH: &str = "/agent/model-relay/usage";
/// 한 번에 받는 줄 수.
pub const ROWS_MAX: usize = 200;
/// 칸 하나로 적는 가장 큰 값 — 더 크면 이 값으로 적는다(가중 합이 넘치지 않게).
pub const COUNT_MAX: i64 = 100_000_000_000;

/// (임대, 비밀) 하나가 쓸 수 있는 셈 번호 수.
pub const COUNTERS_MAX: i64 = 100;

/// 이 표를 쓰고 읽는 데 드는 권한.
pub const RELAY_USAGE_PRIVILEGES: &[(&str, &str)] = &[
    ("model_relay_usage", "SELECT"),
    ("model_relay_usage", "INSERT"),
    ("model_relay_usage", "UPDATE"),
];

/// 셈 칸 — 몸의 이름. [`REPORT_SQL`] 의 `$5` 부터 이 순서다.
const FIELDS: [&str; 6] = [
    "requests",
    "estimated",
    "input",
    "output",
    "cacheRead",
    "cacheWrite",
];

/// 내줄 때 만드는 줄의 셈 번호 — 보고는 이 번호를 쓸 수 없다.
const NO_COUNTER: &str = "00000000-0000-0000-0000-000000000000";

const OPEN_SQL: &str = "insert into model_relay_usage (lease_id, secret_id, day, credential_id) \
     values ($1::uuid, $2::uuid, (now() at time zone 'Asia/Seoul')::date, $3::uuid) \
     on conflict (lease_id, secret_id, counter_id, day) do update set credential_id = excluded.credential_id";

/// 이 (임대, 비밀)의 0 인 줄을 만든다. 이미 있으면 센 값은 두고 자격 줄만 맞춘다.
pub async fn open(
    pool: &PgPool,
    lease_id: &str,
    secret_id: &str,
    credential_id: &str,
) -> sqlx::Result<()> {
    sqlx::query(OPEN_SQL)
        .bind(lease_id)
        .bind(secret_id)
        .bind(credential_id)
        .execute(pool)
        .await
        .map(|_| ())
}

/// 같은 (임대, 비밀)의 보고를 한 줄로 세운다 — 자정을 걸친 두 보고가 서로의 앞날 합을 못 보고 겹쳐 적지 않게.
const LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('relay-usage:' || $1 || ':' || $2, 0))";

/// 누적값 하나를 오늘 줄에 적는다. `$1` 임대 · `$2` 비밀 · `$3` 에이전트 · `$4` 오퍼레이터 · `$5`~`$10` [`FIELDS`] ·
/// `$11` 셈 번호 · `$12` [`COUNTERS_MAX`].
/// 내준 줄이 없거나 임대가 그 에이전트·오퍼레이터의 것이 아니면, 또는 새 번호인데 자리가 없으면 0줄.
/// 답은 그 값이 적힌 오늘 줄의 자격 줄이다.
const REPORT_SQL: &str = "with today as (select (now() at time zone 'Asia/Seoul')::date as day), \
     own as (select r.* from model_relay_usage r join secret_turn_lease l on l.id = r.lease_id \
              where r.lease_id = $1::uuid and r.secret_id = $2::uuid \
                and l.agent_id = $3::uuid and l.operator_id = $4::uuid), \
     past as (select coalesce(sum(requests), 0)::int8 as requests, coalesce(sum(estimated), 0)::int8 as estimated, \
                     coalesce(sum(input), 0)::int8 as input, coalesce(sum(output), 0)::int8 as output, \
                     coalesce(sum(cache_read), 0)::int8 as cache_read, coalesce(sum(cache_write), 0)::int8 as cache_write \
                from own where counter_id = $11::uuid and day < (select day from today)) \
     insert into model_relay_usage as u \
       (lease_id, secret_id, counter_id, day, credential_id, requests, estimated, input, output, cache_read, cache_write, reported_at) \
     select $1::uuid, $2::uuid, $11::uuid, t.day, \
            (select credential_id from own where counter_id = '00000000-0000-0000-0000-000000000000' order by day desc limit 1), \
            greatest($5 - p.requests, 0), greatest($6 - p.estimated, 0), greatest($7 - p.input, 0), \
            greatest($8 - p.output, 0), greatest($9 - p.cache_read, 0), greatest($10 - p.cache_write, 0), \
            case when $5 > 0 then now() end \
       from today t, past p where exists (select 1 from own) \
        and (exists (select 1 from own where counter_id = $11::uuid) \
             or (select count(distinct counter_id) from own \
                  where counter_id <> '00000000-0000-0000-0000-000000000000') < $12::int8) \
     on conflict (lease_id, secret_id, counter_id, day) do update set \
       requests = greatest(u.requests, excluded.requests), estimated = greatest(u.estimated, excluded.estimated), \
       input = greatest(u.input, excluded.input), output = greatest(u.output, excluded.output), \
       cache_read = greatest(u.cache_read, excluded.cache_read), \
       cache_write = greatest(u.cache_write, excluded.cache_write), \
       reported_at = coalesce(u.reported_at, excluded.reported_at) \
     returning u.credential_id::text";

/// 그 (임대, 비밀)의 오늘 센 값이 적힌 자격 줄들.
const TODAY_LINES_SQL: &str = "select distinct credential_id::text from model_relay_usage \
     where lease_id = $1::uuid and secret_id = $2::uuid and counter_id <> '00000000-0000-0000-0000-000000000000' \
       and day = (now() at time zone 'Asia/Seoul')::date";

/// 키를 내줄 때 싣는 오늘 남은 양 — 내주는 자격 줄과, 그 (임대, 비밀)의 오늘 센 값이 적힌 줄 가운데 가장 적은 값.
/// 상한이 없으면 `None`.
pub async fn left_on_open(
    pool: &PgPool,
    lease_id: &str,
    secret_id: &str,
    credential_id: &str,
) -> sqlx::Result<Option<i64>> {
    let Some(mut least) = super::key_budget::left(credential_id).await? else {
        return Ok(None);
    };
    let lines: Vec<String> = sqlx::query_scalar(TODAY_LINES_SQL)
        .bind(lease_id)
        .bind(secret_id)
        .fetch_all(pool)
        .await?;
    for id in lines.iter().filter(|id| *id != credential_id) {
        if let Some(n) = super::key_budget::left(id).await? {
            least = least.min(n);
        }
    }
    Ok(Some(least))
}

/// 보고마다 그 값이 적힌 자격 줄([`report`] 의 답)의 오늘 남은 양 — 몸의 줄을 다 적은 뒤에 읽는다. 같은 자격 줄은 한 번만 읽는다.
async fn lefts(lines: &[Option<String>]) -> sqlx::Result<Vec<Option<i64>>> {
    let mut seen: HashMap<&str, Option<i64>> = HashMap::new();
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        out.push(match line.as_deref() {
            None => None,
            Some(id) => match seen.get(id) {
                Some(n) => *n,
                None => {
                    let n = super::key_budget::left(id).await?;
                    seen.insert(id, n);
                    n
                }
            },
        });
    }
    Ok(out)
}

/// 보고 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub lease_id: String,
    pub secret_id: String,
    pub counter_id: String,
    /// [`FIELDS`] 순서의 누적값.
    pub counts: [i64; 6],
}

/// `{rows: [{leaseId, secretId, counterId, requests, estimated, input, output, cacheRead, cacheWrite}]}`(순수). 셈 칸은 모두 있어야 하고
/// 0 이상의 정수다 — [`COUNT_MAX`] 보다 크면 자른다. 하나라도 틀리면 몸 전체를 거절한다.
pub fn parse(v: &Value) -> Option<Vec<Row>> {
    let rows = v.as_object()?.get("rows")?.as_array()?;
    if rows.is_empty() || rows.len() > ROWS_MAX {
        return None;
    }
    let id = |o: &serde_json::Map<String, Value>, k: &str| {
        let s = o.get(k)?.as_str()?;
        crate::lists::is_zod_uuid(s).then(|| s.to_ascii_lowercase())
    };
    rows.iter()
        .map(|r| {
            let o = r.as_object()?;
            let mut counts = [0i64; 6];
            for (c, k) in counts.iter_mut().zip(FIELDS) {
                *c = i64::try_from(o.get(k)?.as_u64()?)
                    .unwrap_or(COUNT_MAX)
                    .min(COUNT_MAX);
            }
            Some(Row {
                lease_id: id(o, "leaseId")?,
                secret_id: id(o, "secretId")?,
                counter_id: id(o, "counterId").filter(|c| c != NO_COUNTER)?,
                counts,
            })
        })
        .collect()
}

/// 줄 하나를 적는다 — 받았으면 그 값이 적힌 자격 줄, 안 받았으면 `None`.
pub async fn report(
    pool: &PgPool,
    agent_id: &str,
    operator_id: &str,
    row: &Row,
) -> sqlx::Result<Option<String>> {
    let mut tx = pool.begin().await?;
    sqlx::query(LOCK_SQL)
        .bind(&row.lease_id)
        .bind(&row.secret_id)
        .execute(&mut *tx)
        .await?;
    let mut q = sqlx::query_scalar::<_, String>(REPORT_SQL)
        .bind(&row.lease_id)
        .bind(&row.secret_id)
        .bind(agent_id)
        .bind(operator_id);
    for n in row.counts {
        q = q.bind(n);
    }
    let line = q
        .bind(&row.counter_id)
        .bind(COUNTERS_MAX)
        .fetch_optional(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(line)
}

/// `POST /agent/model-relay/usage`.
pub async fn receive(State(st): State<Arc<AgentSecretRevealState>>, req: Request) -> Response {
    let (me, op, json) = match through_operator_json(req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let Some(rows) = parse(&json) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "rows: 1-200 of {leaseId, secretId, counterId, requests, estimated, input, output, cacheRead, cacheWrite}",
        );
    };
    let mut lines = Vec::with_capacity(rows.len());
    for r in &rows {
        match report(&st.write, &me, &op, r).await {
            Ok(line) => lines.push(line),
            // 앞 줄은 이미 적혔다. 누적값이라 몸을 통째로 다시 보내면 된다.
            Err(e) => return internal(e),
        }
    }
    let received: Vec<bool> = lines.iter().map(Option::is_some).collect();
    match lefts(&lines).await {
        Ok(left) => no_store(json_ok(
            json!({ "received": received, "left": left }).to_string(),
        )),
        Err(e) => internal(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: &str = "11111111-1111-4111-8111-11111111111A";
    const S: &str = "22222222-2222-4222-8222-222222222222";

    const C: &str = "33333333-3333-4333-8333-333333333333";

    fn row() -> Value {
        json!({"leaseId": L, "secretId": S, "counterId": C, "requests": 1, "estimated": 0, "input": 2, "output": 3, "cacheRead": 4, "cacheWrite": 5})
    }

    #[test]
    fn a_body_is_whole_or_nothing() {
        let got = parse(&json!({"rows": [row()], "x": 1})).unwrap();
        assert_eq!(got[0].lease_id, L.to_ascii_lowercase());
        assert_eq!(got[0].secret_id, S);
        assert_eq!(got[0].counts, [1, 0, 2, 3, 4, 5]);
        for (k, bad) in [
            ("leaseId", json!("nope")),
            ("secretId", Value::Null),
            ("counterId", Value::Null),
            ("counterId", json!(NO_COUNTER)),
            ("requests", json!(-1)),
            ("input", json!(1.5)),
            ("output", json!("3")),
            ("cacheRead", Value::Null),
        ] {
            let mut r = row();
            r[k] = bad;
            assert_eq!(parse(&json!({"rows": [row(), r]})), None, "{k}");
        }
        let mut short = row();
        short.as_object_mut().unwrap().remove("cacheWrite");
        assert_eq!(parse(&json!({ "rows": [short] })), None);
        assert_eq!(parse(&json!({"rows": []})), None);
        assert_eq!(parse(&json!({"rows": vec![row(); ROWS_MAX + 1]})), None);
        assert_eq!(parse(&json!([])), None);
    }

    #[test]
    fn a_huge_count_is_clamped() {
        let mut r = row();
        r["input"] = json!(u64::MAX);
        r["output"] = json!(COUNT_MAX + 1);
        let got = parse(&json!({ "rows": [r] })).unwrap();
        assert_eq!((got[0].counts[2], got[0].counts[3]), (COUNT_MAX, COUNT_MAX));
    }
}
