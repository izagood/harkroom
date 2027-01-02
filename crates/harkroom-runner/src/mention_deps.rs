//! `run_one` 이 받는 [`RunDeps`]·[`SettleDeps`] 의 실물(정본 `mentionScheduler.ts` 의 deps 중 runOne 몫).
//!
//! 서버 쪽 일(실패 통지·읽음·턴 임대)은 [`MentionIo`] 하나로 모으고(실물 [`LinkIo`]), 러너 안 일(자리 놓기·감시 끝·
//! 결과 알림·물러나기·로그)은 [`MentionHooks`] 로 받는다. 표식은 계정 config 폴더의 표식 파일(`account_marks`)이다.
//!
//! - 턴 임대: `rest::issue_turn_lease` 가 이미 상태·접힌 코드만 로그에 남긴다 — 여기서도 응답 본문을 어디에도 싣지 않고
//!   [`LeaseState`] 로만 접는다(받은 임대는 `lease_issued` 로만 넘긴다).
//! - 실패 통지: 본문은 `fail_body_text` + 계정 축 흔적(`with_account_trail` — 계정 이름 없이 순번), `reason` 이 없으면
//!   흔적 한 줄. 통지 실패 사유는 로그로만(글로 가지 않는다).

use crate::account_assign::ClaudeAccount;
use crate::account_failover::{
    AccountFailure, AccountFailureKind, FailureOf, Mark, pool_limit_until_ms,
};
use crate::account_marks;
use crate::fail_text::{account_trail_reason, fail_body_text, with_account_trail};
use crate::mcp::{FailOpts, HarkroomMcpClient};
use crate::mention_run::RunDeps;
use crate::mention_settle::{FailBody, FailNotice, LeaseState, NoLeaseWhy, SettleDeps};
use crate::rest::{HarkroomRestClient, LeaseOutcome, RunnerLink, TurnLease};
use crate::turn_policy::AttemptError;

/// 이 스레드의 계정 축을 고르는 닫개(스레드 열쇠, 앵커).
pub type LaneFn<'a> = Box<dyn FnMut(&str, &str) -> Vec<Option<ClaudeAccount>> + 'a>;

/// 서버 쪽 일.
pub trait MentionIo {
    fn fail(
        &mut self,
        channel_id: &str,
        body: &str,
        anchor: Option<&str>,
        opts: &FailOpts,
    ) -> Result<(), String>;
    /// 진행 글(`message.progress`) — 넘겨받은 일을 닫지 않는다.
    fn progress(
        &mut self,
        channel_id: &str,
        body: &str,
        anchor: Option<&str>,
    ) -> Result<(), String>;
    fn mark_read(&mut self, ids: &[i64]) -> Result<(), String>;
    fn issue_lease(&mut self, cause: &str) -> LeaseOutcome;
    /// 쥔 임대가 만료됐나(오퍼레이터 장부의 답). 모르면 거짓 — 쥔 임대를 그대로 쓴다.
    fn lease_expired(&mut self, _cause: &str) -> bool {
        false
    }
    /// 이 부름에서 모델 거절이 이어졌는지를 서버에 적고 이어진 횟수를 받는다. 서버가 모르거나 안 닿으면 `None`.
    fn note_model_reject(&mut self, _cause: &str, _rejected: bool) -> Option<u32> {
        None
    }
    /// X5c — 이 멘션의 부품을 지은 하네스. 임대가 다른 하네스를 실었으면 다시 지어야 한다. 모르면 `None`(대조 안 함).
    fn built_harness(&self) -> Option<crate::adapter::AgentHarness> {
        None
    }
    /// H6 — 이 멘션의 부품을 지은 모델·effort(argv 에 실린 값, 없으면 하네스 기본). 임대가 다른 값을 실었으면 다시 지어야 한다.
    /// 모르면 `None`(대조 안 함).
    fn built_model(&self) -> Option<BuiltModel> {
        None
    }
    /// 이 턴의 계정 풀을 서버가 골랐으면 그 이름(턴 칸 답에 풀이 실려 왔다, CR5). 기본은 없다.
    fn server_pool(&mut self) -> Option<String> {
        None
    }
    /// 이 기기에서 모델 서버에 닿지 못했다고 알린다 — 서버가 적었으면 참. 모르는 오퍼레이터·서버면 거짓.
    fn report_unreachable(&mut self, _cause: &str) -> bool {
        false
    }
    /// 이 기기에 하네스 로그인이 없다고 알린다 — 서버가 적었으면 참. 모르는 오퍼레이터·서버면 거짓.
    fn report_login_missing(&mut self, _cause: &str) -> bool {
        false
    }
    /// 풀 한도 알림(R4) — 한 번 보내고 다시 시도하지 않는다. `pool` 은 이 턴이 실제로 쓴 풀 이름이고, `None` 이면 서버 풀
    /// 없이 기기 로그인으로 돈 턴이다(H12-A — 서버가 임대 줄이 로컬일 때만 (줄, 기기)에 적는다). `Ok(marked)` 또는 접힌 코드.
    fn report_pool_limit(
        &mut self,
        _cause: &str,
        _until_ms: i64,
        _pool: Option<&str>,
    ) -> Result<bool, String> {
        Err("unsupported".into())
    }
}

