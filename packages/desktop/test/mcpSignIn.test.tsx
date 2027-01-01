/** 로그인 기록이 없는 도구 — 정의에 `oauth` 가 없는 jira 도 「로그인 필요」를 말하고, 로그인이 필요 없는 도구에는 말하지 않는다. */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import type { AgentView, OperatorMcpStatusEntry, OperatorView } from '@harkroom/shared';
import { McpServersSection } from '../src/components/settings/McpServersSettings';
import { AgentMcpSection } from '../src/components/settings/AgentMcpSection';
import { ApiError } from '../src/lib/api';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setExternalOpener } from '../src/lib/openExternal';
import { acc } from './helpers/fakeApi';

const BASE = 'https://c.example.com';
const def = (name: string, target: string, over: Record<string, unknown> = {}) => ({
  name, source: 'operator', transport: 'http', target, args: [], envKeys: [], headerKeys: [], oauth: false, auth: { state: 'none' }, ...over,
});
const locked = (b: HTMLElement) => b.getAttribute('aria-disabled') === 'true';
const JIRA = def('jira', 'https://mcp.atlassian.com/v2/mcp');
const SLACK = def('slack', 'https://mcp.slack.com/mcp', { oauth: true });
const DOCS = def('docs', 'https://docs.example.com/mcp', { oauth: true });
const op = (id: string, name: string, mcp?: OperatorMcpStatusEntry[]) => ({
  id, ownerAccountId: 'me', name, createdAt: '', lastSeenAt: '2026-10-21T03:30:00Z', revokedAt: null, online: true, version: '0.5.0',
  ...(mcp ? { status: { turns: { running: 0, max: null }, mcp, receivedAt: '' } } : {}),
}) as OperatorView;
const agentAt = (operatorId: string, mcpServers: string[]) => ({
  ...acc('a1', 'dev', 'agent', false, { ownerAccountId: 'me' }), invokeScope: 'owner', credentialScope: 'personal', invokers: [], delegates: [],
  assignment: { agentId: 'a1', operatorId, assignedBy: 'me', assignedAt: '' }, mcpServers,
}) as unknown as AgentView;

