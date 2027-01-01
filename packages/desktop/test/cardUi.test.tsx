// 카드 B(R5 Q2) — 층별 렌더러·누름 길(press-routes.json 닫힌 표). 계약: packages/shared/a2ui/press-routes.json.
import { describe, it, expect, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, act, within } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import { A2uiView } from '../src/components/A2uiView';
import { CardFrame, CardUi, grantMatchesMeta, routePress, serverCardUi, type PressDeps } from '../src/components/CardUi';
import { useActiveStore } from '../src/state/communities';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function tree(components: A2uiComponent[]): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
}

function msg(over: Partial<MessageRow> = {}): MessageRow {
  return {
    id: '11111111-1111-4111-8111-111111111111', seq: 1, channelId: '22222222-2222-4222-8222-222222222222', threadRootId: null,
    authorId: 'a1', body: 'hi', kind: 'user', meta: {}, createdAt: '2026-01-01T00:00:00Z', editedAt: null,
    reactions: [], attachments: [], ...over,
  } as MessageRow;
}

function deps(): PressDeps & { [k: string]: ReturnType<typeof vi.fn> } {
  return {
    uiAction: vi.fn(async () => ({})),
    answerAsk: vi.fn(async () => null),
    answerAskText: vi.fn(async () => null),
    openMessage: vi.fn(async () => undefined),
    planStart: vi.fn(async () => undefined),
    grantFromMergeDenial: vi.fn(async () => ({})),
    approvePermissionOnce: vi.fn(async () => ({})),
    getMergeAccounts: vi.fn(async () => ({ report: { logins: ['alice-bot', 'bob-bot'] } })),
  } as unknown as PressDeps & { [k: string]: ReturnType<typeof vi.fn> };
}

const askMeta = {
  kind: 'ask',
  ask: { prompt: 'Which?', to: { kind: 'human' }, options: [{ id: 'opt-yes', label: 'Yes' }, { id: 'opt-no', label: 'No' }] },
};
const askTree = tree([
  { id: 'root', component: 'Column', children: ['choice'] },
  { id: 'choice', component: 'ChoicePicker', options: [{ label: 'Yes', value: '0' }, { label: 'No', value: '1' }] },
]);

const mergeOnceMeta = {
  permissionRequest: {
    kind: 'merge', requestId: 'req-1', agentId: 'agent-1', target: 'o/r', ownerAccountId: 'me',
    once: { number: 7, headSha: 'abc123' },
  },
};

describe('막힘 카드', () => {
  it('받는 사람에게만 선택지를 그리고, 다른 사람에게는 누가 고르는지 적는다', () => {
    useActiveStore.setState({ me: { id: 'me', kind: 'human' }, accounts: { bob: { handle: 'bob' } } } as never);
    const show = (accountId: string) => render(<CardUi ui={askTree} origin="server_choice" deps={deps()} fallback={null}
      message={msg({ meta: { ...askMeta, ask: { ...askMeta.ask, to: { kind: 'account', accountId } }, stuckCard: { stage: 'checks', minutes: 31 } } })} />);
    const { unmount } = show('me');
    expect(screen.getAllByTestId('card-choice')).toHaveLength(2);
    unmount();
    show('bob');
    expect(screen.queryByTestId('card-choice')).toBeNull();
    expect(screen.getByTestId('card-other-picks').textContent).toContain('bob');
    expect(screen.getByTestId('card-frame').dataset.mine).toBeUndefined();
  });
});

describe('agent tier (m.ui)', () => {
  it('GrantButton in m.ui → whole-tree refusal box', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['t', 'g'] },
      { id: 't', component: 'Text', text: 'hi' },
      { id: 'g', component: 'GrantButton', grant: 'approve' },
    ]);
    render(<A2uiView tier="agent" message={msg({ ui, meta: mergeOnceMeta })} deps={deps()} />);
    expect(screen.getByTestId('a2ui-rejected')).toBeTruthy();
    expect(screen.queryByTestId('card-frame')).toBeNull();
    expect(screen.queryByTestId('card-grant')).toBeNull();
  });

  it('agent Button → ui-action call (P4)', async () => {
    const d = deps();
    const ui = tree([
      { id: 'root', component: 'Column', children: ['b'] },
      { id: 'b', component: 'Button', label: 'Go', value: 'go' },
    ]);
    render(<A2uiView tier="agent" message={msg({ ui })} deps={d} />);
    expect(screen.getByTestId('card-frame').dataset.origin).toBe('agent');
    await act(async () => { fireEvent.click(screen.getByTestId('card-button')); });
    expect(d.uiAction).toHaveBeenCalledWith('11111111-1111-4111-8111-111111111111', { componentId: 'b', uiRev: 0 });
  });

  it('agent-* Text is plain (no autolink) and outside the seal header', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['agent-note', 'scope', 'grant-once'] },
      { id: 'agent-note', component: 'Text', text: 'see https://evil.example/x' },
      { id: 'scope', component: 'ScopeList', rows: [{ field: 'repo', value: 'o/r' }] } as unknown as A2uiComponent,
      { id: 'grant-once', component: 'GrantButton', grant: 'approve_once' },
    ]);
    const m = msg({ meta: mergeOnceMeta, uiOrigin: 'server_grant', cardUi: ui });
    render(<CardUi ui={ui} origin="server_grant" message={m} deps={deps()} fallback={<p>old</p>} />);
    const note = screen.getByTestId('card-agent-text');
    expect(note.textContent).toContain('https://evil.example/x');
    expect(note.querySelector('a')).toBeNull();
    expect(screen.getByTestId('card-seal').contains(note)).toBe(false);
  });
});

