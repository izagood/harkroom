/**
 * "지금 도는 턴"을 서버에 물어 오는 자리(Agents 관제 1단계).
 *
 * ## 왜 새 데이터가 아니라 새 화면인가
 *
 * 서버는 이미 이 사실을 쥐고 있다 — 멘션 턴은 시작할 때 릴레이 세션을 열고
 * (`agent/src/mentionTurn.ts`), `GET /agent-sessions` 가 그 목록을 권한대로 돌려준다
 * (admin 은 전체, 그 외는 자기가 소유한 에이전트만). 그런데 그것을 부르는 곳이 지금까지
 * **터미널 패널 하나뿐**이었고(창 열 때 1회), 그래서 사람은 한 스레드에서 에이전트가
 * 몇 개나 돌고 있는지 알 방법이 없었다. 빠진 것은 데이터가 아니라 묻는 화면이다.
 *
 * ## 폴링인 이유 — 그리고 이것이 임시라는 사실
 *
 * 세션이 열리고 닫히는 사실은 서버가 릴레이에서 **이미 알고 있지만**, 그것을 데스크탑으로
 * 밀어 주는 이벤트가 아직 없다. 그 이벤트를 내는 것이 이 개편의 다음 단계이고, 여기서는
 * 그 전에 사람이 볼 수 있게 하는 것이 목적이라 주기적으로 묻는다. 주기를 짧게 잡지 않는
 * 이유: 이 요청은 러너 수와 무관한 고정 비용이지만, 사람이 이 칸을 보고 있지 않을 때는
 * 그 비용조차 낼 이유가 없다 — 그래서 `enabled` 가 거짓이면 **한 번도 묻지 않는다.**
 *
 * ## 모르는 것을 0 으로 말하지 않는다
 *
 * 이 훅의 상태가 셋인 이유가 그것이다. `known` 은 물어서 받은 답이고, `unknown` 은
 * **물었지만 답을 못 받은** 상태다 — 그 둘을 같은 모양으로 그리면 "도는 턴 0개"가
 * 화면에 서고, 사람은 폭주가 멈춘 줄 안다. `checking` 은 첫 답이 오기 전이다.
 *
 * 답을 받았어도 그 목록은 **러너가 릴레이로 알려 준 것**까지다: 릴레이가 끊긴 러너의 턴은
 * 목록에 없다. 화면은 그 범위를 한 줄로 적어야 한다(`AgentTurns` 의 주석 참고) —
 * 서버가 러너별 릴레이 연결 여부를 내주면 그때 "끊겼다"를 단언할 수 있고, 그것은 이
 * 단계의 범위가 아니다.
 */
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { ApiError, type ApiClient } from './api';
import type { AgentActivityView, AgentSessionView, AgentWakeView, MessageRow } from '@harkroom/shared';
import { getController } from '../state/controller';
import { getCommunityController, useActiveStore, useCommunityRegistry } from '../state/communities';
import { lineWithHandles } from './mention';
import { errorTextNow } from './errorText';
import { ruleTitleFromText } from './threadTitle';
import { onSessionEnd, sessionNumber } from './sessionEnd';

export type AgentTurnsSnapshot =
  /** 첫 답이 아직 안 왔다. 빈 목록과 **다르다.** */
  | { kind: 'checking' }
  | { kind: 'known'; turns: AgentSessionView[] }
  /** 물었지만 답을 못 받았다. `reason` 은 서버·전송이 쓴 문구를 그대로 옮긴다. */
  | { kind: 'unknown'; reason: string };

/** 물어보는 주기. 턴은 26초짜리도 흔해서 이보다 길면 목록이 계속 헛것을 보인다. */
export const AGENT_TURNS_POLL_MS = 5_000;
/** 메뉴의 수를 맞추는 느린 확인. 평소에는 신호(`thread.turns.changed`)가 먼저 알린다. */
export const WORKING_AGENTS_POLL_MS = 30_000;
/** 줄지어 오는 신호를 한 번의 읽기로 묶는 창. */
export const VISIBLE_TURNS_SIGNAL_MS = 1_000;

