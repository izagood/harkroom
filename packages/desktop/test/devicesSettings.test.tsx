/**
 * 설정 › 실행 기기 — 기기 탭. 재는 것: 누구의 기기인지(모르면 지어내지 않는가), 배정된 에이전트 수의 근거, 이 기기를
 * 로컬 설정의 id 로 고르는가, 등록·다시 등록·이름 바꾸기·지우기가 컨트롤러에 닿는가, 지우기 전에 묻는가.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, renderHook, screen, fireEvent, cleanup, waitFor, within, act } from '@testing-library/react';
import type { OperatorView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { DevicesSettings, deviceLines } from '../src/components/settings/DevicesSettings';
import { ApiError, type ExecCredentialRow } from '../src/lib/api';
import { acc } from './helpers/fakeApi';
import { useOwnedOperators } from '../src/lib/mcpRemote';
import { usePrefsStore } from '../src/state/prefsStore';

const op = (id: string, name: string, extra: Partial<OperatorView> = {}): OperatorView => ({
  id, name, ownerAccountId: 'u1', createdAt: '2026-09-21T00:00:00Z', lastSeenAt: null, revokedAt: null,
  online: false, version: null, ...extra,
});
const agent = (handle: string, operatorId: string | null, extra = {}) => ({
  id: `a-${handle}`, handle, displayName: handle, deleted: false, assignment: operatorId ? { operatorId } : null, ...extra,
});
const row = (id: string, extra: Partial<ExecCredentialRow>): ExecCredentialRow => ({
  id, name: id, kind: 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: null, poolName: null, usable: true, ...extra,
});

function fakeController(operators: OperatorView[] = [], { agents = [], rows = [] }: { agents?: unknown[]; rows?: ExecCredentialRow[] } = {}) {
  let lines = rows;
  const ready = { installed: true, loggedIn: true };
  const c = {
    operators: vi.fn(async () => operators),
    listAgents: vi.fn(async () => agents),
    api: {
      baseUrl: 'https://example.com',
      operatorState: vi.fn(async (_id: string): Promise<'active' | 'revoked' | 'unknown' | null> => null),
      execCredentials: vi.fn(async () => lines),
      deleteExecCredential: vi.fn(async (id: string) => { lines = lines.filter((r) => r.id !== id); }),
    },
    operatorCapabilities: vi.fn(async () => ({ agentIds: ['x', 'y', 'z'], harnesses: {
      'claude-code': ready, codex: { installed: true, loggedIn: false }, kilo: ready, pi: { installed: false, loggedIn: false },
    } })),
    operatorRegisterCode: vi.fn(async () => ({ code: 'hkreg_abc', expiresAt: '2026-09-21T00:05:00Z' })),
    revokeOperator: vi.fn(async () => undefined),
    renameOperator: vi.fn(async (id: string, label: string | null) => ({ ...operators.find((o) => o.id === id)!, label })),
    ensureOperatorAndRegister: vi.fn(async () => undefined),
  };
  setController(c as unknown as Controller);
  return c;
}
/** 오퍼레이터 로컬 설정: 지금 서버(example.com)에 등록돼 있는가. */
const local = (registered: boolean, operatorId: string | null = 'op-7') => ({
  communities: [{ baseUrl: 'https://example.com', registered, operatorId, agents: {} }],
});
function tauri(registered: boolean | Error, out: Record<string, unknown> = { operatorId: 'op-7', name: 'this-mac', baseUrl: 'https://example.com' }) {
  const invoke = vi.fn(async (cmd: string) => {
    if (cmd === 'operator_register') return out;
    if (cmd === 'operator_agents_list') { if (registered instanceof Error) throw registered; return local(registered); }
    throw new Error(`unexpected ${cmd}`);
  });
  (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke, metadata: { currentWindow: { label: 'main' } } };
  return invoke;
}
const menu = async (id: string, item: string) => {
  fireEvent.click(await screen.findByTestId(`device-more-${id}`));
  fireEvent.click(await screen.findByRole('menuitem', { name: new RegExp(item) }));
};

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  // `member` 도 기본으로 `operator.register` 를 갖는다.
  useAppStore.getState().set({ me: acc('u1', 'me') });
});
afterEach(() => {
  cleanup();
  delete (globalThis as Record<string, unknown>).__TAURI_INTERNALS__;
  usePrefsStore.getState().setLocale('system');
});

