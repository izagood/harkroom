import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react';
import type { FailureMeta, MessageRow } from '@harkroom/shared';
import { getController } from '../state/controller';
import { useActiveStore } from '../state/communities';
import type { AgentPausedGrants } from '../lib/api';
import { changedFieldsOf } from '../lib/grantPause';
import { useLocale, useT } from '../i18n/useT';
import { CARD_FRAME, CARD_KIND } from './ui/cardFrame';
import { BangGlyph, CheckGlyph, CrossGlyph, PauseGlyph } from './ui/glyphs';
import { FieldChip } from './ReapproveDialog';
import { ReapproveFlow } from './ReapproveFlow';
import { Button } from './settings/primitives';
import { useNames } from './settings/accountNames';
import type { SectionId } from './settings/sections';

export interface AgentPause { state: AgentPausedGrants; reload(): Promise<void> }

/** 이 실패가 멈춘 키 허락 때문일 수 있나 — 허락이 멈춘 턴은 `grant_suspended`, 줄이 막혀 못 띄운 턴은 `credential_blocked` 로 온다. */
function pauseCode(f: FailureMeta['failure'] | null): 'sure' | 'maybe' | null {
  if (!f) return null;
  if (f.code === 'provider_lane' && f.laneCode === 'grant_suspended') return 'sure';
  if (f.code === 'provider_lane' && f.laneCode === 'credential_blocked') return 'maybe';
  return null;
}

/** 그 에이전트의 멈춘 허락을 읽는다. 이 카드로 그릴 것이 없으면 null — 지금 실패 카드가 그대로 선다. */
export function useAgentPause(message: MessageRow, failure: FailureMeta['failure'] | null): AgentPause | null {
  const kind = pauseCode(failure);
  const agentId = message.authorId;
  const [state, setState] = useState<AgentPausedGrants | null>(null);
  const reload = useCallback(async () => {
    if (!kind) return;
    try { setState(await getController().agentPausedGrants(agentId)); } catch { /* 옛 서버·오프라인 — 지금 카드 그대로 */ }
  }, [kind, agentId]);
  useEffect(() => { void Promise.resolve().then(reload); }, [reload]);
  if (!kind || !state) return null;
  const released = state.owners.length === 0 && !!state.given && state.given.at > message.createdAt;
  // 「막힌 줄」 실패는 까닭이 여럿이다 — 지금 멈춘 허락이 있을 때만 이 카드로 말한다.
  if (state.owners.length === 0 && !(released && kind === 'sure')) return null;
  return { state, reload };
}

/** 멈춘 키 허락 때문에 못 띄운 턴의 실패 카드(시안 v1 ②·4-5·4-7). */
export function GrantFailure({ message, pause, code, onOpenSettings, onRetry }: {
  message: MessageRow; pause: AgentPause; code: string;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void; onRetry?: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const nameOf = useNames();
  const me = useActiveStore((s) => s.me?.id);
  const [open, setOpen] = useState(false);
  const { state } = pause;
  // 이 실패가 선 뒤에 멈춘 허락은 이 카드가 풀지 않는다 — 그것은 제 알림 카드가 있다.
  const mine = useMemo(() => state.grants.filter((g) => g.suspendedAt && g.suspendedAt <= message.createdAt), [state, message.createdAt]);
  const scope = useMemo(() => mine.map((g) => ({ id: g.id, at: g.suspendedAt! })), [mine]);
  const frame = (tone: 'question' | 'report', head: ReactNode, body: ReactNode, foot?: ReactNode, kind?: string) => (
    <div data-testid="failure-card" data-pause={kind} className={`mt-1.5 break-keep rounded-card [overflow-wrap:anywhere] ${CARD_FRAME[tone]}`}>
      <div className="flex flex-col gap-1.5 px-3 py-2">
        {head}
        <p data-testid="grant-failure-line" className="flex flex-wrap items-center gap-1.5 text-body text-fg-muted">{body}</p>
        {foot && <div className="flex flex-wrap items-center gap-2">{foot}</div>}
      </div>
    </div>
  );

  if (state.owners.length === 0 && state.given) {
    const at = new Date(state.given.at).toLocaleTimeString(locale, { hour: 'numeric', minute: '2-digit' });
    return frame('report', <span className={`${CARD_KIND} text-state-active`}><CheckGlyph size={14} />{t('pause.doneOne')}</span>,
      t('pause.failDone', { who: nameOf(state.given.by), when: at }),
      onRetry && <Button testId="failure-retry" onClick={onRetry}>{t('speech.failure.callAgain')}</Button>, 'done');
  }
  // 멈춘 허락의 비밀 주인 가운데 지금 에이전트 소유자가 없으면 아무도 풀 수 없다 — 누가 보든 같은 글이다.
  if (state.agentOwnerId && !state.owners.includes(state.agentOwnerId)) {
    return frame('report', <span className={`${CARD_KIND} text-fg`}><CrossGlyph size={14} />{t('pause.failCannot')}</span>,
      t('pause.failOwner', { who: nameOf(state.agentOwnerId) }), undefined, 'cannot');
  }
  if (!me || state.agentOwnerId !== me || mine.length === 0) {
    const who = state.owners.filter((o) => o === state.agentOwnerId).map(nameOf).join(', ') || state.owners.map(nameOf).join(', ');
    return frame('report', <span className={`${CARD_KIND} text-fg`}><PauseGlyph size={14} />{t('pause.failTitle')}</span>,
      t('pause.failOther', { who }), undefined, 'other');
  }
  const last = mine.flatMap((g) => g.changes).sort((a, b) => b.at.localeCompare(a.at))[0];
  const when = last ? new Date(last.at).toLocaleDateString(locale, { month: 'long', day: 'numeric' }) : '';
  const who = last ? (last.actorId ? nameOf(last.actorId) : last.actorHandle ?? '?') : '';
  const fields = [...new Set(mine.flatMap(changedFieldsOf))];
  const line = !last ? t('pause.failNoRecord')
    : fields.every((f) => f === 'operator') ? t('pause.failWhoDevice', { who, when })
    : fields.every((f) => f === 'harnesses') ? t('pause.failWhoLine', { when })
    : t('pause.failWho', { who, when });
  return (
    <>
      {frame('question', <span className={`${CARD_KIND} text-state-turn`}><BangGlyph size={14} />{t('pause.failTitle')}</span>,
        <>{line}{fields.map((f) => <FieldChip key={f} field={f} />)}</>,
        <>
          <Button variant="primary" testId="grant-failure-reapprove" onClick={() => setOpen(true)}>{t('secrets.reapprove')}</Button>
          {onOpenSettings && <Button testId="lane-open-settings" onClick={() => onOpenSettings('agents', message.authorId)}>{t('agents.lane.openSettings')}</Button>}
          <span data-testid="lane-failure-code" className="ml-auto font-mono text-meta text-fg-subtle">{code}</span>
        </>, 'mine')}
      {open && <ReapproveFlow scope={scope} onOpenSettings={onOpenSettings} onClose={() => { setOpen(false); void pause.reload(); }} />}
    </>
  );
}
