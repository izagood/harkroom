/**
 * 작업별 비용(V9b)의 재료 — 작업 서랍 맨 아래 「작업별 비용」 칸이 그릴 나무를 고른다. 순수 함수다.
 *
 * 재료는 **상태로 거르지 않은** 작업 읽기(`GET /threads/{root}/work`)다. 끝난 작업까지 와야 그 비용이 보인다 —
 * 서랍의 줄(`lib/threadWork`)이 쓰는 안 끝난 작업 읽기와 따로 둔다(그쪽은 30초마다 되풀이하고, 이쪽은 그러지 않는다).
 *
 * 수는 서버가 준 그대로 쓴다. 대표 숫자는 환산 토큰(`weighted`)이고 여기서 다시 계산하지 않는다 — 스레드 합계만
 * 뿌리들의 나무 합(`treeCost`)을 더한다. 금액이 아니다(모델·단가는 오지 않는다).
 *
 * 값이 없는 것을 0 으로 말하지 않는다: 비용 칸이 없는 작업은 `cost: null` 이고 그리는 쪽이 「기록 없음」으로 적는다.
 */

/** 서버가 한 번에 주는 작업 행 상한(`TREE_MAX`). 이만큼 왔으면 더 있을 수 있다 — 합계 옆에 「일부만」을 적는다. */
export const WORK_TREE_MAX = 500;
/** 펼쳤을 때 먼저 보이는 뿌리 수. 나머지는 「N개 더 보기」로 접는다. */
export const COST_ROOTS_SHOWN = 5;

export interface WorkCost {
  /** 토큰 기록이 있는 턴 수. */
  turns: number;
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  /** 환산 토큰 — 서버가 계산해 준 값. */
  weighted: number;
  /** 턴 시간의 합. 병렬로 돈 시간을 더한 값이라 「걸린 시간」이 아니다. */
  durationMs: number;
}

export interface CostNode {
  id: string;
  title: string;
  state: string;
  assigneeId: string | null;
  /** 이 작업을 시킨 글. 없으면 갈 곳이 없다. */
  sourceMessageId: string | null;
  /** 이 작업만의 값. 기록이 없으면 `null`. */
  cost: WorkCost | null;
  children: CostNode[];
}

export interface CostRoot extends CostNode {
  /** 나무 전체의 합. 기록이 하나도 없는 나무면 `null`. */
  treeCost: WorkCost | null;
  /** 나무의 작업 수와 그중 기록이 있는 작업 수 — 다르면 「N개 중 M개 합」. */
  total: number;
  recorded: number;
}

export interface CostModel {
  /** 많이 쓴 순서. 기록 없는 나무는 뒤로 간다(그 안에서는 받은 순서). */
  roots: CostRoot[];
  /** 스레드 합계. 기록이 하나도 없으면 `null`. */
  total: Pick<WorkCost, 'turns' | 'weighted' | 'durationMs'> | null;
  /** 서버 상한만큼 받았다 — 더 있을 수 있다. */
  partial: boolean;
}

const num = (v: unknown): number => (typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : 0);

function readCost(raw: unknown): WorkCost | null {
  if (typeof raw !== 'object' || raw === null) return null;
  const r = raw as Record<string, unknown>;
  // 환산 토큰이 없는 답(옛 서버)은 값 없음으로 본다 — 여기서 대신 계산하지 않는다.
  if (typeof r.weighted !== 'number') return null;
  return {
    turns: num(r.turns), input: num(r.input), output: num(r.output),
    cacheRead: num(r.cacheRead), cacheWrite: num(r.cacheWrite),
    weighted: num(r.weighted), durationMs: num(r.durationMs),
  };
}

/** 끝난 상태인가(서버의 `is_closed` 와 같다). */
export function isClosedState(state: string): boolean {
  return state === 'done' || state === 'failed' || state === 'canceled';
}

/** 상태로 거르지 않은 작업 읽기의 답에서 비용 나무를 고른다. */
export function costModel(works: unknown): CostModel {
  let count = 0;
  const node = (raw: unknown, depth: number): CostNode | null => {
    if (typeof raw !== 'object' || raw === null) return null;
    const r = raw as Record<string, unknown>;
    if (typeof r.id !== 'string' || typeof r.state !== 'string') return null;
    count += 1;
    const children: CostNode[] = [];
    // 서버도 64 에서 자른다 — 같은 깊이에서 멈춘다.
    if (Array.isArray(r.children) && depth < 64) {
      for (const c of r.children) {
        const n = node(c, depth + 1);
        if (n) children.push(n);
      }
    }
    // 자식도 많이 쓴 순서다 — 기록 없는 작업은 뒤로(그 안에서는 받은 순서).
    const sorted = children.map((c, i) => ({ c, i }));
    sorted.sort((a, b) => (b.c.cost?.weighted ?? -1) - (a.c.cost?.weighted ?? -1) || a.i - b.i);
    return {
      id: r.id,
      title: typeof r.title === 'string' ? r.title : '',
      state: r.state,
      assigneeId: typeof r.assigneeId === 'string' ? r.assigneeId : null,
      sourceMessageId: typeof r.sourceMessageId === 'string' ? r.sourceMessageId : null,
      cost: readCost(r.cost),
      children: sorted.map((x) => x.c),
    };
  };
  const tally = (n: CostNode): { total: number; recorded: number } =>
    n.children.reduce(
      (acc, c) => { const t = tally(c); return { total: acc.total + t.total, recorded: acc.recorded + t.recorded }; },
      { total: 1, recorded: n.cost ? 1 : 0 },
    );

  const roots: CostRoot[] = [];
  if (Array.isArray(works)) {
    for (const raw of works) {
      const n = node(raw, 0);
      if (!n) continue;
      roots.push({ ...n, treeCost: readCost((raw as Record<string, unknown>).treeCost), ...tally(n) });
    }
  }
  const order = roots.map((r, i) => ({ r, i }));
  order.sort((a, b) => (b.r.treeCost?.weighted ?? -1) - (a.r.treeCost?.weighted ?? -1) || a.i - b.i);

  const sum = { turns: 0, weighted: 0, durationMs: 0 };
  let any = false;
  for (const r of roots) {
    if (!r.treeCost) continue;
    any = true;
    sum.turns += r.treeCost.turns;
    sum.weighted += r.treeCost.weighted;
    sum.durationMs += r.treeCost.durationMs;
  }
  const total = any ? sum : null;
  return { roots: order.map((x) => x.r), total, partial: count >= WORK_TREE_MAX };
}

/** 막대 폭(%) — 스레드 합에서 차지하는 몫. 값이 있는데 너무 작으면 1% 는 그린다. */
export function sharePct(weighted: number, total: number): number {
  if (total <= 0 || weighted <= 0) return 0;
  return Math.min(100, Math.max(1, Math.round((weighted / total) * 100)));
}

/** 토큰 수를 짧게 적는다(`1,256만` · `12.6M`). 단위 말은 `Intl` 이 낸다. 네 자리도 쉼표로 끊는다(기본값은 다섯 자리부터다). */
export function tokenLabel(n: number, locale: string): string {
  return new Intl.NumberFormat(locale, { notation: 'compact', maximumFractionDigits: 1, useGrouping: true }).format(n);
}
