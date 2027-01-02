/** 진행 신호와 잠깐의 실패가 실제 화면까지 닿는가 — 컨트롤러가 받은 신호로 목록·스레드가 다시 읽고, 끊겨도 「끝남」이라 하지 않는다. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen } from '@testing-library/react';
import { ChannelPane } from '../src/components/ChannelPane';
import { ThreadPanel } from '../src/components/ThreadPanel';
import { CHANNEL_ELSEWHERE_GAP_MS, ELSEWHERE_HOLD_MS, ELSEWHERE_POLL_MS, ELSEWHERE_SIGNAL_MAX_MS } from '../src/lib/elsewhereRead';
import { useActiveStore } from '../src/state/communities';
import { Controller, setController } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc, chan, msg, scheduledApiStub } from './helpers/fakeApi';

const BOT = '00000000-0000-4000-8000-0000000000a1';
const done = { statusReaction: { status: 'done', emoji: '✅', accountId: BOT, reason: null, updatedAt: '2026-12-28T00:00:00Z' }, reactions: [{ emoji: '✅', accountIds: [BOT] }], replyCount: 1 } as const;
const turn = { agentAccountId: BOT, channelId: 'c2', threadRootId: 'w1', startedAt: null, doing: null };
const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

let list: () => Promise<unknown>;
let thread: () => Promise<unknown>;
const askList = vi.fn(() => list());
const askThread = vi.fn(() => thread());

beforeEach(() => {
  vi.useFakeTimers();
  usePrefsStore.getState().setLocale('ko');
  useActiveStore.getState().reset();
  askList.mockClear(); askThread.mockClear();
  setController({
    api: {
      ...scheduledApiStub(), channelElsewhere: askList, threadElsewhere: askThread,
      threadTurns: vi.fn(async () => []), agentWakes: vi.fn(async () => []), threadWork: vi.fn(async () => []), threadWorkAll: vi.fn(async () => []),
    },
    openMessage: vi.fn(async () => undefined), reply: vi.fn(async () => undefined), closeThread: vi.fn(), openThread: vi.fn(), retryThread: vi.fn(async () => undefined), loadOlder: vi.fn(async () => undefined),
  } as unknown as Controller);
  useActiveStore.getState().set({
    me: acc('u1', 'me'), accounts: { u1: acc('u1', 'me'), [BOT]: acc(BOT, 'builder', 'agent') },
    channels: [chan('c1', 'general')], activeChannelId: 'c1', threadRootId: 'm1', connected: true,
    messages: { c1: [msg('m1', 'c1', 1, 'ask', 'u1', done as never), msg('m2', 'c1', 2, 'on it', BOT, { threadRootId: 'm1' })] },
  });
});
afterEach(() => { cleanup(); localStorage.clear(); setController(null); vi.useRealTimers(); });

/** 진짜 컨트롤러의 이벤트 길로 보낸다. */
const signal = (channelId: string, rootId: string) => act(() => {
  const real = new Controller({} as never, (() => ({})) as never);
  (real as unknown as { handleEvent(e: unknown): void }).handleEvent({ type: 'thread.progress.changed', channelId, rootId, audience: 'all' });
});

describe('채널 목록', () => {
  it('신호가 오면 폴을 기다리지 않고 바꾸고, 다른 채널의 신호에는 묻지 않는다', async () => {
    list = async () => ({ threads: {} });
    render(<ChannelPane />);
    await pass(CHANNEL_ELSEWHERE_GAP_MS);
    expect(screen.getByTestId('reaction-✅')).toBeTruthy();
    list = async () => ({ threads: { m1: 'working' } });
    signal('c9', 'x1');
    await pass(ELSEWHERE_SIGNAL_MAX_MS);
    expect(askList).toHaveBeenCalledTimes(1);
    signal('c1', 'm1');
    await pass(ELSEWHERE_SIGNAL_MAX_MS);
    expect(screen.getByTestId('reaction-💬').textContent).toBe('💬일하는 중');
  });

  it('끊기거나 못 읽어도 「일하는 중」을 두고, 오래되면 걷는다', async () => {
    list = async () => ({ threads: { m1: 'working' } });
    render(<ChannelPane />);
    await pass(0);
    list = async () => { throw new Error('net'); };
    await pass(ELSEWHERE_POLL_MS);
    act(() => useActiveStore.getState().set({ connected: false }));
    await pass(0);
    expect(screen.getByTestId('reaction-💬')).toBeTruthy();
    await pass(ELSEWHERE_HOLD_MS - ELSEWHERE_POLL_MS);
    expect(screen.queryByTestId('reaction-💬')).toBeNull();
    expect(screen.getByTestId('reaction-✅')).toBeTruthy();
  });
});

describe('스레드', () => {
  const chip = () => screen.getByTestId('thread-state').getAttribute('data-state');

  it('신호가 오면 머리 칩이 바뀌고, 못 읽는 동안 그대로 두다가 오래되면 걷는다', async () => {
    thread = async () => ({ turns: [], waits: [], elsewhere: false });
    render(<ThreadPanel />);
    await pass(CHANNEL_ELSEWHERE_GAP_MS);
    expect(chip()).toBe('done');
    thread = async () => ({ turns: [turn], waits: [], elsewhere: false });
    signal('c1', 'm1');
    await pass(ELSEWHERE_SIGNAL_MAX_MS);
    expect(chip()).toBe('working');
    thread = async () => { throw Object.assign(new Error('x'), { status: 503 }); };
    await pass(ELSEWHERE_POLL_MS * 2);
    expect(chip()).toBe('working');
    await pass(ELSEWHERE_POLL_MS);
    expect(chip()).toBe('done');
  });

  it('끊긴 동안에도 조금 전의 상태를 말하고, 오래되면 「모름」이다', async () => {
    thread = async () => ({ turns: [turn], waits: [], elsewhere: false });
    render(<ThreadPanel />);
    await pass(0);
    act(() => useActiveStore.getState().set({ connected: false, link: 'offline' }));
    await pass(0);
    expect(chip()).toBe('working');
    await pass(ELSEWHERE_HOLD_MS);
    expect(chip()).toBe('unknown');
  });
});
