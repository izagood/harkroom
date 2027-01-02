// Task 3 — 선택지 컴포넌트와 수신자 배지. 여기서 처음으로 경로가 관통한다.
//
// **이 파일이 지키는 것은 규칙 04다**: 강조는 `→ 나` 로 온 것에만 간다. 이 구별이 없으면
// 에이전트 셋이 도는 스레드는 상시 빨갛고, 빨강은 그 순간 신호이기를 멈춘다.
//
// 색 자체를 검사하지 않는다 — 클래스 문자열을 세면 스타일을 다듬는 순간 조용히 깨진다.
// 대신 `data-for-me` 로 **판정**을 고정하고, 누를 수 있는지(`disabled`)로 대접을 고정한다.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent } from '@testing-library/react';
import { ASK_TEXT_MAX_CHARS, ASK_TEXT_OPTION_ID, type AskMeta, type MessageRow } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { MessageItem } from '../src/components/MessageItem';
import { acc, msg } from './helpers/fakeApi';

const ME = 'u-me';
const FORGE = 'a-forge';

const askMeta = (over: Partial<AskMeta['ask']> = {}): Record<string, unknown> => {
  const ask: AskMeta['ask'] = {
    options: [
      { id: 'new', label: '새 마이그레이션 009', hint: '되돌리기 쉽다' },
      { id: 'edit', label: '008 을 고친다' },
    ],
    to: { kind: 'human' },
    ...over,
  };
  return { kind: 'ask', ask } as unknown as Record<string, unknown>;
};

const askMessage = (meta: Record<string, unknown>): MessageRow =>
  msg('m-ask', 'c1', 1, '008 이 이미 배포됐는지 내가 모른다', FORGE, { meta });

let answerAsk: ReturnType<typeof vi.fn>;
let closeAsk: ReturnType<typeof vi.fn>;
let holdAsk: ReturnType<typeof vi.fn>;

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  answerAsk = vi.fn().mockResolvedValue(undefined);
  closeAsk = vi.fn().mockResolvedValue(undefined);
  holdAsk = vi.fn().mockResolvedValue(null);
  setController({ answerAsk, closeAsk, holdAsk } as unknown as Controller);
  useAppStore.getState().set({
    me: acc(ME, 'alice'),
    accounts: {
      [ME]: acc(ME, 'alice'),
      [FORGE]: acc(FORGE, 'forge', 'agent'),
    },
  });
});
// **언어를 고정한다**(이 묶음의 문구가 사전을 지나면서 기본이 영어가 됐다). 이 파일이
// 재는 것은 언어가 아니라 **그 언어로 표현된 규율**이다 — 언어를 재는 자리는
// `i18n.test.tsx` 하나이고, 두 곳에서 재면 문구를 고칠 때 한쪽만 고쳐진다
// (`gallery.test.tsx`·`skillsSettings.test.tsx`·`agentGrid.test.tsx` 와 같은 규약).
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
});

