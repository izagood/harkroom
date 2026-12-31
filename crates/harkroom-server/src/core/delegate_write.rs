//! 의무(`team_delegation`)의 **쓰기** — 게이트를 다 지난 `agent.call`(자기 조각 포함)의 위임을
//! [`super::msg_post::post_tx`] 안에서 **글과 같은 tx** 로 만든다.
//!
//! - TS 는 글을 커밋한 뒤 다른 tx 로 의무를 만든다(그 사이 실패하면 `delegation_failed` — 글만 남는다). Rust 는 한 tx 라 그 창이 없다:
//!   의무를 못 만들면 글도 남지 않고 TS 로 넘긴다. 성공한 결과는 같다.
//! - 문장은 전부 TS 상수를 골든(`delegation_insert`·`delegation_item_insert`·`delegate_supersede`·`delegate_mark_settled_quietly`·
//!   `delegate_inbox_convert`·`delegate_inbox_insert`)으로 받는다.
//! - 새 의무에는 `team_id` 를 적지 않는다(팀 명단 갈래는 걷혔다, U5) — 칸은 옛 행의 기록으로만 남는다.
//!   `kind` 는 언제나 `'delegate'`. 사슬 상한(`delegationChainCapped`)은 어느 갈래에서도 보지 않는다(O1 — TS 와 여기서 갈린다).
use serde_json::Value;
use sqlx::PgConnection;
use std::sync::OnceLock;

/// 이 갈래가 글 쓰기 권한([`super::msg_post::MESSAGE_POST_PRIVILEGES`]·`MCP_POST_EXTRA_PRIVILEGES`) 위에 더 쓰는 권한.
/// 하나라도 없으면 게이트를 지난 위임은 지금처럼 TS 로 넘긴다(fail-closed). inbox INSERT·`team_delegation(_item)` INSERT 는
/// 부름·암묵 위임 묶음에 이미 있다.
pub const DELEGATE_WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "INSERT"),
    ("team_delegation_item", "INSERT"),
    ("team_delegation_item.closed_reason", "UPDATE"),
    ("inbox.reason", "UPDATE"),
    ("inbox.team_id", "UPDATE"),
];

/// 같은 tx 에서 만들 위임 — 게이트를 지난 대상(접속한 에이전트)만.
#[derive(Debug)]
pub(crate) struct Plan<'a> {
    /// `to` 순서의 대상 계정 id(중복 없음).
    pub(crate) delegate_ids: &'a [String],
    /// 무엇으로 닫히나(마이그레이션 183) — 자기 조각은 언제나 [`CloseOn::Report`].
    pub(crate) close_on: CloseOn,
    /// 이 의무가 걸린 계획 단계(`team_delegation.plan_step_id`) — `agent.call` 만 채운다([`call_plan_step`]).
    pub(crate) plan_step_id: Option<&'a str>,
    /// 이 위임이 건드릴 경로(정규화를 지난 것, [`super::delegation_paths`]) — 안 적었으면 빈 목록.
    pub(crate) paths: &'a [String],
    /// 결과를 돌려줄 다른 스레드(채널, 스레드 머리) — [`super::call_report_to`] 가 정한 것. 없으면 칸을 비운다.
    pub(crate) report_to: Option<(&'a str, &'a str)>,
    /// 이 부름이 어느 의무를 하다가 선 것인지(부모 위임 id) — [`super::call_parent`] 가 정한 것. 모르면 칸을 비운다.
    pub(crate) parent: Option<&'a str>,
}

/// `agent.call` 의 의무 있는 부름(U1) — 담당은 글 tx 안의 멘션 판정이 정한다([`super::msg_post::Origin::call_obligation`]).
#[derive(Debug)]
pub(crate) struct CallObligation<'a> {
    /// `to` 가 가리킨, 접속한 에이전트 (계정 id, handle) — `to` 순서, 겹침 없음.
    pub(crate) targets: &'a [(String, String)],
    /// 접속하지 않아 부르지 않은 대상의 handle — 글 `meta.delegation.unreachable` 에만 싣는다.
    pub(crate) unreachable: &'a [String],
    pub(crate) close_on: CloseOn,
    /// `planStepId` 인자 — 부르는 쪽이 그 스레드 계획에 있는 단계인지 이미 봤다.
    pub(crate) plan_step: Option<&'a str>,
    /// 그 스레드의 계획 문서(`thread_plan.doc`) — 인자가 비었을 때 단계를 미루어 잡는 데 쓴다. 계획이 없으면 없음.
    pub(crate) plan_doc: Option<&'a Value>,
    /// `expect` 를 비워 기본값(`report`)으로 선 의무인가 — 측정([`super::measure::obligation_created`])에만 쓴다.
    pub(crate) expect_omitted: bool,
    /// `paths` 인자 — 부르는 쪽이 이미 정규화했다. 안 적었으면 빈 목록.
    pub(crate) paths: &'a [String],
    /// `reportTo` 인자 (채널, 스레드 머리) — 부르는 쪽이 이미 검사했고 앵커와 다르다. 없으면 서버가 원인으로 정한다.
    pub(crate) report_to: Option<(String, String)>,
}

