/**
 * daemon 과 앱이 unix 소켓 위에서 주고받는 **말의 정의**다 — `#431` 2단계-b, D6.
 *
 * 2단계-a 가 만든 것은 소켓 **파일**을 누가 갖느냐였다(`daemonEndpoint.ts`).
 * 이 모듈은 그 소켓 안에서 **무엇이 오가느냐**를 정한다. 서버(daemon)도 클라이언트(앱)도
 * 여기 있는 것만 쓰고, 어느 쪽도 자기 자리에서 프레이밍이나 인증을 다시 짜지 않는다 —
 * 두 곳에 같은 규칙이 유지되면 한쪽만 고쳐지는 날이 온다.
 *
 * ## 왜 `src/index.ts` 가 아니라 서브패스인가
 *
 * `index.ts` 는 **Node 의존이 없는 순수 타입**이고 데스크탑 웹뷰가 직접 import 한다.
 * 이 모듈은 `node:crypto` 를 쓴다. 기본 진입점에 얹으면 브라우저 번들이 깨진다 —
 * 2단계-a 가 `daemonEndpoint` 를 `@harkroom/shared/daemonEndpoint` 로 낸 것과 같은 이유다.
 *
 * ## 왜 자체 스키마인가 (JSON-RPC 가 아니라)
 *
 * 오가는 말이 다섯 종류(`spawnRunner`·`killRunner`·`listRunners`·`ping`·`adoptRunner`)뿐이고, 양쪽 다
 * 우리가 쓴다. JSON-RPC 의 값은 **모르는 상대와도 통한다**는 것인데 여기엔 모르는 상대가
 * 없다. 규격을 하나 더 들이면 그 규격의 에러 코드 체계와 우리 실패 갈래를 맞추는 일이
 * 새로 생긴다.
 *
 * ## `sessions.json` 은 여기 없다 (`#431` D5)
 *
 * 이 프로토콜에 세션 상태를 실어 나르는 메시지는 **없고, 만들면 안 된다.** 세션 상태의
 * 원자성은 "쓰는 주체가 하나"에서 나오고 그 writer 는 러너다. daemon 이 그 파일의 두 번째
 * writer 가 되면 lost update 가 조용히 난다. daemon 이 소유하는 것은 **프로세스**이지
 * 세션이 아니다.
 */
import { readProviderLaneConfig, type ProviderLaneConfig, type ProviderLaneStatus } from './providerLane.js';
import { randomUUID, timingSafeEqual } from 'node:crypto';

import { DAEMON_PROTOCOL_VERSION } from './daemonEndpoint.js';
import { checkMcpEnvKey, checkMcpStdioCommand, MCP_STDIO_LIMITS } from './mcpStdio.js';

/**
 * 이 프로토콜의 버전 — **`daemonEndpoint` 의 것을 그대로 다시 낸다.**
 *
 * 두 곳에서 따로 선언하면 소켓 파일명은 `daemon-v1.sock` 인데 `hello` 는 v2 를 말하는
 * 상태가 될 수 있고, 그러면 세대 격리가 **반쪽만** 선다 — 파일명으로는 갈렸는데 말로는
 * 안 갈렸거나 그 반대다. 값이 하나여야 그 어긋남이 원리적으로 불가능하다.
 */
export { DAEMON_PROTOCOL_VERSION };

/**
 * 한 줄의 바이트 상한. **이것이 없으면 폭주하는 러너 출력이 메모리를 터뜨린다.**
 *
 * NDJSON 디코더는 개행을 만날 때까지 버퍼에 쌓는다. 상대가 개행을 영영 안 보내면 —
 * 버그든 악의든, 러너 하나가 개행 없이 수백 MB 를 쏟든 — 그 버퍼는 무한히 자란다.
 * 프로세스가 OOM 으로 죽는 것은 daemon 이 가장 하면 안 되는 일이다: daemon 이 죽으면
 * 러너는 살아남지만 아무도 소유하지 않는 고아가 된다.
 *
 * 1MiB 는 우리가 실제로 보내는 것보다 두 자릿수 크다 — `listRunners` 응답이 러너 수십
 * 개를 실어도 수십 KB 다. 즉 이 상한에 닿는 것은 **정상 트래픽이 아니라 사고**이고,
 * 그래서 잘라내거나 조용히 넘기지 않고 **연결을 끊을 근거가 되는 에러**로 만든다.
 */
export const MAX_LINE_BYTES = 1024 * 1024;

/**
 * 요청 종류 — **2단계-c 에서 `adoptRunner` 가 더해져 다섯이다.**
 *
 * `adoptRunner` 는 daemon 에게 *"장부를 다시 훑어 고아를 소유하라"* 고 시킨다.
 * **인자로 pid 를 받지 않는다** — 받으면 소켓에 붙은 누구든 임의의 pid 를 daemon 의
 * 표에 올려 `killRunner` 로 죽일 수 있다(`#250` 의 경계). 후보의 출처는 언제나
 * daemon 자신의 장부다.
 *
 * daemon 은 기동 시 자동으로 한 번 훑는다. 이 요청이 따로 있는 이유는 앱이 **자기가
 * 붙은 뒤에** 다시 확인할 수 있어야 하기 때문이다 — 앱이 daemon 보다 늦게 뜨면 기동 시
 * 훑기의 결과를 못 본 채로 시작한다.
 */
