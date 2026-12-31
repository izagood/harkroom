import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import type { AgentDefaults, AgentView } from '@harkroom/shared';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { ApiError } from '../src/lib/api';
import { Controller, setController } from '../src/state/controller';
import { AgentsSettings } from '../src/components/settings/AgentsSettings';
import { guardedLeave } from '../src/components/settings/pendingEdits';
import { acc } from './helpers/fakeApi';

/**
 * 설정 폭 PR 2b — 개요 「한눈에」·실행 두 칸·권한 두 칸. 칸은 옮기기만 했으니 **어느 칸에 서는지**만 잰다
 * (칸이 몇 단으로 보이는지는 컨테이너 쿼리라 jsdom 이 못 잰다 — 캡처가 잰다).
 */

const agent = (handle: string, extra: Partial<AgentView> = {}): AgentView => ({
  id: `id-${handle}`, handle, displayName: handle, kind: 'agent', isAdmin: false, role: 'member', assignment: null, invokeScope: 'community', credentialScope: 'none', invokers: [], delegates: [], mcpServers: [],
  instructions: '', harness: 'claude-code', model: 'claude-opus-5-5', effort: 'high', workingDir: null,
  mentionPermission: 'auto', ownerAccountId: null, disabled: false, deleted: false, runnerVersion: null,
  stopRequestedAt: null, stopAckedAt: null, lastTurnAt: null,
  status: 'available', statusText: null, avatarAttachmentId: null, ...extra,
});

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u1', 'admin', 'human', true) });
  setController({
    listAgents: vi.fn(async () => [agent('rusalka')]),
    listPats: vi.fn(async () => []),
    listGrants: vi.fn(async () => []),
    agentDefaults: vi.fn(async (): Promise<AgentDefaults> => ({ harness: 'claude-code', model: null, effort: null })),
    agentMemory: vi.fn(async () => []),
    agentRole: vi.fn(async () => { throw new ApiError(404, 'not_found', ''); }),
    refreshAccounts: vi.fn(async () => undefined),
  } as unknown as Controller);
});
afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

const col = (el: HTMLElement) => el.closest('[data-settings-col]')?.getAttribute('data-settings-col');

describe('설정 폭 2b — 에이전트 편집 칸', () => {
  it('실행: 한 줄기로 모델 → AI 연결 → 기기 차례다', async () => {
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    const run = await screen.findByTestId('agent-run-columns');
    expect(col(screen.getByTestId('agent-assignment-current'))).toBe('main');
    const at = [screen.getByText('모델 고르기'), screen.getByTestId('exec-credentials'), screen.getByTestId('agent-assignment-section')]
      .map((el) => [...run.querySelectorAll('*')].indexOf(el));
    expect(at).not.toContain(-1);
    expect(at).toEqual([...at].sort((a, b) => a - b));
  });

  it('권한: 책임자 → 누가 부를 수 있나 → 혼자 할 수 있는 일(주 칸) | 외부 도구(둘째 칸), 그 아래 API·머지·명령', async () => {
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    const perm = await screen.findByTestId('agent-permissions-columns');
    const main = perm.querySelector('[data-settings-col="main"]')!.textContent!;
    const at = ['책임자', '누가 부를 수 있나', '도구 쓰기'].map((w) => main.indexOf(w));
    expect(at.every((n) => n >= 0)).toBe(true);
    expect(at).toEqual([...at].sort((a, b) => a - b));
    expect(col(screen.getByTestId('agent-mcp-servers'))).toBe('secondary');
    expect(screen.getAllByTestId('agent-mcp-servers')).toHaveLength(1);
    const grants = screen.getByTestId('agent-grants');
    expect(perm.compareDocumentPosition(grants) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('권한: 「사용 허용」이 서면 책임자와 함께 두 칸 위에 전체 폭으로 서고, 두 칸에는 나머지만 남는다', async () => {
    setController({
      listAgents: vi.fn(async () => [agent('rusalka', { ownerAccountId: 'u1' })]),
      listPats: vi.fn(async () => []), listGrants: vi.fn(async () => []),
      listUseGrants: vi.fn(async () => ({ viewer: 'owner', grants: [], holds: { secrets: [], apis: [], memory: false, mcp: [] } })),
      agentDefaults: vi.fn(async (): Promise<AgentDefaults> => ({ harness: 'claude-code', model: null, effort: null })),
      agentMemory: vi.fn(async () => []), refreshAccounts: vi.fn(async () => undefined),
    } as unknown as Controller);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-permissions'));
    const full = await screen.findByTestId('agent-permissions-full');
    expect(full.textContent).toContain('책임자');
    expect(full.contains(await screen.findByTestId('use-only-me'))).toBe(true);
    const perm = screen.getByTestId('agent-permissions-columns');
    expect(perm.contains(screen.getByTestId('use-grants'))).toBe(false);
    expect(full.compareDocumentPosition(perm) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(col(screen.getByText('도구 쓰기'))).toBe('main');
  });

  it('권한: 역할은 책임자 아래, 누가 부를 수 있나 위에 전체 폭으로 서고, 쓰던 역할은 떠날 때만 묻는다', async () => {
    setController({
      listAgents: vi.fn(async () => [agent('rusalka', { ownerAccountId: 'u1' })]),
      listPats: vi.fn(async () => []), listGrants: vi.fn(async () => []),
      agentRole: vi.fn(async () => ({ role: null, last: null, usedForDecisions: false, canEdit: true, canRevoke: true, connectors: [], hiddenConnectors: 0, draft: null })),
      agentDefaults: vi.fn(async (): Promise<AgentDefaults> => ({ harness: 'claude-code', model: null, effort: null })),
      agentMemory: vi.fn(async () => []), refreshAccounts: vi.fn(async () => undefined),
    } as unknown as Controller);
    render(<AgentsSettings />);
    fireEvent.click(await screen.findByTestId('agent-card-rusalka'));
    fireEvent.click(await screen.findByTestId('agent-tab-permissions'));
    const section = await screen.findByTestId('agent-role');
    const full = screen.getByTestId('agent-permissions-full');
    expect(full.contains(section)).toBe(true);
    expect(full.textContent!.indexOf('책임자')).toBeLessThan(full.textContent!.indexOf('적어 두기만'));
    expect(screen.getByTestId('agent-permissions-columns').textContent).toContain('누가 부를 수 있나');
    fireEvent.click(screen.getByTestId('role-open'));
    fireEvent.click(screen.getByRole('radio', { name: '개인 비서' }));
    // 저장 바는 서지 않는다 — 역할은 제 버튼으로만 저장한다.
    expect(screen.queryByTestId('agent-save-bar')).toBeNull();
    const go = vi.fn();
    guardedLeave(go);
    expect(go).not.toHaveBeenCalled();
    expect(await screen.findByRole('dialog')).toBeTruthy();
    expect(screen.queryByRole('button', { name: '저장하고 나가기' })).toBeNull();
  });
});
