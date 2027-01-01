/** 서버가 맡는 MCP 로그인 화면 — 순서(옛 로그인 지우기 → 브라우저), 상태 다섯, 취소를 단정하지 않는 글, 이 기능이 없는 서버. */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import type { JSX } from 'react';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import type { AgentView, OperatorView } from '@harkroom/shared';
import { McpServersSection } from '../src/components/settings/McpServersSettings';
import { AgentMcpSection } from '../src/components/settings/AgentMcpSection';
import { ApiError } from '../src/lib/api';
import { authUrlAllowed, type McpLoginsView } from '../src/lib/mcpServerLogin';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setExternalOpener } from '../src/lib/openExternal';
import { shortStampLabel } from '../src/lib/day';
import { acc } from './helpers/fakeApi';

const NOW = new Date().toISOString();
const later = (h: number) => new Date(Date.now() + h * 3600_000).toISOString();
const op = (id: string, online: boolean) => ({ id, label: id, hostname: id, online, ownerAccountId: 'me', revokedAt: null, lastSeenAt: NOW, status: null }) as unknown as OperatorView;
const login = (state: 'ok' | 'relogin') => ({ provider: 'slack', state, connectedAt: NOW, refreshedAt: null, refreshExpiresAt: null, until: later(1) });
const EMPTY: McpLoginsView = { logins: [], uses: [], cleared: [], revokes: [] };

let log: string[];
let view: McpLoginsView;
function world(over: { ops?: OperatorView[]; authUrl?: string; wait?: () => Promise<string>; mcpLogins?: () => Promise<McpLoginsView>; ui?: JSX.Element; use?: (on: boolean) => Promise<void>; finish?: () => Promise<void>; local?: unknown[] | (() => unknown[]) } = {}) {
  log = [];
  const ops = over.ops ?? [op('mac', true), op('mini', false)];
  const api = {
    mcpLogins: over.mcpLogins ?? (async () => structuredClone(view)),
    startMcpLogin: async (tool: string, port: number) => { log.push(`start ${tool} ${port}`); return { authUrl: over.authUrl ?? 'https://slack.com/oauth/v2_user/authorize?x=1', state: 'st' }; },
    useMcpLogin: async (tool: string, on: boolean) => { log.push(`use ${tool} ${on}`); const changed = view.uses.includes(tool) !== on; if (over.use) await over.use(on); view = { ...view, uses: on ? [tool] : [] }; return { changed }; },
    finishMcpLogin: async (_: string, state: string, code: string) => { if (over.finish) await over.finish(); log.push(`finish ${state} ${code}`); view = { ...view, logins: [login('ok')] }; },
    disconnectMcpLogin: async () => { log.push('disconnect'); view = { ...view, logins: [] }; },
  };
  setController({
    api, mcpServers: async () => [{ name: 'slack', credentialKind: 'personal', createdBy: null, createdAt: '' }, { name: 'rcms', credentialKind: 'personal', createdBy: null, createdAt: '' }],
    operators: async () => ops, listAgents: async () => [{ id: 'a1', handle: 'dev', displayName: 'dev', ownerAccountId: 'me', mcpServers: ['slack'] }, { id: 'a2', handle: 'other', displayName: 'other', ownerAccountId: 'you', mcpServers: ['slack'] }],
  } as unknown as Controller);
  (globalThis as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {
    invoke: async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'operator_mcp_list') return { servers: typeof over.local === 'function' ? over.local() : over.local ?? [] };
      if (cmd.startsWith('mcp_login_')) log.push(cmd);
      if (cmd === 'mcp_login_listen') return 3118;
      if (cmd === 'mcp_login_wait') { expect(args).toEqual({ port: 3118, state: 'st' }); return over.wait ? over.wait() : 'CODE'; }
      return {};
    },
  };
  setExternalOpener({ open: async (url) => { log.push(`open ${new URL(url).host}`); } });
  render(over.ui ?? <McpServersSection />);
}
const row = () => screen.findByTestId('mcp-login-slack');
const connect = async () => {
  const b = await screen.findByTestId('mcp-login-connect-slack') as HTMLButtonElement;
  await waitFor(() => expect(b.disabled).toBe(false));
  fireEvent.click(b);
};

