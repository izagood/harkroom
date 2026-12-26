import type { DmView, MessageRow } from '@harkroom/shared';
import { bodyWithHandles, displayBody } from './mention';
import { savedPreview } from './savedText';

/**
 * 서버가 준 시각 → 밀리초. `GET /dms` 의 `lastMessageAt` 은 Postgres 글자꼴(`2026-12-26 03:00:00.1+00`)로 오는데
 * 데스크톱 웹뷰(JavaScriptCore)의 `Date` 는 그것을 못 읽는다. 못 읽는 값은 `null` 이다.
 */
export function dmTime(raw: string | null | undefined): number | null {
  if (!raw) return null;
  const iso = raw.replace(' ', 'T').replace(/(\.\d{3})\d+/, '$1').replace(/([+-]\d{2})$/, '$1:00');
  const ms = Date.parse(iso);
  return Number.isNaN(ms) ? null : ms;
}

/** 줄에 보일 마지막 글. `row` 는 앱이 받아 둔 행, `head` 는 서버가 준 앞부분이다. */
export type DmLast =
  | { row: MessageRow }
  | { head: NonNullable<DmView['lastMessage']> };

/**
 * 마지막 글과 그 시각. 서버 값은 앱을 켤 때·다시 이어질 때만 오므로 **받아 둔 글이 더 늦으면 그것**을 쓴다.
 *
 * 서버가 준 글이 그사이 지워졌으면(`gone`) 그 앞부분을 보이지 않는다 — 받아 둔 앞 글이 있으면 그것을, 없으면
 * 글 줄을 비운다. 시각은 차례를 정하는 값이라 남긴다.
 */
export function dmLast(dm: DmView, live: MessageRow | null, gone: boolean): { at: number | null; last: DmLast | null } {
  const serverAt = dmTime(dm.lastMessageAt);
  const liveAt = dmTime(live?.createdAt);
  const head = gone ? null : dm.lastMessage ?? null;
  if (live && liveAt !== null && (serverAt === null || liveAt >= serverAt || gone || head?.id === live.id)) {
    return { at: liveAt, last: { row: live } };
  }
  return { at: serverAt, last: head ? { head } : null };
}

export const lastAuthorId = (last: DmLast): string => ('row' in last ? last.row.authorId : last.head.authorId);
/** 사람에게 한 말이 아니라 일하면서 남긴 줄인가. */
export const isWorkLine = (last: DmLast): boolean => ['progress', 'wake'].includes('row' in last ? last.row.kind : last.head.kind);
export const isSystemLine = (last: DmLast): boolean => ('row' in last ? last.row.kind : last.head.kind) === 'system';

/** 한 줄 미리보기 글. 첨부만 있는 글이면 빈 글자다. 그리는 쪽은 글자로만 그린다. */
export function dmPreview(
  last: DmLast,
  accounts: Record<string, { handle: string }>,
  groups?: readonly { id: string; handle: string }[],
  teams?: readonly { id: string; name: string }[],
): string {
  if ('row' in last) return savedPreview(displayBody(last.row, accounts, groups, teams));
  // 서버는 300자에서 자른다 — 그 끝에 걸린 멘션 토큰 조각(`<@2c8c…`)은 버린다.
  return savedPreview(bodyWithHandles(last.head.text.replace(/<[@!&#]?[^>\s]*$/, ''), accounts, groups, teams));
}
