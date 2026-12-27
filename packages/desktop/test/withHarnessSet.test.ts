import { describe, it, expect } from 'vitest';
import type { AgentView } from '@harkroom/shared';
import { withHarnessSet } from '../src/components/settings/AgentsSettings';

const agent = (handle: string, over: Partial<AgentView> = {}): AgentView => ({
  id: `id-${handle}`, handle, displayName: handle, kind: 'agent', isAdmin: false, role: 'member', assignment: null, invokeScope: 'community', credentialScope: 'none', invokers: [], delegates: [], mcpServers: [],
  instructions: '', harness: 'claude-code', model: null, effort: null, workingDir: null,
  mentionPermission: 'auto', ownerAccountId: null, disabled: false, deleted: false, runnerVersion: null,
  stopRequestedAt: null, stopAckedAt: null, lastTurnAt: null,
  status: 'available', statusText: null, avatarAttachmentId: null, ...over,
});

describe('withHarnessSet — 한 줄 답으로 갈 때 하네스 집합 지키기(E)', () => {
  it('한 줄 답에 칸이 없고 기본 하네스가 같으면 옛 집합을 든다', () => {
    const prev = agent('alpha', { harnesses: ['claude-code', 'codex'] });
    expect(withHarnessSet(prev, agent('alpha', { model: 'x' })).harnesses).toEqual(['claude-code', 'codex']);
    // 기본 하네스가 바뀌면 집합도 바뀌었다 — 옛 것을 들고 가지 않는다.
    expect(withHarnessSet(prev, agent('alpha', { harness: 'codex' })).harnesses).toBeUndefined();
    // 답에 칸이 있으면 그것이 이긴다.
    expect(withHarnessSet(prev, agent('alpha', { harnesses: ['claude-code'] })).harnesses).toEqual(['claude-code']);
    // 러너가 뜬 기기도 한 줄 답에는 없다 — 하네스가 바뀌어도 들고 간다.
    const ran = agent('alpha', { runnerVersion: '0.5.2', runnerDevices: [{ operatorId: 'op-1', version: '0.5.2' }] });
    expect(withHarnessSet(ran, agent('alpha', { harness: 'codex' })).runnerDevices).toEqual(ran.runnerDevices);
  });
});
