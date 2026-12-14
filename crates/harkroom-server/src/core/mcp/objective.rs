//! 끝 선언(LP1) — 에이전트가 「이 스레드에서 맡은 목적이 끝났다 / 기다린다」를 말하는 두 길.
//!
//! - `message.post` 의 선택 칸 `objective: "done" | "waiting"` — 글과 함께 선언한다. 글의 `meta.objective` 에 남는다.
//! - `objective.set` — 글 없이 선언한다. 그 스레드에서 그 에이전트가 맡은 열린 작업(가장 최근 것)에 [`EVENT_DECLARED`] 사건 한 줄을 남긴다.
//! - **선언은 기록이다.** 여기서는 작업을 닫지도, 다시 부르지도 않는다. 이 기록은 턴 끝 판정 뒤에 도는 목적 루프
//!   ([`crate::core::objective_loop`], `HARKROOM_OBJECTIVE_LOOP`)가 읽는다 — `waiting` 은 기다릴 근거, 뿌리 작업의 `done` 은 닫음이고,
//!   루프가 `on` 일 때 선언 없이 끝난 턴은 「끝나지 않음」으로 읽혀 다시 불릴 수 있다.
//! - 불변식 하나: `done` 은 목적 아래 열린 것이 있으면 받지 않는다([`refusal`]) — 내가 맡은 열린 작업 아래 안 끝난 작업 ·
//!   내가 넘긴 열린 위임(자기 조각 제외) · 내가 관리자인 이 스레드 계획의 안 끝난 단계.
//! - 불변식 둘(V1, [`WAIT_SWITCH_ENV`] 가 `on` 일 때): `waiting` 은 기다릴 근거가 하나도 없으면 받지 않는다([`wait_refusal_text`]) —
//!   근거는 열린 카드 · 걸린 예약 · 넘긴 열린 위임 · 아래 안 끝난 작업 · 열린 PR 감시 · 그 스레드에서 도는 내 다른 턴 · 아직 안 읽힌
//!   글([`WaitBasis`]) — 목적 루프가 턴 끝에 쉬는 근거와 같다. **사람의 답을 기다리는 근거는 열린 카드뿐이다** — 글로 물은 것은
//!   근거가 아니다(소유자 결정 2026-12-14). 스위치가 꺼져 있으면 받되
//!   「근거가 있었는가」를 측정 한 줄([`KIND_WAIT_BASIS`])로 남긴다. 근거를 못 읽으면 받는다(막지 않는다).
//! - 읽는 것은 전부 `(스레드, 나)` 로 묶인다 — 남의 작업·남의 계획은 보지 않는다. 사건은 본문 없이 선언 값과 글 id 만 싣는다.
//! - 쓰기(`objective.set` 의 사건 한 줄)는 [`enable`] 로 받은 풀로만 한다 — [`OBJECTIVE_PRIVILEGES`] 가 다 있을 때 `main.rs` 가 켠다.
//!   안 켜졌으면 `objective.set` 은 `objective_unavailable` 로 답한다(글의 `objective` 칸은 글 쓰기 풀만 쓰므로 그대로 된다).
use super::tools::{err, uuid_arg};
use crate::auth::Account;
use crate::core::measure;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::OnceLock;

/// 선언을 남기는 사건 종류.
pub const EVENT_DECLARED: &str = "objective.declared";
/// 글 meta 에 싣는 칸 이름.
pub const META_KEY: &str = "objective";
/// 글 meta 에 같이 싣는 칸 — 그 선언을 한 턴의 원인 글 id(오퍼레이터가 지은 헤더). 턴 끝 판정이 끝난 임대의 원인 글과 대조한다.
pub const META_CAUSE_KEY: &str = "objectiveCause";

