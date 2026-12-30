import { useCallback, useEffect, useRef, useState } from 'react';
import type { SettingChangeStat, SettingDelegate, SettingDelegates } from '../../lib/api';
import { errorText } from '../../lib/errorText';
import { stampLabel } from '../../lib/day';
import { dateText } from '../../lib/localeText';
import { getController } from '../../state/controller';
import { useActiveStore, useCommunityRegistry } from '../../state/communities';
import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n';
import { Identity } from '../Identity';
import { Button, Emphasis, Segmented, SettingsPage } from './primitives';
import { EmptyBox, LoadError, RowActions, RowNote, SettingRow, Skeleton } from './rows';
import { SettingChangeLog } from './SettingChangeLog';
import { SettingWithholdDialog } from './SettingWithholdDialog';
import { Dialog, Points, useAccountName } from './settingChangeParts';
import type { SectionId } from './sections';

/**
 * 「설정 변경」 — 내 부탁으로 하크룸 설정을 바꿀 에이전트를 맡기고 거두는 곳이자, 바뀐 것을 보고 되돌리는 곳.
 *
 * 맡기는 것은 에이전트의 소유자만, 거두는 것은 소유자와 관리자가 한다(판정은 서버). 기록은 맡긴 사람에게만 온다.
 */

/** 목차에 이 줄을 보이나 — 기능이 켜진 서버이거나, 꺼졌어도 맡은 에이전트나 되돌릴 수 있는 내 기록이 남아 있을 때. 모르면 보이지 않는다. */
export function useSettingChangesShown(): boolean {
  const community = useCommunityRegistry((r) => r.activeId);
  const [shownIn, setShownIn] = useState<string | null | false>(false);
  useEffect(() => {
    let alive = true;
    void Promise.resolve()
      .then(() => getController().settingDelegates())
      .then(async (d) => d.enabled || d.delegates.length > 0 || (await getController().settingChanges()).changes.length > 0)
      .then((shown) => { if (alive) setShownIn(shown ? community : false); })
      .catch(() => { if (alive) setShownIn(false); });
    return () => { alive = false; };
  }, [community]);
  return shownIn !== false && shownIn === community;
}

type Tab = 'who' | 'log';

export function SettingChangesSettings({ batchId, onOpenSection, onOpenAgent, onOpenThread }: {
  /** 스레드의 「기록」에서 왔으면 그 줄이 가리키는 묶음. */
  batchId?: string;
  onOpenSection(section: SectionId): void;
  onOpenAgent(id: string): void;
  onOpenThread(channelId: string, rootId: string): void;
}) {
  const t = useT();
  const [tab, setTab] = useState<Tab>(batchId ? 'log' : 'who');
  const [batch, setBatch] = useState(batchId);
  const [logAgent, setLogAgent] = useState<string | null>(null);
  const [data, setData] = useState<SettingDelegates | 'error' | null>(null);
  const [picking, setPicking] = useState(false);
  const [canWithhold, setCanWithhold] = useState(false);
  const [withholding, setWithholding] = useState(false);
  const [logRound, setLogRound] = useState(0);
  const seq = useRef(0);
  const reload = useCallback(async () => {
    const mine = (seq.current += 1);
    try {
      const next = await getController().settingDelegates();
      if (mine === seq.current) setData(next);
    } catch {
      if (mine === seq.current) setData('error');
    }
  }, []);
  useEffect(() => { void reload(); }, [reload]);

  const ready = data !== null && data !== 'error' ? data : null;
  const count = ready?.delegates.length ?? 0;
  const action = tab === 'log'
    ? canWithhold && <Button testId="setting-withhold-open" onClick={() => setWithholding(true)}>{t('settingChanges.withhold.open')}</Button>
    : ready?.enabled && count > 0 && <Button testId="setting-pick-open" variant="solid" onClick={() => setPicking(true)}>+ {t('settingChanges.pick.open')}</Button>;
  return (
    <SettingsPage section="setting-changes" description={t('settingChanges.about')} layout="page" action={action || undefined}>
      <div className="mb-5">
        <Segmented label={t('settings.nav.setting-changes')} value={tab} onChange={(v) => { setTab(v as Tab); setLogAgent(null); }} options={[
          { value: 'who', label: count > 0 ? `${t('settingChanges.tab.who')} ${count}` : t('settingChanges.tab.who') },
          { value: 'log', label: t('settingChanges.tab.log') },
        ]} />
      </div>
      {tab === 'who' && (
        <>
          {data === null && <Skeleton label={t('settingChanges.loading')} rows={2} />}
          {data === 'error' && <LoadError testId="setting-delegates-failed" title={t('settingChanges.who.loadFailed')} onRetry={() => { setData(null); void reload(); }} />}
          {ready && !ready.enabled && (
            <p data-testid="setting-changes-off" className="mb-6 break-keep rounded-card border border-border bg-surface-sunken px-3.5 py-3 text-fg">{t('settingChanges.off')}</p>
          )}
          {ready && <Delegates data={ready} onPick={() => setPicking(true)} onChanged={reload} onLog={(id) => { setLogAgent(id); setTab('log'); }} />}
          <Rules />
        </>
      )}
      {tab === 'log' && (
        <SettingChangeLog key={`${logAgent}:${logRound}`} batchId={logAgent ? undefined : batch} agentId={logAgent ?? undefined} onShowAll={() => setBatch(undefined)}
          onCanWithhold={setCanWithhold} onOpenSection={onOpenSection} onOpenAgent={onOpenAgent} onOpenThread={onOpenThread} />
      )}
      {picking && ready && <PickDialog taken={ready.delegates} onClose={() => setPicking(false)} onChanged={reload} />}
      {withholding && <SettingWithholdDialog onClose={(changed) => { setWithholding(false); if (changed) setLogRound((n) => n + 1); }} />}
    </SettingsPage>
  );
}

