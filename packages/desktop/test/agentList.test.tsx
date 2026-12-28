/** 설정 › 에이전트 목록 — 묶음·거르기·찾기·빈 상태·오류를 가른다. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import type { AgentView } from '@harkroom/shared';
import { AgentList, LIST_PREVIEW } from '../src/components/settings/AgentList';
import type { AgentStateView } from '../src/lib/agentStates';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const agent = (handle: string, over: Partial<AgentView> = {}) => ({
  ...acc(handle, handle, 'agent'), displayName: handle, lastTurnAt: null, ...over,
} as unknown as AgentView);
const st = (agentId: string, state: AgentStateView['state'], over: Partial<AgentStateView> = {}): AgentStateView => ({
  agentId, state, reason: null, since: null, liveTurns: 0, attention: [], ...over,
});
function show(agents: AgentView[], states: AgentStateView[], over: Partial<Parameters<typeof AgentList>[0]> = {}) {
  const props = { onPick: vi.fn(), onRetry: vi.fn() };
  render(<AgentList agents={agents} states={new Map(states.map((s) => [s.agentId, s]))} load="ok" selectedId={null} canCreate {...props} {...over} />);
  return props;
}
beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

describe('AgentList', () => {
  const agents = [agent('ready'), agent('busy'), agent('broken'), agent('rest', { disabled: true })];
  const states = [
    st('ready', 'ready'), st('busy', 'working', { liveTurns: 2 }),
    st('broken', 'ready', { attention: [{ code: 'no_connection' }] }), st('rest', 'resting', { reason: 'disabled' }),
  ];

  it('고칠 것 · 일하는 중 · 부를 수 있음 · 쉬는 중 차례로 묶는다', () => {
    show(agents, states);
    expect([...document.querySelectorAll('[data-testid^="agent-group-"]')].map((e) => e.getAttribute('data-testid')))
      .toEqual(['agent-group-fix', 'agent-group-working', 'agent-group-ready', 'agent-group-resting']);
    expect(screen.getByTestId('agent-card-broken').textContent).toContain('쓸 수 있는 AI 연결 없음');
    expect(screen.getByTestId('agent-card-busy').textContent).toContain('일하는 중 · 스레드 2');
    expect(screen.getByTestId('agent-card-rest').textContent).toContain('사용 중지');
    // 부를 수 있는 것에는 상태를 적지 않는다.
    expect(screen.getByTestId('agent-card-ready').textContent).not.toContain('부를 수 있음');
  });

  it('상태를 모르면 「부를 수 있음」에 섞지 않고 따로 세운다', () => {
    show([agent('ready'), agent('new'), agent('off', { disabled: true })], [st('ready', 'ready'), st('off', 'unknown')], { checking: true });
    const group = screen.getByTestId('agent-group-unknown');
    expect(group.textContent).toContain('상태 확인하는 중 2');
    expect(within(group).getByTestId('agent-card-off').textContent).toContain('확인 안 됨 · 사용 중지');
    expect(within(screen.getByTestId('agent-group-ready')).getAllByTestId(/^agent-card-/)).toHaveLength(1);
  });

  it('고칠 것 안에서 일을 못 하는 것(✗)이 손볼 것(!)보다 위다', () => {
    const tokens = { code: 'old_tokens', count: 1 };
    show([agent('a-tokens'), agent('b-login'), agent('c-off'), agent('d-busy')], [
      st('a-tokens', 'ready', { attention: [tokens] }),
      // 화면이 나중에 더한 막힘이 서버의 옛 토큰 뒤에 와도 막힘을 말한다.
      st('b-login', 'ready', { attention: [tokens, { code: 'no_connection' }] }),
      st('c-off', 'offline', { attention: [{ code: 'device_offline' }] }),
      st('d-busy', 'working', { liveTurns: 1, attention: [tokens] }),
    ]);
    const rows = within(screen.getByTestId('agent-group-fix')).getAllByTestId(/^agent-card-/);
    expect(rows.map((r) => r.getAttribute('data-testid'))).toEqual(['agent-card-b-login', 'agent-card-c-off', 'agent-card-a-tokens']);
    // 막힌 것은 에이전트 화면과 같은 색이다.
    expect(screen.getByTestId('agent-row-state-b-login').innerHTML).toContain('text-danger');
    expect(screen.getByTestId('agent-row-state-a-tokens').innerHTML).toContain('text-warning');
    expect(rows[0]!.textContent).toContain('✗쓸 수 있는 AI 연결 없음');
    expect(rows[1]!.textContent).toContain('✗');
    expect(rows[2]!.textContent).toContain('!');
    const busy = within(screen.getByTestId('agent-group-working')).getByTestId('agent-card-d-busy');
    expect(busy.textContent).toContain('●일하는 중');
  });

  it('일하는 중인데 새 일이 막혔으면 막힌 까닭을 앞에 적는다', () => {
    show([agent('a-busy')], [st('a-busy', 'working', { liveTurns: 1, attention: [{ code: 'no_connection' }] })]);
    expect(screen.getByTestId('agent-card-a-busy').textContent).toContain('✗쓸 수 있는 AI 연결 없음 · 일하는 중');
  });

  it('거르고, 이름으로 찾고, 없으면 없다고 말한다', () => {
    const { onPick } = show(agents, states);
    fireEvent.click(screen.getByTestId('agent-filter-working'));
    expect(screen.queryByTestId('agent-card-ready')).toBeNull();
    fireEvent.click(screen.getByTestId('agent-filter-all'));
    fireEvent.change(screen.getByLabelText('이름으로 찾기'), { target: { value: '@bus' } });
    expect(screen.queryByTestId('agent-card-ready')).toBeNull();
    fireEvent.click(screen.getByTestId('agent-card-busy'));
    expect(onPick).toHaveBeenCalledWith(agents[1]);
    fireEvent.change(screen.getByLabelText('이름으로 찾기'), { target: { value: 'zzz' } });
    expect(screen.getByRole('status').textContent).toContain('zzz');
  });

  it('긴 묶음은 접고, 고칠 것은 접지 않는다', () => {
    const many = Array.from({ length: LIST_PREVIEW + 4 }, (_, i) => agent(`a${String(i).padStart(2, '0')}`));
    show(many, many.map((a) => st(a.id, 'ready')));
    const group = screen.getByTestId('agent-group-ready');
    expect(within(group).getAllByTestId(/^agent-card-/)).toHaveLength(LIST_PREVIEW);
    fireEvent.click(screen.getByText('4개 더 보기'));
    expect(within(group).getAllByTestId(/^agent-card-/)).toHaveLength(LIST_PREVIEW + 4);
    cleanup();
    show(many, many.map((a) => st(a.id, 'offline')));
    expect(within(screen.getByTestId('agent-group-fix')).getAllByTestId(/^agent-card-/)).toHaveLength(LIST_PREVIEW + 4);
  });

  it('읽는 중·못 읽음·없음은 서로 다른 말이다', () => {
    show([], [], { load: 'loading' });
    expect(screen.getByTestId('agent-list-loading')).toBeTruthy();
    cleanup();
    const { onRetry } = show([], [], { load: 'error' });
    fireEvent.click(within(screen.getByRole('alert')).getByRole('button', { name: '다시 시도' }));
    expect(onRetry).toHaveBeenCalled();
    cleanup();
    show([], []);
    expect(screen.getByTestId('agent-list-empty')).toBeTruthy();
  });
});
