/** s320 N9f — 데스크톱 목록 PlanChip 「· 손볼 곳 n」(서버 단계 처분 판정의 미처분 수). */
import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { PlanChip } from '../src/components/PlanChip';
import { planUndisposedCount } from '../src/lib/threadPlan';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { msg } from './helpers/fakeApi';

afterEach(cleanup);

const P = { done: 1, total: 3, active: 1, blocked: 0, waiting: 0, rev: 4 };

describe('planUndisposedCount', () => {
  it('모르면 0 · 음수·NaN 은 모름 · 단계 수로 자른다', () => {
    expect(planUndisposedCount(null)).toBe(0);
    expect(planUndisposedCount(P)).toBe(0);
    expect(planUndisposedCount({ ...P, undisposed: -1 })).toBe(0);
    expect(planUndisposedCount({ ...P, undisposed: Number.NaN })).toBe(0);
    expect(planUndisposedCount({ ...P, undisposed: '2' } as never)).toBe(0);
    expect(planUndisposedCount({ ...P, undisposed: 2 })).toBe(2);
    expect(planUndisposedCount({ ...P, undisposed: 9 })).toBe(3);
    // 옛 서버의 `stalled` 는 읽지 않는다.
    expect(planUndisposedCount({ ...P, stalled: 2 } as never)).toBe(0);
  });
});

describe('PlanChip 손볼 곳 수', () => {
  it('있으면 경고색 글자로 덧붙이고 칩 색은 그대로', () => {
    render(<PlanChip progress={{ ...P, undisposed: 2 }} />);
    const s = screen.getByTestId('plan-chip-attn');
    expect(s.className).toContain('text-warning');
    expect(s.textContent).toBe('· 2 need attention');
    expect(screen.getByTestId('plan-chip').getAttribute('data-tone')).toBe('active');
  });
  it('모르거나 0 이면 붙이지 않는다', () => {
    const { rerender } = render(<PlanChip progress={P} />);
    expect(screen.queryByTestId('plan-chip-attn')).toBeNull();
    rerender(<PlanChip progress={{ ...P, undisposed: 0 }} />);
    expect(screen.queryByTestId('plan-chip-attn')).toBeNull();
  });
  it('막힘과 같이 있으면 둘 다', () => {
    render(<PlanChip progress={{ ...P, blocked: 1, undisposed: 1 }} />);
    expect(screen.getByTestId('plan-chip-blocked')).toBeTruthy();
    expect(screen.getByTestId('plan-chip-attn')).toBeTruthy();
  });
});

describe('실시간 이벤트가 손볼 곳 수를 지우지 않는다', () => {
  beforeEach(() => {
    useAppStore.getState().reset();
    useAppStore.getState().upsertMessages('c1', [msg('r1', 'c1', 1, 'x', 'u1', { planProgress: { ...P, undisposed: 2 } })]);
  });
  const row = () => useAppStore.getState().messages['c1']![0]!.planProgress;
  it('같은 판이면 앞 수를 지킨다', () => {
    useAppStore.getState().applyThreadPlanProgress('c1', 'r1', { ...P, done: 2 });
    expect(row()).toEqual({ ...P, done: 2, undisposed: 2 });
  });
  it('판이 바뀌면 모르는 채로 둔다', () => {
    useAppStore.getState().applyThreadPlanProgress('c1', 'r1', { ...P, rev: 5 });
    expect(row()?.undisposed).toBeUndefined();
  });
  it('판이 바뀌어도 이벤트가 수를 실었으면 그 수를 쓴다(깜빡이지 않는다)', () => {
    useAppStore.getState().applyThreadPlanProgress('c1', 'r1', { ...P, rev: 5, undisposed: 1 });
    expect(row()).toEqual({ ...P, rev: 5, undisposed: 1 });
  });
  it('새 값에 수가 있으면 그 수를 쓴다 · 지우면 null', () => {
    useAppStore.getState().applyThreadPlanProgress('c1', 'r1', { ...P, undisposed: 0 });
    expect(row()?.undisposed).toBe(0);
    useAppStore.getState().applyThreadPlanProgress('c1', 'r1', null);
    expect(row()).toBeNull();
  });
});
