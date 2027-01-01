// API 키 줄의 「기기 고르기」 — 안 고름·없음·고름을 가르고, 서버가 막지 않으면 막는다고 말하지 않는다.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { OperatorView } from '@harkroom/shared';
import { usePrefsStore } from '../src/state/prefsStore';
import { useActiveStore } from '../src/state/communities';
import { Controller, setController } from '../src/state/controller';
import { AgentExecCredentials } from '../src/components/settings/AgentExecCredentials';
import { ApiError, type ExecCredentialRow, type ExecLinesView, type ExecLineStatus } from '../src/lib/api';
import { fakeApi } from './helpers/fakeApi';

const op = (id: string, name: string, over: Partial<OperatorView> = {}) => ({ id, name, label: null, ownerAccountId: 'u1', online: true, revokedAt: null, ...over }) as unknown as OperatorView;
const KEY: ExecCredentialRow = { id: 'k1', name: 'team-key', kind: 'key', harnesses: ['claude-code'], keyLinkId: 'l1', operatorId: null, poolName: null, usable: true, position: 0 };
const on = (operatorId: string) => ({ operatorId, usable: true, state: 'present' as const });
const off = (operatorId: string, why: string, state: 'absent' | 'error' = 'absent') => ({ operatorId, usable: false, why, state });

function show(line: Partial<ExecLineStatus>, { canEdit = true, api: more = {} }: { canEdit?: boolean; api?: Record<string, unknown> } = {}) {
  const api = fakeApi({
    execCredentials: vi.fn(async () => [KEY]),
    agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [KEY] })),
    operators: vi.fn(async () => [op('op-1', 'mac-a'), op('op-2', 'linux-b'), op('op-3', 'mac-c', { online: false }), op('op-x', 'theirs', { ownerAccountId: 'u2' }), op('op-old', 'gone', { revokedAt: '2026-01-01T00:00:00Z' })]),
    agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({
      configured: true, harness: 'claude-code', deviceGate: false, limits: true, devices: [],
      lines: [{ id: 'k1', kind: 'key', position: 0, isDefault: true, humanPins: 0, devices: [on('op-1'), on('op-2')], ...line }],
    })),
    ...more,
  });
  setController(new Controller(api));
  render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit={canEdit} runsOnOperatorId="op-1" />);
  return api;
}
const open = async () => { fireEvent.click(await screen.findByTestId('exec-key-devices-open-k1')); return screen.getByTestId('exec-key-devices-form-k1'); };
const box = (id: string) => within(screen.getByTestId(`exec-key-device-${id}`)).getByRole('checkbox') as HTMLInputElement;
const save = () => screen.getByRole('button', { name: '저장' }) as HTMLButtonElement;
const note = () => screen.getByTestId('exec-key-devices-note-k1');

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useActiveStore.getState().set({ me: { id: 'u1', handle: 'hana' } } as never);
});
afterEach(() => {
  cleanup();
  useActiveStore.getState().reset();
  usePrefsStore.getState().setLocale('system');
  setController(null as unknown as Controller);
});

it('기기를 모르는 옛 서버면 버튼도 글도 없다', async () => {
  show({});
  await screen.findByTestId('exec-credential-k1');
  expect(screen.queryByTestId('exec-key-devices-open-k1')).toBeNull();
  expect(screen.queryByTestId('exec-key-devices-note-k1')).toBeNull();
});

it('아직 안 고른 줄은 「기기를 골라 주세요」이고, 고르기 전에는 저장할 수 없고, 고르면 그 기기만 보낸다', async () => {
  const api = show({ keyDevices: null, keyDevicesEnforced: true });
  await open();
  expect(note().textContent).toContain('기기를 골라 주세요');
  expect(box('op-1').checked).toBe(false);
  expect(save().disabled).toBe(true);
  // 남의 기기·폐기된 기기는 나오지 않는다.
  expect(screen.queryByTestId('exec-key-device-op-x')).toBeNull();
  expect(screen.queryByTestId('exec-key-device-op-old')).toBeNull();
  // 이 에이전트를 돌리지 않는 기기는 그렇게 적는다.
  expect(screen.getByTestId('exec-key-device-op-3').textContent).toContain('이 에이전트를 돌리는 기기가 아님');
  fireEvent.click(box('op-1'));
  fireEvent.click(box('op-2'));
  fireEvent.click(save());
  await waitFor(() => expect(api.setExecKeyDevices).toHaveBeenCalledWith('k1', 'a1', ['op-1', 'op-2']));
  await screen.findByTestId('exec-key-devices-saved');
  expect(screen.queryByTestId('exec-key-devices-form-k1')).toBeNull();
});