/**
 * 구독자들이 **한 폴러를 나눠 쓴다.** 이 훅을 부르는 곳이 둘이 된 순간(패널의 요약과
 * 본문 관제탑) 각자 5초 타이머를 갖는 구조는 같은 요청을 두 번 내고, 두 화면이 서로 다른
 * 순간의 목록을 보인다 — 한 화면에서 `2개`, 옆에서 `3개` 가 서면 사람은 어느 쪽을 믿을지
 * 고르게 된다. 폴러를 모듈에 두면 두 자리가 **같은 답**을 그린다.
 *
 * 마지막 구독자가 떠날 때 답을 **버린다**(`checking` 으로 되돌린다). 남겨 두면 칸을 다시
 * 열었을 때 몇 분 전 숫자가 먼저 서고, 그 숫자는 "지금 도는 턴"이라는 이 칸의 물음에
 * 거짓으로 답한다 — 이 파일이 `0` 과 `모름`을 가르는 이유와 같은 규율이다.
 */
const listeners = new Set<(snapshot: AgentTurnsSnapshot) => void>();
let shared: AgentTurnsSnapshot = { kind: 'checking' };
let timer: ReturnType<typeof setInterval> | null = null;

async function askOnce(): Promise<void> {
  try {
    // 컨트롤러에서 그때그때 꺼낸다 — 훅 바깥에 잡아 두면 로그아웃·커뮤니티 전환으로
    // 클라이언트가 갈릴 때 옛 토큰으로 계속 묻는다.
    shared = { kind: 'known', turns: await getController().api.agentSessions() };
  } catch (err) {
    // **여기서 사유를 지어내지 않는다.** 화면이 원인을 만들면 사람은 러너 로그를 볼
    // 이유를 잃는다(`RunnerStatus` 가 종료 코드를 그대로 보이는 것과 같은 규칙).
    shared = { kind: 'unknown', reason: errorTextNow(err) };
  }
  for (const listener of listeners) listener(shared);
}

export function useAgentTurns(enabled: boolean): AgentTurnsSnapshot {
  const [snapshot, setSnapshot] = useState<AgentTurnsSnapshot>(shared);
  useEffect(() => {
    if (!enabled) return;
    listeners.add(setSnapshot);
    setSnapshot(shared);
    if (!timer) {
      void askOnce();
      timer = setInterval(() => { void askOnce(); }, AGENT_TURNS_POLL_MS);
    }
    return () => {
      listeners.delete(setSnapshot);
      if (listeners.size || !timer) return;
      clearInterval(timer);
      timer = null;
      shared = { kind: 'checking' };
    };
  }, [enabled]);
  return enabled ? snapshot : { kind: 'checking' };
}

/**
 * **아직 오지 않은 깨움**(Agents 관제 4단계 — 대기). 위 폴러의 쌍둥이다.
 *
 * 왜 세션 목록과 **한 요청으로 묶지 않는가**: 두 사실의 신뢰도가 다르다. 세션은 러너
 * 메모리에서 오므로 릴레이가 끊기면 알 수 없지만, 깨움은 테이블에서 와 **언제나 알 수
 * 있다.** 한 스냅샷으로 묶으면 한쪽이 실패한 순간 다른 쪽까지 `unknown` 이 되어, 정작
 * 사람이 그때 알고 싶은 것("도는 턴은 모르지만 기다리는 것은 둘 있다")을 잃는다.
 *
 * 제네릭으로 합치지 않은 이유는 스냅샷이 **자기 짐의 이름을 갖기** 때문이다(`turns`·
 * `wakes`). 공통 `value` 로 바꾸면 부르는 곳마다 그 이름이 사라져, 25줄을 아끼고 화면
 * 코드 전부를 읽기 어렵게 만든다.
 */
