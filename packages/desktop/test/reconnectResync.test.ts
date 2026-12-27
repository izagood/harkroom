// 다시 붙은 뒤 맞추기 — 끊긴 사이 **이미 받아 둔 줄**에 붙은 반응·답글 수가 화면에 오는지 잰다.
// 증분(`since`)은 새 줄만 주고 그 이벤트는 끊긴 소켓과 함께 지나갔으므로, 최신 페이지를 다시 받아야 온다.
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { Controller } from '../src/state/controller';
import { fakeApi, fakeWsFactory, msg } from './helpers/fakeApi';
import { dmLast } from '../src/lib/dmList';
import type { MessageRow } from '@harkroom/shared';

beforeEach(() => useAppStore.getState().reset());

type Opts = { since?: number; before?: number; thread?: string } | undefined;

/** 채널마다 줄을 들고 있는 가짜 서버. `since: 0` 은 최신 페이지, `since: n` 은 그 뒤의 새 줄만 준다. */
function fakeServer(rows: Record<string, MessageRow[]>) {
  const messages = vi.fn(async (channelId: string, opts?: Opts) => {
    const all = rows[channelId] ?? [];
    if (opts?.before !== undefined) return { messages: [], hasMore: false };
    if (opts?.thread) {
      return { messages: all.filter((m) => m.id === opts.thread || m.threadRootId === opts.thread).map((m) => ({ ...m })), hasMore: false };
    }
    return { messages: all.filter((m) => m.seq > (opts?.since ?? 0)).map((m) => ({ ...m })), hasMore: false };
  });
  return { messages, rows };
}

const eyes = { emoji: '👀', accountIds: ['u2'] } as unknown as MessageRow['reactions'][number];

async function boot(server: ReturnType<typeof fakeServer>) {
  const { makeWs, callbacks } = fakeWsFactory();
  const c = new Controller(fakeApi({ messages: server.messages as never }), makeWs);
  await c.start();
  callbacks.current!.onOpen();
  await c.openChannel('c1');
  return { c, ws: callbacks.current! };
}

const row = (channelId: string, id: string) => useAppStore.getState().messages[channelId]!.find((m) => m.id === id)!;
const flush = () => new Promise((r) => setTimeout(r, 0));

