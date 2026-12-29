//! 계획 단계에 이은 카드에 사람이 답해 그 단계의 담당이 깼을 때([`super::ask_step_wake`]) 담당이 잇는 일. 카드의 일은 카드를 세운 에이전트의 것이라
//! 그대로 주지 않고, 카드를 세운 에이전트가 **그 단계로 그 담당에게 맡긴 위임**이 세운 담당 자신의 일만 잇는다. 새 일을 세우지 않는다.
//!
//! - 답할 때([`at_answer`]): 이미 맡긴 위임(열린 것, 없으면 보고된 것)이 있으면 그 일을 깨움에 적는다.
//! - 답 뒤에([`fill`]): 그 답으로 깨어 일이 빈 채 도는(또는 아직 시작하지 않은) 턴이 하나 있는데 같은 단계로 위임이 서면, 그 일을 임대와 깨움에
//!   적는다. 위임이 커밋된 뒤 따로 돌고, 실패해도 위임은 그대로다. 적힌 일은 덮지 않는다. 그러면 두 턴이 일 하나를 함께 가져, 한쪽을 멈추면 그 일의
//!   취소가 다른 쪽에도 미친다.
//!
//! 두 길의 조건은 같다([`own_piece`]). 하나라도 어긋나거나 못 읽으면 비운다:
//!
//! - 보통 카드를 그 원본에서 직접 골라 답했고(권한·머지·멈춤·막힘 카드와 거울, 일괄·글로 한 답은 아니다), 답한 사람이 카드의 일을 시킨 사람이다.
//! - 후보 위임의 일과 카드의 일이 모두 같은 묶음([`super::wake_origin::BUNDLE_SQL`])이고 살아 있다.
//! - 그 위임보다 나중에 둘 사이에 맡긴 것 가운데 멈춘 것이 없다([`super::wake_origin::STOPPED_LATER_SQL`]).
//! - 그 위임을 건 뒤 그 스레드에서 둘의 턴을 멈춘 기록이 없다 — 카드가 서기 전의 멈춤도 센다([`super::wake_origin::PAIR_STOPPED_SQL`]).
//! - 카드가 선 뒤 카드의 스레드와 처음 시킨 스레드에서 멈춘 기록이 없고, 두 스레드에 자동화의 글이 없다([`CLEAR_SQL`]).
//!
//! 이었든 비웠든 측정([`KIND_STEP_WORK`])에 남긴다.
use super::wake_origin::{
    BUNDLE_SQL, CARD_ANSWER_SQL, STOPPED_LATER_SQL, canceled, pair_stopped, person_stop, read,
    read_all, read_unjitted, work_and_call,
};
use sqlx::{PgConnection, PgPool};
use std::sync::atomic::{AtomicBool, Ordering};

/// [`super::wake_origin::AUTH_WORK_PRIVILEGES`] 에 더해 드는 읽기. 없으면 단계 담당의 일은 지금까지처럼 빈다.
pub const STEP_WORK_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_plan.root_id", "SELECT"),
    ("thread_plan.doc", "SELECT"),
    ("permission_request", "SELECT"),
    ("wake.origin", "SELECT"),
    ("wake.state", "SELECT"),
    ("wake.created_at", "SELECT"),
    ("auth_work.canceled_at", "SELECT"),
    ("account.disabled_at", "SELECT"),
    ("account.last_off_at", "SELECT"),
    ("audit_log.action", "SELECT"),
    ("audit_log.target", "SELECT"),
    ("audit_log.at", "SELECT"),
    ("audit_log.detail", "SELECT"),
];

/// 도는 턴의 빈 일을 채우는 데 더 드는 권한. 없으면 [`fill`] 만 꺼진다 — 다른 잇기는 그대로다.
pub const FILL_PRIVILEGES: &[(&str, &str)] = &[("secret_turn_lease.auth_work_id", "UPDATE")];

