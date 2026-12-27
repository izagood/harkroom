import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor, within, act } from '@testing-library/react';
import { HOVER_CLOSE_MS, HOVER_OPEN_MS } from '../src/components/CommunitySwitcher';
import type { connectWs } from '../src/lib/ws';
import App from '../src/App';
import { Workspace } from '../src/components/Workspace';
import { CommunitySettings } from '../src/components/settings/CommunitySettings';
import { ProfileSettings } from '../src/components/settings/ProfileSettings';
import { ConnectScreen, type ConnectScreenProps } from '../src/screens/ConnectScreen';
import {
  resetCommunityRegistry,
  useActiveStore,
  useCommunityRegistry,
  type CommunityEntry,
} from '../src/state/communities';
import { setController, startCommunitySession, type Controller } from '../src/state/controller';
import { acc, chan, fakeApi } from './helpers/fakeApi';
import { pendingWorkspace } from '../src/lib/gate';
import { usePrefsStore } from '../src/state/prefsStore';

/**
 * **언어를 한국어로 고정한다.** 이 파일이 재는 것은 언어가 아니라 **그 언어로 표현된
 * 규율**이다 — 문구가 사전을 지나게 된 뒤(i18n 이전)에도 그 규율은 그대로여야 하므로,
 * 한국어 문구를 재는 줄을 지우는 대신 언어를 못 박는다. `gallery.test.tsx`·
 * `skillsSettings.test.tsx`·`agentGrid.test.tsx`·`accountAvatar.test.tsx` 가 세운 선례다.
 */
beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => usePrefsStore.getState().setLocale('system'));

/**
 * 커뮤니티 목록·추가·전환 UI(#165, #163 결정 A).
 *
 * 여기서 지키는 것은 네 가지다:
 * 1. 커뮤니티가 하나인 사람의 화면이 **하나도 바뀌지 않는다**(레일이 없다).
 * 2. 추가 흐름이 `phase` 를 건드리지 않는다 — 건드리면 다른 커뮤니티들의 라이브 연결이
 *    화면과 함께 사라진다. 이것이 이 이슈의 실제 문제다.
 * 3. 제거가 `logout()` 을 부르지 않는다 — 그것은 서버 세션까지 폐기해 **다른 기기**의
 *    세션까지 죽인다.
 * 4. 끊긴 커뮤니티가 목록 안에서 **개별로** 보인다(전역 하나로 뭉치지 않는다).
 *
 * `App` 을 통째로 띄우는 배선 테스트를 반드시 포함한다 — props 를 손으로 넘긴 테스트는
 * 앱에서 죽은 버튼을 초록으로 통과시킨다(이 저장소에서 여러 번 실측됐다).
 */

/** `App` 경로의 `connectWs` 호출을 **센다** — 추가 흐름이 기존 연결을 끊었는지는 수로만 보인다. */
const wsSpy = vi.hoisted(() => ({ count: 0, closed: 0 }));
vi.mock('../src/lib/ws', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../src/lib/ws')>();
  return {
    ...actual,
    connectWs: () => {
      wsSpy.count += 1;
      return { close: () => { wsSpy.closed += 1; }, send: () => {} };
    },
  };
});

function countingWs() {
  const urls: string[] = [];
  const makeWs = ((url: string) => {
    urls.push(url);
    return { close: vi.fn(), send: vi.fn() };
  }) as unknown as typeof connectWs;
  return { makeWs, urls };
}

/**
 * 커뮤니티 한 벌의 가짜 컨트롤러. `logout` 과 `stop` 을 **따로** 둔다 — 제거가 어느 쪽을
 * 부르는지가 이 이슈의 결정 4 그 자체다.
 */
const fakeController = (baseUrl: string) => ({
  api: { baseUrl, probeResponseTime: vi.fn(async () => 48), onAccessChange: vi.fn(() => () => {}), inboxTodayOpen: vi.fn(async () => ({ items: [], truncated: false, counts: null, seenAt: null })) },
  reconnectNow: vi.fn(),
  openChannel: vi.fn(), startDm: vi.fn(), logout: vi.fn(), stop: vi.fn(),
  createChannel: vi.fn(), updateChannel: vi.fn(), goBack: vi.fn(), goForward: vi.fn(),
  setChannelNotifyLevel: vi.fn(), toggleChannelStar: vi.fn(),
  projectionConfig: vi.fn(async () => ({ url: null, source: null, appUrl: null, envUrl: null })),
  setProjectionConfig: vi.fn(async () => ({ url: null, source: null, appUrl: null, envUrl: null })),
  refreshProjection: vi.fn(async () => {}),
}) as unknown as Controller;

/** 화면이 서려면 필요한 최소 상태. 커뮤니티마다 다른 handle·연결 상태를 준다. */
function seed(entry: CommunityEntry, handle: string, connected: boolean): Controller {
  const me = acc('u1', handle, 'human', true);
  entry.store.getState().set({
    me, accounts: { u1: me }, channels: [chan('c1', 'general')], dms: [],
    unread: [], online: [], connected, activeChannelId: null,
  });
  const controller = fakeController(entry.baseUrl);
  useCommunityRegistry.getState().attachController(entry.id, controller);
  return controller;
}

async function community(baseUrl: string, accountId: string, active: boolean) {
  const { makeWs } = countingWs();
  return startCommunitySession({
    baseUrl, token: `t-${accountId}`, accountId, label: null, active,
    api: fakeApi({ baseUrl }), makeWs,
  });
}

const twoCommunities = async () => ({
  a: await community('https://a.example', 'acct-a', true),
  b: await community('https://b.example', 'acct-b', false),
});

const storeSessions = (communities: { accountId: string; baseUrl: string; handle: string }[]) =>
  localStorage.setItem('harkroom.sessions', JSON.stringify({
    active: communities[0]?.accountId ?? null,
    communities: communities.map((c) => ({ ...c, token: `t-${c.accountId}`, label: null })),
  }));

/** 서버 두 대를 흉내내는 `fetch`. 호스트로 갈라 계정을 다르게 준다. */
function serverFetch() {
  const who: Record<string, { id: string; handle: string }> = {
    'https://a.example': { id: 'acct-a', handle: 'me-a' },
    'https://b.example': { id: 'acct-b', handle: 'me-b' },
  };
  return vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    const host = Object.keys(who).find((h) => url.startsWith(h)) ?? 'https://a.example';
    const me = who[host]!;
    const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });
    const account = {
      id: me.id, handle: me.handle, displayName: me.handle, kind: 'human', isAdmin: true,
      disabled: false, deleted: false, status: 'available', statusText: null, ownerAccountId: null,
      avatarAttachmentId: null,
    };
    if (url.endsWith('/auth/login')) return json({ token: `tok-${me.id}` });
    if (url.endsWith('/auth/me')) return json(account);
    if (url.endsWith('/accounts')) return json({ accounts: [account], groups: [] });
    if (url.endsWith('/channels')) return json({ channels: [] });
    if (url.endsWith('/channels/prefs')) return json({ prefs: [] });
    if (url.endsWith('/dms')) return json({ dms: [] });
    if (url.endsWith('/leases')) return json({ leases: [] });
    if (url.includes('/inbox')) return json({ entries: [] });
    if (url.endsWith('/reads')) return json({ reads: [] });
    return json({});
  });
}

