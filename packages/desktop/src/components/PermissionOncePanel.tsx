import { useEffect, useState } from 'react';
import { compareRelease, type MessageRow } from '@harkroom/shared';
import type { OperatorMergeState } from '@harkroom/shared/daemonProtocol';
import type { MergeAccountsView } from '@harkroom/shared/operatorProtocol';
import { getController } from '../state/controller';
import { ApiError } from '../lib/api';
import { useActiveStore } from '../state/communities';
import { useLocale, useT } from '../i18n/useT';
import type { MessageKey } from '../i18n';
import { checkLocalMerge, getLocalMerge, hasOperatorLocalSurface, listLocalAgents } from '../lib/operatorLocal';
import { prUrlOf } from './MergeDenialPanel';
import { errorText } from '../lib/errorText';
import { agoLabel } from '../lib/time';

/**
 * 머지 거절에서 온 권한 카드의 [이번 한 번 머지](스레드 1b75d7a0 ③, designer 시안 merge-once-card).
 *
 * 서버가 거절 기록으로 채운 `meta.permissionRequest.once`(PR·head·사유)가 있을 때만 선다. 기존 [승인](7일)·[거절]은 그 아래
 * `AskCard` 의 선택지 그대로다. 「한 번」을 누르면 계정·CI 칸이 펼쳐진다 — 늘 보이면 7일 승인도 그 계정을 쓰는 것처럼 읽힌다.
 *
 * - 계정은 비워 두는 것이 기본이다(G1) — 에이전트가 도는 오퍼레이터가 그 저장소용 계정을 고른다. 기기와 상관없이 승인할 수 있다.
 *   에이전트가 이 기기에서 돌고 계정 목록이 있을 때만 계정을 골라 고정할 수 있다(선택).
 * - 닿지 않는(✕) 계정은 고를 수 없다(사전 확인에서 반드시 막힌다). 「확인 못 함」은 고를 수 있고 한 줄 경고를 붙인다.
 * - [계정 바꾸기](D4): 에이전트가 이 기기에서 돌지 않으면 서버의 계정 보고(`GET /agents/:id/merge-accounts`, D1)에서 고른다.
 *   로그인 이름은 그 기기 주인에게만 온다 — 없으면 버튼을 끄고 까닭 한 줄. 서버가 그 라우트보다 옛것이면 버튼을 그리지 않는다.
 * - 고른 계정은 저장하지 않는다(`byScope` 는 7일 grant 줄의 것) — 이 PR 한 번만의 선택이다.
 * - 보내는 것은 계정·CI 완화뿐이고 저장소·PR·head 는 서버가 거절 기록에서 가져온다.
 */
export interface PermissionOnceMeta {
  requestId: string; agentId: string; ownerAccountId: string | null; repo: string;
  number: number; headSha: string; reason: 'not_granted' | 'cause_not_human' | 'ci_not_green';
  /** `ci_not_green` 카드의 실패한 체크 이름 — 서버가 거른 값을 여기서 한 번 더 거른다. 텍스트로만 그린다. */
  failedChecks: string[];
  /** `obsolete` — 그 PR 이 머지되거나 닫혀 서버가 카드를 닫았다(스레드 0e30c565 Q3). 결정은 서버가 409 로 받지 않는다. */
  /** `expired` — 서버가 요청 시한이 지나 닫았다(스레드 65f3b26e). `superseded` — 에이전트가 다시 청해 새 카드가 대신했다. 둘 다 버튼을 그리지 않는다. */
  status: 'pending' | 'granted' | 'denied' | 'approved_once' | 'obsolete' | 'expired' | 'superseded';
  obsoleteReason: 'merged' | 'closed' | null;
  decidedBy: string | null;
  approvedOnce: { ghUser: string | null; relaxChecks: boolean; expiresAt: string } | null;
}

/**
 * 체크 이름 거르기(스레드 1fccc9a5, security) — 이름은 PR 작성자가 정할 수 있는 문자열이다. 서버도 거르지만 그리기 전에 다시:
 * 제어(Cc)·서식(Cf, bidi·zero-width) 문자를 빼고, 이름당 80자·20개까지, 빈 것은 버린다.
 */
export function cleanCheckNames(v: unknown): string[] {
  if (!Array.isArray(v)) return [];
  const out: string[] = [];
  for (const n of v) {
    if (typeof n !== 'string') continue;
    const c = n.replace(/[\p{Cc}\p{Cf}\u2028\u2029]/gu, '').trim().slice(0, 80);
    if (c) out.push(c);
    if (out.length >= 20) break;
  }
  return out;
}

