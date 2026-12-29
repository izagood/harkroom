/**
 * 이 머신의 오퍼레이터 로컬 설정 — "이 머신이 어떤 에이전트를 돌릴 수 있나"(스펙 2026-09-20 §3
 * 능력). 파일(`operator.json`)의 writer 는 오퍼레이터 하나이고 앱은 소켓으로 넣고 뺀다 —
 * `claudeAccounts.ts` 와 같은 경계다: 웹뷰가 넘기는 것은 URL·id·문자열뿐이고 Rust 커맨드가
 * 데몬에 전달한다.
 */
import type { ProviderLaneConfig } from '@harkroom/shared/providerLane';
import type { CleanupLedger, CleanupLive, CleanupSettings } from '@harkroom/shared/workspaceCleanup';
import type { OperatorAgentsListResult, OperatorKeyModelsResult, OperatorLocalAgent, OperatorMcpAuthStartResult, OperatorMcpAuthState, OperatorMcpListResult, OperatorMcpRemoteDefinition, OperatorMergeCheckResult, OperatorMergeState, OperatorRegisterResult } from '@harkroom/shared/daemonProtocol';
import { withCommunity } from './operatorCommunity';

interface TauriInternals { invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> }

function internals(): TauriInternals | null {
  const g = globalThis as unknown as { __TAURI_INTERNALS__?: TauriInternals };
  return g.__TAURI_INTERNALS__ ?? null;
}

/** 이 빌드에 Tauri 표면이 있는가 — 웹·테스트에서는 없고, 그때 화면은 이 절을 그리지 않는다. */
export function hasOperatorLocalSurface(): boolean {
  return typeof internals()?.invoke === 'function';
}

function call(cmd: string, args?: Record<string, unknown>): Promise<unknown> {
  const invoke = internals()?.invoke;
  if (!invoke) return Promise.reject(new Error('이 빌드에는 Tauri 표면이 없다 — 오퍼레이터 로컬 설정을 다룰 수 없다'));
  return invoke(cmd, withCommunity(args));
}

/** 이 머신의 오퍼레이터를 이 커뮤니티에 등록한다 — 코드는 서버가 발급했고, claim 은 오퍼레이터가 한다. */
export async function registerLocalOperator(baseUrl: string, code: string, name?: string): Promise<OperatorRegisterResult> {
  const out = await call('operator_register', { baseUrl, code, name: name ?? null }) as OperatorRegisterResult;
  // 등록 기록이 바뀌었다 — 첫 등록을 기다리는 자리(「로그인할 때 자동으로 시작」 묻는 띠)가 다시 읽는다.
  notifyLocalAgentsChanged();
  return out;
}

/** 이 앱 번들 안 `harkroom-operator` 의 전체 경로. 붙여 넣어도 쓸모없는 임시 경로면 null(`main.rs::operator_cli_path`). */
export async function operatorCliPath(): Promise<string | null> {
  const out = await call('operator_cli_path');
  return typeof out === 'string' && out ? out : null;
}

/** `community` 를 주면 그 커뮤니티의 오퍼레이터에 묻는다(컨트롤러에 묶인 호출). 없으면 활성 커뮤니티. */
export function listLocalAgents(community?: string | null): Promise<OperatorAgentsListResult> {
  return call('operator_agents_list', community ? { community } : undefined) as Promise<OperatorAgentsListResult>;
}

export async function setLocalAgent(baseUrl: string, agentId: string, config: OperatorLocalAgent): Promise<void> {
  await call('operator_agent_set', { baseUrl, agentId, config });
  notifyLocalAgentsChanged();
}

/**
 * API 키 연결 설정을 넣거나(`lane`) 지운다(`null`). 값이 아니라 주소·비밀 **이름**만 간다 — 값은 보관소에 있고 턴마다
 * 오퍼레이터가 꺼낸다. 사람 화면의 클릭에서만 부른다(security n2).
 */
export async function setLocalAgentProviderLane(baseUrl: string, agentId: string, lane: ProviderLaneConfig | null): Promise<void> {
  await call('operator_agent_provider_lane_set', { baseUrl, agentId, lane });
  notifyLocalAgentsChanged();
}

