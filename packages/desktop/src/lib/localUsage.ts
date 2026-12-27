/**
 * 이 기기에서 잰 사용률을 연결 줄에 덧붙일 꼴로 옮긴다 — 한도 종류·풀리는 때·남은 비율.
 * 한도를 다 썼는지는 여기서 정하지 않는다(서버 한도 표지가 정한다). 모르거나 계정마다 다르면 null 이다.
 */
import type { PoolChainEntry } from '@harkroom/shared/claudePoolChain';
import type { ExecCredentialRow } from './api';

export interface RowUsage {
  /** 이 줄의 계정이 모두 같은 창에 걸렸을 때 그 창과 가장 먼저 풀리는 때. */
  spent: { by: 'session' | 'weekly'; until: number } | null;
  /** 가장 여유 있는 계정의 남은 비율(0~100). 하나라도 모르면 null. */
  leftPct: number | null;
}

export interface LocalUsage {
  /** 이 앱이 도는 기기. 모르면 null. */
  operatorId: string | null;
  of(row: ExecCredentialRow, harness: string): RowUsage | null;
}

export function rowUsageOf(entries: readonly PoolChainEntry[]): RowUsage | null {
  const real = entries.filter((e) => e.accounts.length > 0);
  if (real.length === 0) return null;
  const by = real[0]!.exhaustedBy;
  const same = (by === 'session' || by === 'weekly') && real.every((e) => e.status === 'exhausted' && e.exhaustedBy === by && e.unblockAtMs !== null);
  const accounts = real.flatMap((e) => e.accounts);
  const left = accounts.every((a) => a.known)
    ? Math.max(...accounts.map((a) => 100 - Math.max(a.sessionPct ?? 0, a.weeklyPct ?? 0))) : null;
  return {
    spent: same ? { by, until: Math.min(...real.map((e) => e.unblockAtMs!)) } : null,
    leftPct: left === null ? null : Math.round(Math.min(100, Math.max(0, left))),
  };
}
