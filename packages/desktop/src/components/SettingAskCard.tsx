import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import type { AutomationTrigger, MessageRow } from '@harkroom/shared';
import { ApiError, type SettingApprovalChange, type SettingApprovalView } from '../lib/api';
import { describeTrigger } from '../lib/automation';
import { getController } from '../state/controller';
import { useActiveStore } from '../state/communities';
import { useLocale, useT } from '../i18n/useT';
import type { Translate } from '../i18n';
import { CardFrame } from './CardUi';

/**
 * 설정 변경의 승인 카드 — 맡긴 에이전트의 변경 가운데 사람이 정해야 하는 것에 선다.
 *
 * 카드 데이터에는 값이 없다. 정하는 사람(설정 변경을 맡긴 사람)의 화면만 서버에서 따로 받아 그리고, 받은 내용은 이 컴포넌트 밖에 두지 않는다.
 * 승인은 **보인 내용의 해시**와 함께만 보낸다 — 내용이 보인 뒤 0.5초 지나야 눌린다. 거절은 언제나 된다.
 */
export interface SettingAsk {
  agentId: string; ownerId: string; status: string; closeReason: string | null;
  decidedBy: string | null; decidedAt: string | null;
}

export function readSettingAsk(meta: Record<string, unknown> | undefined): SettingAsk | null {
  const p = meta?.permissionRequest as Record<string, unknown> | undefined;
  if (p?.kind !== 'setting') return null;
  const s = (k: string) => (typeof p[k] === 'string' && p[k] ? (p[k] as string) : null);
  return {
    agentId: s('agentId') ?? '', ownerId: s('ownerAccountId') ?? '', status: s('status') ?? 'pending',
    closeReason: s('obsoleteReason'), decidedBy: s('decidedBy'), decidedAt: s('decidedAt'),
  };
}

const WHY = ['delete', 'self_change', 'other_delegate', 'pool_crosses', 'model_crosses', 'admin_agent', 'skill_tools', 'skill_flagged', 'not_asked', 'others_spoke'] as const;
const FIELDS = ['handle', 'displayName', 'instructions', 'model', 'pool', 'channels', 'name', 'body', 'trigger', 'channelId', 'debounceSec', 'enabled'] as const;
const ACTIONS = ['agent.created', 'agent.updated', 'agent.deleted', 'channel.member.added', 'channel.member.removed', 'automation.created', 'automation.updated', 'automation.deleted', 'skill.created', 'skill.updated', 'skill.deleted'] as const;
/** 모르는 종류는 서버가 준 이름 그대로 — 새 종류가 먼저 와도 빈칸이 되지 않는다. */
const known = <K extends string>(list: readonly K[], k: string): k is K => (list as readonly string[]).includes(k);
const whyOf = (k: string, t: Translate) => (known(WHY, k) ? t(`settingAsk.why.${k}`) : k);
export const fieldOf = (k: string, t: Translate) => (known(FIELDS, k) ? t(`settingAsk.field.${k}`) : k);
const actionOf = (k: string, t: Translate) => (known(ACTIONS, k) ? t(`settingAsk.action.${k}`) : k);

type Names = Record<string, { displayName?: string | null; handle?: string } | undefined>;
function nameOf(accounts: Names, id: string | null, t: Translate): string {
  const a = id && Object.hasOwn(accounts, id) ? accounts[id] : undefined;
  return a?.displayName || a?.handle || t('common.someone');
}

const DELETE_TITLES = { 'agent.deleted': 'settingAsk.titleDelete', 'automation.deleted': 'settingAsk.titleDeleteAutomation', 'skill.deleted': 'settingAsk.titleDeleteSkill' } as const;
type DeleteAction = keyof typeof DELETE_TITLES;
interface Deleted { name: string; action: DeleteAction }
const isDelete = (c: SettingApprovalChange): c is SettingApprovalChange & { action: DeleteAction } => c.action in DELETE_TITLES;