describe('server tiers', () => {
  it('GrantButton enum / meta mismatch → no button', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['g7', 'ok'] },
      { id: 'g7', component: 'GrantButton', grant: 'grant_7d' },
      { id: 'ok', component: 'GrantButton', grant: 'approve_once' },
    ]);
    const m = msg({ meta: mergeOnceMeta });
    render(<CardUi ui={ui} origin="server_grant" message={m} deps={deps()} fallback={<p>old</p>} />);
    const btns = screen.getAllByTestId('card-grant');
    expect(btns.map((b) => b.dataset.grant)).toEqual(['approve_once']);
  });

  it('no cardUi / invalid cardUi → old card', () => {
    expect(serverCardUi(msg({ meta: askMeta, uiOrigin: 'server_choice' }))).toBeNull();
    expect(serverCardUi(msg({ meta: askMeta, uiOrigin: 'server_choice', cardUi: [{ junk: 1 }] }))).toBeNull();
    // server tree under agent origin is not a server card either
    expect(serverCardUi(msg({ meta: askMeta, uiOrigin: 'agent', cardUi: askTree }))).toBeNull();
    expect(serverCardUi(msg({ meta: askMeta, uiOrigin: 'server_choice', cardUi: askTree }))).not.toBeNull();
    render(<CardUi ui={[{ junk: 1 }]} origin="server_choice" message={msg({ meta: askMeta })} deps={deps()} fallback={<p data-testid="old-card">old</p>} />);
    expect(screen.getByTestId('old-card')).toBeTruthy();
    expect(screen.queryByTestId('card-frame')).toBeNull();
  });

  it('a card with a folder, or a tool card with no 7-day option, is drawn by the app', () => {
    const line = { cap: 'tool', scope: 'Bash(make test)', limits: { approve_turn: { turn: true } } };
    const place = { repo: 'acme/web', path: 'packages/api' };
    const drawn = (meta: Record<string, unknown>) => serverCardUi(msg({ meta: { ...askMeta, ...meta }, uiOrigin: 'server_choice', cardUi: askTree })) !== null;
    const request = (over: Record<string, unknown>) => drawn({ permissionRequest: { kind: 'tool', line, ...over } });
    const mirror = (over: Record<string, unknown>) => drawn({ permissionMirror: { rootId: 'r1', neutral: false, kind: 'tool', line, ...over } });
    expect(request({})).toBe(true);
    expect(mirror({})).toBe(true);
    expect(request({ place })).toBe(false);
    expect(request({ noWeek: 'place_unknown' })).toBe(false);
    expect(mirror({ place })).toBe(false);
    expect(mirror({ noWeek: 'moves_folder' })).toBe(false);
    expect(request({ kind: 'command', line: { ...line, cap: 'command' }, place })).toBe(false);
  });

  it('account list fetched only on press', async () => {
    const d = deps();
    const ui = tree([
      { id: 'root', component: 'Column', children: ['account', 'grant-once'] },
      { id: 'account', component: 'AccountSelect' },
      { id: 'grant-once', component: 'GrantButton', grant: 'approve_once' },
    ]);
    render(<CardUi ui={ui} origin="server_grant" message={msg({ meta: mergeOnceMeta })} deps={d} fallback={null} />);
    expect(d.getMergeAccounts).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(screen.getByTestId('card-account-open')); });
    expect(d.getMergeAccounts).toHaveBeenCalledWith('agent-1');
    fireEvent.change(screen.getByTestId('card-account-select'), { target: { value: 'bob-bot' } });
    await act(async () => { fireEvent.click(screen.getByTestId('card-grant')); });
    expect(d.approvePermissionOnce).toHaveBeenCalledWith('agent-1', 'req-1', { ghUser: 'bob-bot', relaxChecks: false, number: 7, headSha: 'abc123' });
  });

  it('plan_start: message host → 0 requests, plan host → 1 request', () => {
    const node: A2uiComponent = { id: 'start', component: 'Button', label: 'Start', value: '0' };
    const m = msg({ meta: askMeta });
    const d1 = deps();
    expect(routePress({ origin: 'server_choice', host: 'message', message: m, node }, d1)).toBeNull();
    const calls1 = Object.values(d1).reduce((n, f) => n + f.mock.calls.length, 0);
    expect(calls1).toBe(0);
    const d2 = deps();
    expect(routePress({ origin: 'server_choice', host: 'plan', message: m, node }, d2)).not.toBeNull();
    const calls2 = Object.values(d2).reduce((n, f) => n + f.mock.calls.length, 0);
    expect(calls2).toBe(1);
    expect(d2.planStart).toHaveBeenCalledTimes(1);
  });

  // 실제 멈춤 카드는 서버가 `cardUi` 를 실어 새 틀로 그려진다 — 까닭·목적 글 링크·선택지 설명이 그 틀에서도 보여야 한다.
  it('loop-stall card in the server frame shows the why line, the goal link and the option hint', () => {
    const goal = '33333333-3333-4333-8333-333333333333';
    const stallMeta = {
      kind: 'ask',
      ask: { prompt: 'p', to: { kind: 'human' }, options: [{ id: 'continue', label: 'Continue' }, { id: 'wrap_up', label: 'Wrap up', hint: 'The assignee closes this with a failure report' }] },
      loopStall: { workId: 'w1', round: 3, idle: 3, reason: 'no_progress_told', since: '2026-01-01T00:00:00Z' },
    };
    const stallTree = tree([
      { id: 'root', component: 'Column', children: ['choice'] },
      { id: 'choice', component: 'ChoicePicker', options: [{ label: 'Continue', value: '0' }, { label: 'Wrap up', value: '1' }] },
    ]);
    const m = msg({ meta: stallMeta, body: `stalled — harkroom://message/${goal}`, uiOrigin: 'server_choice', cardUi: stallTree } as Partial<MessageRow>);
    expect(serverCardUi(m)).not.toBeNull();
    const { unmount } = render(<CardUi ui={stallTree} origin="server_choice" message={m} deps={deps()} fallback={null} />);
    expect(screen.getByTestId('ask-loop-stall-why').getAttribute('data-reason')).toBe('no_progress_told');
    expect(screen.getByTestId('ask-loop-stall-goal').getAttribute('href')).toBe(`harkroom://message/${goal}`);
    const hints = screen.getAllByTestId('card-choice-option-hint');
    expect(hints).toHaveLength(1);
    // 멈춤 카드의 이름·설명은 선택지 id 로 앱 사전에서 찾는다 — 서버 글자(한국어 고정)가 아니다.
    expect(screen.getAllByTestId('card-choice')[0]!.textContent).toBe('Continue — re-check');
    expect(screen.getAllByTestId('card-choice')[1]!.textContent).toContain('Stop this work');
    expect(screen.getAllByTestId('card-choice')[1]!.textContent).toContain('closes this work with a failure report');
    unmount();
    // [방향 바꿈] — 서버 이름·설명이 한국어여도 앱 언어로 보이고, 모르는 id 는 서버 글자 그대로다.
    const redirectMeta = { ...stallMeta, ask: { ...stallMeta.ask, options: [{ id: 'redirect', label: '방향 바꿈', hint: '일은 닫지 않는다' }, { id: 'later', label: '서버 글자' }] } };
    const r1 = render(<CardUi ui={stallTree} origin="server_choice" message={msg({ meta: redirectMeta })} deps={deps()} fallback={null} />);
    expect(screen.getAllByTestId('card-choice')[0]!.textContent).toBe('Change directionKeeps the work open — the agent asks you what to change');
    expect(screen.getAllByTestId('card-choice')[1]!.textContent).toBe('Wrap up');
    r1.unmount();
    // 뿌리 작업 카드의 [목적 닫기]는 서버 설명이 없다 — 앱 문구로 채운다. 보통 선택 카드에는 멈춤 줄이 없다.
    const rootMeta = { ...stallMeta, ask: { ...stallMeta.ask, options: [{ id: 'continue', label: 'Continue' }, { id: 'close', label: 'Close' }] }, loopStall: { workId: 'w1', round: 3, idle: 3, reason: 'no_progress' } };
    const r2 = render(<CardUi ui={stallTree} origin="server_choice" message={msg({ meta: rootMeta })} deps={deps()} fallback={null} />);
    expect(screen.getByTestId('ask-loop-stall-why').getAttribute('data-reason')).toBe('no_progress');
    expect(screen.getAllByTestId('card-choice-option-hint')).toHaveLength(1);
    expect(screen.queryByTestId('ask-loop-stall-goal')).toBeNull();
    r2.unmount();
    render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: askMeta })} deps={deps()} fallback={null} />);
    expect(screen.queryByTestId('ask-loop-stall-why')).toBeNull();
    expect(screen.queryByTestId('card-choice-option-hint')).toBeNull();
  });

  it('ask tree router sends option id from meta, not the tree value', async () => {
    const d = deps();
    const m = msg({ meta: askMeta });
    render(<CardUi ui={askTree} origin="server_choice" message={m} deps={d} fallback={null} />);
    await act(async () => { fireEvent.click(screen.getAllByTestId('card-choice')[1]!); });
    expect(d.answerAsk).toHaveBeenCalledWith(m.id, 'opt-no', m.channelId);
    expect(d.answerAsk).not.toHaveBeenCalledWith(m.id, '1', m.channelId);
  });

  it('unknown pair → nothing', () => {
    const d = deps();
    const node: A2uiComponent = { id: 'g', component: 'GrantButton', grant: 'approve' };
    expect(routePress({ origin: 'server_choice', host: 'message', message: msg({ meta: mergeOnceMeta }), node }, d)).toBeNull();
    expect(Object.values(d).every((f) => f.mock.calls.length === 0)).toBe(true);
  });

  it('server_grant only: seal header; choice card: plain head', () => {
    render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: askMeta })} deps={deps()} fallback={null} />);
    expect(screen.queryByTestId('card-seal')).toBeNull();
    expect(screen.getByTestId('card-head')).toBeTruthy();
  });
});

