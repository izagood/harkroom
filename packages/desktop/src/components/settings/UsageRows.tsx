/**
 * 「AI 연결」의 사용량 줄(시안 v6 ①·②·⑥) — 계정 · 5시간 · 주간 · 모델 주간 · 상태. 이 기기의 계정과 다른 기기의 계정이 같은 부품을 쓴다.
 *
 * 색만으로 가르지 않는다: 상태마다 기호와 글자가 서고, 찬 막대는 빗금, 옛 값은 줄무늬다. 넓으면 한 줄, 좁으면 이름·상태 아래로 막대가 내려간다.
 */
import { useEffect, useId, useRef, useState, type ReactNode } from 'react';

import type { Translate } from '../../i18n';
import { useLocale, useT } from '../../i18n/useT';
import { isReset, USAGE_NEAR, type UsageDevice, type UsageLimit, type UsageSource, type ShownStatus, type UsageStatus, type Verdict } from '../../lib/allUsage';
import type { MessageKey } from '../../i18n/en';

const GRID = '@2xl:grid-cols-[minmax(7rem,1.4fr)_minmax(0,1fr)_minmax(0,1fr)_minmax(0,1fr)_7rem_2.75rem]';

/** 마우스가 줄을 지나가기만 할 때 말풍선이 깜빡이지 않게 이만큼 머문 뒤에 띄운다. */
const TIP_DELAY_MS = 300;

/** 20시간 안의 앞날은 시각만, 넘으면 날짜까지. 지난 때는 오늘·어제·날짜로 가른다. */
export function usageTime(at: number, now: number, locale: string, t: Translate): string {
  const clock = new Intl.DateTimeFormat(locale, { hour: 'numeric', minute: '2-digit' }).format(at);
  const dated = () => new Intl.DateTimeFormat(locale, { month: 'numeric', day: 'numeric', hour: 'numeric', minute: '2-digit' }).format(at);
  if (at > now) return at - now <= 20 * 3_600_000 ? clock : dated();
  const day = (ms: number) => { const d = new Date(ms); return Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / 86_400_000; };
  const ago = day(now) - day(at);
  return ago === 0 ? clock : ago === 1 ? t('allUsage.yesterday', { time: clock }) : dated();
}

export const deviceName = (d: UsageDevice, here: string | null, t: Translate): string => (d.id === here ? t('aiConn.thisDevice') : d.name || t('aiConn.unnamedDevice'));

const FAIL: Record<string, MessageKey> = {
  signed_out: 'allUsage.fail.signedOut', rate_limited: 'allUsage.fail.rateLimited', timeout: 'allUsage.fail.timeout',
  network: 'allUsage.fail.network', unsupported: 'allUsage.fail.unsupported',
};
export const failText = (word: string, t: Translate): string => t(Object.hasOwn(FAIL, word) ? FAIL[word]! : 'allUsage.fail.other');

const STATUS: Record<ShownStatus, { icon: string; key: MessageKey; tone: string }> = {
  available: { icon: '✓', key: 'allUsage.status.available', tone: 'text-state-active' },
  near: { icon: '!', key: 'allUsage.status.near', tone: 'text-warning' },
  full: { icon: '✕', key: 'allUsage.status.full', tone: 'text-warning' },
  signedOut: { icon: '⏻', key: 'allUsage.status.signedOut', tone: 'text-warning' },
  needsLogin: { icon: '⏻', key: 'aiConn.needsLogin', tone: 'text-warning' },
  check: { icon: '⏻', key: 'claudeAccounts.signedOut.chipCheck', tone: 'text-warning' },
  stale: { icon: '◷', key: 'allUsage.status.stale', tone: 'text-fg-muted' },
  unknown: { icon: '?', key: 'allUsage.status.unknown', tone: 'text-fg-muted' },
};

export function StatusWord({ status, children }: { status: ShownStatus; children?: ReactNode }) {
  const t = useT();
  const s = STATUS[status];
  return <span className={`whitespace-nowrap text-meta font-semibold ${s.tone}`}><span aria-hidden="true">{s.icon} </span>{t(s.key)}{children}</span>;
}

