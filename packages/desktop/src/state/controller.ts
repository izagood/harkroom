import type { AgentBackground, AgentCleanup, BackgroundChange, CleanupSchedule, RevertResult } from '../lib/memoryCleanupSettings';
import type { DmView, AccountStatus, AvatarSourceMeta, AddTeamToChannelResult, AgentModelOptions, AgentModelPick, AgentView, ThreadAgentModelView, ThreadPlanView, AgentTeamMemberRow, AgentTeamRow, AttachmentRow, ChannelAutoMentionMode, ChannelAutoMentionRow, ChannelDoc, ChannelRow, ChannelMemberRow, ChannelPrefRow, ChannelSectionRow, HandleGroupRow, InboxEntry, InviteCreated, InviteView, InvokeScope, MessageRow, NotifyLevel, SavedMessageRow, WsServerEvent, WorkspaceSkillView } from '@harkroom/shared';
import { endSession, sessionNumber } from '../lib/sessionEnd';
import type { HoldFailure } from '../lib/askHold';
import { clearPlanOpenKeys } from '../lib/threadPlan';
import { swapAskMention, type PlanAsk } from '../lib/planRef';
import { planAskRecipient } from '@harkroom/shared';
import type { MemoryEdit, MemoryEntry, MemoryRevision, MemoryAudit, MemoryBatchResult } from '../lib/memoryList';
import { countsAsReply, countsInReplyTotal, isAccountRank, isPoolRank, notifyLevelOf, readFailureMeta } from '@harkroom/shared';
import { accountChipOf } from '../lib/accountChip';
import { ApiClient, ApiError, type AvatarSourceRef, type BundleAcceptResult, type DevicePref, type PlanStartDone, type PlanStartPreview, type PlanStartStep, type PreviewTicket, type SettingChangeQuery } from '../lib/api';
import type { AvatarSave } from '../lib/avatarCrop';
export type { BundleAcceptResult } from '../lib/api';
import { addRange, coversSeq, type SeqRange } from '../lib/seqCoverage';
import { followLocalAccess } from '../lib/localAccess';
import { connectWs, type WsDownReason, type WsHandle } from '../lib/ws';
import { sessionStore } from '../lib/session';
import { getFileSaver, type SaveTarget } from '../lib/fileSaver';
import { isSaveBusy, UNKNOWN_TOTAL_STEP, type AttachmentSaveState } from '../lib/attachmentSaveProgress';
import { markBoot } from '../lib/bootTimings';
import { forgetPlaces, lastChannelScope, lastChannelStorage, operatorAutoRegisteredStorage, recentPlacesStorage } from '../lib/prefs';
import { silentNotifier, type NotificationTarget, type Notifier } from '../lib/notify';
import { anyAppWindowFocused } from '../lib/appWindows';
import { bodyRecipients, displayBody } from '../lib/mention';
import { calledGroups, notifiedSummary, type NotifiedResult } from '../lib/notified';
import { beginSend, endSend, markOwnSend, type OwnSendMarks } from '../lib/ownSends';
import { RunnerLauncher, tauriDaemonObserver, tauriAppVersionReader, type AppVersionReader, type DaemonObserver } from '../lib/runnerLauncher';
// 만들기 흐름이 러너를 띄우기 **전에** 풀 배정을 쓴다 — 근거는 `createAgent` 안에 있다.
import { assignAgentPools } from '../lib/claudeAccounts';
import { hasOperatorLocalSurface, listLocalAgents, registerLocalOperator, setLocalAgent, setLocalAgentProviderLane } from '../lib/operatorLocal';
import { autoRegisterFirstOperator } from '../lib/autoRegisterOperator';
import { hasCapability } from '../lib/capabilities';
import type { AppState, AppStore, OperatorStartupIssue } from './appStore';
import { communityLabel, getActiveController, getActiveStore, useCommunityRegistry, type CommunityEntry } from './communities';
import { usePrefsStore } from './prefsStore';
import { detectLocale, isLocale, translator, type MessageKey, type Translate } from '../i18n';
import { errorText } from '../lib/errorText';
import { notifyElsewhereChanged } from '../lib/elsewhereRead';
import { notifyThreadTurnsChanged } from '../lib/threadTurns';
import { keepUiState, readUiCheckEvent } from '../lib/uiChecklist';
import { noteThreadRoot, notifyVisibleTurnsChanged, refreshThreadRoots } from '../lib/agentTurns';
import { clearRefPreviewsForSession, evictRefPreview, retryFailedRefPreviews } from '../lib/refPreviewCache';
import { shownHandle, type AccountName } from '../lib/accountNames';

/**
 * 오퍼레이터 기동·자동 등록이 실패했을 때 다시 해 보는 간격(ms). 첫 값은 짧게 — 앱 재시작 직후 서버의 몇 초짜리
 * 일시 오류(실측 3초)를 곧 걷어 내려고. 끝 값(5분)을 계속 쓴다 — Node 가 없는 것처럼 사람이 고쳐야 하는 실패에도
 * 잦은 요청을 쌓지 않는다.
 */
export const OPERATOR_STARTUP_RETRY_MS = [10_000, 30_000, 60_000, 300_000] as const;

/**
 * 채널을 **처음** 열 때 받아 오는 히스토리 창(행 수).
 *
 * 왜 서버 기본값(200)으로는 모자라나(소유자 보고 2026-09-10: "이전 메시지들 다 어디갔어"):
 * 이 창은 **화면에 그려지지 않는 행까지 센다.** 스레드 답글·`progress`·`wake` 가 모두 한
 * 행이므로, 에이전트가 도는 채널에서는 하루가 창을 통째로 먹는다 — 실측(#murmur, 09-10)
 * 으로 최신 200 행이 전부 그날치였고 그중 채널 최상위로 그려지는 것은 25개뿐이었다.
 * 사람 눈에는 사흘치 대화가 사라진 것으로 보인다.
 *
 * 그래서 첫 창을 서버 상한(500)까지 넓힌다. **이것만으로는 답이 아니다** — 하루가 500 행이
 * 되면 같은 일이 다시 벌어진다. 진짜 해법은 목록 맨 위에 닿으면 다음 페이지를 스스로
 * 받아 오는 것이고(`ChannelPane` 의 `maybeLoadOlder`), 이 값은 "첫 화면에서 며칠은 보인다"를
 * 맡는다. 증분 조회(`since > 0`)에는 붙이지 않는다 — 그쪽은 새로 생긴 것만 받는 길이다.
 */
export const INITIAL_HISTORY_LIMIT = 500;

/**
 * 첫 창 가운데 **먼저** 받는 행 수(2026-10-06, 소유자: "보이는 채팅은 몇 개 안 되는데 왜 500개나 받아?").
 *
 * 500 은 "첫 화면에서 며칠은 보인다"를 위한 값이지 첫 화면을 그리는 데 드는 값이 아니다. 그래서
 * 첫 화면은 이만큼만 받아 바로 그리고, 나머지(`INITIAL_HISTORY_LIMIT` 까지)는 뒤에서 이어 받는다
 * (`startBackfill`). 숨은 행(답글·progress)이 섞여 최상위가 몇 줄 안 될 수 있지만, 뒤채움이 곧
 * 위를 채운다 — 읽던 자리는 `ChannelPane` 의 앵커 복원이 지킨다.
 */
export const FIRST_PAGE_LIMIT = 50;

/**
 * 본문 줄(`feed`) 페이지 하나의 줄 수 — 첫 창 뒤채움과 「이전 메시지」가 같이 쓴다(2026-11-26).
 *
 * 피드 페이지는 줄마다 스레드 집계를 붙여 오므로 비용이 줄 수에 비례한다. 답글이 몰린 채널에서 450 줄을 한 번에
 * 물으면 서버 캐시가 차가울 때 읽기 시한(`api.ts` READ_TIMEOUT_MS)을 넘겼다. 100 줄이면 첫 화면을 채우고도 남고,
 * 그 위는 사람이 올릴 때 `loadOlder` 가 같은 크기로 이어 받는다.
 */
export const FEED_PAGE_LIMIT = 100;

/**
 * 본문 줄 **첫** 페이지를 물을 때의 `before` — 어떤 seq 보다도 크다(서버는 `before` 에 상한을 두지 않는다).
 *
 * 첫 페이지를 최신 행(`since=0`)으로만 받으면 답글이 몰린 채널에서 최신 50 행이 **전부 답글**일 수 있다(2026-11-26
 * 실측: 최상위 0개). 그러면 본문은 뒤채움이 올 때까지 비고, 뒤채움이 시한에 걸리면 끝내 빈 화면이 남았다. 그래서 첫
 * 페이지는 본문 줄 기준(`feed`)으로 받고, 최신 행 페이지는 같이 띄워 합친다(`requestFirstPage`).
 */
export const FEED_HEAD_BEFORE = Number.MAX_SAFE_INTEGER;

/**
 * `openThread` 의 선택 인자들. **자리 인자였다가 묶었다** — `channelId` 를 더하면 넷이 되고,
 * 넷째 자리에 채널이 오는 호출은 읽는 사람이 무엇을 주는지 셀 수 없다. 이름으로 주면
 * `{ channelId }` 하나만 주는 흔한 경우가 짧아진다.
 */
/**
 * 메시지 페이지. `asOf` 는 그 조회를 **보내기 직전**의 실시간 갱신 차례다(`appStore.liveMark`) — 넣을 때
 * `upsertMessages` 에 같이 주면, 보낸 뒤에 실시간으로 바뀐 행을 늦게 온 페이지가 옛것으로 덮지 않는다.
 */
export type MessagePage = { messages: MessageRow[]; hasMore: boolean; asOf?: number };

export interface OpenThreadOpts {
  /** 그 뿌리가 사는 채널. 활성 채널과 다르면 **먼저 옮긴다**. 없으면 활성 채널이다. */
  channelId?: string;
  /** 그 답글 자리에 세운다(#624 요구 3). 강조를 수단으로 쓴다. */
  focusMessageId?: string;
  /** 그 답글이 보이는 창을 달라는 것(⌘F 의 스레드 스코프). */
  aroundSeq?: number;
  /**
   * 이미 띄워 둔 스레드 조회. `openMessage` 가 채널 열기와 **동시에** 보낸 것을 넘긴다 —
   * 주지 않으면 지금까지처럼 여기서 묻는다(채널을 옮긴 **뒤에**).
   */
  prefetched?: Promise<MessagePage>;
}

/** 같은 계정의 관문 알림을 다시 울리기까지의 간격(`announceAccountGate`). */
export const GATE_NOTIFY_WINDOW_MS = 30 * 60 * 1000;
/** 한 에이전트가 `GATE_NOTIFY_WINDOW_MS` 안에 울릴 수 있는 관문 알림 수(security #1053 권고). */
export const GATE_NOTIFY_PER_AGENT = 3;

/**
 * `inbox.updated` → `/inbox/unread`, `lease.changed` → `/leases` 다시 읽기의 꼬리 디바운스.
 * 멘션·리스 변경은 몰려서 온다(에이전트 여럿이 한꺼번에 답하거나 리스를 줄줄이 잡는다). 신호마다
 * 목록 전체를 다시 받으면 같은 응답을 연달아 받는다 — 이 창 안에 온 신호는 **마지막 신호 뒤**
 * 한 번의 조회로 접는다. 꼬리라서 마지막 신호는 반드시 조회로 이어진다.
 */
export const EVENT_REFETCH_DEBOUNCE_MS = 400;

/** 만들기의 API 키 연결 단계 결과(n19). 화면이 ✓/✕/– 상자로 그린다. `reason` 은 사람 말로 접은 오류다(값·경로 없음). */
export interface CreateLaneResult {
  saved: 'ok' | 'fail' | 'skip';
  given: 'ok' | 'fail' | 'skip';
  running: 'ok' | 'fail' | 'skip';
  reason: string | null;
}

/** 소켓이 열릴 때 DM 목록을 못 받았으면 이만큼 뒤에 한 번 더 받는다. */
const DMS_RETRY_MS = 5_000;

export class Controller {

  /**
   * 이 컨트롤러가 쓰는 번역기. **부를 때마다 언어를 다시 읽는다** — `translator(locale)` 을
   * 한 번 만들어 두면 그 함수가 **컨트롤러 수명 동안 그 언어로 굳고**, 사람이 설정에서
   * 언어를 바꿔도 여기서 나온 말만 옛 언어로 남는다(컨트롤러는 앱이 사는 동안 다시 안
   * 만들어진다).
   *
   * 저장값이 `'system'` 이거나 우리가 모르는 언어면 브라우저에게 묻는다 — `useT` 가
   * 화면에서 하는 판단과 **같은 규약**이어야 한국어 화면에 영어가 섞이지 않는다
   * (`useT.ts::useLocale` 주석).
   */
  private t(): Translate {
    const pref = usePrefsStore.getState().locale;
    return translator(isLocale(pref) ? pref : detectLocale());
  }
  private ws: WsHandle | null = null;
  private unfollowDirectRoute: (() => void) | null = null;
  private unreadFetchSeq = 0;
  /** 저장 토스트의 표(`saveToast.id`). 같은 파일을 다시 저장해도 타이머가 다시 돈다. */
  private saveToastSeq = 0;
  /** 받는 중인 첨부 저장의 멈춤 손잡이(첨부 id → AbortController). [✕]가 이것으로 멈춘다. */
  private saveAborts = new Map<string, AbortController>();
  /** `EVENT_REFETCH_DEBOUNCE_MS` 의 예약들. `stop()` 이 걷는다. */
  private unreadRefetchTimer: ReturnType<typeof setTimeout> | null = null;
  private leasesRefetchTimer: ReturnType<typeof setTimeout> | null = null;
  /** 히스토리를 이미 통째로 받은 채널. 이 집합에 없으면 openChannel이 증분이 아니라 전체를 받는다. */
  private loadedChannels = new Set<string>();
  /**
   * 마지막 채널을 기억하는 열쇠(`lastChannelScope` — 서버 주소 + 계정 id). 세우는 쪽은
   * 커뮤니티 기동(`startCommunitySession`·`restoreCommunitySession`)이고, `null` 이면
   * 기억도 복원도 하지 않는다(시험·옛 단일 세션).
   */
  lastChannelScope: string | null = null;
  /**
   * 이 컨트롤러가 붙은 계정 id. 세우는 쪽은 `lastChannelScope` 와 같다. 세션을 잃었을 때 `me` 가 아직
   * 없으면(기동 묶음 전) 이 값으로 **그 커뮤니티만** 보관본에서 뺀다 — 둘 다 없으면 보관본을 건드리지 않는다.
   */
  accountId: string | null = null;
  /**
   * `start()` 가 기동 묶음과 **병렬로** 미리 받은 첫 페이지(콜드 스타트 A안). 그 채널을 처음
   * 여는 `openChannel` 이 새로 묻지 않고 이것에 합류한다 — 응답 전에 눌러도 요청은 하나다.
   * 실패는 `null` 로 접어 두고, 그때는 평소대로 다시 묻는다.
   */
  /** 소켓이 열릴 때(`reconcile`) 첫 페이지를 기다리던 채널. 첫 페이지를 넣은 뒤 증분을 한 번 받는다. */
  private reconcileAfterFirstPage = new Set<string>();
  /** `refreshDms` 가 보낸 차례와 마지막으로 반영한 차례. */
  private dmsSent = 0;
  private dmsLanded = 0;
  /** 채널에도 DM 에도 없는 대화의 글을 받고 목록을 다시 물은 id — 답에 또 없어도 글마다 되묻지 않는다. */
  private strangerAsked = new Set<string>();
  private dmsRetryTimer: ReturnType<typeof setTimeout> | null = null;
  private prefetchedPages = new Map<string, Promise<MessagePage | null>>();
  /**
   * 채널마다 **받아 온 seq 구간**(`lib/seqCoverage`). `loadedChannels` 가 "한 번이라도 열었는가"라면
   * 이것은 "어느 자리의 이웃이 실려 있는가"다 — 점프가 창을 받을지는 이것으로 정한다(`openMessage`).
   */
  private coverage = new Map<string, SeqRange[]>();

  /** 받아 온 페이지가 말한 구간을 적는다. */
  private addCoverage(channelId: string, lo: number, hi: number): void {
    this.coverage.set(channelId, addRange(this.coverage.get(channelId) ?? [], { lo, hi }));
  }

  /**
   * 「이전 메시지」를 어디 아래부터 물을지 — **최신 쪽에서 끊김 없이 이어 받은 구간의 아래 끝**이다.
   * 스토어의 가장 작은 seq 를 쓰면 안 된다: 스레드를 열 때 함께 실려 온 옛 뿌리(`seqCoverage` 머리 주석)가
   * 목록에 홀로 서 있으면 그 아래만 묻게 되고, 최신 구간과 그 뿌리 사이의 틈은 끝내 묻지 않는다.
   * 최신 구간이 없으면(아직 첫 페이지 전·점프 창만 있음) 받아 둔 구간 가운데 가장 위의 것을 쓰고,
   * 구간을 하나도 적지 않았으면 예전처럼 스토어의 가장 작은 seq 로 물러난다.
   */
  private olderFloor(channelId: string): number | null {
    const ranges = this.coverage.get(channelId) ?? [];
    const top = ranges.length ? ranges[ranges.length - 1]! : null;
    if (top) return top.lo;
    const rows = this.store.getState().messages[channelId] ?? [];
    return rows.length ? Math.min(...rows.map((m) => m.seq)) : null;
  }

  /** 이전 메시지 받기가 실패했는지 화면에 적는다(`olderFailed`) — 「다시 시도」 줄이 이것을 읽는다. */
  private setOlderFailed(channelId: string, on: boolean): void {
    this.setChannelFlag('olderFailed', channelId, on);
  }

  /** 그 seq 의 이웃을 받아 온 적이 있는가 — 스토어에 그 줄이 있다는 것과 다르다. */
  private covers(channelId: string, seq: number): boolean {
    return coversSeq(this.coverage.get(channelId) ?? [], seq);
  }

  /**
   * 메시지 페이지를 묻는다 — 보내기 **직전**의 실시간 갱신 차례를 `asOf` 로 붙여 돌려준다. 페이지를 넣는 자리는
   * 모두 `upsertMessages(…, page.asOf)` 로 넣는다. 미리 띄워 두었다 나중에 넣는 조회(점프·첫 페이지)일수록
   * 그 사이 소켓·내 동작으로 바뀐 행이 많다 — `asOf` 가 그 행들을 지킨다.
   */
  private messagesPage(channelId: string, opts?: Parameters<ApiClient['messages']>[1]): Promise<MessagePage> {
    const asOf = this.store.getState().liveMark();
    return this.api.messages(channelId, opts).then((page) => ({ ...page, asOf }));
  }

  /** 증분 한 페이지의 상한 — 서버 기본(200)과 같은 값을 **명시해** 보내야 "꽉 찬 페이지"를 셀 수 있다. */
  private static readonly SINCE_PAGE_LIMIT = 200;

  /**
   * **`since` 뒤의 새 글을 끝까지 받는다**(2026-10-06, 재연결 틈). 서버의 증분 조회는 `order by seq
   * limit 200` 이라 끊긴 사이에 그보다 많이 쌓였으면 한 번으로는 뒤가 잘린다 — 그 뒤 소켓으로 오는
   * 새 글이 그 위에 쌓이면 사이에 **아무도 모르는 틈**이 남고, 열린 구간(`[lo, ∞)`)이 그 틈을 받았다고
   * 거짓말한다(그 자리로 점프하면 창도 안 받고 세울 줄도 없다). 꽉 찬 페이지가 오면 그 끝에서 다시
   * 묻는다. 끝없이 돌지 않게 상한을 두고, 거기서도 꽉 찼으면 열린 구간을 **받은 데까지로 닫는다** —
   * 그 뒤는 모르는 자리라 점프가 창을 받게 된다. 채널 열기(증분)·뒤로 가기·재연결이 **같은 함수**를
   * 쓴다 — 셋 중 하나만 고치면 다른 길로 같은 틈이 다시 난다.
   */
  private async pullSince(channelId: string, since: number): Promise<void> {
    let cursor = since;
    for (let pages = 0; pages < 10; pages++) {
      const page = await this.messagesPage(channelId, { since: cursor, limit: Controller.SINCE_PAGE_LIMIT });
      this.store.getState().upsertMessages(channelId, page.messages, page.asOf);
      if (page.messages.length < Controller.SINCE_PAGE_LIMIT) return;
      cursor = Math.max(cursor, ...page.messages.map((m) => m.seq));
    }
    this.coverage.set(channelId, (this.coverage.get(channelId) ?? []).map((r) => (r.hi === Infinity ? { lo: r.lo, hi: cursor } : r)));
  }

  /**
   * 끊긴 사이를 지난 채널 가운데 **아직 최신 페이지를 다시 받지 않은 것**. 소켓이 다시 붙을 때(`reconcile`)
   * 보고 있지 않던 채널을 여기에 적어 두고, 그 채널을 다시 열 때 한 번 받는다(`pullSinceOpened`).
   */
  private staleSinceReconnect = new Set<string>();

  /**
   * **채널의 최신 페이지를 다시 받아 손에 든 줄을 갈아 끼운다**(재연결 뒤). 증분(`pullSince`)은 끊긴 사이의
   * **새 줄**만 준다 — 이미 받아 둔 줄에 그 사이 붙은 반응·답글 수·고침은 seq 가 그 아래라 오지 않고, 그
   * 이벤트는 끊긴 소켓과 함께 지나갔다. 열린 스레드(`refreshOpenThread`)와 같은 까닭이다.
   * 늦게 온 페이지가 그 뒤 실시간으로 바뀐 줄을 덮지 않는 것은 `asOf` 가 지킨다. `hasMore` 는 건드리지
   * 않는다 — 과거의 끝은 처음 연 때의 응답과 뒤채움이 이미 말했다.
   */
  private async refreshLatestPage(channelId: string): Promise<void> {
    const page = await this.messagesPage(channelId, { since: 0, limit: Controller.SINCE_PAGE_LIMIT });
    if (this.stopped) return;
    this.staleSinceReconnect.delete(channelId);
    // 이 페이지는 「가장 오래된 줄부터 최신까지」를 말한다(첫 페이지와 같다).
    if (page.messages.length) this.addCoverage(channelId, Math.min(...page.messages.map((m) => m.seq)), Infinity);
    const gone = this.dropGone(channelId, page, Controller.pageScope(page.messages, Controller.SINCE_PAGE_LIMIT));
    // 루트가 사라진 스레드를 열어 두지 않는다(`message.deleted` 와 같다).
    const now = this.store.getState();
    if (now.activeChannelId === channelId && gone.some((m) => m.id === now.threadRootId)) now.set({ threadRootId: null });
    this.store.getState().upsertMessages(channelId, page.messages, page.asOf);
  }

  /**
   * 「최신 N 줄」 페이지가 **이것이 전부라고 말하는 seq 범위**. 꽉 찬 페이지는 가장 오래된 줄부터, 덜 찬 페이지는
   * 처음부터다. 위 끝은 두지 않는다 — 끊긴 사이 **맨 끝 줄**이 지워졌으면 받은 가장 새 줄보다 뒤에 있다. 조회를
   * 보낸 뒤에 생긴 줄은 실시간 이벤트로 오고, 그런 줄은 `pruneMissing` 의 `asOf` 가 지킨다.
   */
  private static pageScope(rows: MessageRow[], limit: number): { lo: number; hi: number } {
    return { lo: rows.length >= limit ? Math.min(...rows.map((m) => m.seq)) : -Infinity, hi: Infinity };
  }

  /**
   * **다시 받은 페이지에 없는 줄을 손에서 뺀다**(끊긴 사이 지워진 글 — security P8). `upsertMessages` 는 받은
   * 줄을 넣기만 해서, 삭제 이벤트를 놓친 줄은 다시 받아도 화면에 남았다. 하는 일은 `message.deleted` 이벤트와
   * 같다: 줄을 빼고, 답글이면 뿌리의 수를 줄인다. 뿌리가 이 페이지에 실려 있으면 수는 건드리지 않는다 — 곧
   * 넣을 그 줄이 서버가 센 수를 들고 있다. 뺀 줄을 돌려준다 — 열린 스레드를 닫을지는 부른 쪽이 정한다.
   */
  private dropGone(
    channelId: string, page: MessagePage, scope: { lo: number; hi: number; threadRootId?: string },
  ): MessageRow[] {
    if (page.asOf === undefined) return [];
    const keep = new Set(page.messages.map((m) => m.id));
    const gone = this.store.getState().pruneMissing(channelId, keep, scope, page.asOf);
    for (const m of gone) {
      if (m.threadRootId && !keep.has(m.threadRootId)) {
        this.store.getState().bumpThreadCounts(channelId, m.threadRootId, -1, countsInReplyTotal(m));
      }
    }
    return gone;
  }

  /** 스레드 최신 페이지(뿌리 + 최신 답글 N)를 넣는다 — 그 페이지에 없는 답글·뿌리는 뺀다(`dropGone`). */
  private applyThreadLatest(channelId: string, rootId: string, page: MessagePage): void {
    const replies = page.messages.filter((m) => m.threadRootId === rootId);
    this.dropGone(channelId, page, { ...Controller.pageScope(replies, Controller.SINCE_PAGE_LIMIT), threadRootId: rootId });
    // 뿌리가 페이지에 없으면 뿌리도 지워진 것이다(답글이 남은 뿌리는 자리표시자 행으로 온다).
    if (!page.messages.some((m) => m.id === rootId)) {
      const root = (this.store.getState().messages[channelId] ?? []).find((m) => m.id === rootId);
      if (root) this.dropGone(channelId, page, { lo: root.seq, hi: root.seq });
    }
    this.store.getState().upsertMessages(channelId, page.messages, page.asOf);
  }

  /** 이미 연 채널을 다시 열 때의 증분. 끊긴 사이를 지난 채널이면 최신 페이지도 한 번 다시 받는다. */
  private async pullSinceOpened(channelId: string, since: number): Promise<void> {
    await this.pullSince(channelId, since);
    if (this.staleSinceReconnect.has(channelId)) await this.refreshLatestPage(channelId);
  }
  /** 이미 알린 inbox 항목. 같은 항목을 두 번 알리면 알림이 쓸모없어진다. */
  private announced = new Set<number>();
  /**
   * 이미 OS 알림을 보낸 메시지 id(#224). `all` 채널에서는 같은 메시지가 `message.created`
   * 와 `inbox.updated` 두 경로로 오기 때문에, 이것이 없으면 그 채널의 멘션이 두 번 울린다.
   * 두 경로가 서로의 기록을 보므로 어느 쪽이 먼저 도착해도 한 번만 울린다.
   */
  private notifiedMessages = new Set<string>();
  /**
   * 계정 관문 알림을 마지막으로 보낸 시각(계정 이름표 → ms, 2026-10-02 관문 대응 PR-4). **계정당 한 번**이다 —
   * 그 계정에 막힌 스레드가 여럿이어도(에이전트 여럿·멘션 여럿) 사람이 할 일은 그 계정 하나를 여는 것이다.
   * `GATE_NOTIFY_WINDOW_MS` 가 지나면 다시 알린다(그때도 막혀 있으면 사람이 놓친 것이다).
   */
  private gateNotifiedAt = new Map<string, number>();
  /**
   * 에이전트마다 최근 `GATE_NOTIFY_WINDOW_MS` 안에 보낸 관문 알림 시각(security #1053). 이름표(`account`)는 에이전트가
   * 정하는 값이라, 이름표를 바꿔 가며 실패 글을 올리는 에이전트는 계정 묶음을 피한다 — 그래서 에이전트당 상한을 함께 둔다.
   */
  private gateNotifiedByAgent = new Map<string, number[]>();
  private runnerLauncher: RunnerLauncher;
  /** 비동기 부트스트랩 도중 교체·해제된 컨트롤러가 뒤늦게 살아나는 것을 막는다. */
  private stopped = false;

  constructor(
    public api: ApiClient,
    private makeWs: typeof connectWs = connectWs,
    private notifier: Notifier = silentNotifier,
    /**
     * 세션이 되돌릴 수 없이 죽었을 때 호출된다(자격증명 폐기·origin 거부).
     * 컨트롤러는 화면을 모르므로 사유 문구만 위로 올리고, 무엇을 보여줄지는 App 이 정한다.
     * #164: accountId 파라미터가 추가되어 어느 커뮤니티의 세션이 죽었는지 알 수 있다.
     */
    private onSessionLost: (message: string, accountId: string) => void = () => {},
    /**
     * 이 컨트롤러가 쓰는 커뮤니티의 스토어(#166). 예전에는 모듈 최상위 싱글턴을 직접
     * 읽었다 — 그러면 보고 있지 않은 커뮤니티의 이벤트가 **활성 커뮤니티의 스토어**로
     * 들어가, A 의 메시지가 B 의 채널에 조용히 붙는다. 인스턴스를 들고 있으면 그 사고가
     * 구조적으로 불가능하다.
     *
     * 기본값이 활성 스토어인 이유는 **생성 시점에 한 번** 평가되기 때문이다 — 뒤에 활성이
     * 바뀌어도 이 컨트롤러는 자기 것을 계속 쓴다. 커뮤니티를 지목해 띄우는 자리
     * (`startCommunitySession`)는 언제나 명시적으로 넘긴다.
     */
    private store: AppStore = getActiveStore(),
    /**
     * 이 머신의 오퍼레이터에게 "무엇이 돌고 있나"를 묻는 표면(`#431` 2단계 A). 테스트가
     * 장부를 만들 수 있게 주입한다. **앱은 러너를 띄우지 않는다** —
     * 앞 판본이 여기서 받던 키체인·spawner·로그인 PATH 는 전부 오퍼레이터의 것이 됐다.
     */
    daemonObserver: DaemonObserver = tauriDaemonObserver,
    /** 이 앱 번들의 버전을 읽는 표면 — 화면의 뒤처짐 판정 기준(`AppVersionReader` 주석). */
    appVersion: AppVersionReader = tauriAppVersionReader,
  ) {
    // 러너 관측은 이 컨트롤러의 커뮤니티 오퍼레이터에 묻는다(활성 커뮤니티가 아니라 — security P6-F1).
    this.runnerLauncher = new RunnerLauncher(daemonObserver, appVersion, () => this.api?.baseUrl ?? null);
    // 앱 버전을 **스토어로 밀어 넣는다** — 화면이 컨트롤러에게 묻지 않게(`appVersion`
    // 필드 주석). 실패해도 앱은 떠야 하므로 fire-and-forget 이고, 못 얻으면 `null` 로
    // 남아 화면이 "판정할 수 없다"고 말한다.
    void this.runnerLauncher.currentAppVersion()
      .then((v) => { this.store.getState().set({ appVersion: v }); })
      .catch(() => {});
    this.runnerLauncher.setOnStateChange((states) => {
      this.store.getState().set({
        runnerStates: Object.fromEntries(states.map((s) => [s.agentId, s])),
      });
    });
    // daemon 이 **직접 확인한 사실**을 스토어로 밀어 넣는다(`#443`). 판정
    // (`runnerStates`)과 나란히 서고 섞이지 않는 이유는 `appStore.ts::daemonRunners`
    // 주석의 표에 있다.
    //
    // **통째로 갈아 끼운다** — 병합하지 않는다. 관측은 그 순간의 장부 전체이고, 장부에서
    // 사라진 러너는 daemon 이 더 이상 그것에 대해 아무것도 모른다는 뜻이다. 옛 항목을
    // 남겨 두면 화면이 이미 없는 러너의 pid 를 계속 보이고, 사람은 그 pid 로 `ps` 를 쳐
    // 아무것도 못 찾는다 — 그것이 정확히 이 이슈가 없애려는 낡은 사실이다.
    this.runnerLauncher.setOnObservation((runners) => {
      this.store.getState().set({
        daemonRunners: Object.fromEntries(runners.map((r) => [r.agentId, r])),
      });
    });
  }

  /** 이 앱 번들의 버전. 화면이 뒤처짐을 말할 때 쓰는 기준값. */
  appVersion(): Promise<string | null> {
    return this.runnerLauncher.currentAppVersion();
  }

  /**
   * 알림 제목에 붙일 커뮤니티 꼬리표(#166 §6). 커뮤니티가 **하나뿐이면 빈 문자열**이다 —
   * 하나뿐인데 이름을 붙이면 오늘 보던 알림이 달라진다(이 이슈의 성공 기준은 사용자 눈에
   * 보이는 변화가 0 인 것이다). 둘 이상이면 어느 커뮤니티에서 온 것인지 드러내야 한다:
   * 같은 이름의 채널이 커뮤니티마다 있고, 제목만으로는 구분이 안 된다.
   *
   * 자기 엔트리를 스토어 신원으로 찾는다 — 커뮤니티 id 를 따로 들고 다니면 레지스트리에서
   * 빠진 뒤에도 남아 있는 값이 생긴다.
   */
  private communitySuffix(): string {
    const { entries } = useCommunityRegistry.getState();
    if (entries.length < 2) return '';
    const mine = this.communityEntry();
    return mine ? ` (${communityLabel(mine)})` : '';
  }

  /**
   * 이 컨트롤러가 어느 커뮤니티의 것인지. 스토어 신원으로 찾는다 — 커뮤니티 id 를 따로
   * 들고 다니면 레지스트리에서 빠진 뒤에도 남아 있는 값이 생긴다(`communitySuffix` 와
   * 같은 이유이고, **같은 자리 하나**를 쓴다: 꼬리표와 알림 목적지가 서로 다른 커뮤니티를
   * 가리키는 상태를 만들 방법이 없어야 한다).
   */
  private communityEntry() {
    return useCommunityRegistry.getState().entries.find((e) => e.store === this.store);
  }

  /** 알림에 실을 목적지(#542). 레지스트리에서 자기를 못 찾으면 목적지 없이 알린다. */
  private notificationTarget(messageId: string): NotificationTarget | undefined {
    const mine = this.communityEntry();
    return mine ? { communityId: mine.id, messageId } : undefined;
  }

  /** 지금 도는 오퍼레이터 확보·자동 등록. 재접속이 겹쳐 불러도 한 번만 돈다. */
  private operatorStartupRun: Promise<void> | null = null;

  /**
   * **오퍼레이터를 세우고 첫 설치면 이 머신을 등록한다 — 실패를 버리지 않는다.**
   *
   * 앞 판본은 이 사슬을 `swallow` 로 감쌌다: Node 를 못 찾아 오퍼레이터가 바로 죽어도, 등록 코드 발급이 실패해도
   * 화면에는 아무것도 안 남고 다시 시도하지도 않았다(앱을 다시 켤 때뿐). 첫 설치에서 「에이전트가 안 돈다」가
   * 조용히 생기던 길이다. 이제 사유를 `operatorStartupIssue` 로 올려 첫 화면 띠(`OperatorStartupBanner`)와
   * 설정 › 이 기기의 오퍼레이터가 말하게 하고, 잘 되면 지운다. Tauri 표면이 없는 곳(웹·테스트)은 실패가 아니다.
   */
  ensureOperatorAndRegister(): Promise<void> {
    if (this.operatorStartupRun) return this.operatorStartupRun;
    this.clearOperatorStartupRetry();
    const run = this.runOperatorStartup().finally(() => {
      if (this.operatorStartupRun === run) this.operatorStartupRun = null;
      this.scheduleOperatorStartupRetry();
    });
    this.operatorStartupRun = run;
    return run;
  }

  /**
   * 사유가 남았으면 **시간을 두고 다시 해 본다**(`OPERATOR_STARTUP_RETRY_MS`, 끝은 마지막 값 반복).
   *
   * 앞 판본은 다시 해 보는 때가 소켓이 **다시 붙을 때**뿐이었다. 앱을 다시 켠 직후 서버가 몇 초 동안 500 을
   * 내면(`GET /operators` 가 그 묶음에 들면) 사유가 오르는데, 소켓은 끊기지 않으니 다시 해 볼 때가 오지 않았다 —
   * 서버가 곧 살아나도 띠가 앱을 다시 켤 때까지 남았다(실측 2026-11-29, 0.5.140). 잘 되면 사유가 지워지고 예약도 멈춘다.
   */
  private operatorStartupRetryTimer: ReturnType<typeof setTimeout> | null = null;
  private operatorStartupRetryCount = 0;

  private scheduleOperatorStartupRetry(): void {
    if (this.stopped) return;
    if (!this.store.getState().operatorStartupIssue) { this.operatorStartupRetryCount = 0; return; }
    if (this.operatorStartupRetryTimer) return;
    const delay = OPERATOR_STARTUP_RETRY_MS[Math.min(this.operatorStartupRetryCount, OPERATOR_STARTUP_RETRY_MS.length - 1)]!;
    this.operatorStartupRetryCount += 1;
    this.operatorStartupRetryTimer = setTimeout(() => {
      this.operatorStartupRetryTimer = null;
      if (!this.stopped) this.swallow(this.ensureOperatorAndRegister());
    }, delay);
  }

