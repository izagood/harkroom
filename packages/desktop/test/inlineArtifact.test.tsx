import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, act } from '@testing-library/react';
import type { AttachmentRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { Attachments } from '../src/components/Attachments';
import { clampInlineHeight } from '../src/components/InlineArtifact';
import { INLINE_VIEWER_LIVE_MAX, inlineSlotState, requestInlineSlot, resetInlineSlots } from '../src/lib/inlineViewerSlots';
import { acc } from './helpers/fakeApi';

// 글 안 뷰어(V2) — `display: "inline"` 버전은 글 안 sandbox iframe 으로 그린다.

const page = (id: string, artifact: Partial<NonNullable<AttachmentRow['artifact']>> = {}): AttachmentRow => ({
  id, filename: 'chart.html', contentType: 'text/html', sizeBytes: 2048,
  artifact: { artifactId: `art-${id}`, version: 1, latestVersion: 1, title: '주간 도식', summary: null, coverAttachmentId: null, display: 'inline', ...artifact },
});

// IntersectionObserver 대역 — 시험이 화면 안/밖을 직접 정한다.
type Io = { cb: IntersectionObserverCallback; el: Element | null };
let observers: Io[] = [];
class FakeIo {
  rec: Io;
  constructor(cb: IntersectionObserverCallback) { this.rec = { cb, el: null }; observers.push(this.rec); }
  observe(el: Element) { this.rec.el = el; }
  disconnect() { observers = observers.filter((o) => o !== this.rec); }
  unobserve() {}
  takeRecords() { return []; }
}
const setVisible = (visible: boolean, which: Io[] = observers) => act(() => {
  for (const o of which) o.cb([{ isIntersecting: visible, target: o.el! } as IntersectionObserverEntry], o as unknown as IntersectionObserver);
});

const fakeController = () => {
  const c = {
    fetchAttachment: vi.fn(async () => new Blob(['x'])),
    openArtifactPreview: vi.fn((a: AttachmentRow) => useAppStore.getState().set({ artifactPreview: a })),
    closeArtifactPreview: vi.fn(),
    issuePreview: vi.fn(async (id: string) => ({ path: `/preview/${id}`, url: `https://server.example.com/preview/${id}`, expiresAt: '', artifactId: 'a', version: 1, latestVersion: 1, title: 't' })),
  };
  setController(c as unknown as Controller);
  return c;
};

beforeEach(() => {
  observers = [];
  resetInlineSlots();
  vi.stubGlobal('IntersectionObserver', FakeIo);
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u1', 'me'), accounts: { u1: acc('u1', 'me') }, activeChannelId: 'c1' });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  usePrefsStore.getState().setLocale('system');
});

describe('inline viewer', () => {
  it('draws a script-free sandboxed iframe with the app-drawn label outside it', async () => {
    fakeController();
    render(<Attachments attachments={[page('p1', { height: 480 })]} />);
    expect(screen.queryByTestId('artifact-card')).toBeNull();
    // 화면 밖이면 iframe 이 없다.
    expect(screen.queryByTestId('inline-artifact-frame')).toBeNull();
    setVisible(true);
    const frame = await screen.findByTestId('inline-artifact-frame');
    expect(frame.getAttribute('sandbox')).toBe('');
    expect(frame.getAttribute('sandbox')).not.toContain('allow-scripts');
    expect(frame.getAttribute('src')).toBe('https://server.example.com/preview/p1');
    expect(frame.getAttribute('referrerpolicy')).toBe('no-referrer');
    // 표지는 iframe 밖, 같은 상자 안에 앱이 그린다.
    const badge = screen.getByTestId('inline-artifact-badge');
    expect(badge.textContent).toBe('에이전트가 그린 HTML');
    expect(frame.contains(badge)).toBe(false);
    expect(screen.getByTestId('inline-artifact-box').getAttribute('data-height')).toBe('480');
  });

  it('keeps the cover card for ordinary previews', () => {
    fakeController();
    render(<Attachments attachments={[page('p1', { display: null })]} />);
    expect(screen.getByTestId('artifact-card')).toBeTruthy();
    expect(screen.queryByTestId('inline-artifact')).toBeNull();
  });

  it('[크게 보기] opens the side preview', () => {
    const c = fakeController();
    render(<Attachments attachments={[page('p1')]} />);
    fireEvent.click(screen.getByTestId('inline-artifact-open'));
    expect(c.openArtifactPreview).toHaveBeenCalledTimes(1);
    expect(useAppStore.getState().artifactPreview?.id).toBe('p1');
  });

  it('drops the frame when it scrolls away and when the page navigates itself', async () => {
    fakeController();
    render(<Attachments attachments={[page('p1')]} />);
    setVisible(true);
    const frame = await screen.findByTestId('inline-artifact-frame');
    fireEvent.load(frame);
    expect(screen.queryByTestId('inline-artifact-frame')).not.toBeNull();
    fireEvent.load(frame);
    expect(screen.getByTestId('inline-artifact-state').getAttribute('data-state')).toBe('navigated');
    setVisible(true);
    setVisible(false);
    expect(screen.queryByTestId('inline-artifact-frame')).toBeNull();
    expect(inlineSlotState().live).toBe(0);
  });

  it('keeps at most six frames alive and hands a freed slot to the next', async () => {
    fakeController();
    const ids = Array.from({ length: INLINE_VIEWER_LIVE_MAX + 2 }, (_, i) => `p${i}`);
    render(<Attachments attachments={ids.map((id) => page(id))} />);
    setVisible(true);
    await waitFor(() => expect(screen.getAllByTestId('inline-artifact-frame')).toHaveLength(INLINE_VIEWER_LIVE_MAX));
    expect(inlineSlotState()).toEqual({ live: INLINE_VIEWER_LIVE_MAX, waiting: 2 });
    setVisible(false, [observers[0]!]);
    await waitFor(() => expect(screen.getAllByTestId('inline-artifact-frame')).toHaveLength(INLINE_VIEWER_LIVE_MAX));
    expect(inlineSlotState()).toEqual({ live: INLINE_VIEWER_LIVE_MAX, waiting: 1 });
  });

  it('clamps the height hint to 120..720 with 360 by default', () => {
    expect(clampInlineHeight(undefined)).toBe(360);
    expect(clampInlineHeight(null)).toBe(360);
    expect(clampInlineHeight(50)).toBe(120);
    expect(clampInlineHeight(5000)).toBe(720);
    expect(clampInlineHeight(480)).toBe(480);
  });

  it('slot queue releases a waiting request without granting it', () => {
    const got: string[] = [];
    const rel = Array.from({ length: INLINE_VIEWER_LIVE_MAX }, (_, i) => requestInlineSlot(`k${i}`, () => got.push(`k${i}`)));
    const waitRel = requestInlineSlot('w', () => got.push('w'));
    expect(got).toHaveLength(INLINE_VIEWER_LIVE_MAX);
    waitRel();
    rel[0]!();
    expect(got).not.toContain('w');
    expect(inlineSlotState()).toEqual({ live: INLINE_VIEWER_LIVE_MAX - 1, waiting: 0 });
  });
});