/// `agent.call` 의 의무가 걸리는 계획 단계. 순서: ① 인자(`planStepId`)가 그 계획에 있는 단계면 그것 → ② 담당마다
/// [`implicit_delegation::plan_step_for`](본문의 단계 링크 → 담당의 진행 중 단계 하나 → 담당의 안 끝난 단계 하나)로 미루어 잡고,
/// 담당 모두가 **같은 한 단계**를 가리킬 때만 그것 → ③ 모르면 비운다. 틀린 단계에 잇느니 비우는 쪽이다.
pub(crate) fn call_plan_step(
    explicit: Option<&str>,
    doc: Option<&Value>,
    thread_root_id: &str,
    delegate_ids: &[String],
    body: &str,
) -> Option<String> {
    let doc = doc?;
    if let Some(want) = explicit {
        return plan_has_step(doc, want).then(|| want.to_owned());
    }
    let mut found: Option<String> = None;
    for d in delegate_ids {
        let step = super::implicit_delegation::plan_step_for(doc, thread_root_id, d, body)?;
        match &found {
            None => found = Some(step),
            Some(f) if *f == step => {}
            Some(_) => return None,
        }
    }
    found
}

/// 계획 문서에 그 id 의 단계가 있나.
pub(crate) fn plan_has_step(doc: &Value, step_id: &str) -> bool {
    doc.get("steps")
        .and_then(Value::as_array)
        .is_some_and(|steps| {
            steps
                .iter()
                .any(|s| s.get("id").and_then(Value::as_str) == Some(step_id))
        })
}

/// 의무를 닫는 조건 — `team_delegation.close_on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseOn {
    /// 담당의 `message.report`·`message.fail`·기한·중단.
    Report,
    /// 담당이 그 스레드에 쓴 첫 답글(`agent.call` 의 `expect: "reply"`).
    Reply,
}

impl CloseOn {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            CloseOn::Report => "report",
            CloseOn::Reply => "reply",
        }
    }
}

/// 새 위임 `$3` 이 대체할 수 있는 앞 위임(위임자 `$2` 가 스레드 `$1` 에서 담당들 `$4` 가운데 하나에게 넘겨 아직 열린 것)을 만든 순서로 한 번에
/// 잠근다 — 위임을 닫는 다른 길과 같은 순서이고, 위임 다음에 의무를 만지는 순서도 같다. 무엇을 대체할지는 대체하는 문장이 정한다.
pub const HOLD_SUPERSEDED_SQL: &str = "select d.id::text from team_delegation d \
      where d.thread_root_id = $1::uuid and d.lead_account_id = $2::uuid and d.id <> $3::uuid \
        and exists (select 1 from team_delegation_item i where i.delegation_id = d.id \
                       and i.delegate_account_id = any($4::uuid[]) and i.outcome is null) \
      order by d.created_at, d.id for no key update of d";

struct Sql {
    insert: String,
    insert_close_on: String,
    item: String,
    supersede: String,
    settled: String,
    convert: String,
    inbox: String,
}

fn sql() -> &'static Sql {
    static S: OnceLock<Sql> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_string()
        };
        Sql {
            insert: frag("delegation_insert"),
            insert_close_on: frag("delegation_insert_close_on"),
            item: frag("delegation_item_insert"),
            supersede: frag("delegate_supersede"),
            settled: frag("delegate_mark_settled_quietly"),
            convert: frag("delegate_inbox_convert"),
            inbox: frag("delegate_inbox_insert"),
        }
    })
}

