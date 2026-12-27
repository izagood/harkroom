import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, cleanup, waitFor, act, renderHook } from '@testing-library/react';
import type { ReactNode } from 'react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { AppWindowsHost } from '../src/components/AppWindowsHost';
import { openAppWindow, resetAppWindowsForTest, setWindowOpener, useAppWindows } from '../src/lib/appWindows';
import { openMessageInWindow, openThreadFromWindow } from '../src/lib/windowLinks';
import { defaultPressDeps } from '../src/components/CardUi';
import { openPlanStep } from '../src/components/PlanRefChip';
import { useHighlightedId, useIsHighlighted, WindowViewProvider, type WindowView } from '../src/state/windowView';
import { acc, msg, scheduledApiStub } from './helpers/fakeApi';
import { undoSendStorage } from '../src/lib/prefs';

/**
 * 새 창에서 누른 링크는 **그 창만** 움직인다(2026-12-09 소유자 신고: 새 창 링크가 메인까지 옮겼다).
 * 원인은 둘이었다 — 링크가 창을 가리지 않고 메인 `controller.openMessage` 를 불렀고, 강조·계획 단계 초점이 스토어 하나라
 * 같은 스레드를 띄운 모든 창이 반응했다. 아래는 고친 뒤를 단언하고, 되돌리면 실패한다.
 */
function fakeWin() {
  const doc = document.implementation.createHTMLDocument('popup');
  const win = {
    closed: false, document: doc, focus: vi.fn(), close: vi.fn(() => { win.closed = true; }),
    addEventListener: () => undefined, removeEventListener: () => undefined,
  };
  return win;
}

const T = '3b0c7a52-9e1d-4c2f-8a61-0d5f2b7c9e13';
const rows = {
  c1: [
    msg('m1', 'c1', 1, 'root line', 'u1', { replyCount: 2 }),
    msg('m2', 'c1', 2, `see harkroom://message/${T}`, 'u2', { threadRootId: 'm1' }),
    msg(T, 'c1', 3, 'target reply', 'u2', { threadRootId: 'm1' }),
    msg('o1', 'c1', 4, 'other root', 'u1', { replyCount: 1 }),
    msg('o2', 'c1', 5, 'other reply', 'u2', { threadRootId: 'o1' }),
  ],
};
const find = (id: string) => Object.values(useAppStore.getState().messages).flat().find((m) => m.id === id) ?? null;

const fakeController = () => {
  const c = {
    reply: vi.fn(async () => undefined),
    send: vi.fn(async () => undefined),
    closeThread: vi.fn(),
    openThread: vi.fn(async () => undefined),
    openMessage: vi.fn(async () => undefined),
    loadOlder: vi.fn(async () => undefined),
    loadChannelDoc: vi.fn(async () => null),
    loadThreadForWindow: vi.fn(async () => true),
    loadChannelForWindow: vi.fn(async () => undefined),
    markWindowRead: vi.fn(),
    resolveMessage: vi.fn(async (id: string) => find(id)),
    jumpInWindow: vi.fn(async (key: string, target: { id: string }) => { useAppStore.getState().set({ highlightedMessageId: target.id, highlightIn: key }); }),
    api: scheduledApiStub(),
  };
  setController(c as unknown as Controller);
  return c;
};

let wins: ReturnType<typeof fakeWin>[] = [];
beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  undoSendStorage.saveWindowMs(0);
  resetAppWindowsForTest();
  wins = [];
  setWindowOpener({ open: () => { const w = fakeWin(); wins.push(w); return w as unknown as Window; } });
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'admin'),
    accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'bot', 'agent') },
    channels: [{ id: 'c1', name: 'room', kind: 'standard' } as never, { id: 'c9', name: 'far', kind: 'standard' } as never],
    activeChannelId: 'c1',
    threadRootId: 'o1',
    messages: rows,
  });
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

const view = (over: Partial<WindowView>): WindowView => ({
  kind: 'thread', windowKey: 'thread-m1', channelId: 'c1', threadRootId: 'm1',
  openThread: vi.fn(), closeThread: vi.fn(), openMessage: vi.fn(async () => undefined), ...over,
});

