import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import type { SettingChangeKind, SettingChangePage, SettingChangeRow, SettingRevertField, SettingRevertPreview } from '../../lib/api';
import { ApiError } from '../../lib/api';
import { errorText } from '../../lib/errorText';
import { dayLabel, localDayKey, stampLabel, timeLabel } from '../../lib/day';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey, Translate } from '../../i18n';
import { Value } from '../SettingAskCard';
import { Button } from './primitives';
import { EmptyBox, LoadError, Mark, RowNote, Skeleton, Tag } from './rows';
import { Dialog, FromTo, KIND_KEY, LineDiff, Notice, Points, diffCount, fieldLabel, isOpen, isText, useAccountName } from './settingChangeParts';
import type { SectionId } from './sections';

/** 변경 기록 — 내가 맡긴 변경만 온다. 값은 서버가 가린 그대로 보이고 이 화면 밖에 두지 않는다. */

const KINDS: SettingChangeKind[] = ['agent', 'automation', 'skill'];
const isMade = (c: SettingChangeRow) => c.action.endsWith('.created');
const isGone = (c: SettingChangeRow) => c.action.endsWith('.deleted');

export function SettingChangeLog({ batchId, agentId, onShowAll, onCanWithhold, onOpenSection, onOpenAgent, onOpenThread }: {
  batchId?: string; agentId?: string;
  /** 묶음만 보던 것을 푼다 — 탭을 오가도 풀린 채여야 해서 위에서 쥔다. */
  onShowAll(): void;
  onCanWithhold(can: boolean): void;
  onOpenSection(section: SectionId): void; onOpenAgent(id: string): void;
  onOpenThread(channelId: string, rootId: string): void;
}) {
  const t = useT();
  const locale = useLocale();
  const nameOf = useAccountName();
  const [kind, setKind] = useState<SettingChangeKind | null>(null);
  const [by, setBy] = useState(agentId ?? '');
  const [page, setPage] = useState<SettingChangePage | 'error' | null>(null);
  const [more, setMore] = useState<'idle' | 'loading' | 'failed'>('idle');
  const [undoing, setUndoing] = useState<SettingChangeRow | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const seq = useRef(0);
  const report = useRef(onCanWithhold);
  report.current = onCanWithhold;

  const query = useCallback((before?: string) => getController().settingChanges({
    ...(before ? { before } : {}), ...(batchId ? { batchId } : { ...(kind ? { kind } : {}), ...(by ? { agentId: by } : {}) }),
  }), [batchId, kind, by]);
  const reload = useCallback(async () => {
    const mine = (seq.current += 1);
    setMore('idle');
    try {
      const next = await query();
      if (mine !== seq.current) return;
      setPage(next);
      report.current(next.canWithhold);
    } catch {
      if (mine === seq.current) setPage('error');
    }
  }, [query]);
  useEffect(() => { void reload(); }, [reload]);
  useEffect(() => () => { seq.current += 1; report.current(false); }, []);

  const readMore = async (before: string) => {
    const mine = seq.current;
    setMore('loading');
    try {
      const next = await query(before);
      if (mine !== seq.current) return;
      setPage((prev) => (prev && prev !== 'error' ? { ...next, changes: [...prev.changes, ...next.changes] } : next));
      setMore('idle');
    } catch {
      if (mine === seq.current) setMore('failed');
    }
  };

  if (page === null) return <Skeleton label={t('settingChanges.loading')} />;
  if (page === 'error') return <LoadError testId="setting-log-failed" title={t('settingChanges.log.loadFailed')} onRetry={() => { setPage(null); void reload(); }} />;

  const total = KINDS.reduce((n, k) => n + (page.counts[k] ?? 0), 0);
  const days: { key: string; at: string; rows: SettingChangeRow[] }[] = [];
  for (const c of page.changes) {
    const key = localDayKey(c.createdAt);
    const last = days.at(-1);
    if (last?.key === key) last.rows.push(c);
    else days.push({ key, at: c.createdAt, rows: [c] });
  }
  const chip = (k: SettingChangeKind | null, text: string) => (
    <button key={k ?? 'all'} type="button" aria-pressed={kind === k} data-testid={`setting-log-filter-${k ?? 'all'}`} onClick={() => setKind(k)}
      className={`rounded-row border px-3 py-1.5 text-fg ${kind === k ? 'border-state-active bg-state-active-surface font-semibold' : 'border-border bg-surface-raised hover:bg-surface-hover'}`}>
      {kind === k && <span aria-hidden className="text-state-active">✓ </span>}{text}
    </button>
  );
  return (
    <>
      {batchId
        ? (
          <div data-testid="setting-log-batch" className="mb-4 flex flex-wrap items-center gap-2 text-fg">
            <span>{t('settingChanges.log.batch')}</span><Button onClick={onShowAll}>{t('settingChanges.log.showAll')}</Button>
          </div>
        )
        : (
          <div className="mb-4 flex flex-wrap items-center gap-2">
            {chip(null, `${t('skills.filter.all')} ${total}`)}
            {KINDS.map((k) => chip(k, `${t(KIND_KEY[k])} ${page.counts[k] ?? 0}`))}
            <select data-testid="setting-log-by" aria-label={t('settingChanges.log.by')} value={by} onChange={(e) => setBy(e.target.value)}
              className="app-select ml-auto max-w-full rounded-row border border-border bg-surface px-2.5 py-1.5 text-body text-fg max-md:ml-0">
              <option value="">{t('settingChanges.log.byAll')}</option>
              {[...new Set([...Object.keys(page.agents), ...(by ? [by] : [])])].map((id) => <option key={id} value={id}>{t('settingChanges.log.byOne', { name: nameOf(id) })}</option>)}
            </select>
          </div>
        )}
      {done && <RowNote ok className="mb-4" testId="setting-log-done">✓ {done}</RowNote>}
      {page.changes.length === 0 && (
        <EmptyBox testId="setting-log-empty"
          title={t(batchId ? 'settingChanges.log.batchEmpty' : total > 0 ? 'settingChanges.log.noMatch' : 'settingChanges.log.empty')}
          note={t(batchId ? 'settingChanges.log.batchEmptyNote' : total > 0 ? 'settingChanges.log.noMatchNote' : 'settingChanges.log.emptyNote')} />
      )}
      {days.map((d) => (
        <section key={d.key} className="mb-6">
          <h3 className="mb-2 text-body font-semibold text-fg">{dayLabel(d.at, locale)}</h3>
          <ul className="divide-y divide-border rounded-card border border-border bg-surface-raised">
            {d.rows.map((c) => (
              <Row key={c.id} c={c} undo={page.changes.find((r) => r.id === c.revertedBy)} onUndo={() => { setDone(null); setUndoing(c); }}
                onOpenThread={onOpenThread} onOpenTarget={() => (c.kind === 'agent' ? onOpenAgent(c.targetId) : onOpenSection(c.kind === 'skill' ? 'skills' : 'automations'))} />
            ))}
          </ul>
        </section>
      ))}
      {page.next && (
        <div className="mb-6 text-center">
          <Button testId="setting-log-more" disabled={more === 'loading'} onClick={() => void readMore(page.next!)}>{t(more === 'loading' ? 'settingChanges.loading' : 'settingChanges.log.more')}</Button>
          {more === 'failed' && <RowNote className="mt-1.5">✕ {t('settingChanges.log.moreFailed')}</RowNote>}
        </div>
      )}
      {undoing && (
        <UndoDialog c={undoing} name={targetName(undoing, nameOf, t)} onClose={(stale) => { setUndoing(null); if (stale) void reload(); }}
          onDone={(paused) => {
            setUndoing(null);
            setDone(paused > 0 ? t('settingChanges.undo.donePaused', { count: paused }) : t('settingChanges.undo.done'));
            void reload();
          }} />
      )}
    </>
  );
}

