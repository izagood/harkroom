/** 앱 안 링크 칩(P2) — 미리보기 캐시의 묶음·비움·404 와 칩의 상태별 모양. 소유자 결정 2026-12-10. */
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { act, cleanup, render, screen } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { Controller, setController } from '../src/state/controller';
import { MessageBody } from '../src/components/MessageBody';
import { evictRefPreview, peekRefPreview, requestRefPreview, resetRefPreviewCacheForTest } from '../src/lib/refPreviewCache';
import { acc, fakeApi } from './helpers/fakeApi';

const A = 'aaaaaaaa-1111-4111-8111-111111111111';
const B = 'bbbbbbbb-2222-4222-8222-222222222222';
const C = 'cccccccc-3333-4333-8333-333333333333';
const ok = (id: string) => ({ id, state: 'ok', channelId: 'c1', threadRootId: null, authorId: 'alice', createdAt: '2026-12-01T00:00:00Z', kind: 'text', excerpt: '**Hello** <@bob> world', attachmentCount: 0 });
const flush = () => act(async () => { await Promise.resolve(); await Promise.resolve(); await new Promise((r) => setTimeout(r, 0)); });

function setup(api: Record<string, unknown>) {
  const a = fakeApi(api as never);
  setController(new Controller(a));
  return a as unknown as Record<string, ReturnType<typeof vi.fn>>;
}

beforeEach(() => {
  cleanup();
  resetRefPreviewCacheForTest();
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('me', 'me'), accounts: { me: acc('me', 'me'), alice: acc('alice', 'alice'), bob: acc('bob', 'bob', 'agent') } });
});

describe('refPreviewCache', () => {
  it('batches ids in one request and dedupes', async () => {
    const api = setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map(ok) })) });
    requestRefPreview('message', A); requestRefPreview('message', B); requestRefPreview('message', A);
    await flush();
    expect(api.messagePreviews).toHaveBeenCalledTimes(1);
    expect(api.messagePreviews!.mock.calls[0]![0]).toEqual([A, B]);
    expect(peekRefPreview('message', A)?.state).toBe('ok');
  });

  it('evicts only the updated id on message.updated', async () => {
    const api = setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map(ok) })) });
    requestRefPreview('message', A); requestRefPreview('message', B);
    await flush();
    evictRefPreview(A);
    expect(peekRefPreview('message', A)).toBeUndefined();
    expect(peekRefPreview('message', B)?.state).toBe('ok');
    expect(api.messagePreviews).toHaveBeenCalledTimes(1);
  });

  it('404 marks the session unsupported (plain link fallback)', async () => {
    setup({});
    requestRefPreview('message', A);
    await flush();
    expect(peekRefPreview('message', C)?.state).toBe('unsupported');
  });

  it('splits more than 50 ids', async () => {
    const api = setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map(ok) })) });
    for (let i = 0; i < 60; i++) requestRefPreview('message', `${String(i).padStart(8, '0')}-1111-4111-8111-111111111111`);
    await flush();
    expect(api.messagePreviews).toHaveBeenCalledTimes(2);
  });
});

describe('MessageBody link chips', () => {
  const show = async (state: string) => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => (state === 'ok' ? ok(id) : { id, state })) })) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    expect(screen.getByTestId('ref-chip').getAttribute('data-ref-state')).toBe('loading');
    await flush();
    return screen.getByTestId('ref-chip');
  };

  it('chip lines up with the plan chip and the loading chip keeps a baseline', async () => {
    setup({ messagePreviews: vi.fn(() => new Promise(() => {})) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    const loading = screen.getByTestId('ref-chip');
    expect(loading.className).toContain('align-[1px]');
    expect(loading.className).not.toContain('h-[22px]');
    expect(loading.textContent).toContain('\u200b');
  });

  it('drag-copy keeps the original link in place of the chip', async () => {
    const chip = await show('ok');
    expect(chip.getAttribute('data-copy')).toBe(`harkroom://message/${A}`);
    const body = screen.getByTestId('message-body');
    const range = document.createRange();
    range.selectNodeContents(body);
    const sel = document.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);
    const data = new Map<string, string>();
    const ev = new Event('copy', { bubbles: true, cancelable: true }) as Event & { clipboardData: unknown };
    ev.clipboardData = { setData: (k: string, v: string) => data.set(k, v) };
    body.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    expect(data.get('text/plain')).toContain(`see harkroom://message/${A}`);
    expect(data.get('text/plain')).not.toContain('alice');
    sel.removeAllRanges();
  });

  it('ok shows author and stripped first line', async () => {
    const chip = await show('ok');
    expect(chip.textContent).toContain('alice');
    expect(chip.textContent).toContain('Hello world');
    expect(chip.getAttribute('href')).toBe(`harkroom://message/${A}`);
    expect(chip.getAttribute('aria-label')).toContain('alice');
  });

  it('locked chip never shows the author', async () => {
    const chip = await show('locked');
    expect(chip.getAttribute('data-ref-state')).toBe('locked');
    expect(chip.textContent).not.toContain('alice');
    expect(chip.className).toContain('border-dashed');
  });

  it('deleted and missing chips', async () => {
    expect((await show('deleted')).querySelector('.line-through')).not.toBeNull();
    cleanup(); resetRefPreviewCacheForTest();
    expect((await show('missing')).getAttribute('data-ref-state')).toBe('missing');
  });

  it('non-404 failure shows failed chip', async () => {
    setup({ messagePreviews: vi.fn(async () => { throw Object.assign(new Error('boom'), { status: 500 }); }) });
    render(<MessageBody body={`harkroom://message/${A}`} messageId="m1" />);
    await flush();
    expect(screen.getByTestId('ref-chip').getAttribute('data-ref-state')).toBe('failed');
  });

  it('404 falls back to the plain link', async () => {
    setup({});
    render(<MessageBody body={`harkroom://message/${A}`} messageId="m1" />);
    await flush();
    expect(screen.getByTestId('body-link').getAttribute('data-link-kind')).toBe('message');
    expect(screen.queryByTestId('ref-chip')).toBeNull();
  });

  it('bare attachment uuid becomes a 📎 chip only when meta says ok', async () => {
    setup({ attachmentMeta: vi.fn(async (ids: string[]) => ({ attachments: ids.map((id) => (id === B ? { id, state: 'ok', filename: 'notes.txt', contentType: 'text/plain', sizeBytes: 43008, messageId: null } : { id, state: 'missing' })) })) });
    render(<MessageBody body={`file ${B} and ${C}`} messageId="m1" />);
    await flush();
    const chips = screen.getAllByTestId('attachment-ref-chip');
    expect(chips).toHaveLength(1);
    expect(chips[0]!.textContent).toContain('notes.txt');
    expect(chips[0]!.textContent).toContain('42KB');
    expect(document.body.textContent).toContain(C);
  });
});