/** 맨 위 요약 — 상태마다 몇 개인가. 없는 상태는 적지 않는다. */
export function StatusCounts({ statuses }: { statuses: readonly ShownStatus[] }) {
  const shown = (['available', 'near', 'full', 'signedOut', 'needsLogin', 'check'] as const).map((s) => ({ s, n: statuses.filter((x) => x === s).length })).filter((x) => x.n > 0);
  if (shown.length === 0) return null;
  return <p data-testid="usage-counts" className="mb-3 flex flex-wrap gap-x-4 gap-y-1">{shown.map(({ s, n }) => <StatusWord key={s} status={s}> {n}</StatusWord>)}</p>;
}

const limitName = (l: UsageLimit, t: Translate) => (l.kind === 'session' ? t('providerUsage.session') : l.kind === 'weekly' ? t('providerUsage.weekly') : t('providerUsage.modelWeekly', { model: l.model ?? '' }));

/** 칸 이름 줄. 좁으면 막대마다 이름이 서므로 숨긴다. */
export function UsageColumns({ model }: { model: string | null }) {
  const t = useT();
  return (
    <div aria-hidden="true" data-testid="usage-columns" className={`hidden gap-x-3 px-3.5 pb-1.5 text-meta text-fg-muted @2xl:grid ${GRID}`}>
      <span>{t('allUsage.column.account')}</span><span>{t('providerUsage.session')}</span><span>{t('providerUsage.weekly')}</span>
      <span>{model && t('providerUsage.modelWeekly', { model })}</span>
    </div>
  );
}

const HATCH = 'repeating-linear-gradient(135deg, transparent 0 3px, var(--color-surface-raised) 3px 5px)';
const STRIPE = 'repeating-linear-gradient(90deg, transparent 0 4px, var(--color-surface-raised) 4px 6px)';

function LimitBar({ limit, now, stale }: { limit: UsageLimit; now: number; stale: boolean }) {
  const t = useT();
  const reset = isReset(limit, now);
  const pct = Math.round(limit.percent);
  const near = !reset && limit.percent >= USAGE_NEAR;
  return (
    <div data-testid="usage-bar" className="grid min-w-0 grid-cols-[minmax(0,1fr)_auto] items-center gap-x-2 text-meta">
      <span className="text-fg-muted @2xl:sr-only">{limitName(limit, t)}</span>
      <span className={`whitespace-nowrap text-right tabular-nums @2xl:col-start-2 @2xl:row-start-1 @2xl:min-w-[3rem] ${near ? 'font-semibold text-warning' : reset ? 'text-fg-muted' : 'text-fg'}`}>
        {reset ? t('allUsage.reset') : <>{near && <span aria-hidden="true">{pct >= 100 ? '✕ ' : '! '}</span>}{pct}%</>}
      </span>
      <div aria-hidden="true" className={`col-span-2 h-1.5 overflow-hidden rounded-full @2xl:col-span-1 @2xl:col-start-1 @2xl:row-start-1 ${reset ? 'border border-dashed border-border-strong' : 'bg-border'}`}>
        {!reset && <div className={`h-full rounded-full ${near ? 'bg-warning' : stale ? 'bg-fg-subtle' : 'bg-state-active'}`}
          style={{ width: `${Math.max(pct, 1)}%`, ...(near ? { backgroundImage: HATCH } : stale ? { backgroundImage: STRIPE } : {}) }} />}
      </div>
    </div>
  );
}

export interface UsageLineProps extends Omit<Verdict, 'status'> {
  testId?: string;
  status: ShownStatus;
  name: ReactNode;
  /** 읽어 주는 이름이자 말풍선 제목. */
  title: string;
  /** 이름 아래 흐린 한 줄(「linux-2에만」·「work 연결과 같은 구독」). */
  side?: ReactNode;
  limits: readonly UsageLimit[];
  readAt: number | null;
  now: number;
  /** 막대 대신 적을 까닭. */
  why?: ReactNode;
  busy?: boolean;
  email?: string | null;
  readers?: readonly UsageSource[];
  /** 읽은 기기를 모를 때(이 기기만 쟀다) 「이 기기 {시각}」으로 적는다. */
  localRead?: boolean;
  here: string | null;
  /** 한도를 함께 쓰는 다른 연결들. */
  sharedWith?: readonly string[];
  failure?: string | null;
  extra?: ReactNode;
  menu?: ReactNode;
}

