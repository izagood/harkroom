/**
 * 「실제로 쓰는 순서」 — 선호 연결과 「쓰는 차례」의 단계를 합친 순서. 서버의 고르기(`cred_tier.rs`)와 같은 규칙이다.
 *
 * - 선호를 정했으면 그 종류의 연결을 단계 순서대로 먼저 쓰고, 모두 쓸 수 없을 때만 나머지를 단계 순서대로 쓴다.
 * - 정하지 않았거나 그 종류의 연결이 하나도 없으면 단계 순서 그대로다. 같은 단계 안에서는 구독이 API 키보다 먼저다.
 */
import type { CredentialPreferenceKind, ExecCredentialRow } from './api';

/** 연결의 종류 — 기기 로그인은 구독으로 친다. */
export const prefKindOf = (row: Pick<ExecCredentialRow, 'kind'>): CredentialPreferenceKind => (row.kind === 'key' ? 'api_key' : 'subscription');

/** 순서의 한 칸 — 이 안에서는 서버가 그때그때 고른다. */
export interface UseStep { kind: CredentialPreferenceKind; ids: string[]; preferred: boolean }

export function orderSteps(
  groups: readonly (readonly string[])[],
  rows: ReadonlyMap<string, Pick<ExecCredentialRow, 'kind'>>,
  pref: CredentialPreferenceKind | null,
): UseStep[] {
  const inTier = (kind: CredentialPreferenceKind) => groups.map((g) => g.filter((id) => { const r = rows.get(id); return r !== undefined && prefKindOf(r) === kind; }));
  const lines = { subscription: inTier('subscription'), api_key: inTier('api_key') };
  const step = (kind: CredentialPreferenceKind, tier: number, preferred: boolean): UseStep[] => {
    const ids = lines[kind][tier]!;
    return ids.length > 0 ? [{ kind, ids, preferred }] : [];
  };
  if (pref !== null && lines[pref].some((ids) => ids.length > 0)) {
    const rest = pref === 'api_key' ? 'subscription' : 'api_key';
    return [...groups.flatMap((_, i) => step(pref, i, true)), ...groups.flatMap((_, i) => step(rest, i, false))];
  }
  return groups.flatMap((_, i) => [...step('subscription', i, false), ...step('api_key', i, false)]);
}
