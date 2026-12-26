import { useActiveStore } from '../state/communities';
import { stoppedWarningFor, useAuthWarningsStore } from '../state/authWarningsStore';
import { requestClaudeReauth } from '../lib/claudeAccounts';
import { useT } from '../i18n/useT';
import { ActionButton } from './ui/ActionButton';
import { ErrorState } from './ui/PaneState';

/**
 * 지금 연 DM 의 상대가 로그인이 풀려 답할 수 없을 때 쓰는 칸 위에 서는 띠(대화 쪽 시안 11판).
 *
 * **이 기기에서 도는 에이전트만 안다**(`useAuthWarningsStore`). 다른 기기의 에이전트는 멀쩡한지 모르므로
 * 아무 말도 적지 않는다 — 띠가 없다는 것이 「정상」이라는 뜻은 아니다.
 */
export function DmLoginNotice({ onOpenSettings }: { onOpenSettings?: (section: 'claude-accounts') => void }) {
  const t = useT();
  const peer = useActiveStore((s) => {
    const others = s.dms.find((d) => d.id === s.activeChannelId)?.memberIds.filter((id) => id !== s.me?.id) ?? [];
    return others.length === 1 ? s.accounts[others[0]!] : undefined;
  });
  const agentId = peer?.kind === 'agent' ? peer.id : undefined;
  const warning = useAuthWarningsStore((s) => (agentId ? stoppedWarningFor(s.warnings, agentId) : undefined));
  if (!peer || warning?.kind !== 's2') return null;
  const { pool, account } = warning;
  return (
    <div className="mb-2">
      <ErrorState
        frame="box" testId="dm-login-notice"
        title={t('dm.loginNotice.title', { handle: peer.handle })}
        detail={pool === null ? t('dm.loginNotice.detailUnknown') : t('dm.loginNotice.detail', { pool: pool || t('authWarn.defaultPool') })}
        action={onOpenSettings && (
          <ActionButton
            size="sm"
            onClick={() => {
              if (pool !== null && account) requestClaudeReauth(pool, account);
              onOpenSettings('claude-accounts');
            }}
          >
            {t('authWarn.reauth')}
          </ActionButton>
        )}
      />
    </div>
  );
}
