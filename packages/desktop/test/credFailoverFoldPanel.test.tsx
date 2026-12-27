// 실행 자격 넘김 줄 접기 — 스레드 패널에서 마지막 줄만 서고, 「×N」을 누르면 숨긴 줄이 제자리에 펼쳐진다.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, act } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { ThreadPanel } from '../src/components/ThreadPanel';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc, msg } from './helpers/fakeApi';

const over = (id: string, seq: number, to = 'B') => msg(id, 'c1', seq, '↪ …', 'u2', {
  threadRootId: 'm1', kind: 'system',
  meta: {
    accountId: 'u2',
    credFailover: { kind: 'cred.failover', reason: 'quota', agentId: 'u2', from: { name: 'A', kind: 'pool' }, to: { name: to, kind: 'pool' } },
    i18n: { key: 'system.credFailover.quota', args: { agentId: 'u2', from: 'A', to } },
  },
} as never);
const root = msg('m1', 'c1', 1, 'root message', 'u1');
const say = (id: string, seq: number) => msg(id, 'c1', seq, `reply ${id}`, 'u1', { threadRootId: 'm1' });
const lines = () => screen.getAllByTestId('system-record-line').map((el) => el.textContent ?? '');

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  setController({
    api: { threadTurns: vi.fn(async () => []), agentWakes: vi.fn(async () => []), threadWork: vi.fn(async () => []), threadWorkAll: vi.fn(async () => []) },
    openMessage: vi.fn(async () => undefined),
    reply: vi.fn(async () => undefined), closeThread: vi.fn(), openThread: vi.fn(), retryThread: vi.fn(async () => undefined),
  } as unknown as Controller);
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'admin'),
    accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'bot', 'agent') },
    activeChannelId: 'c1', threadRootId: 'm1', connected: true,
    messages: { c1: [root, over('o1', 2), say('r1', 3), over('o2', 4), say('r2', 5), over('o3', 6), over('x1', 7, 'C')] },
  });
});
afterEach(() => { cleanup(); localStorage.clear(); usePrefsStore.getState().setLocale('system'); });

describe('넘김 줄 접기 (스레드 패널)', () => {
  it('같은 묶음은 마지막 줄만 서고 「×N · 첫 시각부터」가 붙는다 — 하나뿐인 줄에는 없다', () => {
    render(<ThreadPanel />);
    expect(lines()).toHaveLength(2);
    const toggles = screen.getAllByTestId('cred-fold-toggle');
    expect(toggles).toHaveLength(1);
    expect(toggles[0]!.textContent).toMatch(/^×3 · .+부터$/);
    expect(toggles[0]!.getAttribute('aria-expanded')).toBe('false');
    expect(toggles[0]!.getAttribute('aria-label')).toBe('앞의 같은 넘김 줄 2개 펼치기');
    expect(lines()[0]).toContain('「A」 사용 한도 도달 → 이 턴은 「B」(으)로 실행');
  });

  it('누르면 숨긴 줄이 제자리에 펼쳐지고 다시 누르면 접힌다', () => {
    render(<ThreadPanel />);
    fireEvent.click(screen.getByTestId('cred-fold-toggle'));
    expect(lines()).toHaveLength(4);
    const toggle = screen.getByTestId('cred-fold-toggle');
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(toggle.getAttribute('aria-label')).toBe('앞의 같은 넘김 줄 2개 접기');
    // 제자리 — 첫 넘김 줄이 첫 답글보다 앞에 선다.
    const first = screen.getAllByTestId('system-record-line')[0]!;
    const reply = screen.getByText('reply r1');
    expect(first.compareDocumentPosition(reply) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    fireEvent.click(toggle);
    expect(lines()).toHaveLength(2);
  });

  it('강조 점프의 대상이 숨은 줄이면 묶음이 펼쳐지고, 강조가 풀려도 펼친 채로 남는다', () => {
    render(<ThreadPanel />);
    act(() => { useAppStore.getState().set({ highlightedMessageId: 'o1' }); });
    expect(lines()).toHaveLength(4);
    act(() => { useAppStore.getState().set({ highlightedMessageId: null }); });
    expect(lines()).toHaveLength(4);
    expect(screen.getByTestId('cred-fold-toggle').getAttribute('aria-expanded')).toBe('true');
  });
});
