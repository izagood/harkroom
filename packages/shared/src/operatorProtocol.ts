/**
 * 서버 ↔ 오퍼레이터 채널(`GET /operator`, WS)의 **말의 정의** — 스펙 2026-09-20 §4.
 *
 * 오퍼레이터가 outbound 로 걸고(포트를 열지 않는다), 프레임은 JSON 한 개씩이며, 러너에
 * 관한 것은 전부 `runnerId` 로 다중화한다. 이 모듈은 Node 의존이 없는 순수 타입이다 —
 * `index.ts` 에 얹지 않고 서브패스로 내는 이유는 `daemonProtocol` 과 같다: 오퍼레이터·서버만
 * 쓰고 데스크탑 웹뷰는 쓰지 않는다.
 *
 * ## 파서는 얕다
 *
 * `type` 이 아는 것인지, 다중화 키가 필요한 프레임에 `runnerId` 가 있는지만 본다. 본문의
 * 깊은 검증은 받는 쪽의 일이다 — 릴레이 허브가 세션 프레임을 검증하듯. 모르는 타입은 null 로
 * 버린다: 구·신 세대가 섞여도 한쪽이 죽지 않는다(`daemonProtocol` 의 `unknown-request` 와
 * 같은 판단).
 */
import type {
  AgentSessionView, OperatorCapabilities, OperatorCredentialState, OperatorMcpAuthSummary, OperatorMcpStatusEntry, OperatorPlatform,
  OperatorStatus, OperatorUpgradeStage, OperatorWaitReason, RunnerCap,
} from './index.js';

/** 오퍼레이터가 spawn 마다 만드는 러너 식별자. 데몬의 `incarnationId` 와 같은 것이다 — 이름만 통일한다. */
export interface RunnerAnnounce { agentId: string; runnerId: string; pid: number }

/**
 * 서버가 배정과 함께 내려주는 에이전트 정의. **머신 값은 여기 없다** — 실제 작업 디렉터리·계정
 * 풀은 오퍼레이터 로컬 설정(`operator.json`)이 준다(스펙 §3 능력). `workingDirDefault` 는
 * 로컬 설정이 비었을 때의 기본값이다.
 */
export interface AgentDefinition {
  agentId: string;
  handle: string;
  harness: string;
  instructions: string;
  model: string | null;
  effort: string | null;
  mentionPermission: string;
  workingDirDefault: string | null;
  /** 단계 5 부터 실제 값. 그 전엔 'none'. */
  credentialScope: 'personal' | 'community' | 'none';
  ownerAccountId: string | null;
  mcpServers: string[];
  /** MO5 — 배정 없이 허용 표로만 이 기기에 온 정의(추가 기기)면 true. 러너를 상주시키지 않고 깨움 때만 빌린다. */
  runnerPool?: boolean;
  /** 이 기기의 주인이 이 에이전트의 실행 줄에 넣은 계정 풀 가운데 이 기기에 있는 것. 오퍼레이터가 로컬 설정 없이 받을지 스스로 다시 잰다. */
  linePools?: { harness: string; name: string }[];
}

export interface UsageReportWindow { usedPercent: number; resetsAtMs: number | null }
/** 풀 안의 계정 하나. 토큰·원래 계정 id·경로는 싣지 않는다. */
export interface UsageReportAccount {
  account: string;
  /** 팀 이름, 없으면 메일. */
  label?: string;
  /** 같은 구독인지 견줄 값 — 서버가 한 번 더 섞어 저장한다. */
  sameAs?: string;
  /** 읽은 때. 한 번도 못 읽었으면 null. */
  readAtMs: number | null;
  session?: UsageReportWindow;
  weekly?: UsageReportWindow;
  modelWeekly?: { label: string; window: UsageReportWindow }[];
  error?: string;
}
export interface UsageReportPool {
  harness: string;
  pool: string;
  /** 끝까지 읽었다 — 참일 때만 서버가 목록에 없는 계정을 지운다. */
  complete: boolean;
  accounts: UsageReportAccount[];
}

