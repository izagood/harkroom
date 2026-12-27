/**
 * 권한 탭 「실행 줄에서 만든 비밀」 묶음(재설계 AG7). 여기서 재는 것: 그 에이전트가 받은 `execEntered` 비밀만 줄 번호와 함께
 * 앉히는가, 거두기 없이 실행 탭으로만 잇는가, 멈춘 부여를 말하는가, 없거나 읽지 못하면 묶음 자체를 그리지 않는가.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import { AgentLineSecrets } from '../src/components/settings/AgentLineSecrets';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import type { SecretGrantView, SecretView } from '../src/lib/api';
import { acc } from './helpers/fakeApi';

const ME = 'owner-1';
const secret = (name: string, over: Partial<SecretView> = {}): SecretView => ({
  id: `id-${name}`, name, kind: 'text', filename: null, description: '', ownerAccountId: ME,
  expiresAt: null, createdAt: '2026-10-01T00:00:00Z', updatedAt: '2026-10-01T00:00:00Z', version: 1, sizeBytes: 10, grantCount: 1, ...over,
});
const grant = (agentId: string, over: Partial<SecretGrantView> = {}): SecretGrantView => ({
  id: `g-${agentId}`, agentId, channelId: null, operatorId: null, grantedBy: ME, grantedAt: '2026-10-02T00:00:00Z', suspendedAt: null, suspendReason: null, ...over,
});

function setup(secrets: SecretView[], grants: Record<string, SecretGrantView[]>, over: Partial<Record<string, unknown>> = {}) {
  const c = {
    listSecrets: vi.fn(async () => ({ enabled: true, secrets })),
    listSecretGrants: vi.fn(async (id: string) => grants[id] ?? []),
    api: {
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [
        { id: 'c0', name: 'local', kind: 'local', harnesses: [], keyLinkId: null, operatorId: null, poolName: null, usable: true, position: 0 },
        { id: 'c1', name: 'key', kind: 'key', harnesses: [], keyLinkId: 'k1', operatorId: null, poolName: null, usable: true, position: 1 },
      ] })),
      execKeyLinks: vi.fn(async () => [{ id: 'k1', name: 'key', secretId: 'id-alpha-api-key' }]),
    },
    ...over,
  };
  setController(c as unknown as Controller);
  return c;
}

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  useActiveStore.getState().set({ me: acc(ME, 'owner'), accounts: { [ME]: acc(ME, 'owner'), 'agent-1': acc('agent-1', 'alpha', 'agent') } });
});
afterEach(() => { usePrefsStore.getState().setLocale('system'); cleanup(); });

describe('AgentLineSecrets', () => {
  it('이 에이전트가 받은 실행 줄 비밀만 줄 번호와 함께 그리고, 거두기 없이 실행 탭으로 잇는다', async () => {
    const onOpenRun = vi.fn();
    const c = setup(
      [secret('alpha-api-key', { execEntered: true }), secret('beta-api-key', { execEntered: true }), secret('deploy-token')],
      { 'id-alpha-api-key': [grant('agent-1')], 'id-beta-api-key': [grant('agent-2')], 'id-deploy-token': [grant('agent-1')] },
    );
    render(<AgentLineSecrets agentId="agent-1" onOpenRun={onOpenRun} />);
    const row = await screen.findByTestId('agent-line-secret-alpha-api-key');
    expect(row.textContent).toContain('2번 연결');
    expect(row.textContent).toContain('모든 채널');
    expect(screen.queryByTestId('agent-line-secret-beta-api-key')).toBeNull();
    expect(screen.queryByTestId('agent-line-secret-deploy-token')).toBeNull();
    // 손으로 만든 비밀의 부여는 읽지도 않는다.
    expect(c.listSecretGrants).not.toHaveBeenCalledWith('id-deploy-token');
    expect(screen.queryByRole('button', { name: /거두기/ })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'alpha-api-key — 「모델과 연결」 탭에서 보기' }));
    expect(onOpenRun).toHaveBeenCalledTimes(1);
  });

  it('줄 번호는 서버 position 원값이 아니라 실행 탭과 같은 순위다(줄을 빼서 사이가 빈 0·2 → 2번)', async () => {
    setup([secret('alpha-api-key', { execEntered: true })], { 'id-alpha-api-key': [grant('agent-1')] }, { api: {
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [
        { id: 'c1', name: 'key', kind: 'key', harnesses: [], keyLinkId: 'k1', operatorId: null, poolName: null, usable: true, position: 2 },
        { id: 'c0', name: 'local', kind: 'local', harnesses: [], keyLinkId: null, operatorId: null, poolName: null, usable: true, position: 0 },
      ] })),
      execKeyLinks: vi.fn(async () => [{ id: 'k1', name: 'key', secretId: 'id-alpha-api-key' }]),
    } });
    render(<AgentLineSecrets agentId="agent-1" onOpenRun={() => {}} />);
    const row = await screen.findByTestId('agent-line-secret-alpha-api-key');
    expect(row.textContent).toContain('2번 연결');
    expect(row.textContent).not.toContain('3번');
  });

  it('부여가 멈췄으면 그렇게 말하고 고치는 길을 실행 탭으로 낸다', async () => {
    setup([secret('alpha-api-key', { execEntered: true })], { 'id-alpha-api-key': [grant('agent-1', { suspendedAt: '2026-10-03T00:00:00Z', suspendReason: 'instructions_changed' })] });
    render(<AgentLineSecrets agentId="agent-1" onOpenRun={() => {}} />);
    expect((await screen.findByTestId('agent-line-secret-paused')).textContent).toBe('멈춤');
    expect(screen.getByTestId('agent-line-secret-alpha-api-key').textContent).toContain('「모델과 연결」 탭에서 고치기');
  });

  it('줄을 읽지 못해도 번호 없이 그린다', async () => {
    setup([secret('alpha-api-key', { execEntered: true })], { 'id-alpha-api-key': [grant('agent-1')] }, { api: undefined });
    render(<AgentLineSecrets agentId="agent-1" onOpenRun={() => {}} />);
    const row = await screen.findByTestId('agent-line-secret-alpha-api-key');
    expect(row.textContent).not.toContain('번 연결');
  });

  it('없거나(옛 서버는 표지가 없다) 읽지 못하면 묶음을 그리지 않는다', async () => {
    const c = setup([secret('alpha-api-key')], { 'id-alpha-api-key': [grant('agent-1')] });
    const { container } = render(<AgentLineSecrets agentId="agent-1" onOpenRun={() => {}} />);
    await waitFor(() => expect(c.listSecrets).toHaveBeenCalled());
    expect(container.textContent).toBe('');
    cleanup();
    const failing = setup([], {}, { listSecrets: vi.fn(async () => { throw new Error('forbidden'); }) });
    const second = render(<AgentLineSecrets agentId="agent-1" onOpenRun={() => {}} />);
    await waitFor(() => expect(failing.listSecrets).toHaveBeenCalled());
    expect(second.container.textContent).toBe('');
  });
});