let auths: unknown[];
/** `serverLogin` — 서버가 로그인을 맡는 기능이 켜졌나. 꺼진 서버는 길이 없어 404 다. `down` 이면 상태를 읽지 못한다. */
function setup(names: string[], local: unknown[], over: { remote?: OperatorMcpStatusEntry[]; serverLogin?: boolean | 'down' | (() => Promise<unknown>); uses?: string[]; refuse?: string } = {}) {
  auths = [];
  (globalThis as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {
    invoke: async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'operator_mcp_list') return { servers: local };
      if (cmd === 'operator_agents_list') return { communities: [{ baseUrl: BASE, registered: true, operatorId: 'op-mac', agents: {} }] };
      if (cmd === 'operator_mcp_auth') { auths.push(args); if (over.refuse) throw over.refuse; return { authUrl: 'https://auth.example.com/authorize' }; }
      return {};
    },
  };
  setController({
    api: {
      baseUrl: BASE,
      mcpLogins: async () => {
        if (!over.serverLogin) throw new ApiError(404, 'unknown', 'HTTP 404');
        if (typeof over.serverLogin === 'function') return over.serverLogin();
        if (over.serverLogin === 'down') throw new ApiError(500, 'internal', 'HTTP 500');
        return { logins: [], uses: over.uses ?? [], cleared: [], revokes: [] };
      },
    },
    mcpServers: async () => names.map((name) => ({ name, credentialKind: 'personal', createdBy: null, createdAt: '' })),
    listAgents: async () => [],
    operators: async () => [op('op-mac', 'mac'), ...(over.remote ? [op('op-vm', 'vm', over.remote)] : [])],
  } as unknown as Controller);
}

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko'); resetCommunityRegistry(); useActiveStore.getState().reset();
  useActiveStore.setState({ me: { ...acc('me', 'me'), capabilities: [] } } as never);
  setExternalOpener({ open: async () => {} });
});
afterEach(() => {
  vi.useRealTimers();
  usePrefsStore.getState().setLocale('system'); cleanup(); setExternalOpener(null);
  delete (globalThis as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});

describe('외부 도구 — 이 맥 칸', () => {
  it.each([
    ['ko', 'internal: server_login: jira 는 옮겼다', '로그인을 시작하지 못했다: 이 도구는 서버 로그인을 쓴다. 「서버 로그인 그만 쓰기」를 방금 눌렀으면 잠시 뒤 다시 한다.'],
    ['en', 'internal: server_login: jira 는 옮겼다', 'could not start sign-in: this tool uses server sign-in. If you just chose “Stop using server sign-in”, try again in a moment.'],
    ['ko', 'internal: 다른 까닭', '로그인을 시작하지 못했다: internal: 다른 까닭'],
  ] as const)('오퍼레이터가 로그인 시작을 거절하면 까닭을 적는다 (%s, %s)', async (locale, refuse, text) => {
    usePrefsStore.getState().setLocale(locale);
    setup(['jira'], [JIRA], { refuse });
    render(<McpServersSection />);
    const button = await screen.findByTestId('agent-mcp-auth-start-jira');
    await waitFor(() => expect(locked(button)).toBe(false));
    fireEvent.click(button);
    expect(await screen.findByText(text)).toBeTruthy();
  });

  it('오류는 누른 도구의 칸 안에만 보이고, 다시 누르면 앞 오류를 지운다', async () => {
    const over: Parameters<typeof setup>[2] = { refuse: 'internal: 다른 까닭' };
    setup(['docs', 'jira'], [DOCS, JIRA], over);
    render(<McpServersSection />);
    const button = await screen.findByTestId('agent-mcp-auth-start-jira');
    await waitFor(() => expect(locked(button)).toBe(false));
    fireEvent.click(button);
    const alert = await screen.findByRole('alert');
    expect(screen.getByTestId('mcp-server-local-jira').contains(alert)).toBe(true);
    expect(alert.textContent).toContain('✕');
    over.refuse = undefined;
    fireEvent.click(button);
    expect(screen.queryByRole('alert')).toBeNull();
    await waitFor(() => expect(screen.getByTestId('agent-mcp-auth-jira').textContent).toContain('기다리는 중'));
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it.each([
    ['고칠 수 있는 정의', {}],
    ['고칠 수 없는 정의(~/.claude.json)', { source: 'claude' }],
  ])('로그인을 시작해 [로그인] 이 사라져도 초점은 그 칸에 남는다 (%s)', async (_, more) => {
    setup(['docs'], [{ ...DOCS, ...more }]);
    render(<McpServersSection />);
    const button = await screen.findByTestId('agent-mcp-auth-start-docs');
    button.focus();
    fireEvent.click(button);
    await waitFor(() => expect(screen.queryByTestId('agent-mcp-auth-start-docs')).toBeNull());
    expect(screen.getByTestId('mcp-server-local-docs').contains(document.activeElement)).toBe(true);
  });

  it.each([false, true])('jira 는 로그인이 없으면 「로그인 필요」와 [로그인] 을 보인다 (서버 로그인 기능 %s)', async (serverLogin) => {
    setup(['jira'], [JIRA], { serverLogin });
    render(<McpServersSection />);
    const button = await screen.findByTestId('agent-mcp-auth-start-jira');
    if (serverLogin) await screen.findByTestId('mcp-login-jira');
    else expect(screen.queryByTestId('mcp-login-jira')).toBeNull();
    expect(button.textContent).toBe('로그인');
    expect(screen.getByTestId('agent-mcp-auth-jira').textContent).toContain('로그인 필요');
    fireEvent.click(screen.getByTestId('agent-mcp-auth-start-jira'));
    await waitFor(() => expect(auths).toContainEqual(expect.objectContaining({ action: 'start', name: 'jira' })));
  });

  it('jira 의 [편집] 은 ⋯ 로 옮겨 간다 — 「로그인」은 두 번 나오지 않는다', async () => {
    setup(['jira'], [JIRA]);
    render(<McpServersSection />);
    await screen.findByTestId('agent-mcp-auth-start-jira');
    expect(screen.queryByTestId('mcp-cell-primary-jira')).toBeNull();
    fireEvent.click(screen.getByTestId('mcp-cell-menu-jira'));
    expect((await screen.findAllByRole('menuitem')).map((x) => x.textContent)).toEqual(['편집', '이 맥에서 지우기']);
  });

  it.each([
    ['로그인을 요구하는지 모르는 도구', def('docs', 'https://docs.example.com/mcp')],
    ['이름만 jira 이고 주소가 다른 것', def('jira', 'https://jira.example.com/mcp')],
    ['암호화하지 않는 주소의 jira', def('jira', JIRA.target.replace('https:', 'http:'))],
    ['헤더로 인증하는 jira', def('jira', JIRA.target, { headerKeys: ['Authorization'] })],
    ['로컬 명령', def('jira', '/opt/jira-mcp', { transport: 'stdio', auth: undefined })],
  ])('%s 에는 말하지 않는다', async (_, entry) => {
    setup([entry.name], [entry]);
    render(<McpServersSection />);
    await waitFor(() => expect(screen.getByTestId(`mcp-server-local-${entry.name}`).textContent).toContain(entry.target.replace(/^https?:\/\//, '')));
    expect(screen.queryByTestId(`agent-mcp-auth-${entry.name}`)).toBeNull();
    expect(screen.queryByTestId(`agent-mcp-auth-start-${entry.name}`)).toBeNull();
  });
});

describe('다른 기기와 에이전트 화면도 같은 판정이다', () => {
  const at = (name: string, over: Partial<OperatorMcpStatusEntry> = {}): OperatorMcpStatusEntry =>
    ({ name, defined: true, source: 'operator', transport: 'http', oauth: false, auth: 'none', ...over });

  it('다른 기기의 jira 는 접힌 줄과 칸에 적고, 다른 도구는 적지 않는다', async () => {
    setup(['jira', 'docs'], [], { remote: [at('jira'), at('docs')] });
    render(<McpServersSection />);
    expect((await screen.findByTestId('mcp-others-trouble-jira')).textContent).toBe('! vm: 로그인 필요');
    fireEvent.click(screen.getByTestId('mcp-others-jira'));
    expect(screen.getByTestId('mcp-remote-auth-jira').textContent).toContain('로그인 필요');
    fireEvent.click(screen.getByTestId('mcp-others-docs'));
    expect(screen.queryByTestId('mcp-others-trouble-docs')).toBeNull();
    expect(screen.queryByTestId('mcp-remote-auth-docs')).toBeNull();
  });

  it('다른 기기의 ~/.claude.json 정의는 헤더로 인증할 수 있어 말하지 않는다', async () => {
    setup(['jira'], [], { remote: [at('jira', { source: 'claude' })] });
    render(<McpServersSection />);
    await screen.findByTestId('mcp-others-jira');
    expect(screen.queryByTestId('mcp-others-trouble-jira')).toBeNull();
  });

  it.each(['op-mac', 'op-vm'])('에이전트 화면(%s): jira 는 「로그인 필요」, 다른 도구는 「설정됨」', async (where) => {
    setup(['jira', 'docs'], [JIRA, def('docs', 'https://docs.example.com/mcp')], { remote: [at('jira'), at('docs')] });
    render(<AgentMcpSection agent={agentAt(where, ['jira', 'docs'])} onUpdated={vi.fn()} />);
    expect((await screen.findByTestId('agent-mcp-auth-jira')).textContent).toContain('로그인 필요');
    expect(screen.getByTestId('agent-mcp-configured-docs').textContent).toBe('설정됨');
  });
});

describe('서버 로그인 상태를 처음부터 못 읽었다', () => {
  const at = (name: string, over: Partial<OperatorMcpStatusEntry> = {}): OperatorMcpStatusEntry =>
    ({ name, defined: true, source: 'operator', transport: 'http', oauth: true, auth: 'none', ...over });

  it.each([['none', { state: 'none' }], ['expired', { state: 'expired' }]])('이 맥 칸(%s): slack·jira 는 「상태 모름」이고 [로그인] 이 어디에도 없다', async (_, auth) => {
    setup(['slack', 'jira'], [{ ...SLACK, auth }, { ...JIRA, auth }], { serverLogin: 'down' });
    render(<McpServersSection />);
    for (const name of ['slack', 'jira']) {
      await waitFor(() => expect(screen.getByTestId(`agent-mcp-auth-${name}`).textContent).toContain('?상태 모름'));
      expect(screen.queryByTestId(`agent-mcp-auth-start-${name}`)).toBeNull();
      fireEvent.click(screen.getByTestId(`mcp-cell-menu-${name}`));
      expect((await screen.findAllByRole('menuitem')).map((x) => x.textContent).filter((x) => x?.includes('로그인'))).toEqual([]);
      fireEvent.click(screen.getByTestId(`mcp-cell-menu-${name}`));
    }
  });

  it('서버가 로그인을 맡지 않는 도구와 이미 로그인된 칸은 그대로다', async () => {
    setup(['docs', 'jira'], [DOCS, { ...JIRA, auth: { state: 'ok' } }], { serverLogin: 'down' });
    render(<McpServersSection />);
    expect(await screen.findByTestId('agent-mcp-auth-start-docs')).toBeTruthy();
    expect(screen.getByTestId('agent-mcp-auth-jira').textContent).toContain('로그인됨');
    expect(locked(screen.getByTestId('agent-mcp-auth-start-docs'))).toBe(false);
  });

  it('다른 기기 칸도 「상태 모름」이고 접힌 줄에 손볼 기기로 적지 않는다', async () => {
    setup(['slack'], [], { remote: [at('slack')], serverLogin: 'down' });
    render(<McpServersSection />);
    fireEvent.click(await screen.findByTestId('mcp-others-slack'));
    await waitFor(() => expect(screen.getByTestId('mcp-remote-auth-slack').textContent).toContain('?상태 모름'));
    expect(screen.getByTestId('mcp-remote-auth-slack').title).toContain('읽지 못했다');
    expect(screen.getByTestId('mcp-remote-auth-slack').querySelector('.text-fg-muted.inline-flex')).toBeTruthy();
    expect(screen.queryByTestId('mcp-others-trouble-slack')).toBeNull();
  });

  it.each(['op-mac', 'op-vm'])('에이전트 화면(%s)도 「상태 모름」이다', async (where) => {
    setup(['slack'], [SLACK], { remote: [at('slack')], serverLogin: 'down' });
    render(<AgentMcpSection agent={agentAt(where, ['slack'])} onUpdated={vi.fn()} />);
    await waitFor(() => expect(screen.getByTestId('agent-mcp-unknown-slack').textContent).toBe('? 상태 모름'));
    // 기기 목록을 읽기 전에도 「상태 모름」이다 — 까닭이 붙을 때까지 기다린다.
    await waitFor(() => expect(screen.getByTestId('agent-mcp-unknown-slack').title).toContain('읽지 못했다'));
    expect(screen.getByTestId('agent-mcp-unknown-slack').className).toBe('text-fg-muted');
    expect(screen.queryByTestId('agent-mcp-auth-slack')).toBeNull();
  });

  it('다시 읽히면 스스로 풀린다 — 화면을 다시 열지 않아도 된다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const over: { serverLogin: boolean | 'down'; uses: string[] } = { serverLogin: 'down', uses: ['jira'] };
    setup(['jira'], [JIRA], over);
    render(<McpServersSection />);
    await waitFor(() => expect(screen.getByTestId('agent-mcp-auth-jira').textContent).toContain('상태 모름'));
    over.serverLogin = true;
    await vi.advanceTimersByTimeAsync(10_500);
    expect((await screen.findByTestId('mcp-login-jira')).dataset.state).toBe('none');
    expect(screen.queryByTestId('mcp-server-local-jira')).toBeNull();
  });
});

describe('서버 로그인을 쓰지 않는다고 확인된 뒤에만 이 기기에서 로그인한다', () => {
  const view = (uses: string[] = []) => ({ logins: [], uses, cleared: [], revokes: [] });
  const OK = { state: 'ok' };
  const starts = () => auths.filter((a) => (a as { action?: string }).action === 'start');
  const startButton = (name: string) => screen.getByTestId(`agent-mcp-auth-start-${name}`) as HTMLButtonElement;
  const again = async (name: string) => {
    if (screen.queryAllByRole('menuitem').length === 0) fireEvent.click(screen.getByTestId(`mcp-cell-menu-${name}`));
    return (await screen.findAllByRole('menuitem')).find((x) => x.textContent?.startsWith('다시 로그인')) as HTMLButtonElement;
  };

  it('첫 답이 오기 전에는 [로그인] 을 누를 수 없고, 답이 오면 풀린다', async () => {
    let answer!: (v: unknown) => void;
    setup(['slack', 'jira', 'docs'], [SLACK, JIRA, DOCS], { serverLogin: () => new Promise((r) => { answer = r; }) });
    render(<McpServersSection />);
    await screen.findByTestId('agent-mcp-auth-start-docs');
    expect(locked(startButton('docs'))).toBe(false);
    for (const name of ['slack', 'jira']) {
      expect(locked(startButton(name))).toBe(true);
      expect(startButton(name).title).toContain('확인하는 중');
      fireEvent.click(startButton(name));
    }
    expect(starts()).toEqual([]);
    answer(view());
    await waitFor(() => expect(locked(startButton('jira'))).toBe(false));
    fireEvent.click(startButton('jira'));
    await waitFor(() => expect(starts()).toHaveLength(1));
  });

  it('첫 답이 늦으면 막힌 까닭을 글자로도 보이고, 답이 오면 지운다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let answer!: (v: unknown) => void;
    setup(['jira', 'docs'], [JIRA, DOCS], { serverLogin: () => new Promise((r) => { answer = r; }) });
    render(<McpServersSection />);
    await screen.findByTestId('agent-mcp-auth-start-jira');
    expect(screen.queryByTestId('mcp-cell-lock-jira')).toBeNull();
    await vi.advanceTimersByTimeAsync(1_500);
    const note = await screen.findByTestId('mcp-cell-lock-jira');
    expect(note.textContent).toContain('확인하는 중');
    expect(startButton('jira').getAttribute('aria-describedby')).toBe(note.id);
    expect(screen.queryByTestId('mcp-cell-lock-docs')).toBeNull();
    answer(view());
    await waitFor(() => expect(screen.queryByTestId('mcp-cell-lock-jira')).toBeNull());
  });

  it('첫 답이 오기 전에는 로그인된 칸의 「다시 로그인」도 누를 수 없다', async () => {
    let answer!: (v: unknown) => void;
    setup(['slack'], [{ ...SLACK, auth: OK }], { serverLogin: () => new Promise((r) => { answer = r; }) });
    render(<McpServersSection />);
    await screen.findByTestId('agent-mcp-auth-slack');
    const item = await again('slack');
    expect(item.disabled).toBe(true);
    expect(item.textContent).toContain('확인하는 중');
    fireEvent.click(item);
    expect(starts()).toEqual([]);
    answer(view());
    await waitFor(async () => expect((await again('slack')).disabled).toBe(false));
  });

  it.each(['slack', 'jira'])('못 읽는 동안 로그인된 %s 의 「다시 로그인」은 까닭과 함께 막힌다', async (name) => {
    setup([name], [{ ...(name === 'slack' ? SLACK : JIRA), auth: OK }], { serverLogin: 'down' });
    render(<McpServersSection />);
    await screen.findByTestId(`agent-mcp-auth-${name}`);
    await waitFor(async () => expect((await again(name)).textContent).toContain('읽지 못했다'));
    const item = await again(name);
    expect(item.disabled).toBe(true);
    fireEvent.click(item);
    expect(starts()).toEqual([]);
  });

  it('읽힌 뒤에 다시 못 읽게 돼도 막고, 읽히면 풀린다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const over: { serverLogin: boolean | 'down' } = { serverLogin: true };
    setup(['jira'], [JIRA], over);
    render(<McpServersSection />);
    await screen.findByTestId('mcp-login-jira');
    expect(locked(startButton('jira'))).toBe(false);
    startButton('jira').focus();
    over.serverLogin = 'down';
    await vi.advanceTimersByTimeAsync(10_500);
    await waitFor(() => expect(locked(startButton('jira'))).toBe(true));
    expect(startButton('jira').title).toContain('읽지 못했다');
    // 막혀도 키보드 초점은 그 버튼에 남는다. 까닭은 위 서버 로그인 줄이 말하므로 칸에 되풀이하지 않는다.
    expect(startButton('jira').disabled).toBe(false);
    expect(document.activeElement).toBe(startButton('jira'));
    await vi.advanceTimersByTimeAsync(1_500);
    expect(screen.queryByTestId('mcp-cell-lock-jira')).toBeNull();
    fireEvent.click(startButton('jira'));
    expect(starts()).toEqual([]);
    over.serverLogin = true;
    await vi.advanceTimersByTimeAsync(10_500);
    await waitFor(() => expect(locked(startButton('jira'))).toBe(false));
  });

  it('답이 간격보다 늦어도 버리지 않는다 — 앞 물음이 끝난 뒤에 다시 묻는다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let asked = 0;
    let running = 0;
    let most = 0;
    setup(['jira'], [JIRA], { serverLogin: async () => {
      asked += 1; running += 1; most = Math.max(most, running);
      const first = asked === 1;
      if (!first) await new Promise((r) => { setTimeout(r, 15_000); });
      running -= 1;
      if (first) throw new ApiError(500, 'internal', 'HTTP 500');
      return view(['jira']);
    } });
    render(<McpServersSection />);
    await waitFor(() => expect(screen.getByTestId('agent-mcp-auth-jira').textContent).toContain('상태 모름'));
    await vi.advanceTimersByTimeAsync(10_500);
    expect(asked).toBe(2);
    await vi.advanceTimersByTimeAsync(12_000);
    expect(asked).toBe(2);
    await vi.advanceTimersByTimeAsync(4_000);
    expect((await screen.findByTestId('mcp-login-jira')).dataset.state).toBe('none');
    await vi.advanceTimersByTimeAsync(10_500);
    expect(asked).toBe(3);
    expect(most).toBe(1);
  });

  it('화면을 떠나면 더 묻지 않고, 기능이 없는 서버에는 다시 묻지 않는다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let asked = 0;
    setup(['jira'], [JIRA], { serverLogin: async () => { asked += 1; return view(); } });
    const shown = render(<McpServersSection />);
    await screen.findByTestId('mcp-login-jira');
    shown.unmount();
    await vi.advanceTimersByTimeAsync(30_000);
    expect(asked).toBe(1);
    setup(['jira'], [JIRA], { serverLogin: async () => { asked += 1; throw new ApiError(404, 'unknown', 'HTTP 404'); } });
    render(<McpServersSection />);
    await waitFor(() => expect(locked(startButton('jira'))).toBe(false));
    await vi.advanceTimersByTimeAsync(30_000);
    expect(asked).toBe(2);
  });
});

describe('접힌 「다른 기기」 줄의 표지는 펼친 칸과 같다', () => {
  it.each([
    ['none', '!', '로그인 필요', 'text-warning'],
    ['expired', '✕', '만료', 'text-danger'],
    ['rejected', '✕', '', 'text-danger'],
    ['error', '✕', '', 'text-danger'],
  ])('%s 는 「%s」', async (auth, mark, word, tone) => {
    setup(['jira'], [], { remote: [{ name: 'jira', defined: true, source: 'operator', transport: 'http', oauth: true, auth } as OperatorMcpStatusEntry] });
    render(<McpServersSection />);
    const line = await screen.findByTestId('mcp-others-trouble-jira');
    expect(line.textContent!.startsWith(`${mark} vm: ${word}`)).toBe(true);
    expect(line.className).toContain(tone);
    fireEvent.click(screen.getByTestId('mcp-others-jira'));
    expect(screen.getByTestId('mcp-remote-auth-jira').querySelector(`.${tone}`)!.textContent!.startsWith(mark)).toBe(true);
  });
});

describe('표지는 두 화면이 같고 색을 가려도 갈린다', () => {
  it.each([
    ['none', '!', '로그인 필요', '로그인 필요', 'text-warning'],
    ['expired', '✕', '만료 — 다시 로그인해야 한다', '로그인 만료', 'text-danger'],
  ])('%s 는 「%s」', async (state, mark, cellWord, word, tone) => {
    setup(['docs'], [{ ...DOCS, auth: { state } }]);
    render(<McpServersSection />);
    const cell = await screen.findByTestId('agent-mcp-auth-docs');
    expect(cell.querySelector(`.${tone}`)!.textContent).toBe(`${mark}${cellWord}`);
    cleanup();
    render(<AgentMcpSection agent={agentAt('op-mac', ['docs'])} onUpdated={vi.fn()} />);
    const line = await screen.findByTestId('agent-mcp-auth-docs');
    expect(line.textContent).toBe(`${mark} ${word}`);
    expect(line.className).toBe(tone);
  });
});
