/** 설정 › AI 연결의 API 키 — 한곳에서 넣고 주고 바꾸고 지운다. 길이 없는 서버에서는 에이전트를 골라 넣는다. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

import { ProviderAccountsSettings } from '../src/components/settings/ProviderAccountsSettings';
import { ApiError, type ExecCredentialRow, type ExecKeyEdit, type ExecKeyImpact, type ExecKeyRow, type ExecKeySettings } from '../src/lib/api';
import type { Controller } from '../src/state/controller';
import { setController } from '../src/state/controller';
import { useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const VALUE = 'test-key-value-000';
const key = (extra: Partial<ExecKeyRow> = {}): ExecKeyRow => ({
  id: 'k1', name: 'exec-anthropic-1', baseUrl: 'https://api.anthropic.com', provider: 'anthropic', harnesses: ['claude-code'], kept: true, secretId: 's1', agentIds: [], ...extra,
});
const hit = (agentId: string, extra: Partial<ExecKeyImpact> = {}): ExecKeyImpact => ({ agentId, has: false, newHarness: null, grantsToSuspend: 0, secretsToSuspend: 0, ...extra });
const IMPACT = [hit('a1'), hit('a2', { newHarness: 'codex', grantsToSuspend: 4, secretsToSuspend: 3 })];

function setup(over: Record<string, unknown> = {}, { isAdmin = false, agents = [] as unknown[] } = {}) {
  const api = {
    baseUrl: 'https://example.com',
    execCredentials: vi.fn(async () => [] as ExecCredentialRow[]),
    execKeys: vi.fn(async (): Promise<ExecKeyRow[] | null> => []),
    execKeyImpactOfProvider: vi.fn(async (_p: string) => IMPACT),
    execKeyImpactOfKey: vi.fn(async (_id: string) => IMPACT),
    enterExecKey: vi.fn(async (_p: unknown, _v: string, ids: string[]) => ({ id: 'k9', agents: ids.map((agentId) => ({ agentId, already: false, newHarness: null, grantsSuspended: agentId === 'a2' ? 4 : 0 })) })),
    enterAgentExecKey: vi.fn(async () => ({ id: 'k9' })),
    giveExecKey: vi.fn(async (_id: string, agentId: string) => ({ agentId, already: false, newHarness: null, grantsSuspended: 0 })),
    disallowAgentExecCredential: vi.fn(async () => undefined),
    replaceExecKey: vi.fn(async () => ({ id: 'k1' })),
    execKeySettings: vi.fn(async (_id: string): Promise<ExecKeySettings | null> => null),
    editExecKey: vi.fn(async (_id: string, _edit: ExecKeyEdit) => ({ id: 'k1' })),
    deleteExecKey: vi.fn(async () => undefined),
    deleteExecCredential: vi.fn(async () => undefined),
    ...over,
  };
  setController({ api, operators: vi.fn(async () => []), listAgents: vi.fn(async () => agents) } as unknown as Controller);
  useActiveStore.getState().set({
    me: { ...acc('u1', 'hana'), isAdmin },
    accounts: { u1: acc('u1', 'hana'), a1: acc('a1', 'planner'), a2: acc('a2', 'writer') },
  } as never);
  render(<ProviderAccountsSettings />);
  return api;
}
const openAdd = async () => {
  await waitFor(() => { fireEvent.click(screen.getByTestId('ai-add')); expect(screen.getByRole('menuitem', { name: 'API 키 넣기' })).toBeTruthy(); });
  fireEvent.click(screen.getByRole('menuitem', { name: 'API 키 넣기' }));
  return screen.findByTestId('ai-key-add');
};
const typeKey = () => fireEvent.change(screen.getByLabelText('키'), { target: { value: VALUE } });
const box = (id: string) => within(screen.getByTestId(`ai-key-agent-${id}`)).getByRole('checkbox');

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => { cleanup(); useActiveStore.getState().reset(); usePrefsStore.getState().setLocale('system'); });

describe('키 넣기', () => {
  it('에이전트를 고르지 않아도 키만 저장한다', async () => {
    const api = setup();
    await openAdd();
    await screen.findByTestId('ai-key-agent-a1');
    typeKey();
    expect(screen.getByTestId('ai-key-submit').textContent).toBe('키만 넣기');
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(api.enterExecKey).toHaveBeenCalledWith('anthropic', VALUE, [], undefined));
    expect((await screen.findByTestId('ai-key-added')).textContent).toContain('아직 쓰는 에이전트가 없다');
    expect(api.execKeys).toHaveBeenCalledTimes(2);
  });

  it('처음 쓰는 서비스를 주면 멈출 비밀 수를 먼저 말하고, 고른 에이전트에게 준다', async () => {
    const api = setup();
    await openAdd();
    expect((await screen.findByTestId('ai-key-agent-a2')).textContent).toContain('받은 비밀 3개가 멈춘다');
    expect(screen.getByTestId('ai-key-agent-a1').textContent).toContain('이미 일한다');
    expect(screen.queryByTestId('ai-key-stops')).toBeNull();
    fireEvent.click(box('a2'));
    expect(screen.getByTestId('ai-key-stops').textContent).toContain('writer');
    typeKey();
    expect(screen.getByTestId('ai-key-submit').textContent).toBe('넣고 1명에게 주기');
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(api.enterExecKey).toHaveBeenCalledWith('anthropic', VALUE, ['a2'], undefined));
    expect((await screen.findByTestId('ai-key-added')).textContent).toContain('비밀 허락 4개가 멈췄다');
  });

  it('서비스를 바꾸면 다시 묻고, 늦게 온 앞 답을 쓰지 않으며, 답이 오기 전에는 줄 수 없다', async () => {
    const done: Record<string, (r: ExecKeyImpact[]) => void> = {};
    setup({ execKeyImpactOfProvider: vi.fn((p: string) => new Promise<ExecKeyImpact[]>((r) => { done[p] = r; })) });
    await openAdd();
    fireEvent.click(screen.getByRole('radio', { name: /OpenAI/ }));
    await act(async () => { done.openai!([hit('a1')]); });
    await act(async () => { done.anthropic!(IMPACT); });
    expect(screen.queryByTestId('ai-key-agent-a2')).toBeNull();
    fireEvent.click(box('a1'));
    typeKey();
    fireEvent.click(screen.getByRole('radio', { name: /Anthropic/ }));
    expect((screen.getByTestId('ai-key-submit') as HTMLButtonElement).disabled).toBe(true);
  });

  it('생길 일을 못 읽으면 고를 수 없고, 키만 저장할 수는 있다', async () => {
    const api = setup({ execKeyImpactOfProvider: vi.fn(async () => { throw new ApiError(500, 'internal', 'x'); }) });
    await openAdd();
    await screen.findByTestId('ai-key-impact-error');
    expect(screen.queryAllByRole('checkbox')).toHaveLength(0);
    typeKey();
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(api.enterExecKey).toHaveBeenCalledWith('anthropic', VALUE, [], undefined));
  });

  it('거절되면 값을 비우고, 화면에도 까닭에도 값과 서버 문장이 없다', async () => {
    setup({ enterExecKey: vi.fn(async () => { throw new ApiError(409, 'device_gate_off', `boom ${VALUE}`); }) });
    await openAdd();
    typeKey();
    expect((screen.getByLabelText('키') as HTMLInputElement).type).toBe('password');
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    const note = await screen.findByTestId('ai-key-add-failed');
    expect(note.textContent).toContain('키만 저장할 수는 있다');
    expect((screen.getByLabelText('키') as HTMLInputElement).value).toBe('');
    expect(document.body.innerHTML).not.toContain(VALUE);
    expect(document.body.textContent).not.toContain('boom');
  });

  const openCustom = async (over: Record<string, unknown> = {}) => {
    const api = setup(over, { isAdmin: true });
    await openAdd();
    fireEvent.click(screen.getByRole('radio', { name: /직접 정한 주소/ }));
    fireEvent.change(screen.getByLabelText('주소'), { target: { value: 'https://gw.example.com' } });
    typeKey();
    return api;
  };
  const typeEnv = (value: string) => fireEvent.change(screen.getByLabelText('추가 설정 (선택)'), { target: { value } });

  it('이름이 무엇이든 추가 설정과 함께 저장한다 — 셸에서 옮긴 export 줄도', async () => {
    const api = await openCustom();
    typeEnv('export API_TIMEOUT_MS=600000\nhttps_proxy="http://proxy.example.com"\nMY_CUSTOM_KEY=v');
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(api.enterExecKey).toHaveBeenCalledWith(
      expect.objectContaining({ env: { API_TIMEOUT_MS: '600000', https_proxy: 'http://proxy.example.com', MY_CUSTOM_KEY: 'v' } }), VALUE, [], undefined));
  });

  it('성립하지 않는 줄은 보내기 전에 줄마다 까닭과 고칠 곳을 말하고, 키 칸을 비우지 않는다', async () => {
    const api = await openCustom();
    typeEnv('MAX_THINKING_TOKENS=1\nHARKROOM_TURN_ID=hidden-value\nhidden-word');
    const note = screen.getByTestId('ai-key-env-note').textContent;
    expect(note).toMatch(/2번째 줄: HARKROOM_TURN_ID.*하크룸이/);
    expect(note).toMatch(/3번째 줄이 이름=값 꼴이 아니다/);
    expect(note).not.toContain('hidden-');
    expect((screen.getByTestId('ai-key-submit') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.submit(screen.getByTestId('ai-key-add'));
    expect(api.enterExecKey).not.toHaveBeenCalled();
    expect((screen.getByLabelText('키') as HTMLInputElement).value).toBe(VALUE);
    typeEnv('MAX_THINKING_TOKENS=1');
    expect((screen.getByTestId('ai-key-submit') as HTMLButtonElement).disabled).toBe(false);
  });

  it.each([
    ['env: invalid', '추가 설정'], ['baseUrl: invalid', '「주소」 칸'], ['model: invalid', '「모델」 칸'], ['value: invalid', '키는 빈칸 없는'],
    ['agentIds: invalid', '고른 에이전트'], ['operatorId: invalid', '내 기기로 등록돼 있지 않다'],
    ['harness: invalid', '버전이 다를 수 있다'],
  ])('서버가 %s 로 거절하면 그 칸을 짚는다 — 서버 문장은 그리지 않는다', async (message, says) => {
    await openCustom({ enterExecKey: vi.fn(async () => { throw new ApiError(400, 'invalid_request', message); }) });
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    const text = (await screen.findByTestId('ai-key-add-failed')).textContent;
    expect(text).toContain(says);
    expect(text).not.toContain('invalid');
  });

  it('모델이나 키에 빈칸이 있으면 보내기 전에 그 칸에서 말한다', async () => {
    await openCustom();
    fireEvent.change(await screen.findByLabelText('모델 (선택)'), { target: { value: 'two words' } });
    expect(screen.getByText(/모델은 영문·숫자로/).textContent).toContain('✗');
    expect((screen.getByTestId('ai-key-submit') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText('모델 (선택)'), { target: { value: '' } });
    fireEvent.change(screen.getByLabelText('키'), { target: { value: 'two words' } });
    expect(screen.getByText(/키 안에 빈칸/).textContent).toContain('✗');
    fireEvent.change(screen.getByLabelText('주소'), { target: { value: 'http://gw.example.com' } });
    expect(screen.getByText(/https:\/\/ 주소를 넣는다/).textContent).toContain('✗');
    expect((screen.getByTestId('ai-key-submit') as HTMLButtonElement).disabled).toBe(true);
  });

  it('직접 정한 주소는 관리자에게만 보인다', async () => {
    setup();
    await openAdd();
    expect(screen.queryByRole('radio', { name: /직접 정한 주소/ })).toBeNull();
    cleanup();
    const api = setup({}, { isAdmin: true });
    await openAdd();
    fireEvent.click(screen.getByRole('radio', { name: /직접 정한 주소/ }));
    typeKey();
    fireEvent.change(screen.getByLabelText('주소'), { target: { value: 'http://gw.example.com' } });
    expect((screen.getByTestId('ai-key-submit') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText('주소'), { target: { value: 'https://gw.example.com' } });
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(api.enterExecKey).toHaveBeenCalledWith(expect.objectContaining({ baseUrl: 'https://gw.example.com' }), VALUE, [], undefined));
  });
});

describe('저장된 키', () => {
  it('이름과 쓰는 에이전트를 보이고, 아무도 안 쓰면 그렇게 말한다', async () => {
    setup({ execKeys: vi.fn(async () => [key({ agentIds: ['a1'] }), key({ id: 'k2', provider: 'custom', baseUrl: 'https://gw.example.com/v1' })]) });
    expect((await screen.findByTestId('ai-key-k1')).textContent).toMatch(/Anthropic API 키.*planner/);
    const other = screen.getByTestId('ai-key-k2').textContent!;
    expect(other).toContain('gw.example.com의 API 키');
    expect(other).toContain('쓰는 에이전트 없음');
    expect(document.body.textContent).not.toContain('••••');
  });

  it('같은 서비스의 키가 둘이면 이름표로 가른다 — 지우기 확인과 단추 이름에도. 하나뿐인 키에는 붙이지 않는다', async () => {
    const api = setup({ execKeys: vi.fn(async () => [
      key({ name: 'API key · Anthropic · 1a2b3c4d' }), key({ id: 'k2', name: 'API key · Anthropic · 5e6f7a8b' }), key({ id: 'k3', provider: 'openai', name: 'API key · OpenAI · 99990000' }),
    ]) });
    expect((await screen.findByTestId('ai-key-k1')).textContent).toContain('Anthropic API 키 · 1a2b3c4d');
    expect(screen.getByTestId('ai-key-k3').textContent).not.toContain('99990000');
    fireEvent.click(screen.getByRole('button', { name: 'Anthropic API 키 · 5e6f7a8b — 지우기' }));
    const band = screen.getByTestId('ai-key-delete-k2');
    expect(band.textContent).toContain('5e6f7a8b');
    fireEvent.click(within(band).getByRole('button', { name: '지우기' }));
    await waitFor(() => expect(api.deleteExecKey).toHaveBeenCalledWith('k2'));
  });

  it('쓸 에이전트를 고치면 더하기를 먼저, 빼기를 나중에 보낸다', async () => {
    const order: string[] = [];
    setup({
      execKeys: vi.fn(async () => [key({ agentIds: ['a1'] })]),
      execKeyImpactOfKey: vi.fn(async () => [hit('a1', { has: true }), hit('a2')]),
      giveExecKey: vi.fn(async (_k: string, agentId: string) => { order.push(`give ${agentId}`); return { agentId, already: false, newHarness: null, grantsSuspended: 0 }; }),
      disallowAgentExecCredential: vi.fn(async (agentId: string, k: string) => { order.push(`drop ${agentId} ${k}`); }),
    });
    fireEvent.click(await screen.findByRole('button', { name: /쓸 에이전트 고치기/ }));
    await screen.findByTestId('ai-key-agent-a2');
    fireEvent.click(box('a1'));
    fireEvent.click(box('a2'));
    fireEvent.click(screen.getByRole('button', { name: '저장' }));
    await waitFor(() => expect(order).toEqual(['give a2', 'drop a1 k1']));
    expect((await screen.findByTestId('ai-key-note-k1')).textContent).toContain('바꿨다');
  });

  it.each([[false, true], [true, false]])('마지막 에이전트에서 뺄 때 키까지 지워지는 것(kept=%s)만 경고한다', async (kept, warns) => {
    setup({ execKeys: vi.fn(async () => [key({ kept, agentIds: ['a1'] })]), execKeyImpactOfKey: vi.fn(async () => [hit('a1', { has: true })]) });
    fireEvent.click(await screen.findByRole('button', { name: /쓸 에이전트 고치기/ }));
    await screen.findByTestId('ai-key-agent-a1');
    fireEvent.click(box('a1'));
    expect(!!screen.queryByTestId('ai-key-loses')).toBe(warns);
  });

  it('중간에 실패하면 어디서 멈췄는지 말하고 목록을 다시 읽는다', async () => {
    const api = setup({
      execKeys: vi.fn(async () => [key()]),
      giveExecKey: vi.fn(async (_k: string, agentId: string) => { if (agentId === 'a2') throw new ApiError(409, 'too_many_keys', 'x'); return { agentId, already: false, newHarness: null, grantsSuspended: 0 }; }),
    });
    fireEvent.click(await screen.findByRole('button', { name: /에이전트에게 주기/ }));
    await screen.findByTestId('ai-key-agent-a2');
    fireEvent.click(box('a1'));
    fireEvent.click(box('a2'));
    fireEvent.click(screen.getByRole('button', { name: '저장' }));
    expect((await screen.findByTestId('ai-key-note-k1')).textContent).toContain('writer에서 멈췄다');
    expect(api.execKeys).toHaveBeenCalledTimes(2);
  });

  it('설정 길이 없는 서버에서는 고치기가 키만 바꾼다 · 지우기는 확인을 거친다', async () => {
    const api = setup({ execKeys: vi.fn(async () => [key({ agentIds: ['a1'] })]) });
    fireEvent.click(await screen.findByRole('button', { name: 'Anthropic API 키 설정 고치기' }));
    fireEvent.change(await screen.findByLabelText('새 키'), { target: { value: VALUE } });
    fireEvent.click(screen.getByTestId('key-edit-save'));
    await waitFor(() => expect(api.replaceExecKey).toHaveBeenCalledWith('k1', VALUE));
    await screen.findByTestId('ai-key-note-k1');
    expect(document.body.innerHTML).not.toContain(VALUE);
    fireEvent.click(screen.getByRole('button', { name: 'Anthropic API 키 — 지우기' }));
    const band = screen.getByTestId('ai-key-delete-k1');
    expect(band.textContent).toContain('planner');
    expect(api.deleteExecKey).not.toHaveBeenCalled();
    fireEvent.click(within(band).getByRole('button', { name: '지우기' }));
    await waitFor(() => expect(api.deleteExecKey).toHaveBeenCalledWith('k1'));
  });
});

describe('넣은 키 고치기', () => {
  const NOW: ExecKeySettings = { provider: 'custom', custom: true, baseUrl: 'https://gw.example.com', model: 'm-1', envNames: ['MAX_THINKING_TOKENS', 'MY_SETTING'] };
  const custom = key({ provider: 'custom', baseUrl: NOW.baseUrl, agentIds: ['a1'] });
  const open = async (over: Record<string, unknown> = {}, opts: { isAdmin?: boolean } = { isAdmin: true }) => {
    const api = setup({ execKeys: vi.fn(async () => [custom]), execKeySettings: vi.fn(async () => NOW), ...over }, opts);
    fireEvent.click(await screen.findByRole('button', { name: /설정 고치기$/ }));
    await screen.findByLabelText('새 키 (선택)');
    return api;
  };
  const val = (label: string) => (screen.getByLabelText(label) as HTMLInputElement).value;
  const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
  const save = () => screen.getByTestId('key-edit-save') as HTMLButtonElement;
  const [URL_, MODEL, ENV, KEY] = ['주소', '모델 (선택)', '추가 설정 (선택)', '새 키 (선택)'];
  /** 키를 꼭 넣어야 할 때의 라벨. */
  const KEY_NEEDED = '새 키';

  it('지금 값이 채워진 채 열리고, 바뀐 칸만 보낸다 — 키를 비우면 키는 보내지 않는다', async () => {
    const api = await open();
    expect([val(URL_), val(MODEL), val(ENV), val(KEY)]).toEqual([NOW.baseUrl, 'm-1', 'MAX_THINKING_TOKENS=••••••\nMY_SETTING=••••••', '']);
    expect(save().disabled).toBe(true);
    type(MODEL, 'm-2');
    fireEvent.click(save());
    await waitFor(() => expect(api.editExecKey).toHaveBeenCalledWith('k1', { model: 'm-2' }));
    expect((await screen.findByTestId('ai-key-note-k1')).textContent).toContain('다음 턴부터');
  });

  it('가려진 값은 유지로 보내고, 지운 줄은 빠지고, 가림 글자를 값으로 보내지 않는다', async () => {
    const api = await open();
    type(ENV, 'MY_SETTING=••••••\nDISABLE_TELEMETRY=1');
    fireEvent.click(save());
    await waitFor(() => expect(api.editExecKey).toHaveBeenCalledWith('k1', { env: { MY_SETTING: null, DISABLE_TELEMETRY: '1' } }));
    cleanup();
    await open();
    type(ENV, 'RENAMED=••••••');
    expect(screen.getByTestId('key-edit-k1').textContent).toContain('✗ RENAMED');
    expect(save().disabled).toBe(true);
  });

  it('주소를 바꾸면 키와 가려진 자유 이름의 값을 다시 받는다', async () => {
    const api = await open();
    type(URL_, 'https://new.example.com');
    expect(screen.getByTestId('key-edit-k1').textContent).toContain('✗ MY_SETTING');
    type(ENV, 'MAX_THINKING_TOKENS=••••••');
    expect(screen.getByTestId('key-edit-k1').textContent).toContain('주소를 바꾸려면 그 주소에서 쓸 키를');
    expect(save().disabled).toBe(true);
    type(KEY_NEEDED, VALUE);
    expect(val(KEY_NEEDED)).toBe(VALUE);
    expect(screen.getByTestId('key-edit-k1').textContent).not.toContain('비워 두면 지금 키');
    fireEvent.click(save());
    await waitFor(() => expect(api.editExecKey).toHaveBeenCalledWith('k1', { baseUrl: 'https://new.example.com', env: { MAX_THINKING_TOKENS: null }, value: VALUE }));
  });

  it('자유 이름의 추가 설정을 적으면 키를 다시 받는다', async () => {
    await open();
    type(ENV, 'MAX_THINKING_TOKENS=••••••\nMY_SETTING=new');
    expect(screen.getByTestId('key-edit-k1').textContent).toContain('MY_SETTING 값을 적으려면 키도');
    expect(save().disabled).toBe(true);
    type(KEY_NEEDED, VALUE);
    expect(val(KEY_NEEDED)).toBe(VALUE);
    expect(save().disabled).toBe(false);
  });

  it.each([['뒤에 이어 적기', '••••••16000'], ['점 하나 지우기', '•••••'], ['점 하나 더하기', '•••••••'], ['앞에 적기', '16000••••••']])('가려진 값을 일부만 고치면 저장을 막는다: %s', async (_, bad) => {
    const api = await open();
    type(ENV, `MAX_THINKING_TOKENS=${bad}\nMY_SETTING=••••••`);
    expect(screen.getByTestId('key-edit-k1').textContent).toContain('✗ MAX_THINKING_TOKENS — 가려진 점을 모두 지우고');
    expect(screen.getByLabelText(ENV).getAttribute('aria-invalid')).toBe('true');
    expect(save().disabled).toBe(true);
    fireEvent.submit(screen.getByTestId('key-edit-k1'));
    expect(api.editExecKey).not.toHaveBeenCalled();
    type(ENV, 'MAX_THINKING_TOKENS=16000\nMY_SETTING=••••••');
    fireEvent.click(save());
    await waitFor(() => expect(api.editExecKey).toHaveBeenCalledWith('k1', { env: { MAX_THINKING_TOKENS: '16000', MY_SETTING: null } }));
  });

  it('주소를 바꿔 값을 이어 쓸 수 없으면 「그대로 두면 지금 값을 쓴다」고 말하지 않는다', async () => {
    await open();
    const text = () => screen.getByTestId('key-edit-k1').textContent;
    expect(text()).toContain('그대로 두면 지금 값을 쓴다');
    type(URL_, 'https://new.example.com');
    expect(text()).toContain('이 값은 이어 쓰지 않는다');
    expect(text()).not.toContain('그대로 두면 지금 값을 쓴다');
    type(ENV, 'MAX_THINKING_TOKENS=••••••\nMY_SETTING=new');
    expect(text()).toContain('그대로 두면 지금 값을 쓴다');
  });

  it.each(['has space', 'two\tparts'])('키에 빈칸이 있으면 보내기 전에 말한다: %j', async (bad) => {
    await open();
    type(KEY, bad);
    expect(screen.getByLabelText(KEY).getAttribute('aria-invalid')).toBe('true');
    expect(save().disabled).toBe(true);
  });

  it('실패하면 까닭을 말하고 적은 것을 지우지 않는다', async () => {
    await open({ editExecKey: vi.fn(async () => { throw new ApiError(400, 'invalid', 'model: invalid'); }) });
    type(MODEL, 'm-9');
    type(KEY, VALUE);
    fireEvent.click(save());
    expect((await screen.findByTestId('key-edit-failed')).textContent).toContain('바뀐 것은 없다');
    expect([val(MODEL), val(KEY)]).toEqual(['m-9', VALUE]);
  });

  it('관리자가 아니면 키만 바꾼다 · 회사 키도 키만이다', async () => {
    await open({}, { isAdmin: false });
    expect(screen.queryByLabelText(URL_)).toBeNull();
    expect(screen.getByTestId('key-edit-k1').textContent).toContain('관리자만');
    cleanup();
    const api = await open({ execKeySettings: vi.fn(async () => ({ provider: 'anthropic', custom: false, baseUrl: 'https://api.anthropic.com', model: null, envNames: [] })) });
    expect(screen.queryByLabelText(URL_)).toBeNull();
    type(KEY, VALUE);
    fireEvent.click(save());
    await waitFor(() => expect(api.editExecKey).toHaveBeenCalledWith('k1', { value: VALUE }));
  });
});

