import type { OperatorView } from '@harkroom/shared';

/** `mixed` = 샌드박스 안과 밖의 일이 함께 돈다 · `unknown` = 기기가 제 기록을 읽지 못했다. */
export type SandboxMix = 'mixed' | 'unknown';

/** 그릴 것이 없으면 `null` — 섞이지 않았거나, 끊겼거나, 이 칸을 모르는 옛 앱·옛 서버다. */
export function sandboxMix(op: Pick<OperatorView, 'online' | 'status'>): SandboxMix | null {
  const sent = op.online ? op.status?.mixedTurns : undefined;
  return sent === true ? 'mixed' : sent === null ? 'unknown' : null;
}
