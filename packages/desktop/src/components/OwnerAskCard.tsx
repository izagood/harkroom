import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import type { MessageRow } from '@harkroom/shared';
import { ApiError, type OwnerApprovalView } from '../lib/api';
import { getController } from '../state/controller';
import { useActiveStore } from '../state/communities';
import { useLocale, useT } from '../i18n/useT';
import type { Translate } from '../i18n';
import { CardFrame } from './CardUi';

/**
 * 소유자 확인 카드 — 소유자 아닌 사람이 시킨 일이 소유자의 비밀을 읽거나 외부 API 를 부르려 할 때 선다.
 *
 * 카드 데이터에는 이름·주소가 없다. 소유자의 화면만 서버에서 따로 받아 그리고, 받은 내용은 이 컴포넌트 밖에 두지 않는다.
 * 허락은 **보인 내용의 해시**와 함께만 보낸다 — 내용이 보인 뒤 0.5초 지나야 눌린다. 거절은 언제나 된다.
 */
export interface OwnerAsk {
  kind: 'secret' | 'api';
  agentId: string; ownerId: string; askerId: string;
  status: string;
  decidedBy: string | null; decidedAt: string | null; grantExpiresAt: string | null; usedAt: string | null;
}

export function readOwnerAsk(meta: Record<string, unknown> | undefined): OwnerAsk | null {
  const p = meta?.permissionRequest as Record<string, unknown> | undefined;
  if (!p || (p.kind !== 'secret' && p.kind !== 'api')) return null;
  const s = (k: string) => (typeof p[k] === 'string' && p[k] ? (p[k] as string) : null);
  return {
    kind: p.kind,
    agentId: s('agentId') ?? '', ownerId: s('ownerAccountId') ?? '', askerId: s('askerAccountId') ?? '',
    status: s('status') ?? 'pending',
    decidedBy: s('decidedBy'), decidedAt: s('decidedAt'), grantExpiresAt: s('grantExpiresAt'), usedAt: s('usedAt'),
  };
}

type Names = Record<string, { displayName?: string | null; handle?: string } | undefined>;
function nameOf(accounts: Names, id: string | null, t: Translate): string {
  const a = id && Object.hasOwn(accounts, id) ? accounts[id] : undefined;
  return a?.displayName || a?.handle || t('common.someone');
}

/** 내용이 보인 뒤 허락이 풀리기까지. */
const UNLOCK_MS = 500;

type Load = { state: 'loading' } | { state: 'ready'; view: OwnerApprovalView } | { state: 'failed'; status: number; code: string };

function whyText(status: number, code: string, t: Translate): string {
  if (status === 0) return typeof navigator !== 'undefined' && navigator.onLine === false ? t('ownerAsk.why.offline') : t('ownerAsk.why.server');
  return status >= 502 && status <= 504 ? t('ownerAsk.why.server') : t('ownerAsk.why.unknown', { code });
}

/** 시킨 사람 — 표시 이름은 겹칠 수 있어 핸들을 같이 적는다. */
function Person({ accounts, id }: { accounts: Names; id: string }) {
  const t = useT();
  const handle = Object.hasOwn(accounts, id) ? accounts[id]?.handle : undefined;
  return <>{nameOf(accounts, id, t)}{handle && <span className="text-fg-muted"> @{handle}</span>}</>;
}