export type AgentWakesSnapshot =
  | { kind: 'checking' }
  | { kind: 'known'; wakes: AgentWakeView[] }
  | { kind: 'unknown'; reason: string };

/** 볼 수 있는 채널에서 지금 하는 일 — 남의 에이전트 것도 온다(`?scope=visible`). */
export type VisibleTurnsSnapshot =
  | { kind: 'checking' }
  | { kind: 'known'; turns: AgentActivityView[] }
  | { kind: 'unknown'; reason: string };

type Unknown = { kind: 'checking' } | { kind: 'unknown'; reason: string };

/**
 * 폴러는 **커뮤니티마다 하나**다. 모듈에 스냅숏 하나만 두면 커뮤니티를 바꾼 직후 앞 커뮤니티에서 받은
 * 목록이 새 커뮤니티의 화면에 그대로 선다 — 받은 답은 물은 커뮤니티의 것으로만 쓴다.
 */
function communityPoller<Known>(ask: (api: ApiClient) => Promise<Known>) {
  type Snapshot = Known | Unknown;
  interface Poll {
    snapshot: Snapshot;
    /** 화면 → 그 화면이 바라는 주기. 폴러는 그중 가장 짧은 주기로 돈다. */
    listeners: Map<(snapshot: Snapshot) => void, number>;
    timer: ReturnType<typeof setInterval> | null;
    period: number;
    /** 신호를 묶는 중이면 그 타이머. */
    pending: ReturnType<typeof setTimeout> | null;
    /** 물은 차례. 늦게 온 앞 답이 새 답을 덮지 않게 한다. */
    asked: number;
    answered: number;
  }
  const polls = new Map<string, Poll>();

  /** 듣는 화면이 바뀔 때마다 주기를 다시 고른다. */
  const pace = (key: string, poll: Poll): void => {
    const period = Math.min(...poll.listeners.values());
    if (period === poll.period) return;
    if (poll.timer) clearInterval(poll.timer);
    poll.period = period;
    poll.timer = setInterval(() => { void askNow(key); }, period);
  };

  const askNow = async (communityId: string): Promise<void> => {
    const poll = polls.get(communityId);
    if (!poll) return;
    const turn = ++poll.asked;
    let next: Snapshot;
    try {
      // 컨트롤러는 물을 때마다 그 커뮤니티의 것을 꺼낸다 — 잡아 두면 로그아웃 뒤 옛 토큰으로 계속 묻는다.
      next = await ask(getCommunityController(communityId).api);
    } catch (err) {
      next = { kind: 'unknown', reason: errorTextNow(err) };
    }
    // 묻는 사이 보는 화면이 다 사라졌으면(폴러가 걷혔으면) 늦게 온 답은 버린다.
    if (polls.get(communityId) !== poll || turn < poll.answered) return;
    poll.answered = turn;
    poll.snapshot = next;
    for (const listener of poll.listeners.keys()) listener(next);
  };

  /** 바뀌었다는 신호. 줄지어 오는 신호는 한 번의 읽기로 묶는다. 보는 화면이 없으면 묻지 않는다. */
  const signal = (key: string): void => {
    const poll = polls.get(key);
    if (!poll || poll.pending !== null) return;
    poll.pending = setTimeout(() => { poll.pending = null; void askNow(key); }, VISIBLE_TURNS_SIGNAL_MS);
  };

  const usePoll = (enabled: boolean, key: string, period = AGENT_TURNS_POLL_MS): Snapshot => {
    // 어느 커뮤니티의 답인지 함께 둔다 — 바꾼 직후 한 번 그리는 동안에도 앞 커뮤니티의 답을 쓰지 않는다.
    const [held, setHeld] = useState<{ key: string; snapshot: Snapshot }>({ key, snapshot: { kind: 'checking' } });
    useEffect(() => {
      const show = (next: Snapshot) => setHeld({ key, snapshot: next });
      show(polls.get(key)?.snapshot ?? { kind: 'checking' });
      if (!enabled) return;
      let poll = polls.get(key);
      if (!poll) {
        poll = {
          snapshot: { kind: 'checking' },
          listeners: new Map(),
          timer: null,
          period: 0,
          pending: null,
          asked: 0,
          answered: 0,
        };
        polls.set(key, poll);
        void askNow(key);
      }
      const mine = poll;
      mine.listeners.set(show, period);
      pace(key, mine);
      return () => {
        mine.listeners.delete(show);
        if (mine.listeners.size) { pace(key, mine); return; }
        if (mine.timer) clearInterval(mine.timer);
        if (mine.pending !== null) clearTimeout(mine.pending);
        if (polls.get(key) === mine) polls.delete(key);
      };
    }, [enabled, key, period]);
    return enabled && held.key === key ? held.snapshot : { kind: 'checking' };
  };
  return { askNow, signal, usePoll };
}

