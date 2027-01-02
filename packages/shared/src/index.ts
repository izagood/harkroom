// 호환 하한(`MIN_SERVER_VERSION`)과 릴리스 번호를 견주는 자. **한 벌만 둔다** — 그 파일
// 상단에 왜 이 값이 자동으로 오르지 않는지가 근거와 함께 적혀 있다.
export * from './compat.js';
export * from './memoryCleanup.js';
// 오퍼레이터 이름 정리 — 서버와 앱이 같은 함수를 쓴다.
export * from './operatorLabel.js';
// 권한 카드 계약(W4b) — 위임장·줄 칸과 선택지 id.
export * from './permissionCard.js';
// 앱 안 링크(글·첨부) 미리보기 요약 계약.
export * from './refPreview.js';

/**
 * 사람이 **직접 고르는** 상태(#186). 소켓 연결에서 파생되는 presence 와 나란히 산다 —
 * 덮지 않는다. 둘을 한 필드에 합치면 "연결이 끊긴 사람"과 "방해 금지인 사람"이 한 표시로
 * 뭉쳐, 하트비트가 잡아내려던 신호(죽은 연결을 online 으로 남기지 않는다)를 잃는다.
 *
 * 값 집합은 DB 의 check 제약(마이그레이션 016)과 **같은 것**이어야 한다. 한쪽만 늘리면
 * 서버는 받아들이는데 DB 가 거절하거나, 그 반대가 된다.
 */
export const ACCOUNT_STATUSES = ['available', 'away', 'dnd'] as const;
export type AccountStatus = (typeof ACCOUNT_STATUSES)[number];

export interface AccountView {
  id: string;
  handle: string;
  displayName: string;
  kind: 'human' | 'agent';
  isAdmin: boolean;
  /**
   * 역할 — 누가 권한을 줄 수 있나만 정한다. `isAdmin` 은
   * `role in owner|admin` 과 항상 같다(마이그레이션 055 의 check). 행위 자체는 역할이 아니라
   * grant·소유가 정한다.
   */
  role: Role;
  /**
   * 에이전트를 소유한 계정의 ID. **null 이 정상이다** — backfill 없이 컬럼이 추가됐고
   * "추측 소유자는 소유자가 아니다"라는 원칙(#181)에 따라 null 이면 운영자가 없는 것이다.
   * 사람 계정에서는 항상 null 이다.
   */
  ownerAccountId: string | null;
  /**
   * 보는 사람이 이 에이전트의 「사용 허용」 목록을 열 수 있나. 열 수 있는 소유자와 관리자에게만 `true` 로 온다 — 그 밖의 사람,
   * 사람 계정, 기능이 꺼진 서버, 옛 서버는 칸 자체가 없다.
   */
  canOpenUseGrants?: true;
  /**
   * 비활성화된 계정. **디렉터리에서 빼지 않고 표시만 한다** — 이 목록은 멘션 자동완성의
   * 원천이면서 동시에 **작성자 이름을 푸는 표**이기도 하다(`MessageItem` 이 `accounts[authorId]`
   * 를 본다). 빼 버리면 그 에이전트의 과거 메시지가 작성자를 잃는다 — "이력은 건드리지
   * 않는다"는 비활성화의 전제와 어긋난다. 자동완성 후보에서 빼는 것은 이 플래그를 보는
   * 화면의 몫이다.
   */
  disabled: boolean;
  /**
   * 명부에서 내려간 계정(061). **비활성과 다른 사실이다** — 비활성은 "꺼 뒀다"(다시 켠다),
   * 삭제는 "명부에 없다"(되돌리지 않는다).
   *
   * 비활성과 같은 이유로 **디렉터리에서 빼지 않고 표시만 한다**: 이 표가 작성자 이름을 푸는
   * 자리라 빼면 그 에이전트의 과거 메시지가 작성자를 잃는다. 자동완성 후보에서 빼는 것은
   * 이 플래그를 보는 화면의 몫이다. 반대로 에이전트 목록(`GET /accounts/agents`)에는 아예
   * 실리지 않으므로 그쪽에서는 이 값이 항상 false 다.
   */
  deleted: boolean;
  /**
   * 사람이 직접 고른 상태. **에이전트에게는 뜻이 없다** — 서버가 `kind !== 'human'` 의
   * 변경을 거절하므로 에이전트 행은 기본값 `'available'` 로 남고, 화면은 사람 계정에만
   * 이 값을 그린다. 에이전트의 "지금 일할 수 있는가"는 러너 상태이지 사회적 신호가 아니다
   * (#124 가 닫은 결함 — 파생 사실과 사람이 고른 신호를 한 필드에 합치면 되살아난다).
   */
  status: AccountStatus;
  /** 상태에 덧붙이는 짧은 문구. 없음은 **null** 이다 — 빈 문자열과 구분해야 "지웠다"가 표현된다. */
  statusText: string | null;
  /**
   * 이 계정이 건 프로필 사진의 첨부 id(#159). 없으면 **null** 이다.
   *
   * **바이트가 아니라 id 만 싣는다.** 이 뷰는 계정 목록 전체로 오가므로 바이트를 실으면
   * 디렉터리 한 번에 모든 사진이 따라온다. 화면은 이 id 가 있을 때만 아바타를 받아 오고,
   * 값이 바뀌면 캐시가 자연히 무효화된다(id 는 업로드마다 새로 생긴다).
   *
   * 그리는 곳은 `Identity` **한 곳**이다 — 자리마다 따로 그리면 이 저장소가 반복 결함으로
   * 지목한 "하나의 사실이 두 곳에 유지된다"가 된다.
   */
  avatarAttachmentId: string | null;
}

/** harkroom 가 스키마·설정 차원에서 아는 harness 이름 전체. 실제 실행 가능 여부는 `RUNNABLE_HARNESSES` 를 본다. */
export const AGENT_HARNESSES = ['claude-code', 'codex', 'gemini', 'opencode', 'kilo', 'pi', 'omp', 'grok'] as const;
export type AgentHarness = (typeof AGENT_HARNESSES)[number];

/**
 * 지금 러너가 실제로 실행할 수 있는 harness. `AGENT_HARNESSES` 의 부분집합이다.
 * 둘이 다른 이유: 타입은 스키마·설정이 아는 이름 전체이고, 이쪽은 코드가 따라온 범위다.
 * UI 선택지는 이 목록에 없는 것을 싣지 않는다 — 없는 것을 있다고 표시하지 않는다
 * (design.md §4).
 *
 * **이 목록에 들어가는 기준은 하나다: 실물 CLI 로 첫 턴 + resume 왕복이 도는 것을 봤는가**
 * (`packages/agent/README.md` harness 절).
 *
 * codex 는 2026-09-04 codex-cli 0.153.2 실물 검증에서 첫 exec → 같은 세션 id 의 resume 두 번,
 * 그리고 격리 CODEX_HOME 을 쓴 대화형 resume 까지 완주했다. 대화형 CLI 가
 * --ignore-user-config 를 거부하는 문제는 러너별 CODEX_HOME 격리로 해결한다.
 *
 * kilo(Kilo Code CLI 7.8.1)는 2026-10-01 실물로 첫 턴 → `-s <id>` 재개 → 읽기 전용 에이전트까지 쟀다.
 * opencode 포크라 같은 어댑터 모양을 쓴다(`packages/agent/src/adapters/kilo.ts`).
 *
 * pi(0.99.2)는 2026-10-01 실물로 첫 턴 → `--session-id` 재개 → 허용 도구 목록 읽기 전용까지 쟀다
 * (`packages/agent/src/adapters/pi.ts`).
 *
 * omp(oh-my-pi 18.12.6, pi 포크)는 2026-10-24 공식 바이너리로 첫 턴 → 헤더 파일 + `--resume` 재개 →
 * `--tools` 읽기 전용 → 저장소 밖 빈 cwd(`--add-dir`)의 심은 설정 차단까지 쟀다(`packages/agent/src/adapters/omp.ts`).
 *
 * grok(xAI grok CLI 2.0.31)은 2027-01-01 공식 바이너리와 가짜 모델로 첫 턴 → `-r` 재개 → 읽기 전용까지 쟀다. 실제 로그인과
 * 모델 응답은 재지 않았다 — 그래서 `EXTRA_HARNESSES` 에 두고 기본으로 숨긴다.
 *
 * gemini 는 `PRESETS.gemini === 'unsupported'` 로 구현 자체가 없다.
 */
export const RUNNABLE_HARNESSES = ['claude-code', 'codex', 'opencode', 'kilo', 'pi', 'omp', 'grok'] as const satisfies readonly AgentHarness[];

/**
 * 러너가 돌릴 줄은 알지만 **지금은 안 쓰는** 하네스. 서버·오퍼레이터의 `HARKROOM_EXTRA_HARNESSES=on` 이 없으면 고를 수 없고
 * 러너도 띄우지 않는다(`crates/harkroom-accounts/src/extra.rs` 와 같은 목록). 서버가 켰는지는 `ServerVersion.extraHarnesses` 다.
 */
export const EXTRA_HARNESSES = ['opencode', 'kilo', 'pi', 'omp', 'grok'] as const satisfies readonly AgentHarness[];

/**
 * **이 하네스에 계정 풀 표면이 있는가.**
 *
 * 계정은 harkroom 의 개념이 아니라 **하네스의 디렉터리 하나**다(claude 는 `CLAUDE_CONFIG_DIR`,
 * codex 는 `CODEX_HOME`). 그 위에 목록·로그인·사용량·페일오버를 얹은 **풀 관리 표면**은
 * 지금 claude 것만 있다 — 데몬 RPC 이름이 그 사실을 그대로 말한다(`claudeAccountsList`,
 * `claudeAccountLoginStart`, `claudeAccountsProviderUsage` …).
 *
 * ## 왜 `shared` 에 있는가
 *
 * 이 사실을 **두 곳이 알아야 한다**: 러너(턴에 계정 이름을 실을지)와 데스크탑(설정 화면에
 * 풀 선택을 그릴지). 각자 `harness === 'claude-code'` 를 적으면 같은 사실이 두 벌이 되고,
 * 하네스가 늘 때 한쪽만 고치는 사고가 난다 — 이 저장소가 반복 결함으로 지목한 모양이다.
 *
 * 러너 쪽 어댑터 표(`packages/agent/src/adapters/`)의 `account.pooled` 가 같은 사실이고,
 * 둘이 어긋나지 않는지는 `packages/agent/test/adapterParity.test.ts` 가 지킨다.
 *
 * ## 이 값이 거짓인데 화면이 풀을 그리면
 *
 * 사람은 배정했고 화면은 배정됐다고 말하는데 **러너는 그 값을 버린다.** 2026-09-11 에
 * 실제로 그랬다: codex 에이전트 만들기 화면에 claude 풀 선택이 떴다(`AgentsSettings.tsx`
 * 가 하네스를 보지 않았다). 없는 것을 있다고 표시하지 않는다(design.md §4).
 */
export function harnessHasAccountPool(harness: AgentHarness): boolean {
  return harness === 'claude-code';
}

/** 멘션 턴(화면 앞에 사람이 없다)의 권한. 사람 인터랙티브 턴은 하네스가 직접 묻는다. */
export const MENTION_PERMISSIONS = ['auto', 'readonly'] as const;
export type MentionPermission = (typeof MENTION_PERMISSIONS)[number];

/** UI 에서 등록·수정하는 에이전트의 정의. null 은 'harness 기본값 사용'이다. */
/** 누가 이 에이전트를 깨울 수 있나. 좁히기는 자유, 넓히기는 일방통행으로 막힌다. */
export const INVOKE_SCOPES = ['owner', 'list', 'channel', 'community'] as const;
export type InvokeScope = typeof INVOKE_SCOPES[number];
/** 무슨 자격증명을 쥐나. `personal` ⟺ `invokeScope === 'owner'` (양방향 불변식). */
export const CREDENTIAL_SCOPES = ['personal', 'community', 'none'] as const;
export type CredentialScope = typeof CREDENTIAL_SCOPES[number];

export interface AgentConfig {
  instructions: string;
  harness: AgentHarness;
  /**
   * 누가 깨울 수 있나. `owner_account_id` 는 설정·터미널·배정의 소유이고,
   * 이것은 **호출**의 범위다 — 둘을 한 컬럼이 겸하던 것이 요구 4(내 에이전트는 실행 쪽에선
   * 사실이고 호출 쪽에선 아직 아니다)의 뿌리였다. 기본 `community` 가 현행 동작이다.
   */
  invokeScope: InvokeScope;
  /**
   * 무슨 자격증명을 쥐나. `personal` 이면 소유자만 부를 수 있어야 하고(불변식), 소유자 자신의
   * 오퍼레이터에만 배정된다 — 남의 기기에 개인 자격증명이 가지 않게 서버와 오퍼레이터가 따로 확인한다. 기본 `none`.
   */
  credentialScope: CredentialScope;
  model: string | null;
  effort: string | null;
  workingDir: string | null;
  mentionPermission: MentionPermission;
  /**
   * 러너 소유자. **null 이면 attach 표면이 아무에게도 안 뜬다.**
   *
   * 여기(설정)에 있는 이유: 서버의 `configFields` 가 생성·수정에 같은 목록을 쓰고 그
   * 목록에 이 필드가 들어 있다. 클라이언트 타입이 그 계약을 그대로 반영한다.
   */
  ownerAccountId: string | null;
  /** 이 에이전트에 붙어 있는 러너의 빌드 버전. null 은 아직 한 번도 접속한 적이 없거나 버전 정보를 보내지 않은 것이다. */
  runnerVersion: string | null;
  /**
   * 러너에게 종료를 요청한 시각(#129). null 은 '요청 없음'이다.
   *
   * **재시작이 아니다.** harkroom 는 러너를 띄우지 않으므로 다시 띄우는 것은 사람의 몫이고,
   * 이 값이 뜻하는 것은 "지금 턴을 끝내고 스스로 물러나 달라고 부탁했다"까지다.
   * `runnerVersion` 과 마찬가지로 읽기 전용이다 — PATCH 로는 바꿀 수 없고
   * `POST /accounts/agents/:id/stop` 하나만 이 값을 쓴다.
   */
  stopRequestedAt: string | null;
  /**
   * 러너가 그 요청을 읽어 간 시각. null 은 '아직 읽어 가지 않았다'이다.
   *
   * 이것이 '멈췄다'를 뜻하지는 **않는다**. 러너가 종료하면 다음 `GET /agent/config` 자체가
   * 오지 않으므로 서버는 프로세스의 생사를 알 수 없다. 화면은 이 구분(요청 없음 / 요청했으나
   * 아직 못 봄 / 러너가 받아 감)까지만 말할 수 있다.
   */
  stopAckedAt: string | null;
  /**
   * 이 에이전트가 **마지막으로 턴을 마친** 시각(#176). null 은 '아직 한 번도 턴을 돌린 적
   * 없음'이다 — '죽었다'가 아니다.
   *
   * **presence(온라인 여부)와 다른 사실이다.** 온라인은 러너가 지금 폴을 걸고 있다는 것이고
   * (`mcp/presence.ts`, #124), 이 값은 마지막으로 실제 일을 끝낸 시각이다. 둘은 나란히
   * 살아야 한다: 온라인인데 마지막 활동이 두 시간 전인 것은 정상이다(아무도 부르지 않았다).
   * 하나로 합치면 #124 가 닫은 결함(러너 없는 에이전트가 정상으로 보임)이 되살아난다.
   *
   * 폴 시각이 아니고 발화 시각도 아니다 — 폴은 할 일이 없어도 25초마다 돌고, 도구만 쓰고
   * 끝나는 턴은 발화가 없어도 활동이다.
   *
   * `runnerVersion`·`stopAckedAt` 과 같이 읽기 전용이다: PATCH 로는 바꿀 수 없고
   * `POST /agent/activity` 하나만 이 값을 쓴다. 시각은 **서버가** 찍는다 — 러너가 보낸
   * 타임스탬프를 저장하면 러너 시계가 앞선 머신에서 미래 시각이 화면에 뜬다.
   */
  lastTurnAt: string | null;
}

export interface AgentView extends AccountView, AgentConfig {
  /** 어느 오퍼레이터가 이 에이전트를 돌리는가. null 은 미배정 — 첫 판의 기본값이다. */
  assignment: AgentAssignmentView | null;
  /**
   * 오퍼레이터가 마지막으로 배정을 **거절한** 사유(자격증명 범위 재검사·MCP 정의 부재). 러너가 뜨면
   * 지워진다. 서버 메모리의 사실이라 재시작하면 없다 — 없음과 null 을 가르지 않는다.
   */
  runnerRefusal?: { reason: string; at: string } | null;
  /** `invokeScope === 'list'` 의 명단(계정 id). 다른 스코프에서는 비어 있다 — 명단은 남지만 판정에 안 쓰인다. */
  invokers: string[];
  /**
   * `invokeScope === 'owner'` 인 에이전트를 소유자 대신 부를 수 있는 **소유자의 에이전트**들(073).
   * 판정은 부를 때마다 조건(같은 소유자·그 에이전트도 owner)을 다시 보므로, 명단에 있어도 조건이
   * 깨진 id 는 통과하지 못한다. 다른 스코프에서는 판정에 안 쓰인다.
   */
  delegates: string[];
  /**
   * 같은 소유자의 owner 에이전트가 **명단 없이** 이 에이전트를 부를 수 있나(083, 기본 true).
   * false 면 `delegates` 에 있는 것만 부른다. owner 범위가 아니면 판정에 안 쓰인다.
   * 옛 서버(0.3.86 이전)는 이 필드를 주지 않는다 — 화면은 없으면 스위치를 그리지 않는다.
   */
  trustSiblings?: boolean;
  /**
   * 공통 지시문을 받는가 — 켬·끔, 아직 아무도 고르지 않았으면 null(그때는 지금 판을 쓴 사람이 주인일 때만 받는다).
   * `instructions` 에는 공통 글이 섞여 오지 않는다. 옛 서버는 싣지 않는다 — 화면은 없으면 스위치를 그리지 않는다.
   */
  sharedInstructions?: boolean | null;
  /**
   * 소유자가 아닌 사용자도 권한·머지 카드를 정하나(151, 기본 true — 소유자 결정 2026-10-29). 정하는 사람은 그 채널에서 이 에이전트를
   * 부를 수 있는 사람이다(invoke_scope 표). false 면 소유자만 정한다. 옛 서버는 이 필드를 주지 않는다.
   */
  userDecide?: boolean;
  /**
   * 맥에서만 제대로 도는 에이전트(시뮬레이터·macOS 빌드·스크린샷, 마이그레이션 106). **표시용**이다 —
   * 서버는 리눅스 오퍼레이터 배정을 막지 않고, 화면이 오퍼레이터 박동의 `platform` 과 견줘 경고한다.
   * 옛 서버는 싣지 않는다(없음 = false).
   */
  requiresMacos?: boolean;
  /**
   * Claude in Chrome 연동(마이그레이션 126, 기본 false). 켜져 있으면 러너가 claude 턴에 `--chrome` 을 붙인다 —
   * 단 그 오퍼레이터 기계에 확장 native host 가 있고 원격 오퍼레이터가 아닐 때만. 꺼져 있으면 `--no-chrome`.
   * claude 가 아닌 하네스는 무시한다. 옛 서버는 싣지 않는다 — 화면은 없으면 토글을 그리지 않는다.
   */
  chromeEnabled?: boolean;
  /**
   * codex 샌드박스 열 칸(마이그레이션 257, 기본 null = 지금 그대로). 켜져 있으면 러너가 codex 멘션 auto 턴에
   * `sandbox_workspace_write.network_access`·`writable_roots` 를 덧붙인다. 읽기 전용 턴·codex 가 아닌 하네스는 무시한다.
   * 쓰기 폴더는 절대 경로·16개·1024바이트까지이고 `.`·빈 조각은 받지 않는다. 옛 서버는 싣지 않는다(없음 = null).
   * 주의: `networkAccess` 를 켜면 그 턴의 명령이 같은 OS 계정이 읽을 수 있는 파일(토큰 포함)을 밖으로 보낼 수 있다.
   */
  codexSandbox?: { networkAccess: boolean; writableRoots: string[] } | null;
  /** 이 에이전트에 붙는 MCP 서버 **이름**들 — `mcp_server` 레지스트리의 부분집합. 정의는 오퍼레이터 머신에 있다. */
  mcpServers: string[];
  /**
   * 하네스 집합(migration 244 `agent_harness`) — 첫 칸이 기본 하네스(`harness`), 뒤가 더 돌릴 수 있는 하네스. 목록
   * (`GET /accounts/agents`)에만 싣는다. 옛 서버·그 표를 못 읽는 서버는 싣지 않는다 — 없으면 `harness` 하나로 본다.
   */
  harnesses?: string[];
  /**
   * 지금 도는 러너가 뜬 기기(오퍼레이터)와 그 버전(migration 292), 최근에 본 것부터. 러너가 두 기기에서 함께 돌면 둘이고,
   * 꺼져 있으면 마지막으로 돈 기기 하나다. 뒤처짐은 **같은 기기의** `OperatorView.version` 과만 견준다 — `assignment` 의 기기와
   * 다를 수 있다. 목록(`GET /accounts/agents`)에만 싣는다. 옛 서버는 싣지 않는다 — 없으면 버전을 견줄 수 없다(모른다).
   */
  runnerDevices?: { operatorId: string; version: string }[];
}

/** MCP 레지스트리 한 줄. 이름과 자격증명 종류뿐이다 — 정의·토큰은 여기 없다. */
export interface McpServerRow {
  name: string;
  credentialKind: 'community' | 'personal';
  createdBy: string | null;
  createdAt: string;
}

/**
 * 새 에이전트를 만들 때 채워 넣는 기본값(#171). 워크스페이스 전체에 하나뿐이다.
 *
 * **에이전트가 이것을 참조하지 않는다.** 생성 시점 값을 그 에이전트의 정의에 복사하고,
 * 그 뒤로는 서로 독립이다 — 여기를 바꿔도 이미 만들어진 에이전트는 그대로다.
 * 참조로 두면 기본값을 고치는 순간 돌고 있는 러너의 harness 가 중간에 바뀐다.
 *
 * `model`·`effort` 의 null 은 `AgentConfig` 와 같은 뜻이다 — 'harness 기본값 사용'.
 */
export interface AgentDefaults {
  harness: string;
  model: string | null;
  effort: string | null;
}

export interface PatView {
  label: string;
  createdAt: string;
  revokedAt: string | null;
  /** 마지막으로 인증에 쓰인 때(서버 103). 그 전 서버는 이 칸을 보내지 않는다. */
  lastUsedAt?: string | null;
}

/** 초대 토큰 수명(서버 148). 발급 때 이만큼 뒤로 `expiresAt` 을 채운다. */
export const INVITE_TTL_DAYS = 7;

/** 초대 한 줄의 상태 — 서버가 행의 칸에서 계산한다(가입함 > 취소 > 만료 > 대기). */
export type InviteStatus = 'pending' | 'used' | 'revoked' | 'expired';

/**
 * `GET /invites` 한 줄(서버 148). 토큰·해시는 싣지 않는다 — 원문은 발급 응답에만 한 번 있고,
 * 해시도 토큰의 대역이라 바깥에 내보내지 않는다.
 */
export interface InviteView {
  id: string;
  status: InviteStatus;
  createdAt: string;
  createdBy: { id: string; handle: string };
  /** null 이면 무기한(148 전에 쓰인 옛 행). */
  expiresAt: string | null;
  revokedAt: string | null;
  usedBy: { id: string; handle: string } | null;
  /** 받는 사람 주소(149). 저장만 한다 — 가입을 이 주소로 묶지 않는다. 화면에서 건넨 초대·옛 서버는 null/없음. */
  email?: string | null;
  /** 마지막 발송 결과(149). `sent` 는 SMTP 가 받았다는 뜻이다(도착은 모른다). 메일 없이 낸 초대는 null. */
  mailStatus?: InviteMailStatus | null;
  lastSentAt?: string | null;
}

export type InviteMailStatus = 'sent' | 'failed';

/**
 * `POST /invites`·`POST /invites/:id/resend` 응답(149). 메일이 나갔으면(`mail: 'sent'`) **토큰을 싣지 않는다** —
 * 받는 사람 메일함에만 있으면 된다. 보내지 못했거나(`failed`) 메일 없이 냈으면(`off`) 지금처럼 한 번 보여 준다.
 */
export interface InviteCreated {
  id: string;
  expiresAt: string;
  mail: 'sent' | 'failed' | 'off';
  token?: string;
}

/**
 * handle 문법. 계정 생성과 멘션 인식이 같은 것을 봐야 한다.
 */
export const HANDLE_PATTERN = '[a-zA-Z0-9_-]{2,32}';

/**
 * 채널 이름 문법. 서버와 클라이언트가 같은 것을 써야 한다.
 */
export const CHANNEL_NAME_PATTERN = '^[a-z0-9_-]{1,48}$';

/**
 * 본문에서 **코드만** 떼어낸다(#216). 마크다운 전체가 아니다 — 에이전트 출력에서 가치가
 * 가장 크면서 렌더링 표면이, 따라서 공격 표면도 가장 작은 것이 코드다.
 *
 * 이 판정이 사슬의 **맨 앞**에 있는 것이 요점이다. 멘션·링크(#214)보다 먼저 raw 본문을
 * 나눠야 코드가 우선권을 갖는다. 순서가 뒤집히면 코드 블록 안의 URL 이 이미 링크가 된
 * 뒤라 되돌릴 방법이 없다 — 코드는 코드다.
 *
 * 라이브러리를 쓰지 않는다. 마크다운 렌더러는 raw HTML 통과를 기본으로 켜 두는 경우가
 * 많고, 그 설정 하나가 "HTML 을 통과시키지 않는다"는 결정을 조용히 뒤집는다. 직접
 * 토크나이즈해서 React 엘리먼트로 넘기면 이스케이프는 React 가 보장한다.
 *
 * **`shared` 에 있는 이유(#298).** 데스크탑의 `MessageBody` 만 코드를 갈라내던 동안 서버는
 * 본문 전체에서 멘션을 뽑아 알림을 보냈다 — 알림은 갔는데 화면은 안 갔다고 말하는, 판정이
 * 두 벌일 때 나는 거짓말이다. 서버가 양보하고(코드 예시의 `@forge` 는 그 에이전트를 부르는
 * 뜻이 아니다) 그 판정을 여기 한 벌만 둔다. 데스크탑은 `src/lib/code.ts` 가 이것을 다시
 * export 한다 — **복사가 아니라 재수출이다.**
 */
export type CodeSegment =
  /**
   * 코드가 아닌 부분. 여기에만 멘션·링크 인식을 얹는다.
   *
   * `start` 는 이 조각이 **원문에서 시작한 위치**다(#271). 멘션 정규화가 코드 구간을
   * 비껴가려면 평문의 원문 위치가 있어야 한다 — 없으면 정규화가 코드 판정 규칙을
   * 자기 정규식으로 한 벌 더 갖게 되고, 그 둘이 갈라지면 코드 블록 안의 `@handle` 이
   * 저장 시 멘션으로 바뀌어 알림까지 간다(#298 이 막은 바로 그 일이다).
   */
  | { kind: 'plain'; text: string; start: number }
  /**
   * 백틱 하나로 감싼 것.
   *
   * `start`·`end` 는 **백틱까지 포함한** 원문 구간이다(`body.slice(start, end)` 가
   * `` `code` `` 를 그대로 돌려준다). 평문의 `start` 와 같은 이유로 여기 있다 — 원문
   * 위치를 이 함수만 알고 있으면, 그것을 필요로 하는 자리가 "무엇이 코드인가"를 자기
   * 정규식으로 한 벌 더 갖게 된다. 컴포저의 코드 표시(입력 중 강조)가 그 자리다:
   * 화면이 칠하는 구간과 메시지로 그려지는 구간이 갈라지면, 입력창은 코드라고 칠하고
   * 보낸 뒤엔 코드가 아닌 글이 나온다.
   */
  | { kind: 'inlineCode'; code: string; start: number; end: number }
  /**
   * 백틱 세 개로 감싼 것. `lang` 은 **표시용일 뿐** — 문법 강조는 하지 않는다.
   *
   * `start`·`end` 는 여는 펜스 줄의 시작부터 닫는 펜스 줄의 끝까지다(끝의 개행은
   * 넣지 않는다 — 그 개행은 블록 다음 줄의 것이다).
   */
  | { kind: 'codeBlock'; code: string; lang: string | null; start: number; end: number };

/**
 * 펜스 줄. 줄 전체가 펜스여야 한다 — `see ```x``` here` 처럼 문장 안에 섞인 것은 펜스가
 * 아니다. 여는 줄의 나머지는 언어 표시로 읽는다.
 */
const FENCE_LINE = /^[ \t]*```([^\n`]*)$/;

/**
 * 인라인 코드. 개행을 넘지 않는 것이 의도다 — 짝이 없는 백틱 하나가 뒤의 본문 전체를
 * 코드로 삼키면 메시지가 사라진 것처럼 보인다(펜스에서 같은 이유로 같은 결정을 한다).
 *
 * 앞뒤에 백틱이 더 붙어 있으면 집지 않는다. ```` ```x``` ```` 를 한 줄에 쓴 것은 인라인도
 * 블록도 아닌 애매한 입력이니, 애매한 것은 평문으로 둔다.
 */
const INLINE_CODE = /(?<!`)`([^`\n]+)`(?!`)/g;

/** 코드가 아닌 구간을 인라인 코드로 한 번 더 나눈다. */
function splitInline(text: string, out: CodeSegment[], offset: number): void {
  let cursor = 0;
  for (const m of text.matchAll(INLINE_CODE)) {
    if (m.index > cursor) {
      out.push({ kind: 'plain', text: text.slice(cursor, m.index), start: offset + cursor });
    }
    out.push({ kind: 'inlineCode', code: m[1]!, start: offset + m.index, end: offset + m.index + m[0].length });
    cursor = m.index + m[0].length;
  }
  if (cursor < text.length) out.push({ kind: 'plain', text: text.slice(cursor), start: offset + cursor });
}

/**
 * 본문을 코드/비코드 구간으로 나눈다(#216, #298).
 *
 * **닫히지 않은 펜스는 코드가 아니다.** 열고 닫지 않은 것을 블록으로 그리면 그 뒤 본문
 * 전체가 코드가 되어 메시지가 통째로 사라진 것처럼 보인다. 그래서 닫는 줄을 먼저 찾고,
 * 없으면 여는 줄까지 평문으로 되돌린다.
 */
export function splitCode(body: string): CodeSegment[] {
  const out: CodeSegment[] = [];
  const lines = body.split('\n');
  let plainFrom = 0;
  let i = 0;

  // 각 줄이 원문에서 시작하는 위치. `join('\n')` 이 되돌리는 것과 같은 오프셋이다 —
  // 줄 하나마다 길이 + 개행 하나.
  const lineStart: number[] = [];
  {
    let at = 0;
    for (const line of lines) { lineStart.push(at); at += line.length + 1; }
  }

  const flushPlain = (until: number) => {
    if (until <= plainFrom) return;
    splitInline(lines.slice(plainFrom, until).join('\n'), out, lineStart[plainFrom]!);
  };

  while (i < lines.length) {
    const open = FENCE_LINE.exec(lines[i]!);
    if (!open) { i += 1; continue; }

    // 닫는 줄을 찾는다. 언어 표시가 붙어 있어도 닫는 줄로 본다 — 두 번째 펜스가 나온
    // 시점에서 블록은 끝난 것이고, 그 뒤를 계속 코드로 두면 위 결정을 어기게 된다.
    let close = -1;
    for (let j = i + 1; j < lines.length; j += 1) {
      if (FENCE_LINE.test(lines[j]!)) { close = j; break; }
    }
    if (close === -1) { i += 1; continue; }

    flushPlain(i);
    const lang = (open[1] ?? '').trim();
    out.push({
      kind: 'codeBlock',
      code: lines.slice(i + 1, close).join('\n'),
      lang: lang.length ? lang : null,
      start: lineStart[i]!,
      end: lineStart[close]! + lines[close]!.length,
    });
    i = close + 1;
    plainFrom = i;
  }
  flushPlain(lines.length);

  return out.length ? out : [{ kind: 'plain', text: body, start: 0 }];
}

/**
 * 본문 안의 멘션. 서버(알림 발송)와 데스크탑(강조)이 **반드시 같은 규칙**을 써야 한다 —
 * 갈라지면 두 방향으로 거짓말을 한다: 강조되지 않은 것이 몰래 알림을 보내거나(`me@x.com`),
 * 강조된 것이 알림을 보내지 않는다(`@Fizz`).
 *
 * 선행 문자 조건이 핵심이다. `@` 앞이 문자·숫자면 멘션이 아니다 — 이메일 주소와 단어
 * 중간의 `@` 를 걸러 낸다. handle 은 소문자로만 만들어지지만 사람은 `@Fizz` 라고 쓰므로
 * 대소문자를 무시하고 찾고, 조회할 때 소문자로 맞춘다.
 *
 * **역할 분리:**
 * - `MENTION_PATTERN` (@handle): 사람이 입력하는 형식. 클라이언트 입력, 화면 표시 원문.
 * - `MENTION_TOKEN_PATTERN` (<@id>): 저장소 안 정본. 본문 저장, REST/WS 응답.
 *
 * 입력 -> 저장: `normalizeMentions()` 가 @handle 을 <@id> 로 바꾼다.
 * 저장 -> 화면: `renderMentions()` 가 <@id> 를 현재 handle 로 바꾼다.
 * 저장 -> MCP: `denormalizeMentions()` 가 <@id> 를 현재 handle 로 바꾼다(에이전트가 handle 로 생각한다).
 */
export const MENTION_PATTERN = `(^|[^a-zA-Z0-9_-])@(${HANDLE_PATTERN})`;

/**
 * 저장된 멘션 토큰. 본문에 **정본으로** 저장되는 형식이다.
 * <@id> 는 본문을 다시 쓰지 않고 handle 변경을 반영할 수 있게 해 준다.
 */
export const MENTION_TOKEN_PATTERN = '<@([0-9a-f-]{36})>';

/**
 * 멘션 대상의 **종류**. 계정은 접두가 없고(`<@id>`, #271 이 정한 모양 그대로), 집합과 팀만
 * 접두를 단다.
 *
 * 왜 계정에 접두를 안 붙이나: 이미 저장된 모든 본문이 `<@id>` 다. 접두를 붙이려면 그 전부를
 * 다시 써야 하고, #271 이 토큰을 도입한 이유 자체가 *"이름이 바뀌어도 본문을 다시 쓰지
 * 않는다"* 였다. 새 종류만 접두를 다는 쪽이 그 결정과 같은 방향이다.
 */
export const MENTION_TARGET_KINDS = ['group', 'team'] as const;
export type MentionTargetKind = (typeof MENTION_TARGET_KINDS)[number];

/**
 * 집합·팀 멘션의 정본(#845). `<@group:id>` · `<@team:id>`.
 *
 * 왜 필요한가: 계정만 토큰이 되고 집합·팀은 **글자 그대로** 남아 있었다. 집합은 이름을
 * 바꾸는 길이 없어 안 터졌을 뿐이고, **팀은 `PATCH /teams/:id` 로 이름이 바뀐다** — 그
 * 순간 과거 본문의 `@옛팀이름` 은 아무것도 가리키지 않는 글자가 된다. 계정에서 #271 이
 * 푼 문제가 같은 이름공간의 다른 두 대상에 그대로 남아 있었다.
 */
export const MENTION_TARGET_TOKEN_PATTERN = `<@((?:${MENTION_TARGET_KINDS.join('|')}):[0-9a-f-]{36})>`;

/**
 * 계정·집합·팀 **아무 토큰이나**. 본문을 사람이나 에이전트에게 **되돌려 줄 때** 쓴다
 * (`renderMentions`·`denormalizeMentions`·`headMentionRunEnd`).
 *
 * 판정하는 자리(`mentionedIds`·`splitMentionCalls`)는 계속 `MENTION_TOKEN_PATTERN` 만 본다 —
 * 그 둘은 **계정 id** 를 내놓는 약속이고, 팀 id 가 섞여 들어가면 `isAgent(id)` 나
 * `accounts[id]` 같은 판정이 조용히 false 로 떨어진다. 종류를 가르는 것이 이 분리의 요점이다.
 *
 * 순서가 중요하다: 접두가 붙은 쪽을 **먼저** 적어야 한다. 계정 패턴을 앞에 두면 `<@team:…>`
 * 의 `<@` 다음이 `t` 라 어차피 안 맞지만, 대안의 순서에 뜻을 걸어 두면 나중에 접두가 16진수
 * 로 시작하는 종류가 생기는 날 조용히 갈린다.
 */
export const ANY_MENTION_TOKEN_PATTERN = `(?:${MENTION_TARGET_TOKEN_PATTERN}|${MENTION_TOKEN_PATTERN})`;

/** 지도 키·토큰 본문으로 쓰는 문자열(`team:<uuid>`). 접두를 손으로 이어 붙이는 자리를 없앤다. */
export function mentionTargetKey(kind: MentionTargetKind, id: string): string {
  return `${kind}:${id}`;
}

/**
 * 본문에 저장된 **집합·팀** 멘션. 서버의 팬아웃과 화면의 지도 조립이 같은 목록을 봐야 한다.
 * 계정은 `mentionedIds` 가 따로 답한다 — 두 종류를 한 함수가 섞어 내놓으면 호출부가
 * 매번 다시 가른다.
 */
export function mentionedTargets(body: string): { kind: MentionTargetKind; id: string }[] {
  const found = new Map<string, { kind: MentionTargetKind; id: string }>();
  for (const m of body.matchAll(new RegExp(MENTION_TARGET_TOKEN_PATTERN, 'g'))) {
    const key = m[1];
    if (!key) continue;
    const [kind, id] = key.split(':') as [MentionTargetKind, string];
    found.set(key, { kind, id });
  }
  return [...found.values()];
}

/**
 * 본문에서 불린 handle 들. 소문자로 정규화해 중복을 없앤다(`@fizz` 와 `@Fizz` 는 한 사람).
 * 패턴이 대문자를 이미 포함하므로 `i` 플래그는 필요하지 않다.
 *
 * 코드 블록(#298) 과 인용 줄(#592) 안의 `@handle` 은 무시한다 — `mentionScanText` 가 먼저
 * 그 구간을 걷어낸다. 인용은 남의 말을 옮기는 자리이므로 부르는 것이 아니다.
 *
 * **순서가 결정이다: 코드·인용 제거 → 멘션 추출 → 그룹 확장(#230)·채널 전체(#225).** 코드 제거가
 * 맨 앞이므로 코드 안의 그룹 handle 은 애초에 `handles` 에 들어오지 못하고, 따라서 확장될
 * 기회도 없다 — 예외 처리가 아니라 순서에서 따라오는 결과다. 서버(`services/messages.ts`)의
 * 그룹 확장은 이 함수가 돌려준 목록만 훑으므로 그 순서가 코드로 강제된다.
 */
export function mentionedHandles(body: string): string[] {
  const found = new Set<string>();
  for (const m of mentionScanText(body).matchAll(new RegExp(MENTION_PATTERN, 'g'))) {
    if (m[2]) found.add(m[2].toLowerCase());
  }
  return [...found];
}

/**
 * 본문에 저장된 멘션 ID 집합. 정규화된 본문(<@id> 토큰)에서 추출한다.
 * 알림 판정에 쓴다 — inbox 를 만든 뒤에는 본문을 다시 읽지 않는다.
 */
export function mentionedIds(body: string): string[] {
  const found = new Set<string>();
  for (const m of body.matchAll(new RegExp(MENTION_TOKEN_PATTERN, 'g'))) {
    if (m[1]) found.add(m[1]);
  }
  return [...found];
}

/**
 * **머리 멘션 런**이 끝나는 위치 — 본문 맨 앞에서 멘션과 공백만으로 이어지는 구간의 끝.
 *
 * `@handle` 과 `<@id>` 를 **둘 다** 받는다. 정규화 전 본문(사람이 친 초안)과 정규화된 본문
 * (저장된 행), 그리고 `renderMentions` 를 지난 화면용 본문이 모두 이 함수를 지나야 하고,
 * 형식마다 함수를 두면 같은 규칙이 세 벌이 된다.
 *
 * 사이에 낀 공백은 줄바꿈도 포함한다 — `@a\n@b 어쩌고` 처럼 이름을 줄로 나눠 부르는 것도
 * 부르는 것이다. 대신 멘션이 아닌 글자가 하나라도 끼면 거기서 런이 끝난다.
 *
 * 코드·인용은 여기서 따로 걷어내지 않는다. 코드 블록은 백틱으로 시작하므로 첫 토큰에서
 * 이미 런이 끝나고, 인용 줄은 `>` 로 시작하므로 마찬가지다 — 예외 처리가 아니라 문법에서
 * 따라오는 결과다.
 */
export function headMentionRunEnd(body: string): number {
  const re = new RegExp(`\\s*(?:${ANY_MENTION_TOKEN_PATTERN}|@(?:${HANDLE_PATTERN}))`, 'y');
  let end = 0;
  while (re.exec(body) !== null) end = re.lastIndex;
  return end;
}

/**
 * 본문의 멘션을 **부름**(call)과 **지칭**(reference)으로 가른다. 정규화된 본문(`<@id>`)을
 * 받아 계정 id 로 돌려준다.
 *
 * ## 규칙 하나
 *
 * > **작성자가 에이전트이고 대상도 에이전트일 때, 머리 런 안의 멘션만 부름이다.**
 *
 * 나머지 조합은 지금까지와 똑같다:
 * - **사람이 쓴 멘션은 자리와 무관하게 전부 부름이다.** 사람이 이름을 부르는 것은 언제나
 *   부르는 것이고, 사람에게 새 문법을 가르치는 값이 이 문제의 값보다 크다.
 * - **에이전트 → 사람도 전부 부름이다.** 사람을 부르는 것은 막을 이유가 없다 —
 *   `MENTION_CHAIN_LIMIT` 이 사람에게 가는 알림만은 막지 않는 것과 같은 판단이다.
 *
 * ## 왜 이 규칙인가 (2026-09-09 실측)
 *
 * 에이전트는 보고를 쓰면서 서로를 **지칭한다**: "구현은 `@forge` 것이고", "`@murmur` 가 적은
 * 그대로다". 지칭할 문법이 없어서 그 한 글자가 상대의 턴을 띄웠고, 답이 다시 상대를 지칭해
 * 5분에 4턴이 오갔다. dev DB 의 에이전트→에이전트 멘션 inbox 122건 중 **47건(39%)** 이
 * 머리 런 밖의 지칭이었고, 무작위 표본 10건은 전부 부를 뜻이 없는 말이었다.
 *
 * 새 문법을 만들지 않는 이유는 `@channel` 주석과 같다 — 문법이 늘면 서버와 화면이 서로 다른
 * 것을 멘션이라 부르게 된다. 대신 **자리**로 뜻을 가른다: 부르려면 맨 앞에 쓴다.
 *
 * ## 한 번이라도 부르면 부름이다
 *
 * 같은 이름이 머리와 본문에 함께 나오면 **부름**이다. 반대로 정하면 이름을 다시 언급했다는
 * 이유로 부름이 취소되고, 그 취소는 쓴 사람 눈에 보이지 않는다.
 *
 * ## 팀·집합도 같은 규칙이다 (#849)
 *
 * 초판은 **계정만** 갈랐다. 팀은 계정이 아니라 토큰 종류가 다르므로(#845) 이 판정을 통째로
 * 비껴갔고, 그래서 에이전트가 보고 한가운데 `@팀이름` 을 적으면 그 팀이 깼다 — 위 실측이
 * 계정에 대해 잰 39% 를 팀이 그대로 되풀이하는 자리다.
 *
 * 대상의 종류가 곧 답이라 조회가 필요 없다:
 * - **팀은 에이전트다**(팀 라우트가 `not_an_agent` 로 거절한다) → 에이전트→에이전트 규칙 그대로.
 * - **집합은 사람이다**(`addHandleGroupMembers` 가 `kind = 'human'`) → 에이전트→사람이므로
 *   자리와 무관하게 언제나 부름이다. 사람을 부르는 것은 막을 이유가 없다(위 문단).
 *
 * @param opts.isAgent 그 계정이 에이전트인가. **모르면 `false`** — 사람으로 보고 막지 않는다.
 */
export function splitMentionCalls(
  body: string,
  opts: { authorIsAgent: boolean; isAgent: (accountId: string) => boolean },
): {
  call: string[]; ref: string[];
  /** 부름으로 판정된 집합·팀. 계정과 **따로** 내놓는다 — 섞으면 호출부가 매번 다시 가른다. */
  targetCall: { kind: MentionTargetKind; id: string }[];
  /** 지칭으로 판정된 팀. 집합은 언제나 부름이라 여기 오지 않는다. */
  targetRef: { kind: MentionTargetKind; id: string }[];
} {
  const headEnd = headMentionRunEnd(body);
  const call = new Set<string>();
  const ref = new Set<string>();
  const targetCall = new Map<string, { kind: MentionTargetKind; id: string }>();
  const targetRef = new Map<string, { kind: MentionTargetKind; id: string }>();
  // 코드·인용 제거는 `mentionRegions` 하나가 한다(#298·#592). `mentionScanText` 를 쓰지 않는
  // 이유: 그 함수는 조각을 이어 붙여 **원문 위치를 잃는다**. 자리로 뜻을 가르는 판정이므로
  // 위치가 있어야 하고, 그래서 조각의 `start` 를 그대로 쓴다.
  for (const region of mentionRegions(body)) {
    for (const m of region.text.matchAll(new RegExp(MENTION_TOKEN_PATTERN, 'g'))) {
      const id = m[1];
      if (!id) continue;
      const at = region.start + (m.index ?? 0);
      if (!opts.authorIsAgent || !opts.isAgent(id) || at < headEnd) call.add(id);
      else ref.add(id);
    }
    // 집합·팀(#849). **같은 구간을 한 번 더 훑는다** — 한 정규식에 합치면 잡힌 것이 계정인지
    // 대상인지를 그룹 번호로 가려야 하고, 그 분기가 위 판정과 섞인다. 본문 하나에 두 번
    // 훑는 값은 무시할 만하고, 두 규칙이 각자 읽히는 값이 그보다 크다.
    for (const m of region.text.matchAll(new RegExp(MENTION_TARGET_TOKEN_PATTERN, 'g'))) {
      const key = m[1];
      if (!key) continue;
      const [kind, id] = key.split(':') as [MentionTargetKind, string];
      const at = region.start + (m.index ?? 0);
      // 집합은 사람이라 자리와 무관하게 부름이다 — `!opts.isAgent(id)` 가 계정 쪽에서
      // 하는 일을 여기서는 **종류**가 한다.
      if (!opts.authorIsAgent || kind === 'group' || at < headEnd) targetCall.set(key, { kind, id });
      else targetRef.set(key, { kind, id });
    }
  }
  for (const id of call) ref.delete(id);
  // 한 번이라도 부르면 부름이다(위 문단) — 대상에도 같은 규칙을 쓴다.
  for (const key of targetCall.keys()) targetRef.delete(key);
  return {
    call: [...call], ref: [...ref],
    targetCall: [...targetCall.values()], targetRef: [...targetRef.values()],
  };
}

/**
 * 본문의 `@handle`(**존재하는 계정만**)을 `<@id>` 로 정규화한다(#271). 저장 전에 한 번 돈다.
 *
 * **코드 구간과 인용 줄은 건드리지 않는다**(#298, #592). 판정은 `mentionRegions` 하나가 하고
 * 여기서는 그것이 내준 조각의 원문 범위만 고쳐 쓴다 — 자기 정규식으로 다시 판정하면 규칙이
 * 두 벌이 되고, 갈라지는 순간 코드·인용 안의 `@handle` 이 저장 시 멘션이 되어 알림까지
 * 간다. `mentionedHandles` 가 같은 이유로 `mentionScanText` 를 지난다.
 *
 * 정규화하지 않은 자리의 `@handle` 은 **글자 그대로** 남는다. 그래서 인용을 옮겨 적은 본문은
 * 저장된 뒤에도 사람이 쓴 모양 그대로 보인다 — `mentionedIds`(알림)도 `<@id>` 만 보므로
 * 추출과 정규화가 같은 답을 낸다.
 *
 * 계정 목록을 순회하지 않고 **본문을 한 번** 훑는다. 순회하면 비용이 워크스페이스의 계정
 * 수에 비례하고, 그보다 나쁘게는 handle 을 정규식에 끼워 넣는 자리가 생긴다.
 *
 * 존재하지 않는 handle 은 **글자 그대로** 남는다 — 오타를 멘션처럼 보이지 않게 한다.
 *
 * #845: 집합·팀도 지도에 실리면 함께 정규화된다. 이 함수는 한 줄도 달라지지 않았다 —
 * **값에 접두가 실리기 때문**이다(`mentionTargetKey`: `team:<uuid>`). 아래 `<@${id}>` 가
 * 그대로 `<@team:<uuid>>` 를 만든다. 종류를 아는 것은 지도를 만드는 쪽이고, 여기는
 * "본문의 이 이름을 이 값으로 바꾼다"만 안다. (#230 시절 주석은 *"그룹 토큰은 지도에
 * 없으므로 글자 그대로 남는다"* 고 적었는데, 이제 호출부가 넣어 준다.)
 *
 * @param body 사람이 입력한 본문(`@handle` 형식)
 * @param accountsMap handle(소문자) -> 계정 id **또는** `group:<id>`·`team:<id>`
 */
export function normalizeMentions(body: string, accountsMap: Map<string, string>): string {
  if (!accountsMap.size) return body;
  const mention = new RegExp(MENTION_PATTERN, 'g');
  // 뒤에서부터 고친다 — 앞에서 고치면 뒤 조각의 원문 오프셋이 밀린다.
  let out = body;
  for (const seg of mentionRegions(body).reverse()) {
    const replaced = seg.text.replace(mention, (whole, lead: string, handle: string) => {
      const id = accountsMap.get(handle.toLowerCase());
      return id ? `${lead}<@${id}>` : whole;
    });
    if (replaced !== seg.text) {
      out = out.slice(0, seg.start) + replaced + out.slice(seg.start + seg.text.length);
    }
  }
  return out;
}

/**
 * 저장된 `<@id>` 를 현재 handle 로 되돌린다 — MCP 가 에이전트에게 줄 때 쓴다(#271).
 * 에이전트는 handle 로 생각하고, 그 입력은 다시 `normalizeMentions` 를 탄다.
 *
 * **모르는 id 는 그대로 둔다.** `@알 수 없음` 같은 표시 문구로 바꾸면 에이전트가 그것을
 * 그대로 되받아 쓸 수 있고, 그때는 사람 이름처럼 생긴 문자열이 본문에 남는다. 화면(사람)
 * 과 도구(에이전트)의 처리가 다른 이유가 이것이다.
 *
 * @param body 저장된 본문(`<@id>` 형식)
 * @param idToHandle 계정 id -> 현재 handle
 */
export function denormalizeMentions(body: string, idToHandle: Map<string, string>): string {
  return body.replace(new RegExp(ANY_MENTION_TOKEN_PATTERN, 'g'), (whole, target: string | undefined, id: string | undefined) => {
    // 대안 둘 중 맞은 쪽만 값이 온다. 집합·팀은 `team:<uuid>` 가 **그대로 지도의 키**다 —
    // 호출부가 접두를 떼어 따로 담으면 세 종류를 담는 지도가 셋이 된다.
    const handle = idToHandle.get(target ?? id ?? '');
    return handle ? `@${handle}` : whole;
  });
}

/**
 * 저장된 `<@id>` 를 **화면에 그릴** 현재 handle 로 바꾼다(#271). 본문을 그리는 곳은
 * 전부 이 함수를 지난다 — 두 벌이 되면 한쪽만 새 이름을 반영한다.
 *
 * 모르는 id 는 `@알 수 없음` 이다. 여기서는 `<@uuid>` 를 그대로 두는 것이 더 나쁘다 —
 * 사람에게 그 문자열은 아무 뜻이 없고, 무엇이 잘못됐는지도 말해 주지 않는다.
 *
 * @param body 저장된 본문(`<@id>` 형식)
 * @param idToHandle 계정 id -> 현재 handle
 * @param unknownLabel 모르는 id 를 대신할 라벨
 */
export function renderMentions(
  body: string,
  idToHandle: Map<string, string>,
  unknownLabel = UNKNOWN_ACCOUNT_LABEL,
): string {
  return body.replace(new RegExp(ANY_MENTION_TOKEN_PATTERN, 'g'), (_whole, target: string | undefined, id: string | undefined) => {
    const handle = idToHandle.get(target ?? id ?? '');
    return handle ? `@${handle}` : `@${unknownLabel}`;
  });
}

/** 계정 id 를 지금의 이름으로 바꿀 수 없을 때 대신 쓰는 라벨. `renderMentions`(#271)와 `fillSystemAccount`(#329)가 같은 말을 해야 한다. */
export const UNKNOWN_ACCOUNT_LABEL = '알 수 없음';

/**
 * 시스템 메시지 본문에서 "이 계정"이 들어갈 자리(#329).
 *
 * 서버는 본문에 handle 을 **박지 않는다** — 이것만 남기고 대상은 `meta.accountId` 로
 * 싣는다. 화면이 표시 시점에 지금의 handle 을 찾아 채우므로, `#271` 이후 이름을 바꾸면
 * 과거의 입·퇴장 메시지도 새 이름으로 그려진다.
 *
 * `#271` 의 `<@id>` 토큰을 본문에 쓰지 **않는** 이유: `postMessage` 는 `kind` 와 무관하게
 * 본문의 멘션을 판정하므로, 그 토큰을 본문에 두면 `#322` 가 명시적으로 막은 알림이 다시
 * 나간다. 그래서 멘션 문법과 겹치지 않는 자리표시자를 따로 둔다 — `@` 도 `<` 도 없다.
 */
export const SYSTEM_ACCOUNT_PLACEHOLDER = '{account}';

/**
 * 자리표시자를 지금의 handle 로 채운다(#329).
 *
 * **`@` 를 붙이지 않는다.** 붙이면 `splitMentions` 가 그것을 멘션으로 칠하고, 화면은 알림이
 * 간 것처럼 보인다 — `desktop/src/lib/mention.ts` 가 경계하는 바로 그 거짓말이다
 * (강조된 것이 알림을 보내지 않는다). 시스템 메시지는 사실을 남기는 것이지 부르는 것이 아니다.
 *
 * 자리표시자가 없는 본문은 그대로 돌아온다 — `#322` 가 이미 만든 옛 메시지는 본문에 이름이
 * 박혀 있고 `meta.accountId` 도 없다. 그것을 다시 쓰지 않는 것이 이 이슈의 결정이다.
 */
export function fillSystemAccount(body: string, handle: string | null): string {
  return body.split(SYSTEM_ACCOUNT_PLACEHOLDER).join(handle ?? UNKNOWN_ACCOUNT_LABEL);
}

/**
 * 인용 줄(#592). `> ` 로 시작하는 줄이고, 뒤의 공백 하나까지 표시로 먹는다.
 *
 * **이 판정이 여기 있는 이유:** 인용은 렌더러(데스크탑의 `quote` 블록)와 멘션 파서가 **같은
 * 것**을 인용이라고 불러야 한다. 갈라지면 화면은 인용으로 그리는 줄이 저장 시에는 평문으로
 * 취급되어 그 안의 `@handle` 이 알림을 보낸다 — `#298` 이 코드 블록에서 막은 것과 같은
 * 거짓말이다. 그래서 `desktop/src/lib/markdown.ts` 는 자기 정규식을 갖지 않고 이것을 쓴다.
 *
 * 게으른 이어짐(`> a` 다음 줄의 `b`)은 인용이 아니다. 마크다운 표준은 그것을 인용에 붙이지만
 * 데스크탑 렌더러는 `>` 가 없는 줄에서 인용을 끊으므로(`parseBlocks`), 여기서 표준을 따르면
 * 화면과 판정이 다시 갈라진다.
 */
export const QUOTE_LINE = /^ {0,3}>[ \t]?(.*)$/;

/**
 * **OS 로 열어도 되는 스킴의 전부**(#216). 허용 목록인 것이 핵심이다 — 금지 목록은 새 스킴이
 * 생길 때마다 뚫리고, 뚫린 줄도 모른다.
 *
 * 여기 있는 이유: 이 목록이 링크를 **그리는 쪽**(`desktop/lib/link.ts` 의 `classifyLink`)과
 * 멘션을 **찾는 쪽**(`linkSpans`) 양쪽의 경계다. 사본을 두면 화면이 주소로 칠한 글자를
 * 판정은 멘션으로 읽는 상태가 생기고, 그것이 곧 아래 `linkSpans` 가 막는 사고다.
 */
export const LINK_SCHEMES = ['http:', 'https:'];

/**
 * 이 글자가 본문에서 **링크로 그려지는가**. `classifyLink` 가 target 을 만들 조건과 같다.
 */
export function isDrawnLink(token: string): boolean {
  if (parseMessagePermalink(token)) return true;
  try {
    return LINK_SCHEMES.includes(new URL(token.trim()).protocol);
  } catch {
    return false;
  }
}

/**
 * 링크로 그려지는 구간(2026-09-10). **멘션을 찾지 않는다.**
 *
 * **왜 링크 안은 부름이 아닌가.** `https://x.com/@forge/status/1` 을 붙여넣은 사람은 forge 를
 * 부른 것이 아니다. 그런데 판정이 링크를 모르면 한 번에 두 가지가 일어난다 — forge 의 턴이
 * 뜨고(사람이 시키지 않은 일), `normalizeMentions` 가 주소 한가운데를 `<@id>` 로 바꿔
 * **주소 자체를 깨뜨린다**. 뒤엣것이 먼저 눈에 보이지 않는 것이 이 결함의 성질이다: 화면은
 * `renderMentions` 로 다시 handle 을 그려 넣으므로 주소가 멀쩡해 보인다.
 *
 * **경계를 렌더러와 맞춘다.** 데스크탑은 URL 후보(`urlCandidateRegex`)에서 후행 문장부호를
 * 떼고(`trimTrailingPunctuation`) 열 수 있는 스킴일 때만 링크로 칠한다. 걷어내는 구간이
 * 그것과 같아야 한다 — 넓게 잡으면(`URL_CANDIDATE_SOURCE` 는 `://` 를 요구하지 않는다)
 * `cc:@forge` 같은 평문이 주소로 오인되어 **사람의 부름이 삼켜지고**, 좁게 잡으면 지금처럼
 * 주소 안의 이름이 턴을 띄운다. 그래서 스킴 허용 목록이 판정의 중심에 있다.
 *
 * 마크다운 링크는 **주소만** 걷어낸다: `[@forge](https://x.io)` 의 이름표는 화면에도 글자로
 * 남으므로 부름으로 둔다. 걷어내는 것은 사람이 주소로 보는 것뿐이다.
 */
function linkSpans(body: string): [number, number][] {
  const spans: [number, number][] = [];
  for (const m of body.matchAll(urlCandidateRegex())) {
    const token = trimTrailingPunctuation(m[0]);
    if (!token || !isDrawnLink(token)) continue;
    spans.push([m.index, m.index + token.length]);
  }
  return spans;
}

/**
 * 멘션을 찾을 구간과 그 **원문 위치**. 코드(#298)와 인용 줄(#592)을 뺀 나머지다.
 *
 * 인용 범위를 원문의 **줄 단위로 먼저 잡고** 코드 구간과 교차시킨다. 코드 조각별로 인용을
 * 다시 판정하면 `> 인용 ` + `` `코드` `` + ` @handle` 처럼 인라인 코드가 섞인 인용에서 첫
 * 조각만 인용으로 보이고 뒤가 샌다 — 이 결함의 절반이 그 모양이다.
 */
function mentionRegions(body: string): { text: string; start: number }[] {
  const cut: [number, number][] = [];
  let at = 0;
  for (const line of body.split('\n')) {
    if (QUOTE_LINE.test(line)) cut.push([at, at + line.length]);
    at += line.length + 1;
  }
  /*
    링크는 **줄이 아니라 토큰**이라 인용 줄과 겹칠 수 있다(`> 참고 https://x.com/@forge`).
    아래 루프는 구간이 오름차순·비겹침임을 전제하므로, 두 종류를 합친 뒤 정렬·병합한다 —
    겹친 채로 넘기면 커서가 뒤로 갈 수 없어 한쪽이 조용히 새는 자리가 된다.
  */
  cut.push(...linkSpans(body));
  cut.sort((a, b) => a[0] - b[0]);
  const skip: [number, number][] = [];
  for (const [s, e] of cut) {
    const last = skip[skip.length - 1];
    if (last && s <= last[1]) last[1] = Math.max(last[1], e);
    else skip.push([s, e]);
  }

  const out: { text: string; start: number }[] = [];
  for (const seg of splitCode(body)) {
    if (seg.kind !== 'plain') continue;
    const end = seg.start + seg.text.length;
    let cursor = seg.start;
    for (const [qs, qe] of skip) {
      if (qe <= cursor || qs >= end) continue;
      if (qs > cursor) out.push({ text: body.slice(cursor, qs), start: cursor });
      cursor = Math.max(cursor, Math.min(end, qe));
    }
    if (cursor < end) out.push({ text: body.slice(cursor, end), start: cursor });
  }
  return out;
}

/**
 * 본문에서 멘션을 찾을 평문(#298, #592). 멘션을 찾을 대상은 **이것뿐**이다 — 서버 알림,
 * 데스크탑의 "부를 상대"(#278), 에이전트 교환 판정(`agentExchange.ts`)이 모두 이것을 지난다.
 *
 * 남은 조각을 개행으로 이어 붙인다. 개행은 handle 문자가 아니므로 `MENTION_PATTERN` 의
 * 선행 문자 조건에서 조각의 첫 글자가 `^` 와 같은 자격을 갖는다 — 조각을 따로 훑는 것과
 * 결과가 같고, 걷어낸 자리에서 두 조각이 붙어 없던 멘션이 생기는 일도 없다.
 *
 * 문자열 하나를 돌려주는 이유: 쓰는 곳은 모두 정규식을 한 번 돌릴 평문이 필요할 뿐이다.
 * 각자 세그먼트를 이어 붙이게 두면 그 이어 붙이는 규칙이 다시 두 벌이 된다.
 */
export function mentionScanText(body: string): string {
  return mentionRegions(body).map((r) => r.text).join('\n');
}

/**
 * 채널 전체를 부르는 예약 handle(#225). 문법을 따로 만들지 않는다 — `@channel` 은 평범한
 * 멘션과 **같은** `MENTION_PATTERN` 에 걸리고, 이름만 예약이다. 파서를 갈라 두면 서버와
 * 데스크탑이 서로 다른 것을 멘션이라 부르게 된다.
 *
 * 같은 handle 을 가진 **계정이 있으면 계정이 이긴다.** 사람의 이름이 예약어에 밀리면 그
 * 사람은 영영 불릴 수 없다 — 예약어를 못 쓰는 쪽이 훨씬 가벼운 손해다. 그래서 서버는
 * 계정 조회를 먼저 하고, 그 handle 의 계정이 **없을 때만** 채널 전체로 펼친다.
 */
export const CHANNEL_MENTION_HANDLE = 'channel';

/**
 * 집합(#230)에는 **예약 handle 이 없다.** `@channel` 과 다른 점이 여기다: `@channel` 은
 * 이름 하나가 고정된 뜻을 갖는 예약어지만, 집합은 admin 이 이름을 정하는 저장된 엔티티라
 * 계정과 **같은 네임스페이스**를 쓴다(`HandleGroupRow` 주석). 그래서 문법도 따로 없고
 * 평범한 `MENTION_PATTERN` 에서 잡힌다.
 *
 * `GROUP_MENTION_HANDLE = 'group'` 같은 상수를 두지 않는 이유: 그런 상수가 있으면 `@group`
 * 이 특별한 이름이라는 **거짓 사실**을 코드가 주장하게 된다. 초판에 그 상수가 있었고,
 * 아무 곳에서도 쓰이지 않으면서 두 파일이 import 하고 있었다.
 *
 * 집합과 같은 이름의 계정은 만들 수 없고 그 반대도 안 된다 — 서버가 양쪽에서 막는다
 * (`authRoutes.ts`·`agents.ts`·`handleGroupRoutes.ts`). 그래도 판정 순서는 정해 둔다:
 * **계정이 이긴다**(`services/messages.ts`). 사람의 이름이 집합에 밀리면 그 사람은
 * 영영 불릴 수 없다.
 */

/**
 * 메시지 본문의 글자 수 상한.
 *
 * **한 곳에 두는 이유:** 같은 숫자가 서버 라우트 셋(`messageRoutes`·`channelRoutes`)과 MCP
 * 도구 여섯 곳에 리터럴로 흩어져 있었고, 데스크탑에는 아예 없었다. 화면이 상한을 모르면
 * 사람이 누른 뒤에야 서버가 거절하고, 그 거절은 컴포저에서 조용히 삼켜졌다 — 보내지지도
 * 않고 이유도 없는 상태가 그렇게 나온다. 화면이 **누르기 전에** 막으려면 양쪽이 같은 수를
 * 봐야 한다.
 *
 * **글자 수(UTF-16 code unit)로 센다** — 바이트가 아니다. `z.string().max()` 가 그렇게 세고,
 * 그 셈을 화면이 그대로 따라야 "8000자 남았다"는 표시와 서버의 판정이 어긋나지 않는다.
 */
export const MAX_MESSAGE_BODY_CHARS = 8000;

/**
 * 메시지 하나를 가리키는 링크의 스킴(#178). 문자열을 여기저기서 조립하지 않는다 —
 * 만드는 쪽과 읽는 쪽이 갈라지면 자기가 만든 링크를 자기가 못 여는 상태가 된다.
 *
 * **OS 에 등록하는 URL 스킴이 아니다.** harkroom 는 셀프호스트라 호스트가 인스턴스마다
 * 다르고, 그래서 링크에 호스트를 넣지 않는다 — 이 문자열은 앱 안에서 붙여넣어 여는
 * 좌표이지 브라우저가 넘겨 주는 주소가 아니다.
 */
export const MESSAGE_PERMALINK_PREFIX = 'harkroom://message/';

/**
 * uuid 판정. `parseMessagePermalink` 가 **형식까지** 보게 하는 것이 요점이다 —
 * 접두사만 확인하고 나머지를 통과시키면 사람이 붙여넣은 임의 문자열이 그대로 서버 질의가 된다.
 */
const UUID_PATTERN = /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/;

/** 이 메시지를 가리키는 링크 문자열. */
export function messagePermalink(messageId: string): string {
  return `${MESSAGE_PERMALINK_PREFIX}${messageId}`;
}

/**
 * 링크에서 메시지 id 를 꺼낸다. 링크가 아니거나 uuid 가 아니면 **null** 이다.
 *
 * 앞뒤 공백은 잘라 낸다 — 사람이 복사한 링크에는 줄바꿈이 붙어 오는 일이 흔하고,
 * 그것 때문에 "형식이 틀렸다"고 말하면 거짓말이 된다.
 *
 * **전체 일치만 링크로 본다.** 문장 안에서 링크를 찾아내지 않는다 — 붙여넣기를 가로채는
 * 쪽(#228)이 이 판정을 그대로 쓰기 때문이다. 부분 일치까지 링크로 보면 링크를 **인용**하려고
 * 문장째 붙여넣은 사람이 쓰던 글을 잃고 엉뚱한 곳으로 끌려간다.
 *
 * **이 형식에는 서버·커뮤니티 식별자가 없다(#228).** 지금은 데스크탑이 한 서버만 보므로
 * uuid 하나로 좌표가 되지만, 다중 커뮤니티(#163)가 들어오면 이 링크는 **어느 커뮤니티의
 * 메시지인지 말하지 못한다** — 다른 커뮤니티를 보고 있을 때 붙여넣으면 '사라진 메시지'로
 * 보인다. 지금 형식을 바꾸지 않는 이유: 이미 나간 링크가 있고, 서버를 무엇으로 적을지는
 * #163 계열의 결정이다.
 */
export function parseMessagePermalink(text: string): string | null {
  const trimmed = text.trim();
  if (!trimmed.startsWith(MESSAGE_PERMALINK_PREFIX)) return null;
  const id = trimmed.slice(MESSAGE_PERMALINK_PREFIX.length);
  return UUID_PATTERN.test(id) ? id : null;
}

/**
 * 링크가 가리키는 메시지가 **어디에 있는가**. `GET /messages/:id` 의 응답이 이것을 만족한다
 * (`MessageRow` 가 구조적으로 들어맞는다).
 *
 * 이름을 따로 두는 이유: 링크를 여는 쪽이 실제로 필요한 것은 본문이 아니라 이 두 좌표다.
 * `threadRootId` 가 있으면 스레드 패널까지 열어야 한다 — 답글을 스레드 밖에서 보면 맥락을 잃는다.
 */
export interface MessageLocation {
  channelId: string;
  threadRootId: string | null;
}

/**
 * 한 이모지에 누가 눌렀는지. `count`·`mine` 이 아니라 누른 사람 목록인 이유는 요청자에 따라
 * 값이 달라지면 같은 페이로드를 여러 명에게 브로드캐스트할 수 없기 때문이다.
 * count 는 `accountIds.length`, '내가 눌렀나' 는 `includes(me.id)` 로 클라이언트가 센다.
 */
export interface ReactionRow {
  emoji: string;
  accountIds: string[];
}

/**
 * 클라이언트가 보는 첨부. `storageKey` 와 `uploaderId` 는 **일부러 없다** — 스토리지 키가
 * 새어 나가면 그 자체가 접근 경로가 되고, 업로더는 메시지 작성자와 같으므로 중복이다.
 */
export interface AttachmentRow {
  id: string;
  filename: string;
  contentType: string;
  sizeBytes: number;
  /**
   * 미리보기(아티팩트) 버전이면 있다(`artifact.publish` 가 있는 서버부터). 보통 첨부에는 키가 없다.
   * `latestVersion` 은 목록을 읽은 순간의 값이다 — 새 버전 글이 와도 옛 글은 다시 오지 않는다.
   */
  artifact?: AttachmentArtifactRef;
}

export interface AttachmentArtifactRef {
  artifactId: string;
  version: number;
  latestVersion: number;
  /** 이 글의 버전 제목 — 옛 카드는 그때 이름을 보인다. */
  title: string;
  /** 최신 버전 제목(`artifact.title`). 옛 서버(091 전)는 싣지 않는다. */
  latestTitle?: string;
  /** 이 버전에서 무엇을 고쳤나 한 줄. */
  summary: string | null;
  /** 같은 글에 함께 붙은 표지 그림 첨부. 없으면 글 카드로만 그린다. */
  coverAttachmentId: string | null;
  /**
   * `inline` 이면 글 안 뷰어로 그린다(스크립트 없는 좁은 CSP 로 열린다). null·없음은 지금까지의 시안 카드다.
   * 옛 서버(221 전)는 싣지 않는다.
   */
  display?: 'inline' | null;
  /** 글 안 뷰어 높이 힌트(px, 120~720). 비면 {@link INLINE_VIEWER_DEFAULT_HEIGHT}. */
  height?: number | null;
  /**
   * 글 안 뷰어 폭 힌트(px, 160~1600). 비면 앱의 기본 폭 640(칸이 좁으면 칸 폭). 글 칸보다 넓으면 앱이 글 칸 폭으로 줄인다.
   * 옛 서버(222 전)는 싣지 않는다.
   */
  width?: number | null;
}

/** 글 안 뷰어 높이 힌트의 범위와 기본값(서버 `artifact.publish` 와 같은 값). */
export const INLINE_VIEWER_MIN_HEIGHT = 120;
export const INLINE_VIEWER_MAX_HEIGHT = 720;
export const INLINE_VIEWER_DEFAULT_HEIGHT = 360;
/** 글 안 뷰어 폭 힌트의 범위(서버 `artifact.publish` 와 같은 값). 상한은 저장 울타리일 뿐 — 그리는 상한은 글 칸 폭이다. */
export const INLINE_VIEWER_MIN_WIDTH = 160;
export const INLINE_VIEWER_MAX_WIDTH = 1600;

/**
 * 채널 파일 색인의 한 줄(#232). `AttachmentRow` 에 "어느 메시지에서 왔는가"를 더한 것이다 —
 * 이 화면의 유일한 동작이 '누르면 그 메시지로 간다'(`controller.openMessage`)이므로
 * `messageId` 가 곁가지가 아니라 본체다.
 *
 * 올린 사람은 `uploaderId` 가 아니라 메시지 작성자(`authorId`)로 준다. `AttachmentRow` 가
 * `uploaderId` 를 일부러 뺀 이유가 "업로더는 메시지 작성자와 같으므로 중복"이라는 것이고,
 * 그 판단을 여기서 되돌리면 같은 사실을 두 이름으로 부르게 된다.
 */
export interface ChannelFileRow extends AttachmentRow {
  messageId: string;
  /** 그 메시지의 seq. 최신순 정렬 기준이자 `before` 커서에 그대로 넣는 값이다. */
  messageSeq: number;
  authorId: string;
  /** 첨부가 오간 시각 = 그 메시지의 작성 시각(ISO). 업로드 시각이 아니다. */
  createdAt: string;
}

/** s127 C — 스레드 결과 글의 갈래. 미리보기 > 질문 > 머지 > 보고 차례로 하나만 정한다. */
export type ThreadResultKind = 'artifact' | 'ask' | 'merge' | 'report';

/** 결과 글에 붙은 미리보기 버전 한 장 — 앱이 같은 `artifactId` 의 버전을 접는다. */
export interface ThreadResultArtifact {
  artifactId: string;
  version: number;
  latestVersion: number;
  isLatest: boolean;
}

/** `GET /channels/:id/threads/:rootId/results` 의 한 줄 — 스레드 목록 행에 `result` 를 더한 것. */
export type ThreadResultRow = MessageRow & {
  result: { kind: ThreadResultKind; artifacts: ThreadResultArtifact[] };
};

/**
 * `GET /channels/:id/threads/:rootId/results?before=<seq>&limit=<n>` 의 답(오름차순, 답글만).
 * `limit` 기본 100·최대 500. `hasMore` 면 `nextBefore` 를 다음 `before` 로 넣어 끝까지 넘긴다.
 */
export interface ThreadResultsPage {
  messages: ThreadResultRow[];
  hasMore: boolean;
  nextBefore: number | null;
}

/**
 * 미답 물음 한 마디 — **누가 누구를 기다리는가**(#488 A3-b).
 *
 * 화면의 `waitChain()` 이 이것들을 이어 붙여 `codex → forge → 나` 를 만든다.
 */
export interface OpenAskLink {
  /** 기다리는 쪽 — 그 물음을 낸 계정. */
  waiter: string;
  /** 답해야 하는 쪽. **`null` 은 '사람 아무나'** 다. */
  blockedBy: string | null;
  /** 이 마디가 생긴 시각. 경과("3분째")를 말하는 데 쓴다. */
  askedAt: string;
}

/**
 * 이 종류의 말이 **답글로 세어지는가**(2026-09-09).
 *
 * `progress`·`wake` 는 결과 발화가 아니다 — 화면이 그것을 말풍선이 아니라 상태 한 줄
 * (`ProgressRow`)·대기 줄(`WakeRow`)로 그리고, 러너도 자기 발화로 세지 않는다
 * (`agent/src/prompt.ts::countOwnPostsSince`). 그 기준을 **문장 하나**로 둔다.
 *
 * 서버의 SQL(`services/messages.ts::THREAD_STATS`)은 이 함수를 부를 수 없어 같은 목록을
 * `kind NOT IN ('progress','wake')` 로 적는다. 종류가 늘면 두 자리를 함께 고쳐야 하므로
 * 그 쪽 주석이 이 함수를 가리킨다.
 */
export function countsAsReply(kind: MessageRow['kind']): boolean {
  return kind !== 'progress' && kind !== 'wake';
}

/**
 * 뿌리의 **답글 수**(`replyCount`)에 드는 글인가 — 서버 `thread_stat.human_reply_count`(마이그 239)와 같은 기준이다:
 * 결과 발화이고 작업 로그 칸(`work`)이 아닌 글. 칸을 모르는 글(옛 서버)은 센다.
 */
export function countsInReplyTotal(m: Pick<MessageRow, 'kind' | 'lane'>): boolean {
  return countsAsReply(m.kind) && m.lane !== 'work';
}

/** 글의 칸 표지 값(`message.lane`, 마이그레이션 224의 check 와 같은 목록). */
export type MessageLane = 'human' | 'work';

export interface MessageRow {
  id: string;
  seq: number;
  channelId: string;
  threadRootId: string | null;
  authorId: string;
  body: string;
  /**
   * `'wake'` 는 에이전트가 자기를 나중에 깨우려고 걸어 둔 **대기 줄**이다(#533 후속).
   * 결과 발화가 아니므로 `progress` 와 같은 취급을 받는다 — 러너의 발화 판정에서
   * 세지 않는다(agent/src/prompt.ts::countOwnPostsSince).
   */
  kind: 'user' | 'system' | 'progress' | 'wake';
  meta: Record<string, unknown>;
  createdAt: string;
  /** 수정된 적이 없으면 null. */
  editedAt: string | null;
  /**
   * A2UI 선언형 그림 답(`a2ui.ts` 의 `HarkroomUiPayload` 꼴) — 서버가 저장할 때 크기·스키마·구조를 본 값이다.
   * 그림이 없거나 지운 글이면 null. 그리는 쪽은 다시 검사한 뒤에 그린다(옛 서버 응답에는 칸이 없다).
   */
  ui?: unknown[] | null;
  /**
   * 읽을 때 서버가 계산하는 출처 도장(카드 B, Q1) — DB 에 저장하지 않는다. 옛 서버 응답에는 없다(= null).
   * `'agent'` 면 그림은 `ui`, server_* 면 `cardUi` 다.
   */
  uiOrigin?: 'agent' | 'server_choice' | 'server_grant' | null;
  /** server_* 카드의 A2UI 트리(읽을 때 투영). 없거나 틀리면 화면은 옛 카드를 그린다(B6). */
  cardUi?: unknown[] | null;
  /** 아무도 안 눌렀으면 빈 배열. 필드가 없는 것과 구분해야 UI 가 분기할 필요가 없다. */
  reactions: ReactionRow[];
  /** 첨부가 없으면 빈 배열. 사용자가 고른 순서를 지킨다. */
  attachments: AttachmentRow[];
  /**
   * 스레드 루트에만 있음. **화면이 답글로 그리는 것**의 수 — `progress`·`wake` 는 세지
   * 않는다(`kind` 주석의 같은 기준).
   *
   * 예전에는 전부 셌다. 그때는 진행도 말풍선으로 흘렀으니 수와 화면이 맞았는데, 진행이
   * 상태 한 줄로 접히고(`ProgressRow`) 대기가 대기 줄이 된(`WakeRow`) 뒤로는 **"답글 2개"
   * 를 눌러 열면 말풍선이 하나뿐**이었다. 세는 것과 그리는 것이 갈라지면 사람은 화면을
   * 못 믿는다.
   */
  replyCount: number | null;
  /**
   * 스레드 루트에만 있음. 루트에 달린 것 **전부**의 수 — `progress`·`wake` 를 포함한다.
   *
   * `replyCount` 와 나뉘어 있는 이유는 둘이 **다른 질문**에 답하기 때문이다:
   * `replyCount` 는 *"읽을 말이 몇 개인가"*(사람에게 보이는 글자), 이것은 *"이 스레드에
   * 무언가 달렸는가"*(요약 줄과 스레드 진입점을 세울지)다. 진행만 있는 스레드에서 이
   * 값이 없으면 요약 줄이 통째로 사라지고, 그 줄에 얹힌 `작업 중` 배지도 함께 사라져
   * 열어 보지 않은 스레드가 도는지 끝났는지 알 수 없게 된다.
   */
  activityCount: number | null;
  /** 스레드 루트에만 있음. 마지막 답글 시각. `replyCount` 와 같은 기준으로 센다 —
   * 진행·대기 줄의 시각은 답글 시각이 아니다(그 시각은 `ProgressRow` 가 따로 말한다). */
  lastReplyAt: string | null;
  /** 스레드 루트에만 있음. 답글 작성자 목록 (중복 없음). */
  participantIds: string[] | null;
  /**
   * 스레드 상태의 **재료**(Task 6 Step 2). 이 필드들이 한 덩이로 움직인다 — 서버가 판정하지
   * 않고 사실만 싣는다.
   *
   * **왜 판정이 아니라 재료인가:** 판정은 화면의 순수 함수 `threadState()` 하나가 하고,
   * 그 함수의 축 하나인 **러너 생존은 클라이언트만 안다**(소켓이 끊긴 '모른다'와 정말 죽은
   * 것을 서버는 구분해 줄 수 없다). 서버가 상태를 계산해 실으면 같은 5단이 두 벌이 되고,
   * 둘은 반드시 갈라진다.
   *
   * **왜 이것이 필요한가:** 답글은 스레드를 열 때만 로드되므로 채널 목록에는 루트만 있다.
   * 그 상태로 판정을 걸면 **열어 보지 않은 스레드가 전부 '끝남'으로 보인다** — 화면이
   * 사람에게 하는 거짓말이다. 이 다섯 필드가 그 구멍을 메운다.
   *
   * `replyCount` 와 같은 규약으로 **스레드 루트에만 있고 답글에서는 null** 이다. 또한 메시지
   * 하나를 내주는 경로(POST·PATCH·링크·핀·검색)에서도 null 이다 — 그 자리들은 스레드를
   * 요약하는 자리가 아니다.
   */
  /** 미답 물음 중 '사람 아무나'(`ask.to.kind === 'human'`)에게 간 것의 수. */
  openAskHumanCount: number | null;
  /** 미답 물음 중 특정 계정에게 간 것들의 수신자 id. 중복 없음. */
  openAskAccountIds: string[] | null;
  /**
   * 미답 물음의 **마디들** — `누가 → 누구를` 기다리는가(#488 A3-b).
   *
   * **왜 `openAskAccountIds` 로는 부족한가:** 그 배열은 '답해야 하는 쪽'만 모은 집합이라
   * **누가 물었는지가 지워진다.** 대기 사슬은 `codex → forge → 나` 처럼 마디를 이어
   * 붙이는 것이라 짝이 필요하다 — 집합만으로는 어느 물음이 어느 물음에 이어지는지
   * 복원할 수 없다.
   *
   * **왜 메시지를 통째로 싣지 않는가:** 화면이 이 사슬에서 실제로 쓰는 것은 셋뿐이다 —
   * 두 계정과 **가장 오래된 마디의 시각**(경과를 말하는 자리). 답글 본문까지 실으면
   * 채널 목록 응답이 스레드 수만큼 부풀고, 그 대부분은 그려지지 않는다.
   *
   * `blockedBy` 가 `null` 인 것은 **'사람 아무나'** 다 — `openAskHumanCount` 와 같은
   * 구별이며, 같은 이유로 계정 id 로 대신 채우지 않는다.
   *
   * 순서는 **낸 순**(`seq`)이다. 사슬은 가장 최근 물음에서 출발하므로 화면이 뒤에서
   * 집는다.
   */
  openAskLinks: OpenAskLink[] | null;
  /**
   * 안 풀린 `account_gate` 실패(`FailureMeta.failure.code`)의 **차례 주인들**(2026-10-02) —
   * 하네스가 계정 설정 확인 화면에 서서 그 사람의 선택을 기다린다. 화면은 `openAskAccountIds`
   * 와 같이 "이것이 내 차례인가"를 여기서 가른다(Inbox 내 차례). 해소 규칙은 `unresolvedFailureCount`
   * 와 같다. **선택 필드다** — 이 칸을 모르는 옛 서버·픽스처는 없다로 읽는다.
   */
  openGateAccountIds?: string[] | null;
  /**
   * 이 스레드에 실패(`meta.kind === 'failure'`)가 **몇 번 있었는가**. 0 이면 없다.
   *
   * **누적이다 — 상태가 아니다.** 화면이 이것으로 '막힘'을 칠하면 한 번 실패한 스레드는
   * 그 뒤에 에이전트가 다시 붙어 잘 돌고 있어도 **영원히 붉다.** 판정에 쓸 것은
   * 아래 `unresolvedFailureCount` 다. 이 값은 옛 서버와의 하위호환으로만 남아 있다.
   */
  failureCount: number | null;
  /**
   * 그중 **아직 안 풀린** 실패의 수.
   *
   * 실패는 사람이 손으로 지우는 것이 아니라 **에이전트가 다시 움직이면 풀린다** — 그래서
   * "그 실패보다 뒤에 에이전트의 말이 있는가"로 센다. 에이전트의 말이란 진행 설명·완료
   * 보고이거나, **그 실패를 낸 계정 자신의 아무 말**이다(마지막 답을 평범한 글로 내는
   * 러너가 있다). 사람이 "왜 안 돼?"라고 되묻는 것은 풀지 않는다 — 그때야말로 막힌 것이
   * 맞기 때문이다.
   *
   * `null` 인 경우가 두 가지이고 **뜻이 다르다**: 답글 행이라 요약할 자리가 아니거나,
   * 이 필드를 모르는 **옛 서버**다. 후자에서 화면은 `failureCount` 로 물러난다 — 해소를
   * 모를 때는 실패를 숨기는 쪽보다 남기는 쪽이 안전하다.
   */
  unresolvedFailureCount: number | null;
  /**
   * 그중 **자격 줄 때문에** 막힌 것의 수(s307 ④) — `failure.code` 가 `provider_lane` 이고 `laneCode` 가 자격 계열
   * (`credential_blocked`·`wrong_channel`·`combo_*`)인 실패. 해소 규칙은 `unresolvedFailureCount` 와 같다.
   * 사람이 자격 줄을 고치면 풀리는 막힘이라 따로 센다. **선택 필드다** — 이 칸을 모르는 옛 서버·픽스처는 없다로 읽는다.
   */
  credentialFailureCount?: number | null;
  /**
   * 스레드의 **마지막 말**의 종류. `'progress'` 일 때만 '도는 중'일 수 있다 —
   * 실제로 도는지는 `lastAuthorId` 의 생존을 아는 클라이언트가 판정한다.
   */
  lastKind: 'user' | 'system' | 'progress' | null;
  /** 그 마지막 말의 저자. 생존을 물어볼 대상이다. */
  lastAuthorId: string | null;
  /**
   * 스레드 상태(D안, `threadStatus.ts`). 루트에만, 언제나 하나. 판정 결과 **데이터**다 — 화면에 보이는
   * 것은 서버가 같은 상태를 `reactions` 에 진짜 리액션(주인 에이전트 이름, 끝남 ✅ 포함)으로 단 것이다
   * (108). 화면은 이것으로 그 칩이 상태 리액션인지 가르고(누르면 토글되지 않음), 이유(`reason`)를 보인다.
   * 답글 행·옛 서버는 키가 없거나 `null` 이다.
   */
  statusReaction?: import('./threadStatus.js').ThreadStatusReaction | null;
  /**
   * 스레드 계획판 진행률(P5). **청중 기준**으로 센다 — 연결 그룹은 이 채널 청중이 다 볼 수 있는 자식만 열고 나머지는 볼 수
   * 없음으로 센다(`thread.plan.changed` 의 progress 와 같은 값). 그래서 보는 사람마다 다르지 않고 채널 목록 칩에 그대로 쓴다.
   * 계획이 없는 루트는 `null`. **키가 없으면 모른다** — 답글 행, 한 줄만 답하는 경로(POST·PATCH·실시간 갱신), 옛 서버.
   * 화면은 키가 없는 갱신이 오면 앞서 받은 값을 지킨다.
   */
  planProgress?: ThreadPlanProgress | null;
  /**
   * 스레드 제목(마이그 250) — 루트에만. 에이전트가 처음 한 번 적은 제목(`agent`, 고정)과 사람이 고친 제목(`manual`).
   * 보이는 제목은 「manual > 계획판 목표 > agent > 첫 글 규칙 제목」 순으로 화면이 고른다. **키가 없으면 모른다**
   * (제목 없는 루트·답글 행·옛 서버) — 화면은 키가 없는 갱신이 오면 앞서 받은 값을 지킨다.
   */
  threadTitle?: ThreadTitle | null;
  /**
   * 작업 기록(답글 수에 안 드는 줄)의 처음·끝 시각. 채널 목록(`GET /channels/:id/messages`)의 머리 행에만, 기록이 있을 때만 실린다 —
   * 웹소켓으로 오는 행에는 없으니 앱은 앞 값을 지킨다.
   */
  workLog?: { firstAt: string; lastAt: string };
  /** 스레드 답을 채널에도 함께 올린다(#231). threadRootId 가 없으면 이 값은 항상 false 다. */
  alsoInChannel: boolean;
  /**
   * 글의 칸 표지(마이그레이션 224) — 채팅(사람 칸)과 작업 로그를 가른다. `human` 은 사람이 읽을 글, `work` 는 작업 로그.
   * 표지 없는 글(이 칸이 생기기 전 글, 표지를 찍지 않는 판이 쓴 글)은 `null` 이고 옛 서버는 키가 없다 — 둘 다
   * 「모른다」이니 화면은 지금 규칙 그대로 다룬다.
   */
  lane?: MessageLane | null;
  /**
   * 지워진 시각. **거의 언제나 `null` 이다** — 지워진 메시지는 목록·검색·링크에서 아예
   * 빠지기 때문이다. 예외가 하나 있고, 이 필드가 있는 이유가 그것이다:
   * **답글이 남은 스레드 머리**는 지운 뒤에도 목록에 한 행 남는다(자리표시자).
   *
   * 그 행에는 본문·meta·첨부·리액션이 **없다**(서버가 뗀다). 그래서 화면은 "본문이 비었다"
   * 로는 자리표시자를 알아볼 수 없고(첨부만 올린 메시지도 본문이 비어 있다) 이 필드로
   * 판정한다 — 값이 있으면 "삭제된 메시지" 한 줄과 스레드로 들어갈 문만 그린다.
   */
  deletedAt: string | null;
}

/**
 * 부름의 결과를 싣는 응답 헤더(Task 8 Step 2) — **누구를 불렀는가**.
 *
 * 서버는 `postMessage` 에서 `notified` 를 이미 계산하지만 지금까지 inbox 이벤트를 쏘는 데만
 * 쓰고 버렸다. 그래서 `@channel` 이나 집합을 부른 사람이 "셋을 불러 둘만 깼다"를 말할 자료가
 * 화면에 없었다.
 *
 * **왜 본문이 아니라 헤더인가.** `POST /channels/:id/messages` 의 응답 본문은 `MessageRow`
 * **그 자체**이고, 데스크탑은 그것을 그대로 `upsertMessages` 로 스토어에 넣는다
 * (`controller.ts::send`). 본문에 `notified` 를 형제 키로 얹으면 그 값이 스토어의
 * `MessageRow` 로 흘러들어, WebSocket 으로 오는 같은 메시지(그 키가 없다)와 모양이 달라진다 —
 * 같은 한 줄이 어느 경로로 왔느냐에 따라 다른 값을 갖는 것은 조용한 결함의 씨앗이다.
 * 반대로 응답을 `{ message, notified }` 봉투로 바꾸는 것은 기존 응답 모양을 깨는 일이라
 * 서버 테스트 41 개와 클라이언트가 함께 무너진다.
 *
 * 헤더는 **본문 밖**이라 둘 다 피한다: `MessageRow` 는 한 글자도 넓어지지 않고, 지금 본문만
 * 읽는 호출부는 그대로 돈다. `attachmentRoutes`·`avatarRoutes` 가 이미 응답의 부수 사실을
 * 헤더로 싣는 선례다.
 *
 * MCP 쪽은 응답이 이미 `{ message }` **봉투**라 사정이 다르다 — 거기서는 `notified` 를
 * 형제 키로 둔다(`MessageRow` 를 오염시키지 않으면서 JSON 하나로 끝난다).
 */
export const NOTIFIED_HEADER = 'x-harkroom-notified';

/**
 * 부른 사람의 **총수**를 싣는 헤더. `NOTIFIED_HEADER` 가 잘렸을 때 화면이 "외 N 명"을 말할
 * 수 있게 한다.
 *
 * **왜 수를 따로 싣는가:** `@channel` 은 그 채널을 볼 수 있는 계정 **전부**를 부를 수 있어
 * 명단에 상한이 없다. 그런데 HTTP 헤더는 전체가 16KB(Node 기본값)를 넘으면 응답 자체가
 * 깨지고, uuid 하나가 37 바이트라 수백 명이면 그 선에 닿는다. **명단을 자르되 수는 정확히**
 * 두는 것이 이 두 헤더의 분업이다 — 잘린 명단만 있으면 화면이 조용히 적은 수를 말한다.
 */
export const NOTIFIED_COUNT_HEADER = 'x-harkroom-notified-count';

/**
 * `NOTIFIED_HEADER` 에 실을 id 의 최대 개수. 37 바이트 × 100 ≈ 3.7KB 로, 다른 헤더와 합쳐도
 * 16KB 한계에 여유가 있다. 화면이 이름을 그리는 것은 어차피 앞의 몇 명뿐이고 나머지는
 * `NOTIFIED_COUNT_HEADER` 의 수로 말한다.
 */
export const NOTIFIED_HEADER_MAX_IDS = 100;

/**
 * 수정으로 새 멘션을 넣었는데 **부르지 않았을 때** 그 이유를 싣는 헤더(`PATCH /channels/:id/messages/:messageId`).
 * 값은 `MentionEditSkipReason` 이다. 헤더가 없으면 수정으로 부를 것이 없었거나 불렀다는 뜻이다 —
 * 부른 사람은 `NOTIFIED_HEADER` 가 말한다. 조용히 사라지지 않게 화면이 이 헤더로
 * *"수정으로는 부르지 않았다 — 새 글로 불러 달라"* 를 그린다.
 */
export const MENTION_EDIT_SKIPPED_HEADER = 'x-harkroom-mention-edit-skipped';

/**
 * 프로필 사진의 **원본에서 고른 자리**(사진 맞추기). 걸려 있는 아바타는 앱이 이 자리를 512px 정사각형으로
 * 잘라 올린 결과이고, 이 값은 다음에 다시 맞출 때 원본 위에서 같은 자리로 시작하려고 남긴다.
 *
 * 값은 **원본 크기에 대한 비율**이다(픽셀이 아니다): `x`·`y` 는 왼쪽 위 모서리를 원본 폭·높이로 나눈 값,
 * `size` 는 정사각형 한 변을 원본의 **짧은 변**으로 나눈 값(0 초과 1 이하). 비율로 두는 이유: 서버는 원본의
 * 픽셀 크기를 모르고(판정은 앞 12바이트뿐이다), SVG 처럼 그릴 때 크기가 정해지는 원본에도 같은 뜻이 선다.
 */
export interface AvatarCrop { x: number; y: number; size: number }

/**
 * 원본 바이트(`GET /accounts/:id/avatar/source`)에 **원본 첨부 id 와 자른 자리**(`AvatarSourceMeta` JSON)를 싣는 헤더.
 * 바이트와 자리가 한 응답에 와야 「원본은 새 것인데 자리는 옛 것」인 순간이 없다. id 가 있어야 다시 맞출 때 원본을 새로
 * 올리지 않고 같은 첨부를 다시 가리킨다. CORS `exposedHeaders` 에 있어야 앱이 읽는다.
 */
export const AVATAR_SOURCE_HEADER = 'x-harkroom-avatar-source';

/** `AVATAR_SOURCE_HEADER` 의 값. `crop` 은 원본만 있고 자리가 없을 때 null 이다. */
export interface AvatarSourceMeta { attachmentId: string; crop: AvatarCrop | null }

/** `too_old`: 작성 뒤 `MENTION_EDIT_WINDOW_MS` 가 지났다 · `agent_author`: 에이전트가 쓴 글이다(사람의 글만 수정으로 부른다). */
export type MentionEditSkipReason = 'too_old' | 'agent_author';

/** 수정으로 멘션을 부를 수 있는 기한 — 작성 뒤 24시간(소유자 승인 D2). 그 뒤의 수정은 저장만 한다. */
export const MENTION_EDIT_WINDOW_MS = 24 * 60 * 60 * 1000;

/**
 * 선택 요청의 수신자 — **누가 답해야 진행되는가**.
 *
 * `'human'` 은 특정 사람이 아니라 **사람 아무나**다. 스레드에 사람이 여럿 있어도 먼저 고른
 * 사람이 이기고, 그것이 이 제품의 규칙이다(누가 고를지 지정하는 것은 이 어휘가 답할 문제가
 * 아니다 — 그렇게 하고 싶으면 `account` 로 사람의 accountId 를 싣는다).
 *
 * **왜 합 타입인가:** `accountId?: string` 하나로 두면 "없음"이 두 뜻이 된다 —
 * '사람 아무나'와 '아직 안 정했다'. 화면은 그 둘을 다르게 그려야 하는데(전자는 강조,
 * 후자는 그릴 수 없다) 필드 하나로는 구별이 안 된다.
 */
export type AskAudience =
  | { kind: 'human' }
  | { kind: 'account'; accountId: string };

/** 선택지 하나. `id` 는 답을 기록할 때 쓰는 열쇠이므로 한 요청 안에서 유일해야 한다. */
export interface AskOption {
  id: string;
  label: string;
  /** 고르기 전에 읽는 한 줄 — "되돌리기 쉽다" 같은 판단 근거. 없어도 된다. */
  hint?: string;
  /**
   * 물어본 쪽이 **추천하는** 선택지(2026-10-10, 묶음 카드 P1). 한 물음에 하나만 쓴다. 묶음 카드의
   * 「남은 n개 추천대로」가 이것을 고른다 — 추천이 없거나 둘 이상이면 그 줄은 일괄 처리에서 빠진다.
   */
  recommended?: boolean;
}

/**
 * 선택 요청(`message.ask`). 에이전트가 갈림길에서 선택지를 내놓고, 수신자가 고르면 그 즉시
 * 진행된다 — 사람이 다시 타이핑하지 않는 것이 이 어휘의 존재 이유다.
 *
 * **`to` 를 옵셔널로 두지 않는다.** 없는 수신자를 화면이 '사람 아무나'로 해석해야 하는데,
 * 그 해석을 화면마다 반복하면 갈라진다. 보내는 쪽이 항상 정하게 한다 — 그래야 "모든 선택지가
 * 강조를 받는" 버전이 한 번도 배포되지 않는다(규칙 04).
 *
 * **답은 원본을 고치지 않는다.** 고른 결과는 `answeredWith`/`By`/`At` 로 덧붙고, 본문과
 * `editedAt` 은 그대로다 — 사람이 글을 고친 것이 아니기 때문이다.
 *
 * ## 답하지 않는 것도 하나의 끝이다 (`closedAt`)
 *
 * 물음이 닫히는 길이 **고르기 하나뿐이었다**(소유자 보고, 2026-09-09): 그 작업을 그만두기로
 * 한 사람에게는 남은 수단이 그 메시지를 **지우는 것**뿐이었고, 지우면 무엇을 물었는지까지
 * 사라진다. 턴을 중단해도(#686) `meta.ask` 는 그대로여서 대기 줄이 물어본 턴보다 오래 살았다.
 *
 * **`answeredWith` 와 다른 필드인 이유**: 고른 것과 안 고른 것은 다른 사실이고, 화면·집계·
 * 러너가 그 둘을 다르게 대접해야 한다. 하나로 뭉치면(예: `answeredWith: null` + 어떤 표시)
 * "무엇으로 정해졌나"에 답할 수 없는 값이 그 자리에 앉는다.
 */
export interface AskMeta {
  kind: 'ask';
  ask: {
    /** 무엇을 묻는지. 본문에 이미 적혀 있으면 생략한다 — 같은 말을 두 번 그리지 않는다. */
    prompt?: string;
    options: AskOption[];
    to: AskAudience;
    /** 고른 옵션의 `id`. 없으면 아직 아무도 답하지 않았다. */
    answeredWith?: string;
    /** 고른 계정. 사람일 수도 에이전트일 수도 있다. */
    answeredBy?: string;
    answeredAt?: string;
    /** **답하지 않기로 한** 시각. 있으면 이 물음은 열려 있지 않다(고른 것은 없다). */
    closedAt?: string;
    /** 그렇게 정한 계정. */
    closedBy?: string;
    /**
     * 왜 닫혔는가. 화면이 문장을 고르는 자리다.
     *
     * - `declined` — 「답하지 않기」를 눌렀다(2026-09-09).
     * - `replied` — 답할 수 있는 사람이 카드를 누르지 않고 **같은 스레드에 글을 썼다**(2026-10-09,
     *   선택 카드 A′). 사람이 말한 순간 차례는 물어본 쪽으로 넘어가므로, 카드가 열린 채 🙋 를
     *   세우면 거짓말이다. 고를 길은 남는다 — 이 사유로 닫힌 카드는 늦게 골라도 받는다
     *   (`answeredWith` 가 닫힘보다 강하다는 서버 규칙 그대로). 어느 글인지는 `replyMessageId`.
     * - `superseded` — 물어본 쪽이 같은 스레드에 새 카드를 내며 이것을 대신했다(`supersededBy`).
     * - `expired` — 권한 요청 카드의 요청이 시한(24시간)을 넘겨 서버가 닫았다(2026-10-19). 결정은 더 받지 않는다 —
     *   에이전트가 다시 청해야 한다. 거울은 원본의 사유를 그대로 옮긴다.
     *
     * - `held` — 사람이 「지금은 안 고름(보류)」을 눌렀다(2026-12-05). 물음은 닫히지만 카드는 남고, `replied` 처럼
     *   늦게 골라도 받는다(「그래도 고르기」). 사람 앞 보통 선택 카드에서만 된다.
     *
     * **모르는 값이 와도 닫힌 것은 닫힌 것이다**(`isAskOpen` 은 `closedAt` 만 본다) — 옛 화면은
     * 새 사유를 `declined` 문장으로 그릴 뿐 열린 카드로 되살리지 않는다.
     */
    closedReason?: 'declined' | 'replied' | 'superseded' | 'expired' | 'held';
    /** `closedReason: 'replied'` 일 때 카드를 닫은 사람 글의 id. 화면이 인용 한 줄을 여기서 찾는다. */
    replyMessageId?: string;
    /** `closedReason: 'superseded'` 일 때 이 카드를 대신한 새 카드의 id. */
    supersededBy?: string;
    /**
     * **거울 카드**면 원본 물음의 메시지 id(2026-09-29). 관리 에이전트가 담당 에이전트의 사람
     * 앞 물음을 다른 채널에 같은 선택지로 다시 세울 때 쓴다. 사람이 어느 쪽을 누르든 서버가
     * 원본에 그 사람 이름으로 적고, 열린 거울들을 같은 결과로 닫는다 — 정본은 언제나 원본이다.
     * 없으면 보통 물음이다.
     */
    mirrorOf?: string;
    /**
     * **되돌릴 수 없는 결정**이라고 물어본 쪽이 밝혔다(2026-10-10, 묶음 카드 P1) — 머지·배포·비밀·권한 같은 것.
     * 묶음 카드의 「추천대로 일괄」은 이 줄을 서버가 뺀다. 표시가 없어도 서버가 따로 판정한다(`askBundles.ts`).
     */
    irreversible?: boolean;
    /** `closedReason: 'replied'` 인데 그 글이 **다른 스레드**(묶음 카드의 PM 스레드)에 있을 때 관리 에이전트가 옮긴 요지. */
    replyNote?: string;
    /**
     * `replyNote` 를 **쓴** 계정 — 묶음 카드를 세운 관리 에이전트다(security n1, #1280). 닫은 이름(`closedBy`)은 근거 글을 쓴
     * 사람이지만 요지는 에이전트가 옮긴 말이다. 화면은 이것으로 「○○ 요약」이라고 밝힌다.
     */
    replyNoteBy?: string;
    /**
     * 사람이 이 줄을 **골라 누르지 않은** 답의 표지(security F1, #1280). `bundle_bulk` = 묶음 카드의 「추천대로 일괄」.
     * `chat` = 사람이 카드를 누르지 않고 글로 답해 서버가 선택지를 골랐다(P5). 표지가 있는 답은 머지·비밀 래퍼의 "사람이 띄운 턴"에서 빠진다.
     */
    answeredVia?: 'bundle_bulk' | 'chat' | null;
    /**
     * 사람이 선택지를 고르지 않고 **이 카드에 직접 쓴 답**(소유자 결정 2026-11-04). 그때 `answeredWith` 는 `ASK_TEXT_OPTION_ID` 다 —
     * 답이 있다는 판정(`answeredWith != null`)이 서버 SQL·화면·러너 곳곳에 있어 그 뜻을 그대로 쓴다. 스레드 글이 아니라서
     * 같은 스레드의 다른 카드를 닫지 않는다(`closeAsksByReply` 는 글에서만 돈다). 평문이다 — 마크다운·멘션으로 해석하지 않는다.
     * **원본에만 있다.** 거울은 다른 청중의 채널에 설 수 있어 `answeredWith`·`answeredBy` 만 옮긴다 — 거울에서 글을 읽으려면 원본(`mirrorOf`)을 연다.
     */
    answeredText?: string;
  };
}

/**
 * **묶음 카드**의 줄 하나(2026-10-10, 선택 카드 P1). 관리 에이전트가 여러 에이전트의 사람 앞 카드를
 * 자기 스레드의 카드 하나에 줄로 모은다. 줄은 원본 카드(`rootId`)를 가리킬 뿐이고 **상태는 싣지 않는다** —
 * 답·닫힘은 원본에서 읽는다(정본은 하나다, 거울과 같은 규칙). `prompt`·`options` 는 모을 때의 사본이다.
 *
 * `link` 는 권한 요청·머지 거절 카드 표지이고 **옛 앱용**이다 — 사본에 대상·이유가 다 실리지 않아 옛 앱은 그 줄을 「원 스레드에서
 * 정하기 →」 링크로만 그린다. 새 앱은 원본을 읽어 카드를 펼쳐 줄에서 바로 정한다(`ask-bundle/answer` 가 원 카드와 같은 판정을 부른다).
 */
export interface AskBundleItem {
  rootId: string;
  askerId: string | null;
  channelId: string;
  threadRootId: string | null;
  prompt: string;
  options: AskOption[];
  link?: boolean;
}

export interface AskBundleMeta {
  kind: 'askBundle';
  askBundle: { items: AskBundleItem[] };
}

/** 묶음 카드 한 장에 담는 줄의 상한. 넘치면 새 묶음을 연다 — 스무 줄이 넘으면 한 카드로 읽히지 않는다. */
export const ASK_BUNDLE_MAX_ITEMS = 20;

/** `meta` 가 묶음 카드인지 판정한다. `readAskMeta` 의 판례 그대로 — 못 알아보면 null(화면은 본문만 그린다). */
export function readAskBundleMeta(meta: Record<string, unknown> | null | undefined): AskBundleMeta['askBundle'] | null {
  if (!meta || meta.kind !== 'askBundle') return null;
  const bundle = meta.askBundle as AskBundleMeta['askBundle'] | undefined;
  if (!bundle || typeof bundle !== 'object' || !Array.isArray(bundle.items)) return null;
  if (!bundle.items.every((i) => i && typeof i.rootId === 'string' && Array.isArray(i.options))) return null;
  return bundle;
}

/**
 * 이 물음이 **아직 누군가를 막고 있는가.** 답도 없고 닫히지도 않았을 때만 참이다.
 *
 * 서버 SQL·화면·러너가 같은 판정을 써야 해서 여기 둔다 — SQL 은 이 함수를 부를 수 없어
 * 같은 문장을 다시 적으므로(`THREAD_STATE_FACTS`), **필드가 늘면 두 자리를 함께 고친다.**
 */
export function isAskOpen(ask: AskMeta['ask']): boolean {
  return ask.answeredWith == null && ask.closedAt == null;
}

/** 선택지 개수의 경계. 하나면 선택이 아니고, 여섯이면 읽히지 않는다. */
export const ASK_MIN_OPTIONS = 2;
export const ASK_MAX_OPTIONS = 5;

/** 직접 쓴 답의 `answeredWith`(`AskMeta.ask.answeredText`). 선택지 id 로는 쓸 수 없다(`message.ask` 가 거절한다). */
export const ASK_TEXT_OPTION_ID = '__text__';
/** 직접 쓴 답의 글자 수 상한. 이보다 긴 답은 스레드 글로 쓴다. */
export const ASK_TEXT_MAX_CHARS = 2000;

/**
 * 이 카드가 직접 쓴 답을 받는가. **서버가 세운 카드는 받지 않는다** — 권한 요청·머지 거절·연쇄 백스톱의 선택지는 곧 서버가 할
 * 결정이라, 고르지 않은 답이 끼면 그 결정을 말할 수 없다. 화면과 서버가 같은 판정을 쓰려고 여기 둔다.
 * **서버가 카드를 새로 세우면 그 표지를 여기 더한다** — 빼면 그 카드가 직접 쓴 답을 받는다.
 */
export function askTakesText(meta: Record<string, unknown> | null | undefined): boolean {
  if (!meta) return false;
  return meta.permissionRequest === undefined && meta.permissionMirror === undefined
    && meta.mergeDenial === undefined && meta.chainBackstop === undefined && meta.deviceWaitCard === undefined;
}

/**
 * 고르지 않고 닫을 수 있는 카드인가 — 꺼진 기기를 기다리는 일의 물음(`deviceWaitCard`)은 서버가 닫기를 받지 않는다(「그만두기」가 선택지에 있다).
 */
export function askClosable(meta: Record<string, unknown> | null | undefined): boolean {
  return meta?.deviceWaitCard === undefined;
}

/**
 * 대기 줄(wake)의 meta — 에이전트가 걸어 둔 예약의 **시각**을 싣는다(마이그레이션 040).
 *
 * 왜 본문에 "15:20 에 다시 봅니다" 로 굽지 않는가: 그렇게 만든 문자열은 서버의 시간대에
 * 고정되고, 다른 시간대에서 읽는 사람에게 거짓이 된다. 서버는 사실(ISO 시각)만 싣고
 * 읽는 쪽이 자기 시간대로 읽는다 — 이 저장소가 판정과 표시를 나누는 방식 그대로다.
 */
export interface WakeMeta {
  kind: 'wake';
  /**
   * `watch`: 이어지는 감시의 한 고리(2026-10-31) — 깨어난 턴이 다음 예약도 끝 보고도 없이 끝나면 러너가
   * 실패 줄을 남긴다. true 일 때만 실린다.
   *
   * `origin`: 감시 사슬을 **시작한 지시**의 메시지 id(2026-11-02, `watch` 가 참일 때만). 깨어난 턴은 새 세션이라
   * 사유 한 줄만 받는다 — 실측: 3회차 턴이 "3회 하고 3회차에 끝을 알려라" 는 첫 지시를 몰라 아무것도 하지 않고
   * 멈췄다. 서버가 같은 채널·같은 스레드의 지운 적 없는 사람/에이전트 글만 싣고(본문은 싣지 않는다), 다음 고리는
   * 앞 고리의 값을 물려받아 언제나 첫 지시를 가리킨다. 러너가 그 글을 읽어 「← 맡긴 글」로 싣는다.
   *
   * `checkedAt`: 깨어난 턴이 새 글 없이 끝나 줄 주인이 이 줄에 ✅(`WAKE_CHECKED_EMOJI`)를 단 시각(ISO, 2026-11-05). 서버만 쓴다 —
   * 리액션 행에는 시각이 없다. 옛 서버면 없고, 그때 화면은 시각 없이 그린다.
   *
   * `firedAt`·`canceledAt`: 이 예약이 깨어난 시각·접힌 시각(ISO, 2026-11-06). 서버만 쓴다 — 정본은 `agent_wake` 이고 메시지만 읽는 화면을 위한 사본이다.
   * 이 판 전에 닫힌 줄에는 없다. 둘 다 없고 `wakeAt` 이 지났으면 화면은 닫혔는지 모른다.
   *
   * `delegationId`: 이 예약이 기다리는 위임(`team_delegation.id`, 2026-11-06). 그 위임의 결말이 나면 서버가 이 예약을 접는다.
   * `callId` 는 그 새 이름이다(부름 재설계) — 둘 다 읽고, 읽을 때는 `callIdOf` 를 지난다.
   *
   * `loop`: 서버가 목적을 다시 알리려고 세운 줄의 회차(목적 루프, 2026-11-29). 서버만 쓴다. `round`/`max` 는 몇 번째 확인인지,
   * `changed` 는 지난 회차 뒤 바뀐 것이 있었는지, `workId` 는 그 목적의 작업이다. 읽을 때는 `readWakeLoop` 을 지난다.
   *
   * `deviceWait`·`deviceMove`·`notLinked`: 고른 기기를 기다리거나 옮겨 가는 줄의 표지(서버만 쓴다). 읽을 때는 `readDeviceWait`·
   * `readNotLinked` 을 지난다. 기기 이름은 여기 없다 — 모두에게 가는 값이라 주인만 따로 읽는다.
   */
  wake: { deviceWait?: DeviceWaitMark; deviceMove?: Record<string, unknown>; notLinked?: { reason?: string }; wakeAt: string; reason?: string; reportTo?: WakeReportTo; watch?: boolean; origin?: string; checkedAt?: string; firedAt?: string; canceledAt?: string; delegationId?: string; callId?: string; loop?: WakeLoop };
}

/** 고른 기기가 켜지기를 기다리는 줄의 표지(`meta.wake.deviceWait`). `moved` = 주인이 다른 기기에서 시작했다, `ended` = 시작하지 않은 까닭. */
export interface DeviceWaitMark { callId?: string; rootWorkId?: string | null; moved?: boolean; ended?: string }

/** 기다림의 지금 모습. `wakeAt` 은 다음에 묻는 날이라 여기서 읽지 않는다. */
export type DeviceWaitPhase = 'waiting' | 'started' | 'moved' | 'stopped' | 'ended';

export function readDeviceWait(wake: WakeMeta['wake'] | null | undefined): { phase: DeviceWaitPhase; mark: DeviceWaitMark } | null {
  const mark = wake?.deviceWait;
  if (!wake || !mark || typeof mark !== 'object') return null;
  if (typeof wake.firedAt === 'string') return { phase: mark.moved === true ? 'moved' : 'started', mark };
  if (mark.ended === 'stopped') return { phase: 'stopped', mark };
  if (typeof mark.ended === 'string' || typeof wake.canceledAt === 'string') return { phase: 'ended', mark };
  return { phase: 'waiting', mark };
}

/** 시작하지 않기로 한 줄의 표지(`meta.deviceWaitEnded`). 모양이 틀리면 `null` 이고 그때 화면은 서버 본문을 그린다. */
export function readDeviceWaitEnded(m: Pick<MessageRow, 'kind' | 'meta'>): { callId: string; why: string } | null {
  const e = (m.meta as Record<string, unknown> | undefined)?.deviceWaitEnded as { callId?: unknown; why?: unknown } | undefined;
  if (m.kind !== 'system' || !e || typeof e !== 'object' || typeof e.callId !== 'string') return null;
  return { callId: e.callId, why: typeof e.why === 'string' ? e.why : '' };
}

/** 오래 기다린 일을 주인에게 묻는 카드의 표지(`meta.deviceWaitCard`). */
export function readDeviceWaitCard(meta: Record<string, unknown> | null | undefined): { lineId: string; callId: string; days: number } | null {
  const c = meta?.deviceWaitCard as { lineId?: unknown; callId?: unknown; days?: unknown } | undefined;
  if (!c || typeof c !== 'object' || typeof c.lineId !== 'string' || typeof c.callId !== 'string' || typeof c.days !== 'number') return null;
  return { lineId: c.lineId, callId: c.callId, days: c.days };
}

/** 목적 루프 대기 줄의 회차 칸(`meta.wake.loop`). */
export interface WakeLoop { workId: string; round: number; max: number; changed: boolean }

const LOOP_ROUND_CAP = 1000;
const loopCount = (v: unknown): v is number => typeof v === 'number' && Number.isInteger(v) && v >= 1 && v <= LOOP_ROUND_CAP;

/** 대기 줄의 회차 칸을 읽는다. 모양이 하나라도 틀리면 `null` — 그때 화면은 보통 대기 줄로 그린다. */
export function readWakeLoop(wake: WakeMeta['wake'] | null | undefined): WakeLoop | null {
  const l = wake?.loop as Partial<Record<keyof WakeLoop, unknown>> | undefined;
  if (!l || typeof l !== 'object') return null;
  if (typeof l.workId !== 'string' || l.workId === '' || !loopCount(l.round) || !loopCount(l.max) || l.round > l.max) return null;
  if (typeof l.changed !== 'boolean') return null;
  return { workId: l.workId, round: l.round, max: l.max, changed: l.changed };
}

/** 목적 루프의 회차 상한 — 서버 `objective_loop.rs` 의 `ROUND_MAX` 와 같다. 멈춤 카드 표지에는 상한이 실리지 않아 화면이 이 값을 쓴다. */
export const LOOP_ROUND_MAX = 20;

/**
 * 목적 확인 멈춤 카드의 표지(`meta.loopStall`). 서버만 싣는다.
 * `cap` 은 회차 상한(FX2c) 카드다 — 진전이 있었어도 사람의 새 글 없이 상한까지 불러 멈춘 것이라 「바뀐 것 없음」 문장을 쓰면 틀린다.
 */
export interface LoopStall {
  workId: string; round: number; idle: number; cap?: true;
  /** 멈춘 까닭(V7) — 서버 `objective_stall.rs` 의 `REASON_*`. 옛 카드·스위치가 꺼진 서버의 카드에는 없다. */
  reason?: LoopStallReason;
  /** 마지막으로 진전이 있던 때(ISO, V7). 서버가 못 읽었으면 없다. */
  since?: string;
  /** 그 일을 넘긴 쪽 계정(V7) — 넘겨받은 일의 까닭(`no_progress_told`)에만 실린다. */
  leadId?: string;
}

/** 멈춤 카드의 까닭 — `no_progress`(뿌리 일: 진전 없음) · `no_progress_told`(넘겨받은 일: 넘긴 쪽에 알린 뒤에도 진전 없음). */
export const LOOP_STALL_REASONS = ['no_progress', 'no_progress_told'] as const;
export type LoopStallReason = (typeof LOOP_STALL_REASONS)[number];

/** 멈춤 카드의 표지를 읽는다. 모양이 틀리면 `null` — 그때 화면은 서버 글자 그대로 그린다. */
export function readLoopStall(meta: Record<string, unknown> | null | undefined): LoopStall | null {
  const s = meta?.loopStall as Partial<Record<keyof LoopStall, unknown>> | undefined;
  if (!s || typeof s !== 'object') return null;
  if (typeof s.workId !== 'string' || !loopCount(s.round) || !loopCount(s.idle)) return null;
  // 모르는 까닭·못 읽는 시각은 버린다 — 그때 카드는 까닭 줄 없이 전처럼 그려진다.
  const reason = (LOOP_STALL_REASONS as readonly unknown[]).includes(s.reason) ? (s.reason as LoopStallReason) : undefined;
  const since = typeof s.since === 'string' && Number.isFinite(Date.parse(s.since)) ? s.since : undefined;
  return {
    workId: s.workId, round: s.round, idle: s.idle, ...((s as { cap?: unknown }).cap === true ? { cap: true as const } : {}),
    ...(reason ? { reason } : {}), ...(since ? { since } : {}),
    ...(typeof s.leadId === 'string' && /^[0-9a-fA-F-]{36}$/.test(s.leadId) ? { leadId: s.leadId } : {}),
  };
}

/** 맡긴 일이 막힌 곳 — 서버 `stuck_card.rs`(마이그레이션 310 의 단계). */
export const STUCK_STAGES = ['checks', 'conflict', 'queue', 'review', 'merge', 'agent'] as const;
export type StuckStage = (typeof STUCK_STAGES)[number];

/** 맡긴 일이 30분 막히면 서버가 세우는 카드의 표지(`meta.stuckCard`). 서버만 싣는다. */
export interface StuckCard {
  stage: StuckStage;
  /** 담당이 멈춘 까닭 — `stage` 가 `agent` 일 때만. */
  why?: 'silent' | 'failed' | 'quota';
  /** 카드를 세울 때까지 막힌 분. */
  minutes: number;
  /** 같은 막힘으로 다시 묻는 카드다. */
  again: boolean;
  /** 카드의 에이전트가 사용 한도에 걸려 있다. `quotaUntil` 은 풀리는 때(ISO). */
  quota: boolean;
  quotaUntil?: string;
  pr?: { repo: string; number: number };
  /** 작업 스레드의 머리 글. */
  threadId?: string;
  /** 작업 채널을 못 보는 사람이 있을 수 있어 PR·작업 스레드를 뺐다. */
  hidden: boolean;
  /** 답하기 전에 서버가 닫았다 — `resolved` 막힌 곳이 풀림 · `over` 일이나 PR 이 끝남. */
  ended?: 'resolved' | 'over';
}

/** 막힌 분·PR 번호 — 회차가 아니라 천을 쉽게 넘는다([`loopCount`]의 상한을 쓰지 않는다). */
const positiveInt = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v >= 1;

/** 막힘 카드의 표지를 읽는다. 모양이 틀리면 `null` — 그때 화면은 서버 글자 그대로 그린다. */
export function readStuckCard(meta: Record<string, unknown> | null | undefined): StuckCard | null {
  const s = meta?.stuckCard as Record<string, unknown> | undefined;
  if (!s || typeof s !== 'object') return null;
  if (!(STUCK_STAGES as readonly unknown[]).includes(s.stage) || !positiveInt(s.minutes)) return null;
  const pr = s.pr as { repo?: unknown; number?: unknown } | undefined;
  return {
    stage: s.stage as StuckStage, minutes: s.minutes, again: s.again === true, quota: s.quota === true, hidden: s.hidden === true,
    ...(s.why === 'silent' || s.why === 'failed' || s.why === 'quota' ? { why: s.why } : {}),
    ...(typeof s.quotaUntil === 'string' && Number.isFinite(Date.parse(s.quotaUntil)) ? { quotaUntil: s.quotaUntil } : {}),
    ...(pr && typeof pr.repo === 'string' && positiveInt(pr.number) ? { pr: { repo: pr.repo, number: pr.number } } : {}),
    ...(typeof s.threadId === 'string' && /^[0-9a-fA-F-]{36}$/.test(s.threadId) ? { threadId: s.threadId } : {}),
    ...(s.ended === 'resolved' || s.ended === 'over' ? { ended: s.ended } : {}),
  };
}

/** 조용할 때 한 줄(`meta.quietLine`) — 맡긴 일이 막히지 않고 도는데 스레드가 조용하면 서버가 세운다(`core/report_post.rs`). */
export interface QuietLine {
  /** 도는 분. */
  minutes: number;
  /** 작업 채널을 못 보는 사람이 있을 수 있어 아래 칸을 뺐다. */
  hidden: boolean;
  /** 담당 에이전트의 계정 id. */
  agentId?: string;
  /** 도는 까닭 — `turn` 턴이 돈다 · `ci` PR 의 CI 가 돈다. */
  why?: 'turn' | 'ci';
  /** 담당의 마지막 진행 줄과 그때부터 줄이 설 때까지의 분. */
  last?: { text: string; minutes: number };
}

/** 조용할 때 한 줄의 표지를 읽는다. 분이 없으면 `null` — 그때 화면은 서버 본문을 그린다. 가린 줄의 나머지 칸은 실려 와도 읽지 않는다. */
export function readQuietLine(meta: Record<string, unknown> | null | undefined): QuietLine | null {
  const q = meta?.quietLine as Record<string, unknown> | undefined;
  if (!q || typeof q !== 'object' || !positiveInt(q.minutes)) return null;
  if (q.hidden === true) return { minutes: q.minutes, hidden: true };
  const last = q.last as { text?: unknown; minutes?: unknown } | undefined;
  return {
    minutes: q.minutes, hidden: false,
    ...(typeof q.agentId === 'string' ? { agentId: q.agentId } : {}),
    ...(q.why === 'turn' || q.why === 'ci' ? { why: q.why } : {}),
    ...(last && typeof last.text === 'string' && positiveInt(last.minutes) ? { last: { text: last.text, minutes: last.minutes } } : {}),
  };
}

/**
 * 서버가 에이전트 이름으로 세운 알림 한 줄인가 — 조용할 때 한 줄과 「막힌 곳이 풀렸습니다」. 종류는 `progress` 지만 글쓴이가 일하는 중이라는
 * 뜻이 아니다. 진행 묶음과 작업 로그에 넣지 않고 본문만 한 줄로 그린다.
 */
export function isServerLine(m: Pick<MessageRow, 'kind' | 'meta'>): boolean {
  return m.kind === 'progress' && (!!m.meta?.quietLine || !!m.meta?.stuckResolved);
}

/** 대기 줄의 「확인함 · 새로 없음」 표시. 러너가 달고, 서버가 그 시각을 적고, 화면이 그린다 — 줄 주인이 단 것만 뜻이 있다. */
export const WAKE_CHECKED_EMOJI = '✅';

/**
 * `meta` 가 대기 줄인지 판정한다. `readAskMeta` 와 같은 판례를 따른다 — 형식을 못 알아보면
 * `null` 을 주고 화면은 본문만 그린다. 시각을 못 읽는다고 대기가 없던 일이 되지는 않으므로,
 * 이 함수가 null 이어도 줄 자체는 `kind='wake'` 로 그려진다(호출부의 책임 경계다).
 */
export function readWakeMeta(meta: Record<string, unknown> | null | undefined): WakeMeta['wake'] | null {
  if (!meta || meta.kind !== 'wake') return null;
  const wake = meta.wake as WakeMeta['wake'] | undefined;
  if (!wake || typeof wake !== 'object') return null;
  if (typeof wake.wakeAt !== 'string') return null;
  return wake;
}

/** 서버가 쓴 권한 카드 칸(`permissionRequest`·`permissionMirror`)이 있는 meta 인가. 에이전트는 이 칸을 쓸 수 없다. */
export function isPermissionCardMeta(meta: Record<string, unknown>): boolean {
  const pr = meta.permissionRequest;
  const mirror = meta.permissionMirror as { rootId?: unknown } | undefined;
  return (!!pr && typeof pr === 'object') || (!!mirror && typeof mirror === 'object' && typeof mirror.rootId === 'string');
}

/**
 * `meta` 가 선택 요청인지 판정한다. **모르는 `meta` 는 평문으로 흘린다**가 이 계획 전
 * 구간의 불변식이므로, 형식을 못 알아보면 `null` 을 주고 화면은 본문만 그린다 — 빈 상자는
 * "여기 뭔가 있다"는 거짓 신호다.
 *
 * 서버·화면이 같은 판정을 써야 하므로 shared 에 둔다. 한쪽에만 두면 구/신 버전 조합에서
 * 두 판정이 갈린다.
 */
export function readAskMeta(meta: Record<string, unknown> | null | undefined): AskMeta['ask'] | null {
  if (!meta || meta.kind !== 'ask') return null;
  const ask = meta.ask as AskMeta['ask'] | undefined;
  if (!ask || typeof ask !== 'object') return null;
  if (!Array.isArray(ask.options)) return null;
  // 개수 경계를 **읽는 쪽에서도** 지킨다: 옛 서버나 손으로 쓴 meta 가 1개짜리 선택지를
  // 실어 보낼 수 있고, 그것은 선택이 아니라 통보다.
  // 서버가 세운 권한 카드(·그 거울)는 예외다 — CI 거절 카드의 선택지는 [거절] 하나뿐이고 승인 버튼([CI 실패 무시하고 이번 한 번])은
  // 화면이 카드 안에 따로 그린다. 여기서 버리면 그 버튼까지 사라지고 카드가 본문만 남는다(2026-10-28, 스레드 441bda28).
  const min = isPermissionCardMeta(meta) ? 1 : ASK_MIN_OPTIONS;
  if (ask.options.length < min || ask.options.length > ASK_MAX_OPTIONS) return null;
  if (!ask.options.every((o) => o && typeof o.id === 'string' && typeof o.label === 'string')) return null;
  // 수신자를 못 읽으면 그리지 않는다 — 이것을 '사람 아무나'로 넘겨 주면 남에게 간 물음이
  // 내 화면에서 강조를 받는다. 그 사고를 타입이 아니라 이 줄이 막는다.
  const to = ask.to;
  if (!to || (to.kind !== 'human' && to.kind !== 'account')) return null;
  if (to.kind === 'account' && typeof to.accountId !== 'string') return null;
  return ask;
}

/**
 * 실패(`message.fail`) — 에이전트가 **스스로 못 끝냈다**.
 *
 * 여덟 가지 말 중 유일하게 **에이전트가 먼저 사람을 부르는** 말이다. 넘겨받은 에이전트가
 * 실패해도 결국 사람에게 온다 — 사슬의 끝은 언제나 사람이다.
 *
 * **`to` 가 없다.** `AskMeta` 와 달리 수신자를 싣지 않는 것이 이 어휘의 요점이다:
 * 실패의 수신자는 언제나 사람이므로 필드로 둘 것이 없다. 두면 "에이전트에게 간 실패"라는
 * 표현할 수 없는 상태가 타입에 생기고, 화면은 그것을 그릴 방법이 없다.
 *
 * **고치는 경로를 함께 싣는다**(`retryable`). 디자인 문서가 "고치는 경로가 같은 자리에"라고
 * 적은 요구다 — 실패를 알리기만 하고 다음 수를 사람이 찾아 헤매게 하면 개입 비용이 올라간다.
 */
export interface FailureMeta {
  kind: 'failure';
  failure: {
    /** 무엇을 하려다 실패했는가. 한 줄. 본문에 이미 있으면 생략한다. */
    what?: string;
    /**
     * 왜 못 끝냈는가. **사람이 읽는 말**이지 스택트레이스가 아니다 — 자세한 것은 터미널이
     * 답한다(규칙 06). 없을 수도 있다: 러너가 죽으면 이유를 남길 자가 없다.
     */
    reason?: string;
    /**
     * 다시 부르면 될 일인가. `false` 는 "다시 불러도 같은 결과"라는 뜻이므로 화면이
     * '다시 부르기'를 그리지 않는다 — 눌러도 안 되는 버튼은 없는 문을 그리는 것이다(규칙 06).
     */
    retryable: boolean;
    /**
     * **기계가 읽는 실패 갈래**(있을 때만). 화면이 문구(`what`)로 갈래를 가르면 문구를 다듬는
     * 순간 조용히 안 맞는다 — 그래서 고칠 길이 정해진 실패만 여기 표지를 단다. 모르는 값은
     * 화면이 무시한다(평문 실패 카드로 그린다).
     *
     * - `thread_model_rejected`: 이 스레드에 지정한 모델·effort 를 하네스가 받지 않았다(079,
     *   결정 6). 화면은 [다시 부르기] 대신 [기본으로 되돌리고 다시 부르기]·[모델 고르기]를 준다.
     * - `account_gate`: 하네스가 **턴 시작 때** 계정의 설정 확인 화면(첫 실행 승인 등)에 서서
     *   사람의 선택을 기다린다(2026-10-02, 관문 대응 안 2). 사람이 그 터미널에서 한 번 답하면
     *   풀린다 — 그래서 상태는 🚨 가 아니라 🙋(`awaitingAccountId` 의 차례)다. 턴 **도중**의
     *   권한 확인에는 붙지 않는다(러너가 'startup' 일 때만 싣는다).
     * - `provider_lane`: API 키 연결(provider lane, `providerLane.ts`) 에이전트가 그 턴의 주소·키를 받지 못해 턴을 띄우지
     *   않았다. 다시 시도하지 않는다 — 고칠 곳은 데스크톱의 에이전트 설정이다. 까닭은 `laneCode` 에만 있다.
     * - `inject_unconfirmed`: 러너가 프롬프트를 붙여 넣었지만 하네스에 들어갔다는 증거를 찾지 못했고 화면은
     *   여전히 입력 칸이다. **답할 질문이 없다** — 그 터미널을 한 번 들여다보면 된다. `account_gate` 가
     *   아니므로 🙋 턴이 아니다(`awaitingAccountId`·순번을 싣지 않는다). 푸시도 긴급이 아닌 `check` 로 간다.
     * - `folder_trust`: 하네스가 **턴 시작 때** 「이 폴더를 신뢰할지」 묻는 창에 서 있다. 사람이 이 턴의 터미널에서
     *   한 번 답하면 그 턴이 이어진다 — `account_gate` 와 같은 결의 🙋(`awaitingAccountId` 의 차례)다. 계정 순번은 싣지 않는다.
     * - `slow_start`: 1분 넘게 입력 칸이 뜨지 않았지만 보이는 물음은 없다. **알림일 뿐** — 사람이 할 일이 없어
     *   🚨 가 아니라 ⏳ 다. 보통 기다리면 이어진다.
     * - `canceled`: 사람이 그 턴을 멈췄다. 고장이 아니라 사람이 정한 끝이다 — 🚨 가 아니라 「멈춤」으로 센다.
     * - `rate_limited`: 입력에만 있는 표지 — 모델 회사의 429 로 러너가 이 부름을 접었다. 서버가 대기 줄·예약을 세우고, 글의 meta 에는
     *   싣지 않는다.
     */
    code?: FailureCode;
    /** `provider_lane` 때만: 허용 목록의 까닭 코드(`PROVIDER_LANE_FAILURE_CODES`). 주소·비밀 이름·경로는 싣지 않는다. */
    laneCode?: ProviderLaneFailureCode;
    /**
     * `provider_lane` 이고 까닭이 자격 줄 계열(`credential_blocked`·`wrong_channel`·`combo_*`)일 때만: 그 스레드에 이 에이전트로
     * 고정된 실행 자격 줄 id(서버가 `thread_agent_credential` 에서 읽어 붙인다, 러너는 싣지 않는다). 화면이 그 줄을 고치러
     * 바로 가는 데 쓴다. 고정이 없거나 줄이 지워졌으면 없다. 이름·주소는 싣지 않는다.
     */
    credentialId?: string;
    /**
     * 모델과 맞는 연결이 없어 띄우지 않은 턴(`combo_unusable`)일 때만 서버가 붙인다: 안 맞는 연결 이름·모델·그 모델을 정한 곳.
     * `missing` 은 그 연결의 모델을 아직 고르지 않은 것이고 `model` 이 없다.
     * `holdsTier` 는 책임자가 아닌 사람이 고른 스레드 모델이라 다음 단계로 넘기지 않은 것일 때만 있다.
     */
    modelMismatch?: { connection: string; model?: string; from: 'key' | 'thread' | 'agent' | 'missing'; holdsTier?: true };
    /**
     * 턴에 지정한 연결을 못 써서 턴을 시작하지 않았다(서버가 적는다). 앱은 실패 카드 대신 한 줄로 그린다.
     * `name` 은 연결 이름(지워졌으면 null), `miss` 는 못 쓴 까닭의 꼬리표(모르면 null).
     * `required: false` 는 「꼭 이 연결로」 표시가 없던 지정이다(있었으면 칸이 없다).
     */
    turnPick?: { name: string | null; miss: string | null; required?: false };
    /**
     * `account_gate` 의 **차례 주인** — 그 턴을 띄운 멘션을 쓴 사람(계정 id). 서버가 정한다:
     * 그 멘션이 이 에이전트를 실제로 깨웠고(inbox) 작성자가 사람일 때만 싣는다. 못 정하면 없다
     * (그래도 🙋 다 — 누구 차례인지 모를 뿐 사람이 풀어야 하는 것은 같다).
     */
    awaitingAccountId?: string;
    /**
     * `account_gate` 가 선 계정의 **풀 순번**(1부터, 러너 기기의 풀 순서 — `AgentSessionView.claudePoolRank` 와 같다).
     * 생략은 뿌리 풀이거나 모름. 칩 ②(2026-11-12)부터 계정·풀 **이름은 서버에 싣지 않는다** — 폴더 이름이라
     * 사람 이름일 수 있다(#1039). 화면은 자기 기기의 풀 순서에서 이 순번으로 계정을 다시 찾는다.
     */
    claudePoolRank?: number;
    /** `account_gate` 가 선 계정의 그 풀 안 **계정 순번**(1부터). 생략은 모름(시스템 기본 로그인 포함). */
    claudeAccountRank?: number;
  };
}

/** `FailureMeta.failure.code` 의 값들. 서버 `message.fail` 입력이 이 목록으로 받는다. */
export const FAILURE_CODES = ['thread_model_rejected', 'account_gate', 'provider_lane', 'inject_unconfirmed', 'folder_trust', 'slow_start', 'canceled', 'rate_limited'] as const;
export type FailureCode = (typeof FAILURE_CODES)[number];


/**
 * `meta` 가 실패인지 판정한다. `readAskMeta` 와 같은 규약이다 — **모르는 `meta` 는 평문으로
 * 흘린다**가 전 구간의 불변식이므로, 형식을 못 알아보면 `null` 을 주고 화면은 본문만 그린다.
 *
 * `retryable` 이 boolean 이 아니면 못 알아본 것으로 친다. 기본값을 정해 주지 않는 이유:
 * `true` 로 치면 다시 불러도 소용없는 실패에 버튼이 생기고, `false` 로 치면 고칠 수 있는
 * 실패의 경로가 사라진다. 둘 다 거짓 신호이므로 **보내는 쪽이 반드시 정하게 한다.**
 */
export function readFailureMeta(
  meta: Record<string, unknown> | null | undefined,
): FailureMeta['failure'] | null {
  if (!meta || meta.kind !== 'failure') return null;
  const failure = meta.failure as FailureMeta['failure'] | undefined;
  if (!failure || typeof failure !== 'object') return null;
  if (typeof failure.retryable !== 'boolean') return null;
  return failure;
}

/**
 * 끝 선언 — 에이전트가 글에 붙인 「이 스레드에서 맡은 일」의 상태(MCP `message.post` 의 선택 칸 `objective`).
 * `done` 은 끝났다, `waiting` 은 사람의 답 등 바깥을 기다린다. 글 없이 한 선언(`objective.set`)은 글 meta 에 없다.
 */
export type ObjectiveDeclaration = 'done' | 'waiting';

/**
 * `meta.objective` 를 읽는다. 칸이 없거나(선언 없는 글·옛 서버) 모르는 값이면 `null` — 화면은 본문만 그린다.
 */
export function readObjectiveMeta(
  meta: Record<string, unknown> | null | undefined,
): ObjectiveDeclaration | null {
  const o = meta?.objective;
  return o === 'done' || o === 'waiting' ? o : null;
}

/** 완료 보고 뒤에 붙는 다음 제안 하나. 누르면 새 부탁이 된다. */
export interface ReportNext {
  id: string;
  label: string;
}

/**
 * 완료 보고(`message.report`) — 무엇을 했고, 무엇이 바뀌었고, 무엇이 남았는가.
 *
 * **이 스레드에서 가장 오래 남고 가장 많이 다시 읽히는 말이다.** 그래서 자유 문장이 아니라
 * 형식이어야 한다 — 형식이 있어야 나중에 훑어 읽힌다.
 *
 * **강조색을 쓰지 않는다.** 읽히는 말이지 막는 말이 아니다(규칙 03) — 보고에 강조를 주면
 * "내 차례"라는 신호가 그만큼 흐려진다.
 *
 * `checks` 만 필수인 이유: 나머지는 없을 수 있지만(바꾼 파일이 없는 작업도 있다) **무엇을
 * 확인했는지 없는 보고는 보고가 아니다.** 그것이 비면 화면은 카드를 그리지 않고 본문만 보여
 * 준다 — 빈 상자는 "여기 뭔가 있다"는 거짓 신호다.
 */
export interface ReportMeta {
  kind: 'report';
  report: {
    /** 확인한 것들. 비면 형식을 못 갖춘 것으로 친다. */
    checks: string[];
    /** 바뀐 파일. 없는 작업도 있다. */
    files?: string[];
    /** 남은 것 — 이 보고가 닫지 못한 것. */
    remaining?: string[];
    durationMs?: number;
    /** "다음으로 이걸 할까?" 누르면 새 부탁이 된다. */
    next?: ReportNext[];
  };
}

/** 보고의 경계. 하나도 없으면 보고가 아니고, 너무 많으면 읽히지 않는다. */
export const REPORT_MAX_ITEMS = 20;
export const REPORT_MAX_NEXT = 4;

/**
 * `meta` 가 완료 보고인지 판정한다. `readAskMeta`·`readFailureMeta` 와 같은 규약이다 —
 * **모르는 `meta` 는 평문으로 흘린다.**
 *
 * `checks` 가 비면 `null` 이다: 형식을 안 지킨 보고는 **조용히 사라져** 본문만 남는다.
 * 빈 상자만 남으면 화면이 요약 품질에 끌려다니기 때문이다.
 */
export function readReportMeta(
  meta: Record<string, unknown> | null | undefined,
): ReportMeta['report'] | null {
  if (!meta || meta.kind !== 'report') return null;
  const report = meta.report as ReportMeta['report'] | undefined;
  if (!report || typeof report !== 'object') return null;
  if (!Array.isArray(report.checks) || report.checks.length === 0) return null;
  if (!report.checks.every((c) => typeof c === 'string' && c.length > 0)) return null;
  return report;
}

/**
 * 발화에 실린 **모델**. 에이전트가 자기 입으로 신고한다(#600).
 *
 * **왜 자기 신고인가.** harkroom 는 실제로 쓰인 모델을 알 방법이 없다 — 아는 것은 설정값
 * (`agent_config.model` → `agent_defaults.model`)뿐이고, 그것이 `null` 이면 러너는
 * `--model` 플래그를 아예 붙이지 않아(`agent/src/turn.ts`) 결정이 하네스로 넘어간다.
 * 러너는 하네스 출력을 해석하지 않는다는 경계(pty.ts)가 있어 stream-json 의 init 에서
 * 캐낼 수도 없다. 반면 **에이전트 자신은 자기 모델을 안다** — 하네스가 시스템 프롬프트에
 * 넣어 주기 때문이다. 그래서 가장 싸고 정확한 출처가 발화하는 그 자신이다.
 *
 * **`meta.kind` 를 쓰지 않는 이유**: ask·report·failure 는 그 발화가 *무엇인지*를 말하는
 * 배타적 종류인데, 모델은 그것들과 **직교**한다(보고에도 모델이 있다). 그래서 `kind` 를
 * 보지 않고 `meta.model` 키만 본다 — 완료 보고가 모델을 실어도 보고로 남는다.
 */
export interface ModelMeta {
  model: {
    /** 하네스가 알려 준 모델 ID 그대로(`claude-opus-5[1m]` 처럼 꾸밈이 붙어 있어도 그대로). */
    id: string;
    /**
     * 설정된 모델과 **계열이 어긋난다**. 어긋날 때만 있다 — 맞으면 키가 없다.
     *
     * 판정은 서버가 하고(`modelsDisagree`), 설정값 자체는 싣지 않는다: harness·model 은
     * admin·소유자만 보는 값인데(`GET /accounts/agents`) meta 는 채널을 보는 모두에게
     * 간다. 어긋났다는 **사실**만으로 화면이 할 일은 충분하다.
     */
    mismatch?: true;
  };
}

/** 모델 ID 의 상한. 하네스가 긴 ID 를 쓰더라도 meta 가 본문만큼 커지지는 않게 한다. */
export const MODEL_ID_MAX = 120;

/** effort 값의 상한. 하네스마다 값 집합이 달라(`low`·`xhigh`·`ultra`) 목록 대신 길이만 묶는다. */
export const EFFORT_MAX = 32;

/**
 * 스레드 × 에이전트의 모델 지정(마이그레이션 079). 사람이 스레드 머리·작성창 칩에서 정한다.
 *
 * `model`·`effort` 의 null 은 "그 축은 에이전트 설정을 따른다"이다. `stale` 은 지정한 뒤
 * 에이전트의 하네스가 바뀌어 **이 값을 쓰지 않는다**는 뜻이다 — 행은 남긴다(하네스를 되돌리면
 * 다시 쓰인다). 화면은 취소선으로 그린다.
 */
export interface ThreadAgentModelView {
  threadRootId: string;
  agentId: string;
  harness: AgentHarness;
  model: string | null;
  effort: string | null;
  setBy: string | null;
  /** 누가 정했나(087) — 에이전트가 정한 지정은 칩 꼬리 `@lead 지정` 으로 갈라 보인다. */
  setByKind: 'human' | 'agent';
  setAt: string;
  stale: boolean;
  /** 에이전트의 **지금** 하네스. `stale` 일 때 "하네스가 X 로 바뀌어…" 를 말하는 재료다. */
  currentHarness: AgentHarness;
  /** 이 모델을 쓸 연결. null 이면 연결을 정하지 않은 모델이고, 칸이 없으면 옛 서버다. */
  credentialId?: string | null;
}

/**
 * 러너가 턴 시작에 받는 **실효값**(`GET /agent/thread-model`). 스레드 지정이 살아 있으면
 * 그 축은 그 값이고, 없거나 무효면 에이전트 설정값이다. `source` 는 축마다 따로다 —
 * 모델만 지정하고 effort 는 설정을 따를 수 있다.
 */
/** 작성창 칩(결정 1·C)으로 고른 에이전트 하나의 모델 — `POST /channels/:id/messages` 의 `agentModels[]`. */
export interface AgentModelPick {
  agentId: string;
  model: string | null;
  effort: string | null;
}

/**
 * 스레드 칩 고르개의 재료(`GET /agents/:id/model-options`). `model`·`effort` 는 그 에이전트의
 * 설정값(null = 하네스 기본). `models` 가 없으면 "모른다"다 — 고르개는 직접 입력으로 물러선다.
 */
export interface AgentModelOptions {
  harness: AgentHarness;
  model: string | null;
  effort: string | null;
  models?: HarnessModel[];
  /**
   * 다른 에이전트가 이 에이전트를 부르며 고를 수 있던 (모델·effort). 그 기능은 걷었다 — 지금 서버는 늘 빈 목록을 싣고
   * 앱은 그리지 않는다. 옛 서버의 답에만 값이 있다.
   */
  pickable?: AgentPickableModel[];
  /**
   * H8b — 기본 하네스 밖 하네스(에이전트의 하네스 집합)마다 그 하네스로 돌 때의 기본 모델·effort 와 기기 목록. 스레드 칩 고르개가
   * 하네스별로 묶어 보인다. 옛 서버·읽기 권한이 없으면 싣지 않는다(기본 하네스만).
   */
  harnesses?: AgentHarnessModelOption[];
}

/** `AgentModelOptions.harnesses` 한 줄. */
export interface AgentHarnessModelOption {
  harness: string;
  model: string | null;
  effort: string | null;
  models?: HarnessModel[];
}

/** `AgentModelOptions.pickable` 한 줄 — 옛 서버의 답에만 있다. */
export interface AgentPickableModel {
  model: string;
  efforts: string[];
}

/** `PUT /accounts/agents/:id/pickable-models` 의 답. `outside` 는 남아 있는 목록 밖 에이전트 지정 수. */
export interface AgentPickableSaved {
  models: AgentPickableModel[];
  outside?: number;
  cleared?: number;
}

export interface EffectiveAgentModel {
  model: string | null;
  effort: string | null;
  source: { model: 'thread' | 'agent'; effort: 'thread' | 'agent' };
}

/**
 * `meta` 가 모델을 싣고 있는지 판정한다. `readAskMeta` 와 같은 규약이다 — **모르는 `meta` 는
 * 평문으로 흘린다.** 형식을 못 알아보면 `null` 이고, 화면은 아무것도 그리지 않는다.
 */
export function readModelMeta(
  meta: Record<string, unknown> | null | undefined,
): ModelMeta['model'] | null {
  if (!meta) return null;
  const model = meta.model as ModelMeta['model'] | undefined;
  if (!model || typeof model !== 'object') return null;
  if (typeof model.id !== 'string') return null;
  const id = model.id.trim();
  if (id.length === 0 || id.length > MODEL_ID_MAX) return null;
  return { id, ...(model.mismatch === true ? { mismatch: true as const } : {}) };
}

/** 아는 계열의 이름들. 여기 없는 이름은 '모른다'로 다루고 경고하지 않는다. */
const MODEL_FAMILIES = ['opus', 'sonnet', 'haiku', 'fable', 'gpt', 'codex', 'gemini'] as const;

/**
 * 모델 ID 에서 **계열**을 뽑는다(`claude-opus-5[1m]` → `opus`, `sonnet` → `sonnet`).
 *
 * 계열까지만 보는 이유는 같은 모델을 부르는 이름이 여럿이기 때문이다: 설정에는 별칭
 * (`opus`)을 쓰고 하네스는 정식 ID(`claude-opus-5`)를 말하며, 거기에 `[1m]` 같은 꾸밈이
 * 붙는다. 문자열을 그대로 비교하면 **맞는데 어긋났다고 말한다** — 거짓 경고는 아무 경고도
 * 없는 것보다 나쁘다(그때부터 사람은 배지를 안 믿는다).
 */
export function modelFamily(id: string | null | undefined): string | null {
  if (!id) return null;
  const lower = id.toLowerCase();
  return MODEL_FAMILIES.find((f) => lower.includes(f)) ?? null;
}

/**
 * 설정된 모델과 신고된 모델이 **어긋나는가**. 둘 다 계열을 알아볼 수 있고 그 계열이 다를
 * 때만 `true` 다.
 *
 * 한쪽이라도 계열을 모르면 `false` 다 — 새 모델 이름이 나올 때마다 이 목록이 뒤처지는데,
 * 뒤처짐이 거짓 경고로 나타나면 안 된다. 모르는 것은 조용히 넘긴다.
 */
export function modelsDisagree(
  configured: string | null | undefined, reported: string | null | undefined,
): boolean {
  const a = modelFamily(configured);
  const b = modelFamily(reported);
  if (a === null || b === null) return false;
  return a !== b;
}

export interface ChannelRow {
  id: string;
  name: string | null;
  topic: string;
  kind: 'standard' | 'dm';
  repo: string | null;
  archivedAt: string | null;
  /**
   * 공개 범위(#182). **옵셔널이 아닌 이유**: 옵셔널로 두면 이 필드를 안 넘기는 호출부가
   * 조용히 통과하고, 화면은 `undefined` 를 public 으로 읽어 private 채널에 자물쇠가
   * 사라진다. 필수로 두면 타입 검사가 그런 자리를 전부 짚는다.
   *
   * private 은 '보이지만 못 읽는다'가 아니라 '멤버만 존재를 안다'다 — 이 값이 'private'
   * 인 행을 받았다는 것 자체가 이미 '나는 멤버이거나 admin 이다'라는 뜻이다.
   */
  visibility: 'public' | 'private';
  /**
   * 채널이 만들어진 시각(#180). **옵셔널이 아닌 이유**: 채널 디렉터리의 "생성순" 정렬은
   * 클라이언트에서 하고, 이 값이 없으면 비교 함수가 쓸 것이 없다. 옵셔널로 두면 정렬은
   * 조용히 원래 순서를 그대로 두고 — `listChannels` 는 `order by name` 이라 — 사용자에게는
   * "생성순을 눌러도 이름순"으로 보인다. 필수로 두면 타입 검사가 이 값을 안 싣는 자리를 짚는다.
   */
  createdAt: string;
}

/** 채널 멤버 한 명. 멤버 목록 화면이 handle 을 따로 조회하지 않도록 함께 준다. */
export interface ChannelMemberRow {
  accountId: string;
  handle: string;
}

/**
 * 채널이 자동으로 멘션하는 에이전트 한 명(#173). 채널 전역 사실이다 — 누가 봐도 같다.
 *
 * `handle` 을 함께 주는 이유는 `ChannelMemberRow` 와 같다: 작성창이 칩을 그리려면 handle 이
 * 필요하고, 그것을 위해 디렉터리를 다시 뒤지게 하면 디렉터리가 아직 안 온 순간 칩이 비었다가
 * 나타난다. 접두는 이 handle 로 만든다.
 */
/**
 * 채널이 에이전트를 부르는 방식(#173, 마이그레이션 048).
 *
 * - `always`: 사람이 쓰는 **매 줄에** 컴포저가 `@handle` 을 접두한다.
 * - `available`: 접두는 없다. 그 채널에서 **부를 수 있는 상대로 화면에 선다** —
 *   컴포저의 채널 에이전트 줄과 멘션 후보 맨 위.
 *
 * 이 값은 **부름의 세기**이지 권한이 아니다. `available` 이 아닌 에이전트도 handle 을
 * 치면 불린다(멘션 후보는 전역이다) — 이 값이 정하는 것은 "이 채널이 누구를 데리고
 * 있다고 화면이 말하는가" 하나다.
 */
export const CHANNEL_AUTO_MENTION_MODES = ['always', 'available'] as const;
export type ChannelAutoMentionMode = (typeof CHANNEL_AUTO_MENTION_MODES)[number];

export interface ChannelAutoMentionRow {
  channelId: string;
  agentAccountId: string;
  handle: string;
  mode: ChannelAutoMentionMode;
  createdBy: string;
  createdAt: string;
}

/**
 * 채널 문서(#188). 채널당 하나고 덮어쓰기다 — 메시지의 추가와는 성질이 다르다.
 *
 * `updatedBy` 와 `updatedAt` 은 화면에 "누가 언제"를 보여주는 용도다. 에이전트가
 * 읽을 수 있지만 쓰지는 못한다(쓰기 도구를 제공하지 않는다).
 *
 * **둘이 nullable 인 이유:** 아직 아무도 저장하지 않은 채널도 이 모양으로 읽힌다
 * (본문 `''`). 그때 "누가 언제"를 **지금 시각과 보는 사람으로 채우면 화면이 거짓말한다** —
 * 아무도 쓴 적 없는 문서를 내가 방금 고친 것처럼 보여 준다. 게다가 그 가짜 시각이
 * `expectedUpdatedAt` 으로 되돌아오면 낙관적 동시성 검사가 무엇과 비교하는지 알 수 없게
 * 된다. `null` 은 "아직 아무도"이고, 그 상태로 저장하는 것이 첫 저장이다.
 */
export interface ChannelDoc {
  channelId: string;
  body: string;
  updatedBy: string | null;
  updatedAt: string | null;
}

/**
 * 인박스 「오늘」(C안 P1, 마이그레이션 167). `GET /inbox/today/open` 의 한 줄 — 내가 손대야 하는 것.
 * `staleHint` 는 「대체됐을 수 있음」의 근거일 뿐 확정 판정이 아니다(C3): 스레드가 이미 끝났거나(`thread_done`),
 * 같은 작성자가 같은 스레드에 더 새 열린 카드를 세웠다(`newer_card`).
 */
export interface InboxTodayOpenItem {
  kind: 'ask' | 'permission' | 'blocked';
  /** ask: 카드 · permission: 권한 카드(없으면 null) · blocked: 실패 글 또는 막힌 스레드 머리 */
  messageId: string | null;
  /** permission 일 때만 — 승인·거절 REST 가 쓰는 요청 id */
  permissionRequestId?: string;
  threadRootId: string;
  channelId: string;
  authorId: string | null;
  /** ask prompt(없으면 본문 앞부분) · 권한 규칙 · 실패 이유 */
  question: string;
  /** permission 의 이유 */
  reason?: string | null;
  /** ask 의 선택지. 옛 머지 거절 카드(`mergeDenial`)는 언제나 빈 배열이다 — 그 결정은 스레드의 카드에서 한다. */
  options?: { id: string; label: string; recommended?: true }[];
  /** ask 일 때만, 옛 머지 거절 카드면 true(아니면 칸이 없다). 권한 결정이라 목록에서 바로 답하지 않는다. */
  mergeDenial?: true;
  createdAt: string;
  /** 목록 전체를 본 때(`seenAt`)보다 새롭고, 이 카드를 따로 본 적도 없다(`PUT /inbox/today/seen { cards: [messageId] }`). */
  isNew: boolean;
  /** UTC 달력 날짜 차(정수). 버전 태그가 UTC 날짜를 품어 날이 바뀌면 태그도 바뀐다. */
  ageDays: number;
  staleHint: 'thread_done' | 'newer_card' | null;
  // 아래 칸은 옛 서버의 답에는 없다 — 없으면 「모름」이다.
  /** 적어 둔 스레드 제목(목록 행의 `threadTitle` 과 같다). 적은 것이 없으면 칸이 없다. */
  threadTitle?: { agent: string | null; manual: string | null };
  /** 스레드 첫 글의 앞 120자. 제목이 없을 때 쓴다. 첫 글이 지워졌으면 칸이 없다. */
  threadExcerpt?: string;
  /** permission 일 때만 — 권한 카드 글의 `meta.permissionRequest`(붙은 파일의 미리 보기만 뺐다). 카드 글이 없으면 칸이 없다. */
  permissionRequest?: Record<string, unknown>;
  /** permission 일 때만 — 그 카드의 선택지. */
  permissionOptions?: { id: string; label: string; recommended?: true }[];
  /** blocked 가운데 실패 글일 때만. `code` 는 러너가 붙인 표지, `retryable` 은 다시 부르면 풀릴 수 있나. 적히지 않았으면 null. */
  failure?: { code: string | null; retryable: boolean | null };
  /** permission 일 때만 — 이 카드의 스레드나 같이 기다리는 스레드 가운데 다른 일이 없어 멈춘 곳이 있나. 칸이 없으면 모른다(옛 서버·못 읽음). */
  stopped?: boolean;
  /** permission 일 때만 — 같은 요청으로 이 카드를 같이 기다리는 다른 스레드(카드와 같은 채널). 제목도 첫 글도 없으면 수만 센다. */
  alsoThreads?: { threadRootId: string; threadTitle?: { agent: string | null; manual: string | null }; threadExcerpt?: string }[];
  /** blocked 가운데 시간이 지나 닫힌 허락일 때만. `createdAt` 은 닫힌 때, `question` 은 청한 것이다. */
  lapsedPermission?: { kind: string; reason: string | null };
  /** 실패 글이나 닫힌 허락일 때만 — 내가 지금 이 스레드에서 이 에이전트를 부를 수 있나. 까닭은 싣지 않는다. */
  canInvoke?: boolean;
  /** 실패 글일 때만 — 그 뒤 내가 이 에이전트를 불렀다가 호출 범위에 막힌 마지막 때. 막힌 적이 없으면 칸이 없다. */
  callDeniedAt?: string;
}
export interface InboxTodayOpen {
  items: InboxTodayOpenItem[];
  truncated: boolean;
  /** 진행·대기 스레드 수. `?counts=0` 으로 물으면 null 이다(세지 않았다) — 옛 서버는 그 질의를 모르고 늘 싣는다. */
  counts: { running: number; waiting: number } | null;
  seenAt: string | null;
}
/** `GET /inbox/today/done` 의 한 줄 — 끝난 것. `report` 는 inbox 의 보고·위임 결말, `thread_done` 은 내가 불린 스레드가 ✅ 가 된 것. */
export interface InboxTodayDoneItem {
  kind: 'report' | 'thread_done';
  messageId: string;
  threadRootId: string;
  channelId: string;
  authorId: string | null;
  body: string;
  at: string;
}
export interface InboxTodayDone {
  items: InboxTodayDoneItem[];
  /** 다음 쪽이 있으면 그 `since`. 없으면 null. */
  nextCursor: string | null;
  /** 이번 응답 끝의 커서(빈 응답이면 받은 since). 화면은 다 그린 뒤 이 `at` 으로 seen 을 올린다. */
  cursor: string;
  /** `cursor` 가 가리키는 시각 — `PUT /inbox/today/seen {upTo}` 에 그대로 쓴다. */
  cursorAt: string;
}

/**
 * 스레드 하나에 대한 **나만의** 처리 상태(Inbox 보드 2/2, 마이그레이션 089). 완료는 보드에서
 * 내리고(끝남 맨 아래 "치운 것"), 나중에는 `until` 까지 접는다. 그 뒤 새 말이 오면 카드는 다시
 * 선다 — 그 판정은 화면이 `updatedAt` 과 항목 시각을 견주어 한다.
 */
export interface InboxThreadState {
  rootId: string;
  state: 'done' | 'later';
  /** 나중에의 깨어날 시각. 완료면 null. */
  until: string | null;
  updatedAt: string;
}

/** `InboxEntry.reason` 의 값들. 서버 마이그레이션 `inbox_reason_check` 와 같은 목록이다. */
export type InboxReason = 'mention' | 'thread_reply' | 'dm' | 'wake' | 'ask_answered' | 'ask_closed'
  | 'team_mention' | 'team_delegated' | 'delegation_done' | 'delegation_followup' | 'delegation_update'
  | CallInboxReason;

/**
 * 부름 재설계(agent.call 하나로)의 새 사유 이름. 서버가 이 이름을 쓰기 전에 클라이언트가 **옛 이름과 같이** 받도록 먼저
 * 넣는다 — 뜻은 옛 이름과 같다(`call_received`=`team_delegated` · `call_done`=`delegation_done` ·
 * `call_update`=`delegation_update` · `call_followup`=`delegation_followup`).
 */
export type CallInboxReason = 'call_received' | 'call_done' | 'call_update' | 'call_followup';

/** 새 부름 사유 → 옛 위임 사유. 화면·러너는 이것으로 접어 옛 갈래 하나로 다룬다. */
export const CALL_REASON_LEGACY: Readonly<Record<CallInboxReason, InboxReason>> = {
  call_received: 'team_delegated',
  call_done: 'delegation_done',
  call_update: 'delegation_update',
  call_followup: 'delegation_followup',
};

/** 부름 id — 새 이름 `callId` 가 있으면 그것, 없으면 옛 `delegationId`, 그다음 `id`. 빈 문자열은 없는 것으로 본다. */
export function callIdOf(x: { callId?: unknown; delegationId?: unknown; id?: unknown } | null | undefined): string | null {
  if (!x) return null;
  for (const v of [x.callId, x.delegationId, x.id]) {
    if (typeof v === 'string' && v !== '') return v;
  }
  return null;
}

/** 사유를 옛 이름으로 접는다 — 새 부름 사유면 짝인 옛 사유, 그 밖은 그대로. */
export function legacyInboxReason<R extends string>(reason: R): R | InboxReason {
  return Object.prototype.hasOwnProperty.call(CALL_REASON_LEGACY, reason)
    ? CALL_REASON_LEGACY[reason as unknown as CallInboxReason]
    : reason;
}

/**
 * 러너가 `inbox.poll` 의 `inboxReasons` 로 알리는 **옵트인 사유**(위임 재설계 v1). 여기 든 사유는 옛 러너가 모르므로, 서버는
 * 폴이 이 값을 알리지 않은 러너에게는 그 사유 대신 `mention`(같은 글을 가리킨다)으로 준다. 서버 쪽 읽기는 P3 의 몫이다.
 */
export const RUNNER_OPT_IN_INBOX_REASONS = ['delegation_update', 'call_update'] as const satisfies readonly InboxReason[];

export interface InboxEntry {
  id: number;
  messageId: string;
  /**
   * `'wake'` 는 **자기가 걸어 둔 깨움**이 시각이 되어 자기를 부른 것이다. 사람의 부름과
   * 갈라 두는 이유: 러너가 프롬프트를 다르게 조립해야 한다 — 깨움에는 새 사람 발화가
   * 없어서 델타가 비고, 비면 하네스를 돌리지 않는다(agent/src/mentionTurn.ts).
   */
  /**
   * `'ask_answered'` 는 **내가 낸 선택지에 사람이 답했다**(2026-09-09). `'wake'` 와 가른
   * 이유는 040 이 `'wake'` 를 가른 이유와 같다 — 러너가 프롬프트를 다르게 조립한다.
   * 깨움에는 새 사람 발화가 없지만, **선택에는 있다**(사람이 고른 옵션).
   */
  /**
   * `'ask_closed'` 는 **내가 낸 선택지를 사람이 답하지 않기로 했다**(2026-09-09).
   * `'ask_answered'` 와 가른다: 고른 것이 없으므로 러너가 "고른 것: …" 을 지어낼 수 없고,
   * 그 턴이 할 일도 다르다 — 고른 길로 가는 것이 아니라 **접는 것**이다.
   */
  /**
   * `'team_mention'` 은 **팀장으로서 불렸다**(마이그레이션 047). 팀 이름을 부른 발화가
   * 팀원 전원이 아니라 팀장 하나를 깨운 것이고, 그때 `team` 에 명단이 함께 온다.
   *
   * `'mention'` 과 가른 이유는 040·043·045 가 사유를 가른 이유와 같다 — 러너가
   * 프롬프트를 다르게 조립해야 한다(팀장에게는 명단이 필요하다). 다른 점은 여기엔
   * 사람의 새 발화가 **있다**는 것이다: `wake` 계열처럼 델타를 대신하는 줄이 아니라
   * 델타에 덧붙는 맥락이다.
   *
   * **팀장이 없거나 비활성인 팀은 이 사유를 쓰지 않는다** — 그때는 지금까지처럼 명단
   * 전체가 `'mention'` 으로 깬다(`services/messages.ts` 의 폴백). 즉 이 사유가 있다는
   * 것은 곧 "창구가 하나로 좁혀진 부름"이라는 뜻이다.
   */
  /**
   * `'team_delegated'` 는 **팀장이 넘긴 일**이다(마이그레이션 050). `'mention'` 과 가르는
   * 이유는 그 팀원의 턴이 *"최종 답은 팀장이 쓴다"* 를 알아야 하기 때문이다 — 그 문구가
   * 화면의 접힘까지 만든다(`agentExchange.addressesHuman`).
   *
   * `'delegation_done'` 은 **넘긴 일의 결말이 나왔다**(050). 미결이 0 이 되었거나 기한이
   * 지났다. 그때 `delegation` 에 결말 목록이 함께 온다 — 러너는 그것을 프롬프트에 싣고,
   * 팀장은 취합하거나 다시 넘기거나 사람에게 막혔다고 말한다.
   *
   * `'delegation_followup'` 은 **닫힌 위임의 팀원이 결과를 더 올렸다**(163). 가리키는 글이 그 보고이고, 넘긴 쪽의 턴은 그것을
   * 할 일이 아니라 팀원이 보낸 결과로 읽는다.
   *
   * `'delegation_update'` 는 **넘긴 일의 담당이 그 스레드에 글을 쓴 턴이 끝났다**(위임 재설계 v1, 164). 넘긴 쪽에게 간다.
   * 가리키는 글이 그 턴의 마지막 글이고, 넘긴 쪽의 턴은 그것을 할 일이 아니라 담당의 진행·결과로 읽는다. 스위치
   * 위임 v2 서버(지금은 언제나)만 만든다 — 그 전에는 어느 쪽도 이 값을 보지 않는다.
   */
  reason: InboxReason;
  /**
   * 이 글이 띄울 턴의 원인 키. 러너는 값이 같은 글만 한 턴으로 묶는다. 옛 서버는 싣지 않는다 — 그때는 사람 글만 묶는다.
   */
  causeKey?: string;
  readAt: string | null;
  channelId: string;
  /**
   * 줄이 **네 가지를 말하기 위한 재료**(#488 C2). 문서: *"줄은 네 가지를 말한다 —
   * 누가(얼굴) · 무슨 말(되물음·선택·보고·넘김) · 무엇을(본문 한 줄) · 언제·어디.
   * 지금 줄에는 이 중 어느 것도 없다."*
   *
   * **`reason` 으로는 못 만든다.** 그 값은 셋뿐이라(`mention`·`thread_reply`·`dm`)
   * 네 줄이 글자까지 똑같아진다 — 문서가 지적한 그 화면이다. 말의 종류는 `meta` 에
   * 있고(`AskMeta`·`FailureMeta`·`ReportMeta`), 그것을 실어야 줄이 갈린다.
   *
   * 문서가 이 화면을 "말의 종류가 `meta` 에 들어간 다음 제 모습이 된다"고 적었는데,
   * 그 문턱은 이미 넘었다 — 여기서 하는 일은 **그 사실을 인박스까지 나르는 것**이다.
   */
  authorId: string | null;
  /** 본문 한 줄. 서버가 자르지 않는다 — 자르는 폭은 화면이 안다. */
  body: string;
  /** 말의 종류를 담은 그 `meta`. 모르는 `meta` 는 평문으로 흐른다(불변 규약). */
  meta: Record<string, unknown>;
  /**
   * 그 메시지의 종류(시스템 줄 C안 c4, 2026-10-24). `system` 이면 `authorId` 는 그 줄을 일으킨 계정일 뿐
   * 말한 사람이 아니다 — 화면은 이름을 앞에 달지 않는다. 옛 서버는 싣지 않는다(없으면 일반 글로 본다).
   */
  kind?: MessageRow['kind'];
  /** 언제. 인박스 항목이 아니라 **그 말이 오간** 시각이다. */
  createdAt: string;
  /** 어디 — 스레드 안이면 그 뿌리. 채널 바로 밑이면 null 이다. */
  threadRootId: string | null;
  /**
   * 팀 부름의 **명단**. `reason === 'team_mention'` 일 때만 있고, 그때도 팀이 그 사이
   * 지워졌으면 없다(047 의 `on delete set null` — 부름은 남고 명단만 빈다).
   *
   * **왜 러너가 따로 조회하지 않고 여기 실리는가.** 서버는 이미 이 해석을 했다(어느
   * 팀이 불렸고 누가 그 팀원인가). 읽는 쪽이 같은 판정을 다시 하면 두 판정이 갈라질 수
   * 있고, 갈라지는 날 팀장이 받는 명단이 서버가 부른 팀과 다른 팀의 것이 된다.
   */
  team?: InboxTeamCall;
  /**
   * 넘긴 일의 **결말**. `reason === 'delegation_done'` 일 때만 있다.
   *
   * 서버가 실어 주는 이유는 `team` 과 같다 — 서버는 이미 그 판정을 했고(누가 끝냈고 누가
   * 무응답인가), 읽는 쪽이 다시 하면 두 판정이 갈라진다.
   */
  delegation?: InboxDelegationOutcome;
  /**
   * **넘겨받은 일**의 맥락. `reason === 'team_delegated'` 일 때만 있다(050 · 3-2).
   * 러너가 이것으로 *"최종 답은 팀장이 쓴다"* 블록을 만든다.
   */
  delegatedBy?: InboxDelegatedBy;
  /**
   * 이 부름이 **메시지 수정으로** 생겼다(076). 참일 때만 실린다 — 게시로 생긴 항목에는 키가 없다.
   *
   * 러너가 이것을 보는 이유: 수정된 글은 seq 가 옛날 그대로라 이미 지나간 구간일 수 있고,
   * 그러면 델타에 들지 않아 프롬프트가 비어 턴이 돌지 않는다. 러너는 이 항목의 글을
   * 델타와 무관하게 "수정으로 추가된 멘션"으로 싣는다.
   */
  viaEdit?: true;
  /** 「내 작업」 보드 간추림(`GET /inbox/board?compact=1`)이 본문을 앞에서 잘랐다. 참일 때만 실린다. */
  bodyTruncated?: true;
  /**
   * 이 부름이 **접은 내 깨움**(107, 2026-10-06). 사람이 스레드에서 부르면 그 스레드의 대기 깨움이 접힌다 —
   * 러너가 이것을 프롬프트에 실어 "그 예약들은 이제 없다, 필요하면 다시 걸어라" 를 알린다. 없으면 키째 없다.
   * 옛 서버는 싣지 않는다(그러면 지금처럼 모른다 — 더 나빠지지 않는다).
   */
  canceledWakes?: InboxCanceledWake[];
  /**
   * 이 일이 **시작된 스레드**(위임장 133 의 `channel_id`·`thread_root_id`, 2026-11-02). 동료 에이전트의 글이 이 턴을
   * 깨웠고, 그 글의 위임장이 다른 스레드에서 사람이 **나를** 불러 시작됐을 때만 실린다 — 러너가 "최종 보고는 거기" 를
   * 프롬프트에 싣는다. 깨어난 턴은 자기 앵커만 알아서, 사람에게 갈 보고를 앵커 밖 채널 최상위에 올린 일이 있었다.
   * 옛 서버는 싣지 않는다(그러면 지금처럼 앵커만 안다).
   */
  startedIn?: WakeReportTo;
  /**
   * 이 스레드에 걸린 **위임 요약**(위임 재설계 v1, 164). 사유와 상관없이 그 스레드에 열린(또는 결과가 온) 위임이 있으면 실린다 —
   * 러너는 멘션·깨움·사람 부름 어느 턴에서든 이것으로 위임 블록을 그린다. 담당이면 넘긴 쪽·처음 지시·상태·감시, 넘긴
   * 쪽이면 담당별 상태·마지막 글·감시다. 위임 v2 이전의 옛 서버는 싣지 않는다(지금처럼
   * 위임받은 턴에만 `delegatedBy` 가 실린다).
   */
  delegations?: InboxDelegationSummary[];
}

/**
 * 위임 의무 하나(담당 한 명)의 상태(164). `open` 은 아직 결과 없음, `reported` 는 담당이 `report` 를 썼으나 닫히지 않음,
 * `failed`·`closed` 는 끝. 옛 결말(`done`·`timeout`·`canceled`)도 그대로 올 수 있다 — 스위치가 꺼진 동안 닫힌 위임이다.
 */
export type DelegationItemState = 'open' | 'reported' | 'failed' | 'closed' | 'done' | 'timeout' | 'canceled';

/** `closed` 의 까닭(164). 위임자가 닫았다·같은 담당에게 새로 넘겼다·결과 뒤 6시간 활동 없음·최대 수명 24시간(뒤 둘은 옛 자동 닫힘 — 걷어서 옛 행에만 남는다). */
export type DelegationClosedReason = 'delegator_close' | 'superseded' | 'idle' | 'max_age';

/** 위임이 어떻게 생겼나(164). `delegate` 는 도구로 넘긴 일(`agent.call` 의 의무 있는 부름), `mention` 은 에이전트가 에이전트를 맨 앞 멘션으로 부른 암묵 위임. */
export type DelegationKind = 'delegate' | 'mention';

/** PR 감시가 끝나는 때(164). `checks` 는 체크가 다 끝나면, `merged` 는 머지되거나 닫히면. */
export type PrWatchUntil = 'checks' | 'merged';

/** 위임에 붙은 PR 감시 한 줄 — 위임 블록의 「#123 CI 감시 중」. */
export interface DelegationPrWatch {
  repo: string;
  number: number;
  /** 감시하는 head 커밋(40자). */
  head: string;
  until: PrWatchUntil;
  /** 감시를 건 계정의 handle — 위임자 블록이 「담당이 감시 중」과 「내가 감시 중」을 가른다. */
  byHandle: string;
}

/** `InboxDelegationSummary.items` 한 줄 — 담당 한 명. */
export interface InboxDelegationItemSummary {
  handle: string;
  state: DelegationItemState;
  /** `state === 'closed'` 일 때만 있다. */
  closedReason?: DelegationClosedReason;
  /** 담당이 이 스레드에 쓴 마지막 글(`harkroom://message/<id>` 로 가리킨다). 아직 없으면 null. */
  lastMessageId: string | null;
  /** 담당이 마지막으로 움직인 때(ISO). 아직 없으면 null. */
  lastActivityAt: string | null;
}

/**
 * 스레드 하나에 걸린 위임 하나의 요약(164). 서버가 inbox 항목에 실어 준다 — 러너가 따로 조회하면 서버의 판정과 갈라진다
 * (`team`·`delegation` 이 서버에서 오는 것과 같은 이유).
 */
export interface InboxDelegationSummary {
  id: string;
  /** 부름 id 의 새 이름(부름 재설계). 실리면 `id` 와 같은 값이다 — 옛 서버는 싣지 않는다. */
  callId?: string;
  /** 이 부름의 결말을 보고하기로 한 스레드(부름 재설계 P1). 같은 스레드면·옛 서버면 없다. */
  reportTo?: WakeReportTo | null;
  /** 이 턴의 계정이 이 위임에서 어느 쪽인가. `delegate` 면 담당, `delegator` 면 넘긴 쪽. */
  role: 'delegate' | 'delegator';
  kind: DelegationKind;
  /** 넘긴 쪽의 handle. */
  delegatorHandle: string;
  /** 처음 지시(위임을 연 글)의 id. */
  messageId: string;
  /** 계획판 단계에서 불렀으면 그 단계 id(예: `s7`). */
  planStepId: string | null;
  /** 담당 쪽이면 자기 한 줄, 넘긴 쪽이면 담당 전원. */
  items: InboxDelegationItemSummary[];
  /** 이 위임에 걸린 열린 PR 감시. 감시가 있으면 그 위임은 외부 대기다. */
  prWatches: DelegationPrWatch[];
}

/** 깨움 메시지 `meta.wake.reportTo` — 깨어난 턴이 결과를 보고하기로 약속한 스레드(2026-10-06). */
export interface WakeReportTo {
  channelId: string;
  threadRootId: string;
}

/** `InboxEntry.canceledWakes` 한 줄. */
export interface InboxCanceledWake {
  /** 걸 때 적은 사유(깨움 메시지 본문). */
  reason: string;
  /** 원래 깨어날 시각(ISO). */
  wakeAt: string;
  /** 그 깨움에 보고처가 있었으면 그 스레드 — 접혔으니 그 약속도 다시 챙겨야 한다. */
  reportTo?: WakeReportTo;
}

/**
 * 위임 한 건의 결말(050). 팀장이 깨어나 **다음에 무엇을 할지** 정하는 재료다.
 *
 * 결말을 셋으로 가르는 이유: 팀장이 할 일이 갈린다. `done` 은 취합하면 되고, `failed` 는
 * 그 일을 누가 대신할지 정해야 하고, `timeout` 은 그 팀원이 살아 있는지조차 모른다.
 * 하나로 뭉치면 "다시 넘길지 사람에게 넘길지"를 판단할 근거가 사라진다.
 *
 * `roundsLeft` 를 함께 싣는다 — 다시 넘기는 것은 라운드를 먹으므로(무한 왕복을 막는
 * 유일한 장치다) 팀장이 **그것을 알고** 골라야 한다. 0 이면 남은 수가 없다는 뜻이고,
 * 그때 올바른 종료는 사람에게 `message.fail(retryable: true)` 로 넘기는 것이다.
 */
export interface InboxDelegationOutcome {
  /** 부름 id(부름 재설계). 새 이름 `callId`, 옛 이름 `delegationId` — 둘 중 하나가 올 수 있다. */
  callId?: string;
  delegationId?: string;
  /** 이 부름의 결말을 보고하기로 한 스레드(부름 재설계 P1). 없으면 이 스레드에 보고한다. */
  reportTo?: WakeReportTo | null;
  /** 기한이 지나 닫힌 것이 하나라도 있는가 — 프롬프트의 첫 줄이 갈린다. */
  timedOut: boolean;
  /** 다시 넘길 수 있는 남은 라운드. */
  roundsLeft: number;
  items: {
    handle: string;
    /**
     * `null` 은 없다 — 결말이 난 뒤에만 이 목록이 만들어진다.
     *
     * `'canceled'` 는 **사람이 그 턴을 멈췄다**(마이그레이션 051). `'timeout'` 과 가르는
     * 이유는 팀장이 할 일이 정반대이기 때문이다: 무응답은 다시 넘기거나 직접 하는 것이
     * 맞지만, 취소는 **사람이 원하지 않았다**는 뜻이라 다시 시작하면 그 결정을 무른다.
     *
     * `'closed'` 는 **넘긴 쪽이 닫았다**(위임자 닫기·보고 「받음」·새 위임으로 대체). 기한과 무관하다 — `'timeout'` 으로 읽으면
     * 이미 닫은 일을 「무응답」으로 다시 시키게 된다. `timedOut` 도 세우지 않는다.
     */
    outcome: 'done' | 'failed' | 'timeout' | 'canceled' | 'closed';
  }[];
}

/**
 * 위임을 선언한 메시지의 meta(050).
 *
 * 본문은 팀장이 쓴 말 그대로다 — 서버가 조립하지 않는다. 여기 담는 것은 **누구에게
 * 넘겼는가**와 **언제까지 기다리는가** 둘이고, 그 둘이 화면이 이 말을 "위임"으로 그리는
 * 근거다(`AskMeta` 가 선택 카드의 근거인 것과 같다).
 *
 * `unreachable` 을 함께 남기는 이유: 넘기려 했으나 러너가 없어 **의무를 만들지 않은**
 * 팀원이다(층 0). 그 사실이 메시지에 남지 않으면 사람은 팀장이 왜 그 팀원을 건너뛰었는지
 * 알 수 없고, 팀장 자신도 다음 턴에서 그 판단을 되짚을 수 없다.
 */
export interface DelegationMeta {
  kind: 'delegation';
  delegation: {
    /** 의무가 만들어진 팀원의 handle 들. */
    to: string[];
    /**
     * **아직 답하지 않은 팀원의 계정 id 들**(3-3). 의무가 닫힐 때마다 서버가 줄인다.
     *
     * ## 왜 표가 아니라 메시지에도 두는가
     *
     * 화면은 표를 못 읽는다. 대기 사슬(`waitChain`)은 **메시지에서** 마디를 만들고
     * (`ask.answeredWith` 가 그렇게 쓰인다), 채널 목록의 집계도 메시지 meta 를 훑는
     * SQL 이다. 이 값이 없으면 사람은 *"왜 조용한지"* 를 볼 방법이 없다 — 위임은 표에만
     * 있고, 표는 아무 화면에도 닿지 않는다.
     *
     * **표를 대신하는 것이 아니다.** 판정과 경합 제어는 여전히 표가 한다(`ask` 와 달리
     * 상대가 N 명이라 jsonb 로는 lost update 가 난다 — 050 의 그 문단). 이 배열은 그
     * 트랜잭션이 **이미 직렬화된 상태에서** 통째로 다시 쓰는 파생값이다: 닫는 쪽이
     * 위임 행을 `for update` 로 잡고 있으므로 두 닫힘이 서로를 덮지 않는다.
     *
     * **handle 이 아니라 계정 id 인 이유**: 사슬의 `blockedBy` 가 계정 id 다. handle 로
     * 두면 화면이 그것을 다시 계정으로 풀어야 하고, 그 풀이가 실패하는 순간(이름이 바뀐
     * 계정) 마디가 조용히 사라진다.
     */
    open: string[];
    /** 러너가 없어 넘기지 못한 팀원의 handle 들. 없으면 빈 배열이다. */
    unreachable: string[];
    /** 옛 위임 기한. 걷었다(N9f) — 새 위임 글에는 없고, 그 전 글에만 남아 있다. 읽지 않는다. */
    deadlineAt?: string;
    /** 이 부름의 보고처(부름 재설계 P1). 옛 글·같은 스레드면 없다. */
    reportTo?: WakeReportTo | null;
  };
}

/**
 * 위임 메시지인가. **모르는 `meta` 는 평문으로 흘린다**(이 저장소의 불변 규약) —
 * 형식을 못 알아보면 `null` 이고, 읽는 쪽은 평범한 말로 다룬다.
 *
 * `to` 를 검사하는 이유: 화면이 이 값으로 *"이 말 뒤는 팀 안의 이야기다"* 를 판정하므로
 * (`agentExchange`), 배열이 아닌 값이 들어오면 그 판정이 조용히 틀린다.
 */
export function readDelegationMeta(
  meta: Record<string, unknown> | null | undefined,
): DelegationMeta['delegation'] | null {
  if (!meta || meta.kind !== 'delegation') return null;
  const delegation = meta.delegation as DelegationMeta['delegation'] | undefined;
  if (!delegation || typeof delegation !== 'object') return null;
  if (!Array.isArray(delegation.to)) return null;
  // `open` 은 3-3 에서 더해졌다. 그 전에 만들어진 위임 메시지에는 없으므로 **빈 배열로
  // 읽는다** — 없는 것을 "전부 미결"로 읽으면 이미 끝난 옛 위임이 영원히 사슬에 선다.
  if (!Array.isArray(delegation.open)) return { ...delegation, open: [] };
  return delegation;
}

/**
 * **넘겨받은 일**의 맥락(050 · 3-2). `reason === 'team_delegated'` 인 항목에만 있다.
 *
 * 러너가 이것으로 그 팀원의 프롬프트를 다르게 조립한다 — *"최종 답은 팀장이 쓴다"* 를
 * 말하려면 **팀장이 누구인지** 알아야 하고, 기한을 말하려면 그 시각을 알아야 한다.
 * 둘 다 서버가 이미 아는 사실이라(위임을 만든 것이 서버다) 여기서 실어 준다.
 *
 * 위임이 그 사이 지워졌으면(메시지 삭제 → cascade) 없다. 그때 그 팀원의 턴은 팀 블록 없이
 * 평범한 부름처럼 돈다 — 팀 명단이 빈 경우와 같은 관용이다.
 */
export interface InboxDelegatedBy {
  /** 넘긴 팀장의 handle. 보고를 누구에게 하는지가 이 값 하나로 정해진다. */
  leadHandle: string;
  /** 팀장이 자기 팀원에게 넘긴 일의 팀 이름. 팀 밖 에이전트가 넘겼으면 null(162). */
  teamName: string | null;
  /** 옛 위임 기한. 걷었다(N9f) — 서버가 더 싣지 않는다. 읽지 않는다. */
  deadlineAt?: string;
}

/**
 * 팀장이 **사람의 마지막 발화 이후** 만들 수 있는 위임의 수.
 *
 * 상한이 따로 필요한 이유가 실측으로 확인됐다: `MENTION_CHAIN_LIMIT` 은 이 왕복을 막지
 * 못한다. `mentionDepthFor` 는 *나를 부른 메시지가 없으면 0* 을 주는데, 돌아오는 길은
 * 멘션이 아니라 깨움이고 팀원의 보고는 팀장을 부르지 않는다 — 깨어난 팀장의 다음 발화는
 * 깊이 0 에서 다시 시작한다. 즉 팀장↔팀원이 무한히 돌 수 있고 멘션 상한은 한 번도 걸리지
 * 않는다.
 *
 * 저장하지 않고 센다. 기준선이 **사람의 마지막 발화**인 것은 043 이 깊이에 대해 정한 규칙
 * 그대로다 — 사람이 한마디 하면 리셋되므로 상한이 스레드를 영구히 잠그지 않는다.
 *
 * 3 인 이유: 계획→위임→취합이 한 라운드이고, 셋이면 "나눠 준 것이 어긋나 다시 나누는"
 * 것까지 한 번 허용한다. 넷째부터는 사람이 봐야 하는 상태다.
 */
export const TEAM_ROUND_LIMIT = 3;

/**
 * 팀장에게 실려 가는 팀 한 조각(047).
 *
 * `specialty` 는 각 팀원의 지시문 **첫 줄**이다. 지시문 전체를 싣지 않는 이유는 두
 * 가지다: 길이가 상한이 없어 프롬프트를 삼킬 수 있고, 팀장이 여기서 답해야 하는 물음은
 * *"누구에게 넘길까"* 하나이므로 한 줄이면 충분하다. 없으면 `null` 이다 — 지시문이 비어
 * 있는 에이전트가 있고, 빈 문자열로 뭉개면 화면·프롬프트가 "전문 영역: " 을 그린다.
 *
 * **이 값이 이 경로로만 나간다는 것이 중요하다.** 지시문은 admin·소유자만 보는 값이고
 * (`GET /accounts/agents`), 여기서는 **같은 팀의 팀장**에게 그 팀원의 첫 줄만 간다.
 * 팀 조회 라우트(`GET /teams/:id`, `requireAccount`)에 얹으면 로그인한 모두에게
 * 열리므로 그렇게 하지 않았다.
 */
export interface InboxTeamCall {
  id: string;
  name: string;
  members: {
    accountId: string;
    handle: string;
    /** 지시문 첫 줄. 없으면 `null`. */
    specialty: string | null;
    /** 비활성이면 넘겨도 깨지 않는다 — 팀장이 그것을 알고 골라야 한다. */
    disabled: boolean;
  }[];
}

export interface DmView {
  id: string;
  memberIds: string[];
  /**
   * 이 DM 에서 **마지막으로 말이 오간 시각**. 삭제된 메시지는 세지 않고, 말이 하나도 없으면
   * `null` 이다.
   *
   * 레일 개편 2단계가 요구한 **"최근순 한 목록"** 의 근거다.
   * 문서: *"`DIRECT MESSAGES` 와 `AGENTS` 두 묶음을 최근순 한 목록으로."* 그 정렬 근거가
   * 화면에 없었다 — `DmView` 는 `{ id, memberIds }` 뿐이었고 서버는 `order by
   * c.created_at`(**만들어진** 순서)을 줬다.
   *
   * **옵셔널이 아닌 이유**: 옵셔널로 두면 이 값을 안 싣는 응답이 조용히 통과하고, 화면의
   * 비교 함수는 `undefined` 위에서 원래 순서를 그대로 둔다 — 사람에게는 "최근순이라는데
   * 안 바뀐다"로 보인다. `ChannelRow.createdAt` 이 같은 이유로 필수인 것과 같다.
   *
   * **`null` 은 '없다'이지 '오래됐다'가 아니다.** 갓 만들어 아직 아무 말도 없는 DM 이
   * 이 값을 갖는다 — 그것을 `0` 이나 채널 생성 시각으로 채우면 '대화한 적 없다'가
   * '그때 대화했다'로 바뀐다. 이 저장소가 모르는 것을 아는 것처럼 쓰지 않는 규약
   * (`threadState`·`waitChain`·`faceState`)과 같은 자리다. 정렬에서 어디에 둘지는
   * 화면이 정한다.
   *
   * **왜 마지막 읽음이 아닌가**: 마지막 읽음은 '내가 어디까지 봤는가'라 아직 안 열어 본
   * DM — 즉 가장 새 말이 와 있는 DM — 을 맨 아래로 가라앉힌다. 근거는
   * `routes/directoryRoutes.ts` 의 `GET /dms` 주석에 있다.
   */
  lastMessageAt: string | null;
  /**
   * `lastMessageAt` 의 그 글 — 앞부분(300자까지, 멘션 토큰 그대로)과 쓴 계정. `kind` 가 progress·wake 면 작업 기록 줄이다.
   * 첨부만 있는 글은 `text` 가 빈 글자다. 말이 없으면 `null`, 옛 서버면 없다.
   */
  lastMessage?: { id: string; authorId: string; kind: string; text: string } | null;
}

/**
 * 채널별 알림 수준(#224). `muted_at` 의 on/off 를 대체한다.
 *
 * - `all`     — 이 채널의 알림을 전부 받는다(전역 알림 설정이 정한 범위 안에서).
 * - `mentions` — 나를 부른 것만 받는다.
 * - `none`    — 아무것도 받지 않는다. **멘션도 아니다.**
 *
 * `none` 에서 멘션이 예외가 아닌 것은 #229 의 결정이고 #224 가 그것을 유지한다 — 세분화가
 * 생겼으니 "덜 받겠다"는 사람에게는 `mentions` 라는 자리가 따로 있다. 이 주석이 없으면
 * "멘션은 예외였나?"가 세 번째로 논의된다.
 */
export const NOTIFY_LEVELS = ['all', 'mentions', 'none'] as const;

/**
 * 목록에서 파생한다 — 값의 집합이 **한 곳에만** 산다. 따로 적어 두면 네 번째 수준을
 * 들일 때 목록만 고치고 타입을 잊는(또는 그 반대) 사고가 난다.
 */
export type NotifyLevel = (typeof NOTIFY_LEVELS)[number];

export interface ChannelPrefRow {
  accountId: string;
  channelId: string;
  /**
   * 언제 음소거했는지의 기록. **동작 판정에 쓰지 마라** — 알림도 배지도 `notifyLevel` 만
   * 본다(#224). 같은 사실이 두 곳에 살면 한쪽만 고치는 사고가 난다.
   */
  mutedAt: string | null;
  starredAt: string | null;
  /**
   * 이 채널을 사이드바에서 치운 시각(#376). null 이면 보인다.
   *
   * **보관(`channel.archivedAt`)과 독립이다.** 보관은 채널 전체의 상태(운영자가 정한다)이고
   * 숨김은 한 사람의 상태다 — 보관된 채널도 숨길 수 있고, 숨긴 채널이 보관돼도 숨김은
   * 유지된다. 한 필드로 합치면 한 사람이 치운 채널이 모두에게서 사라진다.
   *
   * **나가기(#344)와도 다르다.** 나가기는 멤버십을 지우지만 숨김은 남긴다 — 그래서 스스로
   * 되돌릴 수 있고(다시 보이게 하기) 남에게 시스템 메시지로 보이지 않는다.
   *
   * 서버가 이 값을 **혼자서 null 로 되돌리는 경우가 하나 있다**: 나를 부르는 것이 오면
   * (`services/messages.ts` 의 `insertInbox`) 숨김이 풀린다. 그때 다시 숨지 않는 이유는
   * 그 함수 주석에 있다.
   */
  hiddenAt: string | null;
  notifyLevel: NotifyLevel;
  /**
   * 채널이 속한 섹션(#157). null 이면 섹션 없음(맨 아래 "기타").
   * 길이 1~40, 앞뒤 공백 제거, 빈 문자열은 null 로 저장.
   */
  section: string | null;
  /**
   * 채널이 속한 섹션의 id(`ChannelSectionRow.id`). null 이면 미분류(CHANNELS).
   * `section` 은 그 섹션 이름의 거울이다. 옵셔널인 이유: 이 필드 이전 서버는 보내지 않는다 —
   * 그때는 `section` 이름으로 묶는다.
   */
  sectionId?: string | null;
  /**
   * 섹션 안에서의 수동 순서(#157). null 이면 이름순 뒤에 붙는다.
   */
  sortOrder: number | null;
}

/**
 * 사이드바 섹션 하나(136, 계정별). 채널이 없어도 있다(빈 섹션).
 *
 * - `position`: 사이드바에서의 섹션 순서, 0..n-1(손으로 정한다).
 * - `collapsed`: 접힘 상태 — 기기 사이에 따라온다.
 * - `name`: 한 계정 안에서 겹치지 않는다(옛 앱이 이름으로 섹션을 가리킨다).
 */
export interface ChannelSectionRow {
  id: string;
  name: string;
  position: number;
  collapsed: boolean;
  createdAt: string;
}

/**
 * pref 행에서 알림 수준을 읽는다. **행이 없으면 `mentions`** — 아무것도 정하지 않은 채널은
 * 지금 동작 그대로여야 하고, 지금 동작은 "나를 부른 것만 알린다"이다. 024 마이그레이션의
 * default 와 **반드시 같은 값이어야 한다**: 여기와 저기가 갈라지면 pref 행이 있는 채널과
 * 없는 채널이 다르게 울린다.
 *
 * `all` 을 기본값으로 두지 않는 이유: `all` 은 일반 메시지 알림이라는 **새 경로를 여는**
 * 값이다(#224 가 그 경로를 함께 들여왔다). 기본값으로 두면 아무도 고르지 않은 변화가
 * 업데이트하는 순간 모든 채널에 적용돼 모든 메시지가 OS 알림이 된다.
 *
 * `mutedAt` 은 **보지 않는다.** 알림·배지·훑기가 전부 이 한 함수를 지나가게 해서, 같은
 * 질문에 두 곳이 다르게 답하는 일을 막는다(#224).
 */
export function notifyLevelOf(pref: { notifyLevel?: NotifyLevel } | undefined | null): NotifyLevel {
  return pref?.notifyLevel ?? 'mentions';
}

/**
 * 사이드바 채널 순서(#157). **섹션 → 별표 → `sortOrder` → 이름** 4단이다.
 *
 * 사이드바 안에 흩어 놓지 않고 여기 순수 함수 하나로 두는 이유: 이 순서는 화면 세 곳
 * (채널 목록·섹션 헤더 묶기·"위로/아래로"가 계산하는 이웃)이 **같은 답**을 봐야 뜻이
 * 성립한다. 한 곳이라도 따로 정렬하면 위로 눌렀는데 다른 자리로 가는 화면이 된다.
 *
 * 각 단의 뜻:
 * - **섹션**: 이름순. 섹션 없음(null)은 맨 아래다 — 사람이 이름 지은 묶음이 먼저고,
 *   아직 정리하지 않은 것이 밑에 남는 편이 "기타"라는 말과 맞는다.
 * - **별표**: 섹션 안에서 먼저다. 별표는 섹션의 특수한 하나가 아니라 **별도 축**이다(#152).
 * - **`sortOrder`**: 사람이 손으로 매긴 순서. **값이 있는 것이 없는 것보다 앞**이다 —
 *   null 은 "아직 안 매겼다"이므로 이름순으로 뒤에 붙는다.
 * - **이름**: 나머지를 가른다.
 *
 * @param channels 각 원소는 채널 행과 그 채널의 선호(없으면 null)
 */
export function sortChannelsBySection<T extends { channel: ChannelRow; pref: ChannelPrefRow | null }>(
  channels: T[],
): T[] {
  return [...channels].sort((a, b) => {
    // 1단 — 섹션. null 을 sentinel 문자열로 바꾸지 않는다: 그러면 그 문자를 이름에 쓴
    // 섹션과 "섹션 없음"이 같은 값이 되고, 로케일에 따라 sentinel 이 맨 앞으로 가기도 한다.
    const aSection = a.pref?.section ?? null;
    const bSection = b.pref?.section ?? null;
    if (aSection !== bSection) {
      if (aSection === null) return 1;
      if (bSection === null) return -1;
      const bySection = aSection.localeCompare(bSection);
      if (bySection !== 0) return bySection;
    }

    // 2단 — 별표가 먼저.
    const aStarred = !!a.pref?.starredAt;
    const bStarred = !!b.pref?.starredAt;
    if (aStarred !== bStarred) return aStarred ? -1 : 1;

    // 3단 — 손으로 매긴 순서. 값이 있는 쪽이 앞이고, 둘 다 있으면 작은 값이 앞이다.
    const aOrder = a.pref?.sortOrder ?? null;
    const bOrder = b.pref?.sortOrder ?? null;
    if (aOrder !== bOrder) {
      if (aOrder === null) return 1;
      if (bOrder === null) return -1;
      if (aOrder !== bOrder) return aOrder - bOrder;
    }

    // 4단 — 이름.
    return (a.channel.name ?? '').localeCompare(b.channel.name ?? '');
  });
}

/**
 * 채널에 고정된 메시지 하나(#218).
 *
 * **채널 전역이다** — 보관(#153)과 같은 층이고, 음소거·즐겨찾기(#151, #152)처럼 계정별이
 * 아니다. 그래서 이 행에는 "누가 보는가"가 없고 `pinnedBy`("누가 고정했는가")만 있다.
 * `pinnedBy` 는 취향이 아니라 해제 권한의 근거다 — 해제는 고정한 사람 또는 admin 이다.
 *
 * `message` 를 통째로 싣는 이유: 핀 목록은 본문 한 줄을 미리 보여 줘야 쓸모가 있고,
 * 그것을 위해 클라이언트가 핀마다 메시지를 다시 물으면 목록 하나에 왕복이 N 번 생긴다.
 * 지워진 메시지는 여기 **아예 오지 않는다** — 서버가 `deleted_at is null` 로 조인한다.
 */
export interface PinRow {
  messageId: string;
  channelId: string;
  pinnedBy: string;
  pinnedAt: string;
  message: MessageRow;
}

/**
 * 나중에 볼 메시지 한 줄(#219). **개인 전용**이다 — 서버가 요청자 자신의 행만 내준다.
 * `createdAt`·`doneAt` 은 담은 시각·완료 시각이고, 메시지 자체의 시각은 `message.createdAt` 다.
 */
export interface SavedMessageRow {
  messageId: string;
  channelId: string;
  state: 'open' | 'done';
  createdAt: string;
  doneAt: string | null;
  /** 담아 둔 메시지가 지워졌는가. 지워져도 목록의 자리는 남는다(#219 결정 3). */
  deleted: boolean;
  /**
   * `deleted` 가 true 면 **null** 이다 — 지워진 메시지의 본문은 내주지 않는다.
   * 담은 뒤 그 채널을 볼 수 없게 된 경우(private 채널에서 빠짐)도 null 이다.
   * 옵셔널이 아니라 명시적 null 인 이유: 키가 사라지면 '아직 안 받았다'와 '삭제됐다'가
   * 한 화면이 된다.
   */
  message: MessageRow | null;
}

/**
 * 사람 집합을 한 handle 로 부르는 것(#230). 저장된 명단이다 — 계산된 질의가 아니다.
 *
 * 계정과 **같은 네임스페이스**를 쓴다. `@foo` 가 사람인지 집합인지 갈라지면
 * 안 되므로, 집합을 만들 때 같은 이름의 계정이 있으면 거절하고, 계정을 만들 때도
 * 같은 이름의 집합이 있으면 거절한다.
 */
export interface HandleGroupRow {
  id: string;
  handle: string;
  displayName: string;
  createdAt: string;
  /**
   * 지금 이 집합에 든 사람 수(#285). **옵셔널이 아니라 필수다** — 이 값을 안 실어 주는
   * 경로가 하나라도 있으면 화면은 "몇 명인지 모른다"를 그릴 방법이 없고, 결국 수를 아예
   * 안 보이는 쪽으로 떨어진다. 자동완성 후보가 `@release` 를 부르기 직전에 그것이
   * 한 사람인지 스무 사람인지 보여야 하는 유일한 자리다.
   *
   * 파생값이므로 저장하지 않고 조회할 때 센다 — 저장하면 구성원 추가·제거마다 두 곳을
   * 맞춰야 하고, 한쪽만 틀린 수가 화면에 남는다.
   */
  memberCount: number;
}

/**
 * 집합의 구성원. `account_id` 로 `account` 를 조인해 계정을 가져온다.
 */
export interface HandleGroupMemberRow {
  groupId: string;
  accountId: string;
}

export interface LeaseRow {
  repo: string;
  path: string;
  actorKeyId: string;
  expiresAt: string;
}

/**
 * 투영 워커가 들고 있는 **원자료**(#267). 서버 메모리에만 산다 — 마이그레이션 없음.
 *
 * `state` 는 여기서 파생된다(`projectionState`). 파생을 라우트 핸들러에 인라인으로
 * 두지 않는 이유: 같은 판정이 서버·클라이언트·문서에 세 벌 생기면 5분 임계값을 고칠 때
 * 한 벌만 고쳐지고 화면과 API 가 서로 다른 말을 한다.
 */
export interface ProjectionRuntime {
  /** 투영 URL 이 있어서 워커가 아예 만들어졌는가(`resolveProjectionUrl` 의 결과). */
  configured: boolean;
  /** 마지막으로 폴링한 저장소. 지금 서버는 늘 `null` 을 준다(옛 서버만 이름을 준다). */
  repo: string | null;
  lastLogIndex: number;
  /** 마지막 폴링 시각(ms). **이것이 살아 있는가의 신호다.** */
  lastPolledAt: number | null;
  /** 커서가 마지막으로 전진한 시각(ms). 신호가 **아니다** — 아래 주석 참고. */
  lastAdvancedAt: number | null;
  /** 마지막 폴링이 실패했으면 고정 문구(원문은 서버 로그). 성공 폴링이 지운다. */
  lastError: string | null;
}

export type ProjectionState = 'unconfigured' | 'stalled' | 'ok';

/**
 * 투영이 꺼져 있다는 사실을 사람·에이전트에게 말하는 **단 하나의 문구**(#381).
 *
 * 같은 사실을 말하는 자리가 셋이다: `LeasePanel` 의 ACTIVE WORK 배너(#267), `Sidebar`
 * 채널 편집의 repo 입력, 그리고 MCP `work.link` 응답. 셋이 각자 문자열을 들고 있으면
 * 문구를 고칠 때 한 벌만 고쳐지고 **화면과 API 가 같은 상태를 다른 말로 부른다** —
 * `projectionState` 를 shared 에 둔 것과 같은 이유다(판정 한 벌, 문구도 한 벌).
 *
 * 서버가 이것을 쓰는 것이 이상하지 않다: `work.link` 가 실어 보내는 것은 화면이 이미
 * 쓰는 그 문구이고, 에이전트가 사람에게 그대로 옮겨 적을 수 있어야 한다.
 */
export const PROJECTION_UNCONFIGURED_HEADLINE = '투영이 설정되지 않았다';
/** 무엇을 하면 되는지. 배너에서는 headline 아래 줄이다. */
export const PROJECTION_UNCONFIGURED_DETAIL = '앱 설정이나 AVCS_BASE_URL 로 켠다';
/** 한 줄로 써야 하는 자리(좁은 폼, API 응답)용. 위 둘에서 **파생**한다 — 세 번째 사본이 아니다. */
export const PROJECTION_UNCONFIGURED_NOTICE =
  `${PROJECTION_UNCONFIGURED_HEADLINE} — ${PROJECTION_UNCONFIGURED_DETAIL}`;

/** 투영 URL 이 어디서 왔는가. 화면이 이것을 사람 말로 바꿔 적는다. */
export type ProjectionUrlSource = 'app' | 'env';

export interface ResolvedProjectionUrl {
  url: string | null;
  /** url 이 null 이면 source 도 null — 출처 없는 값에 출처를 붙이지 않는다. */
  source: ProjectionUrlSource | null;
}

/**
 * 투영 URL 의 **표준형**. 이 값이 `projection_cursor`·`active_lease` 의 키가 되므로
 * (마이그레이션 042) 겉보기만 다른 두 문자열이 서로 다른 행을 뜻하면 안 된다 — 그러면
 * 오타가 아닌 저장 한 번이 전재스캔과 그 사이의 빈 `/leases` 를 만든다.
 *
 * `httpAvcsClient` 의 슬래시 자르기와 다른 관심사다: 그것은 요청 URL 조립의 방어선이고
 * 이것은 저장되는 키의 표준형이다.
 *
 * `new URL` 이 스킴·호스트 소문자화와 기본 포트 접기를 해 준다. 후행 슬래시는 오히려
 * `pathname` 에 `'/'` 로 채워 넣으므로 직접 자른다. 경로 대소문자는 손대지 않는다 —
 * 경로는 실제로 대소문자를 구분한다. 호스트의 후행 점도 자르지 않는다(그 나름의 함정이 있다).
 */
export function canonicalAvcsBaseUrl(raw: string): string | null {
  try {
    const u = new URL(raw);
    if (u.protocol !== 'http:' && u.protocol !== 'https:') return null;
    return `${u.protocol}//${u.host}${u.pathname.replace(/\/+$/, '')}`;
  } catch {
    return null;
  }
}

/**
 * env 와 앱 설정 중 **무엇으로 투영을 돌리는가**.
 *
 * 앱(DB)이 이긴다. env 는 앱 값이 없을 때만 쓰는 기본값이다. 이 판정이 서버(부팅·재설정)와
 * 라우트 응답 양쪽에 살면 화면과 API 가 같은 상태를 다른 말로 부른다 — `projectionState` 를
 * 여기 둔 것과 같은 이유다.
 *
 * 빈 문자열을 값으로 세지 않는다. 세면 지우기와 오타 저장이 같은 값이 된다.
 *
 * **돌려주는 `url` 은 표준형이다.** URL 이 (repo 와 함께) DB 키가 된 지금(042), env 든
 * 앱이든 여기를 거치지 않고 `baseUrl` 로 흘러가는 값이 없어야 한다 — 한쪽만 표준화하면
 * `AVCS_BASE_URL=http://a:3000/` 로 뜬 서버와 앱에서 `http://a:3000` 을 저장한 서버가
 * 여전히 다른 행을 쓴다. 표준형이 `null` 이면(값이 URL 형태가 아니면) 그 출처는 값이
 * 없는 것으로 취급하고 다음 출처로 떨어진다.
 */
export function resolveProjectionUrl(
  envUrl: string | null, appUrl: string | null,
): ResolvedProjectionUrl {
  const app = appUrl ? canonicalAvcsBaseUrl(appUrl) : null;
  if (app) return { url: app, source: 'app' };
  const env = envUrl ? canonicalAvcsBaseUrl(envUrl) : null;
  if (env) return { url: env, source: 'env' };
  return { url: null, source: null };
}

/** `GET`·`PUT /settings/projection` 의 응답. admin 전용 표면이다. */
export interface ProjectionConfigView extends ResolvedProjectionUrl {
  /** DB 에 저장된 값. null 이면 앱에서 정한 것이 없다. */
  appUrl: string | null;
  /** `AVCS_BASE_URL`. 지우기가 무엇으로 복귀하는지 화면이 말할 재료다. */
  envUrl: string | null;
}

/**
 * 폴링이 이보다 오래 안 돌았으면 멈춘 것으로 본다. 폴링 주기(25초)의 몇 배로 잡아
 * 한두 번 늦는 것을 장애로 오해하지 않는다.
 */
export const PROJECTION_STALL_MS = 5 * 60 * 1000;

/**
 * 원자료에서 상태 하나를 뽑는다. **커서가 안 움직이는 것 자체는 신호가 아니다** —
 * 아무도 커밋하지 않는 조용한 저장소도 커서가 그대로다. 그것을 장애로 부르면 정상인
 * 저장소가 영영 빨갛고, 사람은 곧 이 표시를 무시하게 된다. 신호는 `lastAdvancedAt`
 * 이 아니라 **`lastPolledAt`** 이다: 우리가 물어보고 있는가.
 */
export function projectionState(r: ProjectionRuntime, now: number = Date.now()): ProjectionState {
  if (!r.configured) return 'unconfigured';
  // 폴링을 아직 한 번도 못 했거나(null), 너무 오래됐거나, 마지막 시도가 실패했다.
  if (r.lastPolledAt === null) return 'stalled';
  if (now - r.lastPolledAt > PROJECTION_STALL_MS) return 'stalled';
  if (r.lastError) return 'stalled';
  return 'ok';
}

/**
 * `GET /projection/status` 의 응답. 원자료 + 파생 상태다.
 *
 * `connected`(avcs 소켓이 붙었는가)는 **여기 없다** — 그것은 `/healthz` 의 것이고,
 * 이 화면이 답하는 질문("투영이 돌고 있는가")과 다른 사실이다. 두 사실을 한 객체에
 * 실으면 화면이 어느 것을 믿어야 하는지 정하지 못한다.
 */
export interface ProjectionStatus extends ProjectionRuntime {
  state: ProjectionState;
}

/**
 * 서버가 자기에 대해 말하는 것 — `/healthz` 가 싣는다(#693).
 *
 * **왜 필요한가:** harkroom 는 하루에도 여러 번 릴리스되는데, 배포된 서버는 **조용히 낡는다.**
 * 화면에는 `Connected` 만 떠서 "지금 도는 서버가 어제 것인지" 를 알 방법이 없었고, 실제로
 * 머지 10분 전에 빌드된 이미지가 34시간을 돈 적이 있다(2026-09-10 멘션 폭주). 사람이
 * 재배포 여부를 판단하려면 **서버가 자기 버전을 말해야** 한다.
 *
 * 세 값이 각각 **다른 질문**에 답한다 — 그래서 하나로 합치지 않는다:
 *   `version`   무슨 릴리스인가.  앱 버전과 나란히 놓고 눈으로 견줄 수 있는 유일한 값이다.
 *   `commit`    정확히 무슨 코드인가. 릴리스 하나에도 커밋이 여럿 들어가므로 `git log` 로
 *               따지려면 이것이 필요하다.
 *   `startedAt` 언제 뜬 것인가.     "재배포가 먹었나" 에 즉답한다 — 버전이 안 바뀌는
 *               재빌드(같은 릴리스 안의 커밋)에서는 **이것만이 달라진다.**
 */
export interface ServerVersion {
  /** 지금 안 쓰는 하네스(`EXTRA_HARNESSES`)를 고를 수 있는 서버인가. 옛 서버엔 없다 — 없으면 꺼짐으로 읽는다. */
  extraHarnesses?: boolean;
  /**
   * 릴리스 버전(`X.Y.Z`). 정본은 `packages/desktop/src-tauri/tauri.conf.json` 이고
   * 서버 이미지는 그 파일을 그대로 실어 읽는다(`server/src/version.ts`).
   *
   * **`null` 은 "모른다"이지 "없다"가 아니다** — 그 파일이 없는 구성(부분 체크아웃 등)에서
   * 빈 문자열이나 `0.0.0` 을 지어내면 화면이 틀린 버전을 단언한다.
   */
  version: string | null;
  /** 빌드 때 심은 커밋 sha. 안 심었으면 `null` — 지어내지 않는다. */
  commit: string | null;
  /** 이 프로세스가 뜬 시각(ISO). 재시작할 때마다 바뀐다. */
  startedAt: string;
}

/**
 * `/healthz` 의 응답. `ok` 는 프로세스가 살아 있다는 뜻이고 그 이상을 말하지 않는다
 * (DB 는 `/readyz` 가 본다).
 */
export interface ServerHealth extends ServerVersion {
  ok: true;
  avcs: {
    connected: boolean;
    /**
     * avcs 주소가 정해져 있는가(env `AVCS_BASE_URL` 또는 앱 설정). `false` 면 `connected: false` 는 「끊김」이 아니라
     * 「미설정」이다. `null` 은 서버가 그 상태를 못 읽어 모른다는 뜻이고, 옛 서버엔 이 칸이 없다.
     */
    configured?: boolean | null;
  };
  /** 모바일 푸시(093). `off` 는 APNS_* 가 없다는 뜻, `degraded` 는 APNs 가 키를 거절했다는 뜻이다. 옛 서버엔 없다. */
  push?: 'off' | 'ok' | 'degraded';
  /** 초대 메일(149). `off` 면 SMTP 설정이 없다 — 초대는 화면에서 건넨다. 옛 서버엔 없다. */
  mail?: 'off' | 'on';
}

export interface ScheduledMessageView {
  id: string;
  channelId: string;
  authorId: string;
  threadRootId: string | null;
  body: string;
  sendAt: string;
  createdAt: string;
  sentMessageId: string | null;
  failedReason: string | null;
  canceledAt: string | null;
  /** 답글 예약이 걸린 스레드의 정해 둔 제목. 없으면 `null`, 옛 서버면 없다. */
  threadTitle?: { agent: string | null; manual: string | null } | null;
}

/**
 * 자동화의 시간 트리거(마이그레이션 064). cron 문자열 대신 좁은 모양만 받는다 — UI 가
 * 그대로 그릴 수 있고 검증이 쉽다. `time` 은 `tz` 의 벽시계 `HH:MM` 이다.
 * `weekdays` 는 0=일 … 6=토, `monthDay` 는 1~31(그달에 없으면 말일).
 */
export type AutomationSchedule =
  | { kind: 'schedule'; freq: 'daily'; time: string; tz: string }
  | { kind: 'schedule'; freq: 'weekly'; weekdays: number[]; time: string; tz: string }
  | { kind: 'schedule'; freq: 'monthly'; monthDay: number; time: string; tz: string };

/**
 * GitHub 이벤트 트리거(065). webhook 이 들어오면 이 필터를 지난 것만 회차가 된다.
 * `paths` 는 glob(`**`·`*`·`?`), `change` 는 그 경로가 **어떻게** 바뀌었을 때인가 —
 * "어댑터 파일이 **새로** 들어왔을 때"(`added`)를 가르려면 이 칸이 있어야 한다.
 */
export interface AutomationGithubTrigger {
  kind: 'github';
  /** `owner/name`. 대소문자는 가리지 않는다. */
  repo: string;
  event: 'push' | 'pull_request.merged' | 'release.published' | 'workflow_run.completed';
  /** push 는 ref 의 브랜치, PR 은 base 브랜치. 없으면 모든 브랜치. */
  branch?: string;
  paths?: string[];
  change?: 'any' | 'added' | 'modified' | 'removed';
}

/** 범용 hook(065) — GitHub Actions 의 curl 한 줄, CI, Jira 등. 필터 없이 들어오면 돈다. */
export interface AutomationWebhookTrigger { kind: 'webhook' }

/**
 * 같은 원인의 실패가 `channelIds` 에서 되풀이되면. 적은 채널만 센다. 부를 에이전트는 본문 맨 앞의 `@handle` 이다.
 * 서버가 `GET /automations` 에 `failureTrigger: true` 를 실을 때만 새로 저장할 수 있고, `failureTriggerCalls: true` 가 없으면 세기만 하고 부르지 않는다.
 */
export interface AutomationFailureTrigger { kind: 'failure'; channelIds: string[] }

export type AutomationTrigger = AutomationSchedule | AutomationGithubTrigger | AutomationWebhookTrigger | AutomationFailureTrigger;
export type AutomationTriggerKind = AutomationTrigger['kind'] | 'manual';

export interface AutomationView {
  id: string;
  ownerId: string;
  /** 글이 올라갈 곳 — 채널이든 DM 이든 채널 id 하나다. */
  channelId: string;
  name: string;
  body: string;
  trigger: AutomationTrigger;
  enabled: boolean;
  nextAt: string | null;
  pausedReason: string | null;
  consecutiveFailures: number;
  /** 외부 수신이 켜져 있으면 켠 시각. 키 원문은 켤 때 한 번만 준다(`AutomationIngressIssued`). */
  ingressEnabledAt: string | null;
  /** 디바운스 병합 창(초, 071). null 이면 이벤트마다 한 번. 외부 이벤트 트리거에만 뜻이 있다. */
  debounceSec: number | null;
  /** 에이전트가 제안했으면 그 계정(072). 사람이 직접 만들었으면 null. */
  proposedBy: string | null;
  /** 승인 시각. **null 이면 제안 상태**다 — 시계도 입구도 돌지 않는다. */
  approvedAt: string | null;
  createdAt: string;
  updatedAt: string;
  /**
   * 가장 최근 회차 한 건. 카드 머리 「마지막 실행」 줄과 [지금 한 번 돌리기] 결과 줄이 읽는다.
   * 한 번도 안 돌았으면 null. 옛 서버는 안 준다(undefined).
   */
  lastRun?: AutomationLastRun | null;
}

/**
 * 이미 있는 자동화의 수정 제안(`GET /automations` 의 `edits`). null 인 칸은 「그대로」다. 다시 제안하면 `id` 가 바뀌고, 승인·거절은 본 `id` 에만 듣는다.
 */
export interface AutomationEditView {
  id: string;
  automationId: string;
  proposedBy: string;
  name: string | null;
  body: string | null;
  channelId: string | null;
  trigger: AutomationTrigger | null;
  debounceSec: number | null;
  createdAt: string;
}

export interface AutomationLastRun {
  id: string;
  status: AutomationRunView['status'];
  triggerKind: AutomationTriggerKind | string;
  createdAt: string;
  /** 글이 올라갔으면 그 메시지. */
  messageId: string | null;
  /** 실패·건너뜀 사유 코드(`expired`·`channel_archived` 등). */
  error: string | null;
}

/** 수신을 켜거나 키를 다시 받을 때 **한 번만** 오는 값. */
export interface AutomationIngressIssued {
  key: string;
  /** 서버 기준 상대 경로. 앞에 서버 주소를 붙여 GitHub 에 넣는다. */
  githubPath: string | null;
  genericPath: string;
}

export interface AutomationRunView {
  id: string;
  automationId: string;
  eventKey: string;
  triggerKind: AutomationTriggerKind | string;
  status: 'pending' | 'sent' | 'failed' | 'skipped';
  messageId: string | null;
  error: string | null;
  createdAt: string;
  finishedAt: string | null;
  /** 이 회차를 돌린 에이전트(082, MCP `automation.run`). 사람·시계·외부 이벤트 회차는 null. 옛 서버는 안 준다. */
  initiatedBy?: string | null;
  /** 그 턴을 띄운 소유자의 메시지(082). 이력이 "누가 시켰나"로 링크한다. */
  causeMessageId?: string | null;
}

/** 자동화가 쓴 메시지의 `meta.automation`. 이름줄의 ⚡ 칩이 이것을 읽는다. */
export interface AutomationMessageMeta {
  id: string;
  name: string;
  trigger: AutomationTriggerKind | string;
  runId: string;
  /** 에이전트가 돌린 회차면 그 에이전트 id(082). */
  initiatedBy?: string;
}

/**
 * 앱 수준 하트비트 프레임(`/ws`). 서버가 `intervalMs` 마다 모든 이벤트 소켓에 보낸다.
 *
 * 프로토콜 ping/pong 은 클라이언트의 네트워크 층이 자동으로 답하므로 **클라이언트 쪽에서는 보이지 않는다.**
 * 서버가 죽은 소켓을 끊어도 중간(프록시·엣지)이 클라이언트 쪽 다리를 열어 둔 채 두면, 클라이언트는
 * 무언가를 보내 RST 를 받기 전까지 「붙어 있다」고 믿는다(반쯤 열린 좀비 연결). 이 프레임은
 * 클라이언트가 **받는 쪽에서** 살아 있음을 재게 한다: 첫 프레임을 받은 뒤 `intervalMs` 의 2.5배 동안
 * 아무 프레임도 못 받으면 클라이언트가 스스로 닫고 다시 붙는다.
 *
 * `WsServerEvent` 에 넣지 않는다 — 소켓 층(ws.ts·ws.dart)이 걸러 내고 상태 층까지 올리지 않는다.
 * 옛 클라이언트는 모르는 `type` 을 무시하므로 받아도 해가 없다. 옛 서버는 이 프레임을 보내지 않으므로,
 * 클라이언트는 첫 프레임을 받기 전에는 감시를 켜지 않는다(켜면 옛 서버에 붙은 새 앱이 계속 끊는다).
 */
export interface WsHeartbeatFrame {
  type: 'hb';
  /** 다음 hb 까지의 간격(ms). 클라이언트는 이 값으로 기한을 잡는다. */
  intervalMs: number;
}

export const WS_HEARTBEAT_TYPE = 'hb' as const;

/** 마지막 프레임 뒤 이만큼(주기의 배수) 아무것도 못 받으면 좀비로 본다. 2주기 + 반 주기 여유. */
export const WS_HEARTBEAT_STALE_FACTOR = 2.5;

export type WsServerEvent =
  | { type: 'message.created'; message: MessageRow; audience: 'all' | string[] }
  | { type: 'message.updated'; message: MessageRow; audience: 'all' | string[] }
  | { type: 'message.deleted'; channelId: string; messageId: string; audience: 'all' | string[] }
  | { type: 'inbox.updated'; accountId: string }
  /** 리스가 바뀌었다 — `/leases` 를 다시 읽으라는 신호다. 저장소는 싣지 않는다. */
  | { type: 'lease.changed' }
  | { type: 'presence.changed'; accountId: string; online: boolean }
  | { type: 'presence.snapshot'; online: string[] }
  /**
   * 에이전트 세션이 **사람 손을 기다린다**(2026-09-08). 데스크탑이 그 스레드의 터미널
   * 패널을 연다 — 관문에 걸린 턴은 화면에 아무 신호도 남기지 않아서, 사람은 [터미널 열기]를
   * 누를 이유조차 모른다. 그래서 앱이 먼저 말해야 한다.
   *
   * **attach 소켓이 아니라 이 소켓으로 오는 이유**: attach 는 이미 붙은 세션에만 온다.
   * 여기서 알려야 하는 것은 **아직 아무도 안 보고 있는 세션**이다.
   */
  | { type: 'agent.attention'; sessionId: string; channelId: string;
      threadRootId: string | null; agentAccountId: string; agentHandle: string;
      /** 막힌 계정의 풀·계정 **순번**(계정 칩 ③ — 서버에는 계정 이름을 보내지 않는다, #1039). 생략은 모른다. */
      claudePoolRank?: number; claudeAccountRank?: number | null }
  /**
   * 사람을 불렀던 세션이 끝났다(2026-10-09). `agent.attention` 은 걸릴 때 한 번만 오므로,
   * 앱의 관문 카드는 이것(또는 사람이 그 터미널을 연 것)으로 닫힌다. 부른 적 없는 세션의
   * 끝은 오지 않는다. 낡은 서버는 보내지 않는다 — 그때 카드는 × 로 닫힌다.
   */
  | { type: 'agent.attention.cleared'; sessionId: string; channelId: string;
      threadRootId: string | null; agentAccountId: string }
  /**
   * 사람이 자기 상태를 바꿨다(#186). presence 와 **별개의 이벤트**다 — 상태 변경은
   * `presence.changed` 를 만들지 않고, 연결이 끊겨도 상태는 남는다.
   */
  | { type: 'status.changed'; accountId: string; status: AccountStatus; statusText: string | null }
  /**
   * 누군가 자기 프로필 사진을 바꿨다(#159). 바이트가 아니라 id 만 보낸다 — 받는 쪽이 그
   * id 로 아바타를 받아 오고, 지우기는 null 이다.
   */
  | { type: 'avatar.changed'; accountId: string; avatarAttachmentId: string | null }
  /**
   * 워크스페이스 아이콘이 바뀌었다(077). 바이트가 아니라 id 만 보낸다 — 받는 쪽이
   * `GET /workspace/icon` 으로 다시 받고, 지우기는 null 이다.
   */
  | { type: 'workspace.icon.changed'; iconAttachmentId: string | null }
  /**
   * 누군가 자기 handle 을 바꿨다(#271). 데스크탑은 디렉터리만 갱신하면 본문은 다음 렌더에
   * 새 이름으로 나온다 — 매핑이 그 일을 한다.
   */
  | { type: 'account.handle_changed'; accountId: string; newHandle: string }
  // 리액션은 델타로 보낸다 — 메시지 전체를 다시 실으면 한 번 누를 때마다 본문이 오간다.
  | { type: 'reaction.added'; channelId: string; messageId: string; emoji: string; accountId: string; audience: 'all' | string[] }
  | { type: 'reaction.removed'; channelId: string; messageId: string; emoji: string; accountId: string; audience: 'all' | string[] }
  /**
   * 지금 이 채널에서 입력 중인 사람들. started/stopped 두 이벤트가 아니라 **상태 전체**를
   * 보내는 이유: 두 이벤트면 클라이언트가 두 곳에서 같은 맵을 갱신하고 그 두 곳이 갈라진다.
   * 받는 사람 자신은 목록에서 빠져 있다 — 자기 그림자를 그리지 않게, 서버가 한 곳에서 거른다.
   */
  | { type: 'typing.changed'; channelId: string; accountIds: string[]; audience: 'all' | string[] }
  // 채널 목록 변경(#284). public 은 전원, private 은 멤버만 받는다.
  | { type: 'channel.created'; channel: ChannelRow; audience: 'all' | string[] }
  | { type: 'channel.updated'; channel: ChannelRow; audience: 'all' | string[] }
  | { type: 'channel.deleted'; channelId: string; audience: 'all' | string[] }
  // 채널 멤버십 변경(#300). 목록 수신자는 #284 의 channelListAudience 를 쓴다.
  | { type: 'channel.member_added'; channelId: string; accountId: string; audience: 'all' | string[] }
  | { type: 'channel.member_removed'; channelId: string; accountId: string; audience: 'all' | string[] }
  // 핸들 집합 변경(#300). 로그인한 전원에게 간다.
  | { type: 'handle_group.changed'; groupId: string; audience: 'all' | string[] }
  /**
   * 에이전트 팀 변경(#172). 집합의 `handle_group.changed` 와 **같은 모양**이고 같은 이유다:
   * 팀을 부를 수 있게 된 뒤로 팀 이름은 자동완성 후보이고, 팀원 수는 "몇 명을 불렀는가"의
   * 유일한 출처다(`AgentTeamRow.memberCount`). 새 팀이 생겨도 알리지 않으면 그 이름은
   * **다음 새로고침까지 아무의 자동완성에도 나타나지 않고**, 팀원이 바뀌어도 화면은 옛 수로
   * 조용한 실패를 판정한다.
   *
   * 로그인한 전원에게 간다 — 팀 이름은 누구나 부를 수 있으므로(라우트 `GET /teams` 도
   * `requireAccount` 다) 수신자를 좁힐 근거가 없다.
   *
   * `teamId` 만 보낸다: 목록은 서버에 하나뿐이고, 여기서 한 건만 끼워 넣으면 그 사이 다른
   * admin 이 한 변경이 화면에서 사라진다(스킬 이벤트의 같은 판단).
   */
  | { type: 'agent_team.changed'; teamId: string; audience: 'all' | string[] }
  // 담기/해제/상태 변경(#219). 본인의 소켓에만 온다.
  | { type: 'saved.changed'; messageId: string; state: 'open' | 'done' | null; accountId: string }
  /** 오퍼레이터가 등록·폐기·접속·단절됐다. 목록을 다시 읽으라는 신호다. */
  | { type: 'operator.changed'; operatorId: string; audience: 'all' | string[] }
  /**
   * 내 기기의 구독 사용량이나 「사용량 올리기」가 바뀌었다. **신호뿐이다** — 값과 이름은 싣지 않고 기기 주인에게만 간다.
   * 화면은 `GET /accounts/me/provider-usage` 를 다시 부른다. 올리기 전 안내를 확인했을 때(`noticeConfirmed`)는 기기 하나의 일이
   * 아니라서 `operatorId` 가 없다.
   */
  | { type: 'usage.changed'; operatorId: string; uploadSwitched?: true; audience: string[] }
  | { type: 'usage.changed'; operatorId?: undefined; noticeConfirmed: true; audience: string[] }
  /** 새로고침이 시작됐다(`asked`·`offline`)거나 기기 하나의 새로고침이 바뀌었다(`state`). 화면은 다시 부르기만 하면 된다. */
  | { type: 'usage.changed'; operatorId?: undefined; refresh: { n: number; asked: string[]; offline: string[] }; audience: string[] }
  | { type: 'usage.changed'; operatorId: string; refresh: { n: number; state: string }; audience: string[] }
  /** 에이전트의 배정이 바뀌었다. 화면은 그 에이전트 하나만 다시 읽는다. */
  | { type: 'agent_assignment.changed'; agentId: string; audience: 'all' }
  /** grant 나 역할이 바뀌었다. 그 계정의 화면 게이트가 다시 서야 한다. */
  | { type: 'grant.changed'; accountId: string; audience: 'all' | string[] }
  /**
   * 링크 미리보기가 준비됐다(#215). 가져오기는 비동기라 메시지가 먼저 뜨고 카드가 뒤에
   * 온다 — 이 이벤트가 없으면 카드는 **다음에 그 메시지를 다시 그릴 때까지** 안 보인다.
   * URL 만 보낸다: 카드 내용은 받는 쪽이 `GET /link-previews` 로 읽는다(캐시가 하나다).
   */
  | { type: 'link_preview.ready'; url: string; audience: 'all' | string[] }
  /**
   * 워크스페이스 스킬(#140·#311). 제안·승인·비활성을 알린다.
   *
   * **`audience` 가 없다 — 전 소켓으로 간다.** 스킬 목록과 본문은 `GET /skills` 가
   * `requireAccount` 로 이미 로그인한 계정 전원에게 열려 있으므로, 이벤트를 좁혀도
   * 감출 수 있는 것이 없다. 승인은 워크스페이스 전체에 영향을 주는 사실이라
   * 열려 있는 설정 화면이 누구 것이든 같이 갱신되는 편이 맞다.
   */
  | { type: 'skill.proposed'; skill: WorkspaceSkillView; channelId: string }
  | { type: 'skill.approved'; skill: WorkspaceSkillView }
  | { type: 'skill.disabled'; skill: WorkspaceSkillView }
  /**
   * 스레드 × 에이전트 모델 지정이 바뀌었다(079). `row` 가 null 이면 풀렸다. 채널을 볼 수
   * 있는 사람에게 간다 — 스레드 머리 칩이 다시 그린다.
   */
  /** 스레드 상태 리액션이 바뀌었다(D안). `null` 이면 뗐다. */
  | { type: 'thread.status'; channelId: string; rootId: string;
      statusReaction: import('./threadStatus.js').ThreadStatusReaction | null; audience: 'all' | string[] }
  | { type: 'thread.agent_model.changed'; channelId: string; threadRootId: string; agentId: string;
      row: ThreadAgentModelView | null; audience: 'all' | string[] }
  /**
   * 이 스레드를 보고처로 둔 깨움이 걸렸다·떴다·접혔다(2026-10-06). **신호뿐이다** — 사유·앵커·누가 건 것인지는
   * 싣지 않는다(채널 청중 전원에게 가므로). 화면은 `GET /threads/:rootId/report-wakes` 를 다시 불러 자기 권한으로
   * 거른 값을 받는다.
   */
  | { type: 'thread.reportWakes.changed'; channelId: string; rootId: string; audience: 'all' | string[] }
  /**
   * 이 스레드에서 도는 턴이 생기거나 사라졌다(R1). **신호뿐이다** — 어느 에이전트인지는 싣지 않는다.
   * 화면은 `GET /threads/:rootId/turns` 를 다시 불러 `{ turns: [{ agentAccountId, startedAt }] }` 를 받는다.
   */
  | { type: 'thread.turns.changed'; channelId: string; rootId: string; audience: 'all' | string[] }
  /**
   * 이 스레드가 맡긴 일의 턴이 **다른 스레드에서** 시작했거나 끝났다. **신호뿐이다** — 어느 스레드의 누구인지는 싣지 않는다.
   * 그 일이 도는 채널도 볼 수 있는 사람에게만 온다. 화면은 `GET /threads/:rootId/progress`(목록은 `GET /channels/:channelId/progress`)를
   * 다시 부른다. 턴이 아닌 것이 바뀐 때에는 오지 않으므로 느린 폴을 함께 둔다.
   */
  | { type: 'thread.progress.changed'; channelId: string; rootId: string; audience: 'all' | string[] }
  /**
   * 스레드 계획판이 바뀌었다(P1). `progress` 는 **청중 기준**으로 센다 — 연결 그룹은 부모 채널 청중이 다 볼 수 있는
   * 자식(public standard 채널이거나 같은 채널)만 열고 나머지는 볼 수 없음으로 센다. 그래서 사람마다 다를 수 없고
   * 목록 칩에 그대로 쓴다. 패널은 `GET /threads/:rootId/plan` 으로 자기 권한 값을 받는다. 계획이 지워졌으면 `rev`·`progress` 가 null.
   * `progress.undisposed`(「손볼 곳」 단계 수)는 서버가 읽었을 때만 실린다 — 목록 행의 `planProgress.undisposed` 와 같은 셈이다.
   * 없으면 「모른다」다(옛 서버·판정이 꺼진 서버).
   */
  | { type: 'thread.plan.changed'; channelId: string; rootId: string; rev: number | null;
      progress: (import('./planGraph.js').PlanProgress & { undisposed?: number }) | null; audience: 'all' | string[] }
  /** 스레드 제목이 바뀌었다(마이그 250) — 에이전트가 처음 적었거나 사람이 고쳤거나 비웠다. 둘 다 없으면 `title` 이 null. */
  | { type: 'thread.title.changed'; channelId: string; rootId: string; title: ThreadTitle | null; audience: 'all' | string[] };

/** 스레드 제목 두 칸(마이그 250) — 에이전트가 한 번 적은 것과 사람이 고친 것. */
export interface ThreadTitle {
  agent: string | null;
  manual: string | null;
}

/** 채널 목록 행에 싣는 계획 진행률 — 진행률에 판 번호를 붙여 열린 패널이 다시 읽을지 견준다. */
export type ThreadPlanProgress = import('./planGraph.js').PlanProgress & {
  rev: number;
  /**
   * 계획의 마지막 쓰기 시각(P6, architect 지적). 연결 자식이 바뀌면 rev 는 그대로인데 진행률은 바뀐다 — 화면이 rev 만 견주면
   * 낡은 값을 못 알아챈다. 실시간 이벤트(`thread.plan.changed`)에는 없다(목록 행에만).
   */
  updatedAt?: string;
  /**
   * 「손볼 곳」 단계 수 — 서버의 단계 처분 판정에서 미처분으로 남은 단계. **없으면 「모른다」다** — 쓰기 응답·옛 서버·
   * 판정이 꺼진 서버에는 없다(실시간 이벤트는 서버가 읽었을 때 싣는다). 화면은 `planUndisposedCount` 로 읽는다(수가 아니거나 음수면 모름, 단계 수를 넘으면 단계 수로 자른다).
   */
  undisposed?: number;
};

/** 연결 그룹 하나가 가리키는 자식 스레드. 볼 수 없거나 없는 스레드는 `hidden` 이고 채널·진행률을 싣지 않는다. */
export interface ThreadPlanLinkedView {
  groupId: string;
  rootId: string;
  hidden: boolean;
  channelId: string | null;
  progress: import('./planGraph.js').PlanProgress | null;
}

/** `GET /threads/:rootId/plan` 의 계획. 파생 상태·진행률은 **보는 사람 권한으로 거른** 연결 맵으로 센다. */
export interface ThreadPlanView {
  rootId: string;
  channelId: string;
  doc: import('./planGraph.js').PlanDoc;
  rev: number;
  updatedAt: string;
  /** 마지막으로 쓴 계정 id. 자동 갱신(2차)이나 지워진 계정이면 null. */
  updatedBy: string | null;
  /** 쓰기 검사(080)에 걸린 판 — 화면에는 보이되 러너는 싣지 않는다. */
  flagged: { reason: string } | null;
  derived: import('./planGraph.js').PlanDerived;
  progress: import('./planGraph.js').PlanProgress;
  linked: ThreadPlanLinkedView[];
  /** 담당별 자리. 옛 서버면 없다. */
  seats?: import('./planGraph.js').PlanSeat[];
  /** 가장 긴 미완 사슬(단계 id, 앞에서 뒤로). 옛 서버면 없다. */
  criticalPath?: string[];
  /** 자동 진행. 꺼져 있으면 `null`, 옛 서버면 없다. 켠 근거는 사람 글이다. */
  auto?: ThreadPlanAuto | null;
  /**
   * 「손볼 곳」 — 서버의 단계 처분 판정에서 **미처분**으로 남은 단계(단계 id → 꼴·근거). 미처분이 없거나 판정이 꺼져 있으면
   * 키가 없다. 추정이 아니라 판정이라 화면은 실선으로 그린다.
   */
  undisposed?: Record<string, ThreadPlanUndisposed>;
  /**
   * 단계의 「멈춤?」·「한도 대기」 표시(V7, 서버 스위치 `HARKROOM_PLAN_HOLD_MARKS`). 실을 단계가 없거나 스위치가 꺼져 있으면 키가 없다.
   * 보여 주기만 한다 — 화면은 [`readPlanHold`] 로 모양을 본 것만 그린다.
   */
  holds?: Record<string, ThreadPlanHold>;
}

/** 한도 대기의 갈래 — `key_cap`(API 키 하루 상한) · `quota`(구독 사용 한도) · `rate_limit`(모델 회사의 429). */
export const PLAN_QUOTA_WAITS = ['key_cap', 'quota', 'rate_limit'] as const;
export type PlanQuotaWait = (typeof PLAN_QUOTA_WAITS)[number];

export interface ThreadPlanHold {
  /** 그 단계로 넘긴 일에 진전 없는 회차가 서 있다. `since` 는 마지막 진전 시각, `cardId` 는 열린 멈춤 카드 글. */
  stall?: { idle: number; since: string; cardId?: string };
  /** 그 단계의 담당이 한도 대기 예약으로 기다린다. `wakeAt` 은 다시 도는 시각. */
  quotaWait?: { wakeAt: string; wait: PlanQuotaWait };
}

/** 서버가 준 표시 하나를 읽는다 — 모양이 틀린 칸은 버리고, 남는 칸이 없으면 `null`. */
export function readPlanHold(raw: unknown): ThreadPlanHold | null {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as { stall?: Record<string, unknown>; quotaWait?: Record<string, unknown> };
  const out: ThreadPlanHold = {};
  const st = r.stall;
  if (st && typeof st === 'object' && typeof st.idle === 'number' && Number.isInteger(st.idle) && st.idle >= 1
    && typeof st.since === 'string' && Number.isFinite(Date.parse(st.since))) {
    out.stall = { idle: st.idle, since: st.since, ...(typeof st.cardId === 'string' && /^[0-9a-fA-F-]{36}$/.test(st.cardId) ? { cardId: st.cardId } : {}) };
  }
  const q = r.quotaWait;
  if (q && typeof q === 'object' && typeof q.wakeAt === 'string' && Number.isFinite(Date.parse(q.wakeAt))
    && (PLAN_QUOTA_WAITS as readonly unknown[]).includes(q.wait)) {
    out.quotaWait = { wakeAt: q.wakeAt, wait: q.wait as PlanQuotaWait };
  }
  return out.stall || out.quotaWait ? out : null;
}

/** 미처분 꼴 — 서버 `Shape` 그대로. 모르는 꼴은 화면이 그리지 않는다. */
export const PLAN_UNDISPOSED_SHAPES = ['idle', 'startable', 'no_assignee', 'human_no_card', 'blocked_no_reason', 'review_due'] as const;
export type PlanUndisposedShape = (typeof PLAN_UNDISPOSED_SHAPES)[number];

export interface ThreadPlanUndisposed {
  shape: PlanUndisposedShape;
  /** 처음 미처분으로 본 때. */
  since: string;
  /** 관리자를 부른 때. 아직 안 불렀으면 `null`. */
  wokenAt: string | null;
  /** 다시 보기로 한 때(`review_due` 꼴). */
  reviewAt?: string;
  /** 판정 근거 — 그 단계에 무엇이 걸려 있었나(있음/없음만. 무엇인지는 싣지 않는다). */
  signals?: Partial<Record<'delegation' | 'turn' | 'card' | 'watch' | 'dep', boolean>>;
}

export interface ThreadPlanAuto {
  /** 끝점 단계·그룹 id. */
  until: string;
  /** 켠 근거가 된 사람 글. 지워지면 `null`. */
  sourceMessageId: string | null;
  /** 그 글을 쓴 사람. 지워진 계정이면 `null`. */
  by: string | null;
  at: string;
}

/**
 * 워크스페이스 스킬 하나의 뷰(#140·#311).
 *
 * 세 묶음(대기·승인됨·비활성)은 이 세 시각으로 갈린다: `approvedAt` 도 `disabledAt` 도
 * 없으면 대기, `approvedAt` 만 있으면 승인됨, `disabledAt` 이 있으면 비활성이다.
 * (거부와 비활성은 서버에서 같은 경로다 — 미승인 스킬을 비활성한 것이 거부다.)
 */
export interface WorkspaceSkillView {
  slug: string;
  body: string;
  proposedBy: string;
  proposedAt: string;
  approvedBy: string | null;
  approvedAt: string | null;
  disabledAt: string | null;
  /** 쓰기 검사(서버 080)에 걸린 제안이면 그 시각과 이유. 옛 서버는 주지 않는다. */
  flaggedAt?: string | null;
  flagReason?: string | null;
  /** 에이전트가 바로 쓴 본문을 사람이 아직 확인하지 않았으면 그때부터의 시각과, 마지막으로 확인된 본문(없으면 null). 옛 서버는 주지 않는다. */
  unconfirmedAt?: string | null;
  confirmedBody?: string | null;
}

/**
 * 스킬 사용 기록(D3, 2026-10-01). `GET /skills` 목록의 각 항목에 `WorkspaceSkillView` 와 함께
 * 실린다 — 단건 조회·이벤트에는 없고, 이 기록이 생기기 전 서버도 안 준다. 그래서 받는 쪽은
 * `Partial` 로 읽고, 없으면 "모른다"로 그린다. 사용은 claude 하네스만 센다(codex·opencode 는
 * 기록이 남지 않는다).
 */
export interface SkillUsageView {
  useCount: number;
  lastUsedAt: string | null;
  /** 안 쓰는 후보 — 승인 14일 경과·최근 30일 사용 없음. 자동으로 끄지 않는다(사람이 끈다). */
  staleCandidate: boolean;
}

export type SkillGroupId = 'pending' | 'approved' | 'disabled';

/**
 * 이 스킬이 어느 묶음인가(#311). **판정은 여기 한 곳이다** — 화면이 세 자리에서 각각
 * `!approvedAt && !disabledAt` 같은 식을 다시 쓰면, 비활성된 승인 스킬이 두 묶음에
 * 동시에 뜨는 식으로 갈라진다. 순서가 곧 규칙이다: 비활성이 승인을 이긴다.
 */
export function skillGroupOf(skill: WorkspaceSkillView): SkillGroupId {
  if (skill.disabledAt) return 'disabled';
  if (skill.approvedAt) return 'approved';
  return 'pending';
}

/**
 * ── Phase 2 attach: 러너 PTY ↔ 서버 ↔ 데스크탑 xterm 릴레이 ──
 *
 * 이 절의 타입이 **불투명 우체국**(서버는 내용을 열지 않고 나르기만 한다)의 계약이다. 바이트는 항상 `data: string`
 * (base64) 로만 오간다 — 서버는 봉투(JSON)를 열어 `sessionId` 만 읽고 `data` 는
 * **절대 디코드하지 않는다.** 디코드하면 잘린 UTF-8 이 U+FFFD 로 치환되고 ANSI
 * 이스케이프가 깨져 xterm 이 화면을 재구성하지 못한다(`packages/agent/src/pty.ts`
 * 의 `RingBuffer` 주석이 같은 이유로 문자 경계 정렬을 거부한다).
 *
 * base64 를 고른 이유: WS 는 바이너리 프레임을 실을 수 있지만, 한 소켓에 세션이
 * 여럿 다중화되므로 프레임마다 `sessionId` 가 붙어야 한다. 봉투를 JSON 으로 두고
 * 바이트만 base64 로 싣는 것이 "봉투는 열고 내용은 안 연다"를 코드 모양으로
 * 드러내는 가장 단순한 방법이다.
 */

/** 진행 중인 PTY 세션 하나. 러너가 announce 하고 서버가 인메모리로만 들고 있다. */
export interface AgentSessionView {
  /** 러너가 만든 세션 식별자(UUID). 스레드 키가 아니다 — URL 경로에 실려야 한다. */
  sessionId: string;
  /** 이 세션을 돌리는 에이전트 계정. attach 권한은 이 계정의 `ownerAccountId` 가 판정한다. */
  agentAccountId: string;
  channelId: string;
  /** 스레드 루트. 채널 최상위 멘션은 그 멘션 메시지가 루트다(#98). */
  threadRootId: string | null;
  harness: AgentHarness;
  /** 러너가 이 세션을 연 시각(ISO). 러너 시계다 — 서버가 찍지 않는다(러너만 아는 사실이다). */
  startedAt: string;
  /**
   * 이 PTY 가 어떤 턴인가(#337). `'mention'` 은 멘션이 띄운 비대화형 턴, `'interactive'`
   * 는 사람이 [터미널 열기]로 스스로 연 턴이다 — 데스크탑이 "지금 사람이 조종 중"을
   * 구분해 그릴 수단이다. 없으면(구 러너) 알 수 없다는 뜻이지 멘션 턴이라는 뜻이 아니다.
   */
  mode?: 'mention' | 'interactive';
  /**
   * 이 세션의 PTY stdin 이 **사람의 입력을 실제로 받을 수 있는가**(#369).
   *
   * **`mode` 로 대신할 수 없다.** 판정의 근거는 턴의 종류가 아니라 자식의 fd 0 이 무엇인가
   * 하나다: 러너가 `stdinFile` 을 넘긴 턴은 `sh -c 'exec <하네스> ... < <파일>'` 로 감싸여
   * 자식의 stdin 이 PTY slave 가 아니라 일반 파일이고, 그 파일이 EOF 에 닿은 뒤 PTY master
   * 로 쓴 바이트는 자식에게 **도달하지 않는다**(#369 재현). 하네스 종류(`claude -p` 인지)로
   * 재지 않는 이유도 같다 — 하네스가 늘어도 이 사실은 그대로다.
   *
   * `false` 면 서버는 그 세션의 뷰어에게 writer 차례를 주지 않는다. 없는 것을 있다고
   * 표시하지 않는다(docs/design.md §4): 쳐도 아무 데도 안 가는 입력창이 최악이다.
   *
   * **없으면(`undefined`) `false` 와 다르다.** `mode` 와 같은 이유로 옵셔널이다 — `#346`
   * 시절의 러너는 `input` 능력은 선언하면서 이 필드는 모른다. 그때 서버는 여전히 입력을
   * 닫지만(모르는 것을 열 수는 없다) 이유는 `'observe-only'` 가 아니라
   * `'runner-outdated'` 다: 그 세션의 stdin 이 파일이라는 사실을 확인한 적이 없으므로,
   * 확인한 척하면 화면이 다시 원인을 지어내는 것이 된다(이 이슈가 멈추려던 바로 그것).
   * 러너 쪽 계약(`OpenSessionInput.acceptsInput`)은 옵셔널이 아니다 — 새 러너가 실수로
   * 빠뜨리면 그 기본값이 곧 판정이 되기 때문이다.
   */
  acceptsInput?: boolean;
  /**
   * 이 턴이 **실제로 쓰고 있는 claude 계정 이름**(다중 계정 3단계).
   *
   * 왜 필요한가: 계정 풀은 러너가 기동할 때 정하고, 한도에 걸리면 `withAccountFailover`
   * 가 **턴 단위로** 다음 계정으로 넘긴다. 그 사실이 지금까지 러너 콘솔 한 줄에만
   * 남아서, 사람은 등록한 계정 중 무엇이 지금 도는지 알 수 없었다 — 화면에 그 사실이
   * 없으니 사용량도, 한도에 걸려 넘어간 순간도 볼 수 없다.
   *
   * **셋을 구분한다.** `string` 은 그 이름의 계정이고, `null` 은 풀이 비어
   * **시스템 기본 로그인**(`~/.claude`)으로 돈다는 뜻이며, 없으면(`undefined`) **모른다** —
   * 이 필드를 싣지 않는 러너이거나 claude 하네스가 아닌 턴이다. `mode`·`acceptsInput` 과
   * 같은 규율이다: 모르는 것을 기본값으로 적으면 화면이 원인을 지어낸다.
   *
   * 이름만 싣는다 — 이메일·configDir 경로는 싣지 않는다(`main.ts` 의 계정 로그와 같은
   * 규율이다). 화면은 사람이 계정 설정에서 본 그 이름만 필요하다.
   *
   * **더는 싣지 않는다(2026-11-12, 서버에 계정 이름을 보내지 않는다 — #1039·계정 칩 A).** 계정 이름은 계정 풀의
   * 폴더 이름이라 사람 이름일 수 있다. 새 러너는 순번(`claudePoolRank`·`claudeAccountRank`)만 싣고, 서버는 옛 러너가
   * 보낸 이 칸을 받자마자 버린다(`ws/relay.ts` registerSession). 타입에 남긴 것은 옛 러너 프레임을 읽기 위해서다.
   */
  claudeAccount?: string | null;
  /**
   * 그 계정이 속한 풀 이름(`pools.json`). `null` 은 뿌리(암묵 풀)다. `claudeAccount` 와
   * 짝으로만 뜻이 있다 — 같은 이름의 계정이 풀마다 따로 있을 수 있어서, 계정 이름
   * 하나로는 화면이 어느 줄을 가리키는지 확정할 수 없다.
   *
   * **더는 싣지 않는다** — `claudeAccount` 와 같은 까닭이다(풀 이름도 폴더 이름). 서버가 받자마자 버린다.
   */
  claudePool?: string | null;
  /**
   * 그 풀이 이 에이전트의 풀 순서에서 몇 번째인가(1부터, 풀 n개 후속 f3 2026-10-15).
   *
   * 왜 러너가 싣나: 순서는 **러너가 도는 기기의** `pools.json` 에 있다. 원격 오퍼레이터에서 도는
   * 에이전트를 데스크톱이 자기 기기의 순서로 재면 「↓ N번 풀」 칩이 틀리거나 빠진다. 턴을 연
   * 그 순간 러너가 쓴 순서를 그대로 싣는다.
   *
   * 없으면(`undefined`) 모른다 — 이 칸을 모르는 옛 러너이거나 풀 순서가 없는 턴이다. 그때 화면은
   * 예전처럼 이 기기의 순서로 판단한다. 숫자만 싣는다.
   * 서버는 이 값을 열지 않고 나르므로 화면이 `isPoolRank` 로 형식을 다시 본다.
   */
  claudePoolRank?: number;
  /**
   * 그 계정이 **그 풀 안에서** 몇 번째인가(1부터, 계정 칩 A 2026-11-12). 화면 칩은 「풀 n · 계정 m」(뿌리 풀이면
   * 「계정 m」)으로 그리고, 계정 **이름**은 데스크톱이 자기 기기의 계정 목록에서 찾아 로컬에서만 쓴다.
   *
   * 셋을 구분한다: 숫자는 그 순번의 계정, `null` 은 시스템 기본 로그인(계정 지정 없음), 없으면(`undefined`) 모른다 —
   * 이 칸을 모르는 옛 러너이거나 claude 가 아닌 턴이다. 모르면 화면은 계정 칩을 그리지 않는다.
   * 서버는 이 값을 열지 않고 나르므로 화면이 `isAccountRank` 로 형식을 다시 본다.
   */
  claudeAccountRank?: number | null;
}

/** `AgentSessionView.claudeAccountRank` 숫자 형식의 상한 — 풀 하나에 둘 계정 수보다 넉넉하다. */
export const MAX_ACCOUNT_RANK = 99;

/** `AgentSessionView.claudeAccountRank` 숫자 형식 — 1 이상 `MAX_ACCOUNT_RANK` 이하의 정수. 러너가 보낸 값을 화면이 다시 본다. */
export function isAccountRank(v: unknown): v is number {
  return typeof v === 'number' && Number.isInteger(v) && v >= 1 && v <= MAX_ACCOUNT_RANK;
}

/** `AgentSessionView.claudePoolRank` 형식 — 1 이상의 정수, 풀 상한(`MAX_AGENT_POOLS`) 이하. 러너가 보낸 값을 화면이 다시 본다. */
export function isPoolRank(v: unknown): v is number {
  return typeof v === 'number' && Number.isInteger(v) && v >= 1 && v <= MAX_AGENT_POOLS;
}

/**
 * **아직 오지 않은 깨움 하나**(Agents 관제 4단계 — 대기).
 *
 * 도는 턴과 **다른 층의 사실**이다. 턴은 러너 메모리에 있고 릴레이가 끊기면 서버도
 * 모르지만(`AgentSessionView`), 깨움은 `agent_wake` 테이블에 있어 **언제나 알 수 있다.**
 * 그래서 화면은 이 둘을 같은 자리에 나란히 두고도 신뢰도가 다르다고 적을 수 있다 —
 * 사람이 *"죽었나 기다리나"* 를 한 자리에서 판단하려면 그 둘이 함께 보여야 한다
 * (지금은 예약이 스레드마다 흩어져 있어서, 관제 화면에서는 아무 일도 없는 것처럼 보인다).
 *
 * 앵커(`threadRootId`)와 사유(`reason`)를 **wake 메시지에서 되찾는다** — 040 의 주석이
 * 정한 규칙이다: 시계 테이블에 앵커를 또 저장하면 두 번째 진실 원천이 된다.
 */
/**
 * 이 스레드를 **보고처로 둔** 아직 안 뜬 깨움 한 줄(`GET /threads/:rootId/report-wakes`, 2026-10-06).
 *
 * 깨움은 앵커 스레드에 서 있어 보고처(#task 등)에서 기다리는 사람은 그것을 못 봤다. `reason`·`anchor` 는
 * **보는 사람이 앵커 채널을 볼 수 있을 때만** 싣는다(#1208 security n1) — 앵커가 비공개면 null 이다.
 */
export interface ReportWakeView {
  /** `agent_wake.id`. */
  id: string;
  /** 깨움을 건 에이전트. */
  agentAccountId: string;
  wakeAt: string;
  /** 사유(깨움 메시지 본문). 앵커를 못 보거나 그 메시지가 지워졌으면 null. */
  reason: string | null;
  /** 깨움이 돌아갈 앵커 스레드. 앵커 채널을 못 보면 null. */
  anchor: { channelId: string; threadRootId: string } | null;
}

export interface AgentWakeView {
  /** `agent_wake.id`. 나중에 취소 문이 생기면 이 값이 대상이 된다. */
  id: string;
  /** 자기를 깨우기로 예약한 에이전트. */
  agentAccountId: string;
  channelId: string;
  /** 깨움이 돌아갈 자리. wake 메시지의 앵커다. */
  threadRootId: string;
  /** 이미 스레드에 서 있는 wake 메시지. 화면의 이동은 이 값이 아니라 앵커로 한다. */
  messageId: string;
  wakeAt: string;
  /**
   * 사람이 읽는 사유(wake 메시지 본문). **지워진 메시지면 `null`** 이다 — 그때도 시계는
   * 살아 있어 깨움은 그대로 오므로, 줄을 감추는 대신 사유만 비운다(감추면 화면이
   * "기다리는 것이 없다"고 거짓말한다).
   */
  reason: string | null;
  /** 고른 기기가 켜지기를 기다리는 줄. 그때 `wakeAt` 은 시작하는 때가 아니라 주인에게 묻는 날이다. */
  deviceWait?: boolean;
  /** 그 스레드의 정해 둔 제목. 없거나 **보는 사람이 그 채널을 볼 수 없으면** `null`, 옛 서버면 없다. */
  threadTitle?: { agent: string | null; manual: string | null } | null;
}

/**
 * 에이전트가 **지금 무엇을 하는가** — `GET /agent-sessions?scope=visible` 의 한 줄(모바일 에이전트 탭, S7).
 *
 * 공개 범위는 **그 채널을 볼 수 있는가** 하나다(소유자 결정 A, 2026-10-02): 메시지가 보이는 사람에게
 * 그 메시지를 쓰고 있는 턴을 감출 이유가 없고, 판정을 메시지와 같은 술어로 두면 "말은 보이는데
 * 턴은 안 보인다"는 어긋남이 없다. **`sessionId` 는 내 에이전트 줄(`owned`)과 내가 시켜서 멈출 수 있는 줄(`canStop`)에만 싣는다** — 그만두기를
 * 모바일에서도 누르려면 id 가 있어야 하고, 그 문의 인가는 여전히 소유자 판정(`checkOwnerOrAdmin`)이다.
 */
export interface AgentActivityView {
  agentAccountId: string;
  channelId: string;
  threadRootId: string | null;
  harness: AgentHarness;
  startedAt: string;
  mode?: 'mention' | 'interactive';
  /** 내가 소유한(또는 admin 인) 에이전트인가 — 화면이 "내 에이전트" 를 가를 때 쓴다. */
  owned: boolean;
  /**
   * 남의 에이전트에게 **내가 시킨** 턴이면 참(그 밖에는 칸이 없다). `owned` 와 함께 참이 되지 않는다. 옛 서버는 싣지 않는다.
   */
  requested?: true;
  /** `requested` 일 때만 — 지금 내가 이 턴만 따로 멈출 수 있는가. 누를 때 서버가 다시 판정한다. */
  canStop?: boolean;
  /**
   * 그만두기 문(`POST /agent-sessions/:id/cancel`)이 받는 세션 id(2026-10-29). **`owned` 이거나 `canStop` 일 때만** 실린다 — 그 밖의 남의
   * 에이전트 세션 id 는 attach·그만두기의 손잡이라 보이는 범위로 넓히지 않는다. 옛 서버는 싣지 않는다.
   */
  sessionId?: string;
  /**
   * 누가 시킨 일인가. **보는 사람에게 알려도 되는 만큼만 서버가 싣는다** — 앱은 받은 것을 그대로 그리고 거르지 않는다.
   * 칸이 없으면(알릴 것이 없거나 옛 서버) 아무 표시도 하지 않는다.
   */
  requestedBy?: AgentTurnRequester;
}

/** 일을 시킨 사람들. `unknown` 이 참이면 누가 시켰는지 모르는 몫이 있다(`accountIds` 와 함께 올 수 있다). */
export interface AgentTurnRequester {
  accountIds: string[];
  unknown: boolean;
}

/** 뷰어(데스크탑)가 보는 세션 상태. `runner-offline` 은 '끝났다'와 다르다. */
export type AgentSessionState = 'running' | 'ended' | 'runner-offline';

/**
 * 러너가 다룰 줄 아는 개입 능력(#346). `announce` 에 실려 서버가
 * 구/신 러너를 가른다:
 * - `'input'` 이 없으면 서버는 그 러너로 `input` 을 포워딩하지 않고 뷰어에 `writer:false`
 *   만 내린다 — 구 러너에서 타이핑이 "고장"이 아니라 "안 열림"으로 보이게.
 * - `'interactive'` 가 없으면 인터랙티브 open 요청이 타임아웃 대기 없이 즉시
 *   `runner_outdated` 로 거절된다.
 * - `'attention'` 이 없으면 그 러너는 사람을 부르지 못한다(2026-09-08) — 첫 실행 관문에
 *   걸린 턴이 조용히 상한에서 실패한다. 앱은 없는 기능을 있다고 그리지 않는다.
 * - `'local-terminal'` 은 러너가 아니라 **그 러너를 띄운 오퍼레이터**가 announce 에 덧붙인다
 *   (R1). 오퍼레이터 소켓 위의 로컬 터미널 허브가 `local.writer` 를 알아듣는다는 뜻이다.
 *   없으면 서버는 제어 전용 attach 를 보통 attach 로 되돌리고 세대를 내리지 않는다.
 */
export type RunnerCap = 'input' | 'interactive' | 'attention' | 'cancel' | 'local-terminal';

/**
 * 러너 → 서버 프레임. 러너는 이것을 오퍼레이터 unix 링크에 싣고(`runnerLink.ts`), 오퍼레이터가
 * `runnerId` 를 달아 `/operator` 채널로 나른다 — 옛 `GET /agent-relay` 소켓은 단계 3 에서 사라졌다.
 *
 * `announce` 가 재접속마다 다시 오는 것이 중요하다 — 서버는 소켓이 끊기면 그 러너의
 * 세션 레지스트리를 버리므로(살아 있는지 알 방법이 없다), 재접속 후 announce 가
 * 없으면 진행 중인 턴이 서버 쪽에서 영구히 사라진다.
 */
export type RelayRunnerFrame =
  /** `caps` 가 없으면(구 러너) 능력이 하나도 없는 것으로 읽는다 — 없는 것을 있다고 표시하지 않는다. */
  | { type: 'announce'; sessions: AgentSessionView[]; caps?: readonly RunnerCap[] }
  | { type: 'session.started'; session: AgentSessionView }
  | { type: 'session.ended'; sessionId: string }
  /** 라이브 PTY 바이트. `data` 는 base64 이고 서버는 열지 않는다. */
  | { type: 'output'; sessionId: string; data: string }
  /** ring buffer 재생(서버의 `replay.request` 에 대한 답). 빈 버퍼도 빈 문자열로 답한다. */
  | { type: 'replay'; sessionId: string; data: string }
  /**
   * `interactive.open` 에 대한 응답(#337). `created` 가 false 면 이미
   * 돌고 있던 턴(멘션이든 인터랙티브든)의 세션을 그대로 준 것이다 — 서버는 이 sessionId 로
   * attach 티켓을 발급한다. 같은 소켓의 `session.started` 가 항상 이 프레임보다 먼저
   * 도착하므로(순서 보장), 서버가 이 응답을 받는 시점에 세션 조회는 성립한다.
   */
  | { type: 'interactive.opened'; requestId: string; sessionId: string; created: boolean }
  /** interactive.open 이 실패했다(codex 거절 등). message 는 사람에게 그대로 보여줄 문구다. */
  | { type: 'interactive.error'; requestId: string; message: string }
  /**
   * 이 세션이 **사람 손을 기다린다**(2026-09-08). 러너가 준비 신호를 상한 안에 못 봤거나,
   * 주입이 먹지 않았고 — **계정 풀을 다 태운 뒤**다. 즉 이 화면은 다른 계정으로 우회되지
   * 않는다.
   *
   * `interactive.opened` 와 프레임을 가른 이유: "사람이 열었다"와 "기계가 부른다"는 사람이 다음에 할 일이 다르다. 전자는 이미
   * 사람이 앞에 있고, 후자는 **아직 아무도 모른다** — 그래서 후자만 앱이 화면을 띄운다.
   *
   * `screen` 은 `output` 과 **같은 규율로 base64** 다. 서버는 열지 않는다: 관문 화면에도
   * 계정 이메일 같은 것이 실린다. "어느 계정이 막혔는지"는 풀·계정 **순번**(`claudePoolRank`·`claudeAccountRank`,
   * 칩 ③)으로만 싣는다 — 계정 이름은 폴더 이름이라 사람 이름일 수 있다(#1039). `accountLabel` 은 옛 러너가 보내던 칸이고
   * 서버는 받자마자 버린다.
   */
  | { type: 'attention.required'; sessionId: string; screen: string;
      claudePoolRank?: number; claudeAccountRank?: number | null; accountLabel?: string }
  /**
   * 로컬 직결로 들어온 입력의 **바이트 수**(R1). 오퍼레이터의 로컬 터미널 허브가 보낸다 —
   * 서버를 거치지 않은 입력도 detach 감사의 `inputBytes` 에 합쳐야 감사가 길에 따라 갈리지
   * 않는다. 내용은 없다. `gen` 은 그 바이트를 받아 준 writer 키의 **번호**(비밀 아님, `local.writer`
   * 가 키와 함께 내린다)이고, 서버는 그 번호의 키를 받은 뷰어에게만 더한다(안 맞으면 버린다).
   */
  | { type: 'local.input'; sessionId: string; gen: number; bytes: number };

/**
 * 서버 → 러너 프레임.
 *
 * `input` 이 #315 에서 늘어난 것이다. **운영자 결정**: 멘션 턴에도 사람의 입력을 허용한다 —
 * `mention_permission` 은 **에이전트가 스스로 넘지 못하는 선이지, 사람이 넘지 못하는 선이
 * 아니다.** 원 요청("터미널에 들어가서 작업하는 것과 동일하게")이 온전히 성립하려면 사람이
 * 그 프롬프트에 답할 수 있어야 하고, 사람이 앞에 앉아 있다는 것 자체가 그 권한의 근거다.
 * 이것을 "권한 구멍"으로 읽고 되돌리지 마라 — 되돌리면 이 기능의 절반이 다시 사라진다.
 *
 * **입력을 여는 것은 턴 모드를 바꾸는 것이 아니다.** 이 프레임은 PTY stdin 에 바이트를
 * 넣을 뿐이고, 그 턴의 `TurnMode` 도 `mention_permission` 도 건드리지 않는다(#141 회귀선의
 * 새 형태 — `packages/agent/test/mentionTurn.test.ts` 가 조립된 plan 을 직접 비교한다).
 *
 * `data` 는 `output` 과 **같은 규율**로 base64 다: 서버는 이 바이트도 열지 않는다.
 * 사람이 친 것에도 비밀이 섞인다(붙여 넣은 토큰, 비밀번호 프롬프트의 답).
 */
export type RelayServerFrame =
  | { type: 'replay.request'; sessionId: string }
  | { type: 'input'; sessionId: string; data: string }
  /**
   * 이 턴을 **그만두게 한다**(Agents 관제 3단계). 사람이 화면에서 [중단] 을 누른 것이고,
   * 러너는 그 턴의 PTY 에 SIGTERM 을 보낸다(유예 뒤 SIGKILL 승격은 `runPtyTurn` 이 이미
   * 갖고 있다).
   *
   * ## 러너 종료(`stopRequestedAt`·`killRunner`)와 **다른 층**이다
   *
   * 그 둘은 "이 에이전트는 당분간 아무 말도 못 한다"이고 되살리는 데 사람 손이 필요하다.
   * 이 프레임은 "이 일을 그만둬라"이고, 러너는 살아 있어 다음 멘션을 정상으로 받는다.
   * 한 버튼으로 뭉치면 사람은 폭주를 멈추려고 팀원을 해고한다 — 그것이 이 프레임을 만든
   * 이유다(복사한 본문의 `@handle` 이 다시 호출로 읽혀 한 스레드에 턴이 연달아 뜬 사고).
   *
   * ## 입력으로 대신할 수 없다
   *
   * `input` 으로 Ctrl-C(0x03)를 보내는 우회는 **멘션 턴에 통하지 않는다**: 그 턴은
   * `acceptsInput: false` 라 자식의 fd 0 이 PTY slave 가 아니고, PTY master 로 쓴 바이트는
   * 자식에게 도달하지 않는다(#369 재현). 그래서 종료는 시그널이어야 하고, 시그널을 보낼
   * 수 있는 것은 그 프로세스를 띄운 러너뿐이다.
   *
   * `byHandle` 은 **누가 눌렀는지**다. 중단된 턴은 스레드에 실패 카드로 남고 그 문구에
   * 이 이름이 들어간다 — 조용히 사라지면 그 스레드를 보던 사람은 에이전트가 답을 삼킨
   * 것으로 읽는다.
   */
  | { type: 'session.cancel'; sessionId: string; byHandle: string }
  /**
   * PTY 창 크기(#335). **바이트가 아니라 숫자 두 개다** — 그래서 위 `data` 들과 달리
   * base64 규율을 타지 않고, 대신 서버가 값을 검증한다(러너의 `resize` 는 ioctl 로
   * 그대로 내려간다).
   */
  | { type: 'resize'; sessionId: string; cols: number; rows: number }
  /**
   * 이 세션을 보는 뷰어 수의 변동(#337). 러너의 인터랙티브 고아 회수가 읽는다 —
   * exit 없이 viewer 가 0 이 되면 유예 뒤 SIGTERM. 패널 닫힘·소켓
   * 단절·앱 강제종료가 서버 관점에서 전부 이 하나("viewer 소멸")로 수렴하므로, 명시적
   * 종료 프레임은 두지 않는다.
   */
  | { type: 'viewer.count'; sessionId: string; count: number }
  /**
   * 로컬 직결 writer 허가(R1, #1298 security F1). **서버가 writer 판정을 그대로 갖는다** — 오퍼레이터의
   * 로컬 터미널 허브는 이 `writerKey` 를 든 입력·크기만 받는다. 키는 허가마다 새로 만드는 ≥128bit 난수이고
   * 그 writer 뷰어의 WS 와 오퍼레이터에만 간다 — 오퍼레이터 소켓 토큰은 같은 uid 의 에이전트도 읽으므로
   * 토큰이나 맞힐 수 있는 번호는 허가가 될 수 없다. `writerKey: null` 은 회수다. `gen` 은 감사 짝맞춤용
   * **번호**(비밀 아님)다. 이 프레임은 러너까지 가지 않고 오퍼레이터가 가로챈다(caps 의 `'local-terminal'`).
   */
  | { type: 'local.writer'; sessionId: string; writerKey: string | null; gen: number }
  /**
   * 로컬 직결 열람 허가(R1, #1298 security F2). 서버가 제어 전용 attach 를 인가하면 그 뷰어와 오퍼레이터에
   * 같은 `viewKey` 를 준다 — 이 키가 있어야 오퍼레이터 소켓에서 출력을 구독한다. `granted:false` 는 회수이고
   * 그 키로 붙은 구독은 끝난다. 뷰어가 떠나면 서버가 거둔다.
   */
  | { type: 'local.view'; sessionId: string; viewKey: string; granted: boolean }
  /**
   * 사람이 스스로 터미널을 연다(#337). 세션이 아니라 **스레드**를
   * 가리킨다 — 세션이 아직 없을 수 있고, 없으면 러너가 만든다. `requestId` 로
   * `interactive.opened`/`interactive.error` 와 상관된다. `openedByHandle` 은 조종 중
   * 유예 통지("지금 {handle} 이 직접 조종 중")의 재료다.
   */
  | {
      type: 'interactive.open';
      requestId: string;
      channelId: string;
      threadRootId: string;
      openedByHandle: string;
      cols?: number;
      rows?: number;
    };

/**
 * 서버 → 뷰어 프레임. `GET /agent-attach` 소켓에 실린다.
 *
 * 순서 보장: attach 직후 `status(running)` → `output`(ring 재생) → 그 뒤 라이브
 * `output`. 재생이 도착하기 전에 들어온 라이브 바이트는 서버가 뷰어별로 잠시
 * 큐에 담아 두고 재생 뒤에 흘린다 — 안 그러면 xterm 이 최신 바이트를 먼저 그린 뒤
 * 과거 화면으로 덮어쓴다.
 */
export type AttachServerFrame =
  | { type: 'output'; data: string }
  | { type: 'status'; state: AgentSessionState }
  /**
   * 이 뷰어가 지금 **writer 인가**. attach 인가(붙어도 되는가)는 여전히
   * 티켓이 운반하지만, 쓰기 **차례**는 서버 허브가 산다: **마지막으로 attach 한 뷰어가
   * writer** 이고 나머지는 읽기 전용이다 — 소유자와 admin 이 동시에 붙어도 바이트가 섞이는
   * 상태 자체가 생기지 않는다(잠금 장치 대신 이 규칙 하나다). 새 뷰어가 붙으면 이전
   * writer 는 `writer:false` 를 받고, writer 가 떠나면 가장 최근에 붙은 뷰어가 승계한다.
   * 이 프레임이 **한 번도 안 오면**(구 서버) 뷰어는 읽기 전용으로 남아야 한다 — 구/신
   * 조합 4방향 안전의 데스크탑 쪽 절반이다.
   */
  | {
      type: 'writer';
      /** 이 창이 **입력**을 보낼 수 있는가. */
      writer: boolean;
      /**
       * 이 창이 **폭**을 정하는가(#335 + #369). `writer` 와 갈라 두는 이유: `#346` 이 둘을
       * 한 판정으로 묶은 근거는 "읽기 전용 창이 폭을 줄이면 writer 의 작업 환경이 좁아진다"
       * 였고, 그 근거는 **writer 가 존재할 때만** 성립한다. 관찰 전용 세션(#369)에는 writer
       * 가 아예 없어 좁혀질 작업 환경이 없고, 반대로 폭은 stdin 과 무관하게 ioctl 로 자식에
       * 그대로 닿는다 — 여기서 폭까지 막으면 진행 중인 멘션 턴을 보는 창이 영원히 러너의
       * spawn 기본값(120x40)에 갇힌다. 순서 규칙(마지막 attach 가 차례)은 하나 그대로다.
       */
      resize: boolean;
      reason: WriterDeniedReason | null;
      /**
       * 로컬 직결 writer 키(R1). **제어 전용 attach(`mode=control`)** 이고 이 창이 칠 수 있을 때만
       * 실린다 — 이 창은 바이트를 오퍼레이터 소켓으로 보내며 이 키를 싣는다. 없으면(구 서버·구
       * 오퍼레이터·보통 attach) 서버 경유로 친다. 이 창 말고는 아무도 이 키를 받지 않는다.
       */
      writerKey?: string;
    }
  /**
   * 로컬 직결 열람 키(R1). 제어 전용 attach 가 받아들여졌을 때 **한 번** 온다 — 이 창은 이 키로 오퍼레이터
   * 소켓에서 출력을 구독한다. 이 프레임이 안 오면(보통 attach 로 되돌려졌다) 서버가 보내는 `output` 으로 그린다.
   */
  | { type: 'local'; viewKey: string }
  /**
   * 지금 PTY 의 크기. 폭의 주인(`resize:true` 인 창)이 정한 값이다 — attach 때(알고 있으면) 한 번,
   * 그 뒤 크기가 바뀔 때마다 **붙은 모든 창**에 온다(폭의 주인 자신 포함).
   *
   * 왜 필요한가: PTY 는 이 폭으로 줄을 그리는데, 폭을 못 정하는 창이 자기 패널 폭으로 xterm 을
   * 접으면 줄이 중간에 꺾이고 커서 상대 이동으로 다시 그리는 상태 줄이 엉뚱한 칸에 섞인다.
   * 읽기 전용 창은 이 값에 맞춰 그린다(`AttachClientFrame` 의 resize 주석이 말한 "받아들이기로 한
   * 비용"을 폭 협상 없이 지우는 길 — 폭을 정하는 주체는 여전히 하나다).
   *
   * 아직 아무 창도 크기를 보내지 않았으면(서버가 모른다) 오지 않는다. 구 서버도 안 보낸다 —
   * 그때 창은 지금처럼 자기 패널로 맞춘다. 구 데스크톱은 모르는 프레임이라 버린다.
   */
  | { type: 'size'; cols: number; rows: number };

/**
 * 이 창이 **왜** 읽기 전용인가(#369). `writer:false` 만 보내면 화면이 이유를 지어내야 하고,
 * 실제로 그랬다 — 원인이 무엇이든 "다른 창이 입력 중"이라고 적혀서, 아무도 안 붙은 멘션
 * 턴에서 없는 사람을 만들어 냈다.
 *
 * - `'other-writer'` — 더 최근에 붙은 창이 차례를 가져갔다.
 * - `'observe-only'` — 이 턴의 stdin 이 프롬프트 파일이라 PTY 로 넣은 입력이 자식에게
 *   닿지 않는다(#369, `AgentSessionView.acceptsInput`). 진행 중인 멘션 턴이 여기다.
 * - `'runner-outdated'` — 러너가 `input` 능력을 선언하지 않았거나 붙어 있지 않다(#346).
 *
 * `writer:true` 일 때는 `null` 이다 — "이유 없음"을 빈 문자열이 아니라 명시적 null 로 둔다.
 * `'observe-only'` 는 `resize:true` 와 함께 온다 — 못 치지만 폭은 정한다.
 */
export type WriterDeniedReason = 'other-writer' | 'observe-only' | 'runner-outdated';

/**
 * 뷰어 → 서버 프레임(#315). 사람이 그 터미널에 친 바이트다.
 *
 * **쓰기 차례는 서버가 `writer` 프레임으로 알린다**(위 `AttachServerFrame`). attach 인가는 소유자·admin 으로 좁혀져 있고(티켓 발급 시 `checkOwnerOrAdmin`),
 * 그 안에서 누가 지금 치는가는 "마지막 attach 가 writer" 규칙 하나다 — writer 가 아닌
 * 뷰어의 input 은 서버가 조용히 버린다(화면이 아니라 서버가 진짜 게이트다).
 *
 * `data` 는 base64 다 — 사람이 치는 것은 글자만이 아니다. 화살표·Ctrl-C·붙여 넣기는
 * 전부 제어 바이트이고, 문자열로 실으면 그 중 일부가 JSON 인코딩에서 왜곡된다.
 */
export type AttachClientFrame =
  | { type: 'input'; data: string }
  /**
   * 이 뷰어의 패널 크기(#335). PTY 가 이 크기가 된다.
   *
   * **writer 의 폭이 정답이다**(#335 의 "소유자의 폭"이 writer 규칙(#346) 위에서 갱신된
   * 표현이다: "resize 는 writer 를 따른다"). 근거는 그대로 하나다 — **읽기
   * 전용은 아무것도 바꾸지 않는다.** 붙은 사람 중 가장 좁은 폭에 맞추면 읽기 전용 창을
   * 줄이는 것만으로 writer 의 작업 환경이 좁아지고, 그러면 그 창은 더 이상 읽기 전용이
   * 아니다. 러너 하나에 크기 하나이고, 그 하나를 정하는 주체는 지금의 writer 다.
   * 읽기 전용 창이 접힌 줄을 보는 것은 **받아들이기로 한 비용**이다 — 그것을 고치려고
   * 폭 협상을 넣으면 위 문장이 깨진다.
   *
   * 그래서 게이트도 `input` 과 **같은 것 하나**를 탄다(허브의 writer 판정). 프레임
   * 종류만 늘었지 판정이 늘지 않았다.
   *
   * **감사에는 남기지 않는다.** detach 감사의 `inputBytes` 가 남기는 것은 "사람이 이
   * 턴에 개입했다"는 사실이고, 창 크기 조절은 개입이 아니라 **보기**다 — resize 는 그
   * 합산에도 들어가지 않는다. "입력은 남기는데 왜 이것은 안 남기나"로 되돌리지 마라 —
   * 남길 사실이 애초에 없다.
   */
  | { type: 'resize'; cols: number; rows: number };

/**
 * 에이전트 팀(#172). **저장된 엔티티다** — "이 다섯을 넣는다"를 매번 고르는 즉석
 * 멀티셀렉트가 아니라, 이름을 붙여 남기는 운영자의 의도 기록이다.
 *
 * `name` 은 계정 handle 과 **같은 네임스페이스**를 쓴다(집합 #230 과 같은 결정) —
 * 그 예약을 이제 쓴다: `@팀` 을 부르면 팀원 전원이 깬다(`services/messages.ts`).
 */
export interface AgentTeamRow {
  id: string;
  name: string;
  createdBy: string;
  createdAt: string;
  /**
   * 팀장 계정 id. `null` 은 **지정하지 않았다**는 뜻이다(마이그레이션 046).
   *
   * **옵셔널이 아니라 필수다** — 근거는 아래 `memberCount` 의 것과 같다: 이 값을 안 실어
   * 주는 경로가 하나라도 있으면 `undefined` 가 화면까지 흘러가고, 화면은 "팀장이 없다"와
   * "이 응답은 팀장을 말하지 않는다"를 구별할 수 없다. 팀장 없는 팀이 정상 상태이므로
   * (지정은 선택이다) 그 둘이 뭉치면 화면은 언제나 "없다"를 그린다.
   *
   * **팀장은 반드시 팀원이다.** 그 규칙은 데이터 층이 지킨다 — 046 의 복합 FK 가
   * `agent_team_member` 를 가리키고, 팀장을 팀에서 빼면 이 값이 함께 `null` 이 된다.
   * 그래서 이 id 는 명단에 없는 계정을 가리키지 않는다: 화면은 `members` 에서 그것을
   * 찾을 수 있다고 **믿어도 된다**.
   *
   * 비활성 에이전트도 팀장일 수 있다(036 의 "비활성화는 팀원을 지우지 않는다"와 같은
   * 판단). 그 어긋남 — 팀장이 있는데 깨지 못한다 — 은 결함이 아니라 화면이 말해야 하는
   * 사실이고, `AgentTeamMemberRow.disabled` 가 사유를 따로 말한다.
   *
   * 팀 멘션은 **아직 이 값을 읽지 않는다.** 지금은 명단 전체를 펼친다
   * (`services/messages.ts`) — 이 필드는 그 라우팅을 바꾸기 전에 지정을 담을 자리다.
   */
  leadAccountId: string | null;
  /**
   * 누가 이 팀을 부를 수 있나(068). 에이전트의 `invokeScope` 와 **같은 네 값·같은 표**다.
   * 팀을 통과해도 팀원 각자의 범위를 다시 본다 — 팀이 팀원의 범위를 넓히지 못한다.
   */
  invokeScope: InvokeScope;
  /** `invokeScope === 'owner'` 가 가리키는 사람. 068 이 `createdBy` 로 채웠다. */
  ownerAccountId: string | null;
  /**
   * 지금 이 팀에 든 에이전트 수. **옵셔널이 아니라 필수다** — 근거는
   * `HandleGroupRow.memberCount`(#285)의 주석과 **같은 것**이다: 이 값을 안 실어 주는
   * 경로가 하나라도 있으면 화면은 "몇 명인지 모른다"를 그릴 방법이 없고, 결국 수를 아예
   * 안 보이는 쪽으로 떨어진다.
   *
   * 팀에서 이 수가 특히 필요한 이유는 `#230` 이 팀 멘션을 유보한 사유 그 자체다:
   * *"턴 셋이 동시에 시작되고" 조용히 실패한다.* 그 조용한 실패를 화면이 말하는 장치가
   * `lib/notified.ts`(`calledGroups`·`notifiedSummary`)이고, 그것은 **"몇 명을
   * 불렀는가"를 이 필드에서만** 얻는다. 멘션만 열고 이 수를 안 주면 팀은 부를 수 있지만
   * 덜 깬 것을 아무도 말하지 않는 상태가 된다 — `#230` 이 막으려던 바로 그 상태다.
   *
   * 파생값이므로 저장하지 않고 조회할 때 센다 — 저장하면 팀원 추가·제거마다 두 곳을
   * 맞춰야 하고, 한쪽만 틀린 수가 화면에 남는다(`services/teams.ts` 의 `COLS`).
   *
   * **비활성 팀원도 센다.** 비활성화는 팀원을 지우지 않는다(`036_agent_team.sql`) —
   * 명단의 크기는 운영자의 의도 기록이고, 그 중 몇이 실제로 깨는지는 별개의 사실이다.
   * 그래서 이 수와 실제로 깬 수가 어긋날 수 있고, 그 어긋남을 말하는 것이 위 장치가
   * 하는 일이다(`AgentTeamMemberRow.disabled` 가 사유를 따로 말한다).
   */
  memberCount: number;
}

/**
 * 팀원 한 명. handle 을 함께 준다 — 화면이 계정 목록을 따로 받아 맞출 필요가 없다
 * (`ChannelMemberRow` 와 같은 이유).
 *
 * `disabled` 를 싣는 이유: 비활성 에이전트는 팀에 **남고** 채널에 넣을 때만 걸러지므로
 * (`AddTeamToChannelResult.skipped`), 화면이 그 사실을 미리 말할 수 있어야 한다.
 * 안 실으면 "추가했는데 왜 안 들어갔지" 를 결과가 나온 뒤에야 알게 된다.
 */
export interface AgentTeamMemberRow {
  accountId: string;
  handle: string;
  /** 에이전트 계정이 비활성화되어 있으면 true. */
  disabled: boolean;
}

/**
 * 채널에 팀을 넣은 결과(#172). 세 갈래를 **따로** 돌려준다 — 하나로 합치면
 * "넣었다"가 "이미 있었다"와 "비활성이라 건너뛰었다"를 삼켜, 화면이 사람에게
 * 아무 것도 설명할 수 없다. 값은 모두 handle 이다.
 */
export interface AddTeamToChannelResult {
  added: string[];
  skipped: string[];
  alreadyMember: string[];
}

/**
 * 링크 미리보기(#215) — 서버와 데스크탑이 **같은 함수**로 URL 을 집고 정규화한다.
 *
 * 두 곳에 각자 정규식을 두면 서버가 저장하는 키와 클라이언트가 조회하는 키가 갈라진다.
 * 그러면 카드는 영원히 404 이고, 어느 쪽도 틀린 것처럼 보이지 않아 원인을 찾기 어렵다
 * (이 브랜치의 초판이 정확히 그랬다: 서버는 `[^\s<>"']+`, 클라이언트는 `[^\s]+` 였고
 * 클라이언트는 후행 문장부호를 떼지 않았다).
 */

/**
 * URL 후보를 **넓게** 집는 패턴의 원본. `://` 를 요구하지 않는 것이 의도다 — 좁게 집으면
 * `javascript:alert(1)` 이 애초에 후보가 되지 못해, 스킴 검사가 없어도 테스트가 초록이
 * 된다. 방어선은 판정(`normalizePreviewUrl`·`classifyLink`) 한 곳에만 있어야 실재를
 * 확인할 수 있다.
 *
 * 정규식 **객체**가 아니라 원본 문자열을 내보내는 이유: `/g` 정규식은 `lastIndex` 를
 * 들고 있어서 모듈 간에 공유하면 호출 순서에 따라 결과가 달라진다.
 */
export const URL_CANDIDATE_SOURCE = '[a-zA-Z][a-zA-Z0-9+.-]*:[^\\s]+';

/** 매번 새 `/g` 정규식을 만든다(공유 객체의 `lastIndex` 를 피한다). */
export function urlCandidateRegex(): RegExp {
  return new RegExp(URL_CANDIDATE_SOURCE, 'g');
}

/**
 * 문장 끝에 붙어 온 문장부호는 URL 이 아니다 — `자세히는 https://a.io/b.` 의 마침표까지
 * 링크에 넣으면 열리지 않는 주소가 된다. 짝이 맞는 괄호는 남긴다(위키 주소가 실제로 쓴다).
 */
export function trimTrailingPunctuation(token: string): string {
  let end = token.length;
  while (end > 0) {
    const ch = token[end - 1]!;
    if ('.,;:!?\'"'.includes(ch)) { end -= 1; continue; }
    if (ch === ')' || ch === ']') {
      const open = ch === ')' ? '(' : '[';
      const slice = token.slice(0, end);
      const balanced = slice.split(open).length <= slice.split(ch).length;
      if (balanced) { end -= 1; continue; }
    }
    break;
  }
  return token.slice(0, end);
}

/**
 * 미리보기 캐시의 **키**. 같은 페이지가 여러 키로 저장되면 같은 URL 을 여러 번 가져온다.
 *
 * - `http`/`https` 만. 다른 스킴은 미리보기 대상이 아니다(가져올 것이 없거나 위험하다).
 * - **자격증명이 실린 URL(`user:pass@host`)은 거절한다.** 벗겨서 가져오는 길도 있지만,
 *   그러면 사람이 본 링크와 **다른 자원**을 가져와 카드로 보여 주게 된다. 게다가
 *   `user:pass@` 는 호스트 혼동 공격의 고전적 재료다 — 파서마다 무엇을 호스트로 보는지
 *   갈린다. 가져오지 않는 쪽이 정직하다(카드가 안 뜨는 것은 사람이 바로 안다).
 * - 후행 점(`example.com.`)을 뗀다. DNS 상 같은 이름인데 키가 갈라진다.
 * - fragment 제거(서버가 받지 않는다), 기본 포트 제거·스킴/호스트 소문자는 `URL` 이 한다.
 */
export function normalizePreviewUrl(raw: string): string | null {
  let url: URL;
  try {
    url = new URL(raw.trim());
  } catch {
    return null;
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') return null;
  if (url.username || url.password) return null;
  url.hash = '';
  // `URL` 은 IPv4 를 어떤 표기로 써도(`2130706433`, `0x7f000001`) 점 표기로 정규화하고,
  // IDN 을 punycode 로 바꾼다 — 그 결과를 그대로 키로 쓴다.
  const host = url.hostname.replace(/\.+$/, '');
  if (!host) return null;
  url.hostname = host;
  return url.toString();
}

/**
 * 미리보기 카드 하나(#215). `imageUrl` 은 **URL 만** 담는다 — 바이트를 프록시하지 않는다.
 * v1 클라이언트는 이 값을 `<img>` 로 그리지 않는다(그리면 결정 1 이 무너진다).
 */
export interface LinkPreviewView {
  url: string;
  title: string | null;
  description: string | null;
  imageUrl: string | null;
  siteName: string | null;
  status: 'ok' | 'failed' | 'blocked';
  fetchedAt: string;
}

/**
 * 본문에서 미리보기를 가져올 URL 을 집는다. 최대 `max` 개(기본 3) — 한 메시지가 링크
 * 스무 개를 담으면 그만큼의 외부 요청이 서버에서 나간다.
 */
export function extractPreviewUrls(body: string, max = 3): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const m of body.matchAll(urlCandidateRegex())) {
    const token = trimTrailingPunctuation(m[0]);
    if (!token) continue;
    const normalized = normalizePreviewUrl(token);
    if (!normalized || seen.has(normalized)) continue;
    seen.add(normalized);
    out.push(normalized);
    if (out.length >= max) break;
  }
  return out;
}

// ---------------------------------------------------------------------------
// 러너 종료 사유 — **앱과 러너가 같은 문자열을 봐야 한다** (#473)
// ---------------------------------------------------------------------------

/**
 * `sysexits.h` 의 `EX_CONFIG`. "설정이 틀렸다 — 재시도로 낫지 않는다"는 뜻이다.
 *
 * **여기 있는 이유**: 러너가 이 코드로 물러나고(`packages/agent/src/exit.ts`), 앱이 이
 * 코드를 보고 화면 문구를 정한다(`runnerLauncher.ts::handleExit`). 두 곳이 각자 `78` 을
 * 리터럴로 적으면 한쪽만 바뀌는 날이 온다.
 */
export const EX_CONFIG = 78;

/**
 * 자격증명 거부(#250)로 러너가 물러날 때 stderr 의 **마지막 줄**.
 *
 * ## 왜 이 문자열이 계약인가
 *
 * `EX_CONFIG`(78)를 **두 사유가 공유한다** — 자격증명 거부(#250)와 하네스 실행 파일
 * 부재(#340). 종료 코드로는 그 둘이 구분되지 않고, 사람이 할 일은 정반대다:
 *
 * | 마지막 줄 | 사람이 할 일 |
 * |---|---|
 * | 이 줄 | PAT 를 재발급한다 |
 * | `EXECUTABLE_NOT_FOUND_LINE` | 하네스를 설치하고 `PATH` 를 고친다 |
 *
 * **그래서 이 줄이 유일한 구분자다.** 문구를 바꾸면 사람의 판정과 앱의 판정이 함께
 * 깨진다 — 앱이 이 상수를 그대로 비교하므로(`runnerExitReason`), 러너와 앱이 서로 다른
 * 사본을 들면 앱은 영원히 "구분자를 못 봤다"로 떨어지고 `#473` 이 되돌아온다.
 *
 * ## 왜 `@harkroom/agent` 가 아니라 여기인가
 *
 * `@harkroom/agent` 는 데스크탑의 **devDependency** 다 — 테스트는 그것을 import 할 수
 * 있지만 웹뷰 번들은 못 한다(그리고 그 패키지는 `node-pty` 같은 네이티브 의존을 끌고
 * 온다). 이 파일은 Node 의존이 없는 순수 타입·상수이고 웹뷰가 이미 import 한다.
 * `packages/agent/src/exit.ts` 는 이제 여기서 다시 낸다 — **값은 하나뿐이다.**
 */
/**
 * `retiring` 사유가 **Rust 를 지나 앱까지 오는 접합면**(2026-09-07 후속).
 *
 * daemon 은 이 사유를 JSON 에 `code: 'retiring'` 으로 싣지만(`daemonProtocol.ts` 의
 * `DaemonErrorCode`), Tauri 커맨드의 경계가 `Result<_, String>` 이라 코드가 타입으로
 * 건너오지 못한다. Rust 는 그것을 `format!("{}: {}", e.code, e.message)` 로 문자열에
 * 담고(`daemon_client.rs`), 그래서 앱이 볼 수 있는 것은 그 문자열뿐이다.
 *
 * 문구를 손으로 뒤지지 않도록 **코드 토큰을 상수로 고정한다** — 아래
 * `CREDENTIAL_REJECTED_LINE` 이 러너와 앱 사이에서 하는 일과 같은 판례이고, 같은 이유로
 * `daemonProtocol.ts` 가 아니라 여기 산다: **웹뷰가 import 하는 파일은 이것이다.**
 * (실제로 그쪽에 뒀다가 루트 재수출이 없어 `undefined` 가 되고, `includes(undefined)` 가
 * 조용히 false 여서 앱이 기다리지 않고 실패로 칠했다.)
 *
 * 값이 두 곳에 사본으로 생기면 한쪽만 바뀌는 날 앱은 다시 "기다릴 줄 모르는" 상태로
 * 돌아간다 — 그리고 그 실패는 조용하다.
 */
export const DAEMON_RETIRING_TOKEN = 'retiring:';

export const CREDENTIAL_REJECTED_LINE =
  'harkroom-agent: credential rejected (revoked or rotated); exiting';

/**
 * 하네스 실행 파일 부재(#340)로 러너가 물러날 때 stderr 의 **마지막 줄**.
 * 위 `CREDENTIAL_REJECTED_LINE` 과 같은 규율이다 — 그 주석의 표를 보라.
 */
export const EXECUTABLE_NOT_FOUND_LINE =
  'harkroom-agent: harness executable not found; exiting';

/**
 * **하네스 로그인**이 풀려(만료·폐기) 러너가 물러날 때 stderr 의 마지막 줄.
 *
 * 왜 `CREDENTIAL_REJECTED_LINE` 과 갈라야 하는가 — 2026-09-07 16:09 실측: claude CLI 의
 * OAuth 세션이 만료되자 러너가 78 로 물러나며 `CREDENTIAL_REJECTED_LINE` 을 냈고, 앱은
 * 그것을 보고 "PAT 가 폐기·회전됐다 — 재발급하면 다시 뜬다"를 띄웠다. 사람이 실제로
 * 해야 할 일은 `claude` 를 한 번 실행해 다시 로그인하는 것이었다.
 *
 * `#473` 이 하네스 부재에서 고친 결함("하네스가 없는 사람에게 PAT 를 재발급하라고
 * 말한다")과 **정확히 같은 모양**이 자격증명 안에서 되풀이된 것이다. `policy.ts` 는 이미
 * 두 출처를 갈라 놓고 있었고(`harkroom-credential`·`harness-credential`) 안내문도 갈라져
 * 있었다 — 갈라지지 않은 곳은 앱이 읽을 수 있는 유일한 것, 이 마커뿐이었다.
 */
export const HARNESS_LOGIN_REQUIRED_LINE =
  'harkroom-agent: harness login required (expired or revoked); exiting';

/** 78 로 죽은 러너가 로그로 밝힌 사유. 못 가리면 `null` 이다 — 지어내지 않는다. */
export type RunnerExitReason =
  | 'credential-rejected'
  | 'harness-login-required'
  | 'executable-not-found';

/**
 * 78 로 죽은 러너의 로그 꼬리를 보고 **어느 사유인가**를 가른다(#473).
 *
 * ## 왜 함수인가 — 판정이 한 곳에만 있어야 한다
 *
 * 이 판정은 `includes` 두 번이다. 그래도 함수로 두는 이유는 `acceptRunnerExit` 이
 * 함수인 것과 같다: 호출부마다 다시 쓰이면 한 곳에서 두 상수가 뒤바뀌어도 아무도
 * 모른다. 그리고 그 사고의 결과가 정확히 `#473` 이다 — 하네스가 없는 사람에게 PAT 를
 * 재발급하라고 말하는 것.
 *
 * ## 왜 마지막 줄이 아니라 꼬리 전체를 훑는가
 *
 * 러너의 stdout·stderr 가 **같은 파일**로 간다(`#434` 의 리다이렉션). 그래서 러너가
 * 물러나는 순간 다른 경로가 한 줄 더 찍으면 구분자가 마지막 줄이 아니게 된다.
 * `at(-1)` 로 재면 그 한 줄에 판정이 뒤집히고, 그 실패는 조용하다 — 앱은 다시 사유를
 * 지어내는 상태로 돌아간다. 꼬리 안에 **있는가**를 보면 그 창이 없다.
 *
 * 둘 다 있으면 **`null` 이다.** 실제로는 러너가 하나만 찍으므로(`runnerExitPlan` 이
 * 두 갈래 중 하나를 고른다) 이 경우는 회전 직후 옛 세대의 꼬리가 섞였다는 뜻이고,
 * 그때 하나를 골라 단정하면 그것이 바로 이 이슈가 막으려는 짓이다.
 */
export function runnerExitReason(
  tailLines: readonly string[] | undefined,
): RunnerExitReason | null {
  if (!tailLines || tailLines.length === 0) return null;
  const credential = tailLines.some((line) => line.includes(CREDENTIAL_REJECTED_LINE));
  const harnessLogin = tailLines.some((line) => line.includes(HARNESS_LOGIN_REQUIRED_LINE));
  const notFound = tailLines.some((line) => line.includes(EXECUTABLE_NOT_FOUND_LINE));
  // 둘 이상 보이면 모른다고 한다 — 지어내지 않는다(#368). 사유가 셋이 된 뒤에도 규칙은
  // 같다: 하나만 보일 때만 단정한다. 세 갈래를 각각 짝지어 비교하는 대신 **개수를 센다** —
  // 짝 비교는 사유가 늘 때마다 조합이 늘고, 그중 하나를 빼먹는 날 조용히 단정한다.
  const seen = [credential, harnessLogin, notFound].filter(Boolean).length;
  if (seen !== 1) return null;
  if (notFound) return 'executable-not-found';
  if (harnessLogin) return 'harness-login-required';
  return 'credential-rejected';
}

/**
 * 이 하네스가 `PATH` 에서 찾는 **실행 파일 이름**(#473).
 *
 * ## 왜 필요한가 — "하네스를 설치해라"는 사람이 실행할 수 없는 말이다
 *
 * 무엇을 설치할지는 에이전트마다 다르다. 화면이 이름을 말해야 사람이 그것을 설치한다.
 *
 * ## 왜 `turn.ts` 의 `PRESETS` 를 안 쓰는가
 *
 * 그 표가 진실의 원천인 것은 맞다 — 러너가 실제로 실행하는 명령이 거기서 나온다.
 * 그런데 그것은 `@harkroom/agent` 안에 있고 웹뷰는 그 패키지를 못 들인다(위
 * `CREDENTIAL_REJECTED_LINE` 주석의 같은 사정). 그래서 **이름만** 여기 둔다.
 *
 * 두 곳이 갈릴 위험은 있다. 그 위험을 회귀선으로 막는다 —
 * `packages/agent/test/harnessBinary.test.ts` 가 `PRESETS` 의 실제 명령과 이 표를
 * 대조한다. 갈리면 빨개진다.
 *
 * 모르는 하네스면 `null` — **지어내지 않는다**(`#368`). 그때 문구는 이름 없이 나간다.
 */
export function harnessBinaryName(harness: string | undefined | null): string | null {
  switch (harness) {
    case 'claude-code':
      return 'claude';
    case 'codex':
      return 'codex';
    case 'opencode':
      return 'opencode';
    case 'kilo':
      return 'kilo';
    case 'pi':
      return 'pi';
    case 'omp':
      return 'omp';
    case 'grok':
      return 'grok';
    // `gemini` 는 `RUNNABLE_HARNESSES` 에 없어 러너가 실행하지 않는다(`PRESETS.gemini
    // === 'unsupported'`). 실행하지 않는 것의 실행 파일 이름을 말할 이유가 없다.
    default:
      return null;
  }
}

/**
 * 이 하네스가 **PATH 밖에 설치되는 자리**(홈 기준 상대 경로). 없으면 빈 배열.
 *
 * ## 왜 필요한가 — 설치된 것과 실행되는 것이 갈렸다 (2026-09-22 실측)
 *
 * opencode 의 설치 스크립트는 `~/.opencode/bin` 에 놓고 **PATH 는 사람의 셸 rc 에만**
 * 넣는다. 그래서 오퍼레이터는 "설치됨" 으로 보고하는데(같은 표를 보고 그 자리를 뒤진다)
 * 러너가 띄운 PTY 는 `opencode` 를 못 찾고 죽었다 — 화면에는 "설치했는데 왜 안 되지" 만
 * 남는다. 두 쪽이 **같은 표**를 봐야 그 갈림이 생기지 않는다.
 *
 * 러너는 이 자리를 자식 PATH 의 **뒤에** 붙인다(앞이 아니다) — 사람이 PATH 에 둔 것이
 * 있으면 그쪽이 이긴다. 이건 없을 때의 대비이지 덮어쓰기가 아니다.
 *
 * 홈을 인자로 받지 않고 상대 경로를 돌려주는 이유: 이 파일은 웹뷰도 들이므로
 * `node:path`·`node:os` 를 쓸 수 없다. 붙이는 것은 부르는 쪽이 한다.
 */
export function harnessFallbackBinDirs(harness: string | undefined | null): string[] {
  switch (harness) {
    case 'opencode':
      return ['.opencode/bin'];
    // kilo 공식 설치 스크립트는 `~/.kilo/bin` 에 놓는다(`INSTALL_DIR=$HOME/.kilo/bin`, 2026-10-25 확인).
    case 'kilo':
      return ['.kilo/bin'];
    // pi 설치 스크립트는 PATH 에 있는 쓸 수 있는 자리를 고르고, 없으면 `~/.pi/agent/bin` 에 실행기를 둔다(2026-10-25 확인).
    case 'pi':
      return ['.pi/agent/bin'];
    // omp 설치 스크립트의 기본 자리는 `~/.local/bin` 이다(`PI_INSTALL_DIR` 로 바꿀 수 있다, 2026-10-25 확인).
    case 'omp':
      return ['.local/bin'];
    // grok 공식 설치 스크립트는 `~/.grok/bin` 에 놓는다(2027-01-01 확인). 하크룸이 받은 것은 `~/.harkroom-agent/tools/grok/bin` 이고
    // 그것만 PATH **앞에** 붙는다(옛 1.x 보다 먼저) — 뒤에 붙는 자리를 적는 이 표에는 넣지 않는다.
    case 'grok':
      return ['.grok/bin'];
    // claude·codex 는 npm 전역이라 이미 PATH 에 있다 — 지어내지 않는다.
    default:
      return [];
  }
}

/**
 * 이 실행 파일을 **어떻게 설치하는가**(`#476`).
 *
 * ## 왜 이름만으로는 부족한가
 *
 * `#473` 이 문구에 실행 파일 이름을 넣었다(`claude` 를 찾을 수 없다). 그것으로 사람은
 * **무엇이** 없는지 알게 됐지만 **어떻게** 채우는지는 여전히 몰랐다 — 이름을 들고 검색을
 * 해야 했고, 검색 결과가 맞는 것인지도 스스로 판단해야 했다.
 *
 * harkroom 는 이 셋을 **동봉하지 않는다**(2026-09-06 사용자 방침): *"harkroom 는 자기 것만
 * 배포하고, 남의 것은 사용자가 설치한다."* 라이선스도 크기도 부차적 이유이고, 진짜 이유는
 * **그것이 우리 것이 아니라는 것**이다. 동봉하지 않기로 한 이상 **어디서 받는지 알려 주는
 * 것이 남은 전부**이고, 그것이 이 표다.
 *
 * ## 왜 명령이 아니라 주소인가
 *
 * `npm i -g @anthropic-ai/claude-code` 같은 한 줄을 적고 싶어지지만 그러지 않는다:
 *
 * - **패키지 이름과 설치 경로는 우리 것이 아니라 남의 것이라 언제든 바뀐다.** 바뀌면 이
 *   문구는 조용히 틀린 말이 되고, 사람은 앱이 시킨 대로 했는데 안 되는 상태에 놓인다 —
 *   `#368`("사유를 지어내지 마라")과 같은 종류의 실패다
 * - 설치 방법이 기계·계정마다 다르다(패키지 매니저·권한·기존 설치)
 * - **설치를 대신 실행하지 않는다**(`#476` 범위) — 사용자 기계에 뭔가를 설치하는 것은
 *   앱이 할 일이 아니다
 *
 * 공식 주소는 그 모든 것의 **현재 답을 들고 있는 자리**다. 주소가 바뀌는 속도가 명령이
 * 바뀌는 속도보다 훨씬 느리기도 하다.
 *
 * ## `node` 가 이 표에 함께 있는 이유
 *
 * **특별 대우하지 않는다**(같은 방침의 정정 코멘트). 하네스를 직접 설치하라면서 `node` 만
 * 다르게 다루는 것은 일관되지 않는다 — 같은 자리에서 같은 방식으로 안내한다.
 *
 * 모르는 것이면 `null` — **지어내지 않는다**. 그때 문구는 이름만 들고 나간다.
 */
export function installHint(binary: string | undefined | null): string | null {
  switch (binary) {
    case 'claude':
      return 'Claude Code 를 설치하면 함께 깔린다: https://claude.com/product/claude-code';
    case 'codex':
      return 'OpenAI Codex CLI 를 설치하면 함께 깔린다: https://developers.openai.com/codex/cli';
    case 'kilo':
      return 'Kilo Code CLI 를 설치하면 함께 깔린다: https://kilo.ai/docs/cli';
    case 'pi':
      return 'pi 코딩 에이전트를 설치하면 함께 깔린다: https://github.com/earendil-works/pi';
    case 'omp':
      return 'oh-my-pi 18.12.6 을 설치하라(러너는 그 판만 받는다): https://github.com/can1357/oh-my-pi/releases/tag/v18.12.6';
    case 'grok':
      return '설정 › AI 연결 › 연결 추가 › 구독 계정으로 로그인에서 Grok을 고르고 설치한다. 새 연결은 만들지 않아도 된다. 러너는 2.0.31 만 받는다';
    case 'node':
      // 사이드카가 셔뱅(`#!/usr/bin/env node`)이라 **`node` 가 없으면 러너 자체가 안 뜬다.**
      // harkroom 가 동봉하지 않는 것 셋 중 하나다.
      return 'Node.js 22 이상을 설치하라: https://nodejs.org/en/download';
    default:
      return null;
  }
}

/**
 * 협업 탭이 읽는 것(`GET /collab/proposals`).
 *
 * **정본은 서버의 `avcs/proposals.ts` 다** — 이 선언은 그 값이 wire 를 건너온 모양이고,
 * 라우트가 자기 응답을 이 타입으로 못박아(`collabRoutes.ts`) 둘이 갈라지면 빌드가 깨진다.
 */
export type CollabProposalState =
  | 'needs_decision' | 'check_failed' | 'open' | 'accepted' | 'rejected' | 'unknown';

/** 아래 `?` 칸은 더 새 서버만 준다 — 없으면 「모름」으로 읽는다. 시각은 avcs 기록에 낸 쪽이 적은 값이다. */
export interface CollabEvidence {
  oid: string; summary: string; actorKeyId: string | null;
  /** `unit_test`·`lint`·`custom:…` 등. 모르는 값도 그대로 온다. */
  kind?: string;
  /** `pass`·`fail`·`partial`·`not_run`. 모르는 값도 그대로 온다. */
  result?: string;
  createdAt?: string | null;
}

export interface CollabFileChange {
  path: string;
  change: 'put' | 'edit' | 'delete' | 'rename';
  /** 이름을 바꾼 작업의 옛 경로. */
  fromPath: string | null;
}

export interface CollabOp {
  oid: string;
  purpose: string;
  actorKeyId: string | null;
  status: string | null;
  blockedReason: string | null;
  effects?: { changesBehavior: boolean; breaksPublicApi: boolean };
  evidence: CollabEvidence[];
  /** 정책 규칙이 막은 작업인가 — 사람이 거부한 것과 갈린다. 까닭은 `blockedReason`. */
  blockedByRule?: boolean;
  createdAt?: string | null;
  files?: CollabFileChange[];
}

export interface CollabProposal {
  intentOid: string;
  title: string;
  ownerKeyId: string | null;
  lastLogIndex: number;
  ops: CollabOp[];
  decisions: {
    oid: string; reason: string; decidedByKeyId: string | null;
    decidedAt?: string | null; chosenOps?: string[]; rejectedOps?: string[];
  }[];
  state: CollabProposalState;
  conflicts: {
    id: string; key: string; reason: string;
    /** `concurrent_write`(규칙이 우열을 못 가림)·`needs_human`(규칙상, 또는 같은 줄이 겹쳐 사람이 정함). */
    kind?: string;
    /** 고를 후보 수. 1 이면 겹친 상대가 없다. */
    optionCount?: number;
  }[];
  effects: { changesBehavior: boolean; breaksPublicApi: boolean } | null;
  createdAt?: string | null;
  /** 작업 하나라도 규칙에 막혔는가. 이름을 고르는 순서는 `needs_decision` → 이 칸 → 나머지 `state`. */
  blockedByRule?: boolean;
}

export interface CollabRepoView {
  repo: string;
  /** 이 저장소에 바인딩된 채널들. 화면이 "여기서 이어 말하기" 를 걸 자리다. */
  channelIds: string[];
  /** avcs 를 못 읽었으면 `'unreachable'`. 그 저장소만 접히고 나머지는 그대로 선다. */
  error: string | null;
  proposals: CollabProposal[];
  /** 어느 시점·어느 환원기의 판정인가. 환원 평면이 없으면 `null`. */
  reducedAt: { cursor: number; materializer: string; treeHash: string } | null;
}

export interface CollabProposalsView {
  /**
   * 투영이 보고 있는 avcs 서버. `null` 이면 **설정되지 않은 것**이지 제안이 없는 것이 아니다.
   * 주소는 관리자만 받는다 — 그 밖의 계정에게는 빈 글자다. 연결 여부는 `configured` 로 본다.
   */
  baseUrl: string | null;
  /** avcs 서버가 설정돼 있는가. 이 칸이 없는 옛 서버는 `baseUrl !== null` 로 읽는다. */
  configured?: boolean;
  repos: CollabRepoView[];
  /** avcs actor 키 → harkroom 계정 id. 모르는 키는 **없다**(그것이 외부 작업자다). */
  actors?: Record<string, string>;
}

/**
 * 기억(memory)의 두 한도. **서버에만 두면 화면이 그 값을 다시 적게 된다.**
 *
 * 설정 화면이 `core` 의 길이 게이지와 `81 / 200` 을 그리려면 이 두 수가 필요하다.
 * 데스크탑은 `packages/server` 를 import 할 수 없으므로 그 자리에서 `8000` 을 다시
 * 적는 길밖에 없는데, 그러면 한도를 올리는 날 화면만 낡은 값을 말한다 — 그 결함이
 * 이 저장소가 "같은 판정이 두 벌"이라고 부르는 것이다.
 *
 * `services/memory.ts` 는 이것을 **다시 내보내기만** 한다. 서버 안의 기존 import 는
 * 그대로 두고(거기서 쓰는 쪽은 저장 규칙이고 여기는 값일 뿐이다), 정본만 이리로 옮겼다.
 */
export const MAX_MEMORY_VALUE_LENGTH = 8000;
export const MAX_MEMORY_ITEMS_PER_ACCOUNT = 200;
/**
 * `core` 만의 한도(메모리 고도화 PR3). core 는 매 턴 통째로 실리므로 다른 기억보다 훨씬
 * 좁다 — 전에는 프롬프트에 "2,000자 안쪽"이라고만 적혀 있었고 아무도 막지 않아 4,700·6,100자
 * core 가 생겼다. 서버가 거절하고, 설정 화면 게이지도 이 값으로 그린다.
 */
export const MAX_CORE_MEMORY_LENGTH = 3000;
/** 목록에 같이 실리는 한 줄 요약의 한도. DB 제약(069)과 같다. */
export const MAX_MEMORY_DESCRIPTION_LENGTH = 200;
/** 기억의 종류(070). journal 은 목록에 안 실리고 `memory.search` 로만 찾는다. */
export const MEMORY_KINDS = ['topic', 'procedure', 'journal'] as const;
export type MemoryKind = typeof MEMORY_KINDS[number];
/** 에이전트마다 두는 journal 수. 넘치면 오래된 것부터 이전 판으로 옮기며 지운다. */
export const MAX_JOURNAL_MEMORIES_PER_ACCOUNT = 60;
/**
 * "곧 넘친다" 경고 문턱(메모리 C1·C2). 서버는 `memory.set` 응답의 `warnings` 로, 러너는 다음 턴
 * `<memory-index>` 머리 줄로 같은 문턱을 쓴다 — 두 자리가 다른 숫자를 말하지 않게 여기 둔다. 추정값, 실측 뒤 조정.
 */
export const MEMORY_CORE_WARN_CHARS = 2600;
export const MEMORY_ITEMS_WARN_COUNT = 180;
/** journal 이 상한에서 이만큼 안쪽이면 "곧 밀려날 것"으로 알린다. 증류할 교훈이 있으면 topic 으로 올린다. */
export const JOURNAL_EXPIRING_WINDOW = 5;

export * from './permissions.js';
export * from './agentRole.js';
export * from './useGrants.js';
export * from './passwordRule.js';
export * from './toolRules.js';
export * from './threadStatus.js';
// 스레드 계획판 그래프(검증·순환·파생 상태·진행률) — 서버·앱·러너가 같은 판정을 쓴다.
export * from './planGraph.js';
// 시스템 줄의 번역 표지(meta.i18n) 키 표·검사 — 서버가 쓰고 앱이 그린다(i18n P5).
export * from './systemI18n.js';
// 서버 ↔ UI 응답 타입(P6) — 정본은 Rust(`crates/harkroom-server/src/api.rs`), ts-rs 가 생성한다.
export type * from './generated/index.js';
import type { ProviderLaneFailureCode } from './providerLane.js';
import type { Capability, Role } from './permissions.js';
import { MAX_AGENT_POOLS } from './claudePools.js';

/**
 * `/auth/me` 의 응답 — 내 계정에 **전역으로** 유효한 capability 목록이 붙는다. 화면은 이것으로
 * 버튼을 그리거나 감춘다(게이트의 근거는 서버가 준다; 화면이 역할에서 추론하지 않는다).
 * 대상 한정 grant 는 여기 없다 — 대상이 있을 때 서버에 물어야 정확하다.
 */
export interface MeView extends AccountView {
  capabilities: Capability[];
}

/**
 * 오퍼레이터 — 사람의 기기. 서버에 outbound WS 로 붙어 능력을 등록하고
 * 배정을 받아 러너를 띄우는 프로세스다. 계정이 아니라 계정에 속한다.
 */
export interface OperatorView {
  id: string;
  ownerAccountId: string;
  name: string;
  createdAt: string;
  lastSeenAt: string | null;
  revokedAt: string | null;
  /** 허브가 아는 연결 상태. 목록·단건 응답에서 채운다 — 저장된 사실이 아니라 지금의 사실이다. */
  online: boolean;
  /**
   * 이 오퍼레이터가 마지막 `hello` 에 실은 빌드 버전(`operator.version`, 마이그레이션 075).
   * **저장된 사실**이다 — 오프라인이어도 마지막 값이 남는다(러너가 꺼진 에이전트 카드도 기준이
   * 있어야 한다). `null` 은 모른다: 버전을 보내지 않는 옛 오퍼레이터이거나 아직 붙은 적이 없다.
   * 화면의 러너 뒤처짐 판정 기준이다(`desktop/src/lib/runnerVersions.ts`).
   */
  version: string | null;
  /**
   * 사람이 붙인 이름(`operator.label`, 마이그레이션 104). `null` 은 바꾼 적 없음 — 화면은
   * `label ?? name` 을 보이고, 바꿨을 때만 `name`(등록 때의 호스트명)을 곁에 둔다.
   * **선택 필드**다: 이 열을 모르는 옛 서버는 키를 싣지 않는다(없음 = null 과 같다).
   */
  label?: string | null;
  /**
   * 같은 머신 묶음표(`operator.machine_id`, 마이그레이션 105). 오퍼레이터가 박동에 실은 머신 digest 를
   * 서버가 **소유자 id 와 섞어** 만든 값이다 — 같은 소유자의 같은 머신이면 같고, 소유자가 다르면 같은
   * 머신이어도 다르다. 화면이 한 VM 의 operator 들을 한 줄로 묶는 근거다. 저장된 사실이라 오프라인에도
   * 남는다. **선택 필드**(옛 서버는 싣지 않는다), `null` 은 박동을 보낸 적 없음.
   */
  machineId?: string | null;
  /**
   * 마지막 박동(`status` 프레임) — **지금의 사실**이다. 연결이 끊기면 `null`. 서버가 받은 시각을
   * `receivedAt` 에 붙인다. 선택 필드(옛 서버는 싣지 않는다).
   */
  status?: (OperatorStatus & { receivedAt: string }) | null;
}

export type OperatorCredentialState = 'present' | 'expired' | 'missing';
/** 오퍼레이터가 도는 OS(`process.platform`). 화면이 「macOS 필요」 에이전트를 경고하는 근거다(P2b). */
export type OperatorPlatform = 'darwin' | 'linux' | 'win32';
/**
 * 새 턴이 기다리는 이유. `cpu`·`memory`·`disk` 는 그 자원이 모자라서, `ceiling` 은 자원은 남았지만 전체 메모리로
 * 정한 동시 턴 천장까지 돌고 있어서다. `other` 는 이 판이 모르는 이유다(더 새 오퍼레이터가 보낸 낱말).
 */
export type OperatorWaitReason = 'cpu' | 'memory' | 'disk' | 'ceiling' | 'other';
/** 업그레이드 단계(P2b·H3). `failed` 는 받기·검증·풀기 실패, `rolled_back` 은 새 판이 박동을 못 내 되돌림. */
export type OperatorUpgradeStage = 'download' | 'verify' | 'unpack' | 'restart' | 'healthy' | 'failed' | 'rolled_back';

/** `GET /operators/:id/upgrades` 의 한 줄 — 최근 것부터 20줄. */
export interface OperatorUpgradeEvent {
  stage: OperatorUpgradeStage;
  from: string | null;
  to: string | null;
  error: string | null;
  at: string;
}

/**
 * 오퍼레이터 박동의 본문(원격 호스트 관리 P2a·H1·H5). 받는 쪽은 `parseOperatorStatus` 로 허용한 칸만
 * 남긴다. **자격 증명은 상태만 싣는다** — 값·만료 시각·경로는 칸이 없다.
 */
export interface OperatorStatus {
  startedAt?: string;
  platform?: OperatorPlatform;
  /** 지금 도는 턴 수와 동시 턴 상한(오퍼레이터가 기기 자원으로 계산한다. null = 상한 없음 — 옛 오퍼레이터만 보낸다). */
  turns: { running: number; max: number | null };
  memory?: { totalBytes: number; freeBytes: number; turnRssBytes?: number };
  /** 오퍼레이터 데이터 디렉터리가 놓인 디스크. */
  disk?: { totalBytes: number; freeBytes: number };
  /**
   * 자리를 못 받은 턴이 있을 때 그 이유(겹칠 수 있다). **없음 = 모른다**(이 칸을 안 싣는 옛 오퍼레이터), 빈 목록 = 기다리지 않는다.
   * 도는 턴은 어느 이유로도 끊기지 않는다.
   */
  waitReasons?: OperatorWaitReason[];
  /**
   * 최근 24시간 안에 샌드박스 안의 턴과 밖의 턴이 모두 시작된 기기인가. null = 기기가 알아내지 못했다, **없음** = 이 칸을 안 싣는 옛 오퍼레이터.
   */
  mixedTurns?: boolean | null;
  /** 에이전트별 러너가 돌리는 턴 수. */
  runners?: { agentId: string; turns: number }[];
  credentials?: { kind: 'claude' | 'codex' | 'mcp' | 'gh'; name: string; state: OperatorCredentialState; agentIds: string[] }[];
  /**
   * 이 오퍼레이터의 MCP 상태(MCP 설정 v2 PR4). 이름은 **그 커뮤니티가 이 오퍼레이터에 배정한 에이전트가 켠 이름**만
   * 싣는다 — 서버가 이미 보낸 이름이라 새는 것이 없다. 값(URL·헤더·env·토큰·Client ID)은 칸이 없다.
   * 서버는 오퍼레이터 **주인에게만** 이 칸을 보인다(`GET /operators`). 옛 오퍼레이터는 싣지 않는다(없음 = 모른다).
   */
  mcp?: OperatorMcpStatusEntry[];
}

/** 박동에 싣는 인증 상태 — `OperatorMcpAuthState` 의 `state` 만. 사유 글·토큰은 없다. */
export type OperatorMcpAuthSummary = 'none' | 'pending' | 'ok' | 'expired' | 'rejected' | 'error';

/** 박동의 MCP 한 줄(`OperatorStatus.mcp`). */
export interface OperatorMcpStatusEntry {
  name: string;
  /** 이 오퍼레이터에 정의가 있나. false 면 아래 칸은 없다 — 켠 에이전트는 그 기기에서 이 MCP만 빼고 돈다. */
  defined: boolean;
  /** 정의가 어디서 왔나 — 오퍼레이터의 `mcp-servers.json` 또는 `~/.claude.json`(앱에서 못 고친다). */
  source?: 'operator' | 'claude';
  transport?: 'stdio' | 'http' | 'sse';
  /** 정의에 `oauth` 가 있다(원격 MCP 인증을 오퍼레이터가 한다). */
  oauth?: boolean;
  /** 원격 정의만. */
  auth?: OperatorMcpAuthSummary;
  /** `ok` 면 그 토큰을 받은 때, `rejected` 면 거절된 때(ISO). */
  authAt?: string;
  /**
   * 정의의 `oauth.clientId` 지문 — **값이 아니다**. `sha256("harkroom-mcp-client:" + 서버 주소 + "\n" + clientId)` 앞 16 hex.
   * 같은 주인의 다른 오퍼레이터가 **같은 OAuth 앱**으로 인증했는지 견주는 데만 쓴다(토큰 칸 상한 경고, D11).
   */
  clientIdFp?: string;
}

/** 오퍼레이터가 `hello` 에 싣는 능력 — 연결이 살아 있는 동안만 서버가 든다. */
export interface OperatorCapabilities {
  /** 로컬 설정에 있어 이 머신에서 돌릴 수 있는 에이전트. */
  agentIds: string[];
  harnesses: Record<string, { installed: boolean; loggedIn: boolean; models?: HarnessModel[] }>;
}

/**
 * 하네스가 이 머신에서 받는다고 **스스로 밝힌** 모델 하나(`operator/src/harnessModels.ts`).
 *
 * `id` 는 러너가 그대로 `--model`/`-m` 에 넘기는 값이다 — 화면이 고른 것이 곧 argv 다.
 * `models` 가 없으면(옛 오퍼레이터·조회 실패) "모른다" 이지 "없다" 가 아니다 — 화면은 그때
 * 직접 입력으로 물러선다.
 */
export interface HarnessModel {
  id: string;
  /** 사람이 읽는 이름. 하네스가 주지 않으면 없다(화면은 id 를 쓴다). */
  label?: string;
  /**
   * 이 모델이 받는 effort 값(하네스가 밝힌 순서). 없으면 "모른다"다 — 화면은 직접 입력으로
   * 물러선다. codex 는 모델마다 다르고(`supported_reasoning_levels`), claude 는 `--effort`
   * 도움말의 다섯이 모든 별칭에 같다.
   */
  efforts?: string[];
}

/** 에이전트 → 오퍼레이터 배정. 에이전트당 하나. */
export interface AgentAssignmentView {
  agentId: string;
  operatorId: string;
  assignedBy: string;
  assignedAt: string;
}
