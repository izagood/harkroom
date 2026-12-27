import { useEffect, useState } from 'react';
import type { InboxTodayOpen, InboxTodayOpenItem } from '@harkroom/shared';
import { readPermissionOnce } from '../components/PermissionOncePanel';
import { localDayKey } from './day';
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
  /** 못 받았다. `last` 는 바로 앞에 받은 목록 — 한 번 실패했다고 읽던 카드를 치우지 않는다. */
  | { kind: 'unknown'; reason: string; last?: InboxTodayOpen }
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
  if (next.kind === 'unknown') {
    const last = openOf(poll.snapshot);
    if (last) next = { ...next, last };
  }
  poll.snapshot = next;
  if (next.kind === 'absent') clearInterval(poll.timer);
  for (const listener of poll.listeners) listener(next);
}

/** 지금 그릴 목록 — 못 받았으면 마지막으로 받은 것. 한 번도 못 받았으면 null. */
export function openOf(snapshot: MyTurnSnapshot): InboxTodayOpen | null {
  return snapshot.kind === 'known' ? snapshot.open : snapshot.kind === 'unknown' ? snapshot.last ?? null : null;
}

function isNotFound(err: unknown): boolean {
  return typeof err === 'object' && err !== null && (err as { status?: unknown }).status === 404;
}

/** 답한 뒤·다시 시도할 때 지금 커뮤니티를 바로 다시 묻는다. 보는 화면이 없으면 묻지 않는다. */
export function refreshMyTurn(communityId = useCommunityRegistry.getState().activeId): Promise<void> {
  return askOnce(communityId);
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

/** 종류의 순서 — 거르기 버튼과 찾기 창이 같이 쓴다. */
export const MY_TURN_GROUPS = ['permission', 'ask', 'blocked'] as const;
export type MyTurnKind = (typeof MY_TURN_GROUPS)[number];

export const itemKey = (item: InboxTodayOpenItem): string => `${item.kind}:${item.permissionRequestId ?? item.messageId ?? item.threadRootId}`;

export type MyTurnDay = 'today' | 'yesterday' | 'earlier';
/** 로컬 달력 하루로 나눈다. 서버의 `ageDays` 는 UTC 날짜 차라 아침에는 하루 어긋난다. */
export function groupByDay<T extends { createdAt: string }>(items: readonly T[], now = new Date()): { day: MyTurnDay; items: T[] }[] {
  const today = localDayKey(now.toISOString());
  const yesterday = localDayKey(new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1).toISOString());
  const dayOf = (iso: string): MyTurnDay => {
    const key = localDayKey(iso);
    return key === yesterday ? 'yesterday' : key >= today ? 'today' : 'earlier';
  };
  return (['today', 'yesterday', 'earlier'] as const)
    .map((day) => ({ day, items: items.filter((i) => dayOf(i.createdAt) === day) }))
    .filter((g) => g.items.length > 0);
}

/**
 * 화면에 설 줄. **얼린 동안**(카드를 펼쳤거나 보내기를 기다리는 동안)은 줄을 더하지도 빼지도 않는다 — 줄이 밀리면 다른
 * 카드를 허락하게 된다. 풀리면 서버 목록에, 방금 답해 목록에서 빠진 줄(`keep`)만 제자리에 남긴다.
 */
export function shownItems(
  prev: readonly InboxTodayOpenItem[], live: readonly InboxTodayOpenItem[], frozen: boolean, keep: (key: string) => boolean,
): { items: InboxTodayOpenItem[]; waiting: number; gone: ReadonlySet<string> } {
  const byKey = new Map(live.map((i) => [itemKey(i), i]));
  if (frozen) {
    const shown = new Set(prev.map(itemKey));
    return {
      items: prev.map((i) => byKey.get(itemKey(i)) ?? i),
      waiting: live.filter((i) => !shown.has(itemKey(i))).length,
      gone: new Set([...shown].filter((k) => !byKey.has(k))),
    };
  }
  const kept = prev.filter((i) => !byKey.has(itemKey(i)) && keep(itemKey(i)));
  const items = kept.length ? [...live, ...kept].sort((a, b) => Date.parse(b.createdAt) - Date.parse(a.createdAt)) : [...live];
  return { items, waiting: 0, gone: new Set() };
}

/**
 * 목록에서 바로 누를 수 있는 질문인가. **선택지 1~3개이고 낡았다는 표지가 없는 질문만**이다.
 * - 넷 이상은 줄 폭에서 버튼이 접혀 엉뚱한 것을 누르기 쉽다 → 스레드 카드에서 고른다.
 * - `staleHint` 가 있으면(스레드가 끝났거나 더 새 카드가 있음) 이미 의미를 잃었을 수 있다 →
 *   맥락을 보고 고르게 스레드로 보낸다.
 * - 허락은 `permitOf`, 막힘은 `callState` 가 정한다.
 */
export function canAnswerInline(item: InboxTodayOpenItem): boolean {
  return item.kind === 'ask'
    && !!item.messageId
    && item.staleHint === null
    && !!item.options
    && item.options.length >= 1
    && item.options.length <= 3;
}

