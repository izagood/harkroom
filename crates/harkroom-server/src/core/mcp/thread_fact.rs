//! 요지판 — 스레드 공용 「에이전트가 확정한 사실」 판(쓰기·뒤집기·읽기). 표는 마이그 254 `thread_fact`.
//!
//! 결정 장부([`super::thread_decision`])는 사람 말의 구간만 싣는다. 에이전트가 낸 결론·측정값은 **조건과 출처**를 붙여 여기에 남긴다.
//! - 한 줄 = 종류(state·measure·conclusion·caution) + 글([`TEXT_MAX`]자) + 조건([`TEXT_MAX`]자) + 출처 글.
//! - 쓰는 길은 `message.report` 의 `facts` 칸 하나다. 출처는 그 **완료 보고 글**이고 서버가 채운다 — 인자로 줄 수 없다.
//!   글이 선 **뒤에** 줄마다 따로 쓴다. 한 줄이 거절돼도 글은 그대로이고 결과의 `facts[i]` 에 `id` 또는 `error` 가 실린다.
//! - measure·conclusion 은 `condition`(무엇을·어디서·어떤 설정으로) 이 필수다. 서버는 빈 칸만 막는다.
//! - 뒤집기: `supersedes` 의 옛 줄(같은 스레드, 아직 안 뒤집힘)에 새 줄 id 를 찍는다. 뒤집힌 줄은 읽기에서 빠진다(행은 남는다).
//! - 읽기([`read_for`])는 스레드 가시성 검사를 부르는 쪽에 맡긴다. 출처 글이 지워졌으면 그 줄은 빠진다. 비밀 꼴은 가려 싣는다.
//! - 쓰기 풀은 [`THREAD_FACT_PRIVILEGES`] 가 다 있을 때만 붙는다(`main.rs`).
use crate::auth::Account;
use crate::core::turn_principal::{self, Side};
use serde_json::{Map, Value, json};
use sqlx::PgPool;

/// 쓰기 역할에 있어야 하는 권한 — homelab GRANT 와 같아야 한다.
pub const THREAD_FACT_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_fact", "SELECT"),
    ("thread_fact", "INSERT"),
    ("thread_fact", "UPDATE"),
];

/// 글·조건 상한(글자) — 마이그 254 의 check 와 같다.
pub const TEXT_MAX: usize = 160;
/// 한 보고에 실을 줄 수.
pub const FACTS_MAX: usize = 8;
/// 한 스레드의 살아 있는(안 뒤집힌) 줄 상한.
pub const ACTIVE_MAX: i64 = 100;
/// 한 번에 뒤집을 수 있는 옛 줄 수.
pub const SUPERSEDES_MAX: usize = 16;

const KINDS: &[&str] = &["state", "measure", "conclusion", "caution"];
/// 조건이 필수인 종류 — 마이그 254 의 check 와 같다.
const NEEDS_CONDITION: &[&str] = &["measure", "conclusion"];

/// 살아 있는 줄 상한을 세기 전에 그 스레드 쓰기를 한 줄로 세운다(거래가 끝나면 풀린다).
const THREAD_LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('thread_fact:' || $1, 0))";

/// 출처 글 — 이 스레드에 선, 지워지지 않은, 쓰는 계정의 글인가.
const SOURCE_SQL: &str = "select 1::int4 from message m \
     where m.id = $1::uuid and coalesce(m.thread_root_id, m.id) = $2::uuid \
       and m.deleted_at is null and m.author_id = $3::uuid";

const ACTIVE_COUNT_SQL: &str = "select count(*)::int8 from thread_fact \
     where thread_root_id = $1::uuid and superseded_by is null";

/// 뒤집을 옛 줄 잠그기 — 같은 스레드의 것만.
const LOCK_OLD_SQL: &str = "select id::text, superseded_by is not null from thread_fact \
     where thread_root_id = $1::uuid and id = any($2::uuid[]) for update";

const OLD_PRINCIPALS_SQL: &str = "select m.principal_account_id::text from thread_fact f \
     join message m on m.id = f.source_message_id where f.thread_root_id = $1::uuid and f.id = any($2::uuid[])";