const wakePoller = communityPoller(async (api) => ({ kind: 'known' as const, wakes: await api.agentWakes() }));
const visiblePoller = communityPoller(async (api) => {
  const turns: unknown = await api.visibleTurns();
  // 왼쪽 메뉴가 늘 이 답을 센다 — 목록이 아닌 답이 앱 전체를 깨지 않게 「모름」으로 돌린다.
  if (!Array.isArray(turns)) throw new Error('agent-sessions: not a list');
  return { kind: 'known' as const, turns: turns as AgentActivityView[] };
});

/** `communityId` 를 안 주면 지금 보고 있는 커뮤니티다. 스레드 창처럼 자기 커뮤니티가 정해진 화면은 그 id 를 준다. */
export function useAgentWakes(enabled: boolean, communityId?: string | null): AgentWakesSnapshot {
  const activeId = useCommunityRegistry((s) => s.activeId);
  return wakePoller.usePoll(enabled, communityId ?? activeId);
}

/** 「에이전트」 화면이 쓰는 목록. `retry` 는 다음 차례를 기다리지 않고 지금 다시 묻는다. */
export function useVisibleTurns(): { snapshot: VisibleTurnsSnapshot; retry: () => Promise<void> } {
  const activeId = useCommunityRegistry((s) => s.activeId);
  const snapshot = visiblePoller.usePoll(true, activeId);
  const retry = useCallback(() => visiblePoller.askNow(activeId), [activeId]);
  return { snapshot, retry };
}

/** 컨트롤러가 `thread.turns.changed` 를 받았을 때 부른다. 신호를 받은 커뮤니티의 목록만 다시 읽는다. */
export function notifyVisibleTurnsChanged(controller: object): void {
  const entry = useCommunityRegistry.getState().entries.find((e) => e.controller === controller);
  if (entry) visiblePoller.signal(entry.id);
}

/** 일하는 에이전트 하나와 그가 돌리는 일의 수. */
export interface WorkingAgent {
  agentAccountId: string;
  /** 돌고 있는 일의 수. 같은 곳에서 둘이 돌면 둘이다 — 모두 더하면 목록의 길이다. */
  tasks: number;
  /** 가장 먼저 시작한 일의 시각(ms). 읽을 수 없으면 `null`. */
  since: number | null;
}

/** 일을 에이전트로 묶는다 — 오래 일한 순서. 마우스 올림 창과 「에이전트」 화면의 에이전트 수가 이 길이다. */
export function workingAgents(turns: readonly AgentActivityView[]): WorkingAgent[] {
  const byAgent = new Map<string, { tasks: number; since: number | null }>();
  for (const turn of turns) {
    const agent = byAgent.get(turn.agentAccountId) ?? { tasks: 0, since: null };
    agent.tasks += 1;
    const at = Date.parse(turn.startedAt);
    if (Number.isFinite(at)) agent.since = Math.min(agent.since ?? at, at);
    byAgent.set(turn.agentAccountId, agent);
  }
  return [...byAgent]
    .map(([agentAccountId, a]) => ({ agentAccountId, tasks: a.tasks, since: a.since }))
    .sort((a, b) => (a.since ?? Infinity) - (b.since ?? Infinity) || a.agentAccountId.localeCompare(b.agentAccountId));
}