const renderWorkspace = () => render(
  <Workspace onLogout={() => {}} onOpenSettings={() => {}} />,
);

/** `App` 을 띄워 설정 › Communities 까지 실제로 눌러 간다. props 를 손으로 넘기지 않는다. */
async function openCommunitySettingsInApp(handle: string) {
  render(<App />);
  expect(await screen.findByTestId('app-header')).toBeTruthy();
  // 내 자리는 `@` 없이 이름만 적는다(#488 A1). 핸들로 행을 고르지 않고 testid 로 집는다 —
  // 이 테스트가 확인하려는 것은 "설정까지 눌러 간다"이지 그 행의 문구가 아니다.
  expect(screen.getByTestId('me-row').textContent).toContain(handle);
  fireEvent.click(screen.getByTestId('me-row'));
  fireEvent.click(await screen.findByRole('menuitem', { name: '설정' }));
  fireEvent.click(await screen.findByRole('button', { name: '참여한 커뮤니티' }));
  expect(await screen.findByRole('heading', { name: '참여한 커뮤니티' })).toBeTruthy();
}

beforeEach(() => {
  resetCommunityRegistry();
  localStorage.clear();
  wsSpy.count = 0;
  wsSpy.closed = 0;
  vi.restoreAllMocks();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.clear();
});

/** [+ 커뮤니티 추가] 메뉴에서 한 줄을 고른다. */
const pickAdd = (name: string) => {
  fireEvent.click(screen.getByTestId('community-add-menu'));
  fireEvent.click(screen.getByRole('menuitem', { name }));
};
/** 커뮤니티 줄의 ⋯ 메뉴에서 한 줄을 고른다. */
const pickMore = (row: HTMLElement, name: string) => {
  fireEvent.click(within(row).getByTestId(/^community-more-/));
  fireEvent.click(within(row).getByRole('menuitem', { name }));
};

/** 전환 팝오버를 **고정으로** 연다(타일 클릭). */
const openSwitcher = () => {
  fireEvent.click(screen.getByTestId('rail-community-mark'));
  return screen.getByTestId('community-switcher');
};

/** 안 읽은 멘션 하나(나를 막는 것). */
const mention = (id: number) => ({
  id, messageId: `m${id}`, reason: 'mention' as const, readAt: null, channelId: 'c1',
  authorId: 'u9', body: '', meta: {}, createdAt: '2024-01-01T00:00:00.000Z', threadRootId: null,
});

