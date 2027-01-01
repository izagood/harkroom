/**
 * **상자 폭이 바뀌어도 읽던 줄은 그 자리다**(스레드를 여닫음·창 크기). 폭이 바뀌면 줄 높이가 모두 달라지는데, 창
 * (`MessageRows`)과 읽던 자리 보정(`ChannelPane`)이 같은 변화를 저마다 밀어 수십 줄을 건너뛰었다.
 * jsdom 은 레이아웃이 없어 줄 높이·위치·관찰자를 여기서 세운다. 실제 배치는 WebKit 으로 쟀다(PR 본문).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { ChannelPane } from '../src/components/ChannelPane';
import { acc, chan, msg, scheduledApiStub } from './helpers/fakeApi';

const VIEW_H = 600;
let width = 800;
/** 좁으면 글이 접혀 높아진다. 줄마다 다르게 자란다. */
const rowH = (id: string) => { const n = Number(id.slice(1)); return width >= 800 ? 60 + (n % 3) * 20 : 90 + (n % 4) * 60; };

const isBox = (e: HTMLElement) => e.dataset.testid === 'channel-scroll';
const heightOf = (e: HTMLElement): number => (e.dataset.anchorId ? rowH(e.dataset.anchorId) : parseFloat(e.style.height) || 0);
const kids = () => { const row = document.querySelector('[data-anchor-id]'); return row ? Array.from(row.parentElement!.children) as HTMLElement[] : []; };
const contentH = () => kids().reduce((h, e) => h + heightOf(e), 0);
const offsetTop = (e: HTMLElement) => { let top = 0; for (const k of kids()) { if (k === e) return top; top += heightOf(k); } return 0; };

let top = 0;
const watchers = new Set<{ cb: (entries: unknown[]) => void; seen: Map<HTMLElement, string> }>();
const sizeOf = (e: HTMLElement) => (isBox(e) ? `${width}` : e.dataset.anchorId ? `${heightOf(e)}` : e.dataset.testid === 'channel-messages' ? `${contentH()}` : '');
/** 브라우저의 한 프레임 — 크기가 달라진 요소를 관찰자에 알리기를 멎을 때까지 되풀이한다. */
const settle = async (frames = 40) => {
  for (let i = 0; i < frames; i++) {
    await act(async () => {
      for (const w of [...watchers]) {
        const changed = [...w.seen].filter(([e, s]) => e.isConnected && sizeOf(e) !== s).map(([e]) => e);
        for (const e of changed) w.seen.set(e, sizeOf(e));
        if (changed.length) w.cb(changed.map((target) => ({ target })));
      }
      await new Promise((r) => requestAnimationFrame(() => r(null)));
    });
  }
};

const saved: Array<[string, PropertyDescriptor | undefined]> = [];
const stub = (key: string, desc: PropertyDescriptor) => {
  saved.push([key, Object.getOwnPropertyDescriptor(HTMLElement.prototype, key)]);
  Object.defineProperty(HTMLElement.prototype, key, { configurable: true, ...desc });
};

beforeEach(() => {
  width = 800; top = 0;
  vi.stubGlobal('ResizeObserver', class {
    private readonly w: { cb: (entries: unknown[]) => void; seen: Map<HTMLElement, string> };
    constructor(cb: (entries: unknown[]) => void) { this.w = { cb, seen: new Map() }; watchers.add(this.w); }
    observe(e: HTMLElement) { this.w.seen.set(e, ''); }
    unobserve(e: HTMLElement) { this.w.seen.delete(e); }
    disconnect() { watchers.delete(this.w); }
  });
  stub('offsetHeight', { get(this: HTMLElement) { return isBox(this) ? VIEW_H : heightOf(this); } });
  stub('offsetWidth', { get(this: HTMLElement) { return isBox(this) ? width : 0; } });
  stub('clientWidth', { get(this: HTMLElement) { return isBox(this) ? width : 0; } });
  stub('clientHeight', { get(this: HTMLElement) { return isBox(this) ? VIEW_H : 0; } });
  stub('scrollHeight', { get(this: HTMLElement) { return isBox(this) ? contentH() : 0; } });
  stub('offsetTop', { get(this: HTMLElement) { return this.dataset.anchorId ? offsetTop(this) : 0; } });
  stub('scrollTop', {
    get(this: HTMLElement) { return isBox(this) ? top : 0; },
    set(this: HTMLElement, v: number) {
      if (!isBox(this)) return;
      const next = Math.max(0, Math.min(contentH() - VIEW_H, v));
      if (next === top) return;
      top = next;
      requestAnimationFrame(() => act(() => { this.dispatchEvent(new Event('scroll')); }));
    },
  });
  stub('scrollTo', { value(this: HTMLElement, o: { top?: number }) { if (o?.top != null) this.scrollTop = o.top; } });
  setController({ send: vi.fn(), openThread: vi.fn(), loadOlder: vi.fn(async () => undefined), api: scheduledApiStub() } as unknown as Controller);
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'me'), accounts: { u1: acc('u1', 'me'), u2: acc('u2', 'kim') }, channels: [chan('c1', 'general')], activeChannelId: 'c1',
    messages: { c1: Array.from({ length: 120 }, (_, i) => msg(`m${i}`, 'c1', i + 1, `줄 ${i}`, 'u2')) },
  });
});
afterEach(() => {
  cleanup();
  watchers.clear();
  vi.unstubAllGlobals();
  for (const [key, desc] of saved.reverse()) { if (desc) Object.defineProperty(HTMLElement.prototype, key, desc); else delete (HTMLElement.prototype as unknown as Record<string, unknown>)[key]; }
  saved.length = 0;
});

describe('채널 칸의 폭이 바뀔 때', () => {
  const box = () => screen.getByTestId('channel-scroll');
  /** 화면 맨 위에 온전히 선 첫 줄과 그 화면 자리. */
  const reading = () => { const e = kids().find((k) => k.dataset.anchorId && offsetTop(k) >= top)!; return { id: e.dataset.anchorId!, at: offsetTop(e) - top }; };
  const whereIs = (id: string) => { const e = kids().find((k) => k.dataset.anchorId === id); return e ? offsetTop(e) - top : null; };

  it('위를 읽던 줄이 좁아져도, 다시 넓어져도 같은 자리에 있다', async () => {
    render(<ChannelPane />);
    await settle();
    act(() => { box().dispatchEvent(new WheelEvent('wheel', { bubbles: true })); });
    for (const to of [4200, 4150, 4100, 4050]) { act(() => { box().scrollTop = to; }); await settle(6); }
    const held = reading();

    width = 400;
    await settle();
    expect(Math.abs(whereIs(held.id)! - held.at)).toBeLessThanOrEqual(1);
    width = 800;
    await settle();
    expect(Math.abs(whereIs(held.id)! - held.at)).toBeLessThanOrEqual(1);
  }, 30_000);
});