describe('다시 붙은 뒤 맞추기 — 이미 받아 둔 줄의 반응·답글 수', () => {
  it('끊긴 사이 붙은 반응·답글 수가 다시 붙으면 열어 둔 채널에 실린다', async () => {
    const server = fakeServer({ c1: [msg('m1', 'c1', 1, '물음'), msg('m2', 'c1', 2, '다른 글')] });
    const { ws } = await boot(server);
    expect(row('c1', 'm1').reactions).toEqual([]);
    expect(row('c1', 'm1').replyCount).toBeNull();

    ws.onDown('network');
    // 끊긴 사이: m1 에 반응 하나와 답글 둘(답글은 새 줄이라 seq 가 뒤다).
    server.rows.c1 = [
      { ...server.rows.c1![0]!, reactions: [eyes], replyCount: 2, activityCount: 2 },
      server.rows.c1![1]!,
      msg('m3', 'c1', 3, '답 1', 'u2', { threadRootId: 'm1' }),
      msg('m4', 'c1', 4, '답 2', 'u2', { threadRootId: 'm1' }),
    ];
    ws.onOpen();
    await flush();

    expect(row('c1', 'm1').reactions).toEqual([eyes]);
    expect(row('c1', 'm1').replyCount).toBe(2);
    expect(useAppStore.getState().messages.c1!.map((m) => m.id)).toEqual(['m1', 'm2', 'm3', 'm4']);
  });

  it('이 세션의 첫 연결에서는 최신 페이지를 한 번 더 묻지 않는다', async () => {
    const server = fakeServer({ c1: [msg('m1', 'c1', 1, 'a')] });
    await boot(server);
    await flush();
    const firstPages = server.messages.mock.calls.filter(([, o]) => (o?.since ?? 0) === 0 && o?.before === undefined);
    expect(firstPages).toHaveLength(1);
  });

  it('보고 있지 않던 채널은 다시 열 때 한 번만 최신 페이지를 받는다', async () => {
    const server = fakeServer({
      c1: [msg('m1', 'c1', 1, 'a')],
      c2: [msg('n1', 'c2', 1, 'b')],
    });
    const { c, ws } = await boot(server);
    await c.openChannel('c2');
    await c.openChannel('c1');

    ws.onDown('network');
    server.rows.c2 = [{ ...server.rows.c2![0]!, reactions: [eyes] }];
    ws.onOpen();
    await flush();
    // 붙자마자 묻는 것은 보고 있는 채널뿐이다.
    expect(row('c2', 'n1').reactions).toEqual([]);

    await c.openChannel('c2');
    expect(row('c2', 'n1').reactions).toEqual([eyes]);

    const before = server.messages.mock.calls.length;
    await c.openChannel('c1');
    await c.openChannel('c2');
    const again = server.messages.mock.calls.slice(before).filter(([id, o]) => id === 'c2' && (o?.since ?? 0) === 0);
    expect(again).toHaveLength(0);
  });

  it('다시 받는 사이 실시간으로 바뀐 줄은 늦게 온 페이지가 덮지 않는다', async () => {
    const server = fakeServer({ c1: [msg('m1', 'c1', 1, '처음')] });
    const { ws } = await boot(server);
    ws.onDown('network');
    // 다시 붙은 뒤의 최신 페이지 응답을 붙잡아 둔다 — 그 사이 소켓으로 고침이 먼저 온다.
    let release!: () => void;
    const held = new Promise<void>((r) => { release = r; });
    const stale = { messages: [{ ...server.rows.c1![0]! }], hasMore: false };
    server.messages.mockImplementation(async (_c: string, opts?: Opts) => {
      if ((opts?.since ?? 0) > 0) return { messages: [], hasMore: false };
      await held;
      return stale;
    });
    ws.onOpen();
    await flush();
    ws.onEvent({ type: 'message.updated', message: { ...server.rows.c1![0]!, body: '고친 뒤' }, audience: 'all' });
    release();
    await flush();
    expect(row('c1', 'm1').body).toBe('고친 뒤');
  });

  it('끊긴 사이 지워진 줄은 다시 붙으면 열어 둔 채널에서 빠진다(security P8)', async () => {
    const server = fakeServer({
      c1: [
        msg('m1', 'c1', 1, '물음'), msg('m2', 'c1', 2, '지워질 글'),
        msg('m3', 'c1', 3, '지워질 답', 'u2', { threadRootId: 'm1' }),
      ],
    });
    const { ws } = await boot(server);
    expect(useAppStore.getState().messages.c1!.map((m) => m.id)).toEqual(['m1', 'm2', 'm3']);

    ws.onDown('network');
    // 끊긴 사이: m2·m3 이 지워지고 새 글 m4 가 올라왔다.
    server.rows.c1 = [{ ...server.rows.c1![0]!, replyCount: 0, activityCount: 0 }, msg('m4', 'c1', 4, '새 글')];
    ws.onOpen();
    await flush();

    expect(useAppStore.getState().messages.c1!.map((m) => m.id)).toEqual(['m1', 'm4']);
    expect(row('c1', 'm1').replyCount).toBe(0);
  });

  it('보고 있지 않던 채널의 지워진 줄은 그 채널을 다시 열 때 빠진다', async () => {
    const server = fakeServer({ c1: [msg('m1', 'c1', 1, 'a')], c2: [msg('n1', 'c2', 1, 'b'), msg('n2', 'c2', 2, '지워질 글')] });
    const { c, ws } = await boot(server);
    await c.openChannel('c2');
    await c.openChannel('c1');
    ws.onDown('network');
    server.rows.c2 = [server.rows.c2![0]!];
    ws.onOpen();
    await flush();
    await c.openChannel('c2');
    expect(useAppStore.getState().messages.c2!.map((m) => m.id)).toEqual(['n1']);
  });

  it('채널의 글이 모두 지워졌으면 받아 둔 줄을 하나도 남기지 않는다', async () => {
    const server = fakeServer({ c1: [msg('m1', 'c1', 1, 'a'), msg('m2', 'c1', 2, 'b')] });
    const { ws } = await boot(server);
    ws.onDown('network');
    server.rows.c1 = [];
    ws.onOpen();
    await flush();
    expect(useAppStore.getState().messages.c1).toEqual([]);
  });

  it('꽉 찬 최신 페이지는 그보다 오래된 줄을 지우지 않는다 — 그 페이지가 말하지 않은 자리다', async () => {
    const many = Array.from({ length: 201 }, (_, i) => msg(`m${i + 1}`, 'c1', i + 1, `글 ${i + 1}`));
    const server = fakeServer({ c1: many });
    const { ws } = await boot(server);
    ws.onDown('network');
    // 최신 200 줄만 주는 서버: m1 은 페이지 밖(안 지워짐), m100 은 페이지 안에서 지워짐.
    server.messages.mockImplementation(async (_c: string, opts?: Opts) => {
      if ((opts?.since ?? 0) > 0 || opts?.before !== undefined || opts?.thread) return { messages: [], hasMore: false };
      return { messages: many.filter((m) => m.id !== 'm100').slice(-200).map((m) => ({ ...m })), hasMore: true };
    });
    ws.onOpen();
    await flush();
    const ids = useAppStore.getState().messages.c1!.map((m) => m.id);
    expect(ids).toContain('m1');
    expect(ids).not.toContain('m100');
    expect(ids).toHaveLength(200);
  });

  it('다시 받는 사이 실시간으로 온 새 줄은 늦게 온 페이지가 지우지 않는다', async () => {
    const server = fakeServer({ c1: [msg('m1', 'c1', 1, '처음')] });
    const { ws } = await boot(server);
    ws.onDown('network');
    let release!: () => void;
    const held = new Promise<void>((r) => { release = r; });
    server.messages.mockImplementation(async (_c: string, opts?: Opts) => {
      if ((opts?.since ?? 0) > 0) return { messages: [], hasMore: false };
      await held;
      return { messages: [], hasMore: false };
    });
    ws.onOpen();
    await flush();
    ws.onEvent({ type: 'message.created', message: msg('m2', 'c1', 2, '방금 온 글'), audience: 'all' });
    release();
    await flush();
    // m1 은 페이지에 없어 빠지고(지워짐), 조회를 보낸 뒤 온 m2 는 남는다.
    expect(useAppStore.getState().messages.c1!.map((m) => m.id)).toEqual(['m2']);
  });

  it('열어 둔 스레드의 지워진 답글은 다시 붙으면 빠지고, 스레드가 통째로 사라졌으면 패널을 닫는다', async () => {
    // 뿌리 r 은 최신 페이지 밖(옛 글)이라고 치려고 채널 페이지에는 싣지 않는다 — 스레드 조회로만 온다.
    const thread = [
      msg('r', 'c1', 1, '뿌리'),
      msg('a1', 'c1', 2, '답 1', 'u2', { threadRootId: 'r' }),
      msg('a2', 'c1', 3, '지워질 답', 'u2', { threadRootId: 'r' }),
    ];
    const server = fakeServer({ c1: thread });
    const { c, ws } = await boot(server);
    await c.openThread('r');
    expect(useAppStore.getState().threadRootId).toBe('r');

    ws.onDown('network');
    server.rows.c1 = [thread[0]!, thread[1]!];
    ws.onOpen();
    await flush();
    expect(useAppStore.getState().messages.c1!.map((m) => m.id)).toEqual(['r', 'a1']);
    expect(useAppStore.getState().threadRootId).toBe('r');

    ws.onDown('network');
    server.rows.c1 = [];
    ws.onOpen();
    await flush();
    expect(useAppStore.getState().messages.c1).toEqual([]);
    expect(useAppStore.getState().threadRootId).toBeNull();
  });
});