describe('커뮤니티 전환기 — 레일 하나 + 팝오버 (#165, 2026-09-30 레일 통합 안 A)', () => {
  it('1. 커뮤니티가 몇 개든 왼쪽 기둥은 레일 하나다 — 별도 커뮤니티 레일이 없다', async () => {
    const a = await community('https://a.example', 'acct-a', true);
    seed(a, 'me-a', true);
    renderWorkspace();
    expect(screen.queryByTestId('community-rail')).toBeNull();
    expect(screen.getByTestId('rail-community-mark')).toBeTruthy();

    cleanup();
    const b = await community('https://b.example', 'acct-b', false);
    seed(b, 'me-b', true);
    renderWorkspace();
    // 둘이 되어도 56px 기둥이 새로 서지 않는다 — 타일도 하나(지금 커뮤니티)다.
    expect(screen.queryByTestId('community-rail')).toBeNull();
    expect(screen.queryByTestId('community-rail-titlebar')).toBeNull();
    expect(screen.getAllByTestId('rail-community-mark')).toHaveLength(1);
    expect(screen.getAllByTestId('rail-titlebar')).toHaveLength(1);
  });

  it('2. 팝오버 행마다 커뮤니티 하나 — 지금 것이 구분되고, 접근 가능한 이름에 상태가 들어 있다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', false);
    renderWorkspace();

    const pop = openSwitcher();
    const rows = within(pop).getAllByRole('menuitem').filter((el) => el.dataset.testid?.startsWith('community-tile-'));
    expect(rows).toHaveLength(2);
    expect(within(pop).getByTestId(`community-tile-${a.id}`).textContent).toContain('a.example');
    // 상태를 색·점으로만 말하지 않는다.
    expect(within(pop).getByLabelText('a.example — 연결됨')).toBeTruthy();
    expect(within(pop).getByLabelText('b.example — 연결 안 됨')).toBeTruthy();
    expect(screen.getByTestId(`community-tile-${a.id}`).getAttribute('aria-current')).toBe('true');
    expect(screen.getByTestId(`community-tile-${b.id}`).getAttribute('aria-current')).toBeNull();
    // 단축키는 등록 순서를 따른다.
    expect(screen.getByTestId(`community-tile-${a.id}`).textContent).toContain('지금 여기');
    expect(screen.getByTestId(`community-tile-${b.id}`).getAttribute('aria-keyshortcuts')).toBe('Alt+Meta+2');
  });

  it('2b. 하나뿐이면 팝오버에 행 하나와 「커뮤니티 추가」 — 단축키 숫자는 없다', async () => {
    const a = await community('https://a.example', 'acct-a', true);
    seed(a, 'me-a', true);
    const onOpenSettings = vi.fn();
    render(<Workspace onLogout={() => {}} onOpenSettings={onOpenSettings} />);

    const pop = openSwitcher();
    expect(within(pop).getByTestId(`community-tile-${a.id}`).textContent).not.toContain('⌥⌘');
    fireEvent.click(within(pop).getByText('커뮤니티 추가'));
    expect(onOpenSettings).toHaveBeenCalledWith('communities');
    expect(screen.queryByTestId('community-switcher')).toBeNull();
  });

  it('3. 행을 누르면 활성이 바뀌고 useActiveStore 가 다른 스토어를 돌려준다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);
    storeSessions([
      { accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' },
      { accountId: 'acct-b', baseUrl: 'https://b.example', handle: 'me-b' },
    ]);

    renderWorkspace();
    expect(useActiveStore.getState().me?.handle).toBe('me-a');

    openSwitcher();
    fireEvent.click(screen.getByTestId(`community-tile-${b.id}`));

    await waitFor(() => expect(useCommunityRegistry.getState().activeId).toBe(b.id));
    expect(useActiveStore.getState().me?.handle).toBe('me-b');
    expect(screen.queryByTestId('community-switcher')).toBeNull();
    // 보관본의 활성도 함께 옮긴다 — 안 그러면 다음 기동마다 예전 커뮤니티로 돌아간다.
    await waitFor(() => {
      const stored = JSON.parse(localStorage.getItem('harkroom.sessions')!) as { active: string };
      expect(stored.active).toBe('acct-b');
    });
    // 레일 타일은 이제 b 를 말한다.
    expect(screen.getByTestId('rail-community-mark').getAttribute('aria-label')).toContain('b.example');
  });

  it('3b. ⌥⌘숫자로 바꾼다 — ⌘숫자(레일 칸)와 부딪히지 않는다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);
    renderWorkspace();

    // macOS 는 ⌥ 를 누르면 e.key 가 `™` 같은 글자가 된다 — e.code 로 읽어야 한다.
    fireEvent.keyDown(document, { key: '™', code: 'Digit2', metaKey: true, altKey: true });
    await waitFor(() => expect(useCommunityRegistry.getState().activeId).toBe(b.id));

    // ⌘2 는 여전히 칸(DM)이다 — 커뮤니티는 그대로.
    fireEvent.keyDown(document, { key: '2', code: 'Digit2', metaKey: true });
    expect(useCommunityRegistry.getState().activeId).toBe(b.id);
    expect(screen.getByTestId('rail-dm').getAttribute('aria-current')).toBe('page');

    // 없는 번호는 무시한다.
    fireEvent.keyDown(document, { key: '£', code: 'Digit3', metaKey: true, altKey: true });
    expect(useCommunityRegistry.getState().activeId).toBe(b.id);

    fireEvent.keyDown(document, { key: '¡', code: 'Digit1', metaKey: true, altKey: true });
    await waitFor(() => expect(useCommunityRegistry.getState().activeId).toBe(a.id));
  });

  it('4. 호버하면 클릭했을 때와 같은 팝오버가 미리 서고, 떠나면 닫힌다', async () => {
    vi.useFakeTimers();
    try {
      const { a, b } = await twoCommunities();
      seed(a, 'me-a', true);
      seed(b, 'me-b', true);
      renderWorkspace();
      const composer = document.createElement('input');
      document.body.appendChild(composer);
      composer.focus();

      const tile = screen.getByTestId('rail-community-mark');
      fireEvent.mouseEnter(tile.parentElement!);
      // 스쳐 지나가는 포인터에는 열리지 않는다.
      expect(screen.queryByTestId('community-switcher')).toBeNull();
      act(() => { vi.advanceTimersByTime(HOVER_OPEN_MS); });
      const pop = screen.getByTestId('community-switcher');
      expect(pop.dataset.mode).toBe('hover');
      // 같은 내용이다 — 행 둘 + 추가 + 관리.
      expect(within(pop).getAllByRole('menuitem')).toHaveLength(4);
      // 미리보기는 포커스를 빼앗지 않는다(컴포저에서 입력 중일 수 있다).
      expect(document.activeElement).toBe(composer);

      // 타일 → 팝오버로 옮기는 사이(틈)에는 닫히지 않는다.
      fireEvent.mouseLeave(tile.parentElement!);
      act(() => { vi.advanceTimersByTime(HOVER_CLOSE_MS - 50); });
      fireEvent.mouseEnter(tile.parentElement!);
      act(() => { vi.advanceTimersByTime(HOVER_CLOSE_MS * 2); });
      expect(screen.getByTestId('community-switcher')).toBeTruthy();

      // 정말 떠나면 닫힌다.
      fireEvent.mouseLeave(tile.parentElement!);
      act(() => { vi.advanceTimersByTime(HOVER_CLOSE_MS); });
      expect(screen.queryByTestId('community-switcher')).toBeNull();
      composer.remove();
    } finally {
      vi.useRealTimers();
    }
  });

  it('5. 클릭하면 고정된다 — 포인터가 떠나도 남고, 바깥 클릭·Esc 로 닫힌다', async () => {
    vi.useFakeTimers();
    try {
      const { a, b } = await twoCommunities();
      seed(a, 'me-a', true);
      seed(b, 'me-b', true);
      renderWorkspace();
      const tile = screen.getByTestId('rail-community-mark');

      // 호버로 미리 선 것을 누르면 그 자리에서 고정된다.
      fireEvent.mouseEnter(tile.parentElement!);
      act(() => { vi.advanceTimersByTime(HOVER_OPEN_MS); });
      fireEvent.click(tile);
      expect(screen.getByTestId('community-switcher').dataset.mode).toBe('pinned');
      expect(tile.getAttribute('aria-expanded')).toBe('true');
      // 고정으로 열면 지금 커뮤니티 행에 포커스가 간다.
      expect(document.activeElement).toBe(screen.getByTestId(`community-tile-${a.id}`));
      // ↓ 로 다음 행.
      fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' });
      expect(document.activeElement).toBe(screen.getByTestId(`community-tile-${b.id}`));

      fireEvent.mouseLeave(tile.parentElement!);
      act(() => { vi.advanceTimersByTime(HOVER_CLOSE_MS * 3); });
      expect(screen.getByTestId('community-switcher')).toBeTruthy();

      // 팝오버 안을 눌러도 닫히지 않는다.
      fireEvent.mouseDown(screen.getByTestId('community-switcher'));
      expect(screen.getByTestId('community-switcher')).toBeTruthy();
      // 바깥을 누르면 닫힌다.
      fireEvent.mouseDown(document.body);
      expect(screen.queryByTestId('community-switcher')).toBeNull();

      // 다시 고정 → Esc 로 닫히고 포커스는 타일로 돌아간다.
      fireEvent.click(tile);
      expect(screen.getByTestId('community-switcher')).toBeTruthy();
      fireEvent.keyDown(document, { key: 'Escape' });
      expect(screen.queryByTestId('community-switcher')).toBeNull();
      expect(document.activeElement).toBe(tile);

      // 고정된 채로 타일을 다시 누르면 닫힌다.
      fireEvent.click(tile);
      fireEvent.click(tile);
      expect(screen.queryByTestId('community-switcher')).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it('5b. 마우스로 고정하면 행이 아니라 메뉴에 포커스 — 행에 테두리가 안 서고, ↓ 는 지금 행 다음부터', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);
    renderWorkspace();

    fireEvent.click(screen.getByTestId('rail-community-mark'), { detail: 1 });
    const pop = screen.getByTestId('community-switcher');
    expect(pop.dataset.mode).toBe('pinned');
    expect(document.activeElement).toBe(pop);
    fireEvent.keyDown(pop, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(screen.getByTestId(`community-tile-${b.id}`));
  });

  it('5c. 팝오버는 레일 오른쪽 바깥에 선다 — 타일 아래 칸(Home·DM…)을 덮지 않는다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);
    renderWorkspace();

    const pop = openSwitcher();
    // 기준은 레일 몸통이다 — 타일을 감싼 것이 `relative` 면 팝오버가 타일 밑에 붙는다.
    const wrap = screen.getByTestId('rail-community-mark').parentElement!;
    expect(wrap.className).not.toContain('relative');
    expect(wrap.parentElement!.className).toContain('relative');
    expect(pop.className).toContain('left-full');
    expect(pop.className).not.toContain('top-full');
  });

  it('6. 다른 커뮤니티에 나를 기다리는 것이 있으면 타일에 점, 수는 팝오버 행에 — 지금 커뮤니티 수는 Home 배지', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);
    a.store.getState().set({ unread: [mention(1)] });
    renderWorkspace();

    // 지금 커뮤니티의 것은 점이 아니다(Home 배지가 센다).
    expect(screen.queryByTestId('rail-community-dot')).toBeNull();
    expect(screen.getByTestId('rail-home-badge').textContent).toBe('1');

    act(() => { b.store.getState().set({ unread: [mention(2), mention(3), mention(4)] }); });
    expect(screen.getByTestId('rail-community-dot')).toBeTruthy();
    expect(screen.getByTestId('rail-community-mark').getAttribute('aria-label'))
      .toBe('a.example — 연결됨, 다른 커뮤니티에 안 읽은 멘션·DM 3개');

  });

  it('6b. 다른 커뮤니티의 내 차례는 메뉴를 열 때 한 번 묻고 그 줄에 적는다 — 지금 커뮤니티는 묻지 않는다', async () => {
    const { a, b } = await twoCommunities();
    const ca = seed(a, 'me-a', true);
    const cb = seed(b, 'me-b', true);
    vi.mocked(cb.api.inboxTodayOpen).mockResolvedValue({ items: [{}, {}, {}], truncated: false, counts: null, seenAt: null } as never);
    renderWorkspace();
    expect(cb.api.inboxTodayOpen).not.toHaveBeenCalled();
    const before = vi.mocked(ca.api.inboxTodayOpen).mock.calls.length;

    openSwitcher();
    expect((await screen.findByTestId(`community-turns-${b.id}`)).textContent).toContain('내 차례 3');
    expect(screen.getByTestId(`community-tile-${b.id}`).getAttribute('aria-label')).toContain('내 차례 3');
    expect(cb.api.inboxTodayOpen).toHaveBeenCalledTimes(1);
    expect(vi.mocked(ca.api.inboxTodayOpen).mock.calls.length).toBe(before);
    expect(screen.queryByTestId(`community-turns-${a.id}`)).toBeNull();
  });

  it('6c. 내 차례를 못 받으면 0 처럼 비우지 않고 모른다고 적고, 길이 없는 옛 서버(404)면 아무 말도 안 한다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    const cb = seed(b, 'me-b', true);
    vi.mocked(cb.api.inboxTodayOpen).mockRejectedValueOnce(new Error('offline')).mockRejectedValueOnce({ status: 404 });
    renderWorkspace();
    openSwitcher();
    expect((await screen.findByTestId(`community-turns-${b.id}`)).textContent).toContain('내 차례 확인 안 됨');
    fireEvent.click(screen.getByTestId('rail-community-mark'));
    openSwitcher();
    await waitFor(() => expect(cb.api.inboxTodayOpen).toHaveBeenCalledTimes(2));
    expect(screen.queryByTestId(`community-turns-${b.id}`)).toBeNull();
  });

  it('6d. 끊긴 줄의 [다시 연결]은 그 커뮤니티만 다시 붙인다 — 화면은 안 옮기고 메뉴도 안 닫힌다', async () => {
    const { a, b } = await twoCommunities();
    const ca = seed(a, 'me-a', true);
    const cb = seed(b, 'me-b', false);
    renderWorkspace();
    openSwitcher();
    expect(screen.queryByTestId(`community-reconnect-${a.id}`)).toBeNull();
    const button = screen.getByTestId(`community-reconnect-${b.id}`);
    fireEvent.click(button);
    fireEvent.click(button);
    expect((cb as unknown as { reconnectNow: unknown }).reconnectNow).toHaveBeenCalledTimes(1);
    expect((ca as unknown as { reconnectNow: unknown }).reconnectNow).not.toHaveBeenCalled();
    expect(button.textContent).toBe('연결하는 중');
    expect(useCommunityRegistry.getState().activeId).toBe(a.id);
    expect(cb.api.inboxTodayOpen).not.toHaveBeenCalled();
  });

  it('8. 끊긴 커뮤니티의 행에만 상태 표시가 붙고, 로그아웃 안내에 옛 문구가 없다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', false);

    renderWorkspace();
    // 지금 커뮤니티(a)는 붙어 있다 — 레일 타일에 끊김 점이 없다.
    expect(screen.queryByTestId('rail-community-offline')).toBeNull();

    openSwitcher();
    // "셋 중 하나가 끊겼다" 를 전역 하나로 뭉개지 않는다 — 끊긴 것에만 붙고, 글자로 적는다.
    expect(screen.getByTestId(`community-offline-${b.id}`).textContent).toBe('연결 안 됨');
    expect(screen.queryByTestId(`community-offline-${a.id}`)).toBeNull();

    cleanup();
    // 로그아웃은 프로필 한 곳이다(UX ⑥b-3, Connection 은 커뮤니티로 흡수됐다).
    render(<ProfileSettings onSignOut={() => {}} />);

    // (A) 아래서 거짓 문장이 된 옛 문구가 화면에 남아 있으면 안 된다.
    expect(screen.queryByText('Use a different server')).toBeNull();
    expect(screen.queryByText('Sign out to enter another server address.')).toBeNull();
    // "이 커뮤니티에서 로그아웃" 도 거짓이었다 — 명시적 로그아웃은 이 기기의 세션을 **전부** 비운다
    // (`controller.logout` → `clearLocal()` → `sessionStore.clear()`). 안내가 그 사실을 적는다.
    expect(screen.queryByText('이 커뮤니티에서 로그아웃')).toBeNull();
    expect(screen.getByText(/이 기기에 더해 둔 커뮤니티가 모두 빠지고/)).toBeTruthy();
  });
});

