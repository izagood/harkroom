// 스레드 머리(시안 6판) — 상태 칩 하나 · 예외가 있을 때만 서는 「확인할 것」 줄 · 접어 둔 「상세」.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
vi.mock('../src/components/TerminalPanel', () => ({ TerminalPanel: () => <div data-testid="terminal-panel" /> }));
import { notifyThreadTurnsChanged } from '../src/lib/threadTurns';
import { ThreadPanel } from '../src/components/ThreadPanel';
import { acc, msg } from './helpers/fakeApi';

const root = msg('m1', 'c1', 1, 'root message', 'u1');
const reply = msg('m2', 'c1', 2, 'a reply', 'u2', { threadRootId: 'm1' });
const openAsk = msg('m3', 'c1', 3, 'which one?', 'u2', {
  threadRootId: 'm1',
  meta: { kind: 'ask', ask: { options: [{ id: 'a', label: 'A' }, { id: 'b', label: 'B' }], to: { kind: 'human' } } },
} as never);

const openMessage = vi.fn(async () => undefined);
let api: { threadTurns: ReturnType<typeof vi.fn>; agentWakes: ReturnType<typeof vi.fn>; threadWork: ReturnType<typeof vi.fn>; threadWorkAll: ReturnType<typeof vi.fn> };

beforeEach(() => {
  openMessage.mockClear();
  api = {
    threadTurns: vi.fn(async () => []),
    agentWakes: vi.fn(async () => []),
    threadWork: vi.fn(async () => []), threadWorkAll: vi.fn(async () => []),
  };
  setController({
    api, openMessage,
    reply: vi.fn(async () => undefined), closeThread: vi.fn(), openThread: vi.fn(), retryThread: vi.fn(async () => undefined),
  } as unknown as Controller);
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'admin'),
    accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'bot', 'agent') },
    activeChannelId: 'c1', threadRootId: 'm1', connected: true,
    messages: { c1: [root, reply] },
  });
});
afterEach(() => { cleanup(); localStorage.clear(); });

const chip = () => screen.getByTestId('thread-state').getAttribute('data-state');
const openDetail = () => fireEvent.click(screen.getByTestId('thread-detail-toggle'));
const openDrawer = () => { openDetail(); fireEvent.click(screen.getByTestId('thread-work-toggle')); };
const permission = msg('m5', 'c1', 5, 'may I?', 'u2', {
  threadRootId: 'm1',
  meta: { kind: 'ask', ask: { options: [{ id: 'a', label: 'Allow' }, { id: 'b', label: 'Deny' }], to: { kind: 'human' } }, permissionRequest: { agentId: 'u2', channelId: 'c1' } },
} as never);

