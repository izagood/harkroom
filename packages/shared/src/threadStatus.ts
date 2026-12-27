/**
 * 스레드 상태 리액션(D안) — 스레드 루트에 **하나만** 달리는, 서버가 정하는 상태 표시.
 *
 * 왜 서버가 정하는가: 에이전트가 직접 달게 하면 "러너가 죽었다"·"답 없이 끝났다"처럼 에이전트
 * 스스로 말할 수 없는 상태가 빠지고, 판정이 여러 자리에 있으면 갈라진다. 그래서 판정은 이
 * 순수 함수 하나이고, 서버가 사실(`ThreadStatusFacts`)을 모아 이것을 지난다.
 *
 * 어떻게 보이는가(2026-10-06, 소유자): 판정 결과는 `thread_status` 에 저장되고(행에 `statusReaction`),
 * 서버가 그것을 루트의 **진짜 리액션**으로도 단다 — 상태 주인 에이전트 이름으로, `message_reaction.source
 * = 'status'`(마이그 108). 그래서 데스크톱·모바일·웹이 이미 그리는 리액션 그대로 같게 보인다. 상태가
 * 바뀌면 서버가 이전 상태 리액션을 떼고 새로 단다. 끝남(✅)도 주인 이름으로 단다(소유자 B1) — 에이전트가
 * 완료 표시를 남겨야 끝난 것을 알고, 누가 남겼는지 리액션에 보인다. 사람 ✅ 와 한 칩에 모여 숫자가
 * 오르는 것은 받아들인다. 사람 리액션은 `source = 'user'` 라 서버가 건드리지 않는다.
 *
 * 화면의 `threadState()`(desktop `lib/threadState.ts`)와의 관계: 그쪽은 **보는 사람 기준**
 * (내 차례 / 남을 기다림)이고, 이것은 **스레드 기준**이다 — 사람에게 간 미답 물음이면 누가
 * 보든 🙋 다. 우선순위(내 차례 > 막힘 > 기다림 > 도는 중 > 끝남)와 실패 해소 규칙은 같다.
 */
export type ThreadStatus = 'received' | 'running' | 'waiting' | 'my-turn' | 'stuck' | 'done';

export const THREAD_STATUS_EMOJI: Record<ThreadStatus, string> = {
  received: '👀',
  running: '💬',
  waiting: '⏳',
  'my-turn': '🙋',
  stuck: '🚨',
  done: '✅',
};

/**
 * 사람이 멈춘 스레드 — 상태는 `done`, 사유가 이 값이다(이모지는 ✅ 대신 ⏹️). 새 상태 값을 두지 않은 까닭: 모르는
 * 상태를 받은 옛 앱은 낱말을 못 찾는다. `done` 의 사유는 옛 앱이 읽지 않는다.
 */
export const THREAD_STATUS_STOPPED = 'stopped';
export const THREAD_STATUS_STOPPED_EMOJI = '⏹️';

/** 이 상태가 「멈춤」인가 — 화면은 이때 「끝남」이라 하지 않는다. */
export function isStoppedStatus(s: Pick<ThreadStatusReaction, 'status' | 'reason'> | null | undefined): boolean {
  return s?.status === 'done' && s.reason === THREAD_STATUS_STOPPED;
}

/** 행에 실리는 상태 리액션. 없으면(에이전트가 한 번도 끼지 않은 스레드) `null`. */
export interface ThreadStatusReaction {
  status: ThreadStatus;
  emoji: string;
  /** 이 상태의 주인 에이전트(묻는 쪽·실패한 쪽·도는 쪽). 모르면 `null`. */
  accountId: string | null;
  /** 마우스를 올리면 보이는 이유 — ask 물음·fail 사유·기다리는 상대. 없으면 `null`. */
  reason: string | null;
  updatedAt: string;
}