  private clearOperatorStartupRetry(): void {
    if (this.operatorStartupRetryTimer) { clearTimeout(this.operatorStartupRetryTimer); this.operatorStartupRetryTimer = null; }
  }

  private async runOperatorStartup(): Promise<void> {
    if (!hasOperatorLocalSurface()) return;
    const setIssue = (issue: OperatorStartupIssue | null) => {
      if (!this.stopped) this.store.getState().set({ operatorStartupIssue: issue });
    };
    const { observation, error } = await this.runnerLauncher.ensureOperatorWithReason();
    if (this.stopped) return;
    if (!observation) {
      setIssue({ kind: 'start', reason: errorText(error, this.t()) });
      return;
    }
    const me = this.store.getState().me;
    let listError: unknown = null;
    try {
      const outcome = await autoRegisterFirstOperator({
        baseUrl: this.api.baseUrl,
        canRegister: hasCapability(me, 'operator.register'),
        canManage: hasCapability(me, 'operator.manage'),
        listLocal: () => listLocalAgents(this.api.baseUrl).catch((e: unknown) => { listError = e; throw e; }),
        listOperators: () => this.api.operators().catch((e: unknown) => { listError = e; throw e; }),
        operatorState: (id) => this.api.operatorState(id).catch((e: unknown) => { listError = e; throw e; }),
        wasAutoRegistered: (baseUrl) => operatorAutoRegisteredStorage.has(baseUrl),
        markAutoRegistered: (baseUrl) => operatorAutoRegisteredStorage.mark(baseUrl),
        mintCode: () => this.api.operatorRegisterCode(),
        register: (baseUrl, code, name) => registerLocalOperator(baseUrl, code, name),
      });
      setIssue(outcome === 'unknown' ? { kind: 'register', reason: errorText(listError, this.t()) } : null);
    } catch (e) {
      setIssue({ kind: 'register', reason: errorText(e, this.t()) });
    }
  }

  // fire-and-forget 호출의 unhandled rejection 방지 — 실패는 조용히 무시(다음 이벤트/리컨실이 자연 복구).
  private swallow(p: Promise<unknown>): void { void p.catch(() => {}); }
  private projectionRefreshInterval: ReturnType<typeof setInterval> | null = null;

  async start(): Promise<void> {
    const store = this.store.getState();
    // WS 티켓을 **첫 묶음과 함께** 받는다. 예전에는 아래 묶음이 끝난 뒤 소켓을 만들 때에야 티켓을
    // 물어 첫 진입에 왕복이 하나 더 직렬로 붙었다(왕복 하나 130~300ms). 티켓은 30초짜리 1회용이라
    // 첫 연결에만 쓰고, 다시 붙을 때는 그때 새로 받는다. 묶음이 30초를 넘겨 만료됐으면 첫 연결이
    // 실패하고 소켓의 재시도가 새 티켓으로 붙는다(지금 재접속과 같은 길).
    let earlyTicket: Promise<string> | null = this.api.wsTicket();
    earlyTicket.catch(() => undefined);
    // 마지막으로 보던 채널의 첫 페이지를 **기동 묶음과 같이** 띄운다(콜드 스타트 A안). 예전에는
    // 묶음이 끝나고 사람이 채널을 누른 **뒤에야** 이 요청이 나가서, 왕복(실측 300ms 바닥) 하나와
    // 500행 전송이 그 뒤에 직렬로 붙었다. 한 채널만 받는 이유는 PR 본문에 있다 — 재시작 뒤 가장
    // 먼저 보는 것은 거의 언제나 마지막 채널이고, 더 받으면 느린 경로에서 기동 묶음과 대역을 다툰다.
    const resumeChannelId = this.lastChannelScope ? lastChannelStorage.load(this.lastChannelScope) : null;
    if (resumeChannelId) this.prefetchPage(resumeChannelId);
    markBoot('start:request');
    const [me, { accounts, groups, teams }, channels, dmList, leases, unread, reads] = await Promise.all([
      this.api.me(), this.api.accounts(), this.api.channels(),
      this.fetchDms().then((r) => r.next), this.api.leases(), this.api.inboxUnread(), this.api.reads(),
    ]);
    // React StrictMode 정리나 재로그인이 위 요청 도중 stop() 할 수 있다. 그 뒤 계속하면
    // 폐기된 컨트롤러가 WS와 러너를 다시 만들며 세션 하나가 둘로 갈라진다.
    if (this.stopped) return;
    markBoot('start:done');
    store.set({
      me, channels, ...dmList, leases, unread,
      accounts: Object.fromEntries(accounts.map((a) => [a.id, a])),
      groups,
      // 옛 서버는 `teams` 를 안 싣는다. **그것을 빈 배열로 바꾸지 않는다** — 팀이
      // 없는 것과 목록을 못 받은 것은 다른 사실이고, 합치면 설정 격자가 있는 팀을
      // 없다고 단언한다(`appStore.ts::teams` 의 그 표). `undefined` 대신 `null` 인
      // 것은 "모른다"를 스토어의 값으로 쓰기 위해서다.
      teams: teams ?? null,
      reads: Object.fromEntries(reads.map((r) => [r.channelId, { lastReadSeq: r.lastReadSeq, unread: r.unread }])),
    });
    // 초안은 기기 로컬에 있으므로 서버 왕복이 없다 — 크리티컬 패스에 둬도 비용이 없다.
    store.hydrateDrafts();
    // 고정 멘션도 같은 자리에서 읽는다(#706) — 초안만 복원하면 "이 스레드는 그 에이전트를
    // 부르는 중"이라는 절반만 돌아온다.
    store.hydrateStickyMentions();

    // 채널 선호는 **크리티컬 패스에서 뺀다.** 위 Promise.all 에 넣으면 이 엔드포인트가
    // 없는 서버(구버전)에 붙었을 때 앱이 기동조차 못 한다. 선호는 UI 편의값이라 없으면
    // 정렬이 이름순으로 남을 뿐이다 — `refreshAccounts` 가 같은 이유로 실패를 삼킨다.
    this.swallow(this.refreshChannelPrefs());
    // 담아 둔 메시지 요약(#219)도 같은 방식으로 fire-and-forget 으로 받는다.
    this.swallow(this.loadSavedSummary());
    // 투영 상태도 60초마다 갱신한다(#267) — 앱 기동 시 한 번과 정기적으로.
    this.swallow(this.refreshProjectionStatus());
    this.projectionRefreshInterval = setInterval(() => {
      this.swallow(this.refreshProjectionStatus());
    }, 60_000);
    // 앱을 열자마자 쌓여 있던 미읽음이 한꺼번에 터지면 알림이 소음이 된다.
    for (const e of unread) this.announced.add(e.id);
    // 장기 토큰은 ApiClient 가 헤더로만 쓴다 — WS URL 에는 단기 티켓만 실린다.
    this.ws = this.makeWs(() => this.api.accessUrl, () => {
      const ticket = earlyTicket;
      earlyTicket = null;
      return ticket ?? this.api.wsTicket();
    }, {
      onEvent: (e) => this.handleEvent(e),
      onOpen: () => {
        markBoot('ws:open');
        // 끊긴 사이의 `operator.changed` 는 오지 않는다 — 다시 붙으면 기기 켜짐을 읽는 화면들이 목록을 다시 읽게 한다.
        this.store.getState().set({ connected: true, ...(this.everConnected ? { operatorsRevision: this.store.getState().operatorsRevision + 1 } : {}) });
        this.onLinkUp();
        // 서버 버전은 **소켓이 열릴 때마다** 다시 묻는다(#693). 주기 갱신이 아닌 이유:
        // 이 값은 서버 프로세스가 다시 뜰 때만 바뀌고, 그때 소켓은 **반드시 끊겼다가
        // 다시 붙는다.** 그래서 재접속이 곧 "버전이 바뀌었을 수 있는 유일한 순간"이다 —
        // 60초 타이머를 얹으면 아무것도 더 못 잡으면서 요청만 늘어난다.
        this.swallow(this.refreshServerVersion());
        // 워크스페이스 아이콘도 재접속마다 다시 받는다 — 끊긴 사이에 바뀌었으면 이벤트를 놓쳤다.
        this.swallow(this.refreshWorkspaceIcon());
        // 오퍼레이터를 못 세웠거나 등록을 못 했으면 **다시 붙을 때 한 번 더 해 본다** — 전에는 앱을 다시 켤 때뿐이었다.
        // 잘 됐으면(사유가 없으면) 재접속마다 다시 하지 않는다.
        if (this.store.getState().operatorStartupIssue) this.swallow(this.ensureOperatorAndRegister());
      },
      onDown: (reason) => this.handleDown(reason),
      // 4401 은 티켓 미스일 수도 있다 — 지우기 전에 REST 로 다시 묻는다(ws.ts `credentialStillValid`).
      credentialStillValid: () => this.api.me().then(() => true, (err) => !isCredentialRejection(err)),
    });

    // 이 기계의 오퍼레이터가 서버와 직접 이어지면 그 길로 옮겨 가고, 끊기면 https 로 돌아온다.
    this.swallow(this.followDirectRoute());

    // **daemon 은 여기서 세운다** — 러너를 띄울지 정하기 **전에**(`#431` 2단계 A).
    //
    // 러너가 하나도 없어도, 자동 기동 토글이 꺼져 있어도 부른다. daemon 은 러너의
    // 부산물이 아니라 상주 프로세스이고(사용자 결정: *"daemon 은 그냥 떠 있는 것"*),
    // 무엇보다 **daemon 이 떠 있어야 "무엇이 돌고 있나"를 물을 상대가 생긴다.**
    //
    // 앞 판본에는 이 줄이 없었고, daemon 에 닿는 자리는 `daemonSpawner.spawn()` 하나뿐이었다.
    // 그런데 그 앞단이 presence 를 보고 `external` 로 판정하면 `spawn()` 이 안 불려서
    // daemon 도 안 떴다 — 장부에 없는 남의 러너가 살아 있기만 해도 앱이 아무것도 못 띄우고,
    // 사람이 `ps` 로 찾아 죽여야 풀렸다(실측 2026-09-06, 두 번). 이 한 줄이 그 고리를 끊는다.
    //
    // fire-and-forget 인 이유: daemon 확보는 기동의 **전제가 아니다.** 실패해도 앱은 떠야
    // 하고(채팅은 daemon 없이도 된다), 그 실패는 러너를 띄우려 할 때 러너 상태에 사유로
    // 오른다(`RunnerLauncher.startAll`). 여기서 await 하면 소켓 왕복이 창 표시를 늦춘다.
    //
    // 오퍼레이터가 섰으면 이 기계가 이 커뮤니티에 아직 없는지 보고 등록한다 — 커뮤니티를 관리하는 사람
    // (operator.manage)에게, 커뮤니티마다 한 번만(`autoRegisterOperator.ts`, 격리 C P8). 오퍼레이터를 못 세웠으면
    // (웹·테스트·실패) 묻지 않는다.
    this.swallow(this.ensureOperatorAndRegister());
    // 장부는 기동 한 번으로 끝나지 않는다 — 러너는 그 뒤에 뜨고 갈린다(`LEDGER_REOBSERVE_MS` 주석).
    // Tauri 표면이 없는 곳(웹·테스트)은 물을 오퍼레이터가 없다.
    if (hasOperatorLocalSurface()) this.runnerLauncher.watch();

    // 마지막 채널을 연다 — 기다리지 않는다. 첫 화면은 그 채널의 머리로 바로 서고, 메시지는
    // 위에서 미리 띄운 응답이 오는 대로 찬다. 그 사이 사람이 다른 채널을 눌렀으면 열지 않는다.
    // 목록에 없는 채널(나갔거나 지워졌다)이면 기억을 지우고 받아 둔 것도 버린다.
    if (resumeChannelId) {
      const known = channels.some((c) => c.id === resumeChannelId) || dmList.dms.some((d) => d.id === resumeChannelId);
      if (known && !this.store.getState().activeChannelId) {
        this.swallow(this.openChannel(resumeChannelId));
      } else {
        this.prefetchedPages.delete(resumeChannelId);
        if (!known && this.lastChannelScope) lastChannelStorage.remove(this.lastChannelScope);
      }
    }
  }

  /** 첫 페이지를 미리 띄워 `prefetchedPages` 에 둔다. 실패는 `null` 로 접는다. */
  private prefetchPage(channelId: string): void {
    markBoot('messages:request');
    const page = this.requestFirstPage(channelId)
      .then((p) => { markBoot('messages:response'); return p; })
      .catch(() => null);
    this.prefetchedPages.set(channelId, page);
  }

  /**
   * 채널의 **첫** 페이지(since=0)를 받는다. 미리 받은 것이 있으면 그것에 합류하고(응답이 오면
   * 버린다), 없거나 실패했으면 새로 묻는다.
   */
  private async firstPage(channelId: string): Promise<MessagePage> {
    this.setFirstPageLoading(channelId, true);
    try {
      return await this.fetchFirstPage(channelId);
    } finally {
      this.setFirstPageLoading(channelId, false);
    }
  }

  private setFirstPageLoading(channelId: string, on: boolean): void {
    this.setChannelFlag('firstPageLoading', channelId, on);
  }

  private setChannelFlag(key: 'firstPageLoading' | 'backfilling' | 'olderFailed', channelId: string, on: boolean): void {
    const flags = this.store.getState()[key];
    if (!!flags[channelId] === on) return;
    const next = { ...flags };
    if (on) next[channelId] = true; else delete next[channelId];
    this.store.getState().set({ [key]: next });
  }

  private async fetchFirstPage(channelId: string): Promise<MessagePage> {
    const prefetched = this.prefetchedPages.get(channelId);
    if (prefetched) {
      // 응답이 올 때까지 **지우지 않는다** — 기동의 복원과 사람의 클릭이 같은 응답에 합류해야
      // 요청이 하나다. 둘 다 같은 페이지를 넣으므로(upsert) 두 번 넣어도 무해하다.
      const page = await prefetched;
      if (this.prefetchedPages.get(channelId) === prefetched) this.prefetchedPages.delete(channelId);
      if (page) return page;
    }
    markBoot('messages:request');
    const page = await this.requestFirstPage(channelId);
    markBoot('messages:response');
    return page;
  }

  /**
   * 첫 페이지 = **본문 줄 최신 `FIRST_PAGE_LIMIT` 줄**(`feed`) + **최신 행 `FIRST_PAGE_LIMIT` 개**(`since=0`)를 함께 물어 합친 것.
   *
   * - 본문 줄 페이지가 화면을 세운다 — 답글이 아무리 몰려도 최상위가 0 줄이 되지 않는다(`FEED_HEAD_BEFORE`).
   *   이 페이지의 줄은 스레드 집계(답글 수·참여자)를 달고 오므로 답글 행이 없어도 본문을 그린다.
   * - 최신 행 페이지는 그 위의 **최신 끝**을 맞춘다 — 읽음 위치(`settleReadPosition`)와 다시 열 때의 증분(`since`)이
   *   스토어의 가장 큰 seq 를 쓰므로, 본문 줄만 받으면 그 뒤의 답글을 「이미 받았다」로 착각하지는 않지만 읽음이 덜 올라간다.
   *   본문 줄 N 개는 전체 최신 N 행보다 아래에서 시작하므로, 이 행들은 본문 줄 페이지가 말하는 구간 안에 든다.
   * - `hasMore` 는 본문 줄 페이지의 것이다(뒤채움·「이전 메시지」가 같은 기준으로 잇는다).
   * - 한쪽이 실패하면 다른 쪽으로 물러난다 — 본문 줄 페이지가 실패하면 예전 모양(최신 행 + 뒤채움) 그대로다.
   */
  private async requestFirstPage(channelId: string): Promise<MessagePage> {
    const [feed, latest] = await Promise.allSettled([
      this.messagesPage(channelId, { before: FEED_HEAD_BEFORE, limit: FIRST_PAGE_LIMIT, feed: true }),
      this.messagesPage(channelId, { since: 0, limit: FIRST_PAGE_LIMIT }),
    ]);
    if (feed.status === 'rejected') {
      if (latest.status === 'fulfilled') return latest.value;
      throw feed.reason;
    }
    if (latest.status === 'rejected') return feed.value;
    const byId = new Map<string, MessageRow>();
    for (const m of feed.value.messages) byId.set(m.id, m);
    for (const m of latest.value.messages) byId.set(m.id, m);
    const asOfs = [feed.value.asOf, latest.value.asOf].filter((v): v is number => v !== undefined);
    return {
      messages: [...byId.values()].sort((a, b) => a.seq - b.seq),
      hasMore: feed.value.hasMore,
      ...(asOfs.length ? { asOf: Math.min(...asOfs) } : {}),
    };
  }

  /** 채널별 진행 중인 뒤채움. `loadOlder` 가 같은 구간을 두 번 묻지 않도록 여기에 합류한다. */
  private backfills = new Map<string, Promise<void>>();

  /**
   * 첫 페이지 **아래**를 본문 줄 `FEED_PAGE_LIMIT` 만큼 뒤에서 이어 받는다(`FIRST_PAGE_LIMIT`·`FEED_PAGE_LIMIT` 주석).
   * `loadOlder` 와 같은 모양이다 — `before` 로 물은 범위를 받은 구간으로 적고, 그 응답의 `hasMore` 가
   * 과거의 끝을 말한다. 실패하면 `olderFailed` 를 세워 본문 맨 위에 「다시 시도」 줄을 보인다 —
   * 예전에는 조용히 삼켜, 시한에 걸린 채널이 최신 몇 줄만 보인 채 아무 표시도 없었다. 다시 시도는
   * `loadOlder` 이고, 그것은 최신 구간의 아래 끝(`olderFloor`)부터 묻는다.
   */
  private startBackfill(channelId: string, first: MessagePage): void {
    if (!first.hasMore || !first.messages.length || this.backfills.has(channelId)) return;
    const oldest = Math.min(...first.messages.map((m) => m.seq));
    const run = (async () => {
      // 본문에 서는 줄만 센다(`feed`, `api.messages` 의 근거) — 답글로 채운 450 행은 화면에 몇 줄 못 세운다.
      const page = await this.messagesPage(channelId, { before: oldest, limit: FEED_PAGE_LIMIT, feed: true });
      if (this.stopped) return;
      if (page.messages.length) this.addCoverage(channelId, Math.min(...page.messages.map((m) => m.seq)), oldest - 1);
      const store = this.store.getState();
      store.upsertMessages(channelId, page.messages, page.asOf);
      store.set({ hasMore: { ...this.store.getState().hasMore, [channelId]: page.hasMore } });
      this.setOlderFailed(channelId, false);
    })().catch(() => {
      if (!this.stopped) this.setOlderFailed(channelId, true);
    }).finally(() => {
      this.backfills.delete(channelId);
      this.setChannelFlag('backfilling', channelId, false);
      // 뒤채움이 끝났는데도 본문이 화면을 못 채우면 스스로 이어 받는다(`autoFillOlder`).
      if (!this.stopped) this.swallow(this.autoFillOlder(channelId));
    });
    this.backfills.set(channelId, run);
    this.setChannelFlag('backfilling', channelId, true);
  }

  /** 자동 이어 받기가 실패 뒤 다시 묻는 간격 — 이 수가 곧 재시도 횟수다(`autoFillOlder`). */
  static AUTO_OLDER_BACKOFF_MS: readonly number[] = [1_000, 2_000, 4_000];
  /** 한 번의 자동 이어 받기가 성공한 페이지를 몇 장까지 잇는가 — 서버가 줄을 안 주고 `hasMore` 만 말해도 끝없이 돌지 않게. */
  private static readonly AUTO_OLDER_MAX_PAGES = 10;
  /** 자동 이어 받기가 도는 채널. 같은 채널에서 둘이 겹쳐 같은 구간을 묻지 않게. */
  private autoFilling = new Set<string>();

  /**
   * 점프(`openMessage`)가 도는 채널마다, 그 점프가 대상을 강조한 **뒤에** 돌릴 뒤채움·자동 이어 받기(S3).
   * 점프 중에 뒤채움(`before`)이 around 창과 같은 때 나가면 대상 창보다 먼저 목록을 흔든다 — 사람이 기다리는
   * 것은 대상 자리다. 키가 없으면 곧바로 돈다(`afterJump`).
   */
  private jumpFills = new Map<string, Array<() => void>>();
  /** `openChannel` 이 불릴 때마다 오른다 — 점프가 기다리는 사이 사람이 다른 곳으로 갔는지 가린다(`openMessage`). */
  private navGen = 0;

  /** 그 채널에서 점프가 돌고 있으면 `fn` 을 점프 끝으로 미루고, 아니면 곧바로 부른다. */
  private afterJump(channelId: string, fn: () => void): void {
    const queue = this.jumpFills.get(channelId);
    if (queue) queue.push(fn);
    else fn();
  }

  /** 점프를 시작한다 — 돌려준 함수를 강조 뒤에(실패해도) 부르면 미뤄 둔 일을 돌린다. */
  private beginJump(channelId: string): () => void {
    const queue: Array<() => void> = [];
    this.jumpFills.set(channelId, queue);
    return () => {
      if (this.jumpFills.get(channelId) === queue) this.jumpFills.delete(channelId);
      for (const fn of queue) fn();
    };
  }

  /** 본문에 서는 줄 수 — `ChannelPane` 이 본문에 그리는 것과 같은 기준(최상위·채널에도 올린 답글). */
  private feedRowCount(channelId: string): number {
    return (this.store.getState().messages[channelId] ?? []).filter((m) => !m.threadRootId || m.alsoInChannel).length;
  }

  /**
   * **본문이 화면을 못 채우면 스스로 이전 메시지를 이어 받는다**(2026-11-27, 규모 검토 B).
   *
   * 「이전 메시지」는 스크롤이 맨 위에 닿거나 사람이 「다시 시도」를 눌러야 불렸다. 그런데 본문 줄이 0 개(최신 행이 전부
   * 답글이고 뒤채움이 시한에 걸린 채널)면 스크롤할 높이가 없어 그 손짓이 생기지 않는다 — 일시적인 실패 한 번이
   * **영구 빈 화면**이 됐다. 그래서 본문 줄이 첫 페이지 목표(`FIRST_PAGE_LIMIT`)보다 적고 과거가 남았으면(`hasMore`)
   * `loadOlder` 를 직접 부른다. 실패하면 `AUTO_OLDER_BACKOFF_MS` 간격으로 그 횟수만큼만 다시 묻고, 그래도 안 되면
   * 멈춘다 — 「다시 시도」 줄(`olderFailed`)은 그대로 서고 수동 경로도 그대로다.
   *
   * `retryFailed` 는 채널을 **다시 열 때**다 — 본문이 차 있어도 이전 받기가 실패해 있었으면(`olderFailed`) 한 번 다시
   * 묻는다. 다시 열 때는 증분(`pullSince`)만 하던 탓에 실패가 열 때마다 그대로 남았다.
   */
  private async autoFillOlder(channelId: string, opts: { retryFailed?: boolean } = {}): Promise<void> {
    if (this.stopped || this.autoFilling.has(channelId)) return;
    this.autoFilling.add(channelId);
    try {
      let failures = 0;
      // 뒤채움이 방금 실패하고 불렀으면 그 실패가 첫 번째다 — 곧바로 또 묻지 않고 간격을 둔다.
      // 다시 열 때(`retryFailed`)는 사람의 새 손짓이므로 바로 한 번 묻는다.
      let failed = !opts.retryFailed && !!this.store.getState().olderFailed[channelId];
      for (let pages = 0; pages < Controller.AUTO_OLDER_MAX_PAGES; ) {
        if (failed) {
          if (failures >= Controller.AUTO_OLDER_BACKOFF_MS.length) return;
          const wait = Controller.AUTO_OLDER_BACKOFF_MS[failures]!;
          failures++;
          await new Promise<void>((resolve) => setTimeout(resolve, wait));
        }
        if (this.stopped) return;
        const s = this.store.getState();
        if (!s.hasMore[channelId]) return;
        // 본문이 차 있어도, 실패를 풀려고 도는 중이거나 다시 열 때 실패해 있었으면 묻는다.
        const retrying = failed || (!!opts.retryFailed && pages === 0 && failures === 0);
        if (this.feedRowCount(channelId) >= FIRST_PAGE_LIMIT && !(retrying && s.olderFailed[channelId])) return;
        await this.loadOlder(channelId);
        if (this.stopped) return;
        failed = !!this.store.getState().olderFailed[channelId];
        if (!failed) { failures = 0; pages++; }
      }
    } finally {
      this.autoFilling.delete(channelId);
    }
  }

  /**
   * 첫 페이지를 기다리는 동안 소켓이 열렸으면(`reconcileAfterFirstPage`) 그 뒤의 글을 증분으로 받는다.
   * 읽음 처리(`settleReadPosition`)보다 **먼저**여야 한다 — 틈의 글을 받기 전에 더 큰 seq 까지 읽음으로
   * 적으면 그 글은 끝내 안 보인다.
   */
  private async catchUpAfterFirstPage(channelId: string): Promise<void> {
    if (!this.reconcileAfterFirstPage.delete(channelId)) return;
    const maxSeq = Math.max(0, ...(this.store.getState().messages[channelId] ?? []).map((m) => m.seq));
    await this.pullSince(channelId, maxSeq);
  }

  /** 마지막으로 연 채널을 기억한다(커뮤니티·계정별). */
  private rememberChannel(channelId: string): void {
    if (this.lastChannelScope) lastChannelStorage.save(this.lastChannelScope, channelId);
  }

  /** 최근 간 곳(⌘K 빈칸)에 적는다 — id 만. 뒤로·앞으로 이동은 새로 간 것이 아니라 적지 않는다. */
  private rememberPlace(channelId: string, threadRootId?: string): void {
    // 로그아웃이 목록을 지운 뒤 늦게 끝난 `openThread` 가 다시 적지 않게 한다.
    if (this.stopped || !this.lastChannelScope) return;
    recentPlacesStorage.push(this.lastChannelScope, threadRootId ? { c: channelId, t: threadRootId } : { c: channelId });
  }

  /** 「다시 연결」 — 다음 재시도를 기다리지 않고 지금 붙는다. 이미 붙었거나 붙는 중이면 아무 일도 없다. */
  reconnectNow(): void { this.ws?.reconnect?.(); }

  private async followDirectRoute(): Promise<void> {
    const off = await followLocalAccess(this.api.baseUrl, (url) => {
      if (this.stopped) return;
      try { this.api.setLocalAccess(url); } catch { this.api.setLocalAccess(null); }
      this.ws?.reroute?.();
    });
    if (this.stopped) off();
    else this.unfollowDirectRoute = off;
  }

  stop(): void {
    this.stopped = true;
    this.unfollowDirectRoute?.();
    this.unfollowDirectRoute = null;
    this.api.setLocalAccess?.(null);
    // 이 세션이 받아 둔 그림·링크 카드를 비운다(#1286 security n1, `lib/sessionEnd.ts`).
    endSession(this);
    this.runnerLauncher.dispose();
    this.ws?.close();
    this.ws = null;
    if (this.projectionRefreshInterval) { clearInterval(this.projectionRefreshInterval); this.projectionRefreshInterval = null; }
    this.clearOperatorStartupRetry();
    this.clearOfflineTimer();
    if (this.unreadRefetchTimer) { clearTimeout(this.unreadRefetchTimer); this.unreadRefetchTimer = null; }
    if (this.leasesRefetchTimer) { clearTimeout(this.leasesRefetchTimer); this.leasesRefetchTimer = null; }
    this.clearDmsRetry();
  }

  /** 꼬리 디바운스: 신호가 올 때마다 예약을 미루고, 마지막 신호 뒤 `EVENT_REFETCH_DEBOUNCE_MS` 에 한 번 부른다. */
  private scheduleUnreadRefetch(): void {
    if (this.stopped) return;
    if (this.unreadRefetchTimer) clearTimeout(this.unreadRefetchTimer);
    this.unreadRefetchTimer = setTimeout(() => {
      this.unreadRefetchTimer = null;
      if (!this.stopped) this.swallow(this.refreshUnread().then(() => this.announceNewMentions()));
    }, EVENT_REFETCH_DEBOUNCE_MS);
  }

  private scheduleLeasesRefetch(): void {
    if (this.stopped) return;
    if (this.leasesRefetchTimer) clearTimeout(this.leasesRefetchTimer);
    this.leasesRefetchTimer = setTimeout(() => {
      this.leasesRefetchTimer = null;
      if (!this.stopped) this.swallow(this.api.leases().then((leases) => this.store.getState().set({ leases })));
    }, EVENT_REFETCH_DEBOUNCE_MS);
  }

  /**
   * 서버가 말하는 자기 버전을 스토어에 넣는다(#693).
   *
   * **실패를 삼킨다** — 투영 상태(`refreshProjectionStatus`)와 반대다. 그쪽은 조회 실패가
   * 곧 화면이 답해야 할 질문이지만, 여기서는 못 읽었다는 사실이 이미 다른 값으로 보인다:
   * `/healthz` 가 안 되는 서버면 소켓도 없어 그 줄은 `Disconnected` 로 그려진다. 오류를
   * 따로 실어 올리면 같은 사실을 두 곳에서 말하게 된다.
   *
   * **못 읽었을 때 이전 값을 지우지 않는다.** 붙어 있는 서버의 버전은 여전히 그 값이고,
   * 한 번 실패했다고 화면에서 지우면 "모르는 서버"로 되돌아간다.
   */
  private async refreshServerVersion(): Promise<void> {
    const serverVersion = await this.api.serverVersion();
    if (this.stopped) return;
    this.store.getState().set({ serverVersion });
  }

  /** 내 계정(`/auth/me`)을 다시 읽는다 — 역할·`capabilities` 가 바뀐 뒤(`grant.changed`). */
  private async refreshMe(): Promise<void> {
    // 응답을 **기다리기 전에** 링크 미리보기를 비운다(s10 r1). 권한이 바뀌었다는 신호 자체가 「지금 캐시가 본 범위가
    // 낡았다」는 뜻이다 — 응답 뒤에 비우면 그 왕복 동안 앞 권한(또는 앞 계정)으로 받은 발췌가 칩·팝오버에 남는다.
    // 보고 있는 칩은 비워지면 다시 묻는다(드문 신호라 왕복 하나는 싸다).
    clearRefPreviewsForSession();
    const me = await this.api.me();
    if (this.stopped) return;
    const prevId = this.store.getState().me?.id ?? null;
    // 같은 세션에서 계정이 바뀌었다 — 기다리는 사이 앞 계정으로 다시 채워졌을 수 있어 한 번 더 비운다(#3102 security r1).
    if (prevId !== null && prevId !== me.id) clearRefPreviewsForSession();
    this.store.getState().set({ me });
  }

  /**
   * 워크스페이스 아이콘을 받아 objectURL 로 스토어에 넣는다. 걸린 것이 없으면(404) null 로 지운다.
   *
   * **못 읽었을 때는 이전 값을 지우지 않는다**(`refreshServerVersion` 과 같은 이유) — 한 번
   * 실패했다고 사진이 글자로 되돌아가면 레일이 깜박인다. 실패는 `swallow` 가 삼킨다.
   */
  private async refreshWorkspaceIcon(): Promise<void> {
    const blob = await this.api.fetchWorkspaceIcon();
    if (this.stopped) return;
    const prev = this.store.getState().workspaceIconUrl;
    const next = blob ? URL.createObjectURL(blob) : null;
    this.store.getState().set({ workspaceIconUrl: next });
    if (prev) URL.revokeObjectURL(prev);
  }

  /**
   * 워크스페이스 아이콘을 건다(owner/admin). `setAvatar` 와 같은 두 걸음 — 기존 `POST /uploads`
   * 로 올린 뒤 그 첨부를 잇는다. 서버가 받아들인 뒤에 다시 받는다: 미리 그리면 서버가 거절한
   * 파일이 잠깐 레일에 떴다가 사라진다.
   */
  async setWorkspaceIcon(file: File | null, onProgress?: (fraction: number) => void): Promise<void> {
    const attachmentId = file ? (await this.api.upload(file, onProgress)).id : null;
    await this.api.setWorkspaceIcon(attachmentId);
    await this.refreshWorkspaceIcon();
  }

  /**
   * 투영 상태를 갱신한다(#267). 기동 시 한 번, 이후 60초마다.
   *
   * **실패를 삼키지 않는다.** 다른 fire-and-forget 조회(`swallow`)와 다른 이유가 있다:
   * 이 조회의 결과물이 곧 "투영이 어떤 상태인가"를 말하는 화면이므로, 실패를 삼키면
   * 마지막 성공 상태(또는 `null`)가 그대로 남아 **못 읽고 있는 화면이 정상으로 보인다**.
   * 그것이 이 이슈가 닫으려는 결함 그 자체다. 그래서 실패는 `projectionStatusError` 로
   * 화면까지 올라가고, 다음 주기가 성공하면 지워진다.
   */
  private async refreshProjectionStatus(): Promise<void> {
    try {
      const status = await this.api.projectionStatus();
      this.store.getState().set({ projectionStatus: status, projectionStatusError: null });
    } catch (err) {
      this.store.getState().set({
        projectionStatusError: errorText(err, this.t()),
      });
    }
  }

  /** 사유별 문구 키. 사유마다 다른 이유: 사용자가 할 일이 다르다. 글은 사전에 있다(i18n P3-h). */
  private static readonly LOST_MESSAGE: Record<Exclude<WsDownReason, 'network'>, MessageKey> = {
    credential: 'notice.sessionLost.credential',
    origin: 'notice.sessionLost.origin',
  };

  /** 끊김 띠를 세우기까지 기다리는 시간(designer 시안 ①). 1~2초 끊김마다 화면이 한 줄 밀리면 깜빡임이다. */
  static readonly OFFLINE_DELAY_MS = 3_000;
  private offlineTimer: ReturnType<typeof setTimeout> | null = null;
  /** 이 세션에서 소켓이 한 번이라도 열렸는가. 기동 중 아직 못 붙은 것은 '끊김'이 아니다. */
  private everConnected = false;

  private clearOfflineTimer(): void {
    if (this.offlineTimer) { clearTimeout(this.offlineTimer); this.offlineTimer = null; }
  }

  /**
   * 소켓이 열렸다. 처음이면 맞추기만 하고, **끊김을 보여 준 뒤**(`link` 가 `offline`·`resyncFailed`)
   * 다시 붙은 것이면 `resyncing` 을 세웠다가 맞추기가 끝나면 걷는다(시안 ③ — 띠가 바로 사라지면 그 사이
   * 들어온 글이 원래 있던 것처럼 보인다). 짧은 끊김(띠가 서기 전)은 조용히 맞춘다.
   */
  private onLinkUp(): void {
    this.clearOfflineTimer();
    const shown = this.store.getState().link !== 'online';
    // 이 세션의 첫 연결이면 끊긴 사이가 없다 — 방금 받은 첫 페이지를 다시 묻지 않는다(`reconcile`).
    const again = this.everConnected;
    this.everConnected = true;
    // 다시 붙었다 — 끊긴 사이 「불러오지 못함」이 된 링크 칩을 다시 묻는다(n1).
    if (again) retryFailedRefPreviews();
    if (!shown) { this.swallow(this.reconcile(again)); return; }
    this.runResync();
  }

  private runResync(): void {
    this.store.getState().set({ link: 'resyncing' });
    void this.reconcile(true).then(
      () => { if (this.store.getState().link === 'resyncing') this.store.getState().set({ link: 'online', offlineSince: null }); },
      () => { if (this.store.getState().link === 'resyncing') this.store.getState().set({ link: 'resyncFailed' }); },
    );
  }

  /** 끊김 띠의 [다시] — 맞추기가 실패한 뒤 사람이 누른다. 소켓이 아직 끊겨 있으면 할 일이 없다. */
  retryResync(): void {
    if (!this.store.getState().connected) return;
    this.runResync();
  }

