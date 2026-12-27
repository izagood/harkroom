import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor } from '@testing-library/react';
import type { ScheduledMessageView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { Composer } from '../src/components/Composer';
import { ApiError } from '../src/lib/api';
import { acc } from './helpers/fakeApi';

const view = (id: string, extra: Partial<ScheduledMessageView> = {}): ScheduledMessageView => ({
  id, channelId: 'c1', authorId: 'u1', threadRootId: null, body: `본문 ${id}`,
  sendAt: new Date(Date.now() + 3600_000).toISOString(),
  createdAt: new Date().toISOString(),
  sentMessageId: null, failedReason: null, canceledAt: null, ...extra,
});

/** 컴포저가 실제로 부르는 세 표면만 세운다. 나머지는 이 화면이 건드리지 않는다. */
function mount(api: {
  scheduledMessages?: ReturnType<typeof vi.fn>;
  scheduleMessage?: ReturnType<typeof vi.fn>;
  cancelScheduledMessage?: ReturnType<typeof vi.fn>;
}, controller: Record<string, unknown> = {}) {
  const full = {
    scheduledMessages: vi.fn().mockResolvedValue([]),
    scheduleMessage: vi.fn().mockResolvedValue(view('s1')),
    cancelScheduledMessage: vi.fn().mockResolvedValue(undefined),
    ...api,
  };
  setController({
    typing: vi.fn(), upload: vi.fn(), api: full, ...controller,
  } as unknown as Controller);
  return full;
}

// **언어를 한국어로 고정한다.** 이 파일의 축들은 이 화면의 한국어 문구로 쓰여 있고,
// 그 문구가 지키는 것은 언어가 아니라 **그 언어로 표현된 규율**이다(`#619`·사이드바 PR 이
// 세운 방식과 같다). 영어가 원본이라 기본값이 영어이므로, 한국어를 재려면 한국어라고
// 말해야 한다. 두 언어로 다 뜨는지는 `i18n.test.tsx` 가 잰다.
beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u1', 'me'), accounts: { u1: acc('u1', 'me') } });
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

/** 예약은 보내기 옆 ⌄ 메뉴 안에 있다(입력창 개편 P2 — 지금까지는 왼쪽 🕐). */
const openLater = () => {
  fireEvent.click(screen.getByRole('button', { name: '보내기 옵션' }));
  fireEvent.click(screen.getByRole('menuitem', { name: '나중에 보내기' }));
};

describe('예약 발송 컴포저 (#222)', () => {
  it('시계 버튼 → 시각 입력 → 예약 요청이 나가고 컴포저가 빈다', async () => {
    const api = mount({});
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);

    const textbox = screen.getByRole('textbox') as HTMLTextAreaElement;
    fireEvent.change(textbox, { target: { value: '나중에 보낼 말' } });
    openLater();

    const at = screen.getByLabelText('보낼 때') as HTMLInputElement;
    // 열릴 때 **미래**로 채워져야 한다 — 지금으로 채우면 그대로 눌렀을 때 서버가 400 을 준다.
    expect(new Date(at.value).getTime()).toBeGreaterThan(Date.now());

    fireEvent.change(at, { target: { value: '2030-01-01T09:00' } });
    fireEvent.click(screen.getByRole('button', { name: '예약' }));

    await waitFor(() => expect(api.scheduleMessage).toHaveBeenCalled());
    const [channelId, body, sendAt] = api.scheduleMessage.mock.calls[0]!;
    expect(channelId).toBe('c1');
    expect(body).toBe('나중에 보낼 말');
    expect(new Date(sendAt as string).getFullYear()).toBe(2030);
    await waitFor(() => expect(textbox.value).toBe(''));
  });

  // 서버가 준 사유가 보여야 한다. 초판은 `ApiError` 를 `{ error: { message } }` 로 읽어
  // 무엇을 하든 늘 "예약에 실패했다"만 떴다 — 사람은 시각을 고칠 근거를 못 받는다.
  it('서버가 거절하면 그 사유가 보인다', async () => {
    mount({
      scheduleMessage: vi.fn().mockRejectedValue(
        new ApiError(400, 'send_at_in_past', 'send_at must be in the future'),
      ),
    });
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);

    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'x' } });
    openLater();
    fireEvent.click(screen.getByRole('button', { name: '예약' }));

    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('send_at must be in the future');
  });

  // 실패한 예약만 남아도 줄이 떠야 한다. 대기 건수로만 줄을 열면, 다 실패한 채널에서는
  // 줄 자체가 사라져 작성자가 자기 글이 안 나갔다는 것을 영영 모른다.
  it('대기가 없고 실패만 있어도 사유가 보인다', async () => {
    mount({
      scheduledMessages: vi.fn().mockResolvedValue([
        view('s9', { failedReason: 'channel_archived' }),
      ]),
    });
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);

    expect(await screen.findByText(/채널이 보관됐다|the channel is archived/)).toBeTruthy();
  });

  it('못 보낸 예약이 기다리는 예약보다 위에 선다 — 칸이 작아도 가려지지 않는다', async () => {
    mount({ scheduledMessages: vi.fn().mockResolvedValue([view('s1'), view('s9', { failedReason: 'channel_archived' })]) });
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);

    const failed = await screen.findByTestId('scheduled-fail-reason');
    expect(failed.compareDocumentPosition(screen.getByTestId('scheduled-when')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('취소 버튼이 취소를 부르고 목록을 다시 읽는다', async () => {
    const api = mount({
      scheduledMessages: vi.fn().mockResolvedValue([view('s2')]),
    });
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);

    expect((await screen.findByTestId('scheduled-list')).textContent).toContain('예약한 글 1개');
    fireEvent.click(await screen.findByRole('button', { name: '예약 취소' }));

    await waitFor(() => expect(api.cancelScheduledMessage).toHaveBeenCalledWith('s2'));
    await waitFor(() => expect(api.scheduledMessages).toHaveBeenCalledTimes(2));
  });

  // 조회 실패를 빈 배열로 삼키면 "예약이 하나도 없다"와 같은 화면이 된다.
  it('목록 조회가 실패하면 그 사실을 말한다', async () => {
    mount({
      scheduledMessages: vi.fn().mockRejectedValue(new ApiError(500, 'oops', '목록을 읽지 못했다')),
    });
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);

    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('목록을 읽지 못했다');
  });

  // 예약 표면은 `attachmentIds` 를 받지 않는다. 그런데도 예약하고 `pending` 을 비우면
  // 이미 업로드된 첨부가 어디에도 안 붙은 채 사라진다 — 사람은 첨부까지 예약됐다고
  // 믿는다. 거절하고 이유를 말하는지, 그리고 첨부가 컴포저에 **남는지** 본다.
  it('첨부가 붙어 있으면 예약하지 않고 이유를 말한다', async () => {
    const api = mount({}, {
      upload: vi.fn(async () => ({
        id: 'a1', filename: 'note.txt', contentType: 'text/plain', sizeBytes: 12,
      })),
    });
    const { container } = render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);

    const input = container.querySelector('input[type="file"]') as HTMLInputElement;
    fireEvent.change(input, { target: { files: [new File(['x'], 'note.txt', { type: 'text/plain' })] } });
    await screen.findByText(/note\.txt/);

    fireEvent.change(screen.getByRole('textbox'), { target: { value: '첨부와 함께' } });
    openLater();
    fireEvent.click(screen.getByRole('button', { name: '예약' }));

    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('파일이 붙은 글');
    expect(api.scheduleMessage).not.toHaveBeenCalled();
    // 첨부는 컴포저에 그대로 남는다 — 떼거나 지금 보내는 두 길이 다 열려 있어야 한다.
    expect(screen.getByText(/note\.txt/)).toBeTruthy();
  });

  // 채널이 없는 자리(단독 컴포저)에는 버튼을 그리지 않는다 — 눌러도 아무 일이 없는
  // 죽은 버튼이 되기 때문이다.
  it('channelId 가 없으면 시계 버튼이 없다', () => {
    setController({ typing: vi.fn(), upload: vi.fn() } as unknown as Controller);
    render(<Composer onSend={vi.fn()} scopeKey="c1" />);
    expect(screen.queryByRole('button', { name: '보내기 옵션' })).toBeNull();
    expect(screen.queryByRole('menuitem', { name: '나중에 보내기' })).toBeNull();
  });

  // (#398) min 제약이 있어 모달을 연 시점 이후만 고를 수 있어야 한다.
  it('입력에 min 속성이 있다', async () => {
    mount({});
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);

    fireEvent.change(screen.getByRole('textbox'), { target: { value: '예약 메시지' } });
    openLater();
    const at = screen.getByLabelText('보낼 때') as HTMLInputElement;

    expect(at.min).not.toBe('');
    expect(new Date(at.min).getTime()).toBeGreaterThan(0);
  });

  // (#398) 과거 시각은 브라우저가 직접 막거나, 예약 버튼이 동작하지 않아야 한다.
  it('과거 시각을 넣으면 예약 버튼이 동작하지 않는다', async () => {
    const api = mount({});
    render(<Composer onSend={vi.fn()} scopeKey="c1" channelId="c1" />);

    fireEvent.change(screen.getByRole('textbox'), { target: { value: '과거 예약' } });
    openLater();

    const at = screen.getByLabelText('보낼 때') as HTMLInputElement;
    const pastValue = new Date(Date.now() - 3600_000).toISOString().slice(0, 16);
    fireEvent.change(at, { target: { value: pastValue } });

    fireEvent.click(screen.getByRole('button', { name: '예약' }));

    await vi.waitFor(() => expect(api.scheduleMessage).not.toHaveBeenCalled());
  });
});
