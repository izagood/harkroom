// #329 회귀선(데스크탑) — 시스템 메시지가 `meta.accountId` 로 **지금의** handle 을 찾아
// 본문에 채운다.
//
// 서버 쪽 회귀선은 `server/test/memberSystemMessage.test.ts` 에 있다(본문에 이름이 없다,
// meta 에 대상이 실린다, 멘션 알림이 없다, 감사 detail 이 새지 않는다).
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent } from '@testing-library/react';
import { SYSTEM_ACCOUNT_PLACEHOLDER, type ChannelPrefRow, type SavedMessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { Controller, setController } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { DEFAULT_PREFS } from '../src/lib/prefs';
import { MessageItem } from '../src/components/MessageItem';
import { ChannelPane } from '../src/components/ChannelPane';
import { SavedMessages } from '../src/components/SavedMessages';
import { SavedListProvider } from '../src/state/savedList';
import { acc, accountsResult, chan, fakeApi, fakeWsFactory, msg, pin, scheduledApiStub } from './helpers/fakeApi';

const TARGET_ID = '33333333-3333-4333-8333-333333333333';
const ADDED = `${SYSTEM_ACCOUNT_PLACEHOLDER}님이 채널에 추가되었습니다.`;
const LEFT = `${SYSTEM_ACCOUNT_PLACEHOLDER}님이 채널에서 나갔습니다.`;
const REMOVED = `${SYSTEM_ACCOUNT_PLACEHOLDER}님이 채널에서 제거되었습니다.`;

/** 작성자는 언제나 admin 이다 — 초대·내보내기를 **한 사람**이 시스템 메시지의 작성자다. */
function seed(targetHandle: string | null): void {
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'admin'),
    accounts: targetHandle
      ? { u1: acc('u1', 'admin'), [TARGET_ID]: acc(TARGET_ID, targetHandle) }
      : { u1: acc('u1', 'admin') },
  });
}

function show(body: string, accountId: string | null): void {
  render(<MessageItem message={msg('sys1', 'c1', 1, body, 'u1', {
    kind: 'system',
    meta: accountId ? { accountId } : {},
  })} />);
}

beforeEach(() => seed('targetuser'));
afterEach(() => cleanup());

