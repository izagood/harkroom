/** `GET /accounts/me/provider-usage` 의 가짜 답. 이름·수치는 모두 지어낸 것이다. */
export const NOW = Date.now();
/** 지금에서 `minutes` 분 뒤(음수면 앞)의 ISO 시각. */
export const iso = (minutes: number): string => new Date(NOW + minutes * 60_000).toISOString();

export function acct(account: string, o: { session?: number | null; weekly?: number; fable?: number; group?: number; label?: string | null; failure?: string; ago?: number; resets?: number | null } = {}) {
  const resetsAt = o.resets === null ? null : iso(o.resets ?? 120);
  const w = (n: number, at = resetsAt) => ({ usedPercent: n, resetsAt: at });
  return {
    account, label: o.label === undefined ? `Team ${account}` : o.label, sameGroup: o.group ?? null, failure: o.failure ?? null, readAt: iso(-(o.ago ?? 3)), reportedAt: iso(-1),
    limits: o.session === null ? null : { session: w(o.session ?? 20), weekly: o.weekly === undefined ? null : w(o.weekly, iso(3000)), modelWeekly: o.fable === undefined ? [] : [{ label: 'Fable weekly', ...w(o.fable, iso(3000)) }] },
  };
}
export const pool = (credentialId: string, name: string, accounts: unknown[], accountCount = accounts.length) => ({ credentialId, harness: 'claude-code', pool: name, accountCount, accounts });
export const dev = (operatorId: string, o: Record<string, unknown> = {}) => ({
  operatorId, name: operatorId, label: null, lastSeenAt: iso(-1), online: true, upload: true, canReport: true, refresh: null, pools: [], ...o,
});
export const payload = (devices: unknown[], o: Record<string, unknown> = {}) => ({ devices, enabled: true, needsNotice: false, now: iso(0), ...o });
