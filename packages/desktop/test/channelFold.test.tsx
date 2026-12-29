// 좁은 창에서 스레드를 열면 채널 칸을 접고 스레드만 보인다. 접어도 채널 칸은 내리지 않는다 — 쓰던 글과 읽던 자리가 남아야 한다.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { Workspace } from '../src/components/Workspace';
import { coversSide, foldsChannel } from '../src/lib/channelFold';
import { MIN_CHANNEL_WIDTH, MIN_TERMINAL_WIDTH, MIN_THREAD_WIDTH, paneStorage } from '../src/lib/prefs';
import { acc, chan, fakeApi, fakeWsFactory, msg } from './helpers/fakeApi';

const EDGE = MIN_CHANNEL_WIDTH + MIN_THREAD_WIDTH;
/** 레일(62)과 사이드바(240) — 본문 줄은 창에서 이만큼 좁다. */
const LEFT = 62 + 240;

let rowWidth = 0;
let ctl: Controller;
const markChannelRead = vi.fn(async () => undefined);
const observers = new Set<() => void>();
const resizeWindow = (win: number, zoom = 1) => {
  rowWidth = Math.round(win / zoom) - LEFT;
  act(() => { for (const fire of [...observers]) fire(); });
};
const slot = () => screen.getByTestId('channel-slot');
const thread = () => screen.getByTestId('thread-pane');
const folded = () => slot().hasAttribute('inert') && slot().className.includes('invisible');

describe('foldsChannel', () => {
  it('채널의 최소 폭을 남길 수 없을 때만 접는다', () => {
    const at = (rowWidth: number | null, terminalShown = false) => foldsChannel({ rowWidth, threadShown: true, terminalShown });
    expect(at(EDGE - 1)).toBe(true);
    expect(at(EDGE)).toBe(false);
    expect(at(EDGE, true)).toBe(true);
    expect(at(EDGE + MIN_TERMINAL_WIDTH, true)).toBe(false);
    expect(at(null)).toBe(false);
    expect(foldsChannel({ rowWidth: 100, threadShown: false, terminalShown: false })).toBe(false);
  });

  it('누른 화면은 옆 칸이 스레드든 터미널이든 같은 폭에서 덮는다', () => {
    expect(coversSide({ rowWidth: EDGE - 1, threadShown: true, terminalShown: false })).toBe(true);
    expect(coversSide({ rowWidth: EDGE, threadShown: true, terminalShown: false })).toBe(false);
    expect(coversSide({ rowWidth: MIN_CHANNEL_WIDTH + MIN_TERMINAL_WIDTH - 1, threadShown: false, terminalShown: true })).toBe(true);
    expect(coversSide({ rowWidth: 100, threadShown: false, terminalShown: false })).toBe(false);
  });
});

