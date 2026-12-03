/**
 * 글 안 뷰어(V2)의 살아 있는 iframe 수 상한. 화면 안(±1장)에 있는 뷰어만 iframe 을 띄우고, 그래도 동시에
 * {@link INLINE_VIEWER_LIVE_MAX} 개까지만 둔다 — 긴 스레드에 글 안 HTML 이 줄지어 있어도 문서가 그만큼만 산다.
 *
 * 자리를 못 받은 뷰어는 줄을 서서 기다리다가 앞 자리가 풀리면(화면 밖으로 나가거나 내려가면) 들어간다.
 */
export const INLINE_VIEWER_LIVE_MAX = 6;

const live = new Set<string>();
const waiting: Array<{ key: string; grant: () => void }> = [];

/** 자리를 청한다. 바로 받으면 `grant` 를 곧장 부르고, 아니면 줄에 둔다. 돌려준 함수로 자리(또는 줄)를 내놓는다. */
export function requestInlineSlot(key: string, grant: () => void): () => void {
  if (live.has(key) || live.size < INLINE_VIEWER_LIVE_MAX) {
    live.add(key);
    grant();
  } else {
    waiting.push({ key, grant });
  }
  return () => releaseInlineSlot(key);
}

function releaseInlineSlot(key: string): void {
  const at = waiting.findIndex((w) => w.key === key);
  if (at >= 0) waiting.splice(at, 1);
  if (!live.delete(key)) return;
  const next = waiting.shift();
  if (next) {
    live.add(next.key);
    next.grant();
  }
}

/** 시험용 — 지금 살아 있는 자리 수와 줄. */
export function inlineSlotState(): { live: number; waiting: number } {
  return { live: live.size, waiting: waiting.length };
}

/** 시험용 — 상태를 비운다. */
export function resetInlineSlots(): void {
  live.clear();
  waiting.length = 0;
}