/// H6 — 부품을 지은 모델·effort(`TurnModel` 의 두 축).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuiltModel {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// 실물 — MCP(실패 통지·읽음)와 REST(턴 임대).
pub struct LinkIo<'a, L: RunnerLink> {
    pub mcp: &'a HarkroomMcpClient<L>,
    pub rest: &'a HarkroomRestClient<L>,
    pub claim_holder: Option<&'a str>,
    /// 이 턴의 스레드 키 — 턴 칸을 받을 때 넘겨받은 쥔 줄을 임대 발급에 싣는다(I2d). 없으면 싣지 않는다.
    pub thread_key: Option<&'a str>,
    /// 이 멘션이 돌 하네스 — 임대 발급에 싣는다(TC0b, 측정 `turn.harness`). 없으면 싣지 않는다.
    pub harness: Option<crate::adapter::AgentHarness>,
    /// H6 — 이 멘션의 부품을 지은 모델·effort. 없으면 모델 대조를 하지 않는다.
    pub built_model: Option<BuiltModel>,
    pub log: &'a dyn Fn(&str),
}

impl<'a, L: RunnerLink> LinkIo<'a, L> {
    /// H6 — 부품을 지은 모델·effort 를 싣는다(임대 모델 대조).
    pub fn with_built_model(mut self, m: Option<BuiltModel>) -> Self {
        self.built_model = m;
        self
    }
}

