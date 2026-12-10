/** 링크 미리보기 P3 — 데스크톱 호버 팝오버·글 아래 카드(B)·3초 실패·늦은 답·계정 바뀜, 그리고 #3102 검토에서 미룬 n2~n6. */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { Controller, setController } from '../src/state/controller';
import { MessageBody } from '../src/components/MessageBody';
import { PlanRefChip } from '../src/components/PlanRefChip';
import { singleMessageLinkId, REF_POPOVER_OPEN_MS } from '../src/components/RefChips';
import { clearRefPreviewsForSession, peekRefPreview, requestRefPreview, resetRefPreviewCacheForTest, retryFailedRefPreviews, REF_PREVIEW_TIMEOUT_MS } from '../src/lib/refPreviewCache';
import { endSession } from '../src/lib/sessionEnd';
import { acc, fakeApi } from './helpers/fakeApi';

const A = 'aaaaaaaa-1111-4111-8111-111111111111';
const B = 'bbbbbbbb-2222-4222-8222-222222222222';
const ROOT = 'dddddddd-4444-4444-8444-444444444444';
const ok = (id: string, over: Record<string, unknown> = {}) => ({ id, state: 'ok', channelId: 'c1', threadRootId: null, authorId: 'alice', createdAt: '2026-12-01T00:00:00Z', kind: 'text', excerpt: 'Hello world\nsecond line', attachmentCount: 0, ...over });
const flush = () => act(async () => { await Promise.resolve(); await Promise.resolve(); await new Promise((r) => setTimeout(r, 0)); });

function setup(api: Record<string, unknown>) {
  const a = fakeApi(api as never);
  const c = new Controller(a);
  setController(c);
  return { api: a as unknown as Record<string, ReturnType<typeof vi.fn>>, controller: c };
}

beforeEach(() => {
  cleanup();
  resetRefPreviewCacheForTest();
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('me', 'me'),
    accounts: { me: acc('me', 'me'), alice: acc('alice', 'alice'), bob: acc('bob', 'bob', 'agent') },
    channels: [{ id: 'c1', name: 'task' }] as never,
  });
});
afterEach(() => { vi.useRealTimers(); });

describe('B card — one message link only', () => {
  it('counts distinct message links, not plan or attachment refs', () => {
    expect(singleMessageLinkId(`a harkroom://message/${A}`)).toBe(A);
    expect(singleMessageLinkId(`a harkroom://message/${A} b harkroom://message/${A.toUpperCase()}`)).toBe(A);
    expect(singleMessageLinkId(`a harkroom://message/${A} b harkroom://message/${B}`)).toBeNull();
    expect(singleMessageLinkId(`harkroom://message/${A} harkroom://plan/${ROOT}/s3 ${B}`)).toBe(A);
    expect(singleMessageLinkId('no links')).toBeNull();
  });

  it('renders a card under the body for one ok link', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id, { attachmentCount: 2 })) })) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    await flush();
    const card = screen.getByTestId('ref-card');
    expect(card.textContent).toContain('alice');
    expect(card.textContent).toContain('# task');
    expect(card.textContent).toContain('Hello world');
    expect(card.textContent).toContain('Attachments: 2');
  });

  it('no card for two links', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id)) })) });
    render(<MessageBody body={`harkroom://message/${A} and harkroom://message/${B}`} messageId="m1" />);
    await flush();
    expect(screen.queryByTestId('ref-card')).toBeNull();
  });

  it.each(['locked', 'deleted', 'missing'])('no card when %s', async (state) => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ({ id, state })) })) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    await flush();
    expect(screen.queryByTestId('ref-card')).toBeNull();
  });
});

