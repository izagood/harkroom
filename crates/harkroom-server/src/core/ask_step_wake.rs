//! V4 — 카드 답이 달리면 그 카드가 이어진 계획 단계의 담당도 깨운다.
//!
//! `message.ask` 의 `planStepId` 는 카드를 그 단계의 `links`(`{kind: "card", messageId}`)에 잇는다. 사람이 그 카드에 답하면
//! 카드를 세운 에이전트는 깨지만([`super::ask_sync::wake_asker`]), 단계의 담당이 다른 에이전트면 그 답을 모른 채 남는다.
//!
//! - 스위치 [`ASK_STEP_WAKE`](`off`(기본) | `on`). 꺼져 있으면 아무도 더 깨우지 않는다 — 측정만 남긴다([`KIND_ASK_STEP_WAKE`]).
//! - 깨우는 대상은 **끝나지 않은** 단계의 담당 가운데 카드 쓴 이·답한 이가 아닌 에이전트다. 문은 새로 만들지 않는다:
//!   그 채널이 담당에게 보이고([`super::msg_read::visible_sql`]), 답한 사람이 그 채널에서 담당을 부를 수 있을 때만
//!   (글 멘션과 같은 `invoke_gate::may_invoke` — 계획판 「시작」·훑기 깨움과 같은 꼴).
//! - 깨움은 카드 쓴 이와 같은 꼴이다(같은 글·사유 `ask_answered`, inbox 줄 + 깨움 행). 그 턴이 「사람이 부른 턴」의 권한을
//!   얻지는 않는다 — 임대 원인 판정은 **자기 카드**에 사람이 답했을 때만 사람 원인으로 친다(`lease_read::cause_by_human`).
//! - 읽기·판정은 SAVEPOINT 안에서 돈다. 실패는 기록만 하고 삼킨다 — 답은 남는다(깨움 실패를 삼키는 `wake_asker` 와 같은 약속).
use super::ask_sync::wake_asker;
use super::invoke_gate::{Ctx, Via, invoke_facts, may_invoke};
use super::measure;
use super::msg_read::{is_uuid, visible_sql};
use super::switches::{self, ASK_STEP_WAKE};
use serde_json::json;
use sqlx::{Connection, PgConnection};

/// 카드 답 한 건·단계 하나의 판정 — `detail.outcome`([`Outcome::name`])·`detail.step`·`detail.mode`(`on`·`off`),
/// `value` 는 담당이 따로 있고 깨울 수 있었으면 1·아니면 0. `ref_id` 는 카드 글 id, `account_id` 는 담당(있으면).
/// 꺼져 있을 때 「담당이 따로 있었는데 안 깨운 건수」는 `outcome = 'off'` 의 수다.
pub const KIND_ASK_STEP_WAKE: &str = "ask.step_wake";

/// 한 카드에서 보는 단계 수 상한 — 한 카드는 보통 단계 하나에 이어진다.
pub const MAX_STEPS: usize = 8;

/// 카드가 이어진 단계 — `$1` 카드 글 id. 돌려주는 칸: 단계 id · 상태 · 담당(소문자, 없으면 빈 글자) · 채널 · 스레드 뿌리.
pub const STEPS_SQL: &str = "select st->>'id', coalesce(st->>'state', ''), lower(coalesce(st->>'assigneeId', '')), \
            m.channel_id::text, coalesce(m.thread_root_id, m.id)::text \
       from message m \
       join thread_plan tp on tp.root_id = coalesce(m.thread_root_id, m.id) \
      cross join lateral jsonb_array_elements( \
              case when jsonb_typeof(tp.doc->'steps') = 'array' then tp.doc->'steps' else '[]'::jsonb end) \
              with ordinality as t(st, ord) \
      where m.id = $1::uuid \
        and exists (select 1 from jsonb_array_elements( \
              case when jsonb_typeof(st->'links') = 'array' then st->'links' else '[]'::jsonb end) l \
             where l->>'kind' = 'card' and lower(l->>'messageId') = lower($1::text)) \
      order by t.ord limit 8";

/// 그 담당에게 유효한 스위치와, 그 값이 시험 범위 줄에서 왔는가([`switches::read_traced`]). 이 스위치가 바꾸는 것은 담당의 깨움이라
/// 주체는 담당이다 — 계획판에 적힌 담당이고, 값이 켬이어도 깨움 문(에이전트·채널 보임·답한 사람이 부를 수 있음)은 그대로 지나야 한다.
pub fn switch_for(assignee: &str) -> (bool, bool) {
    let r = switches::read_traced(&ASK_STEP_WAKE, is_uuid(assignee).then_some(assignee));
    (parse_switch(r.value), r.trial)
}

