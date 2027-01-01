/** 승인 카드의 단추 — 서버가 준 「이 사람이 이 카드를 어디까지 정할 수 있나」(`decide-check` 의 `card`)만 따른다. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { AskCard } from '../src/components/AskCard';
import { CardUi } from '../src/components/CardUi';
import { REFUSED_LOCK_MS } from '../src/components/useCardDecision';
import { ApiError } from '../src/lib/api';
import { readDecideCard } from '../src/lib/cardDecide';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const OWNER = 'owner-1';
const ROOT = '11111111-2222-4333-8444-555555555555';
const WEEK = 'approve_exact_7d';
const limits = { approve_once: { uses: 1 } };

function command(options = ['approve_once', 'approve_turn', WEEK, 'deny'], over: Record<string, unknown> = {}): MessageRow {
  return {
    id: 'm1', seq: 1, channelId: 'c1', threadRootId: 't1', authorId: 'agent-1', body: '', kind: 'user', createdAt: '', editedAt: null, reactions: [], attachments: [],
    meta: {
      kind: 'ask', ask: { options: options.map((id) => ({ id, label: id })), to: { kind: 'human' } },
      permissionRequest: {
        requestId: 'r1', agentId: 'agent-1', ownerAccountId: OWNER, channelId: 'c1', kind: 'command', target: 'kubectl get pods', status: 'pending',
        line: { cap: 'command', scope: 'kubectl get pods', limits }, approval: { week: options.includes(WEEK) }, askerAccountId: 'me', ...over,
      },
    },
  } as unknown as MessageRow;
}
const reply = (card?: unknown, viewerCanDecide = true) => ({ viewerCanDecide, asOwner: false, decideScope: 'list', ownerAccountId: OWNER, ...(card === undefined ? {} : { card }) });
const week = { upTo: 'week', options: ['approve_once', 'approve_turn', WEEK, 'approve_mandate', 'approve_new_mandate', 'approve_work', 'deny'], why: null, stage: 3 };
const once = { upTo: 'once', options: ['approve_once', 'approve_turn', 'deny'], why: 'stage', stage: 2 };
const none = (why: string, stage: number | null) => ({ upTo: 'none', options: [], why, stage });
const LEVEL2 = '7일 허락 없음 — 책임자 @alice만 줄 수 있다 (너는 2단계)';

let decideCheck: ReturnType<typeof vi.fn>;
let answerAsk: ReturnType<typeof vi.fn>;
let rootRead: ReturnType<typeof vi.fn>;
beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  useActiveStore.getState().set({
    me: acc('me', 'carol'), serverVersion: { version: '9.9.9' } as never,
    accounts: { [OWNER]: acc(OWNER, 'alice'), me: acc('me', 'carol'), 'agent-1': acc('agent-1', 'helper', 'agent', false, { ownerAccountId: OWNER }) },
  });
  decideCheck = vi.fn(async () => reply(once));
  answerAsk = vi.fn(async () => null);
  rootRead = vi.fn(async () => { throw new Error('403'); });
  setController({ answerAsk, closeAsk: vi.fn(), api: { message: rootRead, decideCheck } } as unknown as Controller);
});
afterEach(() => { cleanup(); vi.useRealTimers(); });

const buttons = () => [...document.querySelectorAll('[data-testid^="ask-option-"]')].map((b) => b.getAttribute('data-testid')!.slice('ask-option-'.length));
const text = (id: string) => screen.getByTestId(id).textContent;

describe('세 단계', () => {
  it('3단계 — 단추가 다 있고 까닭 줄이 없다', async () => {
    decideCheck.mockResolvedValue(reply(week));
    render(<AskCard message={command()} />);
    await waitFor(() => expect(buttons()).toEqual(['approve_once', 'approve_turn', WEEK, 'deny']));
    expect(decideCheck).toHaveBeenCalledWith('agent-1', 'c1', 'r1');
    expect(screen.queryByTestId('card-no-week')).toBeNull();
  });
  it('2단계 — [7일]만 빠지고 까닭이 줄 상자 안에 선다', async () => {
    render(<AskCard message={command()} />);
    await waitFor(() => expect(buttons()).toEqual(['approve_once', 'approve_turn', 'deny']));
    expect(text('card-no-week')).toBe(`·${LEVEL2}`);
    expect(screen.getByTestId('mandate-line').contains(screen.getByTestId('card-no-week'))).toBe(true);
  });
  it('머리 — 허락할 것이 남았을 때만 「네가 정할 수 있다」', async () => {
    const tool = (options: string[]) => command(options, { kind: 'tool', approval: undefined, line: { cap: 'tool', scope: 'x', limits: {} } });
    render(<AskCard message={tool(['approve_mandate', 'approve_turn', 'deny'])} />);
    await waitFor(() => expect(buttons()).toEqual(['approve_turn', 'deny']));
    expect(screen.getByTestId('ask-card').textContent).toContain('네가 정할 수 있다');
    cleanup();
    render(<AskCard message={tool(['approve_mandate', 'deny'])} />);
    await waitFor(() => expect(buttons()).toEqual(['deny']));
    expect(screen.getByTestId('ask-card').textContent).not.toContain('네가 정할 수 있다');
  });
  it('2단계가 턴만 못 누르면 서버 값대로 턴도 빠진다', async () => {
    decideCheck.mockResolvedValue(reply({ ...once, options: ['approve_once', 'deny'] }));
    render(<AskCard message={command()} />);
    await waitFor(() => expect(buttons()).toEqual(['approve_once', 'deny']));
  });
  it('2단계, 7일만 있는 카드 — [거절]만 남고 정할 수 있다고 하지 않는다', async () => {
    render(<AskCard message={command([WEEK, 'deny'], { line: { cap: 'command', scope: 'x', limits: {} } })} />);
    await waitFor(() => expect(buttons()).toEqual(['deny']));
    expect(text('card-no-week')).toBe('·여기서 허락할 수 없다 — 7일 허락만 있는 카드이고, 책임자 @alice만 줄 수 있다 (너는 2단계)');
    expect(screen.getByTestId('ask-card').textContent).not.toContain('네가 정할 수 있다');
  });
  it.each([
    ['1단계', none('stage', 1), '책임자 @alice가 정한다 (너는 1단계)'],
    ['남이 시킨 일', none('not_asker', 3), '책임자 @alice가 정한다 (네가 시킨 일이 아니다)'],
    ['누가 시킨 일인지 모름', none('asker_unknown', 2), '책임자 @alice가 정한다 (누가 시킨 일인지 모른다)'],
  ])('%s — 단추 없이 누가 정하고 왜 나는 아닌지', async (_n, card, line) => {
    decideCheck.mockResolvedValue(reply(card, false));
    render(<AskCard message={command()} />);
    await waitFor(() => expect(text('mandate-owner-only')).toBe(line));
    expect(buttons()).toEqual([]);
  });
  it('7일 머지가 아직 안 되는 3단계 — 「너는 N단계」를 붙이지 않는다', async () => {
    decideCheck.mockResolvedValue(reply({ ...once, why: null, stage: 3 }));
    render(<AskCard message={command()} />);
    await waitFor(() => expect(text('card-no-week')).toBe('·7일 허락 없음 — 책임자 @alice만 줄 수 있다'));
  });
  it('소유자는 답을 기다리지도, 그 값에 막히지도 않는다', async () => {
    useActiveStore.getState().set({ me: acc(OWNER, 'alice') });
    decideCheck.mockResolvedValue(reply(none('stage', 1)));
    render(<AskCard message={command()} />);
    expect(buttons()).toEqual(['approve_once', 'approve_turn', WEEK, 'deny']);
    await act(async () => {});
    expect(buttons()).toEqual(['approve_once', 'approve_turn', WEEK, 'deny']);
  });
});

describe('명령 카드의 머리와 테두리', () => {
  const cardEl = () => screen.getByTestId('ask-card');
  it('허락할 수 있을 때만 「네가 정할 수 있다」, 누를 것이 없으면 부르는 테두리를 거둔다', async () => {
    render(<AskCard message={command()} />);
    expect(cardEl().getAttribute('data-idle')).toBe('true');
    await waitFor(() => expect(cardEl().textContent).toContain('네가 정할 수 있다'));
    expect(cardEl().getAttribute('data-idle')).toBeNull();
    cleanup();
    decideCheck.mockResolvedValue(reply(none('stage', 1), false));
    render(<AskCard message={command(undefined, { requestId: 'r-l1' })} />);
    await waitFor(() => expect(text('mandate-owner-only')).toContain('너는 1단계'));
    expect(cardEl().getAttribute('data-idle')).toBe('true');
    expect(cardEl().textContent).not.toContain('네가 정할 수 있다');
  });
  it('옛 서버(칸 없음) — 머리도 테두리도 지금 그대로', async () => {
    decideCheck.mockResolvedValue(reply(undefined, false));
    render(<AskCard message={command()} />);
    await waitFor(() => expect(screen.queryByTestId('mandate-owner-only')).not.toBeNull());
    expect(cardEl().getAttribute('data-idle')).toBeNull();
    expect(cardEl().textContent).not.toContain('네가 정할 수 있다');
  });
});

describe('값을 못 받았을 때', () => {
  it('옛 서버(칸 없음) — 지금 화면 그대로', async () => {
    decideCheck.mockResolvedValue(reply());
    render(<AskCard message={command()} />);
    await waitFor(() => expect(buttons()).toEqual(['approve_once', 'approve_turn', WEEK, 'deny']));
    cleanup();
    decideCheck.mockResolvedValue(reply(undefined, false));
    render(<AskCard message={{ ...command(), channelId: 'c1', meta: command(undefined, { requestId: 'r2' }).meta }} />);
    await waitFor(() => expect(text('mandate-owner-only')).toBe('@alice 또는 명단의 사람이 정한다'));
  });
  it('404 — 이 길이 없는 서버라 소유자를 기다리는 지금 줄', async () => {
    decideCheck.mockRejectedValue(new ApiError(404, 'not_found', 'x'));
    render(<AskCard message={command()} />);
    await waitFor(() => expect(text('mandate-owner-only')).toBe('책임자 alice의 결정을 기다린다'));
    expect(screen.queryByTestId('card-decide-failed')).toBeNull();
  });
  it('기다리는 동안 짐작한 단추를 보이지 않고, 실패하면 다시 시도할 수 있다', async () => {
    let fail: (e: Error) => void = () => {};
    decideCheck.mockReturnValueOnce(new Promise((_, no) => { fail = no; }));
    render(<AskCard message={command()} />);
    expect(text('card-decide-loading')).toBe('◌ 네가 정할 수 있는지 확인하는 중');
    expect(buttons()).toEqual([]);
    await act(async () => fail(new Error('boom')));
    expect(text('card-decide-failed')).toContain('네가 정할 수 있는지 확인하지 못했다');
    expect(buttons()).toEqual([]);
    fireEvent.click(screen.getByTestId('card-decide-retry'));
    await waitFor(() => expect(buttons()).toEqual(['approve_once', 'approve_turn', 'deny']));
  });
  it('모르는 꼴은 없는 것으로 본다', () => {
    const read = (card: unknown) => readDecideCard(reply(card) as never);
    expect(read(undefined)).toBeNull();
    expect(read(null)).toBeNull();
    expect(read({ upTo: 'month', options: [] })).toBeNull();
    expect(read({ upTo: 'once', options: 'deny' })).toBeNull();
    expect(read({ upTo: 'none', options: ['deny'], why: 'later', stage: 9 })).toEqual({ upTo: 'none', options: [], why: null, stage: null });
  });
  it('앱으로 돌아오면 지난 답을 다시 묻는다', async () => {
    decideCheck.mockResolvedValue(reply(week));
    render(<AskCard message={command()} />);
    await waitFor(() => expect(buttons()).toContain(WEEK));
    const now = vi.spyOn(Date, 'now').mockReturnValue(Date.now() + 60_000);
    decideCheck.mockResolvedValue(reply(once));
    await act(async () => { window.dispatchEvent(new Event('focus')); });
    await waitFor(() => expect(buttons()).not.toContain(WEEK));
    now.mockRestore();
  });
  it('뒤에서 다시 묻다 실패하면 보던 단추를 그대로 둔다 — 앱으로 돌아옴·카드 바뀜', async () => {
    const { rerender } = render(<AskCard message={command()} />);
    await waitFor(() => expect(buttons()).toEqual(['approve_once', 'approve_turn', 'deny']));
    decideCheck.mockRejectedValue(new Error('offline'));
    const now = vi.spyOn(Date, 'now').mockReturnValue(Date.now() + 60_000);
    await act(async () => { window.dispatchEvent(new Event('focus')); });
    now.mockRestore();
    expect(decideCheck).toHaveBeenCalledTimes(2);
    expect(buttons()).toEqual(['approve_once', 'approve_turn', 'deny']);
    await act(async () => { rerender(<AskCard message={command()} />); });
    expect(decideCheck).toHaveBeenCalledTimes(3);
    expect(buttons()).toEqual(['approve_once', 'approve_turn', 'deny']);
    expect(screen.queryByTestId('card-decide-failed')).toBeNull();
  });
});

describe('눌렀는데 거절됨', () => {
  const press = async (after: unknown, opts?: string[], over?: Record<string, unknown>) => {
    decideCheck.mockResolvedValueOnce(reply(week));
    if (after instanceof Error) decideCheck.mockRejectedValue(after); else decideCheck.mockResolvedValue(reply(after));
    answerAsk.mockResolvedValue({ status: 403, code: 'forbidden', message: 'x' });
    render(<AskCard message={command(opts, over)} />);
    fireEvent.click(await screen.findByTestId(`ask-option-${WEEK}`));
    return (await screen.findByTestId('card-decide-refused')).textContent;
  };
  it('2단계로 바뀜 — 까닭이 카드에 남고, 당겨진 단추는 잠깐 잠긴다', async () => {
    expect(await press(once)).toBe('!정하지 못했다 — 카드를 보는 사이 2단계로 바뀌어 7일은 줄 수 없다. 이번 한 번은 허락할 수 있다');
    expect(buttons()).toEqual(['approve_once', 'approve_turn', 'deny']);
    expect((screen.getByTestId('ask-option-approve_once') as HTMLButtonElement).disabled).toBe(true);
    await waitFor(() => expect((screen.getByTestId('ask-option-approve_once') as HTMLButtonElement).disabled).toBe(false), { timeout: REFUSED_LOCK_MS * 4 });
    expect(screen.queryByTestId('mandate-answer-error')).toBeNull();
  });
  it('2단계로 바뀜, 7일만 있는 카드', async () => {
    expect(await press(once, [WEEK, 'deny'], { line: { cap: 'command', scope: 'x', limits: {} } }))
      .toBe('!정하지 못했다 — 카드를 보는 사이 2단계로 바뀌어 7일은 줄 수 없다. 책임자 @alice가 정한다');
  });
  it.each([
    ['1단계로', none('stage', 1), '1단계로 바뀌었다'], ['허용이 끝남', none('stage', null), '허용이 끝났다'],
  ])('%s — 단추가 모두 사라지고 누가 정하는지는 한 번만 적는다', async (_n, card, why) => {
    expect(await press(card)).toBe(`!정하지 못했다 — 카드를 보는 사이 ${why}. 책임자 @alice가 정한다`);
    expect(buttons()).toEqual([]);
    expect(screen.queryByTestId('mandate-owner-only')).toBeNull();
  });
  it('다시 읽어도 그대로 — 「바뀌었다」고 하지 않는다', async () => {
    expect(await press(week)).toBe('!정하지 못했다 — 서버가 이 선택을 받지 않았다');
    expect(buttons()).toEqual(['approve_once', 'approve_turn', WEEK, 'deny']);
  });
  it('단계는 그대로인데 누를 수 있는 것이 달라짐', async () => {
    expect(await press({ ...once, why: null, stage: 3 })).toBe('!정하지 못했다 — 네가 정할 수 있는 범위가 바뀌었다');
    expect(buttons()).toEqual(['approve_once', 'approve_turn', 'deny']);
  });
  it('거절 뒤 다시 읽는 사이 앱으로 돌아와 또 묻고, 둘 다 실패 — 앞 단추를 되살리지 않는다', async () => {
    decideCheck.mockResolvedValueOnce(reply(week));
    answerAsk.mockResolvedValue({ status: 403, code: 'forbidden', message: 'x' });
    render(<AskCard message={command()} />);
    const btn = await screen.findByTestId(`ask-option-${WEEK}`);
    const fails: ((e: Error) => void)[] = [];
    decideCheck.mockImplementation(() => new Promise((_, no) => { fails.push(no); }));
    await act(async () => { fireEvent.click(btn); });
    const now = vi.spyOn(Date, 'now').mockReturnValue(Date.now() + 60_000);
    await act(async () => { window.dispatchEvent(new Event('focus')); });
    now.mockRestore();
    expect(fails).toHaveLength(2);
    await act(async () => { fails.forEach((f) => f(new Error('offline'))); });
    expect(buttons()).toEqual([]);
    expect(screen.getByTestId('card-decide-recheck')).toBeTruthy();
  });
  it('다시 읽지도 못함 — 단추를 모두 빼고 [다시 확인]', async () => {
    expect(await press(new Error('boom'))).toBe('!정하지 못했다 — 네가 정할 수 있는 범위가 바뀌었을 수 있다 다시 확인');
    expect(buttons()).toEqual([]);
    expect(screen.queryByTestId('card-decide-failed')).toBeNull();
    let answer: (v: unknown) => void = () => {};
    decideCheck.mockReturnValue(new Promise((ok) => { answer = ok; }));
    fireEvent.click(screen.getByTestId('card-decide-recheck'));
    expect((screen.getByTestId('card-decide-recheck') as HTMLButtonElement).disabled).toBe(true);
    expect(text('card-decide-recheck')).toBe('네가 정할 수 있는지 확인하는 중');
    await act(async () => answer(reply(once)));
    await waitFor(() => expect(buttons()).toEqual(['approve_once', 'approve_turn', 'deny']));
    expect(screen.queryByTestId('card-decide-refused')).toBeNull();
  });
  it('다시 읽지 못했다고 적은 뒤, 뒤에서 새 답을 받으면 단추가 돌아오고 그 줄은 지운다', async () => {
    await press(new Error('boom'));
    expect(buttons()).toEqual([]);
    decideCheck.mockResolvedValue(reply(once));
    const now = vi.spyOn(Date, 'now').mockReturnValue(Date.now() + 60_000);
    await act(async () => { window.dispatchEvent(new Event('focus')); });
    now.mockRestore();
    await waitFor(() => expect(buttons()).toEqual(['approve_once', 'approve_turn', 'deny']));
    expect(screen.queryByTestId('card-decide-refused')).toBeNull();
  });
  it('까닭을 아는 거절 문구는 뒤에서 새 답을 받아도 남는다', async () => {
    await press(once);
    const now = vi.spyOn(Date, 'now').mockReturnValue(Date.now() + 60_000);
    await act(async () => { window.dispatchEvent(new Event('focus')); });
    now.mockRestore();
    expect(text('card-decide-refused')).toContain('2단계로 바뀌어');
  });
  it('옛 서버 — 지금 문구 그대로', async () => {
    decideCheck.mockResolvedValue(reply());
    answerAsk.mockResolvedValue({ status: 403, code: 'forbidden', message: 'x' });
    render(<AskCard message={command()} />);
    fireEvent.click(await screen.findByTestId(`ask-option-${WEEK}`));
    expect((await screen.findByTestId('mandate-answer-error')).textContent).toContain('부를 수 있는 사람만');
    expect(screen.queryByTestId('card-decide-refused')).toBeNull();
  });
});

describe('거울 카드', () => {
  const mirror = (): MessageRow => {
    const m = command(['approve_mandate', 'approve_turn', 'deny']);
    const { permissionRequest: _r, ...meta } = m.meta as Record<string, unknown>;
    return { ...m, meta: { ...meta, permissionMirror: { rootId: ROOT, neutral: false, kind: 'tool', ownerAccountId: OWNER, line: { cap: 'tool', scope: 'x', limits: {} } } } } as MessageRow;
  };
  it('원본의 채널과 요청으로 묻고 같은 규칙을 따른다', async () => {
    rootRead.mockResolvedValue({ ...command(['approve_mandate', 'approve_turn', 'deny'], { channelId: 'c-origin', requestId: 'r-origin', kind: 'tool' }), id: ROOT, channelId: 'c-origin' });
    render(<AskCard message={mirror()} />);
    await waitFor(() => expect(buttons()).toEqual(['approve_turn', 'deny']));
    expect(decideCheck).toHaveBeenCalledWith('agent-1', 'c-origin', 'r-origin');
    expect(text('card-no-week')).toContain(LEVEL2);
  });
  it('원본을 못 읽으면 묻지 않고 지금 줄을 둔다', async () => {
    render(<AskCard message={mirror()} />);
    await waitFor(() => expect(rootRead).toHaveBeenCalled());
    expect(decideCheck).not.toHaveBeenCalled();
    expect(text('mandate-owner-only')).toBe('책임자 alice의 결정을 기다린다');
  });
});

describe('머지 카드', () => {
  const meta = {
    kind: 'ask', ask: { to: { kind: 'human' }, options: [{ id: 'approve_new_mandate', label: 'a' }, { id: 'deny', label: 'd' }] },
    permissionRequest: {
      requestId: 'r1', agentId: 'agent-1', channelId: 'c1', ownerAccountId: OWNER, kind: 'merge', target: 'repo:o/r', status: 'pending', chatApproves: 'approve_once',
      once: { denialId: 'd1', number: 7, headSha: 'abc123', reason: 'no_mandate_line', repo: 'o/r' },
      line: { cap: 'merge', scope: 'repo:o/r', limits: { approve_new_mandate: { untilMs: 604_800_000 } } },
    },
  };
  const ui = [
    { version: '1.0', createSurface: { surfaceId: 's', catalogId: 'https://github.com/izagood/harkroom/blob/main/packages/shared/a2ui/catalog.schema.json' } },
    { version: '1.0', updateComponents: { surfaceId: 's', components: [
      { id: 'root', component: 'Column', children: ['a', 'o', 'n'] },
      { id: 'a', component: 'GrantButton', grant: 'approve' }, { id: 'o', component: 'GrantButton', grant: 'approve_once' }, { id: 'n', component: 'GrantButton', grant: 'decline' },
    ] } },
  ];
  const deps = () => ({ answerAsk, approvePermissionOnce: vi.fn(async () => null), getMergeAccounts: vi.fn() });
  const show = () => render(<CardUi ui={ui} origin="server_grant" message={{ ...command(), meta } as MessageRow} deps={deps() as never} fallback={<p>old</p>} />);
  const grants = () => screen.queryAllByTestId('card-grant').map((b) => `${b.dataset.grant}${b.dataset.primary ? '*' : ''}`);
  it('3단계 — 단추 셋과 「너는 7일까지」', async () => {
    decideCheck.mockResolvedValue(reply(week));
    show();
    await waitFor(() => expect(grants()).toEqual(['approve*', 'approve_once', 'decline']));
    expect(text('card-caption')).toBe('권한을 연다 · 너는 7일까지');
  });
  it('2단계 — [이번 한 번 머지]가 주 단추가 되고 까닭은 단추 아래', async () => {
    show();
    expect(grants()).toEqual([]);
    await waitFor(() => expect(grants()).toEqual(['approve_once*', 'decline']));
    expect(text('card-caption')).toBe('권한을 연다 · 너는 이번 한 번까지');
    expect(text('card-no-week')).toBe(`·${LEVEL2}`);
    expect(screen.getAllByTestId('card-grant').at(-1)!.compareDocumentPosition(screen.getByTestId('card-no-week')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
  it('1단계 — 단추도, 글로 허락하라는 안내도 없다', async () => {
    decideCheck.mockResolvedValue(reply(none('stage', 1), false));
    show();
    await waitFor(() => expect(text('mandate-owner-only')).toBe('책임자 @alice가 정한다 (너는 1단계)'));
    expect(grants()).toEqual([]);
    expect(screen.queryByTestId('card-grant-hint')).toBeNull();
    expect(text('card-caption')).toContain('책임자');
  });
  it('옛 서버 — 지금 화면 그대로', async () => {
    decideCheck.mockResolvedValue(reply());
    show();
    await waitFor(() => expect(grants()).toEqual(['approve*', 'approve_once', 'decline']));
    expect(text('card-caption')).toContain('책임자');
    expect(screen.getByTestId('card-grant-hint')).toBeTruthy();
  });
  it('계정은 책임자만 고른다 — 다른 사람에게는 누가 고르는지만 적는다', async () => {
    const withAccount = JSON.parse(JSON.stringify(ui)) as typeof ui;
    withAccount[1]!.updateComponents!.components.push({ id: 'acc', component: 'AccountSelect' } as never);
    (withAccount[1]!.updateComponents!.components[0] as { children: string[] }).children.push('acc');
    const draw = () => render(<CardUi ui={withAccount} origin="server_grant" message={{ ...command(), meta } as MessageRow} deps={deps() as never} fallback={<p>old</p>} />);
    draw();
    await waitFor(() => expect(text('merge-once-operator-picks')).toBe('계정: 실행 기기가 고름 (기본)'));
    expect(screen.queryByTestId('card-account-open')).toBeNull();
    cleanup();
    useActiveStore.getState().set({ me: acc(OWNER, 'alice') });
    decideCheck.mockResolvedValue({ ...reply(), asOwner: true });
    draw();
    await waitFor(() => expect(screen.getByTestId('card-account-open')).toBeTruthy());
    expect(screen.queryByTestId('merge-once-operator-picks')).toBeNull();
  });
  it('거절됨 — 다시 읽어 단추와 까닭을 같이 바꾼다', async () => {
    decideCheck.mockResolvedValueOnce(reply(week));
    answerAsk.mockResolvedValue({ status: 403, code: 'forbidden', message: 'x' });
    show();
    await waitFor(() => expect(grants()).toHaveLength(3));
    await act(async () => { fireEvent.click(screen.getAllByTestId('card-grant')[0]!); });
    expect((await screen.findByTestId('card-decide-refused')).textContent).toContain('이번 한 번은 허락할 수 있다');
    expect(grants()).toEqual(['approve_once*', 'decline']);
    expect(screen.queryByTestId('card-press-rejected')).toBeNull();
  });
});

describe('영어', () => {
  it('문구가 시안과 같다', async () => {
    usePrefsStore.getState().setLocale('en');
    render(<AskCard message={command()} />);
    await waitFor(() => expect(text('card-no-week')).toBe('·No 7-day option — only the owner, @alice, can give it (you’re at level 2)'));
  });
});
