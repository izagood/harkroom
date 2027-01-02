import type { MessageRow } from '@harkroom/shared';

/**
 * 「지금은 안 고름(보류)」으로 닫을 수 있는 카드인가 — 서버 `ask.rs` 의 `may_hold` 와 같은 조건이다.
 *
 * 사람 앞 보통 선택 카드뿐이다. 권한·거울·머지 거절·사슬 카드와 멈춤 카드·막힘 카드는 저마다 닫는 길이 따로 있어 줄을 세우지 않는다.
 * 줄을 세울지만 정한다 — 닫혔는지·왜 닫혔는지는 언제나 서버가 돌려준 `closedReason` 으로 읽는다.
 */
export function askHoldable(message: Pick<MessageRow, 'meta'>, to: { kind: string }): boolean {
  if (to.kind !== 'human') return false;
  const meta = message.meta ?? {};
  return !['permissionRequest', 'permissionMirror', 'mergeDenial', 'chainBackstop', 'loopStall', 'stuckCard', 'deviceWaitCard'].some((k) => meta[k] !== undefined);
}

/** 보류가 거절된 까닭 — 줄 아래 한 줄로 말한다. `network` 만 빨강이다(다시 누르면 된다). */
export type HoldFailure = 'rejected' | 'not_allowed' | 'network';