/// 의무 행(`team_delegation`) 하나를 적는다 — 의무를 세우는 모든 문(`agent.call`·맨 앞 멘션)이 이 한 곳을 지난다(U4).
/// `kind` 는 생김새(`delegate`·`mention`), `close_on` 은 닫는 조건. 돌려주는 것은 위임 id.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn insert_row(
    conn: &mut PgConnection,
    message_id: &str,
    team_id: Option<&str>,
    lead_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    kind: &str,
    plan_step_id: Option<&str>,
    close_on: CloseOn,
    paths: &[String],
    report_to: Option<(&str, &str)>,
    parent: Option<&str>,
) -> Result<String, sqlx::Error> {
    let s = sql();
    // 부모를 아는 부름만 새 칸(232)을 이름으로 부른다 — 칸이 없는 DB 에서는 부르는 쪽이 부모를 비워 온다.
    if let Some(p) = parent.filter(|_| super::call_parent::write_ready()) {
        let rt = report_to.filter(|_| super::call_report_to::write_ready());
        return sqlx::query_scalar(super::call_parent::INSERT_WITH_PARENT_SQL)
            .bind(message_id)
            .bind(team_id)
            .bind(lead_id)
            .bind(channel_id)
            .bind(thread_root_id)
            .bind(kind)
            .bind(plan_step_id)
            .bind(close_on.as_str())
            .bind(paths)
            .bind(rt.map(|(c, _)| c))
            .bind(rt.map(|(_, r)| r))
            .bind(p)
            .fetch_one(&mut *conn)
            .await;
    }
    // 보고처가 있는 부름만 새 칸(231)을 이름으로 부른다 — 칸이 없는 DB 에서는 부르는 쪽이 보고처를 비워 온다.
    if let Some((rc, rt)) = report_to.filter(|_| super::call_report_to::write_ready()) {
        return sqlx::query_scalar(super::call_report_to::INSERT_WITH_REPORT_TO_SQL)
            .bind(message_id)
            .bind(team_id)
            .bind(lead_id)
            .bind(channel_id)
            .bind(thread_root_id)
            .bind(kind)
            .bind(plan_step_id)
            .bind(close_on.as_str())
            .bind(paths)
            .bind(rc)
            .bind(rt)
            .fetch_one(&mut *conn)
            .await;
    }
    // 경로를 적은 위임만 새 칸(212)을 이름으로 부른다 — 안 적은 위임은 아래 옛 문장 그대로라 칸이 없는 DB 에서도 돈다.
    if !paths.is_empty() {
        return sqlx::query_scalar(super::delegation_paths::INSERT_WITH_PATHS_SQL)
            .bind(message_id)
            .bind(team_id)
            .bind(lead_id)
            .bind(channel_id)
            .bind(thread_root_id)
            .bind(kind)
            .bind(plan_step_id)
            .bind(close_on.as_str())
            .bind(paths)
            .fetch_one(&mut *conn)
            .await;
    }
    // 닫는 조건이 기본(`report`)이면 옛 문장 그대로다 — 새 칸(183)이 아직 없는 DB 에서도 돈다.
    let q = match close_on {
        CloseOn::Report => sqlx::query_scalar(s.insert.as_str()),
        CloseOn::Reply => sqlx::query_scalar(s.insert_close_on.as_str()),
    };
    let q = q
        .bind(message_id)
        .bind(team_id)
        .bind(lead_id)
        .bind(channel_id)
        .bind(thread_root_id)
        .bind(kind)
        .bind(plan_step_id);
    match close_on {
        CloseOn::Report => q,
        CloseOn::Reply => q.bind(close_on.as_str()),
    }
    .fetch_one(&mut *conn)
    .await
}

