//! 머지 판정을 물을 때 오퍼레이터가 본 PR 의 사실을 적는다(333) — 대상 브랜치·바뀐 파일·체크. **적기만** 한다.
//!
//! - `POST /agent/merge-checks` 본문의 `prFacts` 칸에서 읽는다. 판정이 답을 정한 **뒤** 요청 밖에서 적으므로 답·지연에 닿지 않는다.
//! - 칸이 없거나(옛 오퍼레이터) 모양이 틀리면 적지 않는다. 판정은 이 칸을 보지 않으므로 답은 같다.
//! - 값은 오퍼레이터가 말한 것이다. 허락의 근거로 쓰려면 서버가 따로 확인해야 한다.
//! - 살아 있는 그 임대의 것만 적는다. 같은 임대가 같은 PR·head 로 다시 물으면 마지막 것으로 덮는다.
//! - 켜는 곳은 `main.rs` 한 군데([`enable`]) — 쓰기 풀에 [`PRIVILEGES`] 가 다 있을 때만.
use super::merge_approval_peek::{repo_scope, sha256_hex};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::sync::OnceLock;

pub const PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease", "SELECT"),
    ("merge_pr_facts", "SELECT"),
    ("merge_pr_facts", "INSERT"),
    ("merge_pr_facts", "UPDATE"),
];

/// 한 번에 받는 파일·체크 수 — 오퍼레이터가 한 쪽만 읽는 수와 같다.
pub const MAX_ITEMS: usize = 100;
/// 파일 경로·브랜치 이름의 글자 상한.
pub const MAX_NAME: usize = 400;
/// 그 밖의 칸의 글자 상한.
pub const MAX_WORD: usize = 200;

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 기록을 켠다(프로세스에 한 번).
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrFacts {
    pub base_ref: String,
    pub base_sha: String,
    pub files: Value,
    pub files_total: i32,
    pub checks: Value,
    pub checks_total: i32,
}

fn text(v: Option<&Value>, max: usize) -> Option<String> {
    let s = v?.as_str()?;
    (!s.is_empty() && s.chars().count() <= max && !s.contains('\0')).then(|| s.to_owned())
}

/// 항목마다 아는 칸만 옮긴다. `need` 는 꼭 있어야 하는 칸, `maybe` 는 없거나 null 이어도 되는 칸이다.
fn items(v: Option<&Value>, need: &[(&str, usize)], maybe: &[&str]) -> Option<Vec<Value>> {
    let a = v?.as_array()?;
    if a.len() > MAX_ITEMS {
        return None;
    }
    a.iter()
        .map(|x| {
            let o = x.as_object()?;
            let mut out = Map::new();
            for (k, max) in need {
                out.insert((*k).into(), json!(text(o.get(*k), *max)?));
            }
            for k in maybe {
                let kept = match o.get(*k) {
                    None | Some(Value::Null) => Value::Null,
                    v => json!(text(v, MAX_WORD)?),
                };
                out.insert((*k).into(), kept);
            }
            Some(Value::Object(out))
        })
        .collect()
}

/// 전체 수 — 담은 수보다 적으면 모양이 틀린 것이다.
fn total(v: Option<&Value>, held: usize) -> Option<i32> {
    let n = i32::try_from(v?.as_i64()?).ok()?;
    (usize::try_from(n).ok()? >= held).then_some(n)
}

