import { useCallback, useEffect, useMemo, useState } from 'react';
import { getController } from '../state/controller';
import { useActiveStore } from '../state/communities';
import type { PausedGrantView } from '../lib/api';
import { changedAgain, clockRange, grantState, type GrantPauseMeta, type GrantState } from '../lib/grantPause';
import { useLocale, useT } from '../i18n/useT';
import { CARD_FRAME, CARD_KIND } from './ui/cardFrame';
import { BangGlyph, CheckGlyph, CrossGlyph, LockGlyph } from './ui/glyphs';
import { FieldChip } from './ReapproveDialog';
import { ReapproveFlow, WHY, type LeftWhy } from './ReapproveFlow';
import { Button } from './settings/primitives';
import { Mark } from './settings/rows';
import { useNames } from './settings/accountNames';
import { Identity } from './Identity';
import type { SectionId } from './settings/sections';

/** 접지 않고 보이는 에이전트 줄 수. */
const ROWS_SHOWN = 8;

const WHO = { definition: 'pause.whoDefinition', line: 'pause.whoLine', device: 'pause.whoDevice', owner: 'pause.whoOwner' } as const;

/**
 * 비밀 허락 정지 알림 카드(시안 v1 ①④). 비밀 주인의 DM 에만 선다. 버튼은 언제나 확인 창을 열고, 카드에서 바로 풀지 않는다.
 * 지금 상태(풀렸나·남았나)는 서버에서 읽는다 — 못 읽으면 카드에 실린 것만 그린다.
 */