export function OwnerAskCard({ message, ask }: { message: MessageRow; ask: OwnerAsk }) {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  const mine = useActiveStore((s) => s.me?.id === ask.ownerId && s.me?.kind === 'human');
  /** 서버가 이 사람의 것이 아니라고 했다(소유자나 권한이 바뀜) — 다른 사람의 화면으로 그린다. */
  const [gone, setGone] = useState(false);
  const isOwner = mine && !gone;
  const pending = ask.status === 'pending';
  const agent = nameOf(accounts, ask.agentId, t);
  const owner = nameOf(accounts, ask.ownerId, t);
  const asker = <Person accounts={accounts} id={ask.askerId} />;
  return (
    <CardFrame origin="server_grant" grantCaption={t('ownerAsk.caption', { owner })}>
      <section data-testid="owner-ask-card" data-status={ask.status} data-owner={isOwner}>
        <h4 className="text-body font-semibold text-fg">{t(`ownerAsk.${isOwner ? 'ownerTitle' : 'title'}.${ask.kind}`, { agent, owner })}</h4>
        {isOwner
          ? <OwnerPart message={message} ask={ask} pending={pending} asker={asker} onGone={() => setGone(true)} />
          : (
            <>
              <Rows rows={[[t('ownerAsk.askedBy'), asker]]} />
              {pending && (gone
                ? <p role="status" data-testid="owner-ask-gone" className="mt-1.5 text-meta text-fg">{t('ownerAsk.changedHands')}</p>
                : <p data-testid="owner-ask-waiting" className="mt-1.5 text-meta text-fg-muted">{t('ownerAsk.waiting', { owner })}</p>)}
            </>
          )}
        {!pending && <Result ask={ask} who={nameOf(accounts, ask.decidedBy, t)} />}
      </section>
    </CardFrame>
  );
}

function Rows({ rows }: { rows: [string, ReactNode][] }) {
  return (
    <dl className="mt-1.5 grid grid-cols-[max-content_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-body">
      {rows.map(([k, v]) => (
        <div key={k} className="contents">
          <dt className="text-fg-muted">{k}</dt>
          <dd className="min-w-0 text-fg [overflow-wrap:anywhere]">{v}</dd>
        </div>
      ))}
    </dl>
  );
}

/** 주소 — 자르지 않고 줄을 바꾼다. 서버 이름만 굵게. */
function Address({ view }: { view: OwnerApprovalView }) {
  const t = useT();
  const m = /^([a-z]+:\/\/)([^/]*)(.*)$/i.exec(view.url ?? '');
  const query = view.query ?? [];
  return (
    <span className="font-mono text-meta" data-testid="owner-ask-address">
      {view.method} {m ? <>{m[1]}<strong className="font-semibold">{m[2]}</strong>{m[3]}</> : view.url}
      {query.length > 0 && `?${query.map((q) => `${q ?? t('ownerAsk.unnamed')}=•••`).join('&')}`}
    </span>
  );
}