function targetName(c: SettingChangeRow, nameOf: (id: string | null) => string, t: Translate): string {
  if (c.targetName === null) return c.kind === 'skill' ? c.targetId : t('settingChanges.log.gone');
  return c.kind === 'agent' && nameOf(c.targetId) !== t('common.someone') ? nameOf(c.targetId) : c.targetName;
}

function Row({ c, undo, onUndo, onOpenThread, onOpenTarget }: {
  c: SettingChangeRow; undo?: SettingChangeRow; onUndo(): void; onOpenThread(channelId: string, rootId: string): void; onOpenTarget(): void;
}) {
  const t = useT();
  const locale = useLocale();
  const nameOf = useAccountName();
  const channel = useActiveStore((s) => s.channels.find((x) => x.id === c.channelId));
  const [open, setOpen] = useState(false);
  const plain = !isMade(c) && !isGone(c);
  const fields = Object.entries(c.fields).filter(([k]) => k !== 'deleted' && k !== 'approved');
  const hidden = fields.filter(([, f]) => !isOpen(f));
  const texts = fields.filter(([k, f]) => isOpen(f) && isText(k, f.before, f.after));
  const what = isMade(c) ? t('settingChanges.log.made') : isGone(c) ? t('settingChanges.log.deleted') : fields.map(([k, f]) => {
    const label = fieldLabel(k, c.kind, t);
    return isOpen(f) && isText(k, f.before, f.after) ? `${label} ${diffCount(f.before, f.after, t)}` : label;
  }).join(' · ');
  const name = targetName(c, nameOf, t);
  const canUndo = plain && fields.some(([, f]) => isOpen(f)) && c.targetName !== null;
  // 여러 칸 가운데 일부만 되돌렸을 수 있다 — 남은 칸이 없다고 확실할 때만 버튼을 뺀다.
  const left = c.revertedBy !== null && fields.length > 1 && !(undo && fields.every(([k]) => k in undo.fields));
  let end: ReactNode;
  if (isMade(c)) {
    end = c.targetName === null ? null : <><Button onClick={onOpenTarget}>{t('settingChanges.log.openTarget')}</Button><div className="mt-1 text-meta text-fg-muted">{t('settingChanges.log.madeNote')}</div></>;
  } else if (!canUndo) {
    const who = hidden.map(([, f]) => f.by).find((x) => typeof x === 'string');
    end = <NoUndo>{t(isGone(c) ? (c.kind === 'agent' ? 'settingChanges.log.deletedAgent' : 'settingChanges.log.deletedNote') : c.targetName === null ? 'settingChanges.log.goneNote'
      : who ? 'settingChanges.log.hiddenBy' : 'settingChanges.log.hiddenNote', { who: nameOf(who) })}</NoUndo>;
  } else {
    end = (
      <>
        {c.revertedBy !== null && (
          <div className="text-meta text-fg-muted"><span className="font-semibold text-fg">↩ {t('settingChanges.log.undone')}</span>
            {undo && <><br />{nameOf(undo.decidedBy)} · {stampLabel(undo.createdAt, locale)}</>}</div>
        )}
        {(c.revertedBy === null || left) && <Button testId={`setting-undo-${c.id}`} ariaLabel={`${t('settingChanges.undo.button')}: ${name} ${what}`} onClick={onUndo}>↩ {t('settingChanges.undo.button')}</Button>}
      </>
    );
  }
  return (
    <li data-testid={`setting-change-${c.id}`} className="grid grid-cols-[minmax(0,1fr)_auto] items-start gap-x-4 gap-y-2 px-3.5 py-3 @min-[760px]/settings:grid-cols-[5.5rem_minmax(0,1fr)_9rem_9.5rem]">
      <time dateTime={c.createdAt} title={stampLabel(c.createdAt, locale)} className="text-meta text-fg-muted @max-[760px]/settings:col-span-2 @min-[760px]/settings:pt-0.5">{timeLabel(c.createdAt, locale)}</time>
      <div className="min-w-0 break-keep [overflow-wrap:anywhere] @max-[760px]/settings:col-span-2">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1"><span className="font-semibold text-fg">{name}</span><span className="text-fg">{what}</span><Tag>{t(KIND_KEY[c.kind])}</Tag></div>
        {plain && fields.map(([k, f]) => (
          !isOpen(f) ? <div key={k} className="mt-0.5 text-fg-muted">{fields.length > 1 && `${fieldLabel(k, c.kind, t)}: `}{t('settingChanges.log.hidden')}</div>
            : isText(k, f.before, f.after) ? null
              : <div key={k} className="mt-0.5">{fields.length > 1 && <span className="text-meta text-fg-muted">{fieldLabel(k, c.kind, t)}</span>}<FromTo name={k} before={f.before} after={f.after} /></div>
        ))}
        <div className="mt-0.5 text-meta text-fg-muted">
          {c.how === 'reverted' ? t('settingChanges.log.revertedBy', { who: nameOf(c.decidedBy) }) : t('settingChanges.log.changedBy', { who: nameOf(c.agentId) })}
          {c.channelId && c.threadRootId && <>{' · '}<button type="button" className="text-link underline underline-offset-2" onClick={() => onOpenThread(c.channelId!, c.threadRootId!)}>
            {channel?.name ? t('settingChanges.log.threadIn', { channel: channel.name }) : t('settingChanges.log.thread')}</button></>}
        </div>
        {texts.length > 0 && (
          <button type="button" aria-expanded={open} data-testid={`setting-change-lines-${c.id}`} className="mt-1 text-meta text-link underline underline-offset-2" onClick={() => setOpen(!open)}>
            {t(open ? 'settingChanges.log.foldLines' : isMade(c) ? 'settingChanges.log.showBody' : 'settingChanges.log.showLines')}</button>
        )}
        {open && texts.map(([k, f]) => <div key={k} className="mt-2">{texts.length > 1 && <div className="text-meta text-fg-muted">{fieldLabel(k, c.kind, t)}</div>}<LineDiff before={f.before} after={f.after} label={fieldLabel(k, c.kind, t)} /></div>)}
      </div>
      <div className="text-meta @max-[760px]/settings:self-center">
        {c.how === 'direct' ? <Mark kind="ok">{t('settingChanges.log.direct')}</Mark>
          : c.how === 'approved' ? <span className="inline-flex items-center gap-1.5 font-medium text-warning"><span aria-hidden>▲</span>{t('settingChanges.log.approved', { who: nameOf(c.decidedBy) })}</span>
            : <span className="text-fg"><span aria-hidden>↩ </span>{t('settingChanges.log.isUndo')}</span>}
      </div>
      <div className="space-y-1 text-right">{end}</div>
    </li>
  );
}