const INSERT_SQL: &str = "insert into thread_fact (thread_root_id, kind, body, condition, source_message_id, author_id, supersedes) \
     values ($1::uuid, $2, $3, $4, $5::uuid, $6::uuid, $7::uuid[]) returning id::text";

const SUPERSEDE_SQL: &str = "update thread_fact set superseded_by = $2::uuid, superseded_at = now() \
     where id = any($1::uuid[]) and superseded_by is null";

/// 읽기 — 한 스레드의 줄 전부(오래된 것부터).
const LIST_SQL: &str = concat!(
    "select f.id::text, f.kind, f.body, f.condition, f.source_message_id::text, f.author_id::text, \
       f.supersedes::text[], f.superseded_by::text, ",
    crate::iso!("f.created_at"),
    ", (m.deleted_at is not null) \
     from thread_fact f join message m on m.id = f.source_message_id \
     where f.thread_root_id = $1::uuid order by f.created_at, f.id"
);

/// 쓰기 인자 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    pub kind: String,
    pub text: String,
    pub condition: Option<String>,
    pub supersedes: Vec<String>,
}

/// `message.report` 의 `facts` 칸 읽기 — 칸이 없으면 빈 목록. 틀린 꼴은 `Err(거절 답)`(글을 올리지 않는다).
pub fn parse(args: &Value) -> Result<Vec<Fact>, String> {
    let bad = |code: &str, m: &str| super::tools::err(code, m);
    let list = match args.get("facts") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(l)) => l,
        Some(_) => return Err(bad("bad_request", "facts must be an array")),
    };
    if list.len() > FACTS_MAX {
        return Err(bad(
            "bad_request",
            &format!("facts takes at most {FACTS_MAX} entries"),
        ));
    }
    let mut out = Vec::with_capacity(list.len());
    for (i, v) in list.iter().enumerate() {
        let at = format!("facts[{i}]");
        let Some(o) = v.as_object() else {
            return Err(bad("bad_request", &format!("{at} must be an object")));
        };
        match parse_one(o, &at) {
            Ok(f) => out.push(f),
            Err((code, m)) => return Err(bad(code, &m)),
        }
    }
    if !out.is_empty() && args.get("threadRootId").and_then(Value::as_str).is_none() {
        return Err(bad(
            "facts_need_thread",
            "facts 는 스레드 안의 완료 보고에만 붙인다 — threadRootId 를 준다",
        ));
    }
    Ok(out)
}

fn parse_one(o: &Map<String, Value>, at: &str) -> Result<Fact, (&'static str, String)> {
    let bad = |m: &str| ("bad_request", format!("{at}.{m}"));
    let kind = o
        .get("kind")
        .and_then(Value::as_str)
        .filter(|k| KINDS.contains(k))
        .ok_or_else(|| bad("kind must be state|measure|conclusion|caution"))?
        .to_owned();
    let line = |key: &str| -> Result<Option<String>, (&'static str, String)> {
        match o.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    return Ok(None);
                }
                if t.chars().count() > TEXT_MAX {
                    return Err((
                        "fact_too_long",
                        format!("{at}.{key} is at most {TEXT_MAX} characters"),
                    ));
                }
                Ok(Some(t.to_owned()))
            }
            Some(_) => Err(bad(&format!("{key} must be a string"))),
        }
    };
    let text = line("text")?.ok_or_else(|| bad("text is required"))?;
    let condition = line("condition")?;
    if condition.is_none() && NEEDS_CONDITION.contains(&kind.as_str()) {
        return Err((
            "condition_required",
            format!(
                "{at}.condition is required for measure·conclusion — 무엇을·어디서·어떤 설정으로 얻은 값인지 적는다"
            ),
        ));
    }
    let mut supersedes: Vec<String> = Vec::new();
    match o.get("supersedes") {
        None | Some(Value::Null) => {}
        Some(Value::Array(list)) => {
            for v in list {
                let id = v
                    .as_str()
                    .filter(|s| crate::core::channels::is_uuid(s))
                    .ok_or_else(|| bad("supersedes must be uuids"))?
                    .to_ascii_lowercase();
                if !supersedes.contains(&id) {
                    supersedes.push(id);
                }
            }
        }
        Some(_) => return Err(bad("supersedes must be an array")),
    }
    if supersedes.len() > SUPERSEDES_MAX {
        return Err(bad(&format!(
            "supersedes takes at most {SUPERSEDES_MAX} ids"
        )));
    }
    Ok(Fact {
        kind,
        text,
        condition,
        supersedes,
    })
}