/** 계정 한 줄. 줄에 없는 것(초기화 시각·메일·기기마다 읽은 시각)은 줄에 마우스를 올리거나 키보드로 오면 아래에 뜬다. Esc 로 닫는다. */
export function UsageLine(p: UsageLineProps) {
  const t = useT();
  const locale = useLocale();
  const tip = useId();
  const [open, setOpen] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const show = (on: boolean, wait = 0) => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = wait > 0 ? setTimeout(() => setOpen(on), wait) : null;
    if (wait === 0) setOpen(on);
  };
  useEffect(() => () => { if (timer.current !== null) clearTimeout(timer.current); }, []);
  const at = (ms: number) => usageTime(ms, p.now, locale, t);
  const main = p.limits.filter((l) => l.kind !== 'model');
  const models = p.limits.filter((l) => l.kind === 'model');
  const read = p.readers?.length ? p.readers.map((s) => `${deviceName(s.device, p.here, t)} ${at(s.account.readAt!)}`)
    : p.localRead && p.readAt !== null ? [`${t('aiConn.thisDevice')} ${at(p.readAt)}`] : [];
  const facts: { key: string; label: string; value: string }[] = [
    ...(p.email ? [{ key: 'email', label: t('allUsage.tip.email'), value: p.email }] : []),
    ...p.limits.map((l, i) => ({
      key: `l${i}`, label: limitName(l, t),
      value: isReset(l, p.now) ? t('allUsage.resetWaiting') : `${Math.round(l.percent)}% · ${l.resetsAt === null ? t('allUsage.resetUnknown') : t('providerUsage.resetsAt', { time: at(l.resetsAt) })}`,
    })),
    ...(read.length ? [{ key: 'read', label: t('allUsage.tip.read'), value: read.join(' · ') }] : []),
    ...(p.sharedWith?.length ? [{ key: 'same', label: t('allUsage.tip.same'), value: p.sharedWith.map((pool) => t('allUsage.tip.shared', { pool })).join(' · ') }] : []),
  ];
  const lastFailed = p.failure && p.failure !== 'signed_out' && p.limits.length > 0 ? t('allUsage.lastFailed', { reason: failText(p.failure, t) }) : null;
  const hasTip = facts.length > 0 || lastFailed !== null;
  return (
    <div data-testid={p.testId} data-status={p.status} role="group" aria-label={p.title} aria-describedby={open && hasTip ? tip : undefined} tabIndex={hasTip ? 0 : undefined}
      className="relative outline-offset-[-2px]"
      onMouseEnter={() => { if (!open) show(true, TIP_DELAY_MS); }} onMouseLeave={() => show(false)}
      onFocus={(e) => { if (e.target === e.currentTarget) show(true); }} onBlur={() => show(false)}
      onKeyDown={(e) => { if (e.key === 'Escape' && open) { e.preventDefault(); e.stopPropagation(); show(false); } }}>
      <div className={`grid grid-cols-[minmax(0,1fr)_auto_auto] items-center gap-x-3 gap-y-2 px-3.5 py-2.5 ${GRID}`}>
        <div className="min-w-0 [overflow-wrap:anywhere]">
          <div className="font-medium text-fg">{p.name}</div>
          {p.side && <div className="break-keep text-meta text-fg-muted">{p.side}</div>}
        </div>
        <div className="flex flex-col items-end @2xl:order-2 @2xl:items-start">
          {p.busy ? <span className="whitespace-nowrap text-meta font-semibold text-state-active"><span aria-hidden="true">◌ </span>{t('allUsage.reading')}</span> : <StatusWord status={p.status} />}
          {!p.busy && p.until !== null && <span className="text-meta text-fg-muted">{t('allUsage.until', { time: at(p.until) })}</span>}
          {!p.busy && p.status === 'stale' && p.readAt !== null && <span className="text-meta text-fg-muted">{at(p.readAt)}</span>}
        </div>
        <div className="flex justify-end @2xl:order-3">{p.menu}</div>
        {p.why
          ? <div className="col-span-3 break-keep text-meta text-fg-muted @2xl:order-1">{p.why}</div>
          : (
            <div className={`col-span-3 grid grid-cols-[repeat(auto-fit,minmax(6rem,1fr))] gap-3 @2xl:order-1 @2xl:grid-cols-3 ${p.busy ? 'opacity-50' : ''}`}>
              {(['session', 'weekly'] as const).map((k) => { const l = main.find((x) => x.kind === k); return l ? <LimitBar key={k} limit={l} now={p.now} stale={p.status === 'stale'} /> : <span key={k} className="hidden @2xl:block" />; })}
              {models.length > 0 && <div className="grid gap-1">{models.map((l) => <LimitBar key={l.model} limit={l} now={p.now} stale={p.status === 'stale'} />)}</div>}
            </div>
          )}
      </div>
      {p.extra}
      {/* 아래 줄을 덮으므로 마우스를 받지 않는다 — 받으면 덮인 단추를 누를 수 없고, 내려가도 윗줄에 머문 것이 되어 닫히지 않는다. */}
      {open && hasTip && (
        <div id={tip} role="tooltip" data-testid="usage-tip" className="pointer-events-none absolute left-3.5 right-3.5 top-full z-20 -mt-1 max-w-md rounded-card border border-border-strong bg-surface-raised px-3 py-2 text-meta shadow-lg">
          <div className="font-semibold text-fg">{p.title}</div>
          <dl className="mt-1 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 [overflow-wrap:anywhere]">
            {facts.map((f) => <div key={f.key} className="contents"><dt className="text-fg-muted">{f.label}</dt><dd className="text-fg">{f.value}</dd></div>)}
          </dl>
          {lastFailed && <p className="mt-1 text-fg-muted">{lastFailed}</p>}
        </div>
      )}
    </div>
  );
}

