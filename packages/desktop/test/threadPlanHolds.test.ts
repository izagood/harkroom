/** V7 계획판 단계의 「멈춤?」·「한도 대기」 표시와 멈춤 카드 까닭 — 서버 값 읽기(모양이 틀린 것은 버린다). */
import { describe, it, expect } from 'vitest';
import { readLoopStall, readPlanHold } from '@harkroom/shared';
import type { ThreadPlanView } from '@harkroom/shared';
import { planHolds } from '../src/lib/threadPlan';
import rules from './fixtures/planRules.json';

const base = rules.cases[0]!.plan as unknown as ThreadPlanView;
const view = (holds: unknown): ThreadPlanView => ({
  ...base, rootId: 'r1', channelId: 'c1', rev: 3, updatedAt: '2026-01-01T00:00:00.000Z', updatedBy: 'bot', flagged: null, holds,
} as ThreadPlanView);
const AT = '2026-01-01T03:00:00.000Z';
const CARD = '11111111-2222-4333-8444-555555555555';

describe('readPlanHold', () => {
  it('두 칸을 읽고, 모양이 틀린 칸만 버린다', () => {
    expect(readPlanHold({ stall: { idle: 2, since: AT, cardId: CARD }, quotaWait: { wakeAt: AT, wait: 'key_cap' } }))
      .toEqual({ stall: { idle: 2, since: AT, cardId: CARD }, quotaWait: { wakeAt: AT, wait: 'key_cap' } });
    expect(readPlanHold({ stall: { idle: 1, since: AT } })).toEqual({ stall: { idle: 1, since: AT } });
    // 회차 0·못 읽는 시각·모르는 갈래는 그 칸만 버린다.
    expect(readPlanHold({ stall: { idle: 0, since: AT }, quotaWait: { wakeAt: AT, wait: 'quota' } })).toEqual({ quotaWait: { wakeAt: AT, wait: 'quota' } });
    expect(readPlanHold({ stall: { idle: 2, since: 'nope' } })).toBeNull();
    expect(readPlanHold({ quotaWait: { wakeAt: AT, wait: 'other' } })).toBeNull();
    expect(readPlanHold({ quotaWait: { wakeAt: 'nope', wait: 'quota' } })).toBeNull();
    for (const bad of [null, undefined, 'x', 3, {}, []]) expect(readPlanHold(bad)).toBeNull();
  });
});

describe('planHolds', () => {
  it('끝나지 않은 단계의 표시만 — 끝난 줄·모르는 단계·틀린 모양은 뺀다', () => {
    const done = base.doc.steps.find((s) => s.state === 'done')!;
    const open = base.doc.steps.find((s) => s.state !== 'done')!;
    const holds = planHolds(view({
      [open.id]: { stall: { idle: 3, since: AT } },
      [done.id]: { stall: { idle: 3, since: AT } },
      s999: { stall: { idle: 3, since: AT } },
    }), 'me');
    expect([...holds.keys()]).toEqual([open.id]);
    expect(holds.get(open.id)).toEqual({ stall: { idle: 3, since: AT } });
    expect(planHolds(view({ [open.id]: { stall: { idle: 'x' } } }), 'me').size).toBe(0);
  });

  it('키가 없으면(스위치 꺼짐·옛 서버) 빈 맵', () => {
    expect(planHolds(view(undefined), 'me').size).toBe(0);
  });
});

describe('readLoopStall 까닭', () => {
  const mark = (over: Record<string, unknown>) => ({ loopStall: { workId: 'w1', round: 3, idle: 2, ...over } });
  it('까닭과 마지막 진전 시각을 읽는다 — 없으면 전과 같은 표지', () => {
    expect(readLoopStall(mark({}))).toEqual({ workId: 'w1', round: 3, idle: 2 });
    expect(readLoopStall(mark({ reason: 'no_progress', since: AT }))).toEqual({ workId: 'w1', round: 3, idle: 2, reason: 'no_progress', since: AT });
    expect(readLoopStall(mark({ reason: 'no_progress_told' }))).toEqual({ workId: 'w1', round: 3, idle: 2, reason: 'no_progress_told' });
  });
  it('모르는 까닭·못 읽는 시각은 버리고 카드는 그대로 읽는다', () => {
    expect(readLoopStall(mark({ reason: 'other', since: 'nope' }))).toEqual({ workId: 'w1', round: 3, idle: 2 });
    expect(readLoopStall(mark({ reason: 7, since: 7 }))).toEqual({ workId: 'w1', round: 3, idle: 2 });
  });
});