describe('AskCard — 수신자에 따른 두 얼굴', () => {
  it('나에게 온 선택지는 고를 수 있고, 클릭이 곧 답이다', () => {
    render(<MessageItem message={askMessage(askMeta())} />);

    const card = screen.getByTestId('ask-card');
    expect(card.dataset.forMe).toBe('true');
    // 배지가 "무엇이 내 일인가"를 말한다.
    expect(screen.getByTestId('audience-badge').dataset.forMe).toBe('true');
    expect(screen.getByText('질문')).toBeTruthy();

    const option = screen.getByTestId('ask-option-new') as HTMLButtonElement;
    expect(option.disabled).toBe(false);
    // 판단 근거(hint)도 고르기 전에 읽혀야 한다.
    expect(screen.getByText('되돌리기 쉽다')).toBeTruthy();

    fireEvent.click(option);
    // 클릭 한 번이 답이다 — 사람이 다시 타이핑하지 않는다(규칙 05).
    expect(answerAsk).toHaveBeenCalledWith('m-ask', 'new', 'c1');
  });

  it('에이전트에게 간 선택지는 읽히되 누를 수 없다', () => {
    render(<MessageItem message={askMessage(askMeta({ to: { kind: 'account', accountId: FORGE } }))} />);

    const card = screen.getByTestId('ask-card');
    expect(card.dataset.forMe).toBe('false');
    // 누가 고르는지를 말한다 — 사람은 지켜만 본다.
    expect(screen.getByText('forge 가 고른다')).toBeTruthy();

    // **이 단언이 규칙 04의 실물이다**: 남의 선택은 진행을 막지만 나를 막지는 않는다.
    for (const id of ['new', 'edit']) {
      expect((screen.getByTestId(`ask-option-${id}`) as HTMLButtonElement).disabled).toBe(true);
    }
    fireEvent.click(screen.getByTestId('ask-option-new'));
    expect(answerAsk).not.toHaveBeenCalled();

    // 배지는 남에게 갔음을 말하되 강조를 받지 않는다.
    expect(screen.getByTestId('audience-badge').dataset.forMe).toBe('false');
  });

  it('이미 답한 선택지는 고른 것만 남기고 다시 누를 수 없다', () => {
    render(<MessageItem message={askMessage(askMeta({
      answeredWith: 'new', answeredBy: ME, answeredAt: '2026-09-06T00:00:00.000Z',
    }))} />);

    const card = screen.getByTestId('ask-card');
    expect(card.dataset.answered).toBe('true');
    expect(screen.getByText('정해졌다')).toBeTruthy();
    // **`이(가)` 가 사라졌다.** 옛 문구는 받침을 몰라 괄호로 둘 다 적었는데, 조사가
    // 번역기 안으로 들어가면서(`{name:이가}`) 이름을 보고 하나를 고른다 —
    // 영문 이름은 `alice 가`, 받침 있는 한글 이름은 `민준이` 가 된다.
    expect(screen.getByText('alice 가 골랐다')).toBeTruthy();

    // 고른 것만 남는다 — 안 고른 선택지를 계속 보이면 무엇으로 정해졌는지가 흐려진다.
    expect((screen.getByTestId('ask-option-new') as HTMLButtonElement).disabled).toBe(true);
    expect(screen.queryByTestId('ask-option-edit')).toBeNull();

    // 끝난 물음은 더 이상 아무도 기다리게 하지 않으므로 배지를 거둔다.
    expect(screen.queryByTestId('audience-badge')).toBeNull();

    fireEvent.click(screen.getByTestId('ask-option-new'));
    expect(answerAsk).not.toHaveBeenCalled();
  });
});

/**
 * **모르는 meta 는 평문으로 흘린다** — 이 계획 전 구간의 불변식이고, 구/신 버전 조합
 * (러너 × 서버 × 데스크탑)의 안전이 여기 달려 있다. 빈 상자는 "여기 뭔가 있다"는 거짓 신호다.
 */
describe('AskCard — 못 알아본 형식은 상자를 그리지 않는다', () => {
  it('meta 가 없거나 깨졌으면 카드도 배지도 없고 본문만 남는다', () => {
    for (const meta of [
      {},
      { kind: 'ask' },
      // 옵션이 하나면 선택이 아니다.
      { kind: 'ask', ask: { options: [{ id: 'a', label: 'A' }], to: { kind: 'human' } } },
      // 수신자를 못 읽으면 그리지 않는다 — '사람 아무나'로 넘기면 남의 물음이 강조된다.
      { kind: 'ask', ask: { options: [{ id: 'a', label: 'A' }, { id: 'b', label: 'B' }] } },
    ] as Record<string, unknown>[]) {
      cleanup();
      render(<MessageItem message={askMessage(meta)} />);
      expect(screen.queryByTestId('ask-card')).toBeNull();
      expect(screen.queryByTestId('audience-badge')).toBeNull();
      // 본문은 그대로 읽힌다 — 사라지지 않는다.
      expect(screen.getByText(/008 이 이미 배포됐는지/)).toBeTruthy();
    }
  });
});


/**
 * **답하지 않는 길**(2026-09-09). 이것이 없으면 그 작업을 그만두기로 한 사람에게 남는
 * 수단이 물음을 **지우는 것**뿐이었고, 지우면 무엇을 물었는지까지 사라졌다.
 *
 * 이 묶음이 지키는 것은 셋이다: 그 길이 **내 차례일 때만** 열린다 · 누르면 닫기가 간다 ·
 * 닫힌 카드는 **정해진 것처럼 보이지 않는다**(고른 것이 없으므로 선택지를 접는다).
 */
