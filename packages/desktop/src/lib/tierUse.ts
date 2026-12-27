/**
 * 「지금 몇 단계를 쓰나」 — 에이전트 설정의 넘어감 알림과 연결 줄 상태가 같은 판정을 쓴다.
 *
 * 서버의 단계 고르기(`cred_tier.rs`)는 「살아 있는 기기 어디서든 한도 없이 쓸 수 있는 줄이 있는 가장 앞 단계」를 고른다.
 * 앱은 그 결과를 받지 않고 재료(줄 상태·한도 표지·기기가 마지막으로 보인 때)만 받으므로 같은 조건을 다시 본다.
 * 재료가 모자라면 짐작하지 않고 `maybe` 로 둔다 — 넘어갔다고도, 넘어가지 않았다고도 말하지 않는다.
 *
 * - 「한도를 다 씀」은 서버 한도 표지로만 정한다. 이 기기의 사용률은 여기 들어오지 않는다.
 * - 한도 표지에는 어느 기기 것인지가 실리지 않는다. 표지를 세울 수 있는 기기가 둘 이상이면 그 줄은 `maybe` 다.
 *   API 키의 한도는 키에 붙으므로 기기 수와 상관없다.
 * - 서버는 2분 넘게 안 보인 기기를 건너뛰지만 줄 상태 답에는 그 조건이 없다. 그래서 기기 목록으로 따로 본다.
 */
import type { ExecCredentialRow, ExecLineStatus } from './api';

/** 서버 `cred_tier.rs` 의 `LIVE_SECS`. */
export const DEVICE_LIVE_MS = 120_000;

/**
 * 서버의 단계 고르기가 그 기기를 살아 있다고 볼까. 목록에 없는 기기는 null(모름).
 * `online` 은 답한 서버 하나가 아는 연결이라 거짓만으로는 꺼졌다고 하지 않는다 — 마지막으로 보인 때도 지나야 한다.
 */
export function deviceLive(
  op: { online: boolean; lastSeenAt?: string | null } | undefined, now: number,
): boolean | null {
  if (!op) return null;
  if (op.online) return true;
  const seen = op.lastSeenAt ? Date.parse(op.lastSeenAt) : NaN;
  return !Number.isNaN(seen) && now - seen <= DEVICE_LIVE_MS;
}

export interface RowUse {
  /** 지금 쓸 수 있나 — `maybe` 는 앱이 알 수 없는 때다. */
  can: 'yes' | 'no' | 'maybe';
  /** 이 줄이 한도로 막힌 것이 확실할 때 서버가 다시 고르기 시작하는 때(ms). */
  limitedUntil: number | null;
  /** 한도를 다 쓴 기기가 있지만 어느 기기인지 모른다. */
  someDeviceLimited: boolean;
  /** 쓸 수 있는 기기가 모두 꺼져 있다. */
  deviceOff: boolean;
  /** 한도 표지는 없지만, 쓸 수 있는 기기 가운데 켜진 것이 확실한 기기가 없고 모르는 기기가 있다. */
  deviceUnknown: boolean;
  /** 이 줄을 쓸 수 있는 기기가 하나뿐이면 그 기기. 이 기기의 사용률을 붙여도 되는지 가른다. */
  soleDevice: string | null;
}

