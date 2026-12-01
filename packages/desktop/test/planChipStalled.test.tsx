/** s215 N14f — 데스크톱 목록 PlanChip 「· 멈춤? n」(모바일 s73 P4d 와 같은 규칙). */
import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { PlanChip } from '../src/components/PlanChip';
import { planStalledCount } from '../src/lib/threadPlan';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { msg } from './helpers/fakeApi';

afterEach(cleanup);

const P = { done: 1, total: 3, active: 1, blocked: 0, waiting: 0, rev: 4 };

describe('planStalledCount', () => {
  it('모르면 0 · 음수·NaN 은 모름 · 단계 수로 자른다', () => {
    expect(planStalledCount(null)).toBe(0);
    expect(planStalledCount(P)).toBe(0);
    expect(planStalledCount({ ...P, stalled: -1 })).toBe(0);
    expect(planStalledCount({ ...P, stalled: Number.NaN })).toBe(0);
    expect(planStalledCount({ ...P, stalled: '2' } as never)).toBe(0);
    expect(planStalledCount({ ...P, stalled: 2 })).toBe(2);
    expect(planStalledCount({ ...P, stalled: 9 })).toBe(3);
  });
});

describe('PlanChip 멈춤 수', () => {
  it('멈춤이 있으면 노란 글자로 덧붙이고 칩 색은 그대로', () => {
    render(<PlanChip progress={{ ...P, stalled: 2 }} />);
    const s = screen.getByTestId('plan-chip-stalled');
    expect(s.className).toContain('text-warning');
    expect(s.textContent).toMatch(/2/);
    expect(screen.getByTestId('plan-chip').getAttribute('data-tone')).toBe('active');
  });
  it('모르거나 0 이면 붙이지 않는다', () => {
    const { rerender } = render(<PlanChip progress={P} />);
    expect(screen.queryByTestId('plan-chip-stalled')).toBeNull();
    rerender(<PlanChip progress={{ ...P, stalled: 0 }} />);
    expect(screen.queryByTestId('plan-chip-stalled')).toBeNull();
  });
  it('막힘과 멈춤이 같이 있으면 둘 다', () => {
    render(<PlanChip progress={{ ...P, blocked: 1, stalled: 1 }} />);
    expect(screen.getByTestId('plan-chip-blocked')).toBeTruthy();
    expect(screen.getByTestId('plan-chip-stalled')).toBeTruthy();
  });
});

describe('실시간 이벤트가 멈춤 수를 지우지 않는다', () => {
  beforeEach(() => {
    useAppStore.getState().reset();
    useAppStore.getState().upsertMessages('c1', [msg('r1', 'c1', 1, 'x', 'u1', { planProgress: { ...P, stalled: 2 } })]);
  });
  const row = () => useAppStore.getState().messages['c1']![0]!.planProgress;
  it('같은 판이면 앞 수를 지킨다', () => {
    useAppStore.getState().applyThreadPlanProgress('c1', 'r1', { ...P, done: 2 });
    expect(row()).toEqual({ ...P, done: 2, stalled: 2 });
  });
  it('판이 바뀌면 모르는 채로 둔다', () => {
    useAppStore.getState().applyThreadPlanProgress('c1', 'r1', { ...P, rev: 5 });
    expect(row()?.stalled).toBeUndefined();
  });
  it('새 값에 수가 있으면 그 수를 쓴다 · 지우면 null', () => {
    useAppStore.getState().applyThreadPlanProgress('c1', 'r1', { ...P, stalled: 0 });
    expect(row()?.stalled).toBe(0);
    useAppStore.getState().applyThreadPlanProgress('c1', 'r1', null);
    expect(row()).toBeNull();
  });
});