impl<L: RunnerLink> MentionIo for LinkIo<'_, L> {
    fn fail(
        &mut self,
        channel_id: &str,
        body: &str,
        anchor: Option<&str>,
        opts: &FailOpts,
    ) -> Result<(), String> {
        self.mcp
            .fail_or_plain(channel_id, body, anchor, opts)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn progress(
        &mut self,
        channel_id: &str,
        body: &str,
        anchor: Option<&str>,
    ) -> Result<(), String> {
        self.mcp
            .progress(channel_id, body, anchor)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn mark_read(&mut self, ids: &[i64]) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        self.mcp
            .mark_read(ids)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn built_harness(&self) -> Option<crate::adapter::AgentHarness> {
        self.harness
    }
    fn built_model(&self) -> Option<BuiltModel> {
        self.built_model.clone()
    }
    fn issue_lease(&mut self, cause: &str) -> LeaseOutcome {
        crate::call_timing::timed("POST /agent/turn-leases", || {
            let work = self.thread_key.and_then(|k| self.rest.slot_work(k));
            self.rest.issue_turn_lease(
                cause,
                self.log,
                self.claim_holder,
                work.as_ref(),
                self.harness,
            )
        })
    }
    fn lease_expired(&mut self, cause: &str) -> bool {
        self.rest.lease_expired(cause)
    }
    fn note_model_reject(&mut self, cause: &str, rejected: bool) -> Option<u32> {
        self.rest.note_model_reject(cause, rejected)
    }
    fn server_pool(&mut self) -> Option<String> {
        self.thread_key.and_then(|k| self.rest.slot_pool(k))
    }
    fn report_unreachable(&mut self, cause: &str) -> bool {
        self.rest.report_model_unreachable(cause)
    }
    fn report_login_missing(&mut self, cause: &str) -> bool {
        self.rest.report_login_missing(cause)
    }
    fn report_pool_limit(
        &mut self,
        cause: &str,
        until_ms: i64,
        pool: Option<&str>,
    ) -> Result<bool, String> {
        // 본문은 로그·오류에 싣지 않는다 — 상태만 접는다.
        let res = self.rest.report_pool_limit(cause, until_ms, pool);
        match res.status {
            200 => Ok(serde_json::from_str::<serde_json::Value>(&res.body)
                .ok()
                .and_then(|v| v.get("marked").and_then(serde_json::Value::as_bool))
                == Some(true)),
            0 => Err("unavailable".into()),
            s => Err(format!("http_{s}")),
        }
    }
}

/// 러너 안 일.
pub trait MentionHooks {
    fn now(&self) -> u64;
    /// 받은 턴 임대를 넘긴다(정본 `secretLeases` — 오퍼레이터에 맡기기). 토큰은 글·로그에 싣지 않는다.
    fn lease_issued(&mut self, cause: &str, lease: TurnLease);
    /// 이 멘션에 이미 받은 답(재시도·계정 전환 — 정본 `held.get(cause)`). 있으면 다시 발급을 청하지 않는다.
    fn prior_lease(&mut self, _cause: &str) -> Option<LeaseState> {
        None
    }
    /// X5c — 이 멘션의 받은 임대가 실은 하네스(없으면 `None`).
    fn prior_harness(&self, _cause: &str) -> Option<crate::adapter::AgentHarness> {
        None
    }
    /// H6 — 이 멘션의 받은 임대가 실은 하네스·모델·effort. 기본은 하네스만(`prior_harness`).
    fn prior_pick(&self, cause: &str) -> crate::mention_hooks::LeasePick {
        crate::mention_hooks::LeasePick {
            harness: self.prior_harness(cause),
            ..Default::default()
        }
    }
    /// 쥐고 있던 임대가 만료됐다 — 장부에서 빼고 다음 발급을 청할 수 있게 한다. 서버에 끝을 알리지 않는다.
    fn lease_expired(&mut self, _cause: &str) {}
    /// 서버가 임대를 주지 않았다 — 적어 두고 재시도마다 다시 묻지 않는다. `too_old` 는 부름이 오래돼서라고 서버가 말했는가.
    fn lease_declined(&mut self, _cause: &str, _too_old: bool) {}
    /// 이 멘션에 임대가 없는 까닭(실패 글의 문구). 모르면 모른다고 답한다.
    fn no_lease_why(&self, _cause: &str) -> NoLeaseWhy {
        NoLeaseWhy::Unknown
    }
    /// 턴 임대 놓기(실패는 삼킨다).
    fn release_lease(&mut self);
    fn notice_fenced(&mut self);
    fn turn_outcome(&mut self, ok: bool);
    fn stop_requested(&mut self, at: &str);
    /// 실행 파일이 없다 — 러너가 잘못 세워졌다(정본 `exitIfUnrecoverable`, 물러날 수 있다).
    fn executable_missing(&mut self);
    fn release_slot(&mut self, thread_key: &str);
    fn turn_ended(&mut self, thread_key: &str, mention_id: &str);
    fn log(&mut self, line: &str);
    /// 턴이 이어진다 — [`crate::mention_hooks::SchedulerHooks::carry_on`].
    fn carry_on(&mut self) {}
}

/// 멘션 하나의 deps.
pub struct MentionDeps<'a, I: MentionIo, H: MentionHooks> {
    pub io: I,
    pub hooks: H,
    pub channel_id: String,
    pub anchor: Option<String>,
    pub mention_id: String,
    /// 이 스레드의 계정 축(정본 `laneFor`).
    pub lane: LaneFn<'a>,
    subscription: Option<&'static str>,
    trail: Vec<AccountFailure>,
}

