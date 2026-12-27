import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { readLoopStall, readWakeLoop } from '@harkroom/shared';
import { WakeRow } from '../src/components/WakeRow';
import { LoopFoldRow } from '../src/components/LoopFoldRow';
import { foldLoopWakes, loopFoldSummary } from '../src/lib/loopWake';
import { loopStallText } from '../src/lib/systemText';
import { stampLabel } from '../src/lib/day';
import { usePrefsStore } from '../src/state/prefsStore';
import { nowT } from '../src/i18n/useT';

/**
 * 목적 확인 줄(`meta.wake.loop`) — 서버가 목적을 다시 알리려고 세운 대기 줄. 회차마다 하나씩 서므로 지난 줄은 접는다.
 */
const LONG = '서버가 목적을 다시 알림(회차 3/20) — 목적: harkroom://message/x · 끝났으면 message.report';
const AT = '2026-09-07T06:12:00.000Z';
const row = (id: string, loop: Record<string, unknown> | undefined, extra: Record<string, unknown> = {}, over: Partial<MessageRow> = {}): MessageRow => ({
  id, seq: 10, channelId: 'c', threadRootId: 't', authorId: 'a1', body: LONG,
  kind: 'wake', meta: { kind: 'wake', wake: { wakeAt: AT, ...(loop ? { loop } : {}), ...extra } },
  createdAt: '2026-09-07T06:07:00.000Z', editedAt: null, reactions: [], attachments: [],
  replyCount: null, lastReplyAt: null, participantIds: null, ...over,
} as unknown as MessageRow);
const loop = (round: number, changed = false, workId = 'w1') => ({ workId, round, max: 20, changed });
const slot = (message: MessageRow) => ({ kind: 'message' as const, message });

beforeEach(() => { usePrefsStore.getState().setLocale('ko'); });
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('readWakeLoop · readLoopStall', () => {
  it('모양이 틀리면 null', () => {
    expect(readWakeLoop({ wakeAt: AT, loop: loop(3) })).toEqual(loop(3));
    for (const bad of [{ ...loop(3), round: 0 }, { ...loop(3), round: 21 }, { ...loop(3), round: 1.5 }, { ...loop(3), changed: 'no' }, { ...loop(3), workId: 7 }, { ...loop(3), max: 100000 }]) {
      expect(readWakeLoop({ wakeAt: AT, loop: bad as never })).toBeNull();
    }
    expect(readWakeLoop({ wakeAt: AT })).toBeNull();
    expect(readLoopStall({ loopStall: { workId: 'w', round: 7, idle: 3 } })).toEqual({ workId: 'w', round: 7, idle: 3 });
    expect(readLoopStall({ loopStall: { workId: 'w', round: '7', idle: 3 } })).toBeNull();
    expect(readLoopStall({})).toBeNull();
  });
});

describe('WakeRow — 목적 확인 줄', () => {
  it('회차·다시 부를 시각·꼬리를 적고 긴 서버 문구는 hover 로만 둔다', () => {
    render(<WakeRow message={row('w3', loop(3))} />);
    const el = screen.getByTestId('wake-row');
    expect(el.textContent).toContain('🔁');
    expect(el.textContent).toContain(`목적 확인 3/20 · ${stampLabel(AT, 'ko')} 에 다시 부름`);
    expect(el.textContent).toContain('· 새로 없음');
    expect(el.textContent).not.toContain('message.report');
    expect(el.querySelector('[title]')?.getAttribute('title')).toContain('message.report');
  });

  it('바뀐 회차·뜬 줄·마지막 회차·첫 회차', () => {
    const { unmount } = render(<WakeRow message={row('w4', loop(4, true), { firedAt: AT })} />);
    expect(screen.getByTestId('wake-row').textContent).toContain(`목적 확인 4/20 · ${stampLabel(AT, 'ko')} 에 불림· 바뀐 것 있음`);
    unmount();
    const last = render(<WakeRow message={row('w20', loop(20))} />);
    expect(screen.getByTestId('wake-row').textContent).toContain('· 새로 없음 · 마지막');
    last.unmount();
    render(<WakeRow message={row('w1', loop(1))} />);
    const first = screen.getByTestId('wake-row').textContent ?? '';
    expect(first).toContain('목적 확인 1/20');
    expect(first).not.toContain('새로 없음');
  });

  it('✅ 는 줄 주인이 단 것만 — 기존 문구 그대로', () => {
    render(<WakeRow message={row('w5', loop(5), { firedAt: AT, checkedAt: AT }, { reactions: [{ emoji: '✅', accountIds: ['a1'] }] } as never)} />);
    const el = screen.getByTestId('wake-row').textContent ?? '';
    expect(el).toContain('✅');
    expect(el).toContain(`목적 확인 5/20 · ${stampLabel(AT, 'ko')} 확인 · 새로 없음`);
    expect(el).not.toContain('🔁');
  });

  it('회차 칸이 틀리면 보통 대기 줄로 그린다', () => {
    render(<WakeRow message={row('wx', { ...loop(3), round: 99 })} />);
    const el = screen.getByTestId('wake-row').textContent ?? '';
    expect(el).toContain('🕐');
    expect(el).toContain('message.report');
  });

  it('영어', () => {
    usePrefsStore.getState().setLocale('en');
    render(<WakeRow message={row('w3', loop(3))} />);
    expect(screen.getByTestId('wake-row').textContent).toContain(`Objective check 3/20 · again at ${stampLabel(AT, 'en')}`);
    expect(screen.getByTestId('wake-row').textContent).toContain('· nothing new');
  });
});

