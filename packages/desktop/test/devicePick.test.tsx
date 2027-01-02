import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { readDeviceWait, type MessageRow, type OperatorView } from '@harkroom/shared';
import { useActiveStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { ApiClient, ApiError, type AgentDeviceView, type DeviceLineView } from '../src/lib/api';
import { AgentDevicePick } from '../src/components/settings/AgentDevicePick';
import { ExtraDevicesSection } from '../src/components/settings/ExtraDevicesSection';
import { ThreadDeviceChip } from '../src/components/ThreadDeviceChip';
import { WakeRow } from '../src/components/WakeRow';
import { MessageItem } from '../src/components/MessageItem';
import { threadWorkItems } from '../src/lib/threadWork';
import { systemLineShape } from '../src/lib/systemLine';
import { stallChoiceText } from '../src/lib/stallChoice';
import { translator } from '../src/i18n';
import { acc, msg } from './helpers/fakeApi';

const HOME = { id: 'd-home', operatorId: 'o-home', name: 'home-mac', live: false, usable: true };
const WORK = { id: 'd-work', operatorId: 'o-work', name: 'work-mac', live: true, usable: true };
const SPARE = { id: 'd-spare', operatorId: 'o-spare', name: 'spare-box', live: true, usable: false, why: 'no_connection' };
const VIEW: AgentDeviceView = { agentDevice: null, threadDevice: null, devices: [HOME, WORK, SPARE] };
const LINE: DeviceLineView = { agentId: 'ag', kind: 'wait', state: 'waiting', canMove: true, devices: [{ ...HOME, picked: true, order: 0 }, WORK, SPARE] };

function ctl(extra: Record<string, unknown>) { setController(extra as unknown as Controller); }
function as(meId: string) {
  useActiveStore.setState({ me: acc(meId, meId), accounts: { owner: acc('owner', 'owner'), guest: acc('guest', 'guest'), ag: acc('ag', 'builder', 'agent', false, { ownerAccountId: 'owner' }) } });
}
beforeEach(() => { usePrefsStore.getState().setLocale('ko'); as('owner'); });
afterEach(() => { cleanup(); setController(null); usePrefsStore.getState().setLocale('system'); });

const wake = (extra: Record<string, unknown>, body = '') => msg('w1', 'c1', 1, body, 'ag', {
  kind: 'wake', meta: { kind: 'wake', wake: { wakeAt: '2099-01-09T03:00:00Z', ...extra } } as unknown as MessageRow['meta'],
});

describe('API reads', () => {
  it('turns 403, 404 and 409 into null, and throws the rest', async () => {
    const api = new ApiClient('http://x');
    const req = vi.spyOn(api as unknown as { req: () => Promise<unknown> }, 'req');
    for (const status of [403, 404, 409]) {
      req.mockRejectedValueOnce(new ApiError(status, 'x', 'x'));
      expect(await api.agentDevice('ag')).toBeNull();
    }
    req.mockRejectedValueOnce(new ApiError(500, 'x', 'x'));
    await expect(api.agentDevice('ag')).rejects.toThrow();
  });
  it('leaves `only` out when the device is cleared', async () => {
    const api = new ApiClient('http://x');
    const req = vi.spyOn(api as unknown as { req: (...a: unknown[]) => Promise<unknown> }, 'req').mockResolvedValue(undefined);
    await api.setAgentDevice('ag', null, 't1');
    expect(req).toHaveBeenCalledWith('PUT', '/exec/agents/ag/device', { deviceId: null, threadRootId: 't1' });
  });
});

describe('agent settings', () => {
  const mount = (agentDevice: () => Promise<unknown>, extra: Record<string, unknown> = {}, onReady = vi.fn()) => {
    ctl({ agentDevice: vi.fn(agentDevice), ...extra });
    render(<AgentDevicePick agentId="ag" agentName="builder" onReady={onReady} runnerOf={(id) => (id === 'o-work' ? { state: 'refused', reason: 'x' } as never : undefined)} />);
    return onReady;
  };
  it('draws nothing when the server has it off', async () => {
    const ready = mount(async () => null);
    await Promise.resolve();
    expect(document.body.textContent).toBe('');
    expect(ready).not.toHaveBeenCalledWith(true);
  });
  it('says 확인하지 못함, not 정하지 않음, when the read fails', async () => {
    const ready = mount(async () => { throw new Error('x'); });
    expect((await screen.findByTestId('agent-device-value')).textContent).toContain('확인하지 못함');
    expect(document.body.textContent).not.toContain('정하지 않음');
    expect(ready).not.toHaveBeenCalledWith(true);
  });
  it('shows one line, then every device with its state and reason, and saves', async () => {
    const setAgentDevice = vi.fn(async () => {});
    const ready = mount(async () => VIEW, { setAgentDevice });
    expect((await screen.findByTestId('agent-device-value')).textContent).toBe('정하지 않음');
    expect(ready).toHaveBeenCalledWith(true);
    expect(screen.queryAllByTestId('device-option')).toHaveLength(0);
    fireEvent.click(screen.getByTestId('agent-device-toggle'));
    const rows = screen.getAllByTestId('device-option');
    expect(rows).toHaveLength(4);
    expect(rows[1]!.textContent).toContain('꺼짐');
    expect(rows[2]!.textContent).toContain('켜짐');
    expect(screen.getByTestId('agent-device-refused')).toBeTruthy();
    expect(rows[3]!.textContent).toContain('이 기기에서 쓸 연결이 없다');
    expect(rows[3]!.querySelector('input')!.disabled).toBe(true);
    fireEvent.click(rows[1]!.querySelector('input')!);
    expect(screen.getByTestId('agent-device-only-note').textContent).toBe('꺼져 있으면 켜진 다른 기기에서 돈다');
    fireEvent.click(screen.getByTestId('agent-device-only'));
    expect(screen.getByTestId('agent-device-only-note').textContent).toBe('꺼져 있으면 다른 기기로 가지 않고 기다린다');
    fireEvent.click(screen.getByTestId('agent-device-save'));
    await waitFor(() => expect(setAgentDevice).toHaveBeenCalledWith('ag', { deviceId: 'd-home', only: true }));
  });
  it('keeps only restart and merge line in the menu, by the current registration id', async () => {
    const restartAgent = vi.fn(async () => ({ operatorIds: ['o-work'] }));
    mount(async () => VIEW, { restartAgent });
    fireEvent.click(await screen.findByTestId('agent-device-toggle'));
    fireEvent.click(screen.getByRole('button', { name: /work-mac/ }));
    expect(screen.getAllByRole('menuitem').map((b) => b.textContent)).toEqual(['이 기기만 재시작', '머지 줄 보기']);
    fireEvent.click(screen.getAllByRole('menuitem')[0]!);
    await waitFor(() => expect(restartAgent).toHaveBeenCalledWith('ag', 'o-work'));
  });
});

describe('the old device list', () => {
  const op = (id: string): OperatorView => ({ id, ownerAccountId: 'owner', name: id, createdAt: '2026-12-01T00:00:00Z', lastSeenAt: null, revokedAt: null, online: true, version: null });
  const row = (operatorId: string) => ({ agentId: 'ag', operatorId, addedBy: 'owner', addedAt: '2026-12-01T00:00:00Z', effective: true });
  const mount = (runDevice?: boolean) => {
    ctl({ listAllowedOperators: async () => ({ allowed: [row('o-a'), row('o-b')], mode: 'on', ...(runDevice ? { runDevice } : {}) }) });
    render(<ExtraDevicesSection agentId="ag" assignedOperatorId="o-a" operators={[op('o-a'), op('o-b'), op('o-c')]} isAdmin myId="owner" onMakeBase={async () => null} onUnassign={async () => null} />);
  };
  const items = () => screen.getAllByRole('menuitem').map((b) => b.textContent);
  it('keeps add and remove while the switch is off', async () => {
    mount();
    await screen.findByTestId('agent-extra-devices');
    fireEvent.click(screen.getAllByRole('button', { name: /더보기|메뉴|o-b/ }).at(-1)!);
    expect(items().length).toBeGreaterThan(2);
  });
  it('drops them when connections decide the devices', async () => {
    mount(true);
    await screen.findByTestId('agent-extra-devices');
    fireEvent.click(screen.getAllByRole('button', { name: /더보기|메뉴|o-b/ }).at(-1)!);
    expect(items()).toEqual(['이 기기만 재시작', '머지 줄 보기']);
    expect(screen.queryByRole('button', { name: /기기 더하기|추가/ })).toBeNull();
  });
});

describe('thread device', () => {
  const mount = (view: AgentDeviceView | null, extra: Record<string, unknown> = {}) => {
    const agentDevice = vi.fn(async () => view);
    ctl({ agentDevice, ...extra });
    const open = vi.fn();
    render(<ThreadDeviceChip rootId="t1" agentId="ag" handle="builder" onOpenSettings={open} />);
    return { agentDevice, open };
  };
  it('does not ask or draw for someone who does not own the agent', async () => {
    as('guest');
    const { agentDevice } = mount(VIEW);
    await Promise.resolve();
    expect(agentDevice).not.toHaveBeenCalled();
    expect(document.body.textContent).toBe('');
  });
  it('draws nothing when the server has it off', async () => {
    const { agentDevice } = mount(null);
    await waitFor(() => expect(agentDevice).toHaveBeenCalledWith('ag', 't1'));
    expect(document.body.textContent).toBe('');
  });
  it('sets the device for this thread and warns what does not move', async () => {
    const setAgentDevice = vi.fn(async () => {});
    mount(VIEW, { setAgentDevice });
    fireEvent.click(await screen.findByTestId('thread-device-chip'));
    expect(screen.getByTestId('thread-device-picker').textContent).toContain('올리지 않은 커밋은 따라가지 않는다');
    fireEvent.click(screen.getAllByTestId('device-option')[2]!.querySelector('input')!);
    fireEvent.click(screen.getByTestId('thread-device-save'));
    await waitFor(() => expect(setAgentDevice).toHaveBeenCalledWith('ag', { deviceId: 'd-work', only: false }, 't1'));
  });
  it('names the agent in the chip row, and leaves the name out in the table', async () => {
    mount(VIEW);
    expect((await screen.findByTestId('thread-device-chip')).textContent).toContain('@builder기기기본');
    cleanup();
    mount({ ...VIEW, agentDevice: { deviceId: 'd-home', only: true } });
    expect((await screen.findByTestId('thread-device-fixed')).textContent).toContain('@builder기기home-mac');
    cleanup();
    ctl({ agentDevice: async () => VIEW });
    render(<ThreadDeviceChip rootId="t1" agentId="ag" handle="builder" inPanel />);
    expect((await screen.findByTestId('thread-device-chip')).textContent).not.toContain('@builder');
  });
  it('locks when the agent runs only on one device, and points to its settings', async () => {
    const { open } = mount({ ...VIEW, agentDevice: { deviceId: 'd-home', only: true } });
    expect((await screen.findByTestId('thread-device-fixed')).textContent).toContain('home-mac');
    expect(screen.queryByTestId('thread-device-chip')).toBeNull();
    fireEvent.click(screen.getByTestId('thread-device-settings'));
    expect(open).toHaveBeenCalled();
  });
});

describe('wait row', () => {
  const waiting = () => wake({ deviceWait: { callId: 'm0', rootWorkId: null } });
  it('reads each phase from the line', () => {
    const at = '2026-12-02T00:00:00Z';
    const phase = (w: Record<string, unknown>) => readDeviceWait({ wakeAt: at, ...w } as never)?.phase;
    expect(phase({})).toBeUndefined();
    expect(phase({ deviceWait: {} })).toBe('waiting');
    expect(phase({ deviceWait: {}, firedAt: at })).toBe('started');
    expect(phase({ deviceWait: { moved: true }, firedAt: at })).toBe('moved');
    expect(phase({ deviceWait: { ended: 'stopped' }, canceledAt: at })).toBe('stopped');
    expect(phase({ deviceWait: { ended: 'gone' } })).toBe('ended');
    expect(phase({ deviceWait: {}, canceledAt: at })).toBe('ended');
  });
  it('tells others that it waits, without a name, a button or a request', async () => {
    as('guest');
    const deviceLine = vi.fn(async () => LINE);
    ctl({ deviceLine });
    render(<WakeRow message={waiting()} />);
    await Promise.resolve();
    expect(deviceLine).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain('정해 둔 기기가 꺼져 있어 기다린다');
    expect(document.body.textContent).toContain('다른 기기로 옮기는 것은 책임자가 한다');
    expect(document.body.textContent).not.toContain('home-mac');
    expect(screen.queryByTestId('device-wait-stop')).toBeNull();
  });
  it('lets the owner start it on a device that is on', async () => {
    const startDeviceLine = vi.fn(async () => {});
    ctl({ deviceLine: async () => LINE, startDeviceLine });
    render(<WakeRow message={waiting()} />);
    expect((await screen.findByTestId('device-wait-picked')).textContent).toContain('home-mac');
    fireEvent.click(screen.getByTestId('device-wait-move'));
    fireEvent.click(screen.getByTestId('device-wait-start'));
    await waitFor(() => expect(startDeviceLine).toHaveBeenCalledWith('w1', 'd-work'));
  });
  it('offers only stop when it cannot move', async () => {
    const stopDeviceLine = vi.fn(async () => {});
    ctl({ deviceLine: async () => ({ ...LINE, canMove: false }), stopDeviceLine });
    render(<WakeRow message={waiting()} />);
    fireEvent.click(await screen.findByTestId('device-wait-stop'));
    expect(screen.queryByTestId('device-wait-move')).toBeNull();
    await waitFor(() => expect(stopDeviceLine).toHaveBeenCalledWith('w1'));
  });
  for (const [name, canMove, devices, text] of [
    ['another device is on but this runs only here', false, LINE.devices, '이 기기에서만 하는 일이다'],
    ['only this device can run it', false, [LINE.devices[0]!, SPARE], '지금 옮길 수 있는 다른 기기가 없다'],
    ['every other device is off', true, [LINE.devices[0]!, { ...WORK, live: false }], '지금 옮길 수 있는 다른 기기가 없다'],
  ] as const) {
    it(`says why it cannot move: ${name}`, async () => {
      ctl({ deviceLine: async () => ({ ...LINE, canMove, devices: [...devices] }) });
      render(<WakeRow message={waiting()} />);
      expect((await screen.findByTestId('device-wait-cannot')).textContent).toBe(text);
      expect(screen.queryByTestId('device-wait-move')).toBeNull();
    });
  }
  it('says it waits for an answer once the question is due', () => {
    ctl({ deviceLine: async () => LINE });
    render(<WakeRow message={wake({ wakeAt: '2026-01-01T00:00:00Z', deviceWait: { callId: 'm0', rootWorkId: null } })} />);
    const text = screen.getByTestId('device-wait-row').textContent;
    expect(text).toContain('답할 때까지 시작하지 않는다');
    expect(text).not.toContain('켜지면 바로 시작한다');
  });
  it('tells the owner when the devices could not be read, and reads again', async () => {
    const deviceLine = vi.fn(async () => LINE).mockRejectedValueOnce(new ApiError(500, 'x', 'x'));
    ctl({ deviceLine });
    render(<WakeRow message={waiting()} />);
    expect((await screen.findByTestId('device-wait-unread')).textContent).toContain('기기를 확인하지 못함');
    fireEvent.click(screen.getByTestId('device-wait-retry'));
    expect((await screen.findByTestId('device-wait-picked')).textContent).toContain('home-mac');
    expect(screen.queryByTestId('device-wait-unread')).toBeNull();
  });
  it('stays quiet when the owner may not read the line', async () => {
    const deviceLine = vi.fn(async () => null);
    ctl({ deviceLine });
    render(<WakeRow message={waiting()} />);
    await waitFor(() => expect(deviceLine).toHaveBeenCalled());
    expect(screen.queryByTestId('device-wait-unread')).toBeNull();
  });
  for (const [code, text, over] of [
    ['already_started', '이미 시작했다', true], ['wait_over', '이미 닫힌 일이다', true],
    ['device_off', '그새 꺼졌다', false], ['device_fixed', '옮길 수 없다', false],
  ] as const) {
    it(`explains ${code}`, async () => {
      ctl({ deviceLine: async () => LINE, startDeviceLine: async () => { throw new ApiError(409, code, code); } });
      render(<WakeRow message={waiting()} />);
      fireEvent.click(await screen.findByTestId('device-wait-move'));
      fireEvent.click(screen.getByTestId('device-wait-start'));
      expect((await screen.findByTestId('device-wait-note')).textContent).toContain(text);
      expect(screen.queryByTestId('device-wait-stop') === null).toBe(over);
    });
  }
  it('draws the move row with the name for the owner only', async () => {
    const line: DeviceLineView = { ...LINE, kind: 'move', devices: [{ ...WORK, picked: true }] };
    ctl({ deviceLine: async () => line });
    render(<WakeRow message={wake({ deviceMove: {} })} />);
    await waitFor(() => expect(screen.getByTestId('device-move-row').textContent).toContain('이 턴이 끝나면 work-mac에서 잇는다'));
    cleanup();
    as('guest');
    render(<WakeRow message={wake({ deviceMove: {} })} />);
    expect(screen.getByTestId('device-move-row').textContent).toContain('정해 둔 기기에서 잇는다');
  });
  it('uses the plain reason when the work could not be carried over', () => {
    ctl({ deviceLine: async () => null });
    render(<WakeRow message={wake({ deviceMove: {}, notLinked: { reason: 'check CI' } }, 'server prefix check CI')} />);
    const text = screen.getByTestId('device-move-row').textContent;
    expect(text).toContain('맡은 일의 연결은 넘어가지 않는다 — 권한을 다시 물을 수 있다');
    expect(text).toContain('check CI');
    expect(text).not.toContain('server prefix');
  });
});

describe('system line, 7-day question and lists', () => {
  const ended = msg('s1', 'c1', 2, '서버 글', 'ag', { kind: 'system', meta: { deviceWaitEnded: { lineId: 'w1', callId: '00000000-0000-4000-8000-0000000000c1', why: 'gone' } } as unknown as MessageRow['meta'] });
  it('names the agent, gives the reason and links the request', () => {
    ctl({});
    expect(systemLineShape(ended)).toBe('response');
    render(<MessageItem message={ended} />);
    const line = screen.getByTestId('system-i18n-line').textContent;
    expect(line).toContain('builder 가 기다리던 일을 시작하지 않습니다 — 부른 글이 지워졌거나 채널이 보관됐습니다');
    expect(screen.getByTestId('device-wait-call')).toBeTruthy();
  });
  it('lists a device wait without a time', () => {
    const wakes = [{ id: 1, agentAccountId: 'ag', channelId: 'c1', threadRootId: 't1', messageId: 'w1', wakeAt: '2099-01-09T03:00:00Z', reason: 'x', deviceWait: true }] as never;
    const items = threadWorkItems({ messages: [], myAccountId: 'owner', turns: [], wakes, work: [], planBlocked: [], titleOf: () => '', now: Date.now() } as never);
    expect(items).toMatchObject([{ detail: { kind: 'deviceWait' }, at: null, title: null }]);
  });
  it('writes the choices in the app language', () => {
    const meta = { deviceWaitCard: { lineId: 'w1', callId: 'm0', days: 7 } };
    expect(stallChoiceText(meta, 'keep', translator('en'))?.label).toBe('Keep waiting');
    expect(stallChoiceText(meta, 'other', translator('en'))).toBeNull();
  });
  it('shows the devices of the question to the owner only', async () => {
    const card = msg('k1', 'c1', 3, '서버 글', 'ag', { meta: { kind: 'ask', deviceWaitCard: { lineId: 'w1', callId: 'm0', days: 7 }, ask: { prompt: '어떻게 할까요?', to: { kind: 'account', accountId: 'owner' }, options: [{ id: 'keep', label: '계속 기다리기' }, { id: 'stop', label: '그만두기' }] } } as unknown as MessageRow['meta'] });
    const deviceLine = vi.fn(async () => LINE);
    ctl({ deviceLine });
    render(<MessageItem message={card} />);
    expect((await screen.findByTestId('device-wait-picked')).textContent).toContain('home-mac');
    expect(deviceLine).toHaveBeenCalledWith('w1');
    cleanup();
    as('guest');
    render(<MessageItem message={card} />);
    await Promise.resolve();
    expect(document.body.textContent).not.toContain('home-mac');
  });
});