describe('기기 목록', () => {
  it('남의 기기는 주인 이름으로, 이름을 모르면 이름 없이, 내 것은 꼬리표 없이', async () => {
    useAppStore.getState().set({ accounts: { u2: { ...acc('u2', 'mina'), displayName: '미나' } } });
    fakeController([op('op-1', 'mine'), op('op-2', 'hers', { ownerAccountId: 'u2' }), op('op-3', 'gone', { ownerAccountId: 'ghost-id' })]);
    render(<DevicesSettings />);
    expect((await screen.findByTestId('device-op-2')).textContent).toContain('미나의 기기');
    expect(screen.getByTestId('device-op-3').textContent).toContain('다른 사람의 기기');
    expect(document.body.textContent).not.toContain('ghost-id');
    expect(screen.getByTestId('device-op-1').textContent).not.toContain('의 기기');
  });

  it('에이전트 수는 배정으로 센다 — 로컬 설정에 등록된 수(3)도, 지워진 에이전트도 아니다', async () => {
    fakeController([op('op-1', 'box', { online: true })], { agents: [agent('a', 'op-1'), agent('b', 'op-1'), agent('c', 'op-2'), agent('d', null), agent('e', 'op-1', { deleted: true })] });
    render(<DevicesSettings />);
    await waitFor(() => expect(screen.getByTestId('device-note-op-1').textContent).toBe('배정된 에이전트 2개'));
  });

  it('에이전트를 못 읽으면 수를 적지 않는다 — 0개라고 말하지 않는다', async () => {
    const c = fakeController([op('op-1', 'box')]);
    c.listAgents.mockRejectedValue(new Error('403'));
    render(<DevicesSettings />);
    await screen.findByTestId('device-op-1');
    expect(screen.getByTestId('device-op-1').textContent).not.toMatch(/에이전트 \d/);
  });

  it('끊긴 기기는 글로 말하고, 배정된 에이전트가 답하지 못한다고 적는다', async () => {
    fakeController([op('op-1', 'box', { lastSeenAt: '2026-09-21T00:00:00Z' })], { agents: [agent('a', 'op-1')] });
    render(<DevicesSettings />);
    expect((await screen.findByTestId('operator-online-op-1')).textContent).toContain('끊김');
    await waitFor(() => expect(screen.getByTestId('device-offline-op-1').textContent).toContain('에이전트 1개는 지금 답하지 못한다'));
  });

  it('목록을 못 읽으면 말하고, [다시 시도]가 다시 읽는다', async () => {
    const c = fakeController([op('op-1', 'box')]);
    c.operators.mockRejectedValueOnce(new Error('500'));
    render(<DevicesSettings />);
    fireEvent.click(within(await screen.findByTestId('devices-failed')).getByRole('button', { name: '다시 시도' }));
    expect(await screen.findByTestId('device-op-1')).toBeTruthy();
  });

  it.each([false, true])('펼치면 AI 서비스 이름과 컴퓨터 이름이 보인다 — 꺼 둔 도구는 켰을 때만 (켬=%s)', async (extraHarnesses) => {
    useAppStore.getState().set({ serverVersion: { version: null, commit: null, startedAt: '', extraHarnesses } });
    fakeController([op('op-1', 'host-1', { online: true, label: '작업실' })]);
    render(<DevicesSettings />);
    expect(screen.queryByTestId('device-detail-op-1')).toBeNull();
    fireEvent.click(await screen.findByTestId('device-toggle-op-1'));
    await waitFor(() => expect(screen.getByTestId('operator-caps-op-1').textContent).toContain('Claude · 로그인됨'));
    const caps = screen.getByTestId('operator-caps-op-1').textContent!;
    expect(caps).toContain('ChatGPT · 설치됨, 로그인 안 됨');
    expect(caps).not.toMatch(/claude-code|codex|pi/);
    expect(caps.includes('Kilo')).toBe(extraHarnesses);
    expect(screen.getByTestId('operator-hostname-op-1').textContent).toBe('host-1');
  });

  it('지우기 창은 서버 로그인 상태를 못 읽어도 다시 로그인할 수 있다고 말하고, 그 기능이 없는 서버면 말하지 않는다', async () => {
    const ask = async (mcpLogins: () => Promise<unknown>) => {
      cleanup();
      Object.assign(fakeController([op('op-1', 'mine')]).api, { mcpLogins });
      render(<DevicesSettings />);
      await menu('op-1', '지우기');
      return screen.findByRole('dialog');
    };
    const view = { logins: [{ provider: 'slack', state: 'ok', connectedAt: '2026-09-21T00:00:00Z', refreshedAt: null, refreshExpiresAt: null }], uses: ['slack'], cleared: [], revokes: [] };
    const known = await ask(async () => view);
    expect(known.textContent).toContain('이 기기에 줬을 수 있는 slack 토큰도 취소를 요청한다');
    expect(known.textContent).toContain('그 도구의 설정에서 직접 끊는다');
    const unknown = await ask(async () => { throw new Error('down'); });
    await waitFor(() => expect(unknown.textContent).toContain('slack·jira에 다시 로그인해야 할 수 있다'));
    const none = await ask(async () => { throw new ApiError(404, 'unknown', 'HTTP 404'); });
    expect(none.textContent).not.toContain('slack');
  });

  it('지우기는 확인을 거쳐 닿고 목록을 다시 읽는다 — 그만두면 아무 일도 없다', async () => {
    const c = fakeController([op('op-1', 'old-host', { label: '옛 기기' })]);
    render(<DevicesSettings />);
    await menu('op-1', '지우기');
    expect(screen.getByRole('dialog').textContent).toContain('old-host');
    fireEvent.click(screen.getByTestId('confirm-cancel'));
    expect(c.revokeOperator).not.toHaveBeenCalled();
    await menu('op-1', '지우기');
    fireEvent.click(screen.getByTestId('confirm-ok'));
    await waitFor(() => expect(c.revokeOperator).toHaveBeenCalledWith('op-1'));
    await waitFor(() => expect(c.operators).toHaveBeenCalledTimes(2));
  });
});

