//! `TurnAttempt` 본체의 차례 — 시도 하나를 처음부터 끝까지 한 함수로 묶는다(정본 `runMentionTurn` 의 띄우기 ~ 끝 갈래).
//!
//! [`run_attempt`] 의 차례:
//! 1. 기록 가리기(`after_run`)를 여기서 짓는다 — 기록 찾기([`transcript_record_paths`])가 고른 **모든** 경로를, 넘겨받은
//!    [`TurnSecrets`] 의 바늘로 가린다. 호출자가 다른 목록을 끼울 자리가 없다.
//! 2. [`attempt_with_files`] — 관문은 [`LiveTurn::gate`](지금 값), 정리 가드(열쇠 거두기·임대 끝)가 기록 가리기 **뒤**,
//!    턴 설정 파일(`TurnFiles`)은 그 **뒤**.
//! 3. `outcome` — 같은 [`TurnSecrets`] 로 [`attempt_outcome`](crate::turn_outcome::attempt_outcome) 을 부르는 닫개.
//! 4. 성공이면 `after` — 같은 [`TurnSecrets`] 로 턴 뒤 IO(`apply_after_turn`)를 부르는 닫개. 실패는 로그만(정본 best-effort).
//!
//! 세 자리(결과 접기·턴 뒤 글·기록 가리기)가 **같은 `&TurnSecrets` 하나**를 받는다(#2031 security).

use std::path::Path;

use crate::late_records::{self, TurnWindow};
use crate::mention_run::TurnOk;
use crate::pty_turn::{PtyTurnError, TurnResult};
use crate::rest::RunnerLink;
use crate::turn_attempt::{
    AttemptInput, Attempted, LeaseNotice, TurnSecrets, attempt_with_files, scrub_after_run,
};
use crate::turn_attempt_live::LiveTurn;
use crate::turn_launch::{TranscriptHomes, transcript_record_paths};
use crate::turn_mcp_plan::TurnFiles;
use crate::turn_policy::AttemptError;

/// PTY 턴 한 번의 결과.
pub type PtyOut = Result<TurnResult, PtyTurnError>;

/// 기록 가리기가 기록을 찾을 재료.
#[derive(Clone, Copy, Debug)]
pub struct RecordScrub<'a> {
    pub key: &'a str,
    pub session_id: Option<&'a str>,
    /// 이 턴의 작업 폴더 — 세션 id 를 모르면 여기서 이 시도 뒤에 생긴 세션을 찾는다.
    pub cwd: Option<&'a Path>,
    pub homes: TranscriptHomes<'a>,
    /// 이 턴의 임대 id — 활동 보고의 토큰 줄에 꼬리표로 싣는다(F1c-5).
    pub lease_id: Option<&'a str>,
    /// 이 시도의 턴 id(시도마다 새 v4) — 토큰 보고가 두 번 가도 서버가 한 번만 적게 하는 표지다(K2).
    pub attempt_id: Option<&'a str>,
}

/// 가림 목록을 지을 재료. 목록([`TurnSecrets`])은 **마운트 뒤·임대 끝 전**에 짓는다 — 하네스가 돈 뒤 정리 가드가
/// 임대를 끝내기 전(`after_run` 자리). 시도 전에 지으면 임대 디렉터리가 아직 비어 있다.
pub struct SecretsSource<'a> {
    pub pat: &'a str,
    pub turn_key_values: Vec<String>,
    /// 이 턴의 임대 디렉터리(비밀 마운트가 쓰는 자리).
    pub lease_dir: Option<std::path::PathBuf>,
    /// 턴 시작에 읽은 러너 링크 비밀 — 목록을 지을 때 장부를 다시 읽어 합친다.
    pub link: crate::link_secrets::LinkSecrets,
    /// 키의 추가 설정에서 비밀로 본 값 — 임대 폴더에는 없다.
    pub lane_values: Vec<String>,
}

impl SecretsSource<'_> {
    fn build(&self, with_lease: bool) -> TurnSecrets {
        let keys: Vec<&str> = self.turn_key_values.iter().map(String::as_str).collect();
        let lease = if with_lease {
            self.lease_dir.as_deref()
        } else {
            None
        };
        TurnSecrets::build(self.pat, &keys, lease)
            .with_link(&self.link)
            .with_values(&self.lane_values)
    }
}

/// 시도 하나가 쥐는 것 — 턴 설정 파일·가림 목록 재료·기록 찾기 재료.
pub struct AttemptSetup<'a> {
    pub files: TurnFiles,
    pub secrets: SecretsSource<'a>,
    pub scrub: RecordScrub<'a>,
}

