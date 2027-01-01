import type { PlanAsk } from '../lib/planRef';
import { create } from 'zustand';
import type { AttachmentSaveState } from '../lib/attachmentSaveProgress';
import { draftsStorage, stickyMentionsStorage } from '../lib/prefs';
import { isAskOpen, readAskMeta, readFailureMeta } from '@harkroom/shared';
import type { AccountStatus, AccountView, AgentTeamRow, AttachmentRow, ChannelAutoMentionRow, ThreadAgentModelView, ChannelDoc, ChannelRow, ChannelMemberRow, ChannelPrefRow, ChannelSectionRow, DmView, HandleGroupRow, InboxEntry, LeaseRow, MessageRow, PinRow, ProjectionStatus, SavedMessageRow, ServerVersion, ThreadStatusReaction, ThreadPlanProgress, ThreadPlanView, ThreadTitle } from '@harkroom/shared';
import type { ObservedRunner, RunnerState } from '../lib/runnerLauncher';
import type { NotifiedSummary } from '../lib/notified';
import { withUiCheck, type UiCheckEvent } from '../lib/uiChecklist';

/**
 * 작성창에 붙인 첨부 하나 — **올리는 중인 것까지** 담는다.
 *
 * 왜 작성창 지역 state 가 아니라 여기인가: 예전 작성창은 업로드가 **끝난 뒤에야** 칩을
 * 세웠다. 올리는 동안 화면에는 아무것도 없어서 그 사이에 Enter 를 누르면 그림 없이 글만
 * 나갔고, 사람은 칩이 뜰 때까지 손을 놓고 기다렸다 — "첨부하면 채팅이 막힌다"의 실체다.
 * 그리고 채널 작성창은 채널을 옮겨도 같은 인스턴스라, 올리던 중에 옮기면 끝난 첨부가
 * **옮겨 간 채널**에 붙었다. 자리(scope)를 들고 여기 살아야 둘 다 풀린다.
 */
/** 이 머신의 오퍼레이터를 세우거나 등록하지 못한 사유(`AppState.operatorStartupIssue`). */
export interface OperatorStartupIssue { kind: 'start' | 'register'; reason: string }

export interface PendingUpload {
  localId: string;
  /** 붙은 자리(scopeKey). `null` 이면 전송이 가져가서 **작성창에는 안 보이는** 것이다. */
  scope: string | null;
  /** 다시 올리기와 미리보기에 쓴다. 서버 바이트가 아니라 사람이 고른 그것이다. */
  file: File;
  status: 'uploading' | 'done' | 'failed';
  /** 0~1. 모르면(서버가 길이를 안 줌) `null` — 가짜 비율을 그리지 않는다. */
  fraction: number | null;
  row: AttachmentRow | null;
}

/** 아래 가운데 토스트 하나(2026-10-09 A안). `id` 는 닫기·시한의 손잡이다. */
export interface NoticeItem {
  id: number;
  text: string;
}

/**
 * 사람 손을 기다리는 에이전트 세션 하나(2026-10-09 A안). `agent.attention` 이 세우고
 * `agent.attention.cleared` 나 그 터미널을 연 것이 내린다.
 */
export interface GateItem {
  sessionId: string;
  agentAccountId: string;
  agentHandle: string;
  /** 막힌 계정의 풀·계정 순번(칩 ③). 이름은 서버에서 오지 않는다. */
  claudePoolRank?: number;
  claudeAccountRank?: number | null;
  channelId: string;
  threadRootId: string | null;
  /** [나중에]로 카드만 접었다. 턴 줄의 ⌨ 대기 표시는 남는다. */
  dismissed: boolean;
}

/** 토스트는 이만큼까지 쌓는다 — 넘치면 가장 오래된 것부터 밀려난다. */
export const MAX_NOTICES = 3;

let nextNoticeId = 1;

export interface HistoryEntry {
  channelId: string;
  threadRootId: string | null;
}

const MAX_HISTORY_LENGTH = 50;