describe('다른 컴퓨터 등록', () => {
  it('코드와 명령이 보이고, 지금만 보인다고 말한다', async () => {
    const c = fakeController();
    render(<DevicesSettings />);
    fireEvent.click(screen.getByTestId('device-add'));
    fireEvent.click(screen.getByRole('button', { name: '등록 코드 받기' }));
    expect((await screen.findByTestId('device-code')).textContent).toBe('hkreg_abc');
    expect(c.operatorRegisterCode).toHaveBeenCalledTimes(1);
    // 맨 이름이 아니라 실행 파일 전체 경로다 — 첫 설치 맥의 PATH 에는 harkroom-operator 가 없다.
    expect(screen.getByTestId('operator-register-command').textContent).toMatch(/^\/Applications\/Harkroom\.app\/Contents\/MacOS\/harkroom-operator register .*hkreg_abc/);
    expect(screen.getByText('지금만 보인다')).toBeTruthy();
  });

  it('손님에게는 등록 단추가 없고 까닭을 말한다 — 목록은 본다', async () => {
    tauri(false);
    useAppStore.getState().set({ me: acc('u2', 'guest', 'human', false, { role: 'guest', capabilities: [] }) });
    fakeController([op('op-1', 'someone')]);
    render(<DevicesSettings />);
    await screen.findByText('someone');
    expect(screen.queryByTestId('device-add')).toBeNull();
    expect(await screen.findByText(/손님은 기기를 등록할 수 없다/)).toBeTruthy();
    expect(screen.queryByTestId('device-register')).toBeNull();
  });
});