/// `objective.set` 이 쓰는 권한 — 작업 읽기와 사건 한 줄 넣기. 시퀀스는 `work::WORK_SEQUENCE_PRIVILEGES`.
/// 글 → 작업 라우팅(`work_route::WORK_ROUTE_PRIVILEGES`)이 이미 받은 것의 부분집합이다.
pub const OBJECTIVE_PRIVILEGES: &[(&str, &str)] = &[
    ("work", "SELECT"),
    ("work_event", "SELECT"),
    ("work_event", "INSERT"),
];

/// 선언 값.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Objective {
    Done,
    Waiting,
}

impl Objective {
    pub fn as_str(self) -> &'static str {
        match self {
            Objective::Done => "done",
            Objective::Waiting => "waiting",
        }
    }
}

/// 인자의 `objective` 칸 — 없으면 `Some(None)`, 모르는 값·다른 꼴이면 `None`(인자 관문이 이미 거른다).
pub fn arg(args: &Value) -> Option<Option<Objective>> {
    match args.get(META_KEY) {
        None => Some(None),
        Some(Value::String(s)) if s == "done" => Some(Some(Objective::Done)),
        Some(Value::String(s)) if s == "waiting" => Some(Some(Objective::Waiting)),
        Some(_) => None,
    }
}

/// `done` 을 막는 것 — `$1` 스레드, `$2` 에이전트. 한 줄: 내 열린 작업 아래 안 끝난 작업이 있는가 · 내가 넘긴 열린 위임이 있는가
/// (이 스레드에서 넘겼거나 이 스레드로 보고하기로 한 것, P4) ·
/// 내가 관리자인 이 스레드 계획의 안 끝난 단계 수.
pub const OPEN_UNDER_SQL: &str = "select \
       exists (select 1 from work w join work c on (c.parent_id = w.id or c.root_id = w.id) and c.id <> w.id \
                where w.thread_root_id = $1::uuid and w.assignee_account_id = $2::uuid \
                  and w.closed_at is null and c.closed_at is null), \
       exists (select 1 from team_delegation sd join team_delegation_item si on si.delegation_id = sd.id \
                where sd.lead_account_id = $2::uuid \
                  and (sd.thread_root_id = $1::uuid or sd.report_to_root_id = $1::uuid) \
                  and si.outcome is null and si.delegate_account_id <> sd.lead_account_id), \
       coalesce((select count(*) from thread_plan p \
                   cross join lateral jsonb_array_elements( \
                     case when jsonb_typeof(p.doc->'steps') = 'array' then p.doc->'steps' else '[]'::jsonb end) s \
                  where p.root_id = $1::uuid and lower(p.doc->>'managerId') = lower($2::uuid::text) \
                    and coalesce(s->>'state', 'pending') <> 'done'), 0)::int8";

/// 그 스레드에서 그 에이전트가 맡은 열린 작업 가운데 가장 최근 것 — `$1` 스레드, `$2` 에이전트.
pub const MY_OPEN_WORK_SQL: &str = "select w.id::text from work w \
      where w.thread_root_id = $1::uuid and w.assignee_account_id = $2::uuid and w.closed_at is null \
      order by w.updated_at desc, w.created_at desc, w.id desc limit 1";

/// 목적 아래 열려 있는 것.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct OpenUnder {
    pub child_work: bool,
    pub sub_delegation: bool,
    pub plan_steps: i64,
}

impl OpenUnder {
    pub fn any(self) -> bool {
        self.child_work || self.sub_delegation || self.plan_steps > 0
    }
}

/// `done` 거절 코드.
pub const CODE_OPEN: &str = "objective_open";