function Delegates({ data, onPick, onChanged, onLog }: { data: SettingDelegates; onPick(): void; onChanged(): Promise<void>; onLog(agentId: string): void }) {
  const t = useT();
  const locale = useLocale();
  const nameOf = useAccountName();
  const accounts = useActiveStore((s) => s.accounts);
  const myId = useActiveStore((s) => s.me?.id);
  const [stats, setStats] = useState<Record<string, SettingChangeStat> | null>(null);
  const [revoking, setRevoking] = useState<SettingDelegate | null>(null);
  const [done, setDone] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    // 못 읽으면 횟수만 비운다 — 「없다」고 적지 않는다.
    getController().settingChanges().then((p) => { if (alive) setStats(p.agents); }, () => undefined);
    return () => { alive = false; };
  }, []);
  const rows = data.delegates;
  return (
    <section className="mb-6">
      <h3 className="mb-2 text-body font-semibold text-fg">{t('settingChanges.who.title')}{rows.length > 0 && <span className="font-normal text-fg-muted"> {rows.length}</span>}</h3>
      {rows.length === 0
        ? (
          <EmptyBox testId="setting-delegates-empty" title={t('settingChanges.who.empty')} note={t('settingChanges.who.emptyNote')}>
            {data.enabled && <Button testId="setting-pick-open" variant="solid" onClick={onPick}>{t('settingChanges.pick.open')}</Button>}
          </EmptyBox>
        )
        : (
          <div className="divide-y divide-border rounded-card border border-border bg-surface-raised">
            {rows.map((d) => {
              const stat = stats?.[d.agentId];
              const handle = accounts[d.agentId]?.handle;
              return (
                <SettingRow key={d.agentId} testId={`setting-delegate-${d.agentId}`}
                  lead={<Identity account={accounts[d.agentId]} className="h-8 w-8" variant="avatar" />}
                  label={<>{nameOf(d.agentId)}{handle && <span className="font-normal text-fg-muted"> @{handle}</span>}</>}
                  note={<>
                    {t('settingChanges.who.given', { who: nameOf(d.grantedBy), date: dateText(d.grantedAt, locale) })}
                    {!d.live && <><br /><span className="text-fg">! {t('settingChanges.who.notLive')}</span></>}
                    {/* 횟수는 내가 맡긴 것만 안다. */}
                    {stats && d.grantedBy === myId && <><br />{stat
                      ? t('settingChanges.who.stat', { count: stat.last7Days, when: stampLabel(stat.lastAt, locale) })
                      : t('settingChanges.who.noStat')}</>}
                  </>}>
                  <RowActions>
                    {d.grantedBy === myId && <Button ariaLabel={`${t('settingChanges.tab.log')}: ${nameOf(d.agentId)}`} onClick={() => onLog(d.agentId)}>{t('settingChanges.tab.log')}</Button>}
                    <Button testId={`setting-revoke-${d.agentId}`} ariaLabel={`${t('settingChanges.revoke.button')}: ${nameOf(d.agentId)}`} onClick={() => { setDone(null); setRevoking(d); }}>{t('settingChanges.revoke.button')}</Button>
                  </RowActions>
                </SettingRow>
              );
            })}
          </div>
        )}
      {done && <RowNote ok className="mt-2">✓ {done}</RowNote>}
      {revoking && (
        <RevokeDialog name={nameOf(revoking.agentId)} agentId={revoking.agentId} total={revoking.grantedBy === myId ? stats?.[revoking.agentId]?.total : undefined}
          onClose={() => setRevoking(null)}
          onDone={() => { setDone(t('settingChanges.revoke.done', { name: nameOf(revoking.agentId) })); setRevoking(null); void onChanged(); }} />
      )}
    </section>
  );
}