describe('이 기기', () => {
  it('등록 안 됨 → 한 번 누르면 코드 발급과 등록이 이어지고, 코드는 화면에 나오지 않는다', async () => {
    const invoke = tauri(false);
    fakeController();
    render(<DevicesSettings />);
    fireEvent.click(await screen.findByTestId('device-register'));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('operator_register', { baseUrl: 'https://example.com', code: 'hkreg_abc', name: null, community: 'https://example.com' }));
    expect((await screen.findByTestId('device-registered')).textContent).toContain('this-mac 등록됨');
    expect(document.body.textContent).not.toContain('hkreg_abc');
  });

  it('확인하는 동안에는 등록 단추가 없다', () => {
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke: () => new Promise(() => {}), metadata: { currentWindow: { label: 'main' } } };
    fakeController();
    render(<DevicesSettings />);
    expect(screen.getByTestId('this-device').dataset.state).toBe('checking');
    expect(screen.queryByTestId('device-register')).toBeNull();
  });

  it('이름이 같은 기기가 둘이어도 로컬 설정의 id 로 고르고, 다른 기기에 다시 세우지 않는다', async () => {
    tauri(true);
    fakeController([op('op-x', 'this-mac'), op('op-7', 'this-mac', { online: true })]);
    render(<DevicesSettings />);
    await waitFor(() => expect(within(screen.getByTestId('this-device')).getByTestId('device-op-7')).toBeTruthy());
    expect(within(screen.getByTestId('this-device')).queryByTestId('device-op-x')).toBeNull();
    expect(screen.getAllByTestId('device-op-7')).toHaveLength(1);
  });

  it('다시 등록은 먼저 묻고, 옮긴 에이전트 수를 말한다', async () => {
    const invoke = tauri(true, { operatorId: 'op-8', name: 'this-mac', baseUrl: 'https://example.com', replaced: { operatorId: 'op-7', movedAssignments: 2 } });
    fakeController([op('op-7', 'this-mac', { online: true })], { agents: [agent('a', 'op-7'), agent('b', 'op-7')] });
    render(<DevicesSettings />);
    await waitFor(() => expect(screen.getByTestId('device-note-op-7').textContent).toContain('2개'));
    await menu('op-7', '다시 등록');
    expect(screen.getByRole('dialog').textContent).toContain('에이전트 2개는 새 등록으로');
    expect(invoke.mock.calls.map((c) => c[0])).not.toContain('operator_register');
    fireEvent.click(screen.getByTestId('confirm-ok'));
    expect((await screen.findByTestId('device-registered')).textContent).toContain('에이전트 2개를 새 등록으로 옮겼다');
  });

  it('옛 서버라 앞 등록이 남으면 아직 접속할 수 있다고, 직접 지우라고 말한다', async () => {
    tauri(true);
    fakeController([op('op-7', 'this-mac', { online: true })]);
    render(<DevicesSettings />);
    await menu('op-7', '다시 등록');
    fireEvent.click(screen.getByTestId('confirm-ok'));
    expect((await screen.findByTestId('device-kept')).textContent).toContain('앞의 등록은 아직 접속할 수 있고');
  });

  it.each([
    ['revoked', 'device-gone', '이미 지워져 있었다'],
    ['active', 'device-kept', '아직 접속할 수 있고'],
    ['unknown', 'device-unsure', '확인하지 못했다'],
    [null, 'device-unsure', '확인하지 못했다'],
    ['실패', 'device-unsure', '확인하지 못했다'],
  ] as const)('목록에 없는 기기를 다시 등록하면 앞 등록의 상태(%s)대로 말한다', async (state, testId, text) => {
    tauri(true, { operatorId: 'op-8', name: 'this-mac', baseUrl: 'https://example.com', replaced: null });
    const c = fakeController([]);
    c.api.operatorState.mockImplementation(async () => { if (state === '실패') throw new Error('503'); return state; });
    render(<DevicesSettings />);
    fireEvent.click(await screen.findByTestId('device-register-again'));
    // 앞의 등록이 보이지 않으면 옮겨진다고 약속하지 않는다.
    expect(screen.getByRole('dialog').textContent).toContain('이미 지워졌으면 옮겨지지 않으니');
    fireEvent.click(screen.getByTestId('confirm-ok'));
    const note = (await screen.findByTestId(testId)).textContent;
    expect(note).toContain(text);
    if (state !== 'revoked') expect(note).toContain('「내 다른 기기」');
    expect(note?.includes('관리자에게 확인')).toBe(testId === 'device-unsure');
    expect(c.api.operatorState).toHaveBeenCalledWith('op-7');
    if (state !== 'active') expect(document.body.textContent).not.toContain('아직 접속할 수 있');
    expect(screen.queryByTestId('device-register-failed')).toBeNull();
  });

  it('로컬 설정을 못 읽으면 사유와 함께 알 수 없다고 말한다', async () => {
    tauri(new Error('socket closed'));
    fakeController();
    render(<DevicesSettings />);
    await waitFor(() => expect(screen.getByTestId('this-device').dataset.state).toBe('unknown'));
    expect(screen.getByTestId('this-device').textContent).toContain('socket closed');
  });

  it('확인하는 동안에는 다른 기기 목록을 세우지 않는다 — 이 기기가 남의 것으로 보이지 않게', async () => {
    (globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = { invoke: () => new Promise(() => {}), metadata: { currentWindow: { label: 'main' } } };
    const c = fakeController([op('op-7', 'this-mac')]);
    render(<DevicesSettings />);
    await waitFor(() => expect(c.operators).toHaveBeenCalled());
    expect((await screen.findByTestId('devices-loading')).textContent).toBe('읽는 중…');
    expect(screen.queryByTestId('device-op-7')).toBeNull();
  });

  it('등록 여부를 모르면 「등록된 기기」라고 부르고, 등록은 먼저 묻는다', async () => {
    const invoke = tauri(new Error('socket closed'));
    fakeController([op('op-7', 'this-mac')]);
    render(<DevicesSettings />);
    await screen.findByTestId('device-op-7');
    expect(document.body.textContent).toContain('등록된 기기 1');
    expect(document.body.textContent).toContain('이 기기가 이 안에 있을 수 있다');
    expect(document.body.textContent).not.toContain('다른 기기 1');
    fireEvent.click(screen.getByTestId('device-register'));
    expect(screen.getByRole('dialog').textContent).toContain('이미 등록된 기기면');
    expect(invoke.mock.calls.map((c) => c[0])).not.toContain('operator_register');
    fireEvent.click(screen.getByTestId('confirm-ok'));
    await waitFor(() => expect(invoke.mock.calls.map((c) => c[0])).toContain('operator_register'));
  });

  it('「이 안에 있을 수 있다」는 목록보다 먼저 서고, 모를 때는 「한 번 누르면」이라고 하지 않는다', async () => {
    tauri(new Error('socket closed'));
    fakeController([op('op-7', 'this-mac')]);
    render(<DevicesSettings />);
    const row = await screen.findByTestId('device-op-7');
    const hint = screen.getByTestId('devices-maybe-here');
    expect(hint.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByTestId('this-device').textContent).not.toContain('한 번 누르면');
  });

  it('목록을 못 읽었으면 이 기기가 빠졌다고 하지 않고 다시 등록을 권하지 않는다', async () => {
    tauri(true);
    const c = fakeController();
    c.operators.mockRejectedValue(new Error('500'));
    render(<DevicesSettings />);
    await screen.findByTestId('devices-failed');
    await waitFor(() => expect(screen.getByTestId('this-device').textContent).toContain('기기 목록을 읽지 못해'));
    expect(screen.queryByTestId('device-register-again')).toBeNull();
  });

  it('등록에 실패한 띠가 있으면 등록 단추는 띠의 [다시 시도] 하나다', async () => {
    tauri(false);
    useAppStore.getState().set({ operatorStartupIssue: { kind: 'register', reason: '403' } });
    fakeController();
    render(<DevicesSettings />);
    await waitFor(() => expect(screen.getByTestId('this-device').dataset.state).toBe('none'));
    expect(screen.getByTestId('device-register-retry').textContent).toBe('다시 시도');
    expect(screen.queryByTestId('device-register')).toBeNull();
  });

  it('디스크가 모자라면 다른 기기는 그 컴퓨터에서 비우라고 한다', async () => {
    tauri(true);
    const status = { disk: { freeBytes: 1024 ** 3, totalBytes: 500 * 1024 ** 3 } } as unknown as OperatorView['status'];
    fakeController([op('op-7', 'this-mac', { online: true, status }), op('op-2', 'other', { online: true, status })]);
    render(<DevicesSettings />);
    await waitFor(() => expect(within(screen.getByTestId('this-device')).getByTestId('operator-disk-op-7').textContent).toContain('「폴더 정리」에서 끝난 일의'));
    expect(screen.getByTestId('operator-disk-op-2').textContent).toContain('그 컴퓨터의 하크룸에서');
  });

  it('시작하지 못했으면 사유와 [다시 시작]만 — 등록 단추는 없다', async () => {
    tauri(false);
    useAppStore.getState().set({ operatorStartupIssue: { kind: 'start', reason: 'node 를 못 찾았다' } });
    const c = fakeController();
    render(<DevicesSettings />);
    expect((await screen.findByTestId('device-start-failed')).textContent).toContain('node 를 못 찾았다');
    await waitFor(() => expect(screen.getByTestId('this-device').dataset.state).toBe('none'));
    expect(screen.queryByTestId('device-register')).toBeNull();
    fireEvent.click(screen.getByTestId('device-retry-start'));
    await waitFor(() => expect(c.ensureOperatorAndRegister).toHaveBeenCalled());
  });
});

