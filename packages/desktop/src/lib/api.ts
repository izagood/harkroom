import type { ExternalAgentView } from './externalAgents';
import type { OperatorKnownState } from './autoRegisterOperator';
import type { AgentBackground, AgentCleanup, BackgroundChange, CleanupSchedule, RevertResult } from './memoryCleanupSettings';
import type { DeviceRunner } from './deviceRunner';
import type { AgentActivityView as VisibleTurn } from '@harkroom/shared';
import type { AgentActivityView, AgentStateView } from './agentStates';
import type {
  AutomationEditView, AutomationIngressIssued, AutomationRunView, AutomationTrigger, AutomationView,
  McpServerRow, AccountStatus, AddTeamToChannelResult, AgentConfig, AgentDefaults, AgentSessionView,
  AgentModelOptions, AgentModelPick, ThreadAgentModelView, ThreadPlanView, ThreadResultsPage, ThreadTitle,
  AgentWakeView, AgentTeamMemberRow, AgentTeamRow, AgentView, AgentAssignmentView, AccountView, MeView, OperatorView, OperatorCapabilities, AttachmentRow, ChannelAutoMentionMode, ChannelAutoMentionRow, ChannelDoc, ChannelFileRow, ChannelRow, ChannelMemberRow, ChannelPrefRow, ChannelSectionRow, CollabProposalsView, DmView, HandleGroupRow, InboxEntry, InviteCreated, InviteView, InvokeScope, LeaseRow, MentionEditSkipReason, LinkPreviewView, MessageRow, MessagePreviewsResponse, AttachmentMetaResponse, NotifyLevel, PatView, PinRow, ProjectionConfigView, ProjectionStatus, ServerHealth, ServerVersion, SavedMessageRow, ScheduledMessageView, WorkspaceSkillView } from '@harkroom/shared';
import { AVATAR_SOURCE_HEADER, MENTION_EDIT_SKIPPED_HEADER, type AvatarCrop, type AvatarSourceMeta, type GrantRow, type Capability, type Role, type ApiAuthKind, type ApiConnectorView, type ApiGrantLimits, type ApiTokenForm, type ApiMethod, type ApiErrorDetail, type InboxTodayOpen, type RoleAnswer, type RoleWrite, type UseGrantList, type UseGrantPreview, type UseGrantWrite, type UseGrantWriteResult, type UseRevokeResult, type UseSeen } from '@harkroom/shared';
import type { SharedChange, SharedInstructionsView, SharedPreview, SharedReceiver, SharedRevision, SharedRevisionRow } from './sharedInstructions';
import type { MemoryAudit, MemoryBatchResult, MemoryEdit, MemoryEntry, MemoryRevision } from './memoryList';
import { readNotifiedHeaders, type NotifiedResult } from './notified';

/** `POST /attachments/:id/preview` 의 답. `latestTitle` 은 091(#1065) 서버부터 싣는다. */
/** PUT 아바타에 싣는 사진 맞추기의 원본(첨부 id)과 고른 자리. */
/** `GET /auth/password-reset-notices` 의 한 줄(서버 #1409). */
export interface PasswordResetNotice {
  id: string; issuedById: string; issuedAt: string; expiresAt: string;
  usedAt: string | null; revokedAt: string | null;
}

export interface AvatarSourceRef { attachmentId: string; crop: AvatarCrop }

/**
 * `AVATAR_SOURCE_HEADER` 를 읽는다. id 가 없거나 모양이 틀리면 null(그때 화면은 걸린 아바타로 연다).
 * 자리만 틀리면 자리를 null 로 — 틀린 자리로 여느니 처음 모양으로 연다.
 */
export function parseAvatarSource(raw: string | null): AvatarSourceMeta | null {
  if (!raw) return null;
  try {
    const v = JSON.parse(raw) as { attachmentId?: unknown; crop?: Partial<AvatarCrop> | null };
    if (typeof v.attachmentId !== 'string' || !v.attachmentId) return null;
    const c = v.crop;
    const ok = (n: unknown) => typeof n === 'number' && Number.isFinite(n) && n >= 0 && n <= 1;
    const crop = c && ok(c.x) && ok(c.y) && ok(c.size) && (c.size as number) > 0
      ? { x: c.x!, y: c.y!, size: c.size! } : null;
    return { attachmentId: v.attachmentId, crop };
  } catch {
    return null;
  }
}

export interface PreviewTicket {
  path: string;
  expiresAt: string;
  artifactId: string;
  version: number;
  latestVersion: number;
  title: string;
  latestTitle?: string;
}

/** 비밀 한 줄(`GET /secrets`). 값은 없다 — 판 번호와 크기뿐이다. */
export interface SecretView {
  id: string; name: string; kind: 'text' | 'file'; filename: string | null; description: string;
  ownerAccountId: string; expiresAt: string | null; createdAt: string; updatedAt: string;
  version: number | null; sizeBytes: number | null; grantCount: number;
  /**
   * 에이전트가 만든 비밀(서버 102)이면 그 에이전트와 원인 글. `valueSetByAgentId` 는 **지금 값**을 정한 에이전트다 —
   * 그 에이전트는 값을 안다(security L2). 사람이 값을 바꾸면 null. 옛 서버는 칸이 없다(undefined) — 배지를 그리지 않는다.
   */
  createdByAgentId?: string | null; createdCauseMessageId?: string | null; valueSetByAgentId?: string | null;
  /** 실행 탭의 「키 넣기」로 만든 비밀(서버 230). 키 줄 하나와 수명을 같이한다 — 비밀 화면에서는 지우기만 한다. 옛 서버는 칸이 없다. */
  execEntered?: boolean;
  /** 이 비밀을 키로 쓰는 AI 연결들(서버 0.5.616~). 에이전트에게 준 것(`grantCount`)과 따로 센다. 옛 서버는 칸이 없다. */
  connections?: { credentialId: string | null; name: string | null; baseUrl: string; provider: string }[];
}
/** 비밀을 파일로 받을 수 있는 에이전트(`secret.mount`). channelId null = 모든 채널, operatorId null = 아무 오퍼레이터. */
export interface SecretGrantView {
  id: string; agentId: string; channelId: string | null; operatorId: string | null;
  grantedBy: string; grantedAt: string; suspendedAt: string | null; suspendReason: string | null;
  /**
   * 정지된 줄이면 멈춘 뒤 바뀐 에이전트 설정 칸 **이름**(값 없음, 서버 #1499). 기록 전에 멈춘 줄은 `[]`.
   * `lastChangedAt` 은 그 기록의 마지막 시각(#1521) — [다시 허락] 이 **가공 없이** `seenChangedAt` 으로 되돌려 보낸다.
   * 옛 서버는 칸이 없다(undefined) — 그때는 [다시 허락] 을 그리지 않는다.
   */
  changedFields?: string[] | null; lastChangedAt?: string | null;
}
/** 접근 기록 한 줄. 값·해시는 없다. */
export interface SecretAccessView {
  id: string; version: number | null; agentId: string | null; operatorId: string | null; turnId: string | null;
  channelId: string | null; threadRootId: string | null; result: string; reason: string | null; at: string;
  /** 소유자 보기(114, 서버 v0.4.20~). 사람이 보기·복사·내려받기를 했으면 그 계정과 action. 옛 서버는 싣지 않는다. */
  actorAccountId?: string | null; action?: 'view' | 'copy' | 'download' | null;
  /** 앱이 스스로 밝힌 판·OS(검증된 기기 신원이 아니다). ip 는 소유자에게만 실린다. */
  client?: string | null; ip?: string | null;
}

/** 소유자 보기 응답(`POST /secrets/:id/reveal`). text 는 `value`, file 은 `valueBase64`. `steppedUpUntil` 은 연장된 뒤의 잠금 해제 끝. */
export interface SecretRevealView {
  steppedUpUntil: string; name: string; kind: 'text' | 'file'; filename: string | null; version: number;
  value?: string; valueBase64?: string;
}

/** 소유자 확인 카드의 내용(`GET /owner-approvals/:id`). `query` 는 질의 칸 이름이고 값은 서버가 가린다(이름을 못 보이면 null). */
export interface OwnerApprovalView {
  requestId: string; kind: 'secret' | 'api'; name: string; digest: string;
  method?: string; url?: string; query?: (string | null)[];
}

/** 설정 변경 승인 카드의 내용(`GET /setting-approvals/:id`). 서버가 비밀을 가린 값만 온다. 세지 못한 수는 null 이다. */
export interface SettingApprovalChange {
  /** 자동화를 바꾸는 줄이면 `agentId` 는 비고 `automationId` 가, 스킬이면 `skillSlug` 가 온다. */
  action: string; agentId: string | null; automationId?: string | null; skillSlug?: string | null; name: string;
  /** 승인하면 이 자동화의 글이 승인한 사람 이름으로 나간다. 에이전트가 쓴 본문을 고치는 것이면 오지 않는다. */
  speaksAsOwner?: boolean;
  /** 승인하면 이 스킬의 본문을 사람이 확인한 것이 된다. 확인되지 않은 본문에서 고치는 것이면 오지 않는다 — 카드는 바뀐 줄만 보인다. */
  confirmsSkill?: boolean;
  fields: Record<string, { before?: unknown; after?: unknown; beforeWithheld?: boolean }>;
}
export interface SettingApprovalView {
  requestId: string; digest: string; why: string[]; changes: SettingApprovalChange[]; pausedSecretGrants: number;
  losses: {
    memories: number | null; tokens: number | null; secretGrants: number | null; reservations: number | null;
    automations: { names: string[]; others: number } | null;
  } | null;
}

/** 설정 변경을 맡은 에이전트 한 줄. `live` 가 거짓이면 판정이 쓰지 않는 줄이다(소유자가 바뀜 등). */
export interface SettingDelegate { agentId: string; grantedBy: string; grantedAt: string; live: boolean }
export interface SettingDelegates { enabled: boolean; delegates: SettingDelegate[] }
/** 바뀐 칸. 값을 가린 칸은 `withheld` 만 오고, 사람이 가렸으면 `by` 가 그 사람이다. */
export interface SettingChangeField { before?: unknown; after?: unknown; withheld?: boolean; by?: string }
export type SettingChangeKind = 'agent' | 'automation' | 'skill';
export interface SettingChangeRow {
  id: string; batchId: string; createdAt: string; how: string; agentId: string | null; decidedBy: string | null;
  action: string; kind: SettingChangeKind; targetId: string; targetName: string | null; fields: Record<string, SettingChangeField>;
  channelId: string | null; threadRootId: string | null; reverts: string | null; revertedBy: string | null;
}
export interface SettingChangeStat { total: number; last7Days: number; lastAt: string }
export interface SettingChangePage {
  changes: SettingChangeRow[]; next: string | null; counts: Partial<Record<SettingChangeKind, number>>;
  agents: Record<string, SettingChangeStat>; canWithhold: boolean;
}
export interface SettingChangeQuery { before?: string; kind?: SettingChangeKind; agentId?: string; batchId?: string }
/** 되돌리기 전에 지금과 견준 것. `nowBy` 가 없으면 누가 바꿨는지 모른다. */
export interface SettingRevertField {
  state: 'same' | 'changed' | 'reverted' | 'withheld'; before?: unknown; after?: unknown; now?: unknown; nowWithheld?: boolean;
  nowBy?: { how: string; agentId: string | null; decidedBy: string | null; createdAt: string };
}
export interface SettingRevertPreview {
  id: string; digest: string; fields: Record<string, SettingRevertField>;
  /** 이 에이전트의 멈춰 있는 비밀 허락 수. 되돌려도 풀리지 않는다. */
  pausedGrants?: number;
  /** 본문을 되돌리면 그 글이 되돌린 사람의 이름으로 나간다. */
  speaksAsOwner?: boolean;
  /** 되돌린 스킬 본문이 사람이 확인한 것으로 남나. */
  confirmsSkill?: boolean;
}
export interface SettingWithholdFound {
  applied: boolean; changes: number; cards: number; waitingCards: number; skillVersions: number; confirmedSkills: number;
}

/** `GET /agents/:id/decide-check` 응답(P1 #1662). 스위치가 꺼졌으면 범위와 관계없이 `switchOff`. */
export type DecideScope = 'owner' | 'list' | 'channel' | 'community' | 'switchOff';
export type DecideCheck = {
  viewerCanDecide: boolean; asOwner: boolean; decideScope: DecideScope | null; ownerAccountId: string | null;
  /** 머지 판정이 일을 본다 — 표지(`permissionRequest.work`) 없는 옛 머지 카드의 오래 가는 허락은 서버가 거절한다. */
  mergeByWork?: boolean;
  /** 카드 하나를 두고 물었을 때(`requestId`)만 온다. 이 칸을 모르는 서버에는 없다. */
  card?: DecideScopeCard | null;
};
/**
 * 이 카드에서 이 사람이 정할 수 있는 범위. `options` 는 누를 수 있는 선택지 id 이고 단추는 이것만 본다. `why` 는 더 넓게 정할 수 없는 까닭,
 * `stage` 는 묻는 본인의 단계다(허용이 없으면 null).
 */
export type DecideScopeCard = {
  upTo: 'none' | 'once' | 'week'; options: string[];
  why: 'stage' | 'not_asker' | 'asker_unknown' | null; stage: 1 | 2 | 3 | null;
};

/**
 * `GET /agents/:id/permission-requests/:requestId/work` — 이 카드가 어느 일에 더하는지, 이 사람이 더할 수 있는지.
 * `visible` 이 거짓이면 그 일의 자리를 볼 수 없는 사람이다(이름·링크·버튼 없음). `open` 이 거짓이면 그 일이 끝났거나 멈췄다.
 * `why` 는 더할 수 없는 까닭이다(더할 수 있거나 볼 수 없으면 null).
 * `everyone` 은 더하면 그 일을 맡은 에이전트 모두가 쓰나(거짓이면 청한 에이전트만). 더한 뒤의 값은 카드 meta `permissionRequest.work.everyone` 이다.
 * `canRevoke` 는 이 사람이 이 카드로 더한 허락을 지금 뺄 수 있나 — `visible` 이 거짓이어도 참일 수 있다.
 */
export type CardWork = { visible: boolean; canAdd: boolean; why: 'closed' | 'not_requester' | 'not_pending' | 'cannot_decide' | null; name: string | null; messageId: string | null; open: boolean | null; everyone?: boolean | null; canRevoke?: boolean };

/** 계획판 「시작」에 싣는 단계. 담당이 없는 단계만 `assigneeId` 로 맡길 에이전트를 준다. */
export interface PlanStartStep { id: string; assigneeId?: string }
export interface PlanStartPost { to: string; via: 'manager' | 'assignee'; stepIds: string[]; body: string }
export type PlanStartSkipCode = 'unknown_item' | 'already_started' | 'not_ready' | 'plan_changed' | 'no_assignee' | 'invalid_assignee' | 'other_human_assignee' | 'not_invokable';
export type PlanManagerSkipCode = 'manager_off' | 'manager_no_access' | 'manager_not_invokable';
export interface PlanStartPreview {
  rev: number;
  posts: PlanStartPost[];
  selfStepIds: string[];
  skipped: { id: string; code: PlanStartSkipCode }[];
  managerSkipped: PlanManagerSkipCode | null;
}
export interface PlanStartDone {
  rev: number;
  started: { id: string; via: 'manager' | 'assignee' | 'self'; to: string | null; messageId: string | null }[];
  skipped: { id: string; code: PlanStartSkipCode }[];
  failed: { id: string; code: 'post_failed' }[];
  notNotified: string[];
  managerSkipped: PlanManagerSkipCode | null;
  plan: ThreadPlanView;
}

/** `GET /threads/{rootId}/continuation`. */
export interface ThreadContinuationView {
  threadRootId: string;
  from: string | null;
  to: string[];
}

/** `retry-after` 값(초 또는 날짜) → 기다릴 ms. 못 읽는 값이면 `null`. */
export function parseRetryAfter(value: string | null, now = Date.now()): number | null {
  const v = value?.trim();
  if (!v) return null;
  if (/^\d+$/.test(v)) return Number(v) * 1000;
  const at = Date.parse(v);
  return Number.isNaN(at) ? null : Math.max(0, at - now);
}

export class ApiError extends Error {
  /**
   * 서버가 오류와 **함께 보낸 것**. 응답 본문을 그대로 들고 온다.
   *
   * 이것이 필요한 이유: 409 `doc_stale` 은 거절만 하지 않고 **현재 본문**을 함께 준다
   * (`{ error, doc }`). 그것을 여기서 버리면 화면이 "누가 먼저 고쳤다"고만 말하고 무엇이
   * 달라졌는지는 못 보여 준다 — 사람은 자기 편집을 버릴지 말지 판단할 근거가 없어진다.
   */
  constructor(
    public status: number, public code: string, message: string,
    public payload: unknown = null,
    /** 서버가 `retry-after` 로 말한 기다릴 시간(ms). 안 말했으면 `null`. */
    public retryAfterMs: number | null = null,
  ) {
    super(message);
    this.name = 'ApiError';
  }
}

/** 「추천대로」의 줄 하나 결과(server `acceptRecommended`). */
export interface BundleAcceptResult {
  rootId: string;
  outcome: 'answered' | 'resolved' | 'skipped_irreversible' | 'skipped_link' | 'skipped_no_recommendation' | 'failed';
  code?: string;
}

/**
 * 읽기(GET) 요청의 시한(ms). **끊김이 거절이 아니라 '응답 없음'으로 올 때**(2026-10-12 DB 장애 —
 * 서버는 소켓을 받고 답을 안 했다) `fetch` 는 시한이 없어 스레드 클릭이 끝없이 멈춘 것처럼 보였다.
 * 시한이 지나면 그 조회는 실패로 끝나고, 부른 쪽은 이미 가진 것을 보이거나(`openThread`) 사유를 말한다.
 *
 * **GET 에만 건다.** 쓰기를 시한으로 끊으면 서버는 해냈는데 화면은 실패라 하고, 사람이 다시 누르면
 * 같은 글이 두 번 간다. 첨부·아바타 바이트(`fetchAttachment` 등)도 뺀다 — 큰 파일은 정당하게 오래 걸린다.
 */
export const READ_TIMEOUT_MS = 20_000;

/**
 * 서버의 **답을 받지 못한** 실패. `ApiError`(서버가 답했고 그 답이 거절이다)와 일부러 다른 갈래다 —
 * 호출부 수십 곳이 `err instanceof ApiError ? err.message : <닿지 않는다 문구>` 로 둘을 가르므로,
 * 이것을 `ApiError` 로 만들면 그 자리들이 빈 메시지나 날 오류를 보이게 된다.
 *
 * `kind` 는 화면이 문구를 가르는 축이다(designer A3 시안 ④·⑥):
 * - `unreachable` — 요청이 서버에 닿지 못했다(`fetch` 가 거절: 망 끊김·DNS·연결 거부). 끊김 쪽 문구.
 * - `timeout` — 닿았는지 모르는데 `READ_TIMEOUT_MS` 안에 답이 없었다. 「응답 없음 — 다시 시도」 쪽 문구.
 * 소켓이 끊겼는지(`connected`)는 이 값과 별개로 스토어가 안다 — 둘을 같이 보면 된다.
 */
export type RequestFailureKind = 'timeout' | 'unreachable';
export class RequestFailure extends Error {
  constructor(public kind: RequestFailureKind, message: string) {
    super(message);
    this.name = 'RequestFailure';
  }
}

/** 답을 못 받은 실패면 그 종류, 서버가 답한 실패(`ApiError`)나 그 밖이면 `null`. */
export function requestFailureKind(err: unknown): RequestFailureKind | null {
  return err instanceof RequestFailure ? err.kind : null;
}

/** 접속 주소로 받는 꼴 — 이 기계 안(`127.0.0.1`)의 포트와 실행마다 바뀌는 열쇠 한 칸뿐이다. */
const LOCAL_ACCESS_URL = /^http:\/\/127\.0\.0\.1:(\d{1,5})\/[A-Za-z0-9_-]{16,}$/;

/** 응답 시간 한 번을 기다리는 시한 — 읽기 시한(20초)을 쓰면 닿지 않는 서버가 오래 「재는 중」으로 보인다. */
export const PROBE_TIMEOUT_MS = 5_000;

/**
 * 직접 길로 보낸 읽기가 답의 머리를 기다리는 시한(ms). 끊기지는 않고 느리기만 한 길은 오퍼레이터의 침묵 감시에 안 걸려,
 * 이것이 없으면 `READ_TIMEOUT_MS` 를 다 쓰고 https 로 가 보지도 못한 채 실패한다. 몸을 받는 시간은 재지 않는다.
 */
export const DIRECT_WAIT_MS = 5_000;

/** 앱 입구가 서버로 아무것도 보내지 않았다는 답 머리. `crates/harkroom-direct` 의 `entry.rs` 의 `NOT_SENT` 와 같다. */
export const NOT_SENT_HEADER = 'x-harkroom-not-sent';

export class ApiClient {
  private localAccess: string | null = null;
  private readonly accessListeners = new Set<() => void>();

  /**
   * `baseUrl` 은 이 커뮤니티의 **열쇠**다 — 저장·대조·공유 링크·화면 표시가 모두 이 값을 쓴다. 실제로 요청을 보내는
   * 곳은 `accessUrl` 이고, 따로 정하지 않으면 둘은 같다.
   */
  constructor(public baseUrl: string, private token: string | null = null) {
    this.baseUrl = baseUrl.replace(/\/$/, '');
  }

  /** 요청·소켓을 보내는 주소. **저장하거나 화면·링크에 내지 않는다** — 그 자리에는 `baseUrl` 을 쓴다. */
  get accessUrl(): string { return this.localAccess ?? this.baseUrl; }