/// 본문의 `prFacts`. 하나라도 틀리면 통째로 버린다 — 반쯤 읽은 것을 다 읽은 것처럼 적지 않는다.
pub fn parse(o: &Value) -> Option<PrFacts> {
    let f = o.get("prFacts")?.as_object()?;
    let base_sha = f
        .get("baseSha")?
        .as_str()
        .filter(|h| h.len() == 40 && h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')))?;
    let files = items(
        f.get("files"),
        &[("path", MAX_NAME), ("change", MAX_WORD)],
        &[],
    )?;
    let checks = items(
        f.get("checks"),
        &[("kind", MAX_WORD), ("name", MAX_WORD)],
        &[
            "workflow",
            "app",
            "event",
            "status",
            "conclusion",
            "startedAt",
        ],
    )?;
    Some(PrFacts {
        base_ref: text(f.get("baseRef"), MAX_NAME)?,
        base_sha: base_sha.to_owned(),
        files_total: total(f.get("filesTotal"), files.len())?,
        files: Value::Array(files),
        checks_total: total(f.get("checksTotal"), checks.len())?,
        checks: Value::Array(checks),
    })
}

/// 살아 있는 임대(`$1`·토큰 해시 `$2`·에이전트 `$3`·오퍼레이터 `$4`)의 것만 적는다.
const UPSERT_SQL: &str = "insert into merge_pr_facts \
        (lease_id, agent_account_id, operator_id, scope, pr_number, head_sha, base_ref, base_sha, \
         files, files_total, checks, checks_total, allowed) \
     select l.id, l.agent_id, l.operator_id, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14 \
       from secret_turn_lease l \
      where l.id = $1::uuid and l.token_hash = $2 and l.agent_id = $3::uuid and l.operator_id = $4::uuid \
        and l.expires_at > now() and l.ended_at is null \
     on conflict (lease_id, scope, pr_number, head_sha) do update set \
        base_ref = excluded.base_ref, base_sha = excluded.base_sha, files = excluded.files, \
        files_total = excluded.files_total, checks = excluded.checks, checks_total = excluded.checks_total, \
        allowed = excluded.allowed, seen_at = now()";

/// 한 줄 적는다. 적었으면 `true`. `o` 는 `merge_checks::shape_ok` 를 지난 본문이다.
pub async fn record(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    o: &Value,
    allowed: bool,
) -> sqlx::Result<bool> {
    let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default();
    let number = o.get("number").and_then(Value::as_f64).map(|n| n as i64);
    let (Some(f), Some(scope), Some(number)) = (parse(o), repo_scope(s("repo")), number) else {
        return Ok(false);
    };
    let done = sqlx::query(UPSERT_SQL)
        .bind(s("leaseId"))
        .bind(sha256_hex(s("token")))
        .bind(agent)
        .bind(operator)
        .bind(scope)
        .bind(number)
        .bind(s("headSha"))
        .bind(&f.base_ref)
        .bind(&f.base_sha)
        .bind(&f.files)
        .bind(f.files_total)
        .bind(&f.checks)
        .bind(f.checks_total)
        .bind(allowed)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() == 1)
}

/// 판정이 답을 정한 뒤 부른다 — 기다리지 않는다. 꺼져 있거나 칸이 없으면 아무것도 하지 않는다.
pub fn note(agent: &str, operator: &str, o: &Value, allowed: bool) {
    let Some(pool) = POOL.get() else { return };
    if o.get("prFacts").is_none() {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let (agent, operator, o) = (agent.to_owned(), operator.to_owned(), o.clone());
    rt.spawn(async move {
        if let Err(e) = record(pool, &agent, &operator, &o, allowed).await {
            eprintln!(
                "merge pr facts not recorded ({})",
                crate::db_trace::kind(&e)
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> Value {
        json!({"prFacts": {
            "baseRef": "main", "baseSha": "b".repeat(40),
            "files": [{"path": "src/a.rs", "change": "MODIFIED", "extra": 1}], "filesTotal": 1,
            "checks": [{"kind": "run", "name": "ci", "workflow": "CI", "app": null, "conclusion": "SUCCESS"}],
            "checksTotal": 3,
        }})
    }

    #[test]
    fn known_fields_are_kept_and_the_totals_show_what_is_missing() {
        let f = parse(&good()).unwrap();
        assert_eq!(f.files, json!([{"path": "src/a.rs", "change": "MODIFIED"}]));
        assert_eq!((f.files_total, f.checks_total), (1, 3));
        assert_eq!(f.checks[0]["app"], Value::Null);
        assert_eq!(f.checks[0]["status"], Value::Null);
    }

    #[test]
    fn a_half_readable_report_is_dropped_whole() {
        let many: Vec<Value> = (0..=MAX_ITEMS)
            .map(|i| json!({"path": format!("f{i}"), "change": "ADDED"}))
            .collect();
        for (k, v) in [
            ("baseRef", json!("")),
            ("baseRef", json!("a\0b")),
            ("baseSha", json!("main")),
            ("files", json!("x")),
            ("files", json!([{"path": "a"}])),
            (
                "files",
                json!([{"path": "a".repeat(MAX_NAME + 1), "change": "ADDED"}]),
            ),
            ("files", json!(many)),
            ("filesTotal", json!(0)),
            ("filesTotal", json!(-1)),
            ("filesTotal", json!(1e12)),
            ("checks", json!([{"name": "ci"}])),
            ("checks", json!([{"kind": "run", "name": "ci", "app": 1}])),
            ("checksTotal", Value::Null),
        ] {
            let mut o = good();
            o["prFacts"][k] = v.clone();
            assert_eq!(parse(&o), None, "{k} {v}");
        }
        assert_eq!(parse(&json!({})), None);
        assert_eq!(parse(&json!({"prFacts": 1})), None);
    }
}