describe('AskCard — 답하지 않기', () => {
  it('특정 계정 앞으로 온 물음에는 답하지 않는 길이 있다(보류할 수 없는 카드)', () => {
    render(<MessageItem message={askMessage(askMeta({ to: { kind: 'account', accountId: ME } }))} />);
    const decline = screen.getByTestId('ask-decline');
    expect(screen.queryByTestId('card-hold')).toBeNull();
    fireEvent.click(decline);
    expect(closeAsk).toHaveBeenCalledWith('m-ask', 'c1');
    // 답이 간 것은 아니다 — 이 둘은 다른 끝이다.
    expect(answerAsk).not.toHaveBeenCalled();
  });

  // s406: 사람 앞 보통 카드는 「답하지 않기」 자리에 「지금은 안 고름(보류)」 줄이 선다.
  it('사람 앞 카드는 답하지 않기 대신 보류 줄이 서고, 누르면 보류가 간다', async () => {
    render(<MessageItem message={askMessage(askMeta())} />);
    expect(screen.queryByTestId('ask-decline')).toBeNull();
    expect(screen.getByTestId('card-hold').textContent).toContain('지금은 안 고름(보류)');
    expect(screen.getByTestId('card-hold').textContent).toContain('카드는 남고 나중에 고를 수 있다');
    fireEvent.click(screen.getByTestId('card-hold-button'));
    expect(holdAsk).toHaveBeenCalledWith('m-ask', 'c1');
    expect(closeAsk).not.toHaveBeenCalled();
    await screen.findByTestId('card-hold-button');
  });

  it('보류로 닫힌 카드는 「보류함」으로 말하고, 그래도 고르기로 다시 고른다 — 보류 줄은 다시 서지 않는다', () => {
    render(<MessageItem message={askMessage(askMeta({ closedAt: '2026-12-05T12:58:00Z', closedBy: ME, closedReason: 'held' }))} />);
    expect(screen.getByTestId('ask-card').textContent).toContain('보류함');
    expect(screen.getByTestId('ask-card').textContent).not.toContain('답 없이');
    expect(screen.queryByTestId('card-hold')).toBeNull();
    fireEvent.click(screen.getByTestId('ask-pick-anyway'));
    expect(screen.queryByTestId('card-hold')).toBeNull();
    expect(screen.queryByTestId('ask-decline')).toBeNull();
    fireEvent.click(screen.getByText('008 을 고친다'));
    expect(answerAsk).toHaveBeenCalledWith('m-ask', 'edit', 'c1');
  });

  it('남에게 간 물음에는 그 길이 없다 — 남의 차례를 내가 끝내지 않는다', () => {
    render(<MessageItem message={askMessage(askMeta({ to: { kind: 'account', accountId: FORGE } }))} />);
    expect(screen.queryByTestId('ask-decline')).toBeNull();
  });

  it('닫힌 물음은 선택지를 접고, 정해졌다고 말하지 않는다', () => {
    render(<MessageItem message={askMessage(askMeta({ closedAt: new Date().toISOString(), closedBy: ME, closedReason: 'declined' }))} />);
    const card = screen.getByTestId('ask-card');
    expect(card.dataset.closed).toBe('true');
    // 고른 것이 없으므로 남길 선택지가 없다 — 남겨 두면 아직 고를 수 있는 것처럼 보인다.
    expect(screen.queryByTestId('ask-option-new')).toBeNull();
    expect(screen.getByText('답 없이 닫혔다')).toBeTruthy();
    expect(screen.queryByText('정해졌다')).toBeNull();
    // 다시 닫을 길도 없다 — 그만두기로 한 것을 되돌리는 것은 새 물음이다.
    expect(screen.queryByTestId('ask-decline')).toBeNull();
  });

  it('이미 답이 있으면 닫는 길이 없다', () => {
    render(<MessageItem message={askMessage(askMeta({ answeredWith: 'new', answeredBy: ME }))} />);
    expect(screen.queryByTestId('ask-decline')).toBeNull();
    expect(screen.getByText('정해졌다')).toBeTruthy();
  });
});

/**
 * 글로 답한 카드(A′, 2026-10-09). 사람이 카드를 누르지 않고 같은 스레드에 글을 쓰면 서버가
 * `closedReason: 'replied'` 로 닫는다. 카드는 강조를 거두고 그 글을 한 줄 인용하며, 「그래도
 * 고르기」로 늦게 고를 수 있다.
 */
