import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { MessageItem } from '../src/components/MessageItem';
import { acc, msg } from './helpers/fakeApi';

/** 채널 글 아래의 「작업 기록 보기」(대화 쪽 시안 11판). */
const root = (extra: Partial<MessageRow> = {}): MessageRow =>
  ({ ...msg('r1', 'c1', 1, '배포해 줘', 'u1'), replyCount: 1, activityCount: 3, ...extra });
const work = (id: string, seq: number, body: string): MessageRow =>
  ({ ...msg(id, 'c1', seq, body, 'a1', { threadRootId: 'r1' }), lane: 'work' });
const messages = vi.fn();

beforeEach(() => {
  messages.mockReset();
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'hana'), accounts: { u1: acc('u1', 'hana'), a1: acc('a1', 'planner', 'agent') },
  });
  setController({ api: { messages } } as unknown as Controller);
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('작업 기록', () => {
  it('누르기 전에는 받지 않고, 누르면 그 스레드의 작업 줄만 받아 편다', async () => {
    messages.mockResolvedValue({ messages: [work('w1', 2, '넘긴 일'), { ...msg('h1', 'c1', 3, '사람에게 한 답', 'a1', { threadRootId: 'r1' }), lane: 'human' }], hasMore: false });
    render(<MessageItem message={root({ workLog: { firstAt: '2026-01-05T01:00:00Z', lastAt: '2026-01-05T01:06:00Z' } })} />);
    expect(screen.getByTestId('work-log-range').textContent).toMatch(/ – /);
    expect(messages).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('work-log-toggle'));
    await waitFor(() => expect(screen.getAllByTestId('lane-log-row')).toHaveLength(1));
    expect(messages).toHaveBeenCalledWith('c1', { thread: 'r1', lane: 'work', limit: 50 });
    // 사람에게 간 답은 옛 서버가 섞어 줘도 여기 서지 않는다.
    expect(screen.queryByText(/사람에게 한 답/)).toBeNull();
    fireEvent.click(screen.getByText('작업 기록 접기'));
    expect(screen.queryByTestId('work-log')).toBeNull();
  });

  it('서버가 시각을 안 주면 시각만 빼고, 기록이 없으면 단추도 없다', () => {
    const { rerender } = render(<MessageItem message={root()} />);
    expect(screen.getByTestId('work-log-toggle').textContent).toContain('작업 기록 보기');
    expect(screen.queryByTestId('work-log-range')).toBeNull();
    rerender(<MessageItem message={root({ activityCount: 1 })} />);
    expect(screen.queryByTestId('work-log-toggle')).toBeNull();
  });

  it('스레드 안에서는 서지 않는다', () => {
    render(<MessageItem message={root()} inThread />);
    expect(screen.queryByTestId('work-log-toggle')).toBeNull();
  });

  it('못 받으면 빈 기록이 아니라 오류와 [다시 시도] 다', async () => {
    messages.mockRejectedValueOnce(new Error('x')).mockResolvedValue({ messages: [work('w1', 2, '넘긴 일')], hasMore: false });
    render(<MessageItem message={root()} />);
    fireEvent.click(screen.getByTestId('work-log-toggle'));
    expect((await screen.findByRole('alert')).textContent).toContain('작업 기록을 불러오지 못했다');
    fireEvent.click(screen.getByRole('button', { name: '다시 시도' }));
    expect(await screen.findByText(/넘긴 일/)).toBeTruthy();
  });

  it('앞쪽이 더 있으면 이어 받고, 열어 둔 동안 줄이 늘면 다시 받는다', async () => {
    messages.mockResolvedValueOnce({ messages: [work('w5', 5, '다섯째')], hasMore: true })
      .mockResolvedValueOnce({ messages: [work('w2', 2, '둘째')], hasMore: false })
      .mockResolvedValueOnce({ messages: [work('w5', 5, '다섯째'), work('w6', 6, '여섯째')], hasMore: true });
    const { rerender } = render(<MessageItem message={root()} />);
    fireEvent.click(screen.getByTestId('work-log-toggle'));
    fireEvent.click(await screen.findByRole('button', { name: '앞 기록 더 보기' }));
    await waitFor(() => expect(screen.getAllByTestId('lane-log-row')).toHaveLength(2));
    expect(messages).toHaveBeenLastCalledWith('c1', { thread: 'r1', lane: 'work', before: 5, limit: 50 });
    expect(screen.queryByRole('button', { name: '앞 기록 더 보기' })).toBeNull();
    rerender(<MessageItem message={root({ activityCount: 4 })} />);
    await waitFor(() => expect(screen.getAllByTestId('lane-log-row')).toHaveLength(3));
    // 이미 맨 앞까지 받았으니 「더 있음」이 되살아나지 않는다.
    expect(screen.queryByRole('button', { name: '앞 기록 더 보기' })).toBeNull();
  });

  it('웹소켓으로 온 행에는 시각이 없어도 앞 값을 지킨다', () => {
    const span = { firstAt: '2026-01-05T01:00:00Z', lastAt: '2026-01-05T01:06:00Z' };
    const st = useAppStore.getState();
    act(() => { st.set({ messages: { c1: [root({ workLog: span })] } }); });
    act(() => { useAppStore.getState().upsertMessages('c1', [root({ body: '고친 글' })]); });
    const row = useAppStore.getState().messages.c1!.find((m) => m.id === 'r1')!;
    expect(row.body).toBe('고친 글');
    expect(row.workLog).toEqual(span);
  });
});
