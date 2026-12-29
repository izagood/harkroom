//! 정본 `mentionTurn.ts::runMentionTurn` 의 「턴의 끝」 상태와 판정(B4-2c) — `end` 객체·`reclaim`·`turnIsDone`·
//! `reconsiderEnd`·`probeStall` 의 판정 몫.
//!
//! TUI 는 답하고도 죽지 않으므로 러너가 끝을 정한다. 끝의 정의는 **"발화했고 아무도 안 본다"** 다.
//! 여기에는 판정만 있다 — 시계(회수 유예)를 세우고 끊는 일, SIGTERM·Enter 를 실제로 보내는 일, 기록 mtime 을
//! 읽는 일은 부르는 쪽(턴 루프)이 돌려받은 [`EndAction`]·[`StallVerdict`] 대로 한다.
//! 정본은 `await` 뒤에 끝 조건을 다시 보지만, 여기서는 읽은 값을 받아 한 번에 판정하므로 그 재확인이 같은 자리에 있다.

use crate::harness_errors::HarnessApiError;
use crate::harness_records::HarnessTurnError;
use crate::turn_notice::error_line;

/// 가린 뒤 남는 것이 없는 API 오류 줄 자리(정본 `'(오류 줄은 가려졌다)'`).
pub const MASKED_API_ERROR: &str = "(오류 줄은 가려졌다)";

/// 기록 꼬리(정본 `end.tail`). `None` 은 판정할 수 없다는 뜻이다(읽지 못하는 하네스·파일 없음).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    Ended,
    Working,
}

/// 끝 판정의 설정(정본 `deps.orphanMs`·`finishedReclaimMs`·`backgroundWaitMs`·`turnTimeoutMs`·`harnessStallMs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndConfig {
    /// 끝났지만 자식 작업을 모를 때의 회수 유예. 정본 기본 60초.
    pub orphan_ms: u64,
    /// 끝났고 자식이 0으로 확인됐을 때의 유예. 정본 기본 0(곧바로 거둔다).
    pub finished_reclaim_ms: u64,
    /// 하위 에이전트 대기 상한. 정본은 없으면 `turnTimeoutMs`.
    pub background_wait_ms: u64,
    /// 기록도 화면도 그대로인 시간 상한. 0 이하면 정지 판정을 끈다. 정본 기본 10분.
    pub stall_ms: i64,
    /// 무발화 시계(정본 `turnTimeoutMs` 를 `schedule(onSilence, …)` 로 걸던 것) — 턴 시작 뒤 이만큼 발화가 없고 관찰자도
    /// 없으면 거둔다. **사람을 기다리는 중(`awaiting_human`)이어도 잰다** — 사람이 안 보는 턴의 승인 물음은 아무도 답하지
    /// 않는다(2026-12-10: codex 승인 대기 턴이 97분 넘게 섰다). 0 이면 끈다.
    pub silence_ms: u64,
}

impl EndConfig {
    pub fn new(turn_timeout_ms: u64) -> Self {
        Self {
            orphan_ms: 60_000,
            finished_reclaim_ms: 0,
            background_wait_ms: turn_timeout_ms,
            stall_ms: 10 * 60_000,
            silence_ms: turn_timeout_ms,
        }
    }
}