export const REQUEST_TYPES = [
  'spawnRunner',
  'killRunner',
  'listRunners',
  'ping',
  'adoptRunner',
  // ── claude 계정 풀(2026-09-08) ──────────────────────────────────────────────
  //
  // **왜 이 말들이 여기 있는가.** 웹뷰에는 로컬 파일을 읽거나 프로그램을 띄울 표면이
  // 의도적으로 없다(`desktop/test/runnerShellScope.test.ts` 가 그 회귀선을 들고 있다).
  // 그런데 계정 풀은 로컬 디렉터리이고 로그인은 로컬 프로세스다. 데몬은 **이미** 로컬
  // 프로세스를 소유하는 경계이므로, 일반적인 실행 원시연산을 웹뷰에 열지 않고 여기에
  // **이름 붙은 연산**을 둔다 — 웹뷰는 프로그램도 경로도 넘기지 않고 이름만 넘긴다.
  //
  // **모듈 머리의 "세션은 여기 없다" 규칙을 어기지 않는다.** 그 규칙의 근거는 단일
  // writer 이고, `pools.json` 의 writer 는 데몬 하나뿐이며 러너는 읽기만 한다.
  //
  // 말이 다섯에서 열셋이 됐다. 머리 주석의 "다섯뿐이라 자체 스키마로 충분하다"는 근거는
  // 개수가 아니라 **모르는 상대가 없다**는 것이었고 그것은 그대로다.
  'claudeAccountsList',
  'claudeAccountsConfigure',
  'claudeAccountLoginStart',
  'claudeAccountLoginSubmit',
  'claudeAccountLoginCancel',
  'claudeAccountRemove',
  'claudePoolRemove',
  'claudeAccountMove',
  // 사람이 지나야 하는 관문을 그 계정의 터미널에서 고르게 한다(2026-10-01). 이름만 받는다.
  'claudeAccountOpenTerminal',
  // codex 로그인 취소(2026-09-28) — 공통 `accountsLoginCancel{codex}` 의 몸통. 로그인은 브라우저가 localhost 로
  // 돌아오므로 코드 제출이 없다. 옛 `codexAccount{sList,LoginStart,Remove,Activate}`(활성 계정 하나)는 H11d 에서 걷었다.
  'codexAccountLoginCancel',
  // 한도 사용률(2026-09-28, 2단계). CLI 먼저, 실패하면 API — 출처는 같다(`operator/src/usageChain.ts`).
  // payload 가 없다 — 어느 계정을 셀지는 디스크가 정한다.
  'claudeAccountsProviderUsage',
  'codexAccountsProviderUsage',
  // codex 풀(H11b, 2026-12-09). claude 와 같은 풀 꼴 — 아래 하네스 공통 요청이 codex 일 때 여기로 옮겨 간다.
  'codexPoolsList',
  'codexPoolsConfigure',
  'codexPoolLoginStart',
  'codexPoolMove',
  'codexPoolAccountRemove',
  'codexPoolRemove',
  // 등록부의 나머지 하네스 풀(H11c, 2026-12-10) — opencode·kilo·pi·omp. 하네스는 payload `harness` 로 고른다.
  'harnessPoolsList',
  'harnessPoolsConfigure',
  'harnessPoolLoginStart',
  'harnessPoolLoginCancel',
  'harnessPoolMove',
  'harnessPoolAccountRemove',
  'harnessPoolRemove',
  // 하네스 실행 파일 받기(grok 만). 주소·판·자리는 오퍼레이터가 정한다 — payload 는 하네스 이름뿐이다.
  'harnessInstall',
  'harnessInstallStatus',
  // 하네스 공통 계정 요청(H11a·H11b). payload `harness`(등록부 저장 이름)를 보고 오퍼레이터가 위 하네스별 요청으로
  // 옮긴다(`socket.rs` `account_request_alias`). 소켓 입구(`parse_request`)는 옮기기 **전** 이름으로 재므로 여기 있어야 한다.
  'accountsHarnesses',
  'accountsList',
  'accountsConfigure',
  'accountsLoginStart',
  'accountsLoginSubmit',
  'accountsLoginCancel',
  'accountsMove',
  'accountsRemove',
  'accountsPoolRemove',
  'accountsUsage',
  'accountsInstall',
  'accountsInstallStatus',
  // ── 오퍼레이터 로컬 설정(스펙 2026-09-20 §3 능력) ─────────────────────────────
  //
  // "이 머신이 어떤 에이전트를 돌릴 수 있나"는 `operator.json` 에 있고 그 파일은 오퍼레이터의
  // 것이다. 앱은 여기로 넣고 뺀다 — 계정 풀과 같은 이유로 웹뷰가 파일을 직접 만지지 않는다.
  'operatorAgentsList',
  'operatorAgentSet',
  'operatorAgentRemove',
  // 전용 제공사 경로(provider lane, `providerLane.ts`). base URL·비밀 **이름**만 오간다 — 값은 보관소에 있다. 사람이 앱에서만 정한다.
  'operatorAgentProviderLaneSet',
  // 등록(스펙 §3). 앱이 발급한 코드를 이 머신의 오퍼레이터에 넘기면 오퍼레이터가 claim 을 대신
  // 하고 곧바로 그 커뮤니티에 붙는다 — 사람이 터미널을 열거나 오퍼레이터를 다시 띄울 일이 없다.
  'operatorRegister',
  // 이 머신의 MCP 정의(스펙 2026-09-20 §6). 서버 레지스트리에는 이름만 있고 정의·토큰은
  // `operator/mcp-servers.json` 에 있다 — 그 파일의 writer 도 오퍼레이터 하나다. 목록은
  // env·headers 의 **값을 싣지 않는다**(키만) — 웹뷰가 토큰을 되읽을 길을 만들지 않는다.
  'operatorMcpList',
  'operatorMcpSet',
  // stdio 정의. 앱에서는 Rust 가 OS 확인창에서 사람의 허락을 받은 뒤에만 이 요청을 보낸다(`mcp_stdio_confirm.rs`).
  'operatorMcpSetStdio',
  'operatorMcpRemove',
  // 원격 MCP 의 OAuth(2026-09-30). 토큰은 오퍼레이터가 갖고(`operator/src/mcpOAuth.ts`), 소켓으로는
  // **상태만** 오간다 — 앱은 받은 인가 url 을 브라우저로 열 뿐 토큰을 보지 않는다.
  'operatorMcpAuthStart',
  'operatorMcpAuthStatus',
  'operatorMcpAuthForget',
  // 직접 정한 주소의 API 키를 등록할 때 그 주소가 주는 모델 이름 목록(`key_models.rs`). **사람이 눌렀을 때만** 보낸다 — 입력 도중에
  // 부르면 덜 친 주소로 키가 간다. 키는 이 payload 로만 가고 저장되지 않으며, 답은 이름 목록이나 정해진 코드뿐이다.
  'operatorKeyModelsFetch',
  // 에이전트 머지 래퍼가 쓸 gh 계정(`operator.json` 의 `merge.ghUser`, 스레드 febe9ff8 P2). 목록은 `gh auth status`
  // 의 로그인 이름뿐이고 **토큰은 오가지 않는다**. set 은 그 순간 목록에 있는 이름만 받는다(security C7).
  'operatorMergeGet',
  'operatorMergeSet',
  // 그 계정이 그 권한 줄의 저장소·조직에 닿는가(스레드 e085b6a7 시안 상태 A·B·E). 앱이 주는 것은 범위 문자열뿐이고, 토큰은
  // 오퍼레이터 안에서만 꺼내 쓴다 — 답은 범위 × 로그인 이름 → ok|no|unknown 이다.
  'operatorMergeCheck',
  // 작업 폴더 정리(스레드 9e909150). 원장은 이 기기의 것이다(`operator/src/workspaceCleanup.ts`). 사람의 손은 보존·되돌리기·
  // 삭제 예정에 넣기 셋뿐이고, **바로 지우는 메서드는 없다**(D3·D5 결정) — 지우기는 청소기 회차만 한다.
  'workspaceCleanupGet',
  'workspaceCleanupSettingsSet',
  'workspaceCleanupAct',
  'workspaceCleanupSweep',
  // 같은 머신의 터미널 직결(R1 PR-3, 스레드 8d233406). 러너 PTY 바이트를 서버를 거치지 않고 이 소켓으로 받고 보낸다
  // (`operator/src/localTerminal.ts`). **소켓 토큰은 허가가 아니다**(같은 uid 의 에이전트도 읽는다) — 구독은 서버가 내린
  // 열람 키, 입력·크기는 서버가 내린 writer 키로만 연다. 판정은 서버에 남는다. 같은 토큰을 가진 CLI 도 이 말을 그대로 쓴다.
  // `terminalIsLocal` 은 한 sessionId 가 이 머신 것인지만 답한다 — 세션 목록은 내주지 않는다.
  'terminalIsLocal',
  'terminalSubscribe',
  'terminalUnsubscribe',
  'terminalInput',
  'terminalResize',
  // 오퍼레이터 ↔ 서버 링크 상태(안 A). 끊긴 도중에 앱이 켜져도 첫 값을 받게 `serverLinkGet`, 카드의 [지금 다시 시도]가
  // `serverLinkRetryNow`(재접속 대기를 건너뛴다). 바뀔 때마다는 `serverLinkState` 이벤트로 온다.
  'serverLinkGet',
  'serverLinkRetryNow',
  // 붙어 있는 러너들의 announce(세션·caps)를 서버에 다시 낸다 — 읽기 전용 gate 창의 [다시 연결]. `{ resynced }`.
  'relayResync',
  // 오퍼레이터를 내린다(W2a-3). Windows 에는 SIGTERM 이 없어 앱이 이 요청으로 내린다 — 답을 먼저 쓰고 진행 중인 로그인을
  // 거둔 뒤 끝난다. 토큰으로 인증한 app role 접속만 받는다(러너 role 접속은 링크로 넘어가 이 요청에 닿지 않는다).
  'operatorShutdown',
] as const;
export type DaemonRequestType = (typeof REQUEST_TYPES)[number];

/**
 * daemon 이 자기를 밝히는 값 — `hello` 응답에 실린다.
 *
 * pid 파일(`DaemonPidRecord`)과 **같은 내용을 소켓으로도** 준다. 파일은 접속 전에 읽는
 * 것이고 이것은 접속 후에 받는 것인데, 둘이 어긋나면 그 자체가 "내가 붙은 daemon 은
 * 파일을 쓴 그 daemon 이 아니다"라는 신호다 — 잔해를 물려받은 daemon 이나 pid 재사용을
 * 앱이 이 대조로 잡는다. `launchNonce` 가 그 비교의 축이다.
 */
export interface DaemonIdentity {
  pid: number;
  startedAtMs: number;
  launchNonce: string;
  entryPath: string;
  appVersion: string;
}

/** 붙는 쪽이 자기가 무엇인지 밝히는 값. 지금은 앱만 붙는다. */
export type ClientRole = 'app';

/** 첫 메시지. **이것 전에는 아무 요청도 받지 않는다.** */
export interface HelloMessage {
  type: 'hello';
  version: number;
  token: string;
  role: ClientRole;
}

/** `hello` 에 대한 답. 거절이면 `ok: false` 와 사유만 온다. */
export type HelloResult =
  | { ok: true; daemon: DaemonIdentity }
  | { ok: false; error: DaemonError };

export interface DaemonRequest {
  id: string;
  type: DaemonRequestType;
  payload?: unknown;
}

export interface DaemonResponse {
  id: string;
  ok: boolean;
  payload?: unknown;
  error?: DaemonError;
}

export interface DaemonEventMessage {
  type: 'event';
  event: DaemonEventName;
  payload: unknown;
}

/**
 * daemon 이 먼저 말하는 것들. `runnerExit` 이 첫 번째였고 `claudeLoginOutput` 이 두 번째다.
 *
 * 로그인 출력이 **응답이 아니라 이벤트**인 이유: `claude auth login` 은 URL 을 찍고 사람이
 * 브라우저를 다녀오는 동안 기다린다 — 요청 하나에 대한 답으로 담을 수 없는 길이의 시간이다.
 */
export const EVENT_NAMES = ['runnerExit', 'claudeLoginOutput', 'codexLoginOutput', 'terminalOutput', 'terminalEnded', 'serverLinkState', 'localAccess'] as const;
export type DaemonEventName = (typeof EVENT_NAMES)[number];

/**
 * `localAccess` 이벤트의 몸 — 이 커뮤니티의 요청을 오퍼레이터의 직접 연결로 보낼 수 있는지. `up` 이 거짓이면 https 로 간다.
 * 앱(Rust)이 `127.0.0.1` 포트를 쥐고, 받은 접속 하나마다 소켓에 `role: 'local'` hello 로 붙어 바이트를 넘긴다.
 */
export interface LocalAccessEvent {
  baseUrl: string;
  up: boolean;
}

/**
 * 오퍼레이터가 서버에 붙지 못한 까닭(안 A). 오퍼레이터가 접속 오류를 이 낱말로 접어 넘기고 **원문 오류는 싣지 않는다**.
 * `dns` 주소 풀이 실패 · `offline` 네트워크 없음 · `closed` 연결이 끊김 · `refused` 서버가 받지 않음 ·
 * `tls` 보안 연결 실패 · `auth` 오퍼레이터 인증 거절 · `other` 그 밖.
 */
export const SERVER_LINK_REASONS = ['dns', 'offline', 'closed', 'refused', 'tls', 'auth', 'other'] as const;
export type ServerLinkReason = (typeof SERVER_LINK_REASONS)[number];

/** `serverLinkState` 이벤트·`serverLinkGet` 응답의 몸. 시각은 epoch ms. 붙어 있으면 `reason`·`downSinceMs` 는 null 이다. */
export interface ServerLinkState {
  state: 'up' | 'down';
  reason: ServerLinkReason | null;
  closeCode: number | null;
  host: string;
  downSinceMs: number | null;
  lastUpMs: number | null;
  /** 끊긴 뒤 실패한 접속 시도 수(붙으면 0). */
  attempts: number;
  nextRetryAtMs: number | null;
}