export type WorkingAgentsSnapshot =
  /** 첫 답 전 */ | { kind: 'checking' }
  /** 못 읽었거나 서버와 끊겼다 */ | { kind: 'unknown' }
  /** `tasks` 는 돌고 있는 일 전부 — 「에이전트」 화면 머리의 건수와 같은 수다. */
  | { kind: 'known'; agents: WorkingAgent[]; tasks: number };

/**
 * 왼쪽 메뉴가 늘 보여 주는 「돌고 있는 일」. 「에이전트」 화면과 **같은 폴러의 같은 답**을 센다.
 * 바뀌는 것은 신호로 알고, 신호가 없는 일(채널 최상위 등)은 느린 확인이 맞춘다.
 */
export function useWorkingAgents(): WorkingAgentsSnapshot {
  const activeId = useCommunityRegistry((s) => s.activeId);
  const signedOut = useCommunityRegistry((s) => s.entries.find((e) => e.id === s.activeId)?.signedOut ?? false);
  const connected = useActiveStore((s) => s.connected);
  const offline = useActiveStore((s) => s.link === 'offline');
  const snapshot = visiblePoller.usePoll(!signedOut, activeId, WORKING_AGENTS_POLL_MS);
  // 끊긴 사이의 신호는 오지 않는다 — 다시 붙으면 바로 다시 읽는다.
  const was = useRef({ id: activeId, connected });
  useEffect(() => {
    const before = was.current;
    was.current = { id: activeId, connected };
    if (before.id === activeId && !before.connected && connected) void visiblePoller.askNow(activeId);
  }, [activeId, connected]);
  return useMemo(() => {
    if (signedOut || offline || snapshot.kind === 'unknown') return { kind: 'unknown' };
    return snapshot.kind === 'known' ? { kind: 'known', agents: workingAgents(snapshot.turns), tasks: snapshot.turns.length } : snapshot;
  }, [snapshot, signedOut, offline]);
}

type GroupableTurn = Pick<AgentActivityView, 'channelId' | 'threadRootId' | 'startedAt'>;

/** 한 스레드에서 도는 턴들. 목록의 묶음 단위가 스레드인 이유는 `AgentTurns` 주석에 있다. */
export interface AgentTurnGroup<T extends GroupableTurn = AgentActivityView> {
  channelId: string;
  /** 러너가 말하지 않으면 `null` 이다 — 그 묶음은 눌러도 갈 곳이 없다. */
  threadRootId: string | null;
  turns: T[];
}

/**
 * 스레드로 묶는다. 순서는 **오래된 턴이 있는 묶음이 먼저** — 폭주는 오래 도는 쪽에서
 * 시작되고, 사람이 먼저 봐야 하는 것이 그것이다. 묶음 안은 시작 순서다.
 */
export function groupTurnsByThread<T extends GroupableTurn>(turns: readonly T[]): AgentTurnGroup<T>[] {
  const groups = new Map<string, AgentTurnGroup<T>>();
  for (const turn of turns) {
    const key = `${turn.channelId}/${turn.threadRootId ?? '_root'}`;
    const group = groups.get(key)
      ?? { channelId: turn.channelId, threadRootId: turn.threadRootId, turns: [] };
    group.turns.push(turn);
    groups.set(key, group);
  }
  const startedAt = (g: AgentTurnGroup<T>): number =>
    Math.min(...g.turns.map((t) => Date.parse(t.startedAt) || Number.MAX_SAFE_INTEGER));
  for (const group of groups.values()) {
    group.turns.sort((a, b) => (Date.parse(a.startedAt) || 0) - (Date.parse(b.startedAt) || 0));
  }
  return [...groups.values()].sort((a, b) => startedAt(a) - startedAt(b));
}

