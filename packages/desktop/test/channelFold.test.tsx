// 좁은 창에서 스레드를 열면 채널 칸을 접고 스레드만 보인다. 접어도 채널 칸은 내리지 않는다 — 쓰던 글과 읽던 자리가 남아야 한다.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { Workspace } from '../src/components/Workspace';
import { foldsChannel } from '../src/lib/channelFold';
import { MIN_CHANNEL_WIDTH, MIN_TERMINAL_WIDTH, MIN_THREAD_WIDTH, paneStorage } from '../src/lib/prefs';
import { acc, chan, fakeApi, fakeWsFactory, msg } from './helpers/fakeApi';

const EDGE = MIN_CHANNEL_WIDTH + MIN_THREAD_WIDTH;
/** 레일(62)과 사이드바(240) — 본문 줄은 창에서 이만큼 좁다. */
const LEFT = 62 + 240;

let rowWidth = 0;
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
    setController(new Controller(fakeApi(), fakeWsFactory().makeWs));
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

  it('레일에서 연 화면은 접지 않는다 — 누른 것이 보여야 한다', () => {
    show(900);
    openThread();
    fireEvent.click(screen.getByTestId('rail-saved'));
    expect(screen.queryByTestId('channel-slot')).toBeNull();
    expect(screen.getByTestId('saved-reader').closest('[inert]')).toBeNull();
    expect(screen.getByRole('separator', { name: '스레드 너비 조절' })).toBeTruthy();
  });
});
