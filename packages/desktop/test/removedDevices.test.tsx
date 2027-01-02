/** 설정 › 실행 기기의 「지운 기기」 칸과 왼쪽 메뉴의 「! N」. */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import { useActiveStore } from '../src/state/communities';
import { getController, setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { SettingsScreen } from '../src/screens/SettingsScreen';
import { DevicesSettings } from '../src/components/settings/DevicesSettings';
import { RemovedDevices } from '../src/components/settings/RemovedDevices';
import { unrevokedCount, type McpLoginsView, type RemovedToken } from '../src/lib/mcpServerLogin';
import { stampLabel } from '../src/lib/day';
import { acc } from './helpers/fakeApi';

const NOW = new Date().toISOString();
const later = (h: number) => new Date(Date.now() + h * 3_600_000).toISOString();
const token = (provider: string, extra: Partial<RemovedToken>): RemovedToken => ({ provider, state: 'wait', until: later(1), tries: 0, loginEnded: false, ...extra });
const login = (provider: string) => ({ provider, state: 'ok' as const, connectedAt: NOW, refreshedAt: null, refreshExpiresAt: null, until: later(1) });
const removed = (tools: RemovedToken[]) => [{ operatorId: 'op-1', name: 'old-mac', at: NOW, tools }];
const logins = (extra: Partial<McpLoginsView>): McpLoginsView => ({ logins: [login('slack'), login('jira')], uses: ['slack', 'jira'], cleared: [], revokes: [], ...extra });

let view: McpLoginsView;
let disconnect: ReturnType<typeof vi.fn>;
let devices: unknown[];
beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useActiveStore.getState().reset();
  useActiveStore.getState().set({ me: acc('u1', 'me') });
  disconnect = vi.fn(async () => { view = logins({ logins: [], removed: removed([token('slack', { tries: 2, loginEnded: true })]) }); });
  devices = [];
  setController({
    operators: async () => devices, listAgents: async () => [], operatorCapabilities: async () => ({ agentIds: [], harnesses: {} }),
    revokeOperator: async () => { devices = []; view = logins({ removed: removed([token('slack', {})]) }); },
    api: { baseUrl: 'https://example.com', mcpLogins: async () => view, disconnectMcpLogin: disconnect, execCredentials: async () => [] },
  } as unknown as Controller);
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });
const text = async (tool: string) => (await screen.findByTestId(`removed-op-1-${tool}`)).textContent;