static READY: AtomicBool = AtomicBool::new(false);
static FILL_READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`STEP_WORK_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 기동 때 [`FILL_PRIVILEGES`] 도 있으면 켠다([`enable`] 도 켜져 있어야 돈다).
pub fn enable_fill() {
    FILL_READY.store(true, Ordering::Relaxed);
}

/// 단계 담당의 일 한 건 — `account_id` 는 담당, `ref_id` 는 카드, `value` 는 이었으면 1·비웠으면 0. `detail`: `way`(`answer` 답할 때 · `call` 답 뒤의
/// 위임) · `why`(비운 까닭) · `work`(이은 일).
pub const KIND_STEP_WORK: &str = "auth_work.step_answer";

/// 카드 글 `$m` 이 이어진 계획 단계 가운데 담당이 `$agent` 인 것들의 id.
macro_rules! steps {
    ($m:literal, $agent:literal) => {
        concat!(
            "(select st->>'id' from thread_plan tp \
               cross join lateral jsonb_array_elements(\
                 case when jsonb_typeof(tp.doc->'steps') = 'array' then tp.doc->'steps' else '[]'::jsonb end) st \
              where tp.root_id = coalesce(",
            $m,
            ".thread_root_id, ",
            $m,
            ".id) and lower(st->>'assigneeId') = ",
            $agent,
            "::text and exists (select 1 from jsonb_array_elements(\
                 case when jsonb_typeof(st->'links') = 'array' then st->'links' else '[]'::jsonb end) k \
                where k->>'kind' = 'card' and lower(k->>'messageId') = ",
            $m,
            ".id::text))"
        )
    };
}

/// 카드 `$1` 이 보통 카드이고 `$3` 이 그 원본에서 직접 골라 답했으면 `<카드를 세운 에이전트>:<스레드>`. `$2` 는 담당 — 카드를 세운 이면 아니다.
pub const CARD_SQL: &str = "select m.author_id::text || ':' || coalesce(m.thread_root_id, m.id)::text from message m \
      where m.id = $1::uuid and m.deleted_at is null and m.author_id <> $2::uuid \
        and m.meta->>'kind' = 'ask' and m.meta->'ask'->>'answeredBy' = $3 and m.meta->'ask'->>'answeredWith' is not null \
        and m.meta->'ask'->>'answeredVia' is null and m.meta->'ask'->>'mirrorOf' is null \
        and not (m.meta ?| array['permissionRequest', 'permissionMirror', 'mergeDenial', 'loopStall', 'stuckCard']) \
        and not exists (select 1 from permission_request q where q.card_message_id = m.id)";

/// 카드 `$1` 을 세운 에이전트가 그 카드의 단계로 담당 `$2` 에게 `report` 로 맡긴 위임마다 한 줄, 새것부터 — `<담당의 일>:<위임>`, 일이 적혀 있지
/// 않으면 null. 열린 것이 하나라도 있으면 열린 것만, 없으면 보고된 것만이다.
pub const PIECES_SQL: &str = concat!(
    "with had as materialized (\
       select d.id, d.created_at, i.outcome, k.id as work from message m \
         join team_delegation d on d.lead_account_id = m.author_id and d.thread_root_id = coalesce(m.thread_root_id, m.id) \
          and d.close_on = 'report' and d.plan_step_id in ",
    steps!("m", "$2"),
    " join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = $2::uuid \
         left join auth_work k on k.delegation_id = d.id and k.assignee_account_id = i.delegate_account_id \
        where m.id = $1::uuid and (i.outcome is null or i.outcome = 'reported')) \
     select h.work::text || ':' || h.id::text from had h \
      where h.outcome is null or not exists (select 1 from had o where o.outcome is null) \
      order by h.created_at desc, h.id desc"
);

/// 카드 `$1` 이 선 뒤 스레드 `$3` 에서 사람이 턴을 멈췄거나 담당 `$2` 의 턴을 누구든 멈췄으면 `person_stopped`, 그 스레드에 자동화의 글이 있으면
/// `automation`, 둘 다 아니면 `ok`. 채널은 **그 스레드의 것**과 견주고, 채널·스레드가 안 적힌 감사 줄도 센다. 카드나 스레드가 없으면 줄이 없다(모름).
pub const CLEAR_SQL: &str = concat!(
    "select case \
              when exists (select 1 from message t where (t.id = h.id or t.thread_root_id = h.id) and t.meta ? 'automation') \
                then 'automation' \
              when exists (select 1 from audit_log a where a.action = 'agent.turn.canceled' and (a.target = $2 or (",
    person_stop!(),
    ")) and a.at >= m.created_at \
                      and coalesce(a.detail->>'channelId', h.channel_id::text) = h.channel_id::text \
                      and coalesce(a.detail->>'threadRootId', $3) = $3) then 'person_stopped' \
              else 'ok' end \
       from message m join message h on h.id = $3::uuid where m.id = $1::uuid"
);

/// 위임 `$1` 의 담당마다, 그 위임의 단계에 이은 카드의 답으로만 깨어 일이 빈 턴 — `<담당>:<카드>:<답한 사람>:<임대>`. 아직 시작하지 않은 턴이면 임대가
/// 빈다(한 시간 안의 깨움만). 끝난 턴과 일이 적힌 턴은 없다.
pub const TARGETS_SQL: &str = concat!(
    "with d as materialized (\
       select d.lead_account_id, d.thread_root_id, d.plan_step_id, i.delegate_account_id as agent \
         from team_delegation d join team_delegation_item i on i.delegation_id = d.id \
        where d.id = $1::uuid and d.close_on = 'report' and d.plan_step_id is not null \
          and i.outcome is null and i.delegate_account_id <> d.lead_account_id), \
     t as (\
       select d.agent, l.cause_message_id as card, l.id as lease from d \
         join secret_turn_lease l on l.agent_id = d.agent and l.thread_root_id = d.thread_root_id \
          and l.auth_work_id is null and l.ended_at is null and l.expires_at > now() \
       union \
       select d.agent, w.message_id, null::uuid from d \
         join wake w on w.account_id = d.agent and w.state in ('pending', 'delivered') and w.origin = 'ask_step' \
          and w.created_at > now() - interval '1 hour' \
        where not exists (select 1 from secret_turn_lease l where l.agent_id = w.account_id and l.cause_message_id = w.message_id)) \
     select t.agent::text || ':' || m.id::text || ':' || coalesce(m.meta->'ask'->>'answeredBy', '') || ':' || coalesce(t.lease::text, '') \
       from t join d on d.agent = t.agent \
       join message m on m.id = t.card and m.author_id = d.lead_account_id and coalesce(m.thread_root_id, m.id) = d.thread_root_id \
      where d.plan_step_id in ",
    steps!("m", "t.agent"),
    " and (select count(*) > 0 and bool_and(w.origin = 'ask_step' and w.auth_work_id is null) from wake w \
            where w.account_id = t.agent and w.message_id = m.id and w.state <> 'canceled') \
      order by 1"
);

/// 비어 있고 살아 있는 임대 `$1` 을 잠근다. 다른 트랜잭션이 쥐고 있으면 기다리지 않고 줄이 없다.
const HOLD_LEASE_SQL: &str = "select l.id::text from secret_turn_lease l \
      where l.id = $1::uuid and l.auth_work_id is null and l.ended_at is null and l.expires_at > now() for update skip locked";

/// 임대 `$1` 이 비었고 살아 있을 때만 일 `$2` 를 적는다 — 이미 선 임대의 일을 쓰는 문장은 이것 하나다.
const FILL_LEASE_SQL: &str = "update secret_turn_lease l set auth_work_id = $2::uuid \
      where l.id = $1::uuid and l.auth_work_id is null and l.ended_at is null and l.expires_at > now() returning l.id::text";

/// 담당 `$1` 이 카드 `$2` 의 답으로 깬 깨움에도 같은 일 `$3` 을 적는다 — 임대를 다시 받아도 잇는다. 잠긴 줄은 건너뛴다.
const FILL_WAKE_SQL: &str = "update wake k set auth_work_id = $3::uuid \
      where k.id in (select w.id from wake w where w.account_id = $1::uuid and w.message_id = $2::uuid and w.origin = 'ask_step' \
               and w.state <> 'canceled' and w.auth_work_id is null for update skip locked) returning k.id::text";

/// 카드 `card` 의 답으로 깬 담당 `agent` 자신의 일과 그 위임. 하나라도 어긋나거나 못 읽으면 까닭이다. 멈춤은 마지막에 본다.
async fn own_piece(
    conn: &mut PgConnection,
    card: &str,
    agent: &str,
    actor: &str,
) -> Result<(String, String), &'static str> {
    let at = read(conn, "step card", CARD_SQL, &[card, agent, actor])
        .await
        .ok_or("card")?;
    let (author, thread) = at.split_once(':').ok_or("card")?;
    let base = read(conn, "step answer", CARD_ANSWER_SQL, &[card, author, actor])
        .await
        .ok_or("card_work")?;
    let bundle = read(conn, "step bundle", BUNDLE_SQL, &[&base])
        .await
        .ok_or("bundle_unknown")?;
    let root = bundle.split(':').nth(1).ok_or("bundle_unknown")?;
    let pieces = read_all(conn, "step pieces", PIECES_SQL, &[card, agent])
        .await
        .ok_or("unread")?;
    let mut picked = None;
    for p in pieces {
        let (work, call) = p
            .as_deref()
            .and_then(work_and_call)
            .ok_or("piece_unknown")?;
        if read(conn, "step bundle", BUNDLE_SQL, &[&work])
            .await
            .as_ref()
            != Some(&bundle)
        {
            return Err("other_bundle");
        }
        picked.get_or_insert((work, call));
    }
    let (work, call) = picked.ok_or("no_piece")?;
    let binds = [author, agent, thread, call.as_str()];
    let later = read_unjitted(conn, "stopped later", STOPPED_LATER_SQL, &binds).await;
    if later.as_deref() != Some("false") {
        return Err("later_stopped");
    }
    for w in [&base, &work] {
        if canceled(conn, w).await != Some(false) {
            return Err("work_stopped");
        }
    }
    for t in [thread, root] {
        match read(conn, "step stops", CLEAR_SQL, &[card, agent, t])
            .await
            .as_deref()
        {
            Some("ok") => {}
            Some("automation") => return Err("automation"),
            Some(_) => return Err("person_stopped"),
            None => return Err("unread"),
        }
    }
    if pair_stopped(conn, &call, agent).await {
        return Err("piece_stopped");
    }
    Ok((work, call))
}

fn note(way: &str, card: &str, agent: &str, got: &Result<String, &'static str>) {
    super::measure::record(super::measure::Event {
        kind: KIND_STEP_WORK,
        account_id: Some(agent.to_owned()),
        channel_id: None,
        thread_root_id: None,
        ref_id: Some(card.to_owned()),
        value: Some(i64::from(got.is_ok())),
        detail: Some(serde_json::json!({
            "way": way, "why": got.as_ref().err(), "work": got.as_ref().ok(),
        })),
    });
}

/// 카드 `card` 에 `actor` 가 답해 단계 담당 `agent` 가 깰 때 이을 일. `actor` 는 서버가 확인한, 답한 계정이다.
pub(super) async fn at_answer(
    conn: &mut PgConnection,
    card: &str,
    agent: &str,
    actor: &str,
) -> Option<String> {
    if !READY.load(Ordering::Relaxed) {
        return None;
    }
    let got = own_piece(conn, card, agent, actor).await.map(|(w, _)| w);
    note("answer", card, agent, &got);
    got.ok()
}

/// 방금 커밋된 위임 `delegation` 의 일을, 그 단계 카드의 답으로 깨어 일이 빈 턴에도 적는다. 던지지 않고, 오래 걸리면 그만둔다.
pub async fn fill(pool: &PgPool, delegation: &str) {
    if !READY.load(Ordering::Relaxed) || !FILL_READY.load(Ordering::Relaxed) {
        return;
    }
    let limit = std::time::Duration::from_secs(2);
    match tokio::time::timeout(limit, fill_all(pool, delegation)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("step work: fill failed ({})", crate::db_trace::kind(&e)),
        Err(_) => eprintln!("step work: fill timed out"),
    }
}

async fn fill_all(pool: &PgPool, delegation: &str) -> sqlx::Result<()> {
    let mut conn = pool.acquire().await?;
    let found = read_all(&mut conn, "step targets", TARGETS_SQL, &[delegation]).await;
    drop(conn);
    let found: Vec<String> = found.unwrap_or_default().into_iter().flatten().collect();
    let mut by_agent: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for t in &found {
        if let Some((agent, _)) = t.split_once(':') {
            by_agent.entry(agent).or_default().push(t);
        }
    }
    for (agent, targets) in by_agent {
        let got = match targets[..] {
            [one] => fill_one(pool, delegation, agent, one).await?,
            _ => Err("many"),
        };
        for card in targets.iter().filter_map(|t| t.split(':').nth(1)) {
            note("call", card, agent, &got);
        }
    }
    Ok(())
}

/// 담당 `agent` 의 턴 하나 `target`([`TARGETS_SQL`] 의 줄)을 채운다 — 임대를 잠근 뒤 후보를 다시 읽어 그대로이고 하나뿐일 때만.
async fn fill_one(
    pool: &PgPool,
    delegation: &str,
    agent: &str,
    target: &str,
) -> sqlx::Result<Result<String, &'static str>> {
    let parts: Vec<&str> = target.split(':').collect();
    let [_, card, actor, lease] = parts[..] else {
        return Ok(Err("unread"));
    };
    let mut tx = pool.begin().await?;
    if !lease.is_empty()
        && read(&mut tx, "step lease", HOLD_LEASE_SQL, &[lease])
            .await
            .is_none()
    {
        return Ok(Err("busy"));
    }
    let Some(now) = read_all(&mut tx, "step targets", TARGETS_SQL, &[delegation]).await else {
        return Ok(Err("unread"));
    };
    let mine: Vec<&str> = now
        .iter()
        .flatten()
        .map(String::as_str)
        .filter(|t| t.split(':').next() == Some(agent))
        .collect();
    if mine != [target] {
        return Ok(Err("many"));
    }
    let work = match own_piece(&mut tx, card, agent, actor).await {
        Ok((work, call)) if call == delegation => work,
        Ok(_) => return Ok(Err("other_piece")),
        Err(why) => return Ok(Err(why)),
    };
    if !lease.is_empty()
        && read(&mut tx, "step fill", FILL_LEASE_SQL, &[lease, &work])
            .await
            .is_none()
    {
        return Ok(Err("busy"));
    }
    let binds = [agent, card, work.as_str()];
    let woke = read_all(&mut tx, "step fill wake", FILL_WAKE_SQL, &binds).await;
    if lease.is_empty() && woke.is_none_or(|w| w.is_empty()) {
        return Ok(Err("busy"));
    }
    tx.commit().await?;
    Ok(Ok(work))
}
