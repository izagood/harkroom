import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { SearchPalette } from '../src/components/SearchPalette';
import { lastChannelScope, RECENT_PLACES_MAX, recentPlacesStorage } from '../src/lib/prefs';
import { useActiveStore } from '../src/state/communities';
import * as windowActions from '../src/lib/windowActions';
import { Controller, setController } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc, chan, fakeApi, msg } from './helpers/fakeApi';

/** 최근 간 곳(⌘K 빈칸) — 기기에는 id 만 두고, 이름은 그릴 때 읽는다. */
const SCOPE = lastChannelScope('https://a.example.com', 'acct-1')!;
const raw = () => localStorage.getItem('harkroom.recentPlaces');

function setup(overrides: Parameters<typeof fakeApi>[0] = {}) {
  const api = fakeApi(overrides);
  const controller = new Controller(api);
  controller.lastChannelScope = SCOPE;
  setController(controller);
  useActiveStore.getState().set({
    me: acc('u1', 'admin'),
    accounts: { u1: acc('u1', 'admin'), u2: acc('u2', 'planner', 'agent') },
    channels: [chan('c1', 'general', null, 'public', { topic: '집 이야기' }), chan('c2', 'dev')],
    dms: [],
  });
  return { api, controller };
}
const open = () => render(<SearchPalette open onClose={() => {}} onOpenChannelDirectory={() => {}} />);

