/** 채널 목록이 말하는 상태 — 다른 스레드에 일이 남았으면 스레드 머리의 칩과 같은 말을 하고 「끝남」이라 하지 않는다. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import type { ThreadStatusReaction } from '@harkroom/shared';
import { ChannelPane } from '../src/components/ChannelPane';
import { statusSentence, statusWithElsewhere } from '../src/components/Reactions';
import { translator } from '../src/i18n';
import { threadTitle } from '../src/lib/agentTurns';
import { headChip } from '../src/lib/threadHead';
import { overriddenBy, readElsewhereStates, type ElsewhereState } from '../src/lib/elsewhereWork';
import { useActiveStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc, chan, msg, scheduledApiStub } from './helpers/fakeApi';

const BOT = '00000000-0000-4000-8000-0000000000a1';
const st = (status: ThreadStatusReaction['status'], emoji: string, reason: string | null = null): ThreadStatusReaction =>
  ({ status, emoji, accountId: BOT, reason, updatedAt: '2026-12-28T00:00:00Z' });
const facts = { replyCount: 1, openAskHumanCount: 0, openAskAccountIds: [], failureCount: 0, lastKind: 'user' as const, lastAuthorId: BOT };

const show = (channelElsewhere: () => Promise<unknown>, row: Record<string, unknown> = {}) => {
  const ask = vi.fn(channelElsewhere);
  setController({ api: { ...scheduledApiStub(), channelElsewhere: ask }, openThread: vi.fn(), loadOlder: vi.fn(async () => undefined) } as unknown as Controller);
  useActiveStore.getState().set({
    me: acc('u1', 'me'), accounts: { u1: acc('u1', 'me'), [BOT]: acc(BOT, 'builder', 'agent') },
    channels: [chan('c1', 'general')], activeChannelId: 'c1', connected: true,
    messages: { c1: [msg('m1', 'c1', 1, 'ask', 'u1', { ...facts, statusReaction: st('done', '✅'), reactions: [{ emoji: '✅', accountIds: [BOT] }], ...row })] },
  });
  render(<ChannelPane />);
  return ask;
};
const said = () => screen.getByTestId('reply-summary-count').closest('button')!.getAttribute('aria-label')!;

beforeEach(() => { usePrefsStore.getState().setLocale('ko'); useActiveStore.getState().reset(); });
afterEach(() => { cleanup(); localStorage.clear(); setController(null); });

describe('채널 목록의 스레드 상태', () => {
  it.each([['stuck', '🚨', '막힘'], ['working', '💬', '일하는 중'], ['waiting', '⏳', '기다림']])('다른 스레드의 일이 %s 이면 「끝남」 대신 그 상태를 말한다', async (state, emoji, word) => {
    const ask = show(async () => ({ threads: { m1: state } }));
    const chip = await screen.findByTestId(`reaction-${emoji}`);
    expect(chip.textContent).toBe(`${emoji}${word}`);
    expect(ask).toHaveBeenCalledWith('c1');
    expect(screen.queryByTestId('reaction-✅')).toBeNull();
    expect(said()).toContain(word);
    expect(said()).not.toContain('끝남');
  });

  it('상태 칩이 아직 없는 줄의 배지도 같다', async () => {
    show(async () => ({ threads: { m1: 'waiting' } }), { statusReaction: null, reactions: [] });
    await waitFor(() => expect(screen.getByTestId('thread-state').dataset.state).toBe('waiting'));
  });

  it('남은 일이 없는 스레드·꺼진 서버(404)·못 읽은 때는 그대로다', async () => {
    for (const answer of [async () => ({ threads: { other: 'stuck' } }), async () => { throw Object.assign(new Error('x'), { status: 404 }); }, async () => { throw new Error('x'); }]) {
      const ask = show(answer);
      await waitFor(() => expect(ask).toHaveBeenCalled());
      expect(screen.getByTestId('reaction-✅').textContent).toBe('✅끝남');
      cleanup();
    }
  });

  it('다른 사람이 단 ✅ 는 남는다', async () => {
    show(async () => ({ threads: { m1: 'waiting' } }), { reactions: [{ emoji: '✅', accountIds: [BOT, 'u1'] }] });
    await screen.findByTestId('reaction-⏳');
    expect(screen.getByTestId('reaction-✅').textContent).toBe('✅1');
  });
});

describe('상태를 얹는 규칙', () => {
  it('스레드 머리의 칩과 같은 차례다', () => {
    const none = { myTurn: 0, blocked: 0, running: 0, waiting: 0, waitingUnknown: false, stopped: false };
    const own = {
      'my-turn': { myTurn: 1 }, stuck: { blocked: 1 }, running: { running: 1 }, waiting: { waiting: 1 }, done: {}, stopped: { stopped: true },
    } as const;
    for (const [state, p] of Object.entries(own)) for (const elsewhere of ['stuck', 'working', 'waiting'] as ElsewhereState[]) {
      const head = headChip({ progress: { ...none, ...p } as never, state: 'done', unsure: false, unfetched: false, planBlocked: 0, noReplies: false, elsewhere });
      const list = overriddenBy(state as never, elsewhere) ?? state;
      expect(list === 'running' ? 'working' : list, `${state} + ${elsewhere}`).toBe(head);
    }
  });

  it('말풍선은 주인·옛 이유 대신 다른 스레드의 일을 말한다', () => {
    const shown = statusWithElsewhere(st('waiting', '⏳', 'u1'), 'stuck')!;
    expect(statusSentence(shown, { [BOT]: { handle: 'builder', displayName: 'builder' } } as never, translator('ko'), 'ko')).toBe('막힘 · 다른 스레드의 일이 막힘');
    expect(statusWithElsewhere(st('my-turn', '🙋'), 'stuck')).toBeNull();
    expect(statusWithElsewhere(st('done', '✅'), undefined)).toBeNull();
  });

  it('모르는 상태와 틀린 모양은 버린다', () => {
    expect(readElsewhereStates({ threads: { a: 'stuck', b: 'someday', c: 1 } })).toEqual({ a: 'stuck' });
    for (const bad of [null, {}, { threads: null }, 'x']) expect(readElsewhereStates(bad)).toEqual({});
  });
});

it('「일하는 중」 줄에 서는 제목은 백틱 안의 멘션도 이름으로 적는다', () => {
  const row = msg('p1', 'c1', 1, `화면을 \`<@${BOT}>\`에게 \`검토\` 맡김`, 'u1');
  expect(threadTitle(row, { [BOT]: { handle: 'builder' } })).toBe('화면을 @builder에게 검토 맡김');
});