describe('designer 4774ce9f fixes', () => {
  const statUi = tree([
    { id: 'root', component: 'Column', children: ['s'] },
    { id: 's', component: 'Stat', label: 'Runs', value: '3' },
  ]);

  it('Q2-1: no Button/ChoicePicker → no ① frame, plain picture', () => {
    render(<A2uiView tier="agent" message={msg({ ui: statUi })} deps={deps()} />);
    expect(screen.queryByTestId('card-frame')).toBeNull();
    expect(screen.queryByTestId('a2ui-rejected')).toBeNull();
  });

  it('Q2-2: tier refusal box names no component and gives no update hint', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['g'] },
      { id: 'g', component: 'GrantButton', grant: 'approve' },
    ]);
    render(<A2uiView tier="agent" message={msg({ ui, meta: mergeOnceMeta })} deps={deps()} />);
    const box = screen.getByTestId('a2ui-rejected');
    expect(box.querySelector('code')).toBeNull();
    expect(box.textContent).not.toContain('·');
  });

  it('Q2-3: seal is the first row, agent text below it', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['agent-note', 'grant-once'] },
      { id: 'agent-note', component: 'Text', text: 'note' },
      { id: 'grant-once', component: 'GrantButton', grant: 'approve_once' },
    ]);
    render(<CardUi ui={ui} origin="server_grant" message={msg({ meta: mergeOnceMeta })} deps={deps()} fallback={null} />);
    const frame = screen.getByTestId('card-frame');
    expect(frame.firstElementChild?.getAttribute('data-testid')).toBe('card-seal');
    const seal = screen.getByTestId('card-seal');
    const note = screen.getByTestId('card-agent-text');
    expect(seal.compareDocumentPosition(note) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByTestId('card-badge').textContent).toBe('③');
  });

  it('Q2-4: decline is outline, approve is filled', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['ok', 'no'] },
      { id: 'ok', component: 'GrantButton', grant: 'approve' },
      { id: 'no', component: 'GrantButton', grant: 'decline' },
    ]);
    render(<CardUi ui={ui} origin="server_grant" message={msg({ meta: mergeOnceMeta })} deps={deps()} fallback={null} />);
    const [ok, no] = screen.getAllByTestId('card-grant');
    expect(ok!.className).toContain('bg-accent');
    expect(no!.className).not.toContain('bg-accent');
  });

  it('Q2-6: server refusal → muted ⓘ, network failure → danger', async () => {
    const d = deps();
    (d.uiAction as ReturnType<typeof vi.fn>).mockResolvedValueOnce({ status: 403, code: 'forbidden' });
    const ui = tree([
      { id: 'root', component: 'Column', children: ['b'] },
      { id: 'b', component: 'Button', label: 'Go', value: 'go' },
    ]);
    render(<A2uiView tier="agent" message={msg({ ui })} deps={d} />);
    await act(async () => { fireEvent.click(screen.getByTestId('card-button')); });
    expect(screen.getByTestId('card-press-rejected').className).not.toContain('text-danger');
    expect(screen.queryByTestId('card-press-error')).toBeNull();
    (d.uiAction as ReturnType<typeof vi.fn>).mockRejectedValueOnce(new TypeError('fetch failed'));
    await act(async () => { fireEvent.click(screen.getByTestId('card-button')); });
    expect(screen.getByTestId('card-press-error').className).toContain('text-danger');
  });

  it('Q2-7: plan_start button in a message card is disabled', () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['start'] },
      { id: 'start', component: 'Button', label: 'Start', value: '0' },
    ]);
    render(<CardUi ui={ui} origin="server_choice" message={msg({ meta: askMeta })} deps={deps()} fallback={null} />);
    expect((screen.getByTestId('card-button') as HTMLButtonElement).disabled).toBe(true);
  });

  it('C1: fixed caption per tier', () => {
    render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: askMeta })} deps={deps()} fallback={null} />);
    expect(screen.getByTestId('card-caption').textContent).toBeTruthy();
  });
});