function RevokeDialog({ name, agentId, total, onClose, onDone }: { name: string; agentId: string; total?: number; onClose(): void; onDone(): void }) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const go = async () => {
    setBusy(true);
    setError(null);
    try {
      await getController().revokeSettingDelegate(agentId);
      onDone();
    } catch (e) {
      setError(errorText(e, t, t('settingChanges.revoke.failed')));
      setBusy(false);
    }
  };
  return (
    <Dialog testId="setting-revoke-dialog" narrow busy={busy} title={t('settingChanges.revoke.title', { name })} onClose={onClose} actions={<>
      <Button disabled={busy} onClick={onClose}>{t('skills.confirm.cancel')}</Button>
      <Button testId="setting-revoke-confirm" variant="solid" disabled={busy} ariaBusy={busy} onClick={() => void go()}>✕ {t('settingChanges.revoke.button')}</Button>
    </>}>
      <Points items={[
        t('settingChanges.revoke.now'),
        t('settingChanges.revoke.cards'),
        total !== undefined && total > 0 && t('settingChanges.revoke.kept', { count: total }),
      ]} />
      {error && <RowNote className="mt-2">✕ {error}</RowNote>}
    </Dialog>
  );
}

function PickDialog({ taken, onClose, onChanged }: { taken: SettingDelegate[]; onClose(): void; onChanged(): Promise<void> }) {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  const myId = useActiveStore((s) => s.me?.id);
  const [find, setFind] = useState('');
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const mine = Object.values(accounts)
    .filter((a) => a.kind === 'agent' && a.ownerAccountId === myId && !a.deleted && !a.disabled && !taken.some((d) => d.live && d.agentId === a.id))
    .sort((a, b) => (a.displayName || a.handle).localeCompare(b.displayName || b.handle));
  const q = find.trim().toLowerCase();
  const shown = mine.filter((a) => !q || a.handle.toLowerCase().includes(q) || a.displayName.toLowerCase().includes(q));
  const toggle = (id: string) => setPicked((prev) => { const next = new Set(prev); if (!next.delete(id)) next.add(id); return next; });
  const go = async () => {
    setBusy(true);
    setError(null);
    const left = new Set(picked);
    try {
      for (const id of picked) {
        await getController().giveSettingDelegate(id);
        left.delete(id);
      }
      onClose();
    } catch (e) {
      // 앞에서 맡긴 것은 맡겨졌다 — 남은 것만 고른 채로 둔다.
      setPicked(left);
      setError(errorText(e, t, t('settingChanges.pick.failed')));
      setBusy(false);
    }
    if (left.size < picked.size) void onChanged();
  };
  return (
    <Dialog testId="setting-pick-dialog" busy={busy} title={t('settingChanges.pick.title')} onClose={onClose} actions={<>
      <Button disabled={busy} onClick={onClose}>{t('skills.confirm.cancel')}</Button>
      <Button testId="setting-pick-confirm" variant="solid" disabled={busy || picked.size === 0} ariaBusy={busy} onClick={() => void go()}>
        {picked.size === 0 ? t('settingChanges.pick.none') : t('settingChanges.pick.confirm', { count: picked.size })}
      </Button>
    </>}>
      {mine.length === 0
        ? <p className="text-fg-muted">{t('settingChanges.pick.noAgents')}</p>
        : (
          <>
            <input type="search" value={find} disabled={busy} aria-label={t('settingChanges.pick.find')} placeholder={t('settingChanges.pick.find')}
              className="w-full rounded-row border border-border-strong bg-field px-3 py-2 text-body text-fg" onChange={(e) => setFind(e.target.value)} />
            <div className="mt-2.5 max-h-64 divide-y divide-border overflow-y-auto rounded-row border border-border">
              {shown.map((a) => (
                <label key={a.id} className={`flex cursor-pointer items-center gap-3 px-3 py-2 ${picked.has(a.id) ? 'bg-state-active-surface' : ''}`}>
                  <input type="checkbox" className="app-check" checked={picked.has(a.id)} disabled={busy} onChange={() => toggle(a.id)} />
                  <Identity account={a} className="h-8 w-8" variant="avatar" />
                  <span className="min-w-0"><b className="font-medium text-fg">{a.displayName || a.handle}</b> <span className="text-meta text-fg-muted">@{a.handle}</span></span>
                </label>
              ))}
              {shown.length === 0 && <p className="px-3 py-2 text-fg-muted">{t('settingChanges.pick.noMatch')}</p>}
            </div>
          </>
        )}
      <p className="mt-3 text-fg"><Emphasis text={t('settingChanges.pick.scope')} part={t('settingChanges.pick.scopeStrong')} /></p>
      <p className="mt-1 text-meta text-fg-muted">{t('settingChanges.pick.asks')}</p>
      {error && <RowNote className="mt-2">✕ {error}</RowNote>}
    </Dialog>
  );
}

