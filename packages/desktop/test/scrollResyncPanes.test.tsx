/**
 * 「멈춘 뒤 다시 맞추기」(`lib/scrollResync.ts`)가 채널·스레드의 **읽던 자리 유지와 바닥 따라가기**를 해치지 않는다.
 *
 * 맞추기는 스크롤을 1px 옮긴다. 화면이 그것을 「사람이 위로 올렸다」로 읽으면 바닥 추종이 꺼지고, 쓰기를 적지
 * 않으면 아예 맞추지 않는다 — 양쪽을 실제 화면에 붙여 본다.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { ChannelPane } from '../src/components/ChannelPane';
import { ThreadPanel } from '../src/components/ThreadPanel';
import { acc, chan, msg, scheduledApiStub } from './helpers/fakeApi';

const HEIGHT = 500;
/** 맞추기와 바닥 되돌리기까지 다 끝나는 시간. */
const SETTLED_MS = 700;
const pause = (ms: number) => act(async () => { await new Promise((r) => setTimeout(r, ms)); });

let writes: number[];
let box = { top: 0, height: 0 };
let into: ReturnType<typeof vi.fn>;

/** 브라우저처럼 자르고, 바뀐 쓰기에만 다음 프레임에 스크롤 이벤트를 낸다. */
const sizeBox = (el: HTMLElement) => {
  box = { top: 0, height: 2000 };
  writes = [];
  Object.defineProperty(el, 'scrollHeight', { configurable: true, get: () => box.height });
  Object.defineProperty(el, 'clientHeight', { configurable: true, value: HEIGHT });
  Object.defineProperty(el, 'scrollTop', {
    configurable: true,
    get: () => box.top,
    set: (v: number) => {
      const next = Math.max(0, Math.min(box.height - HEIGHT, v));
      if (next === box.top) return;
      box.top = next;
      writes.push(next);
      requestAnimationFrame(() => fireEvent.scroll(el));
    },
  });
};
/** 사람이 굴린다. */
const wheelTo = (el: HTMLElement, top: number) => {
  const deltaY = top - box.top;
  box.top = top;
  fireEvent.wheel(el, { deltaY });
  fireEvent.scroll(el);
};

beforeEach(() => {
  setController({
    send: vi.fn(async () => undefined), reply: vi.fn(async () => undefined), openThread: vi.fn(),
    closeThread: vi.fn(), loadOlder: vi.fn(async () => undefined), api: scheduledApiStub(),
  } as unknown as Controller);
  useAppStore.getState().reset();
  // 바닥 표식으로 가기 — jsdom 에 없으니 상자를 바닥으로 보낸다.
  into = vi.fn(() => { const el = document.querySelector<HTMLElement>('[data-testid="channel-scroll"],[data-testid="thread-scroll"]'); if (el) el.scrollTop = box.height; });
  (Element.prototype as unknown as { scrollIntoView: unknown }).scrollIntoView = into;
});
afterEach(() => { cleanup(); });

const base = { me: acc('u1', 'admin'), accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'bot', 'agent') }, activeChannelId: 'c1' };
const panes = {
  channel: {
    testId: 'channel-scroll',
    open: () => {
      useAppStore.getState().set({ ...base, channels: [chan('c1', 'general')], messages: { c1: [1, 2, 3, 4].map((i) => msg(`m${i}`, 'c1', i, `줄 ${i}`, 'u2')) } });
      render(<ChannelPane />);
    },
    add: (i: number) => msg(`m${i}`, 'c1', i, `새 줄 ${i}`, 'u2'),
  },
  thread: {
    testId: 'thread-scroll',
    open: () => {
      useAppStore.getState().set({ ...base, threadRootId: 'm1', messages: { c1: [msg('m1', 'c1', 1, '뿌리', 'u2'), msg('m2', 'c1', 2, '답글 2', 'u2', { threadRootId: 'm1' })] } });
      render(<ThreadPanel />);
    },
    add: (i: number) => msg(`m${i}`, 'c1', i, `새 답글 ${i}`, 'u2', { threadRootId: 'm1' }),
  },
};
const arrive = (row: ReturnType<typeof msg>) => act(() => {
  const s = useAppStore.getState();
  s.set({ messages: { ...s.messages, c1: [...s.messages.c1!, row] } });
});

describe.each(['channel', 'thread'] as const)('바닥 따라가기 — %s', (name) => {
  const pane = panes[name];
  it('굴리는 중 따라 내려간 뒤 맞춰도 바닥에 남고, 다음 새 글도 따라간다', async () => {
    pane.open();
    const el = screen.getByTestId(pane.testId);
    sizeBox(el);
    wheelTo(el, 1450);
    wheelTo(el, 1500);
    into.mockClear();
    arrive(pane.add(11));
    expect(into).toHaveBeenCalled();
    writes = [];
    // 맞추기가 실제로 돌았고(1px 위) 바닥으로 돌아왔다.
    await waitFor(() => { expect(writes).toContain(1499); expect(box.top).toBe(1500); }, { timeout: 10_000 });

    into.mockClear();
    arrive(pane.add(12));
    expect(into).toHaveBeenCalled();
  });

  it('맞추기의 1px 은 높이가 막 자란 바닥에서도 「사람이 올렸다」가 아니다', async () => {
    pane.open();
    const el = screen.getByTestId(pane.testId);
    sizeBox(el);
    wheelTo(el, 1500);
    arrive(pane.add(11));
    // 맞추기의 쓰기와 그 이벤트 사이에 아래가 크게 자란다 — 이제 바닥에서 멀다.
    const { get, set } = Object.getOwnPropertyDescriptor(el, 'scrollTop')!;
    let grown = false;
    Object.defineProperty(el, 'scrollTop', { configurable: true, get, set(v: number) { set!.call(el, v); if (!grown && v === 1499) { grown = true; box.height = 2400; } } });
    await waitFor(() => expect(grown).toBe(true), { timeout: 10_000 });
    await pause(SETTLED_MS);
    into.mockClear();
    arrive(pane.add(12));
    expect(into).toHaveBeenCalled();
  });
});

describe('읽던 자리 유지 — 채널', () => {
  it('굴리는 중 위쪽이 자라면 보던 줄을 붙잡고, 멈춘 뒤에도 그 자리에서 1px 넘게 움직이지 않는다', async () => {
    panes.channel.open();
    const el = screen.getByTestId('channel-scroll');
    sizeBox(el);
    const place = (tops: number[]) => [...document.querySelectorAll<HTMLElement>('[data-anchor-id]')]
      .forEach((row, i) => Object.defineProperty(row, 'offsetTop', { configurable: true, value: tops[i] ?? 0 }));
    place([0, 400, 800, 1200]);
    wheelTo(el, 1500);
    wheelTo(el, 400);
    place([0, 430, 830, 1230]);
    box.height = 2030;
    act(() => { useAppStore.getState().bumpThreadCounts('c1', 'm1', 1, true); });
    expect(el.scrollTop).toBe(430);
    await waitFor(() => expect(writes).toEqual([430, 429]), { timeout: 10_000 });

    // 맞춘 뒤에 또 자라도 보던 줄이 같은 자리에 남는다.
    place([0, 460, 860, 1260]);
    box.height = 2060;
    act(() => { useAppStore.getState().bumpThreadCounts('c1', 'm1', 1, true); });
    expect(Math.abs(el.scrollTop - 460)).toBeLessThanOrEqual(1);
  });
});