describe('지운 기기', () => {
  it.each([
    [{}, '토큰을 취소하는 중…', false],
    [{ state: 'done' as const, tries: null }, '✓ 토큰을 취소했다', false],
    [{ state: 'expired' as const, tries: null }, '✓ 토큰이 만료됐다', false],
    // 이 컴퓨터의 시계로는 지났어도 서버가 만료로 적기 전에는 통할 수 있다고 본다.
    [{ until: later(-1), tries: 3 }, '✕ 토큰을 취소하지 못했다', true],
    [{ tries: 2 }, '✕ 토큰을 취소하지 못했다앞서 준 slack 토큰이 최대', true],
    [{ tries: 2, loginEnded: true }, '✕ 토큰을 취소하지 못했다', false],
  ])('도구의 상태(%o)를 말하고, 끊을 연결이 있을 때만 단추를 둔다', async (extra, said, button) => {
    view = logins({ removed: removed([token('slack', extra)]) });
    render(<DevicesSettings />);
    expect(await text('slack')).toContain(said);
    expect(screen.queryByTestId('removed-disconnect-op-1-slack') !== null).toBe(button);
    expect(unrevokedCount(view)).toBe((extra as Partial<RemovedToken>).tries ? 1 : 0);
  });

  it('연결을 끊었는데도 취소하지 못했으면 그렇게 말한다', async () => {
    view = logins({ logins: [], removed: removed([token('slack', { tries: 1, loginEnded: true })]) });
    render(<DevicesSettings />);
    expect(await text('slack')).toContain('slack 연결은 끊었다. 앞서 준 slack 토큰이 최대');
  });

  it('다시 등록한 기기와 헷갈리지 않게 지운 시각과 까닭을 말한다', async () => {
    const at = new Date();
    view = logins({ removed: removed([token('slack', {})]) });
    render(<DevicesSettings />);
    expect(await text('slack')).toContain(`old-mac · slack · ${stampLabel(NOW, 'ko', at)}에 지움`);
    expect(screen.getByTestId('removed-devices').textContent).toContain('다시 등록하면서 없어진 앞의 등록도 여기에 보인다.');
    cleanup();
    const old = new Date(at.getFullYear(), at.getMonth(), at.getDate() - 1, 9).toISOString();
    view = logins({ removed: [{ ...view.removed![0]!, at: old }] });
    render(<DevicesSettings />);
    expect(await text('slack')).toContain(`old-mac · slack · ${stampLabel(old, 'ko')}에 지움`);
    expect(stampLabel(old, 'ko')).toContain(String(new Date(old).getFullYear()));
  });

  it('토큰을 받은 기기가 없거나 옛 서버면 칸이 없다', async () => {
    for (const r of [[], undefined]) {
      view = logins({ removed: r });
      render(<DevicesSettings />);
      await screen.findByTestId('devices-none');
      expect(screen.queryByTestId('removed-devices')).toBeNull();
      cleanup();
    }
  });

  it('「연결 끊기…」는 먼저 묻는다', async () => {
    view = logins({ removed: removed([token('slack', { tries: 2 })]) });
    render(<DevicesSettings />);
    const open = await screen.findByTestId('removed-disconnect-op-1-slack');
    open.focus();
    fireEvent.click(open);
    expect(screen.getByRole('dialog').textContent).toContain('slack 연결을 끊을까?');
    expect(disconnect).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('confirm-ok'));
    await waitFor(() => expect(disconnect).toHaveBeenCalledWith('slack'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    // 단추가 사라진 뒤에도 초점은 이 칸에 남는다.
    await waitFor(() => expect(screen.queryByTestId('removed-disconnect-op-1-slack')).toBeNull());
    expect(document.activeElement).toBe(screen.getByTestId('removed-devices'));
  });

  it('커뮤니티나 계정이 바뀌어 다시 읽으면 열어 둔 확인창을 닫는다', () => {
    const v = logins({ removed: removed([token('slack', { tries: 2 })]) });
    const ui = (x: McpLoginsView | null) => <RemovedDevices view={x} justRemoved={null} onShown={vi.fn()} onChanged={vi.fn()} />;
    const { rerender } = render(ui(v));
    fireEvent.click(screen.getByTestId('removed-disconnect-op-1-slack'));
    expect(screen.getByRole('dialog')).toBeTruthy();
    rerender(ui({ ...v }));
    expect(screen.getByRole('dialog')).toBeTruthy();
    rerender(ui(null));
    rerender(ui(v));
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('메뉴와 본문이 한 번 읽은 것을 함께 쓴다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      view = logins({ removed: removed([token('slack', { tries: 2 })]) });
      const read = vi.fn(async () => view);
      setController({ ...getController(), api: { ...getController().api, mcpLogins: read } } as unknown as Controller);
      render(<SettingsScreen initialSection="operators" onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
      await screen.findByTestId('removed-op-1-slack');
      expect(read).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(10_500);
      expect(read).toHaveBeenCalledTimes(2);
      // 다른 화면에 갔다 오면 기다리지 않고 새로 읽는다.
      fireEvent.click(screen.getByTestId('settings-nav-appearance'));
      fireEvent.click(screen.getByTestId('settings-nav-operators'));
      await screen.findByTestId('removed-op-1-slack');
      await vi.advanceTimersByTimeAsync(100);
      expect(read).toHaveBeenCalledTimes(3);
    } finally { vi.useRealTimers(); }
  });

  it('기기를 지우면 칸이 서고 그리로 내린다', async () => {
    const scroll = vi.fn();
    Element.prototype.scrollIntoView = scroll;
    view = logins({});
    devices = [{ id: 'op-1', name: 'old-mac', ownerAccountId: 'u1', createdAt: NOW, lastSeenAt: null, revokedAt: null, online: false, version: null }];
    render(<DevicesSettings />);
    fireEvent.click(await screen.findByTestId('device-more-op-1'));
    fireEvent.click(await screen.findByRole('menuitem', { name: /지우기/ }));
    expect(screen.queryByTestId('removed-devices')).toBeNull();
    fireEvent.click(screen.getByTestId('confirm-ok'));
    expect(await text('slack')).toContain('토큰을 취소하는 중…');
    expect(scroll).toHaveBeenCalledTimes(1);
  });

  it('취소하지 못한 토큰의 수를 왼쪽 메뉴에서 말한다', async () => {
    view = logins({ removed: removed([token('slack', { tries: 2 }), token('jira', {})]) });
    render(<SettingsScreen initialSection="operators" onBack={vi.fn()} onSignOut={vi.fn()} onCommunitiesEmpty={vi.fn()} />);
    expect((await screen.findByTestId('settings-nav-cleanup-warn')).textContent).toBe('! 1취소하지 못한 토큰 1');
    expect(screen.getByTestId('settings-menu-warn').textContent).toBe('! 1취소하지 못한 토큰 1');
  });
});
