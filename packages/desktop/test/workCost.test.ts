import { describe, expect, it } from 'vitest';
import { costModel, sharePct, tokenLabel, WORK_TREE_MAX } from '../src/lib/workCost';

const cost = (weighted: number, turns = 1, durationMs = 60_000) => ({
  turns, input: 10, output: 20, cacheRead: 30, cacheWrite: 40, weighted, durationMs,
});
const work = (id: string, over: Record<string, unknown> = {}) => ({ id, state: 'done', title: id, assigneeId: 'a1', children: [], ...over });

describe('costModel', () => {
  it('뿌리는 많이 쓴 순서이고, 기록 없는 나무는 뒤로 간다', () => {
    const m = costModel([
      work('small', { cost: cost(100), treeCost: cost(100) }),
      work('none'),
      work('big', { cost: cost(900), treeCost: cost(900) }),
    ]);
    expect(m.roots.map((r) => r.id)).toEqual(['big', 'small', 'none']);
  });

  it('스레드 합계는 뿌리들의 나무 합을 더한 것이다 — 자식 값을 다시 더하지 않는다', () => {
    const m = costModel([
      work('r1', { cost: cost(100), treeCost: cost(700, 5, 300_000), children: [work('c1', { cost: cost(600, 4, 240_000) })] }),
      work('r2', { cost: cost(50), treeCost: cost(50, 2, 10_000) }),
    ]);
    expect(m.total).toEqual({ turns: 7, weighted: 750, durationMs: 310_000 });
  });

  it('값이 없는 작업은 0 이 아니라 null 이고, 나무의 기록 수를 따로 센다', () => {
    const m = costModel([
      work('r', {
        state: 'waiting', cost: cost(100), treeCost: cost(400),
        children: [work('c1', { cost: cost(300), children: [work('g1')] }), work('c2', { state: 'running' })],
      }),
    ]);
    const r = m.roots[0]!;
    expect(r.total).toBe(4);
    expect(r.recorded).toBe(2);
    expect(r.children[1]!.cost).toBeNull();
    expect(r.children[0]!.children[0]!.cost).toBeNull();
  });

  it('기록이 하나도 없으면 합계는 null 이다', () => {
    expect(costModel([work('a'), work('b')]).total).toBeNull();
    expect(costModel([]).total).toBeNull();
    expect(costModel(null).roots).toEqual([]);
  });

  it('환산 토큰이 없는 답은 값 없음이다 — 앱에서 대신 계산하지 않는다', () => {
    const m = costModel([work('r', { cost: { turns: 1, input: 10, output: 20, cacheRead: 0, cacheWrite: 0, durationMs: 5 } })]);
    expect(m.roots[0]!.cost).toBeNull();
    expect(m.total).toBeNull();
  });

  it('서버 상한만큼 받았으면 일부만이다', () => {
    const many = Array.from({ length: WORK_TREE_MAX }, (_, i) => work(`w${i}`));
    expect(costModel(many).partial).toBe(true);
    expect(costModel(many.slice(1)).partial).toBe(false);
    // 자식도 센다.
    expect(costModel([work('r', { children: many.slice(1) })]).partial).toBe(true);
  });

  it('시킨 글과 모양이 어긋난 행', () => {
    const m = costModel([work('r', { sourceMessageId: 'm9' }), { id: 7 }, 'x', work('q', { sourceMessageId: 3 })]);
    expect(m.roots.map((r) => [r.id, r.sourceMessageId])).toEqual([['r', 'm9'], ['q', null]]);
  });
});

describe('sharePct · tokenLabel', () => {
  it('몫은 스레드 합에 대한 비율이고, 값이 있으면 1% 는 그린다', () => {
    expect(sharePct(54, 100)).toBe(54);
    expect(sharePct(1, 10_000)).toBe(1);
    expect(sharePct(0, 100)).toBe(0);
    expect(sharePct(10, 0)).toBe(0);
    expect(sharePct(200, 100)).toBe(100);
  });

  it('토큰 수는 그 언어의 짧은 수로 적는다', () => {
    expect(tokenLabel(12_560_000, 'ko')).toBe('1,256만');
    expect(tokenLabel(12_560_000, 'en')).toBe('12.6M');
    expect(tokenLabel(950, 'ko')).toBe('950');
  });

  it('자식도 많이 쓴 순서다 — 기록 없는 작업은 받은 순서대로 뒤에 선다', () => {
    const c = (weighted: number) => ({ turns: 1, input: 0, output: 0, cacheRead: 0, cacheWrite: 0, weighted, durationMs: 0 });
    const m = costModel([{ id: 'r', state: 'done', children: [
      { id: 'none1', state: 'done' }, { id: 'small', state: 'done', cost: c(10) },
      { id: 'none2', state: 'open' }, { id: 'big', state: 'done', cost: c(90) },
    ] }]);
    expect(m.roots[0]!.children.map((x) => x.id)).toEqual(['big', 'small', 'none1', 'none2']);
  });
});