export async function removeLocalAgent(baseUrl: string, agentId: string): Promise<void> {
  await call('operator_agent_remove', { baseUrl, agentId });
  notifyLocalAgentsChanged();
}

/**
 * 이 머신 설정에 에이전트를 넣거나 뺐다는 신호(2026-10-15 풀 ↔ 이 맥 배정). 같은 사실을 읽는 화면이
 * 둘이다 — 「이 머신」 체크(`LocalOperatorRow`)와 계정 풀 칸의 잠금(`useLocalAgentPresence`). 한쪽에서
 * 바꾸면 다른 쪽이 새로고침 없이 따라오게 한다. 바뀐 내용은 싣지 않는다 — 받는 쪽이 다시 읽는다.
 */
const localAgentsListeners = new Set<() => void>();
export function onLocalAgentsChanged(cb: () => void): () => void {
  localAgentsListeners.add(cb);
  return () => { localAgentsListeners.delete(cb); };
}
function notifyLocalAgentsChanged(): void {
  for (const cb of [...localAgentsListeners]) cb();
}

/**
 * 이 머신의 MCP 정의(`operator/mcp-servers.json`) — 서버 레지스트리의 이름에 붙는 명령·url·토큰.
 * 목록은 env·headers 의 **키만** 돌려준다. 정의를 바꿔도 도는 러너는 그대로다 — 러너를 다시
 * 띄울 때 새 config 가 만들어진다.
 */
export function listLocalMcpServers(): Promise<OperatorMcpListResult> {
  return call('operator_mcp_list') as Promise<OperatorMcpListResult>;
}

/** http·sse 정의. stdio 는 이 명령으로 넣을 수 없다 — `setLocalMcpStdio` 다(#431). */
export async function setLocalMcpServer(name: string, definition: OperatorMcpRemoteDefinition): Promise<void> {
  await call('operator_mcp_set', { name, definition });
}

/**
 * stdio 정의. 웹뷰는 값을 건넬 뿐이고, Rust 가 OS 확인창에서 사람에게 묻는다(`mcp_stdio_confirm.rs`).
 * 사람이 취소하면 `declined: true` 로 돌아오고 아무것도 저장되지 않는다.
 */
export function setLocalMcpStdio(name: string, input: {
  command: string; args: string[]; env: Record<string, string>; keepEnv: string[]; locale: 'ko' | 'en';
}): Promise<{ declined?: boolean }> {
  return call('operator_mcp_set_stdio', { name, ...input }) as Promise<{ declined?: boolean }>;
}

export async function removeLocalMcpServer(name: string): Promise<void> {
  await call('operator_mcp_remove', { name });
}

/**
 * 원격 MCP 의 OAuth(2026-09-30). 토큰은 오퍼레이터가 들고 러너를 띄울 때 헤더로 굽는다 — 계정 풀의
 * 어느 계정으로 돌든 같은 토큰이다. 앱은 인가 url 을 받아 브라우저로 열고 상태를 물을 뿐, 토큰은 보지 않는다.
 */
/** `community` 를 주면 그 커뮤니티의 오퍼레이터에 묻는다 — 흐름을 시작한 커뮤니티로 끝까지 묻게(security #1640 n1). */
export function startLocalMcpAuth(name: string, community?: string | null): Promise<OperatorMcpAuthStartResult> {
  return call('operator_mcp_auth', { action: 'start', name, ...(community ? { community } : {}) }) as Promise<OperatorMcpAuthStartResult>;
}

export function localMcpAuthStatus(name: string, community?: string | null): Promise<OperatorMcpAuthState> {
  return call('operator_mcp_auth', { action: 'status', name, ...(community ? { community } : {}) }) as Promise<OperatorMcpAuthState>;
}

export async function forgetLocalMcpAuth(name: string, community?: string | null): Promise<void> {
  await call('operator_mcp_auth', { action: 'forget', name, ...(community ? { community } : {}) });
}

/**
 * 등록 중인 API 키로 그 주소의 모델 이름 목록을 받는다 — 이 기기의 오퍼레이터가 부른다. **사람이 누른 자리에서만** 부른다(입력 도중에
 * 부르면 덜 친 주소로 키가 간다). `unsupported` 는 이 요청을 모르는 옛 오퍼레이터다. 못 받으면 사람이 직접 적는다.
 *
 * 제공사 주소를 `baseUrl` 로 싣지 않는다 — `withCommunity` 가 그 이름을 커뮤니티 주소로 읽어, 제공사 주소로 오퍼레이터를 하나 더 띄운다.
 */
