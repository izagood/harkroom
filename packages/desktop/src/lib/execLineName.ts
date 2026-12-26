/**
 * 연결(실행 자격 줄)을 사람이 알아볼 이름으로 부른다.
 *
 * 서버는 줄을 처음 만들 때 이름을 스스로 짓는다: `<하네스> pool <6자>` · `<하네스> login <6자>` · `API key · <주소> · <8자>`.
 * 그 이름만으로는 무엇인지 알 수 없어, 자동 이름이면 풀 이름·기기 이름·주소로 바꿔 부른다. 사람이 붙인 이름은 그대로 둔다.
 * 임의 글자는 묶음·이름·서비스가 모두 같아 구분이 안 될 때만 뒤에 붙인다.
 * 바꿔 부를 값을 모르면(가려진 풀 이름·못 읽은 기기 이름) 서버 이름 그대로다 — 짐작해 짓지 않는다.
 */
import type { ExecCredentialRow } from './api';

type Row = Pick<ExecCredentialRow, 'id' | 'name' | 'kind' | 'harnesses' | 'poolName' | 'operatorId'>;

const AUTO_POOL = /^\S+ pool ([0-9a-f]{6})$/;
const AUTO_LOGIN = /^\S+ login ([0-9a-f]{6})$/;
const AUTO_KEY = /^API key · (.+) · ([0-9a-f]{8})$/;

/** 자동 이름이면 바꿔 부를 이름과 임의 글자, 아니면 `null`(사람이 붙인 이름이거나 바꿀 값을 모른다). */
function friendly(row: Row, deviceNames: ReadonlyMap<string, string>): { base: string; tag: string } | null {
  if (row.kind === 'pool') {
    const tag = AUTO_POOL.exec(row.name)?.[1];
    return tag && row.poolName ? { base: row.poolName, tag } : null;
  }
  if (row.kind === 'local') {
    const tag = AUTO_LOGIN.exec(row.name)?.[1];
    const device = row.operatorId ? deviceNames.get(row.operatorId) : undefined;
    return tag && device ? { base: device, tag } : null;
  }
  const key = AUTO_KEY.exec(row.name);
  return key ? { base: key[1]!, tag: key[2]! } : null;
}

/** 줄 id → 부를 이름. 겹침은 준 줄 **전체**에서 본다 — 목록마다 따로 보면 같은 줄의 이름이 자리마다 달라진다. */
export function execLineNames(rows: readonly Row[], deviceNames: ReadonlyMap<string, string>): Map<string, string> {
  const parts = rows.map((row) => {
    const f = friendly(row, deviceNames);
    return { id: row.id, base: f?.base ?? row.name, tag: f?.tag ?? null, key: JSON.stringify([row.kind, f?.base ?? row.name, [...row.harnesses].sort()]) };
  });
  const count = new Map<string, number>();
  for (const p of parts) count.set(p.key, (count.get(p.key) ?? 0) + 1);
  return new Map(parts.map((p) => [p.id, p.tag && count.get(p.key)! > 1 ? `${p.base} · ${p.tag}` : p.base]));
}