export function readPermissionOnce(meta: Record<string, unknown>): PermissionOnceMeta | null {
  const p = meta.permissionRequest as Record<string, unknown> | undefined;
  if (!p || p.kind !== 'merge' || typeof p.requestId !== 'string' || typeof p.agentId !== 'string' || typeof p.target !== 'string') return null;
  const o = p.once as Record<string, unknown> | undefined;
  if (!o || typeof o.number !== 'number' || typeof o.headSha !== 'string') return null;
  const a = p.approvedOnce as Record<string, unknown> | undefined;
  // 상태는 서버 칸(`status`)으로만 읽는다(s216 N14g) — `expiresAt` 을 기기 시계와 견주지 않는다(서버 sweep 이 1분마다 닫는다).
  // `superseded`: 에이전트가 다시 청해 새 카드가 대신했다 — 만료와 다른 끝이라 그대로 둔다(s217 N14h).
  const decided = p.status === 'granted' || p.status === 'denied' || p.status === 'approved_once' || p.status === 'obsolete' || p.status === 'expired' || p.status === 'superseded';
  const status = decided ? p.status as PermissionOnceMeta['status'] : 'pending';
  return {
    requestId: p.requestId, agentId: p.agentId, ownerAccountId: typeof p.ownerAccountId === 'string' ? p.ownerAccountId : null,
    repo: p.target, number: o.number, headSha: o.headSha,
    reason: o.reason === 'cause_not_human' ? 'cause_not_human' : o.reason === 'ci_not_green' ? 'ci_not_green' : 'not_granted',
    failedChecks: o.reason === 'ci_not_green' ? cleanCheckNames(o.failedChecks) : [],
    status, obsoleteReason: status === 'obsolete' ? (p.obsoleteReason === 'closed' ? 'closed' : 'merged') : null, decidedBy: typeof p.decidedBy === 'string' ? p.decidedBy : null,
    approvedOnce: a && (typeof a.ghUser === 'string' || a.ghUser === null) && typeof a.expiresAt === 'string'
      ? { ghUser: typeof a.ghUser === 'string' ? a.ghUser : null, relaxChecks: a.relaxChecks === true, expiresAt: a.expiresAt } : null,
  };
}

/** 머지 계정 보고 라우트가 들어간 서버 릴리스(#1472). 이보다 낮으면 [계정 바꾸기]를 그리지 않는다. */
export const MERGE_ACCOUNTS_SINCE = '0.4.170';

/** 서버 보고의 닿음 가운데 이 저장소에 맞는 줄(`owner/name`, 없으면 `owner/*`)의 것만 이름별로. */
export function reachFromReport(report: NonNullable<MergeAccountsView['report']>, repoKey: string): Record<string, 'ok' | 'no' | 'unknown'> {
  const wild = `${repoKey.split('/')[0]}/*`;
  const out: Record<string, 'ok' | 'no' | 'unknown'> = {};
  for (const scope of [wild, repoKey]) {
    for (const r of report.reach ?? []) {
      if (r.scope !== scope) continue;
      out[r.login] = r.reachable === true ? 'ok' : r.reachable === false ? 'no' : 'unknown';
    }
  }
  return out;
}

type Device = 'checking' | 'here' | 'elsewhere' | 'no-surface';
type Reach = Record<string, 'ok' | 'no' | 'unknown'>;

/**
 * 한 번 승인의 상태·계정 고르기·보내기 — 따로 선 패널(줄 없는 옛 카드)과 줄 카드 안(`OnceCardRows`)이 같이 쓴다.
 * `eagerRemote` — 카드 안의 계정 줄은 서버 보고(D1, 서버 조회뿐이라 gh 를 깨우지 않는다)를 펼치기 전에도 읽는다.
 */
