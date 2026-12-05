import type { OperatorStatus } from '@harkroom/shared';

const GIB = 1024 ** 3;
/**
 * 이 밑이면 오퍼레이터가 동시 턴 상한을 줄인다 — `harkroom-operator/src/device_capacity.rs` 의
 * `DISK_RESERVE_BYTES`(5 GiB) + `TURN_DISK_BYTES`(1 GiB). 여유가 이만큼 없으면 새 턴 몫이 0 이라 지금 도는 수(하한 2)에 묶인다.
 */
export const DISK_TIGHT_BYTES = 6 * GIB;
/** 이 밑이면 서버가 「집을 러너 없음」 글에 디스크 사유를 적는다 — `harkroom-server/src/loops/stale.rs` 의 `DISK_LOW_BYTES`. */
export const DISK_LOW_BYTES = GIB;

export type DiskLevel = 'ok' | 'tight' | 'low';

/** 박동의 디스크 칸을 화면 단계로. 칸이 없으면(옛 오퍼레이터·끊김) `null` — 화면은 아무것도 그리지 않는다(0 과 모름을 섞지 않는다). */
export function operatorDisk(status: OperatorStatus | null | undefined): { freeBytes: number; totalBytes: number; level: DiskLevel } | null {
  const d = status?.disk;
  if (!d) return null;
  const level: DiskLevel = d.freeBytes < DISK_LOW_BYTES ? 'low' : d.freeBytes < DISK_TIGHT_BYTES ? 'tight' : 'ok';
  return { freeBytes: d.freeBytes, totalBytes: d.totalBytes, level };
}