it('모두 빼면 무엇이 생기는지 알리고 빈 목록을 보낸다', async () => {
  const api = show({ keyDevices: ['op-1'], keyDevicesEnforced: true, devices: [on('op-1'), off('op-2', 'key_device_off')] });
  await open();
  expect(save().disabled).toBe(true);
  fireEvent.click(box('op-1'));
  expect(screen.getByTestId('exec-key-devices-empty')).toBeTruthy();
  expect(screen.getByTestId('exec-key-devices-dropped').textContent).toContain('이미 받은 키는 남는다');
  fireEvent.click(save());
  await waitFor(() => expect(api.setExecKeyDevices).toHaveBeenCalledWith('k1', 'a1', []));
});

it('쓸 기기가 없는 줄은 칩을 늘어놓지 않고 「정한 기기가 없다」로 적는다', async () => {
  show({ keyDevices: [], keyDevicesEnforced: true, devices: [off('op-1', 'key_device_off'), off('op-2', 'key_device_off')] });
  const row = await screen.findByTestId('exec-credential-k1');
  expect(note().textContent).toContain('정한 기기가 없다 — 이 키로는 돌지 않는다');
  expect(within(row).queryAllByTestId('device-chip')).toHaveLength(0);
  expect(screen.queryByTestId('exec-credential-why-k1')).toBeNull();
});

it('서버가 아직 막지 않으면 고른 기기에서만 쓴다고 말하지 않는다', async () => {
  show({ keyDevices: ['op-1'], keyDevicesEnforced: false });
  await open();
  expect(note().textContent).toBe('고른 기기: mac-a · 아직 다른 기기를 막지는 않는다');
  expect(screen.getByTestId('exec-key-devices-hint').textContent).not.toContain('고른 기기에서만 이 키를 꺼낼 수 있다');
});

it('골랐지만 허락이 다른 기기에 묶인 기기는 칩을 감추지 않고 까닭을 적는다', async () => {
  show({ keyDevices: ['op-1', 'op-2'], keyDevicesEnforced: true, devices: [on('op-1'), off('op-2', 'grant_other_device', 'error')] });
  await open();
  expect(note().textContent).toContain('linux-b: 허락이 다른 기기에 묶여');
  // 같은 까닭을 칩 아래에 한 번 더 적지 않는다.
  expect(screen.queryByTestId('device-chip-why')).toBeNull();
  expect(screen.getAllByTestId('device-chip').map((c) => c.textContent).join()).toContain('linux-b');
  expect(screen.getByTestId('exec-key-device-op-2').textContent).toContain('허락이 다른 기기에 묶임');
});

it.each([['ko', '이 키를 쓰는 기기가 없다', '지금은 전처럼 돈다', '먼저 기기 목록에서 그 기기를 지우고'], ['en', 'no device uses this key', 'For now it runs as before', 'remove it from your devices first']] as const)(
  '서버가 아직 막지 않을 때 모두 빼면 지금은 전처럼 돈다고 적고, 잃어버린 기기는 먼저 지우라고 한다(%s)', async (locale, never, now, first) => {
    usePrefsStore.getState().setLocale(locale);
    show({ keyDevices: ['op-1'], keyDevicesEnforced: false });
    await open();
    fireEvent.click(box('op-1'));
    expect(screen.getByTestId('exec-key-devices-empty').textContent).toContain(now);
    expect(screen.getByTestId('exec-key-devices-form-k1').textContent).not.toContain(never);
    expect(screen.getByTestId('exec-key-devices-dropped').textContent).toContain(first);
  });