/**
 * 실패의 갈래. **코드가 사유이고, 메시지는 사람이 읽는 덧말이다**(`#368`).
 *
 * `line-too-long` 이 `invalid-json` 과 **따로 있는 것이 요점**이다. 상한을 넘긴 줄은
 * 파싱을 시도조차 못 하므로, 둘을 한 갈래로 뭉치면 "상대가 깨진 JSON 을 보냈다"와
 * "상대가 우리를 터뜨리려 한다(또는 폭주하고 있다)"가 같은 로그로 남는다. 앞의 것은
 * 버그 리포트이고 뒤의 것은 연결을 끊을 사건이다.
 */
export type DaemonErrorCode =
  /** 줄이 `MAX_LINE_BYTES` 를 넘었다. 파싱 이전의 사고다. */
  | 'line-too-long'
  /** 줄이 JSON 이 아니거나 우리 스키마가 아니다. */
  | 'invalid-json'
  /** `hello` 의 프로토콜 버전이 우리 것과 다르다. */
  | 'version-mismatch'
  /** 토큰이 다르다(또는 없다). */
  | 'unauthorized'
  /** `hello` 전에 다른 것을 보냈다. */
  | 'not-authenticated'
  /** 모르는 요청 종류다. */
  | 'unknown-request'
  /** 요청은 알겠는데 payload 가 계약과 다르다. */
  | 'bad-payload'
  /** 요청 대상 러너가 daemon 에 없다. */
  | 'no-such-runner'
  /**
   * 그 에이전트의 **앞 세대 러너가 아직 물러나는 중**이다(2026-09-07 후속).
   *
   * 실패가 아니라 **순서**다. 낡은 세대의 러너는 `SIGTERM` 을 드레인으로 받아 진행 중인
   * 턴을 끝내고 나간다(`agent/src/main.ts`). 그 전에 교체 러너를 띄우면 둘이 같은 inbox 를
   * 폴하고 아직 `markRead` 안 된 멘션을 둘 다 답한다 — `#430`·`#174` 가 싸운 중복이다.
   *
   * 그래서 daemon 이 "아직이다"라고 말하고, 앱은 **기다렸다 다시 부른다.** `internal` 로
   * 뭉치면 앱은 기다릴 줄 모르고 그 에이전트를 실패로 표시한다.
   */
  | 'retiring'
  /** daemon 이 그 일을 하다 실패했다. `message` 가 원문이다. */
  | 'internal';

export interface DaemonError {
  code: DaemonErrorCode;
  message: string;
}

export function daemonError(code: DaemonErrorCode, message: string): DaemonError {
  return { code, message };
}

/** 상한 초과는 예외가 아니라 **값**으로 흐른다 — 아래 `decodeLines` 주석 참조. */
export class LineTooLongError extends Error {
  readonly code = 'line-too-long' as const;
  constructor(readonly byteLength: number, readonly limit: number) {
    super(`한 줄이 상한을 넘었다: ${byteLength} > ${limit} 바이트`);
    this.name = 'LineTooLongError';
  }
}

// ---------------------------------------------------------------------------
// NDJSON 프레이밍
// ---------------------------------------------------------------------------

/**
 * 한 메시지를 한 줄로 만든다.
 *
 * **여기서도 상한을 잰다.** 보내는 쪽에서 막지 않으면 상대가 끊고, 그러면 원인이
 * "상대가 이유 없이 끊었다"로 보인다 — 실제 원인(내가 너무 큰 것을 만들었다)은 내 쪽에
 * 있는데 증거는 상대 쪽에만 남는다. 만든 자리에서 던지면 그 자리가 그대로 스택에 남는다.
 */
export function encodeLine(message: unknown, limit: number = MAX_LINE_BYTES): string {
  const json = JSON.stringify(message);
  if (json === undefined) throw new TypeError('JSON 으로 만들 수 없는 메시지다');
  const bytes = Buffer.byteLength(json, 'utf8');
  if (bytes > limit) throw new LineTooLongError(bytes, limit);
  return `${json}\n`;
}

/** 디코더가 한 청크에서 뽑아낸 결과. 성공한 줄과 실패한 줄이 **섞여서** 순서대로 온다. */
export type DecodedLine =
  | { ok: true; value: unknown }
  | { ok: false; error: DaemonError };

/**
 * 청크를 받아 완성된 줄만 내놓는 디코더.
 *
 * ## 왜 상태를 갖는가 — 부분 수신
 *
 * TCP 든 unix 소켓이든 **청크 경계와 줄 경계는 무관하다.** 한 JSON 이 세 청크로 쪼개져
 * 올 수도, 세 JSON 이 한 청크로 붙어 올 수도 있다. 청크마다 `JSON.parse` 를 시도하는
 * 디코더는 조용히 두 방향으로 다 틀린다 — 쪼개진 것은 파싱 실패로 버리고, 붙은 것은
 * 하나만 읽고 나머지를 잃는다. 그래서 이 디코더는 **개행이 나올 때까지 들고 있는다.**
 *
 * ## 왜 에러를 던지지 않고 값으로 주는가
 *
 * 한 청크에 여러 줄이 들어 있을 때, 세 번째 줄이 깨졌다고 앞의 두 줄을 잃으면 안 된다.
 * 던지면 그 청크 전체의 처리가 중단되고 이미 파싱한 것이 사라진다. 값으로 주면 호출부가
 * "앞의 둘은 처리하고, 셋째는 에러 응답을 보내고 연결을 끊는다"를 자기 정책대로 정한다.
 *
 * ## 상한을 넘겼을 때 — 그 줄은 **버린다**
 *
 * 상한을 넘긴 버퍼를 들고 있으면 상한을 둔 의미가 없다. 그래서 즉시 비우고,
 * **다음 개행까지도 버린다** — 남은 꼬리를 다음 줄의 머리로 읽으면 그 다음 줄까지
 * 깨진 것으로 오인하고, 상대가 개행 없이 계속 보내는 동안 에러가 무한히 나온다.
 * 호출부는 `line-too-long` 을 받으면 연결을 끊는 것이 정상 대응이다.
 */
export class NdjsonDecoder {
  private buffer: Buffer = Buffer.alloc(0);
  /** 상한을 넘긴 뒤 "다음 개행까지 버리는 중"인가. */
  private discarding = false;

  constructor(private readonly limit: number = MAX_LINE_BYTES) {}

  push(chunk: Buffer | string): DecodedLine[] {
    const incoming = typeof chunk === 'string' ? Buffer.from(chunk, 'utf8') : chunk;
    this.buffer = this.buffer.length === 0 ? incoming : Buffer.concat([this.buffer, incoming]);

    const out: DecodedLine[] = [];
    for (;;) {
      const nl = this.buffer.indexOf(0x0a);

      if (nl === -1) {
        if (this.discarding) {
          // 버리는 중이면 쌓아 둘 이유가 없다. 개행만 기다린다.
          this.buffer = Buffer.alloc(0);
          return out;
        }
        // 아직 줄이 안 끝났다. **여기서도 상한을 잰다** — 개행을 기다리는 동안 버퍼가
        // 자라는 것이 바로 이 상한이 막으려는 사고이므로, 줄이 완성될 때까지 기다렸다가
        // 재면 이미 늦다.
        if (this.buffer.length > this.limit) {
          out.push({ ok: false, error: this.tooLong(this.buffer.length) });
          this.buffer = Buffer.alloc(0);
          this.discarding = true;
        }
        return out;
      }

      const line = this.buffer.subarray(0, nl);
      this.buffer = this.buffer.subarray(nl + 1);

      if (this.discarding) {
        // 넘긴 줄의 꼬리를 여기서 끝낸다. 이 줄 자체는 이미 보고했다.
        this.discarding = false;
        continue;
      }
      if (line.length > this.limit) {
        out.push({ ok: false, error: this.tooLong(line.length) });
        continue;
      }
      const text = line.toString('utf8').trim();
      if (text.length === 0) continue; // 빈 줄은 하트비트로도 쓰이는 무해한 것이다.
      try {
        out.push({ ok: true, value: JSON.parse(text) });
      } catch (err) {
        out.push({
          ok: false,
          error: daemonError('invalid-json', err instanceof Error ? err.message : String(err)),
        });
      }
    }
  }

  private tooLong(byteLength: number): DaemonError {
    return daemonError(
      'line-too-long',
      `한 줄이 상한을 넘었다: ${byteLength} > ${this.limit} 바이트`,
    );
  }

  /** 지금 들고 있는 미완성 바이트 수. 회귀선이 "쌓이지 않는다"를 재는 자리다. */
  get pendingBytes(): number {
    return this.buffer.length;
  }

  /**
   * 들고 있던 미완성 바이트를 꺼내고 비운다. 연결을 **다른 디코더에 넘길 때** 쓴다 —
   * 넘기는 쪽이 이것을 버리면 같은 청크에 붙어 온 다음 줄의 머리가 사라지고, 받는 쪽은
   * 그 꼬리를 깨진 JSON 으로 읽는다(`DaemonServer` → 러너 링크 인계).
   */
  takeBuffered(): Buffer {
    const rest = this.discarding ? Buffer.alloc(0) : this.buffer;
    this.buffer = Buffer.alloc(0);
    return rest;
  }
}

// ---------------------------------------------------------------------------
// 인증
// ---------------------------------------------------------------------------