/// 거절 답(순수) — 무엇이 열려 있는지와 다음에 할 수 있는 일을 적는다. 열린 것이 없으면 `None`.
pub fn refusal_text(o: OpenUnder) -> Option<String> {
    if !o.any() {
        return None;
    }
    let mut open = Vec::new();
    if o.child_work || o.sub_delegation {
        open.push("넘긴 일이 아직 열려 있다".to_owned());
    }
    if o.plan_steps > 0 {
        open.push(format!(
            "네가 관리자인 계획에 안 끝난 단계가 {}개 있다",
            o.plan_steps
        ));
    }
    let message = format!(
        "objective \"done\" 을 받지 않았다 — {}. 남은 일을 끝내거나, 기다리는 중이면 \"waiting\" 으로 선언한다",
        open.join(" · ")
    );
    let v = json!({ "error": {
        "code": CODE_OPEN,
        "message": message,
        "open": { "childWork": o.child_work, "subDelegation": o.sub_delegation, "planSteps": o.plan_steps },
    }});
    Some(super::respond::text_result(&v.to_string()))
}

/// 보고(`message.report`)를 받았지만 목적 아래 열린 것이 남았을 때 도구 결과에 싣는 알림(N9c, 순수). 열린 것이 없으면 `None`.
/// 보고는 거절하지 않는다 — 턴 끝 판정이 뿌리를 닫지 않고 기다림으로 둔다([`crate::core::turn_end_judge::report_waits`]).
pub fn report_hint(o: OpenUnder) -> Option<String> {
    if !o.any() {
        return None;
    }
    let mut open = Vec::new();
    if o.child_work || o.sub_delegation {
        open.push("넘긴 일이 아직 열려 있다".to_owned());
    }
    if o.plan_steps > 0 {
        open.push(format!(
            "네가 관리자인 계획에 안 끝난 단계가 {}개 있다",
            o.plan_steps
        ));
    }
    Some(format!(
        "보고는 받았다 — 다만 {}. 이 스레드에서 맡은 일은 닫지 않고 「기다림」으로 둔다. 남은 일이 끝나면 다시 보고한다",
        open.join(" · ")
    ))
}

/// 글 쓰기 도구 결과(`{"content":[{"type":"text","text":<json>}]}`)의 안쪽 객체에 `hints` 한 줄을 더한다(순수).
/// 안쪽이 객체가 아니거나 거절(`error`)이면 그대로 돌려준다.
pub fn with_hint(resp: String, hint: &str) -> String {
    let Ok(mut outer) = serde_json::from_str::<Value>(&resp) else {
        return resp;
    };
    let Some(text) = outer
        .pointer_mut("/content/0/text")
        .and_then(|t| t.as_str().map(str::to_owned))
    else {
        return resp;
    };
    let Ok(Value::Object(mut inner)) = serde_json::from_str::<Value>(&text) else {
        return resp;
    };
    if inner.contains_key("error") {
        return resp;
    }
    match inner.get_mut("hints") {
        Some(Value::Array(a)) => a.push(Value::from(hint)),
        _ => {
            inner.insert("hints".into(), json!([hint]));
        }
    }
    if let Some(t) = outer.pointer_mut("/content/0/text") {
        *t = Value::String(Value::Object(inner).to_string());
    }
    outer.to_string()
}

/// 목적 아래 열린 것을 읽는다.
pub async fn open_under(pool: &PgPool, thread: &str, agent: &str) -> sqlx::Result<OpenUnder> {
    let (child_work, sub_delegation, plan_steps): (bool, bool, i64) =
        sqlx::query_as(OPEN_UNDER_SQL)
            .bind(thread)
            .bind(agent)
            .fetch_one(pool)
            .await?;
    Ok(OpenUnder {
        child_work,
        sub_delegation,
        plan_steps,
    })
}

/// V1 스위치 — `on` 이면 근거 없는 `waiting` 선언을 거절하고, 목적 루프가 그런 선언을 기다림으로 읽지 않는다. 기본 꺼짐.
pub const WAIT_SWITCH_ENV: &str = crate::core::switches::WAIT_BASIS.key;
/// `waiting` 선언 한 건의 측정 — `value` 는 근거가 하나도 없으면 1, `detail.enforced`(거절했는가)·`detail.basis`(근거 일곱 칸).
pub const KIND_WAIT_BASIS: &str = "objective.wait_basis";
/// 근거 없는 `waiting` 거절 코드.
pub const CODE_NO_BASIS: &str = "objective_no_basis";