  private handleDown(reason: WsDownReason): void {
    this.store.getState().set({ connected: false });
    if (this.everConnected && !this.offlineTimer && this.store.getState().link === 'online') {
      // 경계 줄의 시각은 띠가 선 때가 아니라 **끊긴 때**다 — 그 뒤로 받은 것이 없다.
      const downAt = Date.now();
      this.offlineTimer = setTimeout(() => {
        this.offlineTimer = null;
        if (!this.store.getState().connected) this.store.getState().set({ link: 'offline', offlineSince: downAt });
      }, Controller.OFFLINE_DELAY_MS);
    } else if (this.store.getState().link === 'resyncing' || this.store.getState().link === 'resyncFailed') {
      // 맞추는 도중 다시 끊겼다 — 이미 끊김을 보여 준 사이이므로 기다리지 않고 되돌린다.
      this.store.getState().set({ link: 'offline', offlineSince: Date.now() });
    }
    // 네트워크 끊김은 기다리면 낫는다 — 세션을 건드리지 않는다. 잠깐 끊겼다고 로그아웃시키면 최악이다.
    if (reason === 'network') return;
    // 되돌릴 수 없는 사유다. 로컬 상태를 비우고 사유를 위로 올린다 — 안 그러면 사용자는
    // 빨간 점과 영구 재연결만 본다(조용한 실패).
    // **`me` 를 먼저 읽는다.** `clearLocal()` 이 스토어를 reset 하므로 그 뒤에 읽으면
    // 항상 null 이고, accountId 가 빈 문자열이 되어 App 이 활성 커뮤니티를 못 알아본다.
    // `me` 가 아직 없으면(기동 묶음 전) 세운 쪽이 알려 준 계정 id 를 쓴다. 그것도 없으면 보관본은 그대로 둔다 —
    // 빈 id 로 `clearLocal` 을 부르면 **모든 커뮤니티**를 지우는 갈래(`sessionStore.clear()`)로 떨어진다.
    const accountId = this.store.getState().me?.id ?? this.accountId ?? '';
    this.clearLocal(accountId || null);
    this.onSessionLost(this.t()(Controller.LOST_MESSAGE[reason]), accountId);
  }

  /** 서버 호출 없이 로컬만 비운다. 이미 죽은 자격증명으로 로그아웃을 보내는 것은 무의미하다. */
  /**
   * `accountId` 를 주면 **그 커뮤니티만** 보관소에서 뺀다(#164). 세션 하나가 죽었다고
   * 나머지 커뮤니티의 토큰까지 지우면 사용자가 그 커뮤니티들을 통째로 잃는다.
   * 주지 않으면(명시적 로그아웃) 전부 지운다. `null` 이면(계정을 모르는 세션 손실) 보관본은 그대로 둔다.
   */
  private clearLocal(accountId?: string | null): void {
    this.stop();
    // 키체인 삭제는 비동기다. 로그아웃이 그것을 기다릴 이유는 없다 — 실패해도 다음 기동의
    // load()가 다시 정리를 시도하고, 로컬 상태는 아래에서 즉시 비워진다.
    // `null` 은 "어느 계정인지 모른다" — 보관본을 건드리지 않는다(다음 기동이 401 로 그 하나만 뺀다).
    if (accountId) this.swallow(sessionStore.remove(accountId));
    else if (accountId === undefined) this.swallow(sessionStore.clear());
    // 초안은 사용자가 쓴 문장 전체다. 계정이 로그아웃된 뒤에도 디스크에 남으면
    // #92(argv 노출)와 PAT 키체인 결정이 세운 기준과 어긋난다. 스토어 액션이
    // 인메모리와 보관소를 함께 비운다 — 보관소만 지우면 스토어에 남는다.
    this.store.getState().clearDrafts();
    // 고정은 문장이 아니지만 *누구와 이야기하던 자리인가*는 남는다. 초안과 같은 매체에
    // 같은 수명으로 두기로 했으므로 지우는 자리도 여기다(#706).
    this.store.getState().clearStickyMentions();
    // 계획판 펼침 기억도 같은 수명이다(P6) — 연 스레드 id 만 남을 이유가 없다.
    clearPlanOpenKeys();
    // 마지막 채널도 키체인과 같은 수명이다 — 계정이 떠난 뒤 *어디를 보고 있었나*만 남을 이유가 없다.
    // 한 계정만 떠나면 그 scope 만, 전체 로그아웃(`sessionStore.clear()`)이면 통째로 지운다.
    // 최근 간 곳도 같다.
    if (accountId) {
      forgetPlaces(this.lastChannelScope);
    } else if (accountId === undefined) { lastChannelStorage.clear(); recentPlacesStorage.clear(); }
    this.store.getState().reset();
  }

  private handleEvent(e: WsServerEvent): void {
    const store = this.store.getState();
    // Checklist 체크(카탈로그 v5). 공유 이벤트 타입이 아직 모를 수 있어 switch 밖에서 모양으로 읽는다.
    if ((e as { type?: unknown }).type === 'message.ui_state') {
      const ev = readUiCheckEvent(e);
      if (ev) {
        store.applyUiCheck(ev);
        if (ev.actorId && !store.accounts[ev.actorId]) this.swallow(this.refreshAccounts());
      }
      return;
    }
    switch (e.type) {
      case 'message.created':
        store.upsertMessages(e.message.channelId, [e.message]);
        this.bumpUnread(e.message);
        this.swallow(this.announceNewMessage(e.message));
        if (e.message.threadRootId) {
          store.bumpThreadCounts(
            e.message.channelId, e.message.threadRootId, 1, countsInReplyTotal(e.message),
          );
          store.noteThreadAsk(e.message.channelId, e.message.threadRootId, e.message);
        }
        // 서버는 기동 시 투영용 system 계정을 만든다 — 그보다 먼저 부트스트랩한 클라이언트는
        // 그 계정을 모르고, 작성자가 '…'로 표시된다. 디렉터리는 정적이 아니다.
        if (!store.accounts[e.message.authorId]) this.swallow(this.refreshAccounts());
        // 새 DM 이 생겼다는 신호는 없다 — 모르는 대화의 글이 오면 목록을 한 번 다시 받는다.
        if (!this.strangerAsked.has(e.message.channelId) && ![...store.channels, ...store.dms].some((c) => c.id === e.message.channelId)) {
          const id = e.message.channelId;
          this.strangerAsked.add(id);
          this.swallow(this.refreshDms().catch(() => { this.strangerAsked.delete(id); }));
        }
        break;
      case 'message.updated': {
        // 같은 id 로 덮어쓰면 upsert 가 제자리 교체한다. 이 이벤트에는 `uiState` 가 없어 앞 행의 ✓ 상태를 지킨다.
        const prev = (store.messages[e.message.channelId] ?? []).find((m) => m.id === e.message.id);
        store.upsertMessages(e.message.channelId, [keepUiState(prev, e.message)]);
        if (e.message.deletedAt && this.dropDmHead(e.message.id)) this.swallow(this.refreshDms());
        evictRefPreview(e.message.id);
        noteThreadRoot(sessionNumber(this), e.message.id, e.message);
        if (store.savedIds.includes(e.message.id)) store.set({ savedEdit: e.message });
        break;
      }
      case 'message.deleted': {
        /**
         * **지우면 수도 줄어야 한다.** 여기서 집계를 되돌리지 않아 `message.created` 만
         * 더하고 아무도 빼지 않았고, 답글을 지운 채널은 다시 받아오기 전까지 없는 답글을
         * 셌다(2026-09-09).
         *
         * 지워질 행에서 재료를 먼저 읽는다 — `removeMessage` 뒤에는 이 메시지가 어느
         * 스레드의 무엇이었는지 알 방법이 없다(삭제 이벤트에는 id 와 채널뿐이다).
         * 스토어에 없으면(아직 안 받아온 채널) 아무것도 하지 않는다: 모르는 것을
         * 짐작해 빼면 맞는 수를 틀리게 만든다.
         */
        const gone = (store.messages[e.channelId] ?? []).find((m) => m.id === e.messageId);
        store.removeMessage(e.channelId, e.messageId);
        // 저장 화면은 글의 사본을 따로 들고 있다 — 이 신호를 받아 본문을 치운다.
        store.set({ goneMessageIds: [...store.goneMessageIds.slice(-199), e.messageId] });
        // 그 앞의 글은 서버가 안다 — 받아 둔 줄로 짐작하지 않고 다시 묻는다.
        if (this.dropDmHead(e.messageId)) this.swallow(this.refreshDms());
        evictRefPreview(e.messageId);
        noteThreadRoot(sessionNumber(this), e.messageId, null);
        if (gone?.threadRootId) {
          store.bumpThreadCounts(e.channelId, gone.threadRootId, -1, countsInReplyTotal(gone));
        }
        // 루트가 사라진 스레드를 계속 열어 두면 답글만 남은 빈 패널에 갇힌다.
        if (store.threadRootId === e.messageId) store.set({ threadRootId: null });
        break;
      }
      case 'thread.plan.changed': {
        // 계획판(P1). 칩은 이벤트 값 그대로(청중 기준). 판은 여기서 받지 않는다 — 루트 행 rev 가 바뀌면 띠(ThreadPlanBand)가 받는다(architect R1).
        const progress = e.rev === null || !e.progress ? null : { ...e.progress, rev: e.rev };
        store.applyThreadPlanProgress(e.channelId, e.rootId, progress);
        // 지워졌으면 들고 있던 판도 버린다(R3) — 다시 세운 판(rev 1)을 옛 판이 가리지 않게.
        if (e.rev === null && store.threadPlans[e.rootId] !== undefined) {
          const { [e.rootId]: _gone, ...rest } = store.threadPlans;
          store.set({ threadPlans: rest });
        }
        break;
      }
      case 'thread.title.changed':
        // 스레드 제목(마이그 250) — 루트가 아직 없으면(안 받은 채널) 무시한다. 다음 목록 읽기가 싣는다.
        store.applyThreadTitle(e.channelId, e.rootId, e.title);
        break;
      case 'thread.status':
        // 상태 리액션(D안) — 서버가 바뀐 순간에만 보낸다. 루트가 아직 없으면(안 받은 채널) 무시한다.
        store.applyThreadStatus(e.channelId, e.rootId, e.statusReaction);
        break;
      case 'reaction.added':
      case 'reaction.removed':
        store.applyReaction(e.channelId, e.messageId, e.emoji, e.accountId, e.type === 'reaction.added');
        // 누른 사람이 처음 보는 계정이면 툴팁에 이름 대신 빈칸이 남는다.
        if (!store.accounts[e.accountId]) this.swallow(this.refreshAccounts());
        break;
      case 'typing.changed': {
        // 서버가 상태 전체를 보낸다 — 더하고 빼는 로직을 두면 두 곳에서 같은 맵을 갱신하게
        // 되고, 그 두 곳이 갈라진다. 여기서는 덮어쓰기만 한다.
        const next = { ...store.typing };
        if (e.accountIds.length) next[e.channelId] = e.accountIds;
        else delete next[e.channelId];
        store.set({ typing: next });
        // 처음 보는 계정이면 이름 대신 아무것도 못 그린다.
        if (e.accountIds.some((id) => !store.accounts[id])) this.swallow(this.refreshAccounts());
        break;
      }
      case 'inbox.updated':
        if (e.accountId === store.me?.id) {
          this.scheduleUnreadRefetch();
          // 선호도 다시 읽는다(#376). 나를 부르는 것이 오면 **서버가** 그 채널의 숨김을
          // 풀기 때문이다(`services/messages.ts` 의 `insertInbox`). 같은 판정을 여기서 다시
          // 구현하면 두 곳이 갈라져 "서버는 풀었는데 사이드바에는 안 보이는" 채널이 생긴다 —
          // 규칙은 서버 한 곳에 두고 이쪽은 결과만 다시 읽는다.
          //
          // **숨긴 채널이 하나도 없으면 읽지 않는다.** 서버가 혼자 바꾸는 값은 `hiddenAt`
          // 하나뿐이라, 숨긴 것이 없으면 다시 읽어도 같은 값이다. 무조건 읽으면 멘션마다
          // 왕복이 하나 늘고, 방금 로컬에 반영한 선호(음소거 해제 등)를 한 박자 늦은 응답이
          // 되돌리는 창이 생긴다 — `channelMute` · `channelNotifyLevel` 회귀선이 그 창을 본다.
          if (Object.values(store.channelPrefs).some((p) => p?.hiddenAt)) {
            this.swallow(this.refreshChannelPrefs());
          }
        }
        break;
      case 'lease.changed':
        this.scheduleLeasesRefetch();
        break;
      case 'presence.snapshot':
        store.set({ online: e.online });
        // 앞 판본은 여기서 러너 자동 기동을 시작했다(#250). 지금은 오퍼레이터가 서버의
        // 배정을 받아 띄운다 — presence 는 화면이 읽을 뿐이다.
        break;
      case 'agent.attention': {
        // 관문에 걸린 턴은 화면에 아무 신호도 남기지 않는다 — 답이 안 올 뿐이다. 사람은
        // [터미널 열기]를 누를 이유조차 모르므로, 앱이 먼저 그 화면을 띄운다.
        const 지금 = store.terminalTarget;
        const 같은자리 = 지금
          && 지금.agentAccountId === e.agentAccountId
          && 지금.channelId === e.channelId
          && 지금.threadRootId === e.threadRootId;
        // 이미 보고 있으면 아무것도 안 한다. 같은 자리를 다시 세우면 xterm 이 다시 붙어
        // 화면이 깜빡이고, 사람이 치고 있던 입력이 끊긴다.
        // 다른 화면이 그 터미널을 덮고 있으면 보고 있는 것이 아니다 — 아래에서 카드를 세운다.
        if (같은자리 && !store.sideCovered) break;
        // 실패 토스트가 아니라 **관문 카드**로 세운다(2026-10-09 A안). 아래에서 터미널을
        // 자동으로 열면 `set({ terminalTarget })` 이 이 카드를 곧바로 내린다 — 이미 열린
        // 터미널 위에 "터미널에서 기다립니다"를 겹쳐 말하지 않는다.
        store.raiseGate({
          sessionId: e.sessionId,
          agentAccountId: e.agentAccountId,
          agentHandle: e.agentHandle,
          ...(e.claudePoolRank !== undefined ? { claudePoolRank: e.claudePoolRank } : {}),
          ...(e.claudeAccountRank !== undefined ? { claudeAccountRank: e.claudeAccountRank } : {}),
          channelId: e.channelId,
          threadRootId: e.threadRootId,
        });
        // **사람이 보던 화면을 빼앗지 않는다.** 다른 스레드의 터미널을 보고 있다면 그
        // 사람은 지금 다른 것을 하는 중이고, 카드가 그것을 알린다.
        // 스레드 루트가 없으면 열 자리 자체가 없다(`terminalTarget` 은 스레드를 가리킨다).
        if (지금 || !e.threadRootId) break;
        // **사람이 안 보는 앱은 열지 않는다**(2026-10-25). 터미널을 연다는 것은 attach 이고, 서버는 마지막 attach 에게
        // 입력 차례를 준다. 같은 사람의 앱이 둘(오퍼레이터가 도는 기기 + 원격으로 보는 기기)이면 아무도 안 보는 쪽이
        // 자동으로 붙어 차례를 가져가고, 사람이 보는 쪽은 「읽기 전용 — 다른 창이 입력 중」이 되어 권한 확인에 답하지
        // 못했다(러너 로그: 그 세션 뷰어 0→1→2). 포커스가 없으면 위의 관문 카드만 남긴다 — 돌아오면 카드에서 연다.
        if (!anyAppWindowFocused()) break;
        store.set({
          terminalTarget: {
            agentAccountId: e.agentAccountId,
            channelId: e.channelId,
            threadRootId: e.threadRootId,
          },
        });
        break;
      }
      case 'agent.attention.cleared':
        // 부른 세션이 끝났다 — 카드와 턴 줄의 ⌨ 표시를 내린다. 낡은 서버는 이것을 안
        // 보내므로 그때 카드는 [나중에]나 터미널 열기로만 내려간다.
        store.clearGate(e.sessionId);
        break;
      case 'presence.changed': {
        const cur = new Set(this.store.getState().online);
        if (e.online) cur.add(e.accountId); else cur.delete(e.accountId);
        store.set({ online: [...cur] });
        break;
      }
      case 'status.changed':
        // presence 와 **다른 자리**를 갱신한다. 여기서 online 을 손대면 사람이 상태를
        // 바꿨을 뿐인데 연결 표시가 흔들린다 — 두 사실을 분리한 이유가 무너진다.
        store.applyStatus(e.accountId, e.status, e.statusText);
        // 아직 못 본 계정이면 상태만 와도 이름을 그리지 못한다.
        if (!store.accounts[e.accountId]) this.swallow(this.refreshAccounts());
        break;
      case 'avatar.changed':
        store.applyAvatar(e.accountId, e.avatarAttachmentId);
        if (!store.accounts[e.accountId]) this.swallow(this.refreshAccounts());
        break;
      case 'workspace.icon.changed':
        // 바이트가 아니라 신호만 온다 — 다시 받는다.
        this.swallow(this.refreshWorkspaceIcon());
        break;
      case 'grant.changed':
        // 역할·전역 권한이 바뀌었다(서버 `grantRoutes.ts` — grant 주기·거두기·역할 변경이 모두 이 신호다).
        // **나**면 `/auth/me` 를 다시 읽는다 — 화면 게이트(`hasCapability`)가 그 `capabilities` 를 보므로,
        // 안 읽으면 권한을 받은 사람이 앱을 껐다 켤 때까지 [+ 만들기]를 못 본다. 사람 계정이면 디렉터리의
        // `role` 도 낡으므로 다시 읽는다. 에이전트 계정의 grant(머지·API 등)는 그 화면이 따로 읽는다.
        if (e.accountId === store.me?.id) this.swallow(this.refreshMe());
        if (store.accounts[e.accountId]?.kind === 'human') this.swallow(this.refreshAccounts({ force: true }));
        break;
      case 'account.handle_changed':
        store.applyHandle(e.accountId, e.newHandle);
        if (!store.accounts[e.accountId]) this.swallow(this.refreshAccounts());
        break;
      case 'channel.created':
        // 새 채널을 목록에 추가한다. public 은 전원에게 오고, private 은 멤버에게만 온다.
        // 이미 있으면 무시(upsert 가 아니라 adds 를 쓴다).
        if (!store.channels.some((c) => c.id === e.channel.id)) {
          store.set({ channels: [...store.channels, e.channel] });
        }
        break;
      case 'channel.updated':
        // 목록에 있으면 교체하고, **없으면 넣는다.** private→public 전환이 그 경우다:
        // 그때까지 목록에 없던 사람에게도 이벤트가 오는데(이제 볼 수 있으므로) 교체만
        // 하면 아무 일도 일어나지 않아, 새로 열린 채널이 새로고침 전까지 보이지 않는다.
        store.set({
          channels: store.channels.some((c) => c.id === e.channel.id)
            ? store.channels.map((c) => (c.id === e.channel.id ? e.channel : c))
            : [...store.channels, e.channel],
        });
        break;
      case 'channel.deleted':
        // 채널을 목록에서 제거한다. 보고 있던 채널이면 선택을 비우고 안내를 보인다.
        {
          const wasActive = store.activeChannelId === e.channelId;
          refreshThreadRoots(sessionNumber(this), e.channelId);
          store.set({
            channels: store.channels.filter((c) => c.id !== e.channelId),
            // 받아 둔 줄도 버린다(security n5) — 남기면 인박스·링크로 지워진 채널의 본문이 다시 선다.
            // 내가 **비공개** 채널에서 빠진 것도 이 길이다: 서버는 그 사람에게 `member_removed` 가 아니라
            // `channel.deleted` 를 그 사람에게만 보낸다(server `channelRoutes.ts` 내보내기·비공개 전환).
            // 공개 채널에서 빠진 것은 이 이벤트가 오지 않으므로 줄이 남는다 — 빠져도 읽을 수 있다.
            ...this.dropChannelRows(e.channelId),
            ...(wasActive ? { activeChannelId: null, threadRootId: null } : {}),
          });
          if (wasActive) store.pushNotice(this.t()('notice.channelDeleted'));
        }
        break;
      case 'saved.changed':
        // 담기 상태가 바뀌면 사이드바의 "Saved N" 을 갱신한다(#219). 열려 있는 저장 칸도
        // 맞춘다(`noteSavedChange`) — 다른 기기에서 담거나 옮긴 것도 이 길로 온다.
        if (e.accountId === store.me?.id) {
          this.noteSavedChange(e.messageId, e.state);
          this.swallow(this.loadSavedSummary());
        }
        break;
      case 'channel.member_added':
      case 'channel.member_removed':
        // 멤버 집합이 바뀌었다(#300). 이미 들고 있는 채널의 멤버 목록만 다시 받는다 —
        // 들고 있다는 것은 멤버 패널이나 사이드바가 그것을 그리고 있다는 뜻이고, 안 들고
        // 있는 채널까지 받으면 남이 사람을 옮길 때마다 안 보는 채널의 조회가 폭주한다.
        // 목록 자체가 생기거나 사라지는 일은 같이 오는 channel.created/deleted 가 맡는다.
        if (store.channelMembers[e.channelId]) {
          this.swallow(this.loadChannelMembers(e.channelId));
        }
        break;
      case 'handle_group.changed':
        // 집합 목록과 구성원 수를 갱신한다(#300).
        this.swallow(this.refreshAccounts({ force: true }));
        break;
      case 'thread.turns.changed':
        // R1 — 값 없는 신호다. 그 스레드를 보고 있는 띠(`useThreadTurns`)와 돌고 있는 일의 수(`useWorkingAgents`)가 다시 읽는다.
        notifyThreadTurnsChanged(e.rootId);
        notifyVisibleTurnsChanged(this);
        // 여기서 돌던 턴이 일을 맡기고 끝났을 수 있다.
        notifyElsewhereChanged(e.rootId);
        break;
      case 'thread.progress.changed':
        // 이 스레드가 맡긴 일의 턴이 다른 스레드에서 시작했거나 끝났다. 값 없는 신호다 — 그 스레드와 그 채널의 목록이 다시 읽는다.
        notifyElsewhereChanged(e.rootId, e.channelId);
        break;
      case 'thread.agent_model.changed':
        this.applyThreadAgentModel(e.threadRootId, e.agentId, e.row);
        break;
      case 'agent_team.changed':
        // 팀 목록과 팀원 수를 갱신한다(#172). 집합과 **같은 경로**를 탄다 — 둘이 한
        // 응답에 오므로(`GET /accounts`) 여기서 따로 부를 것이 없고, 따로 부르면 두
        // 조회가 서로 다른 순간의 디렉터리를 보고 스토어를 반쪽씩 덮는다.
        this.swallow(this.refreshAccounts({ force: true }));
        break;
      case 'link_preview.ready':
        // 카드가 준비됐다는 신호만 남긴다(#215). 내용은 그 URL 을 그리는 컴포넌트가
        // 스스로 읽는다 — 지금 화면에 없는 URL 의 카드를 미리 받아 둘 이유가 없다.
        store.set({ linkPreviewReadyAt: { ...store.linkPreviewReadyAt, [e.url]: Date.now() } });
        break;
      /**
       * 워크스페이스 스킬(#311). 제안·승인·비활성을 받으면 **신호만** 올린다 —
       * 열려 있는 스킬 설정 화면이 그것을 보고 목록을 다시 읽는다.
       *
       * 이벤트가 실어 온 `skill` 을 스토어에 넣지 않는 이유: 목록은 서버에 하나뿐이고,
       * 여기서 한 건만 끼워 넣으면 그 사이 다른 admin 이 한 승인이 화면에서 사라진다.
       * 신호를 받고 통째로 다시 읽는 쪽이 언제나 서버와 같다.
       */
      case 'skill.proposed':
      case 'skill.approved':
      case 'skill.disabled':
        store.set({ skillsRevision: store.skillsRevision + 1 });
        break;
      /** 오퍼레이터 목록(과 그 버전)을 다시 읽으라는 신호 — 러너 버전 칩의 기준이 따라온다. */
      case 'operator.changed':
        store.set({ operatorsRevision: store.operatorsRevision + 1 });
        break;
      /** 내 기기의 사용량·「사용량 올리기」·안내 확인·새로고침이 바뀌었다. 무엇이 바뀌었는지 보지 않고 다시 읽게만 한다(기기 id 가 없을 수도 있다). */
      case 'usage.changed':
        store.set({ usageRevision: store.usageRevision + 1 });
        break;
    }
  }

  /**
   * 배지를 올린다. 보고 있는 채널과 내가 쓴 것은 올리지 않는다 — 열려 있는 채널에 배지가
   * 뜨면 배지가 "가봐야 할 곳"이라는 뜻을 잃고, 자기 발화에 배지가 뜨면 더 무의미하다.
   *
   * 채널 칸이 접혀 있으면(`channelFolded`) 활성 채널도 보고 있는 것이 아니다 — 올린다. 열려서 **보이는** 그 스레드의 답글만 뺀다.
   */
  private bumpUnread({ channelId, authorId, threadRootId }: MessageRow): void {
    const store = this.store.getState();
    if (authorId === store.me?.id) return;
    if (channelId === store.activeChannelId) {
      if (!store.channelFolded || (threadRootId && threadRootId === store.threadRootId && !store.sideCovered)) return;
      this.foldedUnread = { channelId, navGen: this.navGen };
    }
    const cur = store.reads[channelId] ?? { lastReadSeq: 0, unread: 0 };
    store.set({ reads: { ...store.reads, [channelId]: { ...cur, unread: cur.unread + 1 } } });
  }

  /** 접힌 동안 활성 채널에 안 읽은 수를 올렸다 — 채널이 다시 보이면 읽음으로 한다. */
  private foldedUnread: { channelId: string; navGen: number } | null = null;

  /** 메인 창의 채널 칸이 접히거나 다시 보인다(`Workspace`). */
  setChannelFolded(folded: boolean): void {
    this.store.getState().set({ channelFolded: folded });
    if (folded) return;
    const held = this.foldedUnread;
    this.foldedUnread = null;
    // 그사이 채널을 열었으면(`navGen`) 그 열기가 구분선을 얼리고 읽음 처리한다 — 먼저 지우면 구분선이 사라진다.
    if (held && held.navGen === this.navGen) this.markWindowRead(held.channelId);
  }

  /**
   * `GET /dms` 와 그것을 보낸 차례. 응답이 오는 사이 지워진 글은 빼고 준다 — 스냅숏은 지우기 전 것일 수 있다.
   * 뺀 글이 있으면 `emptied` 다.
   */
  private async fetchDms(): Promise<{ next: Pick<AppState, 'dms' | 'dmsAsOf'>; emptied: boolean }> {
    const dmsAsOf = this.store.getState().liveMark();
    const dms = await this.api.dms();
    const { goneMessageIds, messages } = this.store.getState();
    const gone = (dm: DmView, id: string) => goneMessageIds.includes(id)
      || messages[dm.id]?.some((m) => m.id === id && m.deletedAt);
    const stale = new Set(dms.filter((dm) => dm.lastMessage && gone(dm, dm.lastMessage.id)));
    return { next: { dmsAsOf, dms: dms.map((dm) => (stale.has(dm) ? { ...dm, lastMessage: null } : dm)) }, emptied: stale.size > 0 };
  }

  /** DM 목록을 다시 받는다. 나중에 보낸 것이 먼저 닿았으면 늦게 온 옛 응답은 버린다. */
  private async refreshDms(again = true): Promise<void> {
    const n = ++this.dmsSent;
    const { next, emptied } = await this.fetchDms();
    if (this.stopped || n < this.dmsLanded) return;
    this.dmsLanded = n;
    this.clearDmsRetry();
    this.store.getState().set(next);
    // 마지막 글이 빠져 빈 줄이 생겼으면 그 앞의 글을 한 번 더 묻는다. 뒤에 보낸 것이 있으면 그것이 가져온다.
    if (emptied && again && n === this.dmsSent) await this.refreshDms(false);
  }

  private clearDmsRetry(): void {
    if (this.dmsRetryTimer) { clearTimeout(this.dmsRetryTimer); this.dmsRetryTimer = null; }
  }

  /** 소켓이 열릴 때의 목록 받기. 실패하면 있던 목록을 두고 잠시 뒤 **한 번만** 더 받는다 — 옛 글이 오래 남지 않게. */
  private async refreshDmsOnOpen(): Promise<void> {
    this.clearDmsRetry();
    try {
      await this.refreshDms();
    } catch {
      if (this.stopped) return;
      this.clearDmsRetry();
      this.dmsRetryTimer = setTimeout(() => {
        this.dmsRetryTimer = null;
        this.swallow(this.refreshDms());
      }, DMS_RETRY_MS);
    }
  }

  /** 지운 글이 DM 목록의 마지막 글이면 곧바로 치운다. 그 글이 있었으면 `true`. */
  private dropDmHead(messageId: string): boolean {
    const { dms, set } = this.store.getState();
    if (!dms.some((d) => d.lastMessage?.id === messageId)) return false;
    set({ dms: dms.map((d) => (d.lastMessage?.id === messageId ? { ...d, lastMessage: null } : d)) });
    return true;
  }

  private async reconcile(reconnected: boolean): Promise<void> {
    if (reconnected) refreshThreadRoots(sessionNumber(this));
    const { activeChannelId, messages } = this.store.getState();
    // 끊긴 사이 DM 에 온·고친·지운 글은 소켓으로 오지 않는다 — DM 목록의 마지막 글을 다시 받는다. 아래의 다른
    // 맞추기가 실패해도 받도록 먼저 보낸다. 첫 연결에서도 받는다 — 기동 묶음의 목록을 받은 뒤 소켓이 열리기 전에
    // 지운 글은 신호가 오지 않는다.
    const dms = this.refreshDmsOnOpen();
    // 첫 페이지가 아직 오지 않은 채널은 건너뛴다 — 그 응답이 최신 창을 덮는다. 여기서 since=0 으로
    // 따로 받으면 기동 직후(복원 채널의 미리 받기보다 소켓이 먼저 열릴 때) 같은 채널에 200행 요청이
    // 하나 더 나가 느린 경로에서 대역을 나눠 쓴다(#1223 S2).
    // 건너뛴 채널은 **표시해 둔다**(#1223 F1). 첫 페이지 스냅숏과 소켓 구독 사이에 올라온 글은 그
    // 응답에도 소켓에도 없다 — 첫 페이지를 넣은 뒤 증분을 한 번 받아 그 틈을 메운다(보통 빈 응답).
    for (const id of Object.keys(this.store.getState().firstPageLoading)) this.reconcileAfterFirstPage.add(id);
    for (const id of this.prefetchedPages.keys()) this.reconcileAfterFirstPage.add(id);
    if (activeChannelId && !this.loadedChannels.has(activeChannelId)) this.reconcileAfterFirstPage.add(activeChannelId);
    if (activeChannelId && this.loadedChannels.has(activeChannelId) && !this.prefetchedPages.has(activeChannelId)) {
      const maxSeq = Math.max(0, ...(messages[activeChannelId] ?? []).map((m) => m.seq));
      // 끊긴 사이의 글을 **끝까지** 받는다 — 한 페이지로 자르면 받은 구간이 틈을 품는다(`pullSince`).
      await this.pullSince(activeChannelId, maxSeq);
      // 증분은 새 줄만 준다 — 끊긴 사이 **이미 있던 줄**에 붙은 반응·답글 수는 최신 페이지를 다시 받아야 온다.
      if (reconnected) await this.refreshLatestPage(activeChannelId);
    }
    // 보고 있지 않던 채널도 같은 사이를 지났다 — 다시 열 때 받는다(지금 다 받으면 붙자마자 채널 수만큼 묻는다).
    if (reconnected) for (const id of this.loadedChannels) if (id !== activeChannelId) this.staleSinceReconnect.add(id);
    // **열려 있는 스레드는 통째로 다시 받는다** (2026-10-12). 위 증분은 끊긴 사이의 **새** 답글만
    // 준다 — 끊긴 동안 연 스레드에서 받지 못했던 옛 답글(뿌리만 손에 있던 경우)과 끊긴 사이 고치거나
    // 지운 줄은 seq 가 그 아래라 오지 않는다. 그 스레드는 사람이 지금 보고 있는 것이므로 기다리지
    // 않고 한 번 더 묻는다(다른 갱신을 막지 않는다).
    // 맞추기가 끝났다고 말하려면(`link` 의 `resyncing` 을 걷으려면) 이것도 끝나야 한다 — 같이 내고 끝에서
    // 기다린다. 실패는 맞추기 실패로 치지 않는다(그 스레드 하나의 일이다).
    const openRoot = this.store.getState().threadRootId;
    const thread = activeChannelId && openRoot
      ? this.refreshOpenThread(activeChannelId, openRoot).catch(() => undefined)
      : null;
    await this.refreshUnread();
    this.store.getState().set({ leases: await this.api.leases() });
    await dms;
    await thread;
  }

  /** 한 채널의 받아 둔 줄과 그 페이지 표지를 뺀 조각(security n5). */
  private dropChannelRows(channelId: string): Pick<AppState, 'messages' | 'hasMore'> {
    const { messages, hasMore } = this.store.getState();
    const { [channelId]: _m, ...restMessages } = messages;
    const { [channelId]: _h, ...restHasMore } = hasMore;
    return { messages: restMessages, hasMore: restHasMore };
  }

  /** 재접속 때 열린 스레드의 최신 페이지를 다시 받는다. 그 사이 사람이 다른 곳으로 갔으면 버린다. */
  private async refreshOpenThread(channelId: string, rootId: string): Promise<void> {
    const here = () => {
      const now = this.store.getState();
      return now.activeChannelId === channelId && now.threadRootId === rootId;
    };
    let page;
    try {
      page = await this.messagesPage(channelId, { thread: rootId, limit: Controller.SINCE_PAGE_LIMIT });
    } catch (e) {
      if (!here()) throw e;
      const status = e instanceof ApiError ? e.status : 0;
      // 끊긴 사이 채널이 지워졌거나 비공개 채널에서 빠졌다 — 받아 둔 줄을 남기지 않는다(security n4,
      // `openThread` 의 F1 과 같은 판정).
      if (status === 403 || status === 404) {
        this.store.getState().set({ threadRootId: null, threadFetch: null });
        this.store.getState().pushNotice(this.t()(status === 404 ? 'notice.threadGone' : 'notice.messageForbidden'));
        return;
      }
      this.markThreadUnfetched(rootId);
      throw e;
    }
    if (!here()) return;
    this.applyThreadLatest(channelId, rootId, page);
    if (this.store.getState().threadFetch?.rootId === rootId) this.store.getState().set({ threadFetch: null });
    // 끊긴 사이 흔적까지 사라진 스레드 — 패널을 닫고 까닭을 말한다(`openThread` 의 같은 판정).
    if (page.messages.length === 0) {
      this.store.getState().set({ threadRootId: null });
      this.store.getState().pushNotice(this.t()('notice.threadGone'));
    }
  }

  /** 열린 스레드를 서버에서 못 받았다고 적는다(시안 ②④⑥). 소켓이 붙어 있으면 「응답 없음」이다. */
  private markThreadUnfetched(rootId: string): void {
    this.store.getState().set({
      threadFetch: { rootId, reason: this.store.getState().connected ? 'noResponse' : 'offline' },
    });
  }

  /** 스레드 패널의 [다시 시도](시안 ⑥). 열린 스레드를 한 번 더 받는다 — 실패는 패널이 계속 말한다. */
  retryThread(): Promise<void> {
    const { activeChannelId, threadRootId } = this.store.getState();
    if (!activeChannelId || !threadRootId) return Promise.resolve();
    return this.refreshOpenThread(activeChannelId, threadRootId).catch(() => undefined);
  }

  /** 미지의 작성자가 연달아 오면 요청이 폭주하므로, 진행 중인 조회 하나에 합류시킨다. */
  private accountsInFlight: Promise<void> | null = null;
  private lastAccountsRefresh = 0;
  private static readonly ACCOUNTS_REFRESH_INTERVAL_MS = 5_000;
  /**
   * 나간 순서와 **적용된 순서**를 재는 두 번호. 아래 `force` 가 진행 중인 조회를
   * 앞지를 수 있게 된 순간부터, 두 응답이 겹쳐 도착할 수 있다 — 늦게 온 낡은 응답이
   * 새 것을 덮으면 이 함수가 고치려는 그 상태(스토어가 옛 디렉터리를 든다)로 되돌아간다.
   */
  private accountsSeq = 0;
  private accountsAppliedSeq = 0;

  /**
   * 디렉터리를 다시 읽는다.
   *
   * ## `force` 는 **진행 중인 조회에 합류하지 않는다**
   *
   * 합류는 스로틀과 같은 목적으로 있다 — 미지의 작성자가 연달아 오면 같은 조회가 폭주하고,
   * 그때는 이미 나간 것 하나로 충분하다. **`force` 는 그 경우가 아니다:** 사람이 방금
   * 팀을 만들었거나(`AgentsSettings::reloadTeams`) 서버가 바뀌었다고 알려 온 것이고
   * (`agent_team.changed`·`handle_group.changed`), 진행 중인 조회는 **그 사건이 일어나기
   * 전에 시작된 것**이라 새 팀이 실려 있을 리가 없다. 앞 판은 `??=` 하나로 둘을 같이
   * 처리해서, 갱신을 부른 그 순간 다른 조회가 떠 있으면 `force` 가 조용히 무력화됐다 —
   * 만든 팀이 격자에 안 나타나고 다음 갱신까지 그대로 남는다.
   *
   * 그래서 `force` 는 늘 새 요청을 낸다. 대신 겹쳐 도착하는 응답의 순서를 **번호로**
   * 지킨다(위 두 필드): 먼저 나간 응답이 나중에 도착해도 새 것을 덮지 못한다.
   */
  refreshAccounts(opts: { force?: boolean } = {}): Promise<void> {
    const now = Date.now();
    if (!opts.force) {
      if (now - this.lastAccountsRefresh < Controller.ACCOUNTS_REFRESH_INTERVAL_MS) {
        return Promise.resolve();
      }
      if (this.accountsInFlight) return this.accountsInFlight;
    }
    this.lastAccountsRefresh = now;
    const seq = ++this.accountsSeq;
    const inFlight = this.api
      .accounts()
      .then(({ accounts, groups, teams }) => {
        // 나보다 뒤에 나간 응답이 이미 적용됐으면 아무것도 하지 않는다.
        if (seq < this.accountsAppliedSeq) return;
        this.accountsAppliedSeq = seq;
        this.store.getState().set({
          accounts: Object.fromEntries(accounts.map((a) => [a.id, a])),
          groups,
          // `?? null` 인 이유는 `start()` 의 같은 자리 주석에 있다.
          teams: teams ?? null,
        });
      })
      // 합류시킬 대상은 **가장 최근에 나간 것**이다 — 늦게 끝난 옛 요청이 그 자리를
      // 비우면, 아직 도는 새 요청이 있는데도 다음 호출이 또 하나를 낸다.
      .finally(() => { if (this.accountsInFlight === inFlight) this.accountsInFlight = null; });
    this.accountsInFlight = inFlight;
    return inFlight;
  }

