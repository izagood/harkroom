/**
 * 권한 탭의 「사용 허용」 — 한 줄에 한 대상. 옛 「누가 부를 수 있나」 자리를 대신한다.
 *
 * 무엇이 보이고 무엇을 누를 수 있는지는 서버가 준 값(`viewer`·`revoke`·`place`)으로만 정한다. 목록을 못 읽은 것을
 * 「나만」으로 그리지 않는다 — 허용이 없다는 뜻이 아니다.
 */
import { useEffect, useRef, useState, type ReactNode, type Ref } from 'react';
import type { AgentView, UseGrantView, UseStopping } from '@harkroom/shared';
import { useActiveStore } from '../../state/communities';
import { useT } from '../../i18n/useT';
import { growthOf, type UseGrantsState } from '../../lib/useGrants';
import { ActionButton } from '../ui/ActionButton';
import { ErrorState, LoadingState } from '../ui/PaneState';
import { ImmediateBadge } from './pendingEdits';
import { AfterRows, OwnerOnlyNote, UseRevokeDialog } from './UseRevokeDialog';
import { UseGrantForm } from './UseGrantForm';
import { growthLines, ItemChips, Note, STAGE_NAME, StageChip, useDay, usePlaceName, useSubjectName, useWhyText } from './UseGrantParts';

const DAY = 86_400_000;
const NEW = 'new';
const SIGN: Record<UseGrantView['subject']['kind'], string> = { person: '', group: '#', channel_members: '＊', anyone: '＊' };
// 창이 아니라 **목록 상자의 폭**으로 켠다 — 설정 목차와 칸 나누기에 따라 같은 창에서도 상자 폭이 다르다.
const GRID = '@min-[860px]:grid @min-[860px]:grid-cols-[minmax(0,1.3fr)_minmax(0,.8fr)_minmax(0,1.6fr)_minmax(0,1.1fr)_minmax(0,.8fr)_12rem] @min-[860px]:items-start @min-[860px]:gap-3';

