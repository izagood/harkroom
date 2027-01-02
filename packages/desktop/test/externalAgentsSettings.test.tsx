import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { setController, type Controller } from '../src/state/controller';
import { ExternalAgentDetail, ExternalAgentsSection } from '../src/components/settings/ExternalAgents';
import { ApiError } from '../src/lib/api';
import type { ExternalAgentView } from '../src/lib/externalAgents';
import { acc, chan } from './helpers/fakeApi';

/** 외부 봇 여섯 단계 — 토큰은 한 번만, 평문 주소 안내 없음, 채널 이름을 쳐야 허용, 빠진 단계가 있으면 못 켠다. */
const base = (over: Partial<ExternalAgentView> = {}): ExternalAgentView => ({
  id: 'x1', handle: 'outbot', displayName: 'Out Bot', ownerAccountId: 'u1', state: 'off', pausedReason: null, webhookHost: null,
  tokens: [], channel: null, lastSuccessAt: null, lastFailureAt: null, lastFailureReason: null,
  botUrl: 'https://chat.example.com/bot/mcp', canManage: true, test: null, ...over,
});
const token = { id: 'k1', createdAt: '2027-01-01T00:00:00Z', expiresAt: '2027-04-01T00:00:00Z', lastUsedAt: null };
const ready = { webhookHost: 'hook.example.com', tokens: [token], channel: { channelId: 'c1', name: 'lab', allowedAt: '2027-01-01T00:00:00Z' } };

const api = (first: ExternalAgentView) => {
  let now = first;
  const set = (over: Partial<ExternalAgentView>) => { now = { ...now, ...over }; return now; };
  const c = {
    listExternalAgents: vi.fn(async () => [now]),
    externalAgent: vi.fn(async () => now),
    createExternalAgent: vi.fn(async () => now),
    setExternalWebhook: vi.fn(async () => set({ webhookHost: 'hook.example.com' })),
    createExternalToken: vi.fn(async () => { set({ tokens: [...now.tokens, token] }); return { id: 'k1', token: 'hkbot_fake-once', expiresAt: token.expiresAt }; }),
    revokeExternalToken: vi.fn(async () => set({ tokens: [] })),
    testExternalAgent: vi.fn(async () => { set({ test: { eventId: 'evt_1', status: 'queued', reason: null, createdAt: '', answeredAt: null } }); return { eventId: 'evt_1' }; }),
    allowExternalChannel: vi.fn(async () => set({ channel: ready.channel })),
    endExternalChannel: vi.fn(async () => set({ channel: null, state: 'off' })),
    switchExternalAgent: vi.fn(async (_: string, on: boolean) => set({ state: on ? 'on' : 'off' })),
  };
  const deleteAgent = vi.fn(async () => undefined);
  setController({ externalAgents: () => c, deleteAgent } as unknown as Controller);
  return { ...c, set, deleteAgent };
};
const open = async (v: ExternalAgentView) => {
  const c = api(v);
  const onDeleted = vi.fn();
  render(<ExternalAgentDetail agentId="x1" onBack={() => undefined} onDeleted={onDeleted} />);
  await screen.findByTestId('external-detail');
  return { ...c, onDeleted };
};
const button = (id: string) => screen.getByTestId(id) as HTMLButtonElement;

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({
    me: acc('u1', 'admin', 'human', true), accounts: { u1: acc('u1', 'admin', 'human', true) },
    channels: [chan('c1', 'lab'), { ...chan('c2', 'old'), archivedAt: '2027-01-01T00:00:00Z' }],
  });
});
afterEach(() => { cleanup(); vi.useRealTimers(); usePrefsStore.getState().setLocale('system'); });

describe('외부 봇 묶음', () => {
  it.each([404, 403])('서버가 %i 이면 아무것도 그리지 않는다', async (status) => {
    const c = api(base());
    c.listExternalAgents.mockRejectedValueOnce(new ApiError(status, 'not_found', 'no'));
    const { container } = render(<ExternalAgentsSection onOpen={() => undefined} />);
    await act(async () => undefined);
    expect(container.innerHTML).toBe('');
  });
  it('만들면 그 봇의 단계를 연다', async () => {
    const c = api(base()); const onOpen = vi.fn();
    render(<ExternalAgentsSection onOpen={onOpen} />);
    fireEvent.click(await screen.findByTestId('external-create'));
    fireEvent.change(screen.getByLabelText('핸들'), { target: { value: 'outbot' } });
    fireEvent.click(screen.getByText('만들기'));
    await waitFor(() => expect(onOpen).toHaveBeenCalledWith('x1'));
    expect(c.createExternalAgent).toHaveBeenCalledWith({ handle: 'outbot', displayName: 'outbot' });
  });
});