export interface AppState {
  me: AccountView | null;
  accounts: Record<string, AccountView>;
  groups: HandleGroupRow[];
  /**
   * 부를 수 있는 에이전트 팀(#172). `groups` 와 **나란히** 산다 — 둘 다 "한 이름으로
   * 여럿을 부른다"는 같은 사실이고, 자동완성 후보와 조용한 실패 판정이 둘을 같은
   * 자리에서 읽는다(`Composer.tsx`·`lib/notified.ts`).
   *
   * 명단은 여기 없다. 팀 명단을 주는 라우트는 `GET /teams/:id` 하나뿐이고, 후보를
   * 그리는 데 필요한 것은 이름과 규모뿐이다(`AgentTeamRow.memberCount`).
   *
   * ## `null` 은 **"목록을 못 받았다"** 다 — 빈 배열과 다른 사실이다
   *
   * `teams` 를 싣는 것은 `GET /accounts` 뿐이고(`directoryRoutes.ts`), 그 필드가 없는
   * 서버가 실제로 있다 — 팀 라우트(`/teams`)는 이미 있는데 디렉터리 응답에는 팀이
   * 없는 중간 버전이다(#172 가 멘션·`memberCount`·디렉터리를 한 커밋에 넣기 전에
   * 빌드된 서버). 그 서버에 붙으면 이 값이 `null` 이다.
   *
   * 앞 판은 그것을 `?? []` 로 뭉갰고, 근거는 *"그 서버는 팀을 부르지도 못하므로 빈
   * 목록이 맞다"* 였다. **그 근거는 한 소비자에게만 맞는다:**
   *
   * | 이 값을 읽는 곳 | 묻는 것 | 빈 배열이 맞나 |
   * |---|---|---|
   * | 자동완성 후보 · 조용한 실패 판정 | 지금 부를 수 있는 팀은? | **맞다** — 그 서버는 `@팀` 을 해석하지 못한다 |
   * | 설정 › 에이전트 › 팀 격자 | 이 워크스페이스에 팀이 있나? | **틀리다** — `POST /teams` 는 그 서버에서도 되고, 만든 팀은 진짜로 있다 |
   *
   * 실제로 그 어긋남이 화면에서 나왔다: 팀을 만들면 격자는 *"아직 팀이 없다"* 라고
   * 단언하는데 다시 만들면 서버가 `name_taken` 으로 거절한다. 모르는 것을 없는 것으로
   * 그리지 말라는 `docs/design.md` §4 가 막으려던 그것이다.
   *
   * 그래서 **모르는 것은 `null` 로 남기고**, 빈 목록이 맞는 소비자가 자기 자리에서
   * `?? []` 한다(`Composer.tsx`·`MessageBody.tsx`·`controller.ts::recordNotifiedGap`).
   * 그 `??` 는 뭉개는 것이 아니라 *"여기서는 빈 목록이 사실이다"* 라는 판단이고,
   * 그 판단이 필요 없는 격자는 `null` 을 받아 사실대로 말한다(`TeamGrid`).
   */
  teams: AgentTeamRow[] | null;
  channels: ChannelRow[];
  dms: DmView[];
  /** `dms` 를 받은 `GET /dms` 를 보내기 직전의 `liveMark()`. 이 뒤에 실시간으로 온 글만 `dms` 의 마지막 글을 이긴다. */
  dmsAsOf: number;
  activeChannelId: string | null;
  threadRootId: string | null;
  messages: Record<string, MessageRow[]>;
  /** channelId → 입력 중인 accountId 들. 서버가 상태 전체를 보내므로 덮어쓰기만 한다. */
  typing: Record<string, string[]>;
  /** 채널별 '더 오래된 것이 남았는가'. */
  hasMore: Record<string, boolean>;
  /**
   * 채널별 '첫 페이지(since=0)를 기다리는 중'. 이 동안은 빈 상태(「아직 메시지가 없다」)를
   * 그리지 않는다 — 받지 못한 것을 없는 것으로 말하게 된다(#1223 n1, 재시작 뒤 복원 채널).
   */
  firstPageLoading: Record<string, boolean>;
  /**
   * 채널별 '첫 창의 뒤채움(`startBackfill`)이 도는 중'. 첫 페이지의 최상위 줄이 화면을 못 채우면
   * 이 동안 줄을 그리지 않고 첫 페이지 대기처럼 다룬다 — 몇 줄이 창 위쪽에 섰다가 뒤채움이 오면
   * 바닥으로 미끄러진다(#1226 designer n1). 이 동안 「Load older」도 숨긴다(n2).
   */
  backfilling: Record<string, boolean>;
  /**
   * 채널별 '이전 메시지 받기(뒤채움·`loadOlder`)가 실패했다'. 본문 맨 위의 「이전 메시지」 버튼이
   * 실패 문구와 「다시 시도」로 바뀐다. 다음 받기가 성공하면 걷힌다.
   */
  olderFailed: Record<string, boolean>;
  unread: InboxEntry[];
  /** 채널별 읽음 상태(서버 진실). 사이드바 배지가 여기서 나온다. */
  reads: Record<string, { lastReadSeq: number; unread: number }>;
  /**
   * 채널을 **열 때** 얼려 둔 읽음 위치. 구분선은 이 값으로 그린다 — 라이브 `reads` 를 쓰면
   * 열자마자 읽음 처리가 돌아 구분선이 즉시 사라져 아무 쓸모가 없다.
   */
  dividerSeq: Record<string, number>;
  online: string[];
  /**
   * 지금 터미널 패널이 보고 있는 대상(#141, #339). `null` 은 패널이 닫혀 있다는 뜻이다.
   *
   * 세션 id 가 아닌 이유: 칩은 메시지 행에서 뜨고, 세션 id 는 러너만 안다 — 어느 세션에
   * 붙을지는 패널이 목록을 받아 정한다. 에이전트 id **하나만으로도 안 되는** 이유(#339):
   * 세션은 (에이전트, 스레드)당 하나라(스펙 §5), 같은 에이전트가 스레드 여럿에서 동시에
   * 턴을 돌면 에이전트 id 만으로는 임의의 첫 세션에 붙는다. 그래서 칩을 누른 메시지의
   * 채널·스레드까지 함께 든다. `threadRootId` 는 #98 앵커식으로 항상 채워진 문자열이다 —
   * 채널 최상위 멘션은 그 멘션 메시지 자신이 루트다.
   */
  terminalTarget: { agentAccountId: string; channelId: string; threadRootId: string } | null;
  /**
   * 열린 채널 설정 시트의 채널 id(UX ⑦b). 채널 머리의 "# 이름 ⌄" 과 사이드바 메뉴의 "채널 설정…" 두 진입점이
   * 같은 시트를 열어야 하므로 화면 지역 상태가 아니라 여기 둔다. 커뮤니티 스토어라 커뮤니티를 바꾸면 함께 닫힌다.
   */
  channelSheetId: string | null;
  /**
   * 열린 미리보기(아티팩트) 패널의 첨부(④). 스레드 패널과 같은 오른쪽 자리에 선다. 커뮤니티 스토어라 커뮤니티를
   * 바꾸면 함께 닫힌다 — 다른 서버의 토큰으로 이 서버의 문서를 열 일이 없다.
   */
  /**
   * 「내 차례」(s219) 화면이 본문을 빌렸나. 사이드바 줄(칠)과 `Workspace`(본문)가 같은 값을 본다.
   * 채널로 가는 이동(`channelRevealSeq`)이 나면 `Workspace` 가 내려놓는다. 영속하지 않는다.
   */
  myTurnOpen: boolean;
  /** 「변경 제안」 화면이 본문을 빌렸나. 규칙은 `myTurnOpen` 과 같고, 둘이 함께 켜지지 않는다. */
  proposalsOpen: boolean;
  artifactPreview: AttachmentRow | null;
  /**
   * 그 카드를 **어느 칸에서** 눌렀나(designer 수정 1). 미리보기가 열린 동안 내용 칸은 둘 — 누른 칸 + 미리보기 —
   * 이고 나머지(채널·스레드·터미널)는 접었다가 닫으면 그대로 돌아온다(`Workspace.tsx`).
   */
  artifactPreviewFrom: 'channel' | 'thread' | null;
  /**
   * 「창 전체로 열기」 요청 번호. 글 안 뷰어의 [크게 보기]가 올리고, 보통 열기(카드)·닫기는 0 으로 되돌린다.
   * 0 보다 크면 패널은 창 전체(⤢)로 서고 Esc 는 패널로 접지 않고 바로 닫는다(연 적 없는 패널로 돌아가지 않게).
   * 같은 판을 다시 눌러도 다시 펼쳐지도록 불 값이 아니라 늘어나는 번호다.
   */
  artifactPreviewExpandSeq: number;
  /** 시트를 어느 탭으로 여는가. `leave` 는 멤버 탭에서 나가기 절차를 바로 시작한다(메뉴의 "나가기"). null = 정보. */
  channelSheetTab: 'info' | 'members' | 'notify' | 'agents' | 'leave' | null;
  leases: LeaseRow[];
  connected: boolean;
  /**
   * 사람에게 보이는 **연결 국면**(A3, designer 시안 ①·③). `connected` 는 소켓 그 자체라 1~2초 끊김에도
   * 깜빡이므로, 화면(끊김 띠·보내기 잠금·스레드 경계 줄)은 이것을 본다. 컨트롤러가 관리한다:
   * - `offline` — 한 번 붙었던 소켓이 끊긴 지 `OFFLINE_DELAY_MS`(3초)가 지났다
   * - `resyncing` — 그 뒤 다시 붙어 놓친 글을 맞추는 중(`reconcile`)
   * - `resyncFailed` — 맞추기가 실패했다(다시 시도할 때까지 남는다)
   * 짧은 끊김(3초 미만)은 `online` 그대로다 — 다시 붙어도 초록 띠를 세우지 않는다.
   */
  link: 'online' | 'offline' | 'resyncing' | 'resyncFailed';
  /** `link` 가 `offline` 이 된 시각(ms) — 스레드 경계 줄 「여기까지 받아 둔 답글 · 시각」(시안 ②). 다시 `online` 이면 null. */
  offlineSince: number | null;
  /**
   * 열린 스레드를 **서버에서 못 받았다**(A3, 시안 ②④⑥). 패널은 받아 둔 것만 그리고 있다는 뜻이다.
   * - `offline` — 소켓이 끊긴 채 조회가 실패했다. 경계 줄(답글이 있으면)·빈 상태 + 「모름」(뿌리만 있으면).
   *   다시 붙으면 `reconcile` 의 `refreshOpenThread` 가 받아 걷는다.
   * - `noResponse` — 소켓은 붙어 있는데 조회만 답이 없다(시한·5xx). 앱 전체 띠 없이 패널 안 [다시 시도].
   * `rootId` 로 묶는다 — 다른 스레드를 열면 그 값은 이 패널의 사실이 아니다.
   */
  threadFetch: { rootId: string; reason: 'offline' | 'noResponse' } | null;
  /**
   * 지금 붙어 있는 서버가 말한 자기 버전(#693). `/healthz` 에서 온다.
   *
   * **`null` 은 "아직/못 물어봤다"** 다 — "버전이 없는 서버"가 아니다. 이 값을 안 싣는 옛
   * 서버는 `version`·`commit` 이 `null` 인 `ServerVersion` 으로 들어오므로(응답에 필드가
   * 없으면 `undefined` 지만 `??` 로 눕힌다), 화면에서 "모른다"와 "낡았다"가 갈린다.
   *
   * 커뮤니티마다 **자기 스토어에** 산다 — 활성 커뮤니티의 버전을 목록 전체에 쓰면
   * 셋 중 하나만 낡은 상황이 화면에서 사라진다(`CommunityRow` 가 `connected` 를 자기
   * 스토어에서 읽는 것과 같은 이유, #166).
   */
  serverVersion: ServerVersion | null;
  /**
   * 이 커뮤니티의 워크스페이스 아이콘 objectURL(커뮤니티 레일의 사진). `null` 은 "걸린 것이
   * 없거나 아직 못 받았다" — 레일은 그때 이름 첫 글자를 그린다. `serverVersion` 과 같은 이유로
   * 커뮤니티마다 **자기 스토어에** 산다. 끊겨도 지우지 않는다 — 마지막으로 받은 얼굴이 맞다.
   */
  workspaceIconUrl: string | null;
  /**
   * avcs 투영 상태(#267). 60초마다 갱신한다. `null` 은 **"아직 모른다"** 다 —
   * "투영이 없다"가 아니다. 화면이 둘을 갈라 말해야 하므로 별도의 값으로 둔다.
   */
  projectionStatus: ProjectionStatus | null;
  /**
   * 투영 상태를 **읽지 못한** 이유(#267). `null` 이면 실패하지 않았다는 뜻이다.
   *
   * 왜 별도 필드인가: 조회 실패를 `projectionStatus: null` 로만 표현하면 "아직 안 왔다"와
   * "물어봤는데 실패했다"가 한 값에 뭉치고, 화면은 그 둘을 같은 문구로 그린다 —
   * 이 이슈가 닫으려는 결함이 스토어 층에 그대로 되살아난다(docs/design.md §4).
   */
  projectionStatusError: string | null;
  /**
   * 이 머신의 오퍼레이터를 **세우지 못했거나 등록하지 못한** 사유. `null` 이면 문제없다(또는 이 빌드에 오퍼레이터가 없다).
   * `start` = 오퍼레이터가 안 떴다(예: Node 를 못 찾음), `register` = 떴는데 자동 등록이 실패했다.
   * 첫 화면 띠와 설정 › 이 기기의 오퍼레이터가 읽는다(`controller.ts::ensureOperatorAndRegister`).
   */
  operatorStartupIssue: OperatorStartupIssue | null;
  /** 오퍼레이터 띠를 **어느 사유에 대해** 닫았는가 — 사유가 바뀌면 다시 선다(`projectionBannerDismissed` 와 같은 규칙). */
  operatorStartupBannerDismissed: string | null;
  /** 계정별 채널 음소거·즐겨찾기. channelId → preference */
  channelPrefs: Record<string, ChannelPrefRow>;
  /**
   * 내 사이드바 섹션(136), `position` 순. **null 은 「서버가 섹션 표를 모른다」**(0.4.140 이전) —
   * 빈 배열(섹션 없음)과 다르다. null 이면 사이드바는 `pref.section` 이름으로 묶는 옛 모양이다.
   */
  channelSections: ChannelSectionRow[] | null;
  /**
   * 채널별 고정 메시지(#218). `channelPrefs` 와 나란히 있지만 **성질이 다르다** — 저쪽은
   * 내 취향이고 이쪽은 채널 전역 사실이라 누가 봐도 같은 값이다. 그래서 로그아웃 시
   * 초안처럼 비밀로 다룰 것이 없고, 다음 사람이 열면 서버에서 다시 받는다.
   */
  pins: Record<string, PinRow[]>;
  /**
   * 채널별 문서(#188). **키가 없는 것과 본문이 빈 문서는 다르다** — 없으면 "아직 안
   * 받았다", 있는데 본문이 ''면 "정말 비어 있다"다. 조회 실패를 빈 문서로 채우면 두
   * 상태가 같은 화면이 되고, 사람은 못 읽은 문서를 없는 문서로 읽는다.
   *
   * `pins` 와 같은 이유로 로그아웃 시 비밀로 다룰 것이 없다 — 채널 전역 사실이다.
   */
  channelDocs: Record<string, ChannelDoc>;
  /**
   * 내가 담아 둔 메시지의 id 전부(#219). `open` 과 `done` 을 **둘 다** 담는다 —
   * `⋯` 메뉴가 "담겨 있는가"를 이것으로 판단하고, 완료로 옮긴 메시지도 담긴 상태다.
   *
   * 목록 화면의 행들을 여기 두지 않는 이유: 패널은 탭 하나(`open` 또는 `done`)만 받아
   * 오는데 그것을 이 자리에 쓰면 '완료' 탭을 한 번 본 뒤로 메뉴가 `open` 인 메시지를
   * 담기지 않은 것으로 읽는다. 행들은 패널의 지역 상태다.
   */
  savedIds: string[];
  /**
   * 담아 둔 것 중 `open` 개수. 사이드바 배지에 쓴다 — `savedIds.length` 가 아니다
   * (완료로 옮긴 것은 배지에서 빠져야 한다).
   */
  savedCount: number;
  /**
   * 담기 상태가 바뀐 마지막 한 건(저장·해제·완료·되돌리기). `seq` 가 오를 때마다 열려 있는
   * 저장 칸(`SavedMessages`)이 자기 목록을 맞춘다 — 목록은 칸의 지역 상태라(`savedIds` 주석)
   * 이 신호가 없으면 칸을 열어 둔 채 저장한 것이 다른 곳에 다녀올 때까지 안 보였다(10-15).
   * `row` 는 이 앱에서 방금 저장한 것일 때만 있다 — 칸이 왕복을 기다리지 않고 맨 위에 끼운다.
   */
  savedChange: { seq: number; messageId: string; state: 'open' | 'done' | null; row?: SavedMessageRow } | null;
  /**
   * 이 세션에서 지워졌다고 들은 글 id(최근 것만). 저장 화면은 글의 사본을 들고 있어 채널 줄을 빼는
   * 것만으로는 본문이 남는다 — 이 목록을 보고 바로 치운다. 한 묶음에 여럿이 와도 잃지 않게 목록이다.
   */
  goneMessageIds: string[];
  /** 저장해 둔 글이 고쳐졌다 — 저장 화면이 들고 있는 사본을 새 글로 바꾼다. */
  savedEdit: MessageRow | null;
  /**
   * 채널별 멤버 목록. channelId → members. **키가 없는 것과 빈 배열은 다르다** —
   * 없으면 "아직 안 받았다", 빈 배열이면 "정말 아무도 없다"다. 조회 실패를 빈 배열로
   * 채우면 그 구분이 사라져 나가기 경고가 조용히 꺼진다.
   */
  channelMembers: Record<string, ChannelMemberRow[]>;
  /**
   * 채널별 자동 멘션 에이전트(#173). `pins` 와 같은 채널 전역 사실이다 — 내 취향이 아니라
   * 누가 봐도 같은 값이라 비밀로 다룰 것이 없다. `channelMembers` 와 같이 **키가 없는 것과
   * 빈 배열은 다르다**: 없으면 아직 못 받았다, 빈 배열이면 정말 아무도 없다.
   */
  channelAutoMentions: Record<string, ChannelAutoMentionRow[]>;
  /**
   * 스레드 루트별 에이전트 모델 지정(079). 채널 전역 사실이라 누가 봐도 같다. 키가 없으면 아직
   * 못 받았다, 빈 배열이면 지정이 없다(머리 줄이 `모두 기본` 으로 접힌다).
   */
  threadAgentModels: Record<string, ThreadAgentModelView[]>;
  /** 스레드 계획판(P4) — 루트 id → 열어 본 패널이 받은 판. `null` 은 받아 봤는데 계획이 없다. */
  threadPlans: Record<string, ThreadPlanView | null>;
  /** 물어 보아 볼 수 없다고 답을 받은 스레드. 글 안 단계 칩이 적힌 제목까지 감춘다. */
  threadPlanDenied: Record<string, true>;
  /** 단계에 대해 묻는 중인 스레드 — 작성칸 위 띠가 그린다. 뿌리 id 가 키다. */
  planAsks: Record<string, PlanAsk>;
  /** 계획판이 그 단계로 갈 차례다. 패널·창이 받아 스크롤하고 비운다. */
  planFocus: { rootId: string; stepId: string; at: number; window?: string | null } | null;
  /**
   * 스코프별 초안. 키는 scopeKey (channelId 또는 thread:<rootId>).
   * 설정과 달리 사용자가 쓴 문장 전체이므로 로그아웃 시 반드시 삭제한다.
   */
  drafts: Record<string, string>;
  /**
   * 스코프별 **멘션 고정**(#706). 키는 초안과 같은 scopeKey 다 — 같은 입력창의 두 반쪽이므로
   * 수명도 같아야 한다.
   *
   * 컴포저의 지역 state 가 아닌 이유가 이 필드의 존재 이유다: 스레드 패널은 조건부 렌더라
   * (`Workspace.tsx` 의 `{threadRootId && <ThreadPanel/>}`) 다른 채널을 한 번 누르면
   * 언마운트된다. 지역 state 에 두면 그때 고정이 사라지는데 초안은 여기 남아 돌아오므로,
   * 사람은 칩 없는 입력창에 대고 "아직 그 에이전트를 부르는 중"이라고 믿는다.
   *
   * 값은 소문자 handle 목록이고 **부른 순서를 지킨다**(`lib/mention.ts::withStickyMentions`).
   * 걸러내기(사라진 계정·자동 멘션과 겹치는 것)는 읽는 자리에서 한다 — 저장된 것은 사람이
   * 고정한 사실 그대로다.
   */
  stickyMentions: Record<string, string[]>;
  /**
   * 작성창 첨부(올리는 중 포함), 키는 `localId`. 넣은 순서가 칩 순서다.
   * 파일을 들고 있으므로 **영속하지 않는다** — 로그아웃(`reset`)에 함께 비운다.
   */
  uploads: Record<string, PendingUpload>;
  /** 뒤로/앞으로 탐색용 이력 스택. 채널·스레드만 담고 스크롤 위치는 담지 않는다.
   * 뒤로/앞으로 이동 시에는 push 하지 않는다 — 그렇게 하면 뒤로 갈 때마다 스택이 자라
   * 영원히 빠져나오지 못한다. openChannel/openThread 에서만 새 항목을 밀어 넣는다.
   * 세션 한정 인메모리다 — localStorage 에 넣지 않는다. */
  history: HistoryEntry[];
  historyIndex: number;
  /**
   * 사람에게 보여야 하는 짧은 알림·오류(#178). 조용히 삼키면 안 되는 실패가 여기로 온다 —
   * 링크가 가리키는 메시지를 못 열었다, 클립보드 쓰기가 막혔다 같은 것들.
   *
   * **배열이다**(2026-10-09 A안). 전에는 `notice: string` 한 칸이라 실패 둘이 연달아 오면
   * 앞의 것이 소리 없이 덮였다. 넣기는 `pushNotice`, 빼기는 `dismissNotice` 로만 한다.
   * 화면 상태이므로 영속하지 않는다.
   */
  notices: NoticeItem[];
  /**
   * 저장 중인 첨부(키는 첨부 id) — 모양과 뜻은 `lib/attachmentSaveProgress.ts`. 칩·확대 보기·미리보기 패널이 같은
   * 값을 보고 같은 %를 말하고, 저장 창·받는 중에는 다시 누르지 못하게 막는다(두 번 누르면 창이 둘 뜨고 두 번 받는다).
   */
  attachmentSaving: Record<string, AttachmentSaveState>;
  /**
   * 저장이 끝났다는 아래쪽 토스트(`SaveToast`). **성공만** 싣는다 — 실패는 `notices` 다.
   * `id` 는 같은 파일을 두 번 저장해도 타이머가 다시 돌게 하는 표다.
   */
  saveToast: { id: number; name: string; folder: string; token: number | null } | null;
  /**
   * 터미널에서 사람을 기다리는 세션들(2026-10-09 A안). 실패와 **다른 칸**이다 — 실패는
   * 방금 한 동작의 결과이고, 이것은 사람이 할 일이다. 섞어 두면 한쪽이 다른 쪽을 덮는다.
   */
  gates: GateItem[];
  /**
   * 터미널을 열어 카드에서 내린 관문(읽기 전용 gate 창, C안). 카드는 내려도 「사람 손을 기다린다」는 사실은
   * `agent.attention.cleared` 까지 남는다 — 터미널 패널이 붉은 배너·「입력 기다림」 배지를 그 사실로 판정한다.
   */
  openedGates: GateItem[];
  /**
   * **조용한 실패로 끝난 집합 호출**(정본 문서: 집합 호출의 결과). messageId → 말할 한 줄.
   *
   * 왜 `MessageRow` 가 아니라 여기인가: 이 사실은 서버에서 **헤더로** 오고
   * (`NOTIFIED_HEADER` 주석 — 본문은 `MessageRow` 그 자체로 남아야 한다) 그 요청을 보낸
   * 사람에게만 온다. `MessageRow` 에 얹으면 같은 메시지가 WebSocket 으로 오는 다른 사람의
   * 화면과 모양이 갈리고, 그것이 서버가 헤더를 고른 이유 그 자체다.
   *
   * **덜 깬 발화만 들어온다** — 셋을 불러 셋이 깨면 키가 생기지 않는다. 성공까지 담으면
   * 화면이 "무엇을 그릴지"를 매 렌더에서 다시 판정하게 되고, 그 판정이 두 곳(채널·스레드)에
   * 갈라진다. 판정은 `notifiedSummary` 한 자리에 있고 스토어는 그 결과만 든다.
   *
   * 화면 상태이므로 영속하지 않는다. 앱을 다시 켜면 사라진다 — 부름의 결과는 **보낸
   * 직후**에 쓸모가 있는 사실이고(다시 부를지 정한다), 어제의 부름에 대해 오늘 이 줄이 서면
   * 그것은 이미 지난 사정이다. 서버에서 다시 받을 길도 없다(헤더는 그 응답에만 있었다).
   */
  notifiedGaps: Record<string, NotifiedSummary>;
  /**
   * 이 기기의 작성칸에서 보낸 글(`lib/ownSends.ts`). 패널의 「내 글 따라가기」가 **이것만** 따라간다 —
   * 자동화·다른 기기가 내 이름으로 쓴 글은 아니다. 화면 상태라 영속하지 않는다.
   */
  ownSendIds: Record<string, true>;
  /** 자리(채널 id 또는 스레드 뿌리 id) → 보내는 중인 수. 응답보다 먼저 온 소켓 줄을 내 것으로 보는 근거다. */
  sendsInFlight: Record<string, number>;
  /**
   * 투영 고장 띠를 **어느 사정에 대해** 닫았는가(#488 A3-a). 닫지 않았으면 null 이다.
   *
   * 불리언이 아닌 이유: 투영이 꺼진 것을 닫아 뒀는데 그 뒤 투영이 **멈추면** 그것은
   * 다른 사실이므로 띠가 다시 서야 한다. 한 번 닫은 것으로 이후의 모든 고장을 덮으면
   * 닫기가 곧 **알림 끄기**가 된다.
   *
   * 화면 상태이므로 영속하지 않는다 — 앱을 다시 켜면 고장은 다시 말해야 한다.
   */
  projectionBannerDismissed: string | null;
  /**
   * 호환 하한보다 낮은 서버를 말하는 띠를 **어느 버전에 대해** 닫았는가(#693 후속).
   * 닫지 않았으면 null 이고, 값은 그때 서버가 말한 버전 문자열이다.
   *
   * 불리언이 아닌 이유는 위와 같다: 재배포했는데 **여전히** 하한보다 낮으면(예: 두 판
   * 올렸지만 아직 모자라면) 그것은 다른 사실이라 띠가 다시 서야 한다. 재배포가 먹혔는지를
   * 사람이 다시 확인할 수 있어야 하고, 한 번 닫은 것으로 그 뒤를 전부 덮으면 닫기가
   * **알림 끄기**가 된다.
   */
  serverCompatBannerDismissed: string | null;
  /**
   * 링크로 방금 이동한 메시지(#178). **메시지 데이터가 아니라 화면 상태다** — 여기 두지
   * 않고 `MessageRow` 에 넣으면 서버에서 온 사실과 지금 화면의 사정이 한 값에 섞인다.
   * 다음 이동 때 갈아탄다(`openChannel` 이 지우고 `openMessage` 가 다시 건다).
   */
  highlightedMessageId: string | null;
  /**
   * 강조가 **어느 창의 것인가**(2026-12-09 소유자 신고: 새 창에서 링크를 누르면 메인도 같이 움직였다).
   * `null` 은 메인 창, 문자열은 새 창의 키(`lib/appWindows` 의 `appWindowKey`)다. 화면은 자기 창 몫만 읽는다
   * (`state/windowView` 의 `useHighlightedId`) — 같은 스레드를 메인과 새 창이 함께 띄워도 누른 창만 그 줄로 간다.
   * 강조를 거는 곳이 이 값을 같이 적지 않으면 메인이다(지금까지와 같다).
   */
  highlightIn: string | null;
  /**
   * **본문 자리를 채널에게 돌려 달라는 요구**를 센 수(2026-09-16).
   *
   * 본문 칸은 셋이 나눠 쓴다 — 관제탑(`AgentTower`) · 인박스 · 채널(`Workspace.tsx` 의
   * 판정). 앞의 둘이 서 있는 동안 채널로 가는 이동이 일어나면, 목적지가 그 뒤에 숨어
   * **누른 것이 아무 일도 안 한 것처럼 보인다**(2026-09-16 신고: *"기존에 있던 창을
   * 닫아야만 보인다"*). 그래서 이동하는 쪽이 "이제 본문은 채널의 것이다"를 말하고, 화면은
   * 그 말을 듣고 자리를 비운다.
   *
   * **이동을 부르는 자리마다 손으로 접지 않는 이유:** 채널로 가는 길은 이 앱에 스무 곳이
   * 넘는다(사이드바 · 검색 · 링크 · 대기 줄 · 관제탑 · 뒤로/앞으로 …). 그 전부에 같은
   * 한 줄을 붙이면 다음에 하나 더 생길 때 또 빠지고, 빠진 곳만 조용히 고장 난다.
   * 이동의 정본은 `controller.openChannel` 하나이므로 신호도 거기서 난다.
   *
   * **값이 아니라 세는 수인 이유:** 보던 채널을 사이드바에서 다시
   * 누르면 `activeChannelId` 가 그대로라, 값을 지켜보는 화면은 그 클릭을 못 본다.
   *
   * **모든 이동이 올리지는 않는다.** 답글로 가는 이동(`openThread`, 그리고 스레드에 있는
   * 메시지를 여는 `openMessage`)은 목적지가 **오른쪽 스레드 패널**이라 본문을 뺏을 이유가
   * 없다 — 인박스를 훑으며 스레드를 여는 기본 동작이 그것으로 산다(#783).
   */
  channelRevealSeq: number;
  /** 스레드를 열 때마다 오른다(이미 열린 스레드를 다시 열어도). 스레드를 덮고 있던 화면이 비켜 준다(`Workspace`). */
  threadOpenSeq: number;
  /** 좁은 창에서 메인 창의 채널 칸이 접혔다 — 보고 있는 채널의 새 글도 안 읽은 수로 센다(`Controller.setChannelFolded`). */
  channelFolded: boolean;
  /** 좁은 창에서 메인 창의 스레드·터미널을 다른 화면이 덮었다(`Workspace`) — 열려 있어도 보고 있는 것이 아니다. */
  sideCovered: boolean;
  /** 에이전트별 러너 실행 상태. agentId → state */
  runnerStates: Record<string, RunnerState>;
  /**
   * daemon 이 **직접 확인한** 러너의 사실. agentId → 관측(`#443`).
   *
   * ## 왜 `runnerStates` 를 늘리지 않았나
   *
   * 둘은 **출처와 수명이 다르다.**
   *
   * | | `runnerStates` | `daemonRunners` |
   * |---|---|---|
   * | 누가 쓰나 | 이 앱의 실행기(`RunnerLauncher.setState`) | daemon(`observe()` 의 응답) |
   * | 무엇인가 | 이 앱이 **내린 판정**(띄웠다·실패했다·기다린다) | daemon 이 `kill(pid,0)` 등으로 **본 사실** |
   * | 언제 갱신되나 | 실행기가 무언가 할 때마다 | 관측할 때만 |
   *
   * `RunnerState` 에 `pid` 를 넣으면 실행기의 모든 `setState` 가 그 값을 함께 실어야
   * 한다 — `Omit<RunnerState,'agentId'>` 를 통째로 갈아 끼우는 구조라(그 함수 시그니처)
   * 한 자리라도 빠뜨리면 **관측된 pid 가 판정 갱신에 지워진다.** 사실이 판정의 부산물로
   * 사라지는 그 모습이 정확히 `#443` 이 고치려는 것이므로, 나르는 그릇을 갈라 둔다.
   *
   * 또 `faceState`(`lib/faceState.ts`)가 `runnerStates` 를 **판정의 유일한 입력**으로
   * 쓴다. 사실을 그 안에 섞으면 다음 사람이 `pid` 를 보고 얼굴을 정하게 되고, 그것은
   * daemon 에게 판단을 시키는 것이다(`RunnerInfo.alive` 주석이 금지한 그 방향).
   *
   * **비어 있음이 곧 "러너가 없다"가 아니다** — 관측에 실패했거나(daemon 에 못 닿았다)
   * 아직 안 했을 수도 있다. 그래서 화면은 여기 없는 에이전트에 대해 아무 말도 하지 않는다.
   */
  daemonRunners: Record<string, ObservedRunner>;
  /**
   * 이 앱 번들의 버전. **컨트롤러가 기동 때 한 번 밀어 넣는다** — `runnerStates` 와 같은
   * 방향이다(컨트롤러가 밀고 화면은 읽는다). 화면이 컨트롤러에게 직접 물으면 컨트롤러를
   * 목으로 세우는 모든 테스트가 그 메서드를 알아야 하고, 실패는 렌더 도중의 예외가 된다.
   *
   * `null` 은 '아직 모른다' 또는 '얻지 못했다'다. 그때 화면은 뒤처짐을 판정하지 않는다 —
   * 비교 기준 없이 단정하는 것이 docs/design.md §4 가 금지하는 거짓 신호다.
   */
  appVersion: string | null;
  /**
   * 링크 미리보기가 준비된 시각. url → 타임스탬프(#215).
   *
   * 카드 **내용**을 여기 담지 않는 이유: 캐시는 서버에 하나뿐이고, 두 벌을 두면 어느 쪽이
   * 최신인지 화면마다 갈린다. 여기 있는 것은 "다시 읽어라"는 신호뿐이다.
   */
  linkPreviewReadyAt: Record<string, number>;
  /**
   * 스킬 목록이 바뀐 횟수(#311). `skill.*` 이벤트를 받을 때마다 1 올라간다.
   *
   * 목록을 여기 담지 않는 이유는 미리보기와 같다 — 목록은 서버에 하나뿐이고, 두 벌을
   * 두면 어느 쪽이 최신인지 갈린다. 여기 있는 것은 "다시 읽어라"는 신호뿐이다.
   *
   * **시각이 아니라 세는 수인 이유:** 같은 밀리초에 두 이벤트가 오면 `Date.now()` 는
   * 같은 값이라 화면이 두 번째를 못 본다. 세는 수는 그런 자리가 없다.
   */
  skillsRevision: number;
  /**
   * 오퍼레이터 목록이 바뀐 횟수. `operator.changed`(등록·폐기·접속·단절·버전 변경)를 받을 때마다
   * 1 올라간다. 러너 버전 칩의 기준(`useOperatorVersions`)이 이것을 보고 목록을 다시 읽는다 —
   * 목록을 여기 담지 않는 이유는 `skillsRevision` 과 같다.
   */
  operatorsRevision: number;
  /** 내 기기들의 AI 사용량이 바뀐 횟수(`usage.changed`). 사용량을 그리는 화면이 다시 읽는다. */
  usageRevision: number;
  /**
   * `terminalTarget` 이 바뀌면 그 자리의 관문 카드를 함께 내린다 — 그 터미널을 연 것이
   * 곧 관문에 응한 것이다. 터미널을 여는 문이 여럿(카드·턴 줄·참여자·타워)이라 각 문이
   * 내리게 하면 하나를 빠뜨린다. 그래서 여기 한 곳에서 한다.
   */
  set(partial: Partial<AppState>): void;
  /** 실패 한 줄을 토스트로 세운다. 같은 글이 이미 떠 있으면 새로 쌓지 않는다. */
  pushNotice(text: string): void;
  dismissNotice(id: number): void;
  /** 같은 세션이 다시 부르면 갈아 끼운다(접어 둔 카드도 다시 편다). */
  raiseGate(gate: Omit<GateItem, 'dismissed'>): void;
  clearGate(sessionId: string): void;
  dismissGate(sessionId: string): void;
  /**
   * 행을 넣거나 같은 id 를 바꾼다. `asOf` 는 **페이지 조회**가 줄 때만 쓴다 — 그 조회를 보낸 순간의
   * `liveMark()` 다. 그 뒤에 실시간으로 바뀐 행(소켓 이벤트·내 동작의 응답·리액션·삭제)은 그 페이지로
   * 덮지 않는다. 페이지는 보낸 순간의 스냅숏이라, 늦게 도착하면 더 새것을 옛것으로 되돌린다
   * (2026-10-24 답한 선택 카드가 다시 열린 사고 — 5.3초 걸린 스레드 페이지가 답 1초 뒤에 도착했다).
   * `asOf` 가 없으면 실시간 쓰기다 — 그 행의 갱신 차례를 올린다.
   */
  upsertMessages(channelId: string, rows: MessageRow[], asOf?: number): void;
  /** 지금까지의 실시간 갱신 차례. 페이지 조회를 보내기 **직전**에 읽어 `upsertMessages` 의 `asOf` 로 준다. */
  liveMark(): number;
  /**
   * 그 행의 **본문**이 마지막으로 실시간으로 온 차례(없으면 0). 리액션·제목처럼 본문을 싣지 않는 갱신은 세지
   * 않는다 — 끊긴 사이 고쳐진 옛 본문에 리액션만 붙어도 새 글로 보이면 안 된다.
   */
  liveBodyAt(messageId: string): number;
  /**
   * 스레드 루트의 두 집계를 함께 움직인다(2026-09-09). 예전 이름은 `incrementReplyCount`
   * 였고 **더하기만** 있었다 — 답글을 지워도 그 수가 줄지 않아, 다시 받아오기 전까지
   * 채널이 없는 답글을 셌다.
   *
   * `countsAsReply` 는 서버의 기준을 그대로 옮긴 것이다: `progress`·`wake` 는 활동이지
   * 답글이 아니므로 `activityCount` 만 움직인다. 두 수를 한 함수로 움직이는 이유는
   * 나뉘면 한쪽만 부르는 자리가 생기고, 그것이 정확히 지금 고치는 결함이기 때문이다.
   */
  bumpThreadCounts(channelId: string, messageId: string, delta: 1 | -1, countsAsReply: boolean): void;
  /**
   * 실시간으로 온 답글이 누구에게 묻는지를 뿌리의 수신자 칸에 더한다. 상태(`thread.status`)는 실시간인데 수신자 칸은
   * 목록을 다시 받아야 바뀌어, 내게 온 새 물음이 옛 수신자를 보고 「기다림」이 됐다. **더하기만 한다** — 같은 사람에게 온
   * 다른 물음이 남았는지 여기서는 모르고, 잘못 빼면 내 차례를 숨긴다. 답한 뒤의 값은 목록을 다시 받을 때 맞는다.
   */
  noteThreadAsk(channelId: string, rootId: string, reply: Pick<MessageRow, 'meta'>): void;
  applyReaction(channelId: string, messageId: string, emoji: string, accountId: string, on: boolean): void;
  /** Checklist 체크 하나(`message.ui_state` 이벤트·`ui-check` 응답). 이벤트에 채널이 없어 모든 채널에서 그 글을 찾는다. */
  applyUiCheck(ev: UiCheckEvent): void;
  /** 스레드 상태 리액션(D안, `thread.status` 이벤트)을 루트에 갈아 끼운다. `null` 이면 뗀다. */
  applyThreadStatus(channelId: string, rootId: string, statusReaction: ThreadStatusReaction | null): void;
  /** `thread.plan.changed`(P1) — 루트 행의 칩 값만 바꾼다(architect D-b). 패널 판은 rev 를 보고 따로 다시 받는다. */
  applyThreadPlanProgress(channelId: string, rootId: string, planProgress: ThreadPlanProgress | null): void;
  /** `thread.title.changed`(마이그 250)·고치기 응답 — 루트 행의 제목 칸을 갈아 끼운다. `null` 은 「제목 없음」. */
  applyThreadTitle(channelId: string, rootId: string, threadTitle: ThreadTitle | null): void;
  removeMessage(channelId: string, messageId: string): void;
  /**
   * **페이지가 말한 범위에서 그 페이지에 없는 줄을 뺀다** — 끊긴 사이 지워진 줄이다(삭제 이벤트는 끊긴 소켓과
   * 함께 지나갔다). `keep` 은 그 페이지에 실린 id, `scope` 는 그 페이지가 「이 안의 줄은 이것이 전부」라고
   * 말한 범위다(seq `[lo, hi]`, `threadRootId` 가 있으면 그 스레드의 답글만). 페이지를 보낸 뒤(`asOf`) 실시간으로
   * 닿은 줄은 빼지 않는다 — 그 페이지는 그 줄을 모른다. 뺀 줄을 돌려준다(부른 쪽이 답글 수·열린 스레드를 맞춘다).
   */
  pruneMissing(
    channelId: string, keep: ReadonlySet<string>,
    scope: { lo: number; hi: number; threadRootId?: string }, asOf: number,
  ): MessageRow[];
  /**
   * 사람이 고른 상태를 반영한다(#186). `online` 은 **건드리지 않는다** — 연결 여부는
   * presence 이벤트만이 정한다. 둘을 한 자리에서 갱신하면 상태 변경이 연결 표시를
   * 흔들어, 소켓이 멀쩡한 사람이 잠깐 회색으로 보인다.
   */
  applyStatus(accountId: string, status: AccountStatus, statusText: string | null): void;
  /** 그 계정의 프로필 사진 첨부 id 를 갈아 끼운다. null 은 지우기다(#159). */
  applyAvatar(accountId: string, avatarAttachmentId: string | null): void;
  /** 그 계정의 handle 을 바꾼다(#271). */
  applyHandle(accountId: string, handle: string): void;
  reset(): void;
  /** 첨부 하나를 고친다(없으면 만든다). `null` 이면 지운다. 지워진 것을 고치려 들면 무시한다. */
  patchUpload(localId: string, patch: Partial<PendingUpload> | PendingUpload | null): void;
  clearDrafts(): void;
  setDraft(scopeKey: string, draft: string): void;
  /** 기동 시 보관소에서 초안을 읽어 온다. */
  hydrateDrafts(): void;
  /** 그 자리의 멘션 고정을 갈아 끼운다. 빈 배열이면 키를 지운다. */
  setStickyMentions(scopeKey: string, handles: string[]): void;
  /** 로그아웃 시 보관된 고정까지 비운다(`clearDrafts` 와 같은 이유). */
  clearStickyMentions(): void;
  /** 기동 시 보관소에서 고정을 읽어 온다. */
  hydrateStickyMentions(): void;
  /** 새 채널·스레드를 열 때 이력에 추가한다. 뒤로/앞로 이동에서는 부른다. */
  pushHistory(entry: HistoryEntry): void;
  /** 이력에서 뒤로 간다. 이미 첫 항목이면 아무 일도 하지 않는다. */
  goBack(): HistoryEntry | null;
  /** 이력에서 앞으로 간다. 이미 마지막 항목이면 아무 일도 하지 않는다. */
  goForward(): HistoryEntry | null;
  /** 현재 위치에서 미래 이력을 모두 잘라낸다(새 항목 추가 시). */
  truncateForward(): void;
}