const UNLOCK_MS = 500;
/** 끝난 것으로 읽는 거절 — 카드의 상태가 곧 바뀌어 온다. */
const SETTLED = ['already_decided', 'already_answered', 'request_expired', 'superseded'];

type Load = { state: 'loading' } | { state: 'ready'; view: SettingApprovalView } | { state: 'failed'; status: number; code: string };

function whyText(status: number, code: string, t: Translate): string {
  if (status === 0 && typeof navigator !== 'undefined' && navigator.onLine === false) return t('settingAsk.fail.offline');
  if (status === 0 || (status >= 502 && status <= 504)) return t('settingAsk.fail.server');
  if (code === 'setting_change_off') return t('settingAsk.fail.off');
  return t('settingAsk.fail.unknown', { code });
}

export function SettingAskCard({ message, ask }: { message: MessageRow; ask: SettingAsk }) {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  const mine = useActiveStore((s) => s.me?.id === ask.ownerId && s.me?.kind === 'human');
  const [gone, setGone] = useState(false);
  // 지우는 카드면 지울 것의 이름. 정하는 사람의 화면만 안다.
  const [deletes, setDeletes] = useState<Deleted | null>(null);
  const decides = mine && !gone;
  const pending = ask.status === 'pending';
  const agent = nameOf(accounts, ask.agentId, t);
  const owner = nameOf(accounts, ask.ownerId, t);
  return (
    <CardFrame origin="server_grant" grantCaption={t('settingAsk.caption', { owner })}>
      <section data-testid="setting-ask-card" data-status={ask.status} data-decides={decides}>
        <h4 className="text-body font-semibold text-fg [overflow-wrap:anywhere]">{decides && deletes !== null ? t(DELETE_TITLES[deletes.action], { agent, name: deletes.name }) : t('settingAsk.title', { agent })}</h4>
        {decides
          ? <DeciderPart message={message} pending={pending} onGone={() => setGone(true)} onDeletes={setDeletes} />
          : pending && (
            <p role={gone ? 'status' : undefined} data-testid="setting-ask-waiting" className="mt-1.5 text-meta text-fg-muted">
              {gone ? t('settingAsk.changedHands') : t('settingAsk.waiting', { owner })}
            </p>
          )}
        {!pending && <Result ask={ask} deleted={decides && deletes !== null} who={nameOf(accounts, ask.decidedBy, t)} />}
      </section>
    </CardFrame>
  );
}

const LONG = 160;
type Line = { mark: '−' | '+'; text: string } | { same: number };
/** 이보다 큰 비교는 하지 않고 사이를 통째로 지움·더함으로 적는다. */
const MAX_CELLS = 1_000_000;
/** 줄 단위로 견줘 바뀐 줄만 낸다. 안 바뀐 줄은 이어진 만큼 수로 접는다. */
export function changedLines(before: string, after: string): { lines: Line[]; total: number; added: number; removed: number } {
  const a = before === '' ? [] : before.split('\n');
  const b = after === '' ? [] : after.split('\n');
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head++;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  const x = a.slice(head, a.length - tail);
  const y = b.slice(head, b.length - tail);
  const w = y.length + 1;
  const small = x.length * y.length <= MAX_CELLS;
  // left[i * w + j]: x[i..] 와 y[j..] 에 차례대로 함께 있는 줄 수.
  const left = new Uint32Array(small ? (x.length + 1) * w : 0);
  if (small) {
    for (let i = x.length - 1; i >= 0; i--) {
      for (let j = y.length - 1; j >= 0; j--) {
        left[i * w + j] = x[i] === y[j] ? left[(i + 1) * w + j + 1]! + 1 : Math.max(left[(i + 1) * w + j]!, left[i * w + j + 1]!);
      }
    }
  }
  const lines: Line[] = [];
  const same = (n: number) => {
    const last = lines.at(-1);
    if (n === 0) return;
    if (last && 'same' in last) last.same += n;
    else lines.push({ same: n });
  };
  same(head);
  let i = 0;
  let j = 0;
  while (i < x.length || j < y.length) {
    if (small && i < x.length && j < y.length && x[i] === y[j]) { same(1); i++; j++; }
    else if (i < x.length && (!small || j >= y.length || left[(i + 1) * w + j]! >= left[i * w + j + 1]!)) lines.push({ mark: '−', text: x[i++]! });
    else lines.push({ mark: '+', text: y[j++]! });
  }
  same(tail);
  const count = (m: string) => lines.filter((l) => 'mark' in l && l.mark === m).length;
  return { lines, total: a.length, added: count('+'), removed: count('−') };
}

