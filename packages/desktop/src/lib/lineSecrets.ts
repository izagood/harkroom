import { getController } from '../state/controller';
import type { SecretGrantView, SecretView } from './api';

/**
 * 「실행 줄에서 만든 비밀」(재설계 AG7) — 실행 탭의 「키 넣기」가 만든 비밀(`SecretView.execEntered`)을 화면 두 곳이
 * 같은 눈으로 읽게 하는 헬퍼다. 그 비밀은 키 줄 하나와 수명을 같이하므로 값 바꾸기·주기·거두기는 실행 탭에서만 한다.
 *
 * 새 서버 길은 쓰지 않는다 — 이미 있는 읽기(비밀 목록·부여·허용 줄·키 연결)를 엮을 뿐이다. 줄 번호는 곁들임이라
 * 읽지 못하면(권한·옛 서버) `null` 로 두고 나머지는 그대로 그린다. 값·해시는 어디에도 없다.
 */
export interface LineSecret {
  secret: SecretView;
  /** 그 에이전트에게 간 부여(보통 하나). */
  grants: SecretGrantView[];
  /** 그 에이전트 허용 목록 안의 자리(0 이 맨 앞). 모르면 null. */
  position: number | null;
}

/** 그 에이전트의 허용 줄 가운데 비밀 → 자리. 읽지 못하면 빈 표다. */
async function positionsBySecret(agentId: string): Promise<Map<string, number>> {
  const out = new Map<string, number>();
  try {
    const api = getController().api;
    const [mine, links] = await Promise.all([api.agentExecCredentials(agentId), api.execKeyLinks()]);
    const secretOfLink = new Map(links.map((l) => [l.id, l.secretId ?? null]));
    // 실행 탭(`AgentExecCredentials`)과 같은 순위로 센다 — 서버의 `position` 은 줄을 빼도 다시 매기지 않아 사이가 빌 수
    // 있으므로 원값이 아니라 정렬한 뒤의 자리다. `position` 이 없는 옛 서버는 기본 줄이 맨 앞이다.
    const rows = mine.credentials;
    const canOrder = rows.length > 0 && rows.every((r) => typeof r.position === 'number');
    const ordered = [...rows].sort((a, b) => (canOrder
      ? (a.position as number) - (b.position as number)
      : Number(b.isDefault === true) - Number(a.isDefault === true)));
    ordered.forEach((c, i) => {
      if (c.kind !== 'key' || !c.keyLinkId) return;
      const secretId = secretOfLink.get(c.keyLinkId);
      if (secretId && !out.has(secretId)) out.set(secretId, i);
    });
  } catch { /* 줄 번호 없이 그린다 */ }
  return out;
}

/** 한 에이전트가 받은 「실행 줄에서 만든 비밀」. 표지를 싣지 않는 옛 서버는 빈 목록이다. */
export async function loadLineSecrets(agentId: string): Promise<LineSecret[]> {
  const c = getController();
  const entered = (await c.listSecrets()).secrets.filter((s) => s.execEntered === true);
  if (entered.length === 0) return [];
  const grants = await Promise.all(entered.map((s) => c.listSecretGrants(s.id).catch(() => [] as SecretGrantView[])));
  const mine = entered
    .map((secret, i) => ({ secret, grants: grants[i]!.filter((g) => g.agentId === agentId) }))
    .filter((r) => r.grants.length > 0);
  if (mine.length === 0) return [];
  const positions = await positionsBySecret(agentId);
  return mine
    .map((r) => ({ ...r, position: positions.get(r.secret.id) ?? null }))
    .sort((a, b) => (a.position ?? Number.MAX_SAFE_INTEGER) - (b.position ?? Number.MAX_SAFE_INTEGER) || a.secret.name.localeCompare(b.secret.name));
}

/** 비밀 한 개가 묶인 에이전트와 그 줄 자리(비밀 화면용). 받은 에이전트를 모르면 null. */
export async function lineOfSecret(secretId: string): Promise<{ agentId: string; position: number | null } | null> {
  const grants = await getController().listSecretGrants(secretId).catch(() => [] as SecretGrantView[]);
  const agentId = grants[0]?.agentId;
  if (!agentId) return null;
  return { agentId, position: (await positionsBySecret(agentId)).get(secretId) ?? null };
}
