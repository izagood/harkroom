//! C4b — Rust 가 답하는 MCP **쓰기** 도구. 첫 묶음은 `message.react`·`message.unreact`(REST 리액션 쓰기 C3a-1 의 본체를 같이 쓴다).
//!
//! 약속은 읽기와 같다 — TS 와 **같은 글자**, zod 가 그대로 받는 인자만, DB 오류·모르는 꼴은 TS 로(`None`). 거기에 셋을 더한다:
//! - 쓰기 전에 TS `/mcp/admit`(leakGuard → 백그라운드 회차 관문)을 이미 지났다([`super::route::serve`]). 회차에서 막힌 도구는 거기서
//!   도구 답 모양의 거절로 끝나고 여기까지 오지 않는다.
//! - 쓰기 풀은 그 줄의 권한이 다 있을 때만 있다(`main.rs` 의 `react_write`). 없으면 `None` — TS 가 답한다.
//! - 쓰기 중 DB 오류로 `None` 을 내면 TS 가 같은 요청을 다시 돈다. 리액션은 같은 결과로 수렴한다(`on conflict` · 없는 것 떼기도 성공).
use super::respond::minify;
use super::tools::{err, uuid_arg};
use crate::auth::Account;
use crate::core::msg_react::{
    AddOutcome, MAX_REACTIONS_PER_ACTOR, add_reaction, is_emoji, remove_reaction,
};
use crate::core::turn_principal;
use serde_json::Value;
use sqlx::PgPool;

/// 이 묶음에서 Rust 가 답하는 쓰기 도구.
pub const SERVED: &[&str] = &[
    "message.react",
    "message.unreact",
    "inbox.read",
    "bg.claim",
    // C4b-ask — 묶음 카드 한 줄 닫기. 선택 카드 쓰기 풀(`ASK_PRIVILEGES`)이 있을 때만.
    "message.askBundleResolve",
    "message.askBundle",
    "bg.complete",
    "delegation.close",
    "thread.note",
    // C1c-4c — 글 올리기. 글 쓰기 풀([`McpWrites::post`])이 있을 때만 답한다(없으면 TS).
    "message.post",
    // C3b-2c-1 — 표지 없는 실패. 글 쓰기 풀이 있을 때만(`message.post` 와 같은 권한).
    "message.fail",
    // C3b-2c-3 — 완료 보고(`planStepId` 없는 것). 같은 글 쓰기 풀이다 — 예약 접기 칸(`agent_wake.canceled_at`·대기 줄 meta)도 그 묶음에 있다.
    "message.report",
    // S5.4 A1 — 진행 한 줄·러너 알림 줄. 같은 글 쓰기 풀이다(`message.post` 와 같은 칸).
    "message.progress",
    "message.notice",
    // C1 — 대상을 `to` 인자로 받는 부름. 같은 글 쓰기 풀이다(`message.post` 와 같은 칸).
    "agent.call",
    // S5.4 A3 — 다시 부르기 예약. 글 쓰기 풀에 더해 agent_wake 칸이 있을 때만([`McpWrites::wake`]).
    "turn.wake",
    // 「내 작업」 보드 제거(P4) — 저장하지 않고 예전과 같은 꼴의 성공만 돌려준다([`super::workitem`]). 풀이 필요 없다.
    "workitem.remove",
    "workitem.upsert",
    // S5.4 A4a — 계획판 읽기(`plan` 인자 없음). 읽기 풀에 `THREAD_PLAN_READ_PRIVILEGES` 가 있을 때만([`McpWrites::plan_read`]).
    // S5.4 A4b2 — 쓰기(`plan` 객체·null)는 [`McpWrites::plan_write`] 가 있을 때만.
    "thread.plan",
    // S5.4 A4b2 — 단계·그룹 하나 고치기(`auto` 칸 없는 것). [`McpWrites::plan_write`] 가 있을 때만, 자동 진행은 TS.
    "thread.plan.item",
    // S5.4 MCP 2 — PR 감시 걸기. 감시 쓰기 풀(`pr_watch::PR_WATCH_PRIVILEGES`)이 있고 위임 스위치를 알 때만.
    "pr.watch",
    // S5.4 MCP 3 — 스킬 제안(행·시스템 글·이벤트). 제안 행 칸이 있는 글 쓰기 풀(`writes.skill`)일 때만.
    "skill.propose",
    // S5.4 MCP 4 — 자동화 제안(행 하나, 글·이벤트 없음). 제안 칸이 있는 쓰기 풀(`writes.automation`)일 때만.
    "automation.propose",
    // S5.4 MCP 5 — 에이전트의 「지금 한 번」(회차 INSERT 만). 회차 칸이 있는 쓰기 풀(`writes.automation_run`)일 때만.
    "automation.run",
    // S5.4 MCP 6 — API 권한 다시 주기의 거절 전부·같은 위임 다시 오기·원인 없는 새 위임(대기 줄; 원인이 확인된 새 위임은 TS). `writes.grant_delegate` 일 때만.
    "grant.delegate",
    // S5.4 — 권한 요청의 거절 앞머리(인자 짝·채널·규칙 모양·저장소 모양). 읽기만 한다 — 받아들여지는 요청(요청 줄·카드)은 TS.
    "permission.request",
    // 아티팩트 올리기의 거절 앞머리(채널 가시성·html/attachmentId 짝). 읽기만 한다 — 올리기는 TS.
    "artifact.publish",
    // 선택 카드의 거절 앞머리(계획 단계·채널 가시성·선택지 모양·머지 거절 대상). 읽기만 한다 — 카드 쓰기는 TS.
    "message.ask",
    // LP1 — 끝 선언(글 없이). 읽기 풀로 불변식을 보고, 사건 한 줄은 [`super::objective::enable`] 로 받은 풀로 쓴다.
    "objective.set",
    // PX5 — 조각 판정. 조각 찾기는 읽기 풀, 판정 한 줄은 `piece_verdict::enable` 로 받은 풀로 쓴다(꺼져 있으면 거절만).
    "piece.verdict",
    // TC12a — 턴 맥락 문서(읽기 전용). 메모 풀([`McpWrites::note`])과 계획판 읽기([`McpWrites::plan_read`])가 둘 다 있을 때만 답한다.
    "turn.context",
    // EC5 — 결정 장부. 읽기는 읽기 풀, 쓰기(`add`)는 [`McpWrites::decision`] 이 있을 때만(없으면 `unavailable`).
    "thread.decision",
    // 스레드 제목 — 한 번 적기. 쓰기는 [`McpWrites::title`] 이 있을 때만(없으면 `unavailable`).
    "thread.title",
    // C7b — 스레드 이어 가기. 쓰기는 [`McpWrites::continuation`] 이 있을 때만(없으면 `unavailable`).
    "thread.continue",
    // SW3 — 스위치 시험 열기. 쓰기는 [`McpWrites::switch_trial`] 이 있을 때만(장치가 꺼져 있으면 `trial_off`, 권한이 없으면 `unavailable`).
    "switch.trial",
    // 소식 번호 붙이기 — 글 쓰기 풀([`McpWrites::post`])이 있을 때만.
    "news.told",
    // 설정 읽기·바꾸기 — 글 쓰기 풀([`McpWrites::post`])이 있을 때만.
    "settings.get",
    "settings.change",
    // 자기 다음 턴의 연결 지정 — 글 쓰기 풀([`McpWrites::post`])이 있을 때만.
    super::turn_credential::NAME,
    super::device_list::NAME,
    // 스위치를 바꾸는 카드 청하기 — 글 쓰기 풀([`McpWrites::post`])이 있을 때만.
    super::switch_change::NAME,
    // 하네스 통과 기록 카드 청하기 — 글 쓰기 풀([`McpWrites::post`])이 있을 때만.
    super::harness_pass_ask::NAME,
];

