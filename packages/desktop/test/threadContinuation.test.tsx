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

import { ThreadContinueButton, ThreadContinuationBands, useThreadContinuation } from '../src/components/ThreadContinuation';

function Probe({ rootId }: { rootId: string }) {
  const c = useThreadContinuation(rootId);
  return <span data-testid="probe">{c.supported ? `on:${c.view?.from ?? '-'}` : 'off'}</span>;
}

afterEach(() => { cleanup(); vi.clearAllMocks(); });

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
});
