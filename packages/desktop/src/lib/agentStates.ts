/**
 * 에이전트 설정 화면의 상태 값 — 서버의 `GET /accounts/agent-states` 와 `…/agents/:id/activity`.
 *
 * 이 길이 없는 옛 서버(404)에서는 다시 묻지 않고, 화면은 이미 있던 값(생존 신호·쉬기 요청 시각)으로 같은 상태 글을 만든다
 * ({@link fallbackState}). 그때 확정할 수 없는 것은 아는 척하지 않는다.
 */
import { compareRelease, type AgentView } from '@harkroom/shared';

export type AgentState =
  | 'working' | 'ready' | 'stopping' | 'stop_pending' | 'restarting' | 'resting' | 'offline' | 'unknown';

export interface AgentFix { code: string; count?: number; detail?: string | null }

export interface AgentStateView {
  agentId: string;
  state: AgentState;
  reason: string | null;
  since: string | null;
  liveTurns: number;
  attention: AgentFix[];
}

export interface AgentThreadRef {
  channelId: string;
  channelName: string | null;
  channelKind: string;
  /** 채널 최상위에서 시작한 일이면 비어 있다. */
  rootId: string | null;
  title: string | null;
  excerpt: string | null;
}

export interface AgentActivityView extends AgentStateView {
  /** `thread` 가 null 이면 보는 사람이 읽을 수 없는 곳의 일이다. */
  working: { startedAt: string | null; thread: AgentThreadRef | null }[];
  recentThreads: { lastAt: string; thread: AgentThreadRef }[];
  connectionsChecked: boolean;
}

/** 목록의 네 묶음. 순서가 화면의 순서다. */
export const AGENT_BUCKETS = ['fix', 'working', 'ready', 'resting'] as const;
export type AgentBucket = (typeof AGENT_BUCKETS)[number];

/** 새 일을 시작하지 못하게 막는 것. 나머지(옛 토큰·옛 버전)는 손볼 것이지만 일은 한다. */
const BLOCKING = new Set(['no_device', 'device_offline', 'refused', 'no_connection']);
export const isBlocking = (f: AgentFix): boolean => BLOCKING.has(f.code);

/** 막는 것을 앞으로 옮긴 고칠 것. 화면이 나중에 더한 값은 서버의 순서를 따르지 않는다. */
export function orderedFixes(s: AgentStateView): AgentFix[] {
  return [...s.attention.filter(isBlocking), ...s.attention.filter((f) => !isBlocking(f))];
}

/** 불러도 새 일을 시작하지 못하는가. 화면은 이때 `✗`, 손볼 것만 있으면 `!` 를 쓴다. */
export function isBlocked(s: AgentStateView): boolean {
  return s.state !== 'resting' && (s.state === 'offline' || s.attention.some(isBlocking));
}

/**
 * 쉬는 에이전트는 고칠 것이 있어도 「쉬는 중」에 둔다 — 지금 막힌 일이 없다.
 * 일하는 에이전트는 손볼 것만 있으면 「일하는 중」에 둔다 — 새 일이 막혔을 때만 「고칠 것」이 먼저다.
 */
export function bucketOf(s: AgentStateView): AgentBucket {
  if (s.state === 'resting') return 'resting';
  if (isBlocked(s)) return 'fix';
  if (s.state === 'working' || s.state === 'stopping' || s.state === 'restarting') return 'working';
  if (s.attention.length > 0) return 'fix';
  return 'ready';
}

/** 옛 서버에서 쓰는 상태. `online` 이 null 이면 이 앱이 서버와 끊겨 생존을 모른다. */
export function fallbackState(
  agent: Pick<AgentView, 'id' | 'disabled' | 'stopRequestedAt' | 'stopAckedAt'>,
  online: boolean | null,
): AgentStateView {
  const view = (state: AgentState, reason: string | null = null, since: string | null = null): AgentStateView => ({
    agentId: agent.id, state, reason, since, liveTurns: 0, attention: [],
  });
  if (agent.disabled && !agent.stopRequestedAt) return view('resting', 'disabled');
  if (agent.stopRequestedAt) {
    if (!agent.stopAckedAt) return view('stop_pending', null, agent.stopRequestedAt);
    if (online === null) return view('unknown', 'disconnected', agent.stopRequestedAt);
    return view(online ? 'stopping' : 'resting', null, agent.stopRequestedAt);
  }
  if (online === null) return view('unknown', 'disconnected');
  return online ? view('ready') : view('offline', 'device_offline');
}