impl<'a, I: MentionIo, H: MentionHooks> MentionDeps<'a, I, H> {
    pub fn new(
        io: I,
        hooks: H,
        channel_id: String,
        anchor: Option<String>,
        mention_id: String,
        lane: LaneFn<'a>,
    ) -> Self {
        Self {
            io,
            hooks,
            channel_id,
            anchor,
            mention_id,
            lane,
            subscription: None,
            trail: Vec::new(),
        }
    }
    /// 이 턴이 도는 구독을 안다. `api_key` 는 API 키 연결로 도는 러너인가 — 그 한도는 구독의 것이 아니라 이름을 싣지 않는다.
    pub fn with_subscription(
        mut self,
        harness: crate::adapter::AgentHarness,
        api_key: bool,
    ) -> Self {
        self.subscription = (!api_key)
            .then(|| crate::adapter::subscription_name(harness))
            .flatten();
        self
    }
}

impl<I: MentionIo, H: MentionHooks> SettleDeps for MentionDeps<'_, I, H> {
    fn now(&self) -> u64 {
        self.hooks.now()
    }
    fn fail(&mut self, notice: &FailNotice) -> Result<(), String> {
        let body = with_account_trail(&fail_body_text(&notice.body), &self.trail);
        let opts = FailOpts {
            retryable: notice.retryable,
            what: Some(notice.what.clone()),
            reason: notice
                .reason
                .clone()
                .or_else(|| account_trail_reason(&self.trail)),
            code: notice.code.map(str::to_string),
            lane_code: notice.lane_code.clone(),
            mention_id: Some(self.mention_id.clone()),
            wait_until: match &notice.body {
                FailBody::Quota { wait_until, .. } => wait_until.clone(),
                _ => None,
            },
            // 계정별 이유에 한도가 아닌 것이 하나라도 있으면 그 본문을 사람이 봐야 한다.
            wait_only: matches!(
                &notice.body,
                FailBody::Quota {
                    wait_until: Some(_),
                    ..
                }
            ) && self
                .trail
                .iter()
                .all(|f| f.kind == AccountFailureKind::Quota),
            ..FailOpts::default()
        };
        self.io
            .fail(&self.channel_id, &body, self.anchor.as_deref(), &opts)
    }
    fn waiting(&mut self, body: &FailBody) -> Result<(), String> {
        let body = with_account_trail(&fail_body_text(body), &self.trail);
        self.io
            .progress(&self.channel_id, &body, self.anchor.as_deref())
    }
    fn mark_read(&mut self, ids: &[i64]) -> Result<(), String> {
        self.io.mark_read(ids)
    }
    fn note_model_reject(&mut self, rejected: bool) -> Option<u32> {
        self.io.note_model_reject(&self.mention_id, rejected)
    }
    fn report_unreachable(&mut self) -> bool {
        self.io.report_unreachable(&self.mention_id)
    }
    fn subscription(&self) -> Option<&'static str> {
        self.subscription
    }
    fn no_lease_why(&self) -> NoLeaseWhy {
        self.hooks.no_lease_why(&self.mention_id)
    }
    fn release_lease(&mut self) {
        self.hooks.release_lease();
    }
    fn notice_fenced(&mut self) {
        self.hooks.notice_fenced();
    }
    fn turn_outcome(&mut self, ok: bool) {
        self.hooks.turn_outcome(ok);
    }
    fn stop_requested(&mut self, at: &str) {
        self.hooks.stop_requested(at);
    }
    fn log(&mut self, line: &str) {
        self.hooks.log(line);
    }
}

