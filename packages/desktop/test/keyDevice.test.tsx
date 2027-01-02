/** API 키를 넣거나 줄 때 이 컴퓨터의 기기 id 를 함께 보낸다 — 모르거나 옛 서버면 보내지 않고, 키 넣기는 그대로 된다. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

import { AddExecKeyForm } from '../src/components/settings/ExecKeyForms';
import { AddKeyPanel, KeyLines } from '../src/components/settings/ConnectionKeys';
import { ApiClient, type ExecKeyRow } from '../src/lib/api';
import type { Controller } from '../src/state/controller';
import { setController } from '../src/state/controller';
import { useActiveStore, useCommunityRegistry } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const URL_A = 'https://a.example.com';
const DEVICE = '00000000-0000-4000-8000-00000000000d';
const VALUE = 'test-key-value-000';
const KEY: ExecKeyRow = { id: 'k1', name: 'exec-anthropic-1', baseUrl: 'https://api.anthropic.com', provider: 'anthropic', harnesses: ['claude-code'], kept: true, secretId: 's1', agentIds: [] };
const tauri = globalThis as unknown as { __TAURI_INTERNALS__?: unknown };
const registry = useCommunityRegistry.getState();

/** 서버로 나간 쓰기 요청(경로·본문)을 모은다. `refuse` 면 기기가 실린 요청을 서버처럼 거절한다. */
function server({ version = '0.5.715' as string | null, device = DEVICE as string | null, refuse = null as null | { status: number; message: string }, recorded = true } = {}) {
  const sent: { path: string; body: Record<string, unknown> | null }[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string, init: RequestInit) => {
    const path = new URL(url).pathname;
    const reply = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
    if (init.method === 'GET') return reply(200, { agents: [{ agentId: 'a1', has: false, newHarness: null, grantsToSuspend: 0, secretsToSuspend: 0 }] });
    const body = init.body ? JSON.parse(String(init.body)) as Record<string, unknown> : null;
    sent.push({ path, body });
    if (refuse && body && 'operatorId' in body) return reply(refuse.status, { error: { code: 'invalid', message: refuse.message } });
    const given = { agentId: 'a1', already: false, newHarness: null, grantsSuspended: 0, deviceRecorded: recorded };
    return init.method === 'PUT' ? reply(200, given) : reply(201, { id: 'k9', deviceRecorded: recorded, agents: [given] });
  }));
  if (device !== null) {
    tauri.__TAURI_INTERNALS__ = {
      invoke: async (cmd: string) => (cmd === 'operator_agents_list' ? { communities: [{ baseUrl: URL_A, registered: true, operatorId: device }] } : {}),
    };
  }
  useCommunityRegistry.setState({ entries: [{ ...registry.entries[0]!, id: 'c-a', baseUrl: URL_A }], activeId: 'c-a' });
  setController({ api: new ApiClient(URL_A, 'tok'), operators: vi.fn(async () => []), listAgents: vi.fn(async () => []) } as unknown as Controller);
  useActiveStore.getState().set({
    me: acc('u1', 'hana'), accounts: { u1: acc('u1', 'hana'), a1: acc('a1', 'planner') }, serverVersion: version === null ? null : { version },
  } as never);
  return sent;
}
/** 기기 id 를 읽는 것이 끝나기를 기다린다. */
const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 0)); });
const type = () => fireEvent.change(screen.getByLabelText('키'), { target: { value: VALUE } });

/** 키를 넣거나 주는 세 자리. */
const ways = {
  async enter() {
    const done = vi.fn();
    render(<AddKeyPanel central onClose={vi.fn()} onUnsure={vi.fn()} onAdded={done} />);
    fireEvent.click(within(await screen.findByTestId('ai-key-agent-a1')).getByRole('checkbox'));
    await settle();
    type();
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(done).toHaveBeenCalled());
  },
  async give(onOpenAgent?: (id: string) => void) {
    const done = vi.fn(async () => undefined);
    render(<KeyLines keys={[KEY]} onChanged={done} onDeleting={vi.fn()} onOpenAgent={onOpenAgent} />);
    fireEvent.click(screen.getByRole('button', { name: /에이전트에게 주기/ }));
    fireEvent.click(within(await screen.findByTestId('ai-key-agent-a1')).getByRole('checkbox'));
    await settle();
    fireEvent.click(screen.getByRole('button', { name: '저장' }));
    await waitFor(() => expect(done).toHaveBeenCalled());
    expect(screen.getByTestId('ai-key-note-k1').textContent).toContain('바꿨다');
  },
  async enterForAgent() {
    const done = vi.fn();
    render(<AddExecKeyForm agentId="a1" harness="claude-code" lineNumber={1} unset={false} onDone={done} />);
    await settle();
    type();
    fireEvent.click(screen.getByText('넣기'));
    await waitFor(() => expect(done).toHaveBeenCalledWith(true, 'k9'));
  },
};
const cases = [['enter', '/exec/keys'], ['give', '/exec/keys/k1/agents/a1'], ['enterForAgent', '/exec/agents/a1/keys']] as const;

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  delete tauri.__TAURI_INTERNALS__;
  useActiveStore.getState().reset();
  useCommunityRegistry.setState(registry, true);
  usePrefsStore.getState().setLocale('system');
});