  /**
   * 알림 수준이 `all` 인 채널의 **일반 새 메시지**를 알린다(#224).
   *
   * `announceNewMentions` 와 나뉘어 있는 이유는 재료가 다르기 때문이다: 저쪽은 서버가 만든
   * `InboxEntry`(나를 부른 것)를 순회하고, 이쪽은 그 목록에 아예 오르지 않는 평범한 메시지를
   * 다룬다. `mentions` 는 "나를 부른 것만"이므로 여기서 걸러지고, `none` 도 마찬가지다.
   *
   * 여기서는 `announced` 같은 '지나간 것' 기록이 필요 없다. 이 경로는 소켓 이벤트 하나당
   * 한 번 도는 것이라 다시 훑는 일이 없다 — 한꺼번에 터질 목록 자체가 존재하지 않는다.
   * 되훑는 쪽(`announceNewMentions`)에만 그 기록이 있다.
   */
  /**
   * 계정 관문 실패면 **계정당 한 번** 알리고 `true`(이 메시지는 다른 알림으로 다시 울리지 않는다).
   * 관문이 아니면 `false` — 호출자가 평소대로 알린다. 받는 사람은 서버가 정한 차례 주인뿐이다(#1039).
   */
  private async announceAccountGate(row: MessageRow): Promise<boolean> {
    const failure = readFailureMeta(row.meta);
    // 폴더 신뢰(`folder_trust`)도 같은 결의 관문이다 — 순번이 없으니 제목은 그 확인의 이름이다.
    const folderTrust = failure?.code === 'folder_trust';
    if (failure?.code !== 'account_gate' && !folderTrust) return false;
    const store = this.store.getState();
    this.notifiedMessages.add(row.id);
    // 나에게 온 차례가 아니면 울리지 않는다(채널을 `all` 로 둔 다른 사람에게는 남의 관문이다).
    if (!store.me || failure.awaitingAccountId !== store.me.id) return true;
    if (!usePrefsStore.getState().notifications.enabled) return true;
    // 이름은 오지 않는다(칩 ②) — 순번 칩 글로 부르고, 없으면 「계정」 자리 없이 에이전트로 묶는다.
    const chip = isAccountRank(failure.claudeAccountRank)
      ? accountChipOf(this.t(), isPoolRank(failure.claudePoolRank) ? failure.claudePoolRank : null, failure.claudeAccountRank)
      : null;
    const label = chip?.label ?? null;
    // 열쇠는 (에이전트, 이름표) — 이름표만 쓰면 다른 에이전트의 같은 이름표가 서로를 삼킨다.
    const key = `${row.authorId}\u0000${label ?? ''}`;
    const at = Date.now();
    const last = this.gateNotifiedAt.get(key);
    if (last !== undefined && at - last < GATE_NOTIFY_WINDOW_MS) return true;
    const recent = (this.gateNotifiedByAgent.get(row.authorId) ?? []).filter((t) => at - t < GATE_NOTIFY_WINDOW_MS);
    if (recent.length >= GATE_NOTIFY_PER_AGENT) return true;
    this.gateNotifiedAt.set(key, at);
    this.gateNotifiedByAgent.set(row.authorId, [...recent, at]);
    const author = store.accounts[row.authorId]?.handle;
    await this.notifier.notify({
      // 원문(조직 설정 값)은 싣지 않는다 — 계정 이름표와 에이전트만.
      // 사람이 읽는 말이라 사전을 지난다(designer #1053 F3) — 한국어 화면에 영어 알림이 뜨지 않게.
      // 순번이 없으면 꼬리 없는 제목(designer #1978-2) — ko 「· 에이전트」 꼬리는 본문과 겹쳤다.
      title: (folderTrust ? this.t()('gate.folderTrust.title')
        : label ? this.t()('gate.notify.title', { account: label }) : this.t()('gate.notify.titleNoAccount')) + this.communitySuffix(),
      // handle 을 모르면 `@…` 대신 "에이전트가"로 떨어진다(designer #1053 nit).
      body: folderTrust
        ? (author ? this.t()('gate.folderTrust.notifyBody', { agent: author }) : this.t()('gate.folderTrust.notifyBodyNoAgent'))
        : author ? this.t()('gate.notify.body', { agent: author }) : this.t()('gate.notify.bodyNoAgent'),
      target: this.notificationTarget(row.id),
    });
    return true;
  }

  /** 알림 제목의 글쓴이. 지운 계정은 부를 수 없으니 `@` 없이 적는다. 모르는 계정이면 null. */
  private notifyName(a: AccountName | undefined): string | null {
    if (!a) return null;
    return a.deleted ? shownHandle(a, this.t()) : `@${a.handle}`;
  }

  private async announceNewMessage(message: MessageRow): Promise<void> {
    const store = this.store.getState();
    // 내가 쓴 것은 알리지 않는다. 보고 있는 창에도 띄우지 않는다 — 배지가 그 일을 한다.
    // 「보고 있다」는 앱 창 중 **하나라도** 포커스일 때다(새 창, `anyAppWindowFocused`).
    if (message.authorId === store.me?.id || anyAppWindowFocused()) return;
    if (await this.announceAccountGate(message)) return;
    /**
     * 진행 한 줄·대기 줄은 알리지 않는다(2026-09-09). 채널을 `all` 로 둔 것은 **오가는
     * 말**을 다 받겠다는 뜻이지, 에이전트가 일하는 동안 남기는 상태 표시까지 받겠다는
     * 뜻이 아니다 — 화면도 그것을 말풍선이 아니라 `ProgressRow`·`WakeRow` 로 그린다.
     *
     * 서버가 같은 종류로 `thread_reply`·`dm` inbox 를 만들지 않게 됐지만(`postMessage`),
     * 이 경로는 inbox 를 거치지 않고 **소켓 이벤트에서 바로** 알린다. 그래서 판정이
     * 여기에도 필요하다 — 기준은 `countsAsReply` 한 문장으로 같다.
     */
    if (!countsAsReply(message.kind)) return;
    if (notifyLevelOf(store.channelPrefs[message.channelId]) !== 'all') return;
    // 이 채널을 `all` 로 둔 것이 옵트인이지만, 기기 전체 스위치는 여전히 위에 있다.
    const prefs = usePrefsStore.getState().notifications;
    if (!prefs.enabled) return;
    // 멘션 경로가 이미 알렸으면 두 번 울리지 않는다.
    if (this.notifiedMessages.has(message.id)) return;

    const channel = store.channels.find((c) => c.id === message.channelId);
    const dm = store.dms.find((d) => d.id === message.channelId);
    const where = channel
      ? `#${channel.name}`
      : dm
        ? dm.memberIds.filter((id) => id !== store.me?.id).map((id) => shownHandle(store.accounts[id], this.t())).join(', ')
        : 'Harkroom';
    // 시스템 줄의 author 는 말한 사람이 아니다(시스템 줄 C안 c4) — 알림 제목에 그 이름을 달지 않는다.
    const author = message.kind === 'system' ? null : this.notifyName(store.accounts[message.authorId]);

    this.notifiedMessages.add(message.id);
    await this.notifier.notify({
      title: `${author ? `${author} ` : ''}posted in ${where}`.trim() + this.communitySuffix(),
      // 미리보기를 끄면 제목(누가·어디서)은 남기고 대화 내용만 뺀다 — 멘션 알림과 같은 규칙이다.
      // 본문은 `displayBody` 를 지난다(#329) — 시스템 메시지는 자리표시자를 갖고 있어
      // 원본을 그대로 실으면 OS 알림에만 그 글자가 뜬다.
      body: prefs.showPreview ? displayBody(message, store.accounts, store.groups, store.teams ?? []) : 'New message',
      // 눌렀을 때 갈 곳(#542). 제목의 `where` 는 사람이 읽는 문자열이고, 이동에는 id 를 쓴다.
      target: this.notificationTarget(message.id),
    });
  }

  /** 새로 들어온 미읽음을 OS 알림으로 알린다. 보고 있는 창에는 띄우지 않는다 — 배지가 그 일을 한다. */
  private async announceNewMentions(): Promise<void> {
    // `groups`·`teams`: 알림 미리보기의 집합·팀 토큰을 이름으로 되돌린다(#845).
    const { unread, me, channels, dms, accounts, messages, channelPrefs, groups, teams } = this.store.getState();
    if (anyAppWindowFocused()) {
      // 포커스 중에는 알리지 않되, 본 것으로 처리해 나중에 뒤늦게 터지지 않게 한다.
      for (const e of unread) this.announced.add(e.id);
      return;
    }

    const prefs = usePrefsStore.getState().notifications;
    /**
     * 두 표는 **총체(total)여야 한다** — `Record<InboxEntry['reason'], …>` 로 못 박는 이유가
     * 그것이다. 사유가 늘 때 표를 빠뜨리면 `wanted[reason]` 이 undefined(falsy)라 알림이
     * 조용히 사라지거나, `label[reason]` 이 undefined 라 "undefined #ch" 가 나간다.
     * 타입이 그 자리에서 컴파일을 세우면 새 사유를 넣는 사람이 이 결정을 마주한다.
     *
     * `wake` 는 에이전트가 **자기에게** 건 대기다(마이그레이션 040). 사람의 inbox 에는
     * 오지 않지만, 온다 해도 알리지 않는다 — 사람에게 온 말이 아니고, 화면에는 이미
     * 대기 줄로 보인다(WakeRow). 남의 기다림이 내 밤을 깨울 이유가 없다.
     *
     * `ask_answered` 도 같다(마이그레이션 043): 에이전트가 낸 선택지에 **사람이** 답한
     * 것을 그 에이전트에게 알리는 사유다. 답한 사람은 방금 자기가 누른 것이라 알림이
     * 필요 없고, 다른 사람에게는 남의 대화다.
     */
    const label: Record<InboxEntry['reason'], string> = {
      mention: 'mentioned you in', thread_reply: 'replied in a thread in', dm: 'messaged you in',
      wake: 'is waiting in', ask_answered: 'got an answer in', ask_closed: 'got no answer in',
      /**
       * `team_mention` 은 **에이전트에게만 가는 사유**다(047) — 팀에는 에이전트만 들고
       * (`not_an_agent`) 팀장은 그 팀원 중 하나이므로, 사람의 inbox 에는 이 사유가 오지
       * 않는다. 그래도 표를 채우는 이유는 위 문단이 말한 그대로다: 총체가 아니면 새 사유가
       * `undefined` 로 새어 "undefined #ch" 를 내보낸다.
       *
       * 알리지 않는(`wanted: false`) 이유는 `wake`·`ask_answered` 와 같다 — 사람에게 온
       * 말이 아니다. 사람이 팀을 부른 그 발화 자체는 팀장의 일이고, 부른 사람에게는 이미
       * 자기가 쓴 말이다.
       */
      team_mention: 'called your team in',
      /**
       * 위임 사유 둘도 **에이전트에게만 가는 것**이다(050) — 팀에는 에이전트만 들고
       * 위임은 팀장과 팀원 사이의 말이다. 그래도 표를 채우는 이유는 위 문단 그대로다:
       * 총체가 아니면 새 사유가 `undefined` 로 새어 "undefined #ch" 를 내보낸다.
       */
      team_delegated: 'handed you work in',
      delegation_done: 'got results in',
      delegation_followup: 'got an update in',
      delegation_update: 'got an update in',
      // 부름 재설계의 새 이름 — 옛 이름과 같은 말(서버가 새 이름을 쓰기 전에 먼저 받는다).
      call_received: 'handed you work in',
      call_done: 'got results in',
      call_followup: 'got an update in',
      call_update: 'got an update in',
    };
    const wanted: Record<InboxEntry['reason'], boolean> = {
      mention: prefs.mention, thread_reply: prefs.threadReply, dm: prefs.dm,
      wake: false, ask_answered: false, ask_closed: false, team_mention: false,
      team_delegated: false, delegation_done: false, delegation_followup: false,
      delegation_update: false,
      call_received: false, call_done: false, call_followup: false, call_update: false,
    };

    for (const e of unread) {
      if (e.readAt || this.announced.has(e.id)) continue;
      // 끈 알림도 여기서 '지나간 것'으로 표시한다 — 아니면 사용자가 알림을 켜는 순간
      // 그동안 쌓인 것이 한꺼번에 터진다. 포커스 분기와 같은 이유다.
      this.announced.add(e.id);
      // 채널 알림 수준(#224). **`none` 이면 멘션도 알리지 않는다** — #229 가 "음소거는
      // 멘션·DM도 예외가 아니다"로 갔고, 세분화가 생긴 지금 그 결정을 **명시적으로
      // 유지한다**: 덜 받고 싶은 사람에게는 `mentions` 라는 자리가 따로 생겼으므로
      // `none` 을 고른 것은 정말로 전부 끄겠다는 뜻이다. `mutedAt` 은 보지 않는다 —
      // 같은 질문에 두 컬럼이 답하면 한쪽만 고치는 사고가 난다.
      //
      // 건너뛰기 전에 위에서 이미 '지나간 것'으로 적었다. 그 순서가 중요하다: 나중에
      // 수준을 올리는 순간 그동안 묶여 있던 알림이 한꺼번에 터지지 않게 하는 자리다.
      if (notifyLevelOf(channelPrefs[e.channelId]) === 'none') continue;
      // `all` 채널이면 `announceNewMessage` 가 같은 메시지를 이미 알렸을 수 있다.
      if (this.notifiedMessages.has(e.messageId)) continue;
      const row = (messages[e.channelId] ?? []).find((m) => m.id === e.messageId);
      // 계정 관문은 사유(thread_reply) 토글과 무관하게 계정당 한 번이다 — 사람만 풀 수 있다.
      if (row && await this.announceAccountGate(row)) continue;
      if (!prefs.enabled || !wanted[e.reason]) continue;

      // 시스템 줄은 누구의 말도 아니다(C안 c4) — 「@jaebin 답글」 처럼 보이지 않게 이름을 빼고 Harkroom 으로.
      const author = row && row.kind !== 'system' ? this.notifyName(accounts[row.authorId]) : null;
      const channel = channels.find((c) => c.id === e.channelId);
      const dm = dms.find((d) => d.id === e.channelId);
      const where = channel
        ? `#${channel.name}`
        : dm
          ? dm.memberIds.filter((id) => id !== me?.id).map((id) => shownHandle(accounts[id], this.t())).join(', ')
          : 'Harkroom';
      // 본문이 스토어에 없으면(창 밖으로 밀려난 채널 등) 이유만으로도 알림은 성립한다.
      const generic = `New ${e.reason.replace('_', ' ')}`;

      this.notifiedMessages.add(e.messageId);
      await this.notifier.notify({
        title: `${author ? `${author} ` : ''}${label[e.reason]} ${where}`.trim() + this.communitySuffix(),
        // 미리보기를 끄면 제목(누가·어디서)은 남기고 대화 내용만 뺀다.
        // `displayBody` 를 지나는 이유는 `announceNewMessage` 와 같다(#329) — 본문을
        // 사람에게 보여 주는 자리는 예외 없이 같은 함수를 지나야 자리표시자가 새지 않는다.
        body: prefs.showPreview ? (row ? displayBody(row, accounts, groups, teams ?? []) : generic) : generic,
        // 스레드 답글이면 `openMessage` 가 스레드 패널까지 연다 — 목적지에 담을 것은
        // 그 메시지 id 하나뿐이고, 스레드 여부를 여기서 판단하지 않는다(#542).
        target: this.notificationTarget(e.messageId),
      });
    }
  }

  /**
   * 채널 선호를 서버에서 다시 읽는다. 기동(`start`)과 inbox 갱신(#376) 두 곳이 **같은 함수**를
   * 쓴다 — 두 곳에 복제하면 한쪽만 고쳐져 어떤 경로에서는 숨김이 풀린 것이 화면에 안 온다.
   */
  private async refreshChannelPrefs(): Promise<void> {
    const { prefs, sections } = await this.api.channelPrefsAndSections();
    this.store.getState().set({
      channelPrefs: Object.fromEntries(prefs.map((p) => [p.channelId, p])),
      channelSections: sections,
    });
  }

  // 단조 버전 가드 — 나중에 발행됐지만 먼저 도착한 응답만 반영되도록, stale 응답은 버린다.
  private async refreshUnread(): Promise<void> {
    const seq = ++this.unreadFetchSeq;
    const entries = await this.api.inboxUnread();
    if (seq !== this.unreadFetchSeq) return;
    this.store.getState().set({ unread: entries });
  }

  /**
   * @param opts.reveal 본문 자리를 채널에게 돌려 달라고 **요구할지**(기본 `true`).
   *   `false` 는 *"채널은 바꾸지만 사람이 볼 곳은 채널이 아니다"* 라는 뜻이고, 그렇게
   *   부르는 곳은 둘뿐이다 — `openThread` 와 답글을 여는 `openMessage`. 목적지가 오른쪽
   *   스레드 패널이면 본문에 서 있는 인박스를 접을 이유가 없다(`channelRevealSeq` 주석).
   */
  async openChannel(channelId: string, opts: { reveal?: boolean } = {}): Promise<void> {
    const store = this.store.getState();
    this.navGen++;
    // 채널·스레드 열림은 이력에 추가한다. 뒤로/앞으로 이동은 pushHistory 를 안 부른다.
    store.pushHistory({ channelId, threadRootId: null });
    // 다른 곳으로 움직이면 이전 링크 강조는 뜻을 잃는다 — 남겨 두면 엉뚱한 메시지가 계속 빛난다.
    // 펼쳐 둔 긴 메시지도 같이 접는다(#217) — 나갔다 돌아온 채널에서 긴 메시지가 여전히
    // 펼쳐져 있으면, 애초에 접기가 막으려던 상태(하나가 화면을 다 먹는 것)로 되돌아간다.
    //
    // 자리 요구는 **활성 채널과 같은 `set` 에 실어** 즉시 전한다 — 아래 조회를 기다린 뒤에
    // 올리면 사람은 누른 뒤 한 박자 동안 여전히 옛 화면을 본다.
    store.set({
      activeChannelId: channelId, threadRootId: null, ...this.mainHighlightCleared(),
      ...(opts.reveal === false ? {} : { channelRevealSeq: store.channelRevealSeq + 1 }),
    });
    this.rememberChannel(channelId);
    // `reveal: false` 는 스레드로 가는 길에 채널을 옮긴 것이다 — 간 곳은 그 스레드 하나로 적힌다.
    if (opts.reveal !== false) this.rememberPlace(channelId);
    // 투영된 system 메시지는 사용자가 그 채널을 보고 있지 않아도 WS로 들어와 maxSeq를 올린다.
    // 그 상태에서 증분 조회를 하면 backlog 전체가 건너뛰어져 채널이 거의 비어 보인다 —
    // 그래서 처음 여는 채널은 히스토리를 통째로 받는다(since=0 → 서버가 최신 N개를 준다).
    const since = this.loadedChannels.has(channelId)
      ? Math.max(0, ...(store.messages[channelId] ?? []).map((m) => m.seq))
      : 0;
    // 핀은 **크리티컬 패스에서 뺀다.** 이 엔드포인트가 없는 서버(구버전)에 붙었을 때
    // 채널이 아예 안 열리면 안 된다 — 채널 선호(`start`)와 같은 이유다.
    this.swallow(this.loadPins(channelId));
    // 자동 멘션(#173)도 같은 이유로 크리티컬 패스 밖이다. 못 받으면 칩이 없는 것뿐이고,
    // 그때 글을 보내면 접두가 안 붙는다 — 채널이 안 열리는 것보다 낫다.
    this.swallow(this.loadChannelAutoMentions(channelId));
    // 이미 연 채널이면 증분을 **끝까지** 받는다(`pullSince`) — 한 페이지로 자르면 틈이 남는다.
    if (since > 0) {
      await this.pullSinceOpened(channelId, since);
      this.settleReadPosition(channelId);
      // 다시 열 때 이전 받기가 실패해 있었거나 본문이 비었으면 뒤채움을 다시 돌린다(`autoFillOlder`).
      // 점프 중이면 대상 강조 뒤로 미룬다(`afterJump`).
      this.afterJump(channelId, () => this.swallow(this.autoFillOlder(channelId, { retryFailed: true })));
      return;
    }
    const page = await this.firstPage(channelId);
    this.loadedChannels.add(channelId);
    // 첫 페이지는 "가장 오래된 줄부터 최신까지"를 말한다 — 그 뒤 소켓으로 오는 새 글도 이 안이다.
    // 빈 페이지는 아무것도 말하지 않는다.
    if (page.messages.length) this.addCoverage(channelId, Math.min(...page.messages.map((m) => m.seq)), Infinity);
    this.store.getState().upsertMessages(channelId, page.messages, page.asOf);
    // **증분 응답으로 `hasMore` 를 덮지 않는다.** 서버는 그 값을 `messages.length > 0 &&
    // hasOlderMessages(첫 행)` 로 계산하므로, 새 메시지가 없는 증분 페이지는 0 행이 되어
    // `hasMore: false` 로 돌아온다 — "과거가 없다"는 뜻이 아니라 "새 것이 없다"는 뜻인데
    // 그것을 스토어에 쓰면 목록 맨 위의 `Load older messages` 가 사라진다. 그러면 조용할 때
    // 채널을 한 번 더 누른 사람은 과거로 돌아갈 길을 잃는다(검색 말고는 없다).
    // 첫 로드(`since === 0`)의 응답만 이 사실을 정직하게 말할 수 있다.
    if (since === 0) {
      this.store.getState().set({
        hasMore: { ...this.store.getState().hasMore, [channelId]: page.hasMore },
      });
    }
    markBoot('messages:applied');
    if (since === 0) this.afterJump(channelId, () => this.startBackfill(channelId, page));
    await this.catchUpAfterFirstPage(channelId);
    // 응답을 기다리는 사이 사람이 다른 채널로 갔으면 읽음 처리하지 않는다 — 한 줄도 못 본 채널을
    // 읽었다고 적게 된다. 기동 때 복원한 채널이 늦게 도착하는 경우가 가장 흔하다. 돌아오면
    // 증분 갈래(`since > 0`)가 그때 읽음 처리한다.
    if (this.store.getState().activeChannelId !== channelId) return;
    this.settleReadPosition(channelId);
  }

  /**
   * 채널을 열었을 때 (a) **그 순간의** 읽음 위치를 구분선용으로 얼려 두고 (b) 읽음으로
   * 표시한다. 순서가 중요하다 — 얼리기 전에 읽음 처리하면 구분선이 사라진다.
   *
   * 얼린 값은 그 채널을 다시 열 때까지 유지된다. 보고 있는 동안 새 메시지가 와도 구분선이
   * 그 자리에 남는 것이 의도다("내가 열었을 때 어디까지 읽었는가"를 말하는 선이다).
   *
   * ## 왕복은 **크리티컬 패스 밖**이다 (2026-09-22)
   *
   * 예전에는 `openChannel` 이 `markRead` → `refreshUnread` → `markChannelRead` 를 **직렬로
   * 기다렸다.** 메시지는 그 앞의 `upsertMessages` 에서 이미 스토어에 들어간 뒤인데도, 채널
   * 열기가 끝나는 시점은 이 세 왕복 뒤였다 — 그리고 `openThread`·`openMessage` 는 그
   * `openChannel` 을 **기다린다.** 그래서 인박스에서 답글 하나를 여는 데 왕복이 예닐곱 번
   * 쌓였다.
   *
   * 왕복 하나의 값이 실측 250ms 인 경로에서(서버 처리는 1~7ms, 나머지는 전부 CF 엣지까지의
   * 거리다) 이 셋은 그대로 체감 로딩 시간이다. **읽음 표시는 사람이 기다릴 이유가 없다** —
   * 결과가 화면에 미치는 영향은 사이드바 배지와 구분선뿐이고, 구분선은 아래에서 **동기로**
   * 정한다. 핀·자동 멘션을 크리티컬 패스에서 뺀 것과 같은 판단이다(`openChannel` 의 그 줄들).
   *
   * **얼리기는 동기로 남긴다.** 이것이 이 함수가 `swallow` 한 줄로 끝나지 않는 이유다:
   * 구분선은 왕복 없이 스토어만으로 정해지고, 비동기로 미루면 채널이 그려진 **뒤에** 선이
   * 튀어 들어온다. 그리고 `markChannelRead` 보다 먼저여야 한다는 순서 요구도 그대로다.
   *
   * `newest`·`frozen`·`ids` 를 **미리 읽어 두는 것**도 같은 이유다. 예전 판본은 왕복이 끝난
   * 뒤의 스토어에서 이 값들을 읽었는데, 그 사이에 값이 바뀌면(라이브로 새 메시지가 오면)
   * "내가 열었을 때"가 아니라 "왕복이 끝났을 때"의 위치를 얼리게 된다.
   */
  private settleReadPosition(channelId: string): void {
    const store = this.store.getState();
    const frozen = store.reads[channelId]?.lastReadSeq ?? 0;
    store.set({ dividerSeq: { ...store.dividerSeq, [channelId]: frozen } });

    const newest = Math.max(0, ...(store.messages[channelId] ?? []).map((m) => m.seq));
    const ids = store.unread
      .filter((e) => e.channelId === channelId && !e.readAt)
      .map((e) => e.id);
    if (!ids.length && newest <= frozen) return;

    this.swallow((async () => {
      // 순서는 예전과 같다 — inbox 항목을 먼저 읽음으로 만들고, 그 결과를 다시 받아
      // 배지를 맞춘 뒤, 채널 읽음 위치를 올린다.
      if (ids.length) {
        await this.api.markRead(ids);
        await this.refreshUnread();
      }
      if (newest <= frozen) return;
      await this.api.markChannelRead(channelId, newest);
      const after = this.store.getState();
      after.set({ reads: { ...after.reads, [channelId]: { lastReadSeq: newest, unread: 0 } } });
    })());
  }

  /**
   * 스레드를 연다. `focusMessageId` 를 주면 **그 답글 자리**에 세운다(#624 요구 3) —
   * 채널에 함께 올라온 답에서 "최근 댓글 보기"로 들어오는 경우다. 그 사람의 질문은
   * "이 스레드가 뭐였나"가 아니라 **"이 말 뒤에 무슨 말이 더 있었나"** 이므로, 뿌리부터
   * 다시 읽히면 답글이 백 개 달린 스레드에서 방금 본 그 말을 다시 찾아야 한다.
   *
   * 세우는 수단은 기존 강조(`highlightedMessageId`)를 그대로 쓴다 — 링크로 도달한 자리를
   * 화면에 세우고 몇 초 뒤 스스로 풀리는 것이 이미 `MessageItem` 에 있다(#178·#397).
   * 답글이 **로드된 뒤에** 걸어야 한다: 화면에 없는 메시지에 강조를 걸면 스크롤이
   * 일어나지 않고, 강조는 5초 뒤 조용히 풀린다.
   */
  /**
   * `aroundSeq` 는 **그 답글이 보이는 창**을 달라는 것이다(검색 결과로 점프할 때). 없으면
   * 지금까지대로 스레드의 최신 페이지를 뜬다 — 답글이 그보다 많은 스레드에서 옛 답글로
   * 점프하면 대상이 창에 없어 강조가 아무 일도 하지 않는다.
   *
   * ## `channelId` 는 **인자다** — 활성 채널에서 읽지 않는다
   *
   * `send()` 를 #223 에서 고친 것과 같은 이유이고, 같은 결함이 여기서 실제로 났다
   * (소유자 보고, 2026-09-09): 인박스의 `WAITING ON` 줄은 **다른 채널의** 뿌리를 가리키는데
   * 이 함수가 활성 채널을 스토어에서 읽었다. 그래서 `#api-farm` 을 보는 중에 `#murmur` 의
   * 대기 줄을 누르면 `?thread=<#murmur 의 뿌리>` 를 **`#api-farm` 에** 물었고, 서버는
   * 200 에 0줄을 주고(그 채널에 없는 뿌리다) 패널은 **영원히 빈 채로** 열려 있었다.
   *
   * 주면 그 채널로 **먼저 옮긴다**. 안 주면 지금까지대로 활성 채널이다 — 같은 채널 안에서
   * 부르는 자리(`MessageItem`)는 그것이 맞고, 거기에 채널을 적게 하면 같은 값을 두 번 쓴다.
   *
   * ## 0줄이면 패널을 닫는다
   *
   * 위 사고에서 화면이 말한 것은 "빈 스레드"가 아니라 **"끝난 스레드"** 였다
   * (`threadState` 가 빈 목록을 `done` 으로 읽었다). 못 불러온 것을 끝난 것으로 그리는
   * 것이 `design.md` §4 가 금지한 그 거짓말이므로, **뿌리가 응답에 없으면 열지 않는다** —
   * 조회 실패도 `openMessage` 와 같게 사람에게 보인다.
   *
   * ## 이미 받아 둔 줄이 있으면 그것부터 보인다 (소유자 보고, 2026-10-12)
   *
   * 위 규율은 **손에 든 것이 없을 때**의 것이다. 서버가 끊긴 동안 이미 본 스레드(답글 7개)를
   * 누르면 조회가 실패했다는 이유로 패널을 닫았다 — 스토어에 그 7개가 그대로 있는데도. 그것은
   * "있는 것을 없다고 하기"로, 이 관문이 막으려던 거짓말을 반대 방향으로 한 것이다.
   * 그래서 스토어에 그 스레드의 **답글**이 있으면 패널을 **조회를 기다리지 않고** 세우고, 조회는
   * 뒤에서 맞춘다. **전송이 실패하면**(답을 못 받음·5xx) 닫지 않는다(가진 것이 곧 볼 것이다).
   * 서버가 403·404 로 답하면 받아 둔 줄이 있어도 닫는다 — 지워졌거나 빠진 대화다. 뿌리만 손에
   * 있는 것은 받아 둔 것으로 치지 않는다(「답 0개 · 끝남」이 된다). 채널 옮기기가 실패해도 같다 —
   * 예전에는 그것이 먼저 던져 다른 채널의 스레드가 **토스트도 없이** 아무 일도 안 일어났다.
   */
  async openThread(rootId: string, opts: OpenThreadOpts = {}): Promise<void> {
    const channelId = opts.channelId ?? this.store.getState().activeChannelId;
    if (!channelId) return;
    // 다른 채널의 스레드면 채널을 먼저 옮긴다 — 스레드 패널은 **활성 채널의** 목록에서
    // 그 뿌리를 찾으므로(`ThreadPanel`), 채널을 두고 뿌리만 세우면 찾을 것이 없다.
    // 목적지는 **오른쪽 스레드 패널**이다 — 본문(인박스·관제탑)을 뺏지 않는다.
    //
    // 스레드 조회는 채널 열기를 **기다리지 않고 같이 낸다** — 예전에는 채널 조회가 끝난 뒤에야 물어
    // 다른 채널의 스레드(인박스에서 답글 열기)가 왕복 둘이었다. 두 응답은 같은 채널 목록에 upsert
    // 로 합쳐지므로 어느 쪽이 먼저 와도 결과가 같다. 패널은 채널 열기가 끝난 뒤에 세운다(위 이유).
    // 창(`around`)이 아닌 조회는 「뿌리 + 최신 답글」이다 — 상한을 적어 보내야 그 페이지에 없는 답글을 지워진 것으로 읽을 수 있다.
    const latest = !opts.prefetched && opts.aroundSeq === undefined;
    const pagePromise = opts.prefetched ?? this.messagesPage(channelId, latest
      ? { thread: rootId, limit: Controller.SINCE_PAGE_LIMIT }
      : { thread: rootId, around: opts.aroundSeq });
    pagePromise.catch(() => undefined);
    // 「받아 둔 것」은 **답글**이다 — 뿌리만으로는 치지 않는다(designer s1). 같은 채널이면 뿌리는 거의
    // 늘 채널 목록에 있어서, 뿌리 한 줄로 패널을 세우면 `threadState` 가 `[뿌리]` 를 `done` 으로 읽어
    // 「답 0개 · 끝남」이 된다 — 이 함수가 막으려는 그 거짓말이다.
    const heldRows = () => (this.store.getState().messages[channelId] ?? [])
      .filter((m) => m.threadRootId === rootId);
    // 늦게 온 결과는 **지금도 이 스레드가 열려 있을 때만** 패널을 건드린다(security n1). 그 사이 다른
    // 스레드로 갔으면 그 패널을 닫으면 안 된다 — 읽기 시한(20초) 때문에 그 창이 넓다.
    const stillOpen = () => this.store.getState().threadRootId === rootId;
    if (this.store.getState().activeChannelId !== channelId) {
      // 채널 열기 실패는 **여기서 판정하지 않는다.** 활성 채널은 그 첫 줄(동기)에서 이미 옮겨졌고,
      // 열 수 있는지는 손에 든 줄과 아래 스레드 조회가 가른다(위 「이미 받아 둔 줄」).
      // 손에 든 줄이 있으면 채널 조회를 **기다리지도 않는다** — 서버가 답을 안 하면 시한까지
      // 받아 둔 것조차 안 보인다.
      const opening = this.openChannel(channelId, { reveal: false });
      if (heldRows().length > 0) this.swallow(opening);
      else { try { await opening; } catch { /* 아래가 가른다 */ } }
    }
    this.store.getState().pushHistory({ channelId, threadRootId: rootId });
    this.rememberPlace(channelId, rootId);
    this.store.getState().set({ threadRootId: rootId, threadFetch: null, threadOpenSeq: this.store.getState().threadOpenSeq + 1 });
    let page;
    try {
      page = await pagePromise;
    } catch (e) {
      if (!stillOpen()) return;
      // 받아 둔 답글이 있고 **전송이 실패했을 때만**(답을 못 받았거나 서버가 5xx) 패널을 그대로 둔다 —
      // 그 줄이 곧 이 스레드다. 서버가 **답을 했고** 그것이 403·404 면(채널이 지워졌거나 비공개 채널에서
      // 빠졌다) 받아 둔 줄이 있어도 닫는다 — 그것까지 남기면 지우기·내보내기를 화면이 따르지 않는다
      // (security F1). 링크로 온 자리도 손에 있으면 세운다.
      const status = e instanceof ApiError ? e.status : 0;
      const transport = status === 0 || status >= 500;
      const held = heldRows();
      // 뿌리만 손에 있어도 연다(시안 ④) — 단 그때 패널은 「끝남」이 아니라 빈 상태 + 「모름」으로 그린다
      // (`threadFetch` 가 그 표지다). s1 이 막은 거짓말은 `threadFetch` 없이 뿌리만 그리는 것이었다.
      const rootHeld = (this.store.getState().messages[channelId] ?? []).some((m) => m.id === rootId);
      if (transport && (held.length > 0 || rootHeld)) {
        this.markThreadUnfetched(rootId);
        if (opts.focusMessageId && held.some((m) => m.id === opts.focusMessageId)) {
          this.store.getState().set({ highlightedMessageId: opts.focusMessageId, highlightIn: null });
        }
        return;
      }
      // 그 밖에는 열다 만 패널을 남기지 않는다. 남기면 그 자리가 "답이 하나도 없는 끝난 스레드"로
      // 읽힌다 — 연결이 끊긴 것과 정반대의 사실이다. 사유는 `openMessage` 와 같게 가른다.
      this.store.getState().set({ threadRootId: null });
      this.store.getState().pushNotice(
        status === 404
          ? this.t()('notice.threadGone')
          : status === 403
            ? this.t()('notice.messageForbidden')
            : this.store.getState().connected
              ? this.t()('notice.openThreadFailed')
              : this.t()('notice.openThreadOffline'),
      );
      return;
    }
    if (latest) this.applyThreadLatest(channelId, rootId, page);
    else this.store.getState().upsertMessages(channelId, page.messages, page.asOf);
    if (stillOpen() && this.store.getState().threadFetch?.rootId === rootId) this.store.getState().set({ threadFetch: null });
    // 머리 줄의 모델 칩(079). 열기를 막지 않는다 — 못 받으면 키가 없어 칩이 서지 않을 뿐이다.
    this.swallow(this.loadThreadAgentModels(channelId, rootId));
    /**
     * **한 줄도 없으면 스레드가 아니다.** 여기 걸리는 것은 그 채널에 아예 없는 뿌리(위
     * 사고)와 흔적까지 사라진 스레드다. 둘 다 사람이 할 일은 같다: 이 패널을 닫고 왜
     * 아무것도 없는지 말해 주는 것.
     *
     * **"뿌리가 응답에 있는가"로 재지 않는다.** 지워진 머리는 답글이 남아 있는 한
     * 자리표시자로 실려 오지만(`LIST_VISIBLE`), 남은 답글이 진행뿐이면 머리 없이 답글만
     * 온다 — 그 스레드는 **볼 것이 있다.** 그것까지 닫으면 이 관문이 고치려던 것과 같은
     * 종류의 거짓말(있는 것을 없다고 하기)을 반대 방향으로 하게 된다.
     */
    if (!stillOpen()) return;
    if (page.messages.length === 0) {
      this.store.getState().set({ threadRootId: null });
      this.store.getState().pushNotice(this.t()('notice.threadGone'));
      return;
    }
    if (opts.focusMessageId) this.store.getState().set({ highlightedMessageId: opts.focusMessageId, highlightIn: null });
  }

