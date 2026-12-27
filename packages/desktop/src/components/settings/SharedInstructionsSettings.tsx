import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ApiError } from '../../lib/api';
import { stampLabel } from '../../lib/day';
import {
  canSwitchReceive, changedLines, cleanBody, conflictOf, receivesAfterSave,
  type SharedInstructionsView, type SharedPreview, type SharedReceiver, type SharedRevision, type SharedRevisionRow,
} from '../../lib/sharedInstructions';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { useLocale, useT } from '../../i18n/useT';
import { ConfirmDialog } from '../ConfirmDialog';
import { Overlay } from '../Overlay';
import { setLeaveGuard } from './pendingEdits';
import { Button, SettingsColumns, SettingsHeader, SettingsWrap, Switch } from './primitives';
import { ChangedLines, FullText, GrantImpact, Notice, SharedText } from './sharedInstructionsParts';

/** 판 기록에서 한 번에 부르는 줄 수. */
const PAGE = 5;
/** 번역문에서 굵게 할 수가 설 자리. */
const MARK = '\u0001';

type Dialog =
  | { kind: 'save'; body: string; preview: SharedPreview; stale: boolean }
  | { kind: 'revert'; target: SharedRevision; preview: SharedPreview; stale: boolean }
  | { kind: 'view'; target: SharedRevision }
  | { kind: 'compare' }
  | { kind: 'pick' }
  | { kind: 'leave'; go: () => void };

/**
 * 공통 지시문(설정 › 에이전트). 여러 에이전트가 함께 받는 글 하나를 고치고, 판을 보고 되돌리고, 받는 에이전트를 고른다.
 *
 * - **확인 없이 저장하지 않는다.** 서버의 미리보기(`token`)가 있어야 저장되고, 그 창이 바뀐 줄·받는 수·멈출 비밀 허락을 보인다.
 * - **쓰던 글을 잃지 않는다.** 그 사이 다른 사람이 저장했으면(409) 초안은 두고 새 판과 견줘 보게 한다.
 * - 서버가 이 API 를 모르거나(404) 아직 켜지 않았으면(`writable: false`) 읽기 화면으로 물러난다.
 */
