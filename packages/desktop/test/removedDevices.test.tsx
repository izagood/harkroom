/** 설정 › 실행 기기의 「지운 기기」 칸과 왼쪽 메뉴의 「! N」. */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import { useActiveStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { SettingsScreen } from '../src/screens/SettingsScreen';
import { DevicesSettings } from '../src/components/settings/DevicesSettings';
import { unrevokedCount, type McpLoginsView, type RemovedToken } from '../src/lib/mcpServerLogin';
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
  disconnect = vi.fn(async () => undefined);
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
    [{ until: later(-1), tries: 3 }, '✓ 토큰이 만료됐다', false],
    [{ tries: 2 }, '✕ 토큰을 취소하지 못했다이 기기의 slack 토큰이 최대', true],
    [{ tries: 2, loginEnded: true }, '✕ 토큰을 취소하지 못했다', false],
  ])('도구의 상태(%o)를 말하고, 끊을 연결이 있을 때만 단추를 둔다', async (extra, said, button) => {
    view = logins({ removed: removed([token('slack', extra)]) });
    render(<DevicesSettings />);
    expect(await text('slack')).toContain(said);
    expect(screen.queryByTestId('removed-disconnect-op-1-slack') !== null).toBe(button);
    expect(unrevokedCount(view)).toBe('tries' in extra && (extra.tries ?? 0) > 0 && !('until' in extra) ? 1 : 0);
  });

  it('연결을 끊었는데도 취소하지 못했으면 그렇게 말한다', async () => {
    view = logins({ logins: [], removed: removed([token('slack', { tries: 1, loginEnded: true })]) });
    render(<DevicesSettings />);
    expect(await text('slack')).toContain('slack 연결은 끊었다.');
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
    fireEvent.click(await screen.findByTestId('removed-disconnect-op-1-slack'));
    expect(screen.getByRole('dialog').textContent).toContain('slack 연결을 끊을까?');
    expect(disconnect).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('confirm-ok'));
    await waitFor(() => expect(disconnect).toHaveBeenCalledWith('slack'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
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
