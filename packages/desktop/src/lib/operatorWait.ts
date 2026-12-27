import { compareRelease, type OperatorView } from '@harkroom/shared';

/**
 * 박동의 `waitReasons` 를 받아 기기 목록에 싣기 시작한 서버 릴리스. 이보다 낮은 서버는 칸을 버리므로, 칸이 없는 것이
 * 기기 탓인지 서버 탓인지 가를 수 없다 — 그때는 기기를 업데이트하라고 말하지 않는다.
 */
export const WAIT_REASONS_SINCE = '0.5.681';

/** 화면을 열어 둔 동안 기기 목록을 다시 읽는 간격 — 박동(30초)의 절반. 이유가 바뀌면 늦어도 45초쯤 뒤에 보인다. */
export const DEVICES_POLL_MS = 15_000;

export type WaitReason = NonNullable<NonNullable<OperatorView['status']>['waitReasons']>[number];
/** 적는 순서. 사람이 할 일이 있는 디스크가 맨 앞이다. */
const ORDER: readonly WaitReason[] = ['disk', 'memory', 'cpu', 'ceiling', 'other'];

export type OperatorWait =
  | { kind: 'waiting'; reasons: WaitReason[] }
  /** 이유 칸을 모르는 옛 기기 — 기다리는지 알 수 없다. */
  | { kind: 'unknown' };

/**
 * 새 일이 왜 기다리는가. 그릴 것이 없으면 `null` — 기다리지 않거나(빈 목록), 끊겼거나, 아직 박동이 없거나, 서버가 옛것이다.
 * 이 앱이 모르는 낱말은 버리지 않고 `other` 로 읽는다. 버리면 「기다리지 않는다」로 보인다.
 */
export function operatorWait(op: Pick<OperatorView, 'online' | 'status'>, serverVersion: string | null): OperatorWait | null {
  if (!op.online || !op.status) return null;
  const sent = op.status.waitReasons;
  if (!Array.isArray(sent)) {
    const knows = serverVersion !== null && (compareRelease(serverVersion, WAIT_REASONS_SINCE) ?? -1) >= 0;
    return knows ? { kind: 'unknown' } : null;
  }
  if (sent.length === 0) return null;
  const known = new Set(sent.map((r) => (ORDER.includes(r) ? r : 'other')));
  return { kind: 'waiting', reasons: ORDER.filter((r) => known.has(r)) };
}