export type OperatorToServerFrame =
  | { type: 'hello'; protocol: 1; capabilities: OperatorCapabilities;
      runners: RunnerAnnounce[]; sessions: AgentSessionView[];
      /**
       * 이 오퍼레이터의 빌드 버전 — 이 오퍼레이터가 띄우는 러너에 심는 `AGENT_VERSION` 과 같은
       * 값이다(`operator/src/version.ts`). 화면의 러너 뒤처짐 판정이 이것을 기준으로 삼는다.
       * 옛 오퍼레이터는 싣지 않고, 버전을 모르는 오퍼레이터도 싣지 않는다 — 서버는 없음을
       * "모른다"로 적는다(빈 문자열 같은 거짓 값을 보내지 않는다).
       */
      version?: string }
  /** `missingMcp` — 이 기기에 정의가 없어 빼고 띄운 MCP 서버 이름들. 없으면 싣지 않는다. */
  | { type: 'runner.started'; agentId: string; runnerId: string; missingMcp?: string[] }
  /**
   * `reason` 은 러너가 아니라 오퍼레이터의 판단이다(배정 거절: personal_on_foreign_operator, operator_owner_unknown,
   * mcp_config_write_failed. 옛 오퍼레이터는 mcp_server_missing:<이름> 도). 그때는 러너가 없었으므로 `agentId` 를 함께 준다 — 서버가 그 사유를
   * 에이전트에 붙여 화면에 보이게(`OperatorHub.refusalOf`).
   */
  | { type: 'runner.exited'; runnerId: string; code: number | null; reason?: string; agentId?: string }
  /**
   * 풀 에이전트(`runnerPool: true`)의 러너가 할 일을 마치고 반납됐다 — 깨움(`wake`)이 오면 오퍼레이터가 다시 띄운다.
   * 서버는 이 에이전트를 러너가 내려가 있어도 부를 수 있는 대상으로 본다(그 연결이 살아 있는 동안).
   */
  | { type: 'runner.parked'; agentId: string }
  /**
   * 능력이 바뀌었다 — 소켓은 그대로 두고 능력만 새로 낸다(앱이 로컬 설정에 에이전트를
   * 넣거나 뺐을 때). hello 를 다시 보내면 서버가 러너 목록까지 교체하므로 따로 둔다.
   */
  | { type: 'capabilities'; capabilities: OperatorCapabilities }
  /**
   * 박동(원격 호스트 관리 P2a, 스레드 3b0f0255) — 오퍼레이터가 30초마다 낸다. 서버는 **마지막 값만**
   * 연결이 살아 있는 동안 든다(능력과 같은 판단: 꺼진 머신의 메모리·턴 수를 보이면 거짓이다).
   * `machine` 은 머신 고유값(`/etc/machine-id`·IOPlatformUUID)의 sha256 hex 다 — **원래 값은 보내지
   * 않는다.** 서버가 이것을 소유자 id 와 다시 섞어 저장하므로(`operator.machine_id`) 소유자가 다르면
   * 같은 머신이어도 값이 갈린다. 받는 쪽 검증은 `parseOperatorStatus` 하나다.
   */
  | { type: 'status'; status: unknown; machine?: unknown }
  /**
   * 업그레이드 단계(P2b·H3). 오퍼레이터가 단계를 넘을 때마다 낸다. 되돌림(`rolled_back`)은 boot 단계에서
   * 일어나 그때 말할 프로세스가 없으므로, 다음에 붙은 오퍼레이터가 첫 박동 즈음 한 번 낸다. 검증은
   * `parseUpgradeProgress` 하나다.
   */
  | { type: 'upgrade.progress'; stage: unknown; from?: unknown; to?: unknown; error?: unknown }
  /**
   * gh 계정 보고(D1) — 이 머신에 로그인된 gh 이름과 저장소별 계정 줄. **토큰·이메일은 없다.** 오퍼레이터가 이 커뮤니티에
   * 에이전트가 붙어 있을 때만, 이 커뮤니티에서 머지로 쓴 저장소에 맞는 줄만 싣는다(F1). 검증은 `parseGhReport` 하나다.
   */
  | { type: 'gh.report'; report: unknown }
  /**
   * `gh.lines.set` 의 답(D3). `ok: false` 면 `code` 가 까닭이다(`GhLinesRefusal`). 줄이 바뀌었으면 오퍼레이터가 곧이어
   * `gh.report` 를 다시 낸다. `previous` 는 원격 설정이 덮어쓴 로컬의 이전 값(있을 때만). 검증은 `parseGhLinesResult` 하나다.
   */
  | { type: 'gh.lines.result'; requestId: unknown; ok: unknown; code?: unknown; previous?: unknown }
  /** `wake` 를 받았다는 답(E2a, 그림자). 서버는 그 깨움 행을 `delivered` 로만 적는다. */
  | { type: 'wake.ack'; wakeId: string }
  /**
   * 판에서 작업 하나를 잡는다(I2b). 누가 잡는지는 연결이 말한다 — 오퍼레이터를 가리키는 칸은 없다. `agents`·`threadRootId` 는
   * 후보를 좁히기만 한다. 답은 `work.claimed`. 모르는 옛 서버는 버린다(답 없음).
   */
  | { type: 'work.claim'; requestId: string; slotGeneration: number; leaseSecs?: number; agents?: string[]; threadRootId?: string }
  /** 쥔 임대를 묶어서 민다(I2b). `held` 의 횟수는 잡을 때 받은 값 그대로다. 답은 `work.renewed`. */
  | { type: 'work.renew'; requestId: string; leaseSecs?: number; held: { workId: string; attempts: number }[] }
  /** 쥔 임대 하나를 놓는다(I2b). 답은 없다. */
  | { type: 'work.release'; workId: string; attempts: number; reason: 'done' | 'failed' | 'released' }
  /**
   * 판에서 빈 칸 수(`max`)만큼 잡는다(I2d) — 스레드로 좁히지 않는다. `agents` 는 후보를 좁히기만 한다. 답은 `work.pulled`.
   * 모르는 옛 서버는 버린다(답 없음).
   */
  | { type: 'work.pull'; requestId: string; slotGeneration: number; max: number; leaseSecs?: number; agents?: string[] }
  /** 붙어 있는 동안 계정 풀 **이름**이 바뀌면 다시 올린다(CR4) — 모양은 hello 의 `accountPools` 와 같다. 답은 없다. */
  | { type: 'account.pools'; accountPools: Record<string, string[]> }
  /**
   * 이 기기의 구독 사용량 — 언제나 그때의 **전체 모습**이다. `enabled: false` 면 서버가 이 기기의 값을 모두 지운다. 답은 없다.
   * 상한: 프레임 64KB, 풀 16개, 풀마다 계정 32개, 계정마다 모델별 한도 8개.
   */
  | { type: 'usage.report'; enabled: boolean; pools: UsageReportPool[]; refreshed?: number }
  /**
   * 러너가 링크에 붙을 때마다(재접속 포함) 자기 세션·능력을 다시 선언한다 — 옛 릴레이의
   * `announce` 그대로다(`runnerLink.ts`). 서버는 이 목록으로 그 러너의 세션을 **교체**한다.
   */
  | { type: 'runner.announce'; runnerId: string; sessions: AgentSessionView[]; caps?: RunnerCap[] }
  | { type: 'session.started'; runnerId: string; session: AgentSessionView }
  | { type: 'session.updated'; runnerId: string; session: AgentSessionView }
  | { type: 'session.ended'; runnerId: string; sessionId: string }
  | { type: 'pty.output'; runnerId: string; sessionId: string; bytes: string }
  /** attach 의 ring 재생 — `pty.replay.request` 의 답. `bytes` 는 base64 그대로다(불투명 우체국). */
  | { type: 'pty.replay'; runnerId: string; sessionId: string; bytes: string }
  | { type: 'interactive.opened'; runnerId: string; requestId: string; sessionId: string; created: boolean }
  | { type: 'interactive.error'; runnerId: string; requestId: string; message: string }
  /** 러너가 `session.cancel` 을 받았는지(F1). `reached` = 러너가 그 세션의 도는 프로세스에 종료 신호를 보냈다. */
  | { type: 'session.cancel.ack'; runnerId: string; sessionId: string; reached: boolean }
  | { type: 'attention.required'; runnerId: string; sessionId: string; screen: string;
      claudePoolRank?: number; claudeAccountRank?: number | null; accountLabel?: string }
  /** 로컬 직결 입력의 바이트 수(R1) — 러너가 아니라 오퍼레이터의 로컬 터미널 허브가 낸다. 내용은 없다. */
  | { type: 'local.input'; runnerId: string; sessionId: string; gen: number; bytes: number };