export function Value({ v, name, tiered = false }: { v: unknown; name: string; tiered?: boolean }) {
  const t = useT();
  const locale = useLocale();
  const channels = useActiveStore((s) => s.channels);
  if (v === null || v === undefined || v === '' || (Array.isArray(v) && v.length === 0)) return <span className="text-fg-muted">{t('settingAsk.empty')}</span>;
  if (name === 'channels' && Array.isArray(v)) {
    return <>{v.map((id) => channels.find((c) => c.id === id)).map((c) => (c ? `#${c.name}` : t('settingAsk.unknownChannel'))).join(', ')}</>;
  }
  if (name === 'channelId') {
    const c = channels.find((x) => x.id === v);
    return <>{c ? `#${c.name}` : t('settingAsk.unknownChannel')}</>;
  }
  if (name === 'enabled') return <>{t(v === true ? 'settingAsk.on' : 'settingAsk.off')}</>;
  if (name === 'trigger' && typeof v === 'object') return <TriggerText trigger={v as AutomationTrigger} locale={locale} t={t} channels={channels} />;
  if (name === 'pool' && Array.isArray(v)) return <ol className="list-none">{v.map((l, i) => <li key={i}>{lineText(l as PoolLine, tiered, t)}</li>)}</ol>;
  return <>{typeof v === 'string' ? v : JSON.stringify(v)}</>;
}

/** 시작 조건의 요약. 지켜볼 채널은 수가 아니라 이름으로 적는다 — 어느 채널인지가 승인할 내용이다. */
function TriggerText({ trigger, locale, t, channels }: { trigger: AutomationTrigger; locale: string; t: Translate; channels: { id: string; name: string | null }[] }) {
  const watched = trigger.kind === 'failure'
    ? ` · ${trigger.channelIds.map((id) => channels.find((c) => c.id === id)).map((c) => (c ? `#${c.name}` : t('settingAsk.unknownChannel'))).join(', ')}` : '';
  return <>{describeTrigger(trigger, locale, t)}{watched}</>;
}

/** 쓰는 차례의 한 줄. `anyDevice` 는 기기를 정하지 않은 로그인 줄이고, 그 밖의 줄에 `side` 칸이 없으면 정하는 사람의 줄이 아니라 표시를 모르는 것이다. */
interface PoolLine { order: number; name: string; kind?: string; pool?: string; anyDevice?: boolean; side?: 'company' | 'personal' | null }
function lineText(l: PoolLine, tiered: boolean, t: Translate): string {
  const side = l.side === 'company' || l.side === 'personal' ? l.side : l.side === undefined && !l.anyDevice ? 'unknown' : 'none';
  const name = l.anyDevice ? t('execCred.localName') : l.kind === 'local' ? t('settingAsk.deviceLogin', { name: l.name }) : l.pool ? `${l.pool} (${l.name})` : l.name;
  return `${tiered ? `${t('execCred.tier.n', { n: l.order })} ·` : `${l.order}.`} ${name} · ${t(`settingAsk.side.${side}`)}`;
}
/** 한 묶음에 줄이 둘 이상인가 — 그러면 번호가 되풀이되므로 단계로 적는다. */
export const sharesTier = (v: unknown) => Array.isArray(v) && new Set(v.map((l: PoolLine) => l.order)).size < v.length;