/// 쓰기 결과.
#[derive(Debug, Clone)]
pub struct Wrote {
    pub id: String,
    pub superseded: Vec<String>,
}

/// 한 줄 쓰기. `source` 는 방금 선 완료 보고 글 id 다 — 이 스레드의, 쓰는 계정의 글이 아니면 `invalid_source`.
pub async fn write(
    w: &PgPool,
    me: &Account,
    root: &str,
    source: &str,
    f: &Fact,
    side: &Side,
) -> sqlx::Result<Result<Wrote, &'static str>> {
    let mut tx = w.begin().await?;
    sqlx::query(THREAD_LOCK_SQL)
        .bind(root)
        .execute(&mut *tx)
        .await?;
    let src: Option<i32> = sqlx::query_scalar(SOURCE_SQL)
        .bind(source)
        .bind(root)
        .bind(&me.id)
        .fetch_optional(&mut *tx)
        .await?;
    if src.is_none() {
        return Ok(Err("invalid_source"));
    }
    if !f.supersedes.is_empty() {
        let old: Vec<(String, bool)> = sqlx::query_as(LOCK_OLD_SQL)
            .bind(root)
            .bind(&f.supersedes)
            .fetch_all(&mut *tx)
            .await?;
        if old.len() != f.supersedes.len() {
            return Ok(Err("unknown_supersedes"));
        }
        if old.iter().any(|(_, done)| *done) {
            return Ok(Err("already_superseded"));
        }
        if matches!(side, Side::Others(_) | Side::Unknown(_)) {
            // 줄의 주체는 출처 보고 글을 쓴 턴의 시킨 사람이다.
            let who: Vec<Option<String>> = sqlx::query_scalar(OLD_PRINCIPALS_SQL)
                .bind(root)
                .bind(&f.supersedes)
                .fetch_all(&mut *tx)
                .await?;
            if who.len() != f.supersedes.len()
                || !who.iter().all(|p| side.may_replace(p.as_deref()))
            {
                return Ok(Err(turn_principal::CODE));
            }
        }
    }
    let active: i64 = sqlx::query_scalar(ACTIVE_COUNT_SQL)
        .bind(root)
        .fetch_one(&mut *tx)
        .await?;
    if active - f.supersedes.len() as i64 >= ACTIVE_MAX {
        return Ok(Err("too_many"));
    }
    let id: String = sqlx::query_scalar(INSERT_SQL)
        .bind(root)
        .bind(&f.kind)
        .bind(&f.text)
        .bind(f.condition.as_deref())
        .bind(source)
        .bind(&me.id)
        .bind(&f.supersedes)
        .fetch_one(&mut *tx)
        .await?;
    if !f.supersedes.is_empty() {
        sqlx::query(SUPERSEDE_SQL)
            .bind(&f.supersedes)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Ok(Wrote {
        id,
        superseded: f.supersedes.clone(),
    }))
}

/// 방금 선 글의 id — 답 도구 결과의 `message.id`. 거절 답이거나 꼴이 다르면 `None`.
fn posted_id(resp: &str) -> Option<String> {
    let outer: Value = serde_json::from_str(resp).ok()?;
    let inner: Value = serde_json::from_str(outer.pointer("/content/0/text")?.as_str()?).ok()?;
    if inner.get("error").is_some() {
        return None;
    }
    inner
        .pointer("/message/id")?
        .as_str()
        .filter(|s| crate::core::channels::is_uuid(s))
        .map(str::to_ascii_lowercase)
}

