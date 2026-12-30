import type { AccountView, SavedMessageRow } from '@harkroom/shared';
import type { Translate } from '../i18n';
import { shownHandle } from './accountNames';

/** 목록 줄에 보일 두 줄치 글. 이보다 길면 CSS 가 자르기 전에 자른다. */
const PREVIEW_MAX = 160;

/**
 * 저장 목록 줄의 미리보기. 맨 앞의 부름(`@이름`)은 걷고, 링크는 「↗」로 줄이고, 마크다운 기호를 뗀다 —
 * 좁은 칸의 첫머리를 이름과 주소가 차지하면 무슨 글인지 남지 않는다. 걷고 나서 빈 글이면 원문을 쓴다.
 */
export function savedPreview(body: string): string {
  const clean = body
    .replace(/\[([^\]\n]+)\]\([^)\s]+\)/g, '$1')
    .replace(/(?:https?|harkroom):\/\/[^\s)]+/g, '↗')
    // 표는 칸의 글만 남긴다 — 구분 줄(`|---|`)은 버린다.
    .replace(/^\s*\|[\s:|-]+$/gm, '')
    .replace(/^\s*\|.*$/gm, (line) => line.replace(/\|/g, ' '))
    .replace(/^\s*(?:[>#]+|[-*])\s+/gm, '')
    .replace(/\*\*|`/g, '')
    .replace(/^(?:\s*@[A-Za-z0-9_-]+[\s,:]*)+/, '')
    .replace(/\s+/g, ' ')
    .trim() || body.trim();
  return clean.length > PREVIEW_MAX ? `${clean.slice(0, PREVIEW_MAX)}…` : clean;
}

export interface SavedPlaceNames {
  channels: readonly { id: string; kind?: string; name?: string | null }[];
  dms: readonly { id: string; memberIds: readonly string[] }[];
  accounts: Record<string, Pick<AccountView, 'handle' | 'kind' | 'deleted'> | undefined>;
  meId: string | null;
}

/**
 * 글이 있는 곳의 이름. `null` 이면 **이름을 말하지 않는다**: 볼 수 없게 된 글은 채널 목록에 이름이
 * 아직 남아 있더라도 적지 않고, 목록에 없는 채널은 id 를 대신 적지 않는다.
 */
export function savedPlace(row: SavedMessageRow, names: SavedPlaceNames, t: Translate): string | null {
  if (row.message === null && !row.deleted) return null;
  const dm = names.dms.find((d) => d.id === row.channelId);
  if (dm) return dm.memberIds.filter((id) => id !== names.meId).map((id) => shownHandle(names.accounts[id], t)).join(', ');
  const channel = names.channels.find((c) => c.id === row.channelId);
  return channel?.name ? `#${channel.name}` : null;
}
