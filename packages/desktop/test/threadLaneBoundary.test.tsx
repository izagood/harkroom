// s350 ③ — 표지 없는 옛 글과 표지 있는 새 글이 섞인 스레드의 경계 줄.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { ThreadPanel } from '../src/components/ThreadPanel';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc, msg } from './helpers/fakeApi';

const root = msg('m1', 'c1', 1, 'root message', 'u1');
const reply = msg('m2', 'c1', 2, 'a reply', 'u2', { threadRootId: 'm1' });
const r = (id: string, seq: number, author: string, lane: MessageRow['lane']) =>
  msg(id, 'c1', seq, `글 ${id}`, author, { threadRootId: 'm1', lane });

const openMessage = vi.fn(async () => undefined);
let api: { threadTurns: ReturnType<typeof vi.fn>; agentWakes: ReturnType<typeof vi.fn>; threadWork: ReturnType<typeof vi.fn>; threadWorkAll: ReturnType<typeof vi.fn> };

beforeEach(() => {
  openMessage.mockClear();
  api = {
    threadTurns: vi.fn(async () => []),
    agentWakes: vi.fn(async () => []),
    threadWork: vi.fn(async () => []), threadWorkAll: vi.fn(async () => []),
  };
  setController({
    api, openMessage,
    reply: vi.fn(async () => undefined), closeThread: vi.fn(), openThread: vi.fn(), retryThread: vi.fn(async () => undefined),
  } as unknown as Controller);
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'admin'),
    accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'bot', 'agent') },
    activeChannelId: 'c1', threadRootId: 'm1', connected: true,
    messages: { c1: [root, reply] },
  });
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().set({
  });
});
afterEach(() => { cleanup(); localStorage.clear(); });

describe('옛/새 경계 줄 (s350 ③)', () => {
  it('옛 글 뒤 첫 표지 글 앞에 한 번만 선다', () => {
    useAppStore.getState().set({ messages: { c1: [root, reply, r('n1', 3, 'u1', 'human'), r('n2', 4, 'u2', 'work'), r('n3', 5, 'u1', 'human')] } });
    render(<ThreadPanel />);
    const lines = screen.getAllByTestId('lane-boundary');
    expect(lines).toHaveLength(1);
    expect(lines[0]!.textContent).toContain('여기부터 작업 로그를 따로 접는다');
    const next = lines[0]!.nextElementSibling as HTMLElement;
    expect(next.textContent).toContain('글 n1');
  });

  it('옛 글만 있으면 서지 않는다', () => {
    render(<ThreadPanel />);
    expect(screen.queryByTestId('lane-boundary')).toBeNull();
  });

  it('처음부터 표지가 붙은 스레드에도 서지 않는다', () => {
    const laneRoot = { ...root, lane: 'human' as const };
    useAppStore.getState().set({ messages: { c1: [laneRoot, r('n1', 2, 'u2', 'work'), r('n2', 3, 'u1', 'human')] } });
    render(<ThreadPanel />);
    expect(screen.queryByTestId('lane-boundary')).toBeNull();
  });
});