impl<I: MentionIo, H: MentionHooks> MentionDeps<'_, I, H> {
    /// X5c·H6 — 임대가 실은 하네스·모델·effort 가 부품을 지은 것과 다르면 [`LeaseState::Rebuild`]: 임대는 장부에 쥔 채로
    /// 이번 시도를 접고, 다음 준비가 임대 값으로 다시 짓는다(`mention_body::lease_pick_onto`). 같거나 어느 한쪽을 모르면
    /// `None`(지금 그대로 돈다). 다른 하네스로 지은 명령에 그 하네스용 자격을 싣지 않는다 — 어긋난 채로는 돌리지 않는다.
    /// 모델·effort 는 임대가 값을 실었을 때만 본다(칸이 없으면 지금 길 — 스레드 지정 → 정의). 하네스가 다르면 모델은 보지 않는다
    /// (다시 지을 때 어차피 바뀐다).
    fn harness_gate(
        &mut self,
        mention_id: &str,
        pick: &crate::mention_hooks::LeasePick,
    ) -> Option<LeaseState> {
        if let (Some(h), Some(built)) = (pick.harness, self.io.built_harness())
            && h != built
        {
            self.hooks.log(&format!(
                "임대 하네스 {}가 지은 하네스 {}와 달라 {}의 부품을 다시 짓는다",
                h.as_str(),
                built.as_str(),
                mention_id
            ));
            return Some(LeaseState::Rebuild);
        }
        let built = self.io.built_model()?;
        let off =
            |leased: &Option<String>, built: &Option<String>| leased.is_some() && leased != built;
        if off(&pick.model, &built.model) || off(&pick.effort, &built.effort) {
            // 값은 로그에 싣는다 — 모델 이름은 비밀이 아니고, 왜 다시 짓는지 운영에서 봐야 한다.
            self.hooks.log(&format!(
                "임대 모델 {}·{}가 지은 {}·{}와 달라 {}의 부품을 다시 짓는다",
                pick.model.as_deref().unwrap_or("-"),
                pick.effort.as_deref().unwrap_or("-"),
                built.model.as_deref().unwrap_or("-"),
                built.effort.as_deref().unwrap_or("-"),
                mention_id
            ));
            return Some(LeaseState::Rebuild);
        }
        None
    }
}