function FieldRow({ name, change, skill }: { name: string; change: SettingApprovalChange['fields'][string]; skill: boolean }) {
  const t = useT();
  const { before, after, beforeWithheld } = change;
  const label = skill && name === 'body' ? t('settingAsk.field.skillBody') : fieldOf(name, t);
  const long = [before, after].some((v) => typeof v === 'string' && (v.length > LONG || v.includes('\n')));
  let body: ReactNode;
  if (long || name === 'instructions' || name === 'body') {
    const { lines, total, added, removed } = changedLines(typeof before === 'string' ? before : '', typeof after === 'string' ? after : '');
    body = (
      <>
        {beforeWithheld && <p className="text-meta text-fg-muted">− {t('settingAsk.withheld')}</p>}
        <p data-testid="setting-ask-diff-count" className="text-meta text-fg-muted">
          {total > 0 ? t('settingAsk.diffCount', { total, added, removed }) : t('settingAsk.diffNew', { added })}
        </p>
        <pre className="mt-0.5 max-h-60 overflow-y-auto whitespace-pre-wrap rounded border border-border bg-surface-sunken px-2 py-1 font-mono text-meta text-fg [overflow-wrap:anywhere]" tabIndex={0} aria-label={label}>
          {lines.map((l, i) => ('same' in l
            ? <span key={i} className="block text-fg-muted">… {t('settingAsk.sameLines', { count: l.same })}</span>
            : <span key={i} className={`block ${l.mark === '−' ? 'text-fg-muted' : ''}`}>{l.mark} {l.text}</span>))}
        </pre>
      </>
    );
  } else if (name === 'pool') {
    const tiered = sharesTier(before) || sharesTier(after);
    body = (
      <>
        <p className="text-meta text-fg-muted">{t('settingAsk.now')}</p>
        {beforeWithheld ? <p className="text-fg-muted">{t('settingAsk.withheld')}</p> : <Value v={before} name={name} tiered={tiered} />}
        <p className="mt-1 text-meta text-fg-muted">{t('settingAsk.next')}</p>
        <div className="font-semibold"><Value v={after} name={name} tiered={tiered} /></div>
      </>
    );
  } else {
    body = (
      <span>
        {beforeWithheld ? <span className="text-fg-muted">{t('settingAsk.withheld')}</span> : <Value v={before} name={name} />}
        <span aria-hidden> → </span><span className="sr-only">{t('settingAsk.to')}</span>
        <strong className="font-semibold"><Value v={after} name={name} /></strong>
      </span>
    );
  }
  return (
    <div data-testid={`setting-ask-field-${name}`} className="mt-1 [overflow-wrap:anywhere]">
      <dt className="text-meta text-fg-muted">{label}</dt>
      <dd className="min-w-0 text-body text-fg">{body}</dd>
    </div>
  );
}

function Losses({ losses, pending }: { losses: NonNullable<SettingApprovalView['losses']>; pending: boolean }) {
  const t = useT();
  const n = (v: number | null | undefined) => (typeof v === 'number' ? t('settingAsk.count', { count: v }) : t('settingAsk.unknown'));
  const auto = losses.automations;
  return (
    <div data-testid="setting-ask-losses" className="mt-2 rounded border border-border px-2 py-1.5">
      <p className="text-body font-medium text-fg">▲ {t('settingAsk.irreversible')}</p>
      <dl className="mt-1 grid grid-cols-[max-content_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-body">
        {(['memories', 'tokens', 'secretGrants', 'reservations'] as const).map((k) => (
          <div key={k} className="contents"><dt className="text-fg-muted">{t(`settingAsk.loss.${k}`)}</dt><dd className="min-w-0 text-fg [overflow-wrap:anywhere]">{n(losses[k])}</dd></div>
        ))}
        <dt className="col-span-2 text-fg-muted">{t('settingAsk.loss.automations')}</dt>
        <dd className="col-span-2 min-w-0 text-fg [overflow-wrap:anywhere]">
          {!auto ? t('settingAsk.unknown') : auto.names.length + auto.others === 0 ? n(0) : [...auto.names, ...(auto.others > 0 ? [t('settingAsk.othersAutomations', { count: auto.others })] : [])].join(', ')}
        </dd>
      </dl>
      <p className="mt-1 text-meta text-fg-muted">{t('settingAsk.automationNote')}</p>
      {pending && <p className="mt-1 text-meta text-fg-muted">{t('settingAsk.deleteNote')}</p>}
    </div>
  );
}

