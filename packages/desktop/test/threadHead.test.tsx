/** 스레드 머리의 상태 칩과 「확인할 것」 줄의 막힘 — 계획 단계만 막힌 때와 답글이 없는 때. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { headChip, headExceptions } from '../src/lib/threadHead';
import type { ThreadProgress } from '../src/lib/threadProgress';
import type { DrawerItem } from '../src/lib/threadWork';
import { ThreadExceptions } from '../src/components/ThreadHeader';
import { usePrefsStore } from '../src/state/prefsStore';

const progress = (p: Partial<ThreadProgress> = {}): ThreadProgress => ({
  myTurn: 0, blocked: 0, running: 0, waiting: 0, waitingUnknown: false, stopped: false, doneToday: 0, lastDoneAt: null, lastReplyAt: null, ...p,
});
const chip = (p: Partial<ThreadProgress>, extra: { planBlocked?: number; noReplies?: boolean; elsewhere?: 'stuck' | 'working' | 'waiting' } = {}) =>
  headChip({ progress: progress(p), state: 'done', unsure: false, unfetched: false, planBlocked: 0, noReplies: false, ...extra });
const planItem: DrawerItem = { key: 'plan-blocked', group: 'blocked', actorId: null, title: null, detail: { kind: 'planBlocked', count: 2 }, at: null, messageId: null };
const failItem = { ...planItem, key: 'f', detail: { kind: 'failure' }, messageId: 'm1' } as unknown as DrawerItem;

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('상태 칩', () => {
  it('계획 단계만 막혔으면 도는 일이 먼저고, 도는 일이 없으면 막힘이다', () => {
    expect(chip({ blocked: 2, running: 1 }, { planBlocked: 2 })).toBe('working');
    expect(chip({ blocked: 2 }, { planBlocked: 2 })).toBe('stuck');
    expect(chip({ blocked: 2, running: null }, { planBlocked: 2 })).toBe('stuck');
  });
  it('실패 글로 막힌 것은 도는 일보다 먼저다', () => {
    expect(chip({ blocked: 3, running: 1 }, { planBlocked: 2 })).toBe('stuck');
  });
  it('다른 스레드의 일도 내 차례 → 막힘 → 일하는 중 → 기다림 차례를 따른다', () => {
    expect(chip({ myTurn: 1 }, { elsewhere: 'stuck' })).toBe('my-turn');
    expect(chip({ running: 1 }, { elsewhere: 'stuck' })).toBe('stuck');
    expect(chip({ waiting: 1 }, { elsewhere: 'working' })).toBe('working');
    expect(chip({}, { elsewhere: 'waiting' })).toBe('waiting');
  });
  it('사람이 멈췄으면 「끝남」 대신 「멈춤」 — 도는 일·기다림이 있으면 그쪽이 먼저다', () => {
    expect(chip({ stopped: true })).toBe('stopped');
    expect(chip({ stopped: true, running: 1 })).toBe('working');
    expect(chip({ stopped: true, waiting: 1 })).toBe('waiting');
  });
  it('연결이 끊기면 「멈춤」도 「끝남」처럼 「상태 확인 안 됨」이다', () => {
    const cut = (state: 'done' | 'stopped', unsure: boolean) =>
      headChip({ progress: null, state, unsure, unfetched: false, planBlocked: 0, noReplies: false });
    expect(cut('stopped', true)).toBe('unknown');
    expect(cut('done', true)).toBe('unknown');
    expect(cut('stopped', false)).toBe('stopped');
  });
  it('답글이 없으면 「끝남」을 말하지 않는다 — 도는 일·기다림은 그대로 말한다', () => {
    expect(chip({}, { noReplies: true })).toBeNull();
    expect(chip({ running: 1 }, { noReplies: true })).toBe('working');
    expect(chip({ waiting: 1 }, { noReplies: true })).toBe('waiting');
    expect(chip({})).toBe('done');
    expect(headChip({ progress: null, state: 'done', unsure: false, unfetched: false, planBlocked: 0, noReplies: true })).toBeNull();
  });
});

describe('「막힘 N」', () => {
  it('막힌 것이 계획 단계뿐일 때만 계획을 여는 버튼이 된다', () => {
    const inPlan = headExceptions(progress({ blocked: 2 }), [planItem], () => false);
    expect([inPlan.blockedInPlan, inPlan.firstMessageId]).toEqual([true, null]);
    expect(headExceptions(progress({ blocked: 3 }), [failItem, planItem], () => false).blockedInPlan).toBe(false);
    const onBlocked = vi.fn();
    const props = { value: inPlan, stale: 0, planUndisposed: 0, onDetail: vi.fn(), onPlan: vi.fn() };
    const { rerender } = render(<ThreadExceptions {...props} onBlocked={onBlocked} />);
    // 누를 수 있을 때만 끝에 › 가 선다(읽기 이름에는 없다).
    expect(screen.getByTestId('thread-check-blocked').textContent).toBe('막힘 2›');
    fireEvent.click(screen.getByRole('button', { name: '막힘 2' }));
    expect(onBlocked).toHaveBeenCalledTimes(1);
    rerender(<ThreadExceptions {...props} />);
    expect(screen.queryByRole('button', { name: '막힘 2' })).toBeNull();
    expect(screen.getByTestId('thread-check-blocked').textContent).toBe('막힘 2');
  });
});
