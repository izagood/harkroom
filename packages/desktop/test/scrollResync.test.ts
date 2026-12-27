/**
 * 굴리는 중 앱이 쓴 스크롤 위치를 멈춘 뒤 다시 맞춘다(`lib/scrollResync.ts`).
 * jsdom 에는 화면 쪽 위치가 없다 — 여기서는 **언제·무엇을 쓰는지**만 본다. 실제로 맞는지는 WKWebView 에서 잰다.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { isResyncing, noteScrollWrite, SCROLL_IDLE_MS, watchScrollResync } from '../src/lib/scrollResync';
import type { ScrollProbe, ScrollSyncEntry } from '../src/lib/scrollSyncProbe';

let el: HTMLDivElement;
let writes: number[];
let top: number;
let stop: (() => void) | undefined;

beforeEach(() => {
  vi.useFakeTimers();
  el = document.createElement('div');
  writes = [];
  top = 700;
  Object.defineProperty(el, 'scrollHeight', { value: 2000 });
  Object.defineProperty(el, 'clientHeight', { value: 500 });
  Object.defineProperty(el, 'scrollTop', {
    get: () => top,
    set: (v: number) => { top = Math.max(0, Math.min(1500, v)); writes.push(top); requestAnimationFrame(() => el.dispatchEvent(new Event('scroll'))); },
    // 브라우저처럼 쓰기의 스크롤 이벤트는 다음 프레임에 온다.
  });
});
afterEach(() => { stop?.(); stop = undefined; vi.useRealTimers(); });

const wheelTo = (v: number) => { const deltaY = v - top; top = v; el.dispatchEvent(new WheelEvent('wheel', { deltaY })); el.dispatchEvent(new Event('scroll')); };
const appWrite = (v: number) => { el.scrollTop = v; noteScrollWrite(el, 'restoreAnchor'); };
const probeOf = (values: (number | null)[]) => {
  const lines: ScrollSyncEntry[] = [];
  const probe: ScrollProbe = { read: async () => values.shift() ?? null, log: (e) => { lines.push(e); } };
  return { probe, lines };
};

describe('멈춘 뒤 다시 맞추기', () => {
  it('굴리는 중 앱이 썼으면 멈춘 뒤 위로 1px 옮긴다', async () => {
    stop = watchScrollResync(el, 'channel', null);
    wheelTo(720);
    appWrite(760);
    wheelTo(780);
    writes = [];
    await vi.advanceTimersByTimeAsync(SCROLL_IDLE_MS - 1);
    expect(writes).toEqual([]);
    await vi.advanceTimersByTimeAsync(200);
    expect(writes).toEqual([779]);
    // 되쓰지 않는다 — 바쁘면 두 쓰기가 합쳐져 화면 쪽이 못 받는다.
    await vi.advanceTimersByTimeAsync(2000);
    expect(writes).toEqual([779]);
  });

  it('쓰기 바로 뒤에 굴리기 시작해도 맞춘다', async () => {
    stop = watchScrollResync(el, 'channel', null);
    appWrite(760);
    wheelTo(780);
    writes = [];
    await vi.advanceTimersByTimeAsync(400);
    expect(writes).toEqual([779]);
  });

  it('화면 코드가 오래 바빠 굴리기와 쓰기 사이가 벌어져도 맞춘다', async () => {
    stop = watchScrollResync(el, 'channel', null);
    wheelTo(720);
    // 메인 스레드가 막히면 시계만 가고 타이머는 못 돈다.
    const now = performance.now();
    const clock = vi.spyOn(performance, 'now').mockImplementation(() => now + SCROLL_IDLE_MS * 2);
    appWrite(760);
    clock.mockRestore();
    writes = [];
    await vi.advanceTimersByTimeAsync(400);
    expect(writes).toEqual([759]);
  });

  it('겹침을 놓쳤어도 화면 쪽 값이 다르면 맞춘다', async () => {
    const { probe, lines } = probeOf([640, 719]);
    stop = watchScrollResync(el, 'channel', probe);
    wheelTo(720);
    await vi.advanceTimersByTimeAsync(1000);
    expect(writes).toEqual([719]);
    expect(lines).toEqual([expect.objectContaining({ resynced: true, webBefore: 720, uiBefore: 640, webAfter: 719, uiAfter: 719 })]);
  });

  it('굴리기만 했거나 쓰기만 했으면 건드리지 않는다', async () => {
    stop = watchScrollResync(el, 'channel', null);
    wheelTo(720);
    await vi.advanceTimersByTimeAsync(1000);
    writes = [];
    appWrite(760);
    await vi.advanceTimersByTimeAsync(1000);
    expect(writes).toEqual([760]);
  });

  it('맨 위에서는 더 올라갈 수 없어 아래로 옮긴다', async () => {
    stop = watchScrollResync(el, 'channel', null);
    wheelTo(40);
    appWrite(0);
    writes = [];
    await vi.advanceTimersByTimeAsync(400);
    expect(writes).toEqual([2]);
  });

  it('바닥에서는 위로 1px 움직였다 바닥으로 돌아온다', async () => {
    stop = watchScrollResync(el, 'channel', null);
    wheelTo(1400);
    el.scrollTop = 1500; noteScrollWrite(el, 'scrollToBottom');
    writes = [];
    await vi.advanceTimersByTimeAsync(300);
    expect(writes).toEqual([1499]);
    await vi.advanceTimersByTimeAsync(300);
    expect(writes).toEqual([1499, 1500]);
  });

  it('맞추는 동안의 스크롤 이벤트는 맞추기로 표시된다', async () => {
    stop = watchScrollResync(el, 'channel', null);
    const seen: boolean[] = [];
    wheelTo(720); appWrite(760);
    await vi.advanceTimersByTimeAsync(SCROLL_IDLE_MS - 1);
    el.addEventListener('scroll', () => seen.push(isResyncing(el)));
    await vi.advanceTimersByTimeAsync(400);
    expect(seen).toEqual([true]);
    expect(isResyncing(el)).toBe(false);
  });

  it('바닥을 따라가던 중이면 웹 쪽 값이 아니라 바닥에 맞추고, 그 이벤트는 가리지 않는다', async () => {
    stop = watchScrollResync(el, 'thread', null);
    const seen: boolean[] = [];
    wheelTo(1300);
    el.scrollTop = 1500; noteScrollWrite(el, 'scrollToBottom');
    // 아래로 굴리고 있는데 엇갈린 값이 와서 자리는 줄어든다.
    top = 1360;
    el.dispatchEvent(new WheelEvent('wheel', { deltaY: 20 }));
    el.dispatchEvent(new Event('scroll'));
    await vi.advanceTimersByTimeAsync(SCROLL_IDLE_MS - 1);
    el.addEventListener('scroll', () => seen.push(isResyncing(el)));
    writes = [];
    await vi.advanceTimersByTimeAsync(1000);
    expect(writes).toEqual([1500]);
    expect(seen).toEqual([false]);
  });

  it('따라간 뒤 사람이 위로 굴렸으면 바닥으로 끌어내리지 않는다', async () => {
    stop = watchScrollResync(el, 'thread', null);
    wheelTo(1300);
    el.scrollTop = 1500; noteScrollWrite(el, 'scrollToBottom');
    top = 1360;
    el.dispatchEvent(new WheelEvent('wheel', { deltaY: -20 }));
    writes = [];
    await vi.advanceTimersByTimeAsync(1000);
    expect(writes).toEqual([1359]);
  });

  it('따라간 뒤 스크롤 막대·키보드로 올렸으면 바닥으로 끌어내리지 않는다', async () => {
    stop = watchScrollResync(el, 'channel', null);
    top = 1490;
    el.dispatchEvent(new Event('scroll'));
    el.scrollTop = 1500;
    noteScrollWrite(el, 'scrollToBottom');
    // `wheel` 없이 자리만 줄어든다.
    top = 300;
    el.dispatchEvent(new Event('scroll'));
    writes = [];
    await vi.advanceTimersByTimeAsync(1000);
    expect(writes).toEqual([299]);
  });

  it('맞추는 두 프레임 안에 사람이 옮긴 스크롤은 가리지 않는다', async () => {
    stop = watchScrollResync(el, 'channel', null);
    wheelTo(720);
    appWrite(760);
    await vi.advanceTimersByTimeAsync(SCROLL_IDLE_MS + 1);
    expect(isResyncing(el)).toBe(true);
    top = 100;
    expect(isResyncing(el)).toBe(false);
  });

  it('바닥으로 되돌리기 전에 사람이 올렸으면 되돌리지 않는다', async () => {
    stop = watchScrollResync(el, 'channel', null);
    wheelTo(1400);
    el.scrollTop = 1500; noteScrollWrite(el, 'scrollToBottom');
    await vi.advanceTimersByTimeAsync(300);
    wheelTo(1200);
    await vi.advanceTimersByTimeAsync(1000);
    expect(top).toBe(1200);
  });

  it('떼면 아무것도 쓰지 않는다', async () => {
    const off = watchScrollResync(el, 'channel', null);
    wheelTo(720); appWrite(760);
    off();
    writes = [];
    await vi.advanceTimersByTimeAsync(1000);
    expect(writes).toEqual([]);
  });
});

describe('진단 기록', () => {
  it('맞추기 전 값과 맞춘 뒤 값, 마지막에 쓴 곳을 남긴다', async () => {
    const { probe, lines } = probeOf([705, 779]);
    stop = watchScrollResync(el, 'channel', probe);
    wheelTo(720); appWrite(760); wheelTo(780);
    await vi.advanceTimersByTimeAsync(1000);
    expect(lines).toEqual([{ pane: 'channel', writer: 'restoreAnchor', resynced: true, webBefore: 780, uiBefore: 705, webAfter: 779, uiAfter: 779 }]);
  });

  it('쓰기가 없던 멈춤도 한 줄 남긴다', async () => {
    const { probe, lines } = probeOf([720]);
    stop = watchScrollResync(el, 'thread', probe);
    wheelTo(720);
    await vi.advanceTimersByTimeAsync(1000);
    expect(lines).toEqual([{ pane: 'thread', writer: null, resynced: false, webBefore: 720, uiBefore: 720, webAfter: null, uiAfter: null }]);
  });

  it.each<[string, ScrollProbe]>([
    ['실패해도', { read: async () => { throw new Error('없음'); }, log: () => undefined }],
    ['답이 없어도', { read: () => new Promise(() => undefined), log: () => undefined }],
  ])('화면 쪽 읽기가 %s 맞추기는 돈다', async (_name, probe) => {
    stop = watchScrollResync(el, 'channel', probe);
    wheelTo(720); appWrite(760);
    writes = [];
    await vi.advanceTimersByTimeAsync(1000);
    expect(writes).toEqual([759]);
  });
});
