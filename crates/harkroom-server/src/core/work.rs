//! 작업 판(B1) — `work`(작업 행)·`work_event`(사건 이력) 표(마이그레이션 177)의 쓰기·읽기.
//!
//! - 상태의 정본은 `work` 행이다. `work_event` 는 이력일 뿐이고 추가만 한다.
//! - 뿌리 작업은 `parent_id` 가 비고 `root_id = id`. 하위 작업은 부모 행에서 채널·스레드·뿌리·원장 칸(위임장·원인 사람)을
//!   **같은 문장에서** 복사한다 — 부르는 쪽이 넘긴 값으로 뿌리를 바꿀 수 없다.
//! - 예외: 위임이 낳은 작업(`delegation_id`)의 위임장·원인 사람은 부모가 아니라 **그 위임 글의 행**에서 같은 문장으로 읽는다.
//! - 쓰기는 아직 어떤 운영 경로에서도 불리지 않는다. 뒤 단계(글→작업 라우팅·위임·깨움·원장)가 쓴다.
//!   읽기 줄 `GET /threads/{rootId}/work` 만 붙는다([`routes`] — 읽기 풀에 [`WORK_READ_PRIVILEGES`] 가 있을 때).
//! - 조회 [`tree`] 는 한 스레드의 작업 나무를 돌려준다. 채널 가시성은 다른 스레드 읽기와 같은 판정([`channel_visible`])이다.
//! - 비용(V9a, 스위치 `HARKROOM_WORK_COST` — 기본 꺼짐): 켜져 있으면 나무의 행마다 그 작업의 턴이 쓴 토큰·턴 시간 합(`cost`)을,
//!   뿌리 행에는 나무 전체의 합(`treeCost`)을 붙인다([`COST_SQL`]·[`attach_costs`]). **보여 주기만 한다** — 이 수로 멈추거나
//!   거절하는 곳은 없다. 토큰 수는 러너가 턴 끝에 말한 값이다(측정 `turn.tokens`). 못 읽으면 칸 없이 나무만 답한다.
use super::msg_read::channel_visible;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_ok};
use axum::extract::{Path, RawQuery, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 쓰기 역할에 줄 권한 — 이 모듈의 문장이 닿는 표 전부. `work_event` 에는 update·delete 를 주지 않는다(추가만).
pub const WORK_PRIVILEGES: &[(&str, &str)] = &[
    ("work", "SELECT"),
    ("work", "INSERT"),
    ("work", "UPDATE"),
    ("work_event", "SELECT"),
    ("work_event", "INSERT"),
];
/// 읽기 줄(`GET /threads/{rootId}/work`)이 읽기 풀에서 필요한 권한. `channel_member` 는 가시성 술어가 읽는다.
/// 없으면 `main.rs` 가 그 줄을 붙이지 않는다.
pub const WORK_READ_PRIVILEGES: &[(&str, &str)] = &[
    ("message", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("work", "SELECT"),
    ("work_event", "SELECT"),
];
pub const WORK_SEQUENCE_PRIVILEGES: &[(&str, &str)] = &[("work_event_id_seq", "USAGE")];

/// `work.state` 의 값(마이그레이션 177 의 check 와 같다).
pub const STATES: &[&str] = &["open", "running", "waiting", "done", "failed", "canceled"];

/// 끝난 상태인가 — 끝난 작업은 `closed_at` 이 찬다.
pub fn is_closed(state: &str) -> bool {
    matches!(state, "done" | "failed" | "canceled")
}

/// 한 스레드에서 한 번에 읽는 작업 행 상한.
pub const TREE_MAX: i64 = 500;

/// 비용 칸(V9a)이 읽기 풀에서 더 필요한 권한. 없으면 `main.rs` 가 켜지 않는다 — 작업 읽기 줄은 그대로 붙는다.
pub const WORK_COST_READ_PRIVILEGES: &[(&str, &str)] = &[("measure_event", "SELECT")];

static COST_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 기동 때 [`WORK_COST_READ_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable_cost() {
    COST_READY.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// 스위치 글자(순수) — `on` 일 때만 켬.
pub fn parse_cost_switch(raw: &str) -> bool {
    raw.trim().eq_ignore_ascii_case("on")
}

/// 그 담당의 작업 행에 비용 칸을 싣는가와, 그 값이 시험 범위 줄에서 왔는가 — 권한이 확인됐고 스위치가 `on` 일 때 켬이다.
/// 주체는 **작업의 담당**(`work.assignee_account_id`)이다: 이 길을 읽는 것은 사람의 화면이라, 읽는 이로 가르면 시험 계정(에이전트)의
/// 시험이 영영 서지 않는다. 보는 이의 권한(채널 가시성)은 이 값과 상관없이 앞에서 본다.
pub fn cost_for(assignee: Option<&str>) -> (bool, bool) {
    if !COST_READY.load(std::sync::atomic::Ordering::Relaxed) {
        return (false, false);
    }
    let r = super::switches::read_traced(&super::switches::WORK_COST, assignee);
    (parse_cost_switch(r.value), r.trial)
}

/// 시험 값으로 비용을 읽은 한 건(V9a) — 시험 값이 닿은 작업 행에만, (스레드, 담당, 갈래)마다 1분에 한 번. `account_id` 는 작업의 담당,
/// `detail.outcome` 은 `attached`(비용 칸이 실린 행이 있다)·`bare`(읽기는 됐고 토큰 줄이 없는 행이라 칸이 없다)·`failed`(못 읽어
/// 칸 없이 답했다), `value` 는 그 갈래의 행 수. 시험이 없으면 남지 않는다.
pub const KIND_WORK_COST_READ: &str = "work.cost_read";

/// 비용을 붙인 뒤의 행들 → 시험 측정 줄(순수). `switch` 는 담당 → (켬, 시험 값인가), `read_ok` 는 비용 읽기가 됐는가.
pub fn cost_read_events(
    rows: &[Value],
    thread_root_id: &str,
    read_ok: bool,
    switch: impl Fn(Option<&str>) -> (bool, bool),
) -> Vec<super::measure::Event> {
    let mut seen: std::collections::BTreeMap<(String, &'static str), i64> =
        std::collections::BTreeMap::new();
    for r in rows {
        let Some(assignee) = r["assigneeId"].as_str() else {
            continue;
        };
        if switch(Some(assignee)) != (true, true) {
            continue;
        }
        let outcome = if !read_ok {
            "failed"
        } else if r.get("cost").is_some() {
            "attached"
        } else {
            "bare"
        };
        *seen.entry((assignee.to_owned(), outcome)).or_default() += 1;
    }
    seen.into_iter()
        .map(|((assignee, outcome), n)| super::measure::Event {
            kind: KIND_WORK_COST_READ,
            account_id: Some(assignee),
            thread_root_id: Some(thread_root_id.to_owned()),
            value: Some(n),
            detail: Some(json!({ "outcome": outcome, super::switch_trial::TRIAL_MARK: true })),
            ..Default::default()
        })
        .collect()
}

/// 스위치가 닿지 않는 담당의 행에서 비용 칸을 걷는다(순수) — 합은 나무 전체로 센 뒤라, 남은 칸의 수는 전체를 켰을 때와 같다.
pub fn strip_costs(rows: &mut [Value], switch: impl Fn(Option<&str>) -> (bool, bool)) {
    for r in rows.iter_mut() {
        if switch(r["assigneeId"].as_str()).0 {
            continue;
        }
        if let Some(o) = r.as_object_mut() {
            o.remove("cost");
            o.remove("treeCost");
        }
    }
}

/// 한 스레드의 작업별 비용 — `$1` 스레드 뿌리. 작업마다 한 줄: 작업 id, 토큰 줄이 있는 턴 수, input·output·cacheRead·cacheWrite 합,
/// 턴 시간 합(ms). 토큰 줄이 하나도 없는 작업은 줄이 없다.
///
/// - 턴 → 작업: 턴 끝 판정 사건(`turn.judged`)의 `payload.leaseId`. 임대 하나는 한 작업에만 센다(가장 먼저 적힌 사건).
/// - 턴 → 토큰: 측정 `turn.tokens` 가운데 그 임대 id 를 단 줄. **임대 하나에 한 줄만** 센다(가장 먼저 적힌 줄) — 같은 임대로 줄을
///   여러 번 보내도 합이 불지 않는다(`key_budget::USAGE_SQL` 과 같은 약속). 그 줄의 스레드 칸은 서버가 임대에서 읽어 붙인 값이라
///   (`measure::tag_turn_tokens` — 임대가 그 계정 것일 때만) 남의 임대 id 를 적어 보낸 줄은 걸리지 않는다.
/// - 수가 아닌 칸은 0 으로 센다.
/// - 토큰 줄은 **이 스레드 것을 한 번** 읽는다(임대마다 다시 훑지 않는다) — 부분 색인 `measure_event_turn_tokens_thread_idx`
///   (마이그레이션 261)가 그 물음의 색인이다. 문장 시한은 [`COST_STATEMENT_TIMEOUT_MS`].
pub const COST_SQL: &str = "select j.work_id::text, count(*)::int8, \
       coalesce(sum(t.input), 0)::int8, coalesce(sum(t.output), 0)::int8, \
       coalesce(sum(t.cache_read), 0)::int8, coalesce(sum(t.cache_write), 0)::int8, \
       coalesce(sum(t.duration_ms), 0)::int8 \
  from (select distinct on (e.payload->>'leaseId') e.work_id, e.payload->>'leaseId' as lease \
          from work_event e join work w on w.id = e.work_id \
         where w.thread_root_id = $1::uuid and e.kind = 'turn.judged' and e.payload->>'leaseId' is not null \
         order by e.payload->>'leaseId', e.id) j \
  join (select distinct on (m.detail->>'turnLeaseId') m.detail->>'turnLeaseId' as lease, \
            case when jsonb_typeof(m.detail->'input') = 'number' then (m.detail->>'input')::numeric else 0 end as input, \
            case when jsonb_typeof(m.detail->'output') = 'number' then (m.detail->>'output')::numeric else 0 end as output, \
            case when jsonb_typeof(m.detail->'cacheRead') = 'number' then (m.detail->>'cacheRead')::numeric else 0 end as cache_read, \
            case when jsonb_typeof(m.detail->'cacheWrite') = 'number' then (m.detail->>'cacheWrite')::numeric else 0 end as cache_write, \
            case when jsonb_typeof(m.detail->'durationMs') = 'number' then (m.detail->>'durationMs')::numeric else 0 end as duration_ms \
          from measure_event m \
         where m.kind = 'turn.tokens' and m.thread_root_id = $1::uuid and m.detail->>'turnLeaseId' is not null \
         order by m.detail->>'turnLeaseId', m.created_at, m.id) t on t.lease = j.lease \
 group by j.work_id";

/// 시험 측정 줄([`KIND_WORK_COST_READ`])의 되풀이 간격.
pub const COST_READ_NOTE_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// 비용 문장 하나의 시한(`statement_timeout`, 트랜잭션 범위). 넘기면 DB 가 문장을 끊고 비용 칸 없이 답한다 — 느린 읽기가
/// 읽기 풀의 연결을 오래 쥐지 않는다.
pub const COST_STATEMENT_TIMEOUT_MS: u64 = 2_000;
/// 비용 트랜잭션 머리에서 거는 설정. `set_config(…, true)` 는 `set local` 과 같다(그 트랜잭션에만 걸리고 연결이 풀로 돌아갈 때
/// 남지 않는다). 값이 상수와 같은지는 시험이 본다.
pub const COST_TX_SETUP: &str = "select set_config('statement_timeout', '2000', true)";

/// 작업 하나(또는 나무 하나)의 비용 합.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Cost {
    /// 토큰 줄이 있는 턴 수.
    pub turns: i64,
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub duration_ms: i64,
}

impl Cost {
    fn add(&mut self, o: &Cost) {
        self.turns = self.turns.saturating_add(o.turns);
        self.input = self.input.saturating_add(o.input);
        self.output = self.output.saturating_add(o.output);
        self.cache_read = self.cache_read.saturating_add(o.cache_read);
        self.cache_write = self.cache_write.saturating_add(o.cache_write);
        self.duration_ms = self.duration_ms.saturating_add(o.duration_ms);
    }

    /// 답에 싣는 꼴. `weighted` 는 가중 토큰(`key_budget::WEIGHTS` 의 고정 비율 — 단가가 아니다).
    pub fn to_json(&self) -> Value {
        json!({
            "turns": self.turns,
            "input": self.input, "output": self.output,
            "cacheRead": self.cache_read, "cacheWrite": self.cache_write,
            "weighted": super::key_budget::weighted(self.input, self.output, self.cache_write, self.cache_read) / 100,
            "durationMs": self.duration_ms,
        })
    }
}

/// 납작한 행 목록에 비용을 붙인다(순수) — 토큰 줄이 있는 작업 행에 `cost`, 뿌리 행(`id == rootId`)에 그 나무 전체의 합 `treeCost`.
/// 나무 합은 **거르기 전** 목록으로 센다(상태 거르개가 합을 바꾸지 않는다). 합이 없는 뿌리에는 칸을 달지 않는다.
pub fn attach_costs(rows: &mut [Value], costs: &std::collections::HashMap<String, Cost>) {
    let mut by_root: std::collections::HashMap<String, Cost> = std::collections::HashMap::new();
    for r in rows.iter() {
        let (Some(id), Some(root)) = (r["id"].as_str(), r["rootId"].as_str()) else {
            continue;
        };
        if let Some(c) = costs.get(id) {
            by_root.entry(root.to_owned()).or_default().add(c);
        }
    }
    for r in rows.iter_mut() {
        let Some(id) = r["id"].as_str().map(str::to_owned) else {
            continue;
        };
        let is_root = r["rootId"].as_str() == Some(id.as_str());
        let Some(o) = r.as_object_mut() else { continue };
        if let Some(c) = costs.get(&id) {
            o.insert("cost".into(), c.to_json());
        }
        if is_root && let Some(c) = by_root.get(&id) {
            o.insert("treeCost".into(), c.to_json());
        }
    }
}

/// [`COST_SQL`] 을 읽는다. 못 읽으면 `None`(로그 한 줄) — 나무 읽기는 비용 칸 없이 그대로 답한다.
pub async fn costs(
    pool: &PgPool,
    thread_root_id: &str,
) -> Option<std::collections::HashMap<String, Cost>> {
    type Row = (String, i64, i64, i64, i64, i64, i64);
    let read = async {
        let mut tx = pool.begin().await?;
        sqlx::query(COST_TX_SETUP).execute(&mut *tx).await?;
        let rows = sqlx::query_as::<_, Row>(COST_SQL)
            .bind(thread_root_id)
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(rows)
    };
    match read.await {
        Ok(rows) => Some(
            rows.into_iter()
                .map(
                    |(id, turns, input, output, cache_read, cache_write, duration_ms)| {
                        (
                            id,
                            Cost {
                                turns,
                                input,
                                output,
                                cache_read,
                                cache_write,
                                duration_ms,
                            },
                        )
                    },
                )
                .collect(),
        ),
        Err(e) => {
            eprintln!(
                "front: work cost skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            None
        }
    }
}

/// 새 작업 하나에 적을 값. 하위 작업(`parent_id` 있음)이면 채널·스레드·뿌리·위임장·원인 사람은 부모 행 값이 이긴다.
/// 위임이 낳은 작업(`delegation_id` 있음)의 위임장·원인 사람은 그 위임 글의 행에서 읽는다(넘긴 값·부모 값 모두 쓰지 않는다).
#[derive(Debug, Default, Clone)]
pub struct NewWork<'a> {
    pub channel_id: &'a str,
    pub thread_root_id: &'a str,
    pub parent_id: Option<&'a str>,
    pub created_by_work_id: Option<&'a str>,
    pub source_message_id: Option<&'a str>,
    pub assignee_account_id: Option<&'a str>,
    pub requester_account_id: Option<&'a str>,
    pub cause_account_id: Option<&'a str>,
    pub mandate_id: Option<&'a str>,
    pub pool: Option<&'a str>,
    pub title: &'a str,
    pub body: &'a str,
    pub paths: &'a [String],
    pub after_work_id: Option<&'a str>,
    pub due_at_iso: Option<&'a str>,
    /// 이 작업을 낳은 위임(`team_delegation.id`, 마이그레이션 182). 있으면 (위임, 담당)마다 한 줄만 선다 — 겹치면 `Ok(None)`.
    pub delegation_id: Option<&'a str>,
}

/// 작업 한 줄을 넣는 문장을 짓는다 — `$cause`·`$mandate` 는 원인 사람·위임장 칸의 식, `$from` 은 `from` 절이다.
macro_rules! insert_sql {
    ($cause:literal, $mandate:literal, $from:literal) => {
        concat!(
            "with n as (select gen_random_uuid() as id) \
     insert into work (id, parent_id, root_id, channel_id, thread_root_id, created_by_work_id, source_message_id, \
       assignee_account_id, requester_account_id, cause_account_id, mandate_id, pool, title, body, paths, after_work_id, due_at, delegation_id) \
     select n.id, p.id, coalesce(p.root_id, n.id), coalesce(p.channel_id, $1::uuid), coalesce(p.thread_root_id, $2::uuid), \
       $3::uuid, $4::uuid, $5::uuid, $6::uuid, ",
            $cause,
            ", ",
            $mandate,
            ", $9, $10, $11, $12::text[], $13::uuid, $14::timestamptz, $16::uuid from ",
            $from,
            " where $15::uuid is null or p.id is not null \
     on conflict do nothing \
     returning id::text"
        )
    };
}

/// `$15` 가 비면 뿌리 작업(`root_id = id`), 있으면 하위 작업 — 채널·스레드·뿌리·위임장·원인 사람을 부모 행에서 복사한다.
/// 부모를 적었는데 그 행이 없으면 0줄이다. `$16`(위임 id)이 있고 같은 (위임, 담당) 행이 이미 있으면 역시 0줄이다(182 의 부분 유일 인덱스).
const INSERT_SQL: &str = insert_sql!(
    "case when p.id is null then $7::uuid else p.cause_account_id end",
    "case when p.id is null then $8::uuid else p.mandate_id end",
    "n left join work p on p.id = $15::uuid"
);

/// 위임이 낳은 작업(`$16` 있음)의 문장 — 원인 사람·위임장을 부모 작업에서 물려받지 않고 **그 위임 글의 행**
/// (`message.principal_account_id`·`mandate_id`)에서 같은 문장으로 읽는다. 부르는 쪽이 넘긴 `$7`·`$8` 은 쓰이지 않는다 —
/// 위임 행이 없는 갈래(`d.id is null`)는 `delegation_id` FK 가 막아 행이 서지 않는다(매개변수 형만 정해 준다).
/// 위임 글에 원인 사람이 없으면 작업 행도 빈다. `team_delegation`·`message` 읽기 권한이 든다(위임 그림자만 이 문장을 쓴다).
const INSERT_DELEGATED_SQL: &str = insert_sql!(
    "case when d.id is null then $7::uuid else dm.principal_account_id end",
    "case when d.id is null then $8::uuid else dm.mandate_id end",
    "n left join work p on p.id = $15::uuid \
       left join team_delegation d on d.id = $16::uuid \
       left join message dm on dm.id = d.message_id"
);

const INSERT_EVENT_SQL: &str = "insert into work_event (work_id, kind, actor_account_id, payload) \
     values ($1::uuid, $2, $3::uuid, $4::jsonb) returning id";

/// 작업 하나를 만들고 `created` 사건을 같은 트랜잭션에 남긴다. 하위 작업인데 부모 행이 없으면 `Ok(None)`.
/// 같은 (위임, 담당) 작업이 이미 있어도 `Ok(None)`(아무것도 적지 않는다).
pub async fn create(
    pool: &PgPool,
    w: &NewWork<'_>,
    actor: Option<&str>,
) -> sqlx::Result<Option<String>> {
    let mut tx = pool.begin().await?;
    let id = create_on(&mut tx, w, actor).await?;
    tx.commit().await?;
    Ok(id)
}

/// [`create`] 의 몸통 — 부르는 쪽의 트랜잭션 안에서 작업 행과 `created` 사건을 쓴다(커밋은 부르는 쪽 몫).
pub async fn create_on(
    conn: &mut sqlx::PgConnection,
    w: &NewWork<'_>,
    actor: Option<&str>,
) -> sqlx::Result<Option<String>> {
    let sql = if w.delegation_id.is_some() {
        INSERT_DELEGATED_SQL
    } else {
        INSERT_SQL
    };
    let q = sqlx::query_scalar::<_, String>(sql)
        .bind(w.channel_id)
        .bind(w.thread_root_id)
        .bind(w.created_by_work_id)
        .bind(w.source_message_id)
        .bind(w.assignee_account_id)
        .bind(w.requester_account_id)
        .bind(w.cause_account_id)
        .bind(w.mandate_id)
        .bind(w.pool)
        .bind(w.title)
        .bind(w.body)
        .bind(w.paths)
        .bind(w.after_work_id)
        .bind(w.due_at_iso)
        .bind(w.parent_id)
        .bind(w.delegation_id);
    let Some(id) = q.fetch_optional(&mut *conn).await? else {
        return Ok(None);
    };
    let payload = json!({ "parentId": w.parent_id, "assigneeId": w.assignee_account_id });
    append_event_on(conn, &id, "created", actor, &payload).await?;
    Ok(Some(id))
}

/// 사건 한 줄을 덧붙인다(추가만). 사건 id 를 돌려준다. 작업 행이 없으면 FK 오류다.
pub async fn append_event(
    pool: &PgPool,
    work_id: &str,
    kind: &str,
    actor: Option<&str>,
    payload: &Value,
) -> sqlx::Result<i64> {
    let mut conn = pool.acquire().await?;
    append_event_on(&mut conn, work_id, kind, actor, payload).await
}

/// [`append_event`] 를 부르는 쪽의 연결(트랜잭션)에서 — 앞선 쓰기와 함께 서거나 함께 없다.
pub async fn append_event_on(
    conn: &mut sqlx::PgConnection,
    work_id: &str,
    kind: &str,
    actor: Option<&str>,
    payload: &Value,
) -> sqlx::Result<i64> {
    sqlx::query_scalar(INSERT_EVENT_SQL)
        .bind(work_id)
        .bind(kind)
        .bind(actor)
        .bind(payload.to_string())
        .fetch_one(conn)
        .await
}

/// 상태를 바꾸고 `state` 사건을 같은 트랜잭션에 남긴다. 모르는 상태·없는 작업·같은 상태면 `Ok(false)`(사건도 남기지 않는다).
pub async fn set_state(
    pool: &PgPool,
    work_id: &str,
    state: &str,
    actor: Option<&str>,
) -> sqlx::Result<bool> {
    if !STATES.contains(&state) {
        return Ok(false);
    }
    let mut tx = pool.begin().await?;
    let changed = set_state_on(&mut tx, work_id, state, actor).await?;
    tx.commit().await?;
    Ok(changed)
}

/// [`set_state`] 의 몸통 — 부르는 쪽의 트랜잭션 안에서 상태와 `state` 사건을 쓴다(커밋은 부르는 쪽 몫, CL-9 N5).
pub async fn set_state_on(
    tx: &mut sqlx::PgConnection,
    work_id: &str,
    state: &str,
    actor: Option<&str>,
) -> sqlx::Result<bool> {
    if !STATES.contains(&state) {
        return Ok(false);
    }
    // 앞 상태는 잠근 행에서 읽는다 — 두 쓰기가 겹쳐도 사건의 `from` 이 실제 앞 상태다.
    let from: Option<String> =
        sqlx::query_scalar("select state from work where id = $1::uuid for update")
            .bind(work_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(from) = from.filter(|f| f != state) else {
        return Ok(false);
    };
    sqlx::query(
        "update work set state = $2, updated_at = now(), \
           closed_at = case when $3 then now() else null end where id = $1::uuid",
    )
    .bind(work_id)
    .bind(state)
    .bind(is_closed(state))
    .execute(&mut *tx)
    .await?;
    sqlx::query_scalar::<_, i64>(INSERT_EVENT_SQL)
        .bind(work_id)
        .bind("state")
        .bind(actor)
        .bind(json!({ "from": from, "to": state }).to_string())
        .fetch_one(&mut *tx)
        .await?;
    Ok(true)
}

/// 한 스레드의 작업 행 전부(만든 순) + 행마다 마지막 사건·사건 수. JSON 배열 글자로 받는다.
const TREE_SQL: &str = "select coalesce(json_agg(t order by t.\"createdAt\", t.id), '[]'::json)::text from ( \
     select w.id::text as id, w.parent_id::text as \"parentId\", w.root_id::text as \"rootId\", \
       w.channel_id::text as \"channelId\", w.thread_root_id::text as \"threadRootId\", \
       w.created_by_work_id::text as \"createdByWorkId\", w.source_message_id::text as \"sourceMessageId\", \
       w.assignee_account_id::text as \"assigneeId\", w.requester_account_id::text as \"requesterId\", \
       w.pool, w.title, w.paths, w.after_work_id::text as \"afterWorkId\", w.state, \
       to_char(w.due_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') as \"dueAt\", \
       to_char(w.created_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') as \"createdAt\", \
       to_char(w.updated_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') as \"updatedAt\", \
       to_char(w.closed_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') as \"closedAt\", \
       (select count(*) from work_event e where e.work_id = w.id) as \"eventCount\", \
       (select json_build_object('kind', e.kind, 'actorId', e.actor_account_id::text, 'payload', e.payload, \
          'at', to_char(e.created_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')) \
          from work_event e where e.work_id = w.id order by e.id desc limit 1) as \"lastEvent\" \
       from work w where w.thread_root_id = $1::uuid \
      order by w.created_at, w.id limit $2) t";

/// 납작한 행 목록을 나무로 엮는다 — 뿌리(부모가 없거나 부모가 목록에 없는 행)마다 `children` 을 달고, 행마다
/// `openChildren`(안 끝난 바로 아래 작업 수 — 「기다리는 까닭」의 재료)을 붙인다. 순서는 받은 순서(만든 순) 그대로다.
/// 부모 고리가 있어도(표의 check 는 자기 자신만 막는다) 끝난다 — 한 행은 한 번만 놓인다.
pub fn build_tree(rows: Vec<Value>) -> Vec<Value> {
    build_tree_filtered(rows, None)
}

/// [`build_tree`] 에 상태 거르개를 얹은 것. `keep` 이 있으면 그 상태의 행만 남긴다 — 걸러진 부모의 자식은 뿌리 자리로 올라온다.
/// `openChildren` 은 **거르기 전** 목록으로 센다(거르개가 「기다리는 까닭」의 수를 바꾸지 않는다).
pub fn build_tree_filtered(rows: Vec<Value>, keep: Option<&[&str]>) -> Vec<Value> {
    let mut open_of: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for r in &rows {
        if let Some(p) = r["parentId"].as_str()
            && !is_closed(r["state"].as_str().unwrap_or(""))
        {
            *open_of.entry(p.to_owned()).or_default() += 1;
        }
    }
    let rows: Vec<Value> = match keep {
        Some(k) => rows
            .into_iter()
            .filter(|r| k.contains(&r["state"].as_str().unwrap_or("")))
            .collect(),
        None => rows,
    };
    let ids: std::collections::HashSet<String> = rows
        .iter()
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect();
    let mut kids: std::collections::HashMap<String, Vec<Value>> = std::collections::HashMap::new();
    let mut roots = Vec::new();
    for r in rows {
        match r["parentId"].as_str().filter(|p| ids.contains(*p)) {
            Some(p) => kids.entry(p.to_owned()).or_default().push(r),
            None => roots.push(r),
        }
    }
    fn attach(
        mut node: Value,
        kids: &mut std::collections::HashMap<String, Vec<Value>>,
        open_of: &std::collections::HashMap<String, usize>,
        depth: usize,
    ) -> Value {
        let mine = node["id"]
            .as_str()
            .and_then(|id| kids.remove(id))
            .unwrap_or_default();
        let open = node["id"]
            .as_str()
            .and_then(|id| open_of.get(id).copied())
            .unwrap_or(0);
        // 깊이 상한 — 재귀가 스택을 넘지 않게. 넘는 가지는 잘라 낸다(행 수 상한이 TREE_MAX 라 실제로는 닿지 않는다).
        let children: Vec<Value> = if depth >= 64 {
            Vec::new()
        } else {
            mine.into_iter()
                .map(|c| attach(c, kids, open_of, depth + 1))
                .collect()
        };
        if let Some(o) = node.as_object_mut() {
            o.insert("openChildren".into(), json!(open));
            o.insert("children".into(), Value::Array(children));
        }
        node
    }
    roots
        .into_iter()
        .map(|r| attach(r, &mut kids, &open_of, 0))
        .collect()
}

/// [`tree`] 의 답.
#[derive(Debug)]
pub enum Tree {
    /// 스레드 뿌리 글이 없다(지워졌거나 뿌리가 아닌 글).
    NotFound,
    /// 보는 계정이 그 채널을 볼 수 없다.
    Forbidden,
    /// `{ threadRootId, channelId, works: [...] }`.
    Ok(Value),
}

/// `work.tree` — 한 스레드의 작업 나무. 다른 스레드 읽기와 같은 채널 가시성 판정을 거친다.
pub async fn tree(pool: &PgPool, me: &str, thread_root_id: &str) -> sqlx::Result<Tree> {
    tree_filtered(pool, me, thread_root_id, None).await
}

/// [`tree`] 에 상태 거르개를 얹은 것 — `states` 가 있으면 그 상태의 작업만 싣는다([`build_tree_filtered`]).
pub async fn tree_filtered(
    pool: &PgPool,
    me: &str,
    thread_root_id: &str,
    states: Option<&[&str]>,
) -> sqlx::Result<Tree> {
    let ch: Option<String> = sqlx::query_scalar(
        "select channel_id::text from message \
          where id = $1::uuid and thread_root_id is null and deleted_at is null",
    )
    .bind(thread_root_id)
    .fetch_optional(pool)
    .await?;
    let Some(ch) = ch else {
        return Ok(Tree::NotFound);
    };
    if !channel_visible(pool, me, &ch).await? {
        return Ok(Tree::Forbidden);
    }
    let text: String = sqlx::query_scalar(TREE_SQL)
        .bind(thread_root_id)
        .bind(TREE_MAX)
        .fetch_one(pool)
        .await?;
    let mut rows = match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    // 스위치가 닿는 담당의 작업이 하나도 없으면 비용을 읽지 않는다.
    if rows.iter().any(|r| cost_for(r["assigneeId"].as_str()).0) {
        let c = costs(pool, thread_root_id).await;
        if let Some(c) = &c {
            attach_costs(&mut rows, c);
            strip_costs(&mut rows, cost_for);
        }
        for e in cost_read_events(&rows, thread_root_id, c.is_some(), cost_for) {
            let key = format!(
                "{KIND_WORK_COST_READ}:{thread_root_id}:{}:{}",
                e.account_id.as_deref().unwrap_or(""),
                e.detail
                    .as_ref()
                    .and_then(|d| d["outcome"].as_str())
                    .unwrap_or(""),
            );
            if super::measure::due(key, COST_READ_NOTE_EVERY) {
                super::measure::record(e);
            }
        }
    }
    Ok(Tree::Ok(json!({
        "threadRootId": thread_root_id,
        "channelId": ch,
        "works": build_tree_filtered(rows, states),
    })))
}

/// `?state=open,running` 을 읽는다 — 쉼표로 여러 개. 없거나 비면 `Ok(None)`(거르지 않음), 모르는 상태가 있으면 `Err`.
pub fn parse_state_filter(raw: Option<&str>) -> Result<Option<Vec<&'static str>>, &'static str> {
    let Some(v) = raw.unwrap_or("").split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == "state").then_some(v)
    }) else {
        return Ok(None);
    };
    let v = v.replace("%2C", ",").replace("%2c", ",");
    let mut out: Vec<&'static str> = Vec::new();
    for part in v.split(',').filter(|p| !p.is_empty()) {
        let s = STATES.iter().find(|s| **s == part).ok_or("invalid_state")?;
        if !out.contains(s) {
            out.push(s);
        }
    }
    Ok((!out.is_empty()).then_some(out))
}

fn json_code(status: StatusCode, body: &'static str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body,
    )
        .into_response()
}

/// `GET /threads/{rootId}/work[?state=open,running]` — 한 스레드의 작업 나무. 판정 순서는 계획판 읽기(`thread_plan_read`)와 같다:
/// 로그인(401) → rootId 가 uuid 아님·뿌리 글 없음·그 채널을 못 봄(모두 404 `{ "error": "not_found" }` — 있는지 없는지를 가르지 않는다).
/// 모르는 상태 값은 400 `{ "error": "invalid_state" }`.
pub async fn get_thread_work(
    State(read): State<Arc<PgPool>>,
    RequireAccount(me, _): RequireAccount,
    Path(root_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    const NOT_FOUND: &str = r#"{"error":"not_found"}"#;
    if !crate::lists::is_zod_uuid(&root_id) {
        return json_code(StatusCode::NOT_FOUND, NOT_FOUND);
    }
    let Ok(states) = parse_state_filter(raw.as_deref()) else {
        return json_code(StatusCode::BAD_REQUEST, r#"{"error":"invalid_state"}"#);
    };
    match tree_filtered(read.as_ref(), &me.id, &root_id, states.as_deref()).await {
        Ok(Tree::Ok(v)) => json_ok(v.to_string()),
        Ok(Tree::NotFound | Tree::Forbidden) => json_code(StatusCode::NOT_FOUND, NOT_FOUND),
        Err(e) => internal(e),
    }
}

/// 읽기 줄 1개. 읽기 풀만 쓴다.
pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get("/threads/{rootId}/work", get_thread_work)
        .map(|r| {
            r.route_layer(axum::middleware::from_fn_with_state(
                auth,
                crate::auth::layer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                cors,
                crate::cors::layer,
            ))
        })
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(Arc::new(pool)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, parent: Option<&str>, state: &str) -> Value {
        json!({ "id": id, "parentId": parent, "state": state })
    }

    #[test]
    fn costs_land_on_their_rows_and_roll_up_to_the_root() {
        let mut rows = vec![
            json!({ "id": "r", "rootId": "r", "parentId": null, "state": "running" }),
            json!({ "id": "c", "rootId": "r", "parentId": "r", "state": "done" }),
            json!({ "id": "q", "rootId": "q", "parentId": null, "state": "open" }),
        ];
        let mut costs = std::collections::HashMap::new();
        costs.insert(
            "r".to_string(),
            Cost {
                turns: 1,
                input: 100,
                output: 20,
                cache_read: 1000,
                cache_write: 8,
                duration_ms: 1200,
            },
        );
        costs.insert(
            "c".to_string(),
            Cost {
                turns: 2,
                input: 10,
                output: 1,
                cache_read: 0,
                cache_write: 0,
                duration_ms: 300,
            },
        );
        attach_costs(&mut rows, &costs);
        // 작업 자기 몫.
        assert_eq!(rows[0]["cost"]["turns"], 1);
        assert_eq!(rows[0]["cost"]["weighted"], 310);
        assert_eq!(rows[1]["cost"]["durationMs"], 300);
        // 뿌리에는 나무 합 — 하위 작업에는 없다.
        assert_eq!(rows[0]["treeCost"]["turns"], 3);
        assert_eq!(rows[0]["treeCost"]["input"], 110);
        assert_eq!(rows[0]["treeCost"]["durationMs"], 1500);
        assert!(rows[1].get("treeCost").is_none());
        // 토큰 줄이 없는 나무에는 칸을 달지 않는다.
        assert!(rows[2].get("cost").is_none());
        assert!(rows[2].get("treeCost").is_none());
        // 나무로 엮어도 칸이 남는다.
        let t = build_tree(rows);
        assert_eq!(t[0]["treeCost"]["turns"], 3);
        assert_eq!(t[0]["children"][0]["cost"]["turns"], 2);
    }

    #[test]
    fn the_cost_switch_is_on_only_for_on_and_the_sql_counts_one_line_per_lease() {
        assert!(parse_cost_switch("on"));
        assert!(parse_cost_switch(" ON "));
        for v in ["off", "", "1", "true", "shadow"] {
            assert!(!parse_cost_switch(v), "{v}");
        }
        assert_eq!(super::super::switches::WORK_COST.default, "off");
        // 권한이 확인되기 전에는 스위치와 상관없이 꺼져 있다.
        assert_eq!(cost_for(None), (false, false));
        assert!(COST_SQL.contains("distinct on (e.payload->>'leaseId')"));
        // 토큰 줄은 이 스레드 것을 한 번 읽고 임대마다 가장 먼저 적힌 줄만 남긴다 — 임대마다 다시 훑는 꼴(lateral)이 아니다.
        assert!(COST_SQL.contains("distinct on (m.detail->>'turnLeaseId')"));
        assert!(COST_SQL.contains(
            "m.kind = 'turn.tokens' and m.thread_root_id = $1::uuid and m.detail->>'turnLeaseId' is not null"
        ));
        assert!(COST_SQL.contains("order by m.detail->>'turnLeaseId', m.created_at, m.id"));
        assert!(COST_SQL.contains("t.lease = j.lease"));
        assert!(!COST_SQL.contains("lateral"));
        assert_eq!(
            COST_TX_SETUP,
            format!("select set_config('statement_timeout', '{COST_STATEMENT_TIMEOUT_MS}', true)")
        );
        // 색인(261)의 조건은 문장의 조건이 품는 꼴이어야 쓰인다.
        let idx = include_str!("../../migrations/261_measure_event_turn_tokens_thread_idx.sql");
        assert!(idx.contains("on measure_event (thread_root_id, created_at, id)"));
        assert!(idx.contains("where kind = 'turn.tokens' and thread_root_id is not null"));
        assert!(
            WORK_COST_READ_PRIVILEGES
                .iter()
                .all(|(_, p)| *p == "SELECT")
        );
    }

    /// 시험 값은 시험 계정이 담당인 행에만 닿는다 — 남의 행에는 칸이 없고, 남은 나무 합은 전체를 켰을 때와 같다.
    #[test]
    fn a_trial_shows_costs_only_on_the_trial_accounts_rows() {
        let switch = |a: Option<&str>| (a == Some("t"), a == Some("t"));
        let mut rows = vec![
            json!({ "id": "r", "rootId": "r", "assigneeId": "t" }),
            json!({ "id": "c", "rootId": "r", "assigneeId": "o" }),
            json!({ "id": "q", "rootId": "q", "assigneeId": "t" }),
            json!({ "id": "z", "rootId": "z", "assigneeId": null }),
        ];
        let one = Cost {
            turns: 1,
            input: 10,
            ..Default::default()
        };
        let costs = ["r", "c", "z"].map(|i| (i.to_string(), one)).into();
        attach_costs(&mut rows, &costs);
        strip_costs(&mut rows, switch);
        assert_eq!(rows[0]["cost"]["turns"], 1);
        assert_eq!(rows[0]["treeCost"]["turns"], 2);
        for i in [1, 2, 3] {
            assert!(rows[i].get("cost").is_none() && rows[i].get("treeCost").is_none());
        }
        let seen = |ok: bool| -> Vec<(Option<String>, Option<i64>, Value)> {
            cost_read_events(&rows, "th", ok, switch)
                .into_iter()
                .map(|e| (e.account_id, e.value, e.detail.unwrap()))
                .collect()
        };
        let t = Some("t".to_string());
        assert_eq!(
            seen(true),
            vec![
                (
                    t.clone(),
                    Some(1),
                    json!({ "outcome": "attached", "trial": true })
                ),
                (
                    t.clone(),
                    Some(1),
                    json!({ "outcome": "bare", "trial": true })
                ),
            ]
        );
        // 못 읽은 것은 「토큰 줄이 없다」로 세지 않는다.
        rows[0].as_object_mut().unwrap().remove("cost");
        assert_eq!(
            cost_read_events(&rows, "th", false, switch)[0].detail,
            Some(json!({ "outcome": "failed", "trial": true }))
        );
        // 전체로 켠 값(시험이 아님)은 줄을 남기지 않는다.
        assert!(cost_read_events(&rows, "th", true, |_| (true, false)).is_empty());
    }

    #[test]
    fn closed_states_match_the_list() {
        for s in STATES {
            assert_eq!(is_closed(s), matches!(*s, "done" | "failed" | "canceled"));
        }
        assert!(!is_closed("nope"));
    }

    #[test]
    fn tree_nests_children_and_counts_open_ones() {
        let t = build_tree(vec![
            row("a", None, "running"),
            row("b", Some("a"), "done"),
            row("c", Some("a"), "open"),
            row("d", Some("c"), "waiting"),
            row("e", None, "open"),
        ]);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0]["id"], "a");
        assert_eq!(t[0]["openChildren"], 1);
        let kids = t[0]["children"].as_array().unwrap();
        assert_eq!(kids.len(), 2);
        assert_eq!(kids[0]["id"], "b");
        assert_eq!(kids[1]["children"][0]["id"], "d");
        assert_eq!(kids[1]["openChildren"], 1);
        assert_eq!(t[1]["children"], json!([]));
        assert_eq!(t[1]["openChildren"], 0);
    }

    #[test]
    fn orphan_becomes_a_root_and_cycles_end() {
        // 부모가 목록에 없으면(상한에 잘림) 뿌리로 놓는다.
        let t = build_tree(vec![row("x", Some("gone"), "open")]);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0]["id"], "x");
        // 서로를 부모로 가리키는 고리는 뿌리가 없어 빈 나무다 — 멈추지 않고 끝난다.
        let t = build_tree(vec![
            row("p", Some("q"), "open"),
            row("q", Some("p"), "open"),
        ]);
        assert!(t.is_empty());
    }

    #[test]
    fn state_filter_keeps_matching_rows_and_full_open_counts() {
        let rows = || {
            vec![
                row("a", None, "done"),
                row("b", Some("a"), "open"),
                row("c", Some("b"), "running"),
                row("d", Some("b"), "done"),
            ]
        };
        // 걸러진 부모(a)의 자식은 뿌리 자리로 올라오고, openChildren 은 거르기 전 수다.
        let t = build_tree_filtered(rows(), Some(&["open", "running"]));
        assert_eq!(t.len(), 1);
        assert_eq!(t[0]["id"], "b");
        assert_eq!(t[0]["openChildren"], 1);
        assert_eq!(t[0]["children"].as_array().unwrap().len(), 1);
        assert_eq!(t[0]["children"][0]["id"], "c");
        let t = build_tree_filtered(rows(), Some(&["done"]));
        assert_eq!(t.len(), 2);
        assert_eq!(t[0]["id"], "a");
        assert_eq!(t[0]["openChildren"], 1);
        assert_eq!(t[1]["id"], "d");
    }

    #[test]
    fn state_filter_query_parses() {
        assert_eq!(parse_state_filter(None), Ok(None));
        assert_eq!(parse_state_filter(Some("x=1")), Ok(None));
        assert_eq!(parse_state_filter(Some("state=")), Ok(None));
        assert_eq!(
            parse_state_filter(Some("a=b&state=open%2Crunning,open")),
            Ok(Some(vec!["open", "running"]))
        );
        assert_eq!(parse_state_filter(Some("state=nope")), Err("invalid_state"));
    }

    #[test]
    fn read_privileges_are_select_only() {
        assert!(WORK_READ_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
    }

    #[test]
    fn event_table_is_append_only_in_privileges() {
        assert!(
            WORK_PRIVILEGES
                .iter()
                .all(|(t, p)| *t != "work_event" || matches!(*p, "SELECT" | "INSERT"))
        );
        assert!(WORK_PRIVILEGES.iter().all(|(_, p)| *p != "DELETE"));
    }
}
