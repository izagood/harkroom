import { useEffect } from 'react';
import type { AccountView } from '@harkroom/shared';
import { useT } from '../i18n/useT';
import { getController } from '../state/controller';
import { useActiveStore } from '../state/communities';

/**
 * 하크룸 밖의 서비스가 돌리는 에이전트라는 표지. 이름 옆에는 종류를 적지 않는 것이 이 앱의 규칙이지만 이것은 예외다 — 부르면
 * 글이 바깥으로 나가므로, 부르기 전과 답을 읽을 때 보여야 한다. 색이 아니라 글자로 말한다.
 * 옛 서버는 `external` 칸을 주지 않는다 — 없으면 아무것도 그리지 않는다.
 */
export function ExternalTag({ account }: { account: Pick<AccountView, 'external'> | undefined }) {
  const t = useT();
  if (account?.external !== true) return null;
  return (
    <span data-testid="external-tag" title={t('external.tagTitle')}
      className="shrink-0 whitespace-nowrap rounded-sm border border-border-strong px-1 text-meta font-semibold text-fg-muted">
      {t('external.tag')}
    </span>
  );
}

/**
 * 외부 봇이 들어와 있는 채널의 머리 표지. 외부 봇이 하나도 없는 커뮤니티에서는 멤버 목록을 받지 않는다 — 채널을 열 때마다
 * 조회를 더하지 않는다. 목록을 못 받았으면 모른다는 뜻이라 그리지 않는다.
 */
export function ExternalChannelNotice({ channelId }: { channelId: string }) {
  const t = useT();
  const anyExternal = useActiveStore((s) => Object.values(s.accounts).some((a) => a.external === true && !a.disabled));
  const known = useActiveStore((s) => s.channelMembers[channelId] !== undefined);
  const here = useActiveStore((s) => (s.channelMembers[channelId] ?? []).some((m) => {
    const a = s.accounts[m.accountId];
    return a?.external === true && !a.disabled;
  }));
  useEffect(() => {
    if (!anyExternal || known) return;
    void getController().loadChannelMembers(channelId).catch(() => undefined);
  }, [anyExternal, known, channelId]);
  if (!here) return null;
  return (
    <span data-testid="external-channel-notice" title={t('external.channelTitle')}
      className="shrink-0 whitespace-nowrap rounded-sm border border-border-strong px-1.5 text-meta font-semibold text-fg-muted">
      <span aria-hidden="true">↗ </span>{t('external.channel')}
    </span>
  );
}