it.each([[['op-3'], true], [['op-1', 'op-3'], true], [['op-1', 'op-3'], false]])('고른 기기 %j 가운데 에이전트를 돌리지 않는 기기는 줄에 까닭과 함께 남는다(막는 중 %s)', async (keyDevices, enforced) => {
  show({ keyDevices, keyDevicesEnforced: enforced, devices: [keyDevices.includes('op-1') ? on('op-1') : off('op-1', 'key_device_off')] });
  await screen.findByTestId('exec-key-devices-note-k1');
  const said = note().querySelector('[data-kind="not-running"]')!.textContent!;
  expect(said).toContain('mac-c: 골랐지만 이 에이전트를 돌리는 기기가 아니다');
  expect(said).not.toContain('mac-a');
});

// 키 기기 고르기만 켠 서버는 `keyDevicesRun` 을 싣지 않고, 도는 기기를 줄에서 정하는 서버만 싣는다.
it.each([
  ['ko', undefined, '! 기기를 골라 주세요 — 고를 때까지 전처럼 돈다'], ['ko', true, '✕ 기기를 골라 주세요 — 고를 때까지 이 키로는 돌지 않는다'],
  ['en', undefined, '! Choose devices — until you do, it runs as before'], ['en', true, '✕ Choose devices — until you do, nothing runs on this key'],
] as const)('아직 안 고른 줄은 도는 기기를 줄에서 정할 때만 돌지 않는다고 적는다(%s, %s)', async (locale, run, said) => {
  usePrefsStore.getState().setLocale(locale);
  show({ keyDevices: null, keyDevicesEnforced: true, ...(run === undefined ? {} : { keyDevicesRun: run }) });
  await screen.findByTestId('exec-key-devices-note-k1');
  expect(note().querySelector('[data-kind="pick"]')!.textContent).toBe(said);
});

it.each([[undefined, true], [false, true], [true, false]] as const)('고르는 것만으로 도는 기기에는 「돌리는 기기가 아님」이라고 적지 않는다(keyDevicesRun %s)', async (run, warns) => {
  show({ keyDevices: null, keyDevicesEnforced: true, ...(run === undefined ? {} : { keyDevicesRun: run }) });
  await open();
  expect(screen.getByTestId('exec-key-device-op-3').textContent!.includes('이 에이전트를 돌리는 기기가 아님')).toBe(warns);
  expect(screen.getByTestId('exec-key-device-op-1').textContent).not.toContain('이 에이전트를 돌리는 기기가 아님');
});

it.each([[undefined, true], [true, false], [false, false]] as const)('안 고른 줄은 줄에서 도는 기기를 정할 때 기기 칩을 늘어놓지 않는다(keyDevicesRun %s)', async (run, chips) => {
  show({ keyDevices: null, keyDevicesEnforced: true, ...(run === undefined ? {} : { keyDevicesRun: run }) });
  await screen.findByTestId('exec-key-devices-note-k1');
  expect(screen.queryAllByTestId('device-chip').length > 0).toBe(chips);
});

// 책임자가 넣은 키인데 못 도는 것은 사용 중지처럼 키 탓이 아닌 때다.
it.each([
  [false, 'mac-c: 골랐지만 이 키로는 그 기기에서 돌지 않는다. 에이전트 책임자가 넣은 키가 아니다'],
  [true, 'mac-c: 골랐지만 지금은 그 기기에서 돌지 않는다'],
])('줄에서 도는 기기를 정하는 서버면 골랐는데 못 도는 기기에 「기기를 더하라」고 하지 않는다(keyDevicesRun %s)', async (run, want) => {
  show({ keyDevices: ['op-3'], keyDevicesEnforced: true, keyDevicesRun: run });
  await screen.findByTestId('exec-key-devices-note-k1');
  const said = note().querySelector('[data-kind="not-running"]')!.textContent!;
  expect(said).toBe(`✕ ${want}`);
});

it.each([[true, '✕'], [false, '!']])('쓸 기기가 없는 줄의 표시는 막는 중일 때만 ✕ 다(막는 중 %s)', async (enforced, mark) => {
  show({ keyDevices: [], keyDevicesEnforced: enforced });
  await screen.findByTestId('exec-key-devices-note-k1');
  expect(note().textContent!.startsWith(mark)).toBe(true);
});