export interface Permit { optionId: 'approve_turn' | 'approve_once'; merge: boolean }
/**
 * 목록에서 허락할 수 있는 카드인가 — **한 번짜리 좁은 허락만**(이번 실행·명령 한 번·PR 한 번). 아는 꼴만 통과시키고 나머지는
 * 모두 스레드로 보낸다: 붙은 파일이 있으면 내용을 봐야 하고, 비밀·API·7일·CI 무시·낡은 카드는 볼 것이 더 있다.
 */
export function permitOf(item: InboxTodayOpenItem): Permit | null {
  const pr = item.permissionRequest;
  if (item.kind !== 'permission' || item.staleHint || !item.messageId || !pr || !hasLine(pr)) return null;
  if (pr.status !== undefined && pr.status !== 'pending') return null;
  if (pr.files !== undefined && !(Array.isArray(pr.files) && pr.files.length === 0)) return null;
  const offers = (id: string) => !!item.permissionOptions?.some((o) => o.id === id);
  if (pr.kind === 'tool') return offers('approve_turn') ? { optionId: 'approve_turn', merge: false } : null;
  if (pr.kind === 'command') return offers('approve_once') ? { optionId: 'approve_once', merge: false } : null;
  if (pr.kind === 'merge') {
    const once = readPermissionOnce({ permissionRequest: pr });
    return once && once.status === 'pending' && once.reason !== 'ci_not_green' ? { optionId: 'approve_once', merge: true } : null;
  }
  return null;
}
/** 허락을 보내기 직전에 가장 최근 목록으로 다시 본다 — 기다리는 사이 카드가 낡거나 끝났을 수 있다. */
export function recheckPermit(communityId: string, key: string, was: Permit): 'ok' | 'stale' | 'ended' {
  const open = openOf(polls.get(communityId)?.snapshot ?? { kind: 'checking' });
  if (!open) return 'stale';
  const item = open.items.find((i) => itemKey(i) === key);
  // 목록이 잘렸으면 끝난 것이 아니라 뒤로 밀렸을 수 있다.
  if (!item) return open.truncated ? 'stale' : 'ended';
  const now = permitOf(item);
  return now?.optionId === was.optionId && now.merge === was.merge ? 'ok' : 'stale';
}
function hasLine(pr: Record<string, unknown>): boolean {
  const line = pr.line as { cap?: unknown; scope?: unknown } | undefined;
  return typeof line?.cap === 'string' && typeof line.scope === 'string';
}
/** 펼쳐 볼 수 있나 — 옛 서버는 카드 값을 싣지 않는다. 그때는 스레드로만 간다. */
export const canExpand = (item: InboxTodayOpenItem): boolean =>
  item.kind === 'permission' && !item.staleHint && !!item.messageId && !!item.permissionRequest;

/** 사람이 터미널이나 설정에서 먼저 할 일이 있는 실패 — 다시 불러도 같은 자리에서 선다. */
const NEEDS_THREAD = new Set(['account_gate', 'folder_trust', 'slow_start', 'thread_model_rejected']);
/** 막힌 줄에서 다시 부를 수 있나. `unknown` 은 옛 서버(값이 없다)이거나 적히지 않은 것이라 까닭을 말하지 않는다. */
export function callState(item: InboxTodayOpenItem): 'can' | 'thread' | 'useless' | 'not_allowed' | 'no_agent' | 'unknown' {
  // 막힌 스레드 줄은 머리 글을 가리킨다 — 쓴 이는 에이전트가 아니라 그 글을 쓴 사람이다.
  if (!item.failure) return item.messageId === item.threadRootId ? 'no_agent' : 'unknown';
  if (item.failure.code && NEEDS_THREAD.has(item.failure.code)) return 'thread';
  if (item.failure.retryable === false) return 'useless';
  if (item.canInvoke === false) return 'not_allowed';
  return item.failure.retryable && item.canInvoke && item.authorId ? 'can' : 'unknown';
}

/** 본 카드를 모아 한 번에 보낸다. 카드마다 한 번뿐이고 실패해도 다시 보내지 않는다 — 「새로 옴」 표지일 뿐이다. */
const SEEN_BATCH_MS = 1_500;
const seen = new Map<string, { sent: Set<string>; queue: Set<string>; off: boolean; timer: ReturnType<typeof setTimeout> | null }>();
export function markSeen(communityId: string, messageId: string): void {
  const s = seen.get(communityId) ?? { sent: new Set<string>(), queue: new Set<string>(), off: false, timer: null };
  seen.set(communityId, s);
  if (s.off || s.sent.has(messageId)) return;
  s.sent.add(messageId);
  s.queue.add(messageId);
  s.timer ??= setTimeout(() => {
    const cards = [...s.queue].slice(0, 200);
    s.queue.clear();
    s.timer = null;
    void (async () => getCommunityController(communityId).api.inboxTodaySeen(cards))().catch((err: unknown) => {
      const status = (err as { status?: unknown } | null)?.status;
      // 카드별 「봤음」을 모르는 옛 서버(400·404)에는 다시 보내지 않는다.
      if (status === 400 || status === 404) s.off = true;
    });
  }, SEEN_BATCH_MS);
}
