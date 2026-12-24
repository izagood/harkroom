/**
 * 열쇠마다 **한 번만**, 한꺼번에 `limit` 개까지만 돌리는 줄.
 *
 * 화면이 다시 그려질 때마다 같은 목록을 넣어도(`add`) 이미 넣은 열쇠는 다시 돌지 않는다 — 아직 도는 중이든, 끝났든, 실패했든
 * 같다. 실패를 다시 부르지 않는 것이 요점이다: 서버가 느릴 때 실패한 만큼 다시 물으면 그 요청이 서버를 더 느리게 한다.
 */
export interface OnceQueue {
  add(keys: readonly string[]): void;
  /** 아직 시작하지 않은 것을 버린다. 도는 중인 것은 끝까지 간다. 뒤의 `add` 는 무시한다. */
  stop(): void;
}

export function onceQueue(limit: number, run: (key: string) => Promise<void>): OnceQueue {
  const seen = new Set<string>();
  const waiting: string[] = [];
  let running = 0;
  let stopped = false;
  const pump = () => {
    while (!stopped && running < limit && waiting.length > 0) {
      const key = waiting.shift()!;
      running++;
      void run(key).catch(() => {}).finally(() => { running--; pump(); });
    }
  };
  return {
    add(keys) {
      if (stopped) return;
      for (const key of keys) {
        if (seen.has(key)) continue;
        seen.add(key);
        waiting.push(key);
      }
      pump();
    },
    stop() { stopped = true; waiting.length = 0; },
  };
}
