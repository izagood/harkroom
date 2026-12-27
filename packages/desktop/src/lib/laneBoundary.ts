import type { MessageRow } from '@harkroom/shared';

/**
 * 스레드의 **옛/새 경계 줄**이 설 자리 — 칸 표지(`lane`)가 붙은 첫 글의 id(시안 s350 ③).
 *
 * 표지 없는 옛 글(`lane` 없음)은 옛 규칙(규칙 04 주고받음 접기)대로, 표지 있는 새 글부터는 작업 로그 칸으로
 * 접는다. 한 스레드에 두 규칙이 섞이면 위쪽에서 새어 나온 에이전트 글·머지 줄이 왜 안 접혔는지 말해 줄
 * 자리가 필요하다 — 그것이 경계 줄이고, **스레드에 한 번**, 첫 표지 글 바로 앞에만 선다.
 *
 * - 옛 글만 있는 스레드 → 없음(경계가 없다).
 * - 처음부터 표지가 붙은 스레드 → 없음(위에 옛 글이 없다).
 * - 화면이 추측해서 옛 글을 접지 않는다 — 경계는 표지가 있다는 사실만 말한다.
 */
export function laneBoundaryId(thread: readonly MessageRow[]): string | null {
  let sawOld = false;
  for (const m of thread) {
    if (m.lane == null) { sawOld = true; continue; }
    return sawOld ? m.id : null;
  }
  return null;
}
