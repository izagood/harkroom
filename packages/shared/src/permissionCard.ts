import type { GrantPlace } from './permissions.js';

/**
 * 권한 카드 계약(W4b) — 서버가 카드 meta `permissionRequest` 에 적는 위임장·줄 칸과 선택지 id.
 * 화면(데스크톱·모바일)은 이 칸으로 「이 위임장에 줄 하나 더하기」 카드를 그린다. 값은 언제나 서버가 쓴다.
 */

/** 선택지 id. 옛 id(`approve`=7일, `approve_hour`)도 서버가 계속 받는다. */
export const PERMISSION_CARD_OPTION = {
  /** [이 위임장 동안] — 위임장에 줄을 더한다(기한은 같은 결정의 grant 기한). tool·merge 의 주 버튼. */
  approveMandate: 'approve_mandate',
  /** [이번 한 번] — merge: 거절된 이 PR·이 head 1회 / command: 그 명령 1회. */
  approveOnce: 'approve_once',
  /**
   * [이번 턴만] — tool, 위임장이 있을 때(t1). 위임장에 줄을 적되 그 줄은 **이 카드 답이 깨우는 턴** 하나에서만 셸 허락에 실린다
   * (줄 limits `turnCause` = 카드 글, 서버가 채운다). 7일 grant 를 쓰지 않는다.
   */
  approveTurn: 'approve_turn',
  /** [이 스레드로 위임장 만들고 더하기] — 위임 없는 턴의 요청. */
  approveNewMandate: 'approve_new_mandate',
  /**
   * [이 일의 스레드에 더하기] — merge. 카드를 세운 일의 뿌리 위임장에 청한 에이전트의 머지 줄을 더한다. 카드 meta 에는 어느 일인지 싣지 않는다
   * (`permissionRequest.work` 표지만) — 보는 사람마다 `GET /agents/:id/permission-requests/:requestId/work` 로 묻는다.
   */
  approveWork: 'approve_work',
  deny: 'deny',
  /** 옛 id — 7일 승인. 위임이 있으면 `approve_mandate` 와 같다. */
  approveLegacy: 'approve',
  /** 옛 id — command 의 이 스레드 1시간. */
  approveHour: 'approve_hour',
} as const;

export type PermissionCardOptionId = (typeof PERMISSION_CARD_OPTION)[keyof typeof PERMISSION_CARD_OPTION];

export type PermissionCardCap = 'tool' | 'merge' | 'command' | 'bypass';

/**
 * 위임장 칩 — 이름은 그 스레드의 작업 항목 제목, 없으면 소유자 첫 글 앞부분(멘션 뺀 40자).
 * 위임장 뿌리 채널을 카드 채널의 청중이 다 보지 못하면 `name` 은 빈 문자열이다 — 화면은 이름 없이 「🔑 위임장 · 소유자 · 시작일」로 그린다.
 * `ownerId`·`startedAt` 은 W4b 이전 카드에는 없다.
 */
/** `endedAt` — 위임이 끝났으면 그 시각(서버가 열린 카드에 적는다, 3판). */
export interface PermissionCardMandate { id: string; name: string; ownerId?: string; startedAt?: string; endedAt?: string }

/** 선택지 하나가 더할 줄의 한도(미리 보기). 실제 기한은 정할 때 서버가 정한다. */
export interface PermissionCardLineLimits {
  /** 줄이 끝나는 때까지의 길이(ms) — approve_mandate 는 grant 기한(7일), command 는 1시간. */
  untilMs?: number;
  uses?: number;
  pr?: number;
  head?: string;
  ciOverride?: boolean;
  /** t1: 이 카드 답이 깨우는 턴 하나에서만(「이 턴 끝까지」). */
  turn?: boolean;
}

/** 카드가 더할 줄. `limits` 는 선택지 id 마다. */
export interface PermissionCardLine {
  cap: PermissionCardCap;
  scope: string;
  limits: Partial<Record<PermissionCardOptionId, PermissionCardLineLimits>>;
}

/**
 * 권한 카드 거울의 서버 전용 칸(meta `permissionMirror`, W4-2). 원본을 볼 수 있는 거울에만 원본의 once·line·mandate 를 싣는다.
 * 중립 거울(원본 채널을 못 보는 사람이 있을 수 있음)은 링크(`rootId`)만. gh 계정 고르기는 원본에서만 한다.
 */
export interface PermissionMirrorMeta {
  rootId: string;
  neutral: boolean;
  /** 같은 에이전트의 같은 요청이 다른 스레드의 카드에서 기다린다 — 카드가 아니라 상태 한 줄로 그린다. */
  sameRequest?: boolean;
  /** `sameRequest` 일 때 청한 것. */
  target?: string;
  kind?: 'tool' | 'merge' | 'command';
  /** 원본 요청을 정할 사람(에이전트 소유자) — 서버가 원본 요청 행에서 채운 표시용 칸. 답할 자격은 서버가 다시 판정한다. */
  ownerAccountId?: string;
  once?: { number: number; headSha: string; reason: string; failedChecks?: string[] };
  line?: PermissionCardLine;
  /** r5: 본문 속 서버가 쓴 대상 줄 — 줄 상자를 그리는 화면이 본문에서 이 줄 하나만 뺀다. */
  bodyTargetLine?: string;
  /** H4: 원본 요청의 경고 코드(`ToolRuleWarning`) — 줄 상자 안에 문장으로 그린다. */
  warnings?: string[];
  /** H4: 본문 속 서버가 쓴 경고 줄(`⚠ …`) — 경고를 줄 상자에 그리는 화면이 본문에서 이 줄 하나만 뺀다. */
  bodyWarningLine?: string;
  mandate?: PermissionCardMandate;
  /** 시킨 사람(계정 id, null 은 모름)과 명령 카드의 7일 칸 — 원본을 볼 수 있는 거울에만 원본 값 그대로 온다. */
  askerAccountId?: string | null;
  approval?: Record<string, unknown>;
  /** 7일 허락이 묶일 저장소와 위치 — 원본을 볼 수 있는 거울에만 온다. */
  place?: GrantPlace;
  /** 도구 카드에 7일이 없는 까닭의 코드. */
  noWeek?: string;
  /** 원본의 1회 승인(계정 비움)으로 머지했을 때 오퍼레이터가 쓴 gh 이름(래퍼 보고) — 머지 보고 뒤 원본과 함께 적힌다. */
  ghUserUsed?: string;
}
