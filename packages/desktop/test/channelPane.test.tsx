import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { ChannelPane } from '../src/components/ChannelPane';
import { acc, chan, msg, scheduledApiStub } from './helpers/fakeApi';
import { undoSendStorage } from '../src/lib/prefs';

/**
 * **언어를 한국어로 고정한다.** 이 파일이 재는 것은 언어가 아니라 **그 언어로 표현된
 * 규율**이다 — 문구가 사전을 지나게 된 뒤(i18n 이전)에도 그 규율은 그대로여야 하므로,
 * 한국어 문구를 재는 줄을 지우는 대신 언어를 못 박는다. `gallery.test.tsx`·
 * `skillsSettings.test.tsx`·`agentGrid.test.tsx`·`accountAvatar.test.tsx` 가 세운 선례다.
 */
beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => usePrefsStore.getState().setLocale('system'));

const fakeController = () => {
  const c = {
    send: vi.fn(async () => undefined),
    openThread: vi.fn(),
    editMessage: vi.fn(async () => undefined),
    deleteMessage: vi.fn(async () => undefined),
    loadOlder: vi.fn(async () => undefined),
    // 문서 탭(UX ①)이 열 때 받아 온다.
    loadChannelDoc: vi.fn(async () => null),
    // #222: 컴포저가 예약 목록을 읽는다 — 목에 이 표면이 없으면 화면이 뜨지 않는다.
    api: scheduledApiStub(),
  };
  setController(c as unknown as Controller);
  return c;
};

beforeEach(() => {
  // 이 파일이 검증하는 것은 보냄 취소 창이 아니다(#223) — 창을 끄고 즉시 전송 경로를 본다.
  // 창 자체는 undoSend.test.tsx 가 단독으로 지킨다.
  undoSendStorage.saveWindowMs(0);
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'admin'),
    accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'bot', 'agent') },
    channels: [chan('c1', 'general', 'main-repo')],
    activeChannelId: 'c1',
    messages: {
      c1: [
        msg('m1', 'c1', 1, 'hello world', 'u2'),
        msg('m2', 'c1', 2, 'thread reply hidden', 'u1', { threadRootId: 'm1' }),
        msg('m3', 'c1', 3, 'system message text', 'u2', {
          kind: 'system', meta: { repo: 'main-repo', oid: 'i1', avcsType: 'intent' },
        }),
      ],
    },
  });
});

// **언어를 고정한다**(이 묶음의 문구가 사전을 지나면서 기본이 영어가 됐다). 이 파일이
// 재는 것은 언어가 아니라 **그 언어로 표현된 규율**이다 — 언어를 재는 자리는
// `i18n.test.tsx` 하나이고, 두 곳에서 재면 문구를 고칠 때 한쪽만 고쳐진다
// (`gallery.test.tsx`·`skillsSettings.test.tsx`·`agentGrid.test.tsx` 와 같은 규약).
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
});

describe('DM 머리', () => {
  const open = (memberIds: string[]) => {
    fakeController();
    useAppStore.getState().set({ channels: [], dms: [{ id: 'd1', memberIds, lastMessageAt: null }], activeChannelId: 'd1', messages: { d1: [] } });
    render(<ChannelPane />);
    return screen.getByTestId('dm-header-avatar');
  };
  it('상대의 아바타가 이름 앞에 서고 낭독기는 이름만 읽는다', () => {
    const face = open(['u1', 'u2']);
    expect(face.getAttribute('aria-hidden')).toBe('true');
    expect(face.nextElementSibling?.textContent).toBe('bot');
  });
  it('혼자 쓰는 메모는 머리에 「나」라고 적는다', () => {
    expect(open(['u1']).nextElementSibling?.textContent).toBe('나');
  });
  it('목록에 아직 없는 대화는 「나」라고 적지 않고 비워 둔다', () => {
    fakeController();
    useAppStore.getState().set({ channels: [], dms: [], activeChannelId: 'd9', messages: { d9: [] } });
    render(<ChannelPane />);
    expect(screen.getByTestId('dm-header-name').textContent).toBe('');
    expect(screen.queryByTestId('dm-header-avatar')).toBeNull();
  });
  it('지운 에이전트는 머리와 입력칸에 난수 이름 대신 지웠다고 적는다', () => {
    const { accounts } = useAppStore.getState();
    useAppStore.getState().set({ accounts: { ...accounts, u2: { ...accounts.u2!, handle: 'deleted-6e73a89f', deleted: true } } });
    expect(open(['u1', 'u2']).nextElementSibling?.textContent).toBe('지운 에이전트');
    expect(document.body.innerHTML).not.toContain('deleted-6e73a89f');
    expect(document.body.innerHTML).toContain('지운 에이전트에게');
  });
  it('긴 이름은 줄고 전체 이름은 title 로 읽는다', () => {
    const name = open(['u1', 'u2']).nextElementSibling!;
    expect(name.className).toContain('truncate');
    expect(name.getAttribute('title')).toBe('bot');
  });
});