/// 스위치 글자 → 켜졌는가(순수). `on` 만 켬이다 — 없거나 모르는 값은 꺼짐. 앞뒤 공백·대소문자는 가리지 않는다.
pub fn parse_wait_switch(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
}

/// 지금의 V1 스위치 — 값은 스위치 등록부가 읽는다(`core::switches::read`, 이 판은 env 를 프로세스에 한 번).
pub fn wait_enforced() -> bool {
    use crate::core::switches;
    parse_wait_switch(Some(switches::read(&switches::WAIT_BASIS)))
}

/// 그 에이전트에게 유효한 V1 스위치와 출처(시험 범위 값인가) — `agent` 는 서버가 아는 주체(인증된 계정·임대의 에이전트)다.
pub fn wait_enforced_for(agent: &str) -> (bool, bool) {
    use crate::core::switches;
    let r = switches::read_traced(&switches::WAIT_BASIS, Some(agent));
    (parse_wait_switch(Some(r.value)), r.trial)
}

/// 기다릴 근거 — 하나라도 있으면 `waiting` 은 근거 있는 기다림이다.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WaitBasis {
    /// 사람에게 건 열린 카드 — 사람의 답을 기다리는 근거는 이것 하나다(글로 물은 것은 근거가 아니다).
    pub ask: bool,
    /// 걸린 예약(`turn.wake`).
    pub wake: bool,
    /// 내가 넘긴 열린 위임.
    pub sub_delegation: bool,
    /// 내 열린 작업 아래 안 끝난 작업.
    pub child_work: bool,
    /// 열린 PR 감시.
    pub pr_watch: bool,
    /// 그 스레드에서 도는 내 다른 턴(선언하는 턴은 뺀다) — 목적 루프의 `live_turn`.
    pub live_turn: bool,
    /// 내 열린 작업으로 라우팅됐는데 아직 안 읽힌 글(선언하는 턴을 부른 글은 뺀다) — 목적 루프의 `pending_message`.
    pub unread: bool,
}

impl WaitBasis {
    pub fn any(self) -> bool {
        self.ask
            || self.wake
            || self.sub_delegation
            || self.child_work
            || self.pr_watch
            || self.live_turn
            || self.unread
    }
}

/// 근거 없는 `waiting` 의 거절 답(순수) — 까닭과 다음에 할 수 있는 일을 적는다.
pub fn wait_refusal_text() -> String {
    let v = json!({ "error": {
        "code": CODE_NO_BASIS,
        "message": "objective \"waiting\" 을 받지 않았다 — 이 스레드에 네가 기다릴 대상이 없다(열린 카드 · 걸린 예약 · 넘긴 일 · PR 감시가 \
    하나도 없다). 사람의 답을 기다리려면 message.ask 카드로 묻는다 — 글로 물은 것은 기다릴 근거가 아니다. 시간을 기다리면 turn.wake, 넘긴 일을 기다리면 agent.call, PR 을 \
    기다리면 pr.watch 를 먼저 건다. 기다릴 것이 없으면 남은 일을 하거나 message.report · message.fail 로 매듭짓는다. \
    이대로 턴을 끝내면 같은 목적으로 다시 불린다",
    }});
    super::respond::text_result(&v.to_string())
}

/// 기다릴 근거를 읽는다. `cause` 는 선언하는 턴을 부른 글(오퍼레이터가 지은 헤더, 아니면 `None`) — 그 턴 자신의 임대와 그 글은
/// 「도는 다른 턴」·「안 읽힌 글」로 치지 않는다.
pub async fn wait_basis(
    pool: &PgPool,
    thread: &str,
    agent: &str,
    cause: Option<&str>,
) -> sqlx::Result<WaitBasis> {
    type Row = (bool, bool, bool, bool, bool, bool, bool);
    let (ask, wake, sub_delegation, child_work, pr_watch, live_turn, unread): Row =
        sqlx::query_as(crate::core::turn_end_judge::wait_basis_sql())
            .bind(thread)
            .bind(agent)
            .bind(cause)
            .fetch_one(pool)
            .await?;
    Ok(WaitBasis {
        ask,
        wake,
        sub_delegation,
        child_work,
        pr_watch,
        live_turn,
        unread,
    })
}

