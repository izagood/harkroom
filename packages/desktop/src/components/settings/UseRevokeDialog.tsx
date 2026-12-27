/**
 * 허용을 거두기 전에 묻는 창. 거둔 뒤의 단계·항목·기한을 먼저 보인다.
 *
 * 앞날은 서버가 셈해 준 것만 그리고, 거둘 때 **본 것을 그대로 돌려보낸다**. 그 사이 늘었으면 서버가 거두지 않고 새 앞날을
 * 주고, 창은 그것을 보이고 다시 묻는다.
 */
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { useItemCount, type UseAfter, type UseAfterRow, type UseGrantView, type UseItems, type UseLevel, type UseRevokeResult, type UseSeen, type UseStopping } from '@harkroom/shared';
import { useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n/en';
import { getController } from '../../state/controller';
import { growthOf, grownRows, levelChange, seenOf, useFailureOf, type Growth, type UseFailure } from '../../lib/useGrants';
import { Overlay } from '../Overlay';
import { ActionButton } from '../ui/ActionButton';
import { growthLines, itemLabels, Note, shortStage, StageChip, useDay, usePlaceName, useSubjectName, useWhyText } from './UseGrantParts';

/** 새 내용이 뜬 뒤 이만큼은 거두기 단추를 잠근다 — 두 번 누르다가 못 보고 넘어가지 않게. */
export const RECHECK_LOCK_MS = 500;

type Mark = 'up' | 'same' | 'down';
const SIGN: Record<Mark, string> = { up: '▲', same: '＝', down: '▼' };
const STAGE_WORD: Record<Mark, MessageKey> = { up: 'use.change.up', same: 'use.change.same', down: 'use.change.down' };
const ITEM_KIND = { secret: 'use.itemKind.secret', api: 'use.itemKind.api', memory: 'use.itemKind.memory', mcp: 'use.itemKind.mcp' } as const satisfies Record<string, MessageKey>;

function ChangeLine({ name, mark, word, children }: { name: MessageKey; mark: Mark; word: MessageKey; children: ReactNode }) {
  const t = useT();
  return (
    <div data-change={name.slice('use.change.'.length)} data-mark={mark} className={`flex items-center gap-2 border-t border-border px-2.5 py-1.5 ${mark === 'up' ? 'bg-warning-surface' : ''}`}>
      <span className="w-12 shrink-0 text-meta text-fg-muted">{t(name)}</span>
      <span className="flex min-w-0 flex-1 flex-wrap items-center gap-x-1.5 gap-y-1 text-fg [overflow-wrap:anywhere]">{children}</span>
      <span className={`shrink-0 text-meta ${mark === 'up' ? 'font-semibold text-warning' : 'text-fg-muted'}`}><span aria-hidden="true">{SIGN[mark]} </span>{t(word)}</span>
    </div>
  );
}

/** 한 자리의 앞뒤. 늘어나는 줄은 주황 바탕과 ▲ 로 적는다. */
function ChangeCard({ title, was, now, gains, ended, why }: {
  title: string; was: UseLevel | null; now: UseLevel | null; gains?: UseAfterRow['gains']; ended: string | null; why: string;
}) {
  const t = useT();
  const day = useDay();
  const date = (l: UseLevel) => (l.expiresAt ? t('use.until', { day: day(l.expiresAt) }) : t('use.noExpiry'));
  const names = (items: UseItems, plus: boolean) => [
    ...items.secrets.map((x) => { const n = t('use.item.secret', { name: x.name }); return x.paused ? t('use.change.paused', { item: n }) : n; }),
    ...itemLabels({ ...items, secrets: [] }, t),
  ].map((x) => (plus ? <b key={`+${x}`}>+ {x}</b> : <span key={x}>{x}</span>));
  const c = now ? levelChange(was, now, gains, ended !== null) : null;
  const still = !!c && c.stage === 'same' && c.items === 'same' && c.expiry === 'same';
  const arrow = <span aria-hidden="true">→</span>;
  const had = was ? useItemCount(was.items) : 0;
  const stage: Mark = c ? c.stage : was ? 'down' : 'same';
  return (
    <li className="overflow-hidden rounded-row border border-border text-sub">
      <p className="px-2.5 py-1.5 font-medium text-fg [overflow-wrap:anywhere]">{title}</p>
      <ChangeLine name="use.change.stage" mark={stage} word={STAGE_WORD[stage]}><StageChip stage={was?.stage ?? null} />{arrow}<StageChip stage={now?.stage ?? null} /></ChangeLine>
      {now && c && !still && (
        <>
          <ChangeLine name="use.change.items" mark={c.items === 'off' ? 'down' : c.items}
            word={c.items === 'up' ? 'use.change.itemsUp' : c.items === 'off' ? 'use.change.itemsOff' : c.items === 'down' ? 'use.change.itemsDown' : 'use.change.same'}>
            {c.items === 'same' ? (had > 0 ? names(now.items, false) : t('use.change.none')) : (
              <>
                {had === 0 ? t('use.change.none') : c.items === 'up' ? names(was!.items, false) : t('use.change.count', { n: had })}
                {arrow}{names(c.kept, false)}{names(c.gained, true)}{c.items === 'off' && <b>{t('use.change.none')}</b>}
              </>
            )}
          </ChangeLine>
          <ChangeLine name="use.change.expiry" mark={c.expiry === 'new' ? 'up' : c.expiry}
            word={c.expiry === 'up' ? 'use.change.expiryUp' : c.expiry === 'new' ? 'use.change.expiryNew' : c.expiry === 'down' ? 'use.change.expiryDown' : 'use.change.same'}>
            {c.expiry === 'same' ? date(now) : <>{was ? date(was) : ended ? t('use.change.ended', { day: day(ended) }) : '—'}{arrow}<b>{date(now)}</b></>}
          </ChangeLine>
        </>
      )}
      <p className="border-t border-border px-2.5 py-1.5 text-meta text-fg-muted">{still ? t('use.change.nothing') : why}</p>
    </li>
  );
}

export function AfterRows({ grant, after }: { grant: UseGrantView; after: UseAfter }) {
  const place = usePlaceName();
  const why = useWhyText();
  if (after.kind !== 'known') return null;
  return (
    <ul data-testid="use-after" className="flex flex-col gap-2">
      {after.rows.map((r) => (
        <ChangeCard key={r.key} title={place(r.place)} was={r.before} now={r.after} {...(r.gains ? { gains: r.gains } : {})}
          ended={grant.expired && r.before === null ? grant.expiresAt : null} why={why(r.why, r.before === null && r.after !== null)} />
      ))}
    </ul>
  );
}

/** 소유자만 거둘 수 있는 줄의 설명 — 누르기 전과 서버가 거절한 뒤에 같이 쓴다. */
export function OwnerOnlyNote({ who, owner, agent }: { who: string; owner: string; agent: string }) {
  const t = useT();
  return <p className="mt-2 text-sub text-fg-muted">{t('use.ownerOnly.how', { owner, who, agent })}</p>;
}

/** 창 머리의 한 문장. 늘어나는 것이 없고 단계도 내려가면 적지 않는다. */
function headline(g: Growth, t: ReturnType<typeof useT>, refused: boolean): string | null {
  const wrap = (what: string) => t(refused ? 'use.revoke.headNow' : 'use.revoke.head', { what });
  const lines = growthLines(g, t);
  const items = itemLabels(g.items, t);
  if (g.revives !== null && !refused) return t('use.revoke.revives');
  const up = g.revives ?? g.rises;
  if (up !== null) return wrap(items.length > 0 ? t('use.grow.stageItems', { stage: shortStage(up, t), items: items.join(', ') }) : lines[0]!);
  if (items.length > 0 && g.expiry && g.top !== null) return t('use.revoke.remainsWider', { stage: shortStage(g.top, t) });
  if (lines.length > 0) return wrap(lines.join(' · '));
  return g.top !== null && g.stays ? t('use.revoke.remains', { stage: shortStage(g.top, t) }) : null;
}

function itemKind(i: UseItems, t: ReturnType<typeof useT>): string {
  const has = [i.secrets.length > 0 && 'secret', i.apis.length > 0 && 'api', i.memory && 'memory', i.mcp.length > 0 && 'mcp'].filter((x) => x !== false) as (keyof typeof ITEM_KIND)[];
  return t(has.length === 1 ? ITEM_KIND[has[0]!] : 'use.itemKind.mixed');
}

export function UseRevokeDialog({ agentId, agentName, ownerName, grant, viewer, onEdit, onReload, onDone, onClose }: {
  agentId: string;
  agentName: string;
  ownerName: string;
  grant: UseGrantView;
  viewer: 'owner' | 'admin';
  onEdit: () => void;
  /** 목록을 다시 읽는다. 앞날도 새로 온다. */
  onReload: () => Promise<void>;
  onDone: (who: string, stopping: UseStopping | null) => void;
  onClose: () => void;
}) {
  const t = useT();
  const name = useSubjectName();
  const place = usePlaceName();
  const why = useWhyText();
  const who = name(grant.subject);
  const [after, setAfter] = useState<UseAfter>(grant.after);
  const [prev, setPrev] = useState<UseAfter | null>(null);
  const [refused, setRefused] = useState(false);
  const [busy, setBusy] = useState(false);
  const [locked, setLocked] = useState(false);
  const [failure, setFailure] = useState<UseFailure | null>(null);
  const safe = useRef<HTMLButtonElement>(null);
  useEffect(() => { safe.current?.focus(); }, []);
  // [다시 확인]으로 목록이 새로 오면 그 앞날을 보인다. 거두기의 답으로 받은 것은 덮지 않는다.
  useEffect(() => { setAfter(grant.after); setPrev(null); }, [grant]);
  useEffect(() => {
    if (!locked) return;
    const timer = setTimeout(() => setLocked(false), RECHECK_LOCK_MS);
    return () => clearTimeout(timer);
  }, [locked, after]);

  const unknown = after.kind === 'unknown';
  // 다시 물을 때는 창을 열 때와 견줘 늘어난 것을 단추에 적는다.
  const growth = growthOf(after.kind === 'known' ? after.rows : [], prev ?? undefined);
  const plain = growthOf(after.kind === 'known' ? after.rows : []);
  const owner = viewer === 'owner';

  const send = async (seen: UseSeen) => {
    setBusy(true); setFailure(null);
    try {
      const r: UseRevokeResult = await getController().revokeUseGrant(agentId, grant.id, seen);
      if (r.outcome === 'revoked') { onDone(who, r.stopping); return; }
      if (r.outcome === 'gone') { onDone(who, null); return; }
      if (r.outcome === 'owner_only') { setAfter(r.after); setRefused(true); return; }
      if (r.outcome === 'more_remains') { setPrev(after); setAfter(r.after); } else { setPrev(null); setAfter({ kind: 'unknown' }); }
      setLocked(true);
    } catch (err) { setFailure(useFailureOf(err)); } finally { setBusy(false); }
  };
  const recheck = async () => {
    setBusy(true); setFailure(null);
    try { await onReload(); } finally { setBusy(false); }
  };

  const title = refused ? t('use.revoke.refusedTitle', { who })
    : prev ? t('use.revoke.changedTitle', { who })
      : t(grant.expired ? 'use.revoke.titleExpired' : 'use.revoke.title', { who });
  const head = headline(plain, t, refused);
  const kind = itemKind(growth.items, t);
  const more = useItemCount(growth.items) > 0;
  const up = growth.revives ?? growth.rises;
  const top = plain.top;
  const confirm = prev
    ? up !== null ? t('use.revoke.doRemains', { stage: shortStage(up, t) }) : more ? t('use.revoke.doMoreItems', { kind }) : growth.expiry ? t('use.revoke.doMoreExpiry') : t('use.revoke.do')
    : growth.revives !== null ? t('use.revoke.doRevive', { stage: shortStage(growth.revives, t) })
      : growth.rises !== null ? t('use.revoke.doRise', { stage: shortStage(growth.rises, t) })
        : more ? t('use.revoke.doItems', { kind })
          : growth.expiry ? t(growth.expiry === 'none' ? 'use.revoke.doExpiryNone' : 'use.revoke.doExpiryLater')
            : head ? t('use.revoke.doOne', { who }) : t('use.revoke.do');
  // 남거나 늘어나는 것이 있을 때, 거두지 않고 낮게 두는 길.
  const lower = !owner || (!head && !prev) || top === null ? null : [
    top === 3 ? t('use.revoke.high') : prev ? (up !== null ? `${t('use.revoke.remains', { stage: shortStage(top, t) })}.` : t('use.revoke.askAgain'))
      : plain.revives !== null ? t('use.revoke.backTo', { stage: shortStage(top, t) }) : null,
    !prev && !grant.expired && grant.place.kind === 'channel' ? t('use.revoke.lowerPlace', { place: place(grant.place) }) : t('use.revoke.lowerInstead'),
  ].filter(Boolean).join(' ');

  return (
    <Overlay label={title} onClose={busy ? () => {} : onClose} align="center" className="w-[32rem]">
      <div data-testid="use-revoke" className="flex max-h-[80vh] flex-col gap-2.5 overflow-y-auto break-keep p-4">
        <h2 className="text-name font-semibold text-fg">{title}</h2>
        {refused ? head && <Note tone="warn" role="alert"><b>{head}</b></Note>
          : unknown ? <Note tone="unsure" role={prev ? 'alert' : undefined}><b>{t('use.revoke.unknownHead')}</b><br />{t(owner ? 'use.revoke.unknownOwner' : 'use.revoke.unknownAdmin', { owner: ownerName })}</Note>
            : prev ? <Note tone="warn" role="alert"><b>{t('use.revoke.changedHead')}</b></Note>
              : head && <Note tone="warn" testId="use-revoke-head"><b>{head}</b></Note>}

        {prev && !refused ? (
          <ul data-testid="use-changed" className="flex flex-col gap-2">
            {grownRows(prev, after).map(({ row, was }) => (
              <ChangeCard key={row.key} title={t('use.revoke.openedNow', { place: place(row.place) })} was={was} now={row.after} ended={null} why={why(row.why, false)} />
            ))}
          </ul>
        ) : <AfterRows grant={grant} after={after} />}

        {refused && <p className="text-sub text-fg-muted">{t('use.revoke.refusedOwner')}</p>}
        {refused || (unknown && !owner) ? <OwnerOnlyNote who={who} owner={ownerName} agent={agentName} /> : (
          <>
            {lower && <p className="text-sub text-fg-muted">{lower}</p>}
            {!grant.expired && !unknown && (
              <div className="grid gap-2 sm:grid-cols-2">
                {([['use.revoke.stops', 'use.revoke.stopsWhat'], ['use.revoke.stays', 'use.revoke.staysWhat']] as const).map(([name, what]) => (
                  <div key={name} className="rounded-row bg-surface-sunken px-2.5 py-2 text-meta text-fg-muted">
                    <p className="font-semibold text-fg">{t(name)}</p>
                    <ul>{t(what).split(' · ').map((x) => <li key={x}>{x}</li>)}</ul>
                  </div>
                ))}
              </div>
            )}
          </>
        )}
        {failure && (
          <Note tone={failure === 'busy' ? 'wait' : failure === 'unsure' ? 'unsure' : 'warn'} role="alert" testId="use-revoke-failed">
            {failure === 'unsure' ? t('use.revoke.unsure') : t(failure === 'busy' ? 'use.revoke.busy' : failure === 'off' ? 'use.fail.off' : 'use.revoke.failed', { who })}
          </Note>
        )}

        <div className="mt-1 flex flex-wrap justify-end gap-2">
          <ActionButton ref={safe} disabled={busy} onClick={onClose}>{t(refused ? 'use.close' : 'use.keep')}</ActionButton>
          {!refused && (unknown || failure === 'unsure') && <ActionButton busy={busy} onClick={() => { void recheck(); }}>{t('use.revoke.recheck')}</ActionButton>}
          {!refused && lower && !unknown && <ActionButton disabled={busy} onClick={onEdit}>{t('use.edit')}</ActionButton>}
          {!refused && (!unknown
            ? <ActionButton variant="danger" data-testid="use-revoke-do" busy={busy} disabled={locked} onClick={() => { void send(seenOf(after)); }}>{failure ? t('use.revoke.again') : confirm}</ActionButton>
            : owner && <ActionButton variant="danger" data-testid="use-revoke-blind" busy={busy} disabled={locked} onClick={() => { void send(null); }}>{t('use.revoke.blind')}</ActionButton>)}
        </div>
      </div>
    </Overlay>
  );
}
