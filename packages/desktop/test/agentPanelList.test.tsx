/**
 * 레일 「에이전트」 칸의 목록. 지키는 것: 손볼 것이 위에 오고 · 남의 에이전트는 접속만 말하고 ·
 * 상태를 받기 전과 못 받은 뒤를 「없다」로 그리지 않는다.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AccountView } from '@harkroom/shared';
import { useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { useAuthWarningsStore } from '../src/state/authWarningsStore';
import { setController, type Controller } from '../src/state/controller';
import { AgentPanelList } from '../src/components/AgentPanelList';
import { Workspace } from '../src/components/Workspace';
import type { AgentStateView } from '../src/lib/agentStates';
import { ApiError } from '../src/lib/api';
import { acc, chan, fakeApi } from './helpers/fakeApi';

const me = acc('me', 'mina');
const agent = (id: string, over: Partial<AccountView> = {}) => acc(id, id, 'agent', false, { ownerAccountId: 'me', ...over });
const st = (agentId: string, state: AgentStateView['state'], over: Partial<AgentStateView> = {}): AgentStateView =>
  ({ agentId, state, reason: null, since: null, liveTurns: 0, attention: [], ...over });

const show = (agents: AccountView[], states: AgentStateView[] | Error, over: Record<string, unknown> = {}) => {
  const listAgentStates = vi.fn(async () => {
    if (states instanceof Error) throw states;
    return { agents: states, connectionsChecked: true };
  });
  setController({ listAgentStates } as unknown as Controller);
  useActiveStore.getState().set({ me, accounts: Object.fromEntries([me, ...agents].map((a) => [a.id, a])), online: [], connected: true, runnerStates: {}, ...over });
  const doors = { onOpenAgentConfig: vi.fn(), onOpenProfile: vi.fn(), onOpenClaudeReauth: vi.fn() };
  render(<AgentPanelList {...doors} />);
  return doors;
};
const names = (group: string) => [...screen.getByTestId(`agent-group-${group}`).querySelectorAll('[data-testid^="agent-card-"]')].map((e) => e.getAttribute('data-testid')!.slice(11));

beforeEach(() => { usePrefsStore.getState().setLocale('ko'); useActiveStore.getState().reset(); });
afterEach(() => { cleanup(); useAuthWarningsStore.setState({ warnings: [] }); usePrefsStore.getState().setLocale('system'); });

describe('묶음', () => {
  it('고칠 것 · 일하는 중 · 부를 수 있음 · 쉬는 중으로 나눈다', async () => {
    show(['busy', 'free', 'nap', 'old', 'off', 'lost', 'pend'].map((id) => agent(id)), [
      st('busy', 'working', { liveTurns: 2 }), st('free', 'ready'), st('nap', 'resting'), st('old', 'ready', { attention: [{ code: 'old_tokens', count: 1 }] }),
      st('off', 'offline', { attention: [{ code: 'device_offline' }] }), st('lost', 'unknown'), st('pend', 'stop_pending'),
    ]);
    await screen.findByTestId('agent-group-fix');
    // 막힌 것이 손볼 것보다 위다. 확인 안 된 것을 「부를 수 있음」에 섞지 않는다.
    expect(names('fix')).toEqual(['off', 'lost', 'old']);
    expect(names('working')).toEqual(['busy', 'pend']);
    expect(names('ready')).toEqual(['free']);
    expect(names('resting')).toEqual(['nap']);
    expect(screen.getByTestId('agent-card-busy').textContent).toContain('2곳');
    expect(screen.getByTestId('agent-card-off').textContent).toContain('기기 꺼짐');
    expect(screen.getByTestId('agent-card-lost').textContent).toContain('확인 안 됨');
  });

  it('남의 에이전트는 접속했으면 「켜짐」, 아니면 모두 「꺼짐」이다', async () => {
    show([agent('mine'), agent('on', { ownerAccountId: 'boss' }), agent('off', { ownerAccountId: 'boss', disabled: true })], [st('mine', 'ready')], { online: ['on'] });
    await screen.findByTestId('agent-group-ready');
    expect(names('others')).toEqual(['off', 'on']);
    expect(screen.getByTestId('agent-card-on').textContent).toContain('켜짐');
    expect(screen.getByTestId('agent-card-off').textContent).toContain('꺼짐');
  });

  it('지운 에이전트는 접어 둔다', async () => {
    show([agent('mine'), agent('gone', { deleted: true })], [st('mine', 'ready')]);
    expect(screen.queryByTestId('agent-card-gone')).toBeNull();
    fireEvent.click(screen.getByTestId('agent-deleted-toggle'));
    expect(screen.getByTestId('agent-card-gone')).toBeTruthy();
  });

  it('로그인이 풀린 에이전트는 고칠 것에 서고 [다시 로그인] 이 설정을 연다', async () => {
    useAuthWarningsStore.setState({ warnings: [{ kind: 's2', pool: null, account: null, total: 1, agentIds: ['mine'], atMs: null }] as never });
    const { onOpenClaudeReauth, onOpenAgentConfig } = show([agent('mine')], [st('mine', 'ready')]);
    fireEvent.click(await screen.findByTestId('agent-reauth-mine'));
    expect(names('fix')).toEqual(['mine']);
    expect(onOpenClaudeReauth).toHaveBeenCalled();
    expect(onOpenAgentConfig).not.toHaveBeenCalled();
  });
});

describe('상태를 못 받았을 때', () => {
  it('길이 없는 옛 서버면 접속으로 묶는다', async () => {
    show([agent('on'), agent('off')], new ApiError(404, 'not_found', 'x'), { online: ['on'] });
    await screen.findByTestId('agent-group-ready');
    expect(names('ready')).toEqual(['on']);
    expect(names('fix')).toEqual(['off']);
  });

  it('한 번 실패해도 목록이 비지 않는다', async () => {
    show([agent('on')], new Error('boom'), { online: ['on'] });
    expect(await screen.findByTestId('agent-card-on')).toBeTruthy();
  });

  it('첫 답이 오기 전에는 읽는 중이다 — 접속만 보고 「고칠 것」에 세우지 않는다', () => {
    show([agent('off')], [st('off', 'resting')]);
    expect(screen.getByTestId('agent-panel-loading')).toBeTruthy();
    expect(screen.queryByTestId('agent-group-fix')).toBeNull();
  });
});

describe('앱이 서버와 끊겼을 때', () => {
  const two = [agent('busy'), agent('free'), agent('theirs', { ownerAccountId: 'boss' })];
  const states = [st('busy', 'working', { liveTurns: 1 }), st('free', 'ready')];
  const set = (over: Record<string, unknown>) => act(() => { useActiveStore.getState().set(over); });

  it('짧은 끊김에는 마지막 상태를 그대로 둔다', async () => {
    show(two, states, { online: ['busy', 'free', 'theirs'] });
    await screen.findByTestId('agent-group-working');
    set({ connected: false });
    expect(names('working')).toEqual(['busy']);
    expect(names('ready')).toEqual(['free']);
    expect(screen.getByTestId('agent-card-theirs').textContent).toContain('켜짐');
    expect(screen.queryByTestId('agent-panel-offline')).toBeNull();
  });

  it('길어지면 「고칠 것」이 아니라 모른다고 하고, 까닭은 한 번만 적는다', async () => {
    show(two, states, { online: ['busy', 'free', 'theirs'] });
    await screen.findByTestId('agent-group-working');
    set({ connected: false, link: 'offline' });
    expect(screen.queryByTestId('agent-group-fix')).toBeNull();
    expect(names('unknown')).toEqual(['busy', 'free']);
    expect(screen.getAllByText('이 앱이 서버와 끊겨 지금 상태를 모른다.')).toHaveLength(1);
    expect(screen.getByTestId('agent-card-theirs').textContent).toContain('확인 안 됨');
    set({ connected: true, link: 'online' });
    await screen.findByTestId('agent-group-working');
    expect(screen.queryByTestId('agent-panel-offline')).toBeNull();
  });

  it('다시 붙은 뒤 첫 답이 올 때까지 「확인 안 됨」 목록을 비우지 않는다', async () => {
    show(two, states, { online: ['busy', 'free', 'theirs'] });
    await screen.findByTestId('agent-group-working');
    set({ connected: false, link: 'offline' });
    let answer!: (v: unknown) => void;
    setController({ listAgentStates: () => new Promise((r) => { answer = r; }) } as unknown as Controller);
    set({ connected: true, link: 'online' });
    expect(screen.queryByTestId('agent-panel-loading')).toBeNull();
    expect(names('unknown')).toEqual(['busy', 'free']);
    await act(async () => { answer({ agents: states, connectionsChecked: true }); });
    expect(names('working')).toEqual(['busy']);
    expect(screen.queryByTestId('agent-panel-offline')).toBeNull();
  });

  it('한 번도 붙지 못했으면 모두 꺼졌다고 하지 않는다', async () => {
    show(two, new Error('boom'), { connected: false });
    await screen.findByTestId('agent-group-unknown');
    expect(screen.queryByTestId('agent-group-fix')).toBeNull();
    expect(screen.getByTestId('agent-panel-offline')).toBeTruthy();
  });
});

it('일하는 중에 손볼 것이 있으면 몇 곳인지와 손볼 것을 함께 적는다', async () => {
  show([agent('busy')], [st('busy', 'working', { liveTurns: 1, attention: [{ code: 'old_tokens', count: 1 }] })]);
  const card = await screen.findByTestId('agent-card-busy');
  expect(card.textContent).toContain('1곳');
  expect(card.textContent).toContain('! 옛 접속 토큰');
});

describe('찾기와 누르기', () => {
  it('이름으로 찾고, 없으면 없다고 말한다', async () => {
    show([agent('codex'), agent('forge')], [st('codex', 'ready'), st('forge', 'ready')]);
    await screen.findByTestId('agent-card-codex');
    fireEvent.change(screen.getByTestId('agent-search'), { target: { value: '@cod' } });
    expect(names('ready')).toEqual(['codex']);
    fireEvent.change(screen.getByTestId('agent-search'), { target: { value: 'zzz' } });
    expect(screen.getByRole('status').textContent).toContain('zzz');
  });

  it('설정을 볼 수 있으면 설정이, 아니면 프로필이 열린다', async () => {
    const doors = show([agent('mine'), agent('theirs', { ownerAccountId: 'boss' })], [st('mine', 'ready')]);
    fireEvent.click(await screen.findByTestId('agent-card-mine'));
    fireEvent.click(screen.getByTestId('agent-card-theirs'));
    expect(doors.onOpenAgentConfig).toHaveBeenCalledWith('mine');
    expect(doors.onOpenProfile).toHaveBeenCalledWith('theirs');
  });

  it('하나도 없으면 무엇을 하면 되는지 말한다', () => {
    show([], []);
    expect(screen.getByTestId('agent-panel-empty').textContent).toContain('아직 에이전트가 없다');
  });

  it('배선 — 레일의 에이전트 칸에서 누르면 설정이 그 에이전트로 열린다', async () => {
    const api = fakeApi();
    setController({
      api, listAgentStates: vi.fn(async () => ({ agents: [st('mine', 'ready')], connectionsChecked: true })),
      openChannel: vi.fn(async () => undefined), refreshAccounts: vi.fn(async () => undefined),
      goBack: vi.fn(async () => false), goForward: vi.fn(async () => false),
      openThread: vi.fn(), closeThread: vi.fn(), startDm: vi.fn(), logout: vi.fn(), notifyTyping: vi.fn(), send: vi.fn(), loadOlder: vi.fn(),
    } as unknown as Controller);
    useActiveStore.getState().set({ me, accounts: { me, mine: agent('mine') }, channels: [chan('c1', 'general')], dms: [], online: [], connected: true, activeChannelId: 'c1', runnerStates: {} });
    const onOpenSettings = vi.fn();
    render(<Workspace onLogout={vi.fn()} onOpenSettings={onOpenSettings} />);
    fireEvent.click(screen.getByTestId('rail-agents'));
    fireEvent.click(await screen.findByTestId('agent-card-mine'));
    await waitFor(() => expect(onOpenSettings).toHaveBeenCalledWith('agents', 'mine'));
  });
});
