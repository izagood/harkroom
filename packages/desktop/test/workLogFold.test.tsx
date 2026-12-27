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

  it('앞은 다른 날이고 끝이 오늘이면 「오늘」을 붙이고, 하루 안의 기록에는 붙이지 않는다', () => {
    const at = (daysAgo: number, h: number) => {
      const d = new Date();
      return new Date(d.getFullYear(), d.getMonth(), d.getDate() - daysAgo, h, 5).toISOString();
    };
    const range = () => screen.getByTestId('work-log-range').textContent ?? '';
    const { rerender } = render(<MessageItem message={root({ workLog: { firstAt: at(3, 9), lastAt: at(0, 0) } })} />);
    expect(range()).toMatch(/ – 오늘 /);
    // 24시간이 안 돼도 날이 바뀌었으면 같다.
    rerender(<MessageItem message={root({ workLog: { firstAt: at(1, 23), lastAt: at(0, 0) } })} />);
    expect(range()).toMatch(/ – 오늘 /);
    rerender(<MessageItem message={root({ workLog: { firstAt: at(0, 0), lastAt: at(0, 1) } })} />);
    expect(range()).not.toContain('오늘');
    rerender(<MessageItem message={root({ workLog: { firstAt: at(5, 9), lastAt: at(2, 9) } })} />);
    expect(range()).not.toContain('오늘');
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

  const open = () => fireEvent.click(screen.getByTestId('work-log-toggle'));
  const rowsSeen = () => screen.queryAllByTestId('lane-log-row').length;

  it('지운 줄은 신호가 오면 바로 빠지고, 늦게 온 옛 답·접었다 편 뒤에도 없다', async () => {
    let late!: (v: unknown) => void;
    messages.mockResolvedValueOnce({ messages: [work('w1', 2, '비밀값'), work('w2', 3, '남는 줄')], hasMore: false })
      .mockImplementationOnce(() => new Promise((r) => { late = r; }))
      .mockResolvedValue({ messages: [work('w2', 3, '남는 줄')], hasMore: false });
    const { rerender } = render(<MessageItem message={root()} />);
    open();
    expect(await screen.findByText(/비밀값/)).toBeTruthy();
    rerender(<MessageItem message={root({ activityCount: 4 })} />);
    act(() => { useAppStore.getState().set({ goneMessageIds: ['w1'] }); });
    expect(screen.queryByText(/비밀값/)).toBeNull();
    // 지우기 전에 떠난 읽기가 옛 본문을 달고 온다.
    await act(async () => { late({ messages: [work('w1', 2, '비밀값'), work('w2', 3, '남는 줄')], hasMore: false }); });
    expect(screen.queryByText(/비밀값/)).toBeNull();
    expect(rowsSeen()).toBe(1);
    open();
    open();
    expect(await screen.findByText(/남는 줄/)).toBeTruthy();
    expect(screen.queryByText(/비밀값/)).toBeNull();
  });

  it('신호 없이 지워진 줄은 다시 받은 쪽이 덮는 범위에서 빠지고, 이어지는 앞쪽은 남는다', async () => {
    messages.mockResolvedValueOnce({ messages: [work('w5', 5, '다섯째'), work('w6', 6, '여섯째')], hasMore: true })
      .mockResolvedValueOnce({ messages: [work('w2', 2, '둘째')], hasMore: false })
      .mockResolvedValueOnce({ messages: [work('w5', 5, '다섯째'), work('w7', 7, '일곱째')], hasMore: true });
    const { rerender } = render(<MessageItem message={root()} />);
    open();
    fireEvent.click(await screen.findByRole('button', { name: '앞 기록 더 보기' }));
    expect(await screen.findByText(/둘째/)).toBeTruthy();
    rerender(<MessageItem message={root({ activityCount: 4 })} />);
    expect(await screen.findByText(/일곱째/)).toBeTruthy();
    expect(screen.queryByText(/여섯째/)).toBeNull();
    expect(screen.getByText(/둘째/)).toBeTruthy();
    expect(rowsSeen()).toBe(3);
  });

  it('새 쪽과 앞쪽 사이가 비면 앞쪽을 버리고 [앞 기록 더 보기] 로 잇는다', async () => {
    messages.mockResolvedValueOnce({ messages: [work('w2', 2, '둘째')], hasMore: false })
      .mockResolvedValueOnce({ messages: [work('w90', 90, '아흔째')], hasMore: true })
      .mockResolvedValueOnce({ messages: [work('w2', 2, '둘째'), work('w50', 50, '쉰째')], hasMore: false });
    const { rerender } = render(<MessageItem message={root()} />);
    open();
    expect(await screen.findByText(/둘째/)).toBeTruthy();
    rerender(<MessageItem message={root({ activityCount: 80 })} />);
    expect(await screen.findByText(/아흔째/)).toBeTruthy();
    expect(screen.queryByText(/둘째/)).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '앞 기록 더 보기' }));
    expect(await screen.findByText(/쉰째/)).toBeTruthy();
    expect(messages).toHaveBeenLastCalledWith('c1', { thread: 'r1', lane: 'work', before: 90, limit: 50 });
    expect(rowsSeen()).toBe(3);
  });

  it('끊겼다 이어지면 이어 받은 앞쪽까지 버리고 새로 받는다', async () => {
    act(() => { useAppStore.getState().set({ connected: true }); });
    messages.mockResolvedValueOnce({ messages: [work('w5', 5, '다섯째')], hasMore: true })
      .mockResolvedValueOnce({ messages: [work('w2', 2, '끊긴 사이 지운 글')], hasMore: false })
      .mockResolvedValueOnce({ messages: [work('w5', 5, '다섯째')], hasMore: true });
    render(<MessageItem message={root()} />);
    open();
    fireEvent.click(await screen.findByRole('button', { name: '앞 기록 더 보기' }));
    expect(await screen.findByText(/끊긴 사이 지운 글/)).toBeTruthy();
    act(() => { useAppStore.getState().set({ connected: false }); });
    act(() => { useAppStore.getState().set({ connected: true }); });
    await waitFor(() => expect(messages).toHaveBeenCalledTimes(3));
    expect(await screen.findByText(/다섯째/)).toBeTruthy();
    expect(screen.queryByText(/끊긴 사이 지운 글/)).toBeNull();
  });

  it('옛 서버의 한 쪽이 모두 사람 글이어도 「없다」고 하지 않고 앞을 더 보게 한다', async () => {
    const human = { ...msg('h9', 'c1', 9, '사람에게 한 답', 'a1', { threadRootId: 'r1' }), lane: 'human' } as MessageRow;
    messages.mockResolvedValueOnce({ messages: [human], hasMore: true })
      .mockResolvedValueOnce({ messages: [work('w2', 2, '둘째')], hasMore: false });
    render(<MessageItem message={root()} />);
    open();
    const more = await screen.findByRole('button', { name: '앞 기록 더 보기' });
    expect(screen.queryByText('보여 줄 작업 기록이 없다')).toBeNull();
    fireEvent.click(more);
    expect(await screen.findByText(/둘째/)).toBeTruthy();
    // 거른 줄이 아니라 받은 쪽의 첫 줄 앞부터 묻는다.
    expect(messages).toHaveBeenLastCalledWith('c1', { thread: 'r1', lane: 'work', before: 9, limit: 50 });
  });

  it('펼쳐 둔 동안 고친 글은 고친 본문으로 바뀐다', async () => {
    messages.mockResolvedValue({ messages: [work('w1', 2, '처음 글')], hasMore: false });
    render(<MessageItem message={root()} />);
    open();
    expect(await screen.findByText(/처음 글/)).toBeTruthy();
    act(() => { useAppStore.getState().upsertMessages('c1', [{ ...work('w1', 2, '바뀐 글'), editedAt: '2026-01-05T02:00:00Z' }]); });
    expect(screen.getByText(/바뀐 글/)).toBeTruthy();
    expect(screen.queryByText(/처음 글/)).toBeNull();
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
