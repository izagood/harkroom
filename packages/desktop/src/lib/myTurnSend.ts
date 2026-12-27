import { useSyncExternalStore } from 'react';
import { listenTray } from './tray';

/**
 * 「내 차례」에서 누른 것은 **5초 뒤에** 보낸다 — 답이 가는 순간 에이전트가 일을 시작해 그 뒤에는 거둘 수 없다.
 *
 * 떠날 때의 규칙이 둘로 갈린다. 답·거절·다시 부르기는 바로 보내고(사람이 정한 것을 잃지 않는다), **허락은 취소한다** —
 * 화면을 떠난 것은 허락의 뜻이 아니다. 창이 숨거나 최소화돼도 허락은 취소한다(되돌릴 화면이 없다). 상태를 모듈에 두는 까닭은 화면이 사라진 뒤에도 결과가 남아야 하기 때문이다.
 */
export const SEND_DELAY_SEC = 5;
/** 이보다 늦게 도는 타이머는 기기가 잠들었던 것이다. 허락은 그 사이 카드가 바뀌었을 수 있어 보내지 않는다. */
const STALE_PERMIT_MS = 30_000;

export type SendAct = 'answer' | 'deny' | 'permit' | 'call';
/** `ended` 카드가 이미 끝났다 · `unknown` 서버의 답을 받지 못했다(갔는지 모른다) · `refused` 서버가 거절했다. */
export type SendFailure = { why: 'ended' | 'unknown' | 'refused'; reason?: string };
export type SendOutcome = { ok: true } | { ok: false; nocall: true } | ({ ok: false } & SendFailure);
export interface SendJob { act: SendAct; label: string; run: () => Promise<SendOutcome>; settled?: () => void;
  /** 허락을 보내기 직전에 카드를 다시 본다. `stale` 은 취소하고 `ended` 는 이미 끝났다고 말한다. */
  recheck?: () => 'ok' | 'stale' | 'ended' }
export type SendState =
  | { k: 'wait'; job: SendJob; left: number }
  | { k: 'sending'; job: SendJob }
  | { k: 'sent'; job: SendJob }
  | { k: 'nocall'; job: SendJob }
  | { k: 'fail'; job: SendJob; failure: SendFailure }
  | { k: 'undone' }
  | { k: 'cancelled' };

type Entry = { state: SendState; timer?: ReturnType<typeof setInterval> };
const communities = new Map<string, ReadonlyMap<string, SendState>>();
const entries = new Map<string, Map<string, Entry>>();
const listeners = new Set<() => void>();
const EMPTY: ReadonlyMap<string, SendState> = new Map();

function publish(community: string) {
  communities.set(community, new Map([...(entries.get(community) ?? [])].map(([key, e]) => [key, e.state])));
  for (const l of listeners) l();
}
function put(community: string, key: string, entry: Entry | null) {
  const own = entries.get(community) ?? new Map<string, Entry>();
  entries.set(community, own);
  clearInterval(own.get(key)?.timer);
  if (entry) own.set(key, entry); else own.delete(key);
  publish(community);
}

async function send(community: string, key: string, job: SendJob) {
  put(community, key, { state: { k: 'sending', job } });
  let out: SendOutcome;
  try {
    out = await job.run();
  } catch {
    out = { ok: false, why: 'unknown' };
  }
  put(community, key, {
    state: out.ok ? { k: 'sent', job } : 'nocall' in out ? { k: 'nocall', job } : { k: 'fail', job, failure: { why: out.why, ...(out.reason ? { reason: out.reason } : {}) } },
  });
  job.settled?.();
}

/** 누름을 받아 5초를 센다. 이미 세거나 보내는 카드면 아무것도 하지 않는다. */
export function queueSend(community: string, key: string, job: SendJob): void {
  const cur = entries.get(community)?.get(key)?.state.k;
  if (cur === 'wait' || cur === 'sending') return;
  watchUnload();
  const started = Date.now();
  let left = SEND_DELAY_SEC;
  const timer = setInterval(() => {
    left -= 1;
    if (left > 0) {
      const e = entries.get(community)?.get(key);
      if (e) { e.state = { k: 'wait', job, left }; publish(community); }
      return;
    }
    const now = job.recheck?.() ?? 'ok';
    if (now === 'ended') put(community, key, { state: { k: 'fail', job, failure: { why: 'ended' } } });
    else if (now === 'stale' || (job.act === 'permit' && Date.now() - started > STALE_PERMIT_MS)) put(community, key, { state: { k: 'cancelled' } });
    else void send(community, key, job);
  }, 1000);
  put(community, key, { state: { k: 'wait', job, left }, timer });
}

/** 되돌린다 — 서버는 아무것도 보지 못했다. 이미 보내기 시작했으면 되돌릴 수 없다. */
export function undoSend(community: string, key: string): void {
  if (entries.get(community)?.get(key)?.state.k === 'wait') put(community, key, { state: { k: 'undone' } });
}
export function clearSend(community: string, key: string): void {
  const k = entries.get(community)?.get(key)?.state.k;
  if (k && k !== 'wait' && k !== 'sending') put(community, key, null);
}

/** 화면을 떠난다 — 허락은 취소하고 나머지는 지금 보낸다. */
export function leaveSends(community: string): void {
  cancelPermits(community);
  for (const [key, { state }] of [...(entries.get(community) ?? [])]) if (state.k === 'wait') void send(community, key, state.job);
}
function cancelPermits(community: string): void {
  for (const [key, { state }] of [...(entries.get(community) ?? [])]) {
    if (state.k === 'wait' && state.job.act === 'permit') put(community, key, { state: { k: 'cancelled' } });
  }
}

/** 목록에서 사라진 카드의 지난 결과를 버린다. 도는 것은 두고, `live` 는 지금 서버 목록의 열쇠다. */
export function pruneSends(community: string, live: ReadonlySet<string>): void {
  for (const [key, { state }] of [...(entries.get(community) ?? [])]) {
    if (state.k !== 'wait' && state.k !== 'sending' && !live.has(key)) put(community, key, null);
  }
}

let watching = false;
function watchUnload() {
  if (watching) return;
  watching = true;
  const all = (leave: (community: string) => void) => { for (const id of [...entries.keys()]) leave(id); };
  window.addEventListener('beforeunload', () => all(leaveSends));
  // 메인 창의 닫기는 앱을 끝내지 않고 창만 숨기거나 최소화한다 — 위 이벤트가 오지 않는다. 두 신호를 다 듣는다: 윈도우의
  // 웹뷰는 창이 숨어도 자기가 숨은 줄 모르고, 맥의 최소화·앱 숨기기는 닫기 요청을 거치지 않는다.
  void listenTray('tauri://close-requested', () => all(leaveSends)).catch(() => undefined);
  // 윈도우의 최소화 단추는 위 둘 다 거치지 않는다. 그때 크기 0×0 이 온다. 답은 그대로 센다.
  void listenTray('tauri://resize', (size) => {
    const s = size as { width?: number; height?: number } | null;
    if (s?.width === 0 && s.height === 0) all(cancelPermits);
  }).catch(() => undefined);
  // 다른 창에 다 가려도 온다. 답은 그대로 세고(돌아와 되돌릴 수 있다) 허락만 거둔다.
  document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'hidden') all(cancelPermits); });
}

const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l); }; };
export function useSends(community: string): ReadonlyMap<string, SendState> {
  return useSyncExternalStore(subscribe, () => communities.get(community) ?? EMPTY);
}