describe('ChannelPane', () => {
  /**
   * **문서·파일은 탭이다**(UX ① H1). 곁창이던 때는 채널 열이 좁을 때 곁창이 320px 을 먼저
   * 가져가 작성창이 20px 로 무너졌다. 탭은 채널 칸을 나눠 쓰지 않고 덮는다 — 그리고
   * 대화는 **내리지 않는다**(스크롤 자리·초안이 그 안에 산다). 덮인 동안 밑의 작성창에
   * 포커스가 새지 않게 `inert` 가 걸린다.
   */
  it('문서 탭은 대화를 내리지 않고 덮으며, 대화 탭으로 돌아오면 그대로다', async () => {
    fakeController();
    render(<ChannelPane />);
    const composer = screen.getByPlaceholderText(/글 쓰기$/);
    expect(screen.getByTestId('channel-view-messages').getAttribute('aria-selected')).toBe('true');

    fireEvent.click(screen.getByTestId('channel-view-doc'));
    expect(screen.getByTestId('channel-view-doc').getAttribute('aria-selected')).toBe('true');
    // 작성창은 **남아 있고**(같은 노드), 덮인 상자 안에 있다.
    expect(screen.getByPlaceholderText(/글 쓰기$/)).toBe(composer);
    expect(composer.closest('[inert]')).not.toBeNull();

    fireEvent.click(screen.getByTestId('channel-view-messages'));
    expect(screen.getByPlaceholderText(/글 쓰기$/)).toBe(composer);
    expect(composer.closest('[inert]')).toBeNull();
  });

  it('DM 에는 문서 탭이 없다 — 눌러도 아무 일 없는 죽은 탭을 그리지 않는다', () => {
    fakeController();
    useAppStore.getState().set({
      channels: [],
      dms: [{ id: 'd1', memberIds: ['u1', 'u2'] } as never],
      activeChannelId: 'd1',
      messages: { d1: [] },
    });
    render(<ChannelPane />);
    expect(screen.queryByTestId('channel-view-doc')).toBeNull();
    expect(screen.getByTestId('channel-view-files')).toBeTruthy();
  });

  // 최신 창 밖으로 밀려난 대화에 도달할 진입점. 남은 게 없으면 보이지 않아야 한다.
  it('offers a way back into older history when more remains', () => {
    const c = fakeController();
    useAppStore.getState().set({ hasMore: { c1: true } });
    render(<ChannelPane />);

    fireEvent.click(screen.getByRole('button', { name: '이전 메시지 불러오기' }));

    expect(c.loadOlder).toHaveBeenCalled();
  });

  it('hides the older-history entry point once nothing older remains', () => {
    fakeController();
    useAppStore.getState().set({ hasMore: { c1: false } });
    render(<ChannelPane />);
    expect(screen.queryByRole('button', { name: '이전 메시지 불러오기' })).toBeNull();
  });

  // 수정된 메시지는 원문과 구별돼야 한다 — 아니면 대화 기록이 조용히 바뀐다.
  it('marks a message that was edited', () => {
    fakeController();
    useAppStore.getState().set({
      messages: {
        c1: [msg('m1', 'c1', 1, '고친 문장', 'u1', { editedAt: new Date().toISOString() })],
      },
    });
    render(<ChannelPane />);
    expect(screen.getByText('(고침)')).toBeTruthy();
  });

  it('leaves an untouched message unmarked', () => {
    fakeController();
    useAppStore.getState().set({ messages: { c1: [msg('m1', 'c1', 1, '원문', 'u1')] } });
    render(<ChannelPane />);
    expect(screen.queryByText('(고침)')).toBeNull();
  });

  // 남의 말을 고치거나 지우는 진입점이 보이면 안 된다 — 서버가 막지만 UI 도 약속을 지켜야 한다.
  it('offers edit and delete only on your own message', () => {
    fakeController();
    useAppStore.getState().set({
      messages: {
        c1: [msg('m1', 'c1', 1, '내 문장', 'u1'), msg('m2', 'c1', 2, '남의 문장', 'u2')],
      },
    });
    render(<ChannelPane />);
    // #121: Edit·Delete 는 메시지 호버 툴바의 ⋯ 오버플로 메뉴 안으로 옮겨졌다.
    // #178: 트리거는 이제 **두 메시지 모두**에 있다 — 어떤 메시지든 링크는 만들 수 있어
    // 메뉴가 비지 않는다. 그래서 세는 것은 트리거 수가 아니라 각 메뉴의 내용이다.
    const triggers = screen.getAllByRole('button', { name: '더 보기' });
    expect(triggers).toHaveLength(2);
    fireEvent.click(triggers[0]!);
    expect(screen.getByRole('menuitem', { name: '고치기' })).toBeTruthy();
    expect(screen.getByRole('menuitem', { name: '지우기' })).toBeTruthy();
    // 남의 메시지에는 본문 복사만 있다(링크 복사는 2026-09-09 에 툴바로 올라갔다). 바깥
    // mousedown 으로 첫 메뉴를 닫는다 — click 만으로는 안 닫힌다(Menu 는 mousedown 을 본다).
    fireEvent.mouseDown(document.body);
    fireEvent.click(screen.getAllByRole('button', { name: '더 보기' })[1]!);
    expect(screen.getByRole('menuitem', { name: '텍스트 복사' })).toBeTruthy();
    expect(screen.queryByRole('menuitem', { name: '고치기' })).toBeNull();
    expect(screen.queryByRole('menuitem', { name: '지우기' })).toBeNull();
  });

  it('sends the rewritten body when an edit is confirmed', () => {
    const c = fakeController();
    useAppStore.getState().set({ messages: { c1: [msg('m1', 'c1', 1, '고치기 전', 'u1')] } });
    render(<ChannelPane />);

    fireEvent.click(screen.getByRole('button', { name: '더 보기' }));
    fireEvent.click(screen.getByRole('menuitem', { name: '고치기' }));
    fireEvent.change(screen.getByDisplayValue('고치기 전'), { target: { value: '고친 뒤' } });
    fireEvent.click(screen.getByRole('button', { name: '저장' }));

    expect(c.editMessage).toHaveBeenCalledWith('m1', '고친 뒤');
  });

  it('abandons an edit on cancel', () => {
    const c = fakeController();
    useAppStore.getState().set({ messages: { c1: [msg('m1', 'c1', 1, '그대로', 'u1')] } });
    render(<ChannelPane />);

    fireEvent.click(screen.getByRole('button', { name: '더 보기' }));
    fireEvent.click(screen.getByRole('menuitem', { name: '고치기' }));
    fireEvent.change(screen.getByDisplayValue('그대로'), { target: { value: '버릴 수정' } });
    fireEvent.click(screen.getByRole('button', { name: '취소' }));

    expect(c.editMessage).not.toHaveBeenCalled();
    expect(screen.getByText('그대로')).toBeTruthy();
  });

  it('deletes on confirm', () => {
    const c = fakeController();
    useAppStore.getState().set({ messages: { c1: [msg('m1', 'c1', 1, '지울 문장', 'u1')] } });
    render(<ChannelPane />);

    fireEvent.click(screen.getByRole('button', { name: '더 보기' }));
    fireEvent.click(screen.getByRole('menuitem', { name: '지우기' }));
    // 확인은 메뉴 밖 겹창에 남는다 — 메뉴 안에 두면 항목을 누르는 순간 닫히면서 확인이 사라진다.
    fireEvent.click(within(screen.getByRole('dialog', { name: '메시지를 지울까?' }))
      .getByRole('button', { name: '지우기' }));

    expect(c.deleteMessage).toHaveBeenCalledWith('m1');
  });

  // 호버해야만 나타나는 버튼으로는 "이 메시지에 답글이 있다"를 알 수 없다. 답글이 달린 메시지는
  // 스레드를 열지 않고도 그 사실이 보여야 한다.
  // #161 2단계: 서버의 replyCount 를 쓴다 — 클라이언트 계산 대신 replyCount 필드를 준다.
  it('shows a standing reply count on a message that has thread replies', () => {
    fakeController();
    useAppStore.getState().set({
      messages: {
        c1: [
          msg('m1', 'c1', 1, 'hello world', 'u2', { replyCount: 1 }),
          msg('m2', 'c1', 2, 'thread reply hidden', 'u1', { threadRootId: 'm1' }),
        ],
      },
    });
    render(<ChannelPane />);
    expect(screen.getByRole('button', { name: '답글 1개' })).toBeTruthy();
  });

  // **복수형이 실제로 갈리는지는 여기서 안 잰다** — 이 파일은 한국어로 고정돼 있고
  // 한국어는 수에 따라 명사가 안 바뀐다(그 언어의 사실). 영어의 `1 reply`/`2 replies`
  // 는 `i18n.test.tsx` 가 두 언어로 잰다. 여기서 지키는 것은 **수가 그려진다**는 것이다.
  it('draws the reply count for more than one reply', () => {
    fakeController();
    useAppStore.getState().set({
      messages: {
        c1: [
          msg('m1', 'c1', 1, 'root', 'u2', { replyCount: 2 }),
          msg('m2', 'c1', 2, 'reply one', 'u1', { threadRootId: 'm1' }),
          msg('m3', 'c1', 3, 'reply two', 'u1', { threadRootId: 'm1' }),
        ],
      },
    });
    render(<ChannelPane />);
    expect(screen.getByRole('button', { name: '답글 2개' })).toBeTruthy();
  });

  // #396: 답글이 없는 메시지는 본문 아래에 "Reply in thread" 버튼을 두지 않는다 —
  // 진입점은 호버 툴바의 아이콘("스레드에 답글 달기")으로 옮겨졌다.
  it('offers no reply count on a message without replies', () => {
    fakeController();
    useAppStore.getState().set({ messages: { c1: [msg('m1', 'c1', 1, 'lonely', 'u2')] } });
    render(<ChannelPane />);
    expect(screen.queryByRole('button', { name: /repl(y|ies)$/ })).toBeNull();
    expect(screen.queryByRole('button', { name: /^답글 \d+개$/ })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Reply in thread' })).toBeNull();
    expect(screen.getByRole('button', { name: '스레드에 답글 달기' })).toBeTruthy();
  });

  it('opens the thread from the reply count', () => {
    const c = fakeController();
    useAppStore.getState().set({
      messages: {
        c1: [
          msg('m1', 'c1', 1, 'hello world', 'u2', { replyCount: 1 }),
          msg('m2', 'c1', 2, 'thread reply hidden', 'u1', { threadRootId: 'm1' }),
        ],
      },
    });
    render(<ChannelPane />);
    fireEvent.click(screen.getByRole('button', { name: '답글 1개' }));
    expect(c.openThread).toHaveBeenCalledWith('m1');
  });

  // DM은 채널이 아니다 — '#' 접두사는 존재하지 않는 채널 이름을 가리킨다.
  it('addresses the composer to the person in a DM, without a channel prefix', () => {
    fakeController();
    useAppStore.getState().set({
      dms: [{ id: 'd1', memberIds: ['u1', 'u2'], lastMessageAt: null }],
      activeChannelId: 'd1',
      messages: { d1: [] },
    });
    render(<ChannelPane />);
    expect(screen.getByPlaceholderText('bot에게 메시지 보내기')).toBeTruthy();
  });

  it('혼자 쓰는 메모의 글 칸은 빈 이름 대신 「나에게 메모 남기기」다', () => {
    fakeController();
    useAppStore.getState().set({
      dms: [{ id: 'd1', memberIds: ['u1'], lastMessageAt: null }],
      activeChannelId: 'd1',
      messages: { d1: [] },
    });
    render(<ChannelPane />);
    expect(screen.getByPlaceholderText('나에게 메모 남기기')).toBeTruthy();
  });

  it('keeps the channel prefix on the composer for a standard channel', () => {
    fakeController();
    render(<ChannelPane />);
    expect(screen.getByPlaceholderText('#general에 글 쓰기')).toBeTruthy();
  });

  it('renders root messages only, resolves author handles', () => {
    fakeController();
    render(<ChannelPane />);
    expect(screen.getByText('hello world')).toBeTruthy();
    expect(screen.queryByText('thread reply hidden')).toBeNull();
    expect(screen.getAllByText('bot').length).toBeGreaterThan(0);
  });

  it('marks system messages with avcsType chip', () => {
    fakeController();
    render(<ChannelPane />);
    expect(screen.getByText('intent')).toBeTruthy();
  });

  it('sends on Enter and clears composer', () => {
    const c = fakeController();
    render(<ChannelPane />);
    const box = screen.getByPlaceholderText('#general에 글 쓰기') as HTMLTextAreaElement;
    fireEvent.change(box, { target: { value: 'hi there' } });
    fireEvent.keyDown(box, { key: 'Enter' });
    expect(c.send).toHaveBeenCalledWith('hi there', [], 'c1');
    expect(box.value).toBe('');
  });

  // #396: m1 은 "1 reply" pill 로 보이고, m3 은 답글이 없어 pill 대신 호버 툴바의
  // "스레드에 답글 달기" 아이콘으로 스레드를 연다.
  it('opens a thread from a message that has no replies yet', () => {
    const c = fakeController();
    // #161 2단계: 서버의 replyCount 를 쓴다. 2026-09-09 부터 툴바의 스레드 칸은 답글
    // 유무와 **무관하게** 서므로 m1·m3 둘 다 갖는다 — 여기서 누르는 것은 목록의 셋째 행
    // (m3, 답글 없는 말)이고, 그것이 이 테스트의 이름이다.
    useAppStore.getState().set({
      messages: {
        c1: [
          msg('m1', 'c1', 1, 'hello world', 'u2', { replyCount: 1 }),
          msg('m2', 'c1', 2, 'thread reply hidden', 'u1', { threadRootId: 'm1' }),
          msg('m3', 'c1', 3, 'no replies yet', 'u2'),
        ],
      },
    });
    render(<ChannelPane />);
    const threadBtns = screen.getAllByRole('button', { name: '스레드에 답글 달기' });
    fireEvent.click(threadBtns[threadBtns.length - 1]!);
    expect(c.openThread).toHaveBeenCalledWith('m3');
  });

  it('ignores whitespace-only input and keeps draft', () => {
    const c = fakeController();
    render(<ChannelPane />);
    const box = screen.getByPlaceholderText('#general에 글 쓰기') as HTMLTextAreaElement;
    fireEvent.change(box, { target: { value: '   ' } });
    fireEvent.keyDown(box, { key: 'Enter' });
    expect(c.send).not.toHaveBeenCalled();
    expect(box.value).toBe('   ');
  });

  it('restores draft when send fails', async () => {
    const c = fakeController();
    c.send.mockRejectedValueOnce(new Error('send failed'));
    render(<ChannelPane />);
    const box = screen.getByPlaceholderText('#general에 글 쓰기') as HTMLTextAreaElement;
    fireEvent.change(box, { target: { value: 'hi there' } });
    fireEvent.keyDown(box, { key: 'Enter' });
    expect(c.send).toHaveBeenCalledWith('hi there', [], 'c1');
    await waitFor(() => expect(box.value).toBe('hi there'));
  });
});

describe('ChannelPane 검색 버튼 (#258)', () => {
  it('헤더에 검색 버튼이 있고 접근 가능한 이름이 있다', () => {
    fakeController();
    render(<ChannelPane onOpenSearch={vi.fn()} />);
    expect(screen.getByRole('button', { name: '이 채널에서 찾기' })).toBeTruthy();
  });

  it('검색 버튼을 누르면 onOpenSearch 가 scoped=true 로 불린다', () => {
    const onOpenSearch = vi.fn();
    fakeController();
    render(<ChannelPane onOpenSearch={onOpenSearch} />);
    fireEvent.click(screen.getByRole('button', { name: '이 채널에서 찾기' }));
    expect(onOpenSearch).toHaveBeenCalledWith(true);
  });

  it('채널이 열려 있지 않으면 검색 버튼이 없다', () => {
    fakeController();
    useAppStore.getState().set({ activeChannelId: null });
    render(<ChannelPane onOpenSearch={vi.fn()} />);
    expect(screen.queryByRole('button', { name: '이 채널에서 찾기' })).toBeNull();
  });
});

describe('ChannelPane sticky mentions', () => {
  const sendMention = () => {
    const box = screen.getByRole('textbox');
    fireEvent.change(box, { target: { value: '@bot 봐줘', selectionStart: 8 } });
    fireEvent.keyDown(box, { key: 'Escape' });
    fireEvent.keyDown(box, { key: 'Enter' });
  };
  const chips = () =>
    screen.queryAllByTestId('sticky-mention').map((el) => el.getAttribute('data-handle'));

  // 채널마다 부르는 상대가 다르다. 고정이 따라오면 #general 의 에이전트가 #random 에서
  // 깨어난다.
  it('does not carry the kept mentions into another channel', async () => {
    fakeController();
    useAppStore.getState().set({ channels: [chan('c1', 'general'), chan('c2', 'random')] });
    render(<ChannelPane />);
    sendMention();
    expect(chips()).toEqual(['bot']);

    useAppStore.getState().set({ activeChannelId: 'c2' });

    await waitFor(() => expect(chips()).toEqual([]));
  });

  it('brings them back when the channel comes back', async () => {
    fakeController();
    useAppStore.getState().set({ channels: [chan('c1', 'general'), chan('c2', 'random')] });
    render(<ChannelPane />);
    sendMention();

    useAppStore.getState().set({ activeChannelId: 'c2' });
    await waitFor(() => expect(chips()).toEqual([]));
    useAppStore.getState().set({ activeChannelId: 'c1' });

    await waitFor(() => expect(chips()).toEqual(['bot']));
  });
});