describe('foldLoopWakes', () => {
  const fired = (id: string, round: number, changed = false, workId = 'w1', authorId = 'a1') =>
    row(id, loop(round, changed, workId), { firedAt: AT }, { authorId } as never);
  const kinds = (slots: Array<{ kind: string; messages?: MessageRow[] }>) => slots.map((s) => (s.kind === 'loopFold' ? `fold${s.messages!.length}` : s.kind));

  it('지난 줄 2개부터 접고 안 뜬 마지막 줄은 남긴다', () => {
    const out = foldLoopWakes([slot(fired('1', 1)), slot(fired('2', 2)), slot(fired('3', 3, true)), slot(row('4', loop(4), { canceledAt: AT })), slot(row('5', loop(5)))]);
    expect(kinds(out)).toEqual(['fold4', 'message']);
    expect(loopFoldSummary((out[0] as { messages: MessageRow[] }).messages)).toEqual({ count: 4, from: 1, to: 4, max: 20, quiet: 3, changed: 1 });
  });

  it('하나는 접지 않는다 · 사이에 글·다른 작업·다른 작성자가 끼면 끊는다 · 다른 자리는 그대로 둔다', () => {
    expect(kinds(foldLoopWakes([slot(fired('1', 1)), slot(row('5', loop(2)))]))).toEqual(['message', 'message']);
    const talk = { ...fired('m', 1), kind: 'message', meta: {} } as unknown as MessageRow;
    expect(kinds(foldLoopWakes([slot(fired('1', 1)), slot(talk), slot(fired('2', 2))]))).toEqual(['message', 'message', 'message']);
    expect(kinds(foldLoopWakes([slot(fired('1', 1)), slot(fired('2', 1, false, 'w2')), slot(fired('3', 2, false, 'w2'))]))).toEqual(['message', 'fold2']);
    expect(kinds(foldLoopWakes([slot(fired('1', 1)), slot(fired('2', 2, false, 'w1', 'a2'))]))).toEqual(['message', 'message']);
    const progress = { kind: 'progress' as const, messages: [], endedAt: null };
    expect(kinds(foldLoopWakes([slot(fired('1', 1)), progress, slot(fired('2', 2))]))).toEqual(['message', 'progress', 'message']);
    // 보통 예약(회차 칸 없음)은 접지 않는다.
    expect(kinds(foldLoopWakes([slot(row('a', undefined, { firedAt: AT })), slot(row('b', undefined, { firedAt: AT }))]))).toEqual(['message', 'message']);
  });

  it('접힌 줄은 수를 세고 누르면 펼친다', () => {
    render(<LoopFoldRow messages={[fired('1', 1), fired('2', 2), fired('3', 3, true), fired('4', 4)]} />);
    const head = screen.getByTestId('loop-fold-toggle');
    expect(head.textContent).toContain('목적 확인 4번 (1~4/20)');
    expect(head.textContent).toContain('· 새로 없음 3 · 바뀐 것 1');
    expect(head.getAttribute('aria-expanded')).toBe('false');
    // 보이는 글자가 곧 읽히는 이름이다 — aria-label 로 덮지 않는다(LP4 n2).
    expect(head.hasAttribute('aria-label')).toBe(false);
    expect(screen.queryAllByTestId('wake-row')).toHaveLength(0);
    fireEvent.click(head);
    expect(head.getAttribute('aria-expanded')).toBe('true');
    expect(screen.getAllByTestId('wake-row')).toHaveLength(4);
  });
});

describe('loopStallText', () => {
  const card = (meta: Record<string, unknown>) => ({ kind: 'user', authorId: 'a1', meta } as unknown as MessageRow);
  const accounts = { a1: { handle: 'harkroom' } };
  it('표지가 있으면 앱 언어로, 틀리면 null', () => {
    const ko = loopStallText(card({ kind: 'ask', loopStall: { workId: 'w', round: 7, idle: 3 } }), accounts, nowT());
    expect(ko).toBe('⏸ 목적 확인 멈춤\nharkroom 이 목적을 3번 확인했지만 바뀐 것이 없어 다시 부르기를 멈췄습니다(회차 7/20).');
    usePrefsStore.getState().setLocale('en');
    const en = loopStallText(card({ kind: 'ask', loopStall: { workId: 'w', round: 7, idle: 3 } }), accounts, nowT());
    usePrefsStore.getState().setLocale('ko');
    expect(en).toContain('harkroom checked the objective 3 times');
    expect(loopStallText(card({ kind: 'ask', loopStall: { round: 7 } }), accounts, nowT())).toBeNull();
    expect(loopStallText(card({ kind: 'ask' }), accounts, nowT())).toBeNull();
  });
  it('회차 상한 카드(cap)는 「바뀐 것 없음」이 아니라 상한 문장으로', () => {
    expect(readLoopStall({ loopStall: { workId: 'w', round: 20, idle: 1, cap: true } })).toEqual({ workId: 'w', round: 20, idle: 1, cap: true });
    expect(readLoopStall({ loopStall: { workId: 'w', round: 20, idle: 1, cap: 'yes' } })).toEqual({ workId: 'w', round: 20, idle: 1 });
    const ko = loopStallText(card({ kind: 'ask', loopStall: { workId: 'w', round: 20, idle: 1, cap: true } }), accounts, nowT());
    expect(ko).toBe('⏸ 회차 상한 — 다시 부르기 멈춤\n사람의 새 글 없이 harkroom 담당을 20번 다시 불러 회차 상한에 닿았습니다. 진전이 있어도 여기서 멈춥니다.');
    expect(ko).not.toContain('바뀐 것이 없어');
  });
});
