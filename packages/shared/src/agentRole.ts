/**
 * 에이전트의 역할(마이그레이션 342) — 사람이 「이 범위의 일은 시키지 않아도 해도 된다」고 맡긴 것. **적어 두기만 한다**: 권한을 묻는
 * 방식은 이 값을 읽지 않는다(`usedForDecisions`).
 *
 * 무엇을 볼 수 있고 고칠 수 있는지는 서버가 정해 싣는다(`canEdit`·`canRevoke`·`hiddenChannels`). 길이 없는 서버는 404 다.
 */
export type RoleKind = 'personal' | 'team';
export type RoleStart = 'schedule' | 'automation';
/** 역할로 스스로 시작한 다른 에이전트가 넘긴 일을 누구에게서 받나. */
export type RoleAccept = 'none' | 'same_owner' | 'team_members' | 'listed';
export type RoleStopped = 'granter_gone' | 'granter_guest' | 'owner_changed' | 'group_gone';

/** 사람이 적는 칸. 빈 배열은 「전부」가 아니라 「없음」이다. */
export interface RoleFields {
  duty: string;
  kind: RoleKind;
  /** 팀이면 그 사람 그룹, 비서면 `null`. */
  groupId: string | null;
  channelIds: string[];
  repos: string[];
  connectorIds: string[];
  starts: RoleStart[];
  /** `null` 은 「아직 고르지 않음」이다 — 직접 고른 `none` 과 똑같이 아무에게서도 받지 않지만, 화면은 둘을 가른다. */
  acceptFrom: RoleAccept | null;
  acceptAgentIds: string[];
}

export interface RoleView extends RoleFields {
  version: number;
  grantedBy: string | null;
  grantedAt: string;
  /** 서버가 읽은 답 — 고르지 않았으면 `none`. */
  accepts: RoleAccept;
  /** 보는 사람이 볼 수 없는 채널의 수. */
  hiddenChannels: number;
  /** 보는 사람이 볼 수 없는 연결의 수. */
  hiddenConnectors: number;
  /** 맡긴 뒤 지시문이 바뀌었다. 역할은 그대로다. */
  instructionsChanged: boolean;
  stopped: RoleStopped | null;
}

/** 최근 기록과 지시문에서 가져온 초안. 저장하기 전에는 효력이 없다. 직접 골라야 하는 칸은 여기 없다. */
export interface RoleDraft { duty: string; channelIds: string[]; hiddenChannels: number; repos: string[] }

export interface RoleAnswer {
  role: RoleView | null;
  /** 역할이 없을 때, 마지막 역할이 언제 누구 손에 닫혔나. */
  last: { closedBy: string | null; closedAt: string; reason: 'revoked' | 'owner_changed' | 'replaced' | 'agent_deleted' } | null;
  usedForDecisions: boolean;
  canEdit: boolean;
  canRevoke: boolean;
  /** 이 에이전트가 허락받은 API 연결 — 「접속할 곳」에서 고를 수 있는 것. */
  connectors: { id: string; name: string }[];
  /** 허락받았지만 보는 사람이 볼 수 없는 연결의 수. 고를 수 없다. */
  hiddenConnectors: number;
  draft: RoleDraft | null;
}

/** `seen` 은 화면이 본 판(없던 화면이면 `null`)이다. 그사이 바뀌었으면 409 `role_changed`. */
export type RoleWrite = RoleFields & { seen: number | null };