/// `waiting` 선언 한 건의 측정 줄(순수) — id·갈래뿐이다(본문은 싣지 않는다).
pub fn wait_event(thread: &str, agent: &str, b: WaitBasis, enforce: bool) -> measure::Event {
    measure::Event {
        kind: KIND_WAIT_BASIS,
        account_id: Some(agent.to_owned()),
        thread_root_id: Some(thread.to_owned()),
        value: Some(i64::from(!b.any())),
        detail: Some(json!({
            "enforced": enforce && !b.any(),
            "basis": { "ask": b.ask, "wake": b.wake, "subDelegation": b.sub_delegation,
                       "childWork": b.child_work, "prWatch": b.pr_watch,
                       "liveTurn": b.live_turn, "unread": b.unread },
        })),
        ..Default::default()
    }
}

/// [`wait_event`] 에 시험 표지를 붙인 것(순수) — 스위치 값이 시험 범위 줄에서 왔을 때만 `detail.trial = true` 를 더한다.
/// 시험 판정은 이 표지가 있는 줄만 센다(표지는 서버가 붙인다).
pub fn wait_event_traced(
    thread: &str,
    agent: &str,
    b: WaitBasis,
    enforce: bool,
    trial: bool,
) -> measure::Event {
    let mut e = wait_event(thread, agent, b, enforce);
    if trial && let Some(Value::Object(d)) = e.detail.as_mut() {
        d.insert(
            crate::core::switch_trial::TRIAL_MARK.to_owned(),
            json!(true),
        );
    }
    e
}

/// 선언의 불변식을 본다 — 막히면 거절 답. `done` 은 목적 아래 열린 것, `waiting` 은 기다릴 근거([`wait_enforced`] 일 때만 막는다).
pub async fn refusal(
    pool: &PgPool,
    thread: &str,
    agent: &str,
    o: Objective,
    cause: Option<&str>,
) -> sqlx::Result<Option<String>> {
    let (enforce, trial) = wait_enforced_for(agent);
    refusal_traced(pool, thread, agent, o, cause, enforce, trial).await
}

/// [`refusal`] 에 V1 스위치 값을 넘긴 것 — 시험이 환경 없이 두 갈래를 본다. `waiting` 의 근거 읽기가 실패하면 받는다(오류 갈래만
/// 로그에 남긴다) — 선언은 기록이고, 근거 없는 기다림은 턴 끝에 목적 루프가 다시 본다.
pub async fn refusal_with(
    pool: &PgPool,
    thread: &str,
    agent: &str,
    o: Objective,
    cause: Option<&str>,
    enforce: bool,
) -> sqlx::Result<Option<String>> {
    refusal_traced(pool, thread, agent, o, cause, enforce, false).await
}

