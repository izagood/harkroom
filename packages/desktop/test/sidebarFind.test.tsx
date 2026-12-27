import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { Sidebar } from '../src/components/Sidebar';
import { Workspace } from '../src/components/Workspace';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc, chan, fakeApi } from './helpers/fakeApi';

/**
 * 찾기 하나(대화 쪽 11판) — 사이드바 맨 위 줄은 **찾기 창을 여는 버튼**이고, 그 창이 채널·사람·에이전트·글을
 * 한 입력으로 찾는다. ⌘K 와 같은 창이다. 줄은 레일이 고른 칸과 무관하게, 스크롤하는 목록 밖에 선다.
 */

const fakeController = () => {
  const c = {
    api: fakeApi(),
    openChannel: vi.fn().mockResolvedValue(undefined),
    openThread: vi.fn(),
    closeThread: vi.fn(),
    startDm: vi.fn(),
    logout: vi.fn(),
    createChannel: vi.fn(),
    updateChannel: vi.fn(),
    setChannelNotifyLevel: vi.fn(),
    toggleChannelStar: vi.fn(),
    archiveChannel: vi.fn(),
    notifyTyping: vi.fn(),
    refreshAccounts: vi.fn().mockResolvedValue(undefined),
    send: vi.fn(),
    loadOlder: vi.fn(),
    goBack: vi.fn().mockResolvedValue(false),
    goForward: vi.fn().mockResolvedValue(false),
  };
  setController(c as unknown as Controller);
  return c;
};

const sidebarProps = {
  onOpenAgentConfig: () => {},
  onOpenProfile: () => {},
  onOpenSearch: () => {},
  collapsed: false,
  onToggleCollapse: () => {},
};

/**
 * 사람·에이전트가 **둘 다** 있고 채널도 둘 있는 상태. 세 종류를 한 입력으로 거는지 보려면
 * 세 종류가 실제로 있어야 한다.
 */
const setup = () => {
  useAppStore.getState().set({
    me: acc('u1', 'admin', 'human', true),
    accounts: {
      u1: acc('u1', 'admin', 'human', true),
      u2: acc('u2', 'deploybot', 'agent'),
      u3: acc('u3', 'deborah'),
    },
    channels: [chan('c1', 'general'), chan('c2', 'deploy-notes')],
    dms: [],
    unread: [],
    online: [],
    connected: true,
    activeChannelId: 'c1',
  });
};

/** 사이드바 줄로 찾기 창을 열고 낱말을 넣는다. */
const openAndType = (value: string) => {
  render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
  fireEvent.click(screen.getByTestId('sidebar-find'));
  fireEvent.change(screen.getByLabelText('찾을 낱말'), { target: { value } });
};

beforeEach(() => {
  localStorage.clear();
  useAppStore.getState().reset();
  usePrefsStore.getState().setLocale('ko');
});

afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
});

describe('찾기가 사이드바 맨 위로', () => {
  it('세 칸 모두에서, 스크롤하는 목록 밖·앞에 선다', () => {
    fakeController();
    setup();
    for (const panel of ['home', 'dm', 'agents'] as const) {
      cleanup();
      render(<Sidebar panel={panel} {...sidebarProps} />);
      const find = screen.getByTestId('sidebar-find');
      const nav = screen.getByRole('navigation', { name: '채널 목록' });
      expect(nav.contains(find), `${panel} 칸: 찾기가 스크롤 상자 안에 있다`).toBe(false);
      expect(find.compareDocumentPosition(nav) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    }
  });

  it('누르면 ⌘K 와 같은 창이 전체 범위로 열리고 커서가 낱말 칸에 간다', () => {
    fakeController();
    setup();
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('sidebar-find'));
    expect(screen.getByRole('dialog', { name: '찾기' })).toBeTruthy();
    expect(document.activeElement).toBe(screen.getByLabelText('찾을 낱말'));
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByRole('dialog', { name: '찾기' })).toBeNull();
    fireEvent.keyDown(document, { key: 'k', metaKey: true });
    expect(screen.getByRole('dialog', { name: '찾기' })).toBeTruthy();
  });

  it('한 번 친 글자가 채널·사람·에이전트를 함께 걸고, 종류를 말한다 — 나는 없다', () => {
    fakeController();
    setup();
    openAndType('de');
    expect(screen.getByTestId('search-group-channels').textContent).toContain('deploy-notes');
    const people = screen.getByTestId('search-group-people').textContent ?? '';
    expect(people).toContain('deborah');
    expect(people).toContain('사람 · @deborah');
    expect(people).toContain('에이전트 · @deploybot');
    fireEvent.change(screen.getByLabelText('찾을 낱말'), { target: { value: 'admin' } });
    expect(screen.queryByTestId('search-account-u1')).toBeNull();
  });

  it('채널을 고르면 그 채널이, 사람·에이전트를 고르면 DM 이 열리고 창이 닫힌다', () => {
    const c = fakeController();
    setup();
    openAndType('deploy');
    fireEvent.click(screen.getByTestId('search-channel-c2'));
    expect(c.openChannel).toHaveBeenCalledWith('c2');
    expect(screen.queryByRole('dialog', { name: '찾기' })).toBeNull();
    // 다시 열면 지난 낱말이 남아 있지 않다.
    fireEvent.click(screen.getByTestId('sidebar-find'));
    expect((screen.getByLabelText('찾을 낱말') as HTMLInputElement).value).toBe('');
    fireEvent.change(screen.getByLabelText('찾을 낱말'), { target: { value: 'deploy' } });
    fireEvent.click(screen.getByTestId('search-account-u2'));
    expect(c.startDm).toHaveBeenCalledWith('u2');
  });

  it('↑↓ 는 채널과 사람을 가로질러 돌고 Enter 가 고른 것을 연다', () => {
    const c = fakeController();
    setup();
    openAndType('de');
    expect(screen.getAllByRole('option').map((el) => el.getAttribute('aria-selected'))).toEqual(['true', 'false', 'false']);
    fireEvent.keyDown(document, { key: 'ArrowUp' });
    fireEvent.keyDown(document, { key: 'Enter' });
    expect(c.startDm).toHaveBeenCalledTimes(1);
    expect(c.openChannel).not.toHaveBeenCalled();
  });

  it('한글 조합 중의 Enter 는 고르지 않는다', () => {
    const c = fakeController();
    setup();
    openAndType('de');
    fireEvent.keyDown(document, { key: 'Enter', isComposing: true });
    expect(c.openChannel).not.toHaveBeenCalled();
    expect(screen.getByRole('dialog', { name: '찾기' })).toBeTruthy();
  });

  it('보관한·숨긴 채널은 「모든 채널 보기」를 눌러야 서고, 무엇인지 글자로 말한다', () => {
    fakeController();
    setup();
    useAppStore.getState().set({
      channels: [chan('c2', 'deploy-notes'), chan('c3', 'deploy-old', null, 'public', { archivedAt: '2026-01-01T00:00:00.000Z' })],
    });
    openAndType('deploy');
    expect(screen.queryByTestId('search-channel-c3')).toBeNull();
    fireEvent.click(screen.getByTestId('search-all-channels'));
    expect(screen.getByTestId('search-channel-c3').textContent).toContain('보관됨');
    fireEvent.click(screen.getByTestId('search-all-channels'));
    expect(screen.queryByTestId('search-channel-c3')).toBeNull();
  });
});