/// 의무 하나와 담당별 항목·부름을 만든다(`kind = 'delegate'`, `team_id` 는 비운다). `v2` 는 위임 스위치(알 때만 이 갈래가 돈다). 돌려주는 것은 위임 id.
/// `turn_work` 는 이 위임을 건 턴의 권한용 일([`super::wake_origin::turn_work`]) — 모르면 `None`. `cause` 는 그 턴의 원인 글이다. 보고 장부는 둘 다 읽는다.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn create(
    conn: &mut PgConnection,
    v2: bool,
    message_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    lead_id: &str,
    plan: &Plan<'_>,
    turn_work: Option<&str>,
    cause: Option<&str>,
) -> Result<String, sqlx::Error> {
    let s = sql();
    let id = insert_row(
        conn,
        message_id,
        None,
        lead_id,
        channel_id,
        thread_root_id,
        "delegate",
        plan.plan_step_id,
        plan.close_on,
        plan.paths,
        plan.report_to,
        plan.parent,
    )
    .await?;
    // 처음 요청한 스레드와 보고 의무(307, 적기만) — 실패해도 위임은 선다.
    super::report_ledger::opened(
        conn,
        &id,
        lead_id,
        cause,
        turn_work,
        channel_id,
        thread_root_id,
    )
    .await;
    // 자기 조각은 대체하지 않으므로 뺀다.
    let others: Vec<&str> = plan
        .delegate_ids
        .iter()
        .map(String::as_str)
        .filter(|d| *d != lead_id)
        .collect();
    if v2 && !others.is_empty() {
        sqlx::query(HOLD_SUPERSEDED_SQL)
            .bind(thread_root_id)
            .bind(lead_id)
            .bind(&id)
            .bind(&others)
            .execute(&mut *conn)
            .await?;
    }
    for d in plan.delegate_ids {
        // TS `supersedePrevious` — v1 에서 같은 스레드·같은 담당의 앞 의무(열린·보고된)는 대체된다. 깨우지 않는다.
        // U1: **같은 넘긴 쪽**이 세운 앞 의무만 대체한다 — 남이 그 담당에게 넘긴 의무는 내 새 부름으로 닫히지 않는다.
        // F1a 자기 조각(담당 = 위임자)은 대체하지 않는다 — 내가 위에서 받은 의무와 앞서 세운 자기 조각이 열린 채 남는다.
        // r1: 이미 보고된(`reported`) 앞 의무는 대체하지 않는다(결말을 덮지 않는다) — 열린 의무만.
        // F3′: 스위치가 `on` 이면 같은 계획 단계(둘 다 단계 없음 포함)의 앞 의무만 대체한다. 단계가 다르면 둘 다 열린 채 둔다.
        if v2 && d != lead_id {
            // DQ1 그림자 — 대체되기 직전의 앞 의무(열림·보고됨, 턴이 돌고 있었나)를 다른 연결로 읽어 둔다. 꺼져 있으면 읽지 않는다.
            let queue = super::delegation_queue::mode_for(d);
            let peeked = super::delegation_queue::peek(queue, thread_root_id, d, lead_id).await;
            let closed: Vec<String> = sqlx::query_scalar(s.supersede.as_str())
                .bind(thread_root_id)
                .bind(d)
                .bind(&id)
                .bind(lead_id)
                .bind(queue.same_step)
                .bind(plan.plan_step_id)
                .fetch_all(&mut *conn)
                .await?;
            // A1 측정 — 위임 결말(새 위임이 앞 의무를 대체). 기록만.
            super::measure::delegation_outcomes(&closed, "closed", Some("superseded"));
            // DQ1 그림자 — 실제로 대체된 앞 의무마다 한 줄. 기록만.
            super::delegation_queue::note(queue, &peeked, &closed, d, thread_root_id);
            // D1 그림자 — 대체된 앞 의무의 하위 작업을 접는다. 이 tx 밖(다른 연결)에서 돈다. 기록만.
            super::work_shadow::delegation_closed(&closed, Some(d), "closed", Some("superseded"));
            if !closed.is_empty() {
                sqlx::query(s.settled.as_str())
                    .bind(&closed)
                    .execute(&mut *conn)
                    .await?;
                // 대체된 앞 위임 글의 열린 목록에서 이 담당을 빼고 화면에 알린다.
                super::turn_settle::sync_open_announce(conn, &closed).await?;
                super::report_ledger::superseded(conn, &closed, d, &id).await;
            }
        }
        sqlx::query(s.item.as_str())
            .bind(&id)
            .bind(d)
            .execute(&mut *conn)
            .await?;
        // 본문 멘션이 이미 만든 `mention` 부름을 위임 부름으로 바꿔 단다. 없으면 새로.
        let converted = sqlx::query(s.convert.as_str())
            .bind(d)
            .bind(message_id)
            .bind(None::<&str>)
            .execute(&mut *conn)
            .await?;
        if converted.rows_affected() == 0 {
            sqlx::query(s.inbox.as_str())
                .bind(d)
                .bind(message_id)
                .bind(None::<&str>)
                .execute(&mut *conn)
                .await?;
        }
        // 권한용 하위 일(282, 적기만) — 넘긴 턴의 일 아래. 모르면 비운다.
        let stamp = super::wake_origin::delegated(conn, &id, d, turn_work).await;
        // 넣었든 바꿔 적었든 깨움 행을 맞춘다(없으면 넣고, 사유가 바뀌었으면 고친다).
        super::wake_write::along_one(conn, message_id, d, &stamp).await?;
        // W1 — 이 깨움을 낳은 위임 id 를 깨움 행에 찍는다(찍기만, 읽는 곳은 W2).
        super::delegation_thread::stamp_wake(conn, message_id, d, &id).await;
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_plan_step_prefers_explicit_then_inference() {
        use serde_json::json;
        let root = "11111111-1111-4111-8111-111111111111";
        let (a, b) = ("a".to_owned(), "b".to_owned());
        let doc = json!({ "steps": [
            { "id": "s1", "assigneeId": "a", "state": "active" },
            { "id": "s2", "assigneeId": "a", "state": "pending" },
            { "id": "s3", "assigneeId": "b", "state": "active" },
            { "id": "s4", "assigneeId": "b", "state": "active" },
            { "id": "s5", "assigneeId": "c", "state": "done" },
        ]});
        let one = std::slice::from_ref(&a);
        // ① 인자가 먼저다 — 담당의 진행 중 단계가 따로 있어도, 남의 단계·끝난 단계여도 적은 대로.
        assert_eq!(
            call_plan_step(Some("s2"), Some(&doc), root, one, ""),
            Some("s2".into())
        );
        assert_eq!(
            call_plan_step(Some("s5"), Some(&doc), root, one, ""),
            Some("s5".into())
        );
        // 계획에 없는 단계·계획 없음은 비운다(미루어 잡지 않는다).
        assert_eq!(call_plan_step(Some("s9"), Some(&doc), root, one, ""), None);
        assert_eq!(call_plan_step(Some("s1"), None, root, one, ""), None);
        // ② 인자가 없으면 담당의 진행 중 단계 하나.
        assert_eq!(
            call_plan_step(None, Some(&doc), root, one, ""),
            Some("s1".into())
        );
        // 본문의 단계 링크가 진행 중 단계보다 먼저다.
        let body = format!("harkroom://plan/{root}/s2 부탁");
        assert_eq!(
            call_plan_step(None, Some(&doc), root, one, &body),
            Some("s2".into())
        );
        // ③ 담당의 진행 중 단계가 둘이면 모른다.
        assert_eq!(
            call_plan_step(None, Some(&doc), root, std::slice::from_ref(&b), ""),
            None
        );
        // 담당이 여럿이면 모두 같은 단계일 때만.
        let both = [a.clone(), b.clone()];
        assert_eq!(call_plan_step(None, Some(&doc), root, &both, ""), None);
        let shared = json!({ "steps": [
            { "id": "s1", "assigneeId": "a", "state": "active" },
            { "id": "s2", "assigneeId": "b", "state": "active" },
        ]});
        assert_eq!(call_plan_step(None, Some(&shared), root, &both, ""), None);
        // 단계를 맡지 않은 담당·계획 없음·담당 없음.
        assert_eq!(
            call_plan_step(None, Some(&doc), root, &["z".to_owned()], ""),
            None
        );
        assert_eq!(call_plan_step(None, None, root, one, ""), None);
        assert_eq!(call_plan_step(None, Some(&doc), root, &[], ""), None);
    }

    #[test]
    fn golden_sql_loads() {
        let s = sql();
        assert!(s.insert.starts_with("insert into team_delegation"));
        assert!(s.supersede.contains("closed_reason = 'superseded'"));
        assert!(s.supersede.contains("d.lead_account_id = $4::uuid"));
        // r1: 열린 의무만 대체한다(보고된 결말은 덮지 않는다).
        assert!(s.supersede.contains("i.outcome is null\n"));
        assert!(!s.supersede.contains("'reported'"));
        // F3′: 켜져 있으면 같은 단계만.
        assert!(
            s.supersede
                .contains("(not $5::boolean or d.plan_step_id is not distinct from $6::text)")
        );
        assert!(s.insert_close_on.contains("close_on, deadline_at)"));
        assert!(s.insert_close_on.contains("$8, now()"));
        // N9f 1단계: 판단에는 안 쓰지만 옛 판이 not null 로 읽으므로 아무 값으로 계속 적는다(바인드 없음).
        assert!(s.insert.contains("deadline_at)") && s.insert_close_on.contains("deadline_at)"));
        assert!(s.insert.contains("$7, now() + interval '1 day')"));
        assert!(!s.insert.contains("close_on"));
        assert!(s.settled.contains("notified_at = now()"));
        assert!(s.convert.contains("reason = 'team_delegated'"));
        assert!(s.inbox.contains("'team_delegated'"));
    }
}
