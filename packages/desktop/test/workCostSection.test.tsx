// V9b — 작업 서랍 맨 아래 「작업별 비용」 칸.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { WorkCostSection } from '../src/components/WorkCostSection';
import { costModel } from '../src/lib/workCost';
import { acc } from './helpers/fakeApi';

const cost = (weighted: number, turns = 1, durationMs = 60_000) => ({
  turns, input: 30_000, output: 210_000, cacheRead: 31_000_000, cacheWrite: 2_100_000, weighted, durationMs,
});
const work = (id: string, over: Record<string, unknown> = {}) => ({ id, state: 'done', title: id, assigneeId: 'a1', children: [], ...over });

const TREE = [
  work('side', { title: 'Side check', cost: cost(2_320_000, 5, 42 * 60_000), treeCost: cost(2_320_000, 5, 42 * 60_000) }),
  work('main', {
    title: 'Main task', state: 'waiting', cost: cost(1_530_000, 6, 41 * 60_000), treeCost: cost(10_240_000, 21, 209 * 60_000),
    children: [
      work('fix', { title: 'Fix PR', cost: cost(6_810_000, 9, 132 * 60_000), sourceMessageId: 'm-fix',
        children: [work('review', { title: 'Review', cost: cost(850_000, 2, 14 * 60_000) })] }),
      work('deploy', { title: 'Deploy', state: 'running', cost: cost(1_050_000, 4, 22 * 60_000) }),
      work('mock', { title: 'Mockup', state: 'running' }),
      work('old', { title: 'Old run' }),
    ],
  }),
];

const open = vi.fn();
beforeEach(() => {
  open.mockClear();
  useAppStore.getState().reset();
  useAppStore.getState().set({ accounts: { a1: acc('a1', 'worker', 'agent') } });
});
afterEach(cleanup);

const show = (works: unknown) => render(<WorkCostSection model={costModel(works)} unreadable={false} onOpenMessage={open} />);

