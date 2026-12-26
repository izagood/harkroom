import { ApiError, type ExecCredentialRow } from './api';

/**
 * 계정 풀이 이 에이전트가 일하는 기기에 있나 — [추가]를 미리 끌지 정한다. 최종 판정은 서버다.
 * - `on`: 일하는 기기에 있다 · `elsewhere`: 다른 기기에만 있다(확실할 때만) · `unknown`: 모른다 → 끄지 않는다.
 */
export type PoolPlace = { kind: 'on' | 'elsewhere'; devices: string[] } | { kind: 'unknown' };

/**
 * `runDevices` = 서버가 넣기에서 견주는 기기(`GET …/lines` 의 `poolDevices`). 없으면(옛 서버·못 읽음) 모름이다.
 * 풀이 있는 기기는 `presence`, 그 칸이 없는 서버(단계 고르기 꺼짐)는 줄의 기기(`operatorId`) 하나다.
 * 풀이 아니거나 내 풀이 아니면 null — 내 것이 아닌 풀은 기기를 더해도 넣을 수 없어 기기 이야기를 하지 않는다.
 */
export function poolPlace(row: ExecCredentialRow, runDevices: readonly string[] | null): PoolPlace | null {
  if (row.kind !== 'pool' || row.mine === false) return null;
  const where = row.presence ? row.presence.map((p) => p.operatorId)
    : row.presence === undefined && row.presenceDevices == null && row.operatorId ? [row.operatorId] : [];
  if (runDevices === null || where.length === 0) return { kind: 'unknown' };
  const on = where.filter((id) => runDevices.includes(id));
  return on.length > 0 ? { kind: 'on', devices: on } : { kind: 'elsewhere', devices: where };
}

/**
 * 저장 실패의 갈래. `unknown`·`unknownServer` 는 됐는지 모르는 것이다.
 * `refused` = 403 이 아닌 다른 거절(4xx) — 까닭을 지어내지 않는다.
 */
export type SaveFailure = 'otherDevice' | 'forbidden' | 'refused' | 'server' | 'unknown' | 'unknownServer';

/** `reread` = 실패 뒤 목록을 다시 읽었나. 서버 오류 뒤에 다시 읽지도 못했으면 됐는지 모른다. */
export function saveFailure(err: unknown, reread: boolean): SaveFailure {
  if (!(err instanceof ApiError)) return 'unknown';
  if (err.status >= 500) return reread ? 'server' : 'unknownServer';
  if (err.code === 'pool_not_on_agent_device') return 'otherDevice';
  return err.status === 403 ? 'forbidden' : 'refused';
}