  /**
   * 링크가 가리키는 메시지로 이동한다(#178). 채널을 열고(이력에도 남긴다), 답글이면
   * 스레드 패널까지 열고, 그 메시지에 강조를 건다.
   *
   * **실패는 반드시 사람에게 보인다.** 조용히 아무 일도 안 하면 링크를 누른 사람은 앱이
   * 멈춘 것으로 보고 같은 링크를 계속 누른다. 사유를 셋으로 나누는 이유: 지워진 것과
   * 볼 수 없는 것과 연결이 끊긴 것은 사람이 다음에 할 일이 서로 다르다.
   */
  /**
   * 도는 턴들을 **그만두게 한다**(Agents 관제 3단계). 화면은 줄·스레드·전부를 같은 이
   * 경로로 보낸다 — 서버에도 묶음 전용 문이 없다(무엇이 한 묶음인지는 화면의 일이다).
   *
   * ## 404 는 실패가 아니다
   *
   * 누르는 사이에 그 턴이 스스로 끝난 것이고(26초짜리 턴에서 흔하다), **사람이 원한
   * 결과와 같다.** 그것을 통지로 올리면 성공한 중단마다 빨간 줄이 뜬다.
   *
   * ## 여러 개를 한 번에 눌러도 통지는 하나다
   *
   * 스레드 하나에 턴이 넷이면 실패도 넷이 될 수 있고, 그 넷이 대개 **같은 원인**이다
   * (러너가 안 붙어 있거나 구 버전이다). 네 줄을 쌓으면 사람은 원인 하나를 네 번 읽는다.
   *
   * 성공은 통지하지 않는다: 중단됐다는 증거는 이 왕복이 아니라 **목록에서 그 줄이 사라지고
   * 스레드에 실패 카드가 뜨는 것**이다. 서버의 202 는 "러너에게 넘겼다"까지다.
   */
  /** 다 보냈으면 `true` — 하나라도 실패했으면 통지를 올리고 `false`(터미널 창이 버튼을 다시 푼다). */
  async cancelAgentTurns(sessionIds: readonly string[]): Promise<boolean> {
    let firstFailure: string | null = null;
    for (const sessionId of sessionIds) {
      try {
        await this.api.cancelAgentSession(sessionId);
      } catch (e) {
        if (e instanceof ApiError && e.status === 404) continue;
        // 서버가 쓴 문구를 그대로 올린다 — `no_runner`(러너를 띄워라)와
        // `runner_outdated`(러너를 올려라)는 사람이 할 일이 다르고, 그 구분은 서버가 썼다.
        if (!firstFailure) firstFailure = errorText(e, this.t());
      }
    }
    if (firstFailure) {
      this.store.getState().pushNotice(this.t()('notice.stopWorkFailed', { reason: firstFailure }));
    }
    return firstFailure === null;
  }

  /**
   * ## 왕복을 **겹쳐** 보낸다 (saved·검색·링크 점프, 2026-09-29)
   *
   * 예전 판은 메시지 조회 → 채널 열기 → around 창 → 스레드 조회를 **하나씩 기다렸다.** 이
   * 서버는 왕복 하나가 약 390ms(실측, KR→SJC)라 saved 한 번 누르는 데 네트워크만 1.2~1.6초였다.
   * 넷 중 서로를 기다릴 이유가 있는 것은 "대상이 어디 사는가"(메시지 조회) 하나뿐이다:
   *  - 대상이 **이미 스토어에 있으면** 메시지 조회를 건너뛴다(채널 열기의 증분이 최신화한다).
   *  - 스레드 조회는 채널·뿌리·seq 만 알면 되므로 채널 열기와 **동시에** 띄운다.
   *  - around 창도 대상이 이미 받아 온 구간(`coverage`)에 없으면 채널 열기와 **동시에** 띄운다(S3,
   *    2026-12-04). 예전에는 이미 불러온 채널일 때만 그랬고, 처음 여는 채널은 첫 페이지를 본 뒤에
   *    물어 링크 이동 하나가 왕복 셋을 차례로 기다렸다. 첫 페이지에 대상이 실려 오면 창 하나가
   *    헛걸음이 되지만, 사람이 기다리는 왕복 하나를 줄이는 쪽을 택했다.
   *  - 병합 순서는 응답이 오는 순서와 상관없이 늘 **첫 페이지 → 창**이다(창은 채널 열기를 기다린 뒤 넣는다).
   *  - 기다리는 사이 사람이 다른 채널로 갔으면(`navGen`) 창·스레드·강조를 버린다.
   *  - 뒤채움·자동 이어 받기는 강조 **뒤로** 미룬다(`afterJump`) — 대상 창과 경쟁하지 않게.
   *
   * `opts.thread` 는 「스레드에서 열기」다 — 대상이 스레드의 첫 글이어도 그 스레드까지 연다. 없으면 채널의 그 자리로만 간다.
   */
  async openMessage(messageId: string, known?: MessageRow, opts: { thread?: boolean } = {}): Promise<void> {
    let target: MessageRow;
    // 부르는 쪽이 그 행을 이미 들고 있으면(검색 결과) 선조회를 건너뛴다 — 왕복 하나가 준다. 쓰는
    // 것은 id·채널·seq·스레드 뿌리·alsoInChannel 뿐이고, 모두 메시지가 사는 동안 바뀌지 않는다.
    const cached = this.findCachedMessage(messageId) ?? (known?.id === messageId ? known : undefined);
    try {
      target = cached ?? await this.api.message(messageId);
    } catch (e) {
      const status = e instanceof ApiError ? e.status : 0;
      this.store.getState().pushNotice(
        status === 404
          ? this.t()('notice.messageGone')
          : status === 403
            ? this.t()('notice.messageForbidden')
            : this.t()('notice.openMessageFailed'),
      );
      return;
    }
    // **자리를 요구하는가는 목적지가 정한다.** 답글이면 아래에서 스레드 패널이 서므로
    // 본문은 그대로 둔다(#783). 본문의 말이면
    // 목적지가 채널 타임라인이라, 관제탑이 서 있으면 방금 누른 것이 그 뒤에 숨는다.
    /**
     * **"스토어에 있다"가 아니라 "이웃을 받아 왔다"로 판정한다**(2026-10-06, 링크 이동이 외톨이 줄로 감).
     * 인박스로 연 스레드의 뿌리는 `openThread` 가 채널 목록에 홀로 넣고, 열어 본 적 없는 채널의 글은
     * 소켓으로 홀로 쌓인다. 그 줄이 있다고 창을 건너뛰면 앞뒤 없는 자리로 점프해 목록 맨 위에 서고,
     * 거기서 `loadOlder` 가 바로 돌아 화면이 되끌려 갔다. 판정의 정본은 받아 온 구간(`coverage`)이다.
     */
    const covered = (): boolean => this.covers(target.channelId, target.seq);
    /**
     * **채널 쪽 창이 필요한가**(2026-10-01, Saved 점프 C안). 채널에 안 올라온 답글은 채널
     * 목록에 줄이 없다 — 강조가 걸릴 DOM 은 스레드 패널뿐이고, 그 창은 아래 스레드 조회가
     * `around` 로 받는다. 채널 around 창은 왕복 하나를 더 쓰면서 아무 줄도 세우지 못한다.
     * `alsoInChannel` 답글은 채널에도 줄이 있으므로 지금처럼 받는다.
     */
    const wantsChannelWindow = !target.threadRootId || target.alsoInChannel;
    const earlyAround = wantsChannelWindow && !covered()
      ? this.messagesPage(target.channelId, { around: target.seq })
      : null;
    const earlyThread = target.threadRootId
      ? this.messagesPage(target.channelId, { thread: target.threadRootId, around: target.seq })
      : null;
    // 미리 띄운 것이 실패하면 **기다리는 자리에서** 다룬다. 여기서 잡아 두지 않으면 채널을
    // 여는 동안 거절된 promise 가 처리되지 않은 거절로 떠오른다.
    earlyAround?.catch(() => undefined);
    earlyThread?.catch(() => undefined);
    const finishJump = this.beginJump(target.channelId);
    try {
      await this.jumpInto(target, wantsChannelWindow, covered, earlyAround, earlyThread, opts.thread === true);
    } finally {
      finishJump();
    }
  }

  /** `openMessage` 의 채널 열기 이후 — 점프의 뒤채움 미루기(`beginJump`) 안에서 돈다. */
  private async jumpInto(
    target: MessageRow,
    wantsChannelWindow: boolean,
    covered: () => boolean,
    earlyAround: Promise<MessagePage> | null,
    earlyThread: Promise<MessagePage> | null,
    rootThread: boolean,
  ): Promise<void> {
    const opening = this.openChannel(target.channelId, { reveal: !target.threadRootId });
    // `openChannel` 은 동기 구간에서 `navGen` 을 올린다 — 그 값이 이 점프의 세대다.
    const gen = this.navGen;
    const stillHere = (): boolean =>
      this.navGen === gen && this.store.getState().activeChannelId === target.channelId;
    await opening;
    if (!stillHere()) return;
    /**
     * 옛 메시지는 `openChannel` 이 불러온 **최신 페이지에 없다** — 강조할 DOM 이 없으니
     * 강조도 스크롤도 일어나지 않는다(검색 결과를 눌러도 아무 일이 없던 이유다). 그래서
     * 그 자리를 가운데 둔 창을 따로 받아 채운다. 이미 실려 있으면 왕복을 만들지 않는다.
     *
     * 창은 기존 목록에 **합친다**(갈아치우지 않는다) — 갈아치우면 이미 읽어 둔 최신 쪽을
     * 버리게 되고, 라이브로 들어오는 새 메시지가 옛 창 바로 아래 붙어 더 이상해진다.
     * 대신 창과 최신 페이지 사이가 200 개 넘게 벌어진 채널에서는 그 사이가 비어 보인다 —
     * 사이를 메우는 '여기부터 새 메시지' 구분선은 별개 과제다(`loadOlder` 로 위로 올라가면
     * 메워진다).
     */
    if (wantsChannelWindow && !covered()) {
      try {
        const page = await (earlyAround ?? this.messagesPage(target.channelId, { around: target.seq }));
        if (!stillHere()) return;
        this.store.getState().upsertMessages(target.channelId, page.messages, page.asOf);
        // 창이 말한 구간을 적는다 — 같은 자리로 다시 점프하면 창을 또 받지 않는다. 비어 왔으면
        // (지워진 자리) 그 seq 하나만 적어 둔다.
        const seqs = page.messages.map((m) => m.seq);
        this.addCoverage(target.channelId, Math.min(target.seq, ...seqs), Math.max(target.seq, ...seqs));
        // **`hasMore` 는 건드리지 않는다.** 서버는 around 창에 늘 `false` 를 준다("과거를 말할 자격이
        // 없는 조회"). 그것을 쓰면 점프 직후 목록 위의 "이전 글 불러오기"가 사라지고 위로 올려도
        // 과거가 이어지지 않는다 — `openChannel` 이 증분 응답을 버리는 것과 같은 이유다.
      } catch {
        // 창을 못 받아도 채널은 이미 열렸다. 강조만 안 걸릴 뿐이라 사람을 막지 않는다
        // (구 버전 서버는 `around` 를 모르고 400 을 준다).
      }
    }
    // 답글은 스레드 패널까지 연다 — 스레드 밖에서 보면 무엇에 대한 답인지 잃는다.
    // 대상의 seq 를 함께 준다: 스레드도 최신 페이지만 뜨므로, 주지 않으면 옛 답글은
    // 채널 쪽 창을 받아 놓고도 스레드 패널에는 없다(강조가 걸릴 DOM 이 그쪽이다).
    if (!stillHere()) return;
    if (target.threadRootId) {
      // 채널을 **명시한다**: 여기서 활성 채널을 다시 읽으면 이 왕복 도중에 사람이 채널을
      // 옮긴 경우 엉뚱한 채널에 그 뿌리를 세운다(위 `openThread` 주석의 사고와 같은 모양).
      await this.openThread(target.threadRootId, {
        channelId: target.channelId, aroundSeq: target.seq, prefetched: earlyThread ?? undefined,
      });
      if (!stillHere()) return;
    } else if (rootThread) {
      // 스레드의 첫 글이다 — 채널의 그 자리로 간 뒤 그 글의 스레드도 연다.
      await this.openThread(target.id, { channelId: target.channelId });
      if (!stillHere()) return;
    }
    // 강조는 openChannel 이 지운 **뒤에** 건다. 순서가 뒤바뀌면 방금 건 강조를 스스로 지운다.
    this.store.getState().set({ highlightedMessageId: target.id, highlightIn: null });
  }

  /**
   * 그 스레드가 새 창에 열려 있을 때 글로 간다(계획판 창). 메인의 자리를 옮기지 않고 그 글이 실리게 한 뒤 강조만 건다.
   * 이 스레드의 글이 아니거나 물을 수 없으면 `false` — 부르는 쪽이 메인 창의 `openMessage` 로 넘긴다.
   */
  async highlightInThreadWindow(windowKey: string, channelId: string, rootId: string, messageId: string): Promise<boolean> {
    try {
      const target = this.findCachedMessage(messageId) ?? await this.api.message(messageId);
      if (target.channelId !== channelId || (target.threadRootId ?? target.id) !== rootId) return false;
      const page = await this.messagesPage(channelId, { thread: rootId, around: target.seq });
      this.store.getState().upsertMessages(channelId, page.messages, page.asOf);
      this.store.getState().set({ highlightedMessageId: target.id, highlightIn: windowKey });
      return true;
    } catch {
      return false;
    }
  }

  /** 메인의 이동이 지우는 강조 — 새 창의 강조(`highlightIn`)는 그 창 몫이라 건드리지 않는다. */
  private mainHighlightCleared(): { highlightedMessageId?: null } {
    return this.store.getState().highlightIn === null ? { highlightedMessageId: null } : {};
  }

  /**
   * 링크가 가리키는 글을 찾는다(새 창의 링크, `state/windowView` 의 `openMessage`). 메인의 자리는 옮기지 않는다.
   * 못 찾으면 `openMessage` 와 같은 사유로 사람에게 알리고 `null`.
   */
  async resolveMessage(messageId: string): Promise<MessageRow | null> {
    const cached = this.findCachedMessage(messageId);
    if (cached) return cached;
    try {
      return await this.api.message(messageId);
    } catch (e) {
      const status = e instanceof ApiError ? e.status : 0;
      this.store.getState().pushNotice(
        status === 404
          ? this.t()('notice.messageGone')
          : status === 403
            ? this.t()('notice.messageForbidden')
            : this.t()('notice.openMessageFailed'),
      );
      return null;
    }
  }

  /**
   * 새 창 안에서 그 글로 간다 — 글이 실리게 받고 **그 창의** 강조를 건다(`highlightIn`). 메인의 채널·스레드는 그대로다.
   * `thread` 를 주면 그 스레드 쪽(답글 창), 아니면 채널 쪽 창을 받는다. 이미 받은 구간이면 왕복하지 않는다.
   */
  async jumpInWindow(windowKey: string, target: MessageRow, where: 'channel' | 'thread'): Promise<void> {
    try {
      if (where === 'thread') {
        const rootId = target.threadRootId ?? target.id;
        const page = await this.messagesPage(target.channelId, { thread: rootId, around: target.seq });
        this.store.getState().upsertMessages(target.channelId, page.messages, page.asOf);
      } else if (!this.covers(target.channelId, target.seq)) {
        const page = await this.messagesPage(target.channelId, { around: target.seq });
        this.store.getState().upsertMessages(target.channelId, page.messages, page.asOf);
        const seqs = page.messages.map((m) => m.seq);
        this.addCoverage(target.channelId, Math.min(target.seq, ...seqs), Math.max(target.seq, ...seqs));
      }
    } catch {
      // 창을 못 받아도 강조는 건다 — 이미 실린 줄이면 그대로 간다(메인 `jumpInto` 와 같다).
    }
    this.store.getState().set({ highlightedMessageId: target.id, highlightIn: windowKey });
  }

  /** 스토어 어느 채널에든 실려 있는 그 메시지. 없으면 `null` — 서버에 물어야 한다. */
  private findCachedMessage(messageId: string): MessageRow | null {
    for (const rows of Object.values(this.store.getState().messages)) {
      const hit = rows.find((m) => m.id === messageId);
      if (hit && !hit.deletedAt) return hit;
    }
    return null;
  }

  /** 상단에 도달했을 때 한 페이지 더 과거로. 남은 게 없으면 요청하지 않는다. */
  /** `channelId` 는 새 창이 자기 채널을 줄 때다(`state/windowView`). 안 주면 메인 창의 활성 채널. */
  async loadOlder(channelId?: string): Promise<void> {
    const { messages, hasMore } = this.store.getState();
    const activeChannelId = channelId ?? this.store.getState().activeChannelId;
    if (!activeChannelId || !hasMore[activeChannelId]) return;
    // 첫 창의 뒤채움이 도는 중이면 그것이 곧 "더 오래된 것"이다 — 같은 구간을 또 묻지 않는다.
    const backfill = this.backfills.get(activeChannelId);
    if (backfill) { await backfill; return; }
    if (!(messages[activeChannelId] ?? []).length) return;
    // 아래 끝은 **받아 온 구간**으로 정한다(`olderFloor`) — 스레드로 들어온 옛 뿌리를 세면 틈이 굳는다.
    const oldest = this.olderFloor(activeChannelId);
    if (oldest === null) return;

    // **본문에 서는 줄만** 받는다(`feed`). 답글이 섞인 페이지가 답글뿐이면 화면에 늘어나는 줄이 없고, 다음
    // 페이지를 부르는 계기는 스크롤 이벤트뿐이라 맨 위에서 멈췄다(`ChannelPane.maybeLoadOlder`, 스레드 36caac7a).
    // 피드 페이지는 받은 것이 있으면 곧 본문 줄이다 — 그 줄이 높이를 늘려 다음 손짓이 다시 닿는다.
    let page: MessagePage;
    try {
      page = await this.messagesPage(activeChannelId, { before: oldest, limit: FEED_PAGE_LIMIT, feed: true });
    } catch {
      // 실패를 삼키지 않는다 — 「다시 시도」 줄이 선다. 화면의 받기 문(`loadOlderPage`)은 그대로 풀린다.
      if (!this.stopped) this.setOlderFailed(activeChannelId, true);
      return;
    }
    this.setOlderFailed(activeChannelId, false);
    // `before: X` 는 X 아래 전부를 물은 것이다 — 받은 줄의 seq 가 아니라 물은 범위를 적는다.
    if (page.messages.length) this.addCoverage(activeChannelId, Math.min(...page.messages.map((m) => m.seq)), oldest - 1);
    this.store.getState().upsertMessages(activeChannelId, page.messages, page.asOf);
    this.store.getState().set({
      hasMore: { ...this.store.getState().hasMore, [activeChannelId]: page.hasMore },
    });
  }

  /**
   * **새 창이 자기 채널을 불러온다**(채널·스레드 새 창). `openChannel` 과 같은 조회를 하되 메인 창의
   * 자리(`activeChannelId`·`threadRootId`·이력·본문 자리 요구)는 건드리지 않는다 — 새 창을 띄웠다고
   * 메인 화면이 그 채널로 옮겨 가면 「창마다 따로」(완료 조건 ②)가 깨진다.
   *
   * 읽음은 여기서 올리지 않는다. 그 창이 **포커스이고 보일 때** 화면이 `markWindowRead` 를 부른다(C5).
   */
  async loadChannelForWindow(channelId: string): Promise<void> {
    const store = this.store.getState();
    const since = this.loadedChannels.has(channelId)
      ? Math.max(0, ...(store.messages[channelId] ?? []).map((m) => m.seq))
      : 0;
    this.swallow(this.loadPins(channelId));
    this.swallow(this.loadChannelAutoMentions(channelId));
    // 처음 여는 채널은 메인 창과 같은 모양으로 받는다 — 최신 첫 페이지 + 본문 줄 뒤채움(`startBackfill`).
    // 예전에는 답글이 섞인 500 행만 받아, 답글이 몰린 채널에서는 본문 줄이 몇 개뿐이었고 구간도 적지 않았다.
    const page = since === 0
      ? await this.firstPage(channelId)
      : await this.messagesPage(channelId, { since });
    this.loadedChannels.add(channelId);
    if (since === 0 && page.messages.length) this.addCoverage(channelId, Math.min(...page.messages.map((m) => m.seq)), Infinity);
    this.store.getState().upsertMessages(channelId, page.messages, page.asOf);
    if (since > 0 && this.staleSinceReconnect.has(channelId)) await this.refreshLatestPage(channelId);
    if (since > 0) this.swallow(this.autoFillOlder(channelId, { retryFailed: true }));
    // 증분 응답은 `hasMore` 를 말할 자격이 없다 — 근거는 `openChannel` 의 같은 자리.
    if (since === 0) {
      this.store.getState().set({ hasMore: { ...this.store.getState().hasMore, [channelId]: page.hasMore } });
      this.startBackfill(channelId, page);
    }
  }

  /**
   * **새 창이 자기 스레드를 불러온다.** `openThread` 의 조회 부분만이다 — 메인 창의 스레드 패널은
   * 그대로 둔다. 한 줄도 없으면 `false`(그 스레드는 없다 — 창이 빈 상태로 알린다, 판 3 3b).
   */
  async loadThreadForWindow(channelId: string, rootId: string): Promise<boolean> {
    const page = await this.messagesPage(channelId, { thread: rootId, limit: Controller.SINCE_PAGE_LIMIT });
    this.applyThreadLatest(channelId, rootId, page);
    this.swallow(this.loadThreadAgentModels(channelId, rootId));
    return page.messages.length > 0;
  }

  /**
   * 새 창이 포커스이고 보일 때 그 채널의 읽음 위치를 올린다(C5). 「새 메시지」 구분선은 창을 연
   * 시점에 얼린 값을 창이 따로 쥐므로(`useWindowDivider`) 여기서 스토어의 구분선을 다시 얼리지
   * 않는다 — 메인이 같은 채널을 보고 있지 않은 한 그 값을 쓰는 곳은 없지만, 메인의 선을 창이
   * 움직이면 안 된다.
   */
  /**
   * `rootId` 를 주면 **스레드 창**이다(판 3 4a): 그 스레드의 인박스 항목만 읽음으로 하고 채널 읽음
   * 위치는 건드리지 않는다 — 채널 위치는 그 채널을 보여 주는 창(메인·채널 창)의 몫이다.
   */
  markWindowRead(channelId: string, rootId?: string): void {
    const store = this.store.getState();
    const frozen = store.reads[channelId]?.lastReadSeq ?? 0;
    const newest = rootId ? 0 : Math.max(0, ...(store.messages[channelId] ?? []).map((m) => m.seq));
    const ids = store.unread
      .filter((e) => e.channelId === channelId && !e.readAt
        && (!rootId || e.threadRootId === rootId || e.messageId === rootId))
      .map((e) => e.id);
    if (!ids.length && newest <= frozen) return;
    this.swallow((async () => {
      if (ids.length) {
        await this.api.markRead(ids);
        await this.refreshUnread();
      }
      if (newest <= frozen) return;
      await this.api.markChannelRead(channelId, newest);
      const after = this.store.getState();
      after.set({ reads: { ...after.reads, [channelId]: { lastReadSeq: newest, unread: 0 } } });
    })());
  }

  closeThread(): void {
    // 스레드를 닫으면 강조도 해제 — 스레드로 도달해 확인하고 닫는 것이 가장 흔한 경로다(#397).
    this.store.getState().set({ threadRootId: null, ...this.mainHighlightCleared() });
  }

  /**
   * 보낼 자리를 **인자로 받는다**(#223). 스토어의 활성 채널을 호출 시점에 읽으면, 보냄 취소
   * 창이 도는 동안 채널을 옮긴 사람의 메시지가 **옮긴 채널로 나간다** — #184 가 닫은 결함과
   * 같은 모양이다. 호출부가 글을 쓴 순간의 채널을 붙여 주면 시점이 어긋날 자리가 없다.
   *
   * 인자를 생략하면 예전처럼 활성 채널로 간다 — 즉시 보내는 호출부는 그 편이 짧다.
   */
  async send(body: string, attachmentIds: string[] = [], channelId?: string, agentModels: AgentModelPick[] = []): Promise<void> {
    const target = channelId ?? this.store.getState().activeChannelId;
    // 파일만 보내는 것은 자연스럽다 — 본문이 비었다고 막으면 첨부를 보낼 길이 없다.
    if (!target || (!body.trim() && !attachmentIds.length)) return;
    // 이 기기에서 보내는 글임을 적는다(`lib/ownSends.ts`) — 패널의 「내 글 따라가기」는 이것만 따라간다.
    this.setOwnSendMarks(beginSend(this.ownSendMarks(), target));
    try {
      const { message, notified } = await (agentModels.length
        ? this.api.postMessage(target, body, undefined, crypto.randomUUID(), attachmentIds, undefined, agentModels)
        : this.api.postMessage(target, body, undefined, crypto.randomUUID(), attachmentIds));
      // 스토어에 넣기 **전에** id 를 적어야 같은 커밋에서 패널이 "이 기기 것"으로 읽는다.
      this.setOwnSendMarks(markOwnSend(this.ownSendMarks(), message.id));
      this.store.getState().upsertMessages(target, [message]);
      this.recordNotifiedGap(message.id, body, notified);
    } finally {
      this.setOwnSendMarks(endSend(this.ownSendMarks(), target));
    }
  }

  private ownSendMarks(): OwnSendMarks {
    const { ownSendIds, sendsInFlight } = this.store.getState();
    return { ownSendIds, sendsInFlight };
  }

  private setOwnSendMarks(marks: OwnSendMarks): void {
    this.store.getState().set({ ownSendIds: marks.ownSendIds, sendsInFlight: marks.sendsInFlight });
  }

  /**
   * **조용한 실패로 끝난 집합 호출을 기록한다.**
   *
   * 여기인 이유: 판정에 필요한 재료가 셋인데 그 셋이 모이는 자리가 여기뿐이다 —
   * 서버가 준 결과(`notified`), 내가 쓴 본문(무슨 집합을 불렀나), 스토어의 집합 목록
   * (`memberCount`). 화면 컴포넌트에서 판정하면 본문을 다시 파싱해야 하고, 그 파싱이
   * `bodyRecipients`(보내기 전 목록)와 갈라지는 순간 보내기 전과 보낸 뒤가 다른 수를 말한다.
   *
   * **덜 깬 발화만 스토어에 넣는다** — `notifiedSummary` 가 `null` 을 주면 아무것도 하지
   * 않는다. 셋을 불러 셋이 깨면 화면은 조용하다.
   *
   * 자기 자신은 `bodyRecipients` 가 이미 뺀다(그 함수의 `selfHandle` 인자) — 서버도 부른
   * 사람을 알림에서 걸러 내므로(`fanOutMention` ②) 양쪽 셈이 같은 규칙을 본다.
   */
  private recordNotifiedGap(messageId: string, body: string, notified: NotifiedResult): void {
    const state = this.store.getState();
    const groups = state.groups;
    // 목록을 못 받은 서버에서는 **빈 목록이 사실이다** — 그 서버는 `@팀` 을 해석하지
    // 못하므로(#172 가 디렉터리와 멘션을 한 커밋에 넣었다) 부를 수 있는 팀이 없다.
    // 이 `??` 는 뭉개는 것이 아니라 이 자리의 판단이다(`appStore.ts::teams` 의 그 표).
    const teams = state.teams ?? [];
    const recipients = bodyRecipients(
      body,
      Object.values(state.accounts).map((a) => a.handle),
      // 집합과 팀을 **한 배열로** 준다 — `Composer.tsx` 의 `groupHandleList` 와 같은
      // 인자여야 한다. 여기서 팀을 빼면 보내기 전 목록에는 팀이 서고 보낸 뒤 판정은
      // 그것을 못 세어, 팀의 조용한 실패가 통째로 삼켜진다.
      [...groups.map((g) => g.handle), ...teams.map((t) => t.name)],
      state.me?.handle ?? null,
    );
    const summary = notifiedSummary(notified, calledGroups(recipients, groups, teams));
    if (!summary) return;
    this.store.getState().set({
      notifiedGaps: { ...this.store.getState().notifiedGaps, [messageId]: summary },
    });
  }

  /**
   * 스레드 답글도 같은 이유로 자리를 인자로 받는다. 여기는 사유가 하나 더 있다 — 스레드
   * 패널을 닫으면 `threadRootId` 가 null 이 되어, 창이 도는 동안 닫으면 답글이 **아예
   * 사라진다**(아래 가드에서 그냥 반환된다).
   *
   * `alsoInChannel`(#231)은 그 뒤에 온다 — 자리를 앞에 끼우면 기존 호출부가 조용히
   * 어긋난다.
   */
  async reply(
    body: string, attachmentIds: string[] = [], channelId?: string, threadRootId?: string,
    alsoInChannel = false, agentModels: AgentModelPick[] = [],
  ): Promise<void> {
    const state = this.store.getState();
    const target = channelId ?? state.activeChannelId;
    const root = threadRootId ?? state.threadRootId;
    if (!target || !root || (!body.trim() && !attachmentIds.length)) return;
    // 자리 열쇠는 스레드 뿌리 — 채널 패널이 이 답글을 자기 보냄으로 읽지 않게(`alsoInChannel` 이어도).
    this.setOwnSendMarks(beginSend(this.ownSendMarks(), root));
    let message: MessageRow, notified: NotifiedResult;
    try {
      ({ message, notified } = await (agentModels.length
        ? this.api.postMessage(target, body, root, crypto.randomUUID(), attachmentIds, alsoInChannel, agentModels)
        : this.api.postMessage(target, body, root, crypto.randomUUID(), attachmentIds, alsoInChannel)));
      this.setOwnSendMarks(markOwnSend(this.ownSendMarks(), message.id));
      this.store.getState().upsertMessages(target, [message]);
    } finally {
      this.setOwnSendMarks(endSend(this.ownSendMarks(), root));
    }
    // 스레드 답글도 집합을 부를 수 있다 — 채널 최상위만 재면 스레드에서 부른 집합의
    // 조용한 실패가 그대로 삼켜진다. 여기서 서버가 `thread_reply` 로 루트 작성자까지
    // 같은 `notified` 에 담는다는 사실이 셈을 **보수적으로** 만든다(`notifiedSummary` 주석).
    this.recordNotifiedGap(message.id, body, notified);
  }

  /**
   * 선택지에서 하나를 고른다(Task 3).
   *
   * **낙관적 갱신을 하지 않는다** — 리액션의 선례다(화면은 언제나 서버와 같다). 두 사람이
   * 동시에 누르면 먼저 도착한 쪽이 이기고, 진 쪽은 409 를 받는다. 낙관적으로 그려 두면
   * 진 쪽 화면에 자기가 고른 것이 잠깐 보였다가 남의 답으로 바뀐다.
   *
   * 실패를 삼킨다: 답이 이미 있는 것은 오류가 아니라 경합의 정상 결과이고, 그 사실은
   * `message.updated` 이벤트로 곧 화면에 온다.
   */
  async answerAsk(messageId: string, optionId: string, channelId?: string): Promise<{ status: number; code: string; message: string } | null> {
    return this.sendAskAnswer(messageId, channelId, (target) => this.api.answerAsk(target, messageId, optionId));
  }

  /** 선택지 대신 직접 쓴 답을 보낸다. 고르기와 같은 길이다 — 거절 이유도 같이 돌려준다. */
  async answerAskText(messageId: string, text: string, channelId?: string): Promise<{ status: number; code: string; message: string } | null> {
    return this.sendAskAnswer(messageId, channelId, (target) => this.api.answerAskText(target, messageId, text));
  }

  private async sendAskAnswer(
    messageId: string, channelId: string | undefined, send: (target: string) => Promise<MessageRow>,
  ): Promise<{ status: number; code: string; message: string } | null> {
    const state = this.store.getState();
    const target = channelId
      ?? Object.values(state.messages).flat().find((m) => m.id === messageId)?.channelId
      ?? state.activeChannelId;
    if (!target) return null;
    try {
      const m = await send(target);
      this.store.getState().upsertMessages(target, [m]);
      return null;
    } catch (e) {
      // 진 경합·권한 없음 — 서버가 참이다. 이미 정해졌으면(409) 그 카드를 다시 받아 맞춘다.
      await this.resyncAfterConflict(e, messageId);
      // 거절 이유는 삼키지 않고 돌려준다 — 카드가 열린 채 남는 409(`mandate_unavailable` 등)에 화면이 이유를 적는다.
      // 이유를 쓰지 않는 자리(옛 선택 카드)는 이 값을 버린다.
      if (e instanceof ApiError) return { status: e.status, code: e.code, message: e.message };
      return { status: 0, code: 'failed', message: e instanceof Error ? e.message : String(e) };
    }
  }

  /**
   * 카드가 409(이미 정해짐)를 받았으면 그 한 줄을 서버에서 다시 받는다(2026-10-24). 화면이 열린 카드를 그리는데
   * 서버는 이미 닫혔다고 하면 화면이 틀린 것이다 — 이벤트를 놓쳤거나 옛 페이지가 덮었다. 다시 받지 않으면 몇 번을
   * 눌러도 409 만 돌아오고 카드는 열린 채 남는다(그날 세 번 더 눌렀다). 다른 오류는 전처럼 삼킨다. 넣는 채널은 받은
   * 행의 것이다 — 부른 쪽 채널이 어긋나도 다른 채널 목록에 섞이지 않는다.
   */
  private async resyncAfterConflict(e: unknown, messageId: string): Promise<void> {
    if (!(e instanceof ApiError) || e.status !== 409) return;
    try {
      const fresh = await this.api.message(messageId);
      this.store.getState().upsertMessages(fresh.channelId, [fresh]);
    } catch {
      // 다시 받기도 실패하면 이벤트·다음 조회가 맞춘다.
    }
  }

  /**
   * 묶음 카드의 한 줄을 고른다(선택 카드 P1). `answerAsk` 와 같이 낙관적 갱신을 하지 않는다 — 묶음 행은 응답과
   * `message.updated` 로만 바뀌고, 줄의 상태는 카드가 원본을 다시 읽어 그린다. 거절 이유는 돌려줘 그 줄 안에 적는다.
   */
  async answerBundleItem(bundleId: string, channelId: string, rootId: string, optionId: string): Promise<{ status: number; code: string; message: string } | null> {
    try {
      const m = await this.api.answerBundleItem(channelId, bundleId, rootId, optionId);
      this.store.getState().upsertMessages(channelId, [m]);
      return null;
    } catch (e) {
      // 서버가 참이다 — 화면은 이벤트로 따라온다. 어느 줄이 왜 안 됐는지는 그 줄이 말한다.
      if (e instanceof ApiError) return { status: e.status, code: e.code, message: e.message };
      return { status: 0, code: 'failed', message: e instanceof Error ? e.message : String(e) };
    }
  }

  /** 「남은 n개 추천대로」. 줄마다 결과를 돌려준다 — 카드가 뺀 줄과 그 까닭을 보여 준다. 실패하면 null. */
  async acceptRecommendedBundle(bundleId: string, channelId: string): Promise<BundleAcceptResult[] | null> {
    try {
      const res = await this.api.acceptRecommendedBundle(channelId, bundleId);
      this.store.getState().upsertMessages(channelId, [res.message]);
      return res.results;
    } catch {
      return null;
    }
  }