const NoUndo = ({ children }: { children: ReactNode }) => {
  const t = useT();
  return <div className="break-keep text-meta text-fg-muted"><span className="font-semibold text-fg">✗ {t('settingChanges.log.noUndo')}</span><br />{children}</div>;
};

// ───────────────────────── 되돌리기 ─────────────────────────

const REFUSED: Partial<Record<string, MessageKey>> = {
  not_found: 'settingChanges.undo.gone', forbidden: 'settingChanges.undo.forbidden', not_revertible: 'settingChanges.undo.notRevertible',
  no_change: 'settingChanges.undo.noChange', handle_taken: 'settingChanges.undo.handleTaken', channel_not_open: 'settingChanges.undo.channel',
  secret_in_value: 'settingChanges.undo.secret', key_needs_person: 'settingChanges.undo.pool', line_not_allowed: 'settingChanges.undo.pool',
  not_approved: 'settingChanges.undo.notApproved', skill_change_unavailable: 'settingChanges.undo.skillOff',
};
const refusedText = (e: unknown, t: Translate): string => {
  const key = e instanceof ApiError ? REFUSED[e.code] : undefined;
  return key ? t(key) : errorText(e, t, t('settingChanges.undo.failed'));
};

/**
 * 한 건 되돌리기. 그 뒤 그대로인 칸은 옛 값으로 돌아가게 골라 두고, **또 바뀐 칸은 아무것도 고르지 않은 채** 묻는다 — 남의 새 값을
 * 모르고 덮지 않게. 보낸 뒤에라도 값이 바뀌었으면 서버가 멈추고, 다시 읽어 처음부터 고르게 한다.
 */