export type ServerToOperatorFrame =
  | { type: 'assign'; agentId: string; definition: AgentDefinition }
  | { type: 'unassign'; agentId: string; drain: boolean }
  /**
   * hello 뒤 배정 재전송(`assign` 묶음)이 끝났다는 표지 — `agentIds` 는 그 묶음에 실제로 보낸 에이전트 전부다.
   * 오퍼레이터는 이것을 「남길 것」으로만 쓴다: 모든 커뮤니티에서 받은 뒤 그 합집합(과 이 연결에서 받은 `assign`)에
   * 없는 **채택한** 러너만 회수한다. 이 프레임으로 러너를 띄우지 않는다. 모르는 옛 오퍼레이터는 버린다(파서가 null).
   */
  | { type: 'assign.synced'; agentIds: string[] }
  /**
   * 배정은 그대로 두고 러너만 갈아 띄운다 — 사람의 [재시작](새 MCP config·지시문을 읽히려고).
   * 오퍼레이터는 SIGTERM(진행 중인 턴을 마치고 물러남) 뒤 배정을 보고 바로 다시 띄운다.
   * 모르는 옛 오퍼레이터는 이 프레임을 버린다(파서가 null) — 러너는 그대로 돈다.
   */
  | { type: 'agent.restart'; agentId: string }
  | { type: 'runner.kill'; runnerId: string }
  | { type: 'pty.replay.request'; runnerId: string; sessionId: string }
  | { type: 'pty.input'; runnerId: string; sessionId: string; bytes: string }
  | { type: 'pty.resize'; runnerId: string; sessionId: string; cols: number; rows: number }
  | { type: 'viewer.count'; runnerId: string; sessionId: string; count: number }
  | { type: 'session.cancel'; runnerId: string; sessionId: string; byHandle: string }
  | { type: 'interactive.open'; runnerId: string; requestId: string; channelId: string;
      threadRootId: string; openedByHandle: string; cols?: number; rows?: number }
  /** 로컬 직결 writer 허가(R1). 오퍼레이터가 가로채 로컬 터미널 허브에 준다 — 러너까지 가지 않는다. 모르는 옛 오퍼레이터는 버린다. */
  | { type: 'local.writer'; runnerId: string; sessionId: string; writerKey: string | null; gen: number }
  /** 로컬 직결 열람 허가(R1). writer 와 같이 오퍼레이터가 가로챈다. */
  | { type: 'local.view'; runnerId: string; sessionId: string; viewKey: string; granted: boolean }
  /**
   * 저장소 줄 하나의 gh 계정을 다른 기기에서 고친다(D3). `ghUser: null` 은 그 줄을 지운다. 오퍼레이터는 로컬에서 고를 때와
   * 같은 길(`localMerge.set`)로 적고 — 범위 모양·그 순간 로그인된 이름인지 다시 잰다 — `gh.lines.result` 로 답한다.
   * 모르는 옛 오퍼레이터는 버린다(파서가 null) — 서버는 답을 못 받아 시간 초과로 본다.
   */
  | { type: 'gh.lines.set'; requestId: string; scope: string; ghUser: string | null }
  /** 깨움 한 건(E2a, 그림자) — hello 에 `wakeFrames: true` 를 실은 오퍼레이터에게만 보낸다. 받은 쪽은 적어 두고 `wake.ack` 만 답한다. */
  | { type: 'wake'; wakeId: string; agentId: string; messageId: string; channelId: string; threadRootId: string; workId?: string; reason: string }
  /**
   * `work.claim` 의 답(I2b) — 잡았으면 `work`, 잡을 것이 없으면 둘 다 없음, 하지 않았으면 `error`
   * (`work_claim_disabled`·`invalid_request`·`unavailable`). `work_claim_disabled` 면 오퍼레이터는 옛 길로 물러난다.
   */
  | {
      type: 'work.claimed'; requestId: string; error?: string;
      work?: { workId: string; agentId: string; channelId: string; threadRootId: string; rootId: string; attempts: number; leaseExpiresAt: string };
    }
  /** `work.renew` 의 답(I2b) — 실제로 갱신된 작업 id(빠진 것은 잃은 줄)와 적용된 임대 길이. */
  | { type: 'work.renewed'; requestId: string; workIds: string[]; leaseSecs?: number; error?: string }
  /**
   * `work.pull` 의 답(I2d) — 잡은 줄들(없으면 빈 배열). 하지 않았으면 `error`
   * (`work_pull_disabled`·`invalid_request`·`unavailable`). `work_pull_disabled` 면 오퍼레이터는 pull 만 물러난다.
   */
  | {
      type: 'work.pulled'; requestId: string; error?: string;
      works: { workId: string; agentId: string; channelId: string; threadRootId: string; rootId: string; attempts: number; leaseExpiresAt: string }[];
    }
  /**
   * 반납 알림(X4b) — 그 에이전트의 자격 줄 하나가 풀렸다. 에이전트 id 만 싣는다. 받은 쪽은 곧 `work.pull` 을 묻는다(잡을지는 서버가 다시 판정).
   * hello 에 `workNudge: true` 를 실은 오퍼레이터에게만 간다.
   */
  | { type: 'work.nudge'; agentId: string }
  /** 이 기기의 「사용량 올리기」가 켜져 있나 — hello 뒤와 바뀔 때. hello 에 `usageReport: true` 를 실은 오퍼레이터에게만 간다. */
  | { type: 'usage.upload'; enabled: boolean }
  /**
   * 주인이 새로고침을 눌렀다 — 다시 재고 `refreshed: n` 을 실은 `usage.report` 로 답한다. 번호만 싣는다. hello 에 `usageRefresh: true` 를
   * 실은 오퍼레이터에게만 간다.
   */
  | { type: 'usage.refresh'; n: number };

