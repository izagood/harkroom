// 서버가 에이전트 이름으로 세운 알림 한 줄(`meta.quietLine`·`meta.stuckResolved`) — 진행 줄이 아니라 본문 한 줄로 선다.
import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { render, screen, cleanup } from '@testing-library/react';
import { isServerLine, readQuietLine, type MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { MessageItem } from '../src/components/MessageItem';
import { groupProgress } from '../src/lib/progressGroup';
import { groupAgentExchanges } from '../src/lib/agentExchange';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc, msg } from './helpers/fakeApi';

const LEAD = '11111111-1111-4111-8111-111111111111';
const BOT = 'a-bot';
const line = (id: string, meta: Record<string, unknown>, over: Partial<MessageRow> = {}): MessageRow =>
  msg(id, 'c1', 5, '⏱ 서버 본문', LEAD, { kind: 'progress', lane: 'work', meta, ...over });
const quiet = (over: Record<string, unknown> = {}) =>
  line('q1', { quietLine: { minutes: 95, hidden: false, agentId: BOT, why: 'turn', last: { text: `<@${LEAD}> \`시험\` 중`, minutes: 35 }, ...over } });
const resolved = line('r1', { stuckResolved: { cardId: 'k1' } });
const prog = (id: string): MessageRow => msg(id, 'c1', 1, '읽는 중', LEAD, { kind: 'progress', lane: 'work' });
const shown = (m: MessageRow, locale: 'ko' | 'en' = 'ko'): string => {
  usePrefsStore.getState().setLocale(locale);
  render(<MessageItem message={m} inThread />);
  const text = screen.getByTestId('server-line').textContent!;
  expect(screen.queryByTestId('progress-row')).toBeNull();
  cleanup();
  return text;
};

beforeEach(() => {
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u-me', 'alice'),
    accounts: { 'u-me': acc('u-me', 'alice'), [LEAD]: acc(LEAD, 'lead', 'agent'), [BOT]: acc(BOT, 'builder', 'agent') },
  });
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('서버 알림 줄', () => {
  it('진행 묶음에 들지 않고, 글쓴이의 도는 진행을 끝내지도 않는다', () => {
    const slots = groupProgress([prog('p1'), quiet(), resolved]);
    expect(slots.map((s) => s.kind)).toEqual(['progress', 'message', 'message']);
    expect(slots[0]!.kind === 'progress' && slots[0]!.endedAt).toBeNull();
    expect(isServerLine(prog('p1'))).toBe(false);
  });

  it('작업 로그 띠로 접히지 않는다', () => {
    const work = (id: string) => msg(id, 'c1', 1, '작업 글', BOT, { lane: 'work' });
    const out = groupAgentExchanges(groupProgress([work('w1'), work('w2'), quiet(), work('w3')]), (id) => id !== 'u-me');
    expect(out.map((s) => s.kind)).toEqual(['exchange', 'message', 'exchange']);
  });

  it('본문만 앱 언어로 그린다', () => {
    expect(shown(quiet())).toBe('⏱ builder · 1시간 35분째 작업 중 · 막힌 곳 없음 · 마지막 진행(35분 전): @lead 시험 중');
    expect(shown(quiet(), 'en')).toBe('⏱ builder · working for 1 hour 35 minutes · nothing is blocked · last update (35 minutes ago): @lead 시험 중');
    expect(shown(quiet({ why: 'ci', last: undefined }))).toBe('⏱ builder · 1시간 35분째 작업 중 · 막힌 곳 없음 · PR의 CI가 도는 중');
    expect(shown(resolved)).toBe('✓ 막힌 곳이 풀렸습니다');
    expect(shown(resolved, 'en')).toBe('✓ No longer blocked');
  });

  it('가린 줄은 실려 온 칸도 그리지 않는다', () => {
    const m = quiet({ hidden: true });
    expect(readQuietLine(m.meta)).toEqual({ minutes: 95, hidden: true });
    expect(shown(m)).toBe('⏱ 1시간 35분째 작업 중 · 막힌 곳 없음 · 다른 채널에서 하는 일이라 내용은 싣지 않았습니다');
  });

  it('표지를 못 읽거나 모르는 담당이면 서버 본문이다', () => {
    expect(shown(quiet({ minutes: '95' }))).toBe('⏱ 서버 본문');
    expect(shown(quiet({ agentId: 'gone' }))).toBe('⏱ 서버 본문');
  });
});