describe('hover popover', () => {
  it('opens after 0.4s hover, click still goes to the original', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id, { threadRootId: ROOT })) })) });
    const openMessage = vi.spyOn(Controller.prototype, 'openMessage').mockResolvedValue(undefined as never);
    render(<MessageBody body={`see harkroom://message/${A} and harkroom://message/${B}`} messageId="m1" />);
    await flush();
    vi.useFakeTimers();
    const chip = screen.getAllByTestId('ref-chip')[0]!;
    fireEvent.mouseEnter(chip);
    act(() => { vi.advanceTimersByTime(REF_POPOVER_OPEN_MS - 50); });
    expect(screen.queryByTestId('ref-popover')).toBeNull();
    act(() => { vi.advanceTimersByTime(60); });
    const pop = screen.getByTestId('ref-popover');
    expect(pop.textContent).toContain('alice');
    expect(pop.textContent).toContain('second line');
    expect(screen.getByTestId('ref-pop-thread')).toBeTruthy();
    vi.useRealTimers();
    fireEvent.click(chip);
    await flush();
    expect(openMessage).toHaveBeenCalled();
    openMessage.mockRestore();
  });

  it('space on a focused chip opens it, Escape closes', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id)) })) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    await flush();
    const chip = screen.getByTestId('ref-chip');
    fireEvent.keyDown(chip, { key: ' ' });
    expect(screen.getByTestId('ref-popover')).toBeTruthy();
    // 최상위 글이면 「스레드」 버튼이 없다(원문 이동과 같은 곳).
    expect(screen.queryByTestId('ref-pop-thread')).toBeNull();
    fireEvent.keyDown(screen.getByTestId('ref-popover'), { key: 'Escape' });
    expect(screen.queryByTestId('ref-popover')).toBeNull();
  });

  it('Tab out of the popover returns to the chip and closes; focus leaving both closes', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id, { threadRootId: ROOT })) })) });
    render(<><MessageBody body={`see harkroom://message/${A}`} messageId="m1" /><button type="button" data-testid="outside">x</button></>);
    await flush();
    const chip = screen.getByTestId('ref-chip');
    chip.focus();
    // 첫 버튼에서 Shift+Tab → 닫고 칩으로.
    fireEvent.keyDown(chip, { key: ' ' });
    const first = screen.getByTestId('ref-pop-open');
    expect(document.activeElement).toBe(first);
    // 팝오버 버튼의 Space 는 칩 핸들러가 막지 않는다.
    expect(fireEvent.keyDown(first, { key: ' ' })).toBe(true);
    expect(fireEvent.keyDown(first, { key: 'Tab', shiftKey: true })).toBe(false);
    expect(screen.queryByTestId('ref-popover')).toBeNull();
    expect(document.activeElement).toBe(chip);
    // 마지막 버튼에서 Tab → 닫고 칩으로, 기본 동작은 막지 않는다(브라우저가 칩 다음으로 옮긴다).
    fireEvent.keyDown(chip, { key: ' ' });
    const last = screen.getByTestId('ref-pop-copy');
    last.focus();
    expect(fireEvent.keyDown(last, { key: 'Tab' })).toBe(true);
    expect(screen.queryByTestId('ref-popover')).toBeNull();
    expect(document.activeElement).toBe(chip);
    // 가운데 버튼의 Tab 은 그대로 둔다.
    fireEvent.keyDown(chip, { key: ' ' });
    fireEvent.keyDown(screen.getByTestId('ref-pop-thread'), { key: 'Tab' });
    expect(screen.getByTestId('ref-popover')).toBeTruthy();
    // 초점이 칩·팝오버 둘 다 밖으로 나가면 0.2초 뒤 닫힌다. 안에서 옮기는 것은 닫지 않는다.
    vi.useFakeTimers();
    fireEvent.blur(screen.getByTestId('ref-pop-open'), { relatedTarget: screen.getByTestId('ref-pop-copy') });
    act(() => { vi.advanceTimersByTime(300); });
    expect(screen.getByTestId('ref-popover')).toBeTruthy();
    fireEvent.blur(screen.getByTestId('ref-pop-copy'), { relatedTarget: screen.getByTestId('outside') });
    act(() => { vi.advanceTimersByTime(300); });
    expect(screen.queryByTestId('ref-popover')).toBeNull();
  });

  it('locked popover shows no author and only copy', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ({ id, state: 'locked' })) })) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    await flush();
    fireEvent.keyDown(screen.getByTestId('ref-chip'), { key: ' ' });
    const pop = screen.getByTestId('ref-popover');
    expect(pop.textContent).not.toContain('alice');
    expect(screen.getByTestId('ref-pop-copy')).toBeTruthy();
    expect(screen.queryByTestId('ref-pop-open')).toBeNull();
  });
});

describe('cache — 3s, late answers, reconnect, account change', () => {
  it('marks failed after 3s and drops the late answer; reconnect clears failed', async () => {
    let resolve!: (v: unknown) => void;
    setup({ messagePreviews: vi.fn(() => new Promise((r) => { resolve = r; })) });
    vi.useFakeTimers();
    requestRefPreview('message', A);
    await act(async () => { await Promise.resolve(); });
    await act(async () => { vi.advanceTimersByTime(REF_PREVIEW_TIMEOUT_MS + 1); await Promise.resolve(); await Promise.resolve(); });
    expect(peekRefPreview('message', A)?.state).toBe('failed');
    await act(async () => { resolve({ previews: [ok(A)] }); await Promise.resolve(); await Promise.resolve(); });
    expect(peekRefPreview('message', A)?.state).toBe('failed');
    retryFailedRefPreviews();
    expect(peekRefPreview('message', A)).toBeUndefined();
  });

  it('drops an answer that lands after the session ended', async () => {
    let resolve!: (v: unknown) => void;
    const { controller } = setup({ messagePreviews: vi.fn(() => new Promise((r) => { resolve = r; })) });
    requestRefPreview('message', A);
    await flush();
    endSession(controller);
    await act(async () => { resolve({ previews: [ok(A)] }); await Promise.resolve(); await Promise.resolve(); });
    expect(peekRefPreview('message', A)).toBeUndefined();
  });

  it('clears the session cache when the account changes', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id)) })) });
    requestRefPreview('message', A);
    await flush();
    expect(peekRefPreview('message', A)?.state).toBe('ok');
    clearRefPreviewsForSession();
    expect(peekRefPreview('message', A)).toBeUndefined();
  });
});