/// `on` 만 켬이다.
pub fn parse_switch(v: &str) -> bool {
    v == "on"
}

/// 단계 하나의 판정.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// 깨웠다(켜져 있다).
    Woken,
    /// 깨울 수 있었지만 꺼져 있다.
    Off,
    /// 단계가 이미 끝났다.
    Done,
    /// 담당이 없다(또는 id 꼴이 아니다).
    NoAssignee,
    /// 담당이 카드 쓴 이 또는 답한 이다 — 이미 알고 있다.
    Same,
    /// 같은 답에서 앞 단계로 이미 다룬 담당이다.
    Repeat,
    /// 담당이 에이전트가 아니거나 꺼진 계정이다.
    NotAgent,
    /// 그 채널이 담당에게 보이지 않는다.
    Hidden,
    /// 답한 사람이 그 채널에서 담당을 부를 수 없다.
    NotInvokable,
    /// 담당이 이 답으로 이미 깨었다(글로 답한 길).
    Already,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Woken => "woken",
            Outcome::Off => "off",
            Outcome::Done => "done",
            Outcome::NoAssignee => "no_assignee",
            Outcome::Same => "same",
            Outcome::Repeat => "repeat",
            Outcome::NotAgent => "not_agent",
            Outcome::Hidden => "hidden",
            Outcome::NotInvokable => "not_invokable",
            Outcome::Already => "already",
        }
    }

    /// 담당이 따로 있고 깨울 수 있었는가.
    pub fn eligible(self) -> bool {
        matches!(self, Outcome::Woken | Outcome::Off)
    }
}

/// 문을 보기 전에 걸러지는 단계(순수) — `seen` 은 같은 답에서 이미 다룬 담당들. 걸러지지 않으면 `None`.
pub fn early(
    state: &str,
    assignee: &str,
    author: Option<&str>,
    actor: &str,
    seen: &[String],
) -> Option<Outcome> {
    if state == "done" {
        return Some(Outcome::Done);
    }
    if !is_uuid(assignee) {
        return Some(Outcome::NoAssignee);
    }
    if author.is_some_and(|a| a.eq_ignore_ascii_case(assignee))
        || actor.eq_ignore_ascii_case(assignee)
    {
        return Some(Outcome::Same);
    }
    if seen.iter().any(|s| s == assignee) {
        return Some(Outcome::Repeat);
    }
    None
}

/// 문을 본 뒤의 판정(순수).
pub fn gate(agent: bool, visible: bool, invokable: bool, already: bool, on: bool) -> Outcome {
    if !agent {
        Outcome::NotAgent
    } else if !visible {
        Outcome::Hidden
    } else if !invokable {
        Outcome::NotInvokable
    } else if already {
        Outcome::Already
    } else if on {
        Outcome::Woken
    } else {
        Outcome::Off
    }
}

/// 단계 하나의 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub step: String,
    pub assignee: Option<String>,
    pub channel: String,
    pub root: String,
    pub outcome: Outcome,
    /// 그 담당에게 유효했던 스위치.
    pub on: bool,
    /// 그 값이 시험 범위 줄에서 왔는가.
    pub trial: bool,
}

/// 측정 한 줄(순수) — id·갈래뿐이다. 스위치 값이 시험 범위 줄에서 왔을 때만 시험 표지를 붙인다.
pub fn event(card_id: &str, j: &Judged) -> measure::Event {
    let mut detail = json!({
        "outcome": j.outcome.name(), "step": j.step, "mode": if j.on { "on" } else { "off" },
    });
    if j.trial {
        detail[super::switch_trial::TRIAL_MARK] = json!(true);
    }
    measure::Event {
        kind: KIND_ASK_STEP_WAKE,
        account_id: j.assignee.clone(),
        channel_id: Some(j.channel.clone()),
        thread_root_id: Some(j.root.clone()),
        ref_id: Some(card_id.to_owned()),
        value: Some(i64::from(j.outcome.eligible())),
        detail: Some(detail),
    }
}