  /**
   * **답하지 않기로 한다**(2026-09-09). `answerAsk` 와 같은 모양으로 두는 이유는 카드에서
   * 사람이 하는 일이 둘 중 하나이고 둘 다 그 물음을 닫는 것이기 때문이다.
   *
   * 낙관적 갱신을 하지 않는 것도 같다 — 화면은 이 응답과 `message.updated` 로만 바뀐다.
   */
  async closeAsk(messageId: string, channelId?: string): Promise<void> {
    const state = this.store.getState();
    const target = channelId
      ?? Object.values(state.messages).flat().find((m) => m.id === messageId)?.channelId
      ?? state.activeChannelId;
    if (!target) return;
    try {
      const m = await this.api.closeAsk(target, messageId);
      this.store.getState().upsertMessages(target, [m]);
    } catch (e) {
      // 진 경합(이미 답이 있다)·권한 없음 — 서버가 참이다. 409 면 그 카드를 다시 받아 맞춘다.
      await this.resyncAfterConflict(e, messageId);
    }
  }

  /**
   * **지금은 안 고른다(보류)**(s406). 닫기와 같은 문에 까닭 `held` 를 실어 보낸다. 낙관적 갱신을 하지 않는다 —
   * 화면은 돌아온 글의 `closedReason` 으로만 그린다(옛 서버는 「답하지 않기」로 닫아 돌려준다). 거절은 줄이 말하도록 돌려준다.
   */
  async holdAsk(messageId: string, channelId: string): Promise<HoldFailure | null> {
    try {
      const m = await this.api.closeAsk(channelId, messageId, 'held');
      this.store.getState().upsertMessages(channelId, [m]);
      return null;
    } catch (e) {
      // 그 사이 답이 왔거나 닫혔다 — 서버가 참이다. 카드를 다시 받아 맞춘다.
      await this.resyncAfterConflict(e, messageId);
      if (!(e instanceof ApiError) || e.status !== 409) return 'network';
      return e.code === 'hold_not_allowed' ? 'not_allowed' : 'rejected';
    }
  }

  /**
   * 입력 중임을 알린다. 소켓으로 보내는 유일한 방향이다(그 외는 서버 → 클라이언트 단방향).
   * 소켓이 없으면 조용히 넘긴다 — 입력 중 표시는 없어도 대화가 되는 기능이다.
   */
  notifyTyping(on: boolean): void {
    const { activeChannelId, threadRootId } = this.store.getState();
    // 스레드에서 쓰는 것도 그 채널에서 입력 중이다 — 채널 단위로 보낸다.
    void threadRootId;
    if (!activeChannelId) return;
    this.ws?.send({ type: on ? 'typing' : 'typing.stop', channelId: activeChannelId });
  }

  /** 파일을 고른 순간 올린다 — 전송 시점에 올리면 Enter 를 누르고 기다려야 한다. */
  upload(file: File, onProgress?: (fraction: number) => void, signal?: AbortSignal): Promise<AttachmentRow> {
    return this.api.upload(file, onProgress, signal);
  }

  fetchAttachment(id: string): Promise<Blob> {
    return this.api.fetchAttachment(id);
  }

  /**
   * 미리보기를 연다(④). 오른쪽 패널에 서고, 토큰은 패널이 열 때마다 받는다(`issuePreview`).
   * 같은 첨부를 다시 누르면 그대로 둔다 — 닫는 것은 패널의 ✕·Esc 다.
   */
  openArtifactPreview(attachment: AttachmentRow, from: 'channel' | 'thread' = 'channel', opts?: { expanded?: boolean }): void {
    const s = this.store.getState();
    s.set(opts?.expanded
      ? { artifactPreview: attachment, artifactPreviewFrom: from, artifactPreviewExpandSeq: s.artifactPreviewExpandSeq + 1 }
      : { artifactPreview: attachment, artifactPreviewFrom: from, artifactPreviewExpandSeq: 0 });
  }

  closeArtifactPreview(): void {
    this.store.getState().set({ artifactPreview: null, artifactPreviewFrom: null, artifactPreviewExpandSeq: 0 });
  }

  /** 서명 경로를 받아 프레임에 넣을 절대 URL 과 함께 준다. 실패는 호출부(패널)가 상태로 말한다. */
  async issuePreview(attachmentId: string): Promise<PreviewTicket & { url: string }> {
    const ticket = await this.api.issuePreview(attachmentId);
    return { ...ticket, url: this.api.previewUrl(ticket.path) };
  }

  fetchAvatar(accountId: string): Promise<Blob> {
    return this.api.fetchAvatar(accountId);
  }

  /**
   * 내 프로필 사진을 바꾼다(#159). 파일을 주면 기존 업로드 경로로 올린 뒤 그 첨부를 걸고,
   * `null` 을 주면 지운다 — 지우기는 **명시적 null** 이다.
   *
   * 서버가 받아들인 뒤에 화면을 갱신한다: 미리 그려 두면 서버가 거절한 사진(이미지가 아닌
   * 파일은 400 이다)이 잠깐 내 얼굴로 떴다가 사라진다.
   */
  async setAvatar(save: AvatarSave | null, onProgress?: (fraction: number) => void): Promise<void> {
    const { attachmentId, source } = save ? await this.uploadAvatarSave(save, onProgress) : { attachmentId: null, source: undefined };
    const { avatarAttachmentId } = await this.api.setAvatar(attachmentId, source);
    const me = this.store.getState().me;
    if (me) this.store.getState().applyAvatar(me.id, avatarAttachmentId);
  }

  /**
   * 사진 맞추기 저장의 업로드 두 걸음(S1): 새로 고른 원본이 있으면 먼저 올리고, 잘라 낸 정사각형을 올린다.
   * 진행률은 두 업로드를 바이트 크기 비율로 이어 붙인다 — 막대가 0→1 을 두 번 달리면 끝난 줄 알았다가 되돌아간다.
   * 다시 맞추기는 원본을 새로 올리지 않고 걸린 원본의 id 를 그대로 가리킨다.
   */
  private async uploadAvatarSave(
    save: AvatarSave, onProgress?: (fraction: number) => void,
  ): Promise<{ attachmentId: string; source: AvatarSourceRef }> {
    const original = save.source.kind === 'file' ? save.source.file : null;
    const total = (original?.size ?? 0) + save.cropped.size || 1;
    const head = (original?.size ?? 0) / total;
    const sourceId = save.source.kind === 'file'
      ? (await this.api.upload(save.source.file, onProgress ? (f) => onProgress(Math.min(f, 1) * head) : undefined)).id
      : save.source.attachmentId;
    const cropped = new File([save.cropped], save.cropped.type === 'image/webp' ? 'avatar.webp' : 'avatar.png', { type: save.cropped.type });
    const { id } = await this.api.upload(cropped, onProgress ? (f) => onProgress(head + Math.min(f, 1) * (1 - head)) : undefined);
    return { attachmentId: id, source: { attachmentId: sourceId, crop: save.crop } };
  }

  /** 사진 맞추기의 원본·지난 자리. 없으면 null(옛 사진·옛 서버). */
  fetchAvatarSource(accountId: string): Promise<{ blob: Blob; meta: AvatarSourceMeta } | null> {
    return this.api.fetchAvatarSource(accountId);
  }

  /**
   * 에이전트의 사진을 건다(identity 문서 Task 15-4). `setAvatar` 와 같은 두 걸음이다 —
   * 업로드는 기존 `POST /uploads` 를 쓰고, 여기서는 그 업로드 하나를 계정에 잇는다.
   *
   * 스토어의 계정 표를 함께 갱신한다: 그러지 않으면 방금 올린 사진이 설정 화면에만 보이고
   * 대화·그리드의 아바타는 옛 색으로 남는다. 반대로 설정 화면은 자기 상태를 들고 있어 스토어만으로는
   * 안 바뀐다 — 그래서 걸린 첨부 id 를 돌려준다.
   */
  async setAgentAvatar(
    agentId: string, save: AvatarSave | null, onProgress?: (fraction: number) => void,
  ): Promise<string | null> {
    const { attachmentId, source } = save ? await this.uploadAvatarSave(save, onProgress) : { attachmentId: null, source: undefined };
    const { avatarAttachmentId } = await this.api.setAgentAvatar(agentId, attachmentId, source);
    this.store.getState().applyAvatar(agentId, avatarAttachmentId);
    // 부르는 화면이 자기 상태(에이전트 설정의 `selected`·`agents`)를 같은 값으로 고치게 돌려준다.
    return avatarAttachmentId;
  }

  /**
   * 첨부를 사용자 디스크에 저장한다 — **저장 창을 먼저 띄우고**, 사람이 고른 자리에 쓴다(2026-10-23, 소유자 결정
   * 92bf2dea). 칩·확대 보기·미리보기 패널이 모두 이 함수를 부른다.
   *
   * - 순서: 저장 창(`pick`) → [취소]면 조용히 끝(받지도 않는다) → 바이트 받기(진행률, P2) → 쓰기(`write`) → 토스트.
   *   바이트를 먼저 받아야 하는 이유는 토큰을 URL 에 넣지 않기 위해서다(`fetchAttachment`).
   * - 진행은 `attachmentSaving` 하나에 적는다(`lib/attachmentSaveProgress.ts`). %가 바뀔 때만 적는다.
   * - 받는 중 [✕](`cancelAttachmentSave`)는 조용히 원래 칩으로 돌아간다. 받기 실패는 칩 「받기 실패 · 다시」+ Notice.
   *   취소·실패면 쓰지 않으므로 부분 파일이 남지 않는다(표는 Rust 상한에서 밀려난다).
   * - 브라우저(앵커)는 어디에 썼는지 모르므로 토스트가 없다.
   */
  async saveAttachment(attachment: AttachmentRow): Promise<void> {
    if (isSaveBusy(this.store.getState().attachmentSaving[attachment.id])) return;
    const mark = (state: AttachmentSaveState | null) => {
      const next = { ...this.store.getState().attachmentSaving };
      if (state) next[attachment.id] = state;
      else delete next[attachment.id];
      this.store.getState().set({ attachmentSaving: next });
    };
    const t = this.t();
    const saver = getFileSaver();
    let after: AttachmentSaveState | null = null;
    mark({ phase: 'choosing' });
    try {
      let target: SaveTarget | null;
      try {
        target = await saver.pick(attachment.filename);
      } catch {
        this.store.getState().pushNotice(t('attachment.saveFailed'));
        return;
      }
      if (!target) return;
      const abort = new AbortController();
      this.saveAborts.set(attachment.id, abort);
      let written = -1;
      let lastTotal: number | null = null;
      const onProgress = (loaded: number, total: number | null) => {
        // %가 바뀔 때만(전체를 모르면 일정 바이트마다) 적는다 — 조각마다 적으면 큰 파일에서 수천 번 다시 그린다.
        const step = total ? Math.floor((loaded / total) * 100) : Math.floor(loaded / UNKNOWN_TOTAL_STEP);
        lastTotal = total;
        if (step === written) return;
        written = step;
        mark({ phase: 'fetching', loaded, total });
      };
      onProgress(0, attachment.sizeBytes > 0 ? attachment.sizeBytes : null);
      let blob: Blob;
      try {
        blob = await this.api.fetchAttachment(attachment.id, { onProgress, signal: abort.signal });
      } catch (e) {
        if (abort.signal.aborted) return;
        after = { phase: 'failed' };
        this.store.getState().pushNotice(
          t(e instanceof ApiError && e.code === 'attachment_missing'
            ? 'attachment.missing'
            : 'attachment.fetchFailed'),
        );
        return;
      } finally {
        this.saveAborts.delete(attachment.id);
      }
      // 다 받았다 — 쓰는 동안은 멈출 수 없으므로 [✕]를 감춘다(security #1476 n1).
      mark({ phase: 'writing', loaded: lastTotal ?? blob.size, total: lastTotal });
      try {
        await saver.write(target, blob);
      } catch {
        this.store.getState().pushNotice(t('attachment.saveFailed'));
        return;
      }
      if (target.folder !== null) {
        this.store.getState().set({
          saveToast: { id: ++this.saveToastSeq, name: target.name, folder: target.folder, token: target.token },
        });
      }
    } finally {
      mark(after);
    }
  }

  /** 받는 중인 첨부 저장을 멈춘다(칩의 [✕]). 아무 말 없이 원래 칩으로 돌아간다. 받는 중이 아니면 아무것도 안 한다. */
  cancelAttachmentSave(attachmentId: string): void {
    this.saveAborts.get(attachmentId)?.abort();
  }

  /** 저장 토스트의 [Finder에서 보기]. 실패하면 Notice 로 말한다. */
  async revealSavedAttachment(token: number): Promise<void> {
    try {
      await getFileSaver().reveal(token);
    } catch {
      this.store.getState().pushNotice(this.t()('attachment.revealFailed'));
    }
  }

  /**
   * 리액션을 켜고 끈다. 서버가 받아들인 뒤에 화면을 갱신한다 — 미리 그려 두면 서버가 거절한
   * 리액션(개수 상한·권한)이 새로고침에서 사라져 사용자가 무엇이 진짜인지 알 수 없다.
   * 뒤이어 오는 소켓 이벤트는 같은 결과를 내므로(멱등) 두 번 반영되지 않는다.
   */
  async toggleReaction(channelId: string, messageId: string, emoji: string, on: boolean): Promise<void> {
    const me = this.store.getState().me;
    if (!me) return;
    if (on) await this.api.addReaction(channelId, messageId, emoji);
    else await this.api.removeReaction(channelId, messageId, emoji);
    this.store.getState().applyReaction(channelId, messageId, emoji, me.id, on);
  }

  async editMessage(messageId: string, body: string): Promise<void> {
    const { activeChannelId } = this.store.getState();
    if (!activeChannelId || !body.trim()) return;
    const { message: updated, mentionSkipped } = await this.api.editMessage(activeChannelId, messageId, body);
    this.store.getState().upsertMessages(activeChannelId, [updated]);
    // 수정으로 넣은 멘션이 **부르지 않았을 때만** 말한다(076) — 조용히 사라지면 사람은 "왜 안
    // 오나"를 묻고, 그 답이 화면에 없다. 불렀을 때는 상단 띠로 알리지 않는다(소유자, 10-06).
    if (mentionSkipped) {
      this.store.getState().pushNotice(
        mentionSkipped === 'too_old'
          ? this.t()('notice.editMentionTooOld')
          : this.t()('notice.editMentionAgent'),
      );
    }
  }

  /**
   * 채널로 잘못 내보낸 스레드 답을 채널에서 거둔다(#231 되돌리기).
   *
   * `deleteMessage` 와 달리 **스토어에서 빼지 않는다** — 메시지는 스레드에 그대로 있고
   * 갱신된 행을 덮어쓰기만 한다. 채널 목록은 `alsoInChannel` 로 거르므로(`ChannelPane`)
   * 그 한 값이 false 로 바뀌는 것만으로 채널에서 사라지고 스레드에는 남는다.
   *
   * 열려 있는 스레드를 닫지 않는 이유도 같다: 없어진 것이 아니다.
   */
  async recallFromChannel(messageId: string): Promise<void> {
    const { activeChannelId } = this.store.getState();
    if (!activeChannelId) return;
    const updated = await this.api.recallFromChannel(activeChannelId, messageId);
    this.store.getState().upsertMessages(activeChannelId, [updated]);
  }

  /**
   * 이미 쓴 스레드 답을 나중에 채널로 올린다(거두기의 반대).
   *
   * `send` 를 부르지 않는다 — 새 메시지를 만드는 것이 아니라 있던 메시지 하나가
   * 채널에도 보이게 되는 것이다. 그래서 여기서도 갱신된 행을 덮어쓰기만 하고,
   * 채널 목록은 `alsoInChannel` 로 거르므로(`ChannelPane`) 그 한 값으로 채널에 나타난다.
   *
   * **채널 목록에서 이 메시지는 원래 자리(`seq`)에 나타난다.** 방금 올렸어도 맨 아래가
   * 아니다 — `seq` 를 새로 주면 같은 메시지가 두 번 온 것이 되어 읽음 경계가 뒤로 밀린다.
   */
  async postToChannel(messageId: string): Promise<void> {
    const { activeChannelId } = this.store.getState();
    if (!activeChannelId) return;
    const updated = await this.api.postToChannel(activeChannelId, messageId);
    this.store.getState().upsertMessages(activeChannelId, [updated]);
  }

  /**
   * 이 채널의 고정 목록을 서버에서 다시 받는다(#218).
   *
   * 델타가 아니라 목록 전체를 갈아 끼운다: 핀은 채널 전역 상태라 다른 사람이 고정·해제한
   * 것도 섞여 들어오고, 그때 내 로컬 델타만 쌓으면 화면이 서버와 조용히 갈라진다.
   */
  async loadPins(channelId: string): Promise<void> {
    const pins = await this.api.pins(channelId);
    const store = this.store.getState();
    store.set({ pins: { ...store.pins, [channelId]: pins } });
  }

  /**
   * 고정한다. 성공 응답의 핀을 목록에 얹지 않고 **다시 받아 온다** — 정렬(최근 순)이
   * 서버의 것이라 여기서 자리를 추측하면 다음 새로고침에 순서가 바뀐다.
   *
   * 실패를 삼키지 않는다: 보관된 채널이나 남의 DM 은 서버가 403 을 주고, 그 사실이
   * 사람에게 보여야 한다 — 조용히 아무 일도 안 하면 계속 다시 누른다.
   */
  async pinMessage(channelId: string, messageId: string): Promise<void> {
    try {
      await this.api.pinMessage(channelId, messageId);
    } catch (e) {
      this.store.getState().pushNotice(
        e instanceof ApiError && e.code === 'channel_archived'
          ? this.t()('notice.pinArchived')
          : this.t()('notice.pinFailed'),
      );
      return;
    }
    await this.loadPins(channelId);
  }

  /** 해제한다. 고정한 사람도 admin 도 아니면 서버가 403 을 주고, 그 사유를 그대로 보여 준다. */
  async unpinMessage(channelId: string, messageId: string): Promise<void> {
    try {
      await this.api.unpinMessage(channelId, messageId);
    } catch (e) {
      this.store.getState().pushNotice(
        e instanceof ApiError && e.status === 403
          ? this.t()('notice.unpinForbidden')
          : this.t()('notice.unpinFailed'),
      );
      return;
    }
    await this.loadPins(channelId);
  }

  /**
   * 채널 문서를 서버에서 받는다(#188).
   *
   * **실패를 삼키지 않는다** — try/catch 로 빈 문서를 넣으면 "못 읽었다"가 "비어 있다"로
   * 보이고, 그 위에 저장하면 남의 문서를 빈 본문으로 덮어쓴다. 던지는 것이 호출부의
   * 책임을 강제한다.
   */
  async loadChannelDoc(channelId: string): Promise<ChannelDoc> {
    const doc = await this.api.channelDoc(channelId);
    const store = this.store.getState();
    store.set({ channelDocs: { ...store.channelDocs, [channelId]: doc } });
    return doc;
  }

  /**
   * 채널 문서를 저장한다(#188).
   *
   * 409 `doc_stale` 도 그대로 던진다 — 여기서 삼키면 화면은 저장된 줄 안다. 다만 그 오류가
   * 실어 온 **현재 본문**은 스토어에 반영한다: 사람이 두 판을 나란히 보고 판단해야 하므로
   * 화면이 그 값을 필요로 하고, 다시 저장할 때 쓸 `expectedUpdatedAt` 도 그 값에서 온다.
   */
  async saveChannelDoc(
    channelId: string, body: string, expectedUpdatedAt: number | null,
  ): Promise<ChannelDoc> {
    try {
      const doc = await this.api.updateChannelDoc(channelId, body, expectedUpdatedAt);
      const store = this.store.getState();
      store.set({ channelDocs: { ...store.channelDocs, [channelId]: doc } });
      return doc;
    } catch (err) {
      if (err instanceof ApiError && err.code === 'doc_stale') {
        const current = (err.payload as { doc?: ChannelDoc } | null)?.doc;
        if (current) {
          const store = this.store.getState();
          store.set({ channelDocs: { ...store.channelDocs, [channelId]: current } });
        }
      }
      throw err;
    }
  }

  async deleteMessage(messageId: string): Promise<void> {
    const { activeChannelId, threadRootId } = this.store.getState();
    if (!activeChannelId) return;
    const tombstone = await this.api.deleteMessage(activeChannelId, messageId);
    // 삭제 신호보다 이 응답이 먼저 오면 신호 쪽은 치울 것이 없다 — 앞의 글은 여기서 다시 묻는다.
    if (this.dropDmHead(messageId)) this.swallow(this.refreshDms());
    /**
     * 답글이 남은 스레드 머리를 지우면 서버가 **자리표시자 행**을 돌려준다. 그것을 목록에서
     * 빼면 살아 있는 답글로 들어갈 문이 함께 사라진다 — 신고된 결함의 반대 방향이다.
     * 그래서 빼지 않고 덮고, **스레드도 닫지 않는다**: 지운 것은 내 첫 줄이고 그 아래
     * 히스토리는 그대로 있다.
     */
    if (tombstone) {
      this.store.getState().upsertMessages(activeChannelId, [tombstone]);
      return;
    }
    this.store.getState().removeMessage(activeChannelId, messageId);
    // 내가 지운 경우에도 같다. WS 이벤트를 기다리지 않고 즉시 닫는다.
    if (threadRootId === messageId) this.store.getState().set({ threadRootId: null });
  }

  listAgents(): Promise<import('@harkroom/shared').AgentView[]> {
    return this.api.listAgents();
  }

  /**
   * 생성·PAT 발급·키체인 저장·선택적 즉시 기동을 한 흐름으로 묶는다.
   * 러너 준비 실패는 RunnerState 에 남고, 이미 성공한 계정 생성과 PAT 원문은 호출자에게
   * 그대로 돌려준다 — 화면이 "생성 실패"라고 거짓말하거나 유일한 PAT 를 잃으면 안 된다.
   */
  /**
   * 만든 에이전트를 **이 기기의 오퍼레이터**에 붙인다 — 능력(로컬 설정) → 배정 순서다.
   *
   * 순서가 계약이다: 서버는 오퍼레이터가 "그 에이전트를 돌릴 수 있다"고 낸 뒤에만 배정을
   * 받는다(`assignmentRoutes.ts` 의 `not_capable`). 그 능력은 앱이 소켓으로 로컬 설정을
   * 고치면 오퍼레이터가 **웹소켓으로** 서버에 내는 값이라, 이 HTTP 요청이 그 프레임을
   * 앞지를 수 있다 — 그래서 `not_capable` 은 실패가 아니라 "아직"이고, 왕복 한 번을
   * 기다렸다 다시 부른다. 몇 번을 기다려도 안 되면 그때가 진짜 실패다.
   */
  private async attachToLocalOperator(
    agentId: string, target: { baseUrl: string; operatorId: string; workingDir?: string },
  ): Promise<void> {
    await setLocalAgent(target.baseUrl, agentId, target.workingDir ? { workingDir: target.workingDir } : {});
    for (let attempt = 0; ; attempt++) {
      try {
        await this.api.assignAgent(agentId, target.operatorId);
        return;
      } catch (err) {
        if (attempt >= 4 || !(err instanceof ApiError) || err.code !== 'not_capable') throw err;
        await new Promise((resolve) => setTimeout(resolve, 300));
      }
    }
  }

  /**
   * 이 에이전트를 **이 맥에서 돌린다** — 이 맥 오퍼레이터 설정에 넣고 서버 배정을 이 맥으로 쓴다(풀 ↔ 이 맥 배정,
   * 계정 풀 칸의 [이 맥에서 돌리기]). 설정에 이미 있으면 건드리지 않는다 — 다시 쓰면 작업 폴더를 지운다.
   * 오퍼레이터가 아직 능력을 알리지 못했으면(`not_capable`) 만들기 흐름과 같게 잠깐 다시 해 본다.
   */
  async assignAgentHere(
    agentId: string, target: { baseUrl: string; operatorId: string },
  ): Promise<import('@harkroom/shared').AgentAssignmentView> {
    const cur = (await listLocalAgents(target.baseUrl)).communities.find((c) => c.baseUrl === target.baseUrl)?.agents[agentId];
    if (cur === undefined) await setLocalAgent(target.baseUrl, agentId, {});
    for (let attempt = 0; ; attempt++) {
      try {
        return await this.api.assignAgent(agentId, target.operatorId);
      } catch (err) {
        if (attempt >= 4 || !(err instanceof ApiError) || err.code !== 'not_capable') throw err;
        await new Promise((resolve) => setTimeout(resolve, 300));
      }
    }
  }

  async createAgent(
    input: { handle: string; displayName: string } & Partial<import('@harkroom/shared').AgentConfig>,
    opts?: {
      claudePools?: string[];
      localOperator?: { baseUrl: string; operatorId: string; workingDir?: string };
      /** 만들기 화면의 API 키 연결(n19). 이 맥에서 돌릴 때만 쓴다(`localOperator` 가 있어야 한다). 비밀은 내 것이어야 한다(서버가 다시 판정). */
      providerLane?: { config: import('@harkroom/shared/providerLane').ProviderLaneConfig; secretId: string };
    },
  ): Promise<{ agent: import('@harkroom/shared').AgentView; poolError: string | null; attachError: string | null; lane?: CreateLaneResult }> {
    const agent = await this.api.createAgent(input);
    /**
     * **계정 디렉터리를 다시 읽는다**(10-23). 스토어의 `accounts` 는 기동 때와 「모르는 계정이 이벤트에 나올 때」만 채워지는데,
     * 서버는 에이전트를 만들어도 이벤트를 내지 않는다 — 그래서 방금 만든 에이전트가 스토어에 없어 비밀 허락 고르기
     * (`SecretAgentPicker`, 스토어에서 「내 에이전트」를 고른다)에 「My agents · 0」으로 빠졌다. 실패는 생성을 되돌리지 않는다.
     */
    await this.refreshAccounts({ force: true }).catch(() => undefined);
    /**
     * 계정 풀 배정은 이 기기의 로컬 값이다(`useAgentPool` 머리말) — 서버로 가지 않으므로
     * `input` 에 실을 수 없고, 별도 인자로 받는다. 러너는 오퍼레이터가 배정을 받아 띄우며
     * 풀은 그때 읽힌다(단계 2 뒤로 `HARKROOM_CLAUDE_POOL` 은 오퍼레이터의 로컬 설정이다).
     *
     * **실패가 생성을 되돌리지 않는다.** 계정은 이미 만들어졌다 — 여기서 던지면 화면이
     * "만들지 못했다"를 그린다. 대신 사유를 돌려주고, 화면이 "만들어졌지만 풀은 배정하지
     * 못했다"를 말한다.
     */
    let poolError: string | null = null;
    if (opts?.claudePools?.length) {
      try {
        await assignAgentPools(agent.id, opts.claudePools);
      } catch (err) {
        poolError = errorText(err, this.t());
      }
    }
    /**
     * **배정이 마지막이다.** 배정을 쓰는 순간 오퍼레이터가 러너를 띄우므로, 그 전에 쓰여야
     * 하는 것(계정 풀)은 이미 위에서 끝나 있어야 한다 — 순서를 바꾸면 첫 러너가 풀 없이 뜬다.
     *
     * 풀과 같은 규율로 **실패가 생성을 되돌리지 않는다**: 계정은 이미 있고, 사람은 상세
     * 화면에서 손으로 배정할 수 있다. 사유만 돌려준다.
     */
    if (opts?.providerLane && opts.localOperator) {
      return { agent, poolError, attachError: null, lane: await this.createWithLane(agent.id, opts.localOperator, opts.providerLane) };
    }
    let attachError: string | null = null;
    if (opts?.localOperator) {
      try {
        await this.attachToLocalOperator(agent.id, opts.localOperator);
      } catch (err) {
        attachError = errorText(err, this.t());
      }
    }
    return { agent, poolError, attachError };
  }

  /**
   * 만들기의 API 키 연결 단계(n19, security G1~G5). 순서가 핵심이다:
   * 1. **lane 설정을 배정보다 먼저** 이 맥에 쓴다 — 배정을 쓰는 순간 러너가 뜨고, 그때 lane 이 있어야 처음부터 API 키로 뜬다(계정 풀로 안 돈다).
   * 2. 배정(이 맥에서 띄우기).
   * 3. 비밀 주기 — 비밀 화면의 Give 와 **같은 호출**이다(`putSecretGrant`, 이 맥에 묶는 `operator: 'current'`). 서버는 배정된 에이전트에게만
   *    이 꼴을 받으므로(배정 없음이면 409) 배정 뒤에 한다. 그 사이에 턴이 오면 「허락 없음」으로 실패한다(닫힌 쪽).
   * 앞 단계가 실패하면 뒤 단계는 하지 않는다. 주기가 실패하면 **배정을 되돌린다** — 「API 키로」 고른 에이전트가 허락 없이 붙어 있지 않게.
   */
  private async createWithLane(
    agentId: string,
    target: { baseUrl: string; operatorId: string; workingDir?: string },
    lane: { config: import('@harkroom/shared/providerLane').ProviderLaneConfig; secretId: string },
  ): Promise<CreateLaneResult> {
    const out: CreateLaneResult = { saved: 'skip', given: 'skip', running: 'skip', reason: null };
    try {
      await setLocalAgentProviderLane(target.baseUrl, agentId, lane.config);
      out.saved = 'ok';
    } catch (err) {
      return { ...out, saved: 'fail', reason: errorText(err, this.t()) };
    }
    try {
      await this.attachToLocalOperator(agentId, target);
    } catch (err) {
      return { ...out, running: 'fail', reason: errorText(err, this.t()) };
    }
    try {
      await this.putSecretGrant(lane.secretId, { agentId, channelId: null, operator: 'current' });
      return { ...out, given: 'ok', running: 'ok' };
    } catch (err) {
      const reason = errorText(err, this.t());
      // 되돌리기도 실패하면 붙은 채로 남는다 — 그 턴들은 「허락 없음」으로 실패하고 계정 풀로 돌지 않는다. 그 사실을 그대로 알린다.
      const undone = await this.api.unassignAgent(agentId).then(() => true, () => false);
      return { ...out, given: 'fail', running: undone ? 'skip' : 'ok', reason };
    }
  }

  updateAgent(
    id: string,
    patch: Partial<import('@harkroom/shared').AgentConfig>
      & { handle?: string; displayName?: string; mcpServers?: string[]; trustSiblings?: boolean; sharedInstructions?: boolean; sharedInstructionsRevision?: number },
  ): Promise<import('@harkroom/shared').AgentView> {
    return this.api.updateAgent(id, patch);
  }

  /** 러너 재시작(배정 유지). 실패를 삼키지 않는다 — 409 의 사유를 화면이 말한다. */
  restartAgent(agentId: string, operatorId?: string): Promise<{ operatorId: string; operatorIds?: string[] }> {
    return this.api.restartAgent(agentId, operatorId);
  }

  /** #129: 러너 종료 요청. 실패를 삼키지 않는다 — 요청이 갔는지 화면이 말해야 한다. */
  listAgentStates(connections = false) { return this.api.listAgentStates(connections); }
  getAgentActivity(agentId: string) { return this.api.getAgentActivity(agentId); }
  clearExpiredToolGrants(accountId: string) { return this.api.clearExpiredToolGrants(accountId); }

  requestAgentStop(agentId: string): Promise<import('@harkroom/shared').AgentView> {
    return this.api.requestAgentStop(agentId);
  }

  /**
   * #427: 그 요청을 되돌린다. 위와 같은 이유로 실패를 삼키지 않는다.
   *
   * **여기서 러너를 띄우지 않는다.** 되돌리기는 서버 정의에서 시각을 지울 뿐이고, 그 뒤
   * `startAll` 이 도는 순간(다음 기동·자동 기동 토글) 필터가 그 에이전트를 다시 고른다.
   * 여기서 `runnerLauncher.startOne` 을 부르고 싶어지지만 그러면 안 된다 — 이 조작의 뜻은
   * "지금 띄워라"가 아니라 "더 이상 막지 마라"이고, 둘을 섞으면 서버 정의와 앱 동작이
   * 갈릴 때(예: 되돌리기는 성공했는데 기동은 실패) 화면이 무엇을 말해야 할지 모른다.
   */
  undoAgentStopRequest(agentId: string): Promise<import('@harkroom/shared').AgentView> {
    return this.api.undoAgentStopRequest(agentId);
  }

  /**
   * #251: 에이전트 비활성화/재활성화. 설정 저장(`updateAgent`)과 별도 경로인 이유는
   * `api.setAgentDisabled` 주석에 있다.
   *
   * **스토어의 계정 표를 함께 갱신한다.** 이 사실을 읽는 화면은 설정 화면이 아니다 —
   * 멘션 후보를 거르는 `Composer` 와 `비활성` 배지를 그리는 `Directory` 가 스토어의
   * `accounts` 를 본다(shared 의 `AccountView.disabled` 주석). 설정 화면의 지역 상태만
   * 고치면 끈 직후에도 그 에이전트가 여전히 자동완성에 뜨고, 부른 사람은 답이 올 것이라
   * 믿는다. 갱신을 여기서 하는 이유는 스토어를 아는 곳이 컨트롤러 하나이기 때문이다.
   *
   * 서버가 돌려준 뷰를 그대로 넣는다 — 목록을 다시 받아 오지 않는 이유는 `AgentView` 가
   * `AccountView` 를 포함해서 이미 정본이고, 다시 받으면 그 사이의 다른 변경까지 섞여
   * "내가 방금 한 일"과 구분되지 않기 때문이다.
   */
  async setAgentDisabled(
    agentId: string, disabled: boolean,
  ): Promise<import('@harkroom/shared').AgentView> {
    const updated = await this.api.setAgentDisabled(agentId, disabled);
    const store = this.store.getState();
    store.set({ accounts: { ...store.accounts, [updated.id]: updated } });
    return updated;
  }

  /**
   * #836: 에이전트를 명부에서 내린다. 되돌리는 길이 없다.
   *
   * **스토어의 계정 표에서도 뺀다** — `setAgentDisabled` 가 표를 갱신하는 것과 같은 이유다.
   * 여기서는 갱신이 아니라 제거인데, 서버가 돌려줄 정의가 없기 때문이 아니라 이 에이전트를
   * 더는 부를 수 없기 때문이다: 남겨 두면 지운 직후에도 자동완성에 떠서, 부른 사람은 답이
   * 올 것이라 믿는다.
   *
   * 지운 계정의 **과거 메시지는 작성자를 잃지 않는다** — 다음 디렉터리 갱신이 `deleted: true`
   * 인 그 행을 다시 실어 준다(서버가 빼지 않는다, `AccountView.deleted` 주석). 여기서 빼는
   * 것은 그 사이의 자동완성을 막기 위한 것이지 이력을 지우는 것이 아니다.
   */
  async deleteAgent(agentId: string): Promise<void> {
    await this.api.deleteAgent(agentId);
    const store = this.store.getState();
    const accounts = { ...store.accounts };
    delete accounts[agentId];
    store.set({ accounts });
  }

  /** #171: 새 에이전트의 기본값. 실패를 삼키지 않는다 — 화면이 실패를 그려야 한다. */
  agentDefaults(): Promise<import('@harkroom/shared').AgentDefaults> {
    return this.api.agentDefaults();
  }

  updateAgentDefaults(
    patch: Partial<import('@harkroom/shared').AgentDefaults>,
  ): Promise<import('@harkroom/shared').AgentDefaults> {
    return this.api.updateAgentDefaults(patch);
  }

  /** 공통 지시문. 실패를 삼키지 않는다 — 409 에 함께 온 지금 판·새 미리보기를 화면이 읽는다. */
  sharedInstructions(): ReturnType<ApiClient['sharedInstructions']> { return this.api.sharedInstructions(); }
  sharedInstructionsRevisions(...a: Parameters<ApiClient['sharedInstructionsRevisions']>): ReturnType<ApiClient['sharedInstructionsRevisions']> {
    return this.api.sharedInstructionsRevisions(...a);
  }
  sharedInstructionsRevision(revision: number): ReturnType<ApiClient['sharedInstructionsRevision']> {
    return this.api.sharedInstructionsRevision(revision);
  }
  sharedInstructionsReceivers(): ReturnType<ApiClient['sharedInstructionsReceivers']> { return this.api.sharedInstructionsReceivers(); }
  previewSharedInstructions(...a: Parameters<ApiClient['previewSharedInstructions']>): ReturnType<ApiClient['previewSharedInstructions']> {
    return this.api.previewSharedInstructions(...a);
  }
  saveSharedInstructions(...a: Parameters<ApiClient['saveSharedInstructions']>): ReturnType<ApiClient['saveSharedInstructions']> {
    return this.api.saveSharedInstructions(...a);
  }
  revertSharedInstructions(...a: Parameters<ApiClient['revertSharedInstructions']>): ReturnType<ApiClient['revertSharedInstructions']> {
    return this.api.revertSharedInstructions(...a);
  }
  setSharedInstructionsReceivers(
    ...a: Parameters<ApiClient['setSharedInstructionsReceivers']>
  ): ReturnType<ApiClient['setSharedInstructionsReceivers']> {
    return this.api.setSharedInstructionsReceivers(...a);
  }