/**
 * 토큰을 **상수시간으로** 비교한다.
 *
 * ## 왜 상수시간인가
 *
 * 소켓은 0600 이고 로컬이다. 그래서 실질 위험은 낮다 — 이 비교를 뚫으려면 같은 uid 로
 * 이미 코드를 돌리고 있어야 하고, 그 지경이면 토큰 파일을 그냥 읽으면 된다.
 * **그런데도 상수시간으로 하는 이유는 공짜이기 때문이다.** `===` 는 첫 다른 바이트에서
 * 멈추므로 "몇 글자가 맞았나"가 시간에 샌다. 재접속에 제한이 없는 로컬 소켓에서 그
 * 누출은 원리적으로 토큰을 한 바이트씩 복원할 수 있게 한다. 방어를 나중에 넣는 것보다
 * 처음부터 이 함수를 통과시키는 편이 싸다.
 *
 * ## 길이가 다를 때
 *
 * `timingSafeEqual` 은 길이가 다르면 **던진다.** 그래서 길이를 먼저 봐야 하는데, 그러면
 * "길이가 맞나"는 시간에 새는 것 아닌가 — 맞다. 그리고 그것은 **받아들이는 누출**이다:
 * 토큰 길이는 우리가 고정한 상수(UUID)라 비밀이 아니고, 길이를 숨기려면 패딩이라는
 * 새 규칙이 필요한데 얻는 것이 없다.
 *
 * 중요한 것은 **길이가 같을 때 반드시 `timingSafeEqual` 로 간다**는 것이다. 그 자리를
 * `===` 로 바꾸면 "몇 바이트까지 맞았나"가 새고, 그때 이 함수는 이름만 남는다.
 * `daemonProtocol.test.ts` 의 "상수시간 비교" 회귀선이 그 변경을 잡으려고 있다.
 */
export function tokensMatch(expected: string, received: unknown): boolean {
  if (typeof received !== 'string') return false;
  const a = Buffer.from(expected, 'utf8');
  const b = Buffer.from(received, 'utf8');
  // 길이가 다르면 여기서 끝난다 — 위 주석의 "받아들이는 누출"이다.
  if (a.length !== b.length) return false;
  if (a.length === 0) return false; // 빈 토큰은 어떤 경우에도 통과시키지 않는다.
  return timingSafeEqual(a, b);
}

/** `hello` 를 검사한 결과. daemon 서버가 이 값을 보고 붙일지 끊을지 정한다. */
export type HelloCheck =
  | { ok: true; role: ClientRole }
  | { ok: false; error: DaemonError };

/**
 * `hello` 메시지를 검사한다.
 *
 * **버전을 토큰보다 먼저 본다.** 버전이 다르면 토큰이 맞아도 그 다음에 오는 말을 서로
 * 못 알아듣는다 — 인증에 성공했다고 알려 주고 나서 첫 요청에서 깨지는 것보다, 무엇이
 * 어긋났는지를 첫 답에 담는 편이 사람이 고칠 수 있다(`#368`).
 */
export function checkHello(
  message: unknown,
  expectedToken: string,
  expectedVersion: number = DAEMON_PROTOCOL_VERSION,
): HelloCheck {
  if (!isRecord(message) || message.type !== 'hello') {
    return { ok: false, error: daemonError('not-authenticated', '첫 메시지는 hello 여야 한다') };
  }
  if (typeof message.version !== 'number' || message.version !== expectedVersion) {
    return {
      ok: false,
      error: daemonError(
        'version-mismatch',
        `프로토콜 버전이 다르다: 이 daemon 은 v${expectedVersion}, 상대는 v${String(message.version)}`,
      ),
    };
  }
  if (message.role !== 'app') {
    return { ok: false, error: daemonError('bad-payload', `모르는 role 이다: ${String(message.role)}`) };
  }
  if (!tokensMatch(expectedToken, message.token)) {
    return { ok: false, error: daemonError('unauthorized', '토큰이 다르다') };
  }
  return { ok: true, role: 'app' };
}

// ---------------------------------------------------------------------------
// 요청·응답 payload
// ---------------------------------------------------------------------------

/**
 * 러너 하나의 세대 구분자.
 *
 * ## 왜 필요한가 — 늦게 온 exit 이 새 세대를 죽인다
 *
 * 같은 에이전트의 러너가 죽고 다시 뜨면, 옛 러너의 exit 통지가 **새 러너가 뜬 뒤에**
 * 도착할 수 있다. 소켓을 한 단계 더 거치는 daemon 구조에서는 그 창이 오히려 넓어진다.
 * 그때 `agentId` 만 보고 상태를 바꾸면 앱은 **살아 있는 새 러너를 죽은 것으로** 표시하고,
 * 그 표시를 믿고 또 하나를 띄운다 — 같은 에이전트에 러너가 둘이면 멘션을 나눠 집어 간다.
 *
 * `#419` 가 앱 안에서 `runTokens`(Symbol)로 같은 결함을 이미 한 번 막았다. 소켓 너머로는
 * Symbol 을 못 보내므로 **문자열 세대 구분자**로 같은 성질을 만든다: exit 이벤트에 실려
 * 오는 `incarnationId` 가 지금 아는 것과 다르면 그 통지는 **다른 세대의 사실**이므로
 * 버린다.
 */
export type IncarnationId = string;

export function newIncarnationId(): IncarnationId {
  return randomUUID();
}

export interface SpawnRunnerParams {
  agentId: string;
  /** 러너에게 넘길 환경변수. PAT 가 여기 실린다 — 로그로 흘리지 마라. */
  env: Record<string, string>;
}

export interface SpawnRunnerResult {
  agentId: string;
  pid: number;
  /** 이 spawn 이 만든 세대. 이후 이 러너의 모든 통지가 이 값을 달고 온다. */
  incarnationId: IncarnationId;
}

export interface KillRunnerParams {
  agentId: string;
  /**
   * **어느 세대를 죽이려는가.** 생략하면 "지금 것"이다.
   *
   * 실으면 daemon 이 세대가 어긋난 kill 을 거절한다 — 앱이 옛 세대를 죽이라고 보낸
   * 명령이 그 사이 새로 뜬 러너를 데려가는 것을 막는 자리다. spawn 과 kill 사이의
   * 왕복이 늦어질수록 이 창이 넓어진다.
   */
  incarnationId?: IncarnationId;
}

export interface RunnerInfo {
  agentId: string;
  pid: number;
  incarnationId: IncarnationId;
  startedAtMs: number;
  /**
   * **관측이지 판단이 아니다** — daemon 이 `kill(pid, 0)` 으로 **직접 확인한** 생사다.
   *
   * 서버는 러너가 말을 걸어올 때만 그 존재를 안다. 그래서 지금 화면은 정직하게
   * "실제로 종료했는지는 harkroom 가 알 수 없다"고 적어 둔다
   * (`AgentsSettings.tsx`, `#428`). **daemon 은 자기가 spawn 했으므로 알 수 있고**,
   * 이 필드가 그 사실이 화면까지 흐르는 통로다(`#443`).
   *
   * 이 필드를 두는 것은 daemon 에게 판단을 시키는 것이 **아니다.** daemon 은
   * "정리해야 한다"고 말하지 않는다 — "이렇게 되어 있다"만 말하고, 무엇을 할지는
   * 사람이 정한다(`#431` D5: 소유는 프로세스 수준, 판단은 사람의 몫).
   */
  alive: boolean;
  /**
   * **daemon 이** SIGTERM 을 보낸 시각. **daemon 이 안 보냈으면 `null`.**
   *
   * ## `null` 은 "아무도 종료를 요청하지 않았다"가 아니다
   *
   * 종료 요청 경로가 **둘**이고 이 필드는 그중 하나만 안다:
   *
   * | 출처 | 어디에 기록되나 | daemon 이 아는가 |
   * |---|---|---|
   * | 사람이 UI 에서 | 서버 DB 의 `stopRequestedAt`(`#428`) | **모른다** |
   * | daemon 이 시그널로 | 이 필드 | 안다 |
   *
   * 사람이 UI 로 요청해 러너가 물러나는 중이어도 daemon 입장에서는
   * `termSentAtMs: null, alive: true` 다 — **두 필드 다 daemon 자신의 행위만 기록한다.**
   * 그래서 화면에서 이런 조합이 나올 수 있고, **둘 다 사실이다**:
   *
   * ```
   * 서버 쪽 : 종료 요청함 (10:23) — 러너가 읽어 갔다
   * daemon  : alive, termSentAtMs 없음
   * ```
   *
   * 나란히 놓으면 모순처럼 읽히므로, 화면은 **어느 쪽이 요청했는지 함께 보여야 한다**(`#443`).
   *
   * ## 무엇에 쓰나
   *
   * `alive` 와 함께 보면 **"보낸 지 N초 지났는데 아직 살아 있다"** 를 사람이 읽을 수 있다.
   * daemon 이 그 N 을 보고 SIGKILL 로 승격하지는 **않는다** — 러너만이 자기 턴이 끝났는지
   * 알고, daemon 은 모르니까 기다린다(`#431`, 회수와 종료의 구분).
   *
   * **N 의 정상 범위를 화면에 절대값으로 박지 마라.** 러너는 롱폴링
   * (`AGENT_POLL_TIMEOUT_MS`, 기본 25초) 안에 갇혀 있어 그만큼은 정상인데, 그 값은
   * 환경변수라 배포마다 다르고 **daemon 은 러너의 설정값을 모른다.**
   */
  termSentAtMs: number | null;
  /**
   * 이 daemon 이 **띄운** 것이 아니라 **채택한** 것인가(`#431` 2-c).
   *
   * ## 왜 이 사실을 노출하는가
   *
   * 채택한 러너에 대해 daemon 이 아는 것이 **더 적다**. 그 차이를 숨기면 화면이 아는
   * 것보다 많이 말하게 된다:
   *
   * | | 띄운 러너 | 채택한 러너 |
   * |---|---|---|
   * | 종료 코드 | 안다(`child.on('exit')`) | **모른다** — 내 자식이 아니라 wait 할 수 없다 |
   * | 종료를 아는 시점 | 즉시(`SIGCHLD`) | **폴링 주기만큼 늦다** |
   * | `termSentAtMs` | 내가 보낸 것 전부 | **앞선 daemon 이 보낸 것은 모른다** |
   *
   * 그래서 `runnerExit` 이벤트의 `code` 가 채택한 러너에서는 언제나 `null` 이다.
   * 이 필드가 없으면 화면은 그 `null` 을 "시그널로 죽었다"로 읽는다 — 그것이 지금
   * `code: null` 의 뜻이기 때문이다(`RunnerExitEvent` 주석).
   *
   * **판단이 아니라 관측이다.** daemon 은 "채택한 러너를 더 믿지 마라"고 말하지 않는다.
   * 무엇을 아는지와 무엇을 모르는지를 말할 뿐이고, 화면 문구는 `#443` 의 몫이다.
   */
  adopted: boolean;
  /** 이 러너를 띄운 구현(B4-5c, `"node"`·`"rust"`). 옛 오퍼레이터·채택한 러너는 싣지 않는다. */
  runnerImpl?: 'node' | 'rust';
  /** 에이전트가 `rust` 를 청했는데 node 로 떨어뜨린 이유(`rust_needs_account_pool`·`rust_needs_provider_lane`·`rust_runner_missing`). */
  runnerFallback?: string;
}