/**
 * 팀 목록을 못 받았을 때(`teams === null`) 후보를 만드는 자리가 자기 사실로 쓰는 빈 목록.
 *
 * **모듈 상수인 것이 요점이다.** 읽는 자리에서 `?? []` 를 적으면 렌더마다 새 배열이 나고,
 * 그것을 의존에 둔 `useMemo`(`Composer`·`MessageBody` 의 후보 목록)가 매 렌더 다시 돈다.
 */
export const NO_TEAMS: AgentTeamRow[] = [];

const initial = {
  me: null, accounts: {}, groups: [], teams: null, channels: [], dms: [], dmsAsOf: 0, activeChannelId: null, threadRootId: null,
  messages: {}, typing: {}, hasMore: {}, firstPageLoading: {}, backfilling: {}, olderFailed: {}, unread: [], reads: {}, dividerSeq: {},
  online: [], terminalTarget: null, channelSheetId: null, myTurnOpen: false, proposalsOpen: false, artifactPreview: null, artifactPreviewFrom: null, artifactPreviewExpandSeq: 0, channelSheetTab: null, leases: [], connected: false, link: 'online' as AppState['link'], offlineSince: null, threadFetch: null as AppState['threadFetch'], serverVersion: null, workspaceIconUrl: null,
  projectionStatus: null, projectionStatusError: null,
  channelPrefs: {}, channelSections: null, pins: {}, channelDocs: {}, channelMembers: {}, channelAutoMentions: {}, threadAgentModels: {}, threadPlans: {}, threadPlanDenied: {}, planAsks: {}, planFocus: null, drafts: {}, stickyMentions: {}, uploads: {},
  history: [], historyIndex: -1, notices: [], attachmentSaving: {}, saveToast: null, gates: [], openedGates: [], notifiedGaps: {}, projectionBannerDismissed: null, serverCompatBannerDismissed: null, operatorStartupIssue: null, operatorStartupBannerDismissed: null,
  ownSendIds: {}, sendsInFlight: {},
  highlightedMessageId: null, highlightIn: null, channelRevealSeq: 0, threadOpenSeq: 0, channelFolded: false, sideCovered: false,
  runnerStates: {}, daemonRunners: {}, appVersion: null, savedIds: [], savedCount: 0, savedChange: null, goneMessageIds: [] as string[], savedEdit: null,
  linkPreviewReadyAt: {}, skillsRevision: 0, operatorsRevision: 0, usageRevision: 0,
};