export function useOnceApproval(
  message: Pick<MessageRow, 'meta'> | null, eagerRemote = false,
  /** 묶음 줄처럼 다른 길로 보낼 때(`ask-bundle/answer`). 없으면 카드의 `approve-once`. */
  send?: (body: { ghUser?: string; relaxChecks: boolean; number: number; headSha: string; failedChecks?: string[] }) => Promise<{ approvalExpiresAt?: string }>,
) {
  const t = useT();
  const d = message ? readPermissionOnce(message.meta) : null;
  const me = useActiveStore((s) => s.me);
  const accounts = useActiveStore((s) => s.accounts);
  const [open, setOpen] = useState(false);
  const [device, setDevice] = useState<Device>('checking');
  const [merge, setMerge] = useState<OperatorMergeState | 'error' | null>(null);
  const [reach, setReach] = useState<Reach>({});
  const [ghUser, setGhUser] = useState('');
  const [relax, setRelax] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{ code: string; raw: string } | null>(null);
  const [done, setDone] = useState<PermissionOnceMeta['approvedOnce']>(null);
  const [remote, setRemote] = useState<MergeAccountsView | 'loading' | 'error' | null>(null);
  const [remoteOpen, setRemoteOpen] = useState(false);
  const serverVersion = useActiveStore((s) => s.serverVersion?.version ?? null);
  const remoteSupported = serverVersion !== null && (compareRelease(serverVersion, MERGE_ACCOUNTS_SINCE) ?? -1) >= 0;
  const isOwner = !!d && !!me && d.ownerAccountId === me.id && me.kind === 'human';
  const repoKey = d?.repo.toLowerCase() ?? '';

  // 펼쳤을 때만 오퍼레이터에 묻는다 — 카드가 그려질 때마다 gh 를 깨우지 않게.
  useEffect(() => {
    if (!open || !d) return;
    let alive = true;
    if (!hasOperatorLocalSurface()) { setDevice('no-surface'); return; }
    void (async () => {
      try {
        const local = await listLocalAgents();
        const here = local.communities.some((c) => Object.prototype.hasOwnProperty.call(c.agents, d.agentId));
        if (!alive) return;
        setDevice(here ? 'here' : 'elsewhere');
        if (!here) return;
        const s = await getLocalMerge();
        if (!alive) return;
        setMerge(s);
        try {
          const r = await checkLocalMerge([repoKey]);
          if (!alive) return;
          const byLogin: Reach = {};
          for (const [login, v] of Object.entries(r.reach[repoKey] ?? {})) byLogin[login] = v.status;
          setReach(byLogin);
          // 미리 고르지 않는다 — 비워 두면 오퍼레이터가 이 저장소용 계정(그 줄의 것)을 고른다.
        } catch { /* 닿음을 못 재면 상태 없이 고르게 둔다 */ }
      } catch {
        if (alive) { setDevice('here'); setMerge('error'); }
      }
    })();
    return () => { alive = false; };
  }, [open, d?.agentId, repoKey]); // eslint-disable-line react-hooks/exhaustive-deps

  // 이 기기에서 돌지 않으면(또는 로컬 창구가 없으면) 서버 보고에서 고른다 — 펼쳤을 때만 묻는다.
  const remoteEligible = open && remoteSupported && (device === 'elsewhere' || device === 'no-surface');
  const remoteWanted = remoteEligible || (eagerRemote && remoteSupported && isOwner && d?.status === 'pending');
  useEffect(() => {
    if (!remoteWanted || !d) return;
    let alive = true;
    setRemote('loading');
    getController().getMergeAccounts(d.agentId).then((r) => {
      if (!alive) return;
      setRemote(r);
      // 이 기기에서 잰 닿음이 있으면 그것을 둔다.
      if (r.report) { const rep = r.report; setReach((prev) => (Object.keys(prev).length ? prev : reachFromReport(rep, repoKey))); }
    }, () => { if (alive) setRemote('error'); });
    return () => { alive = false; };
  }, [remoteWanted, d?.agentId, repoKey]); // eslint-disable-line react-hooks/exhaustive-deps

  const ci = d?.reason === 'ci_not_green';
  const submit = async () => {
    if (!d) return;
    setBusy(true); setError(null);
    try {
      // number·headSha 는 이 카드가 보여 준 값 — 서버가 거절 기록과 대조해 다르면 card_stale 로 거절한다(security F1).
      // CI 거절 카드의 뜻은 「CI 무시하고 한 번」 그 자체다 — 체크박스가 아니라 언제나 켠다(서버도 끈 승인은 400).
      const relaxChecks = ci || relax;
      // CI 카드는 보여 준 실패 목록도 대조값으로 보낸다(n1) — 그 사이 목록이 바뀌었으면 서버가 card_stale 로 거절한다.
      const body = { ...(ghUser ? { ghUser } : {}), relaxChecks, number: d.number, headSha: d.headSha, ...(ci ? { failedChecks: d.failedChecks } : {}) };
      const r = await (send ? send(body) : getController().approvePermissionOnce(d.agentId, d.requestId, body));
      setDone({ ghUser: ghUser || null, relaxChecks, expiresAt: r.approvalExpiresAt ?? new Date(Date.now() + 86_400_000).toISOString() });
    } catch (e) {
      setError({ code: e instanceof ApiError ? e.code : 'failed', raw: errorText(e, t) });
    } finally {
      setBusy(false);
    }
  };

  const list = merge && merge !== 'error' ? merge.accounts ?? [] : [];
  const rank = (login: string) => ({ ok: 0, unknown: 1, no: 2 } as const)[reach[login] ?? 'unknown'];
  const sorted = [...list].sort((a, b) => rank(a.login) - rank(b.login));
  const remoteLogins = remote && remote !== 'loading' && remote !== 'error' ? remote.report?.logins ?? null : null;
  const remoteSorted = [...(remoteLogins ?? [])].sort((a, b) => rank(a) - rank(b));
  const remoteBlocked: MessageKey | null = remote === null || remote === 'loading' ? 'mergeOnce.changeLoading'
    : remote === 'error' ? 'mergeOnce.changeFailed'
    : !remote.report ? 'mergeOnce.changeNoReport'
    : !remote.report.logins ? 'mergeOnce.changeNotOwner' : null;
  const mark = (login: string) => (reach[login] === 'ok' ? ' ✓' : reach[login] === 'no' ? ' ✕' : '');

  const reset = () => { setOpen(false); setGhUser(''); setRelax(false); setRemoteOpen(false); };
  return {
    d, ci, isOwner, repoKey, open, setOpen, device, merge, reach, ghUser, setGhUser, relax, setRelax, busy, error, done,
    remote, remoteOpen, setRemoteOpen, remoteSupported, remoteEligible, submit, list, sorted, remoteLogins, remoteSorted, remoteBlocked, mark, reset,
  };
}
export type OnceApproval = ReturnType<typeof useOnceApproval>;