export function SharedInstructionsSettings() {
  const t = useT();
  const locale = useLocale();
  const me = useActiveStore((s) => s.me);
  const [view, setView] = useState<SharedInstructionsView | 'unsupported' | 'error' | null>(null);
  /** 초안이 갈라져 나온 판. 다른 사람이 저장해도 내가 고르기 전에는 바뀌지 않는다. */
  const [base, setBase] = useState<SharedRevision | null>(null);
  const [draft, setDraft] = useState('');
  const [theirs, setTheirs] = useState<SharedRevision | null>(null);
  const [receivers, setReceivers] = useState<SharedReceiver[] | null>(null);
  const [rows, setRows] = useState<SharedRevisionRow[]>([]);
  const [nextBefore, setNextBefore] = useState<number | null>(null);
  const [bodies, setBodies] = useState<Record<number, string>>({});
  const [saved, setSaved] = useState<{ revision: number; receivers: number; previous: number } | null>(null);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const dirty = base !== null && cleanBody(draft) !== base.body;
  const latest = useRef({ dirty, base });
  latest.current = { dirty, base };

  const showHistory = useCallback(async (before?: number) => {
    const c = getController();
    const page = await c.sharedInstructionsRevisions(PAGE, before);
    setRows((prev) => (before === undefined ? page.revisions : [...prev, ...page.revisions]));
    setNextBefore(page.nextBefore);
    // 목록에는 본문이 없다 — 줄마다 「몇 줄 바뀌었나」를 그리려면 그 판과 바로 앞 판의 글이 있어야 한다.
    const gone = new Set(page.revisions.filter((r) => r.redactedAt).map((r) => r.revision));
    const need = [...new Set(page.revisions.flatMap((r) => [r.revision, r.revision - 1]))].filter((n) => n > 0 && !gone.has(n));
    const got = await Promise.all(need.map((n) => c.sharedInstructionsRevision(n).catch(() => null)));
    setBodies((prev) => ({ ...prev, 0: '', ...Object.fromEntries(got.filter((r) => r && !r.redactedAt).map((r) => [r!.revision, r!.body])) }));
  }, []);

  /** 서버의 지금 판을 받아들인다. 고치는 중이면 초안을 두고 「다른 사람이 저장했다」로 알린다. */
  const adopt = useCallback((v: SharedInstructionsView) => {
    setView(v);
    if (latest.current.dirty) {
      if (latest.current.base?.revision !== v.current.revision) setTheirs(v.current);
      return;
    }
    setBase(v.current);
    setDraft(v.current.body);
    setTheirs(null);
  }, []);

  const loadAround = useCallback(() => {
    void getController().sharedInstructionsReceivers().then((r) => setReceivers(r.agents)).catch(() => setReceivers(null));
    void showHistory().catch(() => {});
  }, [showHistory]);

  const load = useCallback(async () => {
    try {
      adopt(await getController().sharedInstructions());
      loadAround();
    } catch (e) {
      setView(e instanceof ApiError && e.status === 404 ? 'unsupported' : 'error');
    }
  }, [adopt, loadAround]);
  useEffect(() => { void load(); }, [load]);

  useEffect(() => (dirty ? setLeaveGuard((go) => setDialog({ kind: 'leave', go })) : undefined), [dirty]);

  const lines = useMemo(() => (base ? changedLines(base.body, cleanBody(draft)) : []), [base, draft]);

  if (view === null || view === 'unsupported' || view === 'error' || base === null) {
    return (
      <SettingsWrap layout="cards" className="py-10">
        <SettingsHeader section="shared-instructions" description={t('sharedIns.subtitle')} measure />
        {view === null && <p className="text-fg-muted">{t('sharedIns.loading')}</p>}
        {view === 'unsupported' && <p data-testid="shared-unsupported" className="text-fg-muted">{t('sharedIns.unsupported')}</p>}
        {view === 'error' && (
          <div className="flex items-center gap-3">
            <p role="alert" className="text-danger">{t('sharedIns.loadFailed')}</p>
            <Button onClick={() => { setView(null); void load(); }}>{t('sharedIns.retry')}</Button>
          </div>
        )}
      </SettingsWrap>
    );
  }

  const editable = view.canEdit && view.writable;
  const over = draft.length - view.maxLength;
  const now = view.current.revision;
  const who = (r: Pick<SharedRevision, 'authorDisplayName' | 'authorHandle'>) => r.authorDisplayName || r.authorHandle || t('sharedIns.unknownAuthor');
  const when = (r: Pick<SharedRevision, 'createdAt'>) => (r.createdAt ? stampLabel(r.createdAt, locale) : '');
  const afterSave = receivers?.filter((r) => receivesAfterSave(r, me)).length ?? null;

  /** 409 를 다룬다. 다뤘으면 true. */
  const onConflict = (e: unknown): boolean => {
    const c = conflictOf(e);
    if (c?.current) {
      setTheirs(c.current);
      setView({ ...view, current: c.current });
      setDialog(null);
      // 고치던 글이 없으면(되돌리기) 잃을 것이 없다 — 새 판을 그대로 보인다.
      if (!dirty) { setBase(c.current); setDraft(c.current.body); }
      setSaved(null);
      loadAround();
      return true;
    }
    if (c?.preview) {
      const preview = c.preview;
      setDialog((d) => (d?.kind === 'save' || d?.kind === 'revert' ? { ...d, preview, stale: true } : d));
      return true;
    }
    return false;
  };

  const run = async (work: () => Promise<void>): Promise<void> => {
    setBusy(true);
    setError(null);
    try { await work(); } catch (e) {
      if (!onConflict(e)) setError(t('sharedIns.failed'));
    } finally { setBusy(false); }
  };

  const askSave = () => {
    if (theirs) { setDialog({ kind: 'compare' }); return; }
    const body = cleanBody(draft);
    void run(async () => {
      const preview = await getController().previewSharedInstructions(base.revision, { body });
      setDialog({ kind: 'save', body, preview, stale: false });
    });
  };
  const askRevert = (revision: number) => void run(async () => {
    const target = await getController().sharedInstructionsRevision(revision);
    const preview = await getController().previewSharedInstructions(now, { revision });
    setDialog({ kind: 'revert', target, preview, stale: false });
  });
  const openView = (revision: number) => void run(async () => {
    setDialog({ kind: 'view', target: await getController().sharedInstructionsRevision(revision) });
  });

  const apply = (d: Extract<Dialog, { kind: 'save' | 'revert' }>) => void run(async () => {
    const c = getController();
    const v = d.kind === 'save'
      ? await c.saveSharedInstructions(d.body, base.revision, d.preview.token)
      : await c.revertSharedInstructions(d.target.revision, now, d.preview.token);
    setView(v);
    setBase(v.current);
    setDraft(v.current.body);
    setTheirs(null);
    setDialog(null);
    setSaved(v.saved === false ? null : { revision: v.current.revision, receivers: d.preview.receivers, previous: now });
    loadAround();
  });

  const discard = () => {
    setBase(view.current);
    setDraft(view.current.body);
    setTheirs(null);
    setError(null);
  };
  /** 내 글을 그대로 두고 견줄 기준만 새 판으로 옮긴다(합치지 않는다) — 저장은 여전히 확인 창을 지난다. */
  const continueOnTheirs = () => {
    if (theirs) setBase(theirs);
    setTheirs(null);
    setDialog(null);
  };

  const count = receivers === null ? null : {
    total: receivers.length,
    on: now === 0 && editable ? afterSave ?? 0 : receivers.filter((r) => r.receives).length,
  };
  const [countHead = '', countTail = ''] = count
    ? t('sharedIns.scope.count', { total: count.total, n: MARK, off: count.total - count.on }).split(MARK) : [];

  return (
    <div className="flex min-h-full flex-col">
      <SettingsWrap layout="cards" className="flex-1 py-10">
        <SettingsHeader section="shared-instructions" description={t('sharedIns.subtitle')} measure />
        <div className="flex flex-col gap-4">
          {!view.writable && (
            <Notice tone="warning" testId="shared-not-writable">
              <b className="font-semibold">! {t('sharedIns.off.title')}</b> {t('sharedIns.off.detail')}
            </Notice>
          )}
          {theirs && (
            <Notice
              tone="warning"
              testId="shared-conflict"
              action={dirty && <Button onClick={() => setDialog({ kind: 'compare' })}>{t('sharedIns.conflict.compare', { n: theirs.revision })}</Button>}
            >
              <b className="font-semibold">! {t('sharedIns.conflict.title')}</b>{' '}
              {t('sharedIns.conflict.who', { name: who(theirs), n: theirs.revision })}{' '}
              {dirty && t('sharedIns.conflict.kept')}
            </Notice>
          )}
          {saved && !theirs && (
            <Notice
              tone="info"
              testId="shared-saved"
              action={saved.previous > 0 && !dirty && (
                <Button disabled={busy} onClick={() => askRevert(saved.previous)}>{t('sharedIns.revertTo', { n: saved.previous })}</Button>
              )}
            >
              <b className="font-semibold">✓ {t('sharedIns.saved.title', { n: saved.revision })}</b>{' '}
              {t('sharedIns.saved.detail', { count: saved.receivers })}
            </Notice>
          )}
          {error && !dialog && <p role="alert" className="text-danger">{error}</p>}

          <SettingsColumns
            testId="shared-columns"
            main={(
              <section className="rounded-compose border border-border bg-surface-raised">
                <div className="flex items-center gap-2 border-b border-border px-4 py-3">
                  <h3 className="text-body font-semibold text-fg">
                    {base.revision === 0 && !dirty ? t('sharedIns.empty.title')
                      : dirty ? (base.revision === 0 ? t('sharedIns.editingFirst') : t('sharedIns.editing', { n: base.revision }))
                        : t('sharedIns.revision', { n: base.revision })}
                  </h3>
                  <span className="min-w-0 flex-1 truncate text-meta text-fg-subtle">
                    {base.revision === 0 ? t('sharedIns.empty.note') : `${who(base)} · ${when(base)}`}
                  </span>
                  {!editable && (
                    <span data-testid="shared-readonly" className="rounded-full border border-border px-2 text-meta text-fg-muted">
                      {t('settings.group.readOnly')}
                    </span>
                  )}
                </div>
                <div className="p-4">
                  <textarea
                    aria-label={t('settings.nav.shared-instructions')}
                    aria-invalid={over > 0 || undefined}
                    aria-describedby="shared-note"
                    rows={18}
                    readOnly={!editable}
                    placeholder={editable ? t('sharedIns.placeholder') : undefined}
                    className={`w-full resize-y rounded-row border bg-field px-3 py-2 text-fg placeholder-fg-subtle ${over > 0 ? 'border-warning' : 'border-border'}`}
                    value={draft}
                    onChange={(e) => { setDraft(e.target.value); setSaved(null); }}
                  />
                  <div className={`mt-1 flex gap-3 text-meta ${over > 0 ? 'font-semibold text-warning' : 'text-fg-subtle'}`}>
                    <span id="shared-note" className="min-w-0 flex-1">
                      {over > 0 ? `! ${t('sharedIns.over', { count: over })}`
                        : editable ? t('sharedIns.noSecrets')
                          : view.canEdit ? t('sharedIns.off.detail') : t('sharedIns.readOnlyNote')}
                    </span>
                    <span data-testid="shared-length" className="shrink-0">
                      {t('sharedIns.length', { n: draft.length.toLocaleString(locale), max: view.maxLength.toLocaleString(locale) })}
                    </span>
                  </div>
                </div>
              </section>
            )}
            side={(
              <>
                <section className="rounded-compose border border-border bg-surface-raised px-4 py-3">
                  <h3 className="text-body font-semibold text-fg">{t('sharedIns.scope.title')}</h3>
                  <dl className="mt-2 flex flex-col gap-2">
                    <div className="flex items-end gap-3">
                      <div className="min-w-0 flex-1">
                        <dt className="text-meta text-fg-subtle">
                          {!view.canEdit ? t(view.writable ? 'sharedIns.scope.mine' : 'sharedIns.scope.mineOff')
                            : !view.writable ? t('sharedIns.scope.receiversOff')
                              : now === 0 ? t('sharedIns.scope.receiversFirst') : t('sharedIns.scope.receivers')}
                        </dt>
                        <dd data-testid="shared-count">
                          {count ? <>{countHead}<b className="font-semibold">{t('sharedIns.scope.n', { n: count.on })}</b>{countTail}</> : t('sharedIns.scope.unknown')}
                        </dd>
                      </div>
                      {editable && receivers && now > 0 && (
                        <Button onClick={() => { setError(null); setDialog({ kind: 'pick' }); }}>{t('sharedIns.scope.pick')}</Button>
                      )}
                    </div>
                    <div>
                      <dt className="text-meta text-fg-subtle">{t('sharedIns.scope.when')}</dt>
                      <dd>{t('sharedIns.scope.whenValue')}</dd>
                    </div>
                    <div>
                      <dt className="text-meta text-fg-subtle">{t('sharedIns.scope.clash')}</dt>
                      <dd>{t('sharedIns.scope.clashValue')}</dd>
                    </div>
                  </dl>
                </section>
                <section className="divide-y divide-border rounded-compose border border-border bg-surface-raised">
                  <h3 className="px-4 py-3 text-body font-semibold text-fg">{t('sharedIns.history.title')}</h3>
                  {rows.length === 0 && <p className="px-4 py-3 text-fg-muted">{t('sharedIns.history.empty')}</p>}
                  {editable && dirty && rows.length > 0 && <p className="px-4 py-2 text-meta text-fg-muted">{t('sharedIns.history.dirty')}</p>}
                  {rows.map((r) => {
                    const mine = bodies[r.revision];
                    const prev = bodies[r.revision - 1];
                    const diff = r.redactedAt || mine === undefined || prev === undefined ? null : changedLines(prev, mine);
                    return (
                      <div key={r.revision} data-testid={`shared-revision-${r.revision}`} className="flex items-center gap-3 px-4 py-2.5">
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-x-1">
                            <b className="font-semibold">{t('sharedIns.revision', { n: r.revision })}</b> · {who(r)}
                            {r.revision === now && (
                              <span className="ml-1 rounded-full bg-state-active-surface px-1.5 text-meta font-medium text-link">{t('sharedIns.history.current')}</span>
                            )}
                          </div>
                          <div className="text-meta text-fg-subtle">
                            {when(r)}
                            {diff && ` · ${t('sharedIns.history.lines', { add: diff.filter((l) => l.kind === 'add').length, del: diff.filter((l) => l.kind === 'del').length })}`}
                            {r.revertedFrom !== null && ` · ${t('sharedIns.history.revertedFrom', { n: r.revertedFrom })}`}
                            {r.redactedAt && ` · ${t('sharedIns.history.redacted')}`}
                          </div>
                        </div>
                        {r.revision !== now && !r.redactedAt && (editable
                          ? <Button disabled={dirty || busy} ariaLabel={t('sharedIns.revertTo', { n: r.revision })} onClick={() => askRevert(r.revision)}>{t('sharedIns.history.revert')}</Button>
                          : <Button disabled={busy} ariaLabel={t('sharedIns.view.title', { n: r.revision })} onClick={() => openView(r.revision)}>{t('sharedIns.history.view')}</Button>)}
                      </div>
                    );
                  })}
                  {nextBefore !== null && (
                    <div className="px-4 py-2"><Button onClick={() => void run(() => showHistory(nextBefore))} disabled={busy}>{t('sharedIns.history.more')}</Button></div>
                  )}
                </section>
              </>
            )}
          />
        </div>
      </SettingsWrap>

      {editable && dirty && (
        <footer data-testid="shared-save-bar" className="sticky bottom-0 border-t border-border bg-surface-sunken">
          <SettingsWrap layout="cards" className="flex flex-wrap items-center gap-2 py-3">
            <span className="text-meta text-fg-muted">
              {over > 0 ? t('sharedIns.bar.over')
                : `${t('sharedIns.bar.lines', { count: lines.length })}${afterSave === null ? '' : ` · ${t('sharedIns.bar.receivers', { count: afterSave })}`}`}
            </span>
            <Button disabled={busy} onClick={discard}>{t('sharedIns.bar.discard')}</Button>
            <Button variant="primary" disabled={busy || over > 0} ariaBusy={busy} onClick={askSave}>{t('sharedIns.bar.save')}</Button>
          </SettingsWrap>
        </footer>
      )}

      {(dialog?.kind === 'save' || dialog?.kind === 'revert') && (() => {
        const d = dialog;
        const n = d.preview.receivers;
        const body = d.kind === 'save' ? d.body : d.target.body;
        const first = d.preview.affected.filter((a) => a.receivesAfter && !a.receivesBefore).length;
        return (
          <Sheet
            title={d.kind === 'save' ? t('sharedIns.apply.title', { count: n }) : t('sharedIns.revert.title', { n: d.target.revision })}
            busy={busy}
            error={error}
            confirmLabel={d.kind === 'save' ? t('sharedIns.apply.confirm', { count: n }) : t('sharedIns.revert.confirm', { count: n })}
            onConfirm={() => apply(d)}
            onClose={() => { setDialog(null); setError(null); }}
          >
            {d.stale && <Notice tone="warning" testId="shared-stale"><b className="font-semibold">! {t('sharedIns.stale')}</b></Notice>}
            <p className="text-fg-muted">
              {d.kind === 'save'
                ? `${t('sharedIns.apply.note')}${now > 0 ? ` ${t('sharedIns.apply.undo', { n: now })}` : ''}`
                : t('sharedIns.revert.note', { n: d.target.revision, next: now + 1, now, count: n })}
            </p>
            <ChangedLines lines={changedLines(view.current.body, body)} />
            {first > 0 && (
              <div className="flex flex-col gap-2">
                <p data-testid="shared-first" className="text-meta text-fg-muted">{t('sharedIns.apply.first', { count: first })}</p>
                {body !== '' && <FullText body={body} />}
              </div>
            )}
            <GrantImpact preview={d.preview} />
          </Sheet>
        );
      })()}
      {dialog?.kind === 'view' && (
        <Sheet title={t('sharedIns.view.title', { n: dialog.target.revision })} onClose={() => setDialog(null)}>
          <p className="text-meta text-fg-subtle">{who(dialog.target)} · {when(dialog.target)}</p>
          <SharedText testId="shared-view-body" body={dialog.target.body || t('sharedIns.view.empty')} />
        </Sheet>
      )}
      {dialog?.kind === 'compare' && theirs && (
        <Sheet
          title={t('sharedIns.compare.title', { n: theirs.revision })}
          confirmLabel={t('sharedIns.compare.continue')}
          onConfirm={continueOnTheirs}
          onClose={() => setDialog(null)}
        >
          <p className="text-fg-muted">{t('sharedIns.compare.note', { n: theirs.revision })}</p>
          <ChangedLines lines={changedLines(theirs.body, cleanBody(draft))} />
        </Sheet>
      )}
      {dialog?.kind === 'pick' && receivers && (
        <ReceiverPicker
          current={view.current}
          receivers={receivers}
          onClose={() => setDialog(null)}
          onNewer={(cur) => { adopt({ ...view, current: cur }); loadAround(); }}
          onDone={() => { setDialog(null); loadAround(); }}
        />
      )}
      {dialog?.kind === 'leave' && (
        <ConfirmDialog
          title={t('sharedIns.leave.title')}
          detail={t('agents.detail.leaveNote')}
          detailKind="note"
          danger
          confirmLabel={t('agents.detail.leaveDiscard')}
          cancelLabel={t('agents.detail.leaveStay')}
          onConfirm={() => { const go = dialog.go; setDialog(null); go(); }}
          onCancel={() => setDialog(null)}
        />
      )}
    </div>
  );
}

