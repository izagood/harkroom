import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, within, act } from '@testing-library/react';
import type { AttachmentRow, SavedMessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { Controller, setController, type Controller as ControllerType } from '../src/state/controller';
import { SavedMessages } from '../src/components/SavedMessages';
import { SavedReader } from '../src/components/SavedReader';
import { SavedListProvider } from '../src/state/savedList';
import { savedPreview } from '../src/lib/savedText';
import { MessageItem } from '../src/components/MessageItem';
import { Rail } from '../src/components/Rail';
import { Workspace } from '../src/components/Workspace';
import { acc, chan, msg, fakeApi, scheduledApiStub } from './helpers/fakeApi';
import { usePrefsStore } from '../src/state/prefsStore';
import { sidebarStorage } from '../src/lib/prefs';
import { useCommunityRegistry, resetCommunityRegistry } from '../src/state/communities';

/**
 * **언어를 한국어로 고정한다.** 이 파일이 재는 것은 언어가 아니라 **그 언어로 표현된
 * 규율**이다 — 문구가 사전을 지나게 된 뒤(i18n 이전)에도 그 규율은 그대로여야 하므로,
 * 한국어 문구를 재는 줄을 지우는 대신 언어를 못 박는다. `gallery.test.tsx`·
 * `skillsSettings.test.tsx`·`agentGrid.test.tsx`·`accountAvatar.test.tsx` 가 세운 선례다.
 */
beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => usePrefsStore.getState().setLocale('system'));

/**
 * 나중에 볼 메시지의 데스크탑 쪽(#219).
 *
 * 마지막 두 건은 **Workspace 를 통째로 띄워서** 본다. 단위 테스트가 놓치는 것이 배선이다 —
 * #258 에서 팔레트의 단위 테스트가 초록인데 실제 화면에서는 초기 스코프가 반영되지 않았다
 * (마운트 시점에만 읽던 값). 여기서도 `⋯` 메뉴 → 요청 → 사이드바 배지 갱신은 세 부품이
 * 각자 맞아도 이어져 있지 않으면 사람에게는 아무 일도 일어나지 않는다.
 */

const entry = (
  messageId: string,
  state: 'open' | 'done',
  extra: Partial<SavedMessageRow> = {},
): SavedMessageRow => ({
  messageId,
  channelId: 'c1',
  state,
  createdAt: '2026-09-01T10:00:00.000Z',
  doneAt: state === 'done' ? '2026-09-02T10:00:00.000Z' : null,
  deleted: false,
  message: msg(messageId, 'c1', 3, `body of ${messageId}`, 'u2'),
  ...extra,
});

const openThread = vi.fn();
/** 목록과 읽기 칸을 앱에서처럼 한 목록으로 묶어 띄운다. */
const renderSaved = () => render(
  <SavedListProvider active><SavedMessages /><SavedReader onOpenThread={openThread} /></SavedListProvider>,
);

const fakeController = (over: Record<string, unknown> = {}) => {
  const c = {
    loadSavedMessages: vi.fn(async (_state: 'open' | 'done'): Promise<SavedMessageRow[]> => []),
    loadSavedSummary: vi.fn(async () => ({ openCount: 0, messageIds: [] as string[] })),
    updateSavedMessageState: vi.fn(async () => undefined),
    saveMessage: vi.fn(async () => undefined),
    unsaveMessage: vi.fn(async () => undefined),
    openMessage: vi.fn(async () => undefined),
    editMessage: vi.fn(async () => undefined),
    deleteMessage: vi.fn(async () => undefined),
    openThread: vi.fn(async () => undefined),
    pinMessage: vi.fn(async () => undefined),
    unpinMessage: vi.fn(async () => undefined),
    markChannelUnread: vi.fn(async () => undefined),
    // #222: 컴포저가 예약 목록을 읽는다 — 목에 이 표면이 없으면 화면이 뜨지 않는다.
    api: scheduledApiStub(),
    ...over,
  };
  setController(c as unknown as ControllerType);
  return c;
};

beforeEach(() => {
  localStorage.clear();
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'me'),
    accounts: { u1: acc('u1', 'me'), u2: acc('u2', 'someone') },
    channels: [chan('c1', 'general')],
    activeChannelId: 'c1',
  });
});
afterEach(() => cleanup());