describe('커뮤니티 추가 (#165 결정 3)', () => {
  it('4. 추가 모달을 열고 닫아도 phase 가 그대로다 — 기존 연결이 끊기지 않는다 (App 배선)', async () => {
    storeSessions([{ accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' }]);
    vi.stubGlobal('fetch', serverFetch());

    await openCommunitySettingsInApp('me-a');
    expect(wsSpy.count).toBe(1);

    pickAdd('다른 커뮤니티에 로그인');
    expect(await screen.findByText('다른 커뮤니티에 로그인')).toBeTruthy();

    // **설정 화면이 그대로 서 있다.** `phase` 를 `connect` 로 되돌렸다면 이 화면 자체가
    // 사라지고 접속 화면 하나만 남는다 — 그것이 이 이슈가 막는 결함이다.
    expect(screen.getByRole('heading', { name: '참여한 커뮤니티' })).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: '취소' }));
    await waitFor(() => expect(screen.queryByText('다른 커뮤니티에 로그인')).toBeNull());

    // 워크스페이스로 돌아갈 수 있고(= 세션이 살아 있다), 연결을 다시 맺지도 끊지도 않았다.
    fireEvent.click(screen.getByText(/앱으로 돌아가기/));
    expect(await screen.findByTestId('app-header')).toBeTruthy();
    expect(wsSpy.count).toBe(1);
    expect(wsSpy.closed).toBe(0);
  });

  it('5a. add 모드는 onAdded 로 올려 보내고 초기 흐름의 onConnected 를 부르지 않으며, bootstrap 진입점이 없다', async () => {
    vi.stubGlobal('fetch', serverFetch());
    const onAdded = vi.fn();
    const onConnected = vi.fn();
    // `onConnected` 는 add 모드의 타입에 없다 — 그래도 넘겨 두고 **불리지 않음**을 본다.
    render(<ConnectScreen {...({
      mode: 'add', onAdded, onCancel: () => {}, onConnected,
    } as unknown as ConnectScreenProps)} />);

    // 이미 서버가 있는 사람이 새 서버를 부트스트랩하는 것은 다른 일이다 — 감춘다.
    expect(screen.queryByText('처음 쓰는 서버 — 관리자 계정 만들기')).toBeNull();
    // 초대 가입은 남는다 — 초대받은 커뮤니티를 하나 더 붙이는 것은 같은 일이다.
    expect(screen.getByText('초대 코드로 이 커뮤니티에 들어가기')).toBeTruthy();

    fireEvent.change(screen.getByLabelText('서버 주소'), { target: { value: 'https://b.example' } });
    fireEvent.change(screen.getByLabelText('로그인 ID'), { target: { value: 'me-b' } });
    fireEvent.change(screen.getByLabelText('비밀번호'), { target: { value: 'pw123456' } });
    fireEvent.click(screen.getByRole('button', { name: '로그인' }));

    await waitFor(() => expect(onAdded).toHaveBeenCalledTimes(1));
    expect(onAdded.mock.calls[0]![2]).toBe('acct-b');
    expect(onConnected).not.toHaveBeenCalled();
  });

  it('5b. 추가 성공이 레지스트리에 등록하고, 활성은 그대로다', async () => {
    const a = await community('https://a.example', 'acct-a', true);
    seed(a, 'me-a', true);
    storeSessions([{ accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' }]);
    vi.stubGlobal('fetch', serverFetch());

    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    pickAdd('다른 커뮤니티에 로그인');
    fireEvent.change(screen.getByLabelText('서버 주소'), { target: { value: 'https://b.example' } });
    fireEvent.change(screen.getByLabelText('로그인 ID'), { target: { value: 'me-b' } });
    fireEvent.change(screen.getByLabelText('비밀번호'), { target: { value: 'pw123456' } });
    fireEvent.click(screen.getByRole('button', { name: '로그인' }));

    await waitFor(() => expect(useCommunityRegistry.getState().entries).toHaveLength(2));
    const entries = useCommunityRegistry.getState().entries;
    expect(entries[1]!.baseUrl).toBe('https://b.example');
    expect(entries[1]!.accountId).toBe('acct-b');
    // 추가는 **전환이 아니다** — 보고 있는 커뮤니티가 바뀌면 사람은 자기 대화를 잃는다.
    expect(useCommunityRegistry.getState().activeId).toBe(a.id);
    // 보관본에도 들어간다(다음 기동에 되살아난다).
    await waitFor(() => {
      const stored = JSON.parse(localStorage.getItem('harkroom.sessions')!) as { communities: unknown[] };
      expect(stored.communities).toHaveLength(2);
    });
  });
  /**
   * 추가가 **폼 밖에서** 막히는 두 경우. 겹창이 목록을 덮으므로, 그 문구를 목록 쪽에만
   * 적으면 사람 눈에는 "로그인을 눌렀는데 아무 일도 없다" 가 된다 — 이 저장소가 반복해서
   * 잡아 온 '눌러도 아무 일이 없는 버튼'의 오류 버전이다.
   */
  it('5c. 이미 이 기기에 있는 커뮤니티를 다시 추가하면 겹창 안에서 그 이유를 말한다', async () => {
    const a = await community('https://a.example', 'acct-a', true);
    seed(a, 'me-a', true);
    storeSessions([{ accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' }]);
    vi.stubGlobal('fetch', serverFetch());

    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    pickAdd('다른 커뮤니티에 로그인');
    // 같은 서버 = 같은 계정(acct-a) 이다.
    fireEvent.change(screen.getByLabelText('서버 주소'), { target: { value: 'https://a.example' } });
    fireEvent.change(screen.getByLabelText('로그인 ID'), { target: { value: 'me-a' } });
    fireEvent.change(screen.getByLabelText('비밀번호'), { target: { value: 'pw123456' } });
    fireEvent.click(screen.getByRole('button', { name: '로그인' }));

    // 문구가 **겹창 안**에 있어야 한다. 목록 쪽에만 있으면 겹창이 덮어 보이지 않는다.
    const dialog = await screen.findByRole('dialog', { name: '커뮤니티 추가' });
    await waitFor(() => expect(
      within(dialog).getByText('이 커뮤니티는 이미 이 기기에 있다.'),
    ).toBeTruthy());

    // 목록도 늘지 않고, 겹창도 닫히지 않는다 — 사람이 서버 주소를 고쳐 다시 시도할 자리다.
    expect(useCommunityRegistry.getState().entries).toHaveLength(1);
    expect(screen.getByText('다른 커뮤니티에 로그인')).toBeTruthy();
  });

  it('5d. 세션 시작이 실패한 커뮤니티는 목록에 남지 않는다', async () => {
    const a = await community('https://a.example', 'acct-a', true);
    seed(a, 'me-a', true);

    // 남기면 전환기 레일에 영원히 끊긴 타일이 서고, 사용자는 그것을 뺄 이유를 알 수 없다.
    await expect(startCommunitySession({
      baseUrl: 'https://b.example', token: 't-b', accountId: 'acct-b', label: null, active: false,
      api: fakeApi({ me: vi.fn(async () => { throw new Error('nope'); }) }),
      makeWs: countingWs().makeWs,
    })).rejects.toThrow('nope');

    expect(useCommunityRegistry.getState().entries).toHaveLength(1);
    expect(useCommunityRegistry.getState().activeId).toBe(a.id);
  });
});

/**
 * 설정 › Communities 의 「커뮤니티 만들기」. 만들기는 최초 진입(로그아웃 뒤 첫 화면)에만 있었다 —
 * 들어와 있는 사람은 로그아웃해야 만들 수 있었다. 같은 `ConnectScreen` 만들기 흐름을 겹창으로 연다.
 *
 * 지키는 것: ① 다른 커뮤니티의 연결이 끊기지 않는다 ② 만든 커뮤니티로 옮겨 간다(추가와 다르다)
 * ③ 복구 키 단계에서는 바깥 클릭·Esc 로 겹창이 닫히지 않는다(그 키는 다시 볼 수 없다).
 */
describe('커뮤니티 만들기 — 설정 › Communities', () => {
  const GATE = 'https://gate.example';
  const NEW = 'https://new.example';
  const KEY = ['hrk1', 'new', 'k1', 'A'.repeat(43), 'abcd'].join('.');

  /** 서버 두 대(a·b) 위에 gate 와 만들어질 커뮤니티(new)를 얹는다. */
  function createFetch(opts: { recoveryKey?: string } = {}) {
    const base = serverFetch();
    return vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });
      if (url === `${GATE}/api/workspaces`) {
        return json({
          jobId: 'job-n', name: 'new', url: NEW, claimToken: 'claim_n',
          ...(opts.recoveryKey ? { recoveryKey: opts.recoveryKey } : {}),
        }, 202);
      }
      if (url.startsWith(`${GATE}/api/workspaces/job-n`)) return json({ status: 'ready', message: '준비됨', url: NEW, done: true });
      if (url.startsWith(NEW)) {
        const account = {
          id: 'acct-n', handle: 'owner', displayName: 'owner', kind: 'human', isAdmin: true,
          disabled: false, deleted: false, status: 'available', statusText: null, ownerAccountId: null,
          avatarAttachmentId: null,
        };
        if (url.endsWith('/claim')) return json({ id: 'acct-n' }, 201);
        if (url.endsWith('/auth/login')) return json({ token: 'tok-n' });
        if (url.endsWith('/auth/me')) return json(account);
        if (url.endsWith('/accounts')) return json({ accounts: [account], groups: [] });
        if (url.endsWith('/channels')) return json({ channels: [] });
        if (url.endsWith('/channels/prefs')) return json({ prefs: [] });
        if (url.endsWith('/dms')) return json({ dms: [] });
        if (url.endsWith('/leases')) return json({ leases: [] });
        if (url.includes('/inbox')) return json({ entries: [] });
        if (url.endsWith('/reads')) return json({ reads: [] });
        return json({});
      }
      return base(input);
    });
  }

  const fillCreate = (dialog: HTMLElement) => {
    fireEvent.change(within(dialog).getByLabelText('커뮤니티 만드는 서비스 주소'), { target: { value: GATE } });
    fireEvent.change(within(dialog).getByLabelText('커뮤니티 이름'), { target: { value: 'new' } });
    fireEvent.change(within(dialog).getByLabelText('만들기 코드'), { target: { value: 'hrg_ok' } });
    fireEvent.change(within(dialog).getByLabelText('이메일'), { target: { value: 'me@example.com' } });
    fireEvent.click(within(dialog).getByRole('button', { name: '커뮤니티 만들기' }));
  };

  const claim = async (dialog: HTMLElement) => {
    const submit = await within(dialog).findByRole('button', { name: '관리자 계정 만들기' });
    fireEvent.change(within(dialog).getByLabelText('로그인 ID'), { target: { value: 'owner' } });
    fireEvent.change(within(dialog).getByLabelText('불리는 이름 (@)'), { target: { value: 'owner' } });
    fireEvent.change(within(dialog).getByLabelText('비밀번호'), { target: { value: 'pw123456' } });
    fireEvent.click(submit);
  };

  it('1. 만들고 클레임하면 그 커뮤니티로 옮겨 가고, 원래 커뮤니티의 연결은 그대로다 (App 배선)', async () => {
    storeSessions([{ accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' }]);
    vi.stubGlobal('fetch', createFetch());

    await openCommunitySettingsInApp('me-a');
    expect(wsSpy.count).toBe(1);

    // [+ 커뮤니티 추가]를 누르면 로그인과 만들기가 함께 선다.
    pickAdd('새 커뮤니티 만들기');
    const dialog = await screen.findByRole('dialog', { name: '새 커뮤니티 만들기' });
    // 로그인 폼이 아니라 만들기 폼으로 바로 열린다. 빈 폼에서 돌아갈 「로그인」은 없다 — 나가는 길은 취소다.
    expect(within(dialog).getByLabelText('커뮤니티 만드는 서비스 주소')).toBeTruthy();
    expect(within(dialog).queryByLabelText('서버 주소')).toBeNull();
    expect(within(dialog).queryByRole('button', { name: '로그인으로 돌아가기' })).toBeNull();
    // 설정 화면은 그대로 서 있다(phase 를 connect 로 되돌리지 않았다).
    expect(screen.getByRole('heading', { name: '참여한 커뮤니티' })).toBeTruthy();

    fillCreate(dialog);
    await claim(dialog);

    await waitFor(() => expect(useCommunityRegistry.getState().entries).toHaveLength(2));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    const { entries, activeId } = useCommunityRegistry.getState();
    const created = entries.find((e) => e.accountId === 'acct-n')!;
    expect(created.baseUrl).toBe(NEW);
    // **만든 커뮤니티로 옮겨 갔다** — 추가(5b)와 다른 점이다.
    expect(activeId).toBe(created.id);
    const stored = JSON.parse(localStorage.getItem('harkroom.sessions')!) as {
      active: string; communities: { accountId: string }[];
    };
    expect(stored.communities.map((c) => c.accountId)).toEqual(['acct-a', 'acct-n']);
    expect(stored.active).toBe('acct-n');
    // 원래 커뮤니티는 목록에 남고 연결도 끊기지 않았다 — 새 커뮤니티의 연결 하나만 더 생겼다.
    expect(entries.some((e) => e.accountId === 'acct-a')).toBe(true);
    expect(wsSpy.closed).toBe(0);
    expect(wsSpy.count).toBe(2);
  });

  it('2. 복구 키 단계에서는 바깥 클릭·Esc 로 닫히지 않는다 — 저장을 확인한 뒤에야 놓아 준다', async () => {
    const a = await community('https://a.example', 'acct-a', true);
    seed(a, 'me-a', true);
    vi.stubGlobal('fetch', createFetch({ recoveryKey: KEY }));

    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    pickAdd('새 커뮤니티 만들기');
    const dialog = await screen.findByRole('dialog', { name: '새 커뮤니티 만들기' });
    fillCreate(dialog);
    expect((await within(dialog).findByTestId('recovery-key-value')).textContent).toBe(KEY);

    // 바깥(겹창 배경)을 누르고 Esc 를 쳐도 그대로다. 취소 버튼도 없다.
    fireEvent.click(dialog.parentElement!);
    fireEvent.keyDown(dialog, { key: 'Escape' });
    expect(screen.getByRole('dialog', { name: '새 커뮤니티 만들기' })).toBeTruthy();
    expect(within(dialog).queryByRole('button', { name: '취소' })).toBeNull();

    fireEvent.click(within(dialog).getByRole('checkbox'));
    fireEvent.click(within(dialog).getByRole('button', { name: '계속' }));
    // 키를 받은 뒤에는 원래대로 닫을 수 있다 — 만들던 것은 보관본에 남아 다시 열면 이어받는다.
    await within(dialog).findByRole('button', { name: '관리자 계정 만들기' });
    fireEvent.keyDown(dialog, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());

    pickAdd('새 커뮤니티 만들기');
    const again = await screen.findByRole('dialog', { name: '새 커뮤니티 만들기' });
    expect(await within(again).findByText(NEW)).toBeTruthy();
    expect(await within(again).findByRole('button', { name: '관리자 계정 만들기' })).toBeTruthy();
    // 키는 다시 나오지 않는다(R1).
    expect(within(again).queryByTestId('recovery-key-step')).toBeNull();
  });

  it('3. 로그인으로 연 「커뮤니티 추가」 겹창은 만들던 것을 들이밀지 않는다', async () => {
    const a = await community('https://a.example', 'acct-a', true);
    seed(a, 'me-a', true);
    pendingWorkspace.write({ gateUrl: GATE, jobId: 'job-n', claimToken: 'claim_n', url: NEW, name: 'new' });
    vi.stubGlobal('fetch', createFetch());

    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    pickAdd('다른 커뮤니티에 로그인');
    const dialog = await screen.findByRole('dialog', { name: '커뮤니티 추가' });
    expect(within(dialog).getByLabelText('서버 주소')).toBeTruthy();
    expect(within(dialog).queryByText(NEW)).toBeNull();
    // 보관본은 지우지 않는다 — 「커뮤니티 만들기」로 열면 이어받는다.
    expect(pendingWorkspace.read()?.claimToken).toBe('claim_n');
  });
});

describe('커뮤니티 제거 (#165 결정 4)', () => {
  it('확인창이 주소와 로그인 ID 로 대상을 가르고, 암호화되지 않은 주소는 그대로 보인다', async () => {
    const a = await community('https://a.example', 'acct-a', true);
    const b = await startCommunitySession({
      baseUrl: 'http://b.example', token: 't-b', accountId: 'acct-b', label: null, loginId: 'hana', active: false,
      api: fakeApi({ baseUrl: 'http://b.example' }), makeWs: countingWs().makeWs,
    });
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);

    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    expect(screen.getByTestId(`community-version-${a.id}`).textContent).toMatch(/^a\.example/);
    expect(screen.getByTestId(`community-version-${b.id}`).textContent).toMatch(/^http:\/\/b\.example/);

    pickMore(screen.getByTestId(`community-row-${b.id}`), '이 기기에서 빼기…');
    expect(screen.getByTestId('community-remove-target').textContent).toBe('http://b.example · hana');
  });

  it('상태·버튼·[⋯]는 한 묶음에 선다 — 좁은 창에서 하나만 떨어지지 않는다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);
    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    const actions = within(screen.getByTestId(`community-actions-${b.id}`));
    expect(actions.getByTestId(`community-state-${b.id}`)).toBeTruthy();
    expect(actions.getByTestId(`community-more-${b.id}`)).toBeTruthy();
    expect(actions.getAllByRole('button')).toHaveLength(2);
  });

  it('6. 확인 전에는 아무 일도 없고, 제거는 logout() 을 부르지 않는다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    const cb = seed(b, 'me-b', true);
    storeSessions([
      { accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' },
      { accountId: 'acct-b', baseUrl: 'https://b.example', handle: 'me-b' },
    ]);

    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    const row = screen.getByTestId(`community-row-${b.id}`);
    pickMore(row, '이 기기에서 빼기…');

    // 확인 단계다 — 문구가 "이 기기에서만 빠진다" 를 말하고, 아직 아무것도 안 했다.
    expect(screen.getByText(/서버에는 그대로 남는다/)).toBeTruthy();
    expect(useCommunityRegistry.getState().entries).toHaveLength(2);
    expect(cb.stop).not.toHaveBeenCalled();
    expect(cb.logout).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: '이 기기에서 빼기' }));

    await waitFor(() => expect(useCommunityRegistry.getState().entries).toHaveLength(1));
    // **서버 세션을 폐기하지 않는다.** logout() 을 부르면 같은 서버에 붙은 다른 기기의
    // 세션까지 죽는다 — 커뮤니티를 이 기기에서 치우는 조작이 그것을 뜻하면 안 된다.
    expect(cb.logout).not.toHaveBeenCalled();
    expect(cb.stop).toHaveBeenCalled();
    // 키체인 항목도 빠진다.
    const stored = JSON.parse(localStorage.getItem('harkroom.sessions')!) as { communities: { accountId: string }[] };
    expect(stored.communities.map((c) => c.accountId)).toEqual(['acct-a']);
  });

  it('7a. 활성 커뮤니티를 제거하면 남은 첫 번째가 활성이 된다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);
    storeSessions([
      { accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' },
      { accountId: 'acct-b', baseUrl: 'https://b.example', handle: 'me-b' },
    ]);
    expect(useCommunityRegistry.getState().activeId).toBe(a.id);

    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    const row = screen.getByTestId(`community-row-${a.id}`);
    pickMore(row, '이 기기에서 빼기…');
    fireEvent.click(screen.getByRole('button', { name: '이 기기에서 빼기' }));

    await waitFor(() => expect(useCommunityRegistry.getState().entries).toHaveLength(1));
    expect(useCommunityRegistry.getState().activeId).toBe(b.id);
    expect(useActiveStore.getState().me?.handle).toBe('me-b');
  });

  it('7b. 마지막 하나를 제거하면 접속 화면으로 돌아간다 (App 배선)', async () => {
    storeSessions([{ accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' }]);
    vi.stubGlobal('fetch', serverFetch());

    await openCommunitySettingsInApp('me-a');

    const row = screen.getByTestId(`community-row-${useCommunityRegistry.getState().activeId}`);
    pickMore(row, '이 기기에서 빼기…');
    fireEvent.click(screen.getByRole('button', { name: '이 기기에서 빼기' }));

    // 그때는 정말 세션이 없다 — 여기서만 `phase` 가 `connect` 로 돌아간다.
    expect(await screen.findByText('서버 주소')).toBeTruthy();
    expect(screen.queryByRole('heading', { name: '참여한 커뮤니티' })).toBeNull();
  });
});

describe('커뮤니티 줄의 연결 상태 (설정 10판)', () => {
  it('로그인이 끊긴 줄은 [다시 로그인]만 권하고, 누르면 그 커뮤니티로 옮긴 뒤 설정을 닫는다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', false);
    useCommunityRegistry.getState().setSignedOut(b.id, true);
    const onLeave = vi.fn();
    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={onLeave} />);

    const row = screen.getByTestId(`community-row-${b.id}`);
    expect(screen.getByTestId(`community-state-${b.id}`).textContent).toContain('로그인이 끊김');
    expect(within(row).queryByRole('button', { name: '전환' })).toBeNull();
    fireEvent.click(within(row).getByRole('button', { name: '다시 로그인' }));
    await waitFor(() => expect(onLeave).toHaveBeenCalledTimes(1));
    expect(useCommunityRegistry.getState().activeId).toBe(b.id);
  });

  it('끊긴 줄은 스스로 다시 붙는 중이라고 말한다 — 옆 줄로 새지 않는다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', false);
    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    expect(screen.getByTestId(`community-state-${a.id}`).textContent).toContain('연결됨');
    expect(screen.getByTestId(`community-state-${b.id}`).textContent).toContain('스스로 다시 붙는 중');
  });
});