describe('스레드 머리 (시안 6판)', () => {
  it('일이 없으면 칩은 「끝남」이고 「확인할 것」 줄도 상세도 서지 않는다', () => {
    render(<ThreadPanel />);
    expect(chip()).toBe('done');
    expect(screen.queryByTestId('thread-exceptions')).toBeNull();
    expect(screen.queryByTestId('thread-detail')).toBeNull();
    expect(screen.queryByTestId('thread-work-drawer')).toBeNull();
    openDetail();
    expect(screen.getByTestId('thread-detail-run').textContent).toContain('Nothing in progress');
  });

  it('나에게 열린 카드는 「내 차례」이고, 「첫 번째로 가기」가 그 카드로 간다', () => {
    useAppStore.getState().set({ messages: { c1: [root, reply, openAsk] } });
    render(<ThreadPanel />);
    expect(chip()).toBe('my-turn');
    expect(screen.getByTestId('thread-check-asks').getAttribute('data-count')).toBe('1');
    expect(screen.queryByTestId('thread-check-permissions')).toBeNull();
    expect(screen.queryByTestId('thread-check-blocked')).toBeNull();
    expect(screen.queryByTestId('wait-chain')).toBeNull();
    fireEvent.click(screen.getByTestId('thread-check-go'));
    expect(openMessage).toHaveBeenCalledWith('m3');
  });

  it('허락 요청은 내 답 기다림과 따로 센다', () => {
    useAppStore.getState().set({ messages: { c1: [root, reply, openAsk, permission] } });
    render(<ThreadPanel />);
    expect(screen.getByTestId('thread-check-asks').getAttribute('data-count')).toBe('1');
    expect(screen.getByTestId('thread-check-permissions').getAttribute('data-count')).toBe('1');
  });

  it('끊기면 「확인할 것」 줄을 걷고 칩이 받아 둔 줄의 판정을 말한다', () => {
    useAppStore.getState().set({
      messages: { c1: [root, reply, openAsk] },
      connected: false, link: 'offline', offlineSince: Date.parse('2026-10-12T10:00:00Z'),
    });
    render(<ThreadPanel />);
    expect(screen.queryByTestId('thread-exceptions')).toBeNull();
    expect(chip()).toBe('my-turn');
  });

  it('도는 턴이 있으면 「일하는 중」이고 확인할 것은 없다', async () => {
    api.threadTurns.mockResolvedValue([{ agentAccountId: 'u2', startedAt: null }]);
    render(<ThreadPanel />);
    await waitFor(() => expect(chip()).toBe('working'));
    expect(screen.queryByTestId('thread-exceptions')).toBeNull();
  });

  it('예약을 못 읽으면 「끝남」이라 하지 않고 「상태 확인 안 됨」이다', async () => {
    api.agentWakes.mockRejectedValue(new Error('net'));
    render(<ThreadPanel />);
    await waitFor(() => expect(chip()).toBe('unknown'));
    expect(screen.getByTestId('thread-check-unknown')).toBeTruthy();
    openDrawer();
    expect(screen.getByTestId('thread-work-row').getAttribute('data-kind')).toBe('wakeUnknown');
  });

  it('⋯ 메뉴에서 보이는 글을 고른다 — 묶음 이름은 누르는 줄이 아니다', () => {
    render(<ThreadPanel />);
    fireEvent.click(screen.getByTestId('thread-menu'));
    expect(screen.getAllByRole('menuitemradio').map((x) => x.getAttribute('aria-checked'))).toEqual(['true', 'false', 'false']);
    expect(screen.queryByRole('menuitem', { name: 'Messages shown' })).toBeNull();
    expect(document.activeElement).toBe(screen.getAllByRole('menuitemradio')[0]);
    fireEvent.click(screen.getByRole('menuitemradio', { name: 'Everything' }));
    fireEvent.click(screen.getByTestId('thread-menu'));
    expect(screen.getByRole('menuitemradio', { name: 'Everything' }).getAttribute('aria-checked')).toBe('true');
    fireEvent.click(screen.getByRole('menuitemradio', { name: 'Conversation' }));
  });
});

describe('상세 안의 작업 목록', () => {
  it('상세에서 열고, 줄을 누르면 그 글로 간다. 저절로 서지 않는다', () => {
    useAppStore.getState().set({ messages: { c1: [root, reply, openAsk] } });
    render(<ThreadPanel />);
    expect(screen.queryByTestId('thread-work-drawer')).toBeNull();
    openDrawer();
    expect(screen.getByTestId('thread-work-group-myTurn').getAttribute('data-count')).toBe('1');
    fireEvent.click(screen.getByTestId('thread-work-row'));
    expect(openMessage).toHaveBeenCalledWith('m3');
    fireEvent.click(screen.getByTestId('thread-work-close'));
    expect(screen.queryByTestId('thread-work-drawer')).toBeNull();
  });

  it('끝난 스레드도 비용 기록이 있으면 실행 줄이 합계를 말하고 「작업별 비용」 칸이 선다 (V9b)', async () => {
    const cost = { turns: 2, input: 10, output: 20, cacheRead: 30, cacheWrite: 40, weighted: 1_500, durationMs: 90_000 };
    api.threadWorkAll.mockResolvedValue([{ id: 'w1', state: 'done', title: 'Closed task', assigneeId: 'u2', cost, treeCost: cost, children: [] }]);
    render(<ThreadPanel />);
    openDrawer();
    await waitFor(() => expect(screen.getByTestId('work-cost-total').textContent).toBe('1.5K'));
    expect(screen.getByTestId('thread-detail-run').textContent).toContain('2 runs in total');
  });

  it('작업 기록이 꺼진 서버(404)면 목록 맨 위에 한 줄로 말하고 나머지로 계속 그린다', async () => {
    api.threadWork.mockRejectedValue(Object.assign(new Error('nf'), { status: 404 }));
    useAppStore.getState().set({ messages: { c1: [root, reply, openAsk] } });
    render(<ThreadPanel />);
    openDrawer();
    await waitFor(() => expect(screen.getByTestId('thread-work-notice').getAttribute('data-reason')).toBe('off'));
    expect(screen.getByTestId('thread-work-group-myTurn')).toBeTruthy();
    expect(api.threadWork).toHaveBeenCalledTimes(1);
  });

  it('도는 턴과 기다리는 작업 행이 목록과 실행 줄에 같은 수로 선다', async () => {
    api.threadTurns.mockResolvedValue([{ agentAccountId: 'u2', startedAt: null }]);
    api.threadWork.mockResolvedValue([{ id: 'w1', state: 'waiting', title: 'wait for review', assigneeId: 'u2' }]);
    render(<ThreadPanel />);
    openDrawer();
    await waitFor(() => expect(screen.getByTestId('thread-detail-run').textContent).toMatch(/Running 1 · Waiting 1/));
    expect(screen.getByTestId('thread-work-group-running').getAttribute('data-count')).toBe('1');
    expect(screen.getByTestId('thread-work-group-waiting').textContent).toContain('wait for review');
  });

  describe('좁은 머리', () => {
    const realRO = globalThis.ResizeObserver;
    beforeEach(() => { globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver; });
    afterEach(() => { globalThis.ResizeObserver = realRO; vi.restoreAllMocks(); });
    const at = (width: number) => {
      cleanup();
      vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(width);
      render(<ThreadPanel />);
      const el = screen.getByTestId('thread-state');
      return { text: el.textContent, hint: el.title, detail: screen.queryByTestId('thread-detail-toggle') !== null };
    };

    it('폭 820 까지는 칩에서 이름을 빼고 700 까지는 「상세」를 메뉴로 보내며, 온전한 말은 도움말에 남는다', () => {
      const wait = msg('m4', 'c1', 4, 'please', 'u2', {
        threadRootId: 'm1', meta: { kind: 'ask', ask: { options: [{ id: 'a', label: 'A' }, { id: 'b', label: 'B' }], to: { kind: 'account', accountId: 'u3' } } },
      } as never);
      useAppStore.getState().set({
        accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'bot', 'agent'), u3: acc('u3', 'release-notes-writer', 'agent') },
        messages: { c1: [root, reply, wait] },
      });
      expect(at(821)).toEqual({ text: 'Waiting on release-notes-writer', hint: 'Waiting on release-notes-writer', detail: true });
      expect(at(820)).toEqual({ text: 'Waiting', hint: 'Waiting on release-notes-writer', detail: true });
      expect(at(700)).toEqual({ text: 'Waiting', hint: 'Waiting on release-notes-writer', detail: false });
    });

    it('상태를 모를 때도 짧은 말을 쓴다', () => {
      useAppStore.getState().set({ connected: false, link: 'offline' });
      expect(at(821)).toMatchObject({ text: 'Status not confirmed', hint: 'Status not confirmed' });
      expect(at(420)).toMatchObject({ text: 'Unconfirmed', hint: 'Status not confirmed' });
    });
  });
});

