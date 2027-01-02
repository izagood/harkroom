import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import type { InboxTodayOpen, InboxTodayOpenItem, MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { Controller, setController } from '../src/state/controller';
import { SearchPalette } from '../src/components/SearchPalette';
import { Workspace } from '../src/components/Workspace';
import { ApiError } from '../src/lib/api';
import { callState, canAnswerInline, permitOf, sectionOf, shownItems } from '../src/lib/myTurn';
import { refreshMyTurn } from '../src/lib/myTurn';
import { MyTurnPane } from '../src/components/MyTurnPane';
import { AskCard } from '../src/components/AskCard';
import { MessageItem } from '../src/components/MessageItem';
import { CardAlsoThreads } from '../src/components/SameRequest';
import { bodyForLineCard } from '../src/components/MandateLineBody';
import { acc, chan, fakeApi } from './helpers/fakeApi';
import { usePrefsStore } from '../src/state/prefsStore';

/**
 * 「내 차례」(s219, 소유자 2026-12-02 A안) — 사이드바 줄 + 가운데 열린 카드 모음.
 * Workspace 를 통째로 띄워 배선(줄 → 본문 → 스레드 열기 → 채널로 돌아감)을 잰다.
 */
beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

const item = (over: Partial<InboxTodayOpenItem>): InboxTodayOpenItem => ({
  kind: 'ask',
  messageId: 'm-ask',
  threadRootId: 'root1',
  channelId: 'c1',
  authorId: null,
  question: '이번 PR에 무엇을 넣을까?',
  options: [{ id: 'a', label: '카드 모음만' }, { id: 'b', label: '기기별 판까지' }],
  createdAt: '2026-12-02T03:00:00.000Z',
  isNew: false,
  ageDays: 0,
  staleHint: null,
  ...over,
});

const open = (items: InboxTodayOpenItem[], truncated = false): InboxTodayOpen => ({
  items, truncated, counts: { running: 0, waiting: 0 }, seenAt: null,
});

const perm = (kind: string, request: Record<string, unknown> = {}, options = ['approve_mandate', 'approve_turn', 'deny'], over: Partial<InboxTodayOpenItem> = {}) => item({
  kind: 'permission', messageId: `m-${kind}`, permissionRequestId: `p-${kind}`, authorId: 'bot', question: 'Bash(kubectl get pods:*)', options: undefined,
  reason: '러너 풀 점검', permissionOptions: options.map((id) => ({ id, label: id })),
  permissionRequest: {
    requestId: `p-${kind}`, agentId: 'bot', ownerAccountId: 'me', kind, target: 'example/app', status: 'pending', warnings: [],
    line: { cap: kind, scope: 'Bash(kubectl get pods:*)', limits: { approve_turn: { turn: true }, approve_once: { uses: 1, untilMs: 3_600_000 } } }, ...request,
  },
  ...over,
});
const ROOT = '00000000-0000-4000-8000-000000000001';
const once = (reason = 'not_granted') => ({ once: { number: 42, headSha: 'a1b2c3d4e5', reason } });

describe('줄 고르기 규칙', () => {
  it('일이 이어진다고 서버가 말한 허락만 접는 묶음으로 간다 — 모르면 내가 정할 것이다(E)', () => {
    expect(sectionOf(perm('tool', {}, undefined, { stopped: false }))).toBe('permits');
    expect(sectionOf(perm('tool', {}, undefined, { stopped: true }))).toBe('decide');
    expect(sectionOf(perm('tool'))).toBe('decide');
    expect(sectionOf(item({}))).toBe('decide');
    expect(sectionOf(item({ kind: 'blocked' }))).toBe('unfinished');
  });

  it('한 번짜리 좁은 허락만 목록에서 고른다 — 모르는 꼴은 모두 스레드로', () => {
    expect(permitOf(perm('tool'))).toEqual({ optionId: 'approve_turn', merge: false });
    expect(permitOf(perm('command', { files: [] }, ['approve_once', 'deny']))).toEqual({ optionId: 'approve_once', merge: false });
    expect(permitOf(perm('merge', once(), ['approve_new_mandate', 'deny']))).toEqual({ optionId: 'approve_once', merge: true });
    // 넓은 허락뿐 · CI 무시 · 저장소 허락 · 붙은 파일 · 비밀·API · 줄이 없음 · 낡음 · 옛 서버
    expect(permitOf(perm('tool', {}, ['approve_new_mandate', 'deny']))).toBeNull();
    expect(permitOf(perm('merge', once('ci_not_green'), ['deny']))).toBeNull();
    expect(permitOf(perm('merge'))).toBeNull();
    expect(permitOf(perm('command', { files: [{ path: '/x' }] }, ['approve_once', 'deny']))).toBeNull();
    expect(permitOf(perm('command', { files: 'x' }, ['approve_once', 'deny']))).toBeNull();
    for (const kind of ['secret', 'api', 'later']) expect(permitOf(perm(kind, {}, ['approve_turn', 'approve_once', 'deny']))).toBeNull();
    expect(permitOf(perm('tool', { line: undefined }))).toBeNull();
    expect(permitOf(perm('tool', {}, undefined, { staleHint: 'thread_done' }))).toBeNull();
    expect(permitOf(perm('tool', {}, undefined, { permissionRequest: undefined }))).toBeNull();
  });

  it('다시 부르기는 풀릴 수 있고 부를 수 있을 때만', () => {
    const fail = (over: Partial<InboxTodayOpenItem>) => item({ kind: 'blocked', messageId: 'm-f', authorId: 'bot', failure: { code: null, retryable: true }, canInvoke: true, ...over });
    expect(callState(fail({}))).toBe('can');
    expect(callState(fail({ canInvoke: false }))).toBe('not_allowed');
    expect(callState(fail({ failure: { code: null, retryable: false } }))).toBe('useless');
    expect(callState(fail({ failure: { code: 'folder_trust', retryable: true } }))).toBe('thread');
    expect(callState(fail({ failure: undefined, canInvoke: undefined }))).toBe('unknown');
    expect(callState(fail({ failure: undefined, messageId: 'root1' }))).toBe('no_agent');
  });

  it('얼린 동안 줄을 더하지도 빼지도 않는다', () => {
    const [a, b, c] = ['a', 'b', 'c'].map((id) => item({ messageId: id }));
    const s = shownItems([a!, b!], [c!, b!], true, () => false);
    expect(s.items.map((i) => i.messageId)).toEqual(['a', 'b']);
    expect([s.waiting, [...s.gone]]).toEqual([1, ['ask:a']]);
    expect(shownItems([a!, b!], [c!, b!], false, () => false).items.map((i) => i.messageId)).toEqual(['c', 'b']);
  });

  it('바로 누르는 것은 선택지 1~3개이고 낡지 않은 질문뿐이다', () => {
    expect(canAnswerInline(item({}))).toBe(true);
    expect(canAnswerInline(item({ staleHint: 'thread_done' }))).toBe(false);
    expect(canAnswerInline(item({ options: [1, 2, 3, 4].map((n) => ({ id: `${n}`, label: `${n}` })) }))).toBe(false);
    expect(canAnswerInline(item({ kind: 'permission', permissionRequestId: 'p1' }))).toBe(false);
    expect(canAnswerInline(item({ options: [] }))).toBe(false);
  });
});

describe('내 차례 — 묶음', () => {
  const going = (over: Partial<InboxTodayOpenItem> = {}) => perm('tool', {}, undefined, { stopped: false, ...over });
  const lapsed = item({ kind: 'blocked', messageId: 'm-lapsed', authorId: 'bot', question: 'Bash(git log:*)', options: undefined, lapsedPermission: { kind: 'tool', reason: 'r' }, canInvoke: true });
  const show = (items: InboxTodayOpenItem[]) => {
    const inboxTodayOpen = vi.fn(async () => open(items));
    useAppStore.getState().set({ channels: [chan('c1', 'task')], accounts: { bot: acc('bot', 'reviewer', 'agent') }, connected: true });
    setController(new Controller(fakeApi({ inboxTodayOpen })));
    render(<MyTurnPane onOpenThread={vi.fn()} />);
    return { serve: async (next: InboxTodayOpenItem[]) => { inboxTodayOpen.mockResolvedValue(open(next)); await act(() => refreshMyTurn()); } };
  };
  const cards = () => screen.queryAllByTestId(/^my-turn-card-/).map((c) => c.getAttribute('data-card'));

  it('정할 것 → 접힌 허락 → 못 한 일 순이고, 허락 줄은 누르면 펼쳐지고 거르기로도 펼쳐진다', async () => {
    show([lapsed, going({ isNew: true }), item({})]);
    const row = await screen.findByTestId('my-turn-permits-toggle');
    expect(row.textContent).toBe('▸허락 1건· 새로 옴 1· 답을 기다리는 동안에도 일은 계속된다');
    expect(row.getAttribute('aria-expanded')).toBe('false');
    expect(cards()).toEqual(['ask:m-ask', 'blocked:m-lapsed']);
    fireEvent.click(row);
    expect(cards()).toEqual(['ask:m-ask', 'permission:p-tool', 'blocked:m-lapsed']);
    fireEvent.click(row);
    fireEvent.click(screen.getByTestId('my-turn-filter-permission'));
    expect(cards()).toEqual(['permission:p-tool']);
    expect(screen.queryByTestId('my-turn-section-unfinished')).toBeNull();
  });

  it('닫힌 허락은 무엇을 청했고 언제 닫혔는지 적고 다시 부를 수 있다', async () => {
    show([lapsed]);
    const card = await screen.findByTestId('my-turn-card-blocked');
    expect(card.textContent).toContain('시간 지남');
    expect(card.textContent).toContain('reviewer 가 허락을 받지 못해 일을 끝내지 못했다');
    expect(card.textContent).toContain('Bash(git log:*)');
    expect(within(card).getAllByRole('button').map((b) => b.textContent)).toEqual(['다시 부르기', '스레드 열기 →']);
  });

  it('펼쳤거나 보내기를 기다리는 동안 묶음을 옮기지 않고, 접어도 기다리는 카드는 보인다(F·G)', async () => {
    const { serve } = show([going({ alsoThreads: [{ threadRootId: 'r2' }] }), item({})]);
    fireEvent.click(await screen.findByTestId('my-turn-permits-toggle'));
    fireEvent.click(screen.getByTestId('my-turn-expand'));
    expect(screen.getByTestId('also-threads').textContent).toContain('이번 실행만 허락: 이 스레드에만 적용된다. 다른 1곳은 다시 묻는다');
    await serve([going({ stopped: true, alsoThreads: [{ threadRootId: 'r2' }] }), item({})]);
    const inPermits = () => within(screen.getByTestId('my-turn-section-permits')).queryAllByTestId('my-turn-card-permission').length;
    expect(inPermits()).toBe(1);
    fireEvent.click(screen.getByTestId('my-turn-allow'));
    fireEvent.click(screen.getByTestId('my-turn-permits-toggle'));
    expect(inPermits()).toBe(1);
    expect(screen.getByTestId('my-turn-wait')).toBeTruthy();
  });
});

describe('다른 스레드의 같은 요청 줄', () => {
  it.each([
    [{}, 'waiting', '허락을 다른 스레드의 카드에서 기다린다'],
    [{ answeredWith: 'approve_mandate' }, 'allowed', '✓ 허락됨'],
    [{ answeredWith: 'approve_turn' }, 'elsewhere', '다른 스레드에만 허락됨. 여기서는 다시 묻는다'],
    [{ answeredWith: 'deny' }, 'denied', '✗ 거절됨'],
    [{ closedAt: '2026-12-30T00:00:00.000Z', closedReason: 'expired' }, 'expired', '시간이 지나 닫힘'],
  ])('%j → %s', (over, state, text) => {
    const message = {
      id: 'm1', channelId: 'c1', threadRootId: 'r1', authorId: 'bot', body: 'x', createdAt: '2026-12-30T00:00:00.000Z',
      meta: {
        kind: 'ask', ask: { to: { kind: 'human' }, prompt: 'p', options: [{ id: 'approve_mandate', label: 'a' }, { id: 'deny', label: 'b' }], mirrorOf: ROOT, ...over },
        permissionMirror: { rootId: ROOT, neutral: false, sameRequest: true, target: 'Bash(git log:*)' },
      },
    } as unknown as MessageRow;
    render(<AskCard message={message} />);
    const line = screen.getByTestId('same-request');
    expect([line.dataset.state, line.textContent!.includes(text), line.textContent!.includes('Bash(git log:*)')]).toEqual([state, true, true]);
    expect(within(line).getByText('카드 보기')).toBeTruthy();
    expect(screen.queryAllByRole('button')).toEqual([]);
    expect(bodyForLineCard('x', message.meta)).toBe('');
  });
});

describe('같은 요청으로 묶인 카드 — 스레드에서', () => {
  // 서버가 내는 꼴: 권한 층 표지는 있고 `cardUi` 는 비어 있다(`card_ui.rs` cards_shared_by_threads_are_drawn_by_the_app).
  const row = (over: Record<string, unknown>) => ({
    id: 'm1', seq: 1, channelId: 'c1', threadRootId: 'r1', authorId: 'bot', kind: 'user', body: '`Bash(git log:*)` 허락을 다른 스레드의 카드에서 기다린다',
    createdAt: '2026-12-30T00:00:00.000Z', editedAt: null, reactions: [], attachments: [], ui: null, uiOrigin: 'server_grant', cardUi: null,
    replyCount: 0, participantIds: [], openAskHumanCount: 0, openAskAccountIds: [], ...over,
  }) as unknown as MessageRow;

  it('다른 스레드에는 한 줄과 [카드 보기]만 서고, 여기서 정할 것이 없어 「→ 나」가 없다', () => {
    useAppStore.getState().set({ me: acc('u1', 'me'), accounts: { bot: acc('bot', 'reviewer', 'agent') } });
    const ask = { to: { kind: 'human' }, prompt: 'p', options: [{ id: 'approve_mandate', label: 'a' }, { id: 'deny', label: 'b' }] };
    render(<MessageItem message={row({ meta: { kind: 'ask', ask: { ...ask, mirrorOf: ROOT }, permissionMirror: { rootId: ROOT, neutral: true, sameRequest: true, target: 'Bash(git log:*)' } } })} />);
    expect(screen.getByTestId('same-request').dataset.state).toBe('waiting');
    expect(screen.getByTestId('same-request-open').textContent).toBe('카드 보기');
    expect(screen.queryByTestId('audience-badge')).toBeNull();
    cleanup();
    render(<MessageItem message={row({ meta: { kind: 'ask', ask } })} />);
    expect(screen.getByTestId('audience-badge').textContent).toBe('→ 나');
  });

  const also = (ids: string[], roots: MessageRow[] = []) => {
    useAppStore.getState().set({ messages: { c1: roots } });
    render(<CardAlsoThreads ids={ids} channelId="c1" narrow="이번 실행만 허락" wide="7일 허락" />);
    return screen.getByTestId('also-threads');
  };
  const other = '00000000-0000-4000-8000-000000000002';

  it('스레드에 단 제목을 쓰고, 허락과 거절이 미치는 곳을 함께 적는다', () => {
    const box = also([ROOT, other], [row({ id: ROOT, body: '어제 배포한 것 이상 없는지 봐 줄래?', threadTitle: { agent: '배포 뒤 점검', manual: null } })]);
    expect(box.textContent).toContain('같이 기다리는 스레드: 배포 뒤 점검, 그 밖의 1곳');
    expect(box.textContent).not.toContain('어제 배포한');
    expect(box.textContent).toContain('7일 허락: 스레드 3곳에 모두 적용된다');
    expect(screen.getByTestId('reach-deny').textContent).toBe('거절: 스레드 3곳에 모두 적용된다');
    // 버튼과 같은 순서 — 좁은 허락, 7일 허락, 거절.
    expect([...box.querySelectorAll('[data-testid^="reach-"]')].map((x) => (x as HTMLElement).dataset.testid)).toEqual(['reach-here', 'reach-wide', 'reach-deny']);
  });

  it('보이지 않는 문자뿐인 이름은 없는 이름이다 — 글자 없는 링크를 두지 않는다', () => {
    const blank = { manual: '\u202e\u200b', agent: '\u2066' };
    expect(within(also([ROOT], [row({ id: ROOT, body: '\u200b', threadTitle: blank })])).getByRole('link').textContent).toBe('1곳');
    cleanup();
    // 다음 이름이 있으면 그것을 쓴다.
    expect(within(also([ROOT], [row({ id: ROOT, body: '글', threadTitle: { ...blank, agent: '배포\u202e 뒤 점검' } })])).getByRole('link').textContent).toBe('배포 뒤 점검');
  });

  it('보이는 글자가 하나도 없는 이름도 없는 이름이다 — 이모지를 잇는 문자는 지우지 않는다', () => {
    for (const blank of ['\u200c', '\u200d\u200d', '\u00ad', '\u3164', '\u2800\u00a0', '\u034f\ufe0f']) {
      expect(within(also([ROOT], [row({ id: ROOT, body: blank, threadTitle: { manual: blank, agent: null } })])).getByRole('link').textContent).toBe('1곳');
      cleanup();
    }
    expect(within(also([ROOT], [row({ id: ROOT, body: '글', threadTitle: { manual: '\u3164', agent: '👩\u200d💻 점검' } })])).getByRole('link').textContent).toBe('👩\u200d💻 점검');
    cleanup();
    expect(within(also([ROOT], [row({ id: ROOT, body: '\u3164\n배포 점검', threadTitle: null })])).getByRole('link').textContent).toBe('배포 점검');
  });

  it('이름을 모르는 스레드가 하나면 「1곳」에 링크를 걸고, 여럿이면 수만 적는다', () => {
    expect(within(also([ROOT])).getByRole('link').textContent).toBe('1곳');
    cleanup();
    const two = also([ROOT, other]);
    expect(two.textContent).toContain('같이 기다리는 스레드: 2곳');
    expect(within(two).queryByRole('link')).toBeNull();
  });
});

describe('내 차례 — Workspace 배선', () => {
  beforeEach(() => {
    useAppStore.getState().set({ channels: [chan('c1', 'task')], connected: true, myTurnOpen: false });
  });

  it('찾기 창의 허락 줄은 규칙 대신 누가 무엇을 하려는지 적는다', async () => {
    useAppStore.getState().set({ accounts: { bot: acc('bot', 'reviewer', 'agent') } });
    setController(new Controller(fakeApi({ inboxTodayOpen: vi.fn(async () => open([perm('command')])) })));
    render(<SearchPalette open onClose={vi.fn()} onOpenChannelDirectory={vi.fn()} />);
    const row = await screen.findByTestId('search-waiting-c1');
    expect(row.textContent).toContain('허락 1개 · reviewer 가 명령을 한 번 돌리려고 한다');
    expect(row.textContent).not.toContain('Bash(');
  });

  it('사이드바 줄에 수가 서고, 누르면 가운데에 카드가 선다 — 옛 서버의 허락 카드는 스레드로만 간다', async () => {
    const api = fakeApi({
      inboxTodayOpen: vi.fn(async () => open([
        perm('tool', {}, undefined, { permissionRequest: undefined, permissionOptions: undefined }),
        item({ isNew: true }),
        item({ messageId: 'm-old', staleHint: 'thread_done' }),
      ], true)),
    });
    setController(new Controller(api));
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);

    await waitFor(() => expect(screen.getByTestId('sidebar-my-turn-count').textContent).toBe('3+'));
    fireEvent.click(screen.getByTestId('sidebar-my-turn'));

    const pane = await screen.findByTestId('my-turn-pane');
    // 권한은 여기서 승인하지 않는다 — 스레드로만 보낸다.
    const card = within(pane).getByTestId('my-turn-card-permission');
    expect(within(card).getAllByRole('button').map((b) => b.textContent)).toEqual(['스레드에서 고르기 →']);
    // 권한 규칙은 두 줄로 자르지 않는다 — 끝(`:*`)이 잘리면 무엇을 허락하는지 잘못 읽힌다(s317).
    expect(within(card).getByText('Bash(kubectl get pods:*)').className).not.toContain('line-clamp');
    // 낡은 질문은 꼬리표와 함께 스레드로 보낸다.
    expect(within(pane).getByText('스레드 끝남')).toBeTruthy();
    expect(within(pane).getAllByText('스레드에서 고르기 →')).toHaveLength(2);
    expect(within(pane).getByTestId('my-turn-truncated')).toBeTruthy();
    expect(screen.getByTestId('sidebar-my-turn').getAttribute('aria-current')).toBe('page');
  });

  it('스레드 열기는 화면을 내려놓고 그 카드 글로 간다', async () => {
    const api = fakeApi({ inboxTodayOpen: vi.fn(async () => open([item({ kind: 'blocked', messageId: 'm-fail', options: undefined })])) });
    const c = new Controller(api);
    const openMessage = vi.spyOn(c, 'openMessage').mockResolvedValue(undefined);
    setController(c);
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('sidebar-my-turn'));

    fireEvent.click(await screen.findByRole('button', { name: '스레드 열기 →' }));
    expect(openMessage).toHaveBeenCalledWith('m-fail');
    await waitFor(() => expect(screen.queryByTestId('my-turn-pane')).toBeNull());
  });

  it('막힌 줄의 AI 서비스 오류는 까닭과 할 일로 적고 원문은 접는다', async () => {
    setController(new Controller(fakeApi({ inboxTodayOpen: vi.fn(async () => open([item({
      kind: 'blocked', messageId: 'm-fail', options: undefined, failure: { code: null, retryable: true },
      question: "harness API 에러: Claude Code can't use your Claude subscription, usually because…",
    })])) })));
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('sidebar-my-turn'));
    const box = await screen.findByTestId('harness-error');
    expect(box.textContent).toContain('AI 구독을 쓸 수 없다');
    expect(within(box).getByTestId('harness-error-raw').hasAttribute('open')).toBe(false);
    expect(screen.getByTestId('my-turn-pane').textContent).not.toContain('harness API');
  });

  it('옛 서버(404)면 줄을 그리지 않는다', async () => {
    const api = fakeApi({ inboxTodayOpen: vi.fn(async () => { throw new ApiError(404, 'not_found', 'not found'); }) });
    setController(new Controller(api));
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    await waitFor(() => expect(api.inboxTodayOpen).toHaveBeenCalled());
    await waitFor(() => expect(screen.queryByTestId('sidebar-my-turn')).toBeNull());
  });
});