/**
 * 묶음 머리에 **스레드 이름**을 세우기 위해 루트 메시지를 받아 둔다.
 *
 * 처음 판에서 묶음 머리는 채널 이름(`#murmur`)뿐이었다. 그런데 이 목록이 스레드로 묶는
 * 이유는 *"중단의 단위가 스레드"* 라는 것이었고, 그렇게 말해 놓고 화면은 채널만 말했다 —
 * 한 채널에서 두 스레드가 돌면 두 묶음이 **똑같은 이름**으로 서서, 무엇을 멈추는지 보고
 * 누르라는 규칙(확인 겹창을 스레드 단위에 두지 않은 근거)이 성립하지 않았다.
 *
 * 캐시는 **모듈 단위**다: 목록은 5초마다 새로 오지만 스레드 루트의 첫 줄은 거의 바뀌지 않는다.
 * 고침·삭제 이벤트가 오면 그 줄만 바꾸고(`noteThreadRoot`), 세션이 끝나면 그 세션이 받은 것을 뺀다.
 * 열쇠는 **세션 번호 + 글 id** 다 — 화면은 자기 세션이 받은 것만 읽는다. 글 id 만 쓰면 연결이 끊긴 다른
 * 세션이 받아 둔 옛 제목이 보인다.
 * 못 받은 id 도 기억한다 — 권한이 없거나
 * 지워진 메시지를 5초마다 다시 묻지 않기 위해서다.
 */
const roots = new Map<string, { row: MessageRow | null; session: number; stale?: boolean }>();
const rootKey = (session: number, id: string): string => `${session}:${id}`;
/** 묻는 중인 열쇠 → 그 요청의 표. 답이 왔을 때 표가 바뀌었으면(그 사이 고침·삭제·세션 끝) 버린다. */
const rootsInFlight = new Map<string, { session: number }>();
const rootListeners = new Set<() => void>();
let rootsVersion = 0;
/** 바뀌면 화면이 빠진 것과 낡은 것을 다시 묻는다. */
let rootsEpoch = 0;

function rootsChanged(): void {
  rootsVersion += 1;
  for (const fn of rootListeners) fn();
}

function subscribeRoots(fn: () => void): () => void {
  rootListeners.add(fn);
  return () => { rootListeners.delete(fn); };
}

onSessionEnd((n) => {
  for (const [at, entry] of [...roots]) if (entry.session === n) roots.delete(at);
  for (const [at, ticket] of [...rootsInFlight]) if (ticket.session === n) rootsInFlight.delete(at);
  rootsChanged();
});

/**
 * 실시간으로 고쳐졌거나(`row`) 지워진(`null`) 글 — **그 이벤트를 받은 세션이** 받아 두었거나 묻는 중인 것만 바꾼다.
 */
export function noteThreadRoot(session: number, id: string, row: MessageRow | null): void {
  const at = rootKey(session, id);
  if (!rootsInFlight.delete(at) && !roots.has(at)) return;
  roots.set(at, { row, session });
  rootsChanged();
}

/**
 * 받아 둔 첫 글을 더는 믿을 수 없을 때 — 보이는 것은 다시 묻는다.
 * - 다시 연결됨(`leftChannelId` 없음): 끊긴 사이의 고침·삭제는 이벤트로 오지 않는다. 답이 올 때까지 앞 글을 둔다.
 * - 채널에서 빠짐: 그 채널의 글은 곧바로 버린다. 묻는 중이던 답은 빠지기 전의 것일 수 있어 함께 버린다.
 */
