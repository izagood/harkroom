import { useEffect, useState } from 'react';
import type { InboxTodayOpen, InboxTodayOpenItem } from '@harkroom/shared';
import { getCommunityController, useCommunityRegistry } from '../state/communities';
import { errorTextNow } from './errorText';

/**
 * 「내 차례」(s219, 소유자 2026-12-02 A안) — 여러 스레드에 흩어진, **내가 답해야 하는 열린 카드**를
 * 한 곳에 모은다. 서버 길은 이미 있다(`GET /inbox/today/open`, `inbox_today.rs`). 화면은 그 답을
 * 그대로 그리고, 묶음 순서만 여기서 정한다.
 *
 * ## 폴러를 모듈에 두는 이유 — `collabProposals.ts` 와 같은 규율
 *
 * 이 값을 보는 곳이 둘이다(사이드바 줄의 수, 가운데 화면의 목록). 각자 타이머를 가지면 같은
 * 요청을 두 번 내고, 두 곳이 서로 다른 순간을 보여 「사이드바는 3인데 목록은 2」가 된다.
 *
 * ## 상태가 셋인 이유
 *
 * `unknown`(물었지만 못 받음)을 빈 목록처럼 그리면 「지금 고를 것이 없다」가 서고, 사람은
 * 기다리는 카드가 없다고 믿는다 — 이 화면이 답하는 물음이 바로 그것이라 거짓이 가장 비싸다.
 */
export type MyTurnSnapshot =
  | { kind: 'checking' }
  | { kind: 'known'; open: InboxTodayOpen }
  | { kind: 'unknown'; reason: string }
  /**
   * 서버에 이 길이 없다(404 — `GET /inbox/today/open` 은 v0.4.445 부터). **스스로 물러난다**:
   * 다시 묻지 않고, 사이드바 줄도 그리지 않는다. 하한(`MIN_SERVER_VERSION`)을 올리지 않는 근거다
   * (`serverSurface.test.ts` 머리의 「없으면 스스로 물러나는 읽기」).
   */
  | { kind: 'absent' };

/**
 * 주기 30초. 카드는 사람이 답할 때까지 **머무는 것**이라 몇 초 늦어도 거짓이 되지 않는다.
 * 대신 답한 직후에는 `refreshMyTurn()` 으로 바로 다시 묻는다 — 누른 카드가 30초 동안 남아
 * 있으면 「눌러도 안 먹혔다」로 읽힌다.
 */
export const MY_TURN_POLL_MS = 30_000;

interface Poll {
  snapshot: MyTurnSnapshot;
  listeners: Set<(snapshot: MyTurnSnapshot) => void>;
  timer: ReturnType<typeof setInterval>;
}

/**
 * 커뮤니티마다 폴러 하나(`agentTurns.ts` 의 `wakePolls` 와 같은 모양). 하나만 두면 커뮤니티를
 * 바꾼 직후 다음 주기까지 **다른 커뮤니티의 카드 수**가 사이드바에 남는다.
 */
const polls = new Map<string, Poll>();

async function askOnce(communityId: string): Promise<void> {
  const poll = polls.get(communityId);
  if (!poll) return;
  let next: MyTurnSnapshot;
  try {
    const open = await getCommunityController(communityId).api.inboxTodayOpen();
    // 모양이 틀린 답(목록 칸이 없음)은 「모른다」로 둔다 — 빈 목록으로 읽으면 「고를 것이 없다」는 거짓이 선다.
    next = Array.isArray(open?.items) ? { kind: 'known', open } : { kind: 'unknown', reason: 'invalid response' };
  } catch (err) {
    next = isNotFound(err) ? { kind: 'absent' } : { kind: 'unknown', reason: errorTextNow(err) };
  }
  // 묻는 사이 화면이 다 사라졌으면(폴러가 걷혔으면) 늦게 온 답은 버린다.
  if (polls.get(communityId) !== poll) return;
  poll.snapshot = next;
  if (next.kind === 'absent') clearInterval(poll.timer);
  for (const listener of poll.listeners) listener(next);
}

function isNotFound(err: unknown): boolean {
  return typeof err === 'object' && err !== null && (err as { status?: unknown }).status === 404;
}

