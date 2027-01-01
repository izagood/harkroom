/**
 * 로그인 기록이 없는(`none`) 원격 도구가 로그인을 요구하나 — 「외부 도구」와 에이전트 화면이 같이 쓰는 판정.
 *
 * 정의에 `oauth` 가 있으면 요구한다. 없어도 slack·jira 의 공식 주소면 요구한다(jira 는 클라이언트를 스스로 등록해
 * 정의에 `oauth` 가 없다). 그 밖은 요구하는지 알 수 없으니 말하지 않는다.
 */
import type { OperatorMcpStatusEntry } from '@harkroom/shared';
import type { OperatorMcpEntry } from '@harkroom/shared/daemonProtocol';
import { presetForName } from './mcpPresets';
import { isServerLoginTool, type McpLoginsView } from './mcpServerLogin';

function originOf(url: string): string | null {
  try { return new URL(url).origin; } catch { return null; }
}

/** 이 기기의 정의. 이름만 같고 주소가 다르거나 헤더로 인증하는 정의는 `oauth` 가 있을 때만 요구한다. */
export function localNeedsLogin(entry: OperatorMcpEntry): boolean {
  if (entry.transport === 'stdio') return false;
  if (entry.oauth) return true;
  const preset = isServerLoginTool(entry.name) ? presetForName(entry.name) : undefined;
  return !!preset && entry.headerKeys.length === 0 && originOf(entry.target) === originOf(preset.definition.url);
}

/** 다른 기기의 정의. 박동에는 주소·헤더가 없어 이름과 출처로 가린다 — 손으로 헤더를 넣곤 하는 `~/.claude.json` 정의는 뺀다. */
export function remoteNeedsLogin(entry: OperatorMcpStatusEntry): boolean {
  if (entry.transport === 'stdio') return false;
  return !!entry.oauth || (isServerLoginTool(entry.name) && entry.source === 'operator');
}

/** 다른 기기의 로그인이 사람 손을 기다리나 — 아직 안 했거나, 만료·거절·오류다. */
export function remoteNeedsSignIn(entry: OperatorMcpStatusEntry): boolean {
  if (entry.transport === 'stdio') return false;
  return entry.auth === 'rejected' || entry.auth === 'expired' || entry.auth === 'error' || (entry.auth === 'none' && remoteNeedsLogin(entry));
}

/**
 * 서버 로그인 상태를 한 번도 읽지 못했나(slack·jira) — 이 기기에 로그인이 없어도 서버 로그인으로 쓰는 중일 수 있어,
 * 로그인하라고 하지 않고 「상태 모름」이라 한다. 서버가 그 기능을 하지 않는 것(404)은 읽은 것이다.
 */
export function signInUnknown(name: string, logins: { view: McpLoginsView | null; stale: boolean }): boolean {
  return isServerLoginTool(name) && !logins.view && logins.stale;
}

/**
 * 이 기기에서 로그인을 시작하면 안 되나(slack·jira) — 서버 로그인 상태의 첫 답이 오기 전이거나 못 읽는 동안이다.
 * 서버 로그인으로 쓰는 중일 수 있어, 쓰지 않는다고 확인된 뒤에만 시작한다.
 */
export function signInLocked(name: string, logins: { known: boolean }): boolean {
  return isServerLoginTool(name) && !logins.known;
}