describe('좁은 창에서 연 스레드', () => {
  const offsetWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetWidth')!;
  beforeEach(() => {
    localStorage.clear();
    usePrefsStore.getState().setLocale('ko');
    Object.defineProperty(HTMLElement.prototype, 'offsetWidth', { configurable: true, get: () => rowWidth });
    vi.stubGlobal('ResizeObserver', class {
      private readonly fire: () => void;
      constructor(cb: (entries: unknown[]) => void) { this.fire = () => cb([]); }
      observe() { observers.add(this.fire); }
      unobserve() {}
      disconnect() { observers.delete(this.fire); }
    });
    markChannelRead.mockClear();
    const ws = fakeWsFactory();
    ctl = new Controller(fakeApi({ markChannelRead }), ws.makeWs);
    setController(ctl);
    useAppStore.getState().reset();
    useAppStore.getState().set({
      me: acc('u1', 'me'), accounts: { u1: acc('u1', 'me') }, channels: [chan('c1', 'general')],
      activeChannelId: 'c1', messages: { c1: [msg('m1', 'c1', 1, '첫 글'), msg('m2', 'c1', 2, '답', 'u1', { threadRootId: 'm1' })] },
    });
  });
  afterEach(() => {
    cleanup();
    observers.clear();
    vi.unstubAllGlobals();
    Object.defineProperty(HTMLElement.prototype, 'offsetWidth', offsetWidth);
    setController(null as unknown as Controller);
    usePrefsStore.getState().setLocale('system');
  });
  const show = (win: number, zoom?: number) => {
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    resizeWindow(win, zoom);
  };
  const openThread = () => act(() => useAppStore.getState().set({ threadRootId: 'm1' }));

  it('창 폭 900 이면 채널 칸을 접고, 스레드를 닫으면 쓰던 글이 든 같은 칸이 돌아온다', () => {
    show(900);
    expect(folded()).toBe(false);
    const box = within(slot()).getByRole('textbox') as HTMLTextAreaElement;
    fireEvent.change(box, { target: { value: '쓰던 글' } });

    openThread();
    expect(folded()).toBe(true);
    // 스레드가 줄을 채운다 — 고른 폭도 구분선도 쓰지 않는다.
    expect(thread().style.width).toBe('');
    expect(screen.queryByRole('separator', { name: '스레드 너비 조절' })).toBeNull();

    fireEvent.click(screen.getByTestId('thread-close'));
    expect(folded()).toBe(false);
    expect(within(slot()).getByRole('textbox')).toBe(box);
    expect(box.value).toBe('쓰던 글');
  });

  it('창 폭 1000 이면 나란히 선다', () => {
    show(1000);
    openThread();
    expect(folded()).toBe(false);
    expect(screen.getByRole('separator', { name: '스레드 너비 조절' })).toBeTruthy();
  });

  it('끌어 둔 스레드 폭은 접힘을 바꾸지 않고, 창을 넓히면 그 폭으로 돌아온다', () => {
    paneStorage.saveThreadWidth(450);
    show(900);
    openThread();
    expect(folded()).toBe(true);
    resizeWindow(1000);
    expect(folded()).toBe(false);
    expect(thread().style.width).toBe('450px');
    expect(paneStorage.loadThreadWidth()).toBe(450);
  });

  it('글자를 키우면 넓은 창에서도 같은 규칙으로 접는다', () => {
    show(1000, 1.25);
    openThread();
    expect(folded()).toBe(true);
    resizeWindow(1000, 1);
    expect(folded()).toBe(false);
  });

  const PANES = [
    ['저장', 'rail-saved', 'saved-reader'], ['에이전트', 'rail-agents', 'agent-tower'],
    ['내 차례', 'sidebar-my-turn', 'my-turn-pane'], ['변경 제안', 'sidebar-proposals', 'proposals-pane'],
  ] as const;
  const covered = () => thread().hasAttribute('inert') && thread().className.includes('invisible');

  it.each(PANES)('창 폭 900 에서 「%s」을 누르면 그 화면이 스레드를 덮고, 돌아오면 쓰던 답글이 든 같은 칸이다', (_name, button, pane) => {
    show(900);
    openThread();
    const box = within(thread()).getByRole('textbox') as HTMLTextAreaElement;
    const el = thread();
    fireEvent.change(box, { target: { value: '쓰던 답글' } });

    fireEvent.click(screen.getByTestId(button));
    expect(screen.getByTestId(pane).closest('[inert]')).toBeNull();
    expect(screen.getByTestId('pane-slot').className).toContain('absolute inset-0');
    expect(covered()).toBe(true);
    // 덮는 동안에도 폭이 그대로여야 읽던 자리가 밀리지 않는다.
    expect(el.style.width).toBe('');

    act(() => useAppStore.getState().set({ threadOpenSeq: useAppStore.getState().threadOpenSeq + 1 }));
    expect(screen.queryByTestId(pane)).toBeNull();
    expect(covered()).toBe(false);
    expect(thread()).toBe(el);
    expect(within(thread()).getByRole('textbox')).toBe(box);
    expect(box.value).toBe('쓰던 답글');
  });

  it.each(PANES)('창 폭 1000 이면 「%s」과 스레드가 나란히 선다', (_name, button, pane) => {
    show(1000);
    openThread();
    fireEvent.click(screen.getByTestId(button));
    expect(screen.getByTestId(pane)).toBeTruthy();
    expect(screen.getByTestId('pane-slot').className).not.toContain('absolute');
    expect(covered()).toBe(false);
    act(() => useAppStore.getState().set({ threadOpenSeq: useAppStore.getState().threadOpenSeq + 1 }));
    expect(screen.getByTestId(pane)).toBeTruthy();
  });

  it('컨트롤러로 스레드를 다시 열면 덮고 있던 화면이 비킨다', async () => {
    show(900);
    openThread();
    fireEvent.click(screen.getByTestId('rail-saved'));
    await act(async () => { await ctl.openThread('m1'); });
    expect(screen.queryByTestId('saved-reader')).toBeNull();
  });

  it.each(PANES)('창 폭 900 에서 「%s」이 덮은 뒤 「홈」을 누르면 쓰던 답글이 든 스레드로 돌아온다', (_name, button, pane) => {
    show(900);
    openThread();
    const box = within(thread()).getByRole('textbox') as HTMLTextAreaElement;
    fireEvent.change(box, { target: { value: '쓰던 답글' } });
    fireEvent.click(screen.getByTestId(button));
    expect(covered()).toBe(true);

    fireEvent.click(screen.getByTestId('rail-home'));
    expect(screen.queryByTestId(pane)).toBeNull();
    expect(covered()).toBe(false);
    expect(within(thread()).getByRole('textbox')).toBe(box);
    expect(box.value).toBe('쓰던 답글');
  });

  describe('덮은 화면과 터미널', () => {
    const terminal = () => screen.getByTestId('terminal-panel');
    const hidden = () => terminal().closest('[inert]') !== null;
    const attention = (threadRootId: string) => act(() => {
      (ctl as unknown as { handleEvent(e: unknown): void }).handleEvent({
        type: 'agent.attention', sessionId: 's1', channelId: 'c1', threadRootId, agentAccountId: 'a1', agentHandle: 'bot',
      });
    });
    beforeEach(() => {
      vi.spyOn(document, 'hasFocus').mockReturnValue(true);
      useAppStore.getState().set({ accounts: { u1: acc('u1', 'me'), a1: { ...acc('a1', 'bot'), kind: 'agent' } } });
    });
    afterEach(() => { vi.restoreAllMocks(); });

    // m1 은 열어 둔 그 스레드(옆 칸 안에 선다), m9 는 다른 스레드(형제로 선다).
    it.each(['m1', 'm9'])('앱이 터미널을 자동으로 열면 덮은 화면이 비킨다 (%s)', (root) => {
      show(900);
      openThread();
      fireEvent.click(screen.getByTestId('rail-agents'));
      attention(root);
      expect(screen.queryByTestId('agent-tower')).toBeNull();
      expect(hidden()).toBe(false);
    });

    it.each(['m1', 'm9'])('카드의 「열기」로 열면 덮은 화면이 비킨다 (%s)', (root) => {
      vi.spyOn(document, 'hasFocus').mockReturnValue(false);
      show(900);
      openThread();
      fireEvent.click(screen.getByTestId('rail-agents'));
      attention(root);
      expect(screen.getByTestId('agent-tower')).toBeTruthy();
      fireEvent.click(screen.getByTestId('gate-card-open'));
      expect(screen.queryByTestId('agent-tower')).toBeNull();
      expect(hidden()).toBe(false);
    });

    it.each(['m1', 'm9'])('이미 열린 터미널이 덮인 채 확인을 기다리면 화면을 빼앗지 않고 카드를 세우고, 「열기」로 다시 보인다 (%s)', (root) => {
      show(900);
      openThread();
      act(() => useAppStore.getState().set({ terminalTarget: { agentAccountId: 'a1', channelId: 'c1', threadRootId: root } }));
      fireEvent.click(screen.getByTestId('rail-saved'));
      expect(hidden()).toBe(true);
      const el = terminal();
      attention(root);
      expect(screen.getByTestId('saved-reader')).toBeTruthy();
      fireEvent.click(screen.getByTestId('gate-card-open'));
      expect(screen.queryByTestId('saved-reader')).toBeNull();
      expect(screen.queryByTestId('gate-card')).toBeNull();
      expect(hidden()).toBe(false);
      expect(terminal()).toBe(el);
    });

    it('나란히 설 폭이 있으면 터미널을 열어도 누른 화면이 그대로다', () => {
      show(1600);
      openThread();
      fireEvent.click(screen.getByTestId('rail-agents'));
      attention('m9');
      expect(screen.getByTestId('agent-tower')).toBeTruthy();
      expect(hidden()).toBe(false);
    });
  });

  it('접혔을 때만 스레드 제목 아래에 채널 이름이 선다', () => {
    show(1000);
    openThread();
    expect(screen.queryByTestId('thread-under')).toBeNull();
    resizeWindow(900);
    expect(screen.getByTestId('thread-under').textContent).toBe('# general');
  });

  describe('안 읽은 수', () => {
    const arrive = (id: string, seq: number, extra = {}) => act(() => {
      (ctl as unknown as { handleEvent(e: unknown): void }).handleEvent({ type: 'message.created', message: msg(id, 'c1', seq, '새 글', 'u2', extra) });
    });
    const unread = () => useAppStore.getState().reads.c1?.unread ?? 0;

    it('접힌 동안 온 글은 올리고, 채널이 다시 보이면 지우고 읽음으로 알린다', async () => {
      show(900);
      openThread();
      arrive('n1', 10);
      expect(unread()).toBe(1);
      expect(screen.getByTestId('unread-count-c1').textContent).toBe('1');
      // 보고 있는 그 스레드의 답글은 세지 않는다.
      arrive('n2', 11, { threadRootId: 'm1' });
      expect(unread()).toBe(1);

      await act(async () => { fireEvent.click(screen.getByTestId('thread-close')); });
      expect(unread()).toBe(0);
      expect(markChannelRead).toHaveBeenCalledWith('c1', 11);
    });

    it('스레드가 덮인 동안에는 그 스레드의 답글도 센다', () => {
      show(900);
      openThread();
      fireEvent.click(screen.getByTestId('rail-saved'));
      arrive('n1', 10, { threadRootId: 'm1' });
      expect(unread()).toBe(1);
      fireEvent.click(screen.getByTestId('rail-home'));
      arrive('n2', 11, { threadRootId: 'm1' });
      expect(unread()).toBe(1);
    });

    it('덮은 화면을 창이 넓어진 채 보고 있으면 아직 지우지 않는다 — 채널은 안 보인다', async () => {
      show(900);
      openThread();
      arrive('n1', 10);
      fireEvent.click(screen.getByTestId('rail-saved'));
      await act(async () => { resizeWindow(1200); });
      expect(unread()).toBe(1);
      await act(async () => { fireEvent.click(screen.getByTestId('rail-home')); });
      expect(unread()).toBe(0);
    });

    it('나란히 서 있으면 올리지 않고, 접혔다 펴져도 새 글이 없었으면 읽음을 보내지 않는다', async () => {
      show(1000);
      openThread();
      arrive('n1', 10);
      expect(unread()).toBe(0);
      await act(async () => { resizeWindow(900); });
      await act(async () => { resizeWindow(1000); });
      expect(markChannelRead).not.toHaveBeenCalled();
    });
  });
});
