// @vitest-environment jsdom
import { describe, it, expect, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor } from '@testing-library/react';

const openThread = vi.fn();
const api = {
  postMessage: vi.fn(async () => ({ message: { id: 'new-root' }, notified: {} })),
  continueThread: vi.fn(async () => ({ ok: true, already: false })),
  unlinkThread: vi.fn(async () => ({ ok: true, removed: true })),
  threadContinuation: vi.fn(async (): Promise<unknown> => { throw new Error('404'); }),
};
vi.mock('../src/state/controller', () => ({ getController: () => ({ openThread, api }) }));

import { ApiError } from '../src/lib/api';
import { stampLabel } from '../src/lib/day';
import { ConfirmDialog } from '../src/components/ConfirmDialog';
import { ThreadContinueButton, ThreadContinuationBands, useThreadContinuation } from '../src/components/ThreadContinuation';

function Probe({ rootId }: { rootId: string }) {
  const c = useThreadContinuation(rootId);
  return <span data-testid="probe">{c.supported ? `on:${c.view?.from ?? '-'}` : 'off'}</span>;
}

afterEach(() => { cleanup(); vi.clearAllMocks(); });

const confirmBtn = () => screen.getByRole('button', { name: /새 스레드 열기|Open new thread/ });

describe('스레드 이어 가기(C8)', () => {
  it('버튼: 같은 채널에 새 최상위 글을 올리고 그 글을 머리로 잇고 연다', async () => {
    const onDone = vi.fn();
    render(<ThreadContinueButton channelId="ch" rootId="old-root" onDone={onDone} />);
    fireEvent.click(screen.getByTestId('thread-continue'));
    fireEvent.click(screen.getByRole('button', { name: /새 스레드 열기|Open new thread/ }));
    await waitFor(() => expect(openThread).toHaveBeenCalledWith('new-root'));
    expect(api.postMessage).toHaveBeenCalledWith('ch', expect.stringContaining('harkroom://message/old-root'));
    expect(api.continueThread).toHaveBeenCalledWith('new-root', 'old-root');
    expect(onDone).toHaveBeenCalled();
  });

  it('띠: 이음이 없으면 아무것도 그리지 않는다', () => {
    const { container } = render(<ThreadContinuationBands rootId="r" view={{ threadRootId: 'r', from: null, to: [] }} onChanged={() => {}} />);
    expect(container.innerHTML).toBe('');
  });

  it('띠: 앞 스레드면 「이어 옴」+ 풀기, 이어 간 스레드면 「이어짐」', async () => {
    const onChanged = vi.fn();
    render(<ThreadContinuationBands rootId="r" view={{ threadRootId: 'r', from: 'a', to: ['b'] }} onChanged={onChanged} />);
    expect(screen.getByTestId('continuation-from')).toBeTruthy();
    expect(screen.getByTestId('continuation-to')).toBeTruthy();
    fireEvent.click(screen.getByTestId('continuation-unlink'));
    const confirms = screen.getAllByRole('button', { name: /이음 풀기|Unlink/ });
    fireEvent.click(confirms[confirms.length - 1]!);
    await waitFor(() => expect(api.unlinkThread).toHaveBeenCalledWith('r'));
    await waitFor(() => expect(onChanged).toHaveBeenCalled());
  });

  it('옛 서버(읽기 실패)면 꺼진다 — 버튼·띠를 그리지 않고 잇기·풀기를 부르지 않는다', async () => {
    render(<Probe rootId="r" />);
    await waitFor(() => expect(api.threadContinuation).toHaveBeenCalledWith('r'));
    expect(screen.getByTestId('probe').textContent).toBe('off');
    expect(api.continueThread).not.toHaveBeenCalled();
  });

  it('읽기가 되면 켜지고 앞 스레드를 싣는다', async () => {
    api.threadContinuation.mockResolvedValueOnce({ threadRootId: 'r', from: 'a', to: [] });
    render(<Probe rootId="r" />);
    await waitFor(() => expect(screen.getByTestId('probe').textContent).toBe('on:a'));
  });
  it('잇기가 실패하면 올린 글을 기억해 다시 누를 때 잇기만 다시 부른다 — 새 글을 또 올리지 않는다', async () => {
    api.continueThread.mockRejectedValueOnce(new ApiError(503, 'unavailable', 'x'));
    const onDone = vi.fn();
    render(<ThreadContinueButton channelId="ch" rootId="old-root" onDone={onDone} />);
    fireEvent.click(screen.getByTestId('thread-continue'));
    fireEvent.click(confirmBtn());
    await waitFor(() => expect(screen.getByRole('button', { name: /다시 잇기|Try linking again/ })).toBeTruthy());
    expect(api.postMessage).toHaveBeenCalledTimes(1);
    expect(openThread).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: /다시 잇기|Try linking again/ }));
    await waitFor(() => expect(openThread).toHaveBeenCalledWith('new-root'));
    expect(api.postMessage).toHaveBeenCalledTimes(1);
    expect(api.continueThread).toHaveBeenCalledTimes(2);
    expect(api.continueThread).toHaveBeenLastCalledWith('new-root', 'old-root');
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it('잇기가 실패해도 [새 스레드 열기]로 이미 올린 스레드를 연다(잇지 않고)', async () => {
    api.continueThread.mockRejectedValueOnce(new ApiError(503, 'unavailable', 'x'));
    render(<ThreadContinueButton channelId="ch" rootId="old-root" onDone={() => {}} />);
    fireEvent.click(screen.getByTestId('thread-continue'));
    fireEvent.click(confirmBtn());
    await waitFor(() => expect(screen.getByRole('button', { name: /다시 잇기|Try linking again/ })).toBeTruthy());
    fireEvent.click(confirmBtn());
    expect(openThread).toHaveBeenCalledWith('new-root');
    expect(api.continueThread).toHaveBeenCalledTimes(1);
  });

  it.each([
    ['already_continued', /이미 다른 스레드에서 이어 왔다|already continues from a different thread/],
    ['other_channel', /다른 채널의 스레드와는|different channels cannot/],
    ['cycle', /서로를 앞 스레드로|point back to each other/],
  ])('잇기 거절 %s 는 코드가 아니라 문장으로 보인다', async (code, text) => {
    api.continueThread.mockRejectedValueOnce(new ApiError(409, code, 'x'));
    render(<ThreadContinueButton channelId="ch" rootId="old-root" onDone={() => {}} />);
    fireEvent.click(screen.getByTestId('thread-continue'));
    fireEvent.click(confirmBtn());
    await waitFor(() => expect(screen.getByText(text)).toBeTruthy());
    expect(screen.queryByText(new RegExp(`: ${code}$`))).toBeNull();
  });

  it('모르는 실패 코드는 일반 문장에 코드를 싣는다', async () => {
    api.continueThread.mockRejectedValueOnce(new ApiError(500, 'boom', 'x'));
    render(<ThreadContinueButton channelId="ch" rootId="old-root" onDone={() => {}} />);
    fireEvent.click(screen.getByTestId('thread-continue'));
    fireEvent.click(confirmBtn());
    await waitFor(() => expect(screen.getByText(/boom/)).toBeTruthy());
  });

  it('버튼의 ↪ 는 글자 표시(U+FE0E)이고 접근성 이름이 있다', () => {
    render(<ThreadContinueButton channelId="ch" rootId="old-root" onDone={() => {}} />);
    const b = screen.getByTestId('thread-continue');
    expect(b.textContent).toContain('\u21AA\uFE0E');
    expect(b.getAttribute('aria-label')).toMatch(/이어 가기|Continue/);
  });

  it('띠: 상대 스레드 제목을 싣고, 모르면 뺀다', () => {
    render(<ThreadContinuationBands rootId="r" view={{ threadRootId: 'r', from: 'a', to: ['b'] }}
      titleOf={(id) => (id === 'a' ? '앞 스레드 제목' : null)} onChanged={() => {}} />);
    expect(screen.getByTestId('continuation-from').textContent).toContain('앞 스레드 제목');
    expect(screen.getAllByTestId('continuation-title')).toHaveLength(1);
  });

  it('띠: 이어 간 스레드가 여럿이면 한 줄 — 가장 최근 것 + 외 n개', () => {
    const at: Record<string, string> = { b1: '2026-01-01T00:00:00Z', b2: '2026-01-02T00:00:00Z', b3: '2026-01-03T05:07:00Z' };
    render(<ThreadContinuationBands rootId="r" view={{ threadRootId: 'r', from: null, to: ['b1', 'b2', 'b3'] }}
      openedAtOf={(id) => at[id] ?? null} onChanged={() => {}} />);
    expect(screen.getAllByTestId('continuation-to')).toHaveLength(1);
    expect(screen.getByTestId('continuation-opened').textContent).toBe(
      `Thread opened ${stampLabel(at.b3!, 'en')}`);
    expect(screen.getByTestId('continuation-more').textContent).toMatch(/외 2개|\+2 more/);
    fireEvent.click(screen.getByRole('button', { name: /열기|Open/ }));
    expect(openThread).toHaveBeenCalledWith('b3');
  });

  it('다음 스레드 띠는 제목이 아니라 연 시각을 보인다 — 머리 글이 「…에서 이어 간다」여도 같은 규칙', () => {
    // titleOf 가 무엇을 주든 다음 스레드 띠에는 제목 칸이 서지 않는다(앞 스레드 띠만 제목).
    render(<ThreadContinuationBands rootId="r" view={{ threadRootId: 'r', from: 'a', to: ['b'] }}
      titleOf={(id) => (id === 'a' ? '앞 제목' : '에서 이어 간다')} openedAtOf={(id) => (id === 'b' ? '2026-12-13T17:31:00Z' : null)}
      onChanged={() => {}} />);
    const to = screen.getByTestId('continuation-to');
    expect(to.textContent).not.toContain('에서 이어 간다');
    expect(to.textContent).toContain(`Thread opened ${stampLabel('2026-12-13T17:31:00Z', 'en')}`);
    expect(screen.getByTestId('continuation-from').textContent).toContain('앞 제목');
  });

  it('다음 스레드 머리 글을 모르면(또는 시각이 깨졌으면) 시각 칸을 뺀다', () => {
    render(<ThreadContinuationBands rootId="r" view={{ threadRootId: 'r', from: null, to: ['b', 'c'] }}
      openedAtOf={(id) => (id === 'c' ? 'not-a-date' : null)} onChanged={() => {}} />);
    expect(screen.getByTestId('continuation-to')).toBeTruthy();
    expect(screen.queryByTestId('continuation-opened')).toBeNull();
    expect(screen.queryByTestId('continuation-title')).toBeNull();
  });

  it('잇기 실패 뒤 확인창: 제목이 실패를 말하고, [새 스레드 열기]는 보조 모양(주 버튼은 [다시 잇기] 하나)', async () => {
    api.continueThread.mockRejectedValueOnce(new ApiError(409, 'cycle', 'x'));
    render(<ThreadContinueButton channelId="ch" rootId="old-root" onDone={() => {}} />);
    fireEvent.click(screen.getByTestId('thread-continue'));
    expect(screen.getByText(/새 스레드에서 이어 갈까\?|Continue in a new thread\?/)).toBeTruthy();
    fireEvent.click(confirmBtn());
    await waitFor(() => expect(screen.getByText(/새 스레드와 잇지 못했다|Couldn’t link the new thread/)).toBeTruthy());
    expect(screen.queryByText(/새 스레드에서 이어 갈까\?|Continue in a new thread\?/)).toBeNull();
    const extra = screen.getByTestId('confirm-extra');
    expect(extra.className).toContain('border-border');
    expect(extra.className).not.toContain('bg-accent');
    expect(screen.getByTestId('confirm-ok').className).toContain('bg-accent');
  });
});

describe('ConfirmDialog 셋째 버튼', () => {
  it('danger 가 아니면 보조 모양, danger 면 주 모양(주황)', () => {
    const { unmount } = render(<ConfirmDialog title="t" confirmLabel="ok" onConfirm={() => {}} onCancel={() => {}}
      extraLabel="x" onExtra={() => {}} />);
    expect(screen.getByTestId('confirm-extra').className).toBe(
      'rounded-row border border-border px-3 py-1 text-fg hover:bg-surface-sunken disabled:opacity-50');
    unmount();
    render(<ConfirmDialog title="t" confirmLabel="ok" danger onConfirm={() => {}} onCancel={() => {}}
      extraLabel="x" onExtra={() => {}} />);
    expect(screen.getByTestId('confirm-extra').className).toContain('bg-accent');
  });
});
