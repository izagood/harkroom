import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, cleanup, waitFor, within, act } from '@testing-library/react';
import type { AttachmentRow, MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { AppWindowsHost } from '../src/components/AppWindowsHost';
import { openAppWindow, resetAppWindowsForTest, setWindowOpener } from '../src/lib/appWindows';
import { acc, chan, msg, scheduledApiStub } from './helpers/fakeApi';
import { undoSendStorage } from '../src/lib/prefs';
import { stubPaneWidth } from './helpers/paneWidth';

/**
 * 새 창(채널·스레드) 안 시안 카드는 **그 창에** 연다 — 메인 창 패널(스토어 `artifactPreview`)로 가지 않는다
 * (2026-12-03 소유자 신고: 새 창에서 누르면 메인 창에 열렸다).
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

const page: AttachmentRow = {
  id: 'p1', filename: 'board.html', contentType: 'text/html', sizeBytes: 2048,
  artifact: { artifactId: 'art-1', version: 1, latestVersion: 1, title: '보드 시안', summary: '', coverAttachmentId: null },
};
const withAtt = (m: MessageRow): MessageRow => ({ ...m, attachments: [page] });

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
    fetchAttachment: vi.fn(async () => new Blob(['x'])),
    openArtifactPreview: vi.fn((a: AttachmentRow) => useAppStore.getState().set({ artifactPreview: a })),
    closeArtifactPreview: vi.fn(() => useAppStore.getState().set({ artifactPreview: null })),
    issuePreview: vi.fn(() => new Promise(() => undefined)),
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
  const me = acc('u1', 'me');
  useAppStore.getState().set({
    me, accounts: { u1: me, u2: acc('u2', 'bot', 'agent') },
    channels: [chan('c1', 'general'), chan('c2', 'side')],
    channelMembers: { c1: [{ accountId: 'u1' } as never] },
    dms: [], connected: true, channelPrefs: {},
    activeChannelId: 'c1',
    messages: {
      c1: [],
      c2: [
        withAtt(msg('s1', 'c2', 1, 'side root', 'u2', { replyCount: 1 })),
        withAtt(msg('s2', 'c2', 2, 'side reply', 'u2', { threadRootId: 's1' })),
      ],
    },
  });
});
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); cleanup(); usePrefsStore.getState().setLocale('system'); });

const click = (el: Element) => act(() => { el.dispatchEvent(new MouseEvent('click', { bubbles: true })); });

describe('새 창 안의 시안 카드', () => {
  it('채널 창: 그 창 안에 패널이 서고 메인 스토어는 그대로다. × 로 닫으면 채널이 돌아온다', async () => {
    const c = fakeController();
    render(<AppWindowsHost />);
    act(() => { openAppWindow({ kind: 'channel', channelId: 'c2' }); });
    const popup = wins[0]!.document.body;
    await waitFor(() => expect(within(popup).getByTestId('artifact-card')).toBeTruthy());
    click(within(popup).getByTestId('artifact-card'));
    await waitFor(() => expect(within(popup).getByTestId('artifact-panel')).toBeTruthy());
    expect(c.openArtifactPreview).not.toHaveBeenCalled();
    expect(useAppStore.getState().artifactPreview).toBeNull();
    expect(document.querySelector('[data-testid="artifact-panel"]')).toBeNull();
    expect(within(popup).getByTestId('artifact-card').getAttribute('data-selected')).toBe('true');
    // 새 창에는 ⤢(덮개)가 없다 — 창을 키우면 된다.
    expect(within(popup).queryByTestId('artifact-panel-expand')).toBeNull();
    click(within(popup).getByTestId('artifact-panel-close'));
    await waitFor(() => expect(within(popup).queryByTestId('artifact-panel')).toBeNull());
    expect(c.closeArtifactPreview).not.toHaveBeenCalled();
  });

  it('스레드 창: 미리보기가 창을 채우고, 닫으면 스레드로 돌아온다', async () => {
    const c = fakeController();
    stubPaneWidth(420);
    render(<AppWindowsHost />);
    act(() => { openAppWindow({ kind: 'thread', channelId: 'c2', rootId: 's1' }); });
    const popup = wins[0]!.document.body;
    await waitFor(() => expect(within(popup).getAllByTestId('artifact-card').length).toBeGreaterThan(0));
    click(within(popup).getAllByTestId('artifact-card')[0]!);
    await waitFor(() => expect(within(popup).getByTestId('artifact-panel')).toBeTruthy());
    // 스레드는 마운트한 채 감춘다(스크롤·포커스 복귀·로컬 상태를 지키려고) — 같은 DOM 노드가 돌아온다.
    const pane = within(popup).getByTestId('thread-pane');
    const body = within(popup).getByTestId('thread-body');
    expect(body.hasAttribute('inert')).toBe(true);
    expect(body.getAttribute('aria-hidden')).toBe('true');
    expect(c.openArtifactPreview).not.toHaveBeenCalled();
    expect(useAppStore.getState().artifactPreview).toBeNull();
    click(within(popup).getByTestId('thread-side-close'));
    await waitFor(() => expect(within(popup).queryByTestId('artifact-panel')).toBeNull());
    expect(within(popup).getByTestId('thread-pane')).toBe(pane);
    expect(body.hasAttribute('inert')).toBe(false);
    expect(body.getAttribute('aria-hidden')).toBeNull();
  });
});