describe('내 차례 — 5초 뒤 보내기', () => {
  let n = 0;
  beforeEach(() => {
    n += 1;
    const me = { id: 'me', handle: 'hana', kind: 'human' }, bot = { id: 'bot', handle: 'bot', kind: 'agent' };
    useAppStore.getState().set({ channels: [chan('c1', 'task')], connected: true, myTurnOpen: false, me, accounts: { me, bot } } as never);
    vi.useFakeTimers({ shouldAdvanceTime: true });
  });
  afterEach(() => { cleanup(); vi.useRealTimers(); });

  const mount = async (items: InboxTodayOpenItem[], over: Record<string, unknown> = {}) => {
    let list = items;
    const api = fakeApi({
      inboxTodayOpen: vi.fn(async () => open(list)), answerAsk: vi.fn(async () => ({ id: 'x', channelId: 'c1' }) as never),
      inboxTodaySeen: vi.fn(async () => undefined), ...over,
    });
    setController(new Controller(api));
    const view = render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(await screen.findByTestId('sidebar-my-turn'));
    await screen.findAllByTestId(`my-turn-card-${items[0]!.kind}`);
    return { api, view, setList: (next: InboxTodayOpenItem[]) => { list = next; } };
  };
  const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  // 결과는 화면 밖에 남으므로 시험마다 다른 카드를 쓴다.
  const ask = () => item({ messageId: `ask-${n}` });
  const tool = () => perm('tool', {}, undefined, { messageId: `tool-${n}`, permissionRequestId: `pt-${n}` });

  it('답은 5초 뒤에 가고, 고른 것이 보내진 뒤에도 보인다', async () => {
    const { api, setList } = await mount([ask()]);
    fireEvent.click(screen.getByRole('button', { name: '카드 모음만' }));
    await pass(4_000);
    expect(api.answerAsk).not.toHaveBeenCalled();
    setList([]);
    await pass(1_500);
    expect(api.answerAsk).toHaveBeenCalledWith('c1', `ask-${n}`, 'a');
    expect((await screen.findByTestId('my-turn-sent')).textContent).toContain('카드 모음만');
  });

  it('되돌리면 아무것도 보내지 않는다', async () => {
    const { api } = await mount([ask()]);
    fireEvent.click(screen.getByRole('button', { name: '카드 모음만' }));
    fireEvent.click(await screen.findByRole('button', { name: '되돌리기' }));
    await pass(7_000);
    expect(api.answerAsk).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: '카드 모음만' })).toBeTruthy();
  });

  it('화면을 떠나면 답은 바로 가고 허락은 취소된다', async () => {
    const { api, view } = await mount([ask(), tool()]);
    fireEvent.click(screen.getByRole('button', { name: '카드 모음만' }));
    fireEvent.click(screen.getByTestId('my-turn-expand'));
    fireEvent.click(await screen.findByTestId('my-turn-allow'));
    view.unmount();
    await pass(7_000);
    expect(api.answerAsk).toHaveBeenCalledTimes(1);
    expect(api.answerAsk).toHaveBeenCalledWith('c1', `ask-${n}`, 'a');
  });

  it('앱을 닫아도 같다 — 거절은 가고 허락은 취소된다', async () => {
    const { api } = await mount([tool(), perm('command', { files: [] }, ['approve_once', 'deny'], { messageId: `cmd-${n}`, permissionRequestId: `pc-${n}` })]);
    fireEvent.click(screen.getAllByTestId('my-turn-expand')[0]!);
    fireEvent.click(await screen.findByTestId('my-turn-allow'));
    fireEvent.click(screen.getByTestId('my-turn-expand'));
    fireEvent.click(await screen.findByTestId('my-turn-deny'));
    act(() => { window.dispatchEvent(new Event('beforeunload')); });
    await pass(7_000);
    expect(api.answerAsk).toHaveBeenCalledTimes(1);
    expect(api.answerAsk).toHaveBeenCalledWith('c1', `cmd-${n}`, 'deny');
  });

  const allowThenAnswer = async () => {
    fireEvent.click(screen.getByRole('button', { name: '카드 모음만' }));
    fireEvent.click(screen.getByTestId('my-turn-expand'));
    fireEvent.click(await screen.findByTestId('my-turn-allow'));
  };

  it('창이 숨으면 허락은 취소하고 답은 그대로 보낸다', async () => {
    const { api } = await mount([ask(), tool()]);
    await allowThenAnswer();
    const hidden = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    act(() => { document.dispatchEvent(new Event('visibilitychange')); });
    hidden.mockRestore();
    expect(screen.getByText('허락을 보내지 않았다. 보내기 전에 취소됐다.')).toBeTruthy();
    await pass(7_000);
    expect(vi.mocked(api.answerAsk).mock.calls).toEqual([['c1', `ask-${n}`, 'a']]);
  });

  // 웹뷰에 오는 Tauri 창 신호를 흉내 낸다.
  const withTauri = async (body: (emit: (event: string, payload: unknown) => void, queueSend: typeof import('../src/lib/myTurnSend').queueSend) => Promise<void>) => {
    vi.resetModules();
    const heard = new Map<string, (e: unknown) => void>();
    const cbs: ((e: unknown) => void)[] = [];
    vi.stubGlobal('__TAURI_INTERNALS__', {
      transformCallback: (cb: (e: unknown) => void) => cbs.push(cb) - 1,
      invoke: async (_cmd: string, a: { event: string; handler: number; target: unknown }) => {
        // 창을 콕 집어 들으면 Tauri 가 창 닫기 자체를 막는다.
        expect(a.target).toEqual({ kind: 'Any' });
        heard.set(a.event, cbs[a.handler]!);
        return 1;
      },
    });
    try {
      await body((event, payload) => heard.get(event)!({ payload }), (await import('../src/lib/myTurnSend')).queueSend);
    } finally { vi.unstubAllGlobals(); }
  };
  const ok = () => vi.fn(async () => ({ ok: true }) as const);

  it('메인 창 닫기 요청에도 허락을 취소한다 — 앱은 숨기만 하고 화면은 살아 있다', () => withTauri(async (emit, queueSend) => {
    const permit = ok(), deny = ok();
    queueSend('close', 'p', { act: 'permit', label: 'x', run: permit });
    queueSend('close', 'd', { act: 'deny', label: 'x', run: deny });
    emit('tauri://close-requested', null);
    await pass(7_000);
    expect(permit).not.toHaveBeenCalled();
    expect(deny).toHaveBeenCalledTimes(1);
  }));

  it('윈도우에서 최소화하면(크기 0×0) 허락만 취소하고 답은 그대로 센다', () => withTauri(async (emit, queueSend) => {
    const permit = ok(), deny = ok();
    queueSend('min', 'p', { act: 'permit', label: 'x', run: permit });
    queueSend('min', 'd', { act: 'deny', label: 'x', run: deny });
    emit('tauri://resize', { width: 0, height: 0 });
    expect(deny).not.toHaveBeenCalled();
    await pass(7_000);
    expect(permit).not.toHaveBeenCalled();
    expect(deny).toHaveBeenCalledTimes(1);
  }));

  it('창 크기만 바꾸면 허락은 그대로 간다', () => withTauri(async (emit, queueSend) => {
    const permit = ok();
    queueSend('size', 'p', { act: 'permit', label: 'x', run: permit });
    emit('tauri://resize', { width: 900, height: 700 });
    await pass(7_000);
    expect(permit).toHaveBeenCalledTimes(1);
  }));

  it('기다리는 사이 카드가 낡으면 허락을 취소하고, 목록에서 빠졌으면 끝났다고 한다', async () => {
    const card = tool(), other = perm('command', { files: [] }, ['approve_once', 'deny'], { messageId: `cmd-${n}`, permissionRequestId: `pc-${n}` });
    const { api, setList } = await mount([card, other]);
    await pass(27_000);
    for (const i of [0, 0]) {
      fireEvent.click(screen.getAllByTestId('my-turn-expand')[i]!);
      fireEvent.click(await screen.findByTestId('my-turn-allow'));
    }
    setList([{ ...card, staleHint: 'thread_done' }]);
    await pass(7_000);
    expect(api.answerAsk).not.toHaveBeenCalled();
    expect(screen.getByText('허락을 보내지 않았다. 보내기 전에 취소됐다.')).toBeTruthy();
    expect(screen.getByTestId('my-turn-failed').textContent).toContain('어떻게 끝났는지는 스레드에서 본다');
  });

  it('스레드 제목에서도 글자 방향을 바꾸는 문자를 지운다', async () => {
    await mount([item({ messageId: `t-${n}`, threadTitle: { agent: '배포\u202e 점검', manual: null } })]);
    expect(screen.getByText('스레드: 배포 점검')).toBeTruthy();
  });

  it('다른 카드를 펼친 동안에는 보낸 허락의 내용을 남긴다', async () => {
    await mount([tool(), perm('command', { files: [] }, ['approve_once', 'deny'], { messageId: `cmd-${n}`, permissionRequestId: `pc-${n}` })]);
    fireEvent.click(screen.getAllByTestId('my-turn-expand')[0]!);
    fireEvent.click(await screen.findByTestId('my-turn-allow'));
    fireEvent.click(screen.getByTestId('my-turn-expand'));
    await pass(6_000);
    expect(screen.getByTestId('my-turn-sent')).toBeTruthy();
    expect(screen.getAllByTestId('my-turn-permit')).toHaveLength(2);
    fireEvent.click(screen.getByRole('button', { name: '접기' }));
    await waitFor(() => expect(screen.queryByTestId('my-turn-permit')).toBeNull());
  });

  it('마지막 허락에 답하면 0건이 아니라 기다리는 것이 없다고 적는다', async () => {
    await mount([ask(), { ...tool(), stopped: false }]);
    fireEvent.click(screen.getByTestId('my-turn-permits-toggle'));
    fireEvent.click(screen.getByTestId('my-turn-expand'));
    fireEvent.click(await screen.findByTestId('my-turn-allow'));
    await pass(6_000);
    expect(screen.getByTestId('my-turn-permits-toggle').textContent).toBe('▾허락· 기다리는 것 없음');
  });

  it('허락은 펼친 뒤에만, 좁은 것만 보인다. 펼친 동안 새 카드는 끼지 않는다', async () => {
    const first = tool();
    const { setList } = await mount([first]);
    expect(screen.queryByTestId('my-turn-allow')).toBeNull();
    fireEvent.click(screen.getByTestId('my-turn-expand'));
    const body = await screen.findByTestId('my-turn-permit');
    expect(within(body).getByText('러너 풀 점검')).toBeTruthy();
    expect(within(body).getByTestId('mandate-line-scope').textContent).toBe('Bash(kubectl get pods:*)');
    expect(within(body).getByTestId('my-turn-allow').textContent).toBe('이번 실행만 허락');
    expect(within(body).queryByRole('button', { name: /위임장|7일/ })).toBeNull();
    setList([item({ messageId: `late-${n}` }), first]);
    await pass(30_000);
    expect(screen.queryByTestId('my-turn-card-ask')).toBeNull();
    expect(screen.getByTestId('my-turn-held')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '접기' }));
    expect(await screen.findByTestId('my-turn-card-ask')).toBeTruthy();
  });

  it('머지는 화면에 보인 PR 번호와 커밋을 보내고, 이미 끝났으면 결과를 단정하지 않는다', async () => {
    const approvePermissionOnce = vi.fn(async () => { throw new ApiError(409, 'already_decided', 'x'); });
    await mount([perm('merge', { ...once(), requestId: `pm-${n}` }, ['approve_new_mandate', 'deny'], { messageId: `mg-${n}`, permissionRequestId: `pm-${n}` })], { approvePermissionOnce });
    fireEvent.click(screen.getByTestId('my-turn-expand'));
    fireEvent.click(await screen.findByTestId('my-turn-allow'));
    await pass(6_000);
    expect(approvePermissionOnce).toHaveBeenCalledWith('bot', `pm-${n}`, { relaxChecks: false, number: 42, headSha: 'a1b2c3d4e5' });
    expect((await screen.findByTestId('my-turn-failed')).textContent).toBe('이미 끝났다이 요청은 이미 끝났다. 어떻게 끝났는지는 스레드에서 본다.스레드 열기 →');
  });

  describe('책임자가 아닌 사람 — 서버가 준 범위만 누른다', () => {
    const ONCE = { upTo: 'once', options: ['approve_once', 'approve_turn', 'deny'], why: 'stage', stage: 2 };
    const NONE = { upTo: 'none', options: [], why: 'stage', stage: 1 };
    const reply = (card?: unknown) => ({ viewerCanDecide: true, asOwner: false, decideScope: 'list', ownerAccountId: 'boss', ...(card ? { card } : {}) });
    const expand = async (it: InboxTodayOpenItem, decideCheck: ReturnType<typeof vi.fn>, over: Record<string, unknown> = {}) => {
      const accounts = { me: { id: 'me', handle: 'hana', kind: 'human' }, bot: { id: 'bot', handle: 'bot', kind: 'agent' }, boss: { id: 'boss', handle: 'alice', kind: 'human' } };
      useAppStore.getState().set({ accounts, serverVersion: { version: '0.4.400' } } as never);
      const m = await mount([{ ...it, permissionRequest: { ...it.permissionRequest, ownerAccountId: 'boss', requestId: `r-${n}` } }], { decideCheck, passwordResetNotices: async () => ({ notices: [] }), ...over });
      fireEvent.click(screen.getByTestId('my-turn-expand'));
      await screen.findByTestId('my-turn-permit');
      return m;
    };
    const merge = () => perm('merge', once(), ['approve_new_mandate', 'deny'], { messageId: `mg-${n}`, permissionRequestId: `pm-${n}` });
    afterEach(() => useAppStore.getState().set({ serverVersion: null } as never));
    const shown = () => ['my-turn-allow', 'my-turn-deny'].filter((id) => screen.queryByTestId(id));

    it('2단계 — 한 번 허락과 거절만, 줄 수 없는 더 긴 허락은 안내하지 않는다', async () => {
      const decideCheck = vi.fn(async () => reply(ONCE));
      await expand(tool(), decideCheck);
      await waitFor(() => expect(shown()).toEqual(['my-turn-allow', 'my-turn-deny']));
      expect(decideCheck).toHaveBeenCalledWith('bot', 'c1', `r-${n}`);
      expect(screen.queryByText(/더 오래 가는 허락은/)).toBeNull();
      await pass(31_000);
      expect(decideCheck).toHaveBeenCalledTimes(1);
    });

    it('1단계 — 단추 없이 누가 정하는지 적는다', async () => {
      await expand(tool(), vi.fn(async () => reply(NONE)));
      expect((await screen.findByTestId('mandate-owner-only')).textContent).toBe('책임자 @alice가 정한다 (너는 1단계)');
      expect(shown()).toEqual([]);
      expect(screen.queryByText(/스레드에서만 고른다/)).toBeNull();
    });

    it('7일만 있는 카드 — 거절만 남고 까닭을 적는다', async () => {
      await expand(perm('tool', {}, ['approve_mandate', 'deny'], { messageId: `w-${n}`, permissionRequestId: `pw-${n}` }), vi.fn(async () => reply(ONCE)));
      await waitFor(() => expect(shown()).toEqual(['my-turn-deny']));
      expect(screen.getByTestId('card-no-week').textContent).toContain('여기서 허락할 수 없다');
      expect(screen.queryByText(/스레드에서만 고른다/)).toBeNull();
    });

    it('묻는 동안 단추를 짐작하지 않고, 실패하면 다시 시도한다', async () => {
      const decideCheck = vi.fn(async (): Promise<unknown> => reply(ONCE)).mockRejectedValueOnce(new Error('offline'));
      await expand(tool(), decideCheck);
      await screen.findByTestId('card-decide-failed');
      expect(shown()).toEqual([]);
      fireEvent.click(screen.getByTestId('card-decide-retry'));
      await waitFor(() => expect(shown()).toEqual(['my-turn-allow', 'my-turn-deny']));
    });

    it('머지 — 한 번 머지할 수 있고, 계정은 고르지 못한다', async () => {
      const approvePermissionOnce = vi.fn(async () => ({}));
      await expand(merge(), vi.fn(async () => reply(ONCE)), { approvePermissionOnce });
      fireEvent.click(await screen.findByTestId('my-turn-allow'));
      await pass(6_000);
      expect(approvePermissionOnce).toHaveBeenCalledWith('bot', `r-${n}`, { relaxChecks: false, number: 42, headSha: 'a1b2c3d4e5' });
    });

    it('머지의 계정 칸 — 누가 고르는지만 적는다', async () => {
      await expand(merge(), vi.fn(async () => reply(ONCE)));
      expect((await screen.findByTestId('merge-once-operator-picks')).textContent).toBe('계정: 실행 기기가 고름 (기본)');
      expect(screen.queryByTestId('merge-once-change-account')).toBeNull();
    });

    it('옛 서버 — 머지는 전처럼 스레드로 보낸다', async () => {
      await expand(merge(), vi.fn(async () => reply()));
      await waitFor(() => expect(shown()).toEqual(['my-turn-deny']));
      expect(screen.getByText(/이 허락은 스레드에서만 고른다/)).toBeTruthy();
    });

    it('거절된 뒤 다시 펼치면 새로 묻는다', async () => {
      const decideCheck = vi.fn(async () => reply(ONCE));
      await expand(tool(), decideCheck, { answerAsk: vi.fn(async () => { throw new ApiError(403, 'forbidden', 'x'); }) });
      fireEvent.click(await screen.findByTestId('my-turn-allow'));
      await pass(6_000);
      decideCheck.mockImplementation(async () => reply(NONE));
      fireEvent.click(within(await screen.findByTestId('my-turn-failed')).getAllByRole('button')[0]!);
      fireEvent.click(await screen.findByTestId('my-turn-expand'));
      await screen.findByTestId('mandate-owner-only');
      expect(shown()).toEqual([]);
    });
  });

  it('다시 부르기는 그 스레드에 올리고, 깨어나지 않으면 부르지 못했다고 한다', async () => {
    const postMessage = vi.fn(async (..._a: unknown[]) => ({ message: { id: 'new' }, notified: { count: 0, ids: [], truncated: false } }));
    await mount([item({ kind: 'blocked', messageId: `f-${n}`, authorId: 'bot', options: undefined, failure: { code: null, retryable: true }, canInvoke: true })], { postMessage });
    fireEvent.click(screen.getByRole('button', { name: '다시 부르기' }));
    await pass(6_000);
    expect(postMessage.mock.calls[0]!.slice(0, 3)).toEqual(['c1', '@bot 다시 해 줘', 'root1']);
    expect((await screen.findByTestId('my-turn-failed')).textContent).toContain('부르지 못했다');
  });

  it('새 카드는 한 번에 모아 봤다고 적고, 모르는 옛 서버에는 다시 보내지 않는다', async () => {
    const inboxTodaySeen = vi.fn(async () => { throw new ApiError(400, 'invalid_request', 'x'); });
    const { setList } = await mount([item({ messageId: `s1-${n}`, isNew: true }), item({ messageId: `s2-${n}`, isNew: true })], { inboxTodaySeen });
    await pass(3_000);
    expect(inboxTodaySeen.mock.calls).toEqual([[[`s1-${n}`, `s2-${n}`]]]);
    setList([item({ messageId: `s3-${n}`, isNew: true })]);
    await pass(33_000);
    expect(inboxTodaySeen).toHaveBeenCalledTimes(1);
    expect(screen.getAllByTestId('my-turn-card-ask')).toHaveLength(1);
  });

  it('한 번 못 받아도 앞 목록과 사이드바 수를 남긴다', async () => {
    let down = false;
    await mount([ask()], { inboxTodayOpen: vi.fn(async () => { if (down) throw new ApiError(500, 'internal', 'internal error'); return open([ask()]); }) });
    down = true;
    await pass(30_500);
    expect(await screen.findByTestId('error-state')).toBeTruthy();
    expect(screen.getByTestId('my-turn-card-ask')).toBeTruthy();
    expect(screen.getByTestId('sidebar-my-turn-count').textContent).toBe('1');
  });
});