describe.each(cases)('%s', (way, path) => {
  it('이 컴퓨터의 기기 id 를 싣는다', async () => {
    const sent = server();
    await ways[way]();
    expect(sent.map((s) => [s.path, s.body?.operatorId])).toEqual([[path, DEVICE]]);
  });

  it.each([
    ['기기 id 가 없으면', { device: null }],
    ['칸을 모르는 옛 서버면', { version: '0.5.683' }],
    ['적었는지 알려 주지 않는 서버면', { version: '0.5.709' }],
    ['서버 판을 모르면', { version: null }],
  ])('%s 칸을 싣지 않고 그대로 된다', async (_name, over) => {
    const sent = server(over);
    await ways[way]();
    expect(sent.map((s) => s.path)).toEqual([path]);
    expect(sent[0]!.body ?? {}).not.toHaveProperty('operatorId');
  });

  it('deviceRecorded 가 거짓이어도 키 넣기는 된 것이고 다시 보내지 않는다', async () => {
    const sent = server({ recorded: false });
    await ways[way]();
    expect(sent).toHaveLength(1);
  });
});

it.each([[400, 'operatorId: invalid'], [400, 'value: invalid'], [409, 'operatorId: invalid'], [500, 'operatorId: boom']])('거절(%i %s)은 기기 없이 다시 보내지 않는다', async (status, message) => {
  const sent = server({ refuse: { status, message } });
  await expect(new ApiClient(URL_A, 'tok').enterExecKey('anthropic', VALUE, ['a1'], DEVICE)).rejects.toMatchObject({ status });
  expect(sent).toHaveLength(1);
});

it('서버가 이 기기를 받지 않으면 키가 아니라 기기 탓이라고 적고 넣은 것으로 치지 않는다', async () => {
  const sent = server({ refuse: { status: 400, message: 'operatorId: invalid' } });
  const done = vi.fn();
  render(<AddExecKeyForm agentId="a1" harness="claude-code" lineNumber={1} unset={false} onDone={done} />);
  await settle();
  type();
  fireEvent.click(screen.getByText('넣기'));
  expect((await screen.findByTestId('exec-key-failed')).textContent).toContain('내 기기로 등록돼 있지 않다');
  expect(sent).toHaveLength(1);
  expect(done).not.toHaveBeenCalled();
});

it('「AI 연결」에서도 기기 탓이면 키를 다시 붙여 넣으라고 하지 않고 괄호를 겹치지 않는다', async () => {
  server({ refuse: { status: 400, message: 'operatorId: invalid' } });
  render(<AddKeyPanel central onClose={vi.fn()} onUnsure={vi.fn()} onAdded={vi.fn()} />);
  await screen.findByTestId('ai-key-agent-a1');
  await settle();
  type();
  fireEvent.click(screen.getByTestId('ai-key-submit'));
  expect((await screen.findByTestId('ai-key-add-failed')).textContent).toBe('넣지 못했다 — 아무것도 바뀌지 않았다. 이 컴퓨터는 내 기기로 등록돼 있지 않다. 다른 계정이 등록했거나 지워졌다.');
});

describe('쓸 기기가 안 적힌 채 준 키', () => {
  const NEW = '0.5.788';
  it.each([
    ['기기 id 가 없으면 알린다', { version: NEW, device: null, recorded: false }, ['a1']],
    ['적혔으면 알리지 않는다', { version: NEW }, []],
    ['기기를 고를 수 없는 서버면 고르라고 하지 않는다', { version: '0.5.787', device: null, recorded: false }, []],
  ])('넣을 때 — %s', async (_name, over, want) => {
    server(over);
    const done = vi.fn();
    render(<AddKeyPanel central onClose={vi.fn()} onUnsure={vi.fn()} onAdded={done} />);
    fireEvent.click(within(await screen.findByTestId('ai-key-agent-a1')).getByRole('checkbox'));
    await settle();
    type();
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(done).toHaveBeenCalledWith(expect.objectContaining({ noDevice: want })));
  });

  it.each([[NEW, true], ['0.5.787', false]])('저장된 키를 줄 때 — 서버 %s', async (version, told) => {
    server({ version, device: null, recorded: false });
    const open = vi.fn();
    await ways.give(open);
    const link = screen.queryByRole('button', { name: 'planner 설정 열기' });
    if (link) fireEvent.click(link);
    expect(open.mock.calls).toEqual(told ? [['a1#run']] : []);
    const said = screen.queryByTestId('ai-key-no-device')?.textContent ?? '';
    expect(said.includes('planner: 쓸 기기가 아직 없으니 에이전트 설정의 「기기 고르기」에서 고른다')).toBe(told);
  });

  it.each([
    [{ version: NEW, device: null }, '여기서는 쓸 기기를 고를 수 없다'],
    [{ version: NEW }, '쓸 기기로 이 컴퓨터가 적힌다'],
    [{ version: '0.5.787' }, '내 기기 전부에서 쓴다'],
  ])('넣기 전 안내 — %j', async (over, want) => {
    server(over);
    render(<AddExecKeyForm agentId="a1" harness="claude-code" lineNumber={1} unset={false} onDone={vi.fn()} />);
    await settle();
    expect(screen.getByTestId('exec-key-preview-device').textContent).toContain(want);
  });
});