describe('AskCard — 글로 답함 · 새 질문으로 바뀜', () => {
  const REPLY = 'm-reply';
  const replied = () => askMeta({
    closedAt: new Date().toISOString(), closedBy: ME, closedReason: 'replied', replyMessageId: REPLY,
  });

  it('글로 답한 카드는 강조 없이 접히고 그 글을 인용한다', () => {
    useAppStore.getState().set({
      messages: { c1: [msg(REPLY, 'c1', 2, `<@${'0'.repeat(8)}-0000-0000-0000-${'0'.repeat(12)}> 셋 다 말고, 폭은 720으로 고정해 줘\n둘째 줄`, ME, { threadRootId: 'm-ask' })] },
    });
    render(<MessageItem message={askMessage(replied())} />);
    const card = screen.getByTestId('ask-card');
    expect(card.dataset.closedReason).toBe('replied');
    expect(screen.getByText('글로 답했다')).toBeTruthy();
    expect(screen.queryByText('답 없이 닫혔다')).toBeNull();
    expect(screen.getByTestId('ask-reply-quote').textContent).toBe('셋 다 말고, 폭은 720으로 고정해 줘');
    expect(screen.queryByTestId('ask-option-new')).toBeNull();
    expect(screen.queryByTestId('ask-decline')).toBeNull();
  });

  it('인용은 같은 스레드의 지워지지 않은 글만 — 아니면 인용 줄이 빠진다', () => {
    useAppStore.getState().set({
      messages: { c1: [msg(REPLY, 'c1', 2, '다른 스레드의 글', ME, { threadRootId: 'm-other' })] },
    });
    render(<MessageItem message={askMessage(replied())} />);
    expect(screen.getByText('글로 답했다')).toBeTruthy();
    expect(screen.queryByTestId('ask-reply-quote')).toBeNull();
    cleanup();
    useAppStore.getState().set({
      messages: { c1: [msg(REPLY, 'c1', 2, '지운 글', ME, { threadRootId: 'm-ask', deletedAt: new Date().toISOString() })] },
    });
    render(<MessageItem message={askMessage(replied())} />);
    expect(screen.queryByTestId('ask-reply-quote')).toBeNull();
  });

  it('「그래도 고르기」를 펼치면 늦게 고를 수 있다', () => {
    render(<MessageItem message={askMessage(replied())} />);
    expect(screen.getByTestId('ask-pick-anyway').className.split(/\s+/)).toContain('text-fg-muted');
    fireEvent.click(screen.getByTestId('ask-pick-anyway'));
    const option = screen.getByTestId('ask-option-edit') as HTMLButtonElement;
    expect(option.disabled).toBe(false);
    fireEvent.click(option);
    expect(answerAsk).toHaveBeenCalledWith('m-ask', 'edit', 'c1');
    // 차례는 이미 넘어갔다 — 펼쳐도 내 차례 강조는 돌아오지 않는다.
    expect(screen.queryByTestId('ask-decline')).toBeNull();
  });

  it('남에게 간 카드는 글로 닫혀도 「그래도 고르기」가 없다', () => {
    render(<MessageItem message={askMessage(askMeta({
      to: { kind: 'account', accountId: FORGE },
      closedAt: new Date().toISOString(), closedBy: FORGE, closedReason: 'replied',
    }))} />);
    expect(screen.queryByTestId('ask-pick-anyway')).toBeNull();
  });

  it('새 카드로 대신된 카드는 「새 질문으로 바뀜」 한 줄이다', () => {
    render(<MessageItem message={askMessage(askMeta({
      prompt: '설정 화면 폭', closedAt: new Date().toISOString(), closedBy: FORGE,
      closedReason: 'superseded', supersededBy: 'm-new',
    }))} />);
    expect(screen.getByTestId('ask-card').dataset.closedReason).toBe('superseded');
    expect(screen.getByText('새 질문으로 바뀜')).toBeTruthy();
    expect(screen.queryByText('설정 화면 폭')).toBeNull();
    expect(screen.queryByTestId('ask-option-new')).toBeNull();
    expect(screen.queryByTestId('ask-pick-anyway')).toBeNull();
  });
});