function UndoDialog({ c, name, onClose, onDone }: { c: SettingChangeRow; name: string; onClose(stale: boolean): void; onDone(paused: number): void }) {
  const t = useT();
  const locale = useLocale();
  const nameOf = useAccountName();
  const [view, setView] = useState<SettingRevertPreview | null>(null);
  const [pick, setPick] = useState<Record<string, 'before' | 'now'>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [stale, setStale] = useState(false);
  const load = useCallback(async () => {
    setView(null);
    try {
      const v = await getController().previewSettingRevert(c.id);
      setPick(Object.fromEntries(Object.entries(v.fields).filter(([, f]) => f.state === 'same').map(([k]) => [k, 'before' as const])));
      setView(v);
    } catch (e) {
      setError(refusedText(e, t));
    }
  }, [c.id, t]);
  const started = useRef(false);
  useEffect(() => { if (!started.current) { started.current = true; void load(); } }, [load]);

  const fields = Object.entries(view?.fields ?? {});
  const open = fields.filter(([, f]) => f.state === 'same' || f.state === 'changed');
  const moved = open.some(([, f]) => f.state === 'changed');
  const chosen = open.filter(([k]) => pick[k] === 'before').map(([k]) => k);
  const settled = view !== null && open.length > 0 && open.every(([k]) => pick[k] !== undefined);
  const ready = settled && chosen.length > 0;
  // 모두 지금 값으로 두기로 했으면 보낼 것이 없다 — 닫기만 한다.
  const keep = settled && chosen.length === 0;
  const labels = open.map(([k]) => fieldLabel(k, c.kind, t)).join(', ');
  const who = c.how === 'reverted' ? nameOf(c.decidedBy) : nameOf(c.agentId);
  const go = async () => {
    if (!view || !ready) return;
    setBusy(true);
    setError(null);
    try {
      const r = await getController().applySettingRevert(c.id, chosen, view.digest);
      onDone(r.pausedNow);
      return;
    } catch (e) {
      if (e instanceof ApiError && e.code === 'settings_changed') {
        setStale(true);
        setError(t('settingChanges.undo.changedAgain'));
        await load();
      } else setError(refusedText(e, t));
    }
    setBusy(false);
  };
  const body = view?.fields.body;
  const takes = chosen.includes('body') && body?.state !== 'withheld';
  // 지금 값이 가려졌으면 바뀐 줄을 견줄 수 없어 서버의 표시와 관계없이 전부를 보인다.
  const speaks = takes && c.kind === 'automation' && (view?.speaksAsOwner === true || body?.nowWithheld === true);
  // 켜짐만 되돌리면 본문은 지금 것이다.
  const onAsIs = c.kind !== 'agent' && chosen.includes('enabled') && view?.fields.enabled?.before === true && !chosen.includes('body');
  const trigger = view?.fields.trigger;
  const kindOf = (v: unknown) => (v as { kind?: unknown } | null | undefined)?.kind;
  const lostKey = chosen.includes('trigger') && kindOf(trigger?.before) === 'webhook';
  return (
    <Dialog testId="setting-undo-dialog" busy={busy} onClose={() => onClose(stale)}
      title={labels ? t(moved ? 'settingChanges.undo.titleChoose' : 'settingChanges.undo.title', { name, field: labels }) : t('settingChanges.undo.titlePlain', { name })}
      actions={<>
        <Button disabled={busy} onClick={() => onClose(stale)}>{t(view && open.length === 0 ? 'settingChanges.close' : 'skills.confirm.cancel')}</Button>
        {!(view && open.length === 0) && (
          <Button testId="setting-undo-confirm" variant="solid" disabled={busy || !settled} ariaBusy={busy} onClick={() => (keep ? onClose(stale) : void go())}>
            {keep ? t('settingChanges.undo.confirmKeep') : moved ? t('settingChanges.undo.confirmChoose') : <>↩ {t('settingChanges.undo.button')}</>}
          </Button>
        )}
      </>}>
      {!view && !error && <Skeleton label={t('settingChanges.loading')} rows={2} />}
      {error && <RowNote testId="setting-undo-error" className="mb-2">✕ {error}</RowNote>}
      {!view && error && !busy && <Button onClick={() => { setError(null); void load(); }}>{t('common.retry')}</Button>}
      {view && (
        <>
          {open.length === 0 && <p className="text-fg">{t('settingChanges.undo.nothing')}</p>}
          {open.length > 0 && <p className="mb-2 text-fg">{moved ? t('settingChanges.undo.moved', { who }) : t('settingChanges.undo.only', { who, when: stampLabel(c.createdAt, locale) })}</p>}
          <div className="space-y-3">
            {/* 안내는 그 칸에 붙인다 — 본문이 길면 창 끝의 안내를 못 보고 누른다. */}
            {fields.map(([k, f]) => (
              <div key={k} data-testid={speaks && k === 'body' ? 'setting-undo-speaks' : undefined}>
                {speaks && k === 'body' && <div className="mb-2"><Notice>{t('settingChanges.undo.speaks')}</Notice></div>}
                <UndoField name={k} f={f} c={c} who={who} single={fields.length === 1} pick={pick[k]} disabled={busy}
                  onPick={(v) => setPick((prev) => ({ ...prev, [k]: v }))} />
                {speaks && k === 'body' && (
                  <pre tabIndex={0} aria-label={t('settingAsk.field.body')} className="mt-1.5 max-h-60 overflow-y-auto whitespace-pre-wrap rounded-row border border-border bg-surface-sunken px-2 py-1.5 font-mono text-meta text-fg [overflow-wrap:anywhere]">{typeof body?.before === 'string' ? body.before : ''}</pre>
                )}
                {onAsIs && k === 'enabled' && <Notice testId="setting-undo-on">{t(c.kind === 'skill' ? 'settingChanges.undo.onSkill' : 'settingChanges.undo.onAutomation')}</Notice>}
              </div>
            ))}
          </div>
          {takes && view.confirmsSkill !== undefined && <Notice testId="setting-undo-skill">{t(view.confirmsSkill ? 'settingChanges.undo.skillConfirmed' : 'settingChanges.undo.skillUnconfirmed')}</Notice>}
          {(chosen.includes('instructions') || (view.pausedGrants ?? 0) > 0 || lostKey) && (
            <div className="mt-3 text-meta" data-testid="setting-undo-stays">
              <p className="text-body font-semibold text-fg">{t('settingChanges.undo.stays')}</p>
              <Points mark="✗" items={[
                chosen.includes('instructions') && t('settingChanges.undo.staysWork'),
                (view.pausedGrants ?? 0) > 0 && t('settingChanges.undo.staysGrants', { count: view.pausedGrants! }),
                lostKey && t('settingChanges.undo.staysKey'),
              ]} />
            </div>
          )}
        </>
      )}
    </Dialog>
  );
}