export function refreshThreadRoots(session: number, leftChannelId?: string): void {
  for (const [at, entry] of [...roots]) {
    if (entry.session !== session) continue;
    if (!leftChannelId) roots.set(at, { ...entry, stale: true });
    else if (entry.row?.channelId === leftChannelId) roots.delete(at);
  }
  for (const [at, ticket] of [...rootsInFlight]) if (ticket.session === session) rootsInFlight.delete(at);
  rootsEpoch += 1;
  rootsChanged();
}

export function useThreadRoots(rootIds: readonly (string | null)[]): Map<string, MessageRow> {
  // 의존성은 **id 목록의 값**이어야 한다 — 배열 자체는 렌더마다 새로 만들어지므로
  // 그것을 의존성에 두면 5초마다 같은 루트를 다시 묻는다.
  const key = [...new Set(rootIds.filter((id): id is string => !!id))].sort().join(',');
  useSyncExternalStore(subscribeRoots, () => rootsVersion);
  const epoch = rootsEpoch;
  const controller = useCommunityRegistry((s) => s.entries.find((e) => e.id === s.activeId)?.controller ?? null);
  const session = controller && sessionNumber(controller);
  useEffect(() => {
    if (!controller || session === null) return;
    const ids = key ? key.split(',') : [];
    const missing = ids.filter((id) => {
      const at = rootKey(session, id);
      return (roots.get(at)?.stale ?? !roots.has(at)) && !rootsInFlight.has(at);
    });
    if (!missing.length) return;
    void Promise.all(missing.map(async (id) => {
      const at = rootKey(session, id);
      const ticket = { session };
      rootsInFlight.set(at, ticket);
      let row: MessageRow | null = null;
      try { row = await controller.api.message(id); } catch (err) {
        // 못 받은 것도 `null` 로 적는다. 다만 다시 묻다가 전송만 실패했으면 앞 글을 둔다.
        if (!(err instanceof ApiError) || err.status >= 500) row = roots.get(at)?.row ?? null;
      }
      if (rootsInFlight.get(at) !== ticket) return;
      rootsInFlight.delete(at);
      roots.set(at, { row, session });
    })).then(rootsChanged);
  }, [key, epoch, controller, session]);

  const known = new Map<string, MessageRow>();
  for (const id of key ? key.split(',') : []) {
    const row = session === null ? null : roots.get(rootKey(session, id))?.row;
    if (row) known.set(id, row);
  }
  return known;
}

/**
 * 스레드 루트의 **첫 줄**을 이름으로 쓴다.
 *
 * `AgentSessionView` 에는 *"이 턴이 무슨 일을 하는가"* 가 없다(러너가 싣지 않는다). 그래서
 * 화면은 자기가 아는 것만 말한다 — **스레드의 첫 줄**이다. 그것을 턴의 일이라고 적지
 * 않는 이유가 여기 있다: 그 스레드에서 도는 턴이 첫 줄과 다른 일을 하고 있을 수 있고,
 * 화면이 확인한 적 없는 것을 단언하면 사람은 목록을 더 이상 믿지 않는다.
 *
 * `<@id>` 는 반드시 `lineWithHandles` 를 지난다 — 안 지나면 제목 자리에 uuid 가 뜬다(#271).
 */
export function threadTitle(
  row: MessageRow,
  accounts: Record<string, { handle: string }>,
  // 집합·팀 토큰(#845)도 이름으로 되돌린다 — 안 주면 제목 자리에 `@알 수 없음` 이 뜬다.
  groups?: readonly { id: string; handle: string }[],
  teams?: readonly { id: string; name: string }[],
): string | null {
  // 걷어내는 규칙(인용표·부른 이름·harkroom:// 링크)은 창 제목과 같은 함수다 — 두 자리의 제목이 다르면 같은 스레드를 못 알아본다.
  return ruleTitleFromText(lineWithHandles(row.body, accounts, groups, teams), 120);
}
