/**
 * 작업별 비용(V9b)을 읽는 자리 — 끝난 작업까지 오는(상태로 거르지 않은) 작업 읽기다.
 *
 * **되풀이해서 읽지 않는다.** 읽는 때는 셋뿐이다: 스레드를 열 때 한 번(일이 다 끝난 스레드에 서랍 여닫이를 남길지 알아야 한다),
 * 서랍을 열 때, 도는 턴이 줄었을 때(턴이 끝나야 그 턴의 값이 생긴다). 30초 폴(`useThreadRead`)에는 넣지 않는다 —
 * 끝난 작업까지 읽는 답은 안 끝난 작업만 읽는 답보다 크다.
 *
 * 못 읽으면 `unknown` 이다 — 0 으로 말하지 않는다. 읽는 길이 없는 서버(404)는 `off` 이고 다시 묻지 않는다.
 */
import { useEffect, useRef, useState } from 'react';
import { isRouteMissing, type ThreadRead } from './threadTurns';
import { costModel, type CostModel } from './workCost';

export type WorkCostSnapshot = ThreadRead<CostModel>;

export function useWorkCost(
  ask: ((rootId: string) => Promise<unknown>) | null,
  rootId: string,
  /** 서랍이 서 있는가 — 설 때마다 한 번 읽는다. */
  drawerShown: boolean,
  /** 지금 도는 턴 수. 모르면 `null` — 줄었을 때만 읽는다. */
  runningTurns: number | null,
): WorkCostSnapshot {
  const [snapshot, setSnapshot] = useState<WorkCostSnapshot>({ kind: 'checking' });
  const read = useRef<() => void>(() => {});
  useEffect(() => {
    setSnapshot({ kind: 'checking' });
    if (!ask) { read.current = () => {}; return; }
    let alive = true;
    let off = false;
    let round = 0;
    read.current = () => {
      if (off) return;
      const mine = ++round;
      ask(rootId).then(
        (works) => { if (alive && mine === round) setSnapshot({ kind: 'known', value: costModel(works) }); },
        (err: unknown) => {
          if (!alive || mine !== round) return;
          off = isRouteMissing(err);
          // 앞서 읽은 값이 있으면 그대로 둔다 — 한 번 못 읽었다고 보이던 수를 지우지 않는다.
          setSnapshot((prev) => (off ? { kind: 'off' } : prev.kind === 'known' ? prev : { kind: 'unknown' }));
        },
      );
    };
    read.current();
    return () => { alive = false; read.current = () => {}; };
  }, [ask, rootId]);

  // 서랍이 설 때 — 스레드를 연 뒤로 값이 바뀌었을 수 있다. 처음 그릴 때는 위 읽기와 겹치므로 건너뛴다.
  const wasShown = useRef(drawerShown);
  useEffect(() => {
    if (drawerShown && !wasShown.current) read.current();
    wasShown.current = drawerShown;
  }, [drawerShown]);

  // 턴이 끝났을 때 — 도는 턴 수가 줄었다.
  const lastTurns = useRef<{ root: string; n: number } | null>(null);
  useEffect(() => {
    if (runningTurns === null) return;
    const prev = lastTurns.current;
    if (prev && prev.root === rootId && runningTurns < prev.n) read.current();
    lastTurns.current = { root: rootId, n: runningTurns };
  }, [runningTurns, rootId]);

  return snapshot;
}