describe('이름 바꾸기', () => {
  const edit = async (value: string) => {
    await menu('op-1', '이름 바꾸기');
    const input = screen.getByTestId('operator-name-input-op-1');
    fireEvent.change(input, { target: { value } });
    return input;
  };

  it('Enter 로 저장하면 새 이름이 선다. 한글 조합 중 Enter 는 저장이 아니다', async () => {
    const c = fakeController([op('op-1', 'host-1')]);
    render(<DevicesSettings />);
    const input = await edit('작업실');
    fireEvent.keyDown(input, { key: 'Enter', isComposing: true });
    expect(c.renameOperator).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => expect(screen.getByTestId('operator-name-op-1').textContent).toBe('작업실'));
    expect(c.renameOperator).toHaveBeenCalledWith('op-1', '작업실');
  });

  it('비우고 저장하면 null 로 간다', async () => {
    const c = fakeController([op('op-1', 'host-1', { label: '작업실' })]);
    render(<DevicesSettings />);
    fireEvent.keyDown(await edit(''), { key: 'Enter' });
    await waitFor(() => expect(c.renameOperator).toHaveBeenCalledWith('op-1', null));
  });

  it('Esc 는 요청 없이 닫고 설정 화면까지 올라가지 않는다. 정리하면 같은 이름이면 요청하지 않는다', async () => {
    const c = fakeController([op('op-1', 'host-1')]);
    const onKey = vi.fn();
    render(<div onKeyDown={onKey}><DevicesSettings /></div>);
    fireEvent.keyDown(await edit('다른'), { key: 'Escape' });
    expect(screen.queryByTestId('operator-name-input-op-1')).toBeNull();
    expect(onKey).not.toHaveBeenCalled();
    fireEvent.keyDown(await edit(' host-1\u200b '), { key: 'Enter' });
    await waitFor(() => expect(screen.queryByTestId('operator-name-input-op-1')).toBeNull());
    expect(c.renameOperator).not.toHaveBeenCalled();
  });

  it('같은 이름은 알리기만 하고, 실패하면 친 글자를 남긴다', async () => {
    const c = fakeController([op('op-1', 'host-1'), op('op-2', 'host-2')]);
    c.renameOperator.mockRejectedValue(new Error('nope'));
    render(<DevicesSettings />);
    const input = await edit('host-2');
    expect(screen.getByTestId('operator-name-dup-op-1')).toBeTruthy();
    fireEvent.keyDown(input, { key: 'Enter' });
    expect((await screen.findByRole('alert')).textContent).toContain('nope');
    expect((screen.getByTestId('operator-name-input-op-1') as HTMLInputElement).value).toBe('host-2');
  });
});

