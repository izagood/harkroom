import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import type { InboxTodayOpen, InboxTodayOpenItem } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { Controller, setController } from '../src/state/controller';
import { Workspace } from '../src/components/Workspace';
import { ApiError } from '../src/lib/api';
import { canAnswerInline, groupMyTurn } from '../src/lib/myTurn';
import { chan, fakeApi } from './helpers/fakeApi';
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

describe('groupMyTurn · canAnswerInline', () => {
  it('묶음은 권한 → 질문 → 막힘, 빈 묶음은 뺀다', () => {
    const groups = groupMyTurn([item({ kind: 'blocked' }), item({ kind: 'ask' }), item({ kind: 'permission' })]);
    expect(groups.map((g) => g.kind)).toEqual(['permission', 'ask', 'blocked']);
    expect(groupMyTurn([item({ kind: 'ask' })]).map((g) => g.kind)).toEqual(['ask']);
  });

  it('바로 누르는 것은 선택지 1~3개이고 낡지 않은 질문뿐이다', () => {
    expect(canAnswerInline(item({}))).toBe(true);
    expect(canAnswerInline(item({ staleHint: 'thread_done' }))).toBe(false);
    expect(canAnswerInline(item({ options: [1, 2, 3, 4].map((n) => ({ id: `${n}`, label: `${n}` })) }))).toBe(false);
    expect(canAnswerInline(item({ kind: 'permission', permissionRequestId: 'p1' }))).toBe(false);
    expect(canAnswerInline(item({ options: [] }))).toBe(false);
  });
});

describe('내 차례 — Workspace 배선', () => {
  beforeEach(() => {
    useAppStore.getState().set({ channels: [chan('c1', 'task')], connected: true, myTurnOpen: false });
  });

  it('사이드바 줄에 수가 서고, 누르면 가운데에 묶음별 카드가 선다', async () => {
    const api = fakeApi({
      inboxTodayOpen: vi.fn(async () => open([
        item({ kind: 'permission', messageId: 'm-perm', permissionRequestId: 'p1', question: 'Bash(kubectl get pods:*)', reason: '러너 풀 점검', options: undefined }),
        item({ isNew: true }),
        item({ messageId: 'm-old', staleHint: 'thread_done' }),
      ], true)),
    });
    setController(new Controller(api));
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);

    await waitFor(() => expect(screen.getByTestId('sidebar-my-turn-count').textContent).toBe('3'));
    fireEvent.click(screen.getByTestId('sidebar-my-turn'));

    const pane = await screen.findByTestId('my-turn-pane');
    const headings = within(pane).getAllByRole('heading', { level: 2 }).map((h) => h.textContent);
    expect(headings).toEqual(['권한 · 1', '질문 · 2']);
    // 권한은 여기서 승인하지 않는다 — 스레드로만 보낸다.
    const perm = within(pane).getByTestId('my-turn-card-permission');
    expect(within(perm).queryByRole('button', { name: '7일 허락' })).toBeNull();
    expect(within(perm).getByText('러너 풀 점검')).toBeTruthy();
    // 권한 규칙은 두 줄로 자르지 않는다 — 끝(`:*`)이 잘리면 무엇을 허락하는지 잘못 읽힌다(s317).
    expect(within(perm).getByText('Bash(kubectl get pods:*)').className).not.toContain('line-clamp');
    // 낡은 질문은 꼬리표와 함께 스레드로 보낸다.
    expect(within(pane).getByText('스레드 끝남')).toBeTruthy();
    expect(within(pane).getByText('스레드에서 고르기 →')).toBeTruthy();
    expect(within(pane).getByTestId('my-turn-truncated')).toBeTruthy();
    expect(screen.getByTestId('sidebar-my-turn').getAttribute('aria-current')).toBe('page');
  });

  it('선택지를 누르면 답하고 목록을 바로 다시 묻는다', async () => {
    let answered = false;
    const api = fakeApi({
      inboxTodayOpen: vi.fn(async () => open(answered ? [] : [item({})])),
      answerAsk: vi.fn(async () => { answered = true; return {} as never; }),
    });
    setController(new Controller(api));
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByTestId('sidebar-my-turn'));

    fireEvent.click(await screen.findByRole('button', { name: '카드 모음만' }));
    await waitFor(() => expect(api.answerAsk).toHaveBeenCalledWith('c1', 'm-ask', 'a'));
    await screen.findByTestId('my-turn-empty');
    expect(screen.queryByTestId('sidebar-my-turn-count')).toBeNull();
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

  it('옛 서버(404)면 줄을 그리지 않는다', async () => {
    const api = fakeApi({ inboxTodayOpen: vi.fn(async () => { throw new ApiError(404, 'not_found', 'not found'); }) });
    setController(new Controller(api));
    render(<Workspace onLogout={vi.fn()} onOpenSettings={vi.fn()} />);
    await waitFor(() => expect(api.inboxTodayOpen).toHaveBeenCalled());
    await waitFor(() => expect(screen.queryByTestId('sidebar-my-turn')).toBeNull());
  });
});
