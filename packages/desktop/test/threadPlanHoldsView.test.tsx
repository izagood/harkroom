/** (시험 화면 언어는 en 이다) V7 계획판 단계 줄의 「멈춤?」·「한도 대기」 — 우선순위: 끝 > 막힘 > 한도 대기(시각 전) > 멈춤? > 손볼 곳. */
import { describe, it, expect, afterEach, vi, beforeEach } from 'vitest';
import { render, cleanup, within } from '@testing-library/react';
import type { ThreadPlanView } from '@harkroom/shared';

const loadThreadPlan = vi.fn(async () => {});
vi.mock('../src/state/controller', () => ({ getController: () => ({ loadThreadPlan }) }));
vi.mock('../src/lib/openExternal', () => ({ getExternalOpener: () => ({ open: vi.fn() }) }));
const accounts = { bot: { id: 'bot', handle: 'builder', kind: 'agent' }, me: { id: 'me', handle: 'me', kind: 'human' }, other: { id: 'other', handle: 'pat', kind: 'human' } };
vi.mock('../src/state/communities', () => ({
  useActiveStore: (sel: (s: unknown) => unknown) => sel({ threadPlans: {}, accounts, channelMembers: {}, planFocus: null, me: { id: 'me', kind: 'human', handle: 'owner' } }),
}));

import { PlanBody } from '../src/components/PlanBody';
import rules from './fixtures/planRules.json';

const H = 3_600_000;
const base = rules.cases[0]!.plan;
const at = (ms: number) => new Date(Date.now() + ms).toISOString();
const view = (over: Record<string, unknown> = {}): ThreadPlanView => ({
  ...(base as unknown as ThreadPlanView), rootId: 'r1', channelId: 'c1', rev: 3, updatedAt: new Date().toISOString(), updatedBy: 'bot', flagged: null, ...over,
} as ThreadPlanView);
const row = (id: string) => within(document.querySelector(`[data-node="${id}"]`) as HTMLElement);
const CARD = '11111111-2222-4333-8444-555555555555';

beforeEach(() => {
  Element.prototype.scrollIntoView = vi.fn();
  vi.stubGlobal('requestAnimationFrame', (f: FrameRequestCallback) => { f(0); return 0; });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('계획판 멈춤?·한도 대기', () => {
  it('표시가 없으면(스위치 꺼짐) 줄은 전과 같다', () => {
    render(<PlanBody plan={view()} />);
    expect(document.querySelector('[data-testid="plan-stall"]')).toBeNull();
    expect(document.querySelector('[data-testid="plan-quota"]')).toBeNull();
    expect(document.querySelector('[data-stall]')).toBeNull();
  });

  it('멈춤? — 점선 태그·회차·마지막 진전·멈춤 카드 링크와 줄 띠', () => {
    render(<PlanBody plan={view({ holds: { s2: { stall: { idle: 3, since: at(-2 * H), cardId: CARD } } } })} />);
    const r = row('s2');
    expect(r.getByTestId('plan-stall').textContent).toContain('Stalled?');
    expect(r.getByTestId('plan-stall').className).toContain('border-dashed');
    expect(r.getByTestId('plan-stall-detail').textContent).toContain('no progress ×3');
    expect(r.getByTestId('plan-stall-detail').textContent).toContain('since ');
    expect(r.getByTestId('plan-stall-card')).toBeTruthy();
    expect(r.getByTestId('plan-row').hasAttribute('data-stall')).toBe(true);
    expect(r.queryByTestId('plan-quota')).toBeNull();
  });

  it('한도 대기(시각 전)는 멈춤?을 숨기고 줄 제목에만 적는다', () => {
    render(<PlanBody plan={view({ holds: { s2: { stall: { idle: 4, since: at(-2 * H) }, quotaWait: { wakeAt: at(H), wait: 'key_cap' } } } })} />);
    const r = row('s2');
    expect(r.getByTestId('plan-quota').textContent).toContain('API key daily cap');
    expect(r.getByTestId('plan-quota').getAttribute('data-wait')).toBe('key_cap');
    expect(r.getByTestId('plan-quota-at').textContent).toContain('resumes ');
    expect(r.queryByTestId('plan-stall')).toBeNull();
    expect(r.getByTestId('plan-row').hasAttribute('data-stall')).toBe(false);
    expect(r.getByTestId('plan-row').getAttribute('title')).toContain('×4');
  });

  it('구독 한도 대기 문구', () => {
    render(<PlanBody plan={view({ holds: { s2: { quotaWait: { wakeAt: at(H), wait: 'quota' } } } })} />);
    expect(row('s2').getByTestId('plan-quota').textContent).toContain('Plan limit');
    cleanup();
    render(<PlanBody plan={view({ holds: { s2: { quotaWait: { wakeAt: at(H), wait: 'rate_limit' } } } })} />);
    expect(row('s2').getByTestId('plan-quota').textContent).toContain('Model busy');
  });

  it('시각이 지나면 흐린 「풀림」으로 내려앉고 멈춤?이 다시 선다', () => {
    render(<PlanBody plan={view({ holds: { s2: { stall: { idle: 5, since: at(-3 * H) }, quotaWait: { wakeAt: at(-H), wait: 'quota' } } } })} />);
    const r = row('s2');
    expect(r.getByTestId('plan-quota-past').textContent).toContain('freed at ');
    expect(r.getByTestId('plan-quota-past').className).toContain('border-dotted');
    expect(r.queryByTestId('plan-quota')).toBeNull();
    expect(r.getByTestId('plan-stall')).toBeTruthy();
  });

  it('429 는 시각이 지나도 풀렸다고 하지 않는다 — 다시 시도하는 때일 뿐이다', () => {
    render(<PlanBody plan={view({ holds: { s2: { quotaWait: { wakeAt: at(-H), wait: 'rate_limit' } } } })} />);
    const past = row('s2').getByTestId('plan-quota-past');
    expect(past.textContent).toContain('retry due ');
    expect(past.textContent).not.toContain('freed');
    expect(past.className).toContain('border-dotted');
  });

  it('끝·막힘이 이긴다 — 값이 와도 그리지 않는다', () => {
    const hold = { stall: { idle: 3, since: at(-H) }, quotaWait: { wakeAt: at(H), wait: 'quota' } };
    render(<PlanBody plan={view({ holds: { s1: hold, s3: hold } })} />);
    for (const id of ['s1', 's3']) {
      expect(row(id).queryByTestId('plan-stall')).toBeNull();
      expect(row(id).queryByTestId('plan-quota')).toBeNull();
    }
  });

  it('서버 멈춤이 있으면 손볼 곳 「멈춤」 태그는 빼고, 다른 꼴은 그대로 둔다', () => {
    const since = at(-7 * H);
    const stall = { stall: { idle: 3, since: at(-H) } };
    render(<PlanBody plan={view({ holds: { s2: stall }, undisposed: { s2: { shape: 'idle', since, wokenAt: null } } })} />);
    expect(row('s2').getByTestId('plan-stall')).toBeTruthy();
    expect(row('s2').queryByTestId('plan-attn-toggle')).toBeNull();
    cleanup();
    render(<PlanBody plan={view({ holds: { s2: stall }, undisposed: { s2: { shape: 'review_due', since, wokenAt: null } } })} />);
    expect(row('s2').getByTestId('plan-stall')).toBeTruthy();
    expect(row('s2').getByTestId('plan-attn-toggle').getAttribute('data-shape')).toBe('review_due');
  });
});