export function PermissionOncePanel({ message }: { message: MessageRow }) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const {
    d, ci, isOwner, open, setOpen, device, merge, reach, ghUser, setGhUser, relax, setRelax, busy, error, done,
    remoteOpen, setRemoteOpen, remoteEligible, submit, list, sorted, remoteLogins, remoteSorted, remoteBlocked, mark,
  } = useOnceApproval(message);
  if (!d) return null;
  const owner = d.ownerAccountId ? accounts[d.ownerAccountId]?.handle ?? '?' : '?';
  const url = prUrlOf({ repo: d.repo, number: d.number });
  const approved = done ?? (d.status === 'approved_once' ? d.approvedOnce : null);
  // 날짜를 붙인 절대 시각 — 「오늘」은 다음 날 틀린다(#1163 n2).
  const when = (iso: string) => new Date(iso).toLocaleString(locale, { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' });

  return (
    <div className="mt-1 rounded border border-border border-l-4 border-warning-border bg-surface-raised p-2 text-meta" data-testid="merge-once-card">
      <div className="break-all font-mono text-body font-semibold text-fg" data-testid="merge-once-repo">{d.repo}</div>
      <dl className="mt-1 grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5">
        <dt className="text-fg-subtle">{t('mergeOnce.pr')}</dt>
        <dd>
          {url ? <a href={url} target="_blank" rel="noreferrer noopener" className="text-accent underline" data-testid="merge-once-pr">#{d.number}</a> : <span>#{d.number}</span>}
          <span className="ml-2 font-mono text-fg-muted" data-testid="merge-once-head">{d.headSha.slice(0, 7)}</span>
        </dd>
        <dt className="text-fg-subtle">{t('mergeOnce.why')}</dt>
        <dd data-testid="merge-once-reason" data-reason={d.reason}>
          {d.reason === 'cause_not_human' ? t('mergeOnce.reasonNotHuman') : ci ? t('mergeOnce.reasonCi') : t('mergeOnce.reasonNotGranted')}
        </dd>
        {ci && (
          <>
            <dt className="text-fg-subtle">{t('mergeOnce.failedChecks')}</dt>
            {d.failedChecks.length > 0 ? (
              <dd data-testid="merge-once-checks">
                <ul className="flex flex-wrap gap-1">
                  {d.failedChecks.map((n) => <li key={n} className="break-all rounded-row bg-surface-sunken px-1 font-mono text-danger">✕ {n}</li>)}
                </ul>
              </dd>
            ) : (
              // 체크가 하나도 보고되지 않은 거절(push 직후 등) — 무엇을 무시하는지 모르는 채 승인하지 않게 알린다. 막지는 않는다(designer s2).
              <dd className="text-warning" data-testid="merge-once-no-checks">{t('mergeOnce.noChecksYet')}</dd>
            )}
          </>
        )}
      </dl>

      {approved && (
        <p className={`mt-2 ${Date.parse(approved.expiresAt) <= Date.now() ? 'text-fg-subtle' : 'text-fg'}`} data-testid="merge-once-approved"
          data-expired={Date.parse(approved.expiresAt) <= Date.now() || undefined}>
          {Date.parse(approved.expiresAt) <= Date.now()
            ? t('mergeOnce.approvedExpired', { login: approved.ghUser ?? t('mergeOnce.operatorAccount') })
            : t(approved.relaxChecks ? 'mergeOnce.approvedRelaxed' : 'mergeOnce.approved', {
              by: d.decidedBy ? accounts[d.decidedBy]?.handle ?? owner : owner, login: approved.ghUser ?? t('mergeOnce.operatorAccount'), until: when(approved.expiresAt),
            })}
        </p>
      )}

      {d.status === 'obsolete' && (
        <p className="mt-2 text-fg-subtle" data-testid="merge-once-obsolete" data-reason={d.obsoleteReason ?? 'merged'}>
          {t(d.obsoleteReason === 'closed' ? 'mergeCard.obsoleteClosed' : 'mergeCard.obsoleteMerged')}
        </p>
      )}

      {!approved && d.status === 'pending' && !isOwner && (
        <p className="mt-1 text-fg-subtle" data-testid="merge-once-owner-only">{t('mergeOnce.ownerOnly', { owner })}</p>
      )}

      {!approved && d.status === 'pending' && isOwner && (
        <div className="mt-2">
          {d.reason === 'cause_not_human' && <p className="mb-1 text-fg-muted" data-testid="merge-once-7day-note">{t('mergeOnce.sevenDayNoHelp')}</p>}
          {!open ? (
            <button type="button" data-testid="merge-once-open" onClick={() => setOpen(true)}
              className="rounded bg-accent px-2 py-1 font-medium text-fg-on-strong">
              {t(ci ? 'mergeOnce.openCi' : 'mergeOnce.open', { n: String(d.number) })}
            </button>
          ) : (
            <div className="space-y-1.5 rounded-row border border-border p-2" data-testid="merge-once-form">
              {device === 'checking' && <p className="text-fg-subtle">{t('mergeOnce.checking')}</p>}
              {device !== 'checking' && (
                <>
                  {device === 'elsewhere' && <p className="text-fg" data-testid="merge-once-elsewhere">{t('mergeOnce.elsewhere')}</p>}
                  {(device === 'no-surface' || (device === 'here' && merge !== null && merge !== 'error' && list.length === 0)) && (
                    <p className="text-fg" data-testid="merge-once-operator-picks">{t('mergeOnce.operatorPicks')}</p>
                  )}
                  {device === 'here' && (merge === null || merge === 'error' || list.length > 0) && (
                  <label className="flex flex-wrap items-center gap-2">
                    <span className="text-fg-muted">{t('mergeOnce.account')}</span>
                    <select data-testid="merge-once-account" value={ghUser} disabled={busy || merge === null || merge === 'error'}
                      onChange={(e) => setGhUser(e.target.value)}
                      className="rounded-row border border-border bg-surface-sunken px-1.5 py-0.5 font-mono text-meta text-fg">
                      <option value="">{t('mergeOnce.pick')}</option>
                      {sorted.map((a) => (
                        <option key={a.login} value={a.login} disabled={reach[a.login] === 'no'}>{a.login + mark(a.login)}</option>
                      ))}
                    </select>
                  </label>
                  )}
                  {device === 'here' && !ghUser && list.length > 0 && <p className="text-fg-subtle" data-testid="merge-once-operator-picks">{t('mergeOnce.operatorPicks')}</p>}
                  {remoteEligible && !remoteOpen && (
                    <div className="flex flex-wrap items-center gap-2">
                      <button type="button" data-testid="merge-once-change-account" disabled={busy || remoteBlocked !== null}
                        onClick={() => setRemoteOpen(true)} className="text-accent underline disabled:text-fg-subtle disabled:no-underline">
                        {t('mergeOnce.changeAccount')}
                      </button>
                      {remoteBlocked && <span className="text-fg-subtle" data-testid="merge-once-change-reason" data-reason={remoteBlocked}>{t(remoteBlocked)}</span>}
                    </div>
                  )}
                  {remoteEligible && remoteOpen && remoteLogins && (
                    <label className="flex flex-wrap items-center gap-2">
                      <span className="text-fg-muted">{t('mergeOnce.remoteAccount')}</span>
                      <select data-testid="merge-once-remote-account" value={ghUser} disabled={busy}
                        onChange={(e) => setGhUser(e.target.value)}
                        className="rounded-row border border-border bg-surface-sunken px-1.5 py-0.5 font-mono text-meta text-fg">
                        <option value="">{t('mergeOnce.pick')}</option>
                        {remoteSorted.map((login) => (
                          <option key={login} value={login} disabled={reach[login] === 'no'}>{login + mark(login)}</option>
                        ))}
                      </select>
                    </label>
                  )}
                  {device === 'here' && merge === 'error' && <p role="alert" className="text-danger">{t('mergeOnce.accountsFailed')}</p>}
                  {ghUser && reach[ghUser] !== 'ok' && (
                    <p className="text-warning" data-testid="merge-once-unknown">{t('mergeOnce.reachUnknown', { login: ghUser })}</p>
                  )}
                  {ci ? (
                    <p className="text-fg" data-testid="merge-once-ci-fixed">{t('mergeOnce.ciFixed')}</p>
                  ) : (
                    <label className="flex items-start gap-2">
                      <input type="checkbox" data-testid="merge-once-relax" checked={relax} disabled={busy} onChange={(e) => setRelax(e.target.checked)} className="mt-0.5" />
                      <span>{t('mergeOnce.relax')}<span className="block text-fg-subtle">{t('mergeOnce.relaxHint')}</span></span>
                    </label>
                  )}
                  <p className="text-fg-subtle">{t('mergeOnce.note')}</p>
                  <div className="flex items-center gap-2">
                    <button type="button" data-testid="merge-once-submit" disabled={busy} onClick={() => void submit()}
                      className="rounded bg-accent px-2 py-1 font-medium text-fg-on-strong disabled:opacity-60">
                      {t(ci ? 'mergeOnce.submitCi' : 'mergeOnce.submit')}
                    </button>
                    <button type="button" className="text-fg-muted underline" onClick={() => setOpen(false)}>{t('mergeOnce.cancel')}</button>
                  </div>
                </>
              )}
            </div>
          )}
        </div>
      )}

      {error && !approved && <OnceError code={error.code} raw={error.raw} />}
    </div>
  );
}

/** 서버 보고에서 이 저장소에 지금 걸린 줄(`owner/name` 이 먼저, 없으면 `owner/*`)과 그 계정. */
export function currentLineOf(report: NonNullable<MergeAccountsView['report']>, repoKey: string): { scope: string; login: string } | null {
  const byScope = report.byScope ?? {};
  for (const scope of [repoKey, `${repoKey.split('/')[0]}/*`]) {
    if (typeof byScope[scope] === 'string') return { scope, login: byScope[scope] };
  }
  return null;
}

/**
 * 줄 카드(`MandateLineBody`) 안의 머지 한 번 칸 — PR·head·사유·실패 체크, 계정 줄, [계정 바꾸기…]를 펼친 고르기, 결과·오류.
 * 버튼([이번 한 번] / [CI 실패 무시하고 이번 한 번])은 카드가 그린다 — 한 카드에 한 번 버튼은 하나다.
 */
export function OnceCardRows({ s, canAct, noRelax = false }: {
  s: OnceApproval; canAct: boolean;
  /** CI 실패 무시를 고르지 못하는 자리(「내 차례」) — 그 선택은 스레드에서만 한다. */
  noRelax?: boolean;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((st) => st.accounts);
  const d = s.d;
  if (!d) return null;
  const url = prUrlOf({ repo: d.repo, number: d.number });
  const owner = d.ownerAccountId ? accounts[d.ownerAccountId]?.handle ?? '?' : '?';
  const approved = s.done ?? (d.status === 'approved_once' ? d.approvedOnce : null);
  const when = (iso: string) => new Date(iso).toLocaleString(locale, { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' });
  const report = s.remote && s.remote !== 'loading' && s.remote !== 'error' ? s.remote.report : null;
  const cur = report ? currentLineOf(report, s.repoKey) : null;
  const reportedMs = report?.reportedAt ? Date.parse(report.reportedAt) : NaN;
  const showAccount = canAct && !approved && d.status === 'pending';
  const sel = (testId: string, logins: string[]) => (
    <label className="flex flex-wrap items-center gap-2">
      <span className="text-fg-muted">{t('mergeOnce.account')}</span>
      <select data-testid={testId} value={s.ghUser} disabled={s.busy} onChange={(e) => s.setGhUser(e.target.value)}
        className="rounded-row border border-border bg-surface-sunken px-1.5 py-0.5 font-mono text-meta text-fg">
        <option value="">{t('mergeOnce.pick')}</option>
        {logins.map((login) => <option key={login} value={login} disabled={s.reach[login] === 'no'}>{login + s.mark(login)}</option>)}
      </select>
    </label>
  );
  return (
    <div className="mt-1.5 text-meta" data-testid="merge-once-card" data-embedded>
      <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5">
        <dt className="text-fg-subtle">{t('mergeOnce.pr')}</dt>
        <dd>
          {url ? <a href={url} target="_blank" rel="noreferrer noopener" className="text-accent underline" data-testid="merge-once-pr">#{d.number}</a> : <span>#{d.number}</span>}
          <span className="ml-2 font-mono text-fg-muted" data-testid="merge-once-head">{d.headSha.slice(0, 7)}</span>
        </dd>
        <dt className="text-fg-subtle">{t('mergeOnce.why')}</dt>
        <dd data-testid="merge-once-reason" data-reason={d.reason}>
          {d.reason === 'cause_not_human' ? t('mergeOnce.reasonNotHuman') : s.ci ? t('mergeOnce.reasonCi') : t('mergeOnce.reasonNotGranted')}
        </dd>
        {s.ci && (
          <>
            <dt className="text-fg-subtle">{t('mergeOnce.failedChecks')}</dt>
            {d.failedChecks.length > 0 ? (
              <dd data-testid="merge-once-checks">
                <ul className="flex flex-wrap gap-1">
                  {d.failedChecks.map((n) => <li key={n} className="break-all rounded-row bg-surface-sunken px-1 font-mono text-danger">✕ {n}</li>)}
                </ul>
              </dd>
            ) : (
              <dd className="text-warning" data-testid="merge-once-no-checks">{t('mergeOnce.noChecksYet')}</dd>
            )}
          </>
        )}
        {showAccount && (
          <>
            <dt className="text-fg-subtle">{t('mergeOnce.rowAccount')}</dt>
            <dd data-testid="merge-once-account-row" className="flex flex-wrap items-baseline gap-x-1 text-fg">
              {s.ghUser
                ? <span data-testid="merge-once-account-pinned">{t('mergeOnce.rowPinned', { login: s.ghUser })}</span>
                : <span>{t('mergeOnce.rowOperatorPicks')}</span>}
              {!s.ghUser && cur && (
                <span data-testid="merge-once-account-current"> · {t('mergeOnce.rowCurrentLine', { scope: cur.scope, login: cur.login })}</span>
              )}
              {!s.ghUser && report && Number.isFinite(reportedMs) && (
                <span className="text-fg-subtle" data-testid="merge-once-reported"> · {t('mergeOnce.rowReported', { ago: agoLabel(reportedMs, Date.now(), locale, t) })}</span>
              )}
              {/* 무엇을 바꾸는지 옆에 있어야 읽힌다 — 버튼 줄이 아니라 계정 줄 끝에 둔다. */}
              {s.isOwner && !s.open && (
                <button type="button" data-testid="merge-once-change-account" onClick={() => s.setOpen(true)}
                  className="ml-auto rounded-sm px-1 text-meta text-fg-subtle underline decoration-dotted underline-offset-2 hover:text-fg-muted">
                  {t('mergeOnce.changeAccount')}
                </button>
              )}
            </dd>
          </>
        )}
      </dl>
      {showAccount && d.reason === 'cause_not_human' && <p className="mt-1 text-fg-muted" data-testid="merge-once-7day-note">{t('mergeOnce.sevenDayNoHelp')}</p>}
      {showAccount && s.open && (
        <div className="mt-1.5 space-y-1.5 rounded-row border border-border p-2" data-testid="merge-once-form">
          {s.device === 'checking' && <p className="text-fg-subtle">{t('mergeOnce.checking')}</p>}
          {s.device === 'here' && (s.merge === null || s.merge === 'error' || s.list.length > 0) && sel('merge-once-account', s.sorted.map((a) => a.login))}
          {s.device === 'here' && s.merge === 'error' && <p role="alert" className="text-danger">{t('mergeOnce.accountsFailed')}</p>}
          {s.device === 'here' && s.merge !== null && s.merge !== 'error' && s.list.length === 0 && (
            <p className="text-fg" data-testid="merge-once-operator-picks">{t('mergeOnce.operatorPicks')}</p>
          )}
          {(s.device === 'elsewhere' || s.device === 'no-surface') && (
            s.remoteSupported && s.remoteLogins
              ? sel('merge-once-remote-account', s.remoteSorted)
              : s.remoteSupported && s.remoteBlocked
                ? <p className="text-fg-subtle" data-testid="merge-once-change-reason" data-reason={s.remoteBlocked}>{t(s.remoteBlocked)}</p>
                : <p className="text-fg" data-testid="merge-once-operator-picks">{t('mergeOnce.operatorPicks')}</p>
          )}
          {s.ghUser && s.reach[s.ghUser] !== 'ok' && <p className="text-warning" data-testid="merge-once-unknown">{t('mergeOnce.reachUnknown', { login: s.ghUser })}</p>}
          {!s.ci && !noRelax && (
            <label className="flex items-start gap-2">
              <input type="checkbox" data-testid="merge-once-relax" checked={s.relax} disabled={s.busy} onChange={(e) => s.setRelax(e.target.checked)} className="mt-0.5" />
              <span>{t('mergeOnce.relax')}<span className="block text-fg-subtle">{t('mergeOnce.relaxHint')}</span></span>
            </label>
          )}
          <button type="button" data-testid="merge-once-cancel" onClick={s.reset} className="text-fg-muted underline">{t('mergeOnce.cancel')}</button>
        </div>
      )}
      {showAccount && s.ci && <p className="mt-1 text-fg-subtle" data-testid="merge-once-ci-fixed">{t('mergeOnce.ciFixed')}</p>}
      {approved && (
        <p className={`mt-1.5 ${Date.parse(approved.expiresAt) <= Date.now() ? 'text-fg-subtle' : 'text-fg'}`} data-testid="merge-once-approved"
          data-expired={Date.parse(approved.expiresAt) <= Date.now() || undefined}>
          {Date.parse(approved.expiresAt) <= Date.now()
            ? t('mergeOnce.approvedExpired', { login: approved.ghUser ?? t('mergeOnce.operatorAccount') })
            : t(approved.relaxChecks ? 'mergeOnce.approvedRelaxed' : 'mergeOnce.approved', {
              by: d.decidedBy ? accounts[d.decidedBy]?.handle ?? owner : owner, login: approved.ghUser ?? t('mergeOnce.operatorAccount'), until: when(approved.expiresAt),
            })}
        </p>
      )}
      {d.status === 'obsolete' && (
        <p className="mt-1.5 text-fg-subtle" data-testid="merge-once-obsolete" data-reason={d.obsoleteReason ?? 'merged'}>
          {t(d.obsoleteReason === 'closed' ? 'mergeCard.obsoleteClosed' : 'mergeCard.obsoleteMerged')}
        </p>
      )}
      {s.error && !approved && <OnceError code={s.error.code} raw={s.error.raw} />}
    </div>
  );
}

function OnceError({ code, raw }: { code: string; raw: string }) {
  const t = useT();
  return <p role="alert" className="mt-1 text-danger" data-testid="merge-once-error" data-code={code} title={raw}>{t(onceErrorKey(code))}</p>;
}

/** 한 번 승인이 거절된 까닭의 문구 — 모르는 코드면 뭉뚱그린 말이다. */
export function onceErrorKey(code: string): MessageKey {
  return code === 'denial_used' || code === 'already_decided' ? 'mergeOnce.errUsed'
    : code === 'denial_expired' || code === 'request_expired' ? 'mergeOnce.errExpired'
    : code === 'card_stale' ? 'mergeOnce.errStale'
    : code === 'head_moved' ? 'mergeOnce.errHeadMoved'
    : code === 'forbidden' ? 'mergeOnce.errForbidden'
    : 'mergeOnce.errFailed';
}