export function rowUse({ row, status, broken, markUntil, limitsKnown, live }: {
  row: Pick<ExecCredentialRow, 'kind' | 'operatorId' | 'presence'>;
  status: ExecLineStatus | undefined;
  /** 한도 말고 다른 까닭으로 못 쓰는 줄(`rowState` 가 ok 가 아님). */
  broken: boolean;
  /** 살아 있는 한도 표지의 때(ms). 없으면 null. */
  markUntil: number | null;
  /** 서버가 한도 표지를 읽었나. */
  limitsKnown: boolean;
  live: (operatorId: string) => boolean | null;
}): RowUse {
  const out = (can: RowUse['can'], over: Partial<RowUse> = {}): RowUse =>
    ({ can, limitedUntil: null, someDeviceLimited: false, deviceOff: false, deviceUnknown: false, soleDevice: null, ...over });

  const listed = status?.devices ?? [];
  const usable = listed.filter((d) => d.usable).map((d) => d.operatorId);
  // 하네스가 안 맞는 줄은 어느 기기에서도 못 쓴다. 그 밖에는 이 에이전트가 돌지 않는 기기에 연결이 살아 있으면
  // 서버가 그 단계에 머문다(그 기기를 기다린다) — 여기서 못 쓴다고 다음 단계로 넘어갔다고 하지 않는다.
  const mismatch = listed.some((d) => d.why === 'harness_mismatch');
  const away = mismatch ? [] : (row.kind === 'pool'
    ? (row.presence ?? []).filter((p) => p.usable !== 0).map((p) => p.operatorId)
    : row.kind === 'local' && row.operatorId ? [row.operatorId] : [])
    .filter((id) => !listed.some((d) => d.operatorId === id) && live(id) !== false);

  if (usable.length === 0) return out(away.length > 0 && listed.length > 0 ? 'maybe' : broken || listed.length > 0 ? 'no' : 'maybe');
  const on = usable.filter((id) => live(id) !== false);
  if (on.length === 0) return out(away.length > 0 ? 'maybe' : 'no', { deviceOff: true });
  const soleDevice = usable.length === 1 && away.length === 0 ? usable[0]! : null;
  if (!limitsKnown) return out('maybe', { soleDevice });

  if (markUntil !== null) {
    // 표지를 세울 수 있었던 기기: 연결이 있는 기기 전부다. 로그아웃됐거나 꺼진 기기의 표지도 남아 있을 수 있다.
    const holders = new Set(row.kind === 'pool' && row.presence
      ? row.presence.map((p) => p.operatorId)
      : listed.filter((d) => d.usable || (d.why !== 'other_device' && d.why !== 'no_pool')).map((d) => d.operatorId));
    const sure = row.kind === 'key' || (row.kind === 'local' && !!row.operatorId) || holders.size <= 1;
    return sure ? out('no', { limitedUntil: markUntil, soleDevice }) : out('maybe', { someDeviceLimited: true });
  }
  return on.some((id) => live(id) === true) ? out('yes', { soleDevice }) : out('maybe', { deviceUnknown: true, soleDevice });
}

/** 다시 써 볼 때와 그 단계(0부터). */
export interface TierRetry { at: number; tier: number }

export type TierUse =
  /** 뒤 단계로 넘어갔다. `only` 는 그 단계에서 쓸 수 있는 줄이 확실히 하나일 때 그 줄. */
  | { kind: 'over'; tier: number; only: string | null; count: number; allLimited: boolean; retry: TierRetry | null }
  | { kind: 'none'; retry: TierRetry | null }
  | { kind: 'unknown' };

/** 넘어가지 않은 것이 확실하면(또는 단계가 하나뿐이라 넘어갈 곳이 없으면) null. */
export function tierUse(tiers: readonly (readonly { id: string; use: RowUse }[])[]): TierUse | null {
  if (tiers.length === 0) return null;
  const retryIn = (upTo: number): TierRetry | null => {
    let best: TierRetry | null = null;
    tiers.slice(0, upTo).forEach((rows, tier) => rows.forEach(({ use }) => {
      if (use.limitedUntil !== null && (best === null || use.limitedUntil < best.at)) best = { at: use.limitedUntil, tier };
    }));
    return best;
  };
  const tier = tiers.findIndex((rows) => rows.some((r) => r.use.can !== 'no'));
  if (tier < 0) return { kind: 'none', retry: retryIn(tiers.length) };
  const open = tiers[tier]!.filter((r) => r.use.can !== 'no');
  if (!open.some((r) => r.use.can === 'yes')) return tiers.length > 1 ? { kind: 'unknown' } : null;
  if (tier === 0) return null;
  return {
    kind: 'over', tier, count: open.length, only: open.length === 1 ? open[0]!.id : null,
    allLimited: tiers.slice(0, tier).every((rows) => rows.every((r) => r.use.limitedUntil !== null)),
    retry: retryIn(tier),
  };
}
