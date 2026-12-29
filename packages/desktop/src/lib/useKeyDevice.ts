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

export function useKeyDevice(): string | undefined {
  const id = useLocalOperatorId();
  const version = useActiveStore((s) => s.serverVersion?.version ?? null);
  if (version === null || (compareRelease(version, KEY_DEVICE_SINCE) ?? -1) < 0) return undefined;
  return id === null || id === 'unknown' ? undefined : id;
}