  /**
   * 접속 주소만 바꾼다(`null` 이면 `baseUrl` 로 돌아간다). 커뮤니티 열쇠는 그대로다.
   * 이 기계 안의 주소만 받는다 — 토큰이 실리는 주소라 다른 곳을 가리키게 두지 않는다.
   */
  setLocalAccess(url: string | null): void {
    if (url !== null) {
      const port = Number(LOCAL_ACCESS_URL.exec(url)?.[1] ?? 0);
      if (port < 1 || port > 65_535) throw new Error('access address must be a local address');
    }
    if (url === this.localAccess) return;
    this.localAccess = url;
    for (const cb of [...this.accessListeners]) cb();
  }

  /** 접속 주소가 바뀔 때마다 부른다. 주소는 넘기지 않는다 — 필요하면 그때 `accessUrl` 을 읽는다. */
  onAccessChange(cb: () => void): () => void {
    this.accessListeners.add(cb);
    return () => { this.accessListeners.delete(cb); };
  }

  /**
   * 지금 쓰는 길로 `/healthz` 를 한 번 부르고 답을 다 받기까지 걸린 ms 를 낸다. 답이 없거나 실패 답이면 던진다(실패 답은 `ApiError`).
   *
   * `req` 를 쓰지 않는다 — 토큰을 실으면 브라우저 엔진이 사전 확인 요청을 하나 더 보내 시간이 는다.
   * 앱 입구가 못 보내면 다른 읽기처럼 https 로 다시 간다. 그때 값은 두 길에 쓴 시간을 합친 것이고, 그것이 읽기가 실제로 겪는
   * 시간이다. 그래서 시한도 입구를 기다리는 만큼 길다 — 같으면 https 로 가 보기 전에 「닿지 않음」이 된다.
   */
  async probeResponseTime(signal: AbortSignal): Promise<number> {
    const abort = new AbortController();
    const cancel = (): void => abort.abort();
    if (signal.aborted) cancel();
    signal.addEventListener('abort', cancel);
    const timer = setTimeout(cancel, PROBE_TIMEOUT_MS + (this.localAccess === null ? 0 : DIRECT_WAIT_MS));
    try {
      const startedAt = performance.now();
      const res = await this.fetchVia('/healthz', { cache: 'no-store', signal: abort.signal }, true);
      await res.arrayBuffer();
      if (!res.ok) throw new ApiError(res.status, 'probe_failed', `HTTP ${res.status}`);
      return performance.now() - startedAt;
    } finally {
      clearTimeout(timer);
      signal.removeEventListener('abort', cancel);
    }
  }

  /**
   * 요청 하나를 지금 길로 보낸다. 앱 입구로 보냈다가 실패하면 **두 번이 아닐 때만** https 로 다시 보낸다:
   * - 입구가 보내지 않았다고 답했거나, 직접 연결로는 받지 않는 라우트면 언제나.
   * - 보낸 뒤 끊겼으면 `replay`(읽기, 또는 서버가 중복을 거르는 쓰기)일 때만. 나머지는 실패로 돌려준다.
   *
   * 읽기는 답의 머리가 `DIRECT_WAIT_MS` 안에 안 와도 https 로 다시 보낸다.
   * 입구로 온 답은 몸까지 다 받고 돌려준다 — 받는 도중 길이 끊긴 것도 여기서 다시 보내려고.
   */
  private async fetchVia(path: string, init: RequestInit, replay: boolean): Promise<Response> {
    const direct = `${this.baseUrl}${path}`;
    if (this.localAccess === null) return fetch(direct, init);
    const own = new AbortController();
    const quit = () => own.abort();
    if (init.signal?.aborted) quit();
    init.signal?.addEventListener('abort', quit);
    const slow = (init.method ?? 'GET') === 'GET' ? setTimeout(quit, DIRECT_WAIT_MS) : undefined;
    try {
      const res = await fetch(`${this.localAccess}${path}`, { ...init, signal: own.signal });
      clearTimeout(slow);
      if (!res.headers.has(NOT_SENT_HEADER)) {
        const body = await res.arrayBuffer();
        const bare = res.status === 204 || res.status === 304;
        if (res.status !== 403 || !new TextDecoder().decode(body).includes('"direct_not_allowed"')) {
          return new Response(bare ? null : body, { status: res.status, statusText: res.statusText, headers: res.headers });
        }
      }
    } catch (e) {
      if (init.signal?.aborted || !replay) throw e;
    } finally {
      clearTimeout(slow);
      init.signal?.removeEventListener('abort', quit);
    }
    return fetch(direct, init);
  }

  setToken(token: string | null): void { this.token = token; this.todayOpen = null; }

