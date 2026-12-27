/** 화면이 스레드 이름으로 쓰는 첫 글. 지키는 것: 다시 연결되면 낡은 글을 다시 받고, 빠진 채널의 글은 남기지 않는다. */
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { noteThreadRoot, refreshThreadRoots, useThreadRoots } from '../src/lib/agentTurns';
import { endSession, sessionNumber } from '../src/lib/sessionEnd';
import { setController, type Controller } from '../src/state/controller';
import { ApiError } from '../src/lib/api';

const message = vi.fn();
let controller: Controller;
beforeEach(() => { message.mockReset(); controller = { api: { message } } as unknown as Controller; setController(controller); });
afterEach(() => { cleanup(); endSession(controller); });

const row = (body: string) => ({ id: 'r1', channelId: 'c1', body });
const open = async () => {
  message.mockResolvedValueOnce(row('옛 글'));
  const hook = renderHook(() => useThreadRoots(['r1']).get('r1')?.body);
  await waitFor(() => expect(hook.result.current).toBe('옛 글'));
  return hook;
};
const refresh = (left?: string) => act(() => refreshThreadRoots(sessionNumber(controller), left));

it('다시 연결되면 다시 받는다 — 답이 올 때까지는 앞 글을 둔다', async () => {
  const { result } = await open();
  message.mockResolvedValueOnce(row('고친 글'));
  refresh();
  expect(result.current).toBe('옛 글');
  await waitFor(() => expect(result.current).toBe('고친 글'));
});

it('끊긴 사이 지워졌거나 볼 수 없게 됐으면 앞 글을 버린다', async () => {
  const { result } = await open();
  message.mockRejectedValueOnce(new ApiError(404, 'not_found', 'x'));
  refresh();
  await waitFor(() => expect(result.current).toBeUndefined());
});

it('다시 묻다가 전송만 실패하면 앞 글을 둔다', async () => {
  const { result } = await open();
  message.mockRejectedValueOnce(new Error('network'));
  refresh();
  await waitFor(() => expect(message).toHaveBeenCalledTimes(2));
  await act(async () => undefined);
  expect(result.current).toBe('옛 글');
});

it('채널에서 빠지면 곧바로 버리고, 다른 채널의 것은 둔다', async () => {
  const { result } = await open();
  refresh('c2');
  expect(result.current).toBe('옛 글');
  message.mockRejectedValue(new ApiError(403, 'forbidden', 'x'));
  refresh('c1');
  expect(result.current).toBeUndefined();
});

it('다른 세션이 같은 글 id 로 보낸 고침·삭제는 무시하고, 받은 세션의 것만 따른다', async () => {
  const { result } = await open();
  const note = (session: number, r: unknown) => act(() => noteThreadRoot(session, 'r1', r as never));
  const other = sessionNumber({});
  note(other, row('남의 글'));
  expect(result.current).toBe('옛 글');
  note(other, null);
  expect(result.current).toBe('옛 글');
  note(sessionNumber(controller), row('고친 글'));
  expect(result.current).toBe('고친 글');
});

it('묻는 중에 다른 세션의 이벤트가 와도 기다리던 답을 버리지 않는다', async () => {
  let answer!: (r: unknown) => void;
  message.mockReturnValueOnce(new Promise((r) => { answer = r; }));
  const { result } = renderHook(() => useThreadRoots(['r1']).get('r1')?.body);
  act(() => noteThreadRoot(sessionNumber({}), 'r1', row('남의 글') as never));
  expect(result.current).toBeUndefined();
  answer(row('내 글'));
  await waitFor(() => expect(result.current).toBe('내 글'));
});

it('다른 세션이 받아 둔 글은 보이지 않고, 자기 세션으로 새로 묻는다', async () => {
  const { result } = await open();
  const theirs = vi.fn().mockResolvedValue(row('이 세션의 글'));
  const second = { api: { message: theirs } } as unknown as Controller;
  act(() => setController(second));
  expect(result.current).toBeUndefined();
  await waitFor(() => expect(result.current).toBe('이 세션의 글'));
  expect(theirs).toHaveBeenCalledTimes(1);
  act(() => noteThreadRoot(sessionNumber(controller), 'r1', null));
  expect(result.current).toBe('이 세션의 글');
  endSession(second);
});