describe('담아 둔 메시지 — 패널 (#219)', () => {
  it('지운 계정의 글과 DM 은 난수 이름을 보이지 않는다', async () => {
    const gone = { ...acc('u2', 'deleted-6e73a89f', 'agent'), deleted: true };
    useAppStore.getState().set({ accounts: { u1: acc('u1', 'me'), u2: gone }, dms: [{ id: 'd1', memberIds: ['u1', 'u2'] }] as never });
    fakeController({ loadSavedMessages: vi.fn(async () => [entry('m1', 'open', { channelId: 'd1' })]) });
    renderSaved();
    await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());
    expect(document.body.textContent).not.toContain('deleted-');
    expect(document.body.textContent).toMatch(/지운 에이전트|Deleted agent/);
  });

  it('열면 "할 것" 탭의 목록을 서버에서 받아 그린다', async () => {
    const c = fakeController({
      loadSavedMessages: vi.fn(async (state: 'open' | 'done') =>
        state === 'open' ? [entry('m1', 'open')] : []),
    });
    renderSaved();

    await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());
    expect(c.loadSavedMessages).toHaveBeenCalledWith('open');
    expect(screen.getByTestId('saved-entry-m1').textContent).toContain('body of m1');
  });

  it('8. 체크를 누르면 done 으로 바꾸고 행이 탭을 옮긴다', async () => {
    // 서버 흉내: 상태를 바꾸면 다음 조회의 결과가 실제로 달라진다. 그 재조회가 없으면
    // 화면은 눌린 행을 그대로 두고, 사람은 아무 일도 일어나지 않았다고 읽는다.
    let state: 'open' | 'done' = 'open';
    const c = fakeController({
      loadSavedMessages: vi.fn(async (tab: 'open' | 'done') =>
        (tab === state ? [entry('m1', state)] : [])),
      updateSavedMessageState: vi.fn(async (_id: string, next: 'open' | 'done') => { state = next; }),
    });
    renderSaved();
    await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());

    fireEvent.click(screen.getByTestId('saved-toggle-m1'));
    expect(c.updateSavedMessageState).toHaveBeenCalledWith('m1', 'done');

    // '할 것' 탭에서 빠진다 — 재조회가 없으면 여기서 실패한다.
    await waitFor(() => expect(screen.queryByTestId('saved-entry-m1')).toBeNull());
    // '완료' 탭으로 옮기면 그 자리에 있다.
    fireEvent.click(screen.getByTestId('saved-tab-done'));
    await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());
  });

  it('체크는 목록을 다시 받지 않는다 — 그 행만 즉시 빠지고 "불러오는 중" 이 뜨지 않는다', async () => {
    // 서버 답을 붙잡아 둔다: 답이 오기 전에 이미 행이 빠져 있어야 낙관적 갱신이다.
    let release!: () => void;
    const c = fakeController({
      loadSavedMessages: vi.fn(async (tab: 'open' | 'done') =>
        (tab === 'open' ? [entry('m1', 'open'), entry('m2', 'open')] : [])),
      updateSavedMessageState: vi.fn(() => new Promise<void>((r) => { release = r; })),
    });
    renderSaved();
    await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());
    expect(c.loadSavedMessages).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId('saved-toggle-m1'));
    expect(screen.queryByTestId('saved-entry-m1')).toBeNull();
    expect(screen.getByTestId('saved-entry-m2')).toBeTruthy();
    expect(screen.queryByText('불러오는 중…')).toBeNull();

    release();
    await waitFor(() => expect(c.updateSavedMessageState).toHaveBeenCalledWith('m1', 'done'));
    await Promise.resolve();
    expect(screen.queryByText('불러오는 중…')).toBeNull();
    expect(c.loadSavedMessages).toHaveBeenCalledTimes(1);
  });

  it('실패하면 그 행만 원래 자리로 돌아오고 짧게 알린다 — 다른 행의 옮기기는 그대로다', async () => {
    const holds = new Map<string, { ok: () => void; fail: (e: Error) => void }>();
    const c = fakeController({
      loadSavedMessages: vi.fn(async (tab: 'open' | 'done') =>
        (tab === 'open' ? [entry('m1', 'open'), entry('m2', 'open'), entry('m3', 'open')] : [])),
      updateSavedMessageState: vi.fn((id: string) =>
        new Promise<void>((ok, fail) => { holds.set(id, { ok: () => ok(), fail }); })),
    });
    renderSaved();
    await waitFor(() => expect(screen.getByTestId('saved-entry-m2')).toBeTruthy());

    // 연달아 둘을 누른다 — 둘 다 요청이 나가고 서로를 기다리지 않는다.
    fireEvent.click(screen.getByTestId('saved-toggle-m2'));
    fireEvent.click(screen.getByTestId('saved-toggle-m3'));
    expect(c.updateSavedMessageState).toHaveBeenCalledTimes(2);
    expect(screen.queryByTestId('saved-entry-m2')).toBeNull();
    expect(screen.queryByTestId('saved-entry-m3')).toBeNull();

    holds.get('m2')!.fail(new Error('boom'));
    await waitFor(() => expect(screen.getByTestId('saved-entry-m2')).toBeTruthy());
    expect(screen.getByTestId('saved-move-failed-m2')).toBeTruthy();
    // 원래 자리(m1 다음)로 돌아온다.
    const ids = screen.getAllByTestId(/^saved-entry-/).map((el) => el.getAttribute('data-testid'));
    expect(ids).toEqual(['saved-entry-m1', 'saved-entry-m2']);

    holds.get('m3')!.ok();
    await Promise.resolve();
    expect(screen.queryByTestId('saved-entry-m3')).toBeNull();
    expect(c.loadSavedMessages).toHaveBeenCalledTimes(1);
  });

  it('답을 기다리는 사이 완료 탭을 열어도 옮긴 행이 보인다', async () => {
    const c = fakeController({
      // 서버는 아직 옮기기를 반영하지 않았다.
      loadSavedMessages: vi.fn(async (tab: 'open' | 'done') => (tab === 'open' ? [entry('m1', 'open')] : [])),
      updateSavedMessageState: vi.fn(() => new Promise<void>(() => undefined)),
    });
    renderSaved();
    await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());
    fireEvent.click(screen.getByTestId('saved-toggle-m1'));
    fireEvent.click(screen.getByTestId('saved-tab-done'));
    await waitFor(() => expect(c.loadSavedMessages).toHaveBeenCalledWith('done'));
    await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());
    expect(screen.getByTestId('saved-toggle-m1').getAttribute('aria-label')).toBe('할 일로 되돌리기');
    // 다시 할 것 탭으로 가도 서버 목록의 낡은 행이 되살아나지 않는다.
    fireEvent.click(screen.getByTestId('saved-tab-open'));
    await waitFor(() => expect(screen.getByTestId('saved-empty')).toBeTruthy());
  });

  it('답이 오기 전에 떠난 목록 읽기가 옛 목록을 가져와도 옮긴 행이 빠지지 않는다', async () => {
    let releasePut!: () => void;
    let releaseDone!: (rows: SavedMessageRow[]) => void;
    fakeController({
      loadSavedMessages: vi.fn((tab: 'open' | 'done') => (tab === 'open'
        ? Promise.resolve([entry('m1', 'open')])
        // 완료 탭 읽기는 PUT 이 반영되기 전의 서버 목록(m1 없음)을 늦게 돌려준다.
        : new Promise<SavedMessageRow[]>((r) => { releaseDone = r; }))),
      updateSavedMessageState: vi.fn(() => new Promise<void>((r) => { releasePut = r; })),
    });
    renderSaved();
    await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());
    fireEvent.click(screen.getByTestId('saved-toggle-m1'));
    fireEvent.click(screen.getByTestId('saved-tab-done'));
    await act(async () => { releasePut(); await Promise.resolve(); });
    await act(async () => { releaseDone([]); await Promise.resolve(); });
    await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());
  });

  it('n1. 답을 기다리는 옮기기는 다른 커뮤니티의 목록에 끼지 않는다', async () => {
    // A 에서 m1 을 완료로 누르고(답은 오지 않는다) B 로 바꾼다. B 의 서버는 빈 목록을 준다.
    fakeController({
      loadSavedMessages: vi.fn(async (tab: 'open' | 'done') => (tab === 'open' ? [entry('m1', 'open')] : [])),
      updateSavedMessageState: vi.fn(() => new Promise<void>(() => undefined)),
    });
    try {
      renderSaved();
      await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());
      fireEvent.click(screen.getByTestId('saved-toggle-m1'));

      const reg = useCommunityRegistry.getState();
      const b = reg.register({ baseUrl: 'http://b.example.com' });
      const bc = { loadSavedMessages: vi.fn(async () => [] as SavedMessageRow[]), loadSavedSummary: vi.fn(async () => ({ openCount: 0, messageIds: [] as string[] })) };
      reg.attachController(b.id, bc as unknown as ControllerType);
      act(() => useCommunityRegistry.getState().setActive(b.id));
      fireEvent.click(screen.getByTestId('saved-tab-done'));
      await waitFor(() => expect(bc.loadSavedMessages).toHaveBeenCalledWith('done'));
      await waitFor(() => expect(screen.getByTestId('saved-empty')).toBeTruthy());
      expect(screen.queryByTestId('saved-entry-m1')).toBeNull();
    } finally {
      cleanup();
      resetCommunityRegistry();
    }
  });

  it('4. 지워진 글은 자리가 남고, 고르면 까닭과 [저장 풀기]만 선다', async () => {
    const c = fakeController({
      loadSavedMessages: vi.fn(async () => [entry('m1', 'open', { deleted: true, message: null })]),
    });
    renderSaved();

    const row = await screen.findByTestId('saved-entry-m1');
    expect(row.textContent).toContain('지워진 글');
    expect(row.textContent).toContain('9월 1일에 저장');
    // 끝냄으로 옮길 내용이 없다 — 읽기 칸에서 저장을 푼다.
    expect(screen.queryByTestId('saved-toggle-m1')).toBeNull();
    fireEvent.click(row);
    expect(screen.getByTestId('saved-reader-gone').textContent).toContain('이 글은 지워졌다');
    expect(screen.queryByTestId('saved-reader-open')).toBeNull();
    fireEvent.click(screen.getByTestId('saved-reader-unsave'));
    expect(c.unsaveMessage).toHaveBeenCalledWith('m1');
  });

  it('4b. 볼 수 없는 글은 "지워짐"이 아니고, 채널 이름을 어디에도 적지 않는다', async () => {
    // 채널 목록에 이름이 아직 남아 있는 때다(c1 = general).
    fakeController({
      loadSavedMessages: vi.fn(async () => [entry('m1', 'open', { deleted: false, message: null })]),
    });
    const { container } = renderSaved();
    const row = await screen.findByTestId('saved-entry-m1');
    expect(row.textContent).toContain('볼 수 없는 채널');
    expect(row.textContent).toContain('볼 수 없는 글');
    expect(container.textContent).not.toContain('지워진 글');
    expect(screen.getByTestId('saved-reader-gone').textContent).toContain('이 글을 볼 수 없다');
    expect(container.innerHTML).not.toContain('general');
  });

  it('4c. 목록에 없는 채널은 id 를 대신 적지 않는다', async () => {
    fakeController({
      loadSavedMessages: vi.fn(async () => [entry('m1', 'open', { channelId: 'secret-channel-id', deleted: true, message: null })]),
    });
    const { container } = renderSaved();
    await screen.findByTestId('saved-entry-m1');
    expect(container.innerHTML).not.toContain('secret-channel-id');
  });

  it('조회 실패를 "없다" 로 그리지 않는다', async () => {
    fakeController({
      loadSavedMessages: vi.fn(async () => { throw new Error('boom'); }),
    });
    renderSaved();

    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('불러오지 못했다');
    expect(screen.queryByTestId('saved-empty')).toBeNull();
  });
});

