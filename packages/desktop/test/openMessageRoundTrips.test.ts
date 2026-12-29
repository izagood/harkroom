/**
 * **메시지로 점프하는 왕복은 겹쳐 간다** (saved·검색·링크, 2026-09-29).
 *
 * 왕복 하나가 약 390ms 인 서버에서 `openMessage` 는 메시지 조회 → 채널 열기 → around 창 →
 * 스레드 조회를 하나씩 기다렸다. 서로를 기다릴 이유가 있는 것은 "대상이 어디 사는가"
 * 하나뿐이므로, 이 파일은 그 밖의 조회가 **채널 열기가 끝나기 전에 이미 나가 있는지**를
 * 시간이 아니라 상태(풀지 않은 promise)로 잰다.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { Controller } from '../src/state/controller';
import { fakeApi, fakeWsFactory, msg } from './helpers/fakeApi';

type Page = { messages: MessageRow[]; hasMore: boolean };
function deferred<T>(): { promise: Promise<T>; resolve: (v: T) => void } {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => { resolve = r; });
  return { promise, resolve };
}

beforeEach(() => useAppStore.getState().reset());

/** 채널 c2 를 한 번 열어 둔 컨트롤러. 그 뒤의 채널 조회(증분)는 `gate` 가 풀릴 때까지 선다. */
async function loadedController(target: MessageRow, opts: { cacheTarget: boolean }) {
  const gate = deferred<Page>();
  let gated = false;
  const messages = vi.fn(async (_c: string, o?: { since?: number; around?: number; thread?: string }) => {
    if (o?.thread) return { messages: [target], hasMore: false };
    if (o?.around !== undefined) return { messages: [target], hasMore: true };
    if (gated) return gate.promise;
    return { messages: [msg('latest', 'c2', 900, '최신')], hasMore: true };
  });
  const message = vi.fn(async () => target);
  const c = new Controller(fakeApi({ messages, message }), fakeWsFactory().makeWs);
  await c.start();
  await c.openChannel('c2');
  if (opts.cacheTarget) useAppStore.getState().upsertMessages('c2', [target]);
  await c.openChannel('c1');
  gated = true;
  messages.mockClear();
  return { c, messages, message, gate };
}

describe('openMessage 의 왕복', () => {
  it('스토어에 있는 답글이면 메시지를 다시 묻지 않고, 스레드를 채널 열기와 함께 묻는다', async () => {
    const reply = { ...msg('rep', 'c2', 6, '옛 답글'), threadRootId: 'root-x' };
    const { c, messages, message, gate } = await loadedController(reply, { cacheTarget: true });

    const done = c.openMessage('rep');
    await vi.waitFor(() => expect(messages.mock.calls.some(([, o]) => o?.thread === 'root-x')).toBe(true));
    // 채널 조회는 아직 서 있다 — 스레드 조회가 그것을 기다리지 않았다는 뜻이다.
    expect(message).not.toHaveBeenCalled();

    gate.resolve({ messages: [], hasMore: false });
    await done;
    expect(useAppStore.getState().threadRootId).toBe('root-x');
    expect(useAppStore.getState().highlightedMessageId).toBe('rep');
  });

  it('이미 연 채널의 옛 메시지면 around 창을 채널 열기와 함께 묻는다', async () => {
    const old = msg('old', 'c2', 5, '옛 이야기');
    const { c, messages, gate } = await loadedController(old, { cacheTarget: false });

    const done = c.openMessage('old');
    await vi.waitFor(() => expect(messages.mock.calls.some(([, o]) => o?.around === 5)).toBe(true));

    gate.resolve({ messages: [], hasMore: false });
    await done;
    expect(useAppStore.getState().messages.c2!.map((m) => m.id)).toContain('old');
    expect(useAppStore.getState().highlightedMessageId).toBe('old');
  });

  // 저장한 글의 [스레드에서 열기] — 스레드의 첫 글이면 채널로만 가고 스레드는 안 열리던 것.
  it('`thread` 를 주면 스레드의 첫 글도 그 스레드까지 연다', async () => {
    const root = msg('root', 'c2', 5, '첫 글');
    const { c, gate } = await loadedController(root, { cacheTarget: false });
    gate.resolve({ messages: [], hasMore: false });

    await c.openMessage('root', undefined, { thread: true });
    expect(useAppStore.getState()).toMatchObject({ activeChannelId: 'c2', threadRootId: 'root', highlightedMessageId: 'root' });

    // 링크·검색처럼 주지 않은 자리는 채널의 그 자리로만 간다.
    await c.openMessage('root');
    expect(useAppStore.getState()).toMatchObject({ activeChannelId: 'c2', threadRootId: null, highlightedMessageId: 'root' });
  });
});

