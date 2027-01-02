// 「도는 기기」 한 줄이 서면 옛 기기 목록은 접히고, 읽을 수 없는 서버에서는 옛 목록이 그대로 선다.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import type { OperatorView } from '@harkroom/shared';
import { Controller, setController } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { AgentExecCredentials } from '../src/components/settings/AgentExecCredentials';
import { ApiError } from '../src/lib/api';
import { fakeApi } from './helpers/fakeApi';

const OPS = [{ id: 'op-a', name: 'home-mac', label: null, ownerAccountId: 'u1', online: true }] as unknown as OperatorView[];
const mount = (agentDevice: () => Promise<unknown>) => {
  const c = new Controller(fakeApi({
    execCredentials: vi.fn(async () => []), agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [] })), operators: vi.fn(async () => OPS),
    agentExecLines: vi.fn(async () => ({ configured: true, harness: 'claude-code', deviceGate: false, limits: true, lines: [], devices: [] })),
  }));
  setController(c);
  vi.spyOn(c, 'listAllowedOperators').mockImplementation((async () => ({ mode: 'on', allowed: [] })) as never);
  const read = vi.spyOn(c, 'agentDevice').mockImplementation(agentDevice as never);
  const onPicked = vi.fn();
  render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit runsOnOperatorId="op-a"
    devices={{ assignedOperatorId: 'op-a', operators: OPS, isAdmin: true, myId: 'u1', agentName: 'builder', onPicked }} />);
  return { read, onPicked };
};
beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => { cleanup(); setController(null); usePrefsStore.getState().setLocale('system'); });

it('replaces the old device list once the pick is readable', async () => {
  const { onPicked } = mount(async () => ({ agentDevice: null, threadDevice: null, devices: [] }));
  expect((await screen.findByTestId('agent-device-value')).textContent).toBe('정하지 않음');
  await waitFor(() => expect(screen.queryByTestId('agent-extra-devices')).toBeNull());
  expect(onPicked).toHaveBeenLastCalledWith(true);
});
it('keeps the old device list when the server has it off or the read fails', async () => {
  const { read } = mount(async () => null);
  expect(await screen.findByTestId('agent-extra-devices')).toBeTruthy();
  await waitFor(() => expect(read).toHaveBeenCalled());
  expect(screen.queryByTestId('agent-device')).toBeNull();
  cleanup();
  mount(async () => { throw new ApiError(500, 'x', 'x'); });
  expect((await screen.findByTestId('agent-device-value')).textContent).toContain('확인하지 못함');
  expect(await screen.findByTestId('agent-extra-devices')).toBeTruthy();
});
