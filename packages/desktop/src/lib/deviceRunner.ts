/**
 * 기기 하나에서 이 에이전트의 러너가 어떤가 — 줄 상태 답(`GET /exec/agents/{id}/lines`)의 `devices[].runner`.
 * 옛 서버는 싣지 않는다. 그때는 아무것도 덧붙이지 않아 화면이 전과 같다.
 */
import type { Translate } from '../i18n';

export interface DeviceRunner {
  /** `ready` = 러너는 내려가 있고 부르면 뜬다. `unknown` = 붙어 있지만 아무 말이 없다(거절을 알리지 않는 옛 오퍼레이터 포함). */
  state: 'running' | 'ready' | 'refused' | 'offline' | 'unknown';
  /** `refused` 만 — 오퍼레이터의 까닭 코드와 때. */
  reason?: string;
  at?: string;
  /** 그 기기에 정의가 없어 빼고 띄운 MCP 이름. */
  missingMcp?: string[];
}

/** 오퍼레이터의 거절 사유 코드 → 사람 말. 모르는 코드는 그대로 보인다 — 지어내지 않는다. */
export function refusalText(reason: string, t: Translate): string {
  if (reason === 'personal_on_foreign_operator') return t('agents.assignment.refusedPersonal');
  if (reason === 'operator_owner_unknown') return t('agents.assignment.refusedOwnerUnknown');
  if (reason === 'local_consent_missing') return t('agents.assignment.refusedConsent');
  if (reason === 'mcp_config_write_failed') return t('agents.assignment.refusedMcpWrite');
  if (reason.startsWith('mcp_server_missing:')) return t('agents.assignment.refusedMcp', { names: reason.slice('mcp_server_missing:'.length) });
  return t('agents.assignment.refusedOther', { reason });
}

/** 「시작 거절」 칩 바로 아래에 서는 짧은 까닭 — 거절했다는 말은 칩이 이미 한다. 혼자 서는 줄은 `refusalText` 를 쓴다. */
export function refusalNote(reason: string, t: Translate): string {
  if (reason === 'personal_on_foreign_operator') return t('deviceChip.refused.personal');
  if (reason === 'operator_owner_unknown') return t('deviceChip.refused.ownerUnknown');
  if (reason === 'local_consent_missing') return t('deviceChip.refused.consent');
  if (reason === 'mcp_config_write_failed') return t('deviceChip.refused.mcpWrite');
  if (reason.startsWith('mcp_server_missing:')) return t('deviceChip.refused.mcp', { names: reason.slice('mcp_server_missing:'.length) });
  return t('deviceChip.refused.other', { reason });
}