describe('WorkCostSection', () => {
  it('접으면 스레드 합계 한 줄이다 — 환산 토큰과 턴 수, 턴 시간의 합', () => {
    show(TREE);
    expect(screen.getByTestId('work-cost-total').textContent).toBe('12.6M');
    const head = screen.getByTestId('work-cost-toggle');
    expect(head.getAttribute('aria-expanded')).toBe('false');
    expect(head.textContent).toContain('26 turns');
    expect(head.textContent).toContain('turn time total');
    expect(screen.queryByTestId('work-cost-root')).toBeNull();
  });

  it('펼치면 많이 쓴 뿌리가 위이고, 맨 위 나무만 펼쳐져 있다', () => {
    show(TREE);
    fireEvent.click(screen.getByTestId('work-cost-toggle'));
    const root = screen.getByTestId('work-cost-root');
    expect(root.textContent).toContain('Main task');
    expect(root.getAttribute('aria-expanded')).toBe('true');
    // 기록 없는 작업이 있으면 모자람을 밝힌다.
    expect(root.textContent).toContain('Sum of 4 of 6');
    // 좁아도 「N개 중 M개 합」과 상태는 줄지 않는다 — 이름만 줄인다.
    const part = within(root).getByTestId('work-cost-part-of');
    expect(part.className).toContain('shrink-0');
    expect(within(root).getByTestId('work-cost-root-meta').querySelector('.truncate')!.textContent).toBe('worker');
    const rows = screen.getAllByTestId('work-cost-row');
    expect(rows.map((r) => r.getAttribute('data-depth'))).toEqual(['1', '1', '2', '1', '1', '1', '0']);
    // 뿌리 자신의 몫은 따로 한 줄이다.
    expect(rows[0]!.textContent).toContain('This task only');
    fireEvent.click(root);
    expect(screen.getAllByTestId('work-cost-row')).toHaveLength(1);
  });

  it('도는 중이면 「지금까지」, 값이 없으면 0 이 아니라 점선 칸이다', () => {
    show(TREE);
    fireEvent.click(screen.getByTestId('work-cost-toggle'));
    const rows = screen.getAllByTestId('work-cost-row');
    const deploy = rows.find((r) => r.textContent?.includes('Deploy'))!;
    expect(within(deploy).getByTestId('work-cost-value').textContent).toBe('1.1M so far');
    const mock = rows.find((r) => r.textContent?.includes('Mockup'))!;
    expect(within(mock).getByTestId('work-cost-none').textContent).toBe('No record yet');
    expect(within(mock).getByTestId('work-cost-bar-none')).toBeTruthy();
    expect(mock.textContent).not.toMatch(/\b0\b/);
    const old = rows.find((r) => r.textContent?.includes('Old run'))!;
    expect(within(old).getByTestId('work-cost-none').textContent).toBe('No record');
    // 값이 없는 줄은 누를 것이 없다.
    expect(mock.tagName).toBe('DIV');
  });

  it('상태는 색이 아니라 기호와 글자로 말한다', () => {
    show(TREE);
    fireEvent.click(screen.getByTestId('work-cost-toggle'));
    const rows = screen.getAllByTestId('work-cost-row');
    expect(rows.find((r) => r.textContent?.includes('Fix PR'))!.textContent).toContain('✓ Done');
    expect(rows.find((r) => r.textContent?.includes('Deploy'))!.textContent).toContain('● Running');
  });

  it('막대는 스레드 합에서 차지하는 몫이다', () => {
    show(TREE);
    fireEvent.click(screen.getByTestId('work-cost-toggle'));
    const fix = screen.getAllByTestId('work-cost-row').find((r) => r.textContent?.includes('Fix PR'))!;
    expect((within(fix).getByTestId('work-cost-bar') as HTMLElement).style.width).toBe('54%');
  });

  it('작업을 누르면 토큰 내역이 열리고, 시킨 글로 갈 수 있다', () => {
    show(TREE);
    fireEvent.click(screen.getByTestId('work-cost-toggle'));
    const fix = screen.getAllByTestId('work-cost-row').find((r) => r.textContent?.includes('Fix PR'))!;
    fireEvent.click(fix);
    const detail = screen.getByTestId('work-cost-detail');
    expect(detail.textContent).toContain('Output210K');
    expect(detail.textContent).toContain('Cache read31M');
    expect(detail.textContent).toContain('Weighted tokens6.8M');
    expect(detail.textContent).toContain('Not a price');
    fireEvent.click(screen.getByTestId('work-cost-source'));
    expect(open).toHaveBeenCalledWith('m-fix');
    fireEvent.click(fix);
    expect(screen.queryByTestId('work-cost-detail')).toBeNull();
  });

  it('턴 시간의 합을 「걸린 시간」으로 적지 않는다', () => {
    show(TREE);
    fireEvent.click(screen.getByTestId('work-cost-toggle'));
    expect(screen.getByTestId('work-cost').textContent).not.toMatch(/took|elapsed|duration/i);
  });

  it('뿌리는 다섯까지 보이고 나머지는 「더 보기」로 접는다', () => {
    show(Array.from({ length: 8 }, (_, i) => work(`w${i}`, { cost: cost(1_000 * (i + 1)), treeCost: cost(1_000 * (i + 1)) })));
    fireEvent.click(screen.getByTestId('work-cost-toggle'));
    expect(screen.getAllByTestId('work-cost-row')).toHaveLength(5);
    expect(screen.getAllByTestId('work-cost-row')[0]!.textContent).toContain('w7');
    fireEvent.click(screen.getByTestId('work-cost-more'));
    expect(screen.getAllByTestId('work-cost-row')).toHaveLength(8);
    expect(screen.queryByTestId('work-cost-more')).toBeNull();
  });

  it('서버 상한만큼 받았으면 합계 옆에 「일부만」을 적는다', () => {
    show(Array.from({ length: 500 }, (_, i) => work(`w${i}`, i === 0 ? { cost: cost(5_000), treeCost: cost(5_000) } : {})));
    expect(screen.getByTestId('work-cost-partial').textContent).toBe('Partial');
    cleanup();
    show(TREE);
    expect(screen.queryByTestId('work-cost-partial')).toBeNull();
  });

  it('기록이 하나도 없으면 합계 자리도 점선 칸이고, 작업이 없으면 칸 자체가 없다', () => {
    show([work('a', { state: 'running' })]);
    expect(screen.getByTestId('work-cost-total-none').textContent).toBe('No record yet');
    cleanup();
    show([]);
    expect(screen.queryByTestId('work-cost')).toBeNull();
  });

  it('못 읽었으면 한 줄로 말한다', () => {
    render(<WorkCostSection model={null} unreadable onOpenMessage={open} />);
    expect(screen.getByTestId('work-cost-unreadable')).toBeTruthy();
    cleanup();
    render(<WorkCostSection model={null} unreadable={false} onOpenMessage={open} />);
    expect(screen.queryByTestId('work-cost-unreadable')).toBeNull();
  });
});