/// 정본 `end` 객체 중 판정이 보는 몫. 통지 중복 표(deniedSeen 등)·관문 몫은 그것을 쓰는 조각이 따로 갖는다.
/// **`Debug` 는 API 오류 원문을 싣지 않는다**(손으로 짠다 — 길이만). 원문에 키·토큰 조각이 섞일 수 있다.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct EndState {
    /// PTY 손잡이가 있다(정본 `end.controls !== null`).
    pub has_controls: bool,
    pub exited: bool,
    pub spoke: bool,
    pub viewers: u32,
    pub silenced: bool,
    /// 무발화 시계가 찼을 때 발화를 확인할 수 없어 한 번 미뤘다(정본 `silenceDeferred`).
    pub silence_deferred: bool,
    /// 러너가 이 턴을 죽였다 — 종료 코드(143)로는 회수·무발화·스스로 죽음을 못 가른다.
    pub reclaimed: bool,
    /// 하네스가 낸 API 오류 줄 원문(정본 `end.apiError`). **판정(한도·자격증명)용이고 글에 그대로 싣지 않는다** —
    /// 통지는 [`EndState::api_error_notice`] 를 거친다.
    pub api_error: Option<String>,
    /// 같은 오류의 계정 거절 코드(`harness_errors::CREDENTIAL_CODES`) — 판정용.
    pub api_credential_code: Option<&'static str>,
    /// 하네스가 자기 기록에 남긴 API 오류 — 이미 [`error_line`] 을 거친 값(정본 `end.recordedApiError`). 실패 글로만 쓴다.
    pub recorded_api_error: Option<String>,
    /// 하네스가 자기 기록에 구조값으로 남긴 이 턴의 오류(C1a) — 한도·로그인 판정 재료. 문장은 [`Self::recorded_api_error`] 에
    /// 가려서 따로 든다.
    pub harness_turn_error: Option<HarnessTurnError>,
    pub stalled: bool,
    pub stalled_idle_ms: i64,
    pub awaiting_human: bool,
    pub finished: bool,
    /// 기록이 말한 남은 하위 에이전트 수. `None` 은 모른다.
    pub pending: Option<u32>,
    pub background_since_ms: Option<i64>,
    /// 하위 에이전트 대기 상한이 차서 거뒀다 — 그때 남아 있던 수. 스레드에 끊겼다고 알린다.
    pub background_cut: Option<u32>,
    /// 하네스 기록이 마지막으로 자란 것을 본 시각(ms).
    pub last_life_ms: i64,
    /// 화면 바이트가 마지막으로 온 시각(ms). 0 은 아직 못 봤다.
    pub last_data_at_ms: i64,
    pub tail: Option<Tail>,
    /// 정지 직전 Enter 를 이미 한 번 쳤다 — 한 턴에 한 번만.
    pub unsent_nudged: bool,
    /// 회수 시계가 서 있다(정본 `end.cancelReclaim !== null`).
    pub reclaim_armed: bool,
    /// 지금 선 회수 시계의 유예(ms).
    pub reclaim_grace_ms: u64,
    /// 이 턴의 끝을 **화면**으로 알았다(정본 `end.screenEnded`) — 턴 뒤 침묵 통지가 ✅ 대신 답을 옮길지 가른다.
    pub screen_ended: bool,
    /// 화면으로 끝을 안 턴의 입력창 위 답 줄(정본 `end.screenSaid`). 판정 재료 — 글로 나갈 때는 침묵 통지의 가림을 지난다.
    pub screen_said: Option<String>,
    /// 화면으로 끝을 안 턴의 하네스 자체 기록 끝말(codex rollout·opencode export). 판정 재료 — 글로 나갈 때는 침묵 통지의 가림을 지난다.
    pub screen_record_said: Option<String>,
    /// 화면으로 끝을 안 턴의 하네스 기록이 이 턴의 끝 선언(`objective.set` done)을 말한다 — 턴 뒤 침묵 통지가 실패 줄 대신 ✅ 만 단다.
    pub screen_record_done: bool,
}

impl std::fmt::Debug for EndState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let len = |s: &Option<String>| s.as_ref().map(|v| format!("<{} bytes>", v.len()));
        f.debug_struct("EndState")
            .field("has_controls", &self.has_controls)
            .field("exited", &self.exited)
            .field("spoke", &self.spoke)
            .field("viewers", &self.viewers)
            .field("silenced", &self.silenced)
            .field("silence_deferred", &self.silence_deferred)
            .field("reclaimed", &self.reclaimed)
            .field("api_error", &len(&self.api_error))
            .field("api_credential_code", &self.api_credential_code)
            .field("recorded_api_error", &len(&self.recorded_api_error))
            .field("harness_turn_error", &self.harness_turn_error)
            .field("stalled", &self.stalled)
            .field("stalled_idle_ms", &self.stalled_idle_ms)
            .field("awaiting_human", &self.awaiting_human)
            .field("finished", &self.finished)
            .field("pending", &self.pending)
            .field("background_since_ms", &self.background_since_ms)
            .field("background_cut", &self.background_cut)
            .field("last_life_ms", &self.last_life_ms)
            .field("last_data_at_ms", &self.last_data_at_ms)
            .field("tail", &self.tail)
            .field("unsent_nudged", &self.unsent_nudged)
            .field("reclaim_armed", &self.reclaim_armed)
            .field("reclaim_grace_ms", &self.reclaim_grace_ms)
            .field("screen_ended", &self.screen_ended)
            .field("screen_said", &len(&self.screen_said))
            .field("screen_record_said", &len(&self.screen_record_said))
            .field("screen_record_done", &self.screen_record_done)
            .finish()
    }
}