/// TS 가 조건부로 싣는 도구 — `/mcp/admit` 이 `registered: true` 라고 답했을 때만 Rust 가 답한다([`super::route::serve`]).
/// `delegation.close` 는 위임 v2 가 언제나 켬이라 늘 실린다(옛 스위치 `HARKROOM_DELEGATION_V2` 는 걷었다).
pub const NEEDS_REGISTERED: &[&str] = &["delegation.close"];

/// `delegation.close` 의 쓰기 권한(표, 권한) — 고치는 칸(UPDATE)과, update 의 where·set 식·returning 이 읽는 칸(SELECT)만(security W6).
/// SELECT 가 빠지면 풀은 켜지는데 거래 안에서 늘 실패해 `internal` 로만 답한다 — 그래서 SELECT 도 여기서 본다. 빠지면 `main.rs` 가
/// 이 도구를 켜지 않아 TS 에 남는다. 읽는 칸 목록은 [`CLOSE_ITEMS_SQL`]·[`NOTIFY_DELEGATIONS_SQL`] 에서 시험이 뽑아 맞춘다.
/// homelab 의 앞단 쓰기 역할 GRANT 와 같아야 한다.
pub const DELEGATION_CLOSE_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation_item.outcome", "UPDATE"),
    ("team_delegation_item.closed_reason", "UPDATE"),
    ("team_delegation_item.closed_at", "UPDATE"),
    ("team_delegation_item.update_pending_message_id", "UPDATE"),
    ("team_delegation_item.update_pending_at", "UPDATE"),
    ("team_delegation.notified_at", "UPDATE"),
    // 닫은 뒤 위임 글의 열린 목록을 다시 쓴다([`crate::core::turn_settle::SYNC_OPEN_SQL`]). 읽기는 `pg_read_all_data`.
    ("message.meta", "UPDATE"),
    ("team_delegation_item.delegation_id", "SELECT"),
    ("team_delegation_item.delegate_account_id", "SELECT"),
    ("team_delegation_item.outcome", "SELECT"),
    ("team_delegation.id", "SELECT"),
    ("team_delegation.lead_account_id", "SELECT"),
    ("team_delegation.thread_root_id", "SELECT"),
    ("team_delegation.notified_at", "SELECT"),
];

/// 닫은 턴의 임대를 적는 데 더 드는 권한(322). 없으면 닫기는 그대로 되고 그 칸만 빈다 — 기동 때 빠진 것을 로그에만 남긴다.
pub const CLOSED_LEASE_PRIVILEGES: &[(&str, &str)] =
    &[("team_delegation_item.closed_lease_id", "UPDATE")];

/// 방금 이 트랜잭션에서 [`CLOSE_ITEMS_SQL`] 이 닫은 의무(`$3`)에 닫은 턴의 임대를 적는다 — 위임자 `$1` 이 원인 글 `$2` 로 받은 **살아 있는
/// 임대 하나**([`crate::core::wake_origin::TURN_WORK_SQL`] 과 같은 고르기). 담당의 글로 이미 보고된 의무에는 적지 않는다.
pub const NOTE_CLOSED_LEASE_SQL: &str = "update team_delegation_item i set closed_lease_id = l.id \
           from (select min(s.id::text)::uuid as id from secret_turn_lease s \
                  where s.agent_id = $1::uuid and s.cause_message_id = $2::uuid and s.ended_at is null and s.expires_at > now() \
                 having count(*) = 1) l \
          where i.delegation_id = any($3::uuid[]) and i.outcome = 'closed' and i.closed_reason = 'delegator_close' \
            and i.closed_at = now() and i.closed_by_message_id is null";

/// 위임 줄 닫기. `closed_at` 은 **위임자가 닫은 때**다(N4-7) — 보고된 의무(`reported`)는 첫 보고 때 이미 `closed_at` 이 적혀 있어,
/// 그것을 남기면 늦은 결과 글의 창([`crate::core::late_report`])이 닫은 때가 아니라 첫 보고 때부터 흘렀다.
pub const CLOSE_ITEMS_SQL: &str = "update team_delegation_item i \
            set outcome = 'closed', closed_reason = 'delegator_close', closed_at = now(), \
                update_pending_message_id = null, update_pending_at = null \
           from team_delegation d \
          where d.id = i.delegation_id and d.lead_account_id = $1::uuid and d.thread_root_id = $2::uuid \
            and ($3::uuid is null or d.id = $3::uuid) \
            and ($4::uuid is null or i.delegate_account_id = $4::uuid) \
            and (i.outcome is null or i.outcome = 'reported') \
          returning i.delegation_id::text";