/// [`refusal_with`] 에 그 값의 출처(`trial`: 시험 범위 값인가)를 더한 것 — 측정 줄의 시험 표지가 된다.
pub async fn refusal_traced(
    pool: &PgPool,
    thread: &str,
    agent: &str,
    o: Objective,
    cause: Option<&str>,
    enforce: bool,
    trial: bool,
) -> sqlx::Result<Option<String>> {
    if o == Objective::Done {
        return Ok(refusal_text(open_under(pool, thread, agent).await?));
    }
    let b = match wait_basis(pool, thread, agent, cause).await {
        Ok(b) => b,
        Err(e) => {
            eprintln!(
                "objective: wait basis read skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            return Ok(None);
        }
    };
    measure::record(wait_event_traced(thread, agent, b, enforce, trial));
    Ok((enforce && !b.any()).then(wait_refusal_text))
}

static POOL: OnceLock<PgPool> = OnceLock::new();

/// `objective.set` 의 쓰기를 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 선언을 작업 사건으로 남긴다 — 그 스레드에서 그 에이전트가 맡은 열린 작업이 있을 때만. 남긴 작업 id 를 돌려준다.
pub async fn declare(
    pool: &PgPool,
    thread: &str,
    agent: &str,
    o: Objective,
    turn: Option<&str>,
    cause: Option<&str>,
) -> sqlx::Result<Option<String>> {
    let work: Option<String> = sqlx::query_scalar(MY_OPEN_WORK_SQL)
        .bind(thread)
        .bind(agent)
        .fetch_optional(pool)
        .await?;
    let Some(work) = work else {
        return Ok(None);
    };
    // `turnId`·`causeMessageId` 는 오퍼레이터가 지은 헤더 값이다(부르는 쪽이 오퍼레이터를 거친 요청일 때만 넘긴다). 턴 끝 판정은
    // 원인 글이 끝난 임대의 원인 글과 같은 선언만 그 턴의 것으로 읽는다 — 둘이 비어 있는 선언은 어느 턴의 것으로도 읽히지 않는다.
    let payload = json!({
        "objective": o.as_str(), "via": "objective.set", "turnId": turn, "causeMessageId": cause,
    });
    crate::core::work::append_event(pool, &work, EVENT_DECLARED, Some(agent), &payload).await?;
    Ok(Some(work))
}

struct Args<'a> {
    thread: &'a str,
    objective: Objective,
}

fn parse(args: &Value) -> Option<Args<'_>> {
    uuid_arg(args, "channelId")?;
    Some(Args {
        thread: uuid_arg(args, "threadRootId")?,
        objective: arg(args)??,
    })
}