describe('커뮤니티 표시 이름 (#165 결정 2)', () => {
  it('이름 고치는 칸의 Esc 는 취소이고 포커스는 [⋯]로 돌아간다. 다른 줄을 고치러 가면 빼앗지 않는다', async () => {
    const { a, b } = await twoCommunities();
    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    pickMore(screen.getByTestId(`community-row-${a.id}`), '이름 바꾸기');
    const input = screen.getByLabelText('이 기기에서 보일 이름');
    expect(document.activeElement).toBe(input);
    fireEvent.keyDown(input, { key: 'Escape' });
    expect(screen.queryByLabelText('이 기기에서 보일 이름')).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId(`community-more-${a.id}`));

    pickMore(screen.getByTestId(`community-row-${a.id}`), '이름 바꾸기');
    pickMore(screen.getByTestId(`community-row-${b.id}`), '이름 바꾸기');
    expect(document.activeElement).toBe(within(screen.getByTestId(`community-row-${b.id}`)).getByLabelText('이 기기에서 보일 이름'));
  });

  it('끊긴 줄에만 [지금 다시 시도]가 서고, 누르면 그 커뮤니티만 바로 다시 붙이며 잠깐 잠긴다', async () => {
    const { a, b } = await twoCommunities();
    act(() => { a.store.setState({ connected: true }); b.store.setState({ connected: false }); });
    const retryB = vi.spyOn(b.controller!, 'reconnectNow').mockImplementation(() => {});
    const retryA = vi.spyOn(a.controller!, 'reconnectNow').mockImplementation(() => {});
    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    expect(screen.queryByTestId(`community-retry-${a.id}`)).toBeNull();
    const button = screen.getByTestId(`community-retry-${b.id}`);
    expect(button.textContent).toBe('지금 다시 시도');
    fireEvent.click(button);
    fireEvent.click(button);
    expect(retryB).toHaveBeenCalledTimes(1);
    expect(retryA).not.toHaveBeenCalled();
    expect(button.textContent).toBe('연결하는 중');
    act(() => { b.store.setState({ connected: true }); });
    expect(screen.queryByTestId(`community-retry-${b.id}`)).toBeNull();
  });

  it('9. 이름을 붙이면 타일·목록이 그것을 쓰고 보관본에 남는다. 비우면 호스트로 돌아간다', async () => {
    const { a, b } = await twoCommunities();
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);
    storeSessions([
      { accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' },
      { accountId: 'acct-b', baseUrl: 'https://b.example', handle: 'me-b' },
    ]);

    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    const row = screen.getByTestId(`community-row-${b.id}`);
    pickMore(row, '이름 바꾸기');
    fireEvent.change(screen.getByLabelText(/이 기기에서 보일 이름/), {
      target: { value: 'Work' },
    });
    fireEvent.click(screen.getByRole('button', { name: '저장' }));

    await waitFor(() => {
      const stored = JSON.parse(localStorage.getItem('harkroom.sessions')!) as {
        communities: { accountId: string; label: string | null }[];
      };
      expect(stored.communities.find((c) => c.accountId === 'acct-b')!.label).toBe('Work');
    });
    expect(useCommunityRegistry.getState().entries.find((e) => e.id === b.id)!.label).toBe('Work');

    cleanup();
    renderWorkspace();
    openSwitcher();
    // 이니셜 타일이 붙인 이름을 따른다(아바타가 아니다 — 서버 계약이 없다).
    expect(screen.getByLabelText('Work — 연결됨')).toBeTruthy();
    expect(screen.getByTestId(`community-tile-${b.id}`).textContent).toContain('W');
  });
});