describe('기기에 묶인 연결', () => {
  const ROWS = [
    row('p-main', { operatorId: 'op-1', poolName: 'main' }),
    row('p-kilo', { operatorId: 'op-1', poolName: 'k', harnesses: ['kilo'] }),
    row('p-other', { operatorId: 'op-2', poolName: 'elsewhere' }),
    row('key', { kind: 'key', keyLinkId: 'kl-1' }),
    row('local-op-1', { kind: 'local', operatorId: 'op-1' }),
  ];
  it('그 기기의 풀 줄과 로그인 줄만, 풀 먼저', () => {
    expect(deviceLines(ROWS, 'op-1').map((r) => r.id)).toEqual(['p-main', 'p-kilo', 'local-op-1']);
  });

  it('로그인 줄에는 지우기가 없고, 풀 줄은 묻고 지운다. 거절은 확인 창에 보인다', async () => {
    const c = fakeController([op('op-1', 'box')], { rows: ROWS });
    c.api.deleteExecCredential.mockRejectedValueOnce(new ApiError(403, 'forbidden', '권한이 없다'));
    render(<DevicesSettings />);
    fireEvent.click(await screen.findByTestId('device-toggle-op-1'));
    const login = await screen.findByTestId('operator-line-local-op-1');
    expect(login.textContent).toBe('Claude · 이 컴퓨터의 로그인');
    expect(screen.queryByTestId('operator-line-p-kilo')).toBeNull();
    fireEvent.click(within(screen.getByTestId('operator-line-p-main')).getByRole('button'));
    expect(c.api.deleteExecCredential).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('confirm-ok'));
    await waitFor(() => expect(screen.getByRole('dialog').querySelector('[role="alert"]')).toBeTruthy());
    fireEvent.click(screen.getByTestId('confirm-ok'));
    await waitFor(() => expect(screen.queryByTestId('operator-line-p-main')).toBeNull());
  });
});