it('여는 동안 다른 곳에서 목록이 바뀌었으면 보내지 않고 새 목록에서 다시 고르게 한다', async () => {
  const api = show({ keyDevices: ['op-1', 'op-2'], keyDevicesEnforced: true });
  await open();
  const was = await api.agentExecLines('a1');
  vi.mocked(api.agentExecLines).mockResolvedValue({ ...was!, lines: [{ ...was!.lines[0]!, keyDevices: ['op-1'] }] });
  fireEvent.click(box('op-3'));
  fireEvent.click(save());
  await screen.findByTestId('exec-key-devices-stale');
  expect(api.setExecKeyDevices).not.toHaveBeenCalled();
  expect([box('op-1').checked, box('op-2').checked, box('op-3').checked]).toEqual([true, false, false]);
  fireEvent.click(box('op-3'));
  fireEvent.click(save());
  await waitFor(() => expect(api.setExecKeyDevices).toHaveBeenCalledWith('k1', 'a1', ['op-1', 'op-3']));
});

it.each([
  ['줄 상태가 없다(404)', () => null],
  ['그 키 줄이 없다', (was: ExecLinesView) => ({ ...was, lines: [] })],
  ['줄에 기기 목록이 없다', (was: ExecLinesView) => ({ ...was, lines: [{ ...was.lines[0]!, keyDevices: undefined }] })],
] as const)('저장 직전에 지금 목록을 확인하지 못하면 보내지 않고 까닭을 적는다: %s', async (_name, reread) => {
  const api = show({ keyDevices: null, keyDevicesEnforced: true });
  await open();
  const was = await api.agentExecLines('a1');
  vi.mocked(api.agentExecLines).mockResolvedValue(reread(was!) as ExecLinesView | null);
  fireEvent.click(box('op-2'));
  fireEvent.click(save());
  expect((await screen.findByTestId('exec-key-devices-failed')).textContent).toContain('지금 고른 기기를 확인하지 못했다');
  expect(api.setExecKeyDevices).not.toHaveBeenCalled();
  expect(box('op-2').checked).toBe(true);
});

it('저장이 거절되면 고른 것을 남기고 까닭을 적는다', async () => {
  show({ keyDevices: null, keyDevicesEnforced: true }, { api: { setExecKeyDevices: vi.fn(async () => { throw new ApiError(400, 'invalid', 'operatorId: invalid'); }) } });
  await open();
  fireEvent.click(box('op-2'));
  fireEvent.click(save());
  expect((await screen.findByTestId('exec-key-devices-failed')).textContent).toContain('내 기기가 아니거나 지워진 것');
  expect(box('op-2').checked).toBe(true);
});

it('기기 목록을 못 읽으면 고를 수 없다', async () => {
  show({ keyDevices: ['op-1'], keyDevicesEnforced: true }, { api: { operators: vi.fn(async () => { throw new Error('down'); }) } });
  await open();
  expect(within(screen.getByTestId('exec-key-devices-form-k1')).getByRole('alert')).toBeTruthy();
  expect(save().disabled).toBe(true);
});

it('책임자가 아니면 글만 보이고 버튼은 없다', async () => {
  show({ keyDevices: null, keyDevicesEnforced: true }, { canEdit: false });
  await screen.findByTestId('exec-key-devices-note-k1');
  expect(screen.queryByTestId('exec-key-devices-open-k1')).toBeNull();
});

it.each([[true, true], [false, false]])('키 줄을 뺄 때 기기 제한이 풀린다고 알린다(막는 중 %s)', async (enforced, says) => {
  show({ keyDevices: ['op-1'], keyDevicesEnforced: enforced });
  fireEvent.click(await screen.findByTestId('exec-credential-remove-k1'));
  expect(document.body.textContent!.includes('기기 제한도 없어진다')).toBe(says);
});