/**
 * **실시간 행이 스레드 재료를 null 로 덮지 않게 한다**(0.3.107 채널 줄 배지 누락의 원인).
 *
 * 서버는 판정 재료(`openAsk*`·`*failureCount`·`last*`·`replyCount` …)를 목록 응답에만 싣고,
 * `message.created`·`message.updated` 로 오는 단건 행에서는 전부 `null` 이다(`COLS`). 그 행으로
 * 기존 행을 통째로 바꾸면, ask 에 답하거나 루트를 고친 순간 `threadStateFromFacts` 가 `null` 을
 * 받아 배지가 사라졌다. 재료가 비어 온 루트 행은 **알던 재료를 유지**한다 — 모르는 것으로
 * 아는 것을 지우지 않는다. 상태 리액션(`statusReaction`)은 키가 없을 때(옛 서버)만 유지한다.
 */
export function keepThreadFacts(prev: MessageRow | undefined, next: MessageRow): MessageRow {
  if (!prev || next.threadRootId !== null) return next;
  let out = next;
  if (next.openAskHumanCount === null && prev.openAskHumanCount !== null) {
    out = {
      ...out,
      replyCount: prev.replyCount, activityCount: prev.activityCount, lastReplyAt: prev.lastReplyAt,
      participantIds: prev.participantIds, openAskHumanCount: prev.openAskHumanCount,
      openAskAccountIds: prev.openAskAccountIds, openAskLinks: prev.openAskLinks,
      openGateAccountIds: prev.openGateAccountIds,
      failureCount: prev.failureCount, unresolvedFailureCount: prev.unresolvedFailureCount,
      credentialFailureCount: prev.credentialFailureCount,
      lastKind: prev.lastKind, lastAuthorId: prev.lastAuthorId,
    };
  }
  if (next.statusReaction === undefined && prev.statusReaction !== undefined) {
    out = { ...out, statusReaction: prev.statusReaction };
  }
  // 계획판 진행률(P5, architect D-a): 키가 없는 갱신(단건 행·옛 서버)은 「모른다」라 앞 값을 지킨다. `null` 은 「계획 없음」이라 지운다.
  if (next.planProgress === undefined && prev.planProgress !== undefined) {
    out = { ...out, planProgress: prev.planProgress };
  }
  // 스레드 제목(마이그 250): 키 없는 갱신은 「모른다」 — 앞 값을 지킨다. 서버는 제목 있는 루트에만 키를 싣는다.
  if (next.threadTitle === undefined && prev.threadTitle !== undefined) {
    out = { ...out, threadTitle: prev.threadTitle };
  }
  // 작업 기록의 처음·끝 시각: 채널 목록 응답에만 실린다. 웹소켓·단건 행에는 키가 없으니 앞 값을 지킨다.
  if (next.workLog === undefined && prev.workLog !== undefined) {
    out = { ...out, workLog: prev.workLog };
  }
  return out;
}