const OPERATOR_TYPES = new Set<OperatorToServerFrame['type']>([
  'hello', 'capabilities', 'runner.started', 'runner.exited', 'runner.parked', 'runner.announce', 'session.started', 'session.updated', 'session.ended',
  'pty.output', 'pty.replay', 'interactive.opened', 'interactive.error', 'session.cancel.ack', 'attention.required', 'status', 'upgrade.progress',
  'local.input', 'gh.report', 'gh.lines.result', 'wake.ack', 'work.claim', 'work.renew', 'work.release', 'work.pull', 'account.pools', 'usage.report',
]);
const SERVER_TYPES = new Set<ServerToOperatorFrame['type']>([
  'assign', 'unassign', 'assign.synced', 'agent.restart', 'runner.kill', 'pty.replay.request', 'pty.input', 'pty.resize', 'viewer.count', 'session.cancel', 'interactive.open',
  'local.writer', 'local.view', 'gh.lines.set', 'wake', 'work.claimed', 'work.renewed', 'work.pulled', 'work.nudge', 'usage.upload', 'usage.refresh',
]);

/** `hello` 와 배정 넷(`assign`·`unassign`·`assign.synced`·`agent.restart`)만 러너 밖의 말이다 — 나머지는 전부 `runnerId` 가 있어야 한다. */
const NO_RUNNER_ID = new Set<string>(['hello', 'runner.parked', 'capabilities', 'status', 'upgrade.progress', 'gh.report', 'gh.lines.result', 'gh.lines.set', 'wake', 'wake.ack', 'work.claim', 'work.renew', 'work.release', 'work.pull', 'work.claimed', 'work.renewed', 'work.pulled', 'work.nudge', 'account.pools', 'usage.report', 'usage.upload', 'usage.refresh', 'assign', 'unassign', 'assign.synced', 'agent.restart']);