/** 이 상태로 서버가 다는 이모지 — 멈춤만 표(`THREAD_STATUS_EMOJI`)와 다르다. */
export function threadStatusEmoji(s: Pick<ThreadStatusReaction, 'status' | 'reason'>): string {
  return isStoppedStatus(s) ? THREAD_STATUS_STOPPED_EMOJI : THREAD_STATUS_EMOJI[s.status];
}

/** 서버가 SQL 과 presence 로 모은 사실. 판정은 하지 않는다. */
export interface ThreadStatusFacts {
  /** 사람(아무나 또는 특정 사람)에게 간 가장 오래된 미답 물음. */
  humanAsk: { askerId: string; prompt: string | null } | null;
  /**
   * 안 풀린 가장 최근 실패. `gate` 는 그 실패가 `account_gate`(턴 시작 때 계정 설정 확인 화면이
   * 사람의 선택을 기다린다)인가다 — 사람이 한 번 답하면 풀리므로 🚨 가 아니라 🙋 다. `folder_trust` 도 같다.
   * `code` 는 실패 갈래다 — `slow_start` 는 알림일 뿐이라 🚨 가 아니라 ⏳ 다. `canceled` 는 사람이 멈춘 것이라 막힘이 아니다.
   */
  failure: { accountId: string; what: string | null; gate?: boolean; code?: string } | null;
  /** 가장 최근 말에 실린 막힌 부름(`mentionDenied`·`mentionChainCapped`) — 그 뒤에 말이 없을 때만. */
  deniedMention: { authorId: string; targets: string[] } | null;
  /** 에이전트에게 간 미답 물음·열린 위임. */
  agentWait: { waiterId: string; blockedById: string | null } | null;
  /** 아직 울리지 않은 깨움 예약. */
  openWake: { accountId: string; wakeAt: string } | null;
  /**
   * 이 스레드를 **보고처로 둔** 아직 울리지 않은 깨움(2026-10-06). 앵커는 다른 스레드다 — 여기서 기다리는 사람에게
   * "다른 곳에서 확인하고 여기 보고한다" 를 ⏳ 로 보인다. 옛 서버·시험 더블은 싣지 않는다(없으면 null 과 같다).
   */
  openReportWake?: { accountId: string; wakeAt: string } | null;
  /**
   * 이 스레드를 **보고처로 둔** 아직 안 끝난 위임(2026-12-09). 위임 글은 다른 스레드(다른 채널일 수도)에 있다 — 넘긴 턴이
   * 끝나도 여기서는 담당의 보고를 기다린다. 모양은 `agentWait` 와 같다(위임자·담당). 옛 서버·시험 더블은 싣지 않는다.
   */
  openReportDelegation?: { waiterId: string; blockedById: string | null } | null;
  /** 배달됐지만 아직 읽지 않은 에이전트 앞 멘션. */
  pendingMention: { agentId: string } | null;
  /** 스레드의 마지막 말. */
  last: { kind: string; authorId: string; authorIsAgent: boolean } | null;
  /** 스레드에 에이전트가 한 번이라도 말했거나 불렸는가. 아니면 상태를 달지 않는다. */
  agentInvolved: boolean;
}

export interface ThreadStatusDecision {
  status: ThreadStatus;
  accountId: string | null;
  reason: string | null;
}

/**
 * 판정. **위에서부터 이긴다** — 하나의 스레드는 한 상태만 받는다.
 *
 * 1. 🙋 사람에게 간 미답 물음 — 답 한 번으로 풀리므로 가장 세다(`threadState` 와 같은 이유)
 *    · 안 풀린 실패가 `account_gate`·`folder_trust` 면 그것도 🙋 다(그 터미널에서 한 번 답하면 풀린다)
 * 2. 🚨 안 풀린 실패 · 막힌 부름 · 마지막 말이 진행인데 그 에이전트가 죽었다
 * 3. ⏳ 에이전트를 기다리는 물음·위임 · 이 스레드를 보고처로 둔 열린 위임 · 열린 깨움 · 이 스레드를 보고처로 둔 열린 깨움 ·
 *    늦은 시작(`slow_start`)
 * 4. 💬 마지막 말이 진행이고 그 에이전트가 살아 있다(모르면 살아 있다고 둔다)
 * 5. 👀 배달됐지만 아직 아무 말 없는 멘션
 * 6. ⏹️ 사람이 그 턴을 멈췄고(`canceled`) 열린 것이 없다 — `done` + 사유 [`THREAD_STATUS_STOPPED`]
 * 7. ✅ 그 외 — 에이전트가 낀 스레드에서 열린 것이 없다
 *
 * `live` 가 `null` 이면 '모른다'다 — 모른다는 이유로 붉게 칠하지 않는다.
 */