  /**
   * 본문과 **응답 헤더를 함께** 낸다.
   *
   * 이 통로가 필요한 이유: `req` 는 본문만 돌려주고 `Response` 를 그 자리에서 버린다.
   * 그런데 서버는 응답의 **부수 사실**을 헤더로 싣는 관례가 있고(`NOTIFIED_HEADER` 주석 —
   * 본문은 `MessageRow` 그 자체로 남아야 하므로 형제 키를 얹을 수 없다), 그 사실을 읽으려면
   * 헤더가 버려지기 전에 붙잡아야 한다. `attachmentRoutes`·`avatarRoutes` 도 같은 관례를 쓴다.
   *
   * `req` 를 이 함수로 감싸고 **`req` 의 시그니처는 한 글자도 바꾸지 않는다**: 헤더가 필요한
   * 호출부는 지금 하나뿐인데, 그것 때문에 100 곳이 넘는 나머지 호출부가 봉투를 벗기게 되면
   * 헤더를 안 읽는 자리마다 `.body` 가 붙는다. 필요한 곳만 이쪽을 부른다.
   */
  private async reqWithHeaders<T>(
    method: string, path: string, body?: unknown, extra?: Record<string, string>,
    init?: { cache?: RequestCache },
  ): Promise<{ body: T; headers: Headers; status: number }> {
    const headers: Record<string, string> = { ...extra };
    if (body !== undefined) headers['content-type'] = 'application/json';
    if (this.token) headers.authorization = `Bearer ${this.token}`;
    // 시한은 본문을 다 읽을 때까지 잰다 — 머리만 오고 본문이 멈추는 것도 같은 '응답 없음'이다.
    const abort = method === 'GET' ? new AbortController() : null;
    const timer = abort ? setTimeout(() => abort.abort(), READ_TIMEOUT_MS) : null;
    // 서버가 중복을 거르는 것: `idempotency-key` 를 실은 글. 티켓은 두 장 받아도 하나만 쓴다.
    const replay = method === 'GET' || headers['idempotency-key'] !== undefined || path === '/ws-ticket';
    try {
      const res = await this.fetchVia(path, {
        method, headers, body: body !== undefined ? JSON.stringify(body) : undefined,
        ...(abort ? { signal: abort.signal } : {}),
        ...(init?.cache ? { cache: init.cache } : {}),
      }, replay);
      // 304 는 조건부로 물은 호출(`If-None-Match`)만 받는다 — 본문이 없고, 들고 있던 것을 쓰라는 뜻이다.
      if (res.status === 204 || res.status === 304) return { body: undefined as T, headers: res.headers, status: res.status };
      const json: unknown = await res.json().catch((e: unknown) => {
        if (abort?.signal.aborted) throw e;
        return null;
      });
      if (!res.ok) {
        const err = (json as { error?: Partial<ApiErrorDetail> } | null)?.error;
        throw new ApiError(res.status, err?.code ?? 'unknown', err?.message ?? `HTTP ${res.status}`, json, parseRetryAfter(res.headers?.get('retry-after') ?? null));
      }
      return { body: json as T, headers: res.headers, status: res.status };
    } catch (e) {
      if (abort?.signal.aborted) throw new RequestFailure('timeout', 'request timed out');
      if (e instanceof ApiError) throw e;
      // 여기 오는 것은 `fetch` 자체의 거절뿐이다(본문 해석 실패는 위에서 null 로 삼킨다). 메시지는
      // 그대로 둔다 — 지금 그 글자(`Failed to fetch` 등)를 보이는 자리가 있다.
      throw new RequestFailure('unreachable', e instanceof Error ? e.message : String(e));
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  private async req<T>(method: string, path: string, body?: unknown, extra?: Record<string, string>): Promise<T> {
    return (await this.reqWithHeaders<T>(method, path, body, extra)).body;
  }

  login(loginId: string, password: string): Promise<{ token: string }> {
    return this.req('POST', '/auth/login', { loginId, password });
  }
  bootstrap(loginId: string, handle: string, displayName: string, password: string): Promise<{ id: string }> {
    return this.req('POST', '/bootstrap', { loginId, handle, displayName, password });
  }
  /**
   * 초대 토큰으로 가입한다(#120). `bootstrap` 과 다른 점: 부트스트랩은 "첫 사람"이고 사람
   * 계정이 이미 있으면 409 로 막히지만, 이쪽은 admin 이 발급한 토큰을 쓴다.
   *
   * 세션을 돌려주지 않는다 — 서버가 `{ id }` 만 준다(`POST /auth/register`). 그래서 호출자가
   * 곧바로 `login` 을 이어 불러야 한다(부트스트랩도 같은 모양이다).
   */
  register(loginId: string, handle: string, displayName: string, password: string, inviteToken: string): Promise<{ id: string }> {
    return this.req('POST', '/auth/register', { loginId, handle, displayName, password, inviteToken });
  }
  /**
   * **호스팅으로 만들어진 워크스페이스의 첫 관리자.** `bootstrap` 과 하는 일이 같고 관문이
   * 하나 더 있다 — 일회용 클레임 토큰.
   *
   * 왜 `bootstrap` 을 쓰지 않는가: 그쪽은 인증이 없다("사람 계정이 없으면 만든다"). 셀프
   * 호스트에서는 주소를 아는 사람이 곧 설치한 사람이라 그것으로 충분하지만, 공개된 호스팅에
   * 서는 인스턴스가 뜬 뒤 주인이 가져가기 전까지 **누구나 첫 관리자가 될 수 있는 창**이
   * 열린다. 서브도메인 이름은 비밀이 아니다.
   *
   * 세션을 돌려주지 않는다(`{ id }` 만) — `bootstrap`·`register` 와 같은 모양이라 호출자가
   * 곧바로 `login` 을 이어 부른다.
   */
  claim(claimToken: string, loginId: string, handle: string, displayName: string, password: string): Promise<{ id: string }> {
    return this.req('POST', '/claim', { claimToken, loginId, handle, displayName, password });
  }
  me(): Promise<MeView> { return this.req('GET', '/auth/me'); }
  /**
   * 내 handle 을 바꾼다(#271).
   */
  updateMyHandle(handle: string): Promise<{ handle: string }> {
    return this.req('PATCH', '/accounts/me/handle', { handle });
  }
  /**
   * 내 상태를 정한다(#186). `statusText` 는 **키 부재와 null 을 구분한다** — 부재는
   * '문구는 손대지 않음', null 은 '지우기'다. 그래서 `undefined` 를 넣어 지우기를
   * 표현하지 않는다: `JSON.stringify` 가 그 키를 통째로 버려 지우기가 조용히 무시된다.
   */
  setMyStatus(input: { status: AccountStatus; statusText?: string | null }):
  Promise<{ status: AccountStatus; statusText: string | null }> {
    return this.req('PUT', '/accounts/me/status', input);
  }
  logout(): Promise<void> { return this.req('POST', '/auth/logout'); }
  /** 채널 전체의 읽음 상태를 한 번에. 채널마다 묻지 않기 위한 표면이다. */
  async reads(): Promise<{ channelId: string; lastReadSeq: number; unread: number }[]> {
    return (await this.req<{ reads: { channelId: string; lastReadSeq: number; unread: number }[] }>('GET', '/reads')).reads;
  }
  markChannelRead(channelId: string, seq: number): Promise<void> {
    return this.req('PUT', `/channels/${channelId}/read`, { seq });
  }
  /**
   * 미읽음 표시(#154). 읽음 ack 와 **다른 엔드포인트**다 — 서버가 자동 전진과 사람의 조작을
   * 구분해야 단조성을 깨지 않고 되돌릴 수 있다.
   *
   * `seq: null` 이 표시 지우기다. `undefined` 로 표현하면 `JSON.stringify` 가 키를 버려
   * 서버가 못 받는다.
   */
  markChannelUnread(channelId: string, seq: number | null): Promise<void> {
    return this.req('PUT', `/channels/${channelId}/unread`, { seq });
  }
  /**
   * 디렉터리 한 번. 계정·집합·팀이 **한 응답에** 온다 — 셋 다 멘션 자동완성의 후보이고,
   * 후보 목록을 세 요청으로 나누면 그 중 하나만 실패했을 때 부를 수 있는 이름의 일부만
   * 보이는 화면이 된다.
   *
   * `teams` 가 옵셔널인 이유는 옛 서버다 — `AgentTeamRow.memberCount` 는 필수지만 이
   * 필드 자체는 팀 멘션(#172) 이전 서버에는 없다. 없으면 팀이 후보에 안 서는 것이 맞다:
   * 그 서버는 팀을 부르지 못하므로 후보에 세우면 아무도 안 깨는 이름을 가르치게 된다.
   */
  async accounts(): Promise<{ accounts: AccountView[]; groups: HandleGroupRow[]; teams?: AgentTeamRow[] }> {
    return this.req<{ accounts: AccountView[]; groups: HandleGroupRow[]; teams?: AgentTeamRow[] }>('GET', '/accounts');
  }
  async channels(): Promise<ChannelRow[]> {
    return (await this.req<{ channels: ChannelRow[] }>('GET', '/channels')).channels;
  }
  createChannel(
    input: { name: string; topic?: string; repo?: string; visibility?: 'public' | 'private' },
  ): Promise<ChannelRow> {
    return this.req('POST', '/channels', input);
  }

  /** 채널 멤버 목록. private 채널에서는 곧 '이 채널을 볼 수 있는 사람 전부'다. */
  async channelMembers(id: string): Promise<ChannelMemberRow[]> {
    return (await this.req<{ members: ChannelMemberRow[] }>('GET', `/channels/${id}/members`)).members;
  }

  /** 초대. 서버가 갱신된 목록을 돌려주므로 호출부가 다시 조회하지 않아도 된다. */
  async inviteChannelMember(id: string, accountId: string): Promise<ChannelMemberRow[]> {
    return (await this.req<{ members: ChannelMemberRow[] }>('POST', `/channels/${id}/members`, { accountId })).members;
  }

  async removeChannelMember(id: string, accountId: string): Promise<ChannelMemberRow[]> {
    return (await this.req<{ members: ChannelMemberRow[] }>('DELETE', `/channels/${id}/members/${accountId}`)).members;
  }

  /**
   * 채널을 편집한다.
   *
   * `name` 과 `topic` 은 간단한 옵션 값이다 — 값을 넣으면 갱신, 안 넣으면 기존 그대로.
   * 이름은 유니크라 이미 쓰는 이름이면 서버가 409 `channel_name_taken` 을 준다.
   * `repo` 는 `null` (바인딩 해제)과 키 부재 (기존 그대로)를 **반드시 구분**해야 한다.
   * 호출자가 이 구분을 잃으면(빈 문자열을 보내거나 항상 두 필드를 다 보내면) 운영자가 topic 만
   * 고치려다 avcs 바인딩이 조용히 끊긴다.
   */
  updateChannel(
    id: string,
    input: {
      name?: string; topic?: string; repo?: string | null; archived?: boolean;
      visibility?: 'public' | 'private';
    },
  ): Promise<ChannelRow> {
    return this.req('PATCH', `/channels/${id}`, input);
  }

  archiveChannel(id: string, archived: boolean): Promise<ChannelRow> {
    return this.updateChannel(id, { archived });
  }

  /** 채널을 영구히 삭제한다(#155). 보관된 표준 채널만 가능하고 admin 만 할 수 있다. */
  deleteChannel(id: string): Promise<void> {
    return this.req('DELETE', `/channels/${id}`);
  }

  /** 채널 삭제 전 확인용 메시지 수 조회(#155). */
  async deleteChannelInfo(id: string): Promise<{ name: string; messageCount: number }> {
    return this.req('GET', `/channels/${id}/delete-info`);
  }
  async dms(): Promise<DmView[]> {
    return (await this.req<{ dms: DmView[] }>('GET', '/dms')).dms;
  }
  /**
   * 협업 탭이 읽는 것. **봉투를 벗기지 않는다** — `baseUrl` 이
   * `null` 인 것("보고 있는 avcs 서버가 없다")과 저장소 목록이 빈 것("제안이 없다")은
   * 화면에서 다른 말이라, `repos` 만 꺼내면 그 구분이 사라진다.
   */
  async collabProposals(): Promise<CollabProposalsView> {
    return this.req<CollabProposalsView>('GET', '/collab/proposals');
  }

  /** 이 카드들을 봤다고 적는다. 카드별 「봤음」을 모르는 옛 서버는 400 이나 404 로 답한다. */
  inboxTodaySeen(cards: string[]): Promise<void> {
    return this.req('PUT', '/inbox/today/seen', { cards });
  }
  /**
   * 「내 차례」(s219) — 여러 스레드에 걸쳐 내가 답해야 하는 열린 카드(질문·권한·막힘).
   * 서버가 묶음·정렬·`staleHint` 를 정한다(`inbox_today.rs`). 화면은 그대로 그린다.
   */
  async inboxTodayOpen(): Promise<InboxTodayOpen> {
    const had = this.todayOpen;
    this.todayOpen = null; // 실패하면 태그를 버린 채로 둔다 — 다음에는 조건 없이 묻는다(서버가 옛 판으로 돌아가도 스스로 낫는다)
    const res = await this.reqWithHeaders<InboxTodayOpen>('GET', '/inbox/today/open?counts=0', undefined,
      had ? { 'if-none-match': had.tag } : undefined);
    if (res.status === 304 && had) {
      this.todayOpen = had;
      return had.open;
    }
    const tag = res.headers.get('etag');
    if (tag) this.todayOpen = { tag, open: res.body };
    return res.body;
  }
  /**
   * 「내 차례」의 마지막 답과 그 태그. 태그는 **읽힐 때만** 돌려보낸다: 옛 서버는 CORS 로 `etag` 를 열지 않고 `if-none-match` 도
   * 받지 않아, 그냥 보내면 프리플라이트에서 막혀 목록이 통째로 안 온다. 읽힌다는 것이 곧 보내도 된다는 뜻이다(둘을 같이 열었다).
   */
  private todayOpen: { tag: string; open: InboxTodayOpen } | null = null;

  async leases(): Promise<LeaseRow[]> {
    return (await this.req<{ leases: LeaseRow[] }>('GET', '/leases')).leases;
  }
  /** avcs 투영 상태(#267). */
  async projectionStatus(): Promise<ProjectionStatus> {
    return this.req<ProjectionStatus>('GET', '/projection/status');
  }
  /**
   * 서버가 말하는 자기 버전(#693). `/healthz` 는 인증이 없지만 **여기서도 같은 `req` 를
   * 쓴다** — 헤더 하나가 무시될 뿐이고, 대신 기저 URL·오류 변환·타임아웃 규칙이 다른
   * 호출과 갈리지 않는다.
   *
   * 이 필드들을 안 싣는 옛 서버에서는 `version`·`commit` 이 `undefined` 로 온다.
   * **여기서 `null` 로 눕힌다** — 화면과 스토어가 "모른다"를 한 가지 모양으로만 보게 한다.
   */
  async serverVersion(): Promise<ServerVersion> {
    const health = await this.req<Partial<ServerHealth>>('GET', '/healthz');
    return {
      version: health.version ?? null,
      commit: health.commit ?? null,
      // 기동 시각만은 지어낼 수 없다. 못 받았으면 빈 문자열로 두고 화면이 감춘다 —
      // `Date.now()` 로 채우면 "방금 뜬 서버"라는 **거짓**이 된다.
      startedAt: health.startedAt ?? '',
      extraHarnesses: health.extraHarnesses === true,
    };
  }
  /**
   * `hasMore` 는 '이 페이지보다 오래된 것이 남았는가'다 — 상단 추가 로드 표시에 쓴다.
   *
   * `feed` 는 **채널 옛 페이지**(`before`)를 본문에 서는 줄(머리·alsoInChannel 답글)만으로 채우라는 뜻이다 —
   * 기본 페이지는 답글까지 섞여 limit 을 채우므로, 답글이 많은 채널에서 한 페이지가 답글뿐이면 화면에 늘어나는
   * 줄이 없고 다음 페이지를 부를 스크롤 이벤트도 다시 오지 않았다(스레드 36caac7a). `hasMore` 도 같은 기준이다.
   * 이 인자를 모르는 옛 서버는 버리고(zod strip) 지금 페이지를 준다 — 판을 갈라 부를 필요가 없다.
   */
  messages(
    channelId: string,
    opts?: { since?: number; before?: number; around?: number; limit?: number; thread?: string; feed?: boolean; lane?: 'human' | 'work' },
  ): Promise<{ messages: MessageRow[]; hasMore: boolean }> {
    const q = new URLSearchParams();
    if (opts?.since !== undefined) q.set('since', String(opts.since));
    if (opts?.before !== undefined) q.set('before', String(opts.before));
    if (opts?.feed) q.set('feed', '1');
    if (opts?.around !== undefined) q.set('around', String(opts.around));
    if (opts?.limit !== undefined) q.set('limit', String(opts.limit));
    if (opts?.thread) q.set('thread', opts.thread);
    // CL-9 N4 — 스레드 두 피드(채팅 `human` · 작업 로그 `work`). 스레드와만 쓴다(서버가 거절한다).
    if (opts?.lane && opts.thread) q.set('lane', opts.lane);
    const qs = q.size ? `?${q.toString()}` : '';
    return this.req('GET', `/channels/${channelId}/messages${qs}`);
  }
  /**
   * 링크가 가리키는 메시지 하나(#178). 채널 경로가 **아니다** — 링크를 받은 사람은 채널을
   * 모르고, 그것을 알려 주는 것이 이 응답의 `channelId`·`threadRootId` 다.
   *
   * 실패를 삼키지 않는다: 없는 메시지(404)·볼 수 없는 메시지(403)는 `ApiError` 로 올라가고
   * 호출부가 사람에게 보여 준다.
   */
  message(id: string): Promise<MessageRow> {
    return this.req('GET', `/messages/${id}`);
  }
  /**
   * 메시지를 보낸다. **본문과 함께 "누가 불렸는지"를 낸다**(계획 Task 8 Step 3).
   *
   * 왜 `MessageRow` 하나가 아니라 봉투인가: 집합·`@channel` 을 펼친 결과는 서버만 안다.
   * 그리고 그 사실은 `MessageRow` 에 **없다** — 헤더로 오기 때문이고, 그것이 헤더인 이유는
   * `NOTIFIED_HEADER` 주석에 있다(본문에 형제 키를 얹으면 WebSocket 으로 오는 같은 메시지와
   * 모양이 갈린다). 여기서 헤더를 버리면 화면은 "셋을 불러 둘만 깼다"를 말할 재료가 없고,
   * 그것이 화면 시안이 **조용한 실패**로 부르는 것이다.
   *
   * 호출부가 둘뿐이라(`controller.send`·`controller.reply`) 별도 메서드를 만들지 않고 이
   * 메서드의 반환형을 넓혔다 — 두 메서드로 두면 한쪽만 고쳐지는 자리가 생기고, 그때 어느
   * 경로로 보낸 메시지인지에 따라 부름의 결과가 보이거나 보이지 않는다.
   */
  async postMessage(
    channelId: string, body: string, threadRootId?: string, idempotencyKey?: string,
    attachmentIds: string[] = [], alsoInChannel?: boolean, agentModels: AgentModelPick[] = [],
  ): Promise<{ message: MessageRow; notified: NotifiedResult }> {
    const res = await this.reqWithHeaders<MessageRow>('POST', `/channels/${channelId}/messages`,
      {
        body,
        ...(threadRootId ? { threadRootId } : {}),
        // 빈 배열은 보내지 않는다 — 첨부를 쓰지 않는 요청의 본문을 넓히지 않는다.
        ...(attachmentIds.length ? { attachmentIds } : {}),
        ...(alsoInChannel ? { alsoInChannel } : {}),
        // 작성창 칩(079). 빈 배열은 보내지 않는다 — 옛 서버는 모르는 키를 받지 않는다.
        ...(agentModels.length ? { agentModels } : {}),
      },
      idempotencyKey ? { 'idempotency-key': idempotencyKey } : undefined);
    return { message: res.body, notified: readNotifiedHeaders(res.headers) };
  }
  /**
   * 선택 요청에 답한다. 답은 원본의 `meta.ask` 에 기록되므로 갱신된 **그 메시지**가 돌아온다.
   * 이미 답이 있으면 서버가 409 를 준다 — 먼저 누른 쪽이 이긴다.
   */
  answerAsk(channelId: string, messageId: string, optionId: string): Promise<MessageRow> {
    return this.req('POST', `/channels/${channelId}/messages/${messageId}/ask-answer`, { optionId });
  }
  /** 선택지 대신 직접 쓴 답 — 그 카드 하나의 답이다. 같은 문이고 `optionId` 대신 `text` 를 싣는다. */
  answerAskText(channelId: string, messageId: string, text: string): Promise<MessageRow> {
    return this.req('POST', `/channels/${channelId}/messages/${messageId}/ask-answer`, { text });
  }
  /** 에이전트 그림 버튼 누름(R5 P4) — 사람 세션만. 값은 서버가 저장된 `ui` 에서 다시 꺼낸다. */
  uiAction(messageId: string, body: { componentId: string; value?: string; values?: Record<string, string | number | boolean | null>; uiRev: number }): Promise<unknown> {
    return this.req('POST', `/messages/${messageId}/ui-action`, body);
  }
  /** 에이전트 그림 Checklist 한 항목 체크(카탈로그 v5) — 사람 세션만. 404 면 서버가 이 기능을 모른다(읽기 전용으로). */
  uiCheck(messageId: string, body: { componentId: string; itemId: string; checked: boolean }): Promise<{
    componentId: string; itemId: string; checked: boolean; actorId: string; updatedAt: string;
  }> {
    return this.req('POST', `/messages/${messageId}/ui-check`, body);
  }
  /**
   * 고른 것 없이 그 물음을 닫는다 — 까닭이 없으면 「답하지 않기」(2026-09-09), `'held'` 면 「지금은 안 고름(보류)」(s406).
   * 까닭을 모르는 옛 서버는 본문을 읽지 않고 「답하지 않기」로 닫는다 — 그래서 화면은 돌아온 글의 `closedReason` 으로 그린다.
   */
  closeAsk(channelId: string, messageId: string, reason?: 'held'): Promise<MessageRow> {
    return this.req('POST', `/channels/${channelId}/messages/${messageId}/ask-close`, reason ? { reason } : {});
  }
  /** 묶음 카드의 한 줄에 답한다(선택 카드 P1) — 서버가 원본에 누른 사람 이름으로 적는다. 돌아오는 것은 묶음 행이다. */
  answerBundleItem(
    channelId: string, bundleId: string, rootId: string, optionId: string,
    once?: { ghUser?: string; relaxChecks: boolean; number: number; headSha: string; failedChecks?: string[] },
  ): Promise<MessageRow> {
    return this.req('POST', `/channels/${channelId}/messages/${bundleId}/ask-bundle/answer`, { rootId, optionId, ...(once ? { once } : {}) });
  }
  /** 「남은 n개 추천대로」 — 줄마다 결과(답함·뺌과 그 까닭)를 돌려준다. 되돌릴 수 없는 줄은 서버가 뺀다. */
  acceptRecommendedBundle(channelId: string, bundleId: string): Promise<{ message: MessageRow; results: BundleAcceptResult[] }> {
    return this.req('POST', `/channels/${channelId}/messages/${bundleId}/ask-bundle/accept-recommended`, {});
  }
  async inboxUnread(): Promise<InboxEntry[]> {
    return (await this.req<{ entries: InboxEntry[] }>('GET', '/inbox?unread=1')).entries;
  }
  /**
   * 메시지를 고친다. 수정으로 넣은 멘션도 서버가 부르지만(076) 몇 명을 불렀는지는 화면에
   * 쓰지 않으므로 읽지 않는다.
   *
   * `mentionSkipped` 는 새 멘션을 넣었는데 서버가 **부르지 않은** 이유다(작성 뒤 24시간이
   * 지났거나 에이전트의 글). 없으면 null — 옛 서버도 null 이다.
   */
  async editMessage(
    channelId: string, messageId: string, body: string,
  ): Promise<{ message: MessageRow; mentionSkipped: MentionEditSkipReason | null }> {
    const res = await this.reqWithHeaders<MessageRow>('PATCH', `/channels/${channelId}/messages/${messageId}`, { body });
    const skipped = res.headers.get(MENTION_EDIT_SKIPPED_HEADER);
    return {
      message: res.body,
      mentionSkipped: skipped === 'too_old' || skipped === 'agent_author' ? skipped : null,
    };
  }

  /**
   * 메시지를 지운다. **돌아오는 것이 두 가지다.**
   *
   * 보통은 204(=`undefined`) 다 — 행이 사라졌다. 답글이 남은 스레드 머리를 지웠을 때만
   * 200 으로 **자리표시자 행**이 온다(본문·첨부·리액션이 떼어진 행). 그 스레드는 계속
   * 열려 있어야 하므로 부른 쪽은 목록에서 빼는 대신 이 행을 덮는다.
   */
  deleteMessage(channelId: string, messageId: string): Promise<MessageRow | undefined> {
    return this.req('DELETE', `/channels/${channelId}/messages/${messageId}`);
  }

  /**
   * 채널로 함께 올린 스레드 답을 채널에서 거둔다(#231 되돌리기). 메시지는 지우지 않는다 —
   * 갱신된 행이 돌아오고 `alsoInChannel` 만 false 다.
   */
  recallFromChannel(channelId: string, messageId: string): Promise<MessageRow> {
    return this.req('DELETE', `/channels/${channelId}/messages/${messageId}/also-in-channel`);
  }

  /**
   * 이미 쓴 스레드 답을 나중에 채널로 올린다 — 거두기와 **같은 자원의 PUT** 이다.
   * 새 메시지를 만들지 않으므로 돌아오는 것은 갱신된 같은 행이고 `alsoInChannel` 만 true 다.
   */
  postToChannel(channelId: string, messageId: string): Promise<MessageRow> {
    return this.req('PUT', `/channels/${channelId}/messages/${messageId}/also-in-channel`);
  }

  async listAgents(): Promise<AgentView[]> {
    return (await this.req<{ agents: AgentView[] }>('GET', '/accounts/agents')).agents;
  }

  createAgent(input: { handle: string; displayName: string } & Partial<AgentConfig>): Promise<AgentView> {
    return this.req('POST', '/accounts/agents', input);
  }

  async listPats(accountId: string): Promise<PatView[]> {
    const res = await this.req<{ pats: PatView[] }>('GET', `/accounts/${accountId}/pats`);
    return res.pats;
  }

  async revokePat(accountId: string, label: string): Promise<{ revoked: number }> {
    return this.req('DELETE', `/accounts/${accountId}/pats/${encodeURIComponent(label)}`);
  }

  /** `mcpServers` 는 정의(AgentConfig)가 아니라 레지스트리 이름의 부분집합이라 따로 받는다. */
  updateAgent(
    id: string, patch: Partial<AgentConfig> & { handle?: string; displayName?: string; mcpServers?: string[]; trustSiblings?: boolean; sharedInstructions?: boolean; sharedInstructionsRevision?: number },
  ): Promise<AgentView> {
    return this.req('PATCH', `/accounts/agents/${id}`, patch);
  }

  /**
   * 에이전트를 비활성화하거나 다시 활성화한다(#251). 설정 저장이 아니라 감사 대상 생애주기
   * 상태이므로 `updateAgent` 와 별도 메서드로 둔다. 요청 본문은 `{ disabled }` 하나만 보내며,
   * 다른 필드를 보내면 서버가 거절한다.
   */
  setAgentDisabled(id: string, disabled: boolean): Promise<AgentView> {
    return this.req('PATCH', `/accounts/agents/${id}`, { disabled });
  }

  /**
   * 줄 빼기(g1) — 위임의 저장된 줄 하나를 거둔다. 소유자 사람 세션만(다른 사람은 404). 상시 줄은 409 `standing_line`.
   * 카드 meta `permissionRequest.lineId` 가 있을 때만 부른다(그 값을 싣는 서버에만 이 라우트가 있다).
   */
  async revokeMandateLine(mandateId: string, lineId: string): Promise<{ ok: true; lineId: string; revokedAt: string }> {
    return this.req('DELETE', `/mandates/${mandateId}/lines/${lineId}`);
  }

  /**
   * 에이전트를 **명부에서 내린다**(#836). 되돌리는 길이 없다 — 비활성화(`setAgentDisabled`)와
   * 다른 조작이라 라우트도 다르다.
   *
   * 응답이 없다(204). 서버가 그 에이전트를 목록에서 빼므로 돌려줄 정의가 없다 — 부르는 쪽은
   * 목록에서 지우면 된다.
   */
  async deleteAgent(id: string): Promise<void> {
    return this.req('DELETE', `/accounts/agents/${id}`);
  }

  /**
   * 러너에게 **종료를 요청한다**(#129). 재시작이 아니다 — harkroom 는 러너를 띄우지 않으므로
   * 다시 띄우는 것은 사람의 몫이다. 정의 수정(PATCH)과 섞지 않고 별도 라우트인 이유:
   * 이 값은 운영자가 편집하는 정의가 아니라 러너에게 보내는 일회성 요청이다.
   *
   * 응답은 갱신된 정의다 — 목록을 다시 받지 않고도 요청 시각을 바로 그린다.
   */
  /**
   * 러너를 갈아 띄운다 — 배정은 두고 오퍼레이터가 SIGTERM 뒤 곧바로 다시 띄운다. 새 MCP·지시문을
   * 읽히려는 버튼이다. 멈춰 둔 에이전트·배정 없음·오퍼레이터 오프라인은 409.
   */
  restartAgent(agentId: string, operatorId?: string): Promise<{ operatorId: string; operatorIds?: string[] }> {
    // MO5: `operatorId` 를 주면 그 기기 하나만, 안 주면 기기 전부(문지기 켬일 때만 여럿). 목록 밖이면 409 `not_allowed_device`.
    const q = operatorId ? `?operatorId=${encodeURIComponent(operatorId)}` : '';
    return this.req('POST', `/accounts/agents/${agentId}/restart${q}`);
  }

  /**
   * MO6 — 에이전트×기기 허용 표(관리자만, 꺼져 있으면 404). `mode` 는 서버가 지금 켠 상태다(D1): `on` 일 때만 더한 줄이
   * 실제로 돈다. `mode` 를 모르는 옛 서버는 칸이 없다 — 화면은 그때 `off` 로 읽는다.
   */
  listAllowedOperators(agentId: string): Promise<AllowedOperatorsView> {
    return this.req('GET', `/accounts/agents/${encodeURIComponent(agentId)}/allowed-operators`);
  }
  /**
   * `credentialId`(AG4, 서버 0.5.345~)를 주면 그 실행 줄을 같은 tx 로 허용 목록에 넣는다 — 기기만 서고 줄이 안 서는 일이 없다.
   * 옛 서버·AG4 꺼짐은 본문이 있으면 404 다. 안 주면 본문 없이 전과 같은 요청이다.
   */
  addAllowedOperator(agentId: string, operatorId: string, credentialId?: string): Promise<unknown> {
    return this.req('PUT', `/accounts/agents/${encodeURIComponent(agentId)}/allowed-operators/${encodeURIComponent(operatorId)}`,
      credentialId ? { credentialId } : undefined);
  }
  removeAllowedOperator(agentId: string, operatorId: string): Promise<unknown> {
    return this.req('DELETE', `/accounts/agents/${encodeURIComponent(agentId)}/allowed-operators/${encodeURIComponent(operatorId)}`);
  }

  /** 에이전트 상태 요약. `connections` 면 AI 연결도 본다(화면을 열 때만). 옛 서버는 404 — `lib/agentStates.ts` 가 물러난다. */
  listAgentStates(connections = false): Promise<{ agents: AgentStateView[]; connectionsChecked: boolean }> {
    return this.req('GET', `/accounts/agent-states?connections=${connections ? 1 : 0}`);
  }
  getAgentActivity(agentId: string): Promise<AgentActivityView> {
    return this.req('GET', `/accounts/agents/${agentId}/activity`);
  }
  /** 만료된 명령 허락을 한 번에 지운다. */
  clearExpiredToolGrants(accountId: string): Promise<{ removed: number }> {
    return this.req('DELETE', `/accounts/${accountId}/expired-grants?capability=tool.allow`);
  }

  requestAgentStop(agentId: string): Promise<AgentView> {
    return this.req('POST', `/accounts/agents/${agentId}/stop`);
  }

  /**
   * 그 종료 요청을 **되돌린다**(#427). `requestAgentStop` 의 대칭이다.
   *
   * 러너를 지금 띄우는 것이 아니다 — 지우는 것은 정의의 시각 둘이고, 그러면 **다음 기동
   * 때** 자동 기동 대상에 다시 들어온다(`runnerLauncher.startAll` 의 `!a.stopRequestedAt`
   * 필터). 그래서 이름이 `startAgent` 가 아니다.
   *
   * 요청이 없던 에이전트에 불러도 200 이다 — 부르는 쪽이 원한 상태가 이미 성립해 있는
   * 것이라 실패가 아니다(서버 `undoAgentStopRequest` 주석). 응답은 요청과 마찬가지로
   * 갱신된 정의라, 목록을 다시 받지 않고도 지워진 사실을 바로 그린다.
   */
  undoAgentStopRequest(agentId: string): Promise<AgentView> {
    return this.req('POST', `/accounts/agents/${agentId}/stop/undo`);
  }

  /**
   * 진행 중인 에이전트 PTY 세션 목록(#141). **내가 볼 수 있는 것만 온다** — 소유하지
   * 않은 에이전트의 세션은 목록에 아예 없다(403 이 아니라 부재다).
   */
  async agentSessions(): Promise<AgentSessionView[]> {
    const res = await this.req<{ sessions: AgentSessionView[] }>('GET', '/agent-sessions');
    return res.sessions;
  }

  /**
   * 볼 수 있는 채널에서 도는 턴 전부 — 남의 에이전트 것도 온다. 내가 시킨 턴에는 `requested`·`canStop` 이 실린다
   * (작성창 위 「내가 시킨 일」 줄의 재료). 칸을 모르는 옛 서버면 그 줄이 안 설 뿐이다.
   */
  async visibleTurns(): Promise<VisibleTurn[]> {
    const res = await this.req<{ sessions: VisibleTurn[] }>('GET', '/agent-sessions?scope=visible');
    return res.sessions;
  }

  /**
   * **아직 오지 않은 깨움 예약**(Agents 관제 4단계 — 대기). 세션 목록과 달리 이것은
   * 테이블에서 오므로 **릴레이가 끊겨도 답이 온다** — 화면이 "도는 턴은 모른다"와
   * "기다리는 것은 이만큼"을 한 자리에서 함께 말할 수 있는 근거다.
   */
  async agentWakes(): Promise<AgentWakeView[]> {
    const res = await this.req<{ wakes: AgentWakeView[] }>('GET', '/agent-wakes');
    return res.wakes;
  }

  /**
   * 이 스레드에서 지금 도는 턴(R1). 에이전트 id 와 시작 시각만 온다. 이 길을 안 띄운 서버는 404 다 —
   * 부르는 쪽(`useThreadTurns`)이 그것을 「읽는 길 없음」으로 가른다.
   */
  async threadTurns(rootId: string): Promise<{ agentAccountId: string; startedAt: string | null }[]> {
    const res = await this.req<{ turns: { agentAccountId: string; startedAt: string | null }[] }>(
      'GET', `/threads/${encodeURIComponent(rootId)}/turns`,
    );
    return res.turns;
  }

  /**
   * 이 스레드에서 시작해 다른 스레드에서 도는 턴과 기다리는 것. 꺼져 있거나 이 길이 없는 서버는 404 다 —
   * 그때는 다시 묻지 않고 줄도 세우지 않는다. 칸은 `lib/elsewhereWork` 가 골라 읽는다.
   */
  async threadElsewhere(rootId: string): Promise<unknown> {
    return this.req<unknown>('GET', `/threads/${encodeURIComponent(rootId)}/progress`);
  }

  /** 채널의 스레드마다 다른 스레드에 남은 일의 상태 하나(`{ threads: { 머리 id: 상태 } }`). 꺼져 있거나 이 길이 없는 서버는 404 다. */
  async channelElsewhere(channelId: string): Promise<unknown> {
    return this.req<unknown>('GET', `/channels/${encodeURIComponent(channelId)}/progress`);
  }

  /**
   * 이 스레드의 안 끝난 작업 나무(B1). 읽기 권한이 없는 서버는 이 길이 없다(404) —
   * 부르는 쪽이 그것을 「작업 기록이 꺼져 있음」으로 가른다. 칸은 서랍(`lib/threadWork`)이 골라 읽는다.
   */
  async threadWork(rootId: string): Promise<unknown> {
    const res = await this.req<{ works?: unknown }>(
      'GET', `/threads/${encodeURIComponent(rootId)}/work?state=open,running,waiting`,
    );
    return res.works ?? [];
  }

  /**
   * 이 스레드의 작업 나무 전부 — 끝난 작업까지(상태로 거르지 않는다). 「작업별 비용」 칸(V9b)의 재료다.
   * 위 `threadWork` 보다 답이 크다 — 되풀이해서 부르지 않는다(`lib/useWorkCost` 가 읽는 때를 정한다).
   */
  async threadWorkAll(rootId: string): Promise<unknown> {
    const res = await this.req<{ works?: unknown }>('GET', `/threads/${encodeURIComponent(rootId)}/work`);
    return res.works ?? [];
  }

  /**
   * 세션 하나에 attach 한다. 인가는 **여기서** 끝난다 — 돌려받는 티켓은 그 세션 하나에만
   * 쓸 수 있는 1회용이고, WS 핸드셰이크는 그 티켓만 소모한다.
   *
   * 쓰기 차례는 이 응답에 없다 — attach 뒤 서버가 소켓으로 `writer` 프레임을 보내 알린다
   * (`agentTerminal.ts::AttachCallbacks.onWriter`). 응답에 실으면 attach
   * 시점의 판정이 얼어붙어, 다른 창이 붙고 떠나며 차례가 오가는 사실을 담지 못한다.
   */
  attachAgentSession(sessionId: string): Promise<{ ticket: string; session: AgentSessionView }> {
    return this.req('POST', `/agent-sessions/${sessionId}/attach`);
  }

  /**
   * 도는 턴 하나를 **그만두게 한다**(Agents 관제 3단계). 러너가 그 턴의 PTY 에 SIGTERM 을
   * 보낸다.
   *
   * **러너 종료(`stopAgent`)와 다른 일이다** — 이쪽은 러너가 살아 있어 다음 멘션을
   * 정상으로 받는다. 두 호출을 한 버튼에 묶지 마라: 사람은 폭주를 멈추려고 팀원을 해고한다.
   *
   * 성공은 `202` 이고 **끝났다는 뜻이 아니다**: 하네스가 SIGTERM 을 정리하는 시간이 있고,
   * 끝의 증거는 그 턴이 스레드에 남기는 실패 카드다. 그래서 화면은 이 프라미스가 풀린
   * 것으로 "중단됐다"고 말하지 않고 목록이 사라지는 것으로 말한다.
   *
   * 404 는 실패로 다루지 않는 편이 낫다 — 누르는 사이에 턴이 스스로 끝난 것이고(26초짜리
   * 턴에서 흔하다), 사람이 원한 결과와 같다. 409 는 사유가 둘이다(`no_runner` ·
   * `runner_outdated`) — 사람이 할 일이 다르므로 문구를 뭉치지 않는다.
   */
  cancelAgentSession(sessionId: string): Promise<{ ok: true }> {
    return this.req('POST', `/agent-sessions/${encodeURIComponent(sessionId)}/cancel`);
  }

  /**
   * 진행 중인 턴이 없어도 스스로 인터랙티브 터미널을 연다(#337).
   * 세션이 아니라 **스레드**를 가리킨다 — 러너가 세션을 확보(없으면 생성)해 인터랙티브
   * PTY 를 띄우고, 응답의 티켓은 attach 와 같은 1회용이라 기존 attach 흐름에 그대로
   * 합류한다. 실패(러너 오프라인 404 / 구버전 409 / codex 거절 409 / 응답 없음 504)는
   * 서버 문구 그대로 ApiError 로 던진다 — 화면이 그 문구를 그대로 보여준다.
   */
  /**
   * 인터랙티브 터미널을 연다(#337). 진행 중인 턴이 있으면 러너가 그 세션을 그대로 주고,
   * 없으면 새 PTY 를 띄운다 — 어느 쪽이든 티켓 하나로 수렴한다.
   */
  openInteractiveSession(
    agentAccountId: string, channelId: string, threadRootId: string,
  ): Promise<{ ticket: string; session: AgentSessionView; waiting: boolean }> {
    return this.req('POST', '/agent-sessions/interactive', { agentAccountId, channelId, threadRootId });
  }

  /** WS 핸드셰이크용 단기 1회용 티켓. 연결 시도마다 새로 받는다. */
  async wsTicket(): Promise<string> {
    const res = await this.req<{ ticket: string }>('POST', '/ws-ticket');
    return res.ticket;
  }

  /** 이모지는 경로에 들어가므로 인코딩한다 — 그림문자는 URL 에 그대로 실을 수 없다. */
  addReaction(channelId: string, messageId: string, emoji: string): Promise<void> {
    return this.req('PUT', `/channels/${channelId}/messages/${messageId}/reactions/${encodeURIComponent(emoji)}`);
  }

  removeReaction(channelId: string, messageId: string, emoji: string): Promise<void> {
    return this.req('DELETE', `/channels/${channelId}/messages/${messageId}/reactions/${encodeURIComponent(emoji)}`);
  }

  /**
   * 파일 하나를 올린다. `FormData` 를 쓰므로 Content-Type 을 직접 정하지 않는다 —
   * boundary 는 브라우저가 만든다.
   *
   * **`fetch` 가 아니라 `XMLHttpRequest` 다.** 이유는 하나뿐이다: fetch 는 요청 바디가
   * 얼마나 갔는지 알려 주지 않는다(`ReadableStream` 업로드는 아직 이 런타임에서 못 쓴다).
   * 진행률을 못 받으면 화면이 "올리는 중"을 **길이 없는 스피너**로만 그릴 수 있고, 그러면
   * 큰 파일에서 멈춘 것과 가는 중인 것이 구별되지 않는다 — 사람이 오류로 읽는 자리다.
   *
   * `onProgress` 는 0~1 이다. 서버가 total 을 안 주는 경우(`lengthComputable === false`)에는
   * **부르지 않는다** — 가짜 비율을 그리면 막대가 거짓말을 한다.
   */
  upload(file: File, onProgress?: (fraction: number) => void, signal?: AbortSignal): Promise<AttachmentRow> {
    const form = new FormData();
    form.append('file', file);
    return new Promise<AttachmentRow>((resolve, reject) => {
      const xhr = new XMLHttpRequest();
      // 작성창에서 칩을 떼면 끊는다 — 안 끊으면 버린 업로드가 동시 업로드 자리를 끝까지 잡는다.
      if (signal) {
        if (signal.aborted) { reject(new ApiError(0, 'upload_aborted', 'aborted')); return; }
        signal.addEventListener('abort', () => xhr.abort(), { once: true });
      }
      // 올리기는 늘 https 다 — 끊기면 다시 보낼 수 없고(중복을 거르지 않는다) 진행률을 처음부터 다시 그려야 한다.
      xhr.open('POST', `${this.baseUrl}/uploads`);
      if (this.token) xhr.setRequestHeader('authorization', `Bearer ${this.token}`);
      if (onProgress) {
        xhr.upload.onprogress = (e) => {
          if (e.lengthComputable && e.total > 0) onProgress(Math.min(1, e.loaded / e.total));
        };
      }
      xhr.onload = () => {
        // 바이트가 다 간 뒤에도 서버가 저장·검증을 하는 동안은 응답이 안 온다. 그 구간을
        // 100% 로 못박아 둔다 — 99% 에서 멈춘 막대는 실패처럼 보인다.
        onProgress?.(1);
        let body: unknown = null;
        try { body = JSON.parse(xhr.responseText) as unknown; } catch { body = null; }
        if (xhr.status >= 200 && xhr.status < 300) {
          resolve(body as AttachmentRow);
          return;
        }
        const err = (body as { error?: Partial<ApiErrorDetail> } | null)?.error;
        reject(new ApiError(xhr.status, err?.code ?? 'upload_failed', err?.message ?? `HTTP ${xhr.status}`));
      };
      // 네트워크가 끊긴 경우다. status 는 0 이라 위의 분기로는 잡히지 않는다.
      xhr.onerror = () => reject(new ApiError(0, 'upload_failed', 'network error'));
      xhr.onabort = () => reject(new ApiError(0, 'upload_aborted', 'aborted'));
      xhr.send(form);
    });
  }

  /**
   * 미리보기(아티팩트) 서명 경로를 받는다(서버 0.3.131~, #1045). iframe 은 Bearer 헤더를 못 싣기 때문에
   * 60초짜리 서명 경로를 받아 프레임에 띄운다 — 토큰은 그 URL 에 없다. 열 때마다 새로 받는다(만료는
   * 오류가 아니라 재발급 사유다). 절대 URL 은 이 앱이 아는 서버 주소로 짓는다(`previewUrl`).
   */
  issuePreview(attachmentId: string): Promise<PreviewTicket> {
    return this.req('POST', `/attachments/${attachmentId}/preview`);
  }

  /**
   * 서명 경로 → 프레임에 넣을 절대 URL. 서버는 프록시 뒤라 자기 공개 주소를 모른다.
   * 접속 주소가 아니라 `baseUrl` 이다 — 이 URL 은 화면에 남아 복사될 수 있다.
   */
  previewUrl(path: string): string {
    return `${this.baseUrl}${path}`;
  }

  /**
   * 첨부 바이트를 받는다. **토큰을 URL 에 넣지 않는다** — 서버 로거가 URL 을 기록하므로
   * 쿼리 파라미터로 넘기면 자격증명이 평문으로 로그에 남는다. `<img src>` 와 `<a href>` 는
   * 헤더를 붙일 수 없으니, 호출부가 이 blob 으로 objectURL 을 만들어 쓴다.
   */
  async fetchAttachment(
    id: string,
    opts: { onProgress?: (loaded: number, total: number | null) => void; signal?: AbortSignal } = {},
  ): Promise<Blob> {
    const init: RequestInit = {
      headers: this.token ? { authorization: `Bearer ${this.token}` } : {},
      signal: opts.signal,
    };
    // 진행률을 그리는 저장은 몸을 조각으로 읽어야 해서 https 로 받는다(`fetchVia` 는 다 받은 뒤 준다).
    const res = opts.onProgress
      ? await fetch(`${this.baseUrl}/attachments/${id}`, init)
      : await this.fetchVia(`/attachments/${id}`, init, true);
    // 404 는 「서버에 없다」로 따로 말한다(controller 의 `attachment.missing` 문구, security #1476 n3 — 전에는 모든 실패가
    // `attachment_failed` 라 그 문구가 한 번도 나오지 않았다). 그 밖은 「불러오지 못했다」.
    if (res.status === 404) throw new ApiError(404, 'attachment_missing', 'HTTP 404');
    if (!res.ok) throw new ApiError(res.status, 'attachment_failed', `HTTP ${res.status}`);
    // 진행률을 원할 때만 몸을 조각으로 읽는다(저장 P2). 그림 미리보기 같은 다른 호출은 예전대로 `blob()` 이다.
    // 전체는 서버의 `content-length`(`attachmentRoutes`)다 — 없거나 0 이면 null 이고 부르는 쪽은 %를 지어내지 않는다.
    if (!opts.onProgress || !res.body) return res.blob();
    const header = Number(res.headers.get('content-length'));
    const total = Number.isFinite(header) && header > 0 ? header : null;
    const reader = res.body.getReader();
    const chunks: Uint8Array[] = [];
    let loaded = 0;
    opts.onProgress(0, total);
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      chunks.push(value);
      loaded += value.byteLength;
      opts.onProgress(loaded, total);
    }
    return new Blob(chunks as BlobPart[], { type: res.headers.get('content-type') ?? '' });
  }

  /**
   * 아바타 바이트를 받는다(#159). `fetchAttachment` 과 같은 이유로 토큰을 URL 에 넣지 않고,
   * 받은 blob 으로 objectURL 을 만들어 그린다. 첨부와 **다른 라우트**인 이유: 첨부 다운로드는
   * 메시지에 붙지 않은 업로드를 올린 사람에게만 내주고, 아바타는 영원히 메시지에 붙지 않는다.
   */
  async fetchAvatar(accountId: string): Promise<Blob> {
    const res = await this.fetchVia(`/accounts/${accountId}/avatar`, {
      headers: this.token ? { authorization: `Bearer ${this.token}` } : {},
      // 주소가 계정마다 **하나**라 사진을 바꿔도 같은 URL 이다. 웹뷰 HTTP 캐시가 옛 응답을 쥐고 있으면 새 첨부 id 로
      // 다시 받아도 옛 바이트가 온다. 캐시는 `Identity` 의 첨부 id 키 메모리 캐시 하나로 충분하다.
      cache: 'no-store',
    }, true);
    if (!res.ok) throw new ApiError(res.status, 'avatar_failed', `HTTP ${res.status}`);
    return res.blob();
  }

  /**
   * 사진 맞추기의 원본과 그 첨부 id·지난번 자리(`AVATAR_SOURCE_HEADER`). 자기 자신·자기 에이전트만 받는다(서버 판정).
   * **원본이 없으면(옛 사진·옛 서버) null** — 화면은 걸린 아바타를 원본으로 연다.
   */
  async fetchAvatarSource(accountId: string): Promise<{ blob: Blob; meta: AvatarSourceMeta } | null> {
    const res = await this.fetchVia(`/accounts/${accountId}/avatar/source`, {
      headers: this.token ? { authorization: `Bearer ${this.token}` } : {},
    }, true);
    if (res.status === 404) return null;
    if (!res.ok) throw new ApiError(res.status, 'avatar_source_failed', `HTTP ${res.status}`);
    const meta = parseAvatarSource(res.headers.get(AVATAR_SOURCE_HEADER));
    // 헤더가 없으면(노출 안 된 CORS 등) 원본을 어느 첨부로 가리킬지 모른다 — 없는 것으로 친다.
    if (!meta) return null;
    return { blob: await res.blob(), meta };
  }

  /**
   * 워크스페이스 아이콘 바이트(커뮤니티 레일의 사진). `fetchAvatar` 와 같은 이유로 토큰을 URL 에
   * 넣지 않는다. **걸린 것이 없으면(404) null** 이다 — 레일은 그때 이름 첫 글자로 폴백한다.
   * 이 라우트가 없는 옛 서버도 404 라 같은 폴백으로 떨어진다.
   */
  async fetchWorkspaceIcon(): Promise<Blob | null> {
    const res = await this.fetchVia(`/workspace/icon`, {
      headers: this.token ? { authorization: `Bearer ${this.token}` } : {},
    }, true);
    if (res.status === 404) return null;
    if (!res.ok) throw new ApiError(res.status, 'workspace_icon_failed', `HTTP ${res.status}`);
    return res.blob();
  }

  /** 워크스페이스 아이콘을 건다(첨부 id) 또는 지운다(**명시적 null**) — owner/admin 전용. */
  setWorkspaceIcon(attachmentId: string | null): Promise<{ iconAttachmentId: string | null }> {
    return this.req('PUT', '/settings/workspace-icon', { attachmentId });
  }

  /**
   * 내 아바타를 정하거나(첨부 id) 지운다(**명시적 null**). 키를 생략하지 않는다 —
   * `undefined` 는 `JSON.stringify` 가 버려서 지우기가 조용히 무시된다.
   */
  setAvatar(attachmentId: string | null, source?: AvatarSourceRef): Promise<{ avatarAttachmentId: string | null }> {
    return this.req('PUT', '/accounts/me/avatar', source ? { attachmentId, source } : { attachmentId });
  }
  /**
   * 에이전트의 사진. **자기 사진을 올릴 손이 없으므로** 소유자·admin 이 대신 건다
   * (서버가 `requireOwnerOrAdmin` 으로 판정한다).
   */
  setAgentAvatar(
    agentId: string, attachmentId: string | null, source?: AvatarSourceRef,
  ): Promise<{ avatarAttachmentId: string | null }> {
    return this.req('PUT', `/accounts/agents/${agentId}/avatar`, source ? { attachmentId, source } : { attachmentId });
  }

  markRead(ids: number[]): Promise<void> { return this.req('POST', '/inbox/read', { ids }); }
  createDm(accountIds: string[]): Promise<ChannelRow> { return this.req('POST', '/dms', { accountIds }); }
  /**
   * 비밀번호 재설정 코드(서버 #1409, 0.4.122~). 코드는 응답에 한 번만 실린다 — 저장하지 않는다.
   * 발급은 세션 + step-up(`unlockSecrets`) 뒤에만 된다(403 `step_up_required`).
   */
  /** `loginId` 는 이 필드를 더한 서버부터 싣는다(handle 과 다를 수 있다). 옛 서버는 안 실으니 없을 수 있다 — 화면은 그 줄을 안 그린다. */
  /**
   * 사람들의 로그인 ID(id → 로그인 ID) — `member.reset_password`(owner·admin)·세션만(서버가 거른다). `/accounts` 에는
   * 없다. 이 라우트가 없는 옛 서버는 404 다 — 부르는 쪽이 빈 표로 본다.
   */
  async loginIds(): Promise<Record<string, string>> {
    return (await this.req<{ loginIds: Record<string, string> }>('GET', '/accounts/login-ids')).loginIds ?? {};
  }
  issuePasswordResetCode(accountId: string): Promise<{ code: string; expiresAt: string; loginId?: string }> {
    return this.req('POST', `/accounts/${encodeURIComponent(accountId)}/password-reset-code`);
  }
  /** 살아 있는 코드를 거둔다 — 멱등. */
  revokePasswordResetCode(accountId: string): Promise<void> {
    return this.req('DELETE', `/accounts/${encodeURIComponent(accountId)}/password-reset-code`);
  }
  /** 코드로 비밀번호를 바꾸고 새 세션을 받는다. 실패는 하나(`400 invalid_reset_code`)다. */
  resetPasswordWithCode(loginId: string, code: string, newPassword: string): Promise<{ token: string }> {
    return this.req('POST', '/auth/password-reset', { loginId, code, newPassword });
  }
  /** 내게 발급된 재설정 코드 중 아직 확인하지 않은 것. 발급자는 id 로만 온다. */
  passwordResetNotices(): Promise<{ notices: PasswordResetNotice[] }> {
    return this.req('GET', '/auth/password-reset-notices');
  }
  ackPasswordResetNotices(ids: string[]): Promise<void> {
    return this.req('POST', '/auth/password-reset-notices/ack', { ids });
  }
  /** 초대 토큰을 발급한다 — admin 전용. 토큰은 생성 직후 한 번만 볼 수 있다. */
  createInvite(): Promise<string> {
    return (this.req<{ token: string }>('POST', '/invites')).then((r) => r.token);
  }
  /** 초대 메일을 보낸다(서버 0.4.278~). 메일이 나가면 응답에 토큰이 없다. 메일이 꺼진 서버는 409 `mail_disabled`. */
  sendInvite(email: string, locale: 'ko' | 'en'): Promise<InviteCreated> {
    return this.req<InviteCreated>('POST', '/invites', { email, locale });
  }
  /** 새 토큰으로 같은 주소에 다시 보낸다(앞 초대는 서버가 취소한다). */
  resendInvite(id: string, locale: 'ko' | 'en'): Promise<InviteCreated> {
    return this.req<InviteCreated>('POST', `/invites/${encodeURIComponent(id)}/resend`, { locale });
  }
  /** 낸 초대 목록(서버 0.4.276~). 토큰·해시는 오지 않는다. */
  async invites(): Promise<InviteView[]> {
    return (await this.req<{ invites: InviteView[] }>('GET', '/invites')).invites;
  }
  revokeInvite(id: string): Promise<void> {
    return this.req('DELETE', `/invites/${encodeURIComponent(id)}`);
  }
  /** 서버가 초대 메일을 보낼 수 있는가(`/healthz` 의 `mail`). 이 칸이 없는 옛 서버는 `off` 다. */
  async inviteMailStatus(): Promise<'on' | 'off'> {
    const health = await this.req<Partial<ServerHealth>>('GET', '/healthz');
    return health.mail === 'on' ? 'on' : 'off';
  }

  // --- 오퍼레이터·배정 ---------------------------------------------

  /** 내가 볼 수 있는 오퍼레이터. `operator.manage` 가 있으면 전부, 아니면 내 것만(서버가 가른다). */
  async operators(): Promise<OperatorView[]> {
    return (await this.req<{ operators: OperatorView[] }>('GET', '/operators')).operators;
  }

  /**
   * 그 오퍼레이터를 서버가 아는가 — 목록은 폐기한 것을 빼므로 「폐기됨」과 「모름」을 가르려면 따로 묻는다.
   * 옛 서버는 `checked` 를 싣지 않는다 → `null`(판단할 수 없음).
   */
  async operatorState(id: string): Promise<OperatorKnownState | null> {
    const { checked } = await this.req<{ checked?: { id: string; state: OperatorKnownState } }>(
      'GET', `/operators?check=${encodeURIComponent(id)}`);
    return checked?.id === id ? checked.state : null;
  }

  /** 1회용 등록 코드(`hkreg_`). 5분 안에 그 머신의 `harkroom-operator register` 에 넣는다. */
  operatorRegisterCode(): Promise<{ code: string; expiresAt: string }> {
    return this.req('POST', '/operators/register-codes');
  }

  /** 연결이 살아 있는 동안만 있다 — 오프라인이면 404. */
  operatorCapabilities(id: string): Promise<OperatorCapabilities> {
    return this.req('GET', `/operators/${id}/capabilities`);
  }

  revokeOperator(id: string): Promise<void> {
    return this.req('DELETE', `/operators/${id}`);
  }

  /** 사람이 붙이는 이름. `null`(또는 빈 값)이면 등록 때의 호스트명으로 돌아간다. */
  renameOperator(id: string, label: string | null): Promise<OperatorView> {
    return this.req('PATCH', `/operators/${id}`, { label });
  }

  /** 내 모든 기기의 구독 사용량. 모양은 `parseAllUsage` 가 본다. */
  providerUsage(): Promise<unknown> {
    return this.req('GET', '/accounts/me/provider-usage');
  }

  /** 올리기 전 안내를 확인했다 — 이때부터 켜 둔 내 기기들이 올린다. 되돌리는 길은 없고 기기마다 끈다. */
  confirmUsageNotice(): Promise<{ needsNotice: boolean }> {
    return this.req('PUT', '/accounts/me/provider-usage/notice', { confirmed: true });
  }

  /** 붙어 있는 내 기기들도 사용량을 다시 재게 한다. `operatorIds` 를 주면 그 기기만. */
  refreshProviderUsage(operatorIds?: string[]): Promise<{ started: number; devices: { operatorId: string; state: string }[] }> {
    return this.req('POST', '/accounts/me/provider-usage/refresh', operatorIds ? { operatorIds } : {});
  }

  /** 내 API 키별·모델별 토큰 사용량(서버 0.5.838~). 길이 없는 서버는 404. 모양은 `parseKeyUsage` 가 본다. */
  keyUsage(days: 1 | 7 | 30): Promise<unknown> {
    return this.req('GET', `/accounts/me/key-usage?days=${days}`);
  }

  /** 기기의 「사용량 올리기」. 끄면 서버가 그 기기의 값을 바로 지운다. 기기 주인만. */
  setUsageUpload(id: string, enabled: boolean): Promise<{ operatorId: string; upload: boolean }> {
    return this.req('PUT', `/operators/${id}/usage-upload`, { enabled });
  }

  /** 에이전트를 오퍼레이터에 배정한다. 능력에 없으면 409 `not_capable`. */
  assignAgent(agentId: string, operatorId: string): Promise<AgentAssignmentView> {
    return this.req('PUT', `/accounts/agents/${agentId}/assignment`, { operatorId });
  }

  unassignAgent(agentId: string): Promise<void> {
    return this.req('DELETE', `/accounts/agents/${agentId}/assignment`);
  }

  // --- 호출 범위 ---------------------------------------------------

  /**
   * capability grant(055). 에이전트 머지 권한(`repo.merge`, 스레드 3deac356)이 첫 화면 사용자다 — scope 는
   * `repo:<owner>/<name>`, 주는 사람은 그 에이전트의 소유자(사람), 거두기는 소유자나 admin. 판정은 전부 서버.
   */
  listGrants(accountId: string): Promise<GrantRow[]> {
    return this.req<{ grants: GrantRow[] }>('GET', `/accounts/${accountId}/grants`).then((r) => r.grants);
  }
  putGrant(accountId: string, body: { capability: Capability; scope: string; expiresAt?: string | null; allowAgentCause?: boolean; limits?: ApiGrantLimits; writeNeedsHumanCause?: boolean; delegateDepth?: number }): Promise<GrantRow[]> {
    return this.req<{ grants: GrantRow[] }>('PUT', `/accounts/${accountId}/grants`, body).then((r) => r.grants);
  }
  /**
   * 머지 거절 카드의 [7일 주기](스레드 febe9ff8 P3·P5). 소유자 사람 세션만 — scope·기한은 서버가 거절 기록과 상수로 정한다.
   * 본문은 보내지 않는다(서버도 읽지 않는다).
   */
  grantFromMergeDenial(agentId: string, denialId: string): Promise<{ repo: string; expiresAt: string; cardMessageId: string | null }> {
    return this.req('POST', `/agents/${agentId}/merge-denials/${denialId}/grant`);
  }
  /**
   * 에이전트의 머지 계정 보고(D1, #1472) — 한 번 머지 카드의 [계정 바꾸기]가 다른 기기에서 도는 에이전트의 계정을 고를 때 쓴다.
   * 소유자 사람 세션만. `logins` 는 그 기기 주인에게만 온다.
   */
  /**
   * 이 사람이 그 채널에서 이 에이전트의 권한 카드를 정할 수 있나(P1 #1662, 서버 0.4.315~). 버튼을 그릴지는 이 값으로 정한다 —
   * 판정은 누를 때 서버가 다시 한다. `decideScope` 는 「누가 정하나」 문구를 고르는 값이다. `requestId` 를 주면 그 카드의 `card` 도 받는다.
   */
  decideCheck(agentId: string, channelId: string, requestId?: string): Promise<DecideCheck> {
    const card = requestId ? `&requestId=${encodeURIComponent(requestId)}` : '';
    return this.req('GET', `/agents/${encodeURIComponent(agentId)}/decide-check?channelId=${encodeURIComponent(channelId)}${card}`);
  }
  /** 이 카드로 일의 스레드에 더한 허락을 뺀다 — 에이전트 주인의 사람 세션만. */
  revokeWorkLine(requestId: string): Promise<{ ok: true; lineId: string; revokedAt: string }> {
    return this.req('DELETE', `/permission-requests/${encodeURIComponent(requestId)}/line`);
  }
  cardWork(agentId: string, requestId: string): Promise<CardWork> {
    return this.req('GET', `/agents/${encodeURIComponent(agentId)}/permission-requests/${encodeURIComponent(requestId)}/work`);
  }
  /** 소유자 확인 카드의 내용 — 소유자의 사람 세션에만 온다. 화면은 저장하지 않는다. */
  ownerApproval(messageId: string): Promise<OwnerApprovalView> {
    return this.req('GET', `/owner-approvals/${messageId}`);
  }
  /** 이번 한 번 허락. `digest` 는 화면에 보인 내용의 것이다 — 그 사이 바뀌었으면 409 `content_changed`. */
  approveOwnerApproval(messageId: string, digest: string): Promise<MessageRow> {
    return this.req('POST', `/owner-approvals/${messageId}/approve`, { digest });
  }
  /** 설정 변경 승인 카드의 내용 — 설정 변경을 맡긴 사람의 세션에만 온다. 화면은 저장하지 않는다. */
  settingApproval(messageId: string): Promise<SettingApprovalView> {
    return this.req('GET', `/setting-approvals/${messageId}`);
  }
  /** 보인 변경을 승인한다 — 그 사이 설정이 바뀌었으면 409 이고 아무것도 적용되지 않는다. */
  approveSettingApproval(messageId: string, digest: string): Promise<MessageRow> {
    return this.req('POST', `/setting-approvals/${messageId}/approve`, { digest });
  }
  /** 설정 변경을 맡은 에이전트들과, 이 서버가 그 기능을 켰는지. 사람 세션에만 온다. */
  settingDelegates(): Promise<SettingDelegates> { return this.req('GET', '/setting-delegates'); }
  giveSettingDelegate(agentId: string): Promise<unknown> { return this.req('PUT', `/accounts/${agentId}/setting-delegate`); }
  revokeSettingDelegate(agentId: string): Promise<unknown> { return this.req('DELETE', `/accounts/${agentId}/setting-delegate`); }
  /** 내가 맡긴 변경의 기록, 새것부터 한 쪽. */
  settingChanges(q: SettingChangeQuery = {}): Promise<SettingChangePage> {
    const s = new URLSearchParams(Object.entries(q).filter((e): e is [string, string] => typeof e[1] === 'string')).toString();
    const qs = s ? `?${s}` : '';
    return this.req('GET', `/setting-changes${qs}`);
  }
  previewSettingRevert(id: string): Promise<SettingRevertPreview> {
    return this.req('POST', `/setting-changes/${id}/revert`, { apply: false });
  }
  /** 고른 칸을 바꾸기 전 값으로. 그 사이 값이 바뀌었으면 409 `settings_changed` 이고 아무것도 쓰지 않는다. */
  applySettingRevert(id: string, fields: string[], digest: string): Promise<{ changeId: string; batchId: string; pausedNow: number }> {
    return this.req('POST', `/setting-changes/${id}/revert`, { apply: true, fields, digest });
  }
  /** 기록에 남은 값을 찾고(`apply` 거짓), 가린다(참). 값은 이 요청에만 싣는다. */
  withholdSettingValue(value: string, apply: boolean): Promise<SettingWithholdFound> {
    return this.req('POST', '/setting-changes/withhold', { value, apply });
  }
  getMergeAccounts(agentId: string, operatorId?: string): Promise<import('@harkroom/shared/operatorProtocol').MergeAccountsView & { operatorIds?: string[] }> {
    const q = operatorId ? `?operatorId=${encodeURIComponent(operatorId)}` : '';
    return this.req('GET', `/agents/${encodeURIComponent(agentId)}/merge-accounts${q}`);
  }
  /**
   * 권한 요청 카드의 [이번 한 번 머지](스레드 1b75d7a0). 소유자 사람 세션만. 저장소·PR·head 는 서버가 요청에 묶인 거절 기록에서
   * 가져온다 — 보내는 것은 gh 계정과 CI 완화 여부뿐이다.
   */
  approvePermissionOnce(agentId: string, requestId: string, body: { ghUser?: string; relaxChecks: boolean; number: number; headSha: string; failedChecks?: string[] }): Promise<{ status: string; approvalExpiresAt?: string; cardMessageId: string | null }> {
    return this.req('POST', `/agents/${agentId}/permission-requests/${requestId}/approve-once`, body);
  }
  /**
   * 사람의 역할을 바꾼다(055). admin 이상만 — admin 임명·해제는 owner 만, owner 는 이 길로 정하지 않는다(서버 `grantRoutes.ts`).
   * 서버가 `grant.changed` 를 보내므로 디렉터리·내 정보는 그 신호로 다시 읽힌다.
   */
  setRole(accountId: string, role: Exclude<Role, 'owner'>): Promise<{ role: Role }> {
    return this.req('PUT', `/accounts/${accountId}/role`, { role });
  }
  deleteGrant(accountId: string, capability: Capability, scope: string): Promise<void> {
    return this.req('DELETE', `/accounts/${accountId}/grants/${encodeURIComponent(capability)}?scope=${encodeURIComponent(scope)}`);
  }
  /** 명령 글자 없이 줄 id 로 거둔다 — 새 서버만 싣는 칸(`hidden`·`principal`)이 있는 줄에서만 부른다. */
  deleteGrantById(accountId: string, grantId: string): Promise<void> {
    return this.req('DELETE', `/accounts/${encodeURIComponent(accountId)}/grants/by-id/${encodeURIComponent(grantId)}`);
  }

  /** 에이전트의 역할(적어 두기만 한다). 길이 없는 서버는 404 — 그때 절을 그리지 않는다. 나머지 둘은 이 읽기가 답한 뒤에만 부른다. */
  agentRole(agentId: string): Promise<RoleAnswer> {
    return this.req('GET', `/agent-roles/${encodeURIComponent(agentId)}`);
  }
  putAgentRole(agentId: string, body: RoleWrite): Promise<RoleAnswer> {
    return this.req('PUT', `/agent-roles/${encodeURIComponent(agentId)}`, body);
  }
  revokeAgentRole(agentId: string): Promise<RoleAnswer> {
    return this.req('DELETE', `/agent-roles/${encodeURIComponent(agentId)}`);
  }

  /** 「사용 허용」. 길이 없거나 꺼진 서버는 404 — 그때 화면은 옛 「누가 부를 수 있나」로 선다. 나머지는 이 읽기가 답한 뒤에만 부른다. */
  listUseGrants(agentId: string): Promise<UseGrantList> {
    return this.req('GET', `/accounts/agents/${encodeURIComponent(agentId)}/use-grants`);
  }
  previewUseGrant(agentId: string, body: UseGrantWrite): Promise<UseGrantPreview> {
    return this.req('POST', `/accounts/agents/${encodeURIComponent(agentId)}/use-grants/preview`, body);
  }
  createUseGrant(agentId: string, body: UseGrantWrite): Promise<UseGrantWriteResult> {
    return this.req('POST', `/accounts/agents/${encodeURIComponent(agentId)}/use-grants`, body);
  }
  updateUseGrant(agentId: string, grantId: string, body: UseGrantWrite & { rev: string }): Promise<UseGrantWriteResult> {
    return this.req('PUT', `/accounts/agents/${encodeURIComponent(agentId)}/use-grants/${encodeURIComponent(grantId)}`, body);
  }
  /** `seen` 은 화면이 보여 준 앞날이다. 서버가 다시 셈해 다르면 거두지 않고 `outcome` 으로 답한다. */
  revokeUseGrant(agentId: string, grantId: string, seen: UseSeen): Promise<UseRevokeResult> {
    return this.req('POST', `/accounts/agents/${encodeURIComponent(agentId)}/use-grants/${encodeURIComponent(grantId)}/revoke`, { seen });
  }
  /** 위임 대기 줄(E2) 허락·거절 — 루트 사람만(외부 API P5, #1157). 거절은 줄을 지운다(아래도 함께). */
  approveDelegation(grantId: string): Promise<void> {
    return this.req('POST', `/grants/${grantId}/approve`);
  }
  declineDelegation(grantId: string): Promise<void> {
    return this.req('POST', `/grants/${grantId}/decline`);
  }

  /** API 연결(098, 외부 API 권한 C안). 사람만 쓴다 — 판정은 서버 `connectorRoutes.ts`. 키 값은 오가지 않는다(비밀 id 만). */
  listConnectors(): Promise<ApiConnectorView[]> {
    return this.req<{ connectors: ApiConnectorView[] }>('GET', '/connectors').then((r) => r.connectors);
  }
  createConnector(body: { name: string; baseUrl: string; authKind: ApiAuthKind; authHeader?: string | null; secretId?: string | null; tokenUrl?: string | null; tokenForm?: ApiTokenForm | null; methods: ApiMethod[] }): Promise<ApiConnectorView> {
    return this.req<{ connector: ApiConnectorView }>('POST', '/connectors', body).then((r) => r.connector);
  }
  patchConnector(id: string, body: { baseUrl?: string; authKind?: ApiAuthKind; authHeader?: string | null; secretId?: string | null; tokenUrl?: string | null; tokenForm?: ApiTokenForm | null; methods?: ApiMethod[] }): Promise<{ connector: ApiConnectorView; suspendedGrants: number }> {
    return this.req('PATCH', `/connectors/${id}`, body);
  }
  deleteConnector(id: string): Promise<void> {
    return this.req('DELETE', `/connectors/${id}`);
  }

  /**
   * 비밀 보관소(085, 사람용 REST). 값은 **보내기만** 한다 — 서버는 값이나 그 해시를 어떤 응답에도 싣지 않는다.
   * 남의 비밀은 있어도 404 다(이름은 권한의 지도). 판정은 전부 서버 — `secretRoutes.ts`.
   */
  listSecrets(): Promise<{ enabled: boolean; secrets: SecretView[] }> {
    return this.req('GET', '/secrets');
  }
  // 외부 봇 — 판정은 전부 서버(관리자 로그인만). 기능이 꺼진 서버는 404 다.
  listExternalAgents(): Promise<ExternalAgentView[]> {
    return this.req<{ agents: ExternalAgentView[] }>('GET', '/external-agents').then((r) => r.agents);
  }
  externalAgent(id: string): Promise<ExternalAgentView> { return this.req('GET', `/external-agents/${id}`); }
  createExternalAgent(body: { handle: string; displayName: string }): Promise<ExternalAgentView> { return this.req('POST', '/external-agents', body); }
  setExternalWebhook(id: string, body: { url: string; key: string }): Promise<ExternalAgentView> { return this.req('PUT', `/external-agents/${id}/webhook`, body); }
  createExternalToken(id: string): Promise<{ id: string; token: string; expiresAt: string }> { return this.req('POST', `/external-agents/${id}/tokens`, {}); }
  revokeExternalToken(id: string, tokenId: string): Promise<ExternalAgentView> { return this.req('DELETE', `/external-agents/${id}/tokens/${tokenId}`); }
  testExternalAgent(id: string): Promise<{ eventId: string }> { return this.req('POST', `/external-agents/${id}/test`, {}); }
  allowExternalChannel(id: string, body: { channelId: string; confirmName: string }): Promise<ExternalAgentView> { return this.req('PUT', `/external-agents/${id}/channel`, body); }
  endExternalChannel(id: string): Promise<ExternalAgentView> { return this.req('DELETE', `/external-agents/${id}/channel`); }
  switchExternalAgent(id: string, on: boolean): Promise<ExternalAgentView> {
    return on ? this.req('POST', `/external-agents/${id}/on`, {}) : this.req('POST', `/external-agents/${id}/off`, {});
  }
  createSecret(body: { name: string; kind: 'text' | 'file'; filename?: string | null; description: string; expiresAt: string | null; value?: string; valueBase64?: string }): Promise<SecretView> {
    return this.req<{ secret: SecretView }>('POST', '/secrets', body).then((r) => r.secret);
  }
  patchSecret(id: string, body: { description?: string; expiresAt?: string | null }): Promise<SecretView> {
    return this.req<{ secret: SecretView }>('PATCH', `/secrets/${id}`, body).then((r) => r.secret);
  }
  replaceSecretValue(id: string, body: { value?: string; valueBase64?: string }): Promise<SecretView> {
    return this.req<{ secret: SecretView }>('PUT', `/secrets/${id}/value`, body).then((r) => r.secret);
  }
  deleteSecret(id: string): Promise<void> {
    return this.req('DELETE', `/secrets/${id}`);
  }
  listSecretGrants(id: string): Promise<SecretGrantView[]> {
    return this.req<{ grants: SecretGrantView[] }>('GET', `/secrets/${id}/grants`).then((r) => r.grants);
  }
  putSecretGrant(id: string, body: { agentId: string; channelId: string | null; operator: 'current' | 'any' }): Promise<void> {
    return this.req<unknown>('PUT', `/secrets/${id}/grants`, body).then(() => undefined);
  }
  /** 정지된 부여를 범위 그대로 다시 허락한다. `seenChangedAt` 은 확인창에 보인 줄의 `lastChangedAt` 그대로(#1521 n1). */
  reapproveSecretGrant(id: string, grantId: string, seenChangedAt: string | null): Promise<{ grantId: string; operatorId: string | null }> {
    return this.req('POST', `/secrets/${id}/grants/${grantId}/reapprove`, { seenChangedAt });
  }
  deleteSecretGrant(id: string, grantId: string): Promise<void> {
    return this.req('DELETE', `/secrets/${id}/grants/${grantId}`);
  }
  listSecretAccess(id: string): Promise<SecretAccessView[]> {
    return this.req<{ access: SecretAccessView[] }>('GET', `/secrets/${id}/access?limit=100`).then((r) => r.access);
  }
  /**
   * 보관소 잠금 해제(114) — 비밀번호를 다시 확인하면 **이 세션만** 15분 열린다(볼 때마다 연장, 최대 1시간).
   * 429 의 남은 시간은 `ApiError.payload.error.retryAfterSec` 로 읽는다(헤더는 웹뷰가 못 읽을 수 있다).
   */
  unlockSecrets(password: string): Promise<{ steppedUpUntil: string }> {
    return this.req('POST', '/auth/step-up', { password });
  }
  /** 잠그기 — 멱등. 화면은 이 응답을 기다리지 않고 먼저 잠근다. */
  lockSecrets(): Promise<void> {
    return this.req('DELETE', '/auth/step-up');
  }
  /** 소유자 보기 — 보기·복사·내려받기마다 서버에서 따로 받는다(그 한 번이 접근 기록 한 줄). */
  revealSecret(id: string, body: { action: 'view' | 'copy' | 'download'; client?: string }): Promise<SecretRevealView> {
    return this.req('POST', `/secrets/${id}/reveal`, body);
  }

  /** `invokeScope: 'list'` 의 명단에 사람을 넣는다. 멱등. 답은 갱신된 AgentView. */
  addInvoker(agentId: string, accountId: string): Promise<AgentView> {
    return this.req('PUT', `/accounts/agents/${agentId}/invokers/${accountId}`);
  }

  removeInvoker(agentId: string, accountId: string): Promise<AgentView> {
    return this.req('DELETE', `/accounts/agents/${agentId}/invokers/${accountId}`);
  }

  /** owner 범위의 대리 호출자(서버 073). 조건에 어긋나면 400 `delegate_not_eligible`. */
  addDelegate(agentId: string, delegateId: string): Promise<AgentView> {
    return this.req('PUT', `/accounts/agents/${agentId}/delegates/${delegateId}`);
  }

  removeDelegate(agentId: string, delegateId: string): Promise<AgentView> {
    return this.req('DELETE', `/accounts/agents/${agentId}/delegates/${delegateId}`);
  }

  /** MCP 레지스트리 — 이름과 자격증명 종류뿐이다. 정의와 토큰은 오퍼레이터 머신에 있다. */
  async mcpServers(): Promise<McpServerRow[]> {
    return (await this.req<{ servers: McpServerRow[] }>('GET', '/mcp-servers')).servers;
  }

  putMcpServer(name: string, credentialKind: McpServerRow['credentialKind']): Promise<McpServerRow> {
    return this.req('PUT', `/mcp-servers/${name}`, { credentialKind });
  }

  deleteMcpServer(name: string): Promise<void> {
    return this.req('DELETE', `/mcp-servers/${name}`);
  }

  /** 서버가 맡는 MCP 로그인. 그 기능이 꺼진 서버에는 길이 없다(404). */
  mcpLogins(): Promise<import('./mcpServerLogin').McpLoginsView> {
    return this.req('GET', '/mcp-logins');
  }
  startMcpLogin(tool: string, port: number): Promise<{ authUrl: string; state: string }> {
    return this.req('POST', `/mcp-logins/${tool}/start`, { port });
  }
  finishMcpLogin(tool: string, state: string, code: string): Promise<unknown> {
    return this.req('POST', `/mcp-logins/${tool}/finish`, { state, code });
  }
  disconnectMcpLogin(tool: string): Promise<void> {
    return this.req('DELETE', `/mcp-logins/${tool}`);
  }
  /** `changed` — 이 요청이 바꿨는가(이미 그랬으면 거짓). */
  useMcpLogin(tool: string, on: boolean): Promise<{ changed: boolean }> {
    return this.req('PUT', `/mcp-logins/${tool}/use`, { on });
  }

  async channelPrefs(): Promise<ChannelPrefRow[]> {
    return (await this.req<{ prefs: ChannelPrefRow[] }>('GET', '/channels/prefs')).prefs;
  }

  /**
   * 채널 선호와 사이드바 섹션(136)을 한 번에. `sections` 가 없으면(0.4.140 이전 서버) null —
   * 그때 사이드바는 `section` 이름 문자열로 묶는 옛 모양으로 물러난다.
   */
  async channelPrefsAndSections(): Promise<{ prefs: ChannelPrefRow[]; sections: ChannelSectionRow[] | null }> {
    const res = await this.req<{ prefs: ChannelPrefRow[]; sections?: ChannelSectionRow[] }>('GET', '/channels/prefs');
    return { prefs: res.prefs, sections: res.sections ?? null };
  }

  /** 섹션 만들기(136). `position`·`channelIds` 는 지우기 되돌리기와 「새 섹션…」이 쓴다. */
  createChannelSection(body: { name: string; position?: number; channelIds?: string[] }):
    Promise<{ section: ChannelSectionRow; prefs: ChannelPrefRow[] }> {
    return this.req('POST', '/channel-sections', body);
  }

  /** 이름 바꾸기·접기(136). 보낸 것만 바뀐다. 같은 이름은 409 `section_exists`. */
  updateChannelSection(id: string, patch: { name?: string; collapsed?: boolean }): Promise<{ section: ChannelSectionRow }> {
    return this.req('PATCH', `/channel-sections/${id}`, patch);
  }

  /** 섹션 지우기(136). 응답이 되돌리기에 필요한 전부다(섹션·안에 있던 채널). */
  deleteChannelSection(id: string): Promise<{ section: ChannelSectionRow; channelIds: string[] }> {
    return this.req('DELETE', `/channel-sections/${id}`);
  }

  /** 섹션 순서(136). 내 섹션 전부를 새 순서로 — 그새 바뀌었으면 409 `sections_changed`. */
  reorderChannelSections(ids: string[]): Promise<{ sections: ChannelSectionRow[] }> {
    return this.req('PUT', '/channel-sections/order', { ids });
  }

  /** `muted` 는 없다 — `notifyLevel` 이 대체했다(#224). */
  updateChannelPref(
    channelId: string,
    patch: {
      notifyLevel?: NotifyLevel; starred?: boolean; section?: string | null; sortOrder?: number | null;
      /** 섹션 id 로 넣기·빼기(136). `section`(이름)과 함께 보내지 않는다. */
      sectionId?: string | null;
      /** 사이드바에서 치우기(#376). 시각이 아니라 불리언 — "언제 숨겼나"는 서버가 정한다. */
      hidden?: boolean;
    },
  ): Promise<ChannelPrefRow> {
    return this.req('PATCH', `/channels/${channelId}/pref`, patch);
  }

  /** 섹션 이름 바꾸기(#323). 새 이름이 이미 존재하면 합친다. */
  renameSection(oldName: string, newName: string | null): Promise<{ prefs: ChannelPrefRow[] }> {
    return this.req('PATCH', `/channels/sections/${encodeURIComponent(oldName)}`, { name: newName });
  }

  /**
   * #171: 새 에이전트의 기본값. admin 전용이다.
   * 실패를 여기서 삼키지 않는다 — 호출부가 "못 읽었다" 를 사람에게 보여야 한다.
   */
  agentDefaults(): Promise<AgentDefaults> {
    return this.req('GET', '/settings/agent-defaults');
  }

  /** model·effort 를 지우는 것은 **명시적 null** 이다 — 키를 빼면 '손대지 않음'이 된다. */
  updateAgentDefaults(patch: Partial<AgentDefaults>): Promise<AgentDefaults> {
    return this.req('PUT', '/settings/agent-defaults', patch);
  }

  /** 공통 지시문. 로그인한 사람은 누구나 읽고, 저장·되돌리기는 소유자·관리자만 한다. 옛 서버는 404 다. */
  sharedInstructions(): Promise<SharedInstructionsView> {
    return this.req('GET', '/shared-instructions');
  }

  /** 판 목록(새것부터). 본문은 없다 — 한 판의 글은 `sharedInstructionsRevision` 이 준다. */
  sharedInstructionsRevisions(limit: number, before?: number): Promise<{ revisions: SharedRevisionRow[]; nextBefore: number | null }> {
    const older = before === undefined ? '' : `&before=${before}`;
    return this.req('GET', `/shared-instructions/revisions?limit=${limit}${older}`);
  }

  async sharedInstructionsRevision(revision: number): Promise<SharedRevision> {
    return (await this.req<{ revision: SharedRevision }>('GET', `/shared-instructions/revisions/${revision}`)).revision;
  }

  /** 소유자·관리자에게는 모든 에이전트, 나머지에게는 자기 에이전트만 온다. */
  sharedInstructionsReceivers(): Promise<{ revision: number; agents: SharedReceiver[] }> {
    return this.req('GET', '/shared-instructions/receivers');
  }

  /** 저장 전 확인 — 받는 수와 멈출 비밀 허락. 아무것도 쓰지 않는다. */
  previewSharedInstructions(baseRevision: number, change: SharedChange): Promise<SharedPreview> {
    return this.req('POST', '/shared-instructions/preview', { baseRevision, ...change });
  }

  saveSharedInstructions(body: string, baseRevision: number, token: string): Promise<SharedInstructionsView> {
    return this.req('PUT', '/shared-instructions', { body, baseRevision, token });
  }

  revertSharedInstructions(revision: number, baseRevision: number, token: string): Promise<SharedInstructionsView> {
    return this.req('POST', '/shared-instructions/revert', { revision, baseRevision, token });
  }

  setSharedInstructionsReceivers(
    receivers: { agentId: string; receive: boolean }[], baseRevision: number, token: string,
  ): Promise<{ revision: number; receivers: number }> {
    return this.req('PUT', '/shared-instructions/receivers', { receivers, baseRevision, token });
  }

  /**
   * 투영 설정. **admin 전용 라우트다** — admin 이 아니면 403 이고, 호출부는 그것을 오류로
   * 그리지 않는다(권한이 없는 것은 고장이 아니다).
   *
   * 실패를 여기서 삼키지 않는다 — 호출부가 "못 읽었다" 를 사람에게 보여야 한다.
   */
  projectionConfig(): Promise<ProjectionConfigView> {
    return this.req('GET', '/settings/projection');
  }

  /** 지우기는 **명시적 null** 이다 — 키를 빼면 `JSON.stringify` 가 버려 '손대지 않음'이 된다. */
  setProjectionConfig(url: string | null): Promise<ProjectionConfigView> {
    return this.req('PUT', '/settings/projection', { url });
  }

  /** #139: 에이전트 메모리 조회. MCP 는 에이전트 전용이라 사람은 이 REST 를 쓴다. */
  async agentMemory(agentId: string): Promise<MemoryEntry[]> {
    return (await this.req<{ memories: MemoryEntry[] }>(
      'GET', `/accounts/agents/${agentId}/memory`,
    )).memories;
  }

  deleteAgentMemory(agentId: string, slug: string): Promise<void> {
    return this.req('DELETE', `/accounts/agents/${agentId}/memory/${encodeURIComponent(slug)}`);
  }

  /** 메모리 고도화 M5: 사람이 기억을 고친다. 판이 어긋나면 409 로 던진다(`ApiError`). */
  putAgentMemory(agentId: string, slug: string, edit: MemoryEdit): Promise<{ ok: true }> {
    return this.req('PUT', `/accounts/agents/${agentId}/memory/${encodeURIComponent(slug)}`, edit);
  }

  /** 서버 080: 쓰기 검사에 걸린 기억을 사람이 확인한다 — 표시를 풀어 다시 프롬프트에 싣는다. */
  confirmAgentMemory(agentId: string, slug: string): Promise<{ ok: true }> {
    return this.req('POST', `/accounts/agents/${agentId}/memory/${encodeURIComponent(slug)}/confirm`);
  }

  /** 매일 기억 정리 — 워크스페이스(admin). */
  memoryCleanupSchedule(): Promise<CleanupSchedule> {
    return this.req('GET', '/settings/memory-cleanup');
  }

  setMemoryCleanupSchedule(s: CleanupSchedule): Promise<CleanupSchedule> {
    return this.req('PUT', '/settings/memory-cleanup', s);
  }

  /** 매일 기억 정리 — 에이전트(소유자·admin). */
  agentMemoryCleanup(agentId: string): Promise<AgentCleanup> {
    return this.req('GET', `/accounts/agents/${agentId}/memory-cleanup`);
  }

  setAgentMemoryCleanup(agentId: string, enabled: boolean): Promise<{ ok: true; enabled: boolean }> {
    return this.req('PUT', `/accounts/agents/${agentId}/memory-cleanup`, { enabled });
  }

  /** 증류·구조 정리 켜짐과 정리 회차 기록(최근 30). */
  agentBackground(agentId: string): Promise<AgentBackground> {
    return this.req('GET', `/accounts/agents/${agentId}/background`);
  }

  setAgentBackground(agentId: string, enabled: boolean): Promise<{ ok: true; enabled: boolean }> {
    return this.req('PUT', `/accounts/agents/${agentId}/background`, { enabled });
  }

  async agentBackgroundRun(agentId: string, runId: string): Promise<BackgroundChange[]> {
    return (await this.req<{ changes: BackgroundChange[] }>('GET', `/accounts/agents/${agentId}/background/runs/${runId}`)).changes;
  }

  revertAgentBackgroundRun(agentId: string, runId: string): Promise<RevertResult> {
    return this.req('POST', `/accounts/agents/${agentId}/background/runs/${runId}/revert`);
  }

  /** 정리 후보(#1186). 에이전트 `memory.audit` 과 같은 분류, 사람 화면은 목록 상한 200. */
  async agentMemoryAudit(agentId: string): Promise<MemoryAudit> {
    return (await this.req<{ audit: MemoryAudit }>('GET', `/accounts/agents/${agentId}/memory/audit`)).audit;
  }

  /** 여러 개 보관(#1186). slug 마다 결과가 온다 — 일부 실패가 나머지를 막지 않는다. */
  async archiveAgentMemories(agentId: string, slugs: string[]): Promise<{ slug: string; result: MemoryBatchResult }[]> {
    return (await this.req<{ results: { slug: string; result: MemoryBatchResult }[] }>(
      'POST', `/accounts/agents/${agentId}/memory/archive`, { slugs },
    )).results;
  }

  /** 여러 개 되살리기(#1186). 살아 있는 것이 200 이면 뒤의 것이 `too_many`. */
  async unarchiveAgentMemories(agentId: string, slugs: string[]): Promise<{ slug: string; result: MemoryBatchResult }[]> {
    return (await this.req<{ results: { slug: string; result: MemoryBatchResult }[] }>(
      'POST', `/accounts/agents/${agentId}/memory/unarchive`, { slugs },
    )).results;
  }

  async agentMemoryRevisions(agentId: string, slug: string): Promise<MemoryRevision[]> {
    return (await this.req<{ revisions: MemoryRevision[] }>(
      'GET', `/accounts/agents/${agentId}/memory/${encodeURIComponent(slug)}/revisions`,
    )).revisions;
  }

  /**
   * 이 채널에 오간 파일들(#232). `before` 는 메시지 seq 커서다 — 메시지 목록의 `before` 와
   * 같은 단위이므로, 파일 하나를 누르면 그 seq 로 대화를 찾아 들어갈 수 있다.
   */
  channelFiles(
    channelId: string, opts?: { before?: number; limit?: number },
  ): Promise<{ files: ChannelFileRow[]; hasMore: boolean }> {
    const q = new URLSearchParams();
    if (opts?.before !== undefined) q.set('before', String(opts.before));
    if (opts?.limit !== undefined) q.set('limit', String(opts.limit));
    const qs = q.size ? `?${q.toString()}` : '';
    return this.req('GET', `/channels/${channelId}/files${qs}`);
  }

  /**
   * 채널에 고정된 메시지들(#218). **계정별 선호(`channelPrefs`)와 다른 표면이다** — 핀은
   * 채널 전역 상태라 누가 물어도 같은 답이 온다.
   */
  async pins(channelId: string): Promise<PinRow[]> {
    return (await this.req<{ pins: PinRow[] }>('GET', `/channels/${channelId}/pins`)).pins;
  }

  pinMessage(channelId: string, messageId: string): Promise<PinRow> {
    return this.req('POST', `/channels/${channelId}/pins`, { messageId });
  }

  /** 해제는 고정한 사람 또는 admin 만 된다 — 아니면 서버가 403 을 준다. */
  unpinMessage(channelId: string, messageId: string): Promise<void> {
    return this.req('DELETE', `/channels/${channelId}/pins/${messageId}`);
  }

  /**
   * 채널이 자동으로 멘션하는 에이전트들(#173). 핀과 같은 채널 전역 사실이라 채널을 볼 수
   * 있는 사람 누구나 받는다 — 작성창이 칩을 그려야 하기 때문이다.
   */
  /** 스레드 계획판(P1) — 보는 사람 권한으로 거른 판. 계획이 없으면 `null`. 루트 행에 `planProgress` 가 있을 때만 부른다(옛 서버 앞에서는 부를 길이 없다). */
  async threadPlan(rootId: string): Promise<ThreadPlanView | null> {
    return (await this.req<{ plan: ThreadPlanView | null }>('GET', `/threads/${rootId}/plan`)).plan;
  }
  /**
   * 계획판 「시작」(사람 세션만). `dryRun` 은 아무것도 바꾸지 않고 누구에게 어떤 글이 갈지 돌려준다. 실제 시작에는 미리보기의
   * `rev` 를 `ifRev` 로 **반드시** 싣는다 — 그 사이 판이 바뀌면 409 `plan_changed` 다.
   */
  async planStart(rootId: string, body: { steps: PlanStartStep[]; dryRun: true; locale: 'ko' | 'en' }): Promise<PlanStartPreview>;
  async planStart(rootId: string, body: { steps: PlanStartStep[]; ifRev: number; locale: 'ko' | 'en' }): Promise<PlanStartDone>;
  async planStart(rootId: string, body: Record<string, unknown>): Promise<PlanStartPreview | PlanStartDone> {
    return this.req('POST', `/threads/${rootId}/plan/start`, body);
  }
  /** 스레드 제목을 사람이 고친다(사람 세션만, 마이그 250). 빈 글자·`null` 은 비움 → 자동 제목으로 돌아간다. */
  async setThreadTitle(rootId: string, title: string | null): Promise<ThreadTitle | null> {
    const r = title && title.trim()
      ? await this.req<{ title: ThreadTitle | null }>('PUT', `/threads/${encodeURIComponent(rootId)}/title`, { title })
      : await this.req<{ title: ThreadTitle | null }>('DELETE', `/threads/${encodeURIComponent(rootId)}/title`);
    return r.title;
  }
  /** 관리 에이전트를 바꾸거나 비운다(사람 세션만). */
  async setPlanManager(rootId: string, managerId: string | null): Promise<ThreadPlanView> {
    return (await this.req<{ plan: ThreadPlanView }>('PUT', `/threads/${rootId}/plan/manager`, { managerId })).plan;
  }
  /**
   * 스레드 결과물(s132 D) — 미리보기·보고·머지·카드 답글만, 오름차순. `hasMore` 면 `nextBefore` 를 다음 `before` 로 넣는다.
   * 옛 서버(0.5.429 전)는 404 — 부르는 쪽(`ThreadResults`)이 「서버 업데이트 필요」 한 줄로 물러난다.
   */
  async threadResults(channelId: string, rootId: string, opts: { before?: number | null; limit?: number } = {}): Promise<ThreadResultsPage> {
    const q = new URLSearchParams();
    if (opts.before != null) q.set('before', String(opts.before));
    if (opts.limit != null) q.set('limit', String(opts.limit));
    const qs = q.size > 0 ? `?${q.toString()}` : '';
    return this.req<ThreadResultsPage>('GET', `/channels/${channelId}/threads/${rootId}/results${qs}`);
  }
  /**
   * 스레드 이어 가기(C8) — 이 스레드의 앞 스레드(`from`)와 여기서 이어 간 스레드들(`to`). 같은 채널의 살아 있는 스레드 머리만.
   * 옛 서버는 404 — 부르는 쪽이 띠·버튼을 그리지 않는다.
   */
  async threadContinuation(rootId: string): Promise<ThreadContinuationView> {
    return this.req<ThreadContinuationView>('GET', `/threads/${rootId}/continuation`);
  }
  /** 사람이 잇는다 — `rootId` 가 `fromRootId` 에서 이어 간다(같은 채널만·한 번만). 다른 앞 스레드가 이미 있으면 409 `already_continued`. */
  async continueThread(rootId: string, fromRootId: string): Promise<{ ok: true; already: boolean }> {
    return this.req('POST', `/threads/${rootId}/continuation`, { fromRootId });
  }
  /** 사람이 이음을 푼다(두 스레드 모두 보는 사람만). 서버에 풀기 권한이 없으면 503 `unavailable`. */
  async unlinkThread(rootId: string): Promise<{ ok: true; removed: boolean }> {
    return this.req('DELETE', `/threads/${rootId}/continuation`);
  }
  /** 스레드 × 에이전트 모델 지정(079). 채널을 볼 수 있으면 누구나 읽는다. */
  async threadAgentModels(channelId: string, rootId: string): Promise<ThreadAgentModelView[]> {
    return (await this.req<{ agentModels: ThreadAgentModelView[] }>('GET', `/channels/${channelId}/threads/${rootId}/agent-models`)).agentModels;
  }
  /** 정한다. 두 축이 다 비면 서버가 풀고 `null` 을 준다. 사람만 된다. */
  async setThreadAgentModel(
    channelId: string, rootId: string, agentId: string, model: string | null, effort: string | null,
    harness?: string | null, credentialId?: string | null,
  ): Promise<ThreadAgentModelView | null> {
    // H8b — 하네스는 골랐을 때만 싣는다(옛 서버는 모르는 칸을 버린다 — 기본 하네스로 정해진다).
    // 연결까지 고르면 하네스는 그 연결이 정한다(서버는 둘을 같이 받지 않는다).
    const body = credentialId ? { model, effort, credentialId } : harness ? { model, effort, harness } : { model, effort };
    const { row } = await this.req<{ row: ThreadAgentModelView | null }>(
      'PUT', `/channels/${channelId}/threads/${rootId}/agent-models/${agentId}`, body,
    );
    // 옛 서버는 모르는 칸을 버리고 모델만 적는다 — 저장된 것처럼 보이지 않게 실패로 알린다.
    if (credentialId && row?.credentialId !== credentialId) throw new ApiError(409, 'line_not_saved', 'line_not_saved');
    return row;
  }
  /** 실행 자격 줄(CR1) — 워크스페이스 표 전체. 사람만 읽는다. */
  async execCredentials(): Promise<ExecCredentialRow[]> {
    return (await this.req<{ credentials: ExecCredentialRow[] }>('GET', '/exec/credentials')).credentials;
  }
  /** 「회사 / 개인」 표시. 그 줄의 주인이 로그인한 앱에서만 된다. null 이면 지운다. */
  async setAccountSide(id: string, accountSide: AccountSide | null): Promise<void> {
    await this.req('PUT', `/exec/credentials/${encodeURIComponent(id)}/account-side`, { accountSide });
  }
  /** 키 자격 줄 만들기 — 그 키 연결이 가리키는 비밀의 주인이면서 소유자·관리자만. */
  createExecKeyCredential(name: string, keyLinkId: string, harnesses: string[]): Promise<{ id: string }> {
    return this.req('POST', '/exec/credentials', { name, kind: 'key', keyLinkId, harnesses });
  }
  /**
   * API 키 한 칸 넣기(K1) — 비밀 저장 → 이 에이전트에게 줌 → 실행 줄 → 목록 끝을 서버가 한 tx 로 세운다. 그 에이전트의 주인만.
   * 값은 이 요청 본문으로만 간다 — 답·오류에 돌아오지 않는다.
   */
  enterAgentExecKey(agentId: string, provider: string | ExecKeyCustom, value: string, harness?: string, operatorId?: string): Promise<{ id: string; deviceRecorded?: boolean }> {
    // 커스텀(직접 주소) — 모델·추가 env 는 있을 때만 싣는다. 서버가 관리자이면서 주인일 때만 받는다.
    const body: Record<string, unknown> = typeof provider === 'string'
      ? { provider, value }
      : { baseUrl: provider.baseUrl, value };
    if (typeof provider !== 'string') {
      if (provider.model) body.model = provider.model;
      if (provider.env && Object.keys(provider.env).length > 0) body.env = provider.env;
    }
    // H7 — 그 키 줄로 돌 하네스(줄 하네스 서버만 기본 하네스 밖을 받는다). 없으면 서버가 기본 하네스로 본다.
    if (harness) body.harness = harness;
    return this.withKeyDevice(operatorId, (device) => this.req('POST', `/exec/agents/${encodeURIComponent(agentId)}/keys`, { ...body, ...device }));
  }
  /**
   * 키 요청에 이 컴퓨터의 기기 id 를 싣는다. 서버가 그 기기를 받지 않으면(다른 계정이 등록했거나 폐기됨) 거절을 그대로 올린다 —
   * 기기 없이 다시 보내면 쓸 기기가 안 적힌 키 줄이 조용히 생긴다. 그 거절은 아무것도 저장하지 않는다.
   */
  private withKeyDevice<T>(operatorId: string | undefined, send: (device?: { operatorId: string }) => Promise<T>): Promise<T> {
    return operatorId ? send({ operatorId }) : send();
  }
  /** 키 바꾸기(K2b) — 「키 넣기」로 만든 줄의 값만 새 판으로. 줄 id·순서·범위는 그대로다. */
  replaceAgentExecKey(agentId: string, credentialId: string, value: string): Promise<{ id: string }> {
    return this.req('PUT', `/exec/agents/${encodeURIComponent(agentId)}/keys/${encodeURIComponent(credentialId)}/value`, { value });
  }
  /**
   * 한곳에서 다루는 API 키(「AI 연결」, 서버 0.5.616~) — 내가 넣은 키 목록. 길이 없는 서버(404)는 null 이고, 화면은 에이전트를 골라
   * 넣는 옛 길로 물러난다. 아래 다섯은 이 읽기가 답한 뒤에만 부른다. 사람의 로그인 세션만 된다(손님은 403).
   */
  async execKeys(): Promise<ExecKeyRow[] | null> {
    try {
      return (await this.req<{ keys: ExecKeyRow[] }>('GET', '/exec/keys')).keys;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  }
  /** 이 키를 주면 내 에이전트마다 무엇이 멈추나. 아직 안 넣은 키는 공급자(`custom` = 직접 정한 주소)로 묻는다. */
  async execKeyImpactOfProvider(provider: string): Promise<ExecKeyImpact[]> {
    return (await this.req<{ agents: ExecKeyImpact[] }>('GET', `/exec/keys/impact?provider=${encodeURIComponent(provider)}`)).agents;
  }
  async execKeyImpactOfKey(credentialId: string): Promise<ExecKeyImpact[]> {
    return (await this.req<{ agents: ExecKeyImpact[] }>('GET', `/exec/keys/impact?credentialId=${encodeURIComponent(credentialId)}`)).agents;
  }
  /** 키 저장. `agentIds` 가 비면 저장만 한다. 값은 이 요청 본문으로만 간다 — 답·오류에 돌아오지 않는다. */
  enterExecKey(provider: string | ExecKeyCustom, value: string, agentIds: string[], operatorId?: string): Promise<{ id: string; agents: ExecKeyGiven[] }> {
    const body: Record<string, unknown> = typeof provider === 'string' ? { provider, value } : { baseUrl: provider.baseUrl, value };
    if (typeof provider !== 'string') {
      if (provider.model) body.model = provider.model;
      if (provider.env && Object.keys(provider.env).length > 0) body.env = provider.env;
    }
    if (agentIds.length > 0) body.agentIds = agentIds;
    return this.withKeyDevice(operatorId, (device) => this.req('POST', '/exec/keys', { ...body, ...device }));
  }
  /** 저장된 내 키를 내 에이전트에게 준다. */
  giveExecKey(credentialId: string, agentId: string, operatorId?: string): Promise<ExecKeyGiven> {
    return this.withKeyDevice(operatorId, (device) => this.req('PUT', `/exec/keys/${encodeURIComponent(credentialId)}/agents/${encodeURIComponent(agentId)}`, device));
  }
  /** 그 에이전트가 이 키를 쓸 기기를 통째로 바꾼다(비면 어느 기기에서도 쓰지 않는다). 줄 상태가 `keyDevices` 를 실을 때만 부른다. */
  setExecKeyDevices(credentialId: string, agentId: string, operatorIds: string[]): Promise<{ agentId: string; operatorIds: string[] }> {
    return this.req('PUT', `/exec/keys/${encodeURIComponent(credentialId)}/agents/${encodeURIComponent(agentId)}/devices`, { operatorIds });
  }
  /** 값만 새 판으로. */
  replaceExecKey(credentialId: string, value: string): Promise<{ id: string }> {
    return this.req('PUT', `/exec/keys/${encodeURIComponent(credentialId)}/value`, { value });
  }
  /** 넣은 키의 지금 설정 — 키 주인만. 값은 오지 않고 추가 설정도 이름만 온다. 길이 없는 서버(404)는 null 이다. */
  async execKeySettings(credentialId: string): Promise<ExecKeySettings | null> {
    try {
      return await this.req<ExecKeySettings>('GET', `/exec/keys/${encodeURIComponent(credentialId)}/settings`);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  }
  /** 넣은 키 고치기 — 보낸 칸만 바뀐다. 줄·순서·쓰는 에이전트는 그대로다. */
  editExecKey(credentialId: string, edit: ExecKeyEdit): Promise<{ id: string }> {
    return this.req('PUT', `/exec/keys/${encodeURIComponent(credentialId)}/settings`, edit);
  }
  /** 연결 줄의 모델을 적는다. 그 에이전트의 주인만. `null` 은 에이전트 기본으로 비우기다(직접 정한 주소의 키는 비울 수 없다). */
  async setLineModel(agentId: string, credentialId: string, model: string | null, effort: string | null): Promise<void> {
    await this.req('PUT', `/exec/agents/${encodeURIComponent(agentId)}/credentials/${encodeURIComponent(credentialId)}/model`, { model, effort });
  }
  /** 그 키에 저장된 모델 이름 목록 — 키 주인만. 제공사를 부르지 않는다. 길이 없는 서버(404)는 null 이다. */
  async execKeyModels(credentialId: string): Promise<ExecKeyModels | null> {
    try {
      return await this.req<ExecKeyModels>('GET', `/exec/keys/${encodeURIComponent(credentialId)}/models`);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  }
  /**
   * 등록하며 받은 모델 이름 목록을 그 키에 적는다(`fetchKeyModels`). `baseUrl` 은 목록을 받은 주소다 — 저장된 주소와 다르면 서버가 버린다.
   * 이 길이 없는 서버(404)면 `false` 이고, 목록은 다음 턴을 기다린다.
   */
  async saveExecKeyModels(credentialId: string, baseUrl: string, models: string[]): Promise<boolean> {
    try {
      await this.req('PUT', `/exec/keys/${encodeURIComponent(credentialId)}/models`, { baseUrl, models });
      return true;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return false;
      throw e;
    }
  }
  /** 키를 지운다 — 쓰던 에이전트 목록에서도 빠진다. */
  async deleteExecKey(credentialId: string): Promise<void> {
    await this.req('DELETE', `/exec/keys/${encodeURIComponent(credentialId)}`);
  }
  /** 풀 줄 이름 바꾸기(s308 ①) — 그 오퍼레이터의 주인만(관리자도 못 한다). 이름이 겹치면 409. */
  async renameExecCredential(id: string, name: string): Promise<void> {
    await this.req('PATCH', `/exec/credentials/${encodeURIComponent(id)}`, { name });
  }
  /** 자격 줄 지우기 — `key` 는 그 비밀의 주인, `pool` 은 그 오퍼레이터의 주인이나 관리자만(서버가 가른다). */
  async deleteExecCredential(id: string): Promise<void> {
    await this.req('DELETE', `/exec/credentials/${encodeURIComponent(id)}`);
  }
  /** 키 연결 만들기(s363 R6 — 기기 API 키 설정을 목록으로 옮길 때). 그 비밀의 주인이면서 소유자·관리자만. 값은 안 간다 — 주소와 비밀 id 뿐이다. */
  createExecKeyLink(name: string, baseUrl: string, secretId: string): Promise<{ id: string }> {
    return this.req('POST', '/exec/key-links', { name, baseUrl, secretId });
  }
  /** 키 연결 목록 — 자격 줄을 만들 때 고를 재료. */
  async execKeyLinks(): Promise<ExecKeyLinkRow[]> {
    return (await this.req<{ keyLinks: ExecKeyLinkRow[] }>('GET', '/exec/key-links')).keyLinks;
  }
  /** 한 에이전트의 허용 목록. `configured` = 한 번이라도 설정했나(설정했는데 비면 막힌다). */
  /** `lineModels` — 연결마다 모델을 고르는 서버인가. 없으면 옛 서버이고 그 칸을 그리지 않는다. `lineHarness` — H7: 서버가 줄마다 하네스로 고르나(참이면 줄의 하네스가 기본 하네스와 달라도 그 줄은 산다). 없으면 옛 서버. */
  agentExecCredentials(agentId: string): Promise<{ configured: boolean; credentials: ExecCredentialRow[]; lineHarness?: boolean; lineModels?: boolean }> {
    return this.req('GET', `/exec/agents/${agentId}/credentials`);
  }
  /**
   * 줄 상태 읽기(AG1, 서버 0.5.317~) — 허용 줄마다 「어느 기기에서 쓸 수 있나」와 까닭, 사람이 고정한 스레드 수.
   * 그 에이전트의 주인·관리자만 읽는다. 길이 없는 서버(404)는 null — 화면은 그 칸 없이 지금 목록대로 그린다.
   */
  async agentExecLines(agentId: string): Promise<ExecLinesView | null> {
    try {
      return await this.req<ExecLinesView>('GET', `/exec/agents/${agentId}/lines`);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  }
  async allowAgentExecCredential(agentId: string, credentialId: string): Promise<void> {
    await this.req('PUT', `/exec/agents/${agentId}/credentials/${credentialId}`);
  }
  async disallowAgentExecCredential(agentId: string, credentialId: string): Promise<void> {
    await this.req('DELETE', `/exec/agents/${agentId}/credentials/${credentialId}`);
  }
  async setAgentExecCredentialDefault(agentId: string, credentialId: string): Promise<void> {
    await this.req('PUT', `/exec/agents/${agentId}/credentials/${credentialId}/default`);
  }
  /** 허용 목록 순서 바꾸기(s363 R1) — 지금 목록의 줄 **전부**를 새 순서로 보낸다. 맨 앞 줄이 기본이 된다. 목록 답에 `position` 이 올 때만 부른다. */
  async setAgentExecCredentialOrder(agentId: string, credentialIds: string[]): Promise<void> {
    await this.req('PUT', `/exec/agents/${agentId}/credentials/order`, { credentialIds });
  }
  /**
   * 허용 줄의 단계 그룹(P3, 서버 0.5.425~) — 그룹 순서 = 단계 순서(1단계가 먼저), 그룹 안 순서는 뜻이 없다(점수로 고른다).
   * 단계 고르기(`HARKROOM_CRED_TIER=on`)가 켜진 서버만 답한다. 꺼져 있으면 409 `tier_off`, 옛 서버면 404, 그 에이전트의
   * 소유자·관리자가 아니면 403 — 셋 다 null 이고 화면은 단계 없이 지금 목록대로 그린다.
   */
  async agentExecCredentialTierGroups(agentId: string): Promise<string[][] | null> {
    try {
      const r = await this.req<{ groups: string[][] }>('GET', `/exec/agents/${agentId}/credential-tiers`);
      return r.groups;
    } catch (e) {
      if (e instanceof ApiError && (e.status === 403 || e.status === 404 || e.status === 409)) return null;
      throw e;
    }
  }
  /**
   * 단계 그룹 통째로 쓰기(P3) — 지금 목록의 줄 **전부**를 그룹으로 보낸다. 빈 그룹은 서버가 빼고 1..n 으로 다시 매긴다(D2).
   * 그 에이전트의 소유자만(관리자도 못 한다). 그룹 읽기가 답한 뒤에만 부른다.
   */
  async setAgentExecCredentialTierGroups(agentId: string, groups: string[][]): Promise<void> {
    await this.req('PUT', `/exec/agents/${agentId}/credential-tiers`, { groups });
  }
  /**
   * 에이전트의 선호 연결 종류. 이 기능이 꺼진 서버(409)·옛 서버(404)·읽을 수 없는 사람(403)이면 null 이고 화면은 그 칸을 그리지 않는다.
   */
  async agentCredentialPreference(agentId: string): Promise<CredentialPreference | null> {
    try {
      const r = await this.req<{ kind: CredentialPreferenceKind | null }>('GET', `/exec/agents/${agentId}/credential-preference`);
      return { kind: r.kind === 'subscription' || r.kind === 'api_key' ? r.kind : null };
    } catch (e) {
      if (e instanceof ApiError && (e.status === 403 || e.status === 404 || e.status === 409)) return null;
      throw e;
    }
  }
  /** 선호 연결 종류를 정하거나(null 이면) 비운다. 그 에이전트의 소유자만. 읽기가 답한 뒤에만 부른다. */
  async setAgentCredentialPreference(agentId: string, kind: CredentialPreferenceKind | null): Promise<void> {
    await this.req('PUT', `/exec/agents/${agentId}/credential-preference`, { kind });
  }
  /**
   * 에이전트가 도는 기기와 고를 수 있는 기기 — 그 에이전트의 주인만 읽는다. 기능이 꺼진 서버(409)·옛 서버(404)·주인이 아닌
   * 사람(403)이면 null 이고 화면은 지금 그대로다. 그 밖의 실패는 던진다 — 「정하지 않음」과 헷갈리지 않게.
   */
  async agentDevice(agentId: string, threadRootId?: string): Promise<AgentDeviceView | null> {
    const q = threadRootId ? `?threadRootId=${encodeURIComponent(threadRootId)}` : '';
    return this.orNull(() => this.req<AgentDeviceView>('GET', `/exec/agents/${agentId}/device${q}`));
  }
  /** 도는 기기를 정하거나(null 이면) 푼다. `threadRootId` 가 있으면 그 스레드에서만. */
  async setAgentDevice(agentId: string, pick: DevicePref | null, threadRootId?: string): Promise<void> {
    await this.req('PUT', `/exec/agents/${agentId}/device`, {
      deviceId: pick?.deviceId ?? null, ...(pick ? { only: pick.only } : {}), ...(threadRootId ? { threadRootId } : {}),
    });
  }
  /** 대기 줄이 기다리는(옮겨 갈) 기기 — 그 줄을 세운 에이전트의 주인만. 나머지는 null. */
  async deviceLine(messageId: string): Promise<DeviceLineView | null> {
    return this.orNull(() => this.req<DeviceLineView>('GET', `/device-lines/${messageId}`));
  }
  /** 기다리는 일 하나를 이 기기에서 지금 시작한다. 설정은 그대로다. */
  async startDeviceLine(messageId: string, deviceId: string): Promise<void> {
    await this.req('POST', `/device-lines/${messageId}/start`, { deviceId });
  }
  async stopDeviceLine(messageId: string): Promise<void> {
    await this.req('POST', `/device-lines/${messageId}/stop`);
  }
  private async orNull<T>(read: () => Promise<T>): Promise<T | null> {
    try {
      return await read();
    } catch (e) {
      if (e instanceof ApiError && (e.status === 403 || e.status === 404 || e.status === 409)) return null;
      throw e;
    }
  }
  /** 스레드 × 에이전트 자격 지정(CR2b). 풀 길은 없다. */
  async threadAgentCredentials(channelId: string, rootId: string): Promise<ThreadAgentCredentialRow[]> {
    return (await this.req<{ agentCredentials: ThreadAgentCredentialRow[] }>(
      'GET', `/channels/${channelId}/threads/${rootId}/agent-credentials`,
    )).agentCredentials;
  }
  async threadAgentCredentialOptions(channelId: string, rootId: string, agentId: string): Promise<ThreadCredentialOption[]> {
    return (await this.req<{ credentials: ThreadCredentialOption[] }>(
      'GET', `/channels/${channelId}/threads/${rootId}/agent-credentials/${agentId}/options`,
    )).credentials;
  }
  async setThreadAgentCredential(channelId: string, rootId: string, agentId: string, credentialId: string): Promise<void> {
    await this.req('PUT', `/channels/${channelId}/threads/${rootId}/agent-credentials/${agentId}`, { credentialId });
  }
  /** 고르개 재료 — 하네스·기본값·하네스가 밝힌 모델 목록. */
  agentModelOptions(agentId: string): Promise<AgentModelOptions> {
    return this.req('GET', `/agents/${agentId}/model-options`);
  }
  /** 에이전트 하네스 집합(X5a) — 첫 칸이 지금 하네스, 뒤가 더 돌릴 수 있는 하네스. 소유자·admin 만 읽는다. 옛 서버는 404. */
  async agentHarnesses(agentId: string): Promise<string[]> {
    return (await this.req<{ harnesses: string[] }>('GET', `/accounts/agents/${agentId}/harnesses`)).harnesses;
  }
  async channelAutoMentions(channelId: string): Promise<ChannelAutoMentionRow[]> {
    return (await this.req<{ autoMentions: ChannelAutoMentionRow[] }>('GET', `/channels/${channelId}/auto-mentions`)).autoMentions;
  }

  /**
   * 건다. admin 이 아니면 서버가 403, 에이전트가 아니거나 비활성이면 400 을 준다.
   *
   * `mode` 는 **부름의 세기**다(마이그레이션 048): `always` 는 매 줄 접두, `available` 은
   * 접두 없이 화면에만 선다. 이미 걸린 에이전트에 다시 부르면 모드만 바뀐다 — 지웠다 다시
   * 거는 길을 화면이 따로 만들지 않게 하려고 서버가 `do update` 로 둔 것이다.
   */
  setChannelAutoMention(
    channelId: string, agentAccountId: string, mode: ChannelAutoMentionMode,
  ): Promise<ChannelAutoMentionRow> {
    return this.req('PUT', `/channels/${channelId}/auto-mentions/${agentAccountId}`, { mode });
  }

  unsetChannelAutoMention(channelId: string, agentAccountId: string): Promise<void> {
    return this.req('DELETE', `/channels/${channelId}/auto-mentions/${agentAccountId}`);
  }

  /**
   * #221: `channelId` 를 주면 서버가 질의를 좁힌다. 받아 온 결과를 여기서 거르지 않는 이유는
   * 전역 결과가 상위 N 건에서 잘려 이 채널 것이 아예 안 실려 올 수 있기 때문이다.
   */
  async search(
    q: string,
    scope: { channelId?: string | null; threadRootId?: string | null; offset?: number } = {},
  ): Promise<{ messages: MessageRow[]; hasMore: boolean }> {
    const params = new URLSearchParams({ q });
    if (scope.channelId) params.set('channelId', scope.channelId);
    if (scope.threadRootId) params.set('threadRootId', scope.threadRootId);
    if (scope.offset) params.set('offset', String(scope.offset));
    return await this.req<{ messages: MessageRow[]; hasMore: boolean }>('GET', `/search?${params.toString()}`);
  }

  /**
   * 링크 미리보기 카드(#215). 아직 없으면 서버가 404 를 준다 — **여기서 삼키지 않는다.**
   * 삼키면 "아직 안 왔다"와 "요청이 실패했다"가 한 값이 되고, 그러면 호출부가 다시 읽을
   * 이유를 판단할 수 없다. 카드가 장식이라 조용히 넘어가는 판단은 호출부(`LinkPreview`)가 한다.
   */
  /** 앱 안 글 링크 칩의 요약(`POST /messages/previews`). 옛 서버는 404 — 부르는 쪽이 맨 링크로 돌아간다. */
  messagePreviews(ids: string[]): Promise<MessagePreviewsResponse> {
    return this.req<MessagePreviewsResponse>('POST', '/messages/previews', { ids });
  }

  /** 본문 속 첨부 id 의 파일 정보(`POST /attachments/meta`). */
  attachmentMeta(ids: string[]): Promise<AttachmentMetaResponse> {
    return this.req<AttachmentMetaResponse>('POST', '/attachments/meta', { ids });
  }

  getLinkPreview(url: string): Promise<LinkPreviewView> {
    return this.req<LinkPreviewView>('GET', `/link-previews?url=${encodeURIComponent(url)}`);
  }

  /** 이 채널에서 내가 예약한 메시지 목록(#222). */
  async scheduledMessages(channelId: string): Promise<ScheduledMessageView[]> {
    return (await this.req<{ scheduled: ScheduledMessageView[] }>('GET', `/channels/${channelId}/scheduled`)).scheduled;
  }

  /**
   * 예약 메시지 생성(#222). 서버는 목록과 **같은 봉투**(`{ scheduled }`)로 답한다 —
   * 여기서 벗겨 호출부에는 뷰 하나만 준다.
   */
  async scheduleMessage(channelId: string, body: string, sendAt: string, threadRootId?: string): Promise<ScheduledMessageView> {
    return (await this.req<{ scheduled: ScheduledMessageView }>(
      'POST', `/channels/${channelId}/scheduled`, { body, sendAt, ...(threadRootId ? { threadRootId } : {}) },
    )).scheduled;
  }

  /** 내가 만든 자동화(064). 만든 사람에게만 보인다. */
  /** 이 서버가 「같은 실패가 되풀이되면」을 받는가. [`listAutomations`] 가 채우고, 옛 서버는 싣지 않아 거짓이다. */
  failureTrigger = false;
  /** 되풀이되면 실제로 부르는가. 거짓이면 세기만 한다. */
  failureTriggerCalls = false;
  /** 승인을 기다리는 수정 제안. [`listAutomations`] 가 채우고, 옛 서버는 싣지 않아 비어 있다. */
  automationEdits: AutomationEditView[] = [];

  async listAutomations(): Promise<AutomationView[]> {
    const got = await this.req<{ automations: AutomationView[]; edits?: AutomationEditView[]; failureTrigger?: boolean; failureTriggerCalls?: boolean }>('GET', '/automations');
    this.failureTrigger = got.failureTrigger === true;
    this.failureTriggerCalls = got.failureTriggerCalls === true;
    this.automationEdits = got.edits ?? [];
    return got.automations;
  }

  /** 자동화 하나와 최근 회차 50개. */
  getAutomation(id: string): Promise<{ automation: AutomationView; runs: AutomationRunView[] }> {
    return this.req('GET', `/automations/${id}`);
  }

  async createAutomation(input: {
    name: string; channelId: string; body: string; trigger: AutomationTrigger; debounceSec?: number | null;
  }): Promise<AutomationView> {
    return (await this.req<{ automation: AutomationView }>('POST', '/automations', input)).automation;
  }

  async updateAutomation(id: string, patch: Partial<{
    name: string; channelId: string; body: string; trigger: AutomationTrigger; enabled: boolean;
    debounceSec: number | null;
  }>): Promise<AutomationView> {
    return (await this.req<{ automation: AutomationView }>('PATCH', `/automations/${id}`, patch)).automation;
  }

  /** 에이전트 제안 승인(072). 승인하면 내 이름으로 글이 나가기 시작한다. */
  async approveAutomation(id: string): Promise<AutomationView> {
    return (await this.req<{ automation: AutomationView }>('POST', `/automations/${id}/approve`)).automation;
  }

  /** 수정 제안 승인 — 본 제안(`editId`)이 그 사이 바뀌었으면 409 `edit_changed`. */
  async approveAutomationEdit(id: string, editId: string): Promise<AutomationView> {
    return (await this.req<{ automation: AutomationView }>('POST', `/automations/${id}/edits/${editId}/approve`)).automation;
  }

  /** 수정 제안 거절 — 자동화는 그대로다. */
  declineAutomationEdit(id: string, editId: string): Promise<void> {
    return this.req('DELETE', `/automations/${id}/edits/${editId}`);
  }

  deleteAutomation(id: string): Promise<void> {
    return this.req('DELETE', `/automations/${id}`);
  }

  /** 외부 수신 켜기 / 키 다시 받기(065). 키 원문은 **이 응답에만** 있다. */
  async issueAutomationIngress(id: string): Promise<AutomationIngressIssued> {
    return (await this.req<{ ingress: AutomationIngressIssued }>('POST', `/automations/${id}/ingress`)).ingress;
  }

  revokeAutomationIngress(id: string): Promise<void> {
    return this.req('DELETE', `/automations/${id}/ingress`);
  }

  /** "지금 한 번" — 회차만 만들고 발송은 서버 sweeper 가 한다(15초 안쪽). */
  async runAutomation(id: string): Promise<AutomationRunView> {
    return (await this.req<{ run: AutomationRunView }>('POST', `/automations/${id}/run`)).run;
  }

  /** 예약 메시지 취소(#222). */
  cancelScheduledMessage(id: string): Promise<void> {
    return this.req('DELETE', `/scheduled/${id}`);
  }

  /**
   * 채널 문서 조회(#188). 가시성은 서버가 검사한다. 아직 저장된 것이 없으면 본문 `''` 이고
   * `updatedBy`·`updatedAt` 이 `null` 인 문서가 온다 — "아직 아무도"다.
   */
  async channelDoc(channelId: string): Promise<ChannelDoc> {
    return this.req('GET', `/channels/${channelId}/doc`);
  }

  /**
   * 채널 문서 저장(#188). `expectedUpdatedAt` 은 내가 읽은 판의 시각(epoch ms)이고,
   * 아직 문서가 없다고 믿을 때는 `null` 이다 — 서버가 "검사 생략"으로 읽지 않는다.
   *
   * 서버가 어긋남을 보면 409 `doc_stale` 을 던진다. 그 `ApiError.payload.doc` 에 **현재
   * 본문**이 들어 있으므로 호출부가 그것을 사람에게 보여 줄 수 있다.
   */
  async updateChannelDoc(
    channelId: string, body: string, expectedUpdatedAt: number | null,
  ): Promise<ChannelDoc> {
    return this.req('PUT', `/channels/${channelId}/doc`, { body, expectedUpdatedAt });
  }

  // #219: `state` 는 **필수**다 — 기본값을 여기서 공급하면 호출부가 어느 탭을 받는지 적지
  // 않아도 통과하고, 그 화면은 늘 '할 것'만 보게 된다.
  async savedMessages(state: 'open' | 'done'): Promise<SavedMessageRow[]> {
    return (await this.req<{ entries: SavedMessageRow[] }>('GET', `/saved?state=${state}`)).entries;
  }

  savedSummary(): Promise<{ openCount: number; messageIds: string[] }> {
    return this.req('GET', '/saved/summary');
  }

  saveMessage(messageId: string): Promise<SavedMessageRow> {
    return this.req('PUT', `/saved/${messageId}`);
  }

  updateSavedMessage(messageId: string, state: 'open' | 'done'): Promise<SavedMessageRow> {
    return this.req('PATCH', `/saved/${messageId}`, { state });
  }

  unsaveMessage(messageId: string): Promise<void> {
    return this.req('DELETE', `/saved/${messageId}`);
  }

  /**
   * 핸들 집합 관리(#285). `GET /handle-groups` 를 여기 두지 않는 이유: 그 라우트는
   * **admin 전용**이고, 집합 목록은 `GET /accounts`(모든 계정)가 계정과 함께 이미 준다.
   * 두 경로로 같은 목록을 받으면 비-admin 화면에서 한쪽이 403 이 되고, 그 403 이
   * "집합이 없다"로 그려진다 — `HandleGroupsSettings` 의 주석이 그 결정을 적는다.
   */
  async createHandleGroup(input: { handle: string; displayName: string }): Promise<HandleGroupRow> {
    return this.req('POST', '/handle-groups', input);
  }

  async getHandleGroup(id: string): Promise<{ group: HandleGroupRow; members: string[] }> {
    return this.req('GET', `/handle-groups/${id}`);
  }

  async updateHandleGroup(id: string, patch: { displayName: string }): Promise<HandleGroupRow> {
    return this.req('PATCH', `/handle-groups/${id}`, patch);
  }

  async deleteHandleGroup(id: string): Promise<void> {
    return this.req('DELETE', `/handle-groups/${id}`);
  }

  async addHandleGroupMembers(id: string, accountIds: string[]): Promise<{ members: string[] }> {
    return this.req('POST', `/handle-groups/${id}/members`, { accountIds });
  }

  async removeHandleGroupMembers(id: string, accountIds: string[]): Promise<{ members: string[] }> {
    return this.req('DELETE', `/handle-groups/${id}/members`, { accountIds });
  }

  async teams(): Promise<AgentTeamRow[]> {
    return (await this.req<{ teams: AgentTeamRow[] }>('GET', '/teams')).teams;
  }

  createTeam(name: string): Promise<AgentTeamRow> {
    return this.req('POST', '/teams', { name });
  }

  updateTeam(id: string, name: string): Promise<AgentTeamRow> {
    return this.req('PATCH', `/teams/${id}`, { name });
  }

  deleteTeam(id: string): Promise<void> {
    return this.req('DELETE', `/teams/${id}`);
  }

  /**
   * 팀장을 지정한다. `null` 이면 해제 — 두 조작이 한 라우트인 이유는 서버 쪽 주석에 있다
   * (같은 한 값의 두 상태다).
   *
   * 갱신된 팀 행을 그대로 돌려준다. 호출부가 목록을 다시 읽지 않고도 새 팀장을 그릴 수
   * 있어야 한다 — `updateTeam` 과 같은 모양이다.
   */
  setTeamLead(id: string, accountId: string | null): Promise<AgentTeamRow> {
    return this.req('PUT', `/teams/${id}/lead`, { accountId });
  }

  /** `invokers` 는 068 서버부터 온다 — 옛 서버는 싣지 않으므로 옵셔널이다. */
  async team(id: string): Promise<{ team: AgentTeamRow; members: AgentTeamMemberRow[]; invokers?: string[] }> {
    return this.req('GET', `/teams/${id}`);
  }

  /** 팀의 호출 범위(068) — 에이전트의 `invokeScope` 와 같은 네 값. 갱신된 팀 행을 돌려준다. */
  setTeamScope(id: string, scope: { invokeScope: InvokeScope; ownerAccountId?: string | null }): Promise<AgentTeamRow> {
    return this.req('PUT', `/teams/${id}/scope`, scope);
  }

  addTeamInvoker(teamId: string, accountId: string): Promise<{ invokers: string[] }> {
    return this.req('PUT', `/teams/${teamId}/invokers/${accountId}`);
  }

  removeTeamInvoker(teamId: string, accountId: string): Promise<{ invokers: string[] }> {
    return this.req('DELETE', `/teams/${teamId}/invokers/${accountId}`);
  }

  addTeamMember(teamId: string, accountId: string): Promise<{ members: AgentTeamMemberRow[] }> {
    return this.req('PUT', `/teams/${teamId}/members/${accountId}`);
  }

  removeTeamMember(teamId: string, accountId: string): Promise<{ members: AgentTeamMemberRow[] }> {
    return this.req('DELETE', `/teams/${teamId}/members/${accountId}`);
  }

  addTeamToChannel(channelId: string, teamId: string): Promise<AddTeamToChannelResult> {
    return this.req('POST', `/channels/${channelId}/teams/${teamId}/add`);
  }

  /**
   * 워크스페이스 스킬 목록(#311). 목록은 로그인한 사람 모두 볼 수 있다(`requireAccount`).
   *
   * 라우트는 **배열을 그대로** 돌려준다 — `{ skills: [...] }` 로 감싸지 않는다.
   * (초판이 `.skills` 를 꺼내려다 `undefined` 를 받아 화면이 통째로 죽었다.)
   *
   * #325 — `state` 파라미터로 필터링한다. 없으면 전부다.
   */
  listSkills(state?: 'pending' | 'approved' | 'disabled'): Promise<WorkspaceSkillView[]> {
    const query = state ? `?state=${state}` : '';
    return this.req('GET', `/skills${query}`);
  }

  /** 스킬 상세. 본문은 곧 시스템 프롬프트이므로 인증이 필요하다. */
  async getSkill(slug: string): Promise<WorkspaceSkillView> {
    return this.req<WorkspaceSkillView>('GET', `/skills/${encodeURIComponent(slug)}`);
  }

  /**
   * 스킬 승인(#311). admin 전용. `body` 는 **사람이 화면에서 본 본문**이다 — 서버는 지금 본문이 이것과 다르면
   * 409 `skill_changed` 로 거절한다. 이 칸을 모르는 옛 서버는 비교하지 않고 승인한다.
   */
  approveSkill(slug: string, body: string): Promise<WorkspaceSkillView> {
    return this.req('POST', `/skills/${encodeURIComponent(slug)}/approve`, { body });
  }

  /** 설정을 맡은 에이전트가 바로 쓴 본문을 읽고 확인한다. `body` 는 화면에서 본 본문이고, 그 사이 바뀌었으면 409 `skill_changed` 다. */
  confirmSkill(slug: string, body: string): Promise<WorkspaceSkillView> {
    return this.req('POST', `/skills/${encodeURIComponent(slug)}/confirm`, { body });
  }

  /** 남아 있는 이전 판으로 돌린다. `seen` 은 화면에서 본 지금 본문이고, `body` 는 전부를 보고 고른 돌아갈 본문이다. */
  restoreSkill(slug: string, seen: string, body: string): Promise<{ slug: string }> {
    return this.req('POST', `/skills/${encodeURIComponent(slug)}/restore`, { seen, body });
  }

  /** 스킬 비활성화/거부(#311). admin 전용. */
  disableSkill(slug: string): Promise<WorkspaceSkillView> {
    return this.req('DELETE', `/skills/${encodeURIComponent(slug)}`);
  }
}

/** 선호 연결의 종류 — 구독(풀·기기 로그인) 또는 API 키. */
export type CredentialPreferenceKind = 'subscription' | 'api_key';
/** 에이전트의 선호 연결. `kind` 가 null 이면 정하지 않은 것이다. */
export interface CredentialPreference { kind: CredentialPreferenceKind | null }

export type AccountSide = 'company' | 'personal';
/** 실행 자격 줄(CR1). `operatorId`·`poolName` 은 그 오퍼레이터의 주인·관리자에게만 온다. `isDefault` 는 허용 목록에서만. */
export interface ExecCredentialRow {
  id: string; name: string; kind: 'key' | 'pool' | 'local'; harnesses: string[];
  /** 「회사 / 개인」 표시. 주인·관리자에게만 온다. null = 표시 없음 또는 볼 수 없음, 옛 서버는 없다. */
  accountSide?: AccountSide | null;
  keyLinkId: string | null; operatorId: string | null; poolName: string | null; usable: boolean; isDefault?: boolean;
  /** 허용 목록 안의 자리(0 이 맨 앞 = 기본). 서버 0.5.294~ — 없으면 옛 서버다. */
  position?: number;
  /** X6a — 단계 고르기(`CRED_TIER=on`) 서버만 싣는다: 내가 그 줄의 주인인가(풀 줄 이름 바꾸기 판정). 없으면 옛 판정(첫 기기 주인). */
  mine?: boolean;
  /** X6a — 풀 줄이 「있다」고 보고한 살아 있는 기기 수(`on` 서버만, 풀 아니면 null). 있으면 풀 줄의 기기는 `operatorId` 하나가 아니다. */
  presenceDevices?: number | null;
  /** 실행 자격 화면 개선 P1 — 그 풀을 보고한 적 있는 살아 있는 기기마다 `{operatorId, usable, accounts}`(usable = 쓸 수 있는 계정 수 ·
   *  accounts = 전체 계정 수, 둘 다 보고 전 null). 「그 기기에 지금 있나」는 `poolHolders` 로 본다. `presenceDevices` 와 같은 가림 — 주인·관리자가 아니면 null, 옛 서버는 없다. */
  presence?: { operatorId: string; usable: number | null; accounts?: number | null }[] | null;
  /** H7 — 그 줄로 돌 하네스(`agent_exec_credential.harness`). 줄 하네스 판(하네스 고르기 켜짐) 서버가 허용 목록에만 싣는다. */
  harness?: string;
  /** 이 에이전트가 이 연결로 일할 때 쓸 모델·effort — 허용 목록에만. null 이면 에이전트 기본, 칸이 없으면 옛 서버다. */
  model?: string | null;
  effort?: string | null;
  /** 직접 정한 주소의 키인데 모델을 아직 고르지 않았다 — 고르기 전에는 건너뛴다. */
  needsModel?: boolean;
}

/** 풀이 **지금 있는** 기기들. 기기는 계정이 0개인 풀을 보고하지 않으므로 `accounts` 0 은 「보고했다가 사라짐」이다 — 로그아웃
 *  (`usable` 만 0)과 다르다. `presence` 가 없으면(옛 서버·주인 아님) 모름 = null. */
export function poolHolders(row: Pick<ExecCredentialRow, 'presence'>): NonNullable<ExecCredentialRow['presence']> | null {
  return row.presence?.filter((p) => p.accounts !== 0) ?? null;
}

/** 풀이 지금 있는 기기 수. 모르면 null. */
export function poolHolderCount(row: Pick<ExecCredentialRow, 'presence' | 'presenceDevices'>): number | null {
  return poolHolders(row)?.length ?? row.presenceDevices ?? null;
}

/** 풀 줄 이름을 바꿀 수 있나 — 서버가 `mine` 을 실으면(X6a, 단계 고르기 on) 그것, 아니면 옛 판정(그 줄 첫 기기의 주인). */
export function canRenamePool(row: ExecCredentialRow, myOperators: ReadonlySet<string>): boolean {
  if (row.kind !== 'pool') return false;
  if (row.mine !== undefined) return row.mine;
  return row.operatorId !== null && myOperators.has(row.operatorId);
}

/** 풀 줄이 그 기기에서 쓰일 수 있나(화면이 고를 거리를 좁힐 때만 — 최종 판정은 서버). X6a 서버(`presenceDevices` 있음)는 풀이 여러
 *  기기에 있으므로 여기서 기기를 가르지 않는다 — 「모름」으로 두고 서버에 맡긴다. 옛 서버는 지금처럼 첫 기기와 견준다. */
export function poolMaybeOn(row: ExecCredentialRow, operatorId: string): boolean {
  if (row.presenceDevices !== undefined && row.presenceDevices !== null) return true;
  return row.operatorId === operatorId;
}
/** 키 넣기·주기가 「이 컴퓨터가 내 기기가 아니다」로 거절됐나(400 `operatorId: …`). */
export function keyDeviceRefused(e: unknown): boolean {
  return e instanceof ApiError && e.status === 400 && e.message.startsWith('operatorId:');
}
/** 줄 상태 답의 한 줄(AG1). `why` 는 서버의 까닭 코드다 — 모르는 코드는 화면이 뭉뚱그려 적는다. */
export interface ExecLineStatus {
  id: string; kind: string; position: number; isDefault: boolean;
  /**
   * 기기별 판정. `state` 는 풀 줄 기기 상태(present·absent·loggedOut·error) — presence 기준 판정 서버(#3104~)만 싣는다.
   * 없으면 옛 서버라 화면은 ✓/✕ 칩으로 그린다.
   */
  devices: { operatorId: string; usable: boolean; why?: string; state?: 'present' | 'absent' | 'loggedOut' | 'error' }[];
  /** 사람이 이 줄로 고정해 둔 스레드 수. */
  humanPins: number;
  /** 키 줄만 — 부여 요약. */
  grant?: { scope: 'none' | 'suspended' | 'channels' | 'all'; suspendReason: string | null };
  /** 키 줄만 — 이 키를 쓰려고 고른 기기. `null` = 아직 안 골랐다(「모든 기기」가 아니다) · `[]` = 쓸 기기가 없다 · 없으면 옛 서버. */
  keyDevices?: string[] | null;
  /** 서버가 고르지 않은 기기를 실제로 막나. 참이 아니면 「고른 기기에서만」이라고 적지 않는다. */
  keyDevicesEnforced?: boolean;
  /**
   * 서버가 도는 기기를 「쓰는 차례」의 줄에서 정할 때만 온다. 그때는 아직 안 고른 키(`keyDevices: null`)로는 돌지 않는다.
   * 참이면 책임자가 자기 기기를 고르는 것만으로 거기서 돈다. 거짓이면 책임자가 넣은 키가 아니라 골라도 돌지 않는다.
   */
  keyDevicesRun?: boolean;
  /** 살아 있는 한도 표지(서버 0.5.348~) — `reason` 은 `quota` | `key_cap`(모르는 값은 화면이 뭉뚱그린다), `until` 은 UTC ISO. */
  limit?: { reason: string; until: string };
}
export interface ExecLinesView {
  configured: boolean; harness: string; deviceGate: boolean;
  /** 서버가 한도 표지를 읽었나 — false·없음이면 「한도 없음」이 아니라 「모름」이다. */
  limits?: boolean;
  /** 계정 풀을 넣을 때 서버가 견주는 기기(배정 ∪ 더한 기기). 옛 서버는 없다 — 그때는 모르는 것이다. */
  poolDevices?: string[];
  lines: ExecLineStatus[];
  devices: { operatorId: string; assigned: boolean; usable: boolean; newThread: { credentialId?: string | null; local?: boolean; blocked?: string };
    /** 그 기기에서 러너가 어떤가. 옛 서버는 싣지 않는다. */
    runner?: DeviceRunner }[];
}
/** `baseUrl`·`secretId` 는 같은 연결이 이미 있는지 볼 때만 쓴다(s363 R6). */
export interface ExecKeyLinkRow { id: string; name: string; baseUrl?: string; secretId?: string | null }
/** 스레드 지정 한 줄 — 자격 줄이 지워졌으면 `credentialId`·`name`·`kind` 가 null 이다. */
export interface ThreadAgentCredentialRow {
  threadRootId: string; agentId: string; credentialId: string | null; name: string | null; kind: string | null;
  setBy: string | null; setByKind: string; setAt: string;
}
export interface ThreadCredentialOption {
  id: string; name: string; kind: string; isDefault: boolean;
  harness?: string;
  /** 단계(1부터)와 이 사람이 고를 수 있나. 없으면 연결의 모델을 고를 수 없는 옛 서버다. */
  tier?: number; pickable?: boolean;
  /** 고를 수 있는 연결에만 온다. `custom` = 직접 정한 주소라 모델을 비울 수 없다. */
  model?: string | null; effort?: string | null; needsModel?: boolean; custom?: boolean;
}
/** `GET /exec/keys/{id}/models`. */
export interface ExecKeyModels { custom: boolean; models: string[]; fetchedAt: string | null; failed: string | null; failedAt: string | null }

/** MO6 — `GET /accounts/agents/{id}/allowed-operators` 한 줄. `effective` 가 false 면 줄은 있지만 지금 돌 수 없다(회수·남의 기기 개인 자격). */
export interface AllowedOperatorRow {
  agentId: string;
  operatorId: string;
  addedBy: string | null;
  addedAt: string;
  effective: boolean;
}
export interface AllowedOperatorsView {
  allowed: AllowedOperatorRow[];
  /** 서버 0.5.234~ (D1). 없으면 옛 서버 — `off` 로 읽는다. */
  mode?: 'off' | 'shadow' | 'on';
  /** 도는 기기를 「쓰는 차례」의 연결이 정하는 서버 — 기기를 더하거나 빼는 길을 두지 않는다. 없으면 꺼짐. */
  runDevice?: boolean;
}

/** 정해 둔 기기. `only` = 「여기서만」. */
export interface DevicePref { deviceId: string; only: boolean }
/** 내 기기 하나. `operatorId` 는 지금 등록(`GET /operators`)의 id 다. `usable` 이 false 면 고를 수 없다(칸이 없으면 고를 수 있다). */
export interface PickDevice { id: string; operatorId?: string; name: string; live: boolean; usable?: boolean; why?: string }
export interface AgentDeviceView { agentDevice: DevicePref | null; threadDevice: DevicePref | null; devices: PickDevice[] }
export interface DeviceLineView {
  agentId: string; kind: 'wait' | 'move'; state: 'waiting' | 'started' | 'ended';
  devices: (PickDevice & { picked?: boolean; order?: number })[]; canMove: boolean;
}

/** 「키 넣기」 커스텀 줄 — 직접 주소(https)·모델·추가 설정 env(이름 → 값). 비밀은 env 가 아니라 키 칸으로 간다. */
/** 내가 넣은 API 키 한 줄(`GET /exec/keys`). 값도 끝 글자도 오지 않는다. */
export interface ExecKeyRow {
  id: string; name: string; baseUrl: string; provider: string; harnesses: string[];
  /** 한곳에서 넣은 키 — 마지막 에이전트에서 빼도 남는다. 거짓이면(에이전트마다 넣은 키) 같이 지워진다. */
  kept: boolean;
  secretId: string; agentIds: string[];
}
export interface ExecKeyImpact { agentId: string; has: boolean; newHarness: string | null; grantsToSuspend: number; secretsToSuspend: number;
  /** 연결마다 모델을 고르는 서버인가 — 없으면 키에 모델을 적는 옛 서버다. */
  lineModels?: boolean }
export interface ExecKeyGiven {
  agentId: string; already: boolean; newHarness: string | null; grantsSuspended: number;
  /** 보낸 기기가 그 줄에 적혀 있나(서버 0.5.710~). 200·201 만으로는 모른다 — 없거나 거짓이면 적혔다고 말하지 않는다. */
  deviceRecorded?: boolean;
}
/** `GET /exec/keys/{id}/settings`. `custom` 이 거짓이면(회사 키) 고칠 것은 키 값뿐이다. */
export interface ExecKeySettings { provider: string; custom: boolean; baseUrl: string; model: string | null; envNames: string[];
  /** 연결마다 모델을 고르는 서버인가 — 그러면 키에는 모델 칸이 없다. */
  lineModels?: boolean }
/** 빠진 칸은 그대로 둔다. `model: null` = 비운다 · `env` 는 통째로 바꾸되 값이 null 인 이름은 저장된 값 그대로 · 주소를 바꾸면 `value` 가 있어야 한다. */
export interface ExecKeyEdit { baseUrl?: string; model?: string | null; env?: Record<string, string | null>; value?: string }
export interface ExecKeyCustom { baseUrl: string; model?: string; env?: Record<string, string> }