describe('새 창의 메시지 링크', () => {
  it('스레드 창 본문 링크를 누르면 그 창 안에서 가고 메인 자리(채널·스레드)는 그대로다', async () => {
    const c = fakeController();
    render(<AppWindowsHost />);
    act(() => { openAppWindow({ kind: 'thread', channelId: 'c1', rootId: 'm1' }); });
    const popup = wins[0]!.document;
    await waitFor(() => expect(popup.querySelector('[data-testid="body-link"]')).toBeTruthy());
    act(() => { (popup.querySelector('[data-testid="body-link"]') as HTMLElement).click(); });
    await waitFor(() => expect(c.jumpInWindow).toHaveBeenCalledWith('thread-m1', expect.objectContaining({ id: T }), 'thread'));
    expect(c.openMessage).not.toHaveBeenCalled();
    expect(c.openThread).not.toHaveBeenCalled();
    expect(useAppStore.getState().threadRootId).toBe('o1');
    expect(useAppStore.getState().highlightIn).toBe('thread-m1');
  });

  it('스레드 창에서 다른 스레드의 글이면 메인을 옮기지 않고 그 글의 스레드 창을 연다', async () => {
    const c = fakeController();
    await openMessageInWindow(view({}), 'o2');
    expect(c.openMessage).not.toHaveBeenCalled();
    expect(useAppWindows.getState().entries.map((e) => e.key)).toEqual(['thread-o1']);
    expect(c.jumpInWindow).toHaveBeenCalledWith('thread-o1', expect.objectContaining({ id: 'o2' }), 'thread');
  });

  it('채널 창에서 그 채널의 답글이면 이 창의 스레드 패널을 연다', async () => {
    const c = fakeController();
    const v = view({ kind: 'channel', windowKey: 'channel-c1', threadRootId: null });
    await openMessageInWindow(v, 'o2');
    expect(v.openThread).toHaveBeenCalledWith('o1');
    expect(c.jumpInWindow).toHaveBeenCalledWith('channel-c1', expect.objectContaining({ id: 'o2' }), 'thread');
    expect(c.openMessage).not.toHaveBeenCalled();
  });

  it('메인 창은 지금까지대로 컨트롤러의 openMessage 다', async () => {
    const c = fakeController();
    await openMessageInWindow(view({ kind: 'main', windowKey: null }), T);
    expect(c.openMessage).toHaveBeenCalledWith(T);
    expect(c.jumpInWindow).not.toHaveBeenCalled();
  });
});

describe('강조는 그 창의 것만 본다', () => {
  const wrap = (v: WindowView | null) => ({ children }: { children: ReactNode }) =>
    (v ? <WindowViewProvider value={v}>{children}</WindowViewProvider> : <>{children}</>);

  it('새 창의 강조는 메인이 보지 않고, 메인의 강조는 새 창이 보지 않는다', () => {
    fakeController();
    useAppStore.getState().set({ highlightedMessageId: T, highlightIn: 'thread-m1' });
    expect(renderHook(() => useHighlightedId(), { wrapper: wrap(null) }).result.current).toBeNull();
    expect(renderHook(() => useHighlightedId(), { wrapper: wrap(view({})) }).result.current).toBe(T);
    useAppStore.getState().set({ highlightedMessageId: T, highlightIn: null });
    expect(renderHook(() => useIsHighlighted(T), { wrapper: wrap(null) }).result.current).toBe(true);
    expect(renderHook(() => useIsHighlighted(T), { wrapper: wrap(view({})) }).result.current).toBe(false);
  });
});

describe('새 창의 계획판 단계 링크', () => {
  it('그 스레드를 띄운 창이면 그 창의 패널이 받고 메인은 움직이지 않는다', async () => {
    const c = fakeController();
    await openPlanStep({ rootId: 'm1', stepId: 's2', title: null }, view({}));
    expect(useAppStore.getState().planFocus).toMatchObject({ rootId: 'm1', stepId: 's2', window: 'thread-m1' });
    expect(c.openThread).not.toHaveBeenCalled();
    expect(c.openMessage).not.toHaveBeenCalled();
  });

  it('다른 스레드의 단계면 그 스레드 창을 열고 초점을 그 창에 준다', async () => {
    const c = fakeController();
    await openPlanStep({ rootId: 'o1', stepId: 's1', title: null }, view({}));
    expect(useAppWindows.getState().entries.map((e) => e.key)).toEqual(['thread-o1']);
    expect(useAppStore.getState().planFocus).toMatchObject({ rootId: 'o1', window: 'thread-o1' });
    expect(c.openThread).not.toHaveBeenCalled();
    expect(c.openMessage).not.toHaveBeenCalled();
  });

  it('메인 창에서 누르면 지금까지대로 메인이 그 스레드를 연다', async () => {
    const c = fakeController();
    await openPlanStep({ rootId: 'm1', stepId: 's1', title: null }, view({ kind: 'main', windowKey: null, threadRootId: 'o1' }));
    expect(c.openMessage).toHaveBeenCalledWith('m1');
    expect(useAppStore.getState().planFocus).toMatchObject({ rootId: 'm1', window: null });
  });
});