describe('외부 봇 여섯 단계', () => {
  it('토큰은 만든 직후 한 번만 보이고, 닫거나 다시 열면 없다', async () => {
    await open(base());
    fireEvent.click(button('external-token-create'));
    expect((await screen.findByTestId('external-token-once')).textContent).toContain('hkbot_fake-once');
    fireEvent.click(screen.getByText('넣었다, 닫기'));
    expect(document.body.textContent).not.toContain('hkbot_fake-once');
    cleanup();
    render(<ExternalAgentDetail agentId="x1" onBack={() => undefined} onDeleted={() => undefined} />);
    await screen.findByTestId('external-token');
    expect(document.body.textContent).not.toContain('hkbot_fake-once');
  });

  it.each(['http://chat.example.com/bot/mcp', null])('주소가 %s 이면 주소도 복사 단추도 없고 까닭을 적는다', async (botUrl) => {
    await open(base({ botUrl }));
    expect(screen.queryByText('주소 복사')).toBeNull();
    expect(document.body.textContent).not.toContain('http://');
    expect(screen.getByTestId('external-bot-url-hidden').textContent).toContain('https');
  });

  it('웹훅은 https 만 받고, 저장한 뒤 키와 주소를 화면에 남기지 않는다', async () => {
    const c = await open(base());
    fireEvent.change(screen.getByLabelText('웹훅 주소'), { target: { value: 'http://hook.example.com/x' } });
    fireEvent.change(screen.getByLabelText('웹훅 키'), { target: { value: 'fake-key' } });
    expect((screen.getByText('저장') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText('웹훅 주소'), { target: { value: 'https://hook.example.com/secret-path' } });
    fireEvent.click(screen.getByText('저장'));
    await screen.findByText(/저장됨 · hook.example.com/);
    expect(c.setExternalWebhook).toHaveBeenCalledWith('x1', { url: 'https://hook.example.com/secret-path', key: 'fake-key' });
    expect(document.body.innerHTML).not.toMatch(/secret-path|fake-key/);
  });

  it('채널은 경고를 보고 이름을 그대로 쳐야 허용된다. 보관된 채널은 고를 수 없다', async () => {
    const c = await open(base());
    expect(screen.queryByText('#old')).toBeNull();
    fireEvent.change(screen.getByLabelText('채널'), { target: { value: 'c1' } });
    expect(screen.getByTestId('external-channel-warning').textContent).toContain('외부 서비스로 나간다');
    const name = screen.getByLabelText(/채널 이름/);
    for (const v of ['', 'la', 'Lab']) {
      fireEvent.change(name, { target: { value: v } });
      expect(button('external-channel-allow').disabled).toBe(true);
      fireEvent.submit(name.closest('form')!);
    }
    expect(c.allowExternalChannel).not.toHaveBeenCalled();
    fireEvent.change(name, { target: { value: 'lab' } });
    fireEvent.click(button('external-channel-allow'));
    await waitFor(() => expect(c.allowExternalChannel).toHaveBeenCalledWith('x1', { channelId: 'c1', confirmName: 'lab' }));
  });

  it('빠진 단계가 있으면 켤 수 없고, 다 되면 켜고 끈다', async () => {
    await open(base({ ...ready, channel: null }));
    expect(button('external-on').disabled).toBe(true);
    expect(screen.getByTestId('external-on-missing').textContent).toContain('채널 고르기');
    cleanup();
    const c = await open(base(ready));
    fireEvent.click(button('external-on'));
    fireEvent.click(await screen.findByTestId('external-off'));
    await waitFor(() => expect(c.switchExternalAgent.mock.calls.map((x) => x[1])).toEqual([true, false]));
  });

  it('연결 확인은 답이 올 때까지 다시 읽고 결과를 글로 적는다', async () => {
    const c = await open(base(ready));
    vi.useFakeTimers();
    await act(async () => { fireEvent.click(button('external-test')); });
    expect(screen.getByTestId('external-test-status').textContent).toContain('기다리는 중');
    c.set({ test: { eventId: 'evt_1', status: 'answered', reason: null, createdAt: '', answeredAt: '' } });
    await act(async () => { await vi.advanceTimersByTimeAsync(2100); });
    expect(screen.getByTestId('external-test-status').textContent).toContain('답이 왔다');
    const reads = c.externalAgent.mock.calls.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(6000); });
    expect(c.externalAgent.mock.calls.length).toBe(reads);
  });

  it('소유자가 아닌 관리자는 끄기·토큰 폐기·채널 거두기만 본다', async () => {
    await open(base({ ...ready, state: 'on', canManage: false }));
    for (const id of ['external-token-create', 'external-test', 'external-on', 'external-danger', 'external-channel-allow']) expect(screen.queryByTestId(id)).toBeNull();
    expect(screen.queryByText('바꾸기')).toBeNull();
    expect(button('external-off')).toBeTruthy();
    expect(button('external-channel-end')).toBeTruthy();
    expect(screen.getByText('폐기')).toBeTruthy();
  });

  it('상태와 단계는 색 없이 글자와 표식으로 갈린다', async () => {
    const seen = new Set<string>();
    for (const over of [{ state: 'on' }, { state: 'off' }, { state: 'paused', pausedReason: 'key_rejected' }, { state: 'paused', pausedReason: 'repeated_failure' }] as const) {
      await open(base({ ...ready, ...over }));
      seen.add(screen.getAllByTestId('external-state')[0]!.textContent!);
      cleanup();
    }
    expect(seen.size).toBe(4);
  });

  it('지우기는 한 번 묻고, 지우면 알린다', async () => {
    const c = await open(base());
    fireEvent.click(screen.getByText('봇 지우기'));
    expect(c.deleteAgent).not.toHaveBeenCalled();
    fireEvent.click(screen.getAllByText('봇 지우기').at(-1)!);
    await waitFor(() => expect(c.onDeleted).toHaveBeenCalledWith('x1'));
  });
});
