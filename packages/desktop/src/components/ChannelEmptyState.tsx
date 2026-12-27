import type { ChannelRow } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { useT } from '../i18n/useT';
import { EmptyState } from './ui/PaneState';
import { ChatGlyph } from './ui/glyphs';

/**
 * 메시지가 하나도 없는 채널에 다음 걸음을 보여 준다(#234, 대화 쪽 시안 11판).
 *
 * 안내는 **지금 실제로 되는 것만** 낸다(docs/design.md §4) — 부를 에이전트가 없는 워크스페이스에서 「@로 에이전트를
 * 부른다」고 하지 않고, 보관돼 쓸 칸이 없는 채널에서는 쓰라고 하지 않는다.
 */
export function ChannelEmptyState(
  { channel, isArchived }: { channel: ChannelRow | undefined; isArchived: boolean },
) {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  // 멘션 자동완성과 **같은 기준**으로 본다(Composer 의 후보 필터 — 나 자신·disabled 제외).
  const hasAgent = useActiveStore((s) => Object.values(s.accounts).some((a) => a.kind === 'agent' && !a.disabled && a.id !== me?.id));
  const detail = isArchived ? t('channel.empty.archived')
    // DM 은 상대가 이미 정해져 있어 멘션으로 부를 대상이 없다.
    : channel && hasAgent ? t('channel.empty.writeOrCall') : t('channel.empty.write');
  return <EmptyState testId="channel-empty-state" icon={<ChatGlyph />} title={t('channel.empty.title')} detail={detail} />;
}