export function UseGrantsSection({ agent, state, reload, disabled, children }: {
  agent: AgentView;
  state: Extract<UseGrantsState, { kind: 'ready' | 'error' }> | { kind: 'checking' };
  reload: () => Promise<void>;
  disabled?: boolean;
  /** 목록 맨 아래에 그대로 두는 「내 다른 에이전트」. */
  children?: ReactNode;
}) {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  const nameOf = useSubjectName();
  const day = useDay();
  const [form, setForm] = useState<{ base: UseGrantView | null; at: number } | null>(null);
  const [revoking, setRevoking] = useState<string | null>(null);
  const [why, setWhy] = useState<string | null>(null);
  const [done, setDone] = useState<{ who: string; stopping: UseStopping | null; revoked: boolean } | null>(null);

  // 폼을 닫으면 폼 안에 있던 초점이 사라진다 — 연 단추(그 줄의 [고치기], 새로 주기면 [허용 주기])로 초점과 화면을 돌려준다.
  const openers = useRef(new Map<string, HTMLButtonElement>());
  const openerRef = (key: string) => (el: HTMLButtonElement | null) => { if (el) openers.current.set(key, el); else openers.current.delete(key); };
  const [backTo, setBackTo] = useState<{ key: string } | null>(null);
  useEffect(() => {
    const el = backTo && openers.current.get(backTo.key);
    if (!el) return;
    el.scrollIntoView?.({ block: 'center' });
    el.focus({ preventScroll: true });
  }, [backTo]);
  const cancelForm = () => { setBackTo({ key: form?.base?.id ?? NEW }); setForm(null); };

  const ownerAccount = agent.ownerAccountId ? accounts[agent.ownerAccountId] : undefined;
  const owner = ownerAccount?.handle ?? '?';
  const agentName = agent.displayName || agent.handle;
  const list = state.kind === 'ready' ? state.list : null;
  const mine = list?.viewer === 'owner';
  const target = list?.grants.find((g) => g.id === revoking) ?? null;
  const finish = (revoked: boolean) => (who: string, stopping: UseStopping | null) => {
    setForm(null); setRevoking(null); setDone({ who, stopping, revoked }); void reload();
  };
  const openForm = (base: UseGrantView | null) => { setDone(null); setRevoking(null); setForm((f) => ({ base, at: (f?.at ?? 0) + 1 })); };

  return (
    <section data-testid="use-grants" className="break-keep rounded-row border border-border p-3">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="text-body font-semibold text-fg">{t('use.heading')}<ImmediateBadge label={t('agents.detail.immediate')} /></h3>
        {mine && <span className="ml-auto"><ActionButton ref={openerRef(NEW)} size="sm" data-testid="use-add" disabled={disabled} onClick={() => openForm(null)}>{t('use.add')}</ActionButton></span>}
      </div>
      <p className="mt-1 text-meta text-fg-subtle">{t('use.note', { owner })}</p>

      <div className="mt-2 flex flex-col gap-2">
        {state.kind === 'checking' && <LoadingState testId="use-loading" label={t('use.loading')} />}
        {state.kind === 'error' && (
          <ErrorState frame="box" testId="use-error" title={t('use.listFailed')} detail={t('use.listFailedHint')}
            action={<ActionButton size="sm" onClick={() => { void reload(); }}>{t('use.retry')}</ActionButton>} />
        )}
        {done && (() => {
          const s = done.stopping;
          const lost = s?.unreachable ?? [];
          if (s && s.count > 0 && lost.length > 0) return <Note tone="warn" role="status" testId="use-done">{t(done.revoked ? 'use.done.lost' : 'use.done.savedLost', { who: done.who, n: s.count, device: lost.join(', ') })}</Note>;
          if (s && s.count > 0) return <Note tone="done" role="status" testId="use-done">{t(done.revoked ? 'use.done.stopping' : 'use.done.savedStopping', { who: done.who, n: s.count })}</Note>;
          return <Note tone="done" role="status" testId="use-done">{t(done.revoked ? 'use.done.revoked' : 'use.done.saved', { who: done.who })}</Note>;
        })()}

        {list && list.grants.length === 0 && (
          <div data-testid="use-only-me" className="flex flex-col gap-1.5 rounded-row border border-border px-3 py-2.5">
            <p className="text-body font-semibold text-fg">{mine ? t('use.onlyMe') : t('use.onlyOwner', { owner })}</p>
            <p className="text-sub text-fg-muted">{t('use.onlyMeHint')}</p>
            {list.former && (
              <Note testId="use-former">
                {list.former.scope === 'list'
                  ? t('use.former.list', { day: day(list.former.until), who: list.former.accountIds.map((id) => nameOf({ kind: 'person', id })).join(', ') })
                  : t(list.former.scope === 'channel' ? 'use.former.channel' : 'use.former.community', { day: day(list.former.until) })}
              </Note>
            )}
          </div>
        )}
        {list && list.grants.length > 0 && (
          <div data-testid="use-list" className="@container rounded-row border border-border">
            <div aria-hidden="true" className={`hidden border-b border-border bg-surface-sunken px-3 py-1 text-meta font-medium text-fg-muted ${GRID}`}>
              <span>{t('use.col.who')}</span><span>{t('use.col.stage')}</span><span>{t('use.col.items')}</span><span>{t('use.col.where')}</span><span>{t('use.col.by')}</span><span />
            </div>
            <ul className="divide-y divide-border">
              {list.grants.map((g) => (
                <UseRow key={g.id} g={g} editRef={openerRef(g.id)} mine={mine} off={!!disabled} owner={owner} agentName={agentName} open={why === g.id}
                  onWhy={() => setWhy(why === g.id ? null : g.id)} onEdit={() => openForm(g)} onRevoke={() => { setDone(null); setRevoking(g.id); }} />
              ))}
            </ul>
          </div>
        )}
        {list && form && (
          <UseGrantForm key={form.base?.id ?? NEW} agent={agent} list={list} base={form.base} openedAt={form.at} onEditOther={(g) => openForm(g)}
            onSaved={finish(false)} onReload={reload} onCancel={cancelForm} />
        )}
        {children}
      </div>

      {list && target && (
        <UseRevokeDialog agentId={agent.id} agentName={agentName} ownerName={owner} grant={target} viewer={list.viewer}
          onEdit={() => openForm(target)} onReload={reload} onDone={finish(true)} onClose={() => { setRevoking(null); void reload(); }} />
      )}
    </section>
  );
}