// 스레드 65f3b26e(10-19): 시한이 지난 권한 요청 카드가 열린 채 [승인] 을 보였고, 누르면 409 만 돌아왔다.
describe('AskCard — 권한 요청 만료', () => {
  const optionLocked = (id: string) => {
    const b = screen.queryByTestId(`ask-option-${id}`) as HTMLButtonElement | null;
    return b === null || b.disabled;
  };

  it('서버가 만료로 닫은 카드는 「만료됨」 이고 누를 수 없다', () => {
    render(<MessageItem message={askMessage({
      ...askMeta({ closedAt: new Date().toISOString(), closedReason: 'expired' }),
      permissionRequest: { status: 'expired', expiresAt: new Date(Date.now() - 60_000).toISOString() },
    })} />);
    const card = screen.getByTestId('ask-card');
    expect(card.dataset.closedReason).toBe('expired');
    expect(screen.getByText('만료됨')).toBeTruthy();
    expect(screen.getByText('에이전트가 다시 청해야 한다')).toBeTruthy();
    expect(optionLocked('new')).toBe(true);
  });

  // s216 N14g: 기기 시계로 만료를 계산하지 않는다 — 서버가 닫을 때까지(1분 sweep) 열린 채다. 시계가 앞선 기기에서 먼저 닫히던 것.
  it('시한이 지나도 서버가 닫기 전이면 열린 채다(기기 시계로 계산하지 않는다)', () => {
    render(<MessageItem message={askMessage({
      ...askMeta(),
      permissionRequest: { status: 'pending', expiresAt: new Date(Date.now() - 60_000).toISOString() },
    })} />);
    expect(screen.getByTestId('ask-card').dataset.closed).toBe('false');
  });

  it('권한 요청 사본이 서버에서 만료면 선택 카드 사본이 열려 있어도 만료로 그린다', () => {
    render(<MessageItem message={askMessage({
      ...askMeta(),
      permissionRequest: { status: 'expired', expiresAt: new Date(Date.now() + 60_000).toISOString() },
    })} />);
    expect(screen.getByTestId('ask-card').dataset.closedReason).toBe('expired');
    expect(optionLocked('new')).toBe(true);
    expect(optionLocked('edit')).toBe(true);
  });

  // s217 N14h: 「대체됨」은 만료와 다른 끝이다 — 만료로 그리지 않는다.
  it('권한 요청 사본이 대체됨이면 만료가 아니라 「새 질문으로 바뀜」이다', () => {
    render(<MessageItem message={askMessage({
      ...askMeta(),
      permissionRequest: { status: 'superseded', expiresAt: new Date(Date.now() - 60_000).toISOString() },
    })} />);
    expect(screen.getByTestId('ask-card').dataset.closedReason).toBe('superseded');
    expect(screen.queryByText('만료됨')).toBeNull();
    expect(optionLocked('new')).toBe(true);
  });

  it('시한 안의 권한 카드는 그대로 누를 수 있다', () => {
    render(<MessageItem message={askMessage({
      ...askMeta(),
      permissionRequest: { status: 'pending', expiresAt: new Date(Date.now() + 60_000).toISOString() },
    })} />);
    expect(screen.getByTestId('ask-card').dataset.closed).toBe('false');
  });
});