/// [`reconsider_end`] 가 부르는 쪽에 시키는 시계 일.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndAction {
    /// 아무것도 바꾸지 않는다(이미 더 짧거나 같은 유예가 서 있다·이미 죽었다).
    Keep,
    /// 서 있던 회수 시계를 끊는다(있으면).
    Disarm,
    /// 서 있던 시계를 끊고 `grace` ms 뒤 회수 시계를 새로 세운다. 시계가 울리면 [`EndState::on_reclaim_timer`].
    Arm { grace_ms: u64 },
    /// 서 있던 시계를 끊고 지금 거둔다 — `kill` 이 참이면 SIGTERM 을 보낸다([`EndState::reclaim`] 의 결과).
    ReclaimNow { kill: bool },
}

impl EndState {
    /// 정본 `reclaim()` — 죽일 것이 있으면 `reclaimed` 를 세우고 `true`(부르는 쪽이 SIGTERM).
    /// PTY 가 아직 없으면 할 일이 없다 — 그 창의 중단은 스폰 앞 가드가 받는다.
    pub fn reclaim(&mut self) -> bool {
        if self.exited || !self.has_controls {
            return false;
        }
        self.reclaimed = true;
        true
    }

    /// 정본 `turnIsDone` — 차례가 끝났거나, 말했는데 기록 꼬리를 판정할 수 없다.
    pub fn turn_is_done(&self) -> bool {
        self.finished || (self.spoke && self.tail.is_none())
    }

    /// 회수 시계가 울렸다(정본 `schedule(() => { end.cancelReclaim = null; reclaim(); })`). `true` 면 SIGTERM.
    pub fn on_reclaim_timer(&mut self) -> bool {
        self.reclaim_armed = false;
        self.reclaim()
    }

    /// 정본 `probeApiError` 의 기록 갈래 — 하네스가 자기 기록에 API 오류를 남겼다. 이미 끝났거나 말했으면 무시(`None`).
    /// 받으면 가린 한 줄로 적고 회수한다 — `Some(true)` 면 SIGTERM. 가린 뒤 남는 것이 없으면 자리표시 문구를 싣는다.
    pub fn on_recorded_api_error(
        &mut self,
        recorded: &str,
        pat: &str,
        secrets: &[String],
    ) -> Option<bool> {
        if self.exited || self.spoke {
            return None;
        }
        let line = error_line(recorded, pat, secrets);
        self.recorded_api_error = Some(if line.is_empty() {
            MASKED_API_ERROR.to_owned()
        } else {
            line
        });
        Some(self.reclaim())
    }

    /// 하네스가 자기 기록에 구조값 오류를 남겼다(C1a). 판정 재료로 쥐고, 문장은 가려서 실패 글 자리에 둔다. 이미 끝났거나
    /// 말했으면 무시(`None`) — 말한 뒤의 한도를 실패로 읽으면 재시도가 두 번 답한다.
    pub fn on_harness_turn_error(
        &mut self,
        err: HarnessTurnError,
        pat: &str,
        secrets: &[String],
    ) -> Option<bool> {
        if self.exited || self.spoke {
            return None;
        }
        let line = error_line(&err.message, pat, secrets);
        self.recorded_api_error = Some(if line.is_empty() {
            MASKED_API_ERROR.to_owned()
        } else {
            line
        });
        self.harness_turn_error = Some(err);
        Some(self.reclaim())
    }

    /// 정본 `probeApiError` 의 오류 줄 갈래 — 원문은 판정용으로만 쥐고 회수한다. `Some(true)` 면 SIGTERM.
    pub fn on_api_error(&mut self, err: impl Into<HarnessApiError>) -> Option<bool> {
        if self.exited || self.spoke {
            return None;
        }
        let err = err.into();
        self.api_error = Some(err.text);
        self.api_credential_code = err.credential_code;
        Some(self.reclaim())
    }

