/**
 * 「AI 연결」이 연결 상자마다 건네는 사용량 판과, 상자에 들어가는 줄들. 이 기기의 상자와 다른 기기의 상자가 같은 판을 읽는다.
 *
 * 판이 없으면(옛 서버·아직 모름) 상자는 앞 모습 그대로 그린다.
 */
import type { ReactNode } from 'react';

import type { Translate } from '../../i18n';
import { useLocale, useT } from '../../i18n/useT';
import { judge, type AllUsage, type UsageAccount, type UsageLimit, type UsagePoolView, type ShownStatus, type UsageRow } from '../../lib/allUsage';
import { serviceName } from './serviceName';
import { deviceName, failText, UsageLine, usageTime } from './UsageRows';

/** 화면이 가진 계정 하나 — 맨 위 요약과 「새로 읽을 것이 있는가」를 센다. `key` 가 같으면 같은 구독이다. */
export interface CountedAccount { key: string; status: ShownStatus; /** 모델별 한도의 모델 이름들 — 칸 이름에 쓴다. */ models: string[]; /** 이 기기의 계정과 같은 구독일 수 있어 세지 않는 줄. */ twin?: boolean }

export interface UsageBoard {
  usage: AllUsage;
  pools: UsagePoolView[];
  /** 이 앱이 도는 기기. */
  here: string | null;
  now: number;
  /** 새로고침에서 새 값을 못 준 기기. */
  failed: ReadonlySet<string>;
  /** 화면에 선 순서의 연결 id. */
  order: readonly string[];
  /** 데스크톱에서만 — 「실행 기기」를 연다. */
  onOpenDevices?(): void;
}

export const findPool = (b: UsageBoard, id: string | null, harness: string, name: string): UsagePoolView | null =>
  b.pools.find((p) => p.id === id) ?? b.pools.find((p) => p.harness === harness && p.name === name) ?? null;

/** 같은 구독을 가진 연결들의 이름(이 연결은 뺀다). `before` 면 화면에서 이보다 먼저 선 것만. */
export function sharedPools(b: UsageBoard, group: number | null, poolId: string, before = false): string[] {
  if (group === null) return [];
  const at = (id: string) => { const i = b.order.indexOf(id); return i < 0 ? b.order.length : i; };
  return b.pools.filter((p) => p.id !== poolId && p.rows.some((r) => r.group === group) && (!before || at(p.id) < at(poolId)))
    .sort((x, y) => at(x.id) - at(y.id)).map((p) => (p.harness === b.pools.find((q) => q.id === poolId)?.harness ? p.name : `${p.name} · ${serviceName(p.harness ?? '')}`));
}

/** 이 기기의 계정과 한 상자에 선 다른 기기의 줄이 이 기기의 계정과 어떤 사이인가: 번호가 같다 · 이름만 같다 · 이 기기에는 없다 · 견줄 번호가 없어 모른다(기기 이름만 적는다). */
export type RowMark = 'same' | 'maybe' | 'only' | 'device';
const MARK = { same: 'allUsage.sameHere', maybe: 'allUsage.maybeSame', only: 'allUsage.onlyOn' } as const;

/** `sure` 가 거짓이면 견줄 번호가 모자라 「에만」이라고 할 수 없다. */
export function sideOf(b: UsageBoard, row: UsageRow | null, poolId: string, t: Translate, mark?: RowMark, sure = true): string | null {
  if (!row) return null;
  // 이 기기의 계정과 같은 구독이라고 이미 적은 줄에는 다른 연결 이름을 겹쳐 적지 않는다 — 말풍선에 나온다.
  const same = mark === 'same' ? undefined : sharedPools(b, row.group, poolId, true)[0];
  const names = () => [...new Set(row.sources.map((s) => deviceName(s.device, b.here, t)))].join(', ');
  const parts = [mark === 'device' ? names() : mark ? t(MARK[mark], { device: names() }) : sure && row.onlyOn && t('allUsage.onlyOn', { device: deviceName(row.onlyOn, b.here, t) }), same && t('allUsage.sameAs', { pool: same })].filter(Boolean);
  return parts.length ? parts.join(' · ') : null;
}

/** 이 기기가 직접 잰 값과 서버 값 가운데 나중 것. 같은 구독을 다른 기기가 더 늦게 읽었을 수 있다. */
export function newest(local: { limits: UsageLimit[]; readAt: number | null }, row: UsageRow | null, signedOut: boolean, now: number) {
  const fromServer = !!row && row.readAt !== null && row.limits.length > 0 && (local.limits.length === 0 || row.readAt > (local.readAt ?? 0));
  const best = fromServer ? { limits: row.limits, readAt: row.readAt } : local;
  // 스냅샷에 잰 시각이 없는 옛 오퍼레이터의 값은 방금 받은 것으로 본다.
  const readAt = best.readAt ?? (best.limits.length ? now : null);
  return { limits: best.limits, readAt, ...judge(best.limits, readAt, signedOut, now) };
}

export const serverAccount = (b: UsageBoard, poolId: string | null, account: string): { row: UsageRow; account: UsageAccount } | null => {
  for (const row of b.pools.find((p) => p.id === poolId)?.rows ?? []) {
    const s = row.sources.find((x) => x.device.id === b.here && x.account.account === account);
    if (s) return { row, account: s.account };
  }
  return null;
};

export interface Twins { /** 「같은 구독일 수 있다」고 적을 줄. */ marked: ReadonlySet<UsageRow>; /** 그 가운데 세지 않을 줄. */ skipped: ReadonlySet<UsageRow> }