function parse(raw: string, known: Set<string>): Record<string, unknown> | null {
  let value: unknown;
  try { value = JSON.parse(raw); } catch { return null; }
  if (typeof value !== 'object' || value === null) return null;
  const frame = value as Record<string, unknown>;
  if (typeof frame.type !== 'string' || !known.has(frame.type)) return null;
  if (!NO_RUNNER_ID.has(frame.type) && typeof frame.runnerId !== 'string') return null;
  if ((frame.type === 'agent.restart' || frame.type === 'runner.parked') && typeof frame.agentId !== 'string') return null;
  // 버전이 틀린 모양이면 hello 를 버리지 않고 버전만 뗀다 — 버전 하나 때문에 배정·러너가 끊기면
  // 안 되고, 틀린 값을 기준으로 삼으면 멀쩡한 러너가 뒤처졌다고 뜬다. 없음은 "모른다"다.
  if (frame.type === 'hello' && 'version' in frame && !isVersionString(frame.version)) delete frame.version;
  return frame;
}

/** 오퍼레이터 버전으로 받을 수 있는 값 — 빈 문자열이 아니고 짧은 문자열(`operator.version` 칸). */
export function isVersionString(value: unknown): value is string {
  return typeof value === 'string' && value !== '' && value.length <= 64;
}

export function parseOperatorFrame(raw: string): OperatorToServerFrame | null {
  return parse(raw, OPERATOR_TYPES) as OperatorToServerFrame | null;
}

export function parseServerFrame(raw: string): ServerToOperatorFrame | null {
  return parse(raw, SERVER_TYPES) as ServerToOperatorFrame | null;
}

/** 박동의 머신 값 — sha256 hex 64자. 그 밖은 버린다(원래 machine-id 를 그대로 보낸 옛·틀린 구현 포함). */
export function isMachineDigest(value: unknown): value is string {
  return typeof value === 'string' && /^[0-9a-f]{64}$/.test(value);
}

const CREDENTIAL_KINDS = new Set(['claude', 'codex', 'mcp', 'gh']);
const OPERATOR_PLATFORMS = new Set<string>(['darwin', 'linux', 'win32']);
/** 박동의 `waitReasons` 가 받는 낱말 — 싣는 순서도 이 순서다. `other` 는 맨 뒤다. */
const WAIT_REASONS: readonly OperatorWaitReason[] = ['cpu', 'memory', 'disk', 'ceiling', 'other'];
/** 앞에서 이만큼만 본다 — 낱말은 다섯이라 넘치는 목록은 정상이 아니다. */
const MAX_WAIT_REASONS = 64;
const CREDENTIAL_NAME = /^[a-z0-9][a-z0-9._-]{0,47}$/;
const CREDENTIAL_STATES = new Set<OperatorCredentialState>(['present', 'expired', 'missing']);
const MAX_CREDENTIALS = 64;
const MAX_STATUS_AGENTS = 256;

const count = (v: unknown, max = Number.MAX_SAFE_INTEGER): number | null =>
  typeof v === 'number' && Number.isInteger(v) && v >= 0 && v <= max ? v : null;
const shortText = (v: unknown, max = 64): string | null =>
  typeof v === 'string' && v.length > 0 && v.length <= max && !/[\u0000-\u001f]/.test(v) ? v : null;

/**
 * 박동 본문을 **허용한 칸만** 골라 새 객체로 만든다. 모르는 키는 버린다 — 오퍼레이터가 실수로 토큰·경로
 * 같은 값을 실어도 서버가 들지 않고 화면에도 가지 않는다(H5: 자격 증명은 **상태만**, 값·만료 시각 없음).
 * 필수는 `turns.running` 하나다. 나머지 칸은 틀리면 그 칸만 뗀다(박동 하나 때문에 상태 전체를 잃지 않게).
 */