describe('AskCard — 직접 쓴 답', () => {
  it('열린 내 카드에서 쓰고 Enter 로 보내면 그 카드의 답으로 간다(앞뒤 공백은 뺀다)', async () => {
    const answerAskText = vi.fn().mockResolvedValue(null);
    setController({ answerAsk, closeAsk, answerAskText } as unknown as Controller);
    render(<MessageItem message={askMessage(askMeta())} />);
    const input = screen.getByTestId('ask-write-input');
    expect((screen.getByTestId('ask-write-send') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(input, { target: { value: '  다른 길로 가자 ' } });
    fireEvent.keyDown(input, { key: 'Enter', shiftKey: true });
    expect(answerAskText).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: 'Enter', isComposing: true });
    expect(answerAskText).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(answerAskText).toHaveBeenCalledWith('m-ask', '다른 길로 가자', 'c1');
    expect(answerAsk).not.toHaveBeenCalled();
    await screen.findByTestId('ask-write-send');
  });

  it('보내지 못하면 글을 지우지 않고 그렇게 말한다', async () => {
    const answerAskText = vi.fn().mockResolvedValue({ status: 500, code: 'failed', message: 'x' });
    setController({ answerAsk, closeAsk, answerAskText } as unknown as Controller);
    render(<MessageItem message={askMessage(askMeta())} />);
    const input = screen.getByTestId('ask-write-input') as HTMLTextAreaElement;
    fireEvent.change(input, { target: { value: '답' } });
    fireEvent.click(screen.getByTestId('ask-write-send'));
    await screen.findByTestId('ask-write-failed');
    expect(input.value).toBe('답');
  });

  it('상한을 넘으면 못 보내고 글자 수를 보여 준다', () => {
    render(<MessageItem message={askMessage(askMeta())} />);
    fireEvent.change(screen.getByTestId('ask-write-input'), { target: { value: 'x'.repeat(ASK_TEXT_MAX_CHARS + 1) } });
    expect((screen.getByTestId('ask-write-send') as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId('ask-write-count').textContent).toContain(String(ASK_TEXT_MAX_CHARS + 1));
  });

  it('남에게 간 카드·서버가 세운 백스톱 카드에는 입력칸이 없다', () => {
    const { unmount } = render(<MessageItem message={askMessage(askMeta({ to: { kind: 'account', accountId: FORGE } }))} />);
    expect(screen.queryByTestId('ask-write-input')).toBeNull();
    unmount();
    render(<MessageItem message={askMessage({ ...askMeta(), chainBackstop: {} })} />);
    expect(screen.getByTestId('ask-card')).toBeTruthy();
    expect(screen.queryByTestId('ask-write-input')).toBeNull();
  });

  it('꺼진 기기를 기다리는 일의 물음에는 입력칸도 「답하지 않기」도 없다 — 서버가 둘 다 받지 않는다', () => {
    const to = { kind: 'account' as const, accountId: ME };
    const { unmount } = render(<MessageItem message={askMessage(askMeta({ to }))} />);
    expect(screen.getByTestId('ask-decline')).toBeTruthy();
    unmount();
    render(<MessageItem message={askMessage({ ...askMeta({ to }), deviceWaitCard: {} })} />);
    expect(screen.getByTestId('ask-card')).toBeTruthy();
    expect(screen.queryByTestId('ask-write-input')).toBeNull();
    expect(screen.queryByTestId('ask-decline')).toBeNull();
  });

  it('목적 확인 멈춤 카드(표지 loopStall)는 선택지 id 로 사전 문구를 쓰고, 모르는 id 는 서버 글자 그대로다', () => {
    const options = [{ id: 'continue', label: '계속' }, { id: 'close', label: '목적 닫기' }, { id: 'later', label: '서버 글자' }];
    render(<MessageItem message={askMessage({ ...askMeta({ options, prompt: '서버 물음' }), loopStall: { workId: 'w', round: 7, idle: 3 } })} />);
    expect(screen.getByTestId('ask-option-continue').textContent).toBe('계속 — 다시 부르기');
    expect(screen.getByTestId('ask-option-close').textContent).toContain('담당을 깨우지 않고');
    expect(screen.getByTestId('ask-option-later').textContent).toBe('서버 글자');
    expect(screen.queryByText('서버 물음')).toBeNull();
    expect(screen.getByTestId('system-i18n-line').textContent).toContain('3번 확인했지만');
  });

  it('멈춤 카드는 서버 본문의 목적 글 링크를 앱 안 링크로 되살린다 — 링크가 없거나 꼴이 틀리면 안 그린다', () => {
    const goal = '22222222-2222-4222-8222-222222222222';
    const stall = (body: string) => ({ ...msg('m-ask', 'c1', 1, body, FORGE, { meta: { ...askMeta({ options: [{ id: 'continue', label: '계속' }, { id: 'close', label: '목적 닫기' }] }), loopStall: { workId: 'w', round: 7, idle: 3 } } }) });
    const { unmount } = render(<MessageItem message={stall(`harkroom://message/${goal} 「배포 확인」 목적을 3번 확인했지만`)} />);
    const link = screen.getByTestId('ask-loop-stall-goal');
    expect(link.getAttribute('href')).toBe(`harkroom://message/${goal}`);
    expect(link.textContent).toBe('목적 글 보기');
    expect(screen.getByTestId('ask-option-close').textContent).toContain('이 목적의 작업');
    unmount();
    render(<MessageItem message={stall('harkroom://message/x 링크 꼴이 아님')} />);
    expect(screen.queryByTestId('ask-loop-stall-goal')).toBeNull();
  });

  it('막힘 카드(표지 stuckCard)는 앱 문구로 막힌 곳·한도·작업 스레드를 말하고, 서버가 닫았으면 까닭을 말한다', () => {
    const thread = '44444444-4444-4444-8444-444444444444';
    const options = [{ id: 'wait', label: 'w' }, { id: 'detour', label: 'd' }, { id: 'stop', label: 's' }];
    const mark = { stage: 'checks', minutes: 31, again: false, pr: { repo: 'o/r', number: 7 }, threadId: thread, quota: true };
    const to = { kind: 'account' as const, accountId: ME };
    const { unmount } = render(<MessageItem message={askMessage({ ...askMeta({ options, to, prompt: '서버 물음' }), stuckCard: mark })} />);
    const line = screen.getByTestId('system-i18n-line').textContent;
    expect(line).toContain('31분째 막혀');
    expect(line).toContain('PR 체크 실패 · o/r#7');
    expect(line).toContain('「돌아가는 방법 찾기」를 골라도');
    expect(screen.getByTestId('ask-option-wait').textContent).toContain('더 기다리기');
    expect(screen.getByTestId('ask-option-stop').textContent).toContain('멈추기');
    expect(screen.getByTestId('ask-stuck-thread').getAttribute('href')).toBe(`harkroom://message/${thread}`);
    unmount();
    render(<MessageItem message={askMessage({ ...askMeta({ options, to, closedAt: '2026-01-01T00:00:00Z', closedReason: 'expired' }), stuckCard: { ...mark, threadId: 'x', ended: 'resolved' } })} />);
    expect(screen.getByTestId('ask-card').textContent).toContain('막힌 곳이 풀림');
    const past = screen.getByTestId('system-i18n-line').textContent;
    expect(past).toContain('31분째 막혀 물었습니다');
    expect(past).not.toMatch(/⏳|돌아가는/);
    expect(screen.getByTestId('ask-card').textContent).not.toContain('다시 청해야');
    expect(screen.queryByTestId('ask-stuck-thread')).toBeNull();
  });

  it('막힘 카드는 받는 사람이 아니면 누가 고르는지만 말하고 단추·답 칸·강조가 없다', () => {
    const BOB = 'u-bob';
    useAppStore.getState().set({ accounts: { ...useAppStore.getState().accounts, [BOB]: acc(BOB, 'bob') } });
    const options = [{ id: 'wait', label: 'w' }, { id: 'detour', label: 'd' }];
    render(<MessageItem message={askMessage({ ...askMeta({ options, to: { kind: 'account', accountId: BOB } }), stuckCard: { stage: 'checks', minutes: 1500, pr: { repo: 'acme/app', number: 3612 } } })} />);
    const card = screen.getByTestId('ask-card');
    expect(card.dataset.forMe).toBe('false');
    expect(card.textContent).toContain('bob 가 고른다');
    expect(card.querySelectorAll('button, textarea')).toHaveLength(0);
    expect(screen.getByTestId('audience-badge').textContent).toBe('→ bob');
    // 천을 넘는 분·PR 번호도 읽는다.
    expect(screen.getByTestId('system-i18n-line').textContent).toContain('1일 1시간째');
    expect(screen.getByTestId('system-i18n-line').textContent).toContain('acme/app#3612');
  });

  it('거울에는 글이 없다 — 직접 답했다는 머리와 원본 카드 링크만 선다', () => {
    const root = '11111111-1111-4111-8111-111111111111';
    render(<MessageItem message={askMessage(askMeta({ answeredWith: ASK_TEXT_OPTION_ID, answeredBy: ME, mirrorOf: root }))} />);
    expect(screen.getByText(/alice.* 직접 답했다/)).toBeTruthy();
    expect(screen.getByTestId('ask-written-source').getAttribute('href')).toContain(root);
    expect(screen.queryByTestId('ask-written-answer')).toBeNull();
  });

  it('직접 쓴 답은 글 그대로 남고, 입력칸·선택지는 접힌다', () => {
    render(<MessageItem message={askMessage(askMeta({ answeredWith: ASK_TEXT_OPTION_ID, answeredBy: ME, answeredText: '<b>다른 길</b>\n이유' }))} />);
    expect(screen.getByTestId('ask-written-answer').textContent).toBe('<b>다른 길</b>\n이유');
    expect(screen.getByText(/alice.* 직접 답했다/)).toBeTruthy();
    expect(screen.queryByTestId('ask-write-input')).toBeNull();
    expect(screen.queryByTestId('ask-option-new')).toBeNull();
  });
});
