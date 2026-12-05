/**
 * 카드가 끝났는지·왜 끝났는지는 **서버가 준 칸으로만** 읽는다(s216 N14g).
 *
 * 정본은 서버의 `permission_request.status` 이고, 카드 글의 `meta.ask.closedAt`·`closedReason`·`meta.permissionRequest.status` 는
 * 그 사본이다(서버 `core/card_state.rs`). 만료 sweep 은 1분마다 돌고 닫은 뒤 `message.updated` 를 보낸다.
 * 전에는 클라이언트가 `expiresAt` 을 제 시계(`Date.now()`)와 견주어 먼저 「만료」로 닫았다 — 기기 시계가 앞서면 아직 열린 카드가
 * 닫혀 보이고, 서버 판정과 어긋났다. 이제 시계로 계산하지 않는다(시한이 막 지난 1분 안에 누르면 서버가 `request_expired` 로 답한다).
 */
export type ServerCloseReason = 'declined' | 'replied' | 'superseded' | 'expired' | 'held';

/**
 * 서버 칸으로 읽은 닫힘. 열린 카드면 `null`.
 * - `meta.ask.closedAt` 이 있으면 그 `closedReason`(없으면 옛 서버 — `declined`).
 * - 선택 카드 사본은 열려 있는데 권한 요청 사본이 끝난 상태면 그 상태를 따른다(`superseded`·`expired` — 대체됨은 만료와 다른 끝이다, s217 N14h).
 */
export function serverCardClose(
  ask: { closedAt?: string | null; closedReason?: string | null },
  permissionRequest: unknown,
): ServerCloseReason | null {
  if (ask.closedAt != null) {
    const r = ask.closedReason;
    return r === 'replied' || r === 'superseded' || r === 'expired' || r === 'held' ? r : 'declined';
  }
  const status = (permissionRequest as { status?: unknown } | null | undefined)?.status;
  if (status === 'superseded') return 'superseded';
  if (status === 'expired') return 'expired';
  return null;
}