/// 읽기·판정만(쓰지 않는다) — 카드가 이어진 단계마다 한 줄.
async fn judge(
    conn: &mut PgConnection,
    card_id: &str,
    author: Option<&str>,
    actor: &str,
    skip_if_inbox_for: Option<&str>,
    switch: impl Fn(&str) -> (bool, bool),
) -> sqlx::Result<Vec<Judged>> {
    let rows: Vec<(Option<String>, String, String, String, String)> = sqlx::query_as(STEPS_SQL)
        .bind(card_id)
        .fetch_all(&mut *conn)
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    let mut seen: Vec<String> = Vec::new();
    for (step, state, assignee, channel, root) in rows.into_iter().take(MAX_STEPS) {
        let (on, trial) = switch(&assignee);
        let outcome = match early(&state, &assignee, author, actor, &seen) {
            Some(o) => o,
            None => {
                seen.push(assignee.clone());
                let facts = invoke_facts(&mut *conn, std::slice::from_ref(&assignee)).await?;
                match facts.get(&assignee) {
                    None => gate(false, false, false, false, on),
                    Some(f) => {
                        let visible: Option<bool> = sqlx::query_scalar(visible_sql())
                            .bind(&assignee)
                            .bind(&channel)
                            .fetch_optional(&mut *conn)
                            .await?;
                        let visible = visible == Some(true);
                        let ctx = Ctx {
                            caller_id: actor,
                            channel_id: &channel,
                            via: Via::Mention,
                            reply_grant_thread_id: None,
                        };
                        let invokable = visible && may_invoke(&mut *conn, f, &ctx).await?;
                        let mut already = false;
                        if invokable {
                            // 에이전트의 부름은 깨움 행에 있다(inbox 줄은 옮긴 뒤 지워진다) — 카드 쓴 이와 같은 문장으로 본다.
                            for m in [Some(card_id), skip_if_inbox_for].into_iter().flatten() {
                                already = already
                                    || sqlx::query_scalar::<_, bool>(super::ask::woken_sql())
                                        .bind(&assignee)
                                        .bind(m)
                                        .fetch_one(&mut *conn)
                                        .await?;
                            }
                        }
                        gate(true, visible, invokable, already, on)
                    }
                }
            }
        };
        out.push(Judged {
            step: step.unwrap_or_default(),
            assignee: is_uuid(&assignee).then_some(assignee),
            channel,
            root,
            outcome,
            on,
            trial,
        });
    }
    Ok(out)
}

/// 카드에 답이 적힌 뒤(같은 연결·같은 tx) — 스위치대로 단계 담당을 깨우고 측정을 남긴다. 던지지 않는다.
pub async fn after_answer(
    conn: &mut PgConnection,
    label: &str,
    card_id: &str,
    author: Option<&str>,
    actor: &str,
    skip_if_inbox_for: Option<&str>,
) {
    for j in after_answer_with(
        conn,
        label,
        card_id,
        author,
        actor,
        skip_if_inbox_for,
        switch_for,
    )
    .await
    {
        measure::record(event(card_id, &j));
    }
}