/** 이 화면의 겹창 틀. 열리면 포커스는 취소로 간다 — 모르고 누른 Enter 가 모두에게 적용하지 않게. */
function Sheet({ title, busy = false, error = null, confirmLabel, onConfirm, onClose, footer, children }: {
  title: string; busy?: boolean; error?: string | null; confirmLabel?: string; onConfirm?: () => void; onClose: () => void;
  footer?: React.ReactNode; children: React.ReactNode;
}) {
  const t = useT();
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => { cancel.current?.focus(); }, []);
  return (
    <Overlay label={title} onClose={busy ? () => {} : onClose} align="center" className="w-[28rem]">
      <div className="flex min-h-0 flex-col gap-3 overflow-y-auto break-keep p-4 [overflow-wrap:anywhere]">
        <p className="text-name font-medium text-fg">{title}</p>
        {children}
        {error && <p role="alert" className="text-danger">{error}</p>}
        <div className="flex items-center justify-end gap-2">
          {footer && <span className="min-w-0 flex-1 text-meta text-fg-muted">{footer}</span>}
          <button
            ref={cancel}
            type="button"
            disabled={busy}
            className="rounded-row border border-border px-3 py-1.5 font-medium text-fg hover:bg-surface-hover disabled:opacity-50"
            onClick={onClose}
          >
            {onConfirm ? t('sharedIns.cancel') : t('sharedIns.close')}
          </button>
          {onConfirm && confirmLabel && (
            <Button variant="primary" disabled={busy} ariaBusy={busy} onClick={onConfirm}>{confirmLabel}</Button>
          )}
        </div>
      </div>
    </Overlay>
  );
}