/** 연결 머리의 기기들 — 이 기기 ●, 올리는 기기 ▭, 끊김·올리기 꺼짐 ○(점선), 새로고침 중 ◌, 새로 못 읽음 ✕. */
export function DeviceChips({ devices, here, now, failed, uploads }: { devices: readonly UsageDevice[]; here: string | null; now: number; failed: ReadonlySet<string>; /** 올리는 기능이 켜진 서버인가. 꺼졌으면 스위치도 없으므로 「올리기 꺼짐」을 말하지 않는다. */ uploads: boolean }) {
  const t = useT();
  const locale = useLocale();
  const chip = 'inline-flex max-w-full items-center gap-1 rounded-row border px-1.5 text-meta [overflow-wrap:anywhere]';
  return (
    <>
      {devices.map((d) => {
        const mine = d.id === here;
        const name = deviceName(d, here, t);
        const off = uploads && (!d.upload || d.refresh?.state === 'off');
        const reads = d.pools.flatMap((p) => p.accounts).map((a) => a.readAt).filter((x) => x !== null);
        if (mine) return (
          <span key={d.id} className="contents">
            <span className={`${chip} border-state-active font-medium text-state-active`}><span aria-hidden="true">●</span>{t('allUsage.thisDevice')}</span>
            {off && <span className={`${chip} border-dashed border-border-strong text-fg-muted`}><span aria-hidden="true">○</span>{t('allUsage.offHere')}</span>}
          </span>
        );
        const [icon, label, tone] = off ? ['○', t('allUsage.deviceOff', { device: name }), 'border-dashed border-border-strong text-fg-muted']
          : !d.online ? ['○', reads.length ? t('allUsage.deviceOffline', { device: name, time: usageTime(Math.max(...reads), now, locale, t) }) : t('allUsage.deviceGone', { device: name }), 'border-dashed border-border-strong text-fg-muted']
            : d.refresh?.state === 'reading' ? ['◌', `${name} · ${t('allUsage.reading')}`, 'border-state-active text-state-active']
              : failed.has(d.id) ? ['✕', name, 'border-warning-border text-warning'] : ['▭', name, 'border-border text-fg'];
        return <span key={d.id} data-testid={`usage-device-${d.id}`} className={`${chip} ${tone}`}><span aria-hidden="true">{icon}</span>{label}</span>;
      })}
    </>
  );
}

/** 「여유 1/3」. 값을 아는 계정이 하나도 없으면 다 쓴 것처럼 읽히므로 적지 않는다. */
export function PoolAvailable({ statuses }: { statuses: readonly ShownStatus[] }) {
  const t = useT();
  if (statuses.every((s) => s === 'unknown')) return null;
  return <span data-testid="usage-available" className="whitespace-nowrap text-meta text-fg-muted">{t('allUsage.available', { m: statuses.filter((s) => s === 'available').length, n: statuses.length })}</span>;
}