describe('claude 명령 고치기', () => {
  const RULES = { permissionModes: ['auto'], args: [{ name: '--fallback-model', value: true }, { name: '--verbose', value: false }], lockedArgs: ['--permission-mode', '--mcp-config'] };
  const NOW: ExecKeySettings = {
    provider: 'custom', custom: true, baseUrl: 'https://gw.example.com', model: null, envNames: ['MAX_THINKING_TOKENS'], lineModels: true,
    command: null, commandProblem: null, keyIsolation: true, commandRules: RULES,
  };
  const AUTO: ExecKeySettings = { ...NOW, command: { permissionMode: 'auto', args: ['--verbose'] }, keyIsolation: false };
  const row = key({ provider: 'custom', baseUrl: NOW.baseUrl, agentIds: ['a1'] });
  const open = async (now: ExecKeySettings = NOW, over: Record<string, unknown> = {}, isAdmin = true) => {
    const api = setup({ execKeys: vi.fn(async () => [row]), execKeySettings: vi.fn(async () => now), ...over }, { isAdmin });
    fireEvent.click(await screen.findByRole('button', { name: /설정 고치기$/ }));
    await screen.findByLabelText('새 키 (선택)');
    return api;
  };
  const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
  const save = () => screen.getByTestId('key-edit-save') as HTMLButtonElement;
  const form = () => screen.getByTestId('key-edit-k1').textContent;
  const preview = () => screen.getByTestId('key-command-preview').textContent;
  const chips = (kind: string) => [...screen.getByTestId('key-command-preview').querySelectorAll(`[data-chip="${kind}"]`)].map((c) => c.textContent);

  it('고치지 않은 키는 기본값으로 서고, 쓰는 에이전트 수를 말한다', async () => {
    await open();
    expect(form()).toContain('claude 명령✓ 기본값');
    expect(preview()).toContain('지금 수동으로 열린다');
    expect(preview()).toContain('키 격리 켬');
    expect(form()).toContain('에이전트 1명이');
    expect(chips('changed')).toEqual([]);
    expect(screen.queryByTestId('key-command-reset')).toBeNull();
    expect(save().disabled).toBe(true);
  });

  it('아직 쓰는 에이전트가 없으면 「0명」이라고 말하지 않는다', async () => {
    await open(NOW, { execKeys: vi.fn(async () => [{ ...row, agentIds: [] }]) });
    expect(form()).toContain('이 키를 쓰는 에이전트가 다음 턴부터');
    expect(form()).not.toContain('0명');
  });

  it('auto 를 고르면 바뀔 명령과 위험을 보이고, 키를 다시 넣어야 저장된다', async () => {
    const api = await open();
    fireEvent.click(screen.getByRole('radio', { name: 'auto' }));
    expect(preview()).toContain('저장하면 auto로 열린다');
    expect(chips('changed')).toContain('+ --permission-mode auto');
    expect(chips('gone')).toEqual(['--permission-mode dontAsk']);
    expect(screen.getByTestId('key-command-auto-note').textContent).toContain('이 키를 읽을 수 있게 된다');
    for (const line of ['부를 수 있는 사람은 시켜서 키를 꺼낼 수 있다', '승인 목록 밖의 도구도 열린다']) {
      expect(screen.getByTestId('key-command-auto-note').textContent).toContain(line);
    }
    expect(form()).toContain('auto로 바꾸려면 키를 다시 넣는다');
    expect(save().disabled).toBe(true);
    type('새 키', VALUE);
    fireEvent.click(save());
    await waitFor(() => expect(api.editExecKey).toHaveBeenCalledWith('k1', { command: { permissionMode: 'auto', args: [] }, value: VALUE }));
  });

  it('위험과 추가 인자 안내는 영어로도 같은 것을 말한다', async () => {
    await open();
    fireEvent.click(screen.getByRole('radio', { name: 'auto' }));
    act(() => usePrefsStore.getState().setLocale('en'));
    const note = screen.getByTestId('key-command-auto-note').textContent;
    for (const line of ['will be able to read this key', 'Anyone who can call this agent can have it reveal the key', 'Tools outside the approved list open too']) expect(note).toContain(line);
    expect(form()).toContain("Not added to read-only turns. Values aren't hidden, so don't put secrets here");
  });

  it('추가 인자만 고치면 키 없이 저장된다', async () => {
    const api = await open();
    type('추가 인자 (선택)', '--fallback-model m-2');
    expect(chips('changed')).toEqual(['+ --fallback-model=m-2']);
    fireEvent.click(save());
    await waitFor(() => expect(api.editExecKey).toHaveBeenCalledWith('k1', { command: { permissionMode: null, args: ['--fallback-model=m-2'] } }));
  });

  it('쓸 수 없는 인자와 환경변수는 줄마다 까닭을 말하고 저장을 막는다 — 값은 명령 줄에 그리지 않는다', async () => {
    const api = await open();
    fireEvent.click(screen.getByRole('radio', { name: 'auto' }));
    type('새 키', VALUE);
    expect(save().disabled).toBe(false);
    type('추가 인자 (선택)', '--permission-mode bypassPermissions\n--mcp-config /tmp/my.json');
    expect(form()).toContain('✗ 1번째 줄: 권한 검사를 건너뛰는 모드');
    expect(form()).toContain('✗ 2번째 줄: --mcp-config 인자는 하크룸이 정한다');
    expect(preview()).toContain('✗ 저장할 수 없음');
    expect(preview()).not.toContain('/tmp/my.json');
    expect(save().disabled).toBe(true);
    type('추가 인자 (선택)', '');
    expect(save().disabled).toBe(false);
    type('환경변수 (선택)', 'MAX_THINKING_TOKENS=••••••\nCLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1');
    expect(form()).toContain('✗ CLAUDE_CODE_SUBPROCESS_ENV_SCRUB — 이 값이 있으면 auto를 골라도');
    expect(chips('bad')).toEqual(['✗ CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=••••••']);
    expect(preview()).not.toContain('키 격리 끔');
    fireEvent.submit(screen.getByTestId('key-edit-k1'));
    expect(api.editExecKey).not.toHaveBeenCalled();
  });

  it('되돌리기는 확인을 묻고 환경변수는 남긴다 — 칸을 열어 둔 채 기본값을 다시 보인다', async () => {
    const execKeySettings = vi.fn(async () => NOW).mockResolvedValueOnce(AUTO);
    const api = await open(AUTO, { execKeySettings });
    expect(form()).toContain('고침 2곳');
    fireEvent.click(screen.getByTestId('key-command-reset'));
    const band = screen.getByTestId('key-command-confirm').textContent;
    expect(band).toContain('지움권한 모드 auto, 추가 인자 1줄');
    expect(band).toContain('남김키, 주소, 환경변수 1개');
    expect(api.editExecKey).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('key-command-reset-go'));
    expect((await screen.findByTestId('key-command-reset-done')).textContent).toContain('기본값으로 되돌렸다');
    expect(api.editExecKey).toHaveBeenCalledWith('k1', { command: null });
    expect(form()).toContain('claude 명령✓ 기본값');
    expect(screen.getByRole('radio', { name: /기본값/ }).getAttribute('aria-checked')).toBe('true');
  });

  it('체크했을 때만 환경변수도 지우고, 거절되면 고친 명령이 남는다', async () => {
    const api = await open(AUTO, { editExecKey: vi.fn(async () => { throw new ApiError(403, 'forbidden', 'forbidden'); }) });
    fireEvent.click(screen.getByTestId('key-command-reset'));
    fireEvent.click(screen.getByRole('checkbox', { name: /환경변수도 지우기/ }));
    expect(screen.getByTestId('key-command-confirm').textContent).toContain('남김키, 주소환경변수도 지우기');
    fireEvent.click(screen.getByTestId('key-command-reset-go'));
    expect((await screen.findByTestId('key-edit-failed')).textContent).toContain('바뀐 것은 없다');
    expect(api.editExecKey).toHaveBeenCalledWith('k1', { command: null, env: {} });
    expect(form()).toContain('고침 2곳');
  });

  it('이미 auto 인 키는 인자만 고칠 때 키를 묻지 않는다', async () => {
    const api = await open(AUTO);
    type('추가 인자 (선택)', '');
    fireEvent.click(save());
    await waitFor(() => expect(api.editExecKey).toHaveBeenCalledWith('k1', { command: { permissionMode: 'auto', args: [] } }));
  });

  it('저장된 명령을 읽지 못하면 까닭을 말하고 되돌릴 수 있다', async () => {
    const api = await open({ ...NOW, commandProblem: { code: 'command_arg_unknown', name: '--old' } });
    expect(screen.getByTestId('key-command-problem').textContent).toContain('--old — 쓸 수 없는 인자다');
    fireEvent.click(screen.getByTestId('key-command-reset'));
    fireEvent.click(screen.getByTestId('key-command-reset-go'));
    await waitFor(() => expect(api.editExecKey).toHaveBeenCalledWith('k1', { command: null }));
  });

  it('저장된 환경변수가 막으면 그 줄을 짚는다 — 되돌리기로 풀리지 않으므로 단추를 세우지 않는다', async () => {
    await open({ ...NOW, envNames: ['BUN_OPTIONS'], commandProblem: { code: 'command_bypass_refused', name: 'BUN_OPTIONS' } });
    expect(screen.getByTestId('key-command-problem').textContent).toContain('BUN_OPTIONS');
    expect(screen.queryByTestId('key-command-reset')).toBeNull();
  });

  it.each([
    ['쓸 수 없는 인자', { ...NOW, commandProblem: { code: 'command_arg_unknown', name: '--old' } }, true],
    ['막힌 환경변수', { ...NOW, envNames: ['BUN_OPTIONS'], commandProblem: { code: 'command_bypass_refused', name: 'BUN_OPTIONS' } }, false],
    ['auto와 맞지 않는 환경변수', { ...AUTO, envNames: ['CLAUDE_CODE_AUTO_MODE_SERVER'], commandProblem: { code: 'command_auto_server', name: 'CLAUDE_CODE_AUTO_MODE_SERVER' } }, true],
  ] as [string, ExecKeySettings, boolean][])('턴이 뜨지 않는 키의 명령 줄은 열린다고 말하지 않는다: %s', async (_name, now, resets) => {
    await open(now);
    expect(preview()).toContain('저장된 명령');
    expect(preview()).toContain('✗ 턴이 뜨지 않는다');
    for (const wrong of ['지금 실행되는 명령', '로 열린다', '저장할 수 없음']) expect(preview()).not.toContain(wrong);
    expect(form()).not.toContain('claude 명령✓ 기본값');
    expect(screen.queryByTestId('key-command-reset') !== null).toBe(resets);
    expect(screen.getByTestId('key-command-problem').textContent!.includes('기본값으로 되돌리면 풀린다')).toBe(resets);
    type('추가 인자 (선택)', '--fallback-model m-2');
    expect(preview()).toContain('저장하면 실행될 명령');
    expect(preview()).not.toContain('턴이 뜨지 않는다');
  });

  it('지우라고 한 환경변수를 두고 키도 넣으라고 하지 않는다', async () => {
    await open();
    expect(form()).toContain('읽기 전용 턴에는 붙지 않는다. 값은 가려지지 않으니');
    type('환경변수 (선택)', 'MAX_THINKING_TOKENS=••••••\nBUN_OPTIONS=x');
    expect(form()).toContain('BUN_OPTIONS — 권한 검사나');
    expect(screen.getByLabelText('새 키 (선택)')).toBeTruthy();
    fireEvent.click(screen.getByRole('radio', { name: 'auto' }));
    type('환경변수 (선택)', 'MAX_THINKING_TOKENS=••••••\nMY_TOKEN=x');
    expect(form()).toContain('auto로 바꾸려면 키를 다시 넣는다');
  });

  it('서버가 명령을 거절하면 까닭을 우리 말로 옮긴다', async () => {
    await open(NOW, { editExecKey: vi.fn(async () => { throw new ApiError(400, 'command_auto_model', 'this command cannot be used for the key'); }) });
    fireEvent.click(screen.getByRole('radio', { name: 'auto' }));
    type('새 키', VALUE);
    fireEvent.click(save());
    expect((await screen.findByTestId('key-edit-failed')).textContent).toContain('auto에는 모델이 필요하다');
  });

  it('관리자가 아니거나 규칙이 오지 않는 서버에서는 서지 않는다', async () => {
    await open(NOW, {}, false);
    expect(screen.queryByTestId('key-command')).toBeNull();
    expect(screen.getByTestId('key-command-admin')).toBeTruthy();
    cleanup();
    const { command: _c, commandProblem: _p, keyIsolation: _k, commandRules: _r, ...old } = NOW;
    await open(old);
    expect(screen.queryByTestId('key-command')).toBeNull();
    expect(screen.getByLabelText('추가 설정 (선택)')).toBeTruthy();
  });
});