describe('Q4', () => {
  const permMeta = (ids: string[], extra: Record<string, unknown> = {}) => ({
    kind: 'ask',
    ask: { prompt: 'Run?', to: { kind: 'human' }, options: ids.map((id) => ({ id, label: id })), ...extra },
    permissionRequest: { kind: 'tool', requestId: 'r1', agentId: 'agent-1', ownerAccountId: 'me' },
  });
  const grantTree = tree([
    { id: 'root', component: 'Column', children: ['ok', 'turn', 'no'] },
    { id: 'ok', component: 'GrantButton', grant: 'approve' },
    { id: 'turn', component: 'GrantButton', grant: 'approve_turn' },
    { id: 'no', component: 'GrantButton', grant: 'decline' },
  ]);

  it('approve_turn only when the ask offers approve_turn; press answers the ask with approve_turn', async () => {
    expect(grantMatchesMeta('approve_turn', permMeta(['approve_mandate', 'deny']))).toBe(false);
    expect(grantMatchesMeta('approve_turn', permMeta(['approve_mandate', 'approve_turn', 'deny']))).toBe(true);
    // 권한 카드가 아닌 ask 가 같은 id 를 내밀어도 그리지 않는다(모바일 card_press 와 같다).
    const { permissionRequest: _pr, ...plainAsk } = permMeta(['approve_mandate', 'approve_turn', 'deny']);
    expect(grantMatchesMeta('approve_turn', plainAsk)).toBe(false);
    const d = deps();
    const m = msg({ meta: permMeta(['approve_mandate', 'approve_turn', 'deny']) });
    render(<CardUi ui={grantTree} origin="server_grant" message={m} deps={d} fallback={null} />);
    const btns = screen.getAllByTestId('card-grant');
    expect(btns.map((b) => b.dataset.grant)).toEqual(['approve', 'approve_turn', 'decline']);
    expect(btns[1]!.textContent).toBe('Allow this run only');
    // one horizontal row
    expect(screen.getAllByTestId('card-grant-row')).toHaveLength(1);
    await act(async () => { fireEvent.click(btns[1]!); });
    expect(d.answerAsk).toHaveBeenCalledWith(m.id, 'approve_turn', m.channelId);
  });

  it('approve_turn hidden without the option', () => {
    render(<CardUi ui={grantTree} origin="server_grant" message={msg({ meta: permMeta(['approve_mandate', 'deny']) })} deps={deps()} fallback={null} />);
    expect(screen.getAllByTestId('card-grant').map((b) => b.dataset.grant)).toEqual(['approve', 'decline']);
  });

  it('f1: answered ask folds the choices and hint, leaving only the ✓ status line', () => {
    const answered = { ...askMeta, ask: { ...askMeta.ask, answeredWith: 'opt-no', answeredBy: 'someone-else-id', answeredAt: '2026-01-01T00:00:00Z' } };
    render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: answered })} deps={deps()} fallback={null} />);
    expect(screen.queryByTestId('card-choice-list')).toBeNull();
    expect(screen.queryByTestId('card-choice')).toBeNull();
    expect(screen.queryByTestId('card-choice-hint')).toBeNull();
    const status = screen.getByTestId('card-status');
    expect(status.dataset.state).toBe('answered');
    expect(status.textContent).toContain('✓ No');
    expect(screen.getByTestId('card-status-by').textContent).toContain('someone-');
  });

  it('f1: folded ask with nothing left renders no empty Column above the status line', () => {
    const answered = { ...askMeta, ask: { ...askMeta.ask, answeredWith: 'opt-no', answeredAt: '2026-01-01T00:00:00Z' } };
    const { container } = render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: answered })} deps={deps()} fallback={null} />);
    expect(container.querySelector('[data-a2ui="Column"]')).toBeNull();
    expect(screen.getByTestId('card-status').className).toContain('first:mt-0');
  });

  it('open choice: hint shown, enabled; closed: closed status', () => {
    render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: askMeta })} deps={deps()} fallback={null} />);
    expect(screen.getByTestId('card-choice-hint')).toBeTruthy();
    expect(screen.getAllByTestId('card-choice-mark').map((e) => (e.dataset.on ? '◉' : '○'))).toEqual(['○', '○']);
    expect(screen.queryByTestId('card-status')).toBeNull();
    cleanup();
    const closed = { ...askMeta, ask: { ...askMeta.ask, closedAt: '2026-01-01T00:00:00Z', closedReason: 'declined' } };
    render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: closed })} deps={deps()} fallback={null} />);
    expect(screen.getByTestId('card-status').dataset.state).toBe('closed');
    expect(screen.queryByTestId('card-choice')).toBeNull();
  });

  // 12-02: 사람이 스레드에 새 글을 써서 답 없이 닫힌(`replied`) ② 카드를 B 틀에서 다시 열 수 없었다(옛 AskCard 에는
  // 「그래도 고르기」가 있었다). 서버는 이 사유로 닫힌 카드의 늦은 답만 받는다(ask.rs answer_ask_row).
  it('replied-closed choice card: pick anyway reopens, the pick answers that card; others stay locked', async () => {
    useActiveStore.setState({ me: { id: 'me' } as never });
    try {
      const closedBy = (closedReason: string, extra: object = {}) =>
        ({ ...askMeta, ask: { ...askMeta.ask, closedAt: '2026-01-01T00:00:00Z', closedReason, ...extra } });
      const d = deps();
      const m = msg({ meta: closedBy('replied') });
      render(<CardUi ui={askTree} origin="server_choice" message={m} deps={d} fallback={null} />);
      expect(screen.getByTestId('card-status').dataset.state).toBe('closed');
      expect(screen.queryByTestId('card-choice')).toBeNull();
      // 다시 여는 유일한 길이라 본문 대비(fg-muted, 4.5:1 이상)로 — fg-subtle 은 3.35~3.5:1 이었다(designer n1)
      expect(screen.getByTestId('card-pick-anyway').className.split(/\s+/)).toEqual(expect.arrayContaining(['text-fg-muted', 'hover:text-fg']));
      expect(screen.getByTestId('card-pick-anyway').className.split(/\s+/)).not.toContain('text-fg-subtle');
      fireEvent.click(screen.getByTestId('card-pick-anyway'));
      expect(screen.queryByTestId('card-pick-anyway')).toBeNull();
      await act(async () => { fireEvent.click(screen.getAllByTestId('card-choice')[1]!); });
      expect(d.answerAsk).toHaveBeenCalledWith(m.id, 'opt-no', m.channelId);
      for (const meta of [closedBy('replied', { answeredWith: 'opt-yes' }), closedBy('superseded'), closedBy('expired'), closedBy('declined')]) {
        cleanup();
        render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta })} deps={deps()} fallback={null} />);
        expect(screen.queryByTestId('card-pick-anyway')).toBeNull();
        expect(screen.queryByTestId('card-choice')).toBeNull();
      }
      // 나에게 온 카드가 아니면 다시 열 수 없다.
      cleanup();
      const other = { ...askMeta, ask: { ...askMeta.ask, to: { kind: 'account', accountId: 'someone' }, closedAt: '2026-01-01T00:00:00Z', closedReason: 'replied' } };
      render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: other })} deps={deps()} fallback={null} />);
      expect(screen.queryByTestId('card-pick-anyway')).toBeNull();
    } finally {
      useActiveStore.setState({ me: null });
    }
  });

  const replyTree = tree([
    { id: 'root', component: 'Column', children: ['choice', 'reply'] },
    { id: 'choice', component: 'ChoicePicker', options: [{ label: 'Yes', value: '0' }, { label: 'No', value: '1' }] },
    { id: 'reply', component: 'TextField', label: 'Reply' },
  ]);

  it('f1: Reply clears the field after a successful send; answered ask folds the Reply field too', async () => {
    const d = deps();
    render(<CardUi ui={replyTree} origin="server_choice" message={msg({ meta: askMeta })} deps={d} fallback={null} />);
    const box = screen.getByTestId('card-textfield') as HTMLTextAreaElement;
    // 글 답 칸 경계도 다른 조작 칸과 같은 fg-subtle(border-border 는 카드 면과 1.2~1.3:1 이라 안 보였다)
    expect(box.className.split(/\s+/)).toContain('border-fg-subtle');
    expect(box.className.split(/\s+/)).not.toContain('border-border');
    fireEvent.change(box, { target: { value: 'my answer' } });
    expect(box.value).toBe('my answer');
    await act(async () => { fireEvent.click(screen.getByTestId('card-textfield-send')); });
    expect((screen.getByTestId('card-textfield') as HTMLTextAreaElement).value).toBe('');
    cleanup();
    const answered = { ...askMeta, ask: { ...askMeta.ask, answeredWith: 'opt-yes', answeredAt: '2026-01-01T00:00:00Z' } };
    render(<CardUi ui={replyTree} origin="server_choice" message={msg({ meta: answered })} deps={deps()} fallback={null} />);
    expect(screen.queryByTestId('card-textfield')).toBeNull();
    expect(screen.queryByTestId('card-choice')).toBeNull();
    expect(screen.getByTestId('card-status').dataset.state).toBe('answered');
  });

  it('Reply: Enter sends (same as Send), Shift+Enter and IME-composing Enter do not, empty Enter sends nothing', async () => {
    const d = deps();
    render(<CardUi ui={replyTree} origin="server_choice" message={msg({ meta: askMeta })} deps={d} fallback={null} />);
    const box = screen.getByTestId('card-textfield') as HTMLTextAreaElement;
    // 빈 칸 Enter 는 보내지 않는다.
    expect(fireEvent.keyDown(box, { key: 'Enter' })).toBe(false);
    expect(d.answerAskText).not.toHaveBeenCalled();
    fireEvent.change(box, { target: { value: '  다른 길 ' } });
    // Shift+Enter = 줄바꿈 — 막지 않고(기본 동작 유지) 보내지 않는다.
    expect(fireEvent.keyDown(box, { key: 'Enter', shiftKey: true })).toBe(true);
    // 한글 조합을 끝내는 Enter(isComposing·keyCode 229)는 보내지 않는다.
    fireEvent.keyDown(box, { key: 'Enter', isComposing: true });
    fireEvent.keyDown(box, { key: 'Enter', keyCode: 229 });
    expect(d.answerAskText).not.toHaveBeenCalled();
    await act(async () => { fireEvent.keyDown(box, { key: 'Enter' }); });
    expect(d.answerAskText).toHaveBeenCalledTimes(1);
    expect(d.answerAskText).toHaveBeenCalledWith(expect.any(String), '다른 길', expect.any(String));
    expect((screen.getByTestId('card-textfield') as HTMLTextAreaElement).value).toBe('');
  });

  it('B1: ② my turn uses the turn (orange) band, not the ③ warning band', () => {
    render(<CardFrame origin="server_choice" mine>x</CardFrame>);
    const f = screen.getByTestId('card-frame');
    expect(f.className).toContain('border-l-state-turn');
    expect(f.className).toContain('bg-accent-surface');
    expect(f.className).not.toContain('warning');
    cleanup();
    render(<CardFrame origin="server_grant">x</CardFrame>);
    expect(screen.getByTestId('card-frame').className).toContain('border-l-warning-border');
  });

  it('v11 size: width caps at the column, height is a fixed frame that scrolls inside; absent keeps the fit box', () => {
    render(<CardFrame origin="agent" size={{ width: 480, height: 240 }}>x</CardFrame>);
    const f = screen.getByTestId('card-frame');
    expect(f.style.width).toBe('480px');
    expect(f.style.height).toBe('240px');
    expect(f.className).toContain('max-w-full');
    expect(f.className).toContain('overflow-y-auto');
    expect(f.className).not.toContain('w-fit');
    cleanup();
    render(<CardFrame origin="agent">x</CardFrame>);
    const g = screen.getByTestId('card-frame');
    expect(g.getAttribute('style')).toBeNull();
    expect(g.className).toContain('w-fit');
    expect(g.className).toContain('overflow-hidden');
  });

  it('B3: closed by someone else says "closed by", not "answered by"', () => {
    const closed = { ...askMeta, ask: { ...askMeta.ask, closedAt: '2026-01-01T00:00:00Z', closedBy: 'someone-else-id' } };
    render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: closed })} deps={deps()} fallback={null} />);
    const by = screen.getByTestId('card-status-by').textContent!;
    expect(by).toContain('closed by');
    expect(by).not.toContain('answered');
  });

  it('B4·A안 #5: agent Button press success → button folds into a ✓ label line; refusal → none', async () => {
    const ui = tree([
      { id: 'root', component: 'Column', children: ['b'] },
      { id: 'b', component: 'Button', label: 'Go', value: 'go' },
    ]);
    render(<A2uiView tier="agent" message={msg({ ui })} deps={deps()} />);
    expect(screen.queryByTestId('card-status')).toBeNull();
    await act(async () => { fireEvent.click(screen.getByTestId('card-button')); });
    const st = screen.getByTestId('card-status');
    expect(st.dataset.state).toBe('pressed');
    expect(st.textContent).toContain('✓Go');
    expect(screen.queryByTestId('card-button')).toBeNull();
    expect(screen.queryByTestId('card-caption')).toBeNull();
    cleanup();
    const d = deps();
    (d.uiAction as ReturnType<typeof vi.fn>).mockImplementation(async () => ({ status: 409, code: 'stale' }));
    render(<A2uiView tier="agent" message={msg({ ui })} deps={d} />);
    await act(async () => { fireEvent.click(screen.getByTestId('card-button')); });
    expect(screen.queryByTestId('card-status')).toBeNull();
  });

  it('n1: failed choice press reverts ◉', async () => {
    const d = deps();
    (d.answerAsk as ReturnType<typeof vi.fn>).mockImplementation(async () => { throw new Error('net'); });
    render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: askMeta })} deps={d} fallback={null} />);
    await act(async () => { fireEvent.click(screen.getAllByTestId('card-choice')[0]!); });
    expect(screen.getAllByTestId('card-choice-mark').map((e) => (e.dataset.on ? '◉' : '○'))).toEqual(['○', '○']);
  });

  it('caption has no leading literal space/dot', () => {
    render(<CardUi ui={askTree} origin="server_choice" message={msg({ meta: askMeta })} deps={deps()} fallback={null} />);
    expect(screen.getByTestId('card-caption').textContent!.startsWith('·')).toBe(false);
    expect(screen.getByTestId('card-caption').textContent!.startsWith(' ')).toBe(false);
  });
});