function UndoField({ name, f, c, who, single, pick, disabled, onPick }: {
  name: string; f: SettingRevertField; c: SettingChangeRow; who: string; single: boolean; pick?: 'before' | 'now'; disabled: boolean; onPick(v: 'before' | 'now'): void;
}) {
  const t = useT();
  const locale = useLocale();
  const nameOf = useAccountName();
  const label = fieldLabel(name, c.kind, t);
  const head = !single && <div className="mb-1 font-medium text-fg">{label}</div>;
  if (f.state === 'withheld' || f.state === 'reverted') {
    return <div data-testid={`setting-undo-field-${name}`}>{head}<p className="text-meta text-fg-muted">{t(f.state === 'withheld' ? 'settingChanges.undo.isHidden' : 'settingChanges.undo.isBack')}</p></div>;
  }
  const text = isText(name, f.before, f.after, f.now);
  if (f.state === 'same') {
    return (
      <div data-testid={`setting-undo-field-${name}`}>
        {!single && (
          <label className="mb-1 flex items-center gap-2 font-medium text-fg">
            <input type="checkbox" className="app-check" checked={pick === 'before'} disabled={disabled} onChange={(e) => onPick(e.target.checked ? 'before' : 'now')} />{label}
          </label>
        )}
        {text ? <LineDiff before={f.after} after={f.before} label={label} /> : <FromTo name={name} before={f.after} after={f.before} />}
      </div>
    );
  }
  // 지금 값을 서버가 가렸으면 줄을 견줄 수 없다 — 옛 글 전부를 보인다.
  const against = (v: unknown) => (text ? <LineDiff before={f.nowWithheld ? '' : f.now} after={v} label={label} /> : <b className="font-semibold"><Value v={v} name={name} /></b>);
  const by = f.nowBy ? `${nameOf(f.nowBy.how === 'direct' ? f.nowBy.agentId : f.nowBy.decidedBy ?? f.nowBy.agentId)} · ${stampLabel(f.nowBy.createdAt, locale)}` : t('settingChanges.undo.nowUnknown');
  const radio = (v: 'before' | 'now', title: string, note: string, value: ReactNode) => (
    <label className={`block cursor-pointer rounded-row border-2 px-3 py-2.5 ${pick === v ? 'border-link bg-state-active-surface' : 'border-border'}`}>
      <span className="flex flex-wrap items-center gap-x-2">
        <input type="radio" name={`setting-undo-${name}`} checked={pick === v} disabled={disabled} data-testid={`setting-undo-${name}-${v}`} onChange={() => onPick(v)} />
        <b className="text-fg">{title}</b><span className="text-meta text-fg-muted">{note}</span>
      </span>
      <div className="mt-1.5 pl-6 text-fg">{value}</div>
    </label>
  );
  return (
    <div data-testid={`setting-undo-field-${name}`} role="radiogroup" aria-label={label}>
      {head}
      {text && !f.nowWithheld && <p className="mb-1.5 text-meta text-fg-muted">{t('settingChanges.undo.versusNow')}</p>}
      <div className="space-y-2">
        {radio('before', t('settingChanges.undo.before'), t('settingChanges.undo.beforeNote', { who }), against(f.before))}
        {/* 그때 값으로 돌리는 길은 없다 — 견줘 보라고 보인다. */}
        <div className="rounded-row border border-dashed border-border px-3 py-2.5">
          <b className="text-fg">{t('settingChanges.undo.then')}</b> <span className="text-meta text-fg-muted">{who} · {stampLabel(c.createdAt, locale)}</span>
          <div className="mt-1.5 text-fg">{against(f.after)}</div>
        </div>
        {radio('now', t('settingChanges.undo.now'), `${by} · ${t('settingChanges.undo.keep')}`,
          f.nowWithheld ? <span className="text-fg-muted">{t('settingChanges.log.hidden')}</span> : text ? null : against(f.now))}
      </div>
    </div>
  );
}
