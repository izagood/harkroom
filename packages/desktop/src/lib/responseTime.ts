import { ApiError } from './api';

/** 처음 잴 때 버리는 한 번 뒤에 모으는 수이자, 중앙값을 내는 최근 값의 수. */
const SAMPLES = 3;
/** 화면이 열려 있는 동안 다시 재는 간격. */
export const REMEASURE_MS = 30_000;
/** 붙어 있는데 재기에 실패했을 때 한 번 더 재기까지 기다리는 시간. */
export const RETRY_MS = 3_000;

export type ResponseTime =
  | { state: 'measuring' }
  | { state: 'measured'; ms: number }
  /** 서버와 이어져 있거나 서버가 실패로 답했는데 재지는 못했다. */
  | { state: 'failed' }
  /** 연결이 끊겼고 서버가 답하지도 않았다. */
  | { state: 'unreachable' };

export interface ResponseTimeSource {
  /** 한 번 재어 ms 를 낸다. 답을 못 받으면 던진다 — 서버가 실패로 답한 것은 `ApiError` 다. */
  probeResponseTime(signal: AbortSignal): Promise<number>;
  onAccessChange(cb: () => void): () => void;
}

/** 0ms 는 못 잰 값처럼 읽힌다 — 이 기계 안의 서버라도 1ms 로 적는다. */
const medianMs = (samples: number[]): number =>
  Math.max(1, Math.round([...samples].sort((a, b) => a - b)[Math.floor(samples.length / 2)]!));

/**
 * 응답 시간을 재기 시작한다. 돌려준 함수를 부르면 멈춘다.
 *
 * 처음에는 네 번 이어서 재고 첫 값을 버린다 — 첫 요청에는 새 연결을 맺는 시간이 섞인다. 그 뒤로는 30초마다
 * 한 번 재어 최근 세 값의 중앙값을 낸다. 한 번이라도 실패하면 앞 값을 버리고 처음부터 다시 잰다.
 * 붙어 있으면(`connected`) `RETRY_MS` 뒤에 한 번 더 재고, 그래도 안 될 때만 실패를 알린다. 그때까지는 앞 상태를 그대로 둔다.
 * 끊겨 있으면 기다리지 않고 바로 알린다.
 * 접속 주소가 바뀌면 다른 길이므로 그 자리에서 처음부터 다시 잰다.
 */
export function watchResponseTime(
  source: ResponseTimeSource, connected: boolean, onChange: (next: ResponseTime) => void,
): () => void {
  let run = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;

  const measure = async (signal: AbortSignal, before: number[], retried = false): Promise<void> => {
    let samples = before;
    let answered = false;
    try {
      if (samples.length === 0) await source.probeResponseTime(signal);
      do {
        samples = [...samples, await source.probeResponseTime(signal)].slice(-SAMPLES);
      } while (samples.length < SAMPLES);
    } catch (err) {
      answered = err instanceof ApiError;
      samples = [];
    }
    if (signal.aborted) return;
    if (samples.length === 0 && connected && !retried) {
      timer = setTimeout(() => void measure(signal, [], true), RETRY_MS);
      return;
    }
    onChange(samples.length ? { state: 'measured', ms: medianMs(samples) }
      : { state: connected || answered ? 'failed' : 'unreachable' });
    timer = setTimeout(() => void measure(signal, samples), REMEASURE_MS);
  };
  const stop = (): void => { run.abort(); clearTimeout(timer); };
  const start = (): void => {
    stop();
    run = new AbortController();
    onChange({ state: 'measuring' });
    void measure(run.signal, []);
  };

  const unsubscribe = source.onAccessChange(start);
  start();
  return () => { unsubscribe(); stop(); };
}
