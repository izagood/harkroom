import { describe, it, expect, beforeEach, vi } from 'vitest';
import type { InboxEntry } from '@harkroom/shared';
import { useActiveStore as useAppStore, useCommunityRegistry } from '../src/state/communities';
import { Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { DEFAULT_PREFS } from '../src/lib/prefs';
import type { Notification } from '../src/lib/notify';
import { acc, accountsResult, chan, fakeApi, fakeWsFactory, msg } from './helpers/fakeApi';

const entry = (id: number, messageId: string, reason: InboxEntry['reason'] = 'mention'): InboxEntry =>
  ({ id, messageId, reason, readAt: null, channelId: 'c1' , authorId: 'u1', body: '', meta: {}, createdAt: '2024-01-01T00:00:00.000Z', threadRootId: null});

function fakeNotifier() {
  const sent: Notification[] = [];
  return { sent, notify: vi.fn(async (n: Notification) => { sent.push(n); }) };
}

/** 창이 포커스를 갖고 있는지 — 알림 여부를 가르는 조건이다. */
const setFocus = (focused: boolean) => {
  vi.spyOn(document, 'hasFocus').mockReturnValue(focused);
};

beforeEach(() => {
  useAppStore.getState().reset();
  usePrefsStore.setState({ notifications: { ...DEFAULT_PREFS.notifications } });
  vi.restoreAllMocks();
});

/** 시작 시점의 미읽음(backlog)과 그 뒤에 도착하는 미읽음을 나눠 준다 — 실제 흐름과 같다. */
async function started(
  notifier: ReturnType<typeof fakeNotifier>,
  arriving: InboxEntry[] = [],
  backlog: InboxEntry[] = [],
) {
  let calls = 0;
  const api = fakeApi({
    channels: vi.fn(async () => [chan('c1', 'general')]),
    accounts: vi.fn(async () => accountsResult([acc('u1', 'admin'), acc('u2', 'bot', 'agent')])),
    inboxUnread: vi.fn(async () => (++calls === 1 ? backlog : arriving)),
  });
  const { makeWs, callbacks } = fakeWsFactory();
  const c = new Controller(api, makeWs, notifier);
  await c.start();
  return { c, api, callbacks };
}

describe('mention notifications', () => {
  it('announces a new unread mention while the window is in the background', async () => {
    setFocus(false);
    const n = fakeNotifier();
    const { callbacks } = await started(n, [entry(1, 'm1')]);
    useAppStore.getState().upsertMessages('c1', [msg('m1', 'c1', 1, '이것 좀 봐줘', 'u2')]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await vi.waitFor(() => expect(n.sent).toHaveLength(1));

    expect(n.sent[0]!.title).toContain('bot');
    expect(n.sent[0]!.title).toContain('general');
    expect(n.sent[0]!.body).toBe('이것 좀 봐줘');
  });

  // 보고 있는 창에 알림을 띄우는 것은 방해다 — 배지가 이미 그 일을 한다.
  it('stays quiet while the window has focus', async () => {
    setFocus(true);
    const n = fakeNotifier();
    const { callbacks } = await started(n, [entry(1, 'm1')]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await new Promise((r) => setTimeout(r, 20));

    expect(n.sent).toHaveLength(0);
  });

  /**
   * 깨움(wake)은 **에이전트가 자기에게 건 것**이다(마이그레이션 040). 사람의 inbox 에는
   * 원래 오지 않지만, 사유 타입이 넓어진 지금 이 자리는 총체(total)여야 한다 — 빠뜨리면
   * `label[e.reason]` 이 undefined 가 되어 "undefined #ch" 같은 알림이 나간다.
   *
   * 알리지 않는 쪽을 고른 이유: 그 줄은 사람에게 온 말이 아니다. 화면에는 대기 줄로
   * 이미 보이고(WakeRow), 알림까지 울리면 남의 기다림이 내 밤을 깨운다.
   */
  it('깨움(wake) 항목은 알림을 만들지 않는다', async () => {
    setFocus(false);
    const n = fakeNotifier();
    const { callbacks } = await started(n, [entry(1, 'm1', 'wake')]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await new Promise((r) => setTimeout(r, 20));

    expect(n.sent).toHaveLength(0);
  });

  // 부름 재설계 P2 — 새 사유 이름(call_*)도 옛 위임 사유처럼 알림을 만들지 않는다("undefined #ch" 가 새지 않는다).
  it('새 부름 사유(call_*) 항목은 옛 위임 사유처럼 알림을 만들지 않는다', async () => {
    setFocus(false);
    const n = fakeNotifier();
    const { callbacks } = await started(n, [
      entry(1, 'm1', 'call_received'), entry(2, 'm2', 'call_done'),
      entry(3, 'm3', 'call_update'), entry(4, 'm4', 'call_followup'),
    ]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await new Promise((r) => setTimeout(r, 20));

    expect(n.sent).toHaveLength(0);
  });

  // 같은 항목이 여러 번 알려지면 알림이 쓸모없어진다.
  it('announces each inbox entry at most once', async () => {
    setFocus(false);
    const n = fakeNotifier();
    const { callbacks } = await started(n, [entry(1, 'm1')]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await vi.waitFor(() => expect(n.sent).toHaveLength(1));
    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await new Promise((r) => setTimeout(r, 20));

    expect(n.sent).toHaveLength(1);
  });

  // 앱을 열 때 쌓여 있던 미읽음은 이미 지난 일이다. 그 뒤 새 멘션 하나가 오면 그것만 알려야 하고,
  // 백로그까지 한꺼번에 터지면 알림이 소음이 된다.
  it('announces only what arrived after startup, not the backlog', async () => {
    setFocus(false);
    const n = fakeNotifier();
    const backlog = [entry(1, 'm1'), entry(2, 'm2')];
    const { callbacks } = await started(n, [...backlog, entry(3, 'm3')], backlog);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await vi.waitFor(() => expect(n.sent).toHaveLength(1));
    await new Promise((r) => setTimeout(r, 20));

    expect(n.sent).toHaveLength(1);
  });

  it('names the reason when the message body is not loaded', async () => {
    setFocus(false);
    const n = fakeNotifier();
    const { callbacks } = await started(n, [entry(1, 'unknown-msg', 'dm')]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await vi.waitFor(() => expect(n.sent).toHaveLength(1));

    expect(n.sent[0]!.body.length).toBeGreaterThan(0);
  });

  it('ignores inbox events for other accounts', async () => {
    setFocus(false);
    const n = fakeNotifier();
    const { callbacks } = await started(n, [entry(1, 'm1')]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'someone-else' });
    await new Promise((r) => setTimeout(r, 20));

    expect(n.sent).toHaveLength(0);
  });

  // 끈 동안 도착한 것을 '이미 지나간 것'으로 표시하지 않으면, 사용자가 알림을 켜는 순간
  // 그동안 쌓인 미읽음이 한꺼번에 터진다. 켜고 끄는 것이 폭탄의 뇌관이 되면 안 된다.
  it('stays silent while off, and does not replay the backlog when switched on', async () => {
    setFocus(false);
    usePrefsStore.getState().setNotifications({ enabled: false });
    const n = fakeNotifier();
    const arriving = [entry(1, 'm1')];
    const { callbacks } = await started(n, arriving);
    useAppStore.getState().upsertMessages('c1', [msg('m1', 'c1', 1, 'while off', 'u2')]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    // 조회 '호출 횟수'는 배리어가 못 된다 — 알림 판정은 refreshUnread().then(...) 안에서
    // 그 뒤에 돈다. 스토어 반영을 기다린 뒤 매크로태스크로 한 번 넘겨 그 then 까지 비운다.
    await vi.waitFor(() => expect(useAppStore.getState().unread).toHaveLength(1));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(n.sent).toHaveLength(0);

    usePrefsStore.getState().setNotifications({ enabled: true });
    arriving.push(entry(2, 'm2'));
    useAppStore.getState().upsertMessages('c1', [msg('m2', 'c1', 2, 'after', 'u2')]);
    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });

    await vi.waitFor(() => expect(n.sent).toHaveLength(1));
    expect(n.sent[0]!.body).toBe('after');
  });

  it('honours per-reason toggles', async () => {
    setFocus(false);
    usePrefsStore.getState().setNotifications({ dm: false });
    const n = fakeNotifier();
    const { callbacks } = await started(n, [entry(1, 'm1', 'dm'), entry(2, 'm2', 'mention')]);
    useAppStore.getState().upsertMessages('c1', [
      msg('m1', 'c1', 1, 'dm body', 'u2'),
      msg('m2', 'c1', 2, 'mention body', 'u2'),
    ]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await vi.waitFor(() => expect(n.sent).toHaveLength(1));
    expect(n.sent[0]!.body).toBe('mention body');
  });

  // 미리보기를 끄는 이유는 잠금화면에 대화 내용이 뜨는 것이다. 누가·어디서는 가릴 이유가 없다.
  it('omits the message body when previews are off, keeping the title', async () => {
    setFocus(false);
    usePrefsStore.getState().setNotifications({ showPreview: false });
    const n = fakeNotifier();
    const { callbacks } = await started(n, [entry(1, 'm1')]);
    useAppStore.getState().upsertMessages('c1', [msg('m1', 'c1', 1, 'secret text', 'u2')]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await vi.waitFor(() => expect(n.sent).toHaveLength(1));
    expect(n.sent[0]!.body).toBe('New mention');
    expect(n.sent[0]!.title).toContain('bot');
    expect(n.sent[0]!.title).toContain('general');
  });

  /**
   * #542: 알림을 눌렀을 때 갈 곳을 알림 자신이 들고 있어야 한다. 제목의 `#general` 은
   * 사람에게 읽히는 문자열이고, 거기서 채널을 되짚는 것은 같은 이름의 채널이 커뮤니티마다
   * 있는 순간 틀린다 — 그래서 id 를 싣는다.
   *
   * `messageId` 하나로 채널·스레드·강조가 다 따라온다(`controller.openMessage`). 커뮤니티는
   * 그 위에 따로 필요하다: 알림은 보고 있지 않은 커뮤니티에서도 오고, 메시지 id 만으로는
   * 어느 서버에 물어볼지 정할 수 없다.
   */
  it('목적지(커뮤니티·메시지 id)를 알림에 싣는다', async () => {
    setFocus(false);
    const n = fakeNotifier();
    const { callbacks } = await started(n, [entry(1, 'm1')]);
    useAppStore.getState().upsertMessages('c1', [msg('m1', 'c1', 1, '이것 좀 봐줘', 'u2')]);

    callbacks.current!.onEvent({ type: 'inbox.updated', accountId: 'u1' });
    await vi.waitFor(() => expect(n.sent).toHaveLength(1));

    expect(n.sent[0]!.target).toEqual({
      communityId: useCommunityRegistry.getState().activeId,
      messageId: 'm1',
    });
  });
});