const RULES: { mark: string; title: MessageKey; tone: string; items: MessageKey[] }[] = [
  { mark: '✓', title: 'settingChanges.rules.now', tone: 'border-link bg-state-active-surface', items: ['settingChanges.rules.now1', 'settingChanges.rules.now2', 'settingChanges.rules.now3'] },
  { mark: '▲', title: 'settingChanges.rules.ask', tone: 'border-dashed border-warning bg-warning-surface', items: ['settingChanges.rules.ask1', 'settingChanges.rules.ask2', 'settingChanges.rules.ask3', 'settingChanges.rules.ask4'] },
  { mark: '✗', title: 'settingChanges.rules.human', tone: 'border-fg-muted bg-surface-sunken', items: ['settingChanges.rules.human1', 'settingChanges.rules.human2', 'settingChanges.rules.human3'] },
];

function Rules() {
  const t = useT();
  return (
    <section className="mb-6">
      <h3 className="mb-2 text-body font-semibold text-fg">{t('settingChanges.rules.title')}</h3>
      <div className="grid gap-2.5 @min-[760px]/settings:grid-cols-3">
        {RULES.map((r) => (
          <div key={r.title} className={`break-keep rounded-card border-[1.5px] px-3.5 py-3 ${r.tone}`}>
            <div className="font-semibold text-fg"><span aria-hidden className="mr-1.5">{r.mark}</span>{t(r.title)}</div>
            <ul className="mt-1.5 space-y-1 text-meta text-fg">{r.items.map((k) => <li key={k} className="flex gap-1.5"><span aria-hidden className="text-fg-muted">·</span>{t(k)}</li>)}</ul>
          </div>
        ))}
      </div>
      <p className="mt-2 break-keep px-0.5 text-meta text-fg-muted"><Emphasis text={t('settingChanges.rules.note')} part={t('settingChanges.rules.noteStrong')} /></p>
    </section>
  );
}