/**
 * 받는 에이전트 고르기. 저장을 누르면 한 번 더 묻는다 — 켜는 에이전트에게는 바뀐 줄이 아니라 글 전체가 새로 실리므로
 * 전문을 보이고, 멈출 비밀 허락을 센다.
 */
function ReceiverPicker({ current, receivers, onClose, onNewer, onDone }: {
  current: SharedRevision; receivers: SharedReceiver[]; onClose: () => void;
  onNewer: (cur: SharedRevision) => void; onDone: () => void;
}) {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  const accounts = useActiveStore((s) => s.accounts);
  const [want, setWant] = useState<Record<string, boolean>>({});
  const [find, setFind] = useState('');
  const [asked, setAsked] = useState<{ preview: SharedPreview; stale: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const isOn = (r: SharedReceiver) => want[r.agentId] ?? r.receives;
  /** 저장하지 않은 스위치를 저장된 상태로 돌리는 것은 권한과 상관없이 된다. */
  const canSet = (r: SharedReceiver, on: boolean) => on === r.receives || canSwitchReceive(me, r.ownerAccountId, on);
  const flip = (list: SharedReceiver[], on: boolean) => setWant((prev) => {
    const next = { ...prev };
    for (const r of list) {
      if (!canSet(r, on)) continue;
      if (on === r.receives) delete next[r.agentId];
      else next[r.agentId] = on;
    }
    return next;
  });
  const q = find.trim().toLowerCase();
  const shown = receivers.filter((r) => !q || r.handle.toLowerCase().includes(q) || r.displayName.toLowerCase().includes(q));
  const changes = Object.entries(want).map(([agentId, receive]) => ({ agentId, receive }));
  const on = receivers.filter(isOn).length;

  const go = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try { await work(); } catch (e) {
      const c = conflictOf(e);
      if (c?.current) {
        // 읽은 글이 아닌 새 판이 실릴 뻔했다 — 고른 것은 두고 새 글로 다시 묻는다.
        setAsked(null);
        setError(t('sharedIns.pick.newer', { n: c.current.revision }));
        onNewer(c.current);
      } else if (c?.preview) setAsked({ preview: c.preview, stale: true });
      else setError(t('sharedIns.failed'));
    } finally { setBusy(false); }
  };

  if (asked) {
    const turningOn = changes.filter((c) => c.receive).length;
    // 끄고 나면 내가 되켤 수 없는 에이전트 — 저장하기 전에 말한다.
    const oneWay = receivers.filter((r) => want[r.agentId] === false && !canSwitchReceive(me, r.ownerAccountId, true)).length;
    return (
      <Sheet
        title={t('sharedIns.pick.askTitle')}
        busy={busy}
        error={error}
        confirmLabel={t('sharedIns.pick.save', { count: asked.preview.receivers })}
        onConfirm={() => void go(async () => {
          await getController().setSharedInstructionsReceivers(changes, current.revision, asked.preview.token);
          onDone();
        })}
        onClose={() => setAsked(null)}
      >
        {asked.stale && <Notice tone="warning" testId="shared-stale"><b className="font-semibold">! {t('sharedIns.stale')}</b></Notice>}
        <p className="text-fg-muted">{t('sharedIns.pick.askNote', { on: turningOn, off: changes.length - turningOn })}</p>
        {oneWay > 0 && <p data-testid="shared-pick-one-way" className="text-meta text-warning">! {t('sharedIns.pick.oneWay', { count: oneWay })}</p>}
        {turningOn > 0 && (
          <div className="overflow-hidden rounded-row border border-border">
            <p className="border-b border-border px-3 py-1.5 text-meta font-medium text-fg">{t('sharedIns.pick.fullText', { n: current.revision })}</p>
            <SharedText testId="shared-pick-body" body={current.body} />
          </div>
        )}
        <GrantImpact preview={asked.preview} />
      </Sheet>
    );
  }
  return (
    <Sheet
      title={t('sharedIns.pick.title')}
      busy={busy}
      error={error}
      footer={t('sharedIns.pick.count', { total: receivers.length, n: on })}
      {...(changes.length > 0 ? {
        confirmLabel: t('sharedIns.pick.save', { count: on }),
        onConfirm: () => void go(async () => {
          setAsked({ preview: await getController().previewSharedInstructions(current.revision, { receivers: changes }), stale: false });
        }),
      } : {})}
      onClose={onClose}
    >
      <p className="text-fg-muted">{t('sharedIns.pick.note')}</p>
      <div className="flex gap-2">
        <input
          className="min-w-0 flex-1 rounded-row border border-border bg-field px-3 py-1.5 text-fg placeholder-fg-subtle"
          aria-label={t('sharedIns.pick.find')}
          placeholder={t('sharedIns.pick.find')}
          value={find}
          onChange={(e) => setFind(e.target.value)}
        />
        <Button onClick={() => flip(shown, true)}>{t('sharedIns.pick.allOn')}</Button>
        <Button onClick={() => flip(shown, false)}>{t('sharedIns.pick.allOff')}</Button>
      </div>
      <ul className="max-h-80 divide-y divide-border overflow-y-auto rounded-row border border-border">
        {shown.map((r) => {
          const owner = r.ownerAccountId
            ? accounts[r.ownerAccountId]?.displayName || accounts[r.ownerAccountId]?.handle || t('sharedIns.unknownAuthor') : null;
          const locked = !canSet(r, !isOn(r));
          const noteId = `shared-pick-${r.agentId}`;
          return (
            <li key={r.agentId} className="flex items-center gap-3 px-3 py-2">
              <span className="min-w-0 flex-1">
                <span className="block truncate font-medium text-fg">{r.handle}</span>
                <span id={noteId} className="block text-meta text-fg-subtle">
                  {[
                    r.displayName !== r.handle ? r.displayName : null,
                    owner ? t('sharedIns.pick.owner', { name: owner }) : t('sharedIns.pick.noOwner'),
                    locked ? t(isOn(r) ? 'sharedIns.pick.lockedOn' : 'sharedIns.pick.lockedOff') : null,
                  ].filter(Boolean).join(' · ')}
                </span>
              </span>
              <span className="text-meta text-fg-muted">{isOn(r) ? t('sharedIns.pick.on') : t('sharedIns.pick.off')}</span>
              <Switch
                ariaLabel={t('sharedIns.pick.switch', { handle: r.handle })}
                checked={isOn(r)}
                ariaDescribedBy={noteId}
                disabled={locked}
                onChange={(next) => flip([r], next)}
              />
            </li>
          );
        })}
        {shown.length === 0 && <li className="px-3 py-3 text-fg-muted">{t('sharedIns.pick.none')}</li>}
      </ul>
    </Sheet>
  );
}