/**
 * **처음 여는 채널로의 링크 이동도 around 를 채널 열기와 함께 띄운다**(S3, 2026-12-04).
 *
 * 예전에는 처음 여는 채널이면 첫 페이지를 본 뒤에야 around 를 물어, 링크 이동 하나가 메시지 조회 →
 * 첫 페이지 → around 를 차례로 기다렸다. 응답이 어느 순서로 오든 최종 목록·강조는 같아야 하고,
 * 기다리는 사이 사람이 다른 채널로 가면 그 점프는 버린다.
 */
describe('openMessage — 처음 여는 채널에서 around 를 겹쳐 보낸다', () => {
  const old = msg('old', 'c2', 5, '옛 이야기');
  const latest = msg('latest', 'c2', 900, '최신');
  const window = [msg('w4', 'c2', 4, '앞'), old, msg('w6', 'c2', 6, '뒤')];

  /** 첫 페이지 자체도 `before: MAX_SAFE_INTEGER` 로 본문 줄을 함께 묻는다 — 뒤채움은 첫 페이지 아래(`before` 유한)다. */
  const isBackfill = (o: { before?: number }) => o.before !== undefined && o.before < Number.MAX_SAFE_INTEGER;

  /** c2 의 첫 페이지와 around 창이 각각 손으로 풀 때까지 서 있는 컨트롤러. 뒤채움은 빈 페이지. */
  async function coldController() {
    const first = deferred<Page>();
    const around = deferred<Page>();
    const messages = vi.fn(async (c: string, o?: { since?: number; around?: number; before?: number; thread?: string }) => {
      if (c !== 'c2') return { messages: [], hasMore: false };
      if (o?.around !== undefined) return around.promise;
      if (o && isBackfill(o)) return { messages: [], hasMore: false };
      return first.promise;
    });
    const message = vi.fn(async () => old);
    const c = new Controller(fakeApi({ messages, message }), fakeWsFactory().makeWs);
    await c.start();
    messages.mockClear();
    return { c, messages, first, around };
  }
  const calls = (messages: ReturnType<typeof vi.fn>, pick: (o: { around?: number; before?: number }) => boolean) =>
    messages.mock.calls.filter(([ch, o]) => ch === 'c2' && o && pick(o as { around?: number; before?: number }));

  it('around 요청이 첫 페이지 응답 전에 이미 나가 있다', async () => {
    const { c, messages, first, around } = await coldController();
    const done = c.openMessage('old');
    // 첫 페이지는 아직 안 풀었다 — 그런데도 around 가 나가 있어야 한다.
    await vi.waitFor(() => expect(calls(messages, (o) => o.around === 5)).toHaveLength(1));
    first.resolve({ messages: [latest], hasMore: true });
    around.resolve({ messages: window, hasMore: false });
    await done;
    expect(useAppStore.getState().highlightedMessageId).toBe('old');
  });

  for (const order of ['첫 페이지 먼저', 'around 먼저'] as const) {
    it(`응답 순서가 ${order}여도 최종 목록·강조가 같고, 뒤채움은 강조 뒤에 나간다`, async () => {
      const { c, messages, first, around } = await coldController();
      const done = c.openMessage('old');
      await vi.waitFor(() => expect(calls(messages, (o) => o.around === 5)).toHaveLength(1));
      if (order === '첫 페이지 먼저') {
        first.resolve({ messages: [latest], hasMore: true });
        await new Promise((r) => setTimeout(r, 0));
        // 첫 페이지가 왔어도 점프가 끝나기 전에는 뒤채움을 띄우지 않는다.
        expect(calls(messages, isBackfill)).toHaveLength(0);
        around.resolve({ messages: window, hasMore: false });
      } else {
        around.resolve({ messages: window, hasMore: false });
        await new Promise((r) => setTimeout(r, 0));
        first.resolve({ messages: [latest], hasMore: true });
      }
      await done;
      const s = useAppStore.getState();
      expect(s.messages.c2!.map((m) => m.id)).toEqual(['w4', 'old', 'w6', 'latest']);
      expect(s.highlightedMessageId).toBe('old');
      // 미뤄 둔 뒤채움은 점프가 끝나며 나간다.
      expect(calls(messages, isBackfill)).toHaveLength(1);
    });
  }

  it('기다리는 사이 다른 채널로 가면 창·강조를 버린다', async () => {
    const { c, first, around } = await coldController();
    const done = c.openMessage('old');
    await new Promise((r) => setTimeout(r, 0));
    await c.openChannel('c1');
    around.resolve({ messages: window, hasMore: false });
    first.resolve({ messages: [latest], hasMore: true });
    await done;
    const s = useAppStore.getState();
    expect(s.activeChannelId).toBe('c1');
    expect(s.highlightedMessageId).toBeNull();
    expect(s.messages.c2!.map((m) => m.id)).not.toContain('old');
  });
});