/**
 * 커뮤니티 줄이 **붙어 있는 서버의 버전**을 말한다(#693).
 *
 * 사람의 진단: *"서버가 잘 연결된 것은 보이는데 서버가 무슨 버전인지를 알 수 없어 …
 * 재배포를 해야 되는지 아닌지 알 수가 없어."*
 *
 * 문구의 표는 `serverVersionLine.test.tsx` 가 잰다. **여기서 재는 것은 배선이다**:
 * 그 값이 화면까지 오는가, 그리고 **커뮤니티마다 자기 값을 쓰는가.** 뒤쪽이 이 파일에
 * 있어야 하는 이유는 `connected` 와 같다(#166) — 활성 커뮤니티의 값을 모든 줄에 쓰는
 * 사고는 커뮤니티가 둘일 때만 드러나고, 판정 함수의 회귀선으로는 절대 잡히지 않는다.
 */
describe('커뮤니티 목록의 서버 버전 (#693)', () => {
  it('줄마다 자기 서버의 버전을 그린다 — 활성 커뮤니티 것을 복사하지 않는다', async () => {
    const a = await community('https://a.example', 'acct-a', true);
    const b = await community('https://b.example', 'acct-b', false);
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);
    // **버전을 손으로 적지 않는다.** 릴리즈가 매일 번호를 올리므로, 여기 `0.1.174` 를
    // 박아 두면 다음 릴리즈에 A 가 저절로 '뒤처진' 줄이 되어 이 회귀선이 이유 없이 빨개진다.
    // 이 테스트가 재는 것은 숫자가 아니라 **줄마다 자기 값을 쓰는가**다.
    a.store.getState().set({
      serverVersion: { version: __APP_VERSION__, commit: null, startedAt: new Date().toISOString() },
    });
    // B 는 **호환 하한보다 낮다.** A 가 멀쩡해도 이 줄은 고장이라고 말해야 한다.
    b.store.getState().set({
      serverVersion: { version: '0.0.1', commit: 'bd06243', startedAt: new Date().toISOString() },
    });
    storeSessions([
      { accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' },
      { accountId: 'acct-b', baseUrl: 'https://b.example', handle: 'me-b' },
    ]);

    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    expect(within(screen.getByTestId(`community-version-${a.id}`)).getByText(`서버 v${__APP_VERSION__}`)).toBeTruthy();
    const rowB = screen.getByTestId(`community-row-${b.id}`);
    expect(within(rowB).getByTestId('server-version-incompatible')).toBeTruthy();
    // 커밋도 그 줄에 선다 — `git log` 로 따질 수 있는 유일한 값이다.
    expect(within(rowB).getByTestId('server-version-incompatible').title).toContain('빌드 bd06243');
    // 그리고 **A 는 고장이 아니다** — 한 줄의 사정이 옆 줄로 새지 않는다.
    expect(within(screen.getByTestId(`community-row-${a.id}`)).queryByTestId('server-version-incompatible')).toBeNull();
  });

  /**
   * 아직 안 받은 것과 **버전을 안 싣는 옛 서버**는 다른 말이어야 한다 — 뒤쪽은 그 자체로
   * "재배포하라"는 답이기 때문이다(`docs/design.md` §4).
   */
  it('버전을 안 싣는 서버와 아직 못 받은 서버를 갈라 말한다', async () => {
    const a = await community('https://a.example', 'acct-a', true);
    const b = await community('https://b.example', 'acct-b', false);
    seed(a, 'me-a', true);
    seed(b, 'me-b', true);
    b.store.getState().set({
      serverVersion: { version: null, commit: null, startedAt: new Date().toISOString() },
    });
    storeSessions([
      { accountId: 'acct-a', baseUrl: 'https://a.example', handle: 'me-a' },
      { accountId: 'acct-b', baseUrl: 'https://b.example', handle: 'me-b' },
    ]);

    render(<CommunitySettings onCommunitiesEmpty={vi.fn()} onLeave={vi.fn()} />);
    // A: 아직 안 물어봤다.
    expect(within(screen.getByTestId(`community-row-${a.id}`)).getByTestId('server-version-unknown')).toBeTruthy();
    // B: 물어봤고, 서버가 말하지 못했다.
    expect(within(screen.getByTestId(`community-row-${b.id}`)).getByTestId('server-version-legacy')).toBeTruthy();
  });
});

afterEach(() => { setController(null); });