/// [`CLOSE_ITEMS_SQL`] 이 의무를 닫을 위임을 만든 순서로 먼저 잠근다(자리도 같다) — 위임을 여럿 잠그는 다른 길과 같은 순서이고, 위임 다음에
/// 의무를 만지는 순서도 같다. 그 위임을 부모로 적는 새 위임은 막지 않는다(`no key`). 읽기는 `pg_read_all_data`.
pub const HOLD_CLOSING_SQL: &str = "select d.id::text from team_delegation d \
          where d.lead_account_id = $1::uuid and d.thread_root_id = $2::uuid \
            and ($3::uuid is null or d.id = $3::uuid) \
            and exists (select 1 from team_delegation_item i where i.delegation_id = d.id \
                           and ($4::uuid is null or i.delegate_account_id = $4::uuid) \
                           and (i.outcome is null or i.outcome = 'reported')) \
          order by d.created_at, d.id for no key update of d";

/// 다 닫힌 위임 묶음에 알림 처리 — TS `markSettledQuietly` 와 같은 문장.
pub const NOTIFY_DELEGATIONS_SQL: &str = "update team_delegation d set notified_at = now() \
              where d.id = any($1::uuid[]) and d.notified_at is null \
                and not exists (select 1 from team_delegation_item i where i.delegation_id = d.id and i.outcome is null)";

/// `inbox.read`(C4b ④-a) 쓰기 역할의 권한 — 읽음 시각 칸 하나만 고친다. 없으면 `main.rs` 가 풀을 비워 TS 가 답한다.
pub const INBOX_READ_PRIVILEGES: &[(&str, &str)] = &[("inbox.read_at", "UPDATE")];

