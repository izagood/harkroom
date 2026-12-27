/** 글 목록 끝의 「일하는 중」 줄. */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { ThreadRunningLines } from '../src/components/ThreadRunningLines';
import { useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import type { DrawerItem } from '../src/lib/threadWork';
import { acc } from './helpers/fakeApi';

const turn = (actorId: string, title: string | null, at: string | null = new Date(Date.now() - 125_000).toISOString()): DrawerItem => ({
  key: `turn:${actorId}`, group: 'running', actorId, title, detail: { kind: 'turn' }, at, messageId: null,
});
afterEach(cleanup);

describe('일하는 중 줄', () => {
  it('도는 에이전트마다 한 줄이고, 하는 일은 알 때만 붙는다. 터미널을 열 수 있을 때만 「자세히」 가 있다', () => {
    usePrefsStore.getState().setLocale('ko');
    useActiveStore.getState().set({ accounts: { a1: acc('a1', 'builder'), a2: acc('a2', 'tester') } });
    const open = vi.fn();
    render(<ThreadRunningLines items={[turn('a1', '첫 업로드'), turn('a2', null, null)]} onDetail={(id) => (id === 'a1' ? open : null)} />);
    const [first, second] = screen.getAllByRole('listitem');
    expect(first!.textContent).toMatch(/^builder 일하는 중 · 2분.* — 첫 업로드자세히$/);
    expect(second!.textContent).toBe('tester 일하는 중');
    fireEvent.click(screen.getByTestId('thread-running-detail'));
    expect(open).toHaveBeenCalledTimes(1);
  });

  it('도는 것이 없거나 읽지 못했으면 줄이 없다', () => {
    const unknown: DrawerItem = { ...turn('a1', null), actorId: null, detail: { kind: 'turnUnknown' } };
    render(<ThreadRunningLines items={[unknown]} onDetail={() => null} />);
    expect(screen.queryByTestId('thread-running')).toBeNull();
  });
});