/// [`after_answer`] 의 몸통 — 스위치 읽기(담당 → (켬, 시험 값인가))를 받는다(시험이 켬·꺼짐을 같은 프로세스에서 본다). 측정은 남기지 않는다.
pub async fn after_answer_with(
    conn: &mut PgConnection,
    label: &str,
    card_id: &str,
    author: Option<&str>,
    actor: &str,
    skip_if_inbox_for: Option<&str>,
    switch: impl Fn(&str) -> (bool, bool),
) -> Vec<Judged> {
    if !is_uuid(card_id) {
        return Vec::new();
    }
    // 읽기 실패(권한 없음 등)가 바깥 tx 를 망가뜨리지 않게 SAVEPOINT 안에서 — 실패하면 그 묶음만 되돌아간다.
    let judged: sqlx::Result<Vec<Judged>> = async {
        let mut sp = conn.begin().await?;
        let v = judge(&mut sp, card_id, author, actor, skip_if_inbox_for, switch).await?;
        sp.commit().await?;
        Ok(v)
    }
    .await;
    let judged = match judged {
        Ok(v) => v,
        Err(e) => {
            eprintln!(
                "{label}: step assignee read failed: {}",
                e.as_database_error().map_or("io", |_| "db")
            );
            return Vec::new();
        }
    };
    for j in &judged {
        if j.outcome == Outcome::Woken {
            wake_asker(
                conn,
                label,
                j.assignee.as_deref(),
                actor,
                card_id,
                "ask_answered",
            )
            .await;
        }
    }
    judged
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    const H: &str = "33333333-3333-4333-8333-333333333333";

    #[test]
    fn only_on_turns_it_on() {
        assert!(parse_switch("on"));
        for v in ["off", "", "1", "true", "shadow"] {
            assert!(!parse_switch(v), "{v}");
        }
        assert_eq!(ASK_STEP_WAKE.default, "off");
        assert!(!parse_switch(switches::resolve(&ASK_STEP_WAKE, None)));
        assert!(!parse_switch(switches::resolve(&ASK_STEP_WAKE, Some("1"))));
        assert!(parse_switch(switches::resolve(
            &ASK_STEP_WAKE,
            Some(" ON ")
        )));
    }

    /// 단계 담당(B)의 깨움 원인은 남(A)의 카드다 — 사람이 그 카드에 답했어도 그 턴은 사람 원인이 아니다.
    /// 자기 카드(A 의 턴)일 때만 사람 원인이다.
    #[test]
    fn the_step_assignee_turn_is_not_a_human_cause() {
        use crate::core::lease_read::cause_by_human;
        let by = |agent: &str| {
            cause_by_human(agent, Some("agent"), Some(A), Some(H), Some("human"), true)
        };
        assert!(by(A));
        assert!(!by(B));
    }

    #[test]
    fn early_skips_done_empty_and_known_accounts() {
        assert_eq!(early("done", B, Some(A), H, &[]), Some(Outcome::Done));
        assert_eq!(
            early("active", "", Some(A), H, &[]),
            Some(Outcome::NoAssignee)
        );
        assert_eq!(
            early("active", "nope", Some(A), H, &[]),
            Some(Outcome::NoAssignee)
        );
        assert_eq!(early("active", A, Some(A), H, &[]), Some(Outcome::Same));
        assert_eq!(
            early("active", A, Some(&A.to_uppercase()), H, &[]),
            Some(Outcome::Same)
        );
        assert_eq!(early("active", H, Some(A), H, &[]), Some(Outcome::Same));
        assert_eq!(
            early("active", B, Some(A), H, &[B.to_owned()]),
            Some(Outcome::Repeat)
        );
        assert_eq!(early("active", B, Some(A), H, &[]), None);
        assert_eq!(early("blocked", B, None, H, &[]), None);
    }

    #[test]
    fn gate_wakes_only_through_every_door() {
        assert_eq!(gate(false, true, true, false, true), Outcome::NotAgent);
        assert_eq!(gate(true, false, true, false, true), Outcome::Hidden);
        assert_eq!(gate(true, true, false, false, true), Outcome::NotInvokable);
        assert_eq!(gate(true, true, true, true, true), Outcome::Already);
        assert_eq!(gate(true, true, true, false, true), Outcome::Woken);
        assert_eq!(gate(true, true, true, false, false), Outcome::Off);
        // 꺼져 있어도 문은 그대로 본다 — 못 깨울 담당은 「안 깨운 건수」에 들지 않는다.
        assert_eq!(gate(true, false, true, false, false), Outcome::Hidden);
        assert!(Outcome::Off.eligible() && Outcome::Woken.eligible());
        assert!(!Outcome::Hidden.eligible() && !Outcome::Same.eligible());
    }

    #[test]
    fn event_carries_ids_and_branch_only() {
        let mut j = Judged {
            step: "s3".into(),
            assignee: Some(B.into()),
            channel: A.into(),
            root: A.into(),
            outcome: Outcome::Off,
            on: false,
            trial: false,
        };
        let e = event(H, &j);
        assert_eq!(e.kind, "ask.step_wake");
        assert_eq!(e.value, Some(1));
        assert_eq!(e.ref_id.as_deref(), Some(H));
        assert_eq!(e.account_id.as_deref(), Some(B));
        assert_eq!(
            e.detail.unwrap(),
            json!({ "outcome": "off", "step": "s3", "mode": "off" })
        );
        // 시험 값이 적용된 줄에만 표지가 붙는다.
        (j.outcome, j.on, j.trial) = (Outcome::Woken, true, true);
        assert_eq!(
            event(H, &j).detail.unwrap(),
            json!({ "outcome": "woken", "step": "s3", "mode": "on", "trial": true })
        );
    }

    #[test]
    fn steps_sql_reads_card_links_of_the_cards_thread() {
        assert!(STEPS_SQL.contains("tp.root_id = coalesce(m.thread_root_id, m.id)"));
        assert!(STEPS_SQL.contains("l->>'kind' = 'card'"));
        assert!(STEPS_SQL.contains("order by t.ord limit 8") && MAX_STEPS == 8);
    }
}