function OwnerPart({ message, ask, pending, asker, onGone }: { message: MessageRow; ask: OwnerAsk; pending: boolean; asker: ReactNode; onGone: () => void }) {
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
    getController().ownerApproval(message.id).then(
      (view) => { if (alive) setLoad({ state: 'ready', view }); },
      (e: unknown) => {
        if (!alive) return;
        if (e instanceof ApiError && e.status === 403) goneRef.current();
        else setLoad({ state: 'failed', status: e instanceof ApiError ? e.status : 0, code: e instanceof ApiError ? e.code : 'failed' });
      },
    );
    return () => { alive = false; };
  }, [message.id, round]);

  const digest = load.state === 'ready' ? load.view.digest : null;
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
    if (!err || err.code === 'already_decided' || err.code === 'already_answered' || err.code === 'request_expired') return;
    if (err.code === 'content_changed') { setNote(t('ownerAsk.contentChanged')); reload(); return; }
    if (err.code === 'owner_changed' || err.status === 403) { onGone(); return; }
    setNote(t('ownerAsk.sendFailed', { why: whyText(err.status, err.code, t) }));
  };

  const ready = load.state === 'ready' ? load.view : null;
  const slot = load.state === 'loading' ? <span className="text-fg-muted">{t('ownerAsk.loading')}</span> : '—';
  const rows: [string, ReactNode][] = [[t('ownerAsk.askedBy'), asker]];
  if (ask.kind === 'secret') rows.push([t('ownerAsk.secret'), ready ? <span className="font-mono">{ready.name}</span> : slot]);
  else {
    rows.push([t('ownerAsk.connection'), ready ? <span className="font-mono">{ready.name}</span> : slot]);
    rows.push([t('ownerAsk.address'), ready ? <Address view={ready} /> : slot]);
  }
  if (pending) rows.push([t('ownerAsk.limit'), t('ownerAsk.limitOnce')]);
  const canAllow = !busy && digest !== null && unlocked === digest;
  const hidden = ready?.query?.length ?? 0;

  return (
    <>
      <Rows rows={rows} />
      {hidden > 0 && <p className="mt-0.5 text-meta text-fg-muted">{t('ownerAsk.hidden', { count: hidden })}</p>}
      {ready && <p className="mt-0.5 text-meta text-fg-muted">{t(`ownerAsk.private.${ask.kind}`)}</p>}
      {load.state === 'failed' && (
        <p role="alert" data-testid="owner-ask-load-failed" className="mt-1.5 text-meta text-fg">
          ⚠ {t(`ownerAsk.loadFailed.${ask.kind}`)} · {whyText(load.status, load.code, t)}{' '}
          <button type="button" data-testid="owner-ask-retry" onClick={reload} className="rounded-sm px-1 underline underline-offset-2 hover:bg-surface-hover">{t('common.retry')}</button>
        </p>
      )}
      {pending && (
        <>
          {ask.kind === 'secret' && <p className="mt-1.5 text-meta text-fg">⚠ {t('ownerAsk.warnSecret')}</p>}
          <div className="mt-2 flex flex-wrap items-center gap-2 text-body">
            <button
              type="button" data-testid="owner-ask-allow" disabled={!canAllow}
              onClick={() => { if (digest) void press(() => getController().approveOwnerApproval(message.id, message.channelId, digest)); }}
              className={`rounded px-2 py-1 font-medium ${canAllow ? 'bg-accent text-fg-on-strong' : 'border border-dashed border-fg-subtle bg-surface-sunken text-fg-muted'}`}
            >{t('ownerAsk.allow')}</button>
            <button
              type="button" data-testid="owner-ask-deny" disabled={busy}
              onClick={() => void press(() => getController().answerAsk(message.id, 'deny', message.channelId))}
              className="rounded border border-fg-subtle bg-surface-raised px-2 py-1 font-medium text-fg hover:bg-surface-hover disabled:opacity-60"
            >{t('ownerAsk.deny')}</button>
            {!ready && <span className="text-meta text-fg-muted">{t(`ownerAsk.locked.${ask.kind}`)}</span>}
          </div>
        </>
      )}
      {note && <p role="alert" data-testid="owner-ask-note" className="mt-1.5 text-meta text-fg">ⓘ {note}</p>}
    </>
  );
}

/** 끝난 카드의 결과 — 내용을 못 받아도 선다. */
function Result({ ask, who }: { ask: OwnerAsk; who: string }) {
  const t = useT();
  const locale = useLocale();
  const at = (iso: string | null) => {
    const d = new Date(iso ?? '');
    return Number.isNaN(d.getTime()) ? '' : d.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' });
  };
  const ranOut = ask.grantExpiresAt !== null && Date.parse(ask.grantExpiresAt) <= Date.now();
  const text =
    ask.status === 'denied' ? t(`ownerAsk.denied.${ask.kind}`, { who, time: at(ask.decidedAt) })
    : ask.status !== 'granted' ? t('ownerAsk.expired')
    : ask.usedAt ? `${t('ownerAsk.allowedUsed', { who, time: at(ask.decidedAt) })} · ${t(`ownerAsk.used.${ask.kind}`, { time: at(ask.usedAt) })}`
    : ranOut ? t('ownerAsk.ranOut')
    : t('ownerAsk.allowed', { who, time: at(ask.decidedAt), until: at(ask.grantExpiresAt) });
  const mark = ask.status === 'denied' ? '✕' : ask.status === 'granted' && (ask.usedAt || !ranOut) ? '✓' : '⏱';
  return <p role="status" data-testid="owner-ask-result" className="mt-1.5 text-meta text-fg">{mark} {text}</p>;
}