beforeEach(() => {
  view = structuredClone(EMPTY);
  usePrefsStore.getState().setLocale('ko'); resetCommunityRegistry(); useActiveStore.getState().reset();
  useActiveStore.setState({ me: { ...acc('me', 'me'), capabilities: [] } } as never);
});
afterEach(() => {
  vi.useRealTimers(); cleanup(); setExternalOpener(null); usePrefsStore.getState().setLocale('system');
  delete (globalThis as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});

describe('서버가 맡는 MCP 로그인', () => {
  it('이 기능이 없는 서버면 지금 화면 그대로다', async () => {
    world({ mcpLogins: async () => { throw new ApiError(404, 'unknown', 'HTTP 404'); } });
    await screen.findByTestId('mcp-server-slack');
    await waitFor(() => expect(screen.getByTestId('mcp-server-local-slack')).toBeTruthy());
    expect(screen.queryByTestId('mcp-login-slack')).toBeNull();
  });

  it('켜진 기기가 옛 로그인을 지운 뒤에야 브라우저를 열고, 받은 코드로 끝낸다', async () => {
    world();
    expect((await row()).dataset.state).toBe('none');
    expect(screen.queryByTestId('mcp-login-rcms')).toBeNull();
    await connect();
    await screen.findByText(/기기에 남은 로그인을 지우는 중: mac/);
    expect(log).toEqual(['mcp_login_listen', 'start slack 3118', 'use slack true']);
    view = { ...view, cleared: [{ provider: 'slack', operatorId: 'mac', accepted: true, at: NOW }] };
    await waitFor(async () => expect((await row()).dataset.state).toBe('ok'), { timeout: 4000 });
    expect(log.slice(3)).toEqual(['mcp_login_wait', 'open slack.com', 'finish st CODE']);
    expect(screen.getByTestId('mcp-login-left-slack').textContent).toContain('mini');
    expect(document.body.textContent).not.toContain('CODE');
  });

  it('로그인 주소가 그 도구의 것이 아니면 열지 않고 옛 로그인도 건드리지 않는다', async () => {
    world({ authUrl: 'https://slack.com.evil.example/x' });
    await connect();
    expect((await screen.findByRole('alert')).textContent).toContain('열지 않았다');
    expect(log).toEqual(['mcp_login_listen', 'start slack 3118', 'mcp_login_cancel']);
    for (const u of ['http://slack.com/x', 'https://a@slack.com/x', 'https://slack.com:8443/x', 'https://auth.atlassian.com/x', 'x']) expect(authUrlAllowed('slack', u)).toBe(false);
    expect(authUrlAllowed('jira', 'https://auth.atlassian.com/authorize')).toBe(true);
  });

  it('답 없는 기기를 오래 기다린 뒤에는 로그인을 새로 시작해 연다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    world();
    await connect();
    await screen.findByText(/지우는 중/);
    await vi.advanceTimersByTimeAsync(62_000);
    fireEvent.click(await screen.findByTestId('mcp-login-goon-slack'));
    await waitFor(() => expect(log).toContain('finish st CODE'));
    expect(log).toEqual(['mcp_login_listen', 'start slack 3118', 'use slack true', 'start slack 3118', 'mcp_login_wait', 'open slack.com', 'finish st CODE']);
  });

  it('옛 토큰을 취소하지 못한 기기를 알린다', async () => {
    view = { ...EMPTY, logins: [login('ok')], uses: ['slack'], cleared: [{ provider: 'slack', operatorId: 'mac', accepted: false, at: NOW }, { provider: 'slack', operatorId: 'mini', accepted: null, at: NOW }] };
    world();
    await waitFor(() => expect(screen.getByTestId('mcp-login-unrevoked-slack').textContent).toBe(`옛 토큰을 취소하지 못한 기기: mac(${shortStampLabel(NOW, 'ko')}). 토큰이 만료될 때까지 통할 수 있다.`));
  });

  it('기기를 기다리다 그만두면 브라우저를 열지 않는다', async () => {
    world();
    await connect();
    await screen.findByText(/지우는 중/);
    fireEvent.click(screen.getByTestId('mcp-login-cancel-slack'));
    await waitFor(async () => expect((await row()).dataset.state).toBe('none'));
    expect(log.some((l) => l.startsWith('open'))).toBe(false);
    // 이번에 켠 것이니 다시 끈다 — 두면 기기가 옛 로그인을 지운다. 아무것도 안 지워졌으면 지워졌다고 하지 않는다.
    expect(log.filter((l) => l.startsWith('use'))).toEqual(['use slack true', 'use slack false']);
    expect(view.uses).toEqual([]);
    expect(screen.queryByTestId('mcp-login-erased-slack')).toBeNull();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('그만둔 뒤에 기기가 뒤늦게 지웠다고 알려도 어느 기기인지 말한다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    world({ ops: [op('mac', true), op('air', true)] });
    await connect();
    await screen.findByText(/지우는 중/);
    fireEvent.click(screen.getByTestId('mcp-login-cancel-slack'));
    await waitFor(() => expect(log).toContain('use slack false'));
    await waitFor(async () => expect((await row()).dataset.state).toBe('none'));
    // `air` 는 지울 것이 없었다.
    view = { ...view, cleared: [{ provider: 'slack', operatorId: 'mac', accepted: true, at: NOW }, { provider: 'slack', operatorId: 'air', accepted: null, at: NOW }] };
    await vi.advanceTimersByTimeAsync(10_500);
    expect((await screen.findByTestId('mcp-login-erased-slack')).textContent).toBe('그만두기 전에 slack 로그인이 지워진 기기: mac. 계속 쓰려면 그 기기에서 다시 로그인한다.');
  });

  it('전부터 서버 로그인을 쓰던 도구는 다시 로그인을 그만둬도 끄지 않는다', async () => {
    view = { ...EMPTY, logins: [login('relogin')], uses: ['slack'] };
    world();
    await connect();
    await screen.findByText(/지우는 중/);
    fireEvent.click(screen.getByTestId('mcp-login-cancel-slack'));
    await waitFor(async () => expect((await row()).dataset.state).toBe('relogin'));
    expect(log).not.toContain('use slack false');
    expect(view.uses).toEqual(['slack']);
  });

  it('켜는 요청이 가는 중에 그만둬도, 켰다는 답을 못 들어도 다시 끈다', async () => {
    let go = () => {};
    world({ use: (on) => (on ? new Promise<void>((r) => { go = r; }) : Promise.resolve()) });
    await connect();
    await waitFor(() => expect(log).toContain('use slack true'));
    fireEvent.click(screen.getByTestId('mcp-login-cancel-slack'));
    go();
    await waitFor(() => expect(log).toContain('use slack false'));
    cleanup(); view = structuredClone(EMPTY);
    world({ use: async (on) => { if (on) throw new Error('socket hang up'); } });
    await connect();
    expect((await screen.findByRole('alert')).textContent).toBe('로그인을 받지 못했다. 다시 한다.');
    expect(log).toContain('use slack false');
  });

  it('다시 끄지 못하면 무엇을 눌러야 하는지 말한다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    world({ use: async (on) => { if (!on) throw new Error('down'); } });
    await connect();
    await screen.findByText(/지우는 중/);
    fireEvent.click(screen.getByTestId('mcp-login-cancel-slack'));
    await vi.advanceTimersByTimeAsync(4_000);
    expect((await screen.findByRole('alert')).textContent).toContain('「서버 로그인 그만 쓰기」');
    expect(log.filter((l) => l === 'use slack false')).toHaveLength(3);
    // 할 일은 하나다 — 연결하라는 말을 함께 하지 않는다.
    expect(screen.queryByTestId('mcp-login-cleared-slack')).toBeNull();
  });

  it('화면을 떠났다가 바로 다시 연결해도 앞 흐름의 늦은 끄기가 새로 켠 것을 끄지 않는다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let fails = 1;
    world({ ops: [op('mac', true)], use: async (on) => { if (!on && fails > 0) { fails -= 1; throw new Error('down'); } } });
    await connect();
    await screen.findByText(/지우는 중/);
    cleanup();
    await waitFor(() => expect(log).toContain('use slack false'));
    render(<McpServersSection />);
    await connect();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(view.uses).toEqual(['slack']);
    expect(log.filter((l) => l.startsWith('use'))).toEqual(['use slack true', 'use slack false', 'use slack false', 'use slack true']);
    view = { ...view, cleared: [{ provider: 'slack', operatorId: 'mac', accepted: true, at: NOW }] };
    await vi.advanceTimersByTimeAsync(3_000);
    await waitFor(() => expect(log).toContain('finish st CODE'));
    expect(view.uses).toEqual(['slack']);
  });

  it('앞 흐름의 끄기가 답을 못 받으면 상한까지만 기다리고, 그동안 그만둘 수 있다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let answer = () => {};
    world({ ops: [op('mac', true)], use: (on) => (on ? Promise.resolve() : new Promise<void>((r) => { answer = r; })) });
    await connect();
    await screen.findByText(/지우는 중/);
    cleanup();
    await waitFor(() => expect(log).toContain('use slack false'));
    const before = [...log];
    render(<McpServersSection />);
    await connect();
    fireEvent.click(await screen.findByTestId('mcp-login-cancel-slack'));
    await waitFor(() => expect(screen.getByTestId('mcp-login-connect-slack')).toBeTruthy());
    expect(screen.queryByRole('alert')).toBeNull();
    // 물러난 흐름 다음의 흐름도 첫 흐름의 끄기를 기다린다.
    await connect();
    await vi.advanceTimersByTimeAsync(19_000);
    expect(screen.queryByRole('alert')).toBeNull();
    await vi.advanceTimersByTimeAsync(1_500);
    expect((await screen.findByRole('alert')).textContent).toBe('앞서 그만둔 slack 로그인을 아직 끄는 중이다. 잠시 뒤 다시 한다.');
    expect(log).toEqual(before);
    // 끄기가 끝나면 다시 된다.
    await connect();
    answer();
    await waitFor(() => expect(log.slice(before.length)).toContain('use slack true'));
    expect(view.uses).toEqual(['slack']);
  });

  it('브라우저를 연 뒤 실패하면 끄지 않고, 서버의 영어 원문 대신 앱 언어로 말한다', async () => {
    world({ ops: [], finish: async () => { throw new ApiError(502, 'provider_unreachable', 'the provider did not give a usable answer'); } });
    await connect();
    expect((await screen.findByRole('alert')).textContent).toBe('slack에서 로그인 결과를 받지 못했다. 잠시 뒤 다시 한다.');
    expect(log).not.toContain('use slack false');
  });

  it('서버 로그인을 쓰지 않는 도구는 기기 칸과 「연결」을 함께 보여 준다', async () => {
    const local = [{ name: 'slack', source: 'operator', transport: 'http', target: 'https://mcp.slack.com/mcp', args: [], envKeys: [], headerKeys: [], oauth: true, auth: { state: 'rejected', at: Date.now() } }];
    world({ local, ops: [] });
    const cell = await screen.findByTestId('mcp-server-local-slack');
    expect(cell.textContent).toContain('다시 로그인 필요');
    expect(screen.getByTestId('agent-mcp-auth-start-slack')).toBeTruthy();
    expect(screen.getByTestId('mcp-login-connect-slack')).toBeTruthy();
    // 기기 로그인으로 잘 쓰고 있을 수 있다 — 고장처럼 말하지 않는다.
    expect((await row()).textContent).toContain('서버 로그인 안 씀');
    expect((await row()).textContent).not.toMatch(/아직 연결 안 함|쓰는 에이전트/);
    cleanup();
    view = { ...EMPTY, logins: [login('ok')], uses: ['slack'] };
    world({ local, ops: [] });
    expect((await row()).dataset.state).toBe('ok');
    await screen.findByTestId('mcp-server-local-rcms');
    expect(screen.queryByTestId('mcp-server-local-slack')).toBeNull();
    // 기기 칸이 남은 도구(rcms)가 있으면 모든 도구가 한 번 로그인이라고 하지 않는다.
    expect(screen.getByTestId('mcp-servers-description').textContent).toContain('나머지는 기기마다');
  });

  it('그만둔 뒤 뒤늦게 지워져도, 그만 쓰기 뒤에도 이 기기 칸을 다시 읽는다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let auth: unknown = { state: 'ok', at: Date.now() };
    const local = () => [{ name: 'slack', source: 'operator', transport: 'http', target: 'https://mcp.slack.com/mcp', args: [], envKeys: [], headerKeys: [], oauth: true, auth }];
    world({ local, ops: [op('mac', true)] });
    await connect();
    await screen.findByText(/지우는 중/);
    fireEvent.click(screen.getByTestId('mcp-login-cancel-slack'));
    await waitFor(() => expect(log).toContain('use slack false'));
    const cell = () => screen.findByTestId('mcp-server-local-slack');
    await waitFor(async () => expect((await cell()).textContent).toContain('로그인됨'));
    expect(screen.queryByTestId('agent-mcp-auth-start-slack')).toBeNull();
    auth = { state: 'none' };
    view = { ...view, cleared: [{ provider: 'slack', operatorId: 'mac', accepted: true, at: NOW }] };
    await vi.advanceTimersByTimeAsync(10_500);
    await waitFor(async () => expect((await cell()).textContent).not.toContain('로그인됨'));
    expect(screen.getByTestId('agent-mcp-auth-start-slack')).toBeTruthy();

    cleanup();
    auth = { state: 'ok', at: Date.now() };
    view = { ...EMPTY, uses: ['slack'], cleared: [{ provider: 'slack', operatorId: 'mac', accepted: true, at: NOW }] };
    world({ local, ops: [op('mac', true)] });
    await row();
    await vi.advanceTimersByTimeAsync(100);
    auth = { state: 'none' };
    fireEvent.click(screen.getByTestId('mcp-login-menu-slack'));
    fireEvent.click(await screen.findByText('서버 로그인 그만 쓰기'));
    fireEvent.click(await screen.findByTestId('confirm-ok'));
    await waitFor(async () => expect((await cell()).textContent).not.toContain('로그인됨'));
  });

  it('브라우저에서 거절하면 그렇게 말하고 서버로 아무것도 보내지 않는다', async () => {
    view = { ...EMPTY, uses: ['slack'] };
    world({ ops: [], wait: async () => { throw 'denied'; } });
    await connect();
    expect((await screen.findByRole('alert')).textContent).toBe('slack에서 로그인을 허락하지 않았다.');
    expect(log.some((l) => l.startsWith('finish'))).toBe(false);
    expect(screen.getByTestId('mcp-login-cleared-slack').textContent).toContain('연결해야 에이전트가 다시 쓸 수 있다');
  });

  it('끊기 전에 언제까지 통할 수 있는지 말하고, 취소하지 못한 동안은 됐다고 하지 않는다', async () => {
    view = { ...EMPTY, logins: [login('ok')], uses: ['slack'] };
    world({ ops: [] });
    expect((await row()).dataset.state).toBe('ok');
    fireEvent.click(screen.getByTestId('mcp-login-menu-slack'));
    fireEvent.click(await screen.findByText('연결 끊기'));
    expect((await screen.findByRole('dialog')).textContent).toMatch(/취소하지 못하면 최대 .+까지 통할 수 있다/);
    const revoke = { provider: 'slack', what: 'access' as const, reason: 'disconnect', operatorId: null, state: 'wait' as const, until: later(1), tries: 2 };
    view = { ...view, revokes: [revoke] };
    fireEvent.click(screen.getByTestId('confirm-ok'));
    expect((await screen.findByTestId('mcp-login-revoke-slack')).textContent).toMatch(/토큰을 취소하지 못했다.*저절로 다시 시도한다/);
    expect((await row()).dataset.state).toBe('none');
    expect(log).toEqual(['disconnect']);
  });

  it('상태를 못 읽으면 다시 로그인하라고 하지 않는다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let down = false;
    view = { ...EMPTY, logins: [login('relogin')], uses: ['slack'] };
    world({ ops: [], mcpLogins: async () => { if (down) throw new Error('down'); return view; } });
    expect((await row()).dataset.state).toBe('relogin');
    expect(screen.getByTestId('mcp-login-connect-slack').textContent).toBe('다시 로그인');
    down = true;
    await vi.advanceTimersByTimeAsync(10_500);
    await waitFor(async () => expect((await row()).dataset.state).toBe('unknown'));
    expect(screen.queryByTestId('mcp-login-connect-slack')).toBeNull();
  });

  it('옛 로그인을 지웠는데 연결이 없으면 어느 기기에서 지웠는지까지 말한다', async () => {
    view = { ...EMPTY, uses: ['slack'], cleared: [{ provider: 'slack', operatorId: 'mac', accepted: true, at: NOW }] };
    world();
    await waitFor(() => expect(screen.getByTestId('mcp-login-cleared-slack').textContent).toContain('켜져 있던 기기의 slack 로그인은 지웠다'));
    cleanup();
    world({ ops: [op('mac', true)] });
    await waitFor(() => expect(screen.getByTestId('mcp-login-cleared-slack').textContent).toMatch(/^기기의 slack 로그인은 지웠다/));
    cleanup();
    // 켜진 기기가 아직 답하지 않았으면 지웠다고 하지 않는다.
    world({ ops: [op('mac', true), op('air', true)] });
    await waitFor(() => expect(screen.getByTestId('mcp-login-left-slack').textContent).toContain('air'));
    expect(screen.getByTestId('mcp-login-cleared-slack').textContent).not.toContain('지웠다');
  });

  it('다시 켜야 하는 에이전트가 있을 때만 이름을 대고, 쓰는 에이전트는 내 것만 센다', async () => {
    view = { ...EMPTY, logins: [login('ok')], uses: ['slack'], reenable: [{ provider: 'slack', agentId: 'a1' }] };
    world({ ops: [] });
    await waitFor(() => expect(screen.getByTestId('mcp-login-reenable-slack').textContent).toBe('! 에이전트 1개에서 이 도구를 껐다가 다시 켜야 쓸 수 있다: dev'));
    expect((await row()).textContent).toContain('쓰는 에이전트 1');
    cleanup();
    view = { ...view, reenable: [] };
    world({ ops: [] });
    await row();
    expect(screen.queryByTestId('mcp-login-reenable-slack')).toBeNull();
  });

  it('에이전트 설정은 기기 로그인이 없어도 서버 연결을 보여 준다', async () => {
    const agent = (ownerAccountId: string) => ({ id: 'a1', handle: 'dev', displayName: 'dev', ownerAccountId, credentialScope: 'personal', mcpServers: ['slack'], assignment: null }) as unknown as AgentView;
    const show = (v: Partial<McpLoginsView>, owner = 'me') => {
      cleanup(); view = { ...EMPTY, uses: ['slack'], ...v };
      world({ ui: <AgentMcpSection agent={agent(owner)} onUpdated={() => {}} onOpenSection={() => {}} /> });
    };
    show({ logins: [login('ok')] });
    expect(await screen.findByTestId('agent-mcp-ready-slack')).toBeTruthy();
    expect(screen.queryByTestId('agent-mcp-link-slack')).toBeNull();
    show({ logins: [login('ok')], reenable: [{ provider: 'slack', agentId: 'a1' }] });
    expect((await screen.findByTestId('agent-mcp-reenable-slack')).textContent).toBe('△ 껐다가 다시 켜야 쓸 수 있다');
    show({ logins: [login('relogin')] });
    expect((await screen.findByTestId('agent-mcp-auth-slack')).textContent).toBe('✕ 다시 로그인 필요');
    expect(screen.getByTestId('agent-mcp-link-slack')).toBeTruthy();
    show({});
    expect((await screen.findByTestId('agent-mcp-auth-slack')).textContent).toBe('! 로그인 필요');
    // 남의 에이전트는 그 책임자의 연결을 모른다 — 내 연결로 말하지 않는다.
    show({ logins: [login('ok')] }, 'you');
    await screen.findByTestId('agent-mcp-row-slack');
    expect(screen.queryByTestId('agent-mcp-ready-slack')).toBeNull();
  });

  it('다른 기기의 에이전트여도 서버 로그인 도구는 「외부 도구」에서 로그인하라고 한다', async () => {
    const show = (mcpServers: string[]) => {
      cleanup(); view = { ...EMPTY, uses: ['slack'], logins: [login('ok')] };
      const agent = { id: 'a1', handle: 'dev', displayName: 'dev', ownerAccountId: 'me', credentialScope: 'personal', mcpServers, assignment: { operatorId: 'mini' } } as unknown as AgentView;
      world({ ui: <AgentMcpSection agent={agent} onUpdated={() => {}} onOpenSection={() => {}} /> });
    };
    const hint = async () => (await screen.findByTestId('agent-mcp-remote-hint')).textContent;
    show(['slack']);
    await waitFor(async () => expect(await hint()).toBe('서버 로그인을 쓰는 도구는 「외부 도구」에서 로그인한다.'));
    show(['slack', 'rcms']);
    await waitFor(async () => expect(await hint()).toMatch(/그 기기에서 고친다\. 서버 로그인을 쓰는 도구는/));
    show(['rcms']);
    await waitFor(async () => expect(await hint()).toMatch(/그 기기에서 고친다\.$/));
  });
});
