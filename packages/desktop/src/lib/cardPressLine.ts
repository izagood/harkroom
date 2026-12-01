import type { MessageRow } from '@harkroom/shared';

/**
 * 에이전트 그림(① 카드) 누름 기록 줄 — 서버가 누름마다 같은 스레드에 세우는 시스템 줄(`meta.uiAction`, `ui_action.rs`).
 * 선택지 A안(designer, 소유자 결정 2026-12-01) #5·#6 의 판정을 모바일 `card_ui_view.dart`·`message_feed.dart` 와 같게 둔다.
 */

/** ui-action 의 `uiRev` — 서버(ui_action.rs)와 같게 edited_at 밀리초, 없거나 못 읽으면 0(`CardUi.uiRevOf` 와 같다). */
function uiRevOf(editedAt: string | null | undefined): number {
  if (!editedAt) return 0;
  const t = Date.parse(editedAt);
  return Number.isFinite(t) ? t : 0;
}

type Row = Pick<MessageRow, 'id' | 'kind' | 'authorId' | 'meta' | 'createdAt'>;

function pressOf(m: Row): { messageId: unknown; label: unknown; uiRev: unknown } | null {
  if (m.kind !== 'system') return null;
  const a = (m.meta as Record<string, unknown> | null | undefined)?.uiAction;
  return a && typeof a === 'object' ? (a as { messageId: unknown; label: unknown; uiRev: unknown }) : null;
}

/** 이 줄이 에이전트 그림 누름 기록인가. */
export function isPressLine(m: Pick<MessageRow, 'kind' | 'meta'>): boolean {
  return pressOf(m as Row) !== null;
}

/**
 * 내가 이 카드를 누른 기록 — 같은 스레드의 누름 줄(`messageId` = 이 글, 일으킨 계정 = 나, `uiRev` = 지금 그림 판).
 * 서버는 (글, 컴포넌트, 누른 사람, 판)마다 한 번만 받는다. 남이 누른 기록은 보지 않는다 — 그 카드는 나에게 아직 열려 있다.
 */
export function myPressOf(
  rows: readonly Row[] | undefined,
  card: Pick<MessageRow, 'id' | 'editedAt'>,
  meId: string | null | undefined,
): { label: string; at: string } | null {
  if (!rows || !meId) return null;
  const rev = uiRevOf(card.editedAt);
  for (const m of rows) {
    if (m.authorId !== meId) continue;
    const a = pressOf(m);
    if (!a || a.messageId !== card.id) continue;
    if (typeof a.uiRev === 'number' && a.uiRev !== rev) continue;
    if (typeof a.label === 'string') return { label: a.label, at: m.createdAt };
  }
  return null;
}

/** 카드가 같은 목록에 보이면 내가 누른 누름 줄을 뺀다 — 카드 안의 ✓ 줄이 대신한다(A안 #6). 남이 누른 줄은 남긴다. */
export function hideMyPressLinesUnderCards<T extends Row>(rows: T[], meId: string | null | undefined): T[] {
  if (!meId) return rows;
  const ids = new Set(rows.map((m) => m.id));
  const covered = (m: T) => m.authorId === meId && ids.has(String(pressOf(m)?.messageId ?? ''));
  return rows.some(covered) ? rows.filter((m) => !covered(m)) : rows;
}
