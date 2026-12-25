import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, cleanup, waitFor, within, act } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { AppWindowsHost } from '../src/components/AppWindowsHost';
import { openAppWindow, resetAppWindowsForTest, setWindowOpener } from '../src/lib/appWindows';
import { setTerminalSinkFactory } from '../src/lib/terminalSink';
import { acc, chan, msg, scheduledApiStub } from './helpers/fakeApi';
import { undoSendStorage } from '../src/lib/prefs';
import { stubPaneWidth } from './helpers/paneWidth';

/**
 * 새 창(채널·스레드) 안에서 연 터미널은 **그 창에** 선다 — 메인 창 패널(스토어 `terminalTarget`)로 가지 않는다
 * (2026-12-04 소유자 신고: 새 창에서 터미널을 열면 메인 창에 떴다. 시안 카드와 같은 까닭이다).
 */
function fakeWin() {
  const doc = document.implementation.createHTMLDocument('popup');
  const win = {
    closed: false, document: doc, focus: vi.fn(), innerWidth: 820,
    close: vi.fn(() => { win.closed = true; }),
    addEventListener: () => undefined, removeEventListener: () => undefined,
  };
  return win;
}

const fakeController = () => {
  const c = {
    openChannel: vi.fn(async () => undefined),
    openThread: vi.fn(async () => undefined),
    closeThread: vi.fn(),
    loadOlder: vi.fn(async () => undefined),
    loadChannelDoc: vi.fn(async () => null),
    loadChannelForWindow: vi.fn(async () => undefined),
    loadThreadForWindow: vi.fn(async () => true),
    markWindowRead: vi.fn(),
    // 패널이 세션을 묻는다 — 답을 주지 않고 붙기 전 단계에 머문다(배치만 본다).
    api: { ...scheduledApiStub(), agentSessions: vi.fn(() => new Promise(() => undefined)) },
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
  setTerminalSinkFactory(() => ({ write: () => undefined, dispose: () => undefined }));
  useAppStore.getState().reset();
  const me = acc('u1', 'me', 'human', true);
  useAppStore.getState().set({
    me, accounts: { u1: me, u2: { ...acc('u2', 'bot', 'agent'), ownerAccountId: 'u1' } },
    channels: [chan('c1', 'general'), chan('c2', 'side')],
    channelMembers: { c1: [{ accountId: 'u1' } as never] },
    dms: [], connected: true, channelPrefs: {},
    activeChannelId: 'c1',
    messages: {
      c1: [],
      c2: [
        msg('s1', 'c2', 1, 'side root', 'u2', { replyCount: 1 }),
        msg('s2', 'c2', 2, 'side reply', 'u2', { threadRootId: 's1' }),
      ],
    },
    gates: [{ sessionId: 'g1', agentAccountId: 'u2', agentHandle: 'bot', channelId: 'c2', threadRootId: 's1', dismissed: false }],
  });
});
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); cleanup(); usePrefsStore.getState().setLocale('system'); });

const click = (el: Element) => act(() => { el.dispatchEvent(new MouseEvent('click', { bubbles: true })); });

describe('새 창 안의 터미널', () => {
  it('채널 창: 메시지의 「터미널 보기」를 누르면 그 창에 서고 메인 스토어는 그대로다. 닫으면 내려간다', async () => {
    fakeController();
    render(<AppWindowsHost />);
    act(() => { openAppWindow({ kind: 'channel', channelId: 'c2' }); });
    const popup = wins[0]!.document.body;
    await waitFor(() => expect(within(popup).getAllByText('터미널 보기').length).toBeGreaterThan(0));
    click(within(popup).getAllByText('터미널 보기')[0]!);
    await waitFor(() => expect(within(popup).getByTestId('terminal-panel')).toBeTruthy());
    expect(useAppStore.getState().terminalTarget).toBeNull();
    expect(document.querySelector('[data-testid="terminal-panel"]')).toBeNull();
    // 연 자리의 관문 카드는 메인에서 열 때처럼 내려간다 — 그 터미널을 연 것이 곧 관문에 응한 것이다.
    expect(useAppStore.getState().gates).toEqual([]);
    // 내린 카드는 `openedGates` 로 옮겨 가 터미널 머리가 관문(붉음)으로 그려진다 — 메인 `appStore.set` 과 같은 규칙.
    expect(useAppStore.getState().openedGates.map((g) => g.sessionId)).toEqual(['g1']);
    expect(within(popup).getByTestId('terminal-scope').textContent).toContain('#side');
    click(within(popup).getByLabelText('터미널 닫기'));
    await waitFor(() => expect(within(popup).queryByTestId('terminal-panel')).toBeNull());
    expect(useAppStore.getState().terminalTarget).toBeNull();
  });

  it('스레드 창: 머리 ⋯ 메뉴로 연 터미널이 창을 채우고, 닫으면 같은 스레드가 돌아온다', async () => {
    fakeController();
    stubPaneWidth(420);
    render(<AppWindowsHost />);
    act(() => { openAppWindow({ kind: 'thread', channelId: 'c2', rootId: 's1' }); });
    const popup = wins[0]!.document.body;
    await waitFor(() => expect(within(popup).getByTestId('thread-menu')).toBeTruthy());
    const pane = within(popup).getByTestId('thread-pane');
    const body = within(popup).getByTestId('thread-body');
    click(within(popup).getByTestId('thread-menu'));
    click(within(popup.querySelector<HTMLElement>('[role="menu"]')!).getByText('터미널 보기').closest('button')!);
    await waitFor(() => expect(within(popup).getByTestId('terminal-panel')).toBeTruthy());
    expect(useAppStore.getState().terminalTarget).toBeNull();
    expect(document.querySelector('[data-testid="terminal-panel"]')).toBeNull();
    // 420 창에는 곁에 둘 폭이 없다 — 폭 손잡이 없이 창을 채우고, 스레드는 마운트한 채 감춘다.
    expect(within(popup).queryByRole('separator')).toBeNull();
    expect(body.hasAttribute('inert')).toBe(true);
    click(within(popup).getByTestId('thread-side-close'));
    await waitFor(() => expect(within(popup).queryByTestId('terminal-panel')).toBeNull());
    expect(within(popup).getByTestId('thread-pane')).toBe(pane);
    expect(body.hasAttribute('inert')).toBe(false);
  });
});