export function decideThreadStatus(f: ThreadStatusFacts, live: ReadonlySet<string> | null): ThreadStatusDecision | null {
  if (!f.agentInvolved) return null;
  if (f.humanAsk) return { status: 'my-turn', accountId: f.humanAsk.askerId, reason: f.humanAsk.prompt };
  // 관문 대기는 물음과 같은 결이다 — 사람이 한 번 답하면 풀린다(2026-10-02, 관문 대응 안 2).
  const slowStart = f.failure?.code === 'slow_start' ? f.failure : null;
  const stopped = f.failure?.code === 'canceled' ? f.failure : null;
  if (f.failure && !slowStart && !stopped && (f.failure.gate || f.failure.code === 'folder_trust')) {
    return { status: 'my-turn', accountId: f.failure.accountId, reason: f.failure.what };
  }
  if (f.failure && !slowStart && !stopped) return { status: 'stuck', accountId: f.failure.accountId, reason: f.failure.what };
  if (f.deniedMention) {
    return { status: 'stuck', accountId: f.deniedMention.authorId, reason: f.deniedMention.targets.join(', ') || null };
  }
  const lastProgress = f.last && f.last.authorIsAgent && (f.last.kind === 'progress') ? f.last.authorId : null;
  if (lastProgress && live !== null && !live.has(lastProgress) && !f.openWake && !f.agentWait && !f.openReportDelegation) {
    return { status: 'stuck', accountId: lastProgress, reason: null };
  }
  if (f.agentWait) return { status: 'waiting', accountId: f.agentWait.waiterId, reason: f.agentWait.blockedById };
  // 다른 스레드로 넘기고 보고처만 여기로 둔 일 — 이 스레드 안의 위임과 같은 모양이다(서버 `thread_status.rs` 와 같은 순서).
  if (f.openReportDelegation) {
    return { status: 'waiting', accountId: f.openReportDelegation.waiterId, reason: f.openReportDelegation.blockedById };
  }
  if (f.openWake) return { status: 'waiting', accountId: f.openWake.accountId, reason: f.openWake.wakeAt };
  // 보고처 깨움은 열린 깨움 **바로 뒤**다(designer 10-06). 사유는 시각뿐 — 상태 행은 채널 청중 전원이 보므로
  // 앵커의 사유·채널을 싣지 않는다(#1208 security n1).
  if (f.openReportWake) return { status: 'waiting', accountId: f.openReportWake.accountId, reason: f.openReportWake.wakeAt };
  // 늦은 시작은 알림일 뿐이다 — 기다림의 결(⏳)이다. 막힘(막힌 부름·죽은 진행)은 이긴다.
  if (slowStart) return { status: 'waiting', accountId: slowStart.accountId, reason: slowStart.what };
  if (lastProgress) return { status: 'running', accountId: lastProgress, reason: null };
  if (f.pendingMention) return { status: 'received', accountId: f.pendingMention.agentId, reason: null };
  if (stopped) return { status: 'done', accountId: stopped.accountId, reason: THREAD_STATUS_STOPPED };
  const lastAgent = f.last && f.last.authorIsAgent ? f.last.authorId : null;
  return { status: 'done', accountId: lastAgent, reason: null };
}