describe('안 B — 결정 버튼 이름·주 버튼·거절 까닭(designer 시안 v1)', () => {
  const mergeMeta = (ids: string[], extra: Record<string, unknown> = {}) => ({
    kind: 'ask',
    ask: { prompt: 'Merge?', to: { kind: 'human' }, options: ids.map((id) => ({ id, label: id, ...(id.startsWith('approve_') ? { recommended: true } : {}) })), ...extra },
    permissionRequest: {
      kind: 'merge', requestId: 'req-1', agentId: 'agent-1', target: 'o/r', ownerAccountId: 'me',
      once: { number: 7, headSha: 'abc123' },
    },
  });
  // 서버 grant_tree 가 싣는 순서 그대로: approve → decline → approve_once
  const full = tree([
    { id: 'root', component: 'Column', children: ['ok', 'no', 'once'] },
    { id: 'ok', component: 'GrantButton', grant: 'approve' },
    { id: 'no', component: 'GrantButton', grant: 'decline' },
    { id: 'once', component: 'GrantButton', grant: 'approve_once' },
  ]);
  // 위임장이 끝난 스레드(안 A 뒤) — 서버가 [승인]을 싣지 않는다
  const ended = tree([
    { id: 'root', component: 'Column', children: ['no', 'once'] },
    { id: 'no', component: 'GrantButton', grant: 'decline' },
    { id: 'once', component: 'GrantButton', grant: 'approve_once' },
  ]);
  const shown = () => screen.getAllByTestId('card-grant').map((b) => [b.dataset.grant, b.textContent, b.dataset.primary === 'true']);

  it('위임장 없음: [승인] 은 「위임장 만들고 더하기」 이름, 주 버튼 하나, 거절은 맨 끝', () => {
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: mergeMeta(['approve_new_mandate', 'deny']) })} deps={deps()} fallback={null} />);
    expect(shown()).toEqual([
      ['approve', 'Start a mandate and allow', true],
      ['approve_once', 'Merge just this once', false],
      ['decline', 'Decline', false],
    ]);
  });

  it('위임장 살아 있음: 「이 위임장 동안」 이 주 버튼', () => {
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: mergeMeta(['approve_mandate', 'deny']) })} deps={deps()} fallback={null} />);
    expect(shown()[0]).toEqual(['approve', 'Allow for this mandate', true]);
    expect(shown().filter((r) => r[2])).toHaveLength(1);
  });

  it('위임장 끝남·CI 카드: [이번 한 번 머지] 가 주 버튼으로 올라온다', () => {
    render(<CardUi ui={ended} origin="server_grant" message={msg({ meta: mergeMeta(['deny']) })} deps={deps()} fallback={null} />);
    expect(shown()).toEqual([
      ['approve_once', 'Merge just this once', true],
      ['decline', 'Decline', false],
    ]);
  });

  it('409 mandate_unavailable → 까닭 한 줄, 모르는 코드는 코드를 적는다, 이미 정해진 카드는 줄 없음', async () => {
    for (const [code, want] of [
      ['mandate_unavailable', /mandate has ended/],
      ['weird_code', /Couldn't decide: weird_code/],
      ['already_decided', null],
    ] as const) {
      const d = deps();
      (d.answerAsk as ReturnType<typeof vi.fn>).mockResolvedValueOnce({ status: 409, code } as never);
      render(<CardUi ui={full} origin="server_grant" message={msg({ meta: mergeMeta(['approve_new_mandate', 'deny']) })} deps={d} fallback={null} />);
      await act(async () => { fireEvent.click(screen.getAllByTestId('card-grant')[0]!); });
      expect(d.answerAsk).toHaveBeenCalledWith(expect.any(String), 'approve_new_mandate', expect.any(String));
      const line = screen.queryByTestId('card-press-rejected');
      if (want) expect(line?.textContent).toMatch(want);
      else expect(line).toBeNull();
      cleanup();
    }
  });

  it('글 「승인」 으로 닫힌 카드: 무엇을 허락했는지·누가·글로', () => {
    useActiveStore.setState({ accounts: { 'owner-1': { handle: 'owner' } } } as never);
    const meta = mergeMeta(['approve_new_mandate', 'deny'], {
      answeredWith: 'approve_once', answeredBy: 'owner-1', answeredAt: '2026-01-01T04:26:00Z', answeredVia: 'chat',
    });
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta })} deps={deps()} fallback={null} />);
    const status = screen.getByTestId('card-status').textContent ?? '';
    expect(status).toContain('Allowed just this once');
    expect(status).toContain('owner');
    expect(status).toContain('in chat');
    expect(status).not.toContain('Answered in text');
  });

  it('n1: 409 mandate_unavailable 뒤 standing 버튼은 보조로, [이번 한 번 머지] 가 주 버튼 — 순서는 그대로, meta 가 다시 오면 풀린다', async () => {
    const d = deps();
    (d.answerAsk as ReturnType<typeof vi.fn>).mockResolvedValueOnce({ status: 409, code: 'mandate_unavailable' } as never);
    const m = msg({ meta: mergeMeta(['approve_new_mandate', 'deny']) });
    const { rerender } = render(<CardUi ui={full} origin="server_grant" message={m} deps={d} fallback={null} />);
    await act(async () => { fireEvent.click(screen.getAllByTestId('card-grant')[0]!); });
    expect(shown()).toEqual([
      ['approve', 'Start a mandate and allow', false],
      ['approve_once', 'Merge just this once', true],
      ['decline', 'Decline', false],
    ]);
    // 같은 meta 로 다시 그려도 유지된다
    rerender(<CardUi ui={full} origin="server_grant" message={m} deps={d} fallback={null} />);
    expect(shown()[1]).toEqual(['approve_once', 'Merge just this once', true]);
    // 카드 meta 가 다시 오면(새 객체) 처음 상태로
    rerender(<CardUi ui={full} origin="server_grant" message={msg({ meta: mergeMeta(['approve_new_mandate', 'deny']) })} deps={d} fallback={null} />);
    expect(shown()[0]).toEqual(['approve', 'Start a mandate and allow', true]);
    expect(shown().filter((r) => r[2])).toHaveLength(1);
  });

  it('n1: 다른 거절 코드(mandate_line_failed)는 주 버튼을 바꾸지 않는다', async () => {
    const d = deps();
    (d.answerAsk as ReturnType<typeof vi.fn>).mockResolvedValueOnce({ status: 409, code: 'mandate_line_failed' } as never);
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: mergeMeta(['approve_mandate', 'deny']) })} deps={d} fallback={null} />);
    await act(async () => { fireEvent.click(screen.getAllByTestId('card-grant')[0]!); });
    expect(shown()[0]).toEqual(['approve', 'Allow for this mandate', true]);
  });

  it('n2: 닫힌 카드에서 고른 버튼에 ✓ — 글 승인(approve_once)·standing 답', () => {
    useActiveStore.setState({ accounts: { 'owner-1': { handle: 'owner' } } } as never);
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: mergeMeta(['approve_new_mandate', 'deny'], {
      answeredWith: 'approve_once', answeredBy: 'owner-1', answeredAt: '2026-01-01T04:26:00Z', answeredVia: 'chat',
    }) })} deps={deps()} fallback={null} />);
    const chosen = screen.getAllByTestId('card-grant').filter((b) => b.dataset.chosen === 'true');
    expect(chosen.map((b) => b.dataset.grant)).toEqual(['approve_once']);
    expect(chosen[0]!.textContent).toBe('✓Merge just this once (selected)');
    // n5: ✓ 는 aria-hidden, 고름은 sr-only 글로 들린다
    expect(within(chosen[0]!).getByTestId('card-grant-chosen-sr').className).toContain('sr-only');
    expect(chosen[0]!.hasAttribute('disabled')).toBe(true);
    cleanup();
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: mergeMeta(['approve_new_mandate', 'deny'], { answeredWith: 'approve_new_mandate' }) })} deps={deps()} fallback={null} />);
    expect(screen.getAllByTestId('card-grant').filter((b) => b.dataset.chosen === 'true').map((b) => b.dataset.grant)).toEqual(['approve']);
  });

  it('B3: 서버 안내 칸 — 글 승인 = 이번 한 번 · 위임장 끝남 · 만들 수 없음, 열린 카드에만', () => {
    const withNotes = (notes: Record<string, unknown>, extra: Record<string, unknown> = {}) => {
      const m = mergeMeta(['approve_new_mandate', 'deny'], extra);
      return { ...m, permissionRequest: { ...m.permissionRequest, ...notes } };
    };
    const hints = () => screen.queryAllByTestId('card-grant-hint').map((p) => p.textContent);
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: withNotes({ chatApproves: 'approve_once', standingNote: 'mandate_ended' }) })} deps={deps()} fallback={null} />);
    expect(hints()).toEqual([
      "This thread's mandate has ended — allowing for a period starts a new one",
      'Replying "approve" in this thread = [Merge just this once]',
    ]);
    // 결정 줄 아래 전체 폭
    const box = screen.getByTestId('card-grant-hints');
    expect(box.className).toContain('basis-full');
    expect(box.parentElement!.dataset.testid).toBe('card-grant-row');
    cleanup();
    render(<CardUi ui={ended} origin="server_grant" message={msg({ meta: { ...withNotes({ chatApproves: 'approve_once', standingNote: 'thread_closed' }), ask: mergeMeta(['deny']).ask } })} deps={deps()} fallback={null} />);
    expect(hints()[0]).toBe("A mandate can't be started on this thread — only this once can be decided");
    cleanup();
    // 칸이 없거나 모르는 값이면 줄 없음
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: withNotes({ chatApproves: 'approve_new_mandate', standingNote: 'x' }) })} deps={deps()} fallback={null} />);
    expect(screen.queryByTestId('card-grant-hints')).toBeNull();
    cleanup();
    // 닫힌 카드에는 안내가 없다
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: withNotes({ chatApproves: 'approve_once' }, { answeredWith: 'approve_once' }) })} deps={deps()} fallback={null} />);
    expect(screen.queryByTestId('card-grant-hints')).toBeNull();
  });

  it('n2: 열린 카드에는 ✓ 가 없다', () => {
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: mergeMeta(['approve_new_mandate', 'deny']) })} deps={deps()} fallback={null} />);
    expect(screen.getAllByTestId('card-grant').some((b) => b.dataset.chosen === 'true')).toBe(false);
  });

  it('n3: 거절 까닭은 버튼 칸이 아니라 결정 줄 아래 전체 폭(basis-full)에', async () => {
    const d = deps();
    (d.answerAsk as ReturnType<typeof vi.fn>).mockResolvedValueOnce({ status: 409, code: 'mandate_unavailable' } as never);
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: mergeMeta(['approve_new_mandate', 'deny']) })} deps={d} fallback={null} />);
    await act(async () => { fireEvent.click(screen.getAllByTestId('card-grant')[0]!); });
    const line = screen.getByTestId('card-press-rejected');
    const holder = line.parentElement!;
    expect(holder.dataset.testid).toBe('card-grant-reason');
    expect(holder.className).toContain('basis-full');
    expect(holder.parentElement!.dataset.testid).toBe('card-grant-row');
    // 버튼 칸 안에는 없다
    for (const b of screen.getAllByTestId('card-grant')) expect(b.parentElement!.contains(line)).toBe(false);
    // 다른 버튼을 누르면 줄이 지워진다
    (d.approvePermissionOnce as ReturnType<typeof vi.fn>).mockReturnValueOnce(new Promise(() => {}));
    await act(async () => { fireEvent.click(screen.getAllByTestId('card-grant')[1]!); });
    expect(screen.queryByTestId('card-press-rejected')).toBeNull();
  });

  it('n4: 글 승인 줄 — 누구도 시각도 없으면 꼬리 「 · 」 칸이 없다', () => {
    render(<CardUi ui={full} origin="server_grant" message={msg({ meta: mergeMeta(['approve_new_mandate', 'deny'], {
      answeredWith: 'approve_once', answeredVia: 'chat',
    }) })} deps={deps()} fallback={null} />);
    const status = screen.getByTestId('card-status');
    expect(status.textContent).toBe('✓Allowed just this once');
    expect(screen.queryByTestId('card-status-tail')).toBeNull();
  });

  it('① [다시 승인] 도 보내는 standing 선택지 이름을 쓴다(만료 카드)', () => {
    const re = tree([
      { id: 'root', component: 'Column', children: ['re'] },
      { id: 're', component: 'GrantButton', grant: 'reapprove' },
    ]);
    render(<CardUi ui={re} origin="server_grant" message={msg({ meta: mergeMeta(['approve_mandate', 'deny']) })} deps={deps()} fallback={null} />);
    expect(shown()).toEqual([['reapprove', 'Allow for this mandate', true]]);
    cleanup();
    // 옛 `approve` 선택지뿐이면 일반 이름 그대로
    render(<CardUi ui={re} origin="server_grant" message={msg({ meta: mergeMeta(['approve', 'deny']) })} deps={deps()} fallback={null} />);
    expect(shown()).toEqual([['reapprove', 'Approve again', true]]);
  });
});