export function parseOperatorStatus(value: unknown): OperatorStatus | null {
  if (typeof value !== 'object' || value === null) return null;
  const v = value as Record<string, unknown>;
  const turns = typeof v.turns === 'object' && v.turns !== null ? v.turns as Record<string, unknown> : null;
  const running = count(turns?.running, 10_000);
  if (running === null) return null;
  const out: OperatorStatus = { turns: { running, max: count(turns?.max, 10_000) || null } };
  if (typeof v.platform === 'string' && OPERATOR_PLATFORMS.has(v.platform)) out.platform = v.platform as OperatorPlatform;
  const startedAt = shortText(v.startedAt, 40);
  if (startedAt && !Number.isNaN(Date.parse(startedAt))) out.startedAt = new Date(startedAt).toISOString();
  const bytes = (o: unknown): { totalBytes: number; freeBytes: number } | undefined => {
    if (typeof o !== 'object' || o === null) return undefined;
    const r = o as Record<string, unknown>;
    const total = count(r.totalBytes);
    const free = count(r.freeBytes);
    return total !== null && free !== null && free <= total ? { totalBytes: total, freeBytes: free } : undefined;
  };
  const memory = bytes(v.memory);
  if (memory) {
    out.memory = memory;
    const turnRss = count((v.memory as Record<string, unknown>).turnRssBytes);
    if (turnRss !== null) out.memory.turnRssBytes = turnRss;
  }
  const disk = bytes(v.disk);
  if (disk) out.disk = disk;
  if (Array.isArray(v.waitReasons)) {
    // 모르는 낱말은 버리지 않고 `other` 로 바꾼다 — 버려서 빈 목록이 되면 「기다리지 않는다」로 읽힌다.
    const known = new Set<unknown>(WAIT_REASONS);
    const sent = new Set<unknown>(v.waitReasons.slice(0, MAX_WAIT_REASONS).map((r: unknown) => (known.has(r) ? r : 'other')));
    out.waitReasons = WAIT_REASONS.filter((r) => sent.has(r));
  }
  // null 은 「기기가 모른다」, 없음은 「옛 기기」다 — 둘을 가른다.
  if (typeof v.mixedTurns === 'boolean' || v.mixedTurns === null) out.mixedTurns = v.mixedTurns;
  if (Array.isArray(v.runners)) {
    const runners: { agentId: string; turns: number }[] = [];
    for (const r of v.runners.slice(0, MAX_STATUS_AGENTS)) {
      if (typeof r !== 'object' || r === null) continue;
      const agentId = shortText((r as Record<string, unknown>).agentId);
      const n = count((r as Record<string, unknown>).turns, 10_000);
      if (agentId && n !== null) runners.push({ agentId, turns: n });
    }
    out.runners = runners;
  }
  if (Array.isArray(v.credentials)) {
    const creds: NonNullable<OperatorStatus['credentials']> = [];
    for (const c of v.credentials.slice(0, MAX_CREDENTIALS)) {
      if (typeof c !== 'object' || c === null) continue;
      const r = c as Record<string, unknown>;
      const kind = typeof r.kind === 'string' && CREDENTIAL_KINDS.has(r.kind) ? r.kind as 'claude' | 'codex' | 'mcp' | 'gh' : null;
      const state = typeof r.state === 'string' && CREDENTIAL_STATES.has(r.state as OperatorCredentialState) ? r.state as OperatorCredentialState : null;
      // 이름은 서버 이름·계정 핸들 꼴만 받는다(security #1200 n3) — 토큰 조각(대문자·긴 난수 등)이 화면에 실리지 않게.
      const name = typeof r.name === 'string' && CREDENTIAL_NAME.test(r.name) ? r.name : null;
      if (!kind || !state || !name) continue;
      const agentIds = Array.isArray(r.agentIds)
        ? r.agentIds.map((a) => shortText(a)).filter((a): a is string => a !== null).slice(0, MAX_STATUS_AGENTS)
        : [];
      creds.push({ kind, name, state, agentIds });
    }
    out.credentials = creds;
  }
  const mcp = parseMcpStatus(v.mcp);
  if (mcp) out.mcp = mcp;
  return out;
}

const MCP_NAME = /^[a-z0-9-]{1,32}$/;
const MCP_AUTH = new Set<OperatorMcpAuthSummary>(['none', 'pending', 'ok', 'expired', 'rejected', 'error']);
const MCP_TRANSPORTS = new Set(['stdio', 'http', 'sse']);
const MCP_FINGERPRINT = /^[0-9a-f]{16}$/;
/** 박동 하나에 싣는 MCP 줄의 상한 — 레지스트리 이름 수보다 넉넉하다. */
export const MAX_STATUS_MCP = 64;

/**
 * 박동의 MCP 칸(MCP 설정 v2 PR4)을 허용한 칸만 골라 만든다. 이름은 레지스트리 이름 꼴만, 지문은 16 hex 만 —
 * URL·Client ID 원문 같은 값이 실려 와도 칸이 없어 버려진다.
 */