  /** 투영 설정. admin 전용이라 실패를 삼키지 않는다 — 화면이 실패를 그려야 한다. */
  projectionConfig(): Promise<import('@harkroom/shared').ProjectionConfigView> {
    return this.api.projectionConfig();
  }

  setProjectionConfig(
    url: string | null,
  ): Promise<import('@harkroom/shared').ProjectionConfigView> {
    return this.api.setProjectionConfig(url);
  }

  /**
   * 투영 상태를 **지금** 다시 읽는다. 저장 직후에 쓴다.
   *
   * 정기 갱신은 60 초 주기다(`projectionRefreshInterval`). 그 주기에 맡기면 방금 켠 투영이
   * 최대 1 분 동안 꺼진 것처럼 보이고 사용자는 저장이 실패했다고 읽는다.
   *
   * 화면이 `api.projectionStatus()` 를 직접 부르지 않는 이유: `refreshProjectionStatus` 가
   * 지키는 규칙(**실패를 삼키지 않고 `projectionStatusError` 로 올린다**)을 한 벌 더
   * 적지 않기 위해서다.
   */
  refreshProjection(): Promise<void> {
    return this.refreshProjectionStatus();
  }

  /** #139: 에이전트 메모리. 실패를 삼키지 않는다 — 호출부가 "없다" 와 "못 읽었다" 를 가른다. */
  agentMemory(agentId: string): Promise<MemoryEntry[]> {
    return this.api.agentMemory(agentId);
  }

  putAgentMemory(agentId: string, slug: string, edit: MemoryEdit): Promise<{ ok: true }> {
    return this.api.putAgentMemory(agentId, slug, edit);
  }

  confirmAgentMemory(agentId: string, slug: string): Promise<{ ok: true }> {
    return this.api.confirmAgentMemory(agentId, slug);
  }

  memoryCleanupSchedule(): Promise<CleanupSchedule> {
    return this.api.memoryCleanupSchedule();
  }

  setMemoryCleanupSchedule(s: CleanupSchedule): Promise<CleanupSchedule> {
    return this.api.setMemoryCleanupSchedule(s);
  }

  agentMemoryCleanup(agentId: string): Promise<AgentCleanup> {
    return this.api.agentMemoryCleanup(agentId);
  }

  setAgentMemoryCleanup(agentId: string, enabled: boolean): Promise<{ ok: true; enabled: boolean }> {
    return this.api.setAgentMemoryCleanup(agentId, enabled);
  }

  agentBackground(agentId: string): Promise<AgentBackground> {
    return this.api.agentBackground(agentId);
  }

  setAgentBackground(agentId: string, enabled: boolean): Promise<{ ok: true; enabled: boolean }> {
    return this.api.setAgentBackground(agentId, enabled);
  }

  agentBackgroundRun(agentId: string, runId: string): Promise<BackgroundChange[]> {
    return this.api.agentBackgroundRun(agentId, runId);
  }

  revertAgentBackgroundRun(agentId: string, runId: string): Promise<RevertResult> {
    return this.api.revertAgentBackgroundRun(agentId, runId);
  }

  agentMemoryAudit(agentId: string): Promise<MemoryAudit> {
    return this.api.agentMemoryAudit(agentId);
  }

  archiveAgentMemories(agentId: string, slugs: string[]): Promise<{ slug: string; result: MemoryBatchResult }[]> {
    return this.api.archiveAgentMemories(agentId, slugs);
  }

  unarchiveAgentMemories(agentId: string, slugs: string[]): Promise<{ slug: string; result: MemoryBatchResult }[]> {
    return this.api.unarchiveAgentMemories(agentId, slugs);
  }

  agentMemoryRevisions(agentId: string, slug: string): Promise<MemoryRevision[]> {
    return this.api.agentMemoryRevisions(agentId, slug);
  }

  deleteAgentMemory(agentId: string, slug: string): Promise<void> {
    return this.api.deleteAgentMemory(agentId, slug);
  }

  listPats(accountId: string): Promise<import('@harkroom/shared').PatView[]> {
    return this.api.listPats(accountId);
  }

  revokePat(accountId: string, label: string): Promise<{ revoked: number }> {
    return this.api.revokePat(accountId, label);
  }

  /**
   * 핸들 집합 관리(#285). **모든 변경이 스토어의 `groups` 를 함께 고친다.**
   *
   * 이유는 위 `setAgentDisabled` 와 같다: 이 사실을 읽는 화면은 설정 화면이 아니라
   * 작성창의 멘션 후보다. 설정 화면의 지역 상태만 고치면 이름을 바꾼 직후에도 후보에는
   * 옛 이름이 남고, 부르는 사람은 자기가 고친 것이 반영되지 않았다고 읽는다.
   *
   * 목록을 다시 받아 오지 않고 서버가 돌려준 행을 그대로 넣는 것도 같은 이유다 — 다시
   * 받으면 그 사이의 다른 변경까지 섞여 "내가 방금 한 일"과 구분되지 않는다.
   */
  async createHandleGroup(input: { handle: string; displayName: string }): Promise<HandleGroupRow> {
    const group = await this.api.createHandleGroup(input);
    const store = this.store.getState();
    store.set({ groups: [...store.groups, group] });
    return group;
  }

  getHandleGroup(id: string): Promise<{ group: HandleGroupRow; members: string[] }> {
    return this.api.getHandleGroup(id);
  }

  async updateHandleGroup(id: string, patch: { displayName: string }): Promise<HandleGroupRow> {
    const updated = await this.api.updateHandleGroup(id, patch);
    const store = this.store.getState();
    store.set({ groups: store.groups.map((g) => (g.id === id ? updated : g)) });
    return updated;
  }

  async deleteHandleGroup(id: string): Promise<void> {
    await this.api.deleteHandleGroup(id);
    const store = this.store.getState();
    store.set({ groups: store.groups.filter((g) => g.id !== id) });
  }

  /**
   * 구성원 추가·제거. 라우트는 **바뀐 뒤의 명단 전체**를 준다 — 그래서 후보에 보이는
   * 구성원 수를 추측하지 않고 그 길이로 정확히 고친다. 추측(±1)으로 두면 같은 계정을
   * 두 번 넣는 요청에서 수가 실제와 갈라지고, 그 어긋남은 다음 조회까지 화면에 남는다.
   */
  private applyGroupMembers(id: string, members: string[]): string[] {
    const store = this.store.getState();
    store.set({
      groups: store.groups.map((g) => (g.id === id ? { ...g, memberCount: members.length } : g)),
    });
    return members;
  }

  async addHandleGroupMembers(id: string, accountIds: string[]): Promise<string[]> {
    const { members } = await this.api.addHandleGroupMembers(id, accountIds);
    return this.applyGroupMembers(id, members);
  }

  async removeHandleGroupMembers(id: string, accountIds: string[]): Promise<string[]> {
    const { members } = await this.api.removeHandleGroupMembers(id, accountIds);
    return this.applyGroupMembers(id, members);
  }

  /**
   * 채널을 만들고 목록에 반영한 뒤 그 채널을 연다 — `startDm` 과 같은 모양이다.
   * 컴포넌트가 `api` 를 직접 부르고 스토어를 손으로 갱신하면 그 절차가 화면마다 흩어지고,
   * 서버가 채운 필드(kind·topic 기본값)를 클라이언트가 추측하게 된다. 목록은 다시 받아온다.
   */
  async createChannel(name: string, visibility: 'public' | 'private' = 'public'): Promise<ChannelRow> {
    const created = await this.api.createChannel({ name, visibility });
    this.store.getState().set({ channels: await this.api.channels() });
    await this.openChannel(created.id);
    return created;
  }

  /**
   * 멤버 목록을 받아 스토어에 넣는다. **실패를 빈 목록으로 삼키지 않는다** — 조회가
   * 실패했는데 화면이 "멤버 없음"을 그리면, private 채널에서 그것은 "이 채널은 아무도
   * 볼 수 없다"는 거짓 사실이 되고 나가기 경고가 사라진다. 던져서 호출부가 안내하게 한다.
   */
  async loadChannelMembers(channelId: string): Promise<ChannelMemberRow[]> {
    const members = await this.api.channelMembers(channelId);
    const store = this.store.getState();
    store.set({ channelMembers: { ...store.channelMembers, [channelId]: members } });
    return members;
  }

  /**
   * 이 채널의 자동 멘션 목록(#173)을 서버에서 다시 받는다. 핀과 같이 목록 전체를 갈아 끼운다
   * — admin 이 다른 기기에서 바꾼 것도 섞여 들어오므로 로컬 델타는 갈라진다.
   * **실패를 빈 목록으로 삼키지 않는다** — 빈 목록은 "아무도 안 부른다"는 거짓 사실이 된다.
   */
  /** 칩 고르개의 재료(079) — 하네스·기본값·하네스가 밝힌 모델 목록. */
  agentModelOptions(agentId: string): Promise<AgentModelOptions> {
    return this.api.agentModelOptions(agentId);
  }
  agentHarnesses(agentId: string): Promise<string[]> {
    return this.api.agentHarnesses(agentId);
  }

  /** 스레드 계획판을 받아 둔다(P4). 실패는 던진다 — 삼킬지는 부르는 쪽이 정한다. */
  async loadThreadPlan(rootId: string): Promise<ThreadPlanView | null> {
    const plan = await this.api.threadPlan(rootId);
    const store = this.store.getState();
    // 엇갈려 도착한 옛 판은 버린다(architect R1) — 늦게 온 응답이 새 판을 덮지 않게. 기준은 rev 가 아니라 updatedAt 이다(R3):
    // rev 는 지웠다 다시 세우면 1로 돌아가지만, 다시 세운 판의 updatedAt 은 늘 더 늦다.
    const held = store.threadPlans[rootId];
    if (held && plan && Date.parse(plan.updatedAt) < Date.parse(held.updatedAt)) return held;
    const { [rootId]: _seen, ...denied } = store.threadPlanDenied;
    store.set({ threadPlans: { ...store.threadPlans, [rootId]: plan }, threadPlanDenied: denied });
    return plan;
  }

  private planRefLoads = new Map<string, Promise<void>>();

  /** 글 안 단계 칩이 판을 받는다. 같은 스레드는 한 번만 묻고, 볼 수 없다는 답은 적어 둔다. */
  loadPlanForRef(rootId: string): Promise<void> {
    const running = this.planRefLoads.get(rootId);
    if (running) return running;
    const job = this.loadThreadPlan(rootId).then(() => {}, (e: unknown) => {
      if (e instanceof ApiError && (e.status === 403 || e.status === 404)) {
        const store = this.store.getState();
        store.set({ threadPlanDenied: { ...store.threadPlanDenied, [rootId]: true } });
      }
    }).finally(() => { this.planRefLoads.delete(rootId); });
    this.planRefLoads.set(rootId, job);
    return job;
  }

  /** 단계에 대해 묻기 시작 — 작성칸 맨 앞에 받는 이를 채운다. 띠에는 칩 하나뿐이라 다시 누르면 바꾼다. */
  startPlanAsk(rootId: string, stepId: string): void {
    const store = this.store.getState();
    const plan = store.threadPlans[rootId];
    if (!plan) return;
    const who = planAskRecipient(plan.doc, stepId, (id) => {
      const kind = store.accounts[id]?.kind;
      return kind === 'agent' ? 'agent' : kind ? 'human' : null;
    });
    this.writePlanAsk(rootId, stepId, who.to, who.reason);
  }

  /** ▾로 받는 이를 고른다. 사람이 고른 것이라 까닭은 지운다. */
  setPlanAskRecipient(rootId: string, accountId: string | null): void {
    const ask = this.store.getState().planAsks[rootId];
    if (ask) this.writePlanAsk(rootId, ask.stepId, accountId, null);
  }

  private writePlanAsk(rootId: string, stepId: string, to: string | null, reason: PlanAsk['reason']): void {
    const store = this.store.getState();
    const prev = store.planAsks[rootId];
    const handle = to ? store.accounts[to]?.handle : undefined;
    const mention = handle ? `@${handle} ` : '';
    const scope = `thread:${rootId}`;
    store.setDraft(scope, swapAskMention(store.drafts[scope] ?? '', prev?.mention ?? '', mention));
    store.set({ planAsks: { ...store.planAsks, [rootId]: { stepId, to: handle ? to : null, mention, reason, focus: (prev?.focus ?? 0) + 1 } } });
  }

  /** ✕ — 채워 둔 받는 이도 거둔다. */
  cancelPlanAsk(rootId: string): void {
    const store = this.store.getState();
    const ask = store.planAsks[rootId];
    if (!ask) return;
    const scope = `thread:${rootId}`;
    store.setDraft(scope, swapAskMention(store.drafts[scope] ?? '', ask.mention, ''));
    this.clearPlanAsk(rootId);
  }

  /** 보낸 뒤 — 글자는 작성칸이 이미 비웠다. */
  clearPlanAsk(rootId: string): void {
    const store = this.store.getState();
    const { [rootId]: _done, ...rest } = store.planAsks;
    store.set({ planAsks: rest });
  }

  /** 계획판 「시작」 미리보기. 아무것도 바꾸지 않는다. 글은 누른 사람의 앱 언어로 짓는다. */
  async previewPlanStart(rootId: string, steps: PlanStartStep[]): Promise<PlanStartPreview> {
    return this.api.planStart(rootId, { steps, dryRun: true, locale: this.planLocale() });
  }

  /** 계획판 「시작」. 미리보기의 판 번호(`ifRev`)가 없으면 시작할 수 없다. 받은 판을 바로 싣는다 — 이벤트를 기다리면 줄이 늦게 바뀐다. */
  async startPlan(rootId: string, steps: PlanStartStep[], ifRev: number): Promise<PlanStartDone> {
    const res = await this.api.planStart(rootId, { steps, ifRev, locale: this.planLocale() });
    const store = this.store.getState();
    store.set({ threadPlans: { ...store.threadPlans, [rootId]: res.plan } });
    return res;
  }

  /** 관리 에이전트를 바꾸거나 비운다. */
  async setPlanManager(rootId: string, managerId: string | null): Promise<void> {
    const plan = await this.api.setPlanManager(rootId, managerId);
    const store = this.store.getState();
    store.set({ threadPlans: { ...store.threadPlans, [rootId]: plan } });
  }

  private planLocale(): 'ko' | 'en' {
    const pref = usePrefsStore.getState().locale;
    return (isLocale(pref) ? pref : detectLocale()) === 'ko' ? 'ko' : 'en';
  }

  /** 스레드 × 에이전트 모델 지정(079)을 받아 둔다. 실패는 던진다 — 삼킬지는 부르는 쪽이 정한다. */
  async loadThreadAgentModels(channelId: string, rootId: string): Promise<ThreadAgentModelView[]> {
    const rows = await this.api.threadAgentModels(channelId, rootId);
    const store = this.store.getState();
    store.set({ threadAgentModels: { ...store.threadAgentModels, [rootId]: rows } });
    return rows;
  }

  /**
   * 스레드 칩에서 정한다(결정 1·A). 두 축이 다 비면 푼다. 다음 턴부터 먹는다(결정 11) — 도는
   * 턴은 이미 argv 가 정해졌다. 스토어는 응답으로 바로 고치고, 같은 사실이 이벤트로 다시 와도
   * 같은 값으로 덮일 뿐이다.
   */
  async setThreadAgentModel(
    channelId: string, rootId: string, agentId: string, model: string | null, effort: string | null,
    harness?: string | null, credentialId?: string | null,
  ): Promise<void> {
    const row = credentialId
      ? await this.api.setThreadAgentModel(channelId, rootId, agentId, model, effort, null, credentialId)
      : await this.api.setThreadAgentModel(channelId, rootId, agentId, model, effort, harness);
    this.applyThreadAgentModel(rootId, agentId, row);
  }

  private applyThreadAgentModel(rootId: string, agentId: string, row: ThreadAgentModelView | null): void {
    const store = this.store.getState();
    const prev = store.threadAgentModels[rootId];
    // 받아 둔 적 없는 스레드는 건드리지 않는다 — 한 행만 넣으면 "지정이 이것뿐" 으로 읽힌다.
    if (!prev) return;
    const rest = prev.filter((r) => r.agentId !== agentId);
    store.set({ threadAgentModels: { ...store.threadAgentModels, [rootId]: row ? [...rest, row] : rest } });
  }

  async loadChannelAutoMentions(channelId: string): Promise<ChannelAutoMentionRow[]> {
    const rows = await this.api.channelAutoMentions(channelId);
    const store = this.store.getState();
    store.set({ channelAutoMentions: { ...store.channelAutoMentions, [channelId]: rows } });
    return rows;
  }

  /**
   * 건다(또는 이미 걸린 것의 모드를 바꾼다). 실패를 삼키지 않는다 — 호출부(설정 화면)가
   * 사유를 사람에게 보여 준다.
   */
  async setChannelAutoMention(
    channelId: string, agentAccountId: string, mode: ChannelAutoMentionMode,
  ): Promise<void> {
    await this.api.setChannelAutoMention(channelId, agentAccountId, mode);
    await this.loadChannelAutoMentions(channelId);
  }

  async unsetChannelAutoMention(channelId: string, agentAccountId: string): Promise<void> {
    await this.api.unsetChannelAutoMention(channelId, agentAccountId);
    await this.loadChannelAutoMentions(channelId);
  }

  async inviteChannelMember(channelId: string, accountId: string): Promise<ChannelMemberRow[]> {
    const members = await this.api.inviteChannelMember(channelId, accountId);
    const store = this.store.getState();
    store.set({ channelMembers: { ...store.channelMembers, [channelId]: members } });
    return members;
  }

  /**
   * 나가기/내보내기. 나간 뒤에는 **채널 목록을 다시 받는다** — private 채널에서 나가면 그
   * 채널은 더 이상 내게 존재하지 않으므로 사이드바에 남아 있으면 안 된다.
   */
  async leaveChannel(channelId: string, accountId: string): Promise<void> {
    const members = await this.api.removeChannelMember(channelId, accountId);
    const store = this.store.getState();
    store.set({
      channelMembers: { ...store.channelMembers, [channelId]: members },
      channels: await this.api.channels(),
    });
  }

  /**
   * 채널을 편집하고 목록을 갱신한다 — sidebar 가 `repo` 배지와 topic 을 직접 보여주므로
   * 편집 결과를 반영하려면 목록을 다시 받아야 한다. `createChannel` 과 같은 이유다.
   */
  async updateChannel(
    id: string,
    input: { name?: string; topic?: string; repo?: string | null; visibility?: 'public' | 'private' },
  ): Promise<ChannelRow> {
    const updated = await this.api.updateChannel(id, input);
    this.store.getState().set({ channels: await this.api.channels() });
    return updated;
  }

  async archiveChannel(id: string, archived: boolean): Promise<ChannelRow> {
    const updated = await this.api.archiveChannel(id, archived);
    this.store.getState().set({ channels: await this.api.channels() });
    return updated;
  }

  /**
   * 삭제 확인에 쓸 수치(#155). **개수를 모르면 모른다고 말할 수 있어야** 하므로 실패를
   * 삼키지 않는다 — 0 으로 갈아 넣으면 확인 문구가 "메시지 0개를 지운다"고 거짓을 말한다.
   */
  channelDeleteInfo(id: string): Promise<{ name: string; messageCount: number }> {
    return this.api.deleteChannelInfo(id);
  }

  /**
   * 채널을 영구히 삭제한다(#155). 실패를 삼키지 않는다 — 호출부가 사람에게 보여 줘야 한다.
   *
   * 목록을 다시 받는 이유는 `leaveChannel` 과 같다: 그 채널은 더 이상 존재하지 않으므로
   * 사이드바에 남아 있으면 안 된다.
   *
   * **보고 있던 채널이었으면 선택을 비운다.** 안 비우면 `activeChannelId` 가 없는 채널을
   * 가리킨 채 남아, 본문 열은 빈 채널을 그리고 작성창은 보낼 곳이 없는 글을 받는다.
   * `leaveChannel` 이 이것을 안 하는 것은 나간 채널이 public 이면 여전히 볼 수 있기
   * 때문이다 — 삭제는 그럴 여지가 없다.
   */
  async deleteChannel(id: string): Promise<void> {
    await this.api.deleteChannel(id);
    const store = this.store.getState();
    store.set({
      channels: await this.api.channels(),
      ...(store.activeChannelId === id ? { activeChannelId: null, threadRootId: null } : {}),
    });
  }

  /**
   * 그 상대와의 DM 에 글 하나를 보낸다 — **채널을 열지 않는다**(설정 화면에서 보내는 「정리 맡기기」,
   * Memory 탭 PR 5). 화면을 옮기지 않으므로 사람은 하던 정리를 이어 간다. 보낸 DM 의 id 를 돌려준다.
   */
  async sendDm(accountId: string, body: string): Promise<string> {
    const dm = await this.api.createDm([accountId]);
    await this.refreshDms();
    await this.send(body, [], dm.id);
    return dm.id;
  }

  async startDm(accountId: string): Promise<void> {
    const dm = await this.api.createDm([accountId]);
    await this.refreshDms();
    await this.openChannel(dm.id);
  }

  /**
   * 채널 알림 수준을 정한다(#224). 음소거 토글을 대체한다 — 토글과 수준이 같이 있으면
   * 같은 사실을 두 곳이 말하게 되고, 그 둘이 갈라진다.
   */
  async setChannelNotifyLevel(channelId: string, notifyLevel: NotifyLevel): Promise<void> {
    const store = this.store.getState();
    const updated = await this.api.updateChannelPref(channelId, { notifyLevel });
    store.set({ channelPrefs: { ...store.channelPrefs, [channelId]: updated } });
  }

  /**
   * 내 상태를 서버에 정하고 로컬에도 반영한다(#186). 소켓 이벤트가 곧 돌아오지만 그것만
   * 기다리면 누른 뒤 한 왕복 동안 화면이 예전 값을 보여 준다 — 같은 값이 두 번 들어와도
   * `applyStatus` 는 덮어쓰기라 두 번 세는 문제가 없다(리액션과 다른 점이다).
   */
  async setStatus(status: AccountStatus, statusText?: string | null): Promise<void> {
    const store = this.store.getState();
    // 키 부재와 null 을 구분해서 그대로 넘긴다 — 여기서 `?? null` 로 뭉개면 '문구는
    // 손대지 않음'이 '지우기'가 된다.
    const saved = await this.api.setMyStatus(statusText === undefined ? { status } : { status, statusText });
    const meId = store.me?.id;
    if (meId) store.applyStatus(meId, saved.status, saved.statusText);
  }

  /**
   * 내 handle 을 서버에 정하고 로컬에도 반영한다(#271). 소켓 이벤트가 곧 돌아오지만 그것만
   * 기다리면 누른 뒤 한 왕복 동안 화면이 예전 값을 보여 준다.
   */
  async setHandle(handle: string): Promise<void> {
    const saved = await this.api.updateMyHandle(handle);
    const store = this.store.getState();
    const meId = store.me?.id;
    if (meId) store.applyHandle(meId, saved.handle);
  }

  /**
   * 이 채널을 미읽음으로 표시한다(#154). `seq` 부터가 미읽음이 된다.
   *
   * 낙관적 갱신은 **서버의 경계 규칙을 그대로 흉내낸다**(`readPositions.ts` 의
   * `UNREAD_BOUNDARY`): 경계는 `min(현재 위치, seq - 1)` 이고 그 뒤의, 내가 쓰지 않은
   * 메시지가 미읽음이다. 여기서 다르게 세면 새로고침 전까지 사이드바가 서버와 다른 말을 한다.
   *
   * 위치를 여기서 되돌려 두는 것이 중요하다 — 이 채널을 다시 열면 `settleReadPosition` 이
   * "최신이 위치보다 뒤에 있다"를 보고 읽음 ack 를 보내고, 그 ack 가 표시를 지운다.
   */
  async markChannelUnread(channelId: string, seq: number): Promise<void> {
    await this.api.markChannelUnread(channelId, seq);
    const store = this.store.getState();
    const cur = store.reads[channelId] ?? { lastReadSeq: 0, unread: 0 };
    const boundary = Math.min(cur.lastReadSeq, seq - 1);
    const unread = (store.messages[channelId] ?? [])
      .filter((m) => m.seq > boundary && m.authorId !== store.me?.id).length;
    store.set({ reads: { ...store.reads, [channelId]: { lastReadSeq: boundary, unread } } });
  }

  /**
   * 이 채널을 사이드바에서 치운다/다시 꺼낸다(#376).
   *
   * `toggleChannelStar` 와 달리 **토글이 아니라 값을 받는다.** 숨김은 서버가 혼자서 되돌리는
   * 상태이기 때문이다(부름이 오면 풀린다) — 스토어의 값을 뒤집어 보내면 그 사이에 서버가
   * 풀어 둔 채널을 "다시 숨기기"로 잘못 보낼 수 있다. 메뉴가 무엇을 하려는지 그대로 보낸다.
   *
   * 되돌리는 길이 **이 한 함수**다: 숨긴 채널 목록에서 '숨김 해제'가 같은 함수를 `false` 로
   * 부른다. 남에게 요청할 일이 없다는 것이 나가기(#344)와의 차이다.
   */
  async setChannelHidden(channelId: string, hidden: boolean): Promise<void> {
    const store = this.store.getState();
    const updated = await this.api.updateChannelPref(channelId, { hidden });
    store.set({ channelPrefs: { ...store.channelPrefs, [channelId]: updated } });
  }

  async toggleChannelStar(channelId: string): Promise<void> {
    const store = this.store.getState();
    const current = store.channelPrefs[channelId];
    const starred = !current?.starredAt;
    const updated = await this.api.updateChannelPref(channelId, { starred });
    store.set({ channelPrefs: { ...store.channelPrefs, [channelId]: updated } });
  }

  /**
   * 채널의 섹션을 설정한다(#157). 빈 문자열은 null(섹션 없음)로 저장.
   * DM 에는 사용할 수 없다 — 400 을 받으면 그대로 던진다.
   */
  async setChannelSection(channelId: string, section: string | null): Promise<void> {
    const store = this.store.getState();
    const updated = await this.api.updateChannelPref(channelId, { section });
    store.set({ channelPrefs: { ...store.channelPrefs, [channelId]: updated } });
  }

  /**
   * 섹션 이름 바꾸기(#323). 새 이름이 이미 존재하면 합친다.
   */
  async renameSection(oldName: string, newName: string | null): Promise<void> {
    const store = this.store.getState();
    const { prefs } = await this.api.renameSection(oldName, newName);
    const prefsMap: Record<string, typeof prefs[0]> = {};
    for (const p of prefs) {
      prefsMap[p.channelId] = p;
    }
    store.set({ channelPrefs: { ...store.channelPrefs, ...prefsMap } });
  }

  /**
   * 섹션 만들기(136). `channelIds` 를 주면 만들면서 넣는다(채널 메뉴의 「새 섹션…」).
   * 다른 섹션의 자리가 밀릴 수 있으므로 응답 하나를 끼워 넣지 않고 섹션·선호를 다시 읽는다.
   */
  async createSection(name: string, channelIds?: string[], position?: number): Promise<ChannelSectionRow> {
    const { section } = await this.api.createChannelSection({ name, channelIds, position });
    await this.refreshChannelPrefs();
    return section;
  }

  /** 섹션 이름 바꾸기(136). 채널 쪽 `section` 거울도 같이 고친다(서버가 한 트랜잭션에서 하는 것과 같다). */
  async renameSectionById(sectionId: string, name: string): Promise<void> {
    const { section } = await this.api.updateChannelSection(sectionId, { name });
    const store = this.store.getState();
    store.set({
      channelSections: (store.channelSections ?? []).map((s) => (s.id === section.id ? section : s)),
      channelPrefs: Object.fromEntries(Object.entries(store.channelPrefs).map(([id, p]) => [
        id, p.sectionId === section.id ? { ...p, section: section.name } : p,
      ])),
    });
  }

  /**
   * 접기·펼치기(136). **낙관적이다** — 머리를 누른 손이 왕복(원격 서버 수백 ms)을 기다리면 안 된다.
   * 실패하면 원래 값으로 되돌린다.
   */
  async setSectionCollapsed(sectionId: string, collapsed: boolean): Promise<void> {
    const patch = (value: boolean) => {
      const store = this.store.getState();
      store.set({
        channelSections: (store.channelSections ?? []).map((s) => (s.id === sectionId ? { ...s, collapsed: value } : s)),
      });
    };
    patch(collapsed);
    try {
      await this.api.updateChannelSection(sectionId, { collapsed });
    } catch (err) {
      patch(!collapsed);
      throw err;
    }
  }

  /** 섹션 지우기(136). 돌려주는 값을 `restoreSection` 에 그대로 주면 되살아난다(8초 되돌리기). */
  async deleteSection(sectionId: string): Promise<{ section: ChannelSectionRow; channelIds: string[] }> {
    const removed = await this.api.deleteChannelSection(sectionId);
    await this.refreshChannelPrefs();
    return removed;
  }

  async restoreSection(removed: { section: ChannelSectionRow; channelIds: string[] }): Promise<void> {
    const { section } = await this.api.createChannelSection({
      name: removed.section.name, position: removed.section.position, channelIds: removed.channelIds,
    });
    if (removed.section.collapsed) await this.api.updateChannelSection(section.id, { collapsed: true });
    await this.refreshChannelPrefs();
  }

  /** 섹션 순서(136). 내 섹션 전부를 새 순서로 보낸다. */
  async reorderSections(orderedIds: string[]): Promise<void> {
    try {
      const { sections } = await this.api.reorderChannelSections(orderedIds);
      this.store.getState().set({ channelSections: sections });
    } catch (err) {
      // 그새 다른 기기가 섹션을 만들거나 지웠다(409 sections_changed) — 다시 읽어 지금 모양으로 맞춘다.
      if ((err as { code?: string } | null)?.code === 'sections_changed') await this.refreshChannelPrefs().catch(() => {});
      throw err;
    }
  }

  /**
   * 채널을 섹션에 넣거나(id) 미분류로 뺀다(null) — 136 의 id 길.
   *
   * 옮겨 간 섹션이 **접혀 있으면 펼친다**(designer s2). 접힌 섹션은 멘션 온 채널만 남기므로(D4),
   * 펼치지 않으면 방금 옮긴 채널이 말없이 사라져 옮기기가 실패한 것처럼 보인다.
   */
  async moveChannelToSection(channelId: string, sectionId: string | null): Promise<void> {
    const updated = await this.api.updateChannelPref(channelId, { sectionId });
    const store = this.store.getState();
    store.set({ channelPrefs: { ...store.channelPrefs, [channelId]: updated } });
    const target = sectionId === null ? undefined : store.channelSections?.find((s) => s.id === sectionId);
    if (target?.collapsed) await this.setSectionCollapsed(sectionId!, false).catch(() => {});
  }

  /**
   * 채널의 `sortOrder` 를 설정한다(#157). 섹션 안 순서 조절의 최소 단위다.
   */
  async setChannelSortOrder(channelId: string, sortOrder: number | null): Promise<void> {
    const store = this.store.getState();
    const updated = await this.api.updateChannelPref(channelId, { sortOrder });
    store.set({ channelPrefs: { ...store.channelPrefs, [channelId]: updated } });
  }

  /**
   * 한 섹션의 채널 순서를 통째로 다시 매긴다(#157) — 받은 배열 순서대로 0..n-1 이다.
   *
   * **일부만 매기지 않는 이유**: `sortOrder` 가 null 인 채널은 값이 있는 것들보다 뒤로
   * 가므로, 두 개만 바꿔 쓰면 나머지가 전부 아래로 쏟아진다. 그 묶음을 통째로 명시로
   * 만들면 다음 클릭도 예측대로 돈다.
   *
   * 스토어는 **한 번에** 갈아 끼운다. 응답마다 `set` 하면 중간 상태가 화면에 그려져
   * 순서가 잠깐 뒤엉킨다.
   */
  async reorderChannels(orderedChannelIds: string[]): Promise<void> {
    const updated: ChannelPrefRow[] = [];
    for (const [index, channelId] of orderedChannelIds.entries()) {
      updated.push(await this.api.updateChannelPref(channelId, { sortOrder: index }));
    }
    const store = this.store.getState();
    store.set({
      channelPrefs: {
        ...store.channelPrefs,
        ...Object.fromEntries(updated.map((p) => [p.channelId, p])),
      },
    });
  }

  /** 뒤로 탐색. 이력 스택에서 이전 항목으로 이동한다.
   * 사라진 채널을 만나면 건너뛴다. 갈 곳이 없으면 false 를 반환한다. */
  async goBack(): Promise<boolean> {
    // 목표 인덱스를 **먼저 찾고 한 번만 적용한다.** 찾는 도중에 인덱스를 내리면
    // 갈 곳이 없어 실패했을 때도 위치가 움직여 있다.
    //
    // 그리고 `store.goBack()` 은 인덱스를 바꾸지 않는 **순수 조회**다 — 인덱스를 내리지
    // 않은 채 그것을 다시 부르면 같은 항목이 영원히 돌아와 **사라진 채널 하나가 앱을
    // 멈춘다.** 그래서 조회를 반복하지 않고 배열을 직접 훑는다.
    return this.navigateHistory(-1);
  }

  /** 앞으로 탐색. 이력 스택에서 다음 항목으로 이동한다.
   * 사라진 채널을 만나면 건너뛴다. 갈 곳이 없으면 false 를 반환한다. */
  async goForward(): Promise<boolean> {
    return this.navigateHistory(1);
  }

  /**
   * 이력을 한 방향으로 훑어 **살아 있는 채널**을 가리키는 첫 항목으로 이동한다.
   * 사라진 채널을 가리키는 항목은 건너뛴다 — 사람이 지운 채널을 다시 보여줄 수 없는
   * 것은 오류가 아니므로 조용히 넘어가고, 갈 곳이 하나도 없으면 아무것도 하지 않는다.
   */
  private async navigateHistory(step: -1 | 1): Promise<boolean> {
    const { history, historyIndex } = this.store.getState();
    for (let i = historyIndex + step; i >= 0 && i < history.length; i += step) {
      const entry = history[i]!;
      const st = this.store.getState();
      const exists = st.channels.some((c) => c.id === entry.channelId) ||
        st.dms.some((d) => d.id === entry.channelId);
      if (!exists) continue;
      st.set({ historyIndex: i });
      // 뒤로·앞으로도 이동이다 — 목적지가 본문이면 본문을 되찾는다(`openChannel` 의 `reveal`).
      if (!entry.threadRootId) st.set({ channelRevealSeq: st.channelRevealSeq + 1 });
      await this.openChannelWithoutHistory(entry.channelId);
      if (entry.threadRootId) this.store.getState().set({ threadRootId: entry.threadRootId, threadOpenSeq: this.store.getState().threadOpenSeq + 1 });
      return true;
    }
    return false;
  }

  /** 채널을 연다(히스토리 미추가). 뒤로·앞으로 이동 전용. */
  private async openChannelWithoutHistory(channelId: string): Promise<void> {
    const store = this.store.getState();
    // 뒤로·앞으로 이동도 채널을 새로 여는 것이다 — 접힘 기본값이 여기서 갈리면
    // 같은 채널이 어떻게 도착했는지에 따라 다르게 보인다(#217).
    this.navGen++;
    store.set({ activeChannelId: channelId, threadRootId: null, ...this.mainHighlightCleared() });
    this.rememberChannel(channelId);
    const since = this.loadedChannels.has(channelId)
      ? Math.max(0, ...(store.messages[channelId] ?? []).map((m) => m.seq))
      : 0;
    // 핀은 **크리티컬 패스에서 뺀다.** 이 엔드포인트가 없는 서버(구버전)에 붙었을 때
    // 채널이 아예 안 열리면 안 된다 — 채널 선호(`start`)와 같은 이유다.
    this.swallow(this.loadPins(channelId));
    this.swallow(this.loadChannelAutoMentions(channelId));
    // 읽음 처리(`settleReadPosition`)는 **두 갈래 모두** 거친다 — 증분 갈래에서 빠뜨리면 뒤로·앞으로
    // 간 채널의 배지가 남는다(security F1, 2026-10-06).
    if (since > 0) {
      await this.pullSinceOpened(channelId, since);
      this.settleReadPosition(channelId);
      // 다시 열 때 이전 받기가 실패해 있었거나 본문이 비었으면 뒤채움을 다시 돌린다(`autoFillOlder`).
      this.swallow(this.autoFillOlder(channelId, { retryFailed: true }));
      return;
    }
    const page = await this.firstPage(channelId);
    this.loadedChannels.add(channelId);
    if (page.messages.length) this.addCoverage(channelId, Math.min(...page.messages.map((m) => m.seq)), Infinity);
    store.upsertMessages(channelId, page.messages, page.asOf);
    // 증분 응답은 `hasMore` 를 말할 자격이 없다 — 근거는 `openChannel` 의 같은 자리.
    if (since === 0) {
      store.set({
        hasMore: { ...store.hasMore, [channelId]: page.hasMore },
      });
      this.startBackfill(channelId, page);
    }
    await this.catchUpAfterFirstPage(channelId);
    this.settleReadPosition(channelId);
  }

