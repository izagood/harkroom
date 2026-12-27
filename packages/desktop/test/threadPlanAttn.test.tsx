/** s320 N9f 계획판 「손볼 곳」 — 서버 처분 판정 표시: 머리 글·칩(0 이면 없음)·꼴 꼬리표 6개·근거 상자(✓/–)·실선. */
import { describe, it, expect, afterEach, vi, beforeEach } from 'vitest';
import { render, screen, cleanup, fireEvent, within } from '@testing-library/react';
import { PLAN_UNDISPOSED_SHAPES } from '@harkroom/shared';
import type { ThreadPlanUndisposed, ThreadPlanView } from '@harkroom/shared';

const loadThreadPlan = vi.fn(async () => {});
vi.mock('../src/state/controller', () => ({ getController: () => ({ loadThreadPlan }) }));
vi.mock('../src/lib/openExternal', () => ({ getExternalOpener: () => ({ open: vi.fn() }) }));
let accounts: Record<string, { id: string; handle: string; kind: string }> = {};
vi.mock('../src/state/communities', () => ({
  useActiveStore: (sel: (s: unknown) => unknown) => sel({ threadPlans: {}, accounts, channelMembers: {}, planFocus: null, me: { id: 'me', kind: 'human', handle: 'owner' } }),
}));

import { PlanBody } from '../src/components/PlanBody';
import { planUndisposedIds, quietSpanLabel, stallClockLabel } from '../src/lib/threadPlan';
import { ko } from '../src/i18n/ko';
import { en } from '../src/i18n/en';
import rules from './fixtures/planRules.json';

const H = 3_600_000;
const base = rules.cases[0]!.plan;
const ago = (ms: number) => new Date(Date.now() - ms).toISOString();
const mark = (over: Partial<ThreadPlanUndisposed> = {}): ThreadPlanUndisposed => ({ shape: 'idle', since: ago(7 * H), wokenAt: null, ...over });
const view = (over: Record<string, unknown> = {}): ThreadPlanView => ({
  ...(base as unknown as ThreadPlanView), rootId: 'r1', channelId: 'c1', rev: 3, updatedAt: new Date().toISOString(), updatedBy: 'bot', flagged: null, ...over,
} as ThreadPlanView);
const withManager = (p: ThreadPlanView, managerId: string): ThreadPlanView => ({ ...p, doc: { ...p.doc, managerId } });
const row = (id: string) => document.querySelector(`[data-node="${id}"]`) as HTMLElement;

beforeEach(() => {
  loadThreadPlan.mockClear();
  accounts = { bot: { id: 'bot', handle: 'builder', kind: 'agent' }, lead: { id: 'lead', handle: 'lead', kind: 'agent' }, other: { id: 'other', handle: 'pat', kind: 'human' }, me: { id: 'me', handle: 'me', kind: 'human' } };
  Element.prototype.scrollIntoView = vi.fn();
  vi.stubGlobal('requestAnimationFrame', (f: FrameRequestCallback) => { f(0); return 0; });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.useRealTimers(); });

