/**
 * **링크 이동 계측**(S0, 기본 꺼짐) — 고치기 전후를 같은 자로 재려는 진단 도구다.
 *
 * 켜는 법: 개발자 도구 콘솔에서 `localStorage.setItem('harkroom.perfTrace', '1')`. 끄려면 지운다.
 * 켜져 있으면 `openMessage` 한 번마다 아래를 모아 `console.info` 한 줄(JSON)로 남기고, 마지막 결과를
 * `window.__harkroomPerf` 에 둔다.
 *
 * - `highlightMs` — `openMessage` 시작 → 대상 줄 강조(`highlightedMessageId` 설정)까지(ms). 강조에 닿지
 *   못하고 끝나면(조회 실패 등) `null`.
 * - `api` — 그 사이 나간 api 요청 수(`ApiClient` 의 모든 요청을 센다 — 점프와 겹친 다른 요청도 섞인다).
 * - `scrollFix` — 점프 중 화면이 `scrollTop` 을 되쓴 횟수(`holdTopRow`: MessageRows, `restoreAnchor`: ChannelPane).
 * - `loadOlder` — 점프 중 뒤채움 요청 횟수.
 *
 * 강조 뒤에도 스크롤 보정·뒤채움은 이어서 일어나므로 강조 후 `PERF_SETTLE_MS` 동안 더 센 뒤 요약한다.
 * 다음 점프가 먼저 시작하면 그 자리에서 앞의 것을 마감한다.
 *
 * 꺼져 있을 때의 비용: 시작에서 localStorage 한 번 읽기, 세는 자리마다 `null` 비교 한 번.
 */

export const PERF_TRACE_KEY = 'harkroom.perfTrace';
/** 강조 뒤 더 세는 시간. 스크롤 보정·첫 뒤채움이 이 안에 끝난다. */
export const PERF_SETTLE_MS = 2000;
/** 강조에 끝내 닿지 못한 점프를 마감하는 시한. */
export const PERF_GIVEUP_MS = 30_000;

export type PerfCounter = 'api' | 'holdTopRow' | 'restoreAnchor' | 'loadOlder';

export interface PerfJumpSummary {
  kind: 'openMessage';
  highlightMs: number | null;
  api: number;
  scrollFix: { holdTopRow: number; restoreAnchor: number; total: number };
  loadOlder: number;
  /** 시작부터 요약까지(ms) — 강조 뒤 정착 구간을 포함한다. */
  totalMs: number;
}

interface ActiveJump {
  t0: number;
  highlightMs: number | null;
  counts: Record<PerfCounter, number>;
  timer: ReturnType<typeof setTimeout>;
}

let active: ActiveJump | null = null;

declare global {
  interface Window { __harkroomPerf?: PerfJumpSummary }
}

export function perfTraceEnabled(): boolean {
  try {
    return globalThis.localStorage?.getItem(PERF_TRACE_KEY) === '1';
  } catch {
    return false;
  }
}

const now = (): number => (typeof performance !== 'undefined' ? performance.now() : Date.now());

/** 점프 시작. 꺼져 있으면 아무것도 하지 않는다. */
export function perfJumpStart(): void {
  if (active) perfJumpFinish();
  if (!perfTraceEnabled()) return;
  active = {
    t0: now(),
    highlightMs: null,
    counts: { api: 0, holdTopRow: 0, restoreAnchor: 0, loadOlder: 0 },
    timer: setTimeout(perfJumpFinish, PERF_GIVEUP_MS),
  };
}

/** 대상 줄 강조에 닿았다. 정착 구간을 센 뒤 마감한다. */
export function perfJumpHighlighted(): void {
  if (!active || active.highlightMs !== null) return;
  active.highlightMs = Math.round(now() - active.t0);
  clearTimeout(active.timer);
  active.timer = setTimeout(perfJumpFinish, PERF_SETTLE_MS);
}

/** 점프 중이면 센다. 아니면 `null` 비교 한 번. */
export function perfCount(counter: PerfCounter): void {
  if (active) active.counts[counter] += 1;
}

/** 지금 점프를 마감하고 요약을 남긴다. 점프가 없으면 `null`. */
export function perfJumpFinish(): PerfJumpSummary | null {
  const jump = active;
  if (!jump) return null;
  active = null;
  clearTimeout(jump.timer);
  const { api, holdTopRow, restoreAnchor, loadOlder } = jump.counts;
  const summary: PerfJumpSummary = {
    kind: 'openMessage',
    highlightMs: jump.highlightMs,
    api,
    scrollFix: { holdTopRow, restoreAnchor, total: holdTopRow + restoreAnchor },
    loadOlder,
    totalMs: Math.round(now() - jump.t0),
  };
  try {
    if (typeof window !== 'undefined') window.__harkroomPerf = summary;
    console.info(`[harkroom.perf] ${JSON.stringify(summary)}`);
  } catch {
    // 진단이 화면을 막지 않는다.
  }
  return summary;
}