function DeciderPart({ message, pending, onGone, onDeletes }: {
  message: MessageRow; pending: boolean; onGone: () => void; onDeletes: (deleted: Deleted | null) => void;
}) {
  const t = useT();
  const [load, setLoad] = useState<Load>({ state: 'loading' });
  const [unlocked, setUnlocked] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const goneRef = useRef(onGone);
  goneRef.current = onGone;
  const reload = useCallback(() => setRound((n) => n + 1), []);

  useEffect(() => {
    let alive = true;
    setLoad({ state: 'loading' });
    getController().settingApproval(message.id).then(
      (view) => { if (alive) setLoad({ state: 'ready', view }); },
      (e: unknown) => {
        if (!alive) return;
        if (e instanceof ApiError && e.status === 403) goneRef.current();
        else setLoad({ state: 'failed', status: e instanceof ApiError ? e.status : 0, code: e instanceof ApiError ? e.code : 'failed' });
      },
    );
    return () => { alive = false; };
  }, [message.id, round]);

  const view = load.state === 'ready' ? load.view : null;
  const digest = view?.digest ?? null;
  const gone = view?.changes.find(isDelete);
  const deletes = gone?.name ?? null;
  const deleteAction = gone?.action ?? null;
  // 그리기 전에 알린다 — 늦으면 지운 카드에 「바꿨다」가 한 번 보인다.
  useLayoutEffect(() => onDeletes(deletes === null || deleteAction === null ? null : { name: deletes, action: deleteAction }), [deletes, deleteAction, onDeletes]);
  useEffect(() => {
    if (!digest) return;
    const timer = setTimeout(() => setUnlocked(digest), UNLOCK_MS);
    return () => { clearTimeout(timer); setUnlocked(null); };
  }, [digest, round]);

  const press = async (send: () => Promise<{ status: number; code: string } | null>) => {
    setBusy(true);
    setNote(null);
    const err = await send();
    setBusy(false);
    if (!err || SETTLED.includes(err.code)) return;
    if (err.code === 'content_changed') { setNote(t('settingAsk.contentChanged')); reload(); return; }
    if (err.code === 'settings_changed') { setNote(t('settingAsk.closed.changed')); return; }
    if (err.code === 'not_delegate') { setNote(t('settingAsk.closed.revoked')); return; }
    if (err.status === 403) { onGone(); return; }
    // 답을 못 받았으면 서버는 끝까지 적용했을 수 있다.
    const unsure = err.status === 0 || err.status >= 500;
    setNote(t(unsure ? 'settingAsk.sendUnsure' : 'settingAsk.sendFailed', { why: whyText(err.status, err.code, t) }));
  };

  const canApprove = !busy && digest !== null && unlocked === digest;
  return (
    <>
      {load.state === 'loading' && <p className="mt-1.5 text-meta text-fg-muted">{t('settingAsk.loading')}</p>}
      {load.state === 'failed' && (
        <p role="alert" data-testid="setting-ask-load-failed" className="mt-1.5 text-meta text-fg">
          ▲ {t('settingAsk.loadFailed')} · {whyText(load.status, load.code, t)}{' '}
          <button type="button" data-testid="setting-ask-retry" onClick={reload} className="rounded-sm px-1 underline underline-offset-2 hover:bg-surface-hover">{t('common.retry')}</button>
        </p>
      )}
      {view && (
        <>
          <p data-testid="setting-ask-why" className="mt-1 text-meta text-fg-muted">{t('settingAsk.whyLabel')} · {view.why.map((w) => whyOf(w, t)).join(' · ')}</p>
          {view.changes.map((c, i) => (
            <div key={i} data-testid="setting-ask-change" className="mt-2 border-t border-border pt-1.5">
              <p className="text-body font-medium text-fg [overflow-wrap:anywhere]">{c.name} · {actionOf(c.action, t)}</p>
              {!isDelete(c) && <dl>{Object.entries(c.fields).map(([k, f]) => <FieldRow key={k} name={k} change={f} skill={c.action.startsWith('skill.')} />)}</dl>}
              {pending && c.speaksAsOwner && <p data-testid="setting-ask-speaks" className="mt-1 text-meta text-fg">▲ {t('settingAsk.speaksAsMe')}</p>}
              {pending && c.confirmsSkill && <p data-testid="setting-ask-confirms" className="mt-1 text-meta text-fg">▲ {t('settingAsk.confirmsSkill')}</p>}
              {pending && c.action === 'skill.deleted' && <p className="mt-1 text-meta text-fg-muted">{t('settingAsk.skillDeleteNote')}</p>}
              {pending && c.action === 'automation.deleted' && <p className="mt-1 text-meta text-fg-muted">{t('settingAsk.automationDeleteNote')}</p>}
            </div>
          ))}
          {view.losses && <Losses losses={view.losses} pending={pending} />}
          {pending && view.pausedSecretGrants > 0 && <p className="mt-1.5 text-meta text-fg">▲ {t('settingAsk.pauses', { count: view.pausedSecretGrants })}</p>}
        </>
      )}
      {pending && (
        <div className="mt-2 flex flex-wrap items-center gap-2 text-body">
          <button
            type="button" data-testid="setting-ask-approve" disabled={!canApprove}
            onClick={() => { if (digest) void press(() => getController().approveSettingApproval(message.id, message.channelId, digest)); }}
            className={`rounded px-2 py-1 font-medium ${canApprove ? 'bg-accent text-fg-on-strong' : 'border border-dashed border-fg-subtle bg-surface-sunken text-fg-muted'}`}
          >{busy ? t('settingAsk.sending') : deletes !== null ? t('settingAsk.approveDelete') : t('settingAsk.approve')}</button>
          <button
            type="button" data-testid="setting-ask-deny" disabled={busy}
            onClick={() => void press(() => getController().answerAsk(message.id, 'deny', message.channelId))}
            className="rounded border border-fg-subtle bg-surface-raised px-2 py-1 font-medium text-fg hover:bg-surface-hover disabled:opacity-60"
          >{t('settingAsk.deny')}</button>
          {!view && <span className="text-meta text-fg-muted">{t('settingAsk.locked')}</span>}
        </div>
      )}
      {pending && note && <p role="alert" data-testid="setting-ask-note" className="mt-1.5 text-meta text-fg">▲ {note}</p>}
    </>
  );
}

function Result({ ask, who, deleted }: { ask: SettingAsk; who: string; deleted: boolean }) {
  const t = useT();
  const locale = useLocale();
  const d = new Date(ask.decidedAt ?? '');
  const time = Number.isNaN(d.getTime()) ? '' : d.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' });
  const [mark, text] =
    ask.status === 'granted' ? ['✓', t(deleted ? 'settingAsk.approvedDelete' : 'settingAsk.approved', { who, time })]
    : ask.status === 'denied' ? ['✗', t('settingAsk.denied', { who, time })]
    : ask.status === 'obsolete' ? ['▲', t(ask.closeReason === 'revoked' ? 'settingAsk.closed.revoked' : 'settingAsk.closed.changed')]
    : ['▲', t('settingAsk.expired')];
  return <p role="status" data-testid="setting-ask-result" className="mt-1.5 text-meta text-fg">{mark} {text}</p>;
}