beforeEach(() => {
  localStorage.clear();
  useActiveStore.getState().reset();
  usePrefsStore.getState().setLocale('ko');
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('recentPlacesStorage', () => {
  it('새것이 앞이고, 다시 간 곳은 옮겨지며, 상한을 넘지 않는다', () => {
    for (let i = 0; i < RECENT_PLACES_MAX + 3; i += 1) recentPlacesStorage.push(SCOPE, { c: `c${i}` });
    expect(recentPlacesStorage.load(SCOPE)).toHaveLength(RECENT_PLACES_MAX);
    recentPlacesStorage.push(SCOPE, { c: 'c5' });
    recentPlacesStorage.push(SCOPE, { c: 'c5', t: 'm1' });
    expect(recentPlacesStorage.load(SCOPE).slice(0, 2)).toEqual([{ c: 'c5', t: 'm1' }, { c: 'c5' }]);
    expect(recentPlacesStorage.load(SCOPE).filter((p) => p.c === 'c5')).toHaveLength(2);
  });

  it('계정마다 따로고, 하나를 지워도 남의 것은 남는다. 깨진 값은 빈 목록이다', () => {
    recentPlacesStorage.push(SCOPE, { c: 'c1' });
    recentPlacesStorage.push('other', { c: 'c9' });
    recentPlacesStorage.remove(SCOPE);
    expect(recentPlacesStorage.load(SCOPE)).toEqual([]);
    expect(recentPlacesStorage.load('other')).toEqual([{ c: 'c9' }]);
    localStorage.setItem('harkroom.recentPlaces', '{oops');
    expect(recentPlacesStorage.load('other')).toEqual([]);
  });
});

describe('간 곳을 적는다', () => {
  it('채널과 스레드를 id 로만 적는다 — 이름·주제·본문은 기기에 안 남는다', async () => {
    const root = msg('m1', 'c2', 1, '비밀 이야기', 'u1');
    const { controller } = setup({ messages: vi.fn(async () => ({ messages: [root], asOf: 1 })) as never });
    await controller.openChannel('c1');
    await controller.openThread('m1', { channelId: 'c2' });
    // 다른 채널의 스레드로 가면 그 채널이 따로 적히지 않는다 — 간 곳은 스레드 하나다.
    expect(JSON.parse(raw()!)).toEqual({ [SCOPE]: [{ c: 'c2', t: 'm1' }, { c: 'c1' }] });
  });

  it('로그아웃하면 지운다', async () => {
    const { controller } = setup();
    await controller.openChannel('c1');
    expect(raw()).toContain('c1');
    await controller.logout();
    expect(raw()).toBeNull();
  });

  it('스레드를 여는 중에 로그아웃하면, 늦게 끝난 열기가 지운 목록을 다시 적지 않는다', async () => {
    const { controller } = setup();
    let release!: () => void;
    vi.spyOn(controller, 'openChannel').mockReturnValue(new Promise<void>((r) => { release = r; }));
    const opening = controller.openThread('m1', { channelId: 'c2' });
    await controller.logout();
    release();
    await opening;
    expect(raw()).toBeNull();
  });
});

describe('빈칸의 찾기 창', () => {
  it('답을 기다리는 곳이 먼저, 그다음 최근에 간 곳 — Enter 는 첫 줄, 스레드는 스레드로 연다', async () => {
    recentPlacesStorage.push(SCOPE, { c: 'gone' });
    recentPlacesStorage.push(SCOPE, { c: 'c1' });
    recentPlacesStorage.push(SCOPE, { c: 'c2', t: 'm7' });
    const { controller } = setup({
      message: vi.fn(async () => msg('m7', 'c2', 7, 'NAS 백업 돌리기', 'u1')) as never,
      inboxTodayOpen: vi.fn(async () => ({
        items: [
          { kind: 'ask', messageId: 'q1', threadRootId: 'r1', channelId: 'c1', authorId: 'u2', question: '이대로 올릴까?', createdAt: '', isNew: true, ageDays: 0, staleHint: null },
        ],
        truncated: false, counts: null, seenAt: null,
      })) as never,
    });
    const openMessage = vi.spyOn(controller, 'openMessage').mockResolvedValue(undefined as never);
    const openThread = vi.spyOn(controller, 'openThread').mockResolvedValue(undefined);
    open();
    await waitFor(() => expect(screen.getAllByRole('option')).toHaveLength(3));
    expect(screen.getByTestId('search-group-waiting').textContent).toContain('질문 1개 · 이대로 올릴까?');
    const recent = screen.getByTestId('search-group-recent').textContent ?? '';
    // 볼 수 없게 된 곳(gone)은 빠진다.
    expect(recent).toContain('최근에 간 곳 2');
    expect(recent).toContain('NAS 백업 돌리기');
    expect(recent).toContain('#dev의 스레드');
    expect(recent).toContain('집 이야기');
    fireEvent.click(screen.getByTestId('search-recent-m7'));
    expect(openThread).toHaveBeenCalledWith('m7', { channelId: 'c2' });
    fireEvent.keyDown(document, { key: 'Enter' });
    expect(openMessage).toHaveBeenCalledWith('q1', undefined);
  });

  it('제목을 달아 둔 스레드는 첫 글 대신 그 제목으로 선다', async () => {
    recentPlacesStorage.push(SCOPE, { c: 'c2', t: 'm-titled' });
    setup({ message: vi.fn(async () => ({ ...msg('m-titled', 'c2', 7, '첫 글', 'u1'), threadTitle: { agent: '달아 둔 제목', manual: null } })) as never });
    open();
    const row = await screen.findByTestId('search-recent-m-titled');
    expect(row.textContent).toContain('달아 둔 제목');
    expect(row.textContent).not.toContain('첫 글');
  });

  it('다른 스레드에 일이 남은 스레드는 「끝남」이라 하지 않는다 — 못 읽으면 서버가 적은 상태 그대로다', async () => {
    const done = { ...msg('m-done', 'c2', 7, '첫 글', 'u1'), statusReaction: { status: 'done', emoji: '✅', accountId: 'u2', reason: null, updatedAt: '' } };
    for (const [answer, word] of [
      [async () => ({ threads: { 'm-done': 'stuck' } }), '막힘'],
      [async () => ({ threads: { 'm-done': 'waiting' } }), '기다림'],
      [async () => ({ threads: { other: 'stuck' } }), '끝남'],
      [async () => { throw Object.assign(new Error('x'), { status: 404 }); }, '끝남'],
    ] as const) {
      recentPlacesStorage.push(SCOPE, { c: 'c1' });
      recentPlacesStorage.push(SCOPE, { c: 'c2', t: 'm-done' });
      const channelElsewhere = vi.fn(answer);
      setup({ message: vi.fn(async () => done) as never, channelElsewhere: channelElsewhere as never });
      open();
      await waitFor(() => expect(screen.getByTestId('search-recent-m-done').textContent).toContain(`· ${word}`));
      // 스레드가 있는 채널만, 열 때 한 번 묻는다.
      expect(channelElsewhere.mock.calls).toEqual([['c2']]);
      cleanup();
    }
  });

  it('간 스레드의 첫 글이 고쳐지면 새 제목으로, 지워지면 줄이 빠진다', async () => {
    recentPlacesStorage.push(SCOPE, { c: 'c2', t: 'm-live' });
    const { controller } = setup({ message: vi.fn(async () => msg('m-live', 'c2', 7, '옛 제목', 'u1')) as never });
    const event = (e: unknown) => act(() => (controller as unknown as { handleEvent: (e: unknown) => void }).handleEvent(e));
    open();
    expect((await screen.findByTestId('search-recent-m-live')).textContent).toContain('옛 제목');
    event({ type: 'message.updated', message: msg('m-live', 'c2', 7, '새 제목', 'u1') });
    expect(screen.getByTestId('search-recent-m-live').textContent).toContain('새 제목');
    event({ type: 'message.deleted', channelId: 'c2', messageId: 'm-live' });
    expect(screen.queryByTestId('search-recent-m-live')).toBeNull();
  });

  it('세션이 끝나면 받아 둔 첫 글을 버린다 — 다시 열면 새로 묻는다', async () => {
    recentPlacesStorage.push(SCOPE, { c: 'c2', t: 'm-end' });
    const message = vi.fn(async () => msg('m-end', 'c2', 7, '첫 글', 'u1'));
    const { controller } = setup({ message: message as never });
    open();
    await screen.findByTestId('search-recent-m-end');
    cleanup();
    controller.stop();
    setup({ message: message as never });
    open();
    await screen.findByTestId('search-recent-m-end');
    expect(message).toHaveBeenCalledTimes(2);
  });

  it('간 곳도 기다리는 것도 없으면 그렇다고 말한다', async () => {
    setup();
    open();
    expect(await screen.findByText('아직 간 곳이 없다')).toBeTruthy();
  });

  it('기다리는 곳을 못 받으면 없다고 하지 않는다 — 까닭 자리와 다시 시도가 선다', async () => {
    const inboxTodayOpen = vi.fn().mockRejectedValueOnce(new Error('x')).mockResolvedValue({ items: [], truncated: false, counts: null, seenAt: null });
    setup({ inboxTodayOpen: inboxTodayOpen as never });
    open();
    expect((await screen.findByRole('alert')).textContent).toContain('불러오지 못했다');
    expect(screen.queryByText('아직 간 곳이 없다')).toBeNull();
    fireEvent.click(screen.getByTestId('search-retry'));
    expect(await screen.findByText('아직 간 곳이 없다')).toBeTruthy();
  });

  it('⌘Enter 는 새 창으로 연다 — 지금 창의 채널은 안 바뀐다', async () => {
    recentPlacesStorage.push(SCOPE, { c: 'c2' });
    const { controller } = setup();
    const popOut = vi.spyOn(windowActions, 'popOutChannel').mockReturnValue(undefined as never);
    const openChannel = vi.spyOn(controller, 'openChannel');
    open();
    await screen.findByTestId('search-recent-c2');
    fireEvent.keyDown(document, { key: 'Enter', metaKey: true });
    expect(popOut.mock.calls[0]?.[0]).toBe('c2');
    expect(openChannel).not.toHaveBeenCalled();
  });
});