function parseMcpStatus(value: unknown): OperatorMcpStatusEntry[] | undefined {
  if (!Array.isArray(value)) return undefined;
  const out: OperatorMcpStatusEntry[] = [];
  const seen = new Set<string>();
  for (const e of value.slice(0, MAX_STATUS_MCP)) {
    if (typeof e !== 'object' || e === null) continue;
    const r = e as Record<string, unknown>;
    const name = typeof r.name === 'string' && MCP_NAME.test(r.name) ? r.name : null;
    if (!name || seen.has(name) || typeof r.defined !== 'boolean') continue;
    seen.add(name);
    const entry: OperatorMcpStatusEntry = { name, defined: r.defined };
    if (r.defined) {
      if (r.source === 'operator' || r.source === 'claude') entry.source = r.source;
      if (typeof r.transport === 'string' && MCP_TRANSPORTS.has(r.transport)) entry.transport = r.transport as 'stdio' | 'http' | 'sse';
      if (typeof r.oauth === 'boolean') entry.oauth = r.oauth;
      if (typeof r.auth === 'string' && MCP_AUTH.has(r.auth as OperatorMcpAuthSummary)) entry.auth = r.auth as OperatorMcpAuthSummary;
      const at = shortText(r.authAt, 40);
      if (at && !Number.isNaN(Date.parse(at))) entry.authAt = new Date(at).toISOString();
      if (typeof r.clientIdFp === 'string' && MCP_FINGERPRINT.test(r.clientIdFp)) entry.clientIdFp = r.clientIdFp;
    }
    out.push(entry);
  }
  return out;
}

const UPGRADE_STAGES = new Set<OperatorUpgradeStage>(['download', 'verify', 'unpack', 'restart', 'healthy', 'failed', 'rolled_back']);
const UPGRADE_ERROR_MAX = 300;

/**
 * 업그레이드 단계 프레임의 본문. 단계는 enum, 판은 `isVersionString`, 사유는 제어 문자를 공백으로 바꿔
 * 300자에서 자른다(화면 한 줄·감사가 아닌 이력이다). 단계가 틀리면 프레임 전체를 버린다.
 */
export function parseUpgradeProgress(frame: { stage?: unknown; from?: unknown; to?: unknown; error?: unknown }):
  { stage: OperatorUpgradeStage; from: string | null; to: string | null; error: string | null } | null {
  if (typeof frame.stage !== 'string' || !UPGRADE_STAGES.has(frame.stage as OperatorUpgradeStage)) return null;
  const error = typeof frame.error === 'string' && frame.error.trim()
    ? frame.error.replace(/[\u0000-\u001f\u007f]+/g, ' ').trim().slice(0, UPGRADE_ERROR_MAX)
    : null;
  return {
    stage: frame.stage as OperatorUpgradeStage,
    from: isVersionString(frame.from) ? frame.from : null,
    to: isVersionString(frame.to) ? frame.to : null,
    error,
  };
}

/** 닿음(D1) — 오퍼레이터가 이미 알던 것만이다(머지 성공·접근 거절). 따로 GitHub 을 두드려 재지 않는다. */
export type GhReach = true | false | 'unknown';

/** 오퍼레이터의 gh 계정 보고(D1). 이름·줄뿐 — 토큰·이메일 칸은 모양에 없고, 파서가 모르는 칸은 버린다. */
export interface GhReport {
  /** 이 머신에 로그인된 gh 이름(github.com). */
  logins: string[];
  /** 저장소 줄(`owner/name`·`owner/*`) → gh 이름. 이 커뮤니티에서 머지로 쓴 저장소에 맞는 줄만. */
  byScope: Record<string, string>;
  /** 옛 기기 기본값(`merge.ghUser`) — byScope 로 옮기기 전에만 쓰이는 값. 없으면 null. */
  defaultGhUser: string | null;
  /** (줄, 이름) 의 닿음 — 아는 것만. */
  reach: { scope: string; login: string; reachable: GhReach }[];
}

/**
 * `GET /agents/:id/merge-accounts`(D1) 의 답. 그 에이전트 소유자만 받는다. `logins`·`defaultGhUser` 는 **그 오퍼레이터(머신)의
 * 주인**에게만 실린다 — 없으면 보는 사람이 그 기기 주인이 아니다. 배정·보고가 없으면 `report: null`.
 */
export interface MergeAccountsView {
  operatorId: string | null;
  report: (Omit<GhReport, 'logins' | 'defaultGhUser'> & { logins?: string[]; defaultGhUser?: string | null; reportedAt: string }) | null;
}

const GH_REPORT_LOGIN = /^[A-Za-z0-9-]{1,39}$/;
const GH_REPORT_SCOPE = /^[a-z0-9][a-z0-9._-]{0,99}\/(?:\*|[a-z0-9._-]{1,100})$/;
const GH_REPORT_MAX = 64;