describe('다시 붙은 뒤 DM 목록 (시안 11판)', () => {
  it('끊긴 사이 온 마지막 글을 다시 받고, 못 받으면 있던 목록을 둔다', async () => {
    const { makeWs, callbacks } = fakeWsFactory();
    const dm = (text: string) => ({ id: 'd1', memberIds: ['u1', 'u2'], lastMessageAt: '2026-01-01T00:00:00Z', lastMessage: { id: text, authorId: 'u2', kind: 'user', text } });
    let answer = async () => [dm('옛 글')];
    const c = new Controller(fakeApi({ dms: (() => answer()) as never }), makeWs);
    await c.start();
    const ws = callbacks.current!;
    ws.onOpen(); await flush();
    const text = () => useAppStore.getState().dms[0]?.lastMessage?.text;
    expect(text()).toBe('옛 글');
    answer = async () => [dm('새 글')];
    ws.onDown('network'); ws.onOpen(); await flush();
    expect(text()).toBe('새 글');
    answer = async () => { throw new Error('offline'); };
    ws.onDown('network'); ws.onOpen(); await flush();
    expect(text()).toBe('새 글');
  });

  /** 받아 둔 글이 있는 DM 하나. `head` 는 서버가 지금 마지막이라고 말하는 글이다. */
  async function bootDm() {
    const { makeWs, callbacks } = fakeWsFactory();
    const at = (n: number) => `2026-01-01T00:00:0${n}.000Z`;
    const server = { head: { id: 'm1', authorId: 'u2', kind: 'user', text: 'first' }, at: at(1), held: null as Promise<void> | null };
    const dms = vi.fn(async () => {
      const snap = [{ id: 'd1', memberIds: ['u1', 'u2'], lastMessageAt: server.at, lastMessage: { ...server.head } }];
      await server.held;
      return snap;
    });
    const leases = vi.fn(async () => []);
    const c = new Controller(fakeApi({ dms: dms as never, leases: leases as never }), makeWs);
    await c.start();
    const ws = callbacks.current!;
    ws.onOpen(); await flush();
    const come = (id: string, n: number, body: string) => ws.onEvent({ type: 'message.created', message: msg(id, 'd1', n, body, 'u2', { createdAt: at(n) }), audience: 'all' });
    const shown = () => {
      const s = useAppStore.getState();
      const live = s.messages.d1?.findLast((m) => !m.deletedAt && s.liveBodyAt(m.id) > s.dmsAsOf) ?? null;
      const { last } = dmLast(s.dms[0]!, live);
      return last && ('row' in last ? last.row.body : last.head.text);
    };
    return { c, ws, server, dms, leases, come, shown, at };
  }

  it('끊긴 사이 지운 글은 다시 이어지면 목록에 없다 (security 막음 1)', async () => {
    const { ws, come, shown } = await bootDm();
    come('m2', 2, 'SECRET');
    expect(shown()).toBe('SECRET');
    ws.onDown('network'); ws.onOpen(); await flush();
    expect(shown()).toBe('first');
  });

  it('끊긴 사이 고친 글의 옛 본문은 다시 이어지면 목록에 없다 (security 막음 1)', async () => {
    const { ws, server, come, shown, at } = await bootDm();
    come('m2', 2, 'SECRET');
    ws.onDown('network');
    server.head = { id: 'm2', authorId: 'u2', kind: 'user', text: '고침' }; server.at = at(2);
    ws.onOpen(); await flush();
    expect(shown()).toBe('고침');
    come('m3', 3, '이어진 뒤 온 글');
    expect(shown()).toBe('이어진 뒤 온 글');
  });

  it('지운 마지막 글은 200개가 더 지워져도 돌아오지 않고, 늦게 온 목록도 되살리지 않는다', async () => {
    const { ws, server, dms, shown } = await bootDm();
    let release!: () => void;
    server.held = new Promise<void>((r) => { release = r; });
    ws.onDown('network'); ws.onOpen(); await flush();
    const before = dms.mock.calls.length;
    ws.onEvent({ type: 'message.deleted', channelId: 'd1', messageId: 'm1', audience: 'all' } as never);
    expect(shown()).toBeNull();
    // 그 앞의 글은 서버에 다시 묻는다.
    expect(dms.mock.calls.length).toBe(before + 1);
    release(); await flush();
    expect(shown()).toBeNull();
    for (let i = 0; i < 201; i++) ws.onEvent({ type: 'message.deleted', channelId: 'c9', messageId: `x${i}`, audience: 'all' } as never);
    expect(shown()).toBeNull();
  });

  it('첫 연결이 열릴 때도 받는다 — 기동 묶음 뒤, 소켓이 열리기 전에 지운 글이 남지 않는다', async () => {
    const { makeWs, callbacks } = fakeWsFactory();
    let text = '지울 글';
    const dms = async () => [{ id: 'd1', memberIds: ['u1', 'u2'], lastMessageAt: '2026-01-01T00:00:00Z', lastMessage: { id: text, authorId: 'u2', kind: 'user', text } }];
    const c = new Controller(fakeApi({ dms: dms as never }), makeWs);
    await c.start();
    text = '앞의 글';
    callbacks.current!.onOpen(); await flush();
    expect(useAppStore.getState().dms[0]?.lastMessage?.text).toBe('앞의 글');
  });

  it('응답을 기다리는 사이 새 마지막 글이 지워지면 앞의 글을 한 번 더 묻는다', async () => {
    const { ws, server, dms, shown } = await bootDm();
    let release!: () => void;
    server.held = new Promise<void>((r) => { release = r; });
    server.head = { id: 'm2', authorId: 'u2', kind: 'user', text: 'SECRET' };
    ws.onDown('network'); ws.onOpen(); await flush();
    const before = dms.mock.calls.length;
    ws.onEvent({ type: 'message.deleted', channelId: 'd1', messageId: 'm2', audience: 'all' } as never);
    expect(dms.mock.calls.length).toBe(before);
    server.head = { id: 'm1', authorId: 'u2', kind: 'user', text: 'first' };
    release(); await flush();
    expect(dms.mock.calls.length).toBe(before + 1);
    expect(shown()).toBe('first');
  });

  it('내가 지운 응답이 삭제 신호보다 먼저 와도 앞의 글로 바뀐다', async () => {
    const { c, server, shown } = await bootDm();
    useAppStore.getState().set({ activeChannelId: 'd1' });
    server.head = { id: 'm0', authorId: 'u2', kind: 'user', text: '앞의 글' };
    await c.deleteMessage('m1'); await flush();
    expect(shown()).toBe('앞의 글');
  });

  it('다시 이어진 뒤 못 받으면 5초 뒤 한 번만 더 받고, 끝낸 세션은 받지 않는다', async () => {
    const { c, ws, server, dms, shown } = await bootDm();
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    try {
      const tick = async (ms: number) => { await vi.advanceTimersByTimeAsync(ms); };
      dms.mockRejectedValueOnce(new Error('503'));
      server.head.text = '새 값';
      const before = dms.mock.calls.length;
      ws.onDown('network'); ws.onOpen(); await tick(4_900);
      expect(dms.mock.calls.length).toBe(before + 1);
      expect(shown()).toBe('first');
      dms.mockRejectedValueOnce(new Error('503'));
      await tick(200);
      expect(dms.mock.calls.length).toBe(before + 2);
      await tick(30_000);
      expect(dms.mock.calls.length).toBe(before + 2);
      dms.mockRejectedValueOnce(new Error('503'));
      ws.onDown('network'); ws.onOpen(); await tick(100);
      c.stop(); await tick(30_000);
      expect(dms.mock.calls.length).toBe(before + 3);
    } finally { vi.useRealTimers(); }
  });

  it('다른 맞추기가 실패해도 목록은 다시 받는다', async () => {
    const { ws, server, leases, shown } = await bootDm();
    leases.mockRejectedValue(new Error('503'));
    server.head.text = '새 값';
    ws.onDown('network'); ws.onOpen(); await flush();
    expect(shown()).toBe('새 값');
  });
});

describe('처음 온 DM', () => {
  it('모르는 대화의 글이 오면 DM 목록을 한 번만 다시 받고, 실패했으면 다음 글에 다시 묻는다', async () => {
    const { makeWs, callbacks } = fakeWsFactory();
    const dms = vi.fn(async () => [] as never[]);
    const c = new Controller(fakeApi({ dms: dms as never }), makeWs);
    await c.start();
    callbacks.current!.onOpen();
    await flush();
    const come = async (id: string, channelId: string, seq: number) => { callbacks.current!.onEvent({ type: 'message.created', message: msg(id, channelId, seq, '안녕', 'u2') } as never); await flush(); };
    const before = dms.mock.calls.length;
    await come('k1', 'c1', 90);
    expect(dms.mock.calls.length).toBe(before);
    dms.mockRejectedValueOnce(new Error('503'));
    await come('n1', 'dm-new', 91);
    await come('n2', 'dm-new', 92);
    await come('n3', 'dm-new', 93);
    expect(dms.mock.calls.length).toBe(before + 2);
    c.stop();
  });
});
