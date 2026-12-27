import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, act } from '@testing-library/react';
import type { AttachmentRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { Attachments } from '../src/components/Attachments';
import { ArtifactPanel } from '../src/components/ArtifactPreview';
import { clampInlineHeight, clampInlineWidth } from '../src/components/InlineArtifact';
import { INLINE_VIEWER_LIVE_MAX, inlineSlotState, requestInlineSlot, resetInlineSlots } from '../src/lib/inlineViewerSlots';
import { PREVIEW_PASS_HOLD_MS, PreviewPassCancelled, passPreview, previewPassState, resetPreviewPasses } from '../src/lib/previewAllowance';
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
  resetPreviewPasses();
  vi.stubGlobal('IntersectionObserver', FakeIo);
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u1', 'me'), accounts: { u1: acc('u1', 'me') }, activeChannelId: 'c1' });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  delete (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  vi.unstubAllGlobals();
  usePrefsStore.getState().setLocale('system');
});

describe('inline viewer', () => {
  it('draws a script-free sandboxed iframe with the app-drawn title row outside it', async () => {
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
    // 머리줄은 제목·판·⤢[크게 보기] — 배지는 없다. 머리줄은 iframe 밖, 같은 상자 안에 앱이 그린다.
    expect(screen.queryByTestId('inline-artifact-badge')).toBeNull();
    expect(screen.queryByTestId('inline-artifact-open')).toBeNull();
    const expand = screen.getByRole('button');
    expect(expand.getAttribute('data-testid')).toBe('inline-artifact-expand');
    expect(frame.contains(expand)).toBe(false);
    expect(expand.getAttribute('aria-label')).toBe('크게 보기 — 주간 도식');
    const version = screen.getByTestId('inline-artifact-version');
    expect(frame.contains(version)).toBe(false);
    expect(version.parentElement?.textContent).toContain('주간 도식');
    expect(screen.getByTestId('inline-artifact-box').getAttribute('data-height')).toBe('480');
  });

  // 소유자 신고 2026-12-09: 모바일 글 안 뷰어는 머리줄로 크게 보는데 데스크톱은 길이 없었다.
  it('⤢ opens the same version in the preview, filling the window; Esc closes it at once', async () => {
    const c = fakeController();
    // 진짜 컨트롤러와 같은 모양 — 펼치기 요청이면 번호를 올리고, 보통 열기·닫기는 0 으로.
    c.openArtifactPreview.mockImplementation(((a: AttachmentRow, from: 'channel' | 'thread', opts?: { expanded?: boolean }) => {
      const s = useAppStore.getState();
      s.set({ artifactPreview: a, artifactPreviewFrom: from, artifactPreviewExpandSeq: opts?.expanded ? s.artifactPreviewExpandSeq + 1 : 0 });
    }) as never);
    c.closeArtifactPreview.mockImplementation(() => useAppStore.getState().set({ artifactPreview: null, artifactPreviewExpandSeq: 0 }));
    const att = page('p1');
    render(<><Attachments attachments={[att]} from="thread" /><ArtifactPanel /></>);
    fireEvent.click(screen.getByTestId('inline-artifact-expand'), { detail: 1 });
    expect(c.openArtifactPreview).toHaveBeenCalledWith(att, 'thread', { expanded: true });
    const panel = await screen.findByTestId('artifact-panel');
    expect(panel.getAttribute('data-expanded')).toBe('true');
    // 접을 패널이 없었다 — Esc 한 번에 닫혀 글 안 뷰어로 돌아간다.
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(c.closeArtifactPreview).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('artifact-panel')).toBeNull();
  });

  it('⤢ on a version already open in the side panel fills the window', async () => {
    const c = fakeController();
    c.openArtifactPreview.mockImplementation(((a: AttachmentRow, from: 'channel' | 'thread', opts?: { expanded?: boolean }) => {
      const s = useAppStore.getState();
      s.set({ artifactPreview: a, artifactPreviewFrom: from, artifactPreviewExpandSeq: opts?.expanded ? s.artifactPreviewExpandSeq + 1 : 0 });
    }) as never);
    const att = page('p1');
    render(<><Attachments attachments={[att]} /><ArtifactPanel /></>);
    act(() => { (c.openArtifactPreview as unknown as (a: AttachmentRow, f: 'channel') => void)(att, 'channel'); });
    expect((await screen.findByTestId('artifact-panel')).getAttribute('data-expanded')).toBe('false');
    fireEvent.click(screen.getByTestId('inline-artifact-expand'), { detail: 1 });
    expect(screen.getByTestId('artifact-panel').getAttribute('data-expanded')).toBe('true');
    // ⤡ 로 접은 뒤 다시 ⤢ 를 눌러도 펼친다(같은 판이라 `attachment` 는 그대로, 번호만 바뀐다).
    fireEvent.click(screen.getByTestId('artifact-panel-expand'));
    expect(screen.getByTestId('artifact-panel').getAttribute('data-expanded')).toBe('false');
    fireEvent.click(screen.getByTestId('inline-artifact-expand'), { detail: 1 });
    expect(screen.getByTestId('artifact-panel').getAttribute('data-expanded')).toBe('true');
  });

  it('keeps the cover card for ordinary previews', () => {
    fakeController();
    render(<Attachments attachments={[page('p1', { display: null })]} />);
    expect(screen.getByTestId('artifact-card')).toBeTruthy();
    expect(screen.queryByTestId('inline-artifact')).toBeNull();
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

  it('shows eight viewers in a row at once (2026-12-03: six hid the 5th and 6th of a burst)', () => {
    // 한 스레드에 6~8장이 연달아 올라와도 다 보여야 한다 — 상한을 다시 낮추면 여기서 걸린다.
    expect(INLINE_VIEWER_LIVE_MAX).toBeGreaterThanOrEqual(8);
    const got: string[] = [];
    for (let i = 0; i < 8; i++) requestInlineSlot(`b${i}`, () => got.push(`b${i}`));
    expect(got).toHaveLength(8);
    expect(inlineSlotState()).toEqual({ live: 8, waiting: 0 });
  });

  it('keeps at most INLINE_VIEWER_LIVE_MAX frames alive and hands a freed slot to the next', async () => {
    fakeController();
    const ids = Array.from({ length: INLINE_VIEWER_LIVE_MAX + 2 }, (_, i) => `p${i}`);
    render(<Attachments attachments={ids.map((id) => page(id))} />);
    setVisible(true);
    // 허용 칸 줄 때문에 프레임은 하나씩 선다 — 첫 load 를 넣어 줄을 넘긴다.
    for (let n = 1; n <= INLINE_VIEWER_LIVE_MAX; n++) {
      await waitFor(() => expect(screen.getAllByTestId('inline-artifact-frame')).toHaveLength(n));
      fireEvent.load(screen.getAllByTestId('inline-artifact-frame')[n - 1]!);
    }
    expect(inlineSlotState()).toEqual({ live: INLINE_VIEWER_LIVE_MAX, waiting: 2 });
    // 자리를 기다리는 화면 안 뷰어는 빈 판이 아니라 기다린다는 한 줄을 보인다(designer #1).
    const idle = screen.getAllByTestId('inline-artifact-state').filter((e) => e.getAttribute('data-state') === 'idle');
    expect(idle).toHaveLength(2);
    expect(idle[0]!.textContent).toBe('화면에 띄운 미리보기가 많아 기다리는 중');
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

  it('takes a width hint with a floor of 160 and leaves the ceiling to the column', () => {
    expect(clampInlineWidth(undefined)).toBeNull();
    expect(clampInlineWidth(null)).toBeNull();
    expect(clampInlineWidth(Number.NaN)).toBeNull();
    expect(clampInlineWidth(50)).toBe(160);
    expect(clampInlineWidth(320.4)).toBe(320);
    // 상한은 두지 않는다 — 글 칸보다 넓으면 max-width: 100% 가 칸 폭으로 줄인다.
    expect(clampInlineWidth(5000)).toBe(5000);
  });

  it('sizes the box to the width hint, capped at the column; without it keeps the default width', () => {
    fakeController();
    render(<Attachments attachments={[page('p1', { width: 1200 }), page('p2')]} />);
    const [hinted, plain] = screen.getAllByTestId('inline-artifact');
    expect(hinted!.style.width).toBe('1200px');
    expect(hinted!.className).toContain('max-w-full');
    expect(hinted!.className).not.toContain('w-[min(40rem,100%)]');
    expect(hinted!.getAttribute('data-width')).toBe('1200');
    expect(plain!.style.width).toBe('');
    expect(plain!.className).toContain('w-[min(40rem,100%)]');
    expect(plain!.hasAttribute('data-width')).toBe(false);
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

  it('shows the version after the title, like the cover card', () => {
    fakeController();
    render(<Attachments attachments={[page('p1'), page('p2', { version: 3, latestVersion: 3 })]} />);
    const v = screen.getAllByTestId('inline-artifact-version').map((e) => e.textContent);
    expect(v).toEqual(['v1', 'v3 · 이전 2개']);
  });

  it('watches with the observer of the window the box is drawn in (a thread in its own window)', async () => {
    // 새 창은 메인의 React 가 포털로 그린다 — 칸의 문서는 메인이 아니다. 그 창의 관찰자를 써야 화면 안을 잰다.
    fakeController();
    const popupObservers: Io[] = [];
    class PopupIo extends FakeIo {
      constructor(cb: IntersectionObserverCallback) { super(cb); popupObservers.push(this.rec); }
    }
    const doc = document.implementation.createHTMLDocument('popup');
    // 새 창의 window: 관찰자만 그 창의 것, 나머지(React 가 보는 HTMLIFrameElement 등)는 메인 것을 빌린다.
    const popupView = new Proxy(window, {
      get: (t, k) => (k === 'IntersectionObserver' ? PopupIo : Reflect.get(t, k)),
    });
    Object.defineProperty(doc, 'defaultView', { value: popupView });
    const host = doc.createElement('div');
    doc.body.appendChild(host);
    render(<Attachments attachments={[page('p1')]} />, { container: host });
    expect(popupObservers).toHaveLength(1);
    expect(observers.filter((o) => !popupObservers.includes(o))).toHaveLength(0); // 메인 창 것은 하나도 안 불렸다
    expect(popupObservers[0]!.el?.ownerDocument).toBe(doc);
    setVisible(true, popupObservers);
    await waitFor(() => expect(host.querySelector('[data-testid="inline-artifact-frame"]')).not.toBeNull());
  });

  it('keeps using the main window observer for a box in the main window', () => {
    fakeController();
    render(<Attachments attachments={[page('p1')]} />);
    expect(observers).toHaveLength(1);
    expect(observers[0]!.el?.ownerDocument).toBe(document);
  });

  it('shows the version in English and leaves an off-screen idle box blank', () => {
    usePrefsStore.getState().setLocale('en');
    fakeController();
    render(<Attachments attachments={[page('p1')]} />);
    expect(screen.getByTestId('inline-artifact-version').textContent).toBe('v1');
    // 화면 밖에서 내려간 칸은 글 없이 둔다.
    expect(screen.getByTestId('inline-artifact-state').textContent).toBe('');
  });
});

// security A — 데스크톱 훅의 미리보기 허용 칸은 앱 전역에 하나다. allow → src → 첫 load 를 한 줄로 지나야 한다.
describe('preview allowance line', () => {
  const tauri = () => {
    const calls: string[] = [];
    let inFlight = 0;
    let maxInFlight = 0;
    const loaded = new Set<string>();
    const invoke = vi.fn(async (_cmd: string, args?: Record<string, unknown>) => {
      const url = String(args?.url);
      calls.push(url);
      // 앞서 허용한 URL 중 아직 첫 load 가 안 온 것 = 칸을 쥐고 있는 것.
      inFlight = calls.filter((u) => !loaded.has(u)).length;
      maxInFlight = Math.max(maxInFlight, inFlight);
    });
    (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = { invoke };
    return { calls, loaded, max: () => maxInFlight };
  };

  it('never overlaps allow calls when several viewers come in at once', async () => {
    const t = tauri();
    fakeController();
    const ids = ['p0', 'p1', 'p2', 'p3'];
    render(<Attachments attachments={ids.map((id) => page(id))} />);
    setVisible(true);
    for (let n = 1; n <= ids.length; n++) {
      await waitFor(() => expect(screen.getAllByTestId('inline-artifact-frame')).toHaveLength(n));
      // 칸을 쥔 하나 말고는 아직 allow 를 부르지 않았다.
      expect(t.calls).toHaveLength(n);
      const frame = screen.getAllByTestId('inline-artifact-frame')[n - 1]!;
      t.loaded.add(frame.getAttribute('src')!);
      fireEvent.load(frame);
    }
    expect(t.max()).toBe(1);
    expect(new Set(t.calls).size).toBe(ids.length);
    expect(previewPassState()).toEqual({ holding: false, waiting: 0 });
  });

  it('does not take over the side panel\'s allowance while it is loading', async () => {
    const t = tauri();
    fakeController();
    // 옆 패널이 칸을 쥐고 있다(첫 load 전).
    const panel = passPreview('https://server.example.com/preview/panel');
    await panel.allowed;
    render(<Attachments attachments={[page('p1')]} />);
    setVisible(true);
    await act(async () => { await Promise.resolve(); });
    expect(screen.queryByTestId('inline-artifact-frame')).toBeNull();
    expect(t.calls).toEqual(['https://server.example.com/preview/panel']);
    act(() => panel.release());
    const frame = await screen.findByTestId('inline-artifact-frame');
    expect(frame.getAttribute('src')).toBe('https://server.example.com/preview/p1');
    expect(t.calls).toHaveLength(2);
  });

  it('frees the line on its own when a frame never loads', async () => {
    vi.useFakeTimers();
    const t = tauri();
    const a = passPreview('https://server.example.com/preview/a');
    const b = passPreview('https://server.example.com/preview/b');
    await a.allowed;
    expect(t.calls).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(PREVIEW_PASS_HOLD_MS - 1);
    expect(t.calls).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    await b.allowed;
    expect(t.calls).toHaveLength(2);
    b.release();
    expect(previewPassState()).toEqual({ holding: false, waiting: 0 });
  });

  it('drops a waiter that leaves before its turn and moves on after a refused allow', async () => {
    const calls: string[] = [];
    (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {
      invoke: vi.fn(async (_c: string, args?: Record<string, unknown>) => {
        calls.push(String(args?.url));
        if (String(args?.url).endsWith('/bad')) throw new Error('only /preview/ paths');
      }),
    };
    const bad = passPreview('https://server.example.com/preview/bad');
    const gone = passPreview('https://server.example.com/preview/gone');
    const next = passPreview('https://server.example.com/preview/next');
    gone.release();
    await expect(gone.allowed).rejects.toBeInstanceOf(PreviewPassCancelled);
    await expect(bad.allowed).rejects.toThrow('only /preview/ paths');
    await next.allowed;
    expect(calls).toEqual(['https://server.example.com/preview/bad', 'https://server.example.com/preview/next']);
    next.release();
    next.release();
    expect(previewPassState()).toEqual({ holding: false, waiting: 0 });
  });
});