function UseRow({ g, editRef, mine, off, owner, agentName, open, onWhy, onEdit, onRevoke }: {
  g: UseGrantView; editRef: Ref<HTMLButtonElement>; mine: boolean; off: boolean; owner: string; agentName: string; open: boolean; onWhy: () => void; onEdit: () => void; onRevoke: () => void;
}) {
  const t = useT();
  const nameOf = useSubjectName();
  const placeOf = usePlaceName();
  const day = useDay();
  const whyOf = useWhyText();
  const who = nameOf(g.subject);
  const wide = g.subject.kind === 'channel_members' || g.subject.kind === 'anyone';
  const left = g.expiresAt && !g.expired ? Math.max(1, Math.ceil((Date.parse(g.expiresAt) - Date.now()) / DAY)) : null;
  const place = placeOf(g.place);
  const rows = g.after.kind === 'known' ? g.after.rows : [];
  const growth = growthOf(rows);
  // 다시 열리는 자리 가운데 가장 높은 것 — 만료된 줄 아래 한 줄로 적는다.
  const back = rows.find((r) => r.after && r.after.stage === growth.top);
  // 거둘 수 없는 까닭 — 단계, 항목, 기한 차례로 모두. 만료된 줄의 기한은 눌러서 본다.
  const lock = g.revoke === 'allowed' ? [] : growthLines(growth, t, !g.expired);
  const what = lock[0];
  return (
    <li data-testid={`use-row-${g.id}`} data-expired={g.expired || undefined} className={`flex flex-col gap-1.5 px-3 py-2 text-sub ${GRID}`}>
      <div className="min-w-0">
        <p className="font-semibold text-fg [overflow-wrap:anywhere]">{SIGN[g.subject.kind] && <span aria-hidden="true" className="mr-1 text-fg-muted">{SIGN[g.subject.kind]}</span>}{who}</p>
        <p className="text-meta text-fg-muted">{t(g.subject.kind === 'person' ? 'use.kind.person' : g.subject.kind === 'group' ? 'use.kind.groupLater' : 'use.kind.wide')}</p>
      </div>
      {g.expired ? (
        <div data-testid={`use-expired-${g.id}`} className="min-w-0 @min-[860px]:col-span-3">
          <p className="font-medium text-warning"><span aria-hidden="true">! </span>
            {g.subject.kind === 'group' && g.place.kind === 'all' ? t('use.expired.group') : g.place.kind === 'all' ? t('use.expired.all') : t('use.expired.place', { place })}
            {g.expiresAt && <span className="font-normal text-fg-muted"> {t('use.expired.on', { day: day(g.expiresAt) })}</span>}
          </p>
          <p className="mt-0.5 text-meta text-fg-muted">
            {g.after.kind === 'unknown' ? t('use.revoke.unknownHead')
              : growth.revives !== null && back ? `${t('use.expired.then', { stage: t(STAGE_NAME[growth.revives]) })} · ${whyOf(back.why, true)}`
                : t(g.subject.kind === 'group' ? 'use.expired.noChange' : 'use.expired.stillNone')}
          </p>
        </div>
      ) : (
        <>
          <div><StageChip stage={g.stage} /></div>
          <div className="min-w-0 text-meta">
            {wide ? <span className="text-fg-muted">✗ {t('use.item.wideNone')}</span> : <ItemChips items={g.items} />}
            {g.belowGroupId && <p className="mt-0.5 text-fg-muted">{t('use.belowGroup', { group: nameOf({ kind: 'group', id: g.belowGroupId }) })}</p>}
          </div>
          <div className="min-w-0 text-meta text-fg">
            <p className="[overflow-wrap:anywhere]">{g.place.kind === 'all' ? place : t('use.place.onlyIn', { place })}</p>
            <p className="text-fg-muted">{g.expiresAt ? t('use.untilLeft', { day: day(g.expiresAt), n: left ?? 0 }) : t('use.noExpiry')}</p>
          </div>
        </>
      )}
      <div className="min-w-0 text-meta text-fg-muted">
        <p className="truncate">{g.grantedBy ? nameOf({ kind: 'person', id: g.grantedBy }) : '—'}</p><p>{day(g.grantedAt)}</p>
      </div>
      <div className="flex flex-wrap gap-1.5 @min-[860px]:justify-end">
        {mine && <ActionButton ref={editRef} size="sm" disabled={off} aria-label={t('use.editAria', { who })} onClick={onEdit}>{t(g.expired ? 'use.again' : 'use.edit')}</ActionButton>}
        {g.revoke === 'allowed'
          ? <ActionButton size="sm" variant="danger" disabled={off} aria-label={t('use.revokeAria', { who })} onClick={onRevoke}>{t('use.revoke')}</ActionButton>
          : <ActionButton size="sm" data-testid={`use-locked-${g.id}`} aria-expanded={open} onClick={onWhy}>🔒 {t('use.ownerOnly')}</ActionButton>}
        {what && (
          <ul data-testid={`use-lock-why-${g.id}`} className="basis-full text-meta text-fg-muted [overflow-wrap:anywhere] @min-[860px]:text-right">
            <li>{t(g.subject.kind === 'group' ? 'use.lock.firstGroup' : 'use.lock.first', { what })}</li>
            {lock.slice(1).map((x) => <li key={x}>{x}</li>)}
          </ul>
        )}
      </div>
      {g.revoke === 'owner_only' && open && (
        <div data-testid={`use-locked-why-${g.id}`} className="@min-[860px]:col-span-6">
          <p className="mb-1.5 font-semibold text-fg">🔒 {t('use.ownerOnly.head')}</p>
          {g.after.kind === 'unknown' ? <p className="text-sub text-fg-muted">{t('use.revoke.unknownHead')}</p> : <AfterRows grant={g} after={g.after} />}
          <OwnerOnlyNote who={who} owner={owner} agent={agentName} />
        </div>
      )}
    </li>
  );
}