describe('담아 둔 메시지 — 툴바와 사이드바 (#219)', () => {
  it('6. 툴바의 담기를 누르면 요청이 나간다', () => {
    const c = fakeController();
    render(<MessageItem message={msg('m9', 'c1', 5, 'later', 'u2')} />);

    fireEvent.click(screen.getByTestId('toolbar-save'));
    // 화면에 있는 줄을 같이 넘긴다 — 열려 있는 저장 칸이 왕복 없이 맨 위에 끼운다.
    expect(c.saveMessage).toHaveBeenCalledWith('m9', expect.objectContaining({ id: 'm9' }));
  });

  it('6b. 이미 담긴 메시지면 같은 칸이 해제가 된다', () => {
    const c = fakeController();
    useAppStore.getState().set({ savedIds: ['m9'] });
    render(<MessageItem message={msg('m9', 'c1', 5, 'later', 'u2')} />);

    // 칸은 하나다 — 상태는 이름과 `aria-pressed` 가 말한다(두 칸을 나란히 두면 어느 것이
    // 지금 상태인지 화면이 말하지 않는다).
    const btn = screen.getByTestId('toolbar-save');
    expect(btn.getAttribute('aria-label')).toBe('저장 풀기');
    expect(btn.getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(btn);
    expect(c.unsaveMessage).toHaveBeenCalledWith('m9');
  });

  // 담긴 상태를 패널이 받아 온 한 탭의 행들로 판단하면, '완료' 탭을 한 번 열어 본 뒤로
  // open 인 메시지가 담기지 않은 것으로 읽힌다. `savedIds` 는 두 상태를 다 담는다.
  it('6c. 완료로 옮긴 메시지도 담긴 상태다', () => {
    fakeController();
    useAppStore.getState().set({ savedIds: ['m9'], savedCount: 0 });
    render(<MessageItem message={msg('m9', 'c1', 5, 'later', 'u2')} />);

    expect(screen.getByTestId('toolbar-save').getAttribute('aria-label')).toBe('저장 풀기');
  });

  /**
   * **담아 둔 표식**(요청 2026-09-09). 6b·6c 가 재는 것은 `⋯` 메뉴의 문구라, 메뉴를 열지
   * 않고도 담긴 것을 알 수 있는지는 아무 줄도 지키지 않았다 — 그것이 이 요청이었다.
   *
   * 글자가 아니라 `data-testid` 로 집는다(desktop 관례): 문구는 사전을 지나므로 글자로
   * 집으면 번역 한 줄에 회귀선이 조용히 아무것도 안 지키게 된다. 다만 **무엇이라고 적히는지**
   * 도 한 번은 재야 하므로 첫 줄에서만 문구를 확인한다(이 파일은 언어를 ko 로 못 박았다).
   */
  it('6d. 담긴 메시지에는 이름줄 끝에 표식이 선다 — 이름줄 위 칩 줄은 없다', () => {
    fakeController();
    useAppStore.getState().set({ savedIds: ['m9'] });
    render(<MessageItem message={msg('m9', 'c1', 5, 'later', 'u2')} />);

    const mark = screen.getByTestId('saved-mark');
    expect(mark.textContent).toContain('저장됨');
    expect(mark.getAttribute('title')).toBe('나중을 위해 저장됨');
    // 이름줄 **안**이다(B안) — 위에 줄을 따로 세우면 그 줄의 세로 위치가 앞 메시지 길이를
    // 따라 흔들린다. 그래서 본문 열의 첫 자식은 이름줄이고, 표식은 그 안에 있다.
    const nameLine = screen.getByTestId('author-name').parentElement!;
    expect(nameLine.contains(mark)).toBe(true);
    expect(screen.getByTestId('message-body-column').firstElementChild).toBe(nameLine);
  });

  /**
   * **눈에 띄는 일은 줄의 왼쪽 띠가 한다**(B안, 2026-10-14 — *"저장됨 표시가 눈에 잘 안 띈다"*).
   *
   * 앞 판(선·면 칩)은 면과 바닥의 명도 차가 1.02~1.12:1 이라 형태가 안 보였다. 이번에 고친
   * 것은 **자리**(늘 같은 x 인 줄 왼쪽 끝)와 **색**(`saved` 토큰)이므로 이 줄은 그 둘을 잰다.
   * 클래스 문자열을 통째로 재면 여백 하나에 빨개지니 띠·면·글자색만 본다.
   *
   * 강조색은 여전히 금지다(`accentBudget.test.tsx`). 표식 글자가 곁정보단 회색으로 돌아가면
   * 띠가 있어도 그 띠가 무슨 뜻인지 읽히지 않으므로 `text-saved` 를 잰다.
   */
  it('6d-2. 담긴 줄은 왼쪽 띠와 옅은 면을 깔고, 표식 글자는 saved 색이다', () => {
    fakeController();
    useAppStore.getState().set({ savedIds: ['m9'] });
    render(<MessageItem message={msg('m9', 'c1', 5, 'later', 'u2')} />);

    const row = screen.getByTestId('message-body-column').parentElement!;
    expect(row.getAttribute('data-saved')).toBe('true');
    expect(row.className).toContain('bg-saved-surface');
    expect(row.className).toContain('inset_3px_0_0_var(--color-saved)');
    // 담긴 줄은 hover 면을 바꾸지 않는다 — 마우스를 올린 줄만 담김 면이 사라지면 "풀렸다"로 읽힌다.
    expect(row.className).not.toContain('hover:bg-surface');
    const mark = screen.getByTestId('saved-mark');
    expect(mark.className).toContain('text-saved');
    expect(mark.className).not.toMatch(/accent/);
  });

  it('6d-3. 담기지 않은 줄에는 띠·면이 없고 hover 면은 그대로다', () => {
    fakeController();
    render(<MessageItem message={msg('m9', 'c1', 5, 'later', 'u2')} />);

    const row = screen.getByTestId('message-body-column').parentElement!;
    expect(row.getAttribute('data-saved')).toBeNull();
    expect(row.className).not.toContain('saved');
    expect(row.className).toContain('hover:bg-surface');
  });

  /**
   * 링크로 방금 온 줄(강조)은 띠·면을 강조에 내준다 — 둘 다 면을 칠하면 어느 쪽이 이길지
   * 클래스 문자열이 정하지 못한다. 그래도 담겼다는 사실은 이름줄 끝 글자로 남는다.
   */
  it('6d-4. 강조된 줄은 강조가 이기고 표식 글자는 남는다', () => {
    fakeController();
    useAppStore.getState().set({ savedIds: ['m9'], highlightedMessageId: 'm9' });
    render(<MessageItem message={msg('m9', 'c1', 5, 'later', 'u2')} />);

    const row = screen.getByTestId('message-body-column').parentElement!;
    expect(row.className).toContain('bg-warning-surface-strong');
    expect(row.className).not.toContain('bg-saved-surface');
    expect(screen.getByTestId('saved-mark')).toBeTruthy();
  });

  it('6e. 담기지 않은 메시지에는 표식이 없다', () => {
    fakeController();
    render(<MessageItem message={msg('m9', 'c1', 5, 'later', 'u2')} />);

    expect(screen.queryByTestId('saved-mark')).toBeNull();
  });

  /**
   * 요청의 나머지 절반이다 — *"해제하고 나면 마크는 없어지도록"*. 표식이 `savedIds` 만
   * 보므로(별도 상태가 없으므로) 해제가 요약을 다시 받아 오는 것만으로 사라져야 한다.
   */
  it('6f. 해제하면 표식이 사라진다', () => {
    fakeController();
    useAppStore.getState().set({ savedIds: ['m9'] });
    const view = render(<MessageItem message={msg('m9', 'c1', 5, 'later', 'u2')} />);
    expect(screen.getByTestId('saved-mark')).toBeTruthy();

    useAppStore.getState().set({ savedIds: [] });
    view.rerender(<MessageItem message={msg('m9', 'c1', 5, 'later', 'u2')} />);
    expect(screen.queryByTestId('saved-mark')).toBeNull();
  });

  /**
   * **개수가 사이드바 배지에서 레일 칸의 이름으로 옮겼다**(레일 문서 1단계).
   *
   * 문서: *"북마크는 레일에만 둔다"* 그리고 *"배지는 나를 막는 것만 센다 — 안 읽음까지
   * 세면 배지가 늘 켜져 있어서 아무 말도 하지 않게 된다."* 담아 둔 것은 내가 스스로 미뤄
   * 둔 것이고 나를 막지 않으므로 강조색 배지를 받지 않는다.
   *
   * 그래도 **수치는 살아 있어야 한다** — 세는 규칙(`savedIds` 가 아니라 `savedCount`,
   * 즉 완료를 뺀 open 개수)이 이 이슈의 요점이었고, 그 규칙이 조용히 사라지면 완료로 옮긴
   * 것까지 세는 예전 결함이 아무 저항 없이 돌아온다. 그래서 칸의 접근 가능한 이름으로 잰다.
   */
  it('7. 레일 북마크 칸의 이름이 open 개수를 말한다 — 배지가 아니라', () => {
    fakeController();
    useAppStore.getState().set({ savedCount: 3, savedIds: ['m1', 'm2', 'm3', 'm4'] });
    render(
      <Rail
        panel="home" onPanelChange={vi.fn()}
        onOpenSettings={vi.fn()} onManageCommunities={vi.fn()} onLogout={vi.fn()}
      />,
    );

    // savedIds 는 4개(완료 포함)지만 개수는 open 3 이다.
    const cell = screen.getByTestId('rail-saved');
    expect(cell.getAttribute('aria-label')).toContain('저장한 글 3개');
    // 강조색 배지는 그리지 않는다 — 나를 막는 것이 아니다.
    expect(screen.queryByTestId('rail-saved-badge')).toBeNull();
  });

  it('0 이면 개수를 말하지 않는다', () => {
    fakeController();
    useAppStore.getState().set({ savedCount: 0 });
    render(
      <Rail
        panel="home" onPanelChange={vi.fn()}
        onOpenSettings={vi.fn()} onManageCommunities={vi.fn()} onLogout={vi.fn()}
      />,
    );
    expect(screen.getByTestId('rail-saved').getAttribute('aria-label')).not.toContain('저장한 글 ');
  });
});

/**
 * 배선. 여기서 쓰는 것은 **진짜 `Controller`** 다 — 가짜 컨트롤러를 쓰면 "메뉴가 컨트롤러를
 * 불렀다" 까지만 확인되고, 그 호출이 사이드바 배지까지 오는지는 아무도 보지 않는다.
 */
describe('담아 둔 메시지 — Workspace 배선 (#219)', () => {
  const realController = () => {
    const saved = new Set<string>();
    const api = fakeApi({
      saveMessage: vi.fn(async (messageId: string) => {
        saved.add(messageId);
        return entry(messageId, 'open');
      }),
      savedSummary: vi.fn(async () => ({ openCount: saved.size, messageIds: [...saved] })),
      savedMessages: vi.fn(async (state: 'open' | 'done') =>
        (state === 'open' ? [...saved].map((id) => entry(id, 'open')) : [])),
    });
    const c = new Controller(api);
    setController(c);
    return { c, api };
  };

  beforeEach(() => {
    useAppStore.getState().set({
      messages: { c1: [msg('m9', 'c1', 5, 'read me later', 'u2')] },
      connected: true,
    });
  });

  it('n2. 옮기기는 성공했는데 배지 갱신만 실패하면 행을 되돌리지 않는다', async () => {
    const api = fakeApi({
      savedMessages: vi.fn(async (state: 'open' | 'done') => (state === 'open' ? [entry('m1', 'open')] : [])),
      updateSavedMessage: vi.fn(async () => entry('m1', 'done')),
      savedSummary: vi.fn(async () => { throw new Error('summary down'); }),
    });
    setController(new Controller(api));
    renderSaved();
    await waitFor(() => expect(screen.getByTestId('saved-entry-m1')).toBeTruthy());

    fireEvent.click(screen.getByTestId('saved-toggle-m1'));
    await waitFor(() => expect(api.updateSavedMessage).toHaveBeenCalledWith('m1', 'done'));
    await waitFor(() => expect(api.savedSummary).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 0));
    expect(screen.queryByTestId('saved-entry-m1')).toBeNull();
    expect(screen.queryByTestId('saved-move-failed-m1')).toBeNull();
  });

  it('툴바에서 담으면 사이드바 배지가 갱신되고 패널이 그 행을 그린다', async () => {
    const { api } = realController();
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);

    // 담기 전에는 개수를 말하지 않는다.
    expect(screen.getByTestId('rail-saved').getAttribute('aria-label')).not.toContain('저장한 글 ');

    fireEvent.click(screen.getByTestId('toolbar-save'));

    // 요청이 나가고, **그 결과가 사이드바까지 온다** — 배선이 끊기면 여기서 실패한다.
    await waitFor(() => expect(api.saveMessage).toHaveBeenCalledWith('m9'));
    await waitFor(() => expect(
      screen.getByTestId('rail-saved').getAttribute('aria-label'),
    ).toContain('저장한 글 1개'));

    // 레일의 북마크 칸을 누르면 **사이드바 칸**이 그 목록을 세우고 그 행이 있다 — 모달이 아니다.
    fireEvent.click(screen.getByTestId('rail-saved'));
    const panel = await screen.findByRole('region', { name: '저장한 글' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(panel.closest('aside')).toBeTruthy();
    await waitFor(() => expect(within(panel).getByTestId('saved-entry-m9')).toBeTruthy());
  });

  it('줄을 누르면 옆에서 바로 읽고, [스레드에서 열기]를 눌러야 그 글이 있는 곳으로 간다', async () => {
    const { c } = realController();
    const openMessage = vi.spyOn(c, 'openMessage').mockResolvedValue(undefined);
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('toolbar-save'));
    await waitFor(() => expect(screen.getByTestId('rail-saved').getAttribute('aria-label')).toContain('저장한 글 1개'));
    fireEvent.click(screen.getByTestId('rail-saved'));
    fireEvent.click(await screen.findByTestId('saved-entry-m9'));

    expect(openMessage).not.toHaveBeenCalled();
    expect(screen.getByTestId('saved-entry-m9').getAttribute('aria-current')).toBe('true');
    expect(within(screen.getByTestId('saved-reader')).getByText('body of m9')).toBeTruthy();

    fireEvent.click(screen.getByTestId('saved-reader-open'));
    // 첫 글이어도 스레드까지 연다(`thread: true`).
    expect(openMessage).toHaveBeenCalledWith('m9', undefined, { thread: true });
    // 읽기 칸이 본문을 쥔 채면 채널이 가려진다.
    expect(screen.queryByTestId('saved-reader')).toBeNull();
  });

  it('스레드에서 연 미리보기가 떠 있어도 저장 칸으로 가면 읽기 칸이 선다', async () => {
    const { c } = realController();
    vi.spyOn(c, 'issuePreview').mockImplementation(() => new Promise(() => undefined));
    useAppStore.getState().set({ threadRootId: 'm9' });
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    act(() => c.openArtifactPreview({ id: 'a1', filename: 'draft.html', mime: 'text/html', size: 10, meta: {} } as unknown as AttachmentRow, 'thread'));
    expect(useAppStore.getState().artifactPreview).not.toBeNull();

    fireEvent.click(screen.getByTestId('rail-saved'));
    expect(await screen.findByTestId('saved-reader')).toBeTruthy();
    expect(useAppStore.getState().artifactPreview).toBeNull();
  });

  it('저장 칸에 있을 때 채널로 가면 읽기 칸이 자리를 내준다', async () => {
    realController();
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('rail-saved'));
    await screen.findByTestId('saved-reader');
    act(() => useAppStore.getState().set({ channelRevealSeq: useAppStore.getState().channelRevealSeq + 1 }));
    expect(screen.queryByTestId('saved-reader')).toBeNull();
  });

  it('사이드바가 접혀 있으면 북마크 칸이 펴서 목록을 보인다', async () => {
    realController();
    sidebarStorage.saveCollapsed(true);
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    expect(screen.queryByRole('region', { name: '저장한 글' })).toBeNull();

    fireEvent.click(screen.getByTestId('rail-saved'));
    expect(await screen.findByRole('region', { name: '저장한 글' })).toBeTruthy();
    sidebarStorage.saveCollapsed(false);
  });

  // 10-15 버그: 칸을 연 채 툴바에서 담으면 목록이 그대로였다 — 칸은 탭·커뮤니티가 바뀔 때만 읽었다.
  it('칸을 열어 둔 채 담으면 "할 것" 맨 위에 바로 생긴다 — "불러오는 중" 깜빡임 없이', async () => {
    const { c, api } = realController();
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('rail-saved'));
    const panel = await screen.findByRole('region', { name: '저장한 글' });
    await within(panel).findByTestId('saved-empty');
    const readsBefore = (api.savedMessages as ReturnType<typeof vi.fn>).mock.calls.length;

    act(() => { void c.saveMessage('m9', msg('m9', 'c1', 5, 'read me later', 'u2')); });
    await waitFor(() => expect(within(panel).getByTestId('saved-entry-m9')).toBeTruthy());
    expect(within(panel).queryByText('불러오는 중…')).toBeNull();
    // 뒤에서 그 탭을 조용히 다시 받는다 — 다른 기기 변경도 같은 길로 맞는다.
    await waitFor(() => expect((api.savedMessages as ReturnType<typeof vi.fn>).mock.calls.length).toBeGreaterThan(readsBefore));
    expect(within(panel).getByTestId('saved-entry-m9')).toBeTruthy();
  });

  it('왕복을 기다리지 않는다 — 다시 읽기가 끝나기 전에 담은 줄이 먼저 선다', async () => {
    const { c, api } = realController();
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('rail-saved'));
    const panel = await screen.findByRole('region', { name: '저장한 글' });
    await within(panel).findByTestId('saved-empty');
    // 이제부터의 목록 읽기는 답하지 않는다.
    (api.savedMessages as ReturnType<typeof vi.fn>).mockImplementation(() => new Promise(() => undefined));

    act(() => { void c.saveMessage('m9', msg('m9', 'c1', 5, 'read me later', 'u2')); });
    await waitFor(() => expect(within(panel).getByTestId('saved-entry-m9')).toBeTruthy());
    expect(within(panel).queryByTestId('saved-empty')).toBeNull();
  });

  it('칸을 열어 둔 채 해제하면 그 줄이 바로 빠진다', async () => {
    const { c, api } = realController();
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('toolbar-save'));
    await waitFor(() => expect(screen.getByTestId('toolbar-save').getAttribute('aria-label')).toBe('저장 풀기'));
    fireEvent.click(screen.getByTestId('rail-saved'));
    const panel = await screen.findByRole('region', { name: '저장한 글' });
    await within(panel).findByTestId('saved-entry-m9');
    (api.unsaveMessage as ReturnType<typeof vi.fn>).mockImplementation(async () => undefined);
    (api.savedMessages as ReturnType<typeof vi.fn>).mockImplementation(() => new Promise(() => undefined));

    act(() => { void c.unsaveMessage('m9'); });
    await waitFor(() => expect(within(panel).queryByTestId('saved-entry-m9')).toBeNull());
  });

  it('다른 기기에서 담은 것(saved.changed)도 열린 칸에 들어온다', async () => {
    const { c, api } = realController();
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('rail-saved'));
    const panel = await screen.findByRole('region', { name: '저장한 글' });
    await within(panel).findByTestId('saved-empty');
    (api.savedMessages as ReturnType<typeof vi.fn>).mockImplementation(async (state: 'open' | 'done') =>
      (state === 'open' ? [entry('m7', 'open')] : []));

    act(() => {
      (c as unknown as { handleEvent: (e: unknown) => void }).handleEvent({ type: 'saved.changed', messageId: 'm7', state: 'open', accountId: 'u1' });
    });
    await waitFor(() => expect(within(panel).getByTestId('saved-entry-m7')).toBeTruthy());
  });

  it('다른 기기에서 완료로 옮긴 것은 열린 "할 것" 칸에서 바로 빠진다', async () => {
    const { c, api } = realController();
    (api.savedMessages as ReturnType<typeof vi.fn>).mockImplementation(async (state: 'open' | 'done') =>
      (state === 'open' ? [entry('m7', 'open')] : []));
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('rail-saved'));
    const panel = await screen.findByRole('region', { name: '저장한 글' });
    await within(panel).findByTestId('saved-entry-m7');
    (api.savedMessages as ReturnType<typeof vi.fn>).mockImplementation(() => new Promise(() => undefined));

    act(() => {
      (c as unknown as { handleEvent: (e: unknown) => void }).handleEvent({ type: 'saved.changed', messageId: 'm7', state: 'done', accountId: 'u1' });
    });
    await waitFor(() => expect(within(panel).queryByTestId('saved-entry-m7')).toBeNull());
  });

  it('담은 뒤 같은 칸이 해제로 바뀐다 — 재마운트 없이도', async () => {
    realController();
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);

    fireEvent.click(screen.getByTestId('toolbar-save'));
    await waitFor(() => expect(
      screen.getByTestId('rail-saved').getAttribute('aria-label'),
    ).toContain('저장한 글 1개'));

    expect(screen.getByTestId('toolbar-save').getAttribute('aria-label')).toBe('저장 풀기');
  });
});