describe('#3102 deferred nits', () => {
  it('n2: unknown author falls back to the word post', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id, { authorId: 'ghost' })) })) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    await flush();
    expect(screen.getByTestId('ref-chip').textContent).toContain('Post·');
    expect(screen.getByTestId('ref-chip').textContent).not.toContain('…·');
  });

  it('n4: empty excerpt drops the colon from aria-label', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id, { excerpt: '' })) })) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    await flush();
    expect(screen.getByTestId('ref-chip').getAttribute('aria-label')).toBe("alice's post");
  });

  it('n5: loading chip carries data-copy', () => {
    setup({ messagePreviews: vi.fn(() => new Promise(() => {})) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    expect(screen.getByTestId('ref-chip').getAttribute('data-copy')).toBe(`harkroom://message/${A}`);
  });

  it('n6: plan chip carries data-copy', () => {
    setup({});
    render(<PlanRefChip planRef={{ rootId: ROOT, stepId: 's3', title: null }} copyText={`harkroom://plan/${ROOT}/s3 「x」`} />);
    const el = document.querySelector('[data-copy]');
    expect(el?.getAttribute('data-copy')).toBe(`harkroom://plan/${ROOT}/s3 「x」`);
  });
});

describe('s10 desktop follow-ups', () => {
  it('r1: refreshMe clears previews before /auth/me answers', async () => {
    let answer!: (v: unknown) => void;
    const { controller } = setup({
      messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id)) })),
      me: vi.fn(() => new Promise((r) => { answer = r; })),
    });
    requestRefPreview('message', A);
    await flush();
    expect(peekRefPreview('message', A)?.state).toBe('ok');
    const pending = (controller as unknown as { refreshMe(): Promise<void> }).refreshMe();
    // 응답 전 — 앞 권한으로 받은 발췌가 남아 있으면 안 된다.
    expect(peekRefPreview('message', A)).toBeUndefined();
    answer(acc('me', 'me'));
    await pending;
  });

  it('n4: the popover box is focusable so clicks inside keep it open', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id)) })) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    await flush();
    fireEvent.keyDown(screen.getByTestId('ref-chip'), { key: ' ' });
    const box = screen.getByTestId('ref-popover');
    expect(box.getAttribute('tabindex')).toBe('-1');
    vi.useFakeTimers();
    fireEvent.blur(screen.getByTestId('ref-pop-open'), { relatedTarget: box });
    act(() => { vi.advanceTimersByTime(300); });
    expect(screen.getByTestId('ref-popover')).toBeTruthy();
  });

  it('n2: scrolling or resizing closes it and returns focus to the chip', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id)) })) });
    render(<div data-testid="list" style={{ overflow: 'auto' }}><MessageBody body={`see harkroom://message/${A}`} messageId="m1" /></div>);
    await flush();
    const chip = screen.getByTestId('ref-chip');
    chip.focus();
    fireEvent.keyDown(chip, { key: ' ' });
    expect(document.activeElement).toBe(screen.getByTestId('ref-pop-open'));
    // 팝오버 안의 스크롤은 닫지 않는다.
    fireEvent.scroll(screen.getByTestId('ref-popover'));
    expect(screen.getByTestId('ref-popover')).toBeTruthy();
    fireEvent.scroll(screen.getByTestId('list'));
    expect(screen.queryByTestId('ref-popover')).toBeNull();
    expect(document.activeElement).toBe(chip);
    fireEvent.keyDown(chip, { key: ' ' });
    act(() => { window.dispatchEvent(new Event('resize')); });
    expect(screen.queryByTestId('ref-popover')).toBeNull();
  });

  it('n1: message and plan chips start with the same invisible baseline glyph', async () => {
    setup({ messagePreviews: vi.fn(async (ids: string[]) => ({ previews: ids.map((id) => ok(id)) })) });
    render(<MessageBody body={`see harkroom://message/${A}`} messageId="m1" />);
    await flush();
    const first = screen.getByTestId('ref-chip').firstElementChild!;
    expect(first.textContent).toBe('​');
    expect(first.getAttribute('aria-hidden')).toBe('true');
  });
});