const KEY2: ExecCredentialRow = { ...KEY, id: 'k2', name: 'other-key', keyLinkId: 'l2', position: 1 };
/** 두 줄 모두 고칠 수 있는 키(「키 넣기」로 넣은 것)다. */
const twoKeys = () => {
  const row = (id: string, position: number) => ({ id, kind: 'key', position, isDefault: position === 0, humanPins: 0, devices: [on('op-1')], keyDevices: ['op-1'], keyDevicesEnforced: true });
  show({}, { api: {
    execCredentials: vi.fn(async () => [KEY, KEY2]),
    agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [KEY, KEY2] })),
    agentExecLines: vi.fn(async () => ({ configured: true, harness: 'claude-code', deviceGate: false, limits: true, devices: [], lines: [row('k1', 0), row('k2', 1)] })),
    execKeyLinks: vi.fn(async () => [{ id: 'l1', entered: true }, { id: 'l2', entered: true }]),
    execKeySettings: vi.fn(async () => ({ provider: 'anthropic', custom: false, baseUrl: '', model: null, envNames: [] })),
  } });
};
const press = (what: 'replace' | 'devices', id: string) => fireEvent.click(screen.getByTestId(`exec-key-${what}-open-${id}`));
const forms = () => [...document.querySelectorAll('form')].map((f) => f.getAttribute('data-testid'));

it('키 줄의 폼은 하나만 열린다 — 다른 것을 열면 앞의 것이 닫힌다', async () => {
  twoKeys();
  await screen.findByTestId('exec-key-replace-open-k1');
  press('replace', 'k1');
  await screen.findByLabelText(/키/, { selector: 'input[type="password"]' });
  expect(forms()).toEqual(['key-edit-k1']);
  press('devices', 'k1');
  expect(forms()).toEqual(['exec-key-devices-form-k1']);
  press('devices', 'k2');
  expect(forms()).toEqual(['exec-key-devices-form-k2']);
  press('devices', 'k2');
  expect(forms()).toEqual([]);
});

it.each(['replace', 'devices'] as const)('저장하지 않은 내용이 있으면(%s) 닫지 않고 까닭을 누른 줄에 적는다', async (first) => {
  twoKeys();
  await screen.findByTestId('exec-key-replace-open-k1');
  press(first, 'k1');
  if (first === 'devices') fireEvent.click(box('op-2'));
  else fireEvent.change(await screen.findByLabelText(/키/, { selector: 'input[type="password"]' }), { target: { value: 'test-key-value-000' } });
  const was = forms();
  press('devices', 'k2');
  expect(forms()).toEqual(was);
  expect(within(screen.getByTestId('exec-credential-k2')).getByTestId('exec-key-form-held').textContent).toContain(`${KEY.name} 칸에 저장하지 않은 내용이 있다`);
  // 취소하면 안내도 사라지고 다른 폼을 열 수 있다.
  fireEvent.click(screen.getByRole('button', { name: '취소' }));
  expect(screen.queryByTestId('exec-key-form-held')).toBeNull();
  press('devices', 'k2');
  expect(forms()).toEqual(['exec-key-devices-form-k2']);
});

it.each([[[], true], [['op-1'], false], [undefined, false]])('새로 넣은 키 줄의 쓸 기기가 %j 이면 고르라는 안내가 %s', async (keyDevices, told) => {
  const NEW = { ...KEY, id: 'k9', keyLinkId: 'l9', position: 1 };
  let rows = [KEY];
  show({}, { api: {
    execCredentials: vi.fn(async () => rows),
    agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: rows })),
    enterAgentExecKey: vi.fn(async () => { rows = [KEY, NEW]; return { id: 'k9' }; }),
    agentExecLines: vi.fn(async () => ({ configured: true, harness: 'claude-code', deviceGate: false, limits: true, devices: [],
      lines: rows.map((r, position) => ({ id: r.id, kind: 'key', position, isDefault: position === 0, humanPins: 0, devices: [on('op-1')], keyDevices: r.id === 'k9' ? keyDevices : [], keyDevicesEnforced: true })) })),
  } });
  fireEvent.click(await screen.findByTestId('exec-key-add-open'));
  fireEvent.change(screen.getByLabelText('키'), { target: { value: 'test-key-value-000' } });
  fireEvent.click(screen.getByText('넣기'));
  await screen.findByTestId('exec-credential-k9');
  expect(screen.queryByTestId('exec-key-no-device')?.textContent.includes('쓸 기기가 아직 없으니') ?? false).toBe(told);
});
