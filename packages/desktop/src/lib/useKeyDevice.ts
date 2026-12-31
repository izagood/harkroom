/**
 * API 키를 넣거나 줄 때 함께 보낼 「이 컴퓨터」의 기기 id. 모르면 `undefined` 이고 그때는 아무것도 보내지 않는다(서버에는 「기기 모름」).
 *
 * - 기기 id 가 없는 곳(폰·브라우저·이 커뮤니티에 등록 안 한 컴퓨터)과 아직 읽는 중일 때는 지어내지 않는다.
 * - 옛 서버는 모르는 칸이 든 키 넣기를 400 으로 거절한다. 적었는지를 답(`deviceRecorded`)으로 알려 주는 서버에만 보낸다.
 */
import { compareRelease } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useLocalOperatorId } from './useLocalOperatorId';

/** 키 넣기·주기가 `operatorId` 를 받고 `deviceRecorded` 로 답하는 첫 릴리스. */
export const KEY_DEVICE_SINCE = '0.5.710';
/** 에이전트 설정에서 키 줄마다 쓸 기기를 고를 수 있는 첫 릴리스. */
export const KEY_DEVICE_CHOICE_SINCE = '0.5.788';

function useServerSince(since: string): boolean {
  const version = useActiveStore((s) => s.serverVersion?.version ?? null);
  return version !== null && (compareRelease(version, since) ?? -1) >= 0;
}

/** 이 서버에서 키를 쓸 기기를 고를 수 있나 — 못 고르는 서버에서는 고르라고 말하지 않는다. */
export const useKeyDeviceChoice = (): boolean => useServerSince(KEY_DEVICE_CHOICE_SINCE);

/** 방금 새로 준 줄에 쓸 기기가 적히지 않았나. 전부터 있던 줄은 기기가 이미 골라져 있을 수 있어 묻지 않는다. */
export const lacksKeyDevice = (given: { already?: boolean; deviceRecorded?: boolean } | null | undefined): boolean =>
  given?.already !== true && given?.deviceRecorded === false;

export function useKeyDevice(): string | undefined {
  const id = useLocalOperatorId();
  const known = useServerSince(KEY_DEVICE_SINCE);
  if (!known) return undefined;
  return id === null || id === 'unknown' ? undefined : id;
}
