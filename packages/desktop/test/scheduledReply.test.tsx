// 답글 예약(스레드 시안 6판) — 답글 칸에서 건 예약은 그 스레드로 가고, 답글 칸과 채널 칸 두 곳에 보인다.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor, within } from '@testing-library/react';
import type { ScheduledMessageView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { Composer } from '../src/components/Composer';
import { acc } from './helpers/fakeApi';

const view = (id: string, extra: Partial<ScheduledMessageView> = {}): ScheduledMessageView => ({
  id, channelId: 'c1', authorId: 'u1', threadRootId: null, body: `본문 ${id}`,
  sendAt: new Date(Date.now() + 3600_000).toISOString(), createdAt: new Date().toISOString(),
  sentMessageId: null, failedReason: null, canceledAt: null, ...extra,
});

let rows: ScheduledMessageView[];
const api = {
  scheduledMessages: vi.fn(async () => rows),
  scheduleMessage: vi.fn(async () => view('new')),
  cancelScheduledMessage: vi.fn(async (id: string) => { rows = rows.filter((r) => r.id !== id); }),
};

beforeEach(() => {
  rows = [];
  vi.clearAllMocks();
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u1', 'me'), accounts: { u1: acc('u1', 'me') } });
  setController({ typing: vi.fn(), upload: vi.fn(), api } as unknown as Controller);
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

const openLater = () => {
  fireEvent.click(screen.getByRole('button', { name: '보내기 옵션' }));
  fireEvent.click(screen.getByRole('menuitem', { name: '나중에 보내기' }));
};

describe('답글 예약', () => {
  it('스레드 뿌리를 실어 예약하고, 창이 어디로 가는지 말한다', async () => {
    const onScheduled = vi.fn();
    render(<Composer onSend={vi.fn()} scopeKey="thread:r1" channelId="c1"
      reply={{ threadRootId: 'r1', title: '배포 점검', bodyFor: (s) => `${s}!`, onScheduled }} />);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: '내일 볼 것' } });
    openLater();
    expect(screen.getByTestId('schedule-reply-target').textContent).toContain('배포 점검');
    // 시각 칸에 포커스가 서야 Esc 가 창에 닿는다.
    expect(document.activeElement).toBe(screen.getByLabelText('보낼 때'));
    expect(screen.getByRole('dialog').textContent).toContain('채널에 새 글로 올라가지 않는다');
    fireEvent.click(screen.getByRole('button', { name: '예약' }));
    await waitFor(() => expect(api.scheduleMessage).toHaveBeenCalledWith('c1', '내일 볼 것!', expect.any(String), 'r1'));
    await waitFor(() => expect(onScheduled).toHaveBeenCalledTimes(1));
  });

  it('답글 칸에는 이 스레드의 예약만 선다 — 채널 글과 다른 스레드의 예약은 없다', async () => {
    rows = [view('ch'), view('here', { threadRootId: 'r1' }), view('other', { threadRootId: 'r2' })];
    render(<Composer onSend={vi.fn()} scopeKey="thread:r1" channelId="c1" reply={{ threadRootId: 'r1' }} />);
    const box = await screen.findByTestId('scheduled-replies');
    expect(box.textContent).toContain('예약한 답글 1개');
    expect(box.textContent).toContain('본문 here');
    expect(box.textContent).not.toContain('본문 ch');
    expect(box.textContent).not.toContain('본문 other');
  });

  it('채널 칸에는 답글 예약도 함께 서고 답글이라고 적는다', async () => {
    rows = [view('ch'), view('here', { threadRootId: 'r1', threadTitle: { agent: '배포 점검', manual: null } })];
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);
    const box = await screen.findByTestId('scheduled-list');
    expect(box.textContent).toContain('예약한 글 2개');
    expect(screen.getAllByTestId('scheduled-reply-mark')).toHaveLength(1);
    expect(screen.getAllByTestId('scheduled-channel-mark')).toHaveLength(1);
    expect(box.textContent).toContain('스레드 「배포 점검」에');
  });

  it('때는 제목과 따로 서서, 말줄임에 걸리지 않는다', async () => {
    rows = [view('here', { threadRootId: 'r1', threadTitle: { agent: '아주 긴 스레드 제목', manual: null } })];
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);
    const when = await screen.findByTestId('scheduled-when');
    expect(when.textContent).toMatch(/에 보낸다$/);
    expect(when.textContent).not.toContain('제목');
    expect(when.closest('.truncate')).toBeNull();
    expect(screen.getByText('스레드 「아주 긴 스레드 제목」에').className).toContain('truncate');
  });

  it('예약 창은 밖을 누르면 닫히고 쓰던 글은 남는다', () => {
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: '내일 볼 것' } });
    openLater();
    fireEvent.mouseDown(screen.getByLabelText('보낼 때'));
    expect(screen.getByRole('dialog')).toBeTruthy();
    fireEvent.mouseDown(document.body);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect((screen.getByRole('textbox') as HTMLTextAreaElement).value).toBe('내일 볼 것');
  });

  it('답글 칸에서 취소하면 채널 칸의 목록도 다시 받는다', async () => {
    rows = [view('here', { threadRootId: 'r1' })];
    render(<>
      <Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />
      <Composer onSend={vi.fn()} scopeKey="thread:r1" channelId="c1" reply={{ threadRootId: 'r1' }} />
    </>);
    await screen.findByTestId('scheduled-list');
    fireEvent.click(within(await screen.findByTestId('scheduled-replies')).getByRole('button', { name: '예약 취소' }));
    await waitFor(() => expect(screen.queryByTestId('scheduled-replies')).toBeNull());
    await waitFor(() => expect(screen.queryByTestId('scheduled-list')).toBeNull());
  });

  it('실패한 답글 예약은 까닭과 함께 답글 칸에 남는다', async () => {
    rows = [view('bad', { threadRootId: 'r1', failedReason: 'channel_archived' })];
    render(<Composer onSend={vi.fn()} scopeKey="thread:r1" channelId="c1" reply={{ threadRootId: 'r1' }} />);
    expect((await screen.findByTestId('scheduled-replies')).textContent).toContain('보내지 못함: 채널이 보관됐다');
  });
});
