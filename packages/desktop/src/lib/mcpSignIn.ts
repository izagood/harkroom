/**
 * 로그인 기록이 없는(`none`) 원격 도구가 로그인을 요구하나 — 「외부 도구」와 에이전트 화면이 같이 쓰는 판정.
 *
 * 정의에 `oauth` 가 있으면 요구한다. 없어도 slack·jira 의 공식 주소면 요구한다(jira 는 클라이언트를 스스로 등록해
 * 정의에 `oauth` 가 없다). 그 밖은 요구하는지 알 수 없으니 말하지 않는다.
 */
import type { OperatorMcpStatusEntry } from '@harkroom/shared';
import type { OperatorMcpEntry } from '@harkroom/shared/daemonProtocol';
import { presetForName } from './mcpPresets';
import { isServerLoginTool } from './mcpServerLogin';

function hostOf(url: string): string | null {
  try { return new URL(url).host; } catch { return null; }
}

/** 이 기기의 정의. 이름만 같고 주소가 다르거나 헤더로 인증하는 정의는 `oauth` 가 있을 때만 요구한다. */
export function localNeedsLogin(entry: OperatorMcpEntry): boolean {
  if (entry.transport === 'stdio') return false;
  if (entry.oauth) return true;
  const preset = isServerLoginTool(entry.name) ? presetForName(entry.name) : undefined;
  return !!preset && entry.headerKeys.length === 0 && hostOf(entry.target) === hostOf(preset.definition.url);
}

/** 다른 기기의 정의. 박동에는 주소·헤더가 없어 이름과 출처로 가린다 — 손으로 헤더를 넣곤 하는 `~/.claude.json` 정의는 뺀다. */
export function remoteNeedsLogin(entry: OperatorMcpStatusEntry): boolean {
  if (entry.transport === 'stdio') return false;
  return !!entry.oauth || (isServerLoginTool(entry.name) && entry.source === 'operator');
}