/// 완료 보고 글이 선 뒤: 줄마다 쓰고 결과에 `facts` 를 싣는다. 거절 답이면 손대지 않는다.
pub async fn after(
    write_pool: Option<&PgPool>,
    me: &Account,
    root: Option<&str>,
    facts: &[Fact],
    side: &Side,
    resp: String,
) -> String {
    if facts.is_empty() || me.kind != "agent" {
        return resp;
    }
    let (Some(root), Some(source)) = (root, posted_id(&resp)) else {
        return resp;
    };
    let mut out = Vec::with_capacity(facts.len());
    for f in facts {
        out.push(match write_pool {
            None => json!({ "error": { "code": "unavailable" } }),
            Some(w) => match write(w, me, root, &source, f, side).await {
                Ok(Ok(w)) => json!({ "id": w.id, "superseded": w.superseded }),
                Ok(Err(code)) => json!({ "error": { "code": code } }),
                Err(_) => json!({ "error": { "code": "internal" } }),
            },
        });
    }
    let mut add = Map::new();
    add.insert("facts".into(), Value::Array(out));
    super::disposal::merge(resp, add)
}

/// 읽기 한 줄의 재료(LIST_SQL 한 행).
#[derive(Debug, Clone)]
pub struct Row {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub condition: Option<String>,
    pub source: String,
    pub by: String,
    pub supersedes: Vec<String>,
    pub superseded_by: Option<String>,
    pub at: String,
    pub source_deleted: bool,
}

type ListRow = (
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    Vec<String>,
    Option<String>,
    String,
    bool,
);

/// 읽기 결과 — 실을 줄(오래된 것부터)과 빠진 수. 비밀 꼴은 가려 싣는다.
pub fn render(rows: &[Row], include_superseded: bool) -> Value {
    let (mut superseded, mut gone) = (0, 0);
    let mut out = Vec::new();
    for r in rows {
        if r.superseded_by.is_some() && !include_superseded {
            superseded += 1;
            continue;
        }
        if r.source_deleted {
            gone += 1;
            continue;
        }
        let mask = |s: &str| crate::core::secret_mask::mask_secret_shapes(s).into_owned();
        let mut o = Map::new();
        o.insert("id".into(), json!(r.id));
        o.insert("kind".into(), json!(r.kind));
        o.insert("text".into(), json!(mask(&r.text)));
        if let Some(c) = &r.condition {
            o.insert("condition".into(), json!(mask(c)));
        }
        o.insert("sourceMessageId".into(), json!(r.source));
        if !r.supersedes.is_empty() {
            o.insert("supersedes".into(), json!(r.supersedes));
        }
        if let Some(s) = &r.superseded_by {
            o.insert("supersededBy".into(), json!(s));
        }
        o.insert("by".into(), json!(r.by));
        o.insert("at".into(), json!(r.at));
        out.push(Value::Object(o));
    }
    json!({
        "facts": out,
        "omitted": { "superseded": superseded, "sourceDeleted": gone },
    })
}

/// 읽기. 스레드 가시성 검사는 부르는 쪽 몫이다. DB 오류면 `None`.
pub async fn read_for(read: &PgPool, root: &str, include_superseded: bool) -> Option<Value> {
    let own = read_one(read, root, include_superseded).await?;
    // C7 — 이어 온 스레드면 앞 스레드의 살아 있는 줄을 참조로 합친다(같은 채널의 사슬만 — `thread_chain`).
    let mut parents = Vec::new();
    for p in super::thread_chain::ancestors(read, root).await {
        if let Some(v) = read_one(read, &p, false).await {
            parents.push((p, v));
        }
    }
    Some(super::thread_chain::merge(own, "facts", &parents))
}

/// 한 스레드의 읽기(상속 없이).
async fn read_one(read: &PgPool, root: &str, include_superseded: bool) -> Option<Value> {
    let rows: Vec<ListRow> = sqlx::query_as(LIST_SQL)
        .bind(root)
        .fetch_all(read)
        .await
        .ok()?;
    let rows: Vec<Row> = rows
        .into_iter()
        .map(|r| Row {
            id: r.0,
            kind: r.1,
            text: r.2,
            condition: r.3,
            source: r.4,
            by: r.5,
            supersedes: r.6,
            superseded_by: r.7,
            at: r.8,
            source_deleted: r.9,
        })
        .collect();
    Some(render(&rows, include_superseded))
}

#[cfg(test)]
#[path = "thread_fact_tests.rs"]
mod tests;