/**
 * 서버의 답이 없을 때 보일 상태. null 이면 아직 묻는 중이라 말할 것이 없다.
 *
 * 접속만으로는 「부를 수 있음」을, 사용 중지만으로는 「쉬는 중」을 확정하지 못한다(도는 일이 남았을 수 있다). 전에 본 상태가
 * 있으면 그것을 두고, 없으면 묻는 동안은 비우고 못 읽었으면 「확인 안 됨」이다. 상태를 읽는 길이 없는 옛 서버만 짐작한다.
 */
export function assumedState(
  agent: Parameters<typeof fallbackState>[0],
  online: boolean | null,
  { last, asking, routeMissing }: { last: AgentStateView | undefined; asking: boolean; routeMissing: boolean },
): AgentStateView | null {
  const guess = fallbackState(agent, online);
  if (routeMissing) return guess;
  const unsure = guess.state === 'ready' || (guess.state === 'resting' && guess.reason === 'disabled');
  if (online === null) return unsure ? { ...guess, state: 'unknown', reason: 'disconnected' } : guess;
  // 그 사이 다시 일하게 했으면 전에 본 「쉬는 중」은, 멈추게 했거나 접속이 끊겼으면 전에 본 「부를 수 있음」은 틀린 말이다.
  const held = agent.disabled || agent.stopRequestedAt !== null;
  const stale = (last?.state === 'resting' && !held) || (last?.state === 'ready' && (held || online === false));
  if (last && !stale) return last;
  if (!unsure) return guess;
  return asking ? null : { ...guess, state: 'unknown', reason: null };
}

/** 사용 중지가 하던 일을 기다리지 않고 멈추기 시작한 서버 릴리스(#3274). */
export const DISABLE_STOPS_SINCE = '0.5.600';

/** 이보다 낮거나 판을 모르는 서버에서는 사용 중지해도 하던 일이 이어질 수 있다 — 「멈춘다」고 말하지 않는다. */
export function disableStopsWork(version: string | null | undefined): boolean {
  return !!version && (compareRelease(version, DISABLE_STOPS_SINCE) ?? -1) >= 0;
}

/**
 * 쉬게 한 뒤 사용 중지하면 서버는 쉬게 하기의 까닭으로 답한다. 사용 중지가 일을 멈추는 서버에서는 마치기를
 * 기다리지 않으므로, 멈추는 중이면 사용 중지로 읽는다.
 */
export function withDisabled(s: AgentStateView, disabled: boolean, disableStops: boolean): AgentStateView {
  return disabled && disableStops && s.state === 'stopping' && s.reason !== 'disabled' ? { ...s, reason: 'disabled' } : s;
}

/**
 * 마지막 활동 시각. 목록의 `lastTurnAt` 은 화면을 열 때 한 번 읽은 값이라, 되풀이해 읽는 「최근 일한 스레드」가
 * 더 늦으면 그것을 쓴다 — 한 화면의 두 곳이 다른 시각을 말하지 않게.
 */
export function lastActivityAt(lastTurnAt: string | null, activity: Pick<AgentActivityView, 'recentThreads'> | null): string | null {
  const recent = activity?.recentThreads[0]?.lastAt ?? null;
  if (recent === null || Number.isNaN(Date.parse(recent))) return lastTurnAt;
  return lastTurnAt !== null && Date.parse(lastTurnAt) >= Date.parse(recent) ? lastTurnAt : recent;
}

/** 시작한 지 몇 분째인가. 시계가 어긋나도 0 아래로 가지 않는다. */
export function minutesSince(iso: string | null, now: number): number | null {
  if (!iso) return null;
  const at = Date.parse(iso);
  return Number.isNaN(at) ? null : Math.max(0, Math.floor((now - at) / 60_000));
}