    /// 실패 통지에 싣는 API 오류 한 줄 — 기록 갈래(이미 가림)가 먼저, 아니면 오류 줄 원문을 [`error_line`] 으로 가린다
    /// (security #1971 낮음: 정본은 `apiError` 원문을 그대로 실었다). 가린 뒤 남는 것이 없으면 자리표시 문구.
    pub fn api_error_notice(&self, pat: &str, secrets: &[String]) -> Option<String> {
        if let Some(r) = &self.recorded_api_error {
            return Some(r.clone());
        }
        let raw = self.api_error.as_deref()?;
        let line = error_line(raw, pat, secrets);
        Some(if line.is_empty() {
            MASKED_API_ERROR.to_owned()
        } else {
            line
        })
    }

    fn disarm(&mut self) {
        self.reclaim_armed = false;
    }
}

/// 정본 `reconsiderEnd` — 발화·기록 꼬리·뷰어 어느 쪽이 바뀌어도 여기로 모인다.
pub fn reconsider_end(end: &mut EndState, now_ms: i64, cfg: &EndConfig) -> EndAction {
    if end.exited {
        return EndAction::Keep;
    }
    if !end.turn_is_done() || end.viewers > 0 {
        end.disarm();
        return EndAction::Disarm;
    }
    // 끝났는데 하위 에이전트가 남았으면 거두지 않고 기다린다 — 상한이 차면 거두고 그 수를 남긴다.
    if let (true, Some(pending)) = (end.finished, end.pending)
        && pending > 0
    {
        let since = *end.background_since_ms.get_or_insert(now_ms);
        if now_ms.saturating_sub(since) < cfg.background_wait_ms as i64 {
            end.disarm();
            return EndAction::Disarm;
        }
        end.background_cut = Some(pending);
        end.disarm();
        return EndAction::ReclaimNow {
            kill: end.reclaim(),
        };
    }
    let grace = if end.finished && end.pending == Some(0) {
        cfg.finished_reclaim_ms
    } else {
        cfg.orphan_ms
    };
    if end.reclaim_armed {
        // 다시 세우면 유예가 늘어난다 — 더 짧은 유예가 가능해졌을 때만 바꿔 세운다.
        if grace >= end.reclaim_grace_ms {
            return EndAction::Keep;
        }
        end.disarm();
    }
    end.reclaim_grace_ms = grace;
    if grace == 0 {
        return EndAction::ReclaimNow {
            kill: end.reclaim(),
        };
    }
    end.reclaim_armed = true;
    EndAction::Arm { grace_ms: grace }
}

/// [`probe_silence`] 의 판정.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SilenceVerdict {
    /// 아직이다(시계 전·발화함·관찰자 있음·하위 에이전트 대기·시계 꺼짐).
    Alive,
    /// 시계가 찼지만 발화를 확인할 수 없어 한 번 미뤘다(같은 길이만큼 더 본다).
    Deferred,
    /// 답 없이 시계가 찼다 — `silenced` 를 세웠다. `kill` 이 참이면 SIGTERM.
    Silenced { kill: bool },
}

/// 정본 `onSilence` — TUI 는 답하고도 죽지 않으므로 `turnTimeoutMs` 는 프로세스 수명이 아니라 「답 없이 흐른 시간」을 잰다.
/// Rust 이식 때 `TurnIo::silence` 자리만 두고 시계를 걸지 않아, TUI 턴(PTY `timeout_ms` 0)은 확인 창 앞에서 끝없이 섰다
/// (`awaiting_human` 이면 정지 판정도 쉰다). 탐침 주기가 이 판정을 부른다 — 주기 오차(수 초)만큼 늦을 수 있다.
/// `started_ms` 가 0 이면(모름) 재지 않는다. `thread_unreadable` 은 이번 주기에 발화를 확인하지 못했다는 뜻이다.
pub fn probe_silence(
    end: &mut EndState,
    started_ms: i64,
    thread_unreadable: bool,
    now_ms: i64,
    cfg: &EndConfig,
) -> SilenceVerdict {
    if cfg.silence_ms == 0 || started_ms <= 0 || end.silenced {
        return SilenceVerdict::Alive;
    }
    if end.exited || end.spoke || end.viewers > 0 {
        return SilenceVerdict::Alive;
    }
    // 차례를 끝내고 하위 에이전트를 기다리는 중이면 그 상한(`background_wait_ms`)이 정한다.
    if end.background_since_ms.is_some() && end.finished && end.pending.unwrap_or(0) > 0 {
        return SilenceVerdict::Alive;
    }
    let limit = i64::try_from(cfg.silence_ms).unwrap_or(i64::MAX);
    let rounds = if end.silence_deferred { 2 } else { 1 };
    if now_ms.saturating_sub(started_ms) < limit.saturating_mul(rounds) {
        return SilenceVerdict::Alive;
    }
    if thread_unreadable && !end.silence_deferred {
        end.silence_deferred = true;
        return SilenceVerdict::Deferred;
    }
    end.silenced = true;
    SilenceVerdict::Silenced {
        kill: end.reclaim(),
    }
}