describe('손볼 곳 판정', () => {
  it('서버가 표시한 줄을 문서 순서로 — 끝난 줄·모르는 단계·모르는 꼴·못 읽는 시각은 뺀다', () => {
    const undisposed = {
      s3: mark({ shape: 'blocked_no_reason' }), // 막힘 줄도 선다(까닭 없음)
      s2: mark(), // 진행
      s5: mark({ shape: 'human_no_card' }), // 내 차례
      s1: mark(), // 끝
      zz: mark(),
    };
    expect(planUndisposedIds(view({ undisposed }), 'me')).toEqual(['s2', 's3', 's5']);
    expect(planUndisposedIds(view({ undisposed: { s2: mark({ since: 'nope' }) } }), 'me')).toEqual([]);
    expect(planUndisposedIds(view({ undisposed: { s2: mark({ shape: 'later_shape' as never }) } }), 'me')).toEqual([]);
    expect(planUndisposedIds(view(), 'me')).toEqual([]);
    expect(planUndisposedIds(view({ undisposed: { constructor: mark() } }), 'me')).toEqual([]);
    // 옛 서버의 `stalled` 는 읽지 않는다.
    expect(planUndisposedIds(view({ stalled: { s2: { since: ago(H), wokenAt: null } } }), 'me')).toEqual([]);
  });

  it('길이는 가장 큰 단위 하나, 시각은 날이 다르면 날짜를 붙인다', () => {
    const now = new Date(2026, 10, 25, 17, 2).getTime();
    expect(quietSpanLabel(now - 7 * H - 5 * 60_000, now, 'ko')).toBe('7시간');
    expect(quietSpanLabel(now - 30 * H, now, 'en')).toBe('1 day');
    expect(stallClockLabel(new Date(2026, 10, 25, 11, 2).getTime(), now, 'en')).toBe('11:02');
    expect(stallClockLabel(new Date(2026, 10, 24, 16, 40).getTime(), now, 'en')).toBe('11/24, 16:40');
  });

  it('꼴 6개마다 꼬리표·제목·고치는 법 문구가 ko·en 에 다 있다', () => {
    for (const shape of PLAN_UNDISPOSED_SHAPES) {
      for (const dict of [ko, en] as unknown as Record<string, unknown>[]) {
        for (const k of ['tag', 'title', 'fix']) expect(dict[`plan.dispose.${k}.${shape}`], `${k}.${shape}`).toBeTruthy();
      }
    }
  });
});