/** 읽는 중에 볼 수 없게 된 글 — 서버 답을 기다리지 않고 치운다. 다시 읽기는 일부러 답하지 않게 둔다. */
describe('저장한 글 — 읽는 중에 사라지면 바로 치운다', () => {
  const SECRET = 'body of m1';
  const live = async (rows = [entry('m1', 'open'), entry('m2', 'open', { channelId: 'c2' })]) => {
    const api = fakeApi({
      savedMessages: vi.fn(async (state: 'open' | 'done') => (state === 'open' ? rows : [])),
      savedSummary: vi.fn(async () => ({ openCount: rows.length, messageIds: rows.map((r) => r.messageId) })),
    });
    const c = new Controller(api);
    setController(c);
    useAppStore.getState().set({ channels: [chan('c1', 'general'), chan('c2', 'other')], connected: true });
    const view = renderSaved();
    await within(screen.getByTestId('saved-reader')).findByText(SECRET);
    const reads = api.savedMessages as ReturnType<typeof vi.fn>;
    reads.mockImplementation(() => new Promise(() => undefined));
    const emit = (e: unknown): void => act(() => { (c as unknown as { handleEvent: (e: unknown) => void }).handleEvent(e); });
    return { ...view, api, reads, emit };
  };

  it('지워지면 본문과 쓴 사람이 두 칸에서 함께 사라진다', async () => {
    const { container, emit, reads } = await live();
    const before = reads.mock.calls.length;
    emit({ type: 'message.deleted', channelId: 'c1', messageId: 'm1' });
    expect(container.innerHTML).not.toContain(SECRET);
    expect(screen.getByTestId('saved-reader-gone').textContent).toContain('이 글은 지워졌다');
    expect(screen.getByTestId('saved-reader').textContent).not.toContain('someone');
    expect(reads.mock.calls.length).toBe(before + 1);
  });

  it('받는 중에 지워지거나 고쳐지면 늦게 온 옛 답이 옛 본문을 세우지 않는다', async () => {
    const answers: ((rows: SavedMessageRow[]) => void)[] = [];
    const api = fakeApi({
      savedMessages: vi.fn(() => new Promise<SavedMessageRow[]>((r) => { answers.push(r); })),
      savedSummary: vi.fn(async () => ({ openCount: 2, messageIds: ['m1', 'm2'] })),
    });
    const c = new Controller(api);
    setController(c);
    const { container } = renderSaved();
    await waitFor(() => expect(answers).toHaveLength(1));

    // 고침: 받는 중이던 답은 버리고 다시 받는다.
    act(() => useAppStore.getState().set({ savedEdit: msg('m2', 'c1', 3, 'new text', 'u2') }));
    expect(answers).toHaveLength(2);
    await act(async () => { answers[0]!([entry('m2', 'open')]); await Promise.resolve(); });
    expect(container.innerHTML).not.toContain('body of m2');

    // 삭제: 이미 아는 삭제를 온 답에 겹친다.
    act(() => useAppStore.getState().set({ goneMessageIds: ['m1'] }));
    await act(async () => { answers.at(-1)!([entry('m1', 'open')]); await Promise.resolve(); });
    await screen.findByTestId('saved-entry-m1');
    expect(container.innerHTML).not.toContain(SECRET);
    expect(screen.getByTestId('saved-reader-gone').textContent).toContain('이 글은 지워졌다');
  });

  it('채널에서 빠지면 본문·쓴 사람·채널 이름이 사라지고 다른 채널의 글은 남는다', async () => {
    const { container, emit } = await live();
    emit({ type: 'channel.deleted', channelId: 'c1' });
    expect(container.innerHTML).not.toContain(SECRET);
    expect(container.innerHTML).not.toContain('general');
    expect(screen.getByTestId('saved-reader-gone').textContent).toContain('이 글을 볼 수 없다');
    expect(screen.getByTestId('saved-entry-m2').textContent).toContain('body of m2');
  });

  it('지워지기 전에 떠난 읽기가 늦게 와도 본문이 되살아나지 않는다', async () => {
    const { container, emit, reads } = await live();
    let late!: (rows: SavedMessageRow[]) => void;
    reads.mockImplementationOnce(() => new Promise((r) => { late = r; }));
    emit({ type: 'saved.changed', messageId: 'm2', state: 'open', accountId: 'u1' });
    emit({ type: 'message.deleted', channelId: 'c1', messageId: 'm1' });
    await act(async () => { late([entry('m1', 'open')]); await Promise.resolve(); });
    expect(container.innerHTML).not.toContain(SECRET);
  });

  it('옮기는 중에 지워진 글은 옮기기가 실패해도 본문 없이 돌아온다', async () => {
    const { container, emit, api } = await live();
    let fail!: (e: Error) => void;
    (api.updateSavedMessage as ReturnType<typeof vi.fn>).mockImplementation(() => new Promise((_ok, no) => { fail = no; }));
    fireEvent.click(screen.getByTestId('saved-toggle-m1'));
    emit({ type: 'message.deleted', channelId: 'c1', messageId: 'm1' });
    await act(async () => { fail(new Error('boom')); await Promise.resolve(); });
    expect((await screen.findByTestId('saved-entry-m1')).textContent).toContain('지워진 글');
    expect(container.innerHTML).not.toContain(SECRET);
  });

  it('고쳐진 글은 새 글로 바뀌고, 다시 이어지면 목록을 새로 받는다', async () => {
    const { container, emit, reads } = await live();
    await waitFor(() => expect(useAppStore.getState().savedIds).toContain('m1'));
    emit({ type: 'message.updated', message: msg('m1', 'c1', 3, 'fixed text', 'u2') });
    expect(container.innerHTML).not.toContain(SECRET);
    expect(screen.getByTestId('saved-reader').textContent).toContain('fixed text');
    const before = reads.mock.calls.length;
    act(() => useAppStore.getState().set({ connected: false }));
    act(() => useAppStore.getState().set({ connected: true }));
    expect(reads.mock.calls.length).toBe(before + 1);
  });
});