export interface ListRunnersResult {
  runners: RunnerInfo[];
}

/**
 * `adoptRunner` 의 답 — **얼마나 채택했고 무엇을 왜 안 했는가.**
 *
 * `rejected` 를 개수가 아니라 **사유 문장 목록**으로 주는 이유(`#368`): "3개 중 1개
 * 채택"만으로는 나머지 둘이 정상적으로 끝난 러너인지, pid 가 재사용됐는지, 확인 자체를
 * 못 했는지 알 수 없다. 그 셋은 사람이 할 일이 서로 다르다 — 앞의 것은 아무것도 안 해도
 * 되고, 가운데는 넘어가도 되지만 잦으면 신호이며, 마지막은 이 기계에서 `ps` 가 막혔다는
 * 뜻이라 조사가 필요하다.
 */
export interface AdoptRunnerResult {
  adopted: RunnerInfo[];
  /** 채택하지 않은 것들의 사유. 사람이 읽는 문장이다 — 코드가 파싱할 것이 아니다. */
  rejected: string[];
}

/**
 * 계정 풀 연산의 파라미터. **경로도 프로그램도 없다** — 이름과 코드와 id 뿐이고, 그것이
 * 이 표면이 좁다는 말의 실체다. 데몬이 이름 문법(`^[a-z0-9-]{1,32}$`)을 **다시** 잰다:
 * 이 이름은 경로 세그먼트가 되고 데몬은 웹뷰를 신뢰하는 자리가 아니다.
 */
export interface ClaudeAccountRef {
  pool: string;
  account: string;
}

export interface ClaudePoolRef {
  pool: string;
}

export interface ClaudeAccountMoveParams {
  account: string;
  toPool: string;
}

export interface ClaudeLoginSubmitParams {
  loginId: string;
  code: string;
}

export interface ClaudeLoginRef {
  loginId: string;
}

export interface ClaudeLoginStartResult {
  loginId: string;
}

/** `operatorAgentsList` 의 답. `registered` 는 그 커뮤니티의 토큰이 이 머신에 있는가다. */
export interface OperatorAgentsListResult {
  /**
   * `operatorId` 는 **이 머신의** 오퍼레이터 id 다 — 앱이 `GET /operators` 의 목록에서
   * 자기 기기를 고르는 유일한 근거(등록 때 적히고, 붙을 때 `/operators/self` 로 맞춘다).
   * 아직 모르면 null: 한 번도 붙지 못한 옛 설정이다.
   */
  communities: { baseUrl: string; registered: boolean; operatorId: string | null; agents: Record<string, OperatorLocalAgent> }[];
  /**
   * API 키 연결 에이전트의 마지막 키 받기 결과(에이전트 id → 상태, `providerLane.ts::ProviderLaneStatus`). 오퍼레이터 메모리에만
   * 있어 재기동하면 비어 있다. 옛 오퍼레이터는 싣지 않는다.
   */
  laneStatus?: Record<string, ProviderLaneStatus>;
  /**
   * 에이전트별 「적용 대기」(C1) — 지금 러너의 API 키 연결 모드가 설정과 달라 오퍼레이터가 새 턴을 막고 있다(러너가 도는 턴을 끝내고
   * 다시 뜨기 전). 오퍼레이터 턴 자리 문과 **같은 판정**이다 — 앱은 이 값만 쓴다. 이 머신에 배정된 에이전트만 실린다. 옛 오퍼레이터는 싣지 않는다.
   */
  lanePending?: Record<string, boolean>;
}
export interface OperatorLocalAgent {
  workingDir?: string;
  claudePool?: string;
  /** 전용 제공사 경로(`providerLane.ts`). `operatorAgentSet` 은 이 칸을 건드리지 않는다 — `operatorAgentProviderLaneSet` 만 쓴다. */
  providerLane?: ProviderLaneConfig;
}

/** `operatorAgentProviderLaneSet` — `lane: null` 이면 뺀다. */
export function readOperatorAgentProviderLanePayload(payload: unknown): { baseUrl: string; agentId: string; lane: ProviderLaneConfig | null } | DaemonError {
  const p = payload as { baseUrl?: unknown; agentId?: unknown; lane?: unknown } | null;
  if (!p || typeof p.baseUrl !== 'string' || !p.baseUrl || typeof p.agentId !== 'string' || !p.agentId) {
    return daemonError('bad-payload', 'operatorAgentProviderLaneSet 에는 baseUrl·agentId 가 필요하다');
  }
  if (p.lane === null) return { baseUrl: p.baseUrl, agentId: p.agentId, lane: null };
  const lane = readProviderLaneConfig(p.lane);
  if (!lane) return daemonError('bad-payload', 'lane 은 { baseUrl: https URL, secretName: 비밀 이름 } 이어야 한다');
  return { baseUrl: p.baseUrl, agentId: p.agentId, lane };
}

export function readOperatorAgentSetPayload(payload: unknown): { baseUrl: string; agentId: string; config: OperatorLocalAgent } | DaemonError {
  const p = payload as { baseUrl?: unknown; agentId?: unknown; config?: unknown } | null;
  if (!p || typeof p.baseUrl !== 'string' || !p.baseUrl || typeof p.agentId !== 'string' || !p.agentId) {
    return daemonError('bad-payload', 'operatorAgentSet 에는 baseUrl·agentId 가 필요하다');
  }
  const c = (p.config ?? {}) as { workingDir?: unknown; claudePool?: unknown };
  if (typeof c !== 'object' || c === null) return daemonError('bad-payload', 'config 는 객체여야 한다');
  const config: OperatorLocalAgent = {};
  if (c.workingDir !== undefined) {
    if (typeof c.workingDir !== 'string') return daemonError('bad-payload', 'workingDir 는 문자열이어야 한다');
    if (c.workingDir.trim()) config.workingDir = c.workingDir.trim();
  }
  if (c.claudePool !== undefined) {
    if (typeof c.claudePool !== 'string') return daemonError('bad-payload', 'claudePool 은 문자열이어야 한다');
    if (c.claudePool.trim()) config.claudePool = c.claudePool.trim();
  }
  return { baseUrl: p.baseUrl, agentId: p.agentId, config };
}

/** 이 머신의 MCP 정의 — claude `mcpServers` 한 항목과 같은 모양. `oauth` 는 claude 가 그대로 읽는다. */
export interface OperatorMcpRemoteDefinition { type: 'http' | 'sse'; url: string; headers?: Record<string, string>; oauth?: { clientId?: string; callbackPort?: number } }
export interface OperatorMcpStdioDefinition { type?: 'stdio'; command: string; args?: string[]; env?: Record<string, string> }
export type OperatorMcpDefinition = OperatorMcpStdioDefinition | OperatorMcpRemoteDefinition;

/**
 * `operatorMcpList` 의 한 줄. `source` 는 정의가 어디서 왔나 — `operator` 는 앱이 고칠 수 있는
 * 표, `claude` 는 `~/.claude.json` 에서 읽기만 한 것. env·headers 는 **키만** 싣는다.
 */
export interface OperatorMcpEntry {
  name: string;
  source: 'operator' | 'claude';
  transport: 'stdio' | 'http' | 'sse';
  /** stdio 면 명령, http/sse 면 url. */
  target: string;
  args: string[];
  envKeys: string[];
  headerKeys: string[];
  oauth: boolean;
  /** 정의의 `oauth.clientId`(공개 값). 없으면 동적 등록·공용 클라이언트. */
  oauthClientId?: string;
  /** 정의의 `oauth.callbackPort`(공개 값) — 앱이 편집할 때 손으로 넣은 포트를 지킨다(MCP 설정 v2 PR3). */
  oauthCallbackPort?: number;
  /** 오퍼레이터가 든 OAuth 토큰의 상태(원격 정의만). 없으면 옛 오퍼레이터 — 모른다. */
  auth?: OperatorMcpAuthState;
}

/**
 * 원격 MCP OAuth 의 상태. `none` 은 오퍼레이터가 토큰을 안 들고 있다는 뜻이다 — 그 서버가 인증을
 * 요구하는지는 서버에 물어야 안다(정의에 `oauth` 가 있으면 요구한다).
 */
export type OperatorMcpAuthState =
  | { state: 'none' }
  | { state: 'pending' }
  /** `at` 은 지금 토큰을 받은 때(ms, 인증·refresh). 옛 오퍼레이터는 싣지 않는다. */
  | { state: 'ok'; expiresAt?: number; at?: number }
  | { state: 'expired' }
  /**
   * MCP 서버가 토큰을 거절했고 즉시 refresh 한 것도 거절됐다(2026-10-01). `at` 은 그때(ms),
   * `agentId` 는 그 거절을 본 에이전트. 사람이 다시 인증해야 한다.
   */
  | { state: 'rejected'; at: number; agentId?: string }
  | { state: 'error'; reason: string };
