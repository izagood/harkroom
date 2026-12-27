/**
 * 에이전트 상세의 네 탭(에이전트 설정 시안 v7). 순서가 곧 화면의 탭 순서다.
 * 개요 탭은 없앴다 — 상태와 조작은 어느 탭에서든 보이는 머리에 있다.
 */
export const AGENT_DETAIL_TABS = ['profile', 'run', 'permissions', 'memory'] as const;
export type AgentDetailTab = (typeof AGENT_DETAIL_TABS)[number];

const isTab = (s: string): s is AgentDetailTab => (AGENT_DETAIL_TABS as readonly string[]).includes(s);

/**
 * 설정을 여는 `targetId` 는 `<에이전트 id>` 또는 `<에이전트 id>#<탭>` 이다 — 다른 화면이
 * "이 에이전트의 기억 탭"처럼 바로 열 수 있게 한다. 모르는 탭 이름은 버리고 프로필로 연다
 * (없앤 `#overview` 같은 오래된 링크가 빈 탭을 열지 않게).
 */
export function parseAgentTarget(targetId: string): { agentId: string; tab: AgentDetailTab | null } {
  const at = targetId.indexOf('#');
  if (at < 0) return { agentId: targetId, tab: null };
  const tab = targetId.slice(at + 1);
  return { agentId: targetId.slice(0, at), tab: isTab(tab) ? tab : null };
}
