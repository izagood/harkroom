/**
 * 허용 주기 · 고치기 · 만료된 줄 다시 주기. 목록 아래에 펼쳐진다.
 *
 * - 새로 줄 때 항목은 모두 꺼져 있고, 고를 수 있는 것은 서버가 준 「지금 가진 것」뿐이다.
 * - 만료된 줄은 아무것도 고르지 않은 채 연다. 단계·항목·만료를 모두 새로 골라야 줄 수 있다 — 옛 값은 위에 참고로만 보인다.
 * - 판정은 서버가 다시 한다. 실패해도 고른 것은 지우지 않는다.
 */
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { AgentView, UseGrantList, UseGrantPreview, UseGrantView, UseGrantWrite, UseItems, UsePlaceWrite, UseStage, UseStopping, UseSubjectKind } from '@harkroom/shared';
import { useItemCount } from '@harkroom/shared';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';
import { useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n/en';
import { useFailureOf, type UseFailure } from '../../lib/useGrants';
import { Segmented } from '../Segmented';
import { ActionButton } from '../ui/ActionButton';
import { ItemChips, Note, STAGE_NAME, StageChip, usePlaceName, useDay, useSubjectName } from './UseGrantParts';

const DAY = 86_400_000;
const EMPTY: UseItems = { secrets: [], apis: [], memory: false, mcp: [] };
type ExpiryPick = 'none' | '7d' | '30d' | 'date' | 'same';
type PlacePick = 'all' | 'channel' | 'keep';
interface Picked { secretIds: string[]; apiIds: string[]; memory: boolean; mcp: string[] }
const NOTHING: Picked = { secretIds: [], apiIds: [], memory: false, mcp: [] };

const STAGES: readonly { stage: UseStage; what: MessageKey; approves: MessageKey }[] = [
  { stage: 1, what: 'use.stage.1.what', approves: 'use.stage.1.approves' },
  { stage: 2, what: 'use.stage.2.what', approves: 'use.stage.2.approves' },
  { stage: 3, what: 'use.stage.3.what', approves: 'use.stage.3.approves' },
];
const REACH: readonly MessageKey[] = ['use.high.home', 'use.high.logins', 'use.high.agents', 'use.high.apps', 'use.high.secrets'];

/** 지금 가진 것만 남긴다 — 줄에 적혀 있어도 이제 없는 항목은 고른 것으로 치지 않는다. */
const held = (items: UseItems, holds: UseItems): Picked => ({
  secretIds: items.secrets.map((x) => x.id).filter((id) => holds.secrets.some((x) => x.id === id)),
  apiIds: items.apis.map((x) => x.id).filter((id) => holds.apis.some((x) => x.id === id)),
  memory: items.memory && holds.memory,
  mcp: items.mcp.filter((x) => holds.mcp.includes(x)),
});
const flip = (list: string[], x: string): string[] => (list.includes(x) ? list.filter((y) => y !== x) : [...list, x]);
const countOf = (p: Picked): number => p.secretIds.length + p.apiIds.length + p.mcp.length + (p.memory ? 1 : 0);
/** 고른 날의 끝(이 기기의 날짜)까지. */
const endOfDay = (date: string): string => new Date(`${date}T23:59:59`).toISOString();

export function UseGrantForm({ agent, list, base, openedAt, onEditOther, onSaved, onReload, onCancel }: {
  agent: AgentView;
  list: UseGrantList;
  /** 고치거나 다시 줄 줄. 없으면 새로 준다. */
  base: UseGrantView | null;
  /** 열 때마다 늘어나는 수. 이미 열린 폼을 다시 눌러도 그리로 옮겨 간다. */
  openedAt?: number;
  onEditOther: (g: UseGrantView) => void;
  onSaved: (who: string, stopping: UseStopping) => void;
  onReload: () => Promise<void>;
  onCancel: () => void;
}) {
  const t = useT();
  const day = useDay();
  const nameOf = useSubjectName();
  const placeOf = usePlaceName();
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  const channels = useActiveStore((s) => s.channels);
  const again = base?.expired === true;
  const [holds, setHolds] = useState<UseItems>(list.holds ?? EMPTY);

  const [kind, setKind] = useState<UseSubjectKind>(base?.subject.kind ?? 'person');
  const [subjectId, setSubjectId] = useState(base?.subject.id ?? '');
  const [stage, setStage] = useState<UseStage | null>(again ? null : base?.stage ?? 1);
  const [items, setItems] = useState<Picked>(base && !again ? held(base.items, holds) : NOTHING);
  const [bare, setBare] = useState(false);
  const [place, setPlace] = useState<PlacePick>(!base || base.place.kind === 'all' ? 'all' : base.place.kind === 'channel' ? 'channel' : 'keep');
  const [channelId, setChannelId] = useState(base?.place.kind === 'channel' ? base.place.channelId : '');
  const [expiry, setExpiry] = useState<ExpiryPick | null>(again ? null : base?.expiresAt ? 'same' : 'none');
  const [date, setDate] = useState('');
  const [trust, setTrust] = useState(false);
  const [later, setLater] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<UseFailure | 'changed' | null>(null);
  const [dropped, setDropped] = useState<string[]>([]);
  const [twin, setTwin] = useState<UseGrantView | null>(null);
  const [preview, setPreview] = useState<UseGrantPreview | 'unknown' | null>(null);

  const wide = kind === 'channel_members' || kind === 'anyone';
  // 넓은 대상을 고르면 단계와 항목이 하나뿐이다 — 고르던 값이 남아 딸려 가지 않게 보내는 값에서 정한다.
  const effStage: UseStage | null = wide ? 1 : stage;
  const effItems = wide ? NOTHING : items;
  const target = wide || !!subjectId;
  const who = target ? nameOf({ kind, id: wide ? null : subjectId }) : '';

  // 그룹에 3단계를 줄 때는 사람 수를 지금 다시 읽는다. 못 읽으면 「0명」으로 적지 않고 주기를 잠근다.
  const [headcount, setHeadcount] = useState<number | 'reading' | 'unknown'>('reading');
  const counting = kind === 'group' && !!subjectId && effStage === 3;
  const count = useCallback(async () => {
    setHeadcount('reading');
    try {
      await getController().refreshAccounts({ force: true });
      const n: unknown = useActiveStore.getState().groups.find((g) => g.id === subjectId)?.memberCount;
      setHeadcount(typeof n === 'number' ? n : 'unknown');
    } catch { setHeadcount('unknown'); }
  }, [subjectId]);
  useEffect(() => { if (counting) void count(); }, [counting, count]);
  const counted = typeof headcount === 'number';

  // 3단계의 확인은 대상·단계·사람 수마다 새로 받는다. 화면에 뜨기 전에 지운다 — 뜬 뒤에 지우면 그 사이 누른 확인까지 지워진다.
  useLayoutEffect(() => { setTrust(false); setLater(false); }, [kind, subjectId, stage, headcount]);

  const placeWrite: UsePlaceWrite | null = place === 'all' ? { kind: 'all' } : place === 'keep' ? { kind: 'keep' } : channelId ? { kind: 'channel', channelId } : null;
  const expiryReady = expiry !== null && (expiry !== 'date' || (!!date && Date.parse(endOfDay(date)) > Date.now()));
  const itemsReady = !again || wide || countOf(items) > 0 || bare;
  const confirmed = effStage !== 3 || (trust && (kind !== 'group' || (later && counted)));
  const known = !base && target ? list.grants.find((g) => g.subject.kind === kind && g.subject.id === (wide ? null : subjectId)
    && (place === 'all' ? g.place.kind === 'all' : g.place.kind === 'channel' && g.place.channelId === channelId)) ?? null : null;
  const existing = known ?? twin;
  const ready = target && effStage !== null && itemsReady && expiryReady && placeWrite !== null && confirmed && !existing;

  const body = (): UseGrantWrite => ({
    subject: { kind, id: wide ? null : subjectId },
    place: placeWrite!,
    stage: effStage!,
    items: effItems,
    expiresAt: expiry === 'none' ? null : expiry === 'same' ? base!.expiresAt : expiry === 'date' ? endOfDay(date)
      : new Date(Date.now() + (expiry === '7d' ? 7 : 30) * DAY).toISOString(),
  });
  // 묻는 데 쓰는 열쇠 — 만료의 밀리초가 렌더마다 달라져 되묻지 않게 고른 값으로 만든다.
  const asks = target && effStage !== null && placeWrite && expiryReady && !existing
    ? JSON.stringify([kind, subjectId, effStage, effItems, placeWrite, expiry, date]) : null;
  useEffect(() => {
    setPreview(null);
    if (asks === null) return;
    let alive = true;
    const timer = setTimeout(() => {
      void getController().previewUseGrant(agent.id, body()).then((p) => { if (alive) setPreview(p); }, () => { if (alive) setPreview('unknown'); });
    }, 250);
    return () => { alive = false; clearTimeout(timer); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agent.id, asks]);
  useEffect(() => { setTwin(null); }, [kind, subjectId, place, channelId]);

  const submit = async () => {
    setBusy(true); setFailure(null); setDropped([]);
    try {
      const r = base ? await getController().updateUseGrant(agent.id, base.id, { ...body(), rev: base.rev }) : await getController().createUseGrant(agent.id, body());
      if (r.outcome === 'saved') { onSaved(who, r.stopping); return; }
      if (r.outcome === 'exists') { setTwin(r.grant); return; }
      if (r.outcome === 'changed') { setFailure('changed'); return; }
      const gone = r.missing;
      setDropped([
        ...gone.secretIds.map((id) => holds.secrets.find((x) => x.id === id)?.name),
        ...gone.apiIds.map((id) => holds.apis.find((x) => x.id === id)?.name),
        ...gone.mcp,
      ].filter((x): x is string => !!x));
      setHolds(r.holds);
      setItems((p) => ({ ...p, secretIds: p.secretIds.filter((x) => !gone.secretIds.includes(x)), apiIds: p.apiIds.filter((x) => !gone.apiIds.includes(x)), mcp: p.mcp.filter((x) => !gone.mcp.includes(x)) }));
    } catch (err) { setFailure(useFailureOf(err)); } finally { setBusy(false); }
  };

  const people = useMemo(() => Object.values(accounts)
    .filter((a) => a.kind === 'human' && !a.disabled && !a.deleted && a.id !== agent.ownerAccountId)
    .sort((a, b) => a.handle.localeCompare(b.handle)), [accounts, agent.ownerAccountId]);
  const open = channels.filter((c) => c.kind === 'standard' && !c.archivedAt);
  const select = 'app-select max-w-full rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg';
  const head = 'text-meta font-medium text-fg-muted';
  const item = (label: string, on: boolean, toggle: () => void) => (
    <button key={label} type="button" role="checkbox" aria-checked={on} disabled={busy} onClick={() => { setBare(false); toggle(); }}
      className={`max-w-full rounded-row border px-2 py-0.5 text-left text-meta [overflow-wrap:anywhere] ${on ? 'border-state-active bg-state-active-surface font-semibold text-fg' : 'border-border text-fg hover:bg-surface-hover'}`}>
      {on && <span aria-hidden="true">✓ </span>}{label}
    </button>
  );
  // 폼은 목록 아래에 열린다 — 줄이 많으면 화면 밖이라, 머리로 내려가 초점을 둔다.
  const headRef = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    headRef.current?.scrollIntoView?.({ block: 'start' });
    headRef.current?.focus({ preventScroll: true });
  }, [openedAt]);
  const nothingHeld = useItemCount(holds) === 0;
  const stops = preview !== null && preview !== 'unknown' ? preview.stops : 0;

  return (
    <div data-testid="use-form" className="mt-3 flex flex-col gap-3 break-keep rounded-card border border-border-strong bg-surface p-3">
      <h4 ref={headRef} tabIndex={-1} className="scroll-mt-4 text-body font-semibold text-fg outline-none">{t(again ? 'use.form.again' : base ? 'use.form.edit' : 'use.form.new', { who })}</h4>

      {again && (
        <div data-testid="use-form-old" className="rounded-row border border-dashed border-border-strong px-2.5 py-1.5 text-meta text-fg-muted">
          <span>{t('use.form.old')}</span>
          <span className="mt-1 flex flex-wrap items-center gap-1.5"><StageChip stage={base.stage} /><ItemChips items={base.items} />{base.expiresAt && t('use.until', { day: day(base.expiresAt) })}</span>
        </div>
      )}

      {!base && (
        <div className="flex flex-col gap-1.5">
          <span className={head}>{t('use.col.who')}</span>
          <div className="flex flex-wrap items-center gap-2">
            <Segmented<UseSubjectKind> label={t('use.col.who')} showLabel={false} value={kind} disabled={busy}
              options={[
                { value: 'person', label: t('use.kind.person') }, { value: 'group', label: t('use.kind.group') },
                { value: 'channel_members', label: t('use.subject.channelMembers') }, { value: 'anyone', label: t('use.subject.anyone') },
              ]}
              onChange={(v) => { setKind(v); setSubjectId(''); }} />
            {!wide && (
              <select className={select} aria-label={t(kind === 'person' ? 'use.pick.person' : 'use.pick.group')} value={subjectId} disabled={busy} onChange={(e) => setSubjectId(e.target.value)}>
                <option value="">{t(kind === 'person' ? 'use.pick.person' : 'use.pick.group')}</option>
                {kind === 'person' ? people.map((a) => <option key={a.id} value={a.id}>{a.displayName ? `${a.displayName} @${a.handle}` : `@${a.handle}`}</option>)
                  : groups.map((g) => <option key={g.id} value={g.id}>@{g.handle}</option>)}
              </select>
            )}
          </div>
        </div>
      )}
      {counting && (headcount === 'unknown' ? (
        <Note tone="unsure" role="alert" testId="use-headcount-unknown">
          {t('use.headcount.unknown')} <ActionButton size="sm" disabled={busy} onClick={() => { void count(); }}>{t('use.revoke.recheck')}</ActionButton>
        </Note>
      ) : (
        <p data-testid="use-headcount" className="rounded-row border border-border bg-surface-sunken px-2.5 py-1.5 text-sub text-fg-muted">
          {counted ? <><b className="mr-1.5 text-fg">{t('use.headcount.now', { n: headcount })}</b>{t(headcount === 0 ? 'use.headcount.none' : 'use.headcount.ask')}</> : t('use.headcount.reading')}
        </p>
      ))}
      {existing && (
        <Note testId="use-form-exists">
          {t('use.form.exists', { who, place: placeOf(existing.place) })} <StageChip stage={existing.expired ? null : existing.stage} />
          <div className="mt-1"><ActionButton size="sm" onClick={() => onEditOther(existing)}>{t('use.form.editThat')}</ActionButton></div>
        </Note>
      )}

      <div role="radiogroup" aria-label={t('use.col.stage')} className="flex flex-col gap-1.5">
        <span className={head}>{t(again ? 'use.form.pickStage' : 'use.col.stage')}</span>
        <div className="grid gap-2 sm:grid-cols-3">
          {STAGES.map(({ stage: s, what, approves }) => {
            const no = wide && s !== 1;
            const on = effStage === s;
            return (
              <button key={s} type="button" role="radio" aria-checked={on} disabled={busy || no} data-testid={`use-stage-${s}`} onClick={() => setStage(s)}
                className={`flex flex-col items-start gap-0.5 rounded-row border px-2.5 py-1.5 text-left text-meta ${on ? 'border-state-active bg-state-active-surface' : 'border-border enabled:hover:bg-surface-hover'} ${no ? 'text-fg-subtle' : 'text-fg'}`}>
                <span className="text-sub font-semibold"><span aria-hidden="true">{on ? '● ' : '○ '}</span>{t(STAGE_NAME[s])}</span>
                <span>{t(what)}</span>
                <span className="text-fg-muted">{no ? `✗ ${t('use.stage.notForWide')}` : t(approves)}</span>
              </button>
            );
          })}
        </div>
      </div>

      {effStage === 3 && (
        <div data-testid="use-high" className="rounded-row border border-warning-border bg-warning-surface px-3 py-2 text-sub text-fg">
          <p className="font-semibold"><span aria-hidden="true">! </span>{t('use.high.head')}</p>
          <ul className="mt-1 list-disc pl-5">{REACH.map((k) => <li key={k}>{t(k)}</li>)}</ul>
          {kind === 'group' && <p data-testid="use-high-group" className="mt-1.5 font-medium">{t('use.high.group')} {t('use.group.later')}</p>}
          <p className="mt-1.5">{t('use.high.after')}</p>
          <label className="mt-2 flex items-start gap-2"><input type="checkbox" className="mt-0.5" checked={trust} disabled={busy} onChange={(e) => setTrust(e.target.checked)} />{t('use.high.confirm')}</label>
          {kind === 'group' && counted && <label className="mt-1 flex items-start gap-2"><input type="checkbox" className="mt-0.5" checked={later} disabled={busy} onChange={(e) => setLater(e.target.checked)} />{t('use.high.confirmGroup', { group: who || t('use.kind.group'), n: headcount })}</label>}
        </div>
      )}
      {kind === 'group' && effStage !== 3 && <p className="text-meta text-fg-muted">{t('use.group.later')}</p>}

      <div role="group" aria-label={t('use.col.items')} className="flex flex-col gap-1.5">
        <span className={head}>{t(again ? 'use.form.pickItems' : 'use.form.items')}</span>
        {wide ? <p className="text-meta text-fg-muted">✗ {t('use.item.notForWide')}</p> : (
          <>
            <div className="flex flex-wrap gap-1.5">
              {holds.secrets.map((x) => item(t('use.item.secret', { name: x.name }), items.secretIds.includes(x.id), () => setItems({ ...items, secretIds: flip(items.secretIds, x.id) })))}
              {holds.apis.map((x) => item(t('use.item.api', { name: x.name }), items.apiIds.includes(x.id), () => setItems({ ...items, apiIds: flip(items.apiIds, x.id) })))}
              {holds.memory && item(t('use.item.memoryLong'), items.memory, () => setItems({ ...items, memory: !items.memory }))}
              {holds.mcp.map((x) => item(t('use.item.mcp', { name: x }), items.mcp.includes(x), () => setItems({ ...items, mcp: flip(items.mcp, x) })))}
              {again && (
                <button type="button" role="checkbox" aria-checked={bare} disabled={busy} onClick={() => { setBare(!bare); setItems(NOTHING); }}
                  className={`rounded-row border px-2 py-0.5 text-meta text-fg ${bare ? 'border-state-active bg-state-active-surface font-semibold' : 'border-border hover:bg-surface-hover'}`}>
                  {bare && <span aria-hidden="true">✓ </span>}{t('use.item.giveNone')}
                </button>
              )}
            </div>
            <p className="text-meta text-fg-subtle">{t(nothingHeld ? 'use.item.holdsNone' : 'use.item.holdsOnly', { agent: agent.handle })}</p>
            {items.mcp.length > 0 && <Note tone="warn" testId="use-mcp-token">{t('use.item.mcpToken', { names: items.mcp.join(', ') })}</Note>}
          </>
        )}
      </div>

      <div className="flex flex-col gap-1.5">
        <span className={head}>{t('use.form.where')}</span>
        <div className="flex flex-wrap items-center gap-2">
          <Segmented<PlacePick> label={t('use.form.where')} showLabel={false} value={place} disabled={busy}
            options={base?.place.kind === 'hidden'
              ? [{ value: 'keep', label: t('use.place.keepHidden') }, { value: 'all', label: t('use.place.all') }]
              : [{ value: 'all', label: t('use.place.all') }, { value: 'channel', label: t('use.place.only') }]}
            onChange={setPlace} />
          {place === 'channel' && (
            <select className={select} aria-label={t('use.pick.channel')} value={channelId} disabled={busy} onChange={(e) => setChannelId(e.target.value)}>
              <option value="">{t('use.pick.channel')}</option>
              {open.map((c) => <option key={c.id} value={c.id}>#{c.name}</option>)}
            </select>
          )}
        </div>
      </div>

      <div className="flex flex-col gap-1.5">
        <span className={head}>{t(again ? 'use.form.pickUntil' : 'use.form.until')}</span>
        <div className="flex flex-wrap items-center gap-2">
          <Segmented<ExpiryPick> label={t('use.form.until')} showLabel={false} value={expiry} disabled={busy}
            options={[
              ...(!again && base?.expiresAt ? [{ value: 'same' as const, label: t('use.until', { day: day(base.expiresAt) }) }] : []),
              { value: 'none', label: t('use.noExpiry') }, { value: '7d', label: t('use.days', { n: 7 }) }, { value: '30d', label: t('use.days', { n: 30 }) }, { value: 'date', label: t('use.pick.date') },
            ]}
            onChange={setExpiry} />
          {expiry === 'date' && <input type="date" aria-label={t('use.pick.date')} value={date} disabled={busy} onChange={(e) => setDate(e.target.value)} className="rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg" />}
        </div>
      </div>

      {list.subscription && <Note>{t('use.form.subscription')}</Note>}
      {preview === 'unknown' && <p className="text-meta text-fg-muted" data-testid="use-preview-unknown">? {t('use.form.previewUnknown')}</p>}
      {preview !== null && preview !== 'unknown' && preview.lowers && effStage !== null && (
        <Note tone="warn" testId="use-lowers">
          {t('use.form.lowers', { who, group: nameOf({ kind: 'group', id: preview.lowers.groupId }), from: t(STAGE_NAME[preview.lowers.from.stage]), to: t(STAGE_NAME[effStage]) })}
        </Note>
      )}
      {stops > 0 && <Note tone="warn" testId="use-stops">{t('use.form.stops', { who, n: stops })}</Note>}

      {dropped.length > 0 && <Note tone="warn" role="alert" testId="use-form-dropped">{t('use.form.dropped', { names: dropped.join(', '), agent: agent.handle })}</Note>}
      {failure && (
        <Note tone={failure === 'busy' ? 'wait' : failure === 'unsure' ? 'unsure' : 'warn'} role="alert" testId="use-form-failed">
          {t(failure === 'busy' ? 'use.fail.busy' : failure === 'unsure' ? 'use.fail.unsure' : failure === 'off' ? 'use.fail.off' : failure === 'changed' ? 'use.fail.changed' : 'use.fail.save')}
          {(failure === 'unsure' || failure === 'changed') && <div className="mt-1"><ActionButton size="sm" onClick={() => { onCancel(); void onReload(); }}>{t('use.reload')}</ActionButton></div>}
        </Note>
      )}
      <div className="flex flex-wrap items-center gap-2 border-t border-border pt-2">
        <p className="min-w-0 flex-1 basis-60 text-meta text-fg-muted" data-testid="use-form-sum">
          {ready ? t('use.form.sum', { who, stage: t(STAGE_NAME[effStage!]), n: countOf(effItems), place: place === 'keep' ? t('use.place.hidden') : placeOf(place === 'all' ? { kind: 'all' } : { kind: 'channel', channelId }) })
            : again && (effStage === null || !itemsReady || !expiryReady) ? t('use.form.needAll') : ''}
        </p>
        <ActionButton disabled={busy} onClick={onCancel}>{t(stops > 0 ? 'use.keep' : 'use.cancel')}</ActionButton>
        <ActionButton variant="primary" data-testid="use-form-save" disabled={!ready} busy={busy} onClick={() => { void submit(); }}>
          {t(failure && failure !== 'unsure' && failure !== 'changed' ? 'use.retry' : stops > 0 ? 'use.form.saveStop' : again ? 'use.form.doAgain'
            : effStage === 3 ? (kind === 'group' ? 'use.form.do3Group' : 'use.form.do3') : base ? 'use.form.save' : 'use.form.do')}
        </ActionButton>
      </div>
    </div>
  );
}