/** `operatorKeyModelsFetch` 의 답. `failed` 는 `crates/harkroom-proto/src/exec_key_models.rs` 의 `FAIL_CODES` 중 하나다. */
export type OperatorKeyModelsResult =
  | { models: string[] }
  | { failed: 'unauthorized' | 'no_route' | 'timeout' | 'too_large' | 'redirect' | 'bad_shape' | 'unreachable' };
export interface OperatorMcpAuthStartResult { authUrl: string }

export function readOperatorMcpAuthPayload(payload: unknown, method: string): { name: string } | DaemonError {
  const p = payload as { name?: unknown } | null;
  const name = readMcpName(p?.name, method);
  return typeof name === 'string' ? { name } : name;
}
export interface OperatorMcpListResult { servers: OperatorMcpEntry[] }

/** 이름 문법은 서버 레지스트리(`mcp_server.name`)와 같다. harkroom·avcs 는 오퍼레이터가 늘 넣는 자리다. */
export const MCP_NAME_PATTERN = /^[a-z0-9-]{1,32}$/;
export const RESERVED_MCP_SERVER_NAMES = ['harkroom', 'avcs'] as const;

const isStringRecord = (v: unknown): v is Record<string, string> =>
  typeof v === 'object' && v !== null && !Array.isArray(v) && Object.values(v).every((x) => typeof x === 'string');

function readMcpName(v: unknown, method: string): string | DaemonError {
  if (typeof v !== 'string' || !MCP_NAME_PATTERN.test(v)) return daemonError('bad-payload', `${method} 의 name 은 [a-z0-9-] 1~32자다`);
  if ((RESERVED_MCP_SERVER_NAMES as readonly string[]).includes(v)) return daemonError('bad-payload', `${v} 는 오퍼레이터가 늘 넣는 이름이다 — 정의를 덮을 수 없다`);
  return v;
}

