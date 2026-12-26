/**
 * 「내가 시킨 일」 — 남의 에이전트에게 내가 시켜 이 스레드에서 도는 턴(작성창 위 줄의 재료).
 *
 * 누가 시켰는지와 지금 멈출 수 있는지는 **서버가 준 칸**(`requested`·`canStop`)으로만 안다 — 화면이 짐작하지 않는다.
 * 칸을 모르는 옛 서버면 줄이 없다. 소유자·관리자의 줄에는 서버가 이 칸을 싣지 않는다(그들의 멈추기는 턴 목록에 있다).
 */
import type { AgentActivityView } from '@harkroom/shared';

export interface RequestedTurn {
  agentId: string;
  /** 가장 먼저 시작한 턴의 시작 시각. */
  startedAt: string;
  /** 멈출 수 있는 세션들. 비어 있으면 지금은 따로 멈출 수 없다. */
  sessionIds: string[];
  /** 이 줄이 가리키는 턴들의 시작 시각 — 멈춘 뒤 목록에서 사라졌는지 이것으로 본다(세션 id 는 늘 실리지 않는다). */
  marks: string[];
}

/** 에이전트마다 한 줄. 순서는 시작한 차례. */
export function requestedTurns(rows: AgentActivityView[], rootId: string): RequestedTurn[] {
  const by = new Map<string, RequestedTurn>();
  const mine = rows
    .filter((r) => r.threadRootId === rootId && r.requested === true && !r.owned)
    .sort((a, b) => a.startedAt.localeCompare(b.startedAt));
  for (const r of mine) {
    const line = by.get(r.agentAccountId)
      ?? { agentId: r.agentAccountId, startedAt: r.startedAt, sessionIds: [], marks: [] };
    line.marks.push(r.startedAt);
    if (r.canStop && r.sessionId) line.sessionIds.push(r.sessionId);
    by.set(r.agentAccountId, line);
  }
  return [...by.values()];
}

/** 멈추라고 한 턴이 아직 도는가 — 표지(`requested`)가 빠진 줄도 센다. 임대가 먼저 끝나면 표지가 먼저 사라진다. */
export function stillRunning(rows: AgentActivityView[], rootId: string, turn: Pick<RequestedTurn, 'agentId' | 'marks'>): boolean {
  return rows.some((r) => r.threadRootId === rootId && r.agentAccountId === turn.agentId && turn.marks.includes(r.startedAt));
}

export type StopFailure = 'offline' | 'outdated' | 'denied' | 'unsent';
export type StopPhase = 'stopping' | 'late' | 'stopped' | 'ended' | StopFailure;

function failureOf(err: unknown): StopFailure | 'ended' {
  const e = (typeof err === 'object' && err !== null ? err : {}) as { status?: unknown; code?: unknown };
  if (e.status === 404) return 'ended';
  if (e.status === 403) return 'denied';
  if (e.status === 409 && e.code === 'no_runner') return 'offline';
  if (e.status === 409 && e.code === 'runner_outdated') return 'outdated';
  return 'unsent';
}

/** 세션마다의 답을 줄 하나의 상태로. 실패가 하나라도 있으면 실패를 말하고, 전부 이미 끝났을 때만 「이미 끝났다」다. */
export function stopOutcome(results: PromiseSettledResult<unknown>[]): StopPhase {
  const bad = results.flatMap((r) => (r.status === 'rejected' ? [failureOf(r.reason)] : []));
  const failed = bad.find((b) => b !== 'ended');
  if (failed) return failed;
  return bad.length === results.length ? 'ended' : 'stopping';
}