describe('기기가 붙거나 끊기면 다시 읽는다', () => {
  const signal = () => act(async () => { useAppStore.getState().set({ operatorsRevision: useAppStore.getState().operatorsRevision + 1 }); });

  it('「실행 기기」는 새 목록으로 바꾸고, 다시 읽지 못하면 있던 목록을 둔다', async () => {
    const c = fakeController([op('op-1', 'before-mac')]);
    render(<DevicesSettings />);
    await screen.findByText('before-mac');
    c.operators.mockRejectedValueOnce(new Error('offline'));
    await signal();
    expect(screen.getByText('before-mac')).toBeTruthy();
    c.operators.mockResolvedValue([op('op-1', 'after-mac', { online: true })]);
    await signal();
    expect(await screen.findByText('after-mac')).toBeTruthy();
    expect(screen.queryByText('before-mac')).toBeNull();
  });

  it('외부 도구 화면의 기기 목록도 다시 읽고, 읽지 못하면 있던 목록을 둔다', async () => {
    const c = fakeController([op('op-1', 'mac')]);
    const { result } = renderHook(() => useOwnedOperators());
    await waitFor(() => expect(result.current?.[0]?.online).toBe(false));
    c.operators.mockRejectedValueOnce(new Error('offline'));
    await signal();
    expect(result.current?.[0]?.online).toBe(false);
    c.operators.mockResolvedValue([op('op-1', 'mac', { online: true })]);
    await signal();
    await waitFor(() => expect(result.current?.[0]?.online).toBe(true));
  });
});