export function readOperatorMcpSetPayload(payload: unknown): { name: string; definition: OperatorMcpRemoteDefinition } | DaemonError {
  const p = payload as { name?: unknown; definition?: unknown } | null;
  if (!p) return daemonError('bad-payload', 'operatorMcpSet 에는 name·definition 이 필요하다');
  const name = readMcpName(p.name, 'operatorMcpSet');
  if (typeof name !== 'string') return name;
  const d = p.definition as Record<string, unknown> | null | undefined;
  if (!d || typeof d !== 'object' || Array.isArray(d)) return daemonError('bad-payload', 'definition 은 객체여야 한다');
  if (d.type === 'http' || d.type === 'sse') {
    if (typeof d.url !== 'string' || !/^https?:\/\//.test(d.url.trim())) return daemonError('bad-payload', 'http/sse 정의에는 http(s) url 이 필요하다');
    if (d.headers !== undefined && !isStringRecord(d.headers)) return daemonError('bad-payload', 'headers 는 문자열 표여야 한다');
    const def: OperatorMcpRemoteDefinition = { type: d.type, url: d.url.trim() };
    if (d.headers && Object.keys(d.headers).length) def.headers = d.headers as Record<string, string>;
    if (d.oauth !== undefined) {
      const o = d.oauth as { clientId?: unknown; callbackPort?: unknown; clientSecret?: unknown } | null;
      if (!o || typeof o !== 'object') return daemonError('bad-payload', 'oauth 는 객체여야 한다');
      if (o.clientId !== undefined && typeof o.clientId !== 'string') return daemonError('bad-payload', 'oauth.clientId 는 문자열이어야 한다');
      if (o.callbackPort !== undefined && !(Number.isInteger(o.callbackPort) && (o.callbackPort as number) > 0 && (o.callbackPort as number) < 65536)) {
        return daemonError('bad-payload', 'oauth.callbackPort 는 1~65535 정수여야 한다');
      }
      // client secret 은 받지 않는다 — 정의 파일·러너 설정에 실리는 값이라 비밀을 둘 자리가 아니다.
      // 전용 Slack 앱은 PKCE 공개 클라이언트로 쓴다(2026-10-21).
      if (o.clientSecret !== undefined) return daemonError('bad-payload', 'oauth.clientSecret 은 받지 않는다 — PKCE 공개 클라이언트의 clientId 만 넣는다');
      const clientId = typeof o.clientId === 'string' ? o.clientId.trim() : '';
      def.oauth = { ...(clientId ? { clientId } : {}), ...(o.callbackPort ? { callbackPort: o.callbackPort as number } : {}) };
    }
    return { name, definition: def };
  }
  // 이 요청으로는 stdio 를 받지 않는다(#431). 그 command 는 에이전트 턴이 그대로 실행한다 — 웹뷰가 바로 채우게 두면
  // "웹뷰는 프로그램·인자를 고르지 못한다"는 경계에 옆문이 난다. stdio 는 `operatorMcpSetStdio` 로만 들어오고, 앱에서
  // 그 요청은 Rust 가 OS 확인창에서 사람의 허락을 받은 뒤에만 나간다(`mcp_stdio_confirm.rs`).
  return daemonError('bad-payload', 'operatorMcpSet 은 http·sse 정의만 받는다 — stdio 는 operatorMcpSetStdio 로 넣는다');
}

/** `keepEnv` 는 값을 다시 넣지 않고 지금 값을 둘 env 이름들이다 — 목록이 값을 돌려주지 않으므로 편집에 필요하다. */
export function readOperatorMcpSetStdioPayload(payload: unknown): { name: string; definition: OperatorMcpStdioDefinition; keepEnv: string[] } | DaemonError {
  const p = payload as { name?: unknown; command?: unknown; args?: unknown; env?: unknown; keepEnv?: unknown } | null;
  if (!p) return daemonError('bad-payload', 'operatorMcpSetStdio 에는 name·command 가 필요하다');
  const name = readMcpName(p.name, 'operatorMcpSetStdio');
  if (typeof name !== 'string') return name;
  if (typeof p.command !== 'string') return daemonError('bad-payload', 'command 는 문자열이어야 한다');
  const args = p.args ?? [];
  if (!Array.isArray(args) || !args.every((a) => typeof a === 'string')) return daemonError('bad-payload', 'args 는 문자열 배열이어야 한다');
  const problem = checkMcpStdioCommand(p.command, args as string[]);
  if (problem) return daemonError('bad-payload', `명령·인자를 받을 수 없다: ${problem}`);
  const env = p.env ?? {};
  if (!isStringRecord(env)) return daemonError('bad-payload', 'env 는 문자열 표여야 한다');
  const keepEnv = p.keepEnv ?? [];
  if (!Array.isArray(keepEnv) || !keepEnv.every((k) => typeof k === 'string')) return daemonError('bad-payload', 'keepEnv 는 문자열 배열이어야 한다');
  if (Object.keys(env).length + keepEnv.length > MCP_STDIO_LIMITS.envs) return daemonError('bad-payload', `env 는 ${MCP_STDIO_LIMITS.envs}개까지다`);
  for (const [key, value] of Object.entries(env)) {
    const bad = checkMcpEnvKey(key);
    if (bad) return daemonError('bad-payload', `env ${key} 를 받을 수 없다: ${bad}`);
    if (value.length > MCP_STDIO_LIMITS.envValue || value.includes('\0')) return daemonError('bad-payload', `env ${key} 의 값을 받을 수 없다`);
  }
  // 그대로 둘 이름은 사람이 전에 적은 값이라 코드 적재 변수도 막지 않는다 — 있는 이름인지는 포트가 파일에서 잰다.
  for (const key of keepEnv as string[]) if (checkMcpEnvKey(key) === 'env-key' || key in env) return daemonError('bad-payload', `keepEnv ${key} 를 받을 수 없다`);
  const definition: OperatorMcpStdioDefinition = { type: 'stdio', command: p.command };
  if ((args as string[]).length) definition.args = [...(args as string[])];
  if (Object.keys(env).length) definition.env = { ...env };
  return { name, definition, keepEnv: [...(keepEnv as string[])] };
}

export function readOperatorMcpRemovePayload(payload: unknown): { name: string } | DaemonError {
  const p = payload as { name?: unknown } | null;
  const name = readMcpName(p?.name, 'operatorMcpRemove');
  return typeof name === 'string' ? { name } : name;
}

/** gh 에 로그인된 계정 하나 — `gh auth status --json hosts` 의 github.com 항목에서 이름과 활성 여부만 옮긴다. */
export interface OperatorGhAccount { login: string; active: boolean }

/**
 * 머지 래퍼의 gh 계정 상태(`operatorMergeGet`·`operatorMergeSet` 의 답).
 * - `ghUser`: `operator.json` 의 `merge.ghUser`. 없으면 null — 그때 래퍼는 머지하지 않는다(`no_gh_user`).
 * - `accounts`: 이 머신의 gh 로그인 목록. gh 가 없거나 답이 깨졌으면 null 이고 `accountsError` 에 까닭.
 * - `host`: 이 값이 어느 기기의 것인지(security C8) — 화면이 함께 보인다.
 */
export interface OperatorMergeState {
  ghUser: string | null;
  /**
   * 머지 권한 줄마다 고른 계정 — 키는 `owner/name`·`owner/*`(소문자). null 이면 아직 옮기기 전이다(그때만 `ghUser` 가
   * 쓰인다). 옮긴 뒤로는 줄에 계정이 없으면 그 줄로는 머지하지 않는다(`no_gh_user`).
   */
  byScope: Record<string, string> | null;
  accounts: OperatorGhAccount[] | null;
  accountsError?: string;
  host: string;
}

/** GitHub 로그인 이름 모양 — `turnMerge.ts` 의 `tokenFor` 가 받는 것과 같다. */
export const GH_LOGIN_RE = /^[A-Za-z0-9-]{1,39}$/;

/** 머지 권한 줄의 범위 — `owner/name` 또는 조직 전체 `owner/*`. 서버 grant scope 에서 `repo:` 를 뗀 모양이다. */
// 저장소 칸이 `.`·`..` 이면 gh API 경로(`repos/<owner>/<name>/…`)가 위로 올라간다 — GitHub 도 그 이름을 받지 않는다(s21d).
export const MERGE_SCOPE_RE = /^[a-z0-9][a-z0-9._-]{0,99}\/(?:\*|(?!\.{1,2}$)[a-z0-9._-]{1,100})$/;

export type OperatorMergeSetPayload =
  /** 옛 기기 기본값(`merge.ghUser`). 옮긴 뒤에는 쓰이지 않는다. */
  | { ghUser: string | null }
  /** 줄 하나의 계정. `ghUser: null` 은 그 줄의 지정을 지운다. */
  | { scope: string; ghUser: string | null }
  /** 옛 `merge.ghUser` 를 이 줄들에 한 번 복사하고 지운다(이미 고른 줄은 그대로). 이미 옮겼으면 아무것도 안 한다. */
  | { migrate: string[] };

/** 닿음 확인 결과 — `ok` 쓸 수 있음 · `no` 닿지 않음(404·쓰기 권한 없음) · `unknown` 확인 못 함(read:org 부족·네트워크 등). */
export type OperatorMergeReach = 'ok' | 'no' | 'unknown';

/** `operatorMergeCheck` 의 답 — 범위마다, 이 기기 gh 에 로그인된 계정마다. `checkedAt` 은 그 값을 잰 시각(10분 캐시). */
export interface OperatorMergeCheckResult {
  reach: Record<string, Record<string, { status: OperatorMergeReach; checkedAt: string }>>;
}

/** 범위 목록만 받는다(200개까지). 어느 계정으로 잴지는 오퍼레이터가 그 순간의 `gh auth status` 로 정한다. */
export function readOperatorMergeCheckPayload(payload: unknown): { scopes: string[] } | DaemonError {
  const p = payload as { scopes?: unknown } | null;
  if (!p || typeof p !== 'object' || !Array.isArray(p.scopes) || p.scopes.length > 200) {
    return daemonError('bad-payload', 'operatorMergeCheck 에는 scopes 배열이 필요하다(200개까지)');
  }
  const scopes: string[] = [];
  for (const v of p.scopes) {
    const s = readMergeScope(v);
    if (!s) return daemonError('bad-payload', 'scopes 의 항목은 owner/name 이나 owner/* 여야 한다');
    if (!scopes.includes(s)) scopes.push(s);
  }
  return { scopes };
}

function readMergeScope(v: unknown): string | null {
  if (typeof v !== 'string') return null;
  const s = v.toLowerCase();
  return MERGE_SCOPE_RE.test(s) ? s : null;
}

/** `ghUser: null` 은 지우기다. 목록에 있는지는 오퍼레이터가 그 순간의 gh 로 다시 잰다. */
export function readOperatorMergeSetPayload(payload: unknown): OperatorMergeSetPayload | DaemonError {
  const p = payload as { ghUser?: unknown; scope?: unknown; migrate?: unknown } | null;
  if (!p || typeof p !== 'object') return daemonError('bad-payload', 'operatorMergeSet 에는 ghUser 나 migrate 가 필요하다');
  if ('migrate' in p) {
    if (!Array.isArray(p.migrate) || p.migrate.length > 200) return daemonError('bad-payload', 'migrate 는 범위 배열이어야 한다(200개까지)');
    const scopes: string[] = [];
    for (const v of p.migrate) {
      const s = readMergeScope(v);
      if (!s) return daemonError('bad-payload', 'migrate 의 항목은 owner/name 이나 owner/* 여야 한다');
      if (!scopes.includes(s)) scopes.push(s);
    }
    return { migrate: scopes };
  }
  if (!('ghUser' in p)) return daemonError('bad-payload', 'operatorMergeSet 에는 ghUser 가 필요하다(지우려면 null)');
  let ghUser: string | null = null;
  if (p.ghUser !== null) {
    if (typeof p.ghUser !== 'string' || !GH_LOGIN_RE.test(p.ghUser)) return daemonError('bad-payload', 'ghUser 는 GitHub 로그인 이름이어야 한다');
    ghUser = p.ghUser;
  }
  if (p.scope === undefined) return { ghUser };
  const scope = readMergeScope(p.scope);
  if (!scope) return daemonError('bad-payload', 'scope 는 owner/name 이나 owner/* 여야 한다');
  return { scope, ghUser };
}

/** `workspaceCleanupSettingsSet` — 둘 다 선택이다. graceDays 는 1~30 으로 자른다. */
export function readWorkspaceCleanupSettingsPayload(payload: unknown): { enabled?: boolean; graceDays?: number } | DaemonError {
  const p = payload as { enabled?: unknown; graceDays?: unknown } | null;
  if (!p || typeof p !== 'object') return daemonError('bad-payload', 'workspaceCleanupSettingsSet 에는 enabled 나 graceDays 가 필요하다');
  const out: { enabled?: boolean; graceDays?: number } = {};
  if (p.enabled !== undefined) {
    if (typeof p.enabled !== 'boolean') return daemonError('bad-payload', 'enabled 는 boolean 이어야 한다');
    out.enabled = p.enabled;
  }
  if (p.graceDays !== undefined) {
    if (typeof p.graceDays !== 'number' || !Number.isInteger(p.graceDays)) return daemonError('bad-payload', 'graceDays 는 정수여야 한다');
    out.graceDays = p.graceDays;
  }
  if (out.enabled === undefined && out.graceDays === undefined) return daemonError('bad-payload', 'enabled 나 graceDays 가 필요하다');
  return out;
}

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * `workspaceCleanupAct` — 항목은 원장의 경로로 가리키고(원장에 없는 경로는 오퍼레이터가 거절한다), `by` 는 누른 사람의
 * 계정 id 다(화면의 「누가 보존」). 이름이 아니라 id 다 — 이름은 바뀐다.
 */
/** 사람의 손: 보존·되돌리기·삭제 예정에 넣기·「지금 정리」(삭제 예정인 것을 기한 전에 — 지우기 직전 검사는 그대로). */
export type WorkspaceCleanupAction = 'keep' | 'unkeep' | 'list' | 'deleteNow';

export function readWorkspaceCleanupActPayload(payload: unknown): { path: string; action: WorkspaceCleanupAction; by: string } | DaemonError {
  const p = payload as { path?: unknown; action?: unknown; by?: unknown } | null;
  if (!p || typeof p.path !== 'string' || !p.path.startsWith('/')) return daemonError('bad-payload', 'path 는 원장의 절대 경로여야 한다');
  if (p.action !== 'keep' && p.action !== 'unkeep' && p.action !== 'list' && p.action !== 'deleteNow') return daemonError('bad-payload', 'action 은 keep·unkeep·list·deleteNow 중 하나다');
  if (typeof p.by !== 'string' || !UUID_RE.test(p.by)) return daemonError('bad-payload', 'by 는 계정 id 여야 한다');
  return { path: p.path, action: p.action, by: p.by };
}

export interface OperatorRegisterResult {
  operatorId: string; name: string; baseUrl: string;
  /**
   * 다시 등록했을 때 서버가 옛 등록을 폐기했나. `null`·없음 = 폐기하지 않았다 — 옛 등록이 없었거나,
   * 서버가 `replaces` 를 모르는 옛 서버다. 그때 화면은 "목록에서 직접 지워라"로 물러난다.
   */
  replaced?: { operatorId: string; movedAssignments: number } | null;
}

export function readOperatorRegisterPayload(payload: unknown): { baseUrl: string; code: string; name?: string } | DaemonError {
  const p = payload as { baseUrl?: unknown; code?: unknown; name?: unknown } | null;
  if (!p || typeof p.baseUrl !== 'string' || !p.baseUrl || typeof p.code !== 'string' || !p.code) {
    return daemonError('bad-payload', 'operatorRegister 에는 baseUrl·code 가 필요하다');
  }
  if (p.name !== undefined && p.name !== null && typeof p.name !== 'string') return daemonError('bad-payload', 'name 은 문자열이어야 한다');
  return { baseUrl: p.baseUrl, code: p.code, ...(typeof p.name === 'string' && p.name.trim() ? { name: p.name.trim() } : {}) };
}

export function readOperatorAgentRemovePayload(payload: unknown): { baseUrl: string; agentId: string } | DaemonError {
  const p = payload as { baseUrl?: unknown; agentId?: unknown } | null;
  if (!p || typeof p.baseUrl !== 'string' || !p.baseUrl || typeof p.agentId !== 'string' || !p.agentId) {
    return daemonError('bad-payload', 'operatorAgentRemove 에는 baseUrl·agentId 가 필요하다');
  }
  return { baseUrl: p.baseUrl, agentId: p.agentId };
}

export interface PingResult {
  /** daemon 의 지금 시각. 앱이 시계 차이를 눈으로 볼 수 있게 그대로 준다. */
  nowMs: number;
}

/** 러너가 끝났다. **`incarnationId` 가 이 이벤트의 핵심 필드다** — 위 주석 참조. */
export interface RunnerExitEvent {
  agentId: string;
  incarnationId: IncarnationId;
  /** `null` 이면 시그널로 죽은 것이다(`RunnerProcess.onExit` 의 계약과 같다). */
  code: number | null;
  signal: string | null;
  /**
   * 러너 로그의 **마지막 몇 줄, 그대로**(`#473`). 실을 것이 없으면 빈 배열.
   *
   * ## 왜 종료 코드만으로는 부족한가
   *
   * 종료 코드 78(`EX_CONFIG`)을 **두 사유가 공유한다**:
   *
   * | 사유 | 사람이 할 일 |
   * |---|---|
   * | 자격증명 거부(`#250`) | PAT 를 재발급한다 |
   * | 하네스 실행 파일 부재(`#340`) | `claude`/`codex` 를 설치하고 `PATH` 를 고친다 |
   *
   * 러너는 그 둘을 로그의 마지막 줄로 가른다 — `packages/agent/src/exit.ts` 의
   * `CREDENTIAL_REJECTED_LINE` 과 `EXECUTABLE_NOT_FOUND_LINE` 이고, 그 주석이
   * *"종료 코드(78)가 같으므로 그 줄이 유일한 구분자다"* 라고 적어 뒀다.
   *
   * 그 줄이 앱에 닿는 경로가 없었다. 러너의 stderr 가 버려졌고(`#434`), 앱은 78 을 전부
   * "PAT 가 폐기됐다"로 단정했다 — 하네스가 없는 사람이 재발급을 눌러도 안 고쳐진다
   * (`#473`). 이 필드가 그 구분자를 앱까지 나른다.
   *
   * ## 이것이 "daemon 이 해석한다"가 아닌 이유 (`#431` 의 경계)
   *
   * daemon 은 이 줄들을 **읽지 않는다.** 위 두 상수는 daemon 패키지에 등장하지 않는다.
   * 파일의 꼬리를 그대로 옮길 뿐이고, 그것은 `listRunners` 가 `alive` 를 그대로 주는
   * 것과 같은 성질의 관측이다 — *daemon 은 판단하지 않는다, 관측을 노출한다.*
   *
   * 판정은 받는 쪽(앱의 `runnerLauncher.ts::handleExit`)이 한다. 그 자리가 옳은 이유:
   * 판정의 결과가 **화면 문구**이고, 그것은 daemon 이 아는 것이 아니다. daemon 이
   * `reason: 'harness-missing'` 같은 값을 지어 보내면 러너의 문구가 바뀔 때 daemon 을
   * 고쳐야 하는데, daemon 과 러너의 배포 주기가 같다는 보장이 없다 — 그 순간 앱은
   * daemon 이 지어낸 낡은 판정을 믿는다.
   *
   * ## 왜 줄 수에 상한이 있는가
   *
   * 이 이벤트도 NDJSON 한 줄이고 `MAX_LINE_BYTES`(1MiB)를 넘으면 `encodeLine` 이
   * 던진다 — 즉 **꼬리가 너무 크면 exit 통지 자체가 사라진다.** 로그를 보이려다 종료
   * 통지를 잃는 것이 가장 나쁘므로, daemon 쪽에서 줄 수(`RUNNER_EXIT_TAIL_LINES`)와
   * 읽는 바이트(`RUNNER_TAIL_READ_BYTES`) 양쪽에 상한을 둔다.
   */
  tailLines: string[];
}

/**
 * 이 exit 통지를 받아들일 것인가.
 *
 * `known` 은 앱이 지금 그 에이전트에 대해 아는 세대다. `null` 이면 아는 러너가 없다는
 * 뜻이고, 그때도 **거절한다** — 이미 정리된 러너의 늦은 통지가 상태를 되살리면 안 된다.
 *
 * 이 판정이 한 줄짜리인 것은 맞다. 그래도 함수로 두는 이유는 **호출부마다 다시 쓰이면
 * 한 곳에서 `!==` 가 `==` 로 뒤집혀도 아무도 모르기 때문**이다. 회귀선을 걸 자리도
 * 여기 하나여야 한다.
 */
export function acceptRunnerExit(known: IncarnationId | null, event: RunnerExitEvent): boolean {
  if (known === null) return false;
  return known === event.incarnationId;
}

// ---------------------------------------------------------------------------
// 메시지 판별
// ---------------------------------------------------------------------------

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** 디코드된 값이 요청인가. daemon 서버가 쓴다. */
export function parseRequest(value: unknown): DaemonRequest | DaemonError {
  if (!isRecord(value)) return daemonError('invalid-json', '객체가 아니다');
  if (typeof value.id !== 'string' || value.id.length === 0) {
    return daemonError('bad-payload', 'id 가 없다');
  }
  if (typeof value.type !== 'string') return daemonError('bad-payload', 'type 이 없다');
  if (!(REQUEST_TYPES as readonly string[]).includes(value.type)) {
    // **`shutdownIfIdle` 은 2-d 다.** 지금 오면 모르는 요청이 맞다.
    // (`adoptRunner` 는 2-c 에서 `REQUEST_TYPES` 에 올라갔다.)
    return daemonError('unknown-request', `모르는 요청이다: ${value.type}`);
  }
  return { id: value.id, type: value.type as DaemonRequestType, payload: value.payload };
}

/** 디코드된 값이 이벤트인가. 앱 클라이언트가 쓴다. */
export function parseEvent(value: unknown): DaemonEventMessage | null {
  if (!isRecord(value) || value.type !== 'event') return null;
  if (typeof value.event !== 'string') return null;
  if (!(EVENT_NAMES as readonly string[]).includes(value.event)) return null;
  return { type: 'event', event: value.event as DaemonEventName, payload: value.payload };
}

/** 디코드된 값이 응답인가. 앱 클라이언트가 쓴다. */
export function parseResponse(value: unknown): DaemonResponse | null {
  if (!isRecord(value) || typeof value.id !== 'string' || typeof value.ok !== 'boolean') {
    return null;
  }
  return {
    id: value.id,
    ok: value.ok,
    payload: value.payload,
    error: isRecord(value.error) && typeof value.error.code === 'string'
      ? { code: value.error.code as DaemonErrorCode, message: String(value.error.message ?? '') }
      : undefined,
  };
}

export function makeResponse(id: string, payload: unknown): DaemonResponse {
  return { id, ok: true, payload };
}

export function makeErrorResponse(id: string, error: DaemonError): DaemonResponse {
  return { id, ok: false, error };
}

export function makeEvent(event: DaemonEventName, payload: unknown): DaemonEventMessage {
  return { type: 'event', event, payload };
}

// ── codex 계정(2026-09-28) ───────────────────────────────────────────────────────
//
// **비밀값이 없다.** 정체는 `auth.json` 의 id_token 페이로드에서 읽은 이메일·플랜뿐이고,
// 토큰 자체는 데몬 밖으로 나가지 않는다(`operator/src/codexAccounts.ts` 머리 주석).

export interface CodexAuthStatus {
  loggedIn: boolean;
  /** `chatgpt` = OAuth 로그인, `apikey` = `OPENAI_API_KEY`. */
  authMode?: 'chatgpt' | 'apikey';
  email?: string;
  plan?: string;
  /** `auth.json` 의 mtime — 마지막 로그인·토큰 갱신 시각. */
  signedInAtMs?: number;
}

export interface CodexLoginEvent {
  loginId: string;
  url?: string;
  done?: boolean;
  status?: CodexAuthStatus;
  error?: string;
  /** 실패로 끝났을 때 하네스의 종료 코드(신호로 죽었으면 null). 옛 오퍼레이터는 싣지 않는다 — 그때는 `error` 를 그대로 보인다. */
  exitCode?: number | null;
}

// ── 공급자 API 사용률(2026-09-28) ────────────────────────────────────────────────

/** 한도 창 하나. `usedPercent` 는 0–100, `resetsAtMs` 는 그 창이 풀리는 시각(모르면 `null`). */
export interface ProviderUsageWindow {
  usedPercent: number;
  resetsAtMs: number | null;
  windowMinutes?: number;
}

export interface ProviderAccountUsage {
  /** claude 는 계정 이름, codex 는 계정 이름 또는 `''`(시스템 기본 로그인). */
  account: string;
  /** 계정이 든 풀. 평평한 구조면 `''`, codex 의 시스템 기본 로그인이면 없다. */
  pool?: string;
  /** 어떻게 읽었나(진단용). `cli` = 하네스 CLI, `api` = 같은 공급자 API 를 직접. 출처는 같다. */
  source?: 'cli' | 'api';
  /** 5시간(claude)·세션(codex) 창. */
  session: ProviderUsageWindow | null;
  weekly: ProviderUsageWindow | null;
  /** 모델별 주간 창 등(claude `seven_day_opus`·`seven_day_sonnet`). */
  extra?: { label: string; window: ProviderUsageWindow }[];
  plan?: string;
  fetchedAtMs: number;
  /**
   * 못 읽었을 때의 **꼬리표**(`cli-unavailable`·`cli-unparsed`·`cli-error`·`no-credentials`·`token-expired`·
   * `unauthorized`·`timeout`·`network`·`http-<n>`).
   * 사람이 읽는 문장이 아니다 — 화면이 i18n 으로 고른다. 토큰·URL 은 여기에 싣지 않는다.
   */
  error?: string;
}

/**
 * 사용량 요청(`claudeAccountsProviderUsage`·`codexAccountsProviderUsage`)의 payload(2026-10-09).
 * 비우면 지금처럼 캐시(SWR) 값을 곧바로 준다. `force` = 사람이 [Refresh usage] 를 눌렀다 — 캐시를 건너뛰고
 * 새로 잰 값을 기다린다. `account`(+claude 는 `pool`)를 주면 **그 계정만** 새로 재고 나머지는 캐시 값이다.
 */
export interface ProviderUsageRequest {
  force?: boolean;
  pool?: string;
  account?: string;
}

export interface ProviderUsageSnapshot {
  measuredAtMs: number;
  accounts: ProviderAccountUsage[];
}