impl<I: MentionIo, H: MentionHooks> RunDeps<AttemptError> for MentionDeps<'_, I, H> {
    fn lane(&mut self, thread_key: &str, anchor: &str) -> Vec<Option<ClaudeAccount>> {
        (self.lane)(thread_key, anchor)
    }
    fn acquire_lease(&mut self, mention_id: &str) -> LeaseState {
        let mut prior = self.hooks.prior_lease(mention_id);
        // 재시도가 임대 수명을 넘겼으면 받아 둔 것을 다시 쓰지 않는다 — 처음과 같은 발급 길로 새로 청한다(서버 검사 그대로).
        if prior == Some(LeaseState::Ready) && self.io.lease_expired(mention_id) {
            self.hooks
                .log("받아 둔 턴 임대가 만료됐다 — 서버에 새로 청한다");
            self.hooks.lease_expired(mention_id);
            prior = None;
        }
        if let Some(prior) = prior {
            if prior == LeaseState::Ready {
                let pick = self.hooks.prior_pick(mention_id);
                if let Some(state) = self.harness_gate(mention_id, &pick) {
                    return state;
                }
            }
            return prior;
        }
        match self.io.issue_lease(mention_id) {
            LeaseOutcome::Lease(l) => {
                let pick = crate::mention_hooks::LeasePick::of(&l);
                self.hooks.lease_issued(mention_id, l);
                self.harness_gate(mention_id, &pick)
                    .unwrap_or(LeaseState::Ready)
            }
            LeaseOutcome::LeaseUsed => LeaseState::LeaseUsed,
            LeaseOutcome::HeldElsewhere => LeaseState::HeldElsewhere,
            LeaseOutcome::TierWait => LeaseState::TierWait,
            LeaseOutcome::Unreachable => LeaseState::Unreachable,
            out @ (LeaseOutcome::None | LeaseOutcome::TooOld) => {
                self.hooks
                    .lease_declined(mention_id, out == LeaseOutcome::TooOld);
                LeaseState::Declined
            }
        }
    }
    fn attention(&mut self, account: &ClaudeAccount, mark: Mark) {
        match mark {
            Mark::Set => account_marks::mark_attention(&account.config_dir, self.hooks.now()),
            Mark::Clear => {
                account_marks::clear_attention(&account.config_dir);
            }
            Mark::Keep => {}
        }
    }
    fn auth(&mut self, account: &ClaudeAccount, mark: Mark) {
        match mark {
            Mark::Set => {
                account_marks::mark_credential_failed(&account.config_dir, self.hooks.now())
            }
            Mark::Clear => {
                account_marks::clear_credential_failure(&account.config_dir);
            }
            Mark::Keep => {}
        }
    }
    fn account_trail(&mut self, trail: &[AccountFailure]) {
        self.trail = trail.to_vec();
    }
    fn pool_exhausted(
        &mut self,
        trail: &[AccountFailure],
        last: Option<&FailureOf>,
        mention_id: &str,
    ) -> bool {
        // 풀 이름은 이 턴이 실제로 쓴 것이다 — 서버가 임대에 적힌 줄의 이름과 대조한다. 서버 풀이 없으면(기기 로그인으로
        // 돈 턴) 로컬로 알린다(H12-A) — 서버가 임대 줄이 로컬일 때만 (줄, 이 기기)에 표지를 적어, 다음 고르기가 같은 단계의
        // 다른 줄로 간다. 임대·자격이 없는 턴이면 서버가 적지 않는다(marked=false).
        let pool = self.io.server_pool();
        let Some(until_ms) = pool_limit_until_ms(
            true,
            trail,
            last,
            self.hooks.now() as f64,
            &harkroom_accounts::reset_time::parse_reset,
        ) else {
            // 전부 한도였는데 풀림 시각을 못 읽었으면 알리지 않는다 — 그 사실을 한 줄 남긴다(조용히 빠지면 원인이 안 보인다).
            let all_quota = last.is_some_and(|f| f.kind == AccountFailureKind::Quota)
                && trail.iter().all(|f| f.kind == AccountFailureKind::Quota);
            if all_quota {
                let texts: Vec<&str> = trail
                    .iter()
                    .filter_map(|f| f.resets_at.as_deref())
                    .chain(last.and_then(|f| f.resets_at.as_deref()))
                    .collect();
                self.hooks.log(&format!(
                    "  {mention_id} 풀림 시각 못 읽음: {texts:?} — 한도를 서버에 알리지 않는다"
                ));
            }
            return false;
        };
        // 최선 노력 — 한 번 보내고 로그 한 줄. 실패(옛 서버·임대 없음·안 닿음)는 `false` 라 이 턴의 결말을 바꾸지 않는다.
        // 적혔으면(`marked`) 결말이 실패 글 대신 1회 다시 띄우기가 된다(H12-B″ — 서버가 그 표지를 보고 새 임대를 준다).
        let what = if pool.is_some() { "풀" } else { "로컬" };
        let (line, marked) = match self
            .io
            .report_pool_limit(mention_id, until_ms, pool.as_deref())
        {
            Ok(marked) => (
                format!("  {mention_id} {what} 한도를 서버에 알렸다 (marked={marked})"),
                marked,
            ),
            Err(code) => (
                format!("  {mention_id} {what} 한도를 알리지 못했다 — {code}"),
                false,
            ),
        };
        self.hooks.log(&line);
        marked
    }
    fn login_missing(&mut self, mention_id: &str) -> bool {
        // 서버가 고른 계정 풀로 돈 턴이면 기기 로그인 줄의 일이 아니다.
        if self.io.server_pool().is_some() {
            return false;
        }
        let marked = self.io.report_login_missing(mention_id);
        self.hooks.log(&format!(
            "  {mention_id} 로그인 없음을 서버에 알렸다 (marked={marked})"
        ));
        marked
    }
    fn before_fail(&mut self, err: &AttemptError, _mention_id: &str) {
        if err.executable_missing {
            self.hooks.executable_missing();
        }
    }
    fn release_slot(&mut self, thread_key: &str) {
        self.hooks.release_slot(thread_key);
    }
    fn turn_ended(&mut self, thread_key: &str, mention_id: &str) {
        self.hooks.turn_ended(thread_key, mention_id);
    }
    fn carry_on(&mut self) {
        self.hooks.carry_on();
    }
}

#[cfg(test)]
#[path = "mention_deps_tests.rs"]
mod tests;