/** 답한 뒤·다시 시도할 때 지금 커뮤니티를 바로 다시 묻는다. 보는 화면이 없으면 묻지 않는다. */
export function refreshMyTurn(): Promise<void> {
  return askOnce(useCommunityRegistry.getState().activeId);
}

export function useMyTurn(enabled: boolean): MyTurnSnapshot {
  const key = useCommunityRegistry((s) => s.activeId);
  // 답에 그 커뮤니티 키를 붙여 둔다 — 커뮤니티를 바꾼 직후 첫 그림(effect 가 돌기 전 한 프레임)에
  // 앞 커뮤니티의 수가 새 커뮤니티 이름 옆에 서지 않게. 키가 다르면 지금 키의 폴러 답(없으면 checking)을 쓴다.
  const [state, setState] = useState<{ key: string; snapshot: MyTurnSnapshot }>(() => ({
    key,
    snapshot: polls.get(key)?.snapshot ?? { kind: 'checking' },
  }));
  useEffect(() => {
    setState({ key, snapshot: polls.get(key)?.snapshot ?? { kind: 'checking' } });
    if (!enabled) return;
    let poll = polls.get(key);
    if (!poll) {
      poll = {
        snapshot: { kind: 'checking' },
        listeners: new Set(),
        timer: setInterval(() => { void askOnce(key); }, MY_TURN_POLL_MS),
      };
      polls.set(key, poll);
      void askOnce(key);
    }
    const mine = poll;
    const listener = (snapshot: MyTurnSnapshot) => setState({ key, snapshot });
    mine.listeners.add(listener);
    return () => {
      mine.listeners.delete(listener);
      if (mine.listeners.size) return;
      clearInterval(mine.timer);
      // 마지막 구독자가 떠나면 답을 버린다 — 다시 열었을 때 몇 분 전 목록이 먼저 서지 않게.
      if (polls.get(key) === mine) polls.delete(key);
    };
  }, [enabled, key]);
  if (!enabled) return { kind: 'checking' };
  return state.key === key ? state.snapshot : (polls.get(key)?.snapshot ?? { kind: 'checking' });
}

/**
 * 묶음 순서: **권한 → 질문 → 막힘**. 사람 손이 가장 급한 것부터다 — 권한은 에이전트가 그 자리에
 * 멈춰 있고, 질문은 고르면 바로 풀리고, 막힘은 스레드를 읽어야 풀린다. 빈 묶음은 돌려주지
 * 않는다(그리지 않는다). 묶음 안의 순서는 서버가 준 그대로다 — 최신순(카드가 선 시각 내림차순, `inbox_today.rs` `sort_newest_first`).
 */
export const MY_TURN_GROUPS = ['permission', 'ask', 'blocked'] as const;
export type MyTurnKind = (typeof MY_TURN_GROUPS)[number];

export function groupMyTurn(items: readonly InboxTodayOpenItem[]): { kind: MyTurnKind; items: InboxTodayOpenItem[] }[] {
  return MY_TURN_GROUPS
    .map((kind) => ({ kind, items: items.filter((item) => item.kind === kind) }))
    .filter((group) => group.items.length > 0);
}

/**
 * 목록에서 바로 누를 수 있는 질문인가. **선택지 1~3개이고 낡았다는 표지가 없는 질문만**이다.
 * - 넷 이상은 줄 폭에서 버튼이 접혀 엉뚱한 것을 누르기 쉽다 → 스레드 카드에서 고른다.
 * - `staleHint` 가 있으면(스레드가 끝났거나 더 새 카드가 있음) 이미 의미를 잃었을 수 있다 →
 *   맥락을 보고 고르게 스레드로 보낸다.
 * - 권한·막힘은 여기서 답하지 않는다. 권한은 규칙·이유·한도를 보고 정해야 하고 그 카드가 스레드에
 *   있다. 이 화면은 **모아 보여 주는 곳**이지 두 번째 승인 창구가 아니다.
 */
export function canAnswerInline(item: InboxTodayOpenItem): boolean {
  return item.kind === 'ask'
    && !!item.messageId
    && item.staleHint === null
    && !!item.options
    && item.options.length >= 1
    && item.options.length <= 3;
}