/**
 * 이 기기의 값이 서버에 없으면(올리기를 껐거나 첫 값이 가기 전) 같은 구독인지 견줄 번호가 없어, 다른 기기의 줄이 따로 선다.
 * 번호로 견줄 수 있는 계정과 줄은 부르는 쪽이 먼저 거른다.
 * 이름만으로는 확실하지 않으니 합치지 않고, 이름이 같은 이 기기 계정의 수만큼만 셈에서 뺀다. 줄은 여유 있는 것부터 서 있어
 * 앞에서부터 빼면 없는 여유를 있다고 하지 않는다.
 */
export function findTwins(unmatched: readonly (string | null | undefined)[], others: readonly UsageRow[]): Twins {
  const left = new Map<string, number>();
  for (const n of unmatched) { const name = n?.trim(); if (name) left.set(name, (left.get(name) ?? 0) + 1); }
  const marked = new Set<UsageRow>();
  const skipped = new Set<UsageRow>();
  for (const r of others) {
    const n = r.label === null ? undefined : left.get(r.label);
    if (n === undefined) continue;
    marked.add(r);
    if (n > 0) { skipped.add(r); left.set(r.label!, n - 1); }
  }
  return { marked, skipped };
}

/** 다른 기기에만 있는 계정의 줄들. */
export function RemoteRows({ board, pool, rows, marks }: { board: UsageBoard; pool: UsagePoolView; rows: readonly UsageRow[]; marks?: ReadonlyMap<UsageRow, RowMark> }) {
  const t = useT();
  const locale = useLocale();
  return (
    <>
      {rows.map((r) => {
        const name = `${r.label ?? t('allUsage.unnamed')}${r.ordinal === null ? '' : ` (${r.ordinal})`}`;
        const at = r.sources[0]!;
        const failure = [...r.sources].sort((a, b) => (b.account.readAt ?? 0) - (a.account.readAt ?? 0))[0]!.account.failure;
        const why = r.status === 'signedOut' ? t('allUsage.signInOn', { device: deviceName(at.device, board.here, t) })
          : r.limits.length > 0 ? null : failure ? t('allUsage.readFailed', { reason: failText(failure, t) }) : t('allUsage.noReading');
        // 「옛 값」은 상태 아래에 시각이 이미 선다.
        const missed = !r.notUpdated || r.readAt === null ? null : r.status === 'stale' ? t('allUsage.notUpdatedStale') : t('allUsage.notUpdated', { time: usageTime(r.readAt, board.now, locale, t) });
        return (
          <UsageLine key={r.key} testId={`usage-remote-${r.key}`} name={name} title={name} status={r.status} until={r.until} limits={r.limits} readAt={r.readAt} readers={r.readers} now={board.now} here={board.here} why={why} failure={failure}
            busy={r.sources.some((s) => s.device.refresh?.state === 'reading')} sharedWith={sharedPools(board, r.group, pool.id)}
            side={[sideOf(board, r, pool.id, t, marks?.get(r)), missed].filter(Boolean).join(' · ') || null} />
        );
      })}
    </>
  );
}

/** 값이 하나도 없는 연결이 왜 비었는지. 기기마다 까닭이 다르면 사람이 고칠 수 있는 것부터 적는다. */
export function PoolWhy({ board, pool, openDevices }: { board: UsageBoard; pool: UsagePoolView | null; openDevices?: ReactNode }) {
  const t = useT();
  // 꺼진 서버에서는 어느 기기도 올리지 않는다 — 기기의 스위치나 버전을 까닭으로 들지 않는다.
  const all = board.usage.enabled === false ? [] : pool?.devices ?? [];
  const n = (d: (typeof all)[number]) => deviceName(d, board.here, t);
  const off = all.filter((d) => !d.upload);
  const old = all.filter((d) => d.upload && d.online && d.canReport === false);
  const file = all.filter((d) => d.upload && d.refresh?.state === 'off');
  const gone = all.filter((d) => d.upload && !d.online);
  const allOff = all.length > 0 && off.length === all.length;
  const lines = allOff ? off.map((d) => t('allUsage.switchedOff', { device: n(d) }))
    : board.usage.needsNotice ? [t('allUsage.afterNotice')]
      : old.length ? old.map((d) => t('allUsage.update', { device: n(d) }))
        : file.length ? file.map((d) => t('allUsage.fileOff', { device: n(d) }))
          : pool?.harness && pool.harness !== 'claude-code' ? [t('poolCard.usageUnknown')]
            : gone.length ? gone.map((d) => t('allUsage.onReconnect', { device: n(d) })) : [t('allUsage.noReading')];
  return (
    <div data-testid="usage-why" className="flex flex-wrap items-center justify-between gap-2 break-keep px-3.5 py-2.5 text-meta text-fg-muted">
      <div className="min-w-0 [overflow-wrap:anywhere]">{pool?.accountCount ? <span className="font-medium text-fg">{t('aiConn.accounts', { count: pool.accountCount })}</span> : null}{lines.map((l) => <div key={l}>{l}</div>)}</div>
      {allOff && openDevices}
    </div>
  );
}

/** 맨 위 요약에 셀 계정들 — 같은 구독은 연결이 여럿이어도 하나다. */
export const countedOf = (r: UsageRow): CountedAccount => ({ key: r.group === null ? r.key : `g${r.group}`, status: r.status, models: modelsOf(r.limits) });
export const modelsOf = (limits: readonly UsageLimit[]): string[] => limits.flatMap((l) => (l.kind === 'model' && l.model ? [l.model] : []));