describe('#329 시스템 메시지가 현재 handle 로 그려진다', () => {
  it('1. 자리표시자가 대상의 현재 handle 로 채워진다 — 자리표시자는 화면에 남지 않는다', () => {
    show(ADDED, TARGET_ID);

    expect(screen.getByText('targetuser님이 채널에 추가되었습니다.')).toBeTruthy();
    // 자리표시자가 그대로 나오면 사람은 `{account}` 라는 글자를 읽게 된다.
    expect(screen.queryByText(new RegExp(SYSTEM_ACCOUNT_PLACEHOLDER.replace(/[{}]/g, '\\$&')))).toBeNull();
  });

  it('2. handle 을 바꾸면 **같은 메시지**가 새 이름으로 그려진다', () => {
    show(ADDED, TARGET_ID);
    expect(screen.getByText('targetuser님이 채널에 추가되었습니다.')).toBeTruthy();

    cleanup();
    // 메시지 행은 손대지 않는다 — 바뀐 것은 스토어의 handle 뿐이다. 그것이 이 이슈다:
    // 본문을 다시 쓰지 않고도 과거 메시지가 새 이름을 말해야 한다.
    seed('newtarget');
    show(ADDED, TARGET_ID);

    expect(screen.getByText('newtarget님이 채널에 추가되었습니다.')).toBeTruthy();
    expect(screen.queryByText(/targetuser/)).toBeNull();
  });

  it('3. 기록 줄은 이름줄이 없다 — author(admin)도 대상도 그 자리를 갖지 않는다', () => {
    // 시스템 줄의 author 는 그 줄을 일으킨 계정일 뿐 말한 사람이 아니다(시스템 줄 C안, 2026-10-24).
    // 예전엔 이름줄에 admin 을 그려 admin 의 말처럼 보였다 — 이제 이름줄·얼굴을 아예 그리지 않는다.
    show(REMOVED, TARGET_ID);

    expect(screen.queryByTestId('author-name')).toBeNull();
    expect(screen.getByTestId('author-gutter').getAttribute('data-system')).toBe('record');
    // 대상의 이름은 **본문에만** 있다.
    expect(screen.getByText('targetuser님이 채널에서 제거되었습니다.')).toBeTruthy();
  });

  it('4. 나감과 내보냄의 문구가 화면에서도 다르다', () => {
    show(LEFT, TARGET_ID);
    expect(screen.getByText('targetuser님이 채널에서 나갔습니다.')).toBeTruthy();
    expect(screen.queryByText(/제거되었습니다/)).toBeNull();

    cleanup();
    seed('targetuser');
    show(REMOVED, TARGET_ID);
    expect(screen.getByText('targetuser님이 채널에서 제거되었습니다.')).toBeTruthy();
    expect(screen.queryByText(/나갔습니다/)).toBeNull();
  });

  it('5. meta.accountId 가 없는 옛 메시지는 본문이 그대로 나온다 (#322 가 이미 만든 것)', () => {
    // `#322` 는 본문에 handle 을 박아 넣었고 meta 에 아무것도 싣지 않았다. 그 메시지를
    // 다시 쓰지 않는 것이 이 이슈의 결정이므로, 화면은 그것을 있는 그대로 그려야 한다.
    show('olduser님이 채널에 추가되었습니다.', null);

    expect(screen.getByText('olduser님이 채널에 추가되었습니다.')).toBeTruthy();
    // 옛 줄도 kind 로 갈린다 — admin 이름으로 그리지 않는다.
    expect(screen.queryByTestId('author-name')).toBeNull();
  });

  it('6. 대상 계정을 스토어가 모르면 라벨로 대신한다 — 자리표시자가 새지 않는다', () => {
    // 계정 목록이 아직 안 왔거나 계정이 사라진 경우다. `<@id>` 를 그대로 그리지 않는
    // `#271` 의 결정과 같은 이유로, 사람에게 아무 뜻 없는 글자를 남기지 않는다.
    seed(null);
    show(ADDED, TARGET_ID);

    expect(screen.getByText('알 수 없음님이 채널에 추가되었습니다.')).toBeTruthy();
  });

  it('7. 채워진 이름은 멘션으로 칠해지지 않는다 — 알림이 간 것처럼 보이면 안 된다', () => {
    // 시스템 메시지는 부르지 않는다(#322). `@` 를 붙여 채우면 `splitMentions` 가 그것을
    // 멘션으로 칠하고, 화면은 알림이 갔다고 말하게 된다.
    const { container } = render(<MessageItem message={msg('sys1', 'c1', 1, ADDED, 'u1', {
      kind: 'system', meta: { accountId: TARGET_ID },
    })} />);

    // `MessageBody` 가 멘션 조각에만 붙이는 표식이다(`data-testid="mention-<handle>"`).
    expect(container.querySelector('[data-testid="mention-targetuser"]')).toBeNull();
    expect(screen.queryByText(/@targetuser/)).toBeNull();
  });

  /**
   * 배선. 메시지 행만 고치면 본문을 보여 주는 **다른 자리**에 자리표시자가 그대로 남는다 —
   * 이 브랜치의 초판이 실제로 그랬다(담아 둔 목록·고정 미리보기·OS 알림 셋). 그래서
   * 진짜 컴포넌트를 띄워 본다. `displayBody` 를 부르는 단위 테스트로는 이 결함이 안 보인다.
   */
  it('8. 고정 미리보기도 현재 handle 로 그린다 — 자리표시자가 목록에 남지 않는다', () => {
    setController({
      send: vi.fn(async () => undefined),
      openThread: vi.fn(async () => undefined),
      openMessage: vi.fn(async () => undefined),
      editMessage: vi.fn(async () => undefined),
      deleteMessage: vi.fn(async () => undefined),
      loadOlder: vi.fn(async () => undefined),
      pinMessage: vi.fn(async () => undefined),
      unpinMessage: vi.fn(async () => undefined),
      api: scheduledApiStub(),
    } as unknown as Controller);

    const system = msg('sys1', 'c1', 1, ADDED, 'u1', { kind: 'system', meta: { accountId: TARGET_ID } });
    useAppStore.getState().set({
      channels: [chan('c1', 'general')],
      activeChannelId: 'c1',
      messages: { c1: [system] },
      pins: { c1: [pin('sys1', 'c1', 'u1', system)] },
    });

    render(<ChannelPane />);
    fireEvent.click(screen.getByRole('button', { name: /1 pinned/ }));

    expect(screen.getByRole('button', { name: /targetuser님이 채널에 추가되었습니다/ })).toBeTruthy();
    expect(screen.queryByText(new RegExp(SYSTEM_ACCOUNT_PLACEHOLDER.replace(/[{}]/g, '\\$&')))).toBeNull();
  });

  it('9. 담아 둔 목록도 현재 handle 로 그린다', async () => {
    const system = msg('sys1', 'c1', 1, ADDED, 'u1', { kind: 'system', meta: { accountId: TARGET_ID } });
    const saved: SavedMessageRow = {
      messageId: 'sys1', channelId: 'c1', state: 'open',
      createdAt: '2026-09-01T10:00:00.000Z', doneAt: null, deleted: false, message: system,
    };
    setController({
      loadSavedMessages: vi.fn(async () => [saved]),
      loadSavedSummary: vi.fn(async () => ({ openCount: 1, messageIds: ['sys1'] })),
      updateSavedMessageState: vi.fn(async () => undefined),
      openMessage: vi.fn(async () => undefined),
      api: scheduledApiStub(),
    } as unknown as Controller);
    useAppStore.getState().set({ channels: [chan('c1', 'general')] });

    render(<SavedListProvider active><SavedMessages /></SavedListProvider>);

    expect(await screen.findByText('targetuser님이 채널에 추가되었습니다.')).toBeTruthy();
    expect(screen.queryByText(new RegExp(SYSTEM_ACCOUNT_PLACEHOLDER.replace(/[{}]/g, '\\$&')))).toBeNull();
  });

  it("10. OS 알림 본문도 현재 handle 로 그린다 ('all' 채널의 시스템 메시지)", async () => {
    // 알림 수준이 'all' 인 채널이면 평범한 새 메시지가 그대로 알림이 된다 — 시스템 메시지도
    // 그 경로를 탄다(`announceNewMessage`). 자리표시자가 그대로 실리면 OS 알림 창에만
    // `{account}` 가 뜬다.
    vi.spyOn(document, 'hasFocus').mockReturnValue(false);
    usePrefsStore.setState({ notifications: { ...DEFAULT_PREFS.notifications } });
    const sent: { title: string; body: string }[] = [];
    const api = fakeApi({
      channels: vi.fn(async () => [chan('c1', 'general')]),
      accounts: vi.fn(async () => accountsResult([acc('u1', 'admin'), acc(TARGET_ID, 'targetuser')])),
      channelPrefs: vi.fn(async (): Promise<ChannelPrefRow[]> => [{
        accountId: TARGET_ID, channelId: 'c1', mutedAt: null, starredAt: null, hiddenAt: null,
        notifyLevel: 'all', section: null, sortOrder: null,
      }]),
    });
    const { makeWs, callbacks } = fakeWsFactory();
    const c = new Controller(api, makeWs, {
      notify: vi.fn(async (n: { title: string; body: string }) => { sent.push(n); }),
    });
    await c.start();
    // 선호 읽기는 기동이 기다리지 않는 갈래다(`swallow`) — 'all' 수준이 스토어에 선 뒤에 이벤트를 넣는다.
    await vi.waitFor(() => expect(useAppStore.getState().channelPrefs.c1?.notifyLevel).toBe('all'));
    // 작성자는 admin 이고 나는 다른 사람이어야 알림이 나간다 — 내 발화는 알리지 않는다.
    useAppStore.getState().set({ me: acc(TARGET_ID, 'targetuser') });

    callbacks.current!.onEvent({
      type: 'message.created',
      message: msg('sys1', 'c1', 1, ADDED, 'u1', { kind: 'system', meta: { accountId: TARGET_ID } }),
      audience: 'all',
    });

    await vi.waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]!.body).toBe('targetuser님이 채널에 추가되었습니다.');
  });
});