/// MCP `objective.set`. 에이전트만 — 사람은 맡은 작업이 없다. 인자가 틀리면 `None`(인자 관문이 먼저 거른다).
pub async fn answer(
    read: &PgPool,
    me: &Account,
    args: &Value,
    turn: Option<&str>,
    cause: Option<&str>,
) -> Option<String> {
    let a = parse(args)?;
    if me.kind != "agent" {
        return Some(err(
            "agent_only",
            "objective.set is for agents — people have no assigned work",
        ));
    }
    match refusal(read, a.thread, &me.id, a.objective, cause).await {
        Ok(Some(text)) => return Some(text),
        Ok(None) => {}
        Err(_) => return Some(super::db_retry::unavailable("objective.set")),
    }
    let Some(write) = POOL.get() else {
        return Some(err(
            "objective_unavailable",
            "objective.set is not enabled on this server — declare with message.post `objective` instead",
        ));
    };
    match declare(write, a.thread, &me.id, a.objective, turn, cause).await {
        Ok(Some(work)) => Some(super::respond::text_result(
            &json!({ "ok": true, "objective": a.objective.as_str(), "workId": work }).to_string(),
        )),
        Ok(None) => Some(err(
            "no_open_objective",
            "이 스레드에 네가 맡은 열린 작업이 없다 — 선언할 목적이 없다",
        )),
        Err(_) => Some(err("internal", "the write failed; it was not retried")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arg_takes_the_two_values_only() {
        assert_eq!(arg(&json!({})), Some(None));
        assert_eq!(
            arg(&json!({"objective": "done"})),
            Some(Some(Objective::Done))
        );
        assert_eq!(
            arg(&json!({"objective": "waiting"})),
            Some(Some(Objective::Waiting))
        );
        for bad in [
            json!("Done"),
            json!(""),
            json!(null),
            json!(true),
            json!(["done"]),
        ] {
            assert_eq!(arg(&json!({ "objective": bad })), None);
        }
    }

    #[test]
    fn refusal_names_what_is_open() {
        assert_eq!(refusal_text(OpenUnder::default()), None);
        let inner = |o| {
            let t = refusal_text(o).unwrap();
            let v: Value = serde_json::from_str(&t).unwrap();
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let v = inner(OpenUnder {
            child_work: true,
            ..Default::default()
        });
        assert_eq!(v["error"]["code"], CODE_OPEN);
        assert_eq!(v["error"]["open"]["childWork"], true);
        assert!(v["error"]["message"].as_str().unwrap().contains("waiting"));
        let v = inner(OpenUnder {
            plan_steps: 3,
            ..Default::default()
        });
        assert_eq!(v["error"]["open"]["planSteps"], 3);
        assert!(v["error"]["message"].as_str().unwrap().contains("3개"));
        assert!(
            OpenUnder {
                sub_delegation: true,
                ..Default::default()
            }
            .any()
        );
    }

    #[test]
    fn wait_switch_is_on_only_for_on() {
        for (raw, want) in [
            (None, false),
            (Some(""), false),
            (Some("off"), false),
            (Some("shadow"), false),
            (Some("1"), false),
            (Some("on"), true),
            (Some(" ON "), true),
        ] {
            assert_eq!(parse_wait_switch(raw), want, "{raw:?}");
        }
    }

    #[test]
    fn wait_basis_any_and_event_and_refusal() {
        assert!(!WaitBasis::default().any());
        let each = [
            WaitBasis {
                ask: true,
                ..Default::default()
            },
            WaitBasis {
                wake: true,
                ..Default::default()
            },
            WaitBasis {
                sub_delegation: true,
                ..Default::default()
            },
            WaitBasis {
                child_work: true,
                ..Default::default()
            },
            WaitBasis {
                pr_watch: true,
                ..Default::default()
            },
            WaitBasis {
                live_turn: true,
                ..Default::default()
            },
            WaitBasis {
                unread: true,
                ..Default::default()
            },
        ];
        for b in each {
            assert!(b.any(), "{b:?}");
            // 근거가 있으면 스위치와 무관하게 0 · 거절 아님.
            for enforce in [false, true] {
                let e = wait_event(U, U, b, enforce);
                assert_eq!(e.value, Some(0));
                assert_eq!(e.detail.as_ref().unwrap()["enforced"], false);
            }
        }
        // 근거가 없으면 값 1 — 거절은 스위치가 켜졌을 때만.
        let off = wait_event(U, U, WaitBasis::default(), false);
        let on = wait_event(U, U, WaitBasis::default(), true);
        assert_eq!((off.kind, off.value), (KIND_WAIT_BASIS, Some(1)));
        assert_eq!(off.detail.as_ref().unwrap()["enforced"], false);
        assert_eq!(on.detail.as_ref().unwrap()["enforced"], true);
        assert_eq!(on.detail.as_ref().unwrap()["basis"]["prWatch"], false);
        let basis = on.detail.as_ref().unwrap()["basis"].as_object().unwrap();
        assert_eq!(basis.len(), 7, "근거 일곱 칸");
        assert_eq!(
            (&basis["liveTurn"], &basis["unread"]),
            (&json!(false), &json!(false))
        );
        assert_eq!(on.thread_root_id.as_deref(), Some(U));
        // 거절 답은 코드와 다음에 할 수 있는 일을 싣는다.
        let v: Value = serde_json::from_str(&wait_refusal_text()).unwrap();
        let inner: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(inner["error"]["code"], CODE_NO_BASIS);
        let msg = inner["error"]["message"].as_str().unwrap();
        for word in ["message.ask", "turn.wake", "agent.call", "다시 불린다"] {
            assert!(msg.contains(word), "{word}");
        }
    }

    const U: &str = "00000000-0000-4000-8000-000000000001";

    #[test]
    fn parse_needs_channel_thread_and_value() {
        const U: &str = "00000000-0000-4000-8000-000000000001";
        assert!(parse(&json!({"channelId": U, "threadRootId": U, "objective": "done"})).is_some());
        assert!(parse(&json!({"channelId": U, "threadRootId": U})).is_none());
        assert!(parse(&json!({"channelId": U, "objective": "done"})).is_none());
        assert!(parse(&json!({"threadRootId": U, "objective": "done"})).is_none());
        assert!(
            parse(&json!({"channelId": U, "threadRootId": "x", "objective": "done"})).is_none()
        );
    }

    #[test]
    fn statements_are_scoped_to_thread_and_agent() {
        for sql in [
            OPEN_UNDER_SQL,
            MY_OPEN_WORK_SQL,
            crate::core::turn_end_judge::WAIT_BASIS_SQL,
        ] {
            assert!(sql.contains("$1::uuid") && sql.contains("$2::uuid"));
            let low = sql.to_lowercase();
            assert!(!low.contains("update ") && !low.contains("delete "));
        }
        assert!(OPEN_UNDER_SQL.contains("w.assignee_account_id = $2::uuid"));
        assert!(OPEN_UNDER_SQL.contains("sd.lead_account_id = $2::uuid"));
        assert!(OPEN_UNDER_SQL.contains("p.doc->>'managerId'"));
        // 쓰기 권한은 라우팅이 이미 받은 것의 부분집합이다.
        for p in OBJECTIVE_PRIVILEGES {
            assert!(
                crate::core::work_route::WORK_ROUTE_PRIVILEGES.contains(p),
                "{p:?}"
            );
        }
    }

    #[test]
    fn report_hint_only_when_open_and_rides_on_success() {
        assert_eq!(report_hint(OpenUnder::default()), None);
        let h = report_hint(OpenUnder {
            child_work: false,
            sub_delegation: true,
            plan_steps: 2,
        })
        .expect("hint");
        assert!(h.contains("넘긴 일") && h.contains("2개") && h.contains("기다림"));
        // 성공 답에는 hints 가 붙고, 있던 hints 는 이어진다.
        let ok = super::super::respond::text_result(r#"{"message":{"id":"m"}}"#);
        let got: Value = serde_json::from_str(&with_hint(ok, "h1")).expect("json");
        let inner: Value =
            serde_json::from_str(got["content"][0]["text"].as_str().expect("text")).expect("inner");
        assert_eq!(inner["hints"], json!(["h1"]));
        assert_eq!(inner["message"]["id"], json!("m"));
        let twice = super::super::respond::text_result(r#"{"hints":["a"]}"#);
        let got: Value = serde_json::from_str(&with_hint(twice, "b")).expect("json");
        let inner: Value =
            serde_json::from_str(got["content"][0]["text"].as_str().expect("text")).expect("inner");
        assert_eq!(inner["hints"], json!(["a", "b"]));
        // 거절·모르는 꼴은 그대로.
        let refused = super::super::respond::text_result(r#"{"error":{"code":"x"}}"#);
        assert_eq!(with_hint(refused.clone(), "h"), refused);
        assert_eq!(with_hint("nope".into(), "h"), "nope");
    }

    /// SW4 — 시험 표지는 값이 시험 범위 줄에서 왔을 때만 붙는다(판정은 이 표지가 있는 줄만 센다).
    #[test]
    fn wait_event_carries_the_trial_mark_only_under_a_trial_value() {
        let b = WaitBasis::default();
        let plain = wait_event_traced("t", "a", b, true, false);
        assert_eq!(plain, wait_event("t", "a", b, true));
        assert!(plain.detail.as_ref().unwrap().get("trial").is_none());
        let marked = wait_event_traced("t", "a", b, true, true);
        let d = marked.detail.as_ref().unwrap();
        assert_eq!(d["trial"], json!(true));
        assert_eq!(d["enforced"], json!(true));
    }
}
