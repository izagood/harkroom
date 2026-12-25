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

/** 쉬는 에이전트는 고칠 것이 있어도 「쉬는 중」에 둔다 — 지금 막힌 일이 없다. */
export function bucketOf(s: AgentStateView): AgentBucket {
  if (s.state === 'resting') return 'resting';
  if (s.attention.length > 0 || s.state === 'offline') return 'fix';
  if (s.state === 'working' || s.state === 'stopping' || s.state === 'restarting') return 'working';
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

/** 사용 중지가 하던 일을 기다리지 않고 멈추기 시작한 서버 릴리스(#3274). */
export const DISABLE_STOPS_SINCE = '0.5.600';

/** 이보다 낮거나 판을 모르는 서버에서는 사용 중지해도 하던 일이 이어질 수 있다 — 「멈춘다」고 말하지 않는다. */
export function disableStopsWork(version: string | null | undefined): boolean {
  return !!version && (compareRelease(version, DISABLE_STOPS_SINCE) ?? -1) >= 0;
}

/** 시작한 지 몇 분째인가. 시계가 어긋나도 0 아래로 가지 않는다. */
export function minutesSince(iso: string | null, now: number): number | null {
  if (!iso) return null;
  const at = Date.parse(iso);
  return Number.isNaN(at) ? null : Math.max(0, Math.floor((now - at) / 60_000));
}