/// 도구 묶음마다의 쓰기 풀 — 그 묶음의 권한이 다 있을 때만 `Some`. 없는 묶음의 도구는 TS 가 답한다.
#[derive(Clone, Default)]
pub struct McpWrites {
    /// `message.react`·`unreact` — `msg_react::MESSAGE_REACTION_PRIVILEGES`.
    pub react: Option<PgPool>,
    /// `inbox.read` — [`INBOX_READ_PRIVILEGES`].
    pub inbox: Option<PgPool>,
    /// `bg.claim` — [`super::bg_claim::BG_CLAIM_PRIVILEGES`].
    pub bg: Option<PgPool>,
    /// `message.askBundleResolve` — C3b-1 `ASK_PRIVILEGES`.
    pub ask: Option<PgPool>,
    /// `message.askBundle` 있던 묶음에 줄 더하기(C3b-2b-2) — `ask_bundle_add::ASK_BUNDLE_ADD_PRIVILEGES`.
    pub bundle: Option<PgPool>,
    /// `bg.complete`(러너 길) — [`super::bg_complete::BG_COMPLETE_PRIVILEGES`].
    pub bg_complete: Option<PgPool>,
    /// 백그라운드 회차의 기억 쓰기 — [`super::bg_write::BG_WRITE_PRIVILEGES`].
    pub bg_write: Option<PgPool>,
    /// `delegation.close` — [`DELEGATION_CLOSE_PRIVILEGES`].
    pub delegation: Option<PgPool>,
    /// `grant.revoke`·`permission.revoke` — `grant_writes::GRANT_REVOKE_PRIVILEGES`.
    pub grant: Option<PgPool>,
    /// `thread.note`(B2-1) — `note::THREAD_NOTE_PRIVILEGES`.
    pub note: Option<PgPool>,
    /// `thread.decision`(EC5) 쓰기 — `thread_decision::THREAD_DECISION_PRIVILEGES`.
    pub decision: Option<PgPool>,
    /// 요지판(`message.report` 의 `facts` 칸) 쓰기 — `thread_fact::THREAD_FACT_PRIVILEGES`.
    pub fact: Option<PgPool>,
    /// `thread.title` 쓰기 — `thread_title::THREAD_TITLE_PRIVILEGES`.
    pub title: Option<PgPool>,
    /// `thread.continue` 쓰기 — `thread_chain::THREAD_CONTINUATION_PRIVILEGES`.
    pub continuation: Option<PgPool>,
    /// `switch.trial`(SW3) 쓰기 — `switch_trial::SWITCH_TRIAL_PRIVILEGES` + 글 경로, 장치 스위치가 켜져 있을 때만.
    pub switch_trial: Option<PgPool>,
    /// `thread.plan` 읽기(S5.4 A4a) — 읽기 풀에 `thread_plan_read::THREAD_PLAN_READ_PRIVILEGES` 가 다 있을 때만 참. 쓰기 풀은 쓰지 않는다.
    pub plan_read: bool,
    /// `thread.plan` 쓰기·`thread.plan.item`(S5.4 A4b2) — `plan_read` 에 더해 `plan_write::PLAN_WRITE_PRIVILEGES`.
    pub plan_write: Option<PgPool>,
    /// MCP 계획 쓰기에서 관리자가 바뀌어 자동 진행을 끌 때의 알림 글 경로(S5.4 TP3 끄기 칸 권한 + 글 올리기). 없으면 그 갈래는 TS 로.
    pub plan_auto_off: Option<std::sync::Arc<crate::core::msg_post::PostState>>,
    /// `thread.plan.item` 의 `auto` 칸(자동 진행 켜기·끄기) — 끄기 칸·글 올리기 권한에 더해 `plan_auto::PLAN_AUTO_PRIVILEGES`. 없으면 TS 로.
    pub plan_auto: Option<std::sync::Arc<crate::core::msg_post::PostState>>,
    /// `pr.watch`(S5.4 MCP 2) — `pr_watch::PR_WATCH_PRIVILEGES`.
    pub pr_watch: Option<PgPool>,
    /// `automation.propose`(S5.4 MCP 4) — `automation_propose::AUTOMATION_PROPOSE_PRIVILEGES`.
    pub automation: Option<PgPool>,
    /// `automation.run`(S5.4 MCP 5) — `automation_run::AUTOMATION_RUN_PRIVILEGES`.
    pub automation_run: Option<PgPool>,
    /// `inbox.poll` 의 `version` 기록 — `inbox_poll::RUNNER_VERSION_PRIVILEGES`. 없으면 `version` 이 온 폴은 TS.
    pub runner_version: Option<PgPool>,
    /// `inbox.poll` 의 `version` 을 기기마다 적기 — `runner_device::RUNNER_DEVICE_PRIVILEGES`. 없으면 그 기록만 없다.
    pub runner_device: Option<PgPool>,
    /// `inbox.poll` 의 `lease` 임대 — `inbox_poll::INBOX_LEASE_PRIVILEGES`. 없으면 `lease` 가 온 폴은 TS.
    pub inbox_lease: Option<PgPool>,
    /// `inbox.poll` 의 옛 러너 접기·종료 요청 수령(P6-1) — `inbox_poll::INBOX_POLL_WRITE_PRIVILEGES`. 없으면 그 둘은 TS.
    pub inbox_poll_write: Option<PgPool>,
    /// `inbox.poll` 긴 폴의 깨움 — 코어 이벤트 허브(outbox LISTEN 이 채운다). 없으면 `timeoutMs > 0` 폴은 TS.
    pub inbox_hub: Option<crate::core::events::Hub>,
    /// `grant.delegate`(S5.4 MCP 6) — `grant_delegate::GRANT_DELEGATE_PRIVILEGES`.
    pub grant_delegate: Option<PgPool>,
    /// 기억 쓰기(C4b B1a) — [`super::mem_writes::MEMORY_WRITE_PRIVILEGES`]. [`super::mem_writes::answer`] 가 본다.
    pub memory: Option<PgPool>,
    /// 기억 본문 쓰기(C4b B1b: set·merge·restore) — B1a 권한 + [`super::mem_body::MEMORY_BODY_PRIVILEGES`]. [`super::mem_body::answer`] 가 본다.
    pub memory_body: Option<PgPool>,
    /// `message.post`(C1c-4c) — `msg_post::MESSAGE_POST_PRIVILEGES` + `MCP_POST_EXTRA_PRIVILEGES`. [`super::msg_post::answer`] 가 본다.
    pub post: Option<std::sync::Arc<crate::core::msg_post::PostState>>,
    /// 의무 쓰기(`agent.call` 의 `expect: report|reply`·자기 조각) — `post` 에 더해 `delegate_write::DELEGATE_WRITE_PRIVILEGES`. 없으면 의무 있는 부름을 받지 않는다.
    pub delegate: Option<std::sync::Arc<crate::core::msg_post::PostState>>,
    /// `turn.wake`(S5.4 A3) — `post` 에 더해 `turn_wake::TURN_WAKE_PRIVILEGES`. 없으면 TS 로(게시 전에).
    pub wake: Option<std::sync::Arc<crate::core::msg_post::PostState>>,
    /// `artifact.publish` 새 안(v1) 게시 — `post` 에 더해 `artifact_write::ARTIFACT_PUBLISH_PRIVILEGES`·업로드 권한·첨부 저장소.
    /// 없으면 거절 앞머리만 Rust, 게시는 TS.
    pub artifact: Option<std::sync::Arc<super::artifact_publish::ArtifactWrite>>,
    /// `skill.propose`(S5.4 MCP 3) — `post` 에 더해 `skill_propose::SKILL_PROPOSE_PRIVILEGES`.
    pub skill: Option<std::sync::Arc<crate::core::msg_post::PostState>>,
    /// AC5 안전판 — 릴레이가 Rust 오퍼레이터 코어와 함께 옮겨졌다. 그 동안 TS 의 릴레이 허브는 비어 있어 `turn.cancel` 이
    /// 아무 턴도 못 찾고 성공처럼 답하므로, Rust 가 `operator_core_moved` 로 거절한다([`super::route::TURN_CANCEL`]).
    pub relay_moved: bool,
    /// `/mcp` 입장 확인의 비밀 값 검사(TS `/mcp/admit` 의 leakGuard) — 업로드 검사와 같은 판정·권한(`leak_guard::privileges`).
    /// 없으면(권한·키 env 가 안 맞음) 그 검사는 TS `/mcp/admit` 이 한다.
    pub leak: Option<std::sync::Arc<crate::core::leak_guard::LeakGuard>>,
    /// `turn.cancel` 을 Rust 허브로 답할 릴레이 코어. 릴레이 줄이 `McpWrites` 뒤에 서므로 그때 채운다. 비어 있으면
    /// (`relay_moved` 인데 아직 안 채워짐) 옛 안전판처럼 `operator_core_moved` 로 거절한다.
    pub relay:
        std::sync::Arc<std::sync::OnceLock<std::sync::Arc<crate::core::relay_routes::RelayCore>>>,
    /// P2 — `/mcp` 요청을 생존 신호로 쓰는 presence(릴레이 줄이 만드는 것과 같은 [`crate::core::relay_live::PresenceMark`]).
    /// 릴레이 줄이 `McpWrites` 뒤에 서므로 그때 채운다. 비어 있으면 입장 확인은 TS `/mcp/admit` 이 한다(그쪽이 mark 한다).
    pub presence:
        std::sync::Arc<std::sync::OnceLock<std::sync::Arc<crate::core::relay_live::PresenceMark>>>,
}

/// JS `Number.MAX_SAFE_INTEGER` — 이 밖의 수는 TS 에서 값이 뭉개진다. Rust 는 같은 결과를 낼 수 없으니 TS 로 넘긴다.
const JS_SAFE_INT: i64 = 9_007_199_254_740_991;

/// TS `{ emoji }`·`{ ok: true }` 와 같은 글자.
fn ok_text(v: &str) -> String {
    super::respond::text_result(v)
}

/// 쓰기를 시작한 뒤의 DB 오류(security W1). 사유를 되비추지 않는 고정 문장이다.
fn internal() -> String {
    err("internal", "the write failed; it was not retried")
}