describe('아직 말하지 않은 에이전트의 터미널', () => {
  const target = { agentAccountId: 'u2', channelId: 'c1', threadRootId: 'm1' };
  const start = (ownerAccountId: string) => {
    useAppStore.getState().set({
      accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'bot', 'agent', false, { ownerAccountId }) },
      messages: { c1: [root] },
    });
    api.threadTurns.mockResolvedValue([{ agentAccountId: 'u2', startedAt: null }]);
    render(<ThreadPanel />);
  };
  const terminalItem = () => { fireEvent.click(screen.getByTestId('thread-menu')); return screen.queryByRole('menuitem', { name: /terminal/i }); };

  it('「자세히」와 ⋯ 메뉴가 도는 턴의 자리를 열고, 턴이 말없이 끝나도 칸은 남는다', async () => {
    start('u1');
    fireEvent.click(await screen.findByTestId('thread-running-detail'));
    expect(useAppStore.getState().terminalTarget).toEqual(target);
    expect((screen.getByTestId('thread-side-tab-terminal') as HTMLButtonElement).disabled).toBe(false);

    api.threadTurns.mockResolvedValue([]);
    notifyThreadTurnsChanged('m1');
    await waitFor(() => expect(screen.queryByTestId('thread-running')).toBeNull(), { timeout: 3000 });
    expect(useAppStore.getState().terminalTarget).toEqual(target);
    expect(screen.getByTestId('terminal-panel')).toBeTruthy();
    expect(screen.getByTestId('thread-side-tab-terminal').getAttribute('aria-selected')).toBe('true');
  });

  it('⋯ 메뉴의 「터미널 보기」도 같은 자리를 연다', async () => {
    start('u1');
    await screen.findByTestId('thread-running');
    fireEvent.click(terminalItem()!);
    expect(useAppStore.getState().terminalTarget).toEqual(target);
  });

  it('남의 에이전트가 돌면 여는 길이 하나도 없다', async () => {
    start('someone-else');
    await screen.findByTestId('thread-running');
    expect(screen.queryByTestId('thread-running-detail')).toBeNull();
    expect((screen.getByTestId('thread-side-tab-terminal') as HTMLButtonElement).disabled).toBe(true);
    expect(terminalItem()).toBeNull();
  });
});