/**
 * 커뮤니티 하나의 세계를 담는 스토어를 만든다(#166).
 *
 * 예전에는 이 자리에 모듈 최상위 싱글턴 `useAppStore` 가 있었고, 그 하나가 곧 "그 서버"
 * 였다. 커뮤니티가 N 개가 되면 그 전제가 깨지므로 **팩토리**로 바꾼다. `AppState`·
 * `initial`·`reset()` 의 모양은 하나도 건드리지 않았다 — 이 이슈가 바꾸는 것은 상태의
 * 모양이 아니라 그것이 **몇 벌 존재하는가**다.
 *
 * 활성 커뮤니티의 것을 읽는 자리는 `state/communities.ts` 의 `useActiveStore` 다.
 */
export function createAppStore() {
  /*
    행마다 마지막 실시간 갱신 차례(`upsertMessages` 의 `asOf`). 화면이 그리는 값이 아니라서 상태에 두지 않는다 —
    두면 쓸 때마다 구독자가 다시 돈다. 커뮤니티마다 스토어가 따로라 이것도 따로다.
  */
  let liveSeq = 0;
  const liveTouched = new Map<string, number>();
  const touch = (id: string) => { liveTouched.set(id, ++liveSeq); };
  const liveBody = new Map<string, number>();
  return create<AppState>((set, get) => ({
    ...initial,
    set: (partial) => {
      const target = partial.terminalTarget;
      if (target) {
        const gates = get().gates.filter((g) => !(g.agentAccountId === target.agentAccountId
          && g.channelId === target.channelId && g.threadRootId === target.threadRootId));
        if (gates.length !== get().gates.length) {
          const opened = get().gates.filter((g) => !gates.includes(g));
          const openedGates = [...get().openedGates.filter((g) => !opened.some((o) => o.sessionId === g.sessionId)), ...opened];
          set({ ...partial, gates, openedGates });
          return;
        }
      }
      set(partial);
    },
    pushNotice: (text) => {
      const cur = get().notices;
      if (cur.some((n) => n.text === text)) return;
      set({ notices: [...cur, { id: nextNoticeId++, text }].slice(-MAX_NOTICES) });
    },
    dismissNotice: (id) => set({ notices: get().notices.filter((n) => n.id !== id) }),
    raiseGate: (gate) => set({
      gates: [...get().gates.filter((g) => g.sessionId !== gate.sessionId), { ...gate, dismissed: false }],
    }),
    clearGate: (sessionId) => set({
      gates: get().gates.filter((g) => g.sessionId !== sessionId),
      openedGates: get().openedGates.filter((g) => g.sessionId !== sessionId),
    }),
    dismissGate: (sessionId) => set({
      gates: get().gates.map((g) => (g.sessionId === sessionId ? { ...g, dismissed: true } : g)),
    }),
    liveMark: () => liveSeq,
    liveBodyAt: (id) => liveBody.get(id) ?? 0,
    upsertMessages: (channelId, rows, asOf) => {
      const byId = new Map((get().messages[channelId] ?? []).map((m) => [m.id, m]));
      for (const r of rows) {
        if (asOf === undefined) { touch(r.id); liveBody.set(r.id, liveSeq); }
        // 페이지를 보낸 뒤에 실시간으로 바뀐(또는 지워진) 행은 그 페이지로 덮지 않는다 — 그 뒤의 변화는 이벤트로
        // 온다. 실시간 행에 비어 오는 스레드 재료(`keepThreadFacts`)만 페이지 것으로 채운다.
        else if ((liveTouched.get(r.id) ?? 0) > asOf) {
          const cur = byId.get(r.id);
          if (cur) byId.set(r.id, keepThreadFacts(r, cur));
          continue;
        }
        byId.set(r.id, keepThreadFacts(byId.get(r.id), r));
      }
      const merged = [...byId.values()].sort((a, b) => a.seq - b.seq);
      set({ messages: { ...get().messages, [channelId]: merged } });
    },
    noteThreadAsk: (channelId, rootId, reply) => {
      const rows = get().messages[channelId];
      const root = rows?.find((m) => m.id === rootId);
      // 칸을 모르는 뿌리(옛 서버)는 모르는 채로 둔다.
      if (!rows || !root || root.openAskHumanCount === null || root.openAskAccountIds === null) return;
      const add = (ids: string[], id: string) => (ids.includes(id) ? ids : [...ids, id]);
      let next = root;
      const ask = readAskMeta(reply.meta);
      if (ask && isAskOpen(ask)) {
        next = ask.to.kind === 'human'
          ? { ...next, openAskHumanCount: Math.max(1, root.openAskHumanCount) }
          : { ...next, openAskAccountIds: add(root.openAskAccountIds, ask.to.accountId) };
      }
      const failure = readFailureMeta(reply.meta);
      if ((failure?.code === 'account_gate' || failure?.code === 'folder_trust') && failure.awaitingAccountId) {
        next = { ...next, openGateAccountIds: add(root.openGateAccountIds ?? [], failure.awaitingAccountId) };
      }
      if (next === root) return;
      set({ messages: { ...get().messages, [channelId]: rows.map((m) => (m === root ? next : m)) } });
    },
    bumpThreadCounts: (channelId, messageId, delta, countsAsReply) => {
      const rows = get().messages[channelId];
      if (!rows) return;
      const parent = rows.find((m) => m.id === messageId);
      if (!parent) return;
      // 0 아래로 내려가지 않는다 — 삭제 이벤트가 두 번 오거나(재연결 뒤 재생) 서버가 이미
      // 뺀 수를 받아 둔 뒤 오면 음수가 되고, `hasReplies`/`hasActivity` 가 뒤집힌다.
      const clamp = (n: number | null): number => Math.max(0, (n ?? 0) + delta);
      const next = rows.map((m) => (m.id === messageId
        ? {
          ...m,
          replyCount: countsAsReply ? clamp(m.replyCount) : (m.replyCount ?? 0),
          activityCount: clamp(m.activityCount),
        }
        : m));
      set({ messages: { ...get().messages, [channelId]: next } });
    },
    /**
     * 리액션 델타를 적용한다. 같은 사람이 두 번 들어오지 않게 하는 것이 핵심이다 — 내가 누른
     * 것은 로컬 갱신과 소켓 이벤트로 두 번 도착하고, 두 번 세면 1 이 2 로 보인다.
     */
    applyThreadPlanProgress: (channelId, rootId, planProgress) => {
      const rows = get().messages[channelId];
      if (!rows || !rows.some((m) => m.id === rootId)) return;
      touch(rootId);
      // 실시간 이벤트가 손볼 곳 수(`undisposed`)를 실으면 그 값을 그대로 쓴다. 없으면(옛 서버·판정 꺼짐) **같은 판**(rev)이면 앞 값의 수를 지킨다. 판이 바뀌었으면 모르는 채로 둔다(다음 목록 읽기가 채운다).
      const keepUndisposed = (prev: ThreadPlanProgress | null | undefined): ThreadPlanProgress | null =>
        planProgress && planProgress.undisposed === undefined && prev?.undisposed !== undefined && prev.rev === planProgress.rev
          ? { ...planProgress, undisposed: prev.undisposed }
          : planProgress;
      const next = rows.map((m) => (m.id === rootId ? { ...m, planProgress: keepUndisposed(m.planProgress) } : m));
      set({ messages: { ...get().messages, [channelId]: next } });
    },
    applyThreadTitle: (channelId, rootId, threadTitle) => {
      const rows = get().messages[channelId];
      if (!rows || !rows.some((m) => m.id === rootId)) return;
      touch(rootId);
      const next = rows.map((m) => (m.id === rootId ? { ...m, threadTitle } : m));
      set({ messages: { ...get().messages, [channelId]: next } });
    },
    applyThreadStatus: (channelId, rootId, statusReaction) => {
      const rows = get().messages[channelId];
      if (!rows || !rows.some((m) => m.id === rootId)) return;
      touch(rootId);
      const next = rows.map((m) => (m.id === rootId ? { ...m, statusReaction } : m));
      set({ messages: { ...get().messages, [channelId]: next } });
    },
    applyReaction: (channelId, messageId, emoji, accountId, on) => {
      const rows = get().messages[channelId];
      if (!rows) return;
      touch(messageId);
      const next = rows.map((m) => {
        if (m.id !== messageId) return m;
        const others = m.reactions.filter((r) => r.emoji !== emoji);
        const hit = m.reactions.find((r) => r.emoji === emoji);
        const ids = (hit?.accountIds ?? []).filter((id) => id !== accountId);
        if (on) ids.push(accountId);
        // 아무도 남지 않으면 칩을 지운다 — 0 이 적힌 칩은 UI 의 거짓말이다.
        if (!ids.length) return { ...m, reactions: others };
        // 이모지의 원래 자리를 지킨다. 뒤로 밀면 누를 때마다 칩이 춤춘다.
        return {
          ...m,
          reactions: m.reactions.map((r) => (r.emoji === emoji ? { emoji, accountIds: ids } : r))
            .concat(hit ? [] : [{ emoji, accountIds: ids }]),
        };
      });
      set({ messages: { ...get().messages, [channelId]: next } });
    },
    applyUiCheck: (ev) => {
      const all = get().messages;
      for (const [channelId, rows] of Object.entries(all)) {
        const i = rows.findIndex((m) => m.id === ev.messageId);
        if (i < 0) continue;
        const next = withUiCheck(rows[i]!, ev);
        if (next === rows[i]) return;
        touch(ev.messageId);
        const copy = rows.slice();
        copy[i] = next;
        set({ messages: { ...all, [channelId]: copy } });
        return;
      }
    },
    removeMessage: (channelId, messageId) => {
      // 지운 줄도 차례를 올린다 — 지우기 전에 보낸 페이지가 늦게 와서 그 줄을 되살리지 않게.
      touch(messageId);
      const rows = get().messages[channelId];
      if (!rows) return;
      set({ messages: { ...get().messages, [channelId]: rows.filter((m) => m.id !== messageId) } });
    },
    pruneMissing: (channelId, keep, scope, asOf) => {
      const rows = get().messages[channelId];
      if (!rows) return [];
      const gone = rows.filter((m) => !keep.has(m.id)
        && m.seq >= scope.lo && m.seq <= scope.hi
        && (scope.threadRootId === undefined || m.threadRootId === scope.threadRootId)
        && (liveTouched.get(m.id) ?? 0) <= asOf);
      if (!gone.length) return gone;
      const ids = new Set(gone.map((m) => m.id));
      // 지운 줄도 차례를 올린다 — 더 먼저 보낸 페이지가 늦게 와서 되살리지 않게(`removeMessage` 와 같다).
      for (const id of ids) touch(id);
      set({ messages: { ...get().messages, [channelId]: rows.filter((m) => !ids.has(m.id)) } });
      return gone;
    },
    applyStatus: (accountId, status, statusText) => {
      const cur = get().accounts[accountId];
      // 처음 보는 계정이면 디렉터리에 없다는 뜻이다. 여기서 껍데기를 만들면 handle 없는
      // 계정이 멘션 후보·작성자 표에 섞인다 — 계정을 다시 받아오는 것은 컨트롤러의 몫이다.
      if (!cur) return;
      const patched = { ...cur, status, statusText };
      const me = get().me;
      // `me` 는 accounts 와 **별도 객체**다. 한쪽만 고치면 내가 정한 상태가 남의 화면에는
      // 보이는데 내 사이드바에는 안 보이는(또는 그 반대인) 갈라짐이 생긴다.
      set({
        accounts: { ...get().accounts, [accountId]: patched },
        ...(me?.id === accountId ? { me: { ...me, status, statusText } } : {}),
      });
    },
    /**
     * 프로필 사진이 바뀌었다(#159). `applyStatus` 와 같은 이유로 `me` 도 함께 고친다 —
     * 한쪽만 고치면 내가 방금 올린 사진이 남의 화면에는 보이는데 내 화면에는 안 보인다.
     */
    applyAvatar: (accountId, avatarAttachmentId) => {
      const cur = get().accounts[accountId];
      const me = get().me;
      // 디렉터리에 없는 계정에 껍데기를 만들지 않는다 — `applyStatus` 와 같은 판단이다.
      if (!cur && me?.id !== accountId) return;
      set({
        ...(cur ? { accounts: { ...get().accounts, [accountId]: { ...cur, avatarAttachmentId } } } : {}),
        ...(me?.id === accountId ? { me: { ...me, avatarAttachmentId } } : {}),
      });
    },
    /**
     * handle 이 바뀌었다(#271). `applyStatus` 와 같은 이유로 `me` 도 함께 고친다 —
     * 한쪽만 고치면 내가 방금 바꾼 이름이 남의 화면에는 보이는데 내 화면에는 안 된다.
     */
    applyHandle: (accountId, handle) => {
      const cur = get().accounts[accountId];
      const me = get().me;
      if (!cur && me?.id !== accountId) return;
      set({
        ...(cur ? { accounts: { ...get().accounts, [accountId]: { ...cur, handle } } } : {}),
        ...(me?.id === accountId ? { me: { ...me, handle } } : {}),
      });
    },
    reset: () => { liveTouched.clear(); set({ ...initial }); },
    patchUpload: (localId, patch) => {
      const cur = get().uploads;
      if (patch === null) {
        if (!(localId in cur)) return;
        const next = { ...cur };
        delete next[localId];
        set({ uploads: next });
        return;
      }
      const prev = cur[localId];
      // 지운 뒤에 늦게 도착한 진행률·결과가 칩을 되살리면 안 된다 — 만들기는 온전한 값으로만.
      if (!prev && !('file' in patch && patch.file)) return;
      set({ uploads: { ...cur, [localId]: { ...(prev as PendingUpload), ...patch } } });
    },
    clearDrafts: () => { set({ drafts: {} }); draftsStorage.clear(); },
    /**
     * 스토어가 초안의 **단일 원천**이다. 영속도 여기서 한다 — 컴포저가 지역 state 와
     * 보관소를 각각 들면 진실이 둘이 되고, 실제로 초판이 그랬다(스토어 쪽은 아무도
     * 쓰지 않는 죽은 코드였고 로그아웃이 그쪽을 비우지 않았다).
     *
     * 맵이 이미 메모리에 있으므로 키 입력마다 보관소를 **읽지** 않는다. 초판은 매
     * 글자마다 load() 로 JSON 을 파싱했다 — harkroom 메시지는 길다는 것이 이 기능의
     * 전제인데 그 전제와 정면으로 어긋난다.
     */
    setDraft: (scopeKey, draft) => {
      const next = { ...get().drafts };
      if (draft) next[scopeKey] = draft;
      else delete next[scopeKey];
      set({ drafts: next });
      draftsStorage.save(next);
    },
    hydrateDrafts: () => set({ drafts: draftsStorage.load() }),
    /**
     * 초안과 **같은 규약**이다(위 `setDraft` 주석): 스토어가 단일 원천이고 영속도 여기서
     * 한다. 빈 배열에서 키를 지우는 것도 같은 이유다 — 남겨 두면 보관소가 다시는 지워지지
     * 않는 빈 항목으로 자란다.
     */
    setStickyMentions: (scopeKey, handles) => {
      const next = { ...get().stickyMentions };
      if (handles.length) next[scopeKey] = handles;
      else delete next[scopeKey];
      set({ stickyMentions: next });
      stickyMentionsStorage.save(next);
    },
    clearStickyMentions: () => { set({ stickyMentions: {} }); stickyMentionsStorage.clear(); },
    hydrateStickyMentions: () => set({ stickyMentions: stickyMentionsStorage.load() }),
    pushHistory: (entry) => {
      const { history, historyIndex } = get();
      const newHistory = history.slice(0, historyIndex + 1);
      newHistory.push(entry);
      if (newHistory.length > MAX_HISTORY_LENGTH) {
        newHistory.shift();
        set({ history: newHistory, historyIndex: newHistory.length - 1 });
      } else {
        set({ history: newHistory, historyIndex: newHistory.length - 1 });
      }
    },
    goBack: () => {
      const { history, historyIndex } = get();
      if (historyIndex <= 0) return null;
      const entry = history[historyIndex - 1];
      return entry ?? null;
    },
    goForward: () => {
      const { history, historyIndex } = get();
      if (historyIndex >= history.length - 1) return null;
      const entry = history[historyIndex + 1];
      return entry ?? null;
    },
    truncateForward: () => {
      const { history, historyIndex } = get();
      set({ history: history.slice(0, historyIndex + 1) });
    },
  }));
}

/** `createAppStore()` 가 만든 스토어 하나. 커뮤니티 엔트리가 이것을 들고 있다. */
export type AppStore = ReturnType<typeof createAppStore>;