/// [`probe_stall`] 의 판정.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StallVerdict {
    /// 아직 접지 않는다(살아 있음·판정 불가·관찰자 있음).
    Alive,
    /// 화면이 제출 대기다 — 접지 않고 Enter(`\r`) 를 한 번 친다. 한 턴에 한 번만 온다.
    PressEnter,
    /// 멈췄다 — `stalled` 를 세웠다. `kill` 이 참이면 SIGTERM.
    Stalled { idle_ms: i64, kill: bool },
}

/// [`probe_stall`] 에 넘기는 이번 주기의 관측.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StallProbe {
    /// 이 하네스는 세션 기록을 읽을 줄 안다(정본 `readsSessionTranscript`).
    pub reads_transcript: bool,
    /// 읽은 기록 mtime(ms). 못 읽었으면 `None` — 그것을 정지로 읽지 않는다.
    pub transcript_mtime_ms: Option<i64>,
    /// 화면 꼬리가 「입력줄에 붙여넣기가 남은 제출 대기」로 보인다(정본 `unsentHint && looksReadyForPrompt`).
    /// 하네스에 그 힌트가 없으면 `false`.
    pub looks_unsent: bool,
    pub now_ms: i64,
}

/// 정본 `probeStall` 의 판정 — **살아 있음의 증거는 둘이다(기록이 자라거나, 화면이 흐르거나)**, 둘 다 멈춰야 정지다.
/// 긴 셸 명령(CI 기다리기)은 기록을 멈추지만 화면은 계속 그린다(2026-09-16 실측: 하루 6건이 그렇게 접혔다).
pub fn probe_stall(end: &mut EndState, probe: StallProbe, cfg: &EndConfig) -> StallVerdict {
    if cfg.stall_ms <= 0 || end.awaiting_human || end.exited || end.spoke || end.finished {
        return StallVerdict::Alive;
    }
    if probe.reads_transcript
        && let Some(mtime) = probe.transcript_mtime_ms
        && mtime > end.last_life_ms
    {
        end.last_life_ms = mtime;
    }
    // 관찰자가 있으면 재지 않는다 — 사람이 그 터미널에서 직접 치고 있을 수 있다.
    if end.viewers > 0 {
        return StallVerdict::Alive;
    }
    // 기록을 못 읽는 하네스는 화면을 한 번이라도 봐야 잰다 — 턴 시작 시각은 생존 증거가 아니다.
    if !probe.reads_transcript && end.last_data_at_ms == 0 {
        return StallVerdict::Alive;
    }
    let life = end.last_life_ms.max(end.last_data_at_ms);
    if life == 0 {
        return StallVerdict::Alive;
    }
    let idle_ms = probe.now_ms - life;
    if idle_ms < cfg.stall_ms {
        return StallVerdict::Alive;
    }
    // 프롬프트가 입력줄에 칩으로 남은 채 10분이 지나면 Enter 한 번이면 풀린다(2026-10-07). 두 번째면 그대로 접는다.
    if probe.looks_unsent && !end.unsent_nudged && end.has_controls {
        end.unsent_nudged = true;
        end.last_life_ms = probe.now_ms;
        return StallVerdict::PressEnter;
    }
    end.stalled = true;
    end.stalled_idle_ms = idle_ms;
    StallVerdict::Stalled {
        idle_ms,
        kill: end.reclaim(),
    }
}

#[cfg(test)]
#[path = "turn_end_tests.rs"]
mod tests;