/// 시도 하나. `input.after_run` 은 여기서 짓는다(넘겨준 값은 덮는다).
#[allow(clippy::result_large_err)]
pub fn run_attempt<'a, L: RunnerLink>(
    setup: AttemptSetup<'a>,
    mut input: AttemptInput<'a, L, PtyOut>,
    notice: &impl LeaseNotice,
    live: &'a LiveTurn,
    outcome: impl FnOnce(Attempted<PtyOut>, &TurnSecrets) -> Result<TurnOk, AttemptError>,
    after: impl FnOnce(&TurnSecrets) -> Result<(), String>,
) -> Result<TurnOk, AttemptError> {
    let AttemptSetup {
        files,
        secrets,
        scrub,
    } = setup;
    let harness = input.harness;
    // 하네스가 돈 뒤(마운트 뒤)·정리 가드 전(임대 끝 전)에 지은 목록을 여기 둔다 — 결과 접기·턴 뒤 IO 가 그대로 받는다.
    let built: std::rc::Rc<std::cell::RefCell<Option<TurnSecrets>>> = std::rc::Rc::default();
    let slot = std::rc::Rc::clone(&built);
    let source = std::rc::Rc::new(secrets);
    let src = std::rc::Rc::clone(&source);
    let started = std::time::Instant::now();
    // 턴 토큰(PX0)이 「이 시도 뒤 레코드만」 세는 기준 — 벽시계.
    let started_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok());
    let client = input.client;
    input.after_run = Some(Box::new(move |out: &PtyOut| {
        if let Some(line) =
            turn_end_line(scrub.key, started.elapsed().as_millis(), out, live.reaped())
        {
            eprintln!("{line}");
        }
        let s = src.build(true);
        let (transcript, _) = transcript_record_paths(harness, scrub.session_id, scrub.homes);
        let mut records = Vec::new();
        let t = if late_records::handles(harness) {
            let window = TurnWindow {
                session_id: scrub.session_id,
                cwd: scrub.cwd,
                since_ms: started_at_ms.unwrap_or(i64::MAX),
            };
            records = late_records::find(scrub.key, harness, scrub.homes, window);
            late_records::scrub(scrub.key, &records, s.needles())
        } else {
            scrub_after_run(
                scrub.key,
                harness,
                transcript.as_deref(),
                scrub.session_id,
                &s,
            )
        };
        let lease_unreadable = s.lease_unreadable();
        *slot.borrow_mut() = Some(s);
        if t.failed > 0 {
            eprintln!(
                "[mentionTurn] {}: 기록 가리기 실패 {}곳",
                scrub.key, t.failed
            );
        }
        // #176: 마지막 활동 시각(`agent_config.last_turn_at`). 하네스가 돈 턴이면 성공·실패와 무관하게 남긴다 —
        // 「언제 마지막으로 움직였나」에 성공 여부는 없다(정본 mentionTurn 의 같은 자리). 실패는 턴을 실패로
        // 만들지 않고 로그만 — 화면의 활동이 왜 멈췄는지 답할 자리가 이 줄뿐이다.
        // **기록 가리기 뒤에 둔다** — 링크 요청은 답을 시한 없이 기다리므로, 앞에 두면 느린 서버·종료 SIGKILL 동안
        // 기록에 마운트한 비밀이 가려지지 않은 채 남는다(임대 끝 전이라는 점은 그대로다).
        // PX0 — 이 시도의 토큰 합계를 같은 보고에 싣는다(측정만). 읽지 못하면 본문 없이 — 예전과 같은 요청이다.
        // 기록 정리를 모두 마친 턴만 읽는다 — 아니면 보고는 토큰 없이 그대로 나간다.
        let tokens = started_at_ms
            .filter(|_| t.failed == 0 && !lease_unreadable)
            .and_then(|since| {
                crate::turn_tokens::read_turn_tokens(
                    harness,
                    transcript.as_deref(),
                    &records,
                    since,
                )
            })
            .map(|t| {
                let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                crate::turn_tokens::activity_body(harness, &t, ms, scrub.lease_id, scrub.attempt_id)
            });
        if let Err(e) = client.report_activity_with(tokens.as_ref()) {
            eprintln!(
                "[mentionTurn] {}: 활동 보고 실패(턴은 계속한다) — {e}",
                scrub.key
            );
        }
    }));
    let attempted = attempt_with_files(files, input, notice, &mut || live.gate());
    // 막힘·준비 실패로 하네스가 돌지 않았으면 비밀이 하네스에 간 적이 없다 — PAT·턴 열쇠만으로 접는다.
    let secrets = built
        .borrow_mut()
        .take()
        .unwrap_or_else(|| source.build(false));
    let res = outcome(attempted, &secrets);
    if res.is_ok()
        && let Err(e) = after(&secrets)
    {
        // 정본처럼 best-effort — 세션 상태는 이미 저장됐다. 사유는 로컬 로그에만(값은 들지 않는 MCP 오류 문장).
        eprintln!("[mentionTurn] {}: 턴 뒤 관측·통보 실패 — {e}", scrub.key);
    }
    res
}

/// SIGTERM 을 받고 끝난 하네스의 종료 코드(128 + 15).
pub const SIGTERM_EXIT: i32 = 143;

/// 정본 `#126` 턴 종료 줄 — `[mentionTurn] <key>: 턴 종료 (경과=<ms>ms, exitCode=<code | timeout (code)>)`.
/// 하네스가 끝났을 때만 낸다(띄우기 실패는 그 오류가 따로 남는다). 경과는 시도 시작부터다.
///
/// `reaped` 는 끝난 차례를 러너가 SIGTERM 으로 거뒀다는 뜻이다 — PTY 턴은 그렇게 끝나는 것이 보통이라 종료 코드가 143 이다.
/// 그때만 「정상 회수」를 덧붙인다. 시간 초과·다른 종료 코드·러너가 거두지 않은 143 은 그대로 둔다.
pub fn turn_end_line(key: &str, elapsed_ms: u128, out: &PtyOut, reaped: bool) -> Option<String> {
    let r = out.as_ref().ok()?;
    let exit = if r.timed_out {
        format!("timeout ({})", r.exit_code)
    } else if reaped && r.exit_code == SIGTERM_EXIT {
        format!("{} — 정상 회수(SIGTERM)", r.exit_code)
    } else {
        r.exit_code.to_string()
    };
    Some(format!(
        "[mentionTurn] {key}: 턴 종료 (경과={elapsed_ms}ms, exitCode={exit})"
    ))
}

#[cfg(test)]
#[path = "turn_run_tests.rs"]
mod tests;
