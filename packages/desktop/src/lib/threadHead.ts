import type { ElsewhereState } from './elsewhereWork';
import type { ThreadProgress } from './threadProgress';
import type { ThreadState } from './threadState';
import type { DrawerItem } from './threadWork';
import type { ChipState } from '../components/ui/StateChip';

/** 머리의 상태 칩 하나. 여러 일이 함께 있으면 사람이 먼저 할 것이 이긴다: 내 차례 → 막힘 → 일하는 중 → 기다림. */
export function headChip(input: {
  /** 에이전트가 낀 스레드의 칸별 수. 끊겼거나 사람끼리의 스레드면 `null` — 그때는 받아 둔 글의 판정(`state`)을 쓴다. */
  progress: ThreadProgress | null;
  state: ThreadState | null;
  /** 받아 둔 글만으로 「끝남」·「멈춤」이라 말할 수 없는 때(끊김·답글을 못 받음). */
  unsure: boolean;
  /** 답글을 하나도 못 받았다 — 셀 재료가 없다. */
  unfetched: boolean;
  /** `progress.blocked` 가운데 계획의 막힌 단계 수. 도는 일이 있으면 이것만으로는 「막힘」이라 하지 않는다. */
  planBlocked: number;
  /** 답글이 하나도 없다 — 시작도 안 한 일을 「끝남」이라 하지 않는다. */
  noReplies: boolean;
  /** 이 스레드에서 시작해 다른 스레드에 남은 일. 막힌 것은 여기서 도는 일보다 먼저, 나머지는 여기에 할 말이 없을 때만 말한다 — 맡긴 일이 도는데 「끝남」이라 하지 않는다. */
  elsewhere?: ElsewhereState | null;
}): ChipState | null {
  const { progress: p, state, unsure, unfetched, planBlocked, noReplies, elsewhere } = input;
  const done = noReplies ? null : p?.stopped ? 'stopped' : 'done';
  if (unfetched) return 'unknown';
  if (p) {
    if (p.myTurn > 0) return 'my-turn';
    // 실패 글로 막힌 것은 도는 일보다 먼저다. 계획 단계만 막혔으면 도는 일이 먼저고, 막힘은 「확인할 것」 줄이 말한다.
    if (p.blocked > planBlocked || elsewhere === 'stuck') return 'stuck';
    if (p.running !== null && p.running > 0) return 'working';
    if (p.blocked > 0) return 'stuck';
    if (p.running === null) return 'unknown';
    if (elsewhere === 'working') return 'working';
    if (p.waiting > 0) return 'waiting';
    if (p.waitingUnknown) return 'unknown';
    return elsewhere ?? done;
  }
  if (state === null) return null;
  // 끊긴 동안에도 조금 전에 읽은 다른 스레드의 일은 말한다 — 머리 글의 칩과 같은 말이다.
  if ((state === 'done' || state === 'stopped') && unsure) return elsewhere ?? 'unknown';
  if (state === 'done') return done;
  return state === 'running' ? 'working' : state;
}

/** 기다리는 상대가 **한 사람**이면 그 계정. 둘 이상이거나 누군지 모르면 `null` — 한 이름만 적으면 나머지를 숨긴다. */
export function awaitedAccount(items: readonly DrawerItem[]): string | null {
  const waiting = items.filter((i) => i.group === 'waiting');
  const ids = new Set(waiting.map((i) => (i.detail.kind === 'ask' ? i.detail.awaitingId : null)));
  return ids.size === 1 ? [...ids][0]! : null;
}

export interface HeadExceptions {
  /** 내 답을 기다리는 카드(허락 요청은 뺀다). */
  asks: number;
  /** 내 허락을 기다리는 카드. */
  permissions: number;
  blocked: number;
  /** 막힌 것이 모두 계획 단계라 갈 글이 없다 — 「막힘 N」이 계획을 연다. */
  blockedInPlan: boolean;
  /** 도는 일이나 예약을 못 읽었다 — 0 으로 말하지 않는다. */
  unknown: boolean;
  /** 「첫 번째로 가기」가 갈 글. 갈 곳을 모르면 `null`. */
  firstMessageId: string | null;
}

export function headExceptions(progress: ThreadProgress, items: readonly DrawerItem[], isPermission: (messageId: string) => boolean): HeadExceptions {
  const mine = items.filter((i) => i.group === 'myTurn');
  const permissions = mine.filter((i) => i.messageId != null && isPermission(i.messageId)).length;
  const blocked = items.filter((i) => i.group === 'blocked');
  const first = [...mine, ...blocked].find((i) => i.messageId != null);
  return {
    asks: Math.max(0, progress.myTurn - permissions),
    permissions,
    blocked: progress.blocked,
    blockedInPlan: progress.blocked > 0 && blocked.length > 0 && blocked.every((i) => i.detail.kind === 'planBlocked'),
    unknown: progress.running === null || progress.waitingUnknown,
    firstMessageId: first?.messageId ?? null,
  };
}