  logout(): void {
    // 서버 세션 폐기를 **발사하되 기다리지 않는다.** 응답을 기다리면 오프라인일 때 로그아웃이
    // 멈추고, 실패해도 로컬은 반드시 비워야 한다 — 안 그러면 사용자가 로그인 상태에 갇힌다.
    // 남은 서버 세션은 TTL 만료와 소켓 재검증 sweep 이 정리한다.
    this.swallow(this.api.logout());
    this.clearLocal();
  }

  /** 초대 토큰을 발급한다 — admin 전용. */
  createInvite(): Promise<string> {
    return this.api.createInvite();
  }
  sendInvite(email: string, locale: 'ko' | 'en'): Promise<InviteCreated> {
    return this.api.sendInvite(email, locale);
  }
  resendInvite(id: string, locale: 'ko' | 'en'): Promise<InviteCreated> {
    return this.api.resendInvite(id, locale);
  }
  invites(): Promise<InviteView[]> {
    return this.api.invites();
  }
  revokeInvite(id: string): Promise<void> {
    return this.api.revokeInvite(id);
  }
  inviteMailStatus(): Promise<'on' | 'off'> {
    return this.api.inviteMailStatus();
  }

  // --- 오퍼레이터·배정. 화면은 컨트롤러를 거친다 — `ApiClient` 를 직접 잡지 않는다. ---

  operators(): Promise<import('@harkroom/shared').OperatorView[]> {
    return this.api.operators();
  }

  operatorRegisterCode(): Promise<{ code: string; expiresAt: string }> {
    return this.api.operatorRegisterCode();
  }

  /** 붙어 있는 동안만 있다(서버가 저장하지 않는다) — 오프라인이면 404 가 던져진다. */
  operatorCapabilities(id: string): Promise<import('@harkroom/shared').OperatorCapabilities> {
    return this.api.operatorCapabilities(id);
  }

  revokeOperator(id: string): Promise<void> {
    return this.api.revokeOperator(id);
  }

  renameOperator(id: string, label: string | null): Promise<import('@harkroom/shared').OperatorView> {
    return this.api.renameOperator(id, label);
  }

  assignAgent(agentId: string, operatorId: string): Promise<import('@harkroom/shared').AgentAssignmentView> {
    return this.api.assignAgent(agentId, operatorId);
  }

  unassignAgent(agentId: string): Promise<void> {
    return this.api.unassignAgent(agentId);
  }

  // API 연결(098) — 설정 › 나 › 비밀과 API. 판정은 서버.
  listConnectors() { return this.api.listConnectors(); }
  createConnector(body: Parameters<ApiClient['createConnector']>[0]) { return this.api.createConnector(body); }
  patchConnector(id: string, body: Parameters<ApiClient['patchConnector']>[1]) { return this.api.patchConnector(id, body); }
  deleteConnector(id: string) { return this.api.deleteConnector(id); }

  // 비밀 보관소(085) — 설정 › 나 › 비밀과 API. 판정은 서버.
  listSecrets() { return this.api.listSecrets(); }
  createSecret(body: Parameters<ApiClient['createSecret']>[0]) { return this.api.createSecret(body); }
  patchSecret(id: string, body: Parameters<ApiClient['patchSecret']>[1]) { return this.api.patchSecret(id, body); }
  replaceSecretValue(id: string, body: Parameters<ApiClient['replaceSecretValue']>[1]) { return this.api.replaceSecretValue(id, body); }
  deleteSecret(id: string) { return this.api.deleteSecret(id); }
  listSecretGrants(id: string) { return this.api.listSecretGrants(id); }
  putSecretGrant(id: string, body: Parameters<ApiClient['putSecretGrant']>[1]) { return this.api.putSecretGrant(id, body); }
  reapproveSecretGrant(id: string, grantId: string, seenChangedAt: string | null) { return this.api.reapproveSecretGrant(id, grantId, seenChangedAt); }
  deleteSecretGrant(id: string, grantId: string) { return this.api.deleteSecretGrant(id, grantId); }
  listSecretAccess(id: string) { return this.api.listSecretAccess(id); }
  unlockSecrets(password: string) { return this.api.unlockSecrets(password); }
  // 비밀번호 재설정 코드(#1409) — 발급·거두기는 관리자, 알림은 본인.
  issuePasswordResetCode(accountId: string) { return this.api.issuePasswordResetCode(accountId); }
  loginIds() { return this.api.loginIds(); }
  revokePasswordResetCode(accountId: string) { return this.api.revokePasswordResetCode(accountId); }
  passwordResetNotices() { return this.api.passwordResetNotices(); }
  ackPasswordResetNotices(ids: string[]) { return this.api.ackPasswordResetNotices(ids); }
  lockSecrets() { return this.api.lockSecrets(); }
  revealSecret(id: string, body: Parameters<ApiClient['revealSecret']>[1]) { return this.api.revealSecret(id, body); }

  // capability grant(055) — 에이전트 머지 권한 절(스레드 3deac356). 판정은 서버.
  listGrants(accountId: string): Promise<import('@harkroom/shared').GrantRow[]> {
    return this.api.listGrants(accountId);
  }
  putGrant(accountId: string, body: Parameters<ApiClient['putGrant']>[1]): Promise<import('@harkroom/shared').GrantRow[]> {
    return this.api.putGrant(accountId, body);
  }
  grantFromMergeDenial(agentId: string, denialId: string) {
    return this.api.grantFromMergeDenial(agentId, denialId);
  }
  setRole(accountId: string, role: Parameters<ApiClient['setRole']>[1]): Promise<{ role: import('@harkroom/shared').Role }> {
    return this.api.setRole(accountId, role);
  }
  deleteGrant(accountId: string, capability: import('@harkroom/shared').Capability, scope: string): Promise<void> {
    return this.api.deleteGrant(accountId, capability, scope);
  }
  deleteGrantById(accountId: string, grantId: string): Promise<void> { return this.api.deleteGrantById(accountId, grantId); }
  agentRole(agentId: string) { return this.api.agentRole(agentId); }
  putAgentRole(agentId: string, body: Parameters<ApiClient['putAgentRole']>[1]) { return this.api.putAgentRole(agentId, body); }
  revokeAgentRole(agentId: string) { return this.api.revokeAgentRole(agentId); }
  listUseGrants(agentId: string) { return this.api.listUseGrants(agentId); }
  previewUseGrant(agentId: string, body: Parameters<ApiClient['previewUseGrant']>[1]) { return this.api.previewUseGrant(agentId, body); }
  createUseGrant(agentId: string, body: Parameters<ApiClient['createUseGrant']>[1]) { return this.api.createUseGrant(agentId, body); }
  updateUseGrant(agentId: string, grantId: string, body: Parameters<ApiClient['updateUseGrant']>[2]) { return this.api.updateUseGrant(agentId, grantId, body); }
  revokeUseGrant(agentId: string, grantId: string, seen: Parameters<ApiClient['revokeUseGrant']>[2]) { return this.api.revokeUseGrant(agentId, grantId, seen); }
  approveDelegation(grantId: string): Promise<void> { return this.api.approveDelegation(grantId); }
  getMergeAccounts(agentId: string, operatorId?: string) { return this.api.getMergeAccounts(agentId, operatorId); }
  listAllowedOperators(agentId: string) { return this.api.listAllowedOperators(agentId); }
  agentDevice(agentId: string, threadRootId?: string) { return this.api.agentDevice(agentId, threadRootId); }
  setAgentDevice(agentId: string, pick: DevicePref | null, threadRootId?: string) { return this.api.setAgentDevice(agentId, pick, threadRootId); }
  deviceLine(messageId: string) { return this.api.deviceLine(messageId); }
  startDeviceLine(messageId: string, deviceId: string) { return this.api.startDeviceLine(messageId, deviceId); }
  stopDeviceLine(messageId: string) { return this.api.stopDeviceLine(messageId); }
  addAllowedOperator(agentId: string, operatorId: string, credentialId?: string) { return this.api.addAllowedOperator(agentId, operatorId, credentialId); }
  removeAllowedOperator(agentId: string, operatorId: string) { return this.api.removeAllowedOperator(agentId, operatorId); }
  ownerApproval(messageId: string) { return this.api.ownerApproval(messageId); }
  /** 소유자 확인 카드의 허락 — 거절 까닭을 돌려준다(null 이면 됐다). */
  approveOwnerApproval(messageId: string, channelId: string, digest: string) {
    return this.sendAskAnswer(messageId, channelId, () => this.api.approveOwnerApproval(messageId, digest));
  }
  settingDelegates() { return this.api.settingDelegates(); }
  giveSettingDelegate(agentId: string) { return this.api.giveSettingDelegate(agentId); }
  revokeSettingDelegate(agentId: string) { return this.api.revokeSettingDelegate(agentId); }
  settingChanges(q?: SettingChangeQuery) { return this.api.settingChanges(q); }
  previewSettingRevert(id: string) { return this.api.previewSettingRevert(id); }
  applySettingRevert(id: string, fields: string[], digest: string) { return this.api.applySettingRevert(id, fields, digest); }
  withholdSettingValue(value: string, apply: boolean) { return this.api.withholdSettingValue(value, apply); }
  settingApproval(messageId: string) { return this.api.settingApproval(messageId); }
  /** 설정 변경의 승인 — 거절 까닭을 돌려준다(null 이면 적용됐다). */
  approveSettingApproval(messageId: string, channelId: string, digest: string) {
    return this.sendAskAnswer(messageId, channelId, () => this.api.approveSettingApproval(messageId, digest));
  }
  approvePermissionOnce(agentId: string, requestId: string, body: { ghUser?: string; relaxChecks: boolean; number: number; headSha: string; failedChecks?: string[] }) {
    return this.api.approvePermissionOnce(agentId, requestId, body);
  }
  declineDelegation(grantId: string): Promise<void> { return this.api.declineDelegation(grantId); }

  // 호출 범위 — 전부 서버가 판정한다. 화면은 응답을 그대로 앉힌다.
  addInvoker(agentId: string, accountId: string): Promise<import('@harkroom/shared').AgentView> {
    return this.api.addInvoker(agentId, accountId);
  }
  removeInvoker(agentId: string, accountId: string): Promise<import('@harkroom/shared').AgentView> {
    return this.api.removeInvoker(agentId, accountId);
  }
  addDelegate(agentId: string, delegateId: string): Promise<import('@harkroom/shared').AgentView> {
    return this.api.addDelegate(agentId, delegateId);
  }
  removeDelegate(agentId: string, delegateId: string): Promise<import('@harkroom/shared').AgentView> {
    return this.api.removeDelegate(agentId, delegateId);
  }
  mcpServers(): Promise<import('@harkroom/shared').McpServerRow[]> {
    return this.api.mcpServers();
  }
  putMcpServer(name: string, credentialKind: 'community' | 'personal'): Promise<import('@harkroom/shared').McpServerRow> {
    return this.api.putMcpServer(name, credentialKind);
  }
  deleteMcpServer(name: string): Promise<void> {
    return this.api.deleteMcpServer(name);
  }

  /**
   * 담긴 목록 한 탭. **스토어에 쓰지 않고 그대로 돌려준다** — 패널의 지역 상태다.
   * 여기서 전역에 쓰면 '완료' 탭을 본 뒤 `⋯` 메뉴가 open 인 메시지를 담기지 않은 것으로 읽는다.
   * 실패는 삼키지 않고 그대로 던진다 — 부르는 화면이 "못 읽었다"를 그린다.
   */
  loadSavedMessages(state: 'open' | 'done'): Promise<SavedMessageRow[]> {
    return this.api.savedMessages(state);
  }

  /** 사이드바 배지(open 개수)와 `⋯` 메뉴 문구(담겼는가)를 한 왕복으로 갱신한다. */
  async loadSavedSummary(): Promise<{ openCount: number; messageIds: string[] }> {
    const summary = await this.api.savedSummary();
    this.store.getState().set({ savedCount: summary.openCount ?? 0, savedIds: summary.messageIds ?? [] });
    return summary;
  }

  /**
   * 열려 있는 저장 칸에 "이 메시지의 담기 상태가 바뀌었다"고 알린다(`AppState.savedChange`).
   * 요약(`savedIds`)만 고치면 칸의 목록은 그대로라, 칸을 연 채 담은 것이 안 보였다(10-15).
   * 같은 변경이 이 앱의 호출과 서버 이벤트로 두 번 올 수 있다 — 칸은 둘 다 같은 결과로 맞춘다.
   */
  private noteSavedChange(messageId: string, state: 'open' | 'done' | null, row?: SavedMessageRow): void {
    const prev = this.store.getState().savedChange;
    this.store.getState().set({ savedChange: { seq: (prev?.seq ?? 0) + 1, messageId, state, ...(row ? { row } : {}) } });
  }

  /**
   * `message` 를 주면(툴바 — 화면에 그 줄이 있다) 저장 칸이 목록을 다시 받기 전에 맨 위에 끼운다.
   * 칸이 쓰는 꼴은 서버의 `GET /saved` 행과 같다 — 갓 담은 것은 `open`·지워지지 않음이다.
   */
  async saveMessage(messageId: string, message?: MessageRow): Promise<void> {
    await this.api.saveMessage(messageId);
    const row: SavedMessageRow | undefined = message
      ? { messageId, channelId: message.channelId, state: 'open', createdAt: new Date().toISOString(), doneAt: null, deleted: false, message }
      : undefined;
    this.noteSavedChange(messageId, 'open', row);
    await this.loadSavedSummary();
  }

  async unsaveMessage(messageId: string): Promise<void> {
    await this.api.unsaveMessage(messageId);
    this.noteSavedChange(messageId, null);
    await this.loadSavedSummary();
  }

  /**
   * 던지는 것은 **상태 바꾸기(PUT)가 실패했을 때뿐**이다. 패널은 이 실패를 보고 옮긴 행을
   * 되돌린다(낙관적 갱신, #1347) — 뒤따르는 요약 갱신의 실패까지 던지면 서버에서는 옮겨졌는데
   * 화면만 되돌아가 둘이 갈라진다. 요약은 배지 숫자일 뿐이고 `saved.changed` 가 다시 맞춘다.
   */
  async updateSavedMessageState(messageId: string, state: 'open' | 'done'): Promise<void> {
    await this.api.updateSavedMessage(messageId, state);
    this.swallow(this.loadSavedSummary());
  }

  async listTeams(): Promise<AgentTeamRow[]> {
    return this.api.teams();
  }

  createTeam(name: string): Promise<AgentTeamRow> {
    return this.api.createTeam(name);
  }

  updateTeam(id: string, name: string): Promise<AgentTeamRow> {
    return this.api.updateTeam(id, name);
  }

  deleteTeam(id: string): Promise<void> {
    return this.api.deleteTeam(id);
  }

  setTeamLead(id: string, accountId: string | null): Promise<AgentTeamRow> {
    return this.api.setTeamLead(id, accountId);
  }

  async getTeam(id: string): Promise<{ team: AgentTeamRow; members: AgentTeamMemberRow[]; invokers?: string[] }> {
    return this.api.team(id);
  }

  setTeamScope(id: string, scope: { invokeScope: InvokeScope; ownerAccountId?: string | null }): Promise<AgentTeamRow> {
    return this.api.setTeamScope(id, scope);
  }

  addTeamInvoker(teamId: string, accountId: string): Promise<{ invokers: string[] }> {
    return this.api.addTeamInvoker(teamId, accountId);
  }

  removeTeamInvoker(teamId: string, accountId: string): Promise<{ invokers: string[] }> {
    return this.api.removeTeamInvoker(teamId, accountId);
  }

  addTeamMember(teamId: string, accountId: string): Promise<{ members: AgentTeamMemberRow[] }> {
    return this.api.addTeamMember(teamId, accountId);
  }

  removeTeamMember(teamId: string, accountId: string): Promise<{ members: AgentTeamMemberRow[] }> {
    return this.api.removeTeamMember(teamId, accountId);
  }

  addTeamToChannel(channelId: string, teamId: string): Promise<AddTeamToChannelResult> {
    return this.api.addTeamToChannel(channelId, teamId);
  }

  /** 워크스페이스 스킬 목록(#311). #325 — `state` 파라미터로 필터링한다. */
  listSkills(state?: 'pending' | 'approved' | 'disabled'): Promise<WorkspaceSkillView[]> {
    return this.api.listSkills(state);
  }

  /** 스킬 상세 조회. */
  getSkill(slug: string): Promise<WorkspaceSkillView> {
    return this.api.getSkill(slug);
  }

  /** 스킬 승인(#311). admin 전용. `body` 는 사람이 화면에서 본 본문이다. */
  approveSkill(slug: string, body: string): Promise<WorkspaceSkillView> {
    return this.api.approveSkill(slug, body);
  }

  confirmSkill(slug: string, body: string) { return this.api.confirmSkill(slug, body); }
  restoreSkill(slug: string, seen: string, body: string) { return this.api.restoreSkill(slug, seen, body); }

  /** 스킬 비활성화/거부(#311). admin 전용. */
  disableSkill(slug: string): Promise<WorkspaceSkillView> {
    return this.api.disableSkill(slug);
  }
}

/**
 * 활성 커뮤니티의 컨트롤러를 꽂는다(#166).
 *
 * 레지스트리 등록(`startCommunitySession`)이 정식 경로지만 이 함수를 남긴다 — 오늘 여러
 * 테스트가 이것으로 가짜 컨트롤러를 활성 자리에 꽂는다. 이름과 시그니처를 지키면 이 이슈의
 * diff 가 "상태 구조" 에 머문다.
 */
export function setController(c: Controller | null): void {
  const { activeId, attachController } = useCommunityRegistry.getState();
  attachController(activeId, c);
}

/**
 * 호출부 수십 곳이 이 이름으로 "그 서버" 를 뜻한다. 이름과 시그니처를 그대로 두고 **내부만**
 * 레지스트리를 보게 바꿨다 — 이제 뜻은 "활성 커뮤니티의 컨트롤러" 다.
 */
export function getController(): Controller {
  return getActiveController();
}

/**
 * 커뮤니티 하나의 세션을 띄운다(#166). 스토어를 만들고, 그 스토어에 묶인 컨트롤러를 만들고,
 * WS 를 붙인다.
 *
 * **보고 있지 않은 커뮤니티도 붙여 둔다** — 안 그러면 알림이 오지 않는다. 다만 히스토리는
 * 늦게 받는다: `start()` 는 채널 목록·미읽음·읽음 위치까지만 받고 메시지 본문은 받지 않으며,
 * `onOpen` 의 `reconcile()` 은 `activeChannelId` 가 있을 때만 페이지를 읽는다. 비활성
 * 커뮤니티는 그것이 `null` 이므로 이벤트로 미읽음·알림만 갱신되고, 본문 로드는 활성화되어
 * `openChannel` 이 불릴 때 일어난다.
 *
 * `active: false` 로 부르면 활성 커뮤니티를 바꾸지 않는다. 두 번째 커뮤니티를 등록하는
 * 경로는 지금 그것뿐이고 **화면에서는 부르지 않는다** — 등록·전환 UI 는 #165 의 몫이다.
 */
export async function startCommunitySession(opts: {
  baseUrl: string;
  token: string;
  active: boolean;
  /**
   * 이 커뮤니티에 로그인한 계정 id(#165). **필수다** — 옵셔널로 두면 배선을 잊은 호출부가
   * 빈 문자열 엔트리를 만들고, 그 커뮤니티는 보관본에서도 세션 손실 판정에서도 자기를
   * 못 찾는다(`CommunityEntry.accountId`).
   */
  accountId: string;
  /** 이 기기에서 붙인 표시 이름(#165). `null` 은 "붙이지 않았다" — 호스트명으로 떨어진다. */
  label: string | null;
  /** 로그인 칸에 넣은 ID — 세션이 끝났을 때 「다시 로그인」 패널이 채운다. 모르면 생략. */
  loginId?: string | null;
  /**
   * 이 칸에 세운다(레지스트리 엔트리 id). 주면 `active` 와 무관하게 그 칸만 갱신하고 활성은 건드리지 않는다 —
   * 다시 로그인처럼 기다림 뒤에 세우는 길이 쓴다(security F1). 실패해도 칸을 빼지 않는다(그 칸은 이미 있던 것이다).
   */
  slotId?: string;
  onSessionLost?: (message: string, accountId: string) => void;
  makeWs?: typeof connectWs;
  notifier?: Notifier;
  /** 테스트가 서버 왕복 없이 이 경로를 그대로 지나가는 자리. 주지 않으면 진짜 클라이언트를 만든다. */
  api?: ApiClient;
}): Promise<CommunityEntry> {
  const registry = useCommunityRegistry.getState();
  // `active` 는 "화면이 이것을 본다" 이므로 **활성 엔트리를 그 커뮤니티로 만든다** — 새로
  // 덧붙이지 않는다. 그래야 재로그인이 목록을 늘리지 않는다.
  const input = { baseUrl: opts.baseUrl, accountId: opts.accountId, label: opts.label, loginId: opts.loginId ?? null };
  const entry = opts.slotId
    ? registry.claimEntry(opts.slotId, input)
    : opts.active
      ? registry.claimActive(input)
      : registry.register(input);
  // 같은 활성 커뮤니티의 재로그인·StrictMode 재기동은 이전 세션을 대체한다. 보존된
  // 컨트롤러를 먼저 끝내야 WS와 로컬 runner가 계정당 하나라는 불변식이 유지된다.
  entry.controller?.stop();
  const api = opts.api ?? new ApiClient(opts.baseUrl, opts.token);
  const controller = new Controller(
    api,
    opts.makeWs ?? connectWs,
    opts.notifier ?? silentNotifier,
    signedOutThen(entry.id, opts.onSessionLost),
    entry.store,
  );
  controller.lastChannelScope = lastChannelScope(opts.baseUrl, opts.accountId);
  controller.accountId = opts.accountId || null;
  useCommunityRegistry.getState().attachController(entry.id, controller);
  try {
    await controller.start();
  } catch (err) {
    /**
     * 시작에 실패한 커뮤니티를 목록에 **남기지 않는다**(#165). 남기면 전환기 레일에 영원히
     * 끊긴 타일이 서고, 사용자가 그것을 뺄 이유를 이 실패에서 알아낼 방법이 없다.
     *
     * 활성 엔트리(초기 로그인·재로그인)는 빼지 않는다 — 그 자리는 기동 엔트리라 뺄 수도
     * 없고(마지막 하나), 실패는 화면이 `phase` 로 이미 처리한다.
     */
    controller.stop();
    const current = useCommunityRegistry.getState().entries.find((item) => item.id === entry.id);
    // 겹친 새 기동이 이미 자리를 차지했다면, 늦게 실패한 옛 기동이 그것까지 떼면 안 된다.
    if (current?.controller === controller) {
      useCommunityRegistry.getState().attachController(entry.id, null);
    }
    if (!opts.active && !opts.slotId) useCommunityRegistry.getState().remove(entry.id);
    throw err;
  }
  return { ...entry, controller };
}

/**
 * 세션 손실 콜백 앞에 「이 커뮤니티는 로그인이 필요하다」 표시를 끼운다(designer 시안 ④ B).
 *
 * 표시를 화면(App)이 아니라 여기서 세우는 이유: 커뮤니티를 세우는 길이 셋(기동 활성·기동 복원·설정의 추가)이고,
 * 설정의 추가는 손실 콜백을 넘기지 않는다. 화면에 두면 그 길로 붙은 커뮤니티는 만료돼도 아무 표시가 없다.
 * 엔트리가 이미 빠졌으면(커뮤니티 빼기) 조용히 넘어간다.
 */
function signedOutThen(
  entryId: string, next?: (message: string, accountId: string) => void,
): (message: string, accountId: string) => void {
  return (message, accountId) => {
    const registry = useCommunityRegistry.getState();
    if (registry.entries.some((e) => e.id === entryId)) registry.setSignedOut(entryId, true);
    next?.(message, accountId);
  };
}

/**
 * 서버가 **이 자격증명을 거절했다**는 뜻의 실패인가.
 *
 * 401 하나만 센다. 네트워크 끊김·5xx·옛 서버의 415 는 기다리거나 서버를 고치면 낫는
 * 실패라, 그것을 자격증명 실패로 치면 보관본의 토큰을 지워 사람에게 다시 로그인을 시킨다 —
 * 서버가 잠깐 내려간 것만으로 커뮤니티를 잃는다. 403 은 권한·출처(CORS) 거절일 수 있어
 * 토큰이 죽었다는 근거가 못 된다.
 */
export function isCredentialRejection(err: unknown): boolean {
  return err instanceof ApiError && err.status === 401;
}

/** 복원 재시도 간격. 마지막 값에서 멈춰 그 간격으로 계속 시도한다. */
const RESTORE_RETRY_MS: readonly number[] = [2_000, 5_000, 15_000, 30_000, 60_000];

/** 복원 재시도를 기다리는 커뮤니티의 「지금 시도」(엔트리 id 별). 붙거나 그만두면 빠진다. */
const waitingRestores = new Map<string, () => void>();

/**
 * 끊긴 커뮤니티의 「다시 연결」(커뮤니티 메뉴). 기동 복원이 다음 차례를 기다리는 중이면 그것을 지금 돌리고,
 * 세션이 있으면 소켓을 지금 다시 건다. 어느 쪽이든 원래 있던 재시도를 앞당길 뿐이라 두 번 붙지 않는다.
 */
export function reconnectCommunity(id: string): void {
  const now = waitingRestores.get(id);
  if (now) { now(); return; }
  useCommunityRegistry.getState().entries.find((e) => e.id === id)?.controller?.reconnectNow();
}

export interface RestoreHandle {
  /** 복원을 그만둔다 — 재시도 타이머를 끄고, 붙은 컨트롤러를 끝내고, 엔트리를 뺀다. */
  cancel(): void;
}

/**
 * 보관본에 있는 **비활성 커뮤니티를 기동 때 되살린다.**
 *
 * 이것이 없을 때는 앱이 켜질 때 활성 커뮤니티 하나만 띄웠다 — 나머지는 키체인에 그대로
 * 있는데 레지스트리에 없어서, 앱을 다시 켤 때마다 레일에서 사라졌다(2026-09-29 beta-team 사고).
 *
 * `startCommunitySession({ active: false })` 와 다른 점은 **실패했을 때**다. 그 함수는
 * 사람이 방금 누른 추가라 실패를 던지고 엔트리를 뺀다(#165 — 사람이 그 자리에서 문구를
 * 본다). 기동 복원은 아무도 누르지 않았으므로:
 *
 * - **엔트리를 먼저 세운다.** 연결 전에도 타일이 서야 "그 커뮤니티가 있다"가 화면에 남는다.
 *   스토어의 `connected` 가 `false` 라 타일은 끊김 표시로 선다.
 * - **자격증명 거절(401)일 때만 뺀다** — 레지스트리와 보관본 둘 다(`onCredentialRejected`).
 *   그때는 기다려도 낫지 않고, 남기면 영원히 끊긴 타일이 선다.
 * - **그 밖의 실패는 남기고 다시 시도한다.** 서버가 잠깐 내려갔다고 커뮤니티를 치우면 다음
 *   기동까지 그것이 없는 것처럼 보인다.
 */
export function restoreCommunitySession(opts: {
  baseUrl: string;
  token: string;
  accountId: string;
  label: string | null;
  loginId?: string | null;
  /** 서버가 이 토큰을 거절했다. 보관본에서 빼는 것은 호출부 몫이다(이 층은 키체인을 모른다). */
  onCredentialRejected: (accountId: string) => void;
  onSessionLost?: (message: string, accountId: string) => void;
  makeWs?: typeof connectWs;
  notifier?: Notifier;
  /** 테스트 이음새. 시도마다 새 클라이언트가 필요해서 값이 아니라 공장이다. */
  makeApi?: () => ApiClient;
  retryDelaysMs?: readonly number[];
}): RestoreHandle {
  const registry = useCommunityRegistry.getState();
  // 이미 붙어 있으면(같은 계정의 활성 엔트리·먼저 끝난 복원) 두 번째 엔트리를 세우지 않는다 —
  // 같은 커뮤니티가 레일에 둘 서고 WS 도 둘 붙는다.
  if (opts.accountId && registry.entries.some((e) => e.accountId === opts.accountId)) {
    return { cancel: () => {} };
  }
  const entry = registry.register({ baseUrl: opts.baseUrl, accountId: opts.accountId, label: opts.label, loginId: opts.loginId ?? null });
  const delays = opts.retryDelaysMs ?? RESTORE_RETRY_MS;
  let cancelled = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let current: Controller | null = null;
  const alive = () => !cancelled && useCommunityRegistry.getState().entries.some((e) => e.id === entry.id);

  const drop = () => {
    const reg = useCommunityRegistry.getState();
    if (reg.entries.some((e) => e.id === entry.id) && reg.entries.length > 1) reg.remove(entry.id);
  };

  const attempt = async (n: number): Promise<void> => {
    timer = null;
    waitingRestores.delete(entry.id);
    if (!alive()) return;
    const controller = new Controller(
      opts.makeApi ? opts.makeApi() : new ApiClient(opts.baseUrl, opts.token),
      opts.makeWs ?? connectWs,
      opts.notifier ?? silentNotifier,
      signedOutThen(entry.id, opts.onSessionLost),
      entry.store,
    );
    controller.lastChannelScope = lastChannelScope(opts.baseUrl, opts.accountId);
    controller.accountId = opts.accountId || null;
    current = controller;
    useCommunityRegistry.getState().attachController(entry.id, controller);
    try {
      await controller.start();
    } catch (err) {
      controller.stop();
      if (current === controller) current = null;
      // 사람이 그 사이 이 커뮤니티를 뺐다면(설정 › Communities) 이 엔트리는 이미 없다.
      if (!alive()) return;
      useCommunityRegistry.getState().attachController(entry.id, null);
      if (isCredentialRejection(err)) {
        drop();
        forgetPlaces(lastChannelScope(opts.baseUrl, opts.accountId));
        opts.onCredentialRejected(opts.accountId);
        return;
      }
      timer = setTimeout(() => { void attempt(n + 1); }, delays[Math.min(n, delays.length - 1)]);
      waitingRestores.set(entry.id, () => {
        if (timer) clearTimeout(timer);
        void attempt(n + 1);
      });
    }
  };

  void attempt(0);
  return {
    cancel: () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
      timer = null;
      waitingRestores.delete(entry.id);
      current?.stop();
      current = null;
      drop();
    },
  };
}

/**
 * 보고 있는 커뮤니티를 바꾼다(#165).
 *
 * 보관본의 `active` 도 함께 옮긴다 — 안 그러면 전환한 뒤 앱을 다시 켤 때마다 예전 커뮤니티로
 * 돌아가고, 사용자는 자기가 무엇을 잘못했는지 알 수 없다.
 *
 * **보관 실패로 전환을 막지 않는다.** 화면 전환은 이미 끝났고(레지스트리), 키체인 쓰기 실패는
 * `sessionStore.save` 가 자기 자리에서 사람에게 말한다(#212). 여기서 던지면 눈에 보이는
 * 전환은 됐는데 오류 문구가 뜨는 모순된 화면이 된다.
 */
export async function switchCommunity(id: string): Promise<void> {
  const registry = useCommunityRegistry.getState();
  const entry = registry.entries.find((e) => e.id === id);
  if (!entry) throw new Error(`모르는 커뮤니티다: ${id}`);
  registry.setActive(id);
  if (!entry.accountId) return;
  const stored = await sessionStore.load();
  if (!stored) return;
  await sessionStore.save({ ...stored, active: entry.accountId });
}

/**
 * OS 알림을 눌렀을 때 그 대화로 간다(#542).
 *
 * 이 함수가 화면 대신 여기 있는 이유: 이동은 커뮤니티 전환(`switchCommunity`)과 메시지 열기
 * (`controller.openMessage`) 두 조작의 **순서**이고, 그 둘이 다 이 모듈의 것이다. 화면에
 * 두면 알림 경로만 자기 순서를 따로 갖게 되고, 그것은 링크 클릭(#178)과 갈린다.
 *
 * **모르는 커뮤니티는 조용히 끝낸다.** 알림을 보낸 뒤 그 커뮤니티를 이 기기에서 뺄 수 있고
 * (`removeCommunity`), 그때 id 는 아무것도 가리키지 않는다. `switchCommunity` 는 모르는 id
 * 에 던지므로 그 예외가 이벤트 핸들러에서 터지게 두지 않는다 — 갈 곳이 없어진 것은 오류가
 * 아니라 사용자가 한 일의 결과다.
 *
 * 못 여는 메시지(지워짐·권한 없음·연결 실패)를 사람에게 알리는 일은 `openMessage` 가 자기
 * 자리에서 한다 — 여기서 한 번 더 판단하면 같은 사실에 두 문구가 생긴다.
 */
export async function openNotificationTarget(target: NotificationTarget): Promise<void> {
  const registry = useCommunityRegistry.getState();
  const entry = registry.entries.find((e) => e.id === target.communityId);
  if (!entry) return;
  // 화면을 먼저 옮긴다. 순서가 뒤바뀌면 메시지가 보이지 않는 스토어에 들어가고, 사용자는
  // 아무 일도 안 난 것으로 본다.
  if (registry.activeId !== entry.id) await switchCommunity(entry.id);
  // 컨트롤러가 아직 안 꽂힌 순간이 실제로 있다(스토어는 있고 세션은 안 붙은 엔트리).
  // 그때는 전환까지가 할 수 있는 전부다.
  await useCommunityRegistry.getState().entries
    .find((e) => e.id === entry.id)?.controller?.openMessage(target.messageId);
}

/**
 * 이 기기에서의 표시 이름을 바꾼다(#165). 빈 입력은 **명시적 `null`**(= 이름 없음)이 되어
 * 호스트명으로 돌아간다.
 *
 * 낙관적 갱신을 하지 않는다 — 보관에 실패했는데 화면에만 새 이름이 남으면, 다음 기동에
 * 이름이 조용히 되돌아간다. 보관이 끝난 뒤에 레지스트리를 고친다.
 */
export async function setCommunityLabel(id: string, label: string): Promise<void> {
  const registry = useCommunityRegistry.getState();
  const entry = registry.entries.find((e) => e.id === id);
  if (!entry) throw new Error(`모르는 커뮤니티다: ${id}`);
  const next = label.trim() ? label.trim() : null;
  if (entry.accountId) await sessionStore.setLabel(entry.accountId, next);
  useCommunityRegistry.getState().setLabel(id, next);
}

/**
 * 커뮤니티를 **이 기기의 목록에서** 뺀다(#165 결정 4).
 *
 * **`controller.logout()` 을 부르지 않는다.** 그것은 서버 세션까지 폐기하므로, 같은 서버에
 * 다른 기기로 붙어 있던 세션까지 함께 죽는다 — 커뮤니티를 이 기기에서 치우겠다는 조작이
 * 다른 기기의 로그아웃을 뜻하게 되는 것은 오답이다. 여기까지가 전부다: WS 를 끊고, 키체인
 * 항목을 지우고, 레지스트리에서 뺀다.
 *
 * 마지막 하나면 레지스트리에서 빼지 않고 **엔트리를 비운다** — 활성 스토어가 없는 상태를
 * 만들지 않는다(`useCommunityRegistry.remove` 가 그것을 거절하는 이유와 같다). 그때는 정말
 * 세션이 없으므로 호출부가 `phase` 를 `connect` 로 돌린다. 그 판단을 여기서 하지 않고
 * `{ empty }` 로 올려 보내는 이유는, `phase` 는 화면의 것이고 이 함수는 화면을 모르기 때문이다.
 */
export async function removeCommunity(id: string): Promise<{ empty: boolean }> {
  const registry = useCommunityRegistry.getState();
  const entry = registry.entries.find((e) => e.id === id);
  if (!entry) throw new Error(`모르는 커뮤니티다: ${id}`);
  entry.controller?.stop();
  if (entry.accountId) await sessionStore.remove(entry.accountId);
  // 키체인에서 뺀 커뮤니티의 마지막 채널 기억도 지운다 — 같은 수명이다(`clearLocal`).
  forgetPlaces(lastChannelScope(entry.baseUrl, entry.accountId));
  if (registry.entries.length > 1) {
    useCommunityRegistry.getState().remove(id);
    return { empty: false };
  }
  entry.store.getState().reset();
  useCommunityRegistry.getState().claimActive({ baseUrl: '', accountId: '', label: null });
  return { empty: true };
}