describe('새 창의 「스레드 열기」·「원래 카드 열기」는 메인을 옮기지 않는다(2026-12-09 재발 신고)', () => {
  it('묶음 카드 「원래 카드 열기」의 누름 길은 카드가 놓인 창의 openMessage 를 부른다', async () => {
    const c = fakeController();
    const v = view({});
    await defaultPressDeps(v).openMessage('o2');
    expect(v.openMessage).toHaveBeenCalledWith('o2');
    expect(c.openMessage).not.toHaveBeenCalled();
    // 창을 주지 않으면(메인) 지금까지대로 컨트롤러다.
    await defaultPressDeps().openMessage('o2');
    expect(c.openMessage).toHaveBeenCalledWith('o2');
  });

  it('스레드 창에서 다른 스레드를 열면 그 스레드 창을 열고 메인은 그대로다', () => {
    const c = fakeController();
    openThreadFromWindow(view({}), 'o1', 'c1');
    expect(useAppWindows.getState().entries.map((e) => e.key)).toEqual(['thread-o1']);
    expect(c.openThread).not.toHaveBeenCalled();
    expect(useAppStore.getState().threadRootId).toBe('o1'); // 처음 값 그대로(메인)
  });

  it('스레드 창이 이미 그 스레드면 아무것도 열지 않는다', () => {
    const c = fakeController();
    openThreadFromWindow(view({}), 'm1', 'c1');
    expect(useAppWindows.getState().entries).toEqual([]);
    expect(c.openThread).not.toHaveBeenCalled();
  });

  it('채널 창에서 그 채널의 스레드면 이 창의 패널에, 다른 채널이면 그 스레드 창에 연다', () => {
    const c = fakeController();
    const v = view({ kind: 'channel', windowKey: 'channel-c1', threadRootId: null });
    openThreadFromWindow(v, 'o1', 'c1');
    expect(v.openThread).toHaveBeenCalledWith('o1');
    openThreadFromWindow(v, 'z1', 'c9');
    expect(useAppWindows.getState().entries.map((e) => e.key)).toEqual(['thread-z1']);
    expect(c.openThread).not.toHaveBeenCalled();
  });

  it('스레드 창 안의 묶음 카드 「Open original card」를 누르면 원래 카드의 스레드 창이 열리고 메인은 그대로다', async () => {
    const c = fakeController();
    const bundle = msg('b1', 'c1', 6, 'bundle', 'u2', {
      threadRootId: 'm1',
      meta: { kind: 'askBundle', askBundle: { items: [{ link: true, prompt: '권한을 줄까?', rootId: 'o2', askerId: 'u2', channelId: 'c1', threadRootId: 'o1', options: [{ id: 'a', label: 'A' }, { id: 'b', label: 'B' }] }] } },
    });
    useAppStore.getState().set({ messages: { c1: [...rows.c1, bundle] } });
    render(<AppWindowsHost />);
    act(() => { openAppWindow({ kind: 'thread', channelId: 'c1', rootId: 'm1' }); });
    const popup = wins[0]!.document;
    await waitFor(() => expect(popup.querySelector('[data-testid="card-bundle-row"], [data-testid^="ask-bundle-link-"], [data-testid^="ask-bundle-original-"]')).toBeTruthy());
    act(() => { (popup.querySelector('[data-testid="card-bundle-row"], [data-testid^="ask-bundle-link-"], [data-testid^="ask-bundle-original-"]') as HTMLElement).click(); });
    await waitFor(() => expect(c.jumpInWindow).toHaveBeenCalledWith('thread-o1', expect.objectContaining({ id: 'o2' }), 'thread'));
    expect(c.openMessage).not.toHaveBeenCalled();
    expect(c.openThread).not.toHaveBeenCalled();
    expect(useAppStore.getState().threadRootId).toBe('o1');
    expect(useAppStore.getState().activeChannelId).toBe('c1');
  });
});