describe('저장한 글 — 읽기 칸', () => {
  const three = () => vi.fn(async (tab: 'open' | 'done') => (tab === 'open' ? ['m1', 'm2', 'm3'].map((id) => entry(id, 'open')) : []));

  it('끝냄으로 옮기면 같은 자리의 다음 글이 서고, 두 번 누름의 둘째는 그 글을 건드리지 않는다', async () => {
    const c = fakeController({ loadSavedMessages: three() });
    renderSaved();
    fireEvent.click(await screen.findByTestId('saved-entry-m2'));
    fireEvent.click(screen.getByTestId('saved-reader-toggle'), { detail: 1 });
    fireEvent.click(screen.getByTestId('saved-reader-toggle'), { detail: 2 });
    expect(c.updateSavedMessageState).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('saved-reader').textContent).toContain('body of m3');
  });

  it('되돌려진 줄에서 다시 시도할 수 있다', async () => {
    const update = vi.fn().mockRejectedValueOnce(new Error('boom')).mockResolvedValue(undefined);
    fakeController({ loadSavedMessages: three(), updateSavedMessageState: update });
    renderSaved();
    fireEvent.click(await screen.findByTestId('saved-toggle-m1'));
    const note = await screen.findByTestId('saved-move-failed-m1');
    expect(note.textContent).toContain('「끝낸 것」으로 옮기지 못해 되돌렸다');
    fireEvent.click(within(note).getByRole('button'));
    expect(update).toHaveBeenCalledTimes(2);
    expect(screen.queryByTestId('saved-entry-m1')).toBeNull();
  });

  it('저장을 풀지 못하면 글을 두고 까닭을 말한다', async () => {
    fakeController({ loadSavedMessages: three(), unsaveMessage: vi.fn(async () => { throw new Error('boom'); }) });
    renderSaved();
    fireEvent.click(await screen.findByTestId('saved-reader-unsave'));
    expect((await screen.findByRole('alert')).textContent).toContain('저장을 풀지 못했다 — boom');
    expect(screen.getByTestId('saved-entry-m1')).toBeTruthy();
  });

  it('저장한 것이 하나도 없으면 탭 대신 모으는 법을 말한다', async () => {
    fakeController();
    renderSaved();
    await waitFor(() => expect(screen.getByTestId('saved-empty').textContent).toContain('저장한 글이 없다'));
    expect(screen.queryByTestId('saved-tab-done')).toBeNull();
    expect(screen.getByTestId('saved-reader-empty').textContent).toBe('고른 글이 없다');
  });
});

describe('저장 목록의 미리보기', () => {
  it('맨 앞의 부름·주소·마크다운 기호를 걷는다', () => {
    expect(savedPreview('@writer harkroom://message/abc **재료 검색** [표](https://example.com/a) 봐 줘')).toBe('↗ 재료 검색 표 봐 줘');
    expect(savedPreview('# 제목\n\n| 화면 | 전 |\n|---|---|\n| 목록 | 1초 |')).toBe('제목 화면 전 목록 1초');
    // 부르기만 한 글은 빈 줄이 되지 않는다.
    expect(savedPreview('@writer')).toBe('@writer');
  });
});
