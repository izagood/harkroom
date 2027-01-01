import type { AgentView } from '@harkroom/shared';

/**
 * 이 에이전트가 도는 기기 — 기본 기기가 먼저, 그다음 러너가 실제로 도는 기기(`runnerDevices`). 기본 기기만 보면 더한 기기에서
 * 도는 에이전트가 빠져 「에이전트 0」이 된다. 더한 기기는 기본 기기가 있을 때만 돌아, 배정이 없으면 없다.
 */
export function agentDeviceIds(agent: Pick<AgentView, 'assignment' | 'runnerDevices'>): string[] {
  const base = agent.assignment?.operatorId;
  if (!base) return [];
  return [...new Set([base, ...(agent.runnerDevices ?? []).map((d) => d.operatorId)])];
}