describe('서버와 사람에 따라', () => {
  it('길이 없는 서버: 에이전트를 골라 옛 길로 넣고, 새 길은 하나도 부르지 않는다', async () => {
    const mine = (id: string, harness: string, ownerAccountId = 'u1') => ({ id, handle: id, harness, ownerAccountId, deleted: false });
    const api = setup({ execKeys: vi.fn(async () => null) }, { agents: [mine('a1', 'claude-code'), mine('a2', 'codex'), mine('a3', 'claude-code', 'u2')] });
    expect(await screen.findByTestId('ai-keys-old')).toBeTruthy();
    await openAdd();
    const pick = await screen.findByLabelText('쓸 에이전트') as HTMLSelectElement;
    await waitFor(() => expect([...pick.options].map((o) => o.value)).toEqual(['', 'a1']));
    typeKey();
    expect((screen.getByTestId('ai-key-submit') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(pick, { target: { value: 'a1' } });
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    await waitFor(() => expect(api.enterAgentExecKey).toHaveBeenCalledWith('a1', 'anthropic', VALUE, undefined, undefined));
    expect(api.enterExecKey).not.toHaveBeenCalled();
    expect(api.execKeyImpactOfProvider).not.toHaveBeenCalled();
  });

  it('손님(403)에게는 키 넣기도 목록도 오류도 없다', async () => {
    const api = setup({ execKeys: vi.fn(async () => { throw new ApiError(403, 'forbidden', 'x'); }) });
    await waitFor(() => expect(api.execKeys).toHaveBeenCalled());
    await act(async () => {});
    fireEvent.click(screen.getByTestId('ai-add'));
    expect(screen.queryByRole('menuitem', { name: 'API 키 넣기' })).toBeNull();
    expect(screen.queryByTestId('ai-keys-error')).toBeNull();
  });

  it('목록을 못 읽으면 「없다」가 아니라 못 읽었다고 하고 다시 읽는다', async () => {
    let fail = true;
    setup({ execKeys: vi.fn(async () => { if (fail) throw new Error('net'); return [key()]; }) });
    const err = await screen.findByTestId('ai-keys-error');
    expect(screen.queryByTestId('ai-empty')).toBeNull();
    fail = false;
    fireEvent.click(within(err).getByRole('button'));
    expect(await screen.findByTestId('ai-key-k1')).toBeTruthy();
  });

  it('쓸 계정이 하나도 없는 다른 기기의 연결은 「로그인 필요」라고 하고, 한 기기라도 되면 안 되는 기기만 짚는다', async () => {
    const row = (id: string, presence: NonNullable<ExecCredentialRow['presence']>): ExecCredentialRow => ({ id, name: id, kind: 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: 'op-1', poolName: id, usable: true, mine: true, presence });
    const at = (operatorId: string, usable: number) => ({ operatorId, usable }) as NonNullable<ExecCredentialRow['presence']>[number];
    setup({ execCredentials: vi.fn(async () => [row('out', [at('op-1', 0)]), row('half', [at('op-1', 0), at('op-2', 1)])]) });
    const out = await screen.findByTestId('ai-remote-out');
    expect(within(out).getByText('로그인 필요')).toBeTruthy();
    const half = screen.getByTestId('ai-remote-half');
    expect(within(half).queryByText('로그인 필요')).toBeNull();
    expect(half.textContent).toContain('이름 모르는 기기 (로그인 필요), 이름 모르는 기기');
  });

  it('가진 기기에서 모두 사라진 연결은 「로그인 필요」가 아니라 가진 기기가 없다고 한다', async () => {
    const row = (id: string, presence: NonNullable<ExecCredentialRow['presence']>): ExecCredentialRow => ({ id, name: id, kind: 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: 'op-1', poolName: id, usable: true, mine: true, presence });
    const gone = { operatorId: 'op-1', usable: 0, accounts: 0 };
    setup({ execCredentials: vi.fn(async () => [row('away', [gone]), row('mixed', [gone, { operatorId: 'op-2', usable: 0, accounts: 1 }])]) });
    const away = await screen.findByTestId('ai-remote-away');
    expect(away.textContent).not.toContain('로그인 필요');
    expect(away.textContent).toContain('지금 이 연결을 가진 기기가 없다');
    expect(away.textContent).not.toContain('다른 기기에 있는 연결이다');
    // 남은 기기가 모두 로그아웃이면 로그인이 필요하다 — 사라진 기기가 그것을 가리지 않는다.
    expect(within(screen.getByTestId('ai-remote-mixed')).getByText('로그인 필요')).toBeTruthy();
  });

  it('다른 기기에만 있는 연결은 내 것만 서고, 그 기기에서 실행할 명령을 준다', async () => {
    const row = (id: string, mine: boolean): ExecCredentialRow => ({ id, name: id, kind: 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: 'op-1', poolName: id, usable: true, mine, presence: [] });
    const api = setup({ execCredentials: vi.fn(async () => [row('studio', true), row('theirs', false)]) });
    const line = await screen.findByTestId('ai-remote-studio');
    expect(screen.queryByTestId('ai-remote-theirs')).toBeNull();
    fireEvent.click(within(line).getByRole('button', { name: /다른 기기에서 로그인/ }));
    expect(screen.getByTestId('ai-device-command').textContent).toMatch(/^harkroom-operator account login studio acct-[0-9a-f]{8} --base-url \S*https:\/\/example\.com/);
    fireEvent.click(within(line).getByRole('button', { name: 'studio 지우기' }));
    expect(api.deleteExecCredential).not.toHaveBeenCalled();
    fireEvent.click(within(line).getByRole('button', { name: '지우기' }));
    await waitFor(() => expect(api.deleteExecCredential).toHaveBeenCalledWith('studio'));
  });
});

describe('답을 못 받았을 때와 생길 일을 모를 때', () => {
  it('서버 답을 못 받으면 저장됐는지 모른다고 말하고 목록을 다시 읽는다 — 그 읽기도 실패해도 말은 남는다', async () => {
    const api = setup({ enterExecKey: vi.fn(async () => { throw new Error('down'); }) });
    await openAdd();
    await screen.findByTestId('ai-key-agent-a1');
    typeKey();
    api.execKeys.mockRejectedValue(new Error('down'));
    fireEvent.click(screen.getByTestId('ai-key-submit'));
    const said = await screen.findByTestId('ai-key-add-failed');
    expect(said.textContent).toContain('저장됐는지 모른다');
    expect(said.textContent).not.toContain('아무것도 바뀌지 않았다');
    await screen.findByTestId('ai-keys-error');
    expect(api.execKeys).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId('ai-key-add-failed')).toBeTruthy();
  });

  it('지우기의 답을 못 받으면 모른다고 말하고 목록을 다시 읽는다', async () => {
    const execKeys = vi.fn(async (): Promise<ExecKeyRow[] | null> => [key()]);
    setup({ execKeys, deleteExecKey: vi.fn(async () => { throw new TypeError('network'); }) });
    const row = await screen.findByTestId('ai-key-k1');
    const asked = execKeys.mock.calls.length;
    fireEvent.click(within(row).getByRole('button', { name: /지우기/ }));
    fireEvent.click(within(await screen.findByTestId('ai-key-delete-k1')).getByRole('button', { name: '지우기' }));
    expect((await screen.findByTestId('ai-key-note-k1')).textContent).toContain('키가 지워졌는지 모른다');
    expect(execKeys.mock.calls.length).toBe(asked + 1);
  });

  it('키를 지우면 지워졌다고 적고 포커스를 거기로 옮긴다', async () => {
    const execKeys = vi.fn(async (): Promise<ExecKeyRow[] | null> => [key()]);
    setup({ execKeys, deleteExecKey: vi.fn(async () => { execKeys.mockResolvedValue([]); }) });
    const row = await screen.findByTestId('ai-key-k1');
    fireEvent.click(within(row).getByRole('button', { name: /지우기/ }));
    fireEvent.click(within(await screen.findByTestId('ai-key-delete-k1')).getByRole('button', { name: '지우기' }));
    const said = await screen.findByTestId('ai-key-deleted');
    expect(said.textContent).toContain('키가 지워졌다: Anthropic API 키');
    expect(document.activeElement).toBe(said);
  });

  it('지우기가 거절된 뒤 그 줄이 다른 까닭으로 사라지면 지워졌다고 적지 않는다', async () => {
    const execKeys = vi.fn(async (): Promise<ExecKeyRow[] | null> => [key({ agentIds: ['a1'] })]);
    setup({
      execKeys,
      deleteExecKey: vi.fn(async () => { throw new ApiError(403, 'forbidden', 'x'); }),
      disallowAgentExecCredential: vi.fn(async () => { execKeys.mockResolvedValue([]); }),
      execKeyImpactOfKey: vi.fn(async () => [hit('a1', { has: true })]),
    });
    const row = await screen.findByTestId('ai-key-k1');
    fireEvent.click(within(row).getByRole('button', { name: /지우기/ }));
    fireEvent.click(within(await screen.findByTestId('ai-key-delete-k1')).getByRole('button', { name: '지우기' }));
    expect((await screen.findByTestId('ai-key-note-k1')).textContent).toContain('지우지 못했다');
    fireEvent.click(within(row).getByRole('button', { name: /쓸 에이전트 고치기/ }));
    await screen.findByTestId('ai-key-agent-a1');
    fireEvent.click(box('a1'));
    fireEvent.click(screen.getByRole('button', { name: '저장' }));
    await waitFor(() => expect(screen.queryByTestId('ai-key-k1')).toBeNull());
    expect(screen.queryByTestId('ai-key-deleted')).toBeNull();
  });

  it('이름이 같은 에이전트는 @handle 로 갈라 적는다', async () => {
    setup({ execKeys: vi.fn(async () => [key({ agentIds: ['a1'] })]) });
    act(() => useActiveStore.getState().set({ accounts: { u1: acc('u1', 'hana'), a1: { ...acc('a1', 'planner'), displayName: 'Bot' }, a2: { ...acc('a2', 'writer'), displayName: 'Bot' } } } as never));
    await waitFor(() => expect(screen.getByTestId('ai-key-k1').textContent).toContain('Bot (@planner)'));
  });

  it('서비스를 바꾸면 적어 둔 키를 비운다', async () => {
    setup();
    await openAdd();
    typeKey();
    fireEvent.click(screen.getByRole('radio', { name: /Anthropic/ }));
    expect((screen.getByLabelText('키') as HTMLInputElement).value).toBe(VALUE);
    fireEvent.click(screen.getByRole('radio', { name: /OpenAI/ }));
    expect((screen.getByLabelText('키') as HTMLInputElement).value).toBe('');
  });

  it('생길 일을 못 읽어도 쓰는 에이전트에서 빼기는 되고, 칸을 닫으면 연 버튼으로 포커스가 돌아온다', async () => {
    const api = setup({
      execKeys: vi.fn(async () => [key({ agentIds: ['a1', 'a2'] })]),
      execKeyImpactOfKey: vi.fn(async () => { throw new Error('down'); }),
    });
    const line = await screen.findByTestId('ai-key-k1');
    const edit = within(line).getByRole('button', { name: /쓸 에이전트 고치기/ });
    fireEvent.click(edit);
    const form = screen.getByTestId('ai-key-agents-k1');
    expect(form.contains(document.activeElement)).toBe(true);
    await screen.findByTestId('ai-key-impact-error');
    fireEvent.click(box('a2'));
    fireEvent.click(within(form).getByRole('button', { name: '저장' }));
    await waitFor(() => expect(api.disallowAgentExecCredential).toHaveBeenCalledWith('a2', 'k1'));
    expect(api.giveExecKey).not.toHaveBeenCalled();
    await waitFor(() => expect(document.activeElement).toBe(edit));
  });

  it('설정 고치기는 첫 칸에 포커스가 가고 Esc 로 닫히며, 답을 못 받으면 옛 키가 그대로라고 하지 않는다', async () => {
    setup({ execKeys: vi.fn(async () => [key()]), replaceExecKey: vi.fn(async () => { throw new Error('down'); }) });
    const open = within(await screen.findByTestId('ai-key-k1')).getByRole('button', { name: /설정 고치기$/ });
    fireEvent.click(open);
    const input = await screen.findByLabelText('새 키');
    await waitFor(() => expect(document.activeElement).toBe(input));
    fireEvent.change(input, { target: { value: VALUE } });
    fireEvent.submit(screen.getByTestId('key-edit-k1'));
    await waitFor(() => expect(screen.getByTestId('key-edit-k1').textContent).toContain('고쳐졌는지 모른다'));
    fireEvent.keyDown(input, { key: 'Escape' });
    expect(screen.queryByTestId('key-edit-k1')).toBeNull();
    expect(document.activeElement).toBe(open);
  });
});
