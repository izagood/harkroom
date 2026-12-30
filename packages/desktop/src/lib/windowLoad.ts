import { ApiError } from './api';

/**
 * 새 창(스레드·계획판)이 자기 글을 받는 길 — 결과를 가르고, 일시적인 실패는 스스로 다시 받고, 창끼리 차례를 선다.
 *
 * 새 창은 모두 메인 웹뷰가 그린다(`lib/appWindows.ts`). 그래서 창 사이의 차례는 이 모듈의 줄 하나로 맞는다.
 */

/**
 * 창 복원과 자동 재시도가 **동시에 내는 읽기의 수**. 앱이 다시 뜰 때 창 8개가 한꺼번에 읽어 서버의 읽기 연결을 다 쥐고,
 * 그중 둘이 500 으로 끝났다(2026-12-30). 서버도 스레드 목록을 둘까지만 함께 읽으므로 더 보내도 서버에서 줄을 설 뿐이다.
 */
export const WINDOW_READ_CONCURRENCY = 2;

/** 자동 재시도의 간격. 다 쓰면 멈추고 [다시 시도]와 재접속만 남는다. */
export const WINDOW_RETRY_DELAYS_MS: readonly number[] = [2_000, 4_000, 8_000, 16_000, 30_000, 60_000, 60_000, 60_000];
/** 간격에 더하는 흔들림의 폭 — 함께 실패한 창들이 함께 돌아오지 않게. 늘리기만 한다(`retry-after` 보다 일찍 가지 않는다). */
const JITTER = 0.25;
/** 재접속 뒤 다시 받기까지의 가장 긴 흔들림. */
const RECONNECT_SPREAD_MS = 1_000;
/** `retry-after` 를 따르는 상한 — 이보다 긴 값에 창이 묶이지 않게. */
const RETRY_AFTER_MAX_MS = 10 * 60_000;

let running = 0;
const line: (() => void)[] = [];

/** 줄을 서서 읽는다. 차례가 오기 전에 `signal` 이 끊기면 읽지 않고 줄에서 빠진다(그 약속은 끝나지 않는다). */
export function readInLine<T>(job: () => Promise<T>, signal: AbortSignal): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const start = () => {
      signal.removeEventListener('abort', leave);
      running++;
      void job().then(resolve, reject).finally(() => { running--; line.shift()?.(); });
    };
    const leave = () => {
      const at = line.indexOf(start);
      if (at >= 0) line.splice(at, 1);
    };
    if (signal.aborted) return;
    if (running < WINDOW_READ_CONCURRENCY) { start(); return; }
    line.push(start);
    signal.addEventListener('abort', leave, { once: true });
  });
}

export type WindowLoadState =
  | { kind: 'loading' }
  | { kind: 'ok' }
  /** 서버가 없다고 답했다. */
  | { kind: 'gone' }
  /** 서버가 볼 수 없다고 답했다. */
  | { kind: 'forbidden'; trying: boolean }
  /** 답을 못 받았거나 서버가 실패했다. `auto` 는 스스로 다시 받을 것인지다. */
  | { kind: 'failed'; trying: boolean; auto: boolean };

type Failure = { kind: 'gone' } | { kind: 'forbidden' } | { kind: 'failed'; retryable: boolean; retryAfterMs: number };

/**
 * 실패를 가른다. 「없음」·「볼 수 없음」은 **하크룸 서버의 답**(오류 코드가 실린 404·403)일 때만이다 — 앞단 프록시가 준 404 는
 * 코드가 없어(`unknown`) 일시적인 실패로 본다.
 */
export function classifyWindowFailure(e: unknown): Failure {
  if (!(e instanceof ApiError)) return { kind: 'failed', retryable: true, retryAfterMs: 0 };
  const answered = e.code !== 'unknown';
  if (answered && e.status === 404) return { kind: 'gone' };
  if (answered && e.status === 403) return { kind: 'forbidden' };
  const retryable = !answered || e.status === 0 || e.status === 408 || e.status === 429 || e.status >= 500;
  return { kind: 'failed', retryable, retryAfterMs: Math.min(e.retryAfterMs ?? 0, RETRY_AFTER_MAX_MS) };
}

export interface WindowLoad {
  /** 사람이 [다시 시도]를 눌렀다 — 줄을 서지 않고 바로 읽고, 자동 재시도도 처음부터 다시 센다. */
  retry(): void;
  /** 서버와 다시 이어졌다 — 못 받은 창이면 곧 다시 받는다. */
  reconnected(): void;
  /** 창이 닫혔다. */
  stop(): void;
}

/**
 * 창 하나의 받기를 시작한다. `load` 는 받았으면 `true`, 서버에 그 스레드가 없으면 `false` 다.
 * `inLine` 은 첫 읽기가 줄을 서는가 — 복원한 창은 서고, 사람이 방금 연 창은 서지 않는다. 자동 재시도는 늘 선다.
 */
export function startWindowLoad({ load, inLine, onState }: {
  load: () => Promise<boolean>;
  inLine: boolean;
  onState: (s: WindowLoadState) => void;
}): WindowLoad {
  let stopped = false;
  let reading = false;
  let retries = 0;
  let notBefore = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let queued = new AbortController();
  let state: WindowLoadState = { kind: 'loading' };

  const show = (next: WindowLoadState) => { state = next; if (!stopped) onState(next); };
  /** 기다리던 예약과 줄을 걷는다. 이미 나간 읽기는 두고 본다. */
  const cancelPending = () => {
    if (timer) clearTimeout(timer);
    timer = null;
    queued.abort();
    queued = new AbortController();
  };

  const read = async (): Promise<void> => {
    if (stopped) return;
    reading = true;
    if (state.kind === 'failed' || state.kind === 'forbidden') show({ ...state, trying: true });
    try {
      const found = await load();
      show({ kind: found ? 'ok' : 'gone' });
    } catch (e) {
      const why = classifyWindowFailure(e);
      if (why.kind === 'gone') show({ kind: 'gone' });
      else if (why.kind === 'forbidden') show({ kind: 'forbidden', trying: false });
      else {
        const delay = why.retryable ? WINDOW_RETRY_DELAYS_MS[retries] : undefined;
        notBefore = Date.now() + why.retryAfterMs;
        show({ kind: 'failed', trying: false, auto: delay !== undefined });
        if (delay !== undefined) {
          retries++;
          later(Math.max(delay, why.retryAfterMs) * (1 + Math.random() * JITTER));
        }
      }
    } finally {
      reading = false;
    }
  };
  const readQueued = () => { void readInLine(read, queued.signal); };
  const later = (ms: number) => {
    if (stopped) return;
    timer = setTimeout(() => { timer = null; readQueued(); }, ms);
  };

  if (inLine) readQueued();
  else void read();

  return {
    retry: () => {
      if (stopped || reading) return;
      cancelPending();
      retries = 0;
      void read();
    },
    reconnected: () => {
      if (stopped || reading || state.kind !== 'failed') return;
      cancelPending();
      retries = 0;
      show({ kind: 'failed', trying: false, auto: true });
      later(Math.max(0, notBefore - Date.now()) + Math.random() * RECONNECT_SPREAD_MS);
    },
    stop: () => { stopped = true; cancelPending(); },
  };
}