/** `gh.report` 의 `report` 를 받을 모양으로만 다시 짓는다. 틀린 항목은 버리고, 바깥 모양이 틀리면 null. */
export function parseGhReport(value: unknown): GhReport | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null;
  const v = value as Record<string, unknown>;
  if (!Array.isArray(v.logins)) return null;
  const logins = [...new Set(v.logins.filter((l): l is string => typeof l === 'string' && GH_REPORT_LOGIN.test(l)))].slice(0, GH_REPORT_MAX);
  const byScope: Record<string, string> = {};
  if (typeof v.byScope === 'object' && v.byScope !== null && !Array.isArray(v.byScope)) {
    for (const [k, l] of Object.entries(v.byScope as Record<string, unknown>).slice(0, GH_REPORT_MAX)) {
      if (GH_REPORT_SCOPE.test(k) && typeof l === 'string' && GH_REPORT_LOGIN.test(l)) byScope[k] = l;
    }
  }
  const defaultGhUser = typeof v.defaultGhUser === 'string' && GH_REPORT_LOGIN.test(v.defaultGhUser) ? v.defaultGhUser : null;
  const reach: GhReport['reach'] = [];
  if (Array.isArray(v.reach)) {
    for (const r of v.reach.slice(0, GH_REPORT_MAX) as Record<string, unknown>[]) {
      if (typeof r !== 'object' || r === null) continue;
      if (typeof r.scope !== 'string' || !GH_REPORT_SCOPE.test(r.scope)) continue;
      if (typeof r.login !== 'string' || !GH_REPORT_LOGIN.test(r.login)) continue;
      if (r.reachable !== true && r.reachable !== false && r.reachable !== 'unknown') continue;
      reach.push({ scope: r.scope, login: r.login, reachable: r.reachable as GhReach });
    }
  }
  return { logins, byScope, defaultGhUser, reach };
}

/** `gh.lines.set` 을 거절한 까닭(D3). 모르는 값은 `failed` 로 읽는다. */
export type GhLinesRefusal = 'bad_request' | 'unknown_login' | 'no_agent' | 'unsupported' | 'out_of_community' | 'failed';
const GH_LINES_REFUSALS = new Set<string>(['bad_request', 'unknown_login', 'no_agent', 'unsupported', 'out_of_community', 'failed']);
const GH_LINES_REQUEST_ID = /^[A-Za-z0-9-]{1,64}$/;

/** `gh.lines.set` 의 몸을 받을 모양으로 — 범위는 소문자로 맞추고 `owner/name`·`owner/*` 만, 이름은 gh 로그인 모양만. */
/**
 * `assign.synced` 의 `agentIds` 를 「남길 것」 집합으로 읽는다. 모양이 틀리면 null — 받는 쪽은 그 커뮤니티를
 * 「아직 못 받음」으로 두어 회수하지 않는다(실패하면 안 죽이는 쪽).
 */
export function parseAssignSynced(frame: { agentIds?: unknown }): Set<string> | null {
  if (!Array.isArray(frame.agentIds) || frame.agentIds.length > 10_000) return null;
  const out = new Set<string>();
  for (const id of frame.agentIds) {
    if (typeof id !== 'string' || id.length === 0 || id.length > 64) return null;
    out.add(id);
  }
  return out;
}

export function parseGhLinesSet(frame: { requestId?: unknown; scope?: unknown; ghUser?: unknown }): { requestId: string; scope: string; ghUser: string | null } | null {
  if (typeof frame.requestId !== 'string' || !GH_LINES_REQUEST_ID.test(frame.requestId)) return null;
  if (typeof frame.scope !== 'string') return null;
  const scope = frame.scope.trim().toLowerCase();
  if (!GH_REPORT_SCOPE.test(scope)) return null;
  if (frame.ghUser !== null && (typeof frame.ghUser !== 'string' || !GH_REPORT_LOGIN.test(frame.ghUser))) return null;
  return { requestId: frame.requestId, scope, ghUser: frame.ghUser };
}

/**
 * `gh.lines.result` 를 받을 모양으로. requestId 가 틀리면 null(어느 요청의 답인지 모른다). `previous` 는 gh 로그인 모양일
 * 때만 싣는다(아니면 버린다).
 */
export function parseGhLinesResult(frame: { requestId?: unknown; ok?: unknown; code?: unknown; previous?: unknown }): { requestId: string; ok: true; previous?: string } | { requestId: string; ok: false; code: GhLinesRefusal } | null {
  if (typeof frame.requestId !== 'string' || !GH_LINES_REQUEST_ID.test(frame.requestId)) return null;
  if (frame.ok === true) {
    const previous = typeof frame.previous === 'string' && GH_REPORT_LOGIN.test(frame.previous) ? frame.previous : null;
    return previous ? { requestId: frame.requestId, ok: true, previous } : { requestId: frame.requestId, ok: true };
  }
  const code = typeof frame.code === 'string' && GH_LINES_REFUSALS.has(frame.code) ? frame.code as GhLinesRefusal : 'failed';
  return { requestId: frame.requestId, ok: false, code };
}