describe('손볼 곳 화면', () => {
  it('미처분이 없으면 머리 글·칩·꼬리표가 모두 없다', () => {
    render(<PlanBody plan={view()} />);
    expect(screen.queryByTestId('plan-head-attn')).toBeNull();
    expect(screen.queryByTestId('plan-chip-attn')).toBeNull();
    expect(screen.queryByTestId('plan-attn-toggle')).toBeNull();
  });

  it('머리 글·칩·꼴 꼬리표가 서고, 단계 표지와 줄 바탕은 그대로다 — 경고색 실선', () => {
    render(<PlanBody plan={view({ undisposed: { s2: mark(), s3: mark({ shape: 'blocked_no_reason', since: ago(9 * H) }) } })} />);
    expect(screen.getByTestId('plan-head-attn').textContent).toBe(' · 2 need attention');
    expect(screen.getByTestId('plan-chip-attn').textContent).toContain('Needs attention 2');
    const r = row('s2');
    expect(r.getAttribute('data-kind')).toBe('active');
    expect(within(r).getByTestId('plan-mark').getAttribute('data-kind')).toBe('active');
    expect(r.className).not.toContain('bg-danger-surface');
    expect(within(r).getByTestId('plan-attn-toggle').textContent).toContain('Idle');
    expect(within(r).getByTestId('plan-attn-toggle').getAttribute('data-shape')).toBe('idle');
    expect(within(r).getByTestId('plan-attn-since').textContent).toBe('for 7 hours');
    // 막힘 줄에는 막힘 표지가 그대로 있고 꼬리표가 얹힌다.
    expect(row('s3').getAttribute('data-kind')).toBe('blocked');
    expect(within(row('s3')).getByTestId('plan-attn-toggle').textContent).toContain('No reason');
    for (const el of [screen.getByTestId('plan-chip-attn'), ...screen.getAllByTestId('plan-attn-toggle')]) {
      expect(el.className).toContain('border-warning-border');
      expect(el.className).not.toContain('border-dashed');
      expect(el.className).not.toMatch(/state-stuck|danger/);
    }
  });

  it('칩을 누르면 손볼 단계를 차례로 간다', () => {
    render(<PlanBody plan={view({ undisposed: { s2: mark(), s5: mark({ shape: 'human_no_card', since: ago(30 * H) }) } })} />);
    const chip = screen.getByTestId('plan-chip-attn');
    fireEvent.click(chip);
    expect(screen.getByTestId('plan-chip-attn-cycle').textContent).toContain('1/2');
    expect(row('s2').className).toContain('ring-accent');
    fireEvent.click(chip);
    expect(screen.getByTestId('plan-chip-attn-cycle').textContent).toContain('2/2');
    expect(row('s5').className).toContain('ring-accent');
  });

  it('꼬리표를 누르면 상자가 펴진다 — 근거는 있음/없음만, 깨움 줄은 깨운 때가 있고 관리자가 에이전트일 때만', () => {
    const undisposed = { s2: mark({ wokenAt: ago(H), signals: { delegation: false, turn: false, card: true, watch: false, dep: false } }) };
    const { unmount } = render(<PlanBody plan={withManager(view({ undisposed }), 'lead')} />);
    fireEvent.click(screen.getByTestId('plan-attn-toggle'));
    expect(screen.getByTestId('plan-attn-toggle').getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByTestId('plan-attn-title').textContent).toBe('Active but nothing is running');
    // 있는 근거는 한 줄씩, 없는 근거는 한 줄로 묶는다.
    const sig = screen.getAllByTestId('plan-attn-signal');
    expect(sig.map((el) => el.getAttribute('data-signal'))).toEqual(['card']);
    expect(sig[0]!.textContent).toBe('✓ Open card on this step: yes');
    const none = screen.getAllByTestId('plan-attn-none');
    expect(none.length).toBe(1);
    expect(none[0]!.getAttribute('data-signals')).toBe('delegation turn watch dep');
    expect(none[0]!.textContent).toBe('– None: delegation · turn · PR watch · earlier step');
    expect(none[0]!.querySelectorAll('span.whitespace-nowrap').length).toBe(4);
    // 근거 줄에는 링크·버튼이 없다.
    expect(screen.getByTestId('plan-attn').querySelectorAll('a, button').length).toBe(0);
    expect(screen.getByTestId('plan-attn').className).not.toContain('border-dashed');
    expect(screen.getByTestId('plan-attn-woke').textContent).toContain('@lead');
    expect(screen.getByTestId('plan-attn-fix').textContent).toContain('Call the assignee again');
    fireEvent.click(screen.getByTestId('plan-attn-toggle'));
    expect(screen.queryByTestId('plan-attn')).toBeNull();
    unmount();

    for (const p of [
      view({ undisposed }), // 관리자 없음
      withManager(view({ undisposed }), 'other'), // 관리자가 사람
      withManager(view({ undisposed: { s2: mark() } }), 'lead'), // 아직 안 깨움 · 근거 없음(옛 스냅숏)
    ]) {
      const r = render(<PlanBody plan={p} />);
      fireEvent.click(screen.getByTestId('plan-attn-toggle'));
      expect(screen.getByTestId('plan-attn')).toBeTruthy();
      expect(screen.queryByTestId('plan-attn-woke')).toBeNull();
      r.unmount();
    }
  });

  it('다시 볼 때 지남은 그 시각을 제목에 적는다 — 시각이 없으면 시각 없는 제목', () => {
    const { unmount } = render(<PlanBody plan={view({ undisposed: { s2: mark({ shape: 'review_due', reviewAt: ago(2 * H) }) } })} />);
    fireEvent.click(screen.getByTestId('plan-attn-toggle'));
    expect(screen.getByTestId('plan-attn-title').textContent).toMatch(/^Review due — was to be revisited at /);
    unmount();
    render(<PlanBody plan={view({ undisposed: { s2: mark({ shape: 'review_due' }) } })} />);
    fireEvent.click(screen.getByTestId('plan-attn-toggle'));
    expect(screen.getByTestId('plan-attn-title').textContent).toBe('The review time has passed');
  });

  it('막힘 줄의 꼬리표는 「막힌 까닭」 상자와 따로 열린다', () => {
    render(<PlanBody plan={view({ undisposed: { s3: mark({ shape: 'blocked_no_reason' }) } })} />);
    fireEvent.click(within(row('s3')).getByTestId('plan-attn-toggle'));
    expect(screen.getByTestId('plan-attn')).toBeTruthy();
    expect(screen.getByTestId('plan-attn-title').textContent).toBe('Blocked without a reason');
  });

  it('표시는 판 번호 없이 바뀌므로 본문이 설 때 한 번, 서 있는 동안 가끔 다시 받는다', () => {
    vi.useFakeTimers();
    const { unmount } = render(<PlanBody plan={view()} />);
    expect(loadThreadPlan).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(5 * 60_000);
    expect(loadThreadPlan).toHaveBeenCalledTimes(2);
    unmount();
    vi.advanceTimersByTime(30 * 60_000);
    expect(loadThreadPlan).toHaveBeenCalledTimes(2);
  });
});