export function GrantPauseCard({ pause, onOpenSettings }: { pause: GrantPauseMeta; onOpenSettings?: (section?: SectionId, targetId?: string) => void }) {
  const t = useT();
  const locale = useLocale();
  const nameOf = useNames();
  const me = useActiveStore((s) => s.me?.id);
  const accounts = useActiveStore((s) => s.accounts);
  const [rows, setRows] = useState<PausedGrantView[] | null>(null);
  const [all, setAll] = useState(false);
  const [open, setOpen] = useState(false);
  const moved = pause.cause === 'owner';
  const key = pause.items.flatMap((i) => i.grants.map((g) => `${g.id}@${g.at}`)).join(',');
  const load = useCallback(async () => {
    if (moved || !key) return;
    try { setRows(await getController().mySecretGrants(key.split(',').map((k) => k.split('@')[0]!))); } catch { /* 카드에 실린 것만 그린다 */ }
  }, [key, moved]);
  useEffect(() => { void load(); }, [load]);

  // 에이전트마다 지금 상태 — 풀 수 있는 것이 하나라도 있으면 그것, 아니면 못 푸는 까닭, 다 풀렸으면 done.
  const lines = useMemo(() => pause.items.map((item) => {
    const states = item.grants.map((g) => ({ g, st: rows ? grantState(rows.find((r) => r.id === g.id), g.at, me) : 'paused' as GrantState }));
    const state: GrantState = states.some((s) => s.st === 'paused') ? 'paused'
      : states.find((s) => s.st !== 'done' && s.st !== 'gone')?.st ?? (states.some((s) => s.st === 'done') ? 'done' : 'gone');
    const changed = state === 'paused' && !!rows?.some((r) => changedAgain(r) && item.grants.some((g) => g.id === r.id && g.at === r.suspendedAt));
    return { item, state, changed, scope: states.filter((s) => s.st === 'paused').map((s) => s.g) };
  }), [pause, rows, me]);
  const left = lines.filter((l) => l.state !== 'done' && l.state !== 'gone');
  const done = lines.filter((l) => l.state === 'done');
  const scope = useMemo(() => left.flatMap((l) => l.scope), [left]);
  const total = pause.items.length;
  const settled = !moved && left.length === 0;
  const partial = !moved && !settled && done.length > 0;

  const clock = (iso: string) => new Date(iso).toLocaleTimeString(locale, { hour: 'numeric', minute: '2-digit' });
  const day = new Date(pause.firstAt).toLocaleDateString(locale, { month: 'long', day: 'numeric' });
  const when = `${day} ${clockRange(locale, pause.firstAt, pause.lastAt)}`;
  const last = rows?.filter((r) => done.some((l) => l.item.grants.some((g) => g.id === r.id))).sort((a, b) => b.grantedAt.localeCompare(a.grantedAt))[0];
  const lastText = last ? t('pause.doneBy', { who: nameOf(last.grantedBy), when: clock(last.grantedAt) }) : null;

  const title = moved ? t('pause.cannotTitle')
    : settled ? (done.length === 0 ? t('pause.stateGone') : done.length === 1 ? t('pause.doneOne') : t('pause.doneMany', { n: String(done.length) }))
    : partial ? t('pause.leftTitle', { n: String(left.length) })
    : total === 1 ? t('pause.titleOne') : t('pause.titleMany', { n: String(total) });
  const shownLines = moved ? lines : partial ? left : lines;
  const visible = all ? shownLines : shownLines.slice(0, ROWS_SHOWN);
  // 에이전트가 여럿인 카드에서 하나만 풀 수 있으면 버튼이 누구인지 말한다.
  const only = total > 1 && scope.length === 1 ? left.find((l) => l.scope.length > 0)!.item.agentId : null;
  const target = scope.length > 0 && left.length === 1 ? left[0]!.item.agentId : null;
  const next = pause.items[0]?.owner?.to ?? null;

  return (
    <div data-testid="grant-pause-card" data-state={moved ? 'cannot' : settled ? 'done' : partial ? 'partial' : 'paused'}
      className={`mt-1.5 break-keep rounded-card [overflow-wrap:anywhere] ${settled || moved ? CARD_FRAME.report : CARD_FRAME.question}`}>
      <div className="flex items-center gap-1.5 border-b border-border px-3 py-1.5 text-meta text-fg-muted"><LockGlyph size={12} />{t('pause.serverHead')}</div>
      <div className="flex flex-col gap-1.5 px-3 py-2">
        <span data-testid="grant-pause-title" className={`${CARD_KIND} ${settled ? 'text-state-active' : moved ? 'text-fg' : 'text-state-turn'}`}>
          {settled ? <CheckGlyph size={14} /> : moved ? <CrossGlyph size={14} /> : <BangGlyph size={14} />}{title}
        </span>
        {settled ? (
          <>
            {lastText && <p className="text-meta text-fg-muted">{lastText}</p>}
            {done.length > 0 && <p className="text-meta text-fg-muted">{t('pause.doneNote')}</p>}
          </>
        ) : (
          <>
            <p data-testid="grant-pause-who" className="text-meta text-fg-muted">
              {partial ? `${t('pause.leftDone', { n: String(done.length) })}${last ? ` · ${clock(last.grantedAt)}` : ''}`
                : `${pause.token && pause.cause === 'definition' ? t('pause.whoToken') : t(WHO[pause.cause], { who: nameOf(pause.actorId) })} · ${when}`}
            </p>
            <ul className="flex flex-col gap-1">
              {visible.map(({ item, state, changed }) => (
                <li key={item.agentId} data-testid="grant-pause-agent" className="flex flex-wrap items-center gap-1.5 text-meta">
                  <span className="flex min-w-0 items-center gap-1.5">
                    <Identity account={accounts[item.agentId]} className="h-5 w-5 shrink-0 text-meta" variant="avatar" />
                    <span className="min-w-0 font-medium text-fg">{nameOf(item.agentId)}</span>
                  </span>
                  {item.owner
                    ? <span className="text-fg-muted">{t('pause.ownerMoved', { from: item.owner.from ? nameOf(item.owner.from) : t('pause.noOwner'), to: item.owner.to ? nameOf(item.owner.to) : t('pause.noOwner') })}</span>
                    : item.fields.map((f) => <FieldChip key={f} field={f} />)}
                  {!moved && state !== 'paused' && state !== 'done' && <Mark kind="off">{t(WHY[state as LeftWhy])}</Mark>}
                  {!moved && state === 'done' && <Mark kind="ok">{t('pause.doneOne')}</Mark>}
                  {changed && <Mark kind="attention">{t('pause.stateChanged')}</Mark>}
                </li>
              ))}
            </ul>
            {!all && shownLines.length > ROWS_SHOWN && (
              <button type="button" data-testid="grant-pause-more" className="self-start text-meta text-link hover:underline" onClick={() => setAll(true)}>
                {t('pause.showMore', { n: String(shownLines.length - ROWS_SHOWN) })}
              </button>
            )}
            <p className="text-meta text-fg-muted">
              {moved ? (next ? t('pause.ownerNext', { who: nameOf(next) }) : null) : t(left.length === 1 ? 'pause.untilOne' : 'pause.untilMany')}
            </p>
            {!moved && (
              <div className="flex flex-wrap gap-2">
                {scope.length > 0 && (
                  <Button variant="primary" testId="grant-pause-reapprove" onClick={() => setOpen(true)}>
                    {only ? t('pause.reapproveWho', { who: nameOf(only) }) : scope.length === 1 ? t('secrets.reapprove') : partial ? t('pause.reapproveN', { n: String(scope.length) }) : t('pause.reapproveAll')}
                  </Button>
                )}
                {onOpenSettings && (target
                  ? <Button testId="grant-pause-open-agent" onClick={() => onOpenSettings('agents', target)}>{t('secrets.openAgentSettings')}</Button>
                  : <Button testId="grant-pause-open-secrets" onClick={() => onOpenSettings('secrets')}>{t('pause.openSecrets')}</Button>)}
              </div>
            )}
          </>
        )}
      </div>
      {open && <ReapproveFlow scope={scope} onOpenSettings={onOpenSettings} onClose={() => { setOpen(false); void load(); }} />}
    </div>
  );
}