export async function fetchKeyModels(providerUrl: string, key: string, community?: string | null): Promise<OperatorKeyModelsResult | { failed: 'unsupported' }> {
  try {
    return await call('operator_key_models_fetch', { providerUrl, key, ...(community ? { community } : {}) }) as OperatorKeyModelsResult;
  } catch (e) {
    if (String(e).includes('unknown-request')) return { failed: 'unsupported' };
    throw e;
  }
}

/**
 * 머지 래퍼의 gh 계정(`operator.json` 의 `merge.ghUser`). 목록은 이 머신 gh 의 로그인 이름뿐이고 토큰은 오지 않는다.
 * 고를 수 있는 것은 그 순간 gh 에 로그인된 이름만이다 — 오퍼레이터가 다시 잰다(security C7).
 */
export function getLocalMerge(): Promise<OperatorMergeState> {
  return call('operator_merge_get') as Promise<OperatorMergeState>;
}

/** `null` 은 비우기다 — 그 뒤로 래퍼는 머지하지 않는다(`no_gh_user`). */
export function setLocalMergeGhUser(ghUser: string | null): Promise<OperatorMergeState> {
  return call('operator_merge_set', { ghUser }) as Promise<OperatorMergeState>;
}

/** 머지 권한 줄 하나(`owner/name`·`owner/*`)의 gh 계정 — null 은 그 줄의 지정을 지운다(스레드 e085b6a7). */
export function setLocalMergeScopeUser(scope: string, ghUser: string | null): Promise<OperatorMergeState> {
  return call('operator_merge_set', { ghUser, scope }) as Promise<OperatorMergeState>;
}

/** 옛 기기 기본값을 지금 줄들에 한 번 복사한다 — 이미 옮겼으면 오퍼레이터가 아무것도 안 한다. */
export function migrateLocalMerge(scopes: string[]): Promise<OperatorMergeState> {
  return call('operator_merge_set', { migrate: scopes }) as Promise<OperatorMergeState>;
}

/** 머지 권한 줄마다 로그인된 계정이 닿는지(오퍼레이터 10분 캐시). */
export function checkLocalMerge(scopes: string[]): Promise<OperatorMergeCheckResult> {
  return call('operator_merge_check', { scopes }) as Promise<OperatorMergeCheckResult>;
}

// ── 작업 폴더 정리(스레드 9e909150) ──────────────────────────────────────────────
// 원장은 오퍼레이터의 것이다(`operator/src/workspaceCleanup.ts`). 앱은 읽고, 설정을 바꾸고, 보존·되돌리기·삭제 예정에 넣기만
// 한다 — **바로 지우는 길은 없다**(D3·D5).

export interface WorkspaceCleanupView {
  settings: CleanupSettings;
  ledger: CleanupLedger;
  running: boolean;
  /** 원장 밖 그 순간 상태 — 이 필드 전의 오퍼레이터는 안 준다. */
  live?: CleanupLive;
}

export function getWorkspaceCleanup(): Promise<WorkspaceCleanupView> {
  return call('workspace_cleanup_get') as Promise<WorkspaceCleanupView>;
}

export function setWorkspaceCleanupSettings(next: { enabled?: boolean; graceDays?: number }): Promise<WorkspaceCleanupView> {
  return call('workspace_cleanup_settings_set', { enabled: next.enabled ?? null, graceDays: next.graceDays ?? null }) as Promise<WorkspaceCleanupView>;
}

/** `by` 는 누른 사람의 계정 id 다(화면의 「누가 보존」). */
export function actWorkspaceCleanup(path: string, action: 'keep' | 'unkeep' | 'list' | 'deleteNow', by: string): Promise<WorkspaceCleanupView> {
  return call('workspace_cleanup_act', { path, action, by }) as Promise<WorkspaceCleanupView>;
}

export function sweepWorkspaceCleanup(): Promise<WorkspaceCleanupView> {
  return call('workspace_cleanup_sweep') as Promise<WorkspaceCleanupView>;
}