/// `emoji: z.string().min(1).max(32)` — UTF-16 길이.
fn emoji_arg(args: &Value) -> Option<&str> {
    args.get("emoji")?.as_str().filter(|e| {
        let n = e.encode_utf16().count();
        (1..=32).contains(&n)
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn answer(
    read: &PgPool,
    writes: &McpWrites,
    me: &Account,
    tool: &str,
    args: &Value,
    runner: bool,
    operator: Option<&str>,
    cause: Option<&str>,
) -> Option<Option<String>> {
    if tool == "inbox.poll" {
        let versioned = args.get("version").is_some();
        let waiting = args
            .get("timeoutMs")
            .is_some_and(|v| v.as_f64() != Some(0.0));
        let leasing = args.get("lease").is_some();
        // 접기·수령 풀이 있으면 빈 즉답 폴도 여기서 — `tools::answer` 는 쓰지 않는다.
        let by_device = crate::core::device_pick::mode(&me.id).is_some();
        if versioned || waiting || leasing || by_device || writes.inbox_poll_write.is_some() {
            let write = match (versioned, writes.runner_version.as_ref()) {
                (false, _) => None,
                (true, Some(w)) => Some(w),
                (true, None) => return Some(None),
            };
            let hub = match (waiting, writes.inbox_hub.as_ref()) {
                (false, _) => None,
                (true, Some(h)) => Some(h),
                (true, None) => return Some(None),
            };
            let lease = match (leasing, writes.inbox_lease.as_ref()) {
                (false, _) => None,
                (true, Some(w)) => Some(w),
                (true, None) => return Some(None),
            };
            let fold = writes.inbox_poll_write.as_ref();
            return Some(
                super::inbox_poll::answer_full(read, write, hub, lease, fold, me, args, operator)
                    .await,
            );
        }
    }
    if !SERVED.contains(&tool) {
        return None;
    }
    if tool == "bg.claim" {
        // 러너가 아니면(`runner_only`) TS 가 답한다. 켜짐은 `route::serve` 가 admit 값으로 이미 걸렀다.
        let Some(write) = writes.bg.as_ref().filter(|_| runner) else {
            return Some(None);
        };
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis() as i64;
        return Some(super::bg_claim::claim(read, write, &me.id, now_ms, true, operator).await);
    }
    if tool == "message.askBundle" {
        let Some(write) = writes.bundle.as_ref() else {
            return Some(None);
        };
        return Some(bundle_add(read, write, me, args, cause).await);
    }
    if tool == "bg.complete" {
        // 러너 길만 — 회차의 턴·일반 턴은 TS 가 답한다(admit 도 러너 꼴만 받는다).
        let Some(write) = writes.bg_complete.as_ref().filter(|_| runner) else {
            return Some(None);
        };
        return Some(super::bg_complete::complete(write, &me.id, args).await);
    }
    // B2-1 — 메모는 자기 권한 묶음(`note::THREAD_NOTE_PRIVILEGES`)의 풀로만.
    if tool == "thread.note" {
        let Some(w) = writes.note.as_ref() else {
            return Some(None);
        };
        let Ok(side) = turn_principal::side(read, &me.id, cause).await else {
            return Some(Some(super::db_retry::unavailable("thread.note")));
        };
        return Some(super::note::answer(read, w, me, args, cause, &side).await);
    }
    // TC12a — 턴 맥락 문서(읽기 전용). 메모·계획판 읽기를 부른 계정 그대로 다시 쓴다 — 둘 다 Rust 가 답할 때만.
    if tool == "turn.context" {
        let Some(w) = writes.note.as_ref().filter(|_| writes.plan_read) else {
            return Some(None);
        };
        return Some(super::turn_context::answer(read, w, me, args, cause).await);
    }
    // EC5 — 결정 장부. 단계 범위를 보려고 계획판 읽기 권한이 있을 때만.
    if tool == "thread.decision" {
        if !writes.plan_read {
            return Some(None);
        }
        let Ok(side) = turn_principal::side(read, &me.id, cause).await else {
            return Some(Some(super::db_retry::unavailable("thread.decision")));
        };
        return Some(
            super::thread_decision::answer(read, writes.decision.as_ref(), me, args, &side).await,
        );
    }
    if tool == "thread.title" {
        return Some(super::thread_title::answer(read, writes.title.as_ref(), me, args).await);
    }
    if tool == "switch.trial" {
        return Some(
            super::switch_trial::answer(read, writes.switch_trial.as_ref(), me, args, cause).await,
        );
    }
    if tool == "thread.continue" {
        return Some(
            super::thread_chain::answer(read, writes.continuation.as_ref(), me, args).await,
        );
    }
    if tool == "thread.plan" {
        if !writes.plan_read {
            return Some(None);
        }
        if args.get("plan").is_some() {
            let Some(w) = writes.plan_write.as_ref() else {
                return Some(None);
            };
            return Some(
                super::plan_write::answer_set_caused(
                    read,
                    w,
                    writes.plan_auto_off.as_deref(),
                    me,
                    args,
                    cause,
                )
                .await,
            );
        }
        return Some(super::plan_read::answer(read, me, args).await);
    }
    if tool == "thread.plan.item" && args.get("closed").is_some() {
        // EC8 계획 닫기 — 자동 진행 켜기와 같은 쓰기·글 올리기 권한을 쓴다(새 칸·새 권한 없음).
        let Some(post) = writes.plan_auto.as_deref().filter(|_| writes.plan_read) else {
            return Some(None);
        };
        return Some(super::plan_close::answer(read, post, me, args).await);
    }
    if tool == "thread.plan.item" && args.get("auto").is_some() {
        let Some(post) = writes.plan_auto.as_deref().filter(|_| writes.plan_read) else {
            return Some(None);
        };
        return Some(super::plan_auto::answer(read, post, me, args).await);
    }
    if tool == "thread.plan.item" {
        let Some(w) = writes.plan_write.as_ref().filter(|_| writes.plan_read) else {
            return Some(None);
        };
        return Some(
            super::plan_write::answer_item_caused(
                read,
                w,
                writes.plan_auto_off.as_deref(),
                me,
                args,
                cause,
            )
            .await,
        );
    }
    if tool == "objective.set" {
        // 평소에는 `route` 가 먼저 답한다(턴·원인 헤더를 싣는다). 여기로 온 선언은 어느 턴에도 묶이지 않는다 — 판정이 읽지 않는다.
        return Some(super::objective::answer(read, me, args, None, None).await);
    }
    if tool == "piece.verdict" {
        return Some(super::piece_verdict::answer(read, me, args).await);
    }
    if tool == "workitem.remove" {
        return Some(super::workitem::remove(args));
    }
    if tool == "skill.propose" {
        let Some(st) = writes.skill.as_ref() else {
            return Some(None);
        };
        return Some(super::skill_propose::answer(st, me, args).await);
    }
    if tool == "message.ask" {
        return Some(super::message_ask::answer(read, me, args).await);
    }
    if tool == "artifact.publish" {
        return Some(super::artifact_publish::answer(read, me, args).await);
    }
    // 그림 버튼 누름으로 깬 턴(R5)은 권한을 청하거나 넘기지 못한다(security 조건 2′, Q2 v1). `cause` 는 오퍼레이터가 실은 이 턴의 원인 글이다.
    if (tool == "permission.request" || tool == "grant.delegate")
        && crate::core::ui_action::cause_is_ui_action(read, cause).await
    {
        return Some(Some(err(
            "ui_action_not_authority",
            "a turn woken by a picture button press cannot request or pass on permissions",
        )));
    }
    if tool == "permission.request" {
        return Some(super::permission_request::answer(read, me, args).await);
    }
    if tool == "grant.delegate" {
        let Some(write) = writes.grant_delegate.as_ref() else {
            return Some(None);
        };
        return Some(super::grant_delegate::answer(read, write, me, args, cause).await);
    }
    if tool == "automation.run" {
        let Some(write) = writes.automation_run.as_ref() else {
            return Some(None);
        };
        return Some(super::automation_run::answer(read, write, me, args, cause).await);
    }
    if tool == "automation.propose" {
        let Some(write) = writes.automation.as_ref() else {
            return Some(None);
        };
        return Some(super::automation_propose::answer(read, write, me, args).await);
    }
    if tool == "pr.watch" {
        let Some(write) = writes.pr_watch.as_ref() else {
            return Some(None);
        };
        return Some(super::pr_watch::answer(write, me, args, cause).await);
    }
    if tool == "workitem.upsert" {
        return Some(super::workitem::upsert(me, args));
    }
    if tool == "inbox.read" {
        let Some(write) = writes.inbox.as_ref() else {
            return Some(None);
        };
        return Some(inbox_read(write, me, args).await);
    }
    if tool == "message.askBundleResolve" {
        let Some(write) = writes.ask.as_ref() else {
            return Some(None);
        };
        return Some(bundle_resolve(read, write, me, args).await);
    }
    if tool == "delegation.close" {
        let Some(write) = writes.delegation.as_ref() else {
            return Some(None);
        };
        return Some(delegation_close(write, me, args, cause).await);
    }
    let Some(write) = writes.react.as_ref() else {
        return Some(None);
    };
    Some(react(read, write, me, tool, args).await)
}

/// `message.askBundle` 있던 묶음에 줄 더하기(C3b-2b-2) — 본체는 [`crate::core::ask_bundle_add`]. 새 묶음·넘길 원본·쓰기 전 DB 오류는
/// `None`(→ TS).
async fn bundle_add(
    read: &PgPool,
    write: &PgPool,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
) -> Option<String> {
    use crate::core::ask_bundle_add::{Added, add, parse_args, refusal_json};
    let a = parse_args(args)?;
    // 새 묶음은 글 올리기 풀로([`super::msg_post::answer_bundle_new`]) — 여기 왔으면 그 풀이 없다는 뜻이라 TS.
    a.bundle?;
    match add(read, write, me, &a, cause).await {
        Ok(Added::Handoff) => None,
        Ok(Added::Forbidden) => Some(err("forbidden", "not a member of this dm channel")),
        Ok(Added::Refused(code, root)) => Some(ok_text(&refusal_json(code, root.as_deref()))),
        Ok(Added::Bundle(row)) => Some(ok_text(&format!(
            "{{\"message\":{},\"updated\":true}}",
            super::respond::minify(&row)
        ))),
        Err(_) => Some(internal()),
    }
}

/// `ids: z.array(z.number().int()).min(1).max(200)` 중 Rust 가 같은 값으로 읽는 것 — JSON 정수이고 JS 안전 범위 안.
/// `1.0` 같은 실수 꼴·안전 범위 밖·다른 꼴은 `None`(TS 로 — zod 가 받든 거절하든 TS 의 답이 정본이다).
fn inbox_ids(args: &Value) -> Option<Vec<i64>> {
    let a = args.get("ids")?.as_array()?;
    if !(1..=200).contains(&a.len()) {
        return None;
    }
    a.iter()
        .map(|v| super::tools::js_int(v).filter(|n| (-JS_SAFE_INT..=JS_SAFE_INT).contains(n)))
        .collect()
}

/// TS `markInboxRead` — 자기 inbox 의 아직 안 읽은 항목만 읽음으로. 같은 요청을 두 번 돌아도 두 번째는 0 이라 결과가 수렴하지만,
/// 답의 `read` 수가 달라지므로 쓰기 오류는 TS 로 넘기지 않고 `internal` 로 답한다(security W1).
async fn inbox_read(write: &PgPool, me: &Account, args: &Value) -> Option<String> {
    let ids = inbox_ids(args)?;
    Some(
        // 깨움 행 정본(E3-2)이면 에이전트는 깨움을 `wire_id` 로 닫는다([`crate::core::wake_only`]).
        match crate::core::wake_only::mark_read_for(write, &me.id, &me.kind, &ids).await {
            Ok(n) => ok_text(&format!("{{\"read\":{n}}}")),
            Err(_) => internal(),
        },
    )
}

/// `note: z.string().min(1).max(1000).optional()` — UTF-16 길이. 칸이 있는데 꼴이 틀리면 zod 오류라 TS 로(`Err`).
fn note_arg(args: &Value) -> Result<Option<&str>, ()> {
    match args.get("note") {
        None => Ok(None),
        Some(v) => v
            .as_str()
            .filter(|s| (1..=1000).contains(&s.encode_utf16().count()))
            .map(Some)
            .ok_or(()),
    }
}

/// `message.askBundleResolve` — TS `resolveBundleItem`([`crate::core::ask_bundle_resolve`]).
async fn bundle_resolve(
    read: &PgPool,
    write: &PgPool,
    me: &Account,
    args: &Value,
) -> Option<String> {
    use crate::core::ask_bundle_resolve::{Resolved, refusal_message, resolve};
    let bundle = uuid_arg(args, "bundleId")?;
    let root = uuid_arg(args, "rootId")?;
    let reply = uuid_arg(args, "replyMessageId")?;
    let note = note_arg(args).ok()?;
    match resolve(read, write, &me.id, bundle, root, reply, note)
        .await
        .ok()?
    {
        Resolved::Refused(code) => Some(err(code, refusal_message(code))),
        Resolved::Bundle(row) => {
            // 행은 Postgres `json` 글자 — 공백만 지운다(읽기 도구와 같다). meta 의 수 표기가 JS 와 갈릴 수 있으면 `jsonb_as_js` 가 None
            // 이지만, 쓰기는 이미 끝났으니 TS 로 넘기지 않고 공백만 지운 글자로 답한다(묶음 meta 에는 수가 없다).
            let row = minify(&row);
            let row = super::reads2::jsonb_as_js(&row).unwrap_or(row);
            Some(ok_text(&format!("{{\"message\":{row}}}")))
        }
        Resolved::Failed => Some(internal()),
        // 원본을 Rust 가 정하지 않는다(권한 거울·백스톱 등) — 쓰기 전이라 TS 가 답한다.
        Resolved::Handoff => None,
    }
}

/// zod `z.string().min(1).max(100)` — UTF-16 길이. 없으면 `Some(None)`, 꼴이 틀리면 `None`(→ TS).
fn opt_str_arg(args: &Value, key: &str, max: usize) -> Option<Option<String>> {
    match args.get(key) {
        None => Some(None),
        Some(Value::String(s)) => {
            let n = s.encode_utf16().count();
            (1..=max).contains(&n).then(|| Some(s.clone()))
        }
        Some(_) => None,
    }
}

/// `delegation.close`(TS mcpPlugin 의 같은 도구 + `closeDelegationByDelegator`·`markSettledQuietly`) — 위임자가 이 스레드에서 낸 열린·보고된
/// 의무를 닫는다. 아무도 깨우지 않고 이벤트·감사도 없다(TS 와 같다). 남의 위임은 `lead_account_id = 나` 조건에 걸려 닫히지 않는다(`closed: 0`).
/// `cause` 는 오퍼레이터를 거친 원인 글이다(`route::write_cause`) — 닫은 턴을 적는 데만 쓴다.
pub async fn delegation_close(
    write: &PgPool,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
) -> Option<String> {
    args.as_object()?;
    let thread = uuid_arg(args, "threadRootId")?;
    let delegation = super::tools::opt_uuid(args, "delegationId")?;
    let delegate = opt_str_arg(args, "delegate", 100)?;
    // 쓰기 전 읽기 — 실패하면 TS 로 넘겨도 된다(아직 아무것도 쓰지 않았다).
    let delegate_id: Option<String> = match delegate {
        None => None,
        Some(h) => {
            // TS `delegate.replace(/^@/, '')` — 맨 앞 `@` 하나만 뗀다.
            let handle = h.strip_prefix('@').unwrap_or(&h);
            let found: Option<String> = sqlx::query_scalar(
                "select id::text from account where handle = $1 and deleted_at is null",
            )
            .bind(handle)
            .fetch_optional(write)
            .await
            .ok()?;
            match found {
                Some(id) => Some(id),
                None => return Some(err("not_found", "unknown delegate")),
            }
        }
    };
    // 여기부터 쓰기다(security W1) — 한 트랜잭션. 오류가 나면 되돌리고 TS 로 넘기지 않는다(넘기면 TS 가 다시 닫는다).
    match close_tx(
        write,
        &me.id,
        thread,
        delegation.as_deref(),
        delegate_id.as_deref(),
        cause,
    )
    .await
    {
        Ok(n) => Some(ok_text(&format!("{{\"closed\":{n}}}"))),
        Err(_) => Some(internal()),
    }
}

async fn close_tx(
    write: &PgPool,
    me: &str,
    thread: &str,
    delegation: Option<&str>,
    delegate: Option<&str>,
    cause: Option<&str>,
) -> Result<u64, sqlx::Error> {
    let mut tx = write.begin().await?;
    sqlx::query(HOLD_CLOSING_SQL)
        .bind(me)
        .bind(thread)
        .bind(delegation)
        .bind(delegate)
        .execute(&mut *tx)
        .await?;
    let ids: Vec<String> = sqlx::query_scalar(CLOSE_ITEMS_SQL)
        .bind(me)
        .bind(thread)
        .bind(delegation)
        .bind(delegate)
        .fetch_all(&mut *tx)
        .await?;
    // A1 측정 — 위임 결말(위임자가 닫음). 기록만.
    crate::core::measure::delegation_outcomes(&ids, "closed", Some("delegator_close"));
    // D1 그림자 — 닫힌 의무의 하위 작업을 접는다. 이 tx 밖(다른 연결)에서 돈다. 기록만.
    crate::core::work_shadow::delegation_closed(&ids, delegate, "closed", Some("delegator_close"));
    if !ids.is_empty() {
        note_closed_lease(&mut tx, me, cause, &ids).await?;
        sqlx::query(NOTIFY_DELEGATIONS_SQL)
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
        // 위임 글의 열린 목록(`meta.delegation.open`)을 맞추고 화면에 알린다 — 안 맞추면 닫힌 담당이 대기 사슬에 남는다.
        crate::core::turn_settle::sync_open_announce(&mut tx, &ids).await?;
        // F1b — 내가 닫은 것이 마지막 자기 조각이고 보류해 둔 형제가 있으면 그 결말을 모아 깨운다. 스위치가 꺼져 있으면 아무것도 하지 않는다.
        crate::core::split_collect::after_quiet_close(&mut tx, &ids).await?;
    }
    tx.commit().await?;
    Ok(ids.len() as u64)
}

/// 닫은 턴의 임대를 적는다([`NOTE_CLOSED_LEASE_SQL`]). 저장점 안이라 실패해도 닫기는 그대로이고 칸만 빈다.
async fn note_closed_lease(
    conn: &mut sqlx::PgConnection,
    me: &str,
    cause: Option<&str>,
    ids: &[String],
) -> Result<(), sqlx::Error> {
    use sqlx::Connection;
    let Some(cause) = cause.filter(|c| crate::core::msg_read::is_uuid(c)) else {
        return Ok(());
    };
    let mut sp = conn.begin().await?;
    let done = sqlx::query(NOTE_CLOSED_LEASE_SQL)
        .bind(me)
        .bind(cause)
        .bind(ids)
        .execute(&mut *sp)
        .await;
    match done {
        Ok(_) => sp.commit().await,
        Err(e) => {
            eprintln!(
                "delegation.close: closing turn not noted ({})",
                crate::db_trace::kind(&e)
            );
            sp.rollback().await
        }
    }
}

async fn react(
    read: &PgPool,
    write: &PgPool,
    me: &Account,
    tool: &str,
    args: &Value,
) -> Option<String> {
    let channel = uuid_arg(args, "channelId")?;
    let message = uuid_arg(args, "messageId")?;
    let emoji = emoji_arg(args)?;
    if tool == "message.react" && !is_emoji(emoji) {
        return Some(err("bad_request", "a reaction must be a single emoji"));
    }
    if !crate::core::channels::visible(read, &me.id, channel)
        .await
        .ok()?
    {
        return Some(err("forbidden", "not a member of this dm channel"));
    }
    // 여기부터 쓰기다(security W1) — 오류가 나도 TS 로 넘기지 않는다(넘기면 TS 가 같은 쓰기를 한 번 더 한다). 도구 오류로 답한다.
    if tool == "message.unreact" {
        return Some(
            match remove_reaction(read, write, &me.id, channel, message, emoji).await {
                Ok(()) => ok_text("{\"ok\":true}"),
                Err(_) => internal(),
            },
        );
    }
    let added = match add_reaction(read, write, &me.id, channel, message, emoji).await {
        Ok(v) => v,
        Err(_) => return Some(internal()),
    };
    match added {
        AddOutcome::Added => Some(ok_text(&format!("{{\"emoji\":{}}}", Value::from(emoji)))),
        AddOutcome::NotFound => Some(err("not_found", "no such message in this channel")),
        AddOutcome::TooMany => Some(err(
            "too_many_reactions",
            &format!("at most {MAX_REACTIONS_PER_ACTOR} reactions per message"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn served_are_writes_in_registry() {
        for n in SERVED {
            let s = super::super::find(n).expect(n);
            // `thread.note`·`thread.plan` 은 인자에 따라 읽기·쓰기가 갈리는 도구(Access 표의 ReadSide)다.
            // `turn.context` 는 읽기만 하지만 메모 풀(쓰기 묶음)을, `settings.get`·`device.list` 는 글 쓰기 풀을 쓰므로 이 목록에 있다.
            let want = if *n == "thread.note" || *n == "thread.plan" || *n == "thread.decision" {
                super::super::Access::ReadSide
            } else if matches!(*n, "turn.context" | "settings.get" | "device.list") {
                super::super::Access::Read
            } else {
                super::super::Access::Write
            };
            assert_eq!(s.access, want, "{n}");
        }
    }

    #[test]
    fn inbox_ids_takes_safe_integers_only() {
        use serde_json::json;
        assert_eq!(inbox_ids(&json!({"ids": [1, 2]})), Some(vec![1, 2]));
        assert_eq!(
            inbox_ids(&json!({"ids": [-9_007_199_254_740_991_i64]})),
            Some(vec![-JS_SAFE_INT])
        );
        assert_eq!(inbox_ids(&json!({"ids": []})), None);
        assert_eq!(inbox_ids(&json!({"ids": [1.0]})), Some(vec![1]));
        assert_eq!(
            inbox_ids(&json!({"ids": [9_007_199_254_740_992_i64]})),
            None
        );
        assert_eq!(inbox_ids(&json!({"ids": ["1"]})), None);
        assert_eq!(inbox_ids(&json!({"ids": vec![1; 201]})), None);
        assert_eq!(inbox_ids(&json!({})), None);
    }

    /// 두 update 가 읽는 칸(별칭 `i.`·`d.` 로 쓴 것 = where·set 식·returning)마다 SELECT 가, 고치는 칸마다 UPDATE 가 목록에 있다.
    /// 문장에 칸을 더하고 목록을 안 고치면 빨개진다 — 운영 역할에 SELECT 가 없을 때 풀이 켜져 늘 `internal` 이 되는 것을 막는다.
    #[test]
    fn delegation_close_privileges_cover_sql() {
        let has = |t: &str, p: &str| DELEGATION_CLOSE_PRIVILEGES.contains(&(t, p));
        let mut read = vec![];
        for sql in [CLOSE_ITEMS_SQL, NOTIFY_DELEGATIONS_SQL] {
            let b = sql.as_bytes();
            for (k, w) in sql.char_indices() {
                if !(w == 'i' || w == 'd') || b.get(k + 1) != Some(&b'.') {
                    continue;
                }
                if k > 0 && (b[k - 1].is_ascii_alphanumeric() || b[k - 1] == b'_') {
                    continue;
                }
                let col: String = sql[k + 2..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                let table = if w == 'i' {
                    "team_delegation_item"
                } else {
                    "team_delegation"
                };
                read.push(format!("{table}.{col}"));
            }
        }
        read.sort();
        read.dedup();
        assert_eq!(
            read,
            [
                "team_delegation.id",
                "team_delegation.lead_account_id",
                "team_delegation.notified_at",
                "team_delegation.thread_root_id",
                "team_delegation_item.delegate_account_id",
                "team_delegation_item.delegation_id",
                "team_delegation_item.outcome",
            ],
            "칸 뽑기가 문장을 다 읽었다"
        );
        for c in &read {
            assert!(has(c, "SELECT"), "SELECT on {c}");
        }
        for c in [
            "outcome",
            "closed_reason",
            "closed_at",
            "update_pending_message_id",
            "update_pending_at",
        ] {
            assert!(CLOSE_ITEMS_SQL.contains(&format!("{c} = ")), "{c}");
            assert!(
                has(&format!("team_delegation_item.{c}"), "UPDATE"),
                "UPDATE on {c}"
            );
        }
        assert!(has("team_delegation.notified_at", "UPDATE"));
        assert!(has("message.meta", "UPDATE"));
        assert_eq!(
            DELEGATION_CLOSE_PRIVILEGES.len(),
            read.len() + 7,
            "목록에 남는 칸이 없다"
        );
    }
}
