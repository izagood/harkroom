import { Fragment, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { copyWithChipHrefsInList } from '../lib/chipCopy';
import { GalleryScopeContext } from './Attachments';
import { hideMyPressLinesUnderCards } from '../lib/cardPressLine';
import type { GalleryScope } from '../lib/imageGallery';
import { ThreadResults } from './ThreadResults';
import { useLaneView } from '../lib/laneView';
import { getCommunityController, useActiveStore, useCommunityRegistry } from '../state/communities';
import { getController } from '../state/controller';
import { useHighlightedId, useWindowView } from '../state/windowView';
import { openThreadFromWindow } from '../lib/windowLinks';
import { openWindow } from '../lib/windowActions';
import { MessageItem } from './MessageItem';
import { useThreadTitle } from '../lib/useThreadTitle';
import { ThreadTitleLine } from './ThreadTitleLine';
import { ProgressRow } from './ProgressRow';
import { groupProgress } from '../lib/progressGroup';
import { AgentExchange } from './AgentExchange';
import { LaneBoundary } from './LaneBoundary';
import { groupAgentExchanges, exchangeRows, collapseArtifactVersions, answeredResults, type ResultAnswer } from '../lib/agentExchange';
import { laneBoundaryId } from '../lib/laneBoundary';
import { foldLoopWakes } from '../lib/loopWake';
import { credFoldKeyHiding, foldCredFailovers } from '../lib/credFailoverFold';
import { LoopFoldRow } from './LoopFoldRow';
import { ThreadPlanButton } from './ThreadPlanButton';
import { ElsewhereLines } from './ElsewhereLines';
import { runningLineItems, ThreadRunningLines } from './ThreadRunningLines';
import { ChatGlyph } from './ui/glyphs';
import { EmptyState, ErrorState, LoadingState } from './ui/PaneState';
import { ThreadSide, useThreadSide } from './ThreadSide';
import { PlanAskBar } from './PlanRefChip';
import { withAskLink } from '../lib/planRef';
import { planTone, planUndisposedCount } from '../lib/threadPlan';
import { threadState } from '../lib/threadState';
import { WaitChainLine } from './WaitChain';
import { waitChain } from '../lib/waitChain';
import { ThreadParticipants, useThreadTerminals } from './ThreadParticipants';
import { awaitingParts, CHIP_LABEL, CHIP_LABEL_NARROW, CHIP_NAME_HIDDEN_MAX, NARROW_HEAD_MAX, ThreadExceptions, ThreadHeader } from './ThreadHeader';
import { awaitedAccount, headChip, headExceptions } from '../lib/threadHead';
import { useElementWidth } from '../lib/useElementWidth';
import { copyText } from '../lib/clipboard';
import type { MenuItem } from './Menu';
import { ActionButton } from './ui/ActionButton';
import { DelegationChips } from './DelegationChips';
import { threadDelegations } from '../lib/delegationDisplay';
import { ThreadModelRow } from './ThreadModelRow';
import { ThreadContinueDialog, ThreadContinuationBands, useThreadContinuation } from './ThreadContinuation';
import { useThreadCredentialRows } from './ThreadCredentialChips';
import { Composer } from './Composer';
import { PaneResizer } from './PaneResizer';
import { paneStorage, paneMaxWidth, MIN_THREAD_WIDTH, MAX_THREAD_WIDTH, MIN_CHANNEL_WIDTH } from '../lib/prefs';
import { RequestedTurns } from './RequestedTurns';
import { TypingLine } from './TypingLine';
import { JumpToLatestPill } from './JumpToLatestPill';
import { distanceFromBottom, isNearBottom } from '../lib/stickyBottom';
import { isResyncing, noteScrollWrite, watchScrollResync } from '../lib/scrollResync';
import { appendedFromHere } from '../lib/ownSends';
import type { SectionId } from './settings/sections';
import { isPermissionCardMeta, messagePermalink, type AgentWakeView, type MessageRow } from '@harkroom/shared';
import type { MessageKey } from '../i18n';
import { useLocale, useT } from '../i18n/useT';
import { stampLabel } from '../lib/day';
import { isIdle, threadProgress, type ThreadTurn } from '../lib/threadProgress';
import { useThreadRead, useThreadTurns } from '../lib/threadTurns';
import { threadTitle, useAgentWakes } from '../lib/agentTurns';
import { THREAD_ELSEWHERE_GAP_MS, useElsewhereRead } from '../lib/elsewhereRead';
import { ELSEWHERE_FACT, ElsewhereStatesContext } from '../lib/elsewhereStates';
import { elsewhereState as stateOfElsewhere, readElsewhereWork } from '../lib/elsewhereWork';
import { flattenWork, threadWorkItems, type WorkRow } from '../lib/threadWork';
import { ThreadWorkDrawer } from './ThreadWorkDrawer';
import { WorkCostSection } from './WorkCostSection';
import { useWorkCost } from '../lib/useWorkCost';
import { tokenLabel } from '../lib/workCost';

// 빈 재료는 같은 배열을 돌려쓴다 — 그릴 때마다 새 배열이면 서랍의 줄을 매번 다시 고른다.
const NO_WORK: WorkRow[] = [];
const NO_TURNS: ThreadTurn[] = [];
const NO_WAKES: AgentWakeView[] = [];

/** 답글을 이만큼 기다려도 안 오면 「읽는 중」을 접는다. */
const THREAD_LOADING_MAX_MS = 10_000;

export function ThreadPanel({ onOpenProfile, onOpenSettings, reserveLeft = MIN_CHANNEL_WIDTH, solo = false, covered: paneCovered = false }: {
  /** 멘션 이동(#279). 스레드의 멘션도 대화의 멘션과 같게 동작해야 한다. */
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
  /**
   * 이 패널 왼쪽에 **남겨 둘 폭**. 기본은 대화의 하한이다.
   */
  reserveLeft?: number;
  /**
   * 왼쪽 채널 칸이 접혔다(`lib/channelFold`) — 이 패널이 줄을 채운다. 사람이 고른 폭은 읽지도 고치지도 않으므로
   * 창이 넓어지면 그 폭으로 돌아온다. 나란히 설 이웃이 없으니 구분선도 없다.
   */
  solo?: boolean;
  /** 좁은 창에서 다른 화면이 이 패널을 덮었다(`lib/channelFold`) — 크기는 그대로 두고 감춰 쓰던 답글과 읽던 자리를 지킨다. */
  covered?: boolean;
} = {}) {
  const t = useT();
  // 스토어 전체(`useActiveStore()`)를 구독하면 입력 중 표시·접속 상태·**다른 채널**의 메시지마다
  // 이 패널이 통째로 다시 그려진다. ChannelPane 과 같이 쓰는 필드만 하나씩 고른다.
  const channels = useActiveStore((s) => s.channels);
  const dms = useActiveStore((s) => s.dms);
  const accounts = useActiveStore((s) => s.accounts);
  const me = useActiveStore((s) => s.me);
  const online = useActiveStore((s) => s.online);
  const connected = useActiveStore((s) => s.connected);
  const link = useActiveStore((s) => s.link);
  const offlineSince = useActiveStore((s) => s.offlineSince);
  const threadFetch = useActiveStore((s) => s.threadFetch);
  const locale = useLocale();
  // 보는 자리는 **이 창의 것**이다(새 창 — `state/windowView`). 메인이면 스토어 그대로다.
  const view = useWindowView();
  const { channelId: activeChannelId, threadRootId } = view;
  const continuation = useThreadContinuation(threadRootId);
  // 이 스레드가 사는 채널의 메시지 배열만 구독한다 — 다른 채널에 온 말로는 다시 그리지 않는다.
  const channelMessages = useActiveStore((s) => (activeChannelId ? s.messages[activeChannelId] : undefined));
  const planAsk = useActiveStore((s) => (threadRootId ? s.planAsks[threadRootId] : undefined));
  /*
    「맡긴 일」 칩 줄의 재료(위임 재설계 v1 P6) — 서버가 inbox 항목에 싣는 위임 요약이다. 따로 조회하지 않고 이미 받은
    안 읽은 항목에서 이 스레드의 가장 최근 요약을 고른다. 스위치가 꺼진 서버는 요약을 안 실어 줄이 없다.
  */
  const unreadEntries = useActiveStore((s) => s.unread);
  const delegationSummaries = useMemo(
    () => (threadRootId ? threadDelegations(unreadEntries, threadRootId) : null),
    [threadRootId, unreadEntries],
  );
  // 스레드 창 안이면 패널이 창을 채운다 — 손잡이·왼쪽 선이 없고 ⧉ 도 없다(이미 창이다).
  const fill = view.kind === 'thread';
  // 답글을 보낼 커뮤니티 — 보낸 순간의 것을 붙잡는다(PR #997, ChannelPane 과 같은 이유).
  const communityId = useCommunityRegistry((s) => s.activeId);
  /** 채널과 같은 판정을 쓴다 — 모르는 계정은 에이전트로 치지 않는다(`lib/agentExchange`). */
  const isAgent = (id: string): boolean => accounts[id]?.kind === 'agent';
  const [alsoInChannel, setAlsoInChannel] = useState(false);
  // 스레드를 옮기면 끈다 — 앞 스레드에서 켠 선택이 다른 스레드의 답글에 따라가면 안 된다.
  useEffect(() => { setAlsoInChannel(false); }, [threadRootId]);
  /*
    「…에도 올리기」의 대상. `ChannelPane` 머리글과 같은 갈래다: 채널이면 「# 이름」, DM 이면 낱말 「대화」(DM 에 '#' 을
    붙이면 없는 채널 이름이 된다 — 상대 핸들은 길어서 넣지 않는다), 어느 쪽도 못 찾으면 이름 없는 옛 문구.
    문구 안의 대상만 굵게 — 말 순서가 언어마다 달라(「# 채널에도 올리기」·「Also post to # channel」) 자리표로 가른다.
  */
  const alsoChannel = channels.find((c) => c.id === activeChannelId);
  const alsoDm = !alsoChannel && dms.some((d) => d.id === activeChannelId);
  const alsoPost: { parts: string[]; target: string } | null = alsoChannel
    ? { parts: t('thread.alsoPostToChannel', { channel: '\uE000' }).split('\uE000'), target: `# ${alsoChannel.name}` }
    : alsoDm
      ? { parts: t('thread.alsoSendToDm', { conversation: '\uE000' }).split('\uE000'), target: t('thread.alsoDmTarget') }
      : null;
  // 「상세」(모델·AI 연결·맡긴 일·실행). 스레드를 바꾸면 다시 접는다.
  const [detailOpen, setDetailOpen] = useState(false);
  // 에이전트 표 패널(4명 이상) — 요약 칩과 아바타 `+N` 이 같이 연다.
  const [agentsPanelOpen, setAgentsPanelOpen] = useState(false);
  // 폭에 따라 머리 항목을 옮기고 옆 칸의 자리를 정하려고 재는 이 패널.
  const [paneEl, setPaneEl] = useState<HTMLElement | null>(null);
  const measured = useElementWidth(paneEl);
  // 작업 목록(작업별 비용 포함)은 「상세」에서 연다 — 글 칸을 좁히므로 저절로 서지 않는다.
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [continueOpen, setContinueOpen] = useState(false);
  useEffect(() => { setDetailOpen(false); setAgentsPanelOpen(false); setDrawerOpen(false); setContinueOpen(false); }, [threadRootId]);

  /**
   * 패널 폭. 사이드바와 같은 모양으로 **바꿀 때마다 저장**한다 — 드래그가 끝날 때
   * 한 번만 저장하면 드래그 도중 창이 닫히거나 앱이 죽었을 때 고른 폭이 사라진다.
   */
  const [threadWidth, setWidth] = useState(() => paneStorage.loadThreadWidth());
  const setThreadWidth = useCallback((next: number) => {
    setWidth(next);
    paneStorage.saveThreadWidth(next);
  }, []);
  // 채널 창이면 폭은 **그 창의 것**이다(designer #1174) — 메인의 저장 폭을 읽지도 쓰지도 않는다.
  const paneWidth = view.pane?.width ?? threadWidth;
  const paneMin = view.pane?.min ?? MIN_THREAD_WIDTH;
  const paneReserve = view.pane?.reserveLeft ?? reserveLeft;
  const onPaneWidth = view.pane?.onWidth ?? setThreadWidth;

  const thread = useMemo(() => {
    if (!activeChannelId || !threadRootId) return [];
    return (channelMessages ?? [])
      .filter((m) => m.id === threadRootId || m.threadRootId === threadRootId)
      .sort((a, b) => a.seq - b.seq);
  }, [channelMessages, activeChannelId, threadRootId]);
  // s127 A — 작업 칸(`lane = 'work'`) 글도 채팅 자리에 그대로 두고 `groupAgentExchanges` 가 회색 띠로 접는다.
  // 옛/새 경계 줄 자리 — 받아 둔 글만으로 정한다(앞이 덜 받혔으면 옛 글이 안 보여 서지 않는다 — 보수적인 쪽이다).
  const laneBoundary = useMemo(() => laneBoundaryId(thread), [thread]);
  // s127 A ⑤ — 사람이 답한 카드의 물음이 링크로 가리킨 미리보기에만 「✓답함 · 고른 선택지」.
  const answered = useMemo(
    () => answeredResults(thread, (id) => accounts[id]?.kind === 'human'),
    [thread, accounts],
  );
  // 자격 고정 줄 — 접힌 칩과 칩 줄이 같은 값을 본다(s213). 글이 늘면(시스템 줄 포함) 다시 읽는다.
  const credentials = useThreadCredentialRows(activeChannelId ?? null, threadRootId, thread.length);
  const planProgress = thread.find((m) => m.id === threadRootId)?.planProgress;
  const planShown = planTone(planProgress) !== 'empty';

  /**
   * 이 스레드의 상태(Task 6). **스레드 패널에만 둔다** — 여기가 답글이 전부 로드된 유일한
   * 자리이기 때문이다(`controller.openThread` 가 열 때 받아 온다). 채널 요약 줄에도 같은
   * 줄을 달려면 서버가 스레드별 상태를 함께 실어 주어야 하고, 그것 없이 지금 데이터로
   * 그리면 **열어 보지 않은 스레드가 전부 '끝남'으로 보인다.**
   */
  /**
   * 생존 신호를 **한 번만 계산해** 상태 배지 · 사슬 · 참여자 줄이 같은 값을 쓰게 한다.
   * 셋이 따로 계산하면 한 화면 안에서 서로 다른 사실을 말할 수 있다.
   * `connected` 가 false 면 presence 는 '모른다'다 — 빈 집합이 '아무도 없다'가 아니다
   * (`controller.startRunners` 와 같은 규약).
   */
  const live = useMemo(() => (connected ? new Set(online) : null), [connected, online]);

  /**
   * 서버에서 못 받은 스레드(A3, 시안 ②④⑥). 받아 둔 것만 그리고 있다는 것을 패널이 **말해야** 한다 —
   * 말하지 않으면 끊긴 사이의 답글이 「없는 것」으로 읽힌다.
   * - `stale` — 끊겨 있다(앱 띠가 서 있는 동안, 또는 이 스레드를 끊긴 채 열었다) → 마지막 답글 아래 경계 줄
   * - `unfetchedEmpty` — 답글을 하나도 못 받았다 → 「끝남」 대신 빈 상태 + 「모름」(④·⑥)
   * 다시 붙어 `refreshOpenThread` 가 받으면 `threadFetch` 가 걷히고, `link` 가 online 이 되면 경계 줄도 걷힌다(③).
   */
  const fetchHere = threadFetch && threadFetch.rootId === threadRootId ? threadFetch.reason : null;
  const replies = thread.length - (thread.some((m) => m.id === threadRootId) ? 1 : 0);
  const stale = link !== 'online' || fetchHere === 'offline';
  const unfetchedEmpty = fetchHere !== null && replies === 0;
  const rootRow = thread.find((m) => m.id === threadRootId);
  const boundaryAt = offlineSince ?? (thread.length > 0 ? Date.parse(thread[thread.length - 1]!.createdAt) : null);
  /*
    아직 받는 중인가. 스토어에 따로 적힌 값이 없어 받은 것으로 안다: 머리 글이 없거나, 답글이 있다는데 하나도 안 왔다.
    수가 틀릴 수 있으니(지워진 답글 등) 잠시 뒤에는 기다림을 접는다 — 뼈대가 영영 서 있지 않게.
  */
  const [waitedFor, setWaitedFor] = useState<string | null>(null);
  useEffect(() => {
    if (!threadRootId) return;
    const timer = setTimeout(() => setWaitedFor(threadRootId), THREAD_LOADING_MAX_MS);
    return () => { clearTimeout(timer); setWaitedFor(null); };
  }, [threadRootId]);
  const loading = replies === 0 && fetchHere === null && link === 'online' && waitedFor !== threadRootId
    && (!rootRow || (rootRow.replyCount ?? 0) > 0);
  const retry = () => { void getCommunityController(communityId).retryThread(); };

  const state = useMemo(() => threadState({
    messages: thread,
    myAccountId: me?.id ?? null,
    isAgent: (id) => accounts[id]?.kind === 'agent',
    live,
  }), [thread, me, accounts, live]);

  /**
   * 진행 띠(R2). 머리 배지가 상태 **하나**를 말한다면 띠는 칸마다 센다 — 내 차례 카드와 도는 턴이 함께 있어도 둘 다 보인다.
   * 끊긴 동안에는 턴을 묻지 않고 띠도 세우지 않는다 — 그때는 머리에 옛 배지(받아 둔 줄의 판정·「모름」)가 선다.
   * 띠가 서는 동안에는 머리 배지를 그리지 않는다: 한 화면에 판정이 둘이면 서로 다른 말을 한다(시안 D2).
   */
  const askTurns = useCallback(
    async (root: string) => getCommunityController(communityId).api.threadTurns(root),
    [communityId],
  );
  const canAsk = !stale && communityId != null && !!threadRootId;
  const turns = useThreadTurns(canAsk ? askTurns : null, threadRootId ?? '');
  // 남의 에이전트에게 내가 시킨 일(작성창 위 줄). 같은 신호(`thread.turns.changed`)로 다시 읽는다.
  const askVisible = useCallback(
    async () => getCommunityController(communityId).api.visibleTurns(),
    [communityId],
  );
  const visibleTurns = useThreadRead(canAsk ? askVisible : null, threadRootId ?? '');
  const stopRequested = useCallback(
    async (sessionId: string) => getCommunityController(communityId).api.cancelAgentSession(sessionId),
    [communityId],
  );
  // 예약 목록은 **이 패널의 커뮤니티**에 묻는다 — 지금 보고 있는 커뮤니티가 아니다(스레드 창은 자기 커뮤니티가 따로 있다).
  const wakesSnapshot = useAgentWakes(!stale, communityId);
  const wakesHere = useMemo(
    () => (wakesSnapshot.kind === 'known' ? wakesSnapshot.wakes.filter((w) => w.threadRootId === threadRootId) : null),
    [wakesSnapshot, threadRootId],
  );
  // 작업 행(B1). 읽는 길이 없는 서버(`off`)·못 읽음(`unknown`)이어도 서랍은 턴·카드·예약으로 선다.
  const askWork = useCallback(
    async (root: string): Promise<WorkRow[]> => flattenWork(await getCommunityController(communityId).api.threadWork(root)),
    [communityId],
  );
  // 이 스레드에서 시작해 다른 스레드에서 도는 일. 신호와 느린 폴로 맞추고, 잠깐 못 읽거나 끊기면 앞 것을 둔다. 꺼진 서버(404)는 다시 묻지 않는다.
  const askElsewhere = useCallback(
    async (root: string) => readElsewhereWork(await getCommunityController(communityId).api.threadElsewhere(root)),
    [communityId],
  );
  const elsewhere = useElsewhereRead(canAsk ? askElsewhere : null, `${communityId}/${threadRootId}`, threadRootId ?? '', THREAD_ELSEWHERE_GAP_MS);
  const elsewhereState = elsewhere === null ? null : stateOfElsewhere(elsewhere);
  // 머리 글의 상태 칩도 머리와 같은 말을 한다.
  const elsewhereStates = useMemo(() => (threadRootId && elsewhereState ? { [threadRootId]: elsewhereState } : {}), [threadRootId, elsewhereState]);
  const workRead = useThreadRead(canAsk ? askWork : null, threadRootId ?? '');
  const workRows = workRead.kind === 'known' ? workRead.value : NO_WORK;
  const now = Date.now();
  const progress = useMemo(() => threadProgress({
    messages: thread,
    myAccountId: me?.id ?? null,
    turns,
    // 첫 답 전(`checking`)은 0 으로 센다 — 「모름」 칸이 섰다 사라지는 깜박임을 없앤다. 못 읽었을 때만 모름이다.
    wakes: wakesSnapshot.kind === 'unknown' ? null : (wakesHere?.length ?? 0),
    workWaiting: workRows.filter((w) => w.state === 'waiting').length,
    plan: planProgress,
    legacyRunning: state === 'running',
    now,
  // `now` 는 날이 바뀌는 경계에만 뜻이 있다 — 재료가 바뀔 때 다시 세면 충분하다.
  }), [thread, me, turns, wakesSnapshot.kind, wakesHere, workRows, planProgress, state]);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams);
  const workItems = useMemo(() => threadWorkItems({
    messages: thread,
    myAccountId: me?.id ?? null,
    turns: turns.kind === 'known' ? turns.turns : turns.kind === 'unknown' ? null : NO_TURNS,
    wakes: wakesSnapshot.kind === 'unknown' ? null : (wakesHere ?? NO_WAKES),
    work: workRows,
    planBlocked: planProgress?.blocked ?? 0,
    titleOf: (row) => threadTitle(row, accounts, groups, teams ?? undefined),
    now,
  }), [thread, me, turns, wakesSnapshot.kind, wakesHere, workRows, planProgress, accounts, groups, teams]);
  // 이어 가기 띠의 상대 스레드 제목 — 이 채널에 받아 둔 머리 글이 있을 때만(없으면 띠가 제목 칸을 뺀다).
  const continuationTitleOf = useCallback((id: string): string | null => {
    const row = (channelMessages ?? []).find((m) => m.id === id);
    return row ? threadTitle(row, accounts, groups, teams ?? undefined) : null;
  }, [channelMessages, accounts, groups, teams]);
  // 다음 스레드 띠는 제목 대신 연 시각(머리 글 createdAt) — 받아 둔 머리 글이 없으면 `null`.
  const continuationOpenedAtOf = useCallback((id: string): string | null =>
    (channelMessages ?? []).find((m) => m.id === id)?.createdAt ?? null, [channelMessages]);
  /*
    에이전트가 낀 적 없는 스레드에는 띠를 세우지 않는다 — 사람끼리의 대화에 「진행 중인 일 없음」을 세우면
    없는 일을 말하는 셈이다. 그때는 머리에 옛 배지가 그대로 선다.
  */
  const agentInvolved = useMemo(
    () => thread.some((m) => accounts[m.authorId]?.kind === 'agent') || (turns.kind === 'known' && turns.turns.length > 0),
    [thread, accounts, turns],
  );
  // 첫 답 전(`checking`)에는 옛 판정(`legacyRunning`)으로 센다 — 띠가 늦게 서며 머리가 한 번 바뀌는 깜박임을 없앤다.
  const stripShown = !stale && !unfetchedEmpty && thread.length > 0 && agentInvolved;
  /*
    작업별 비용(V9b). 끝난 작업까지 읽는 길은 위 작업 읽기와 따로 두고 되풀이하지 않는다 — 스레드를 열 때·서랍이 설 때·
    도는 턴이 줄었을 때만 읽는다(`useWorkCost`). 에이전트가 낀 적 없는 스레드는 묻지 않는다.
  */
  const askCost = useCallback(
    async (root: string): Promise<unknown> => getCommunityController(communityId).api.threadWorkAll(root),
    [communityId],
  );
  const drawerShown = stripShown && drawerOpen;
  const costRead = useWorkCost(canAsk && agentInvolved ? askCost : null, threadRootId ?? '', drawerShown, turns.kind === 'known' ? turns.turns.length : null);
  // 누른 창이 간다(`WindowView.openMessage`) — 새 창의 칩이 메인을 옮기지 않는다.
  const openWorkMessage = useCallback(
    (id: string) => { void view.openMessage(id).catch(() => {}); },
    [view],
  );
  // 스레드의 머리 글로 `openMessage` 하면 채널에서 그 글만 강조하고 스레드는 열지 않는다 — 채널을 알므로 스레드를 바로 연다.
  const openWorkThread = useCallback((rootId: string, channelId: string) => {
    if (view.windowKey === null) view.openThread(rootId, { channelId });
    else openThreadFromWindow(view, rootId, channelId);
  }, [view]);
  const exceptions = headExceptions(progress, workItems, (id) => isPermissionCardMeta(thread.find((m) => m.id === id)?.meta ?? {}));
  const terminals = useThreadTerminals(thread);
  // 이 스레드에 올라온 가장 최근 미리보기 — 옆 칸의 「미리보기」 탭과 ⋯ 메뉴가 연다.
  const latestPreview = useMemo(() => {
    for (let i = thread.length - 1; i >= 0; i -= 1) {
      const found = thread[i]!.attachments?.findLast((a) => a.artifact);
      if (found) return found;
    }
    return null;
  }, [thread]);
  const side = useThreadSide({ rootId: threadRootId ?? '', progress: planProgress, paneWidth: measured, terminals, latestPreview });
  const covered = side.active !== null && !side.docked;
  const headWidth = measured === null ? null : measured - (side.active !== null && side.docked ? side.width : 0);
  const narrowHead = headWidth !== null && headWidth <= NARROW_HEAD_MAX;
  const bareChip = headWidth !== null && headWidth <= CHIP_NAME_HIDDEN_MAX;
  const staleModels = useActiveStore((s) => (threadRootId ? s.threadAgentModels[threadRootId] : undefined))?.filter((m) => m.stale).length ?? 0;

  /**
   * 대기 사슬(Task 7). 상태 배지가 "무엇인가"를 말한다면 이 줄은 **"왜"** 를 말한다 —
   * 같은 `live` 규약을 쓴다(`null` 은 '모른다').
   */
  const chain = useMemo(() => waitChain({
    messages: thread,
    myAccountId: me?.id ?? null,
    live,
    handleOf: (id) => accounts[id]?.handle,
    isPerson: (id) => accounts[id]?.kind === 'human',
  }), [thread, me, live, accounts]);

  /**
   * **스레드를 열면 마지막 답글이 보여야 한다**(소유자 보고, 2026-09-09): 스레드는 계속
   * 길어지는데 패널은 늘 맨 위에서 시작해, 열 때마다 손으로 끝까지 내려야 했다.
   *
   * 판정도 **기계도** 채널과 같은 것을 쓴다(`lib/stickyBottom` + 아래 관찰자 보정). #691 이
   * 여기에 넣은 것은 효과 둘(열 때·줄 수가 늘 때)뿐이었고, 바로 다음 날 #693 이 채널에서
   * 같은 증상을 고치며 더한 셋(그리기 전 이동 · 관찰자 보정 · `stickyRef`)이 이 파일에는
   * 오지 않았다. 그래서 스레드에서만 증상이 남았다(소유자 보고, 2026-09-10).
   *
   * 「↓ 최신 답글」 알약(2026-10-29, 소유자 결정 C안): #691 은 「스레드는 답글 몇 줄짜리 상자」라며 버튼을
   * 미뤘지만, 에이전트가 주고받는 스레드는 이제 채널만큼 길다. 위로 올렸거나 링크·검색으로 중간 답글에
   * 들어온 뒤 돌아갈 길이 없었다. 뜨는 때: 바닥에서 한 화면 넘게 떨어졌을 때 · 위를 읽는 중 새 답글이
   * 왔을 때(수를 단다) · 받아 둔 창 아래가 비었을 때(뿌리의 `lastReplyAt` 이 마지막 답글보다 늦다).
   */
  const bottomRef = useRef<HTMLDivElement>(null);
  /** 스크롤 상자 자체. 바닥에서 얼마나 떨어졌는지는 이 요소만 안다. */
  const listRef = useRef<HTMLDivElement>(null);
  /** 지금 바닥을 보고 있는가. 스레드를 열면 바닥에 서므로 기본값은 참이다. */
  const atBottomRef = useRef(true);
  /**
   * 바닥에 **붙어 있기로 했는가.** `atBottomRef`("지금 바닥이 보이는가")와 갈리는 순간이
   * 있다: 늦게 붙은 그림이 답글을 아래로 늘리면 **바닥은 안 보이는데 사람은 아무것도 하지
   * 않았다.** 아래 보정이 `atBottomRef` 만 보면 그것을 "위를 읽는 중"으로 오해한다.
   * 이 값은 **사람이 위로 올렸을 때만** 거짓이 된다(`onListScroll`). 채널과 같은 규약이다.
   */
  const stickyRef = useRef(true);
  /** 직전 스크롤 위치. 사람이 올린 것과 브라우저가 옮긴 것을 가르는 데만 쓴다. */
  const lastScrollTopRef = useRef(0);
  /** 알약을 보일까 · 위를 읽는 동안 쌓인 남의 새 답글 수 · 최신 페이지를 받는 중인가. 그리기에 쓰이므로 상태다. */
  const [jumpVisible, setJumpVisible] = useState(false);
  const [newCount, setNewCount] = useState(0);
  const [jumpLoading, setJumpLoading] = useState(false);

  /** `block: 'nearest'` 는 필수다 — 근거는 `ChannelPane` 의 같은 함수 위에 적혀 있다. */
  const scrollToBottom = () => {
    atBottomRef.current = true;
    stickyRef.current = true;
    setJumpVisible(false);
    setNewCount(0);
    bottomRef.current?.scrollIntoView?.({ block: 'nearest' });
    noteScrollWrite(listRef.current, 'scrollToBottom');
    // 방금 **우리가** 옮긴 자리를 직전 위치로 적어 둔다. 이것이 없으면 다음 스크롤을 재는
    // 기준이 0 으로 남아, 사람이 위로 올린 것을 "내용이 자랐다"로 오해한다.
    const el = listRef.current;
    if (el) lastScrollTopRef.current = el.scrollTop;
  };

  /**
   * 스레드를 열거나 다른 스레드로 옮기면 **바닥에서 시작한다.** `atBottomRef`·`stickyRef` 를
   * 되돌리는 것이 핵심이다 — 스크롤 상자는 스레드가 바뀌어도 같은 DOM 이라 `scrollTop` 이
   * 0 으로 돌아가지 않고, 앞 스레드에서 위를 보던 값이 그대로 남는다.
   *
   * `useLayoutEffect` 인 이유는 채널과 같다(#693): 그리기 **전에** 내려간다. `useEffect` 는
   * 화면이 한 번 나온 뒤에 도므로 앞 스레드의 `scrollTop` 이 남은 어중간한 자리가 한 프레임
   * 번쩍인다.
   *
   * 열 때 답글은 아직 없을 수 있다(`controller.openThread` 가 뿌리를 세운 **뒤에** 받아
   * 온다). 그때는 이 효과가 짧은 목록의 바닥(=맨 위)으로 가고, 답글이 도착해 길이가 늘면
   * 아래 효과가, 길이는 그대로인데 높이만 자라면 그 아래 관찰자가 다시 내려간다.
   */
  useLayoutEffect(() => { scrollToBottom(); }, [threadRootId]);

  /**
   * 답글이 늘었을 때. 채널과 같은 규율이다 — **바닥에 붙어 있을 때만** 따라 내려가고,
   * 위쪽을 읽는 중이면 화면을 건드리지 않는다. 내가 쓴 답글은 예외로 따라간다(위를 보다
   * 답을 보냈다면 그 사람의 관심은 방금 보낸 것에 있다).
   */
  /**
   * **강조 점프(saved·검색·링크)로 온 답글이면 바닥 추종을 끈다**(2026-10-01, Saved 클릭 이동이
   * 중간에 멈춤 — 채널의 `onJump` 와 같은 일이다).
   *
   * **어느 길로 왔는가에 따라 커밋이 다르다**(qa_manager 실측, 2026-10-01):
   * - `openThread(…, { focusMessageId })`(채널에 함께 올라온 답의 "최근 댓글 보기")는 답글
   *   페이지를 넣는 것과 강조를 **같은 동기 구간에서** 건다 → React 가 한 커밋으로 묶는다.
   * - `openMessage`(Saved·검색·링크)는 `await this.openThread()` 가 재개된 **뒤에** 강조를 건다 →
   *   실측에서 답글 커밋과 강조 커밋이 **둘로 갈렸다.** 이 길의 멈춤은 주로 접힌 묶음 안의
   *   대상이었다(`AgentExchange`·`ProgressRow` 의 펼침).
   * 한 커밋이면 자식 `MessageItem` 이 그 줄로 `scrollIntoView` 한 뒤 아래 `[thread.length]` 효과가
   * 도는데, 그때 `atBottomRef` 는 스레드를 연 layout 효과가 세운 참 그대로라 방금 옮긴 자리를
   * 바닥으로 되끌어 갔다. 두 커밋이어도 이 효과는 무해하고, 커밋 순서가 바뀌는 날의 방어선이다. 고정(`stickyRef`)도 참으로 남아 늦게
   * 자라는 그림·링크 카드가 바닥 관찰자를 통해 한 번 더 끌어내렸다.
   *
   * 그래서 강조된 줄이 이 스레드에 실린 **그 커밋에서** 사람이 위로 올린 것과 같은 상태로 만든다.
   * 이 효과는 아래 길이 효과보다 **먼저 선언해야 한다**(같은 컴포넌트의 효과는 선언 순서대로 돈다).
   * 한 강조에 한 번만 한다 — 그 뒤에 사람이 바닥으로 내려가 다시 붙는 것을 막지 않는다.
   */
  const resultsView = useLaneView(useActiveStore((s) => s.me?.id ?? null)) === 'results';
  const highlightedId = useHighlightedId();
  const highlightInThread = !!highlightedId && thread.some((m) => m.id === highlightedId);
  const jumpedForRef = useRef<string | null>(null);
  const jumpedThisCommitRef = useRef(false);
  /**
   * 펼쳐 둔 넘김 줄 묶음(`lib/credFailoverFold`). 스레드가 바뀌면 비운다. 강조 점프(검색·링크)의 대상이 숨은 줄이면
   * 그 커밋에는 `foldCredFailovers` 가 `highlightedId` 로 바로 펼치고, 여기서 기억해 강조가 풀린 뒤에도 펼쳐 둔다.
   */
  const [credFoldOpen, setCredFoldOpen] = useState<ReadonlySet<string>>(() => new Set());
  useEffect(() => { setCredFoldOpen(new Set()); }, [threadRootId]);
  const toggleCredFold = useCallback((key: string) => {
    setCredFoldOpen((prev) => { const next = new Set(prev); if (!next.delete(key)) next.add(key); return next; });
  }, []);
  const hidingKey = credFoldKeyHiding(thread, highlightedId);
  useEffect(() => {
    if (hidingKey !== null) setCredFoldOpen((prev) => (prev.has(hidingKey) ? prev : new Set(prev).add(hidingKey)));
  }, [hidingKey]);
  useEffect(() => {
    if (!highlightedId) { jumpedForRef.current = null; return; }
    if (!highlightInThread || jumpedForRef.current === highlightedId) return;
    jumpedForRef.current = highlightedId;
    jumpedThisCommitRef.current = true;
    atBottomRef.current = false;
    stickyRef.current = false;
    // 점프한 자리 아래에 답글이 더 있을 수 있다 — 돌아갈 길을 먼저 세운다(채널의 `onJump` 와 같다).
    setJumpVisible(true);
  }, [highlightedId, highlightInThread]);

  /** 직전 커밋의 마지막 답글 — 채널의 `lastRootIdRef` 와 같은 이유다(앞에 붙은 옛 답글은 "내 새 답글"이 아니다). */
  const lastReplyIdRef = useRef<string | null>(null);
  useEffect(() => {
    // 줄 수가 는 까닭이 점프가 불러온 답글 페이지면 따라가지 않는다 — "내가 쓴 답글은 따라
    // 간다" 예외도 여기서는 뜻이 없다(마지막 답글이 내 것인 스레드에서 점프가 되끌려 갔다).
    if (jumpedThisCommitRef.current) return;
    const last = thread[thread.length - 1];
    // 「내 답글」= 이 기기의 작성칸에서 보낸 것만(`lib/ownSends.ts`, 자리 열쇠는 스레드 뿌리).
    const appendedMine = appendedFromHere(last, lastReplyIdRef.current, me?.id, threadRootId ?? '', useActiveStore.getState());
    if (atBottomRef.current || appendedMine) { scrollToBottom(); return; }
    // 위를 읽는 중에 붙은 줄 — 화면은 그대로 두고 알약에 수를 단다. 직전 마지막 답글 **뒤에** 붙은 남의 글만 센다
    // (앞에 붙은 옛 페이지는 새 답글이 아니다).
    const at = thread.findIndex((m) => m.id === lastReplyIdRef.current);
    // 진행·깨움 줄은 답글이 아니다 — 에이전트 스레드는 진행 줄이 잦아 실제 답 하나에 수가 부푼다(designer f1).
    const added = at >= 0
      ? thread.slice(at + 1).filter((m) => m.authorId !== me?.id && m.kind !== 'progress' && m.kind !== 'wake').length
      : 0;
    if (added > 0) {
      setNewCount((c) => c + added);
      setJumpVisible(true);
    }
    }, [thread.length]);
  useEffect(() => { lastReplyIdRef.current = thread[thread.length - 1]?.id ?? null; });
  // 점프 표식은 **그 커밋 한 번**만 산다 — 남겨 두면 다음에 내가 보낸 답글까지 안 따라간다.
  useEffect(() => { jumpedThisCommitRef.current = false; });

  /**
   * **늦게 자라는 내용까지 따라간다**(#693 이 채널에 넣은 보정을 스레드에도 놓는다).
   *
   * 위의 두 효과는 목록이 **몇 줄인지** 바뀔 때만 돈다. 그런데 줄 수는 그대로인 채 높이가
   * 자라는 길이 여럿 있고, 스레드는 채널보다 그 길이 잦다 — 첨부 그림은 URL 을 받아온
   * **뒤에** `<img>` 가 생기고(`Attachments.tsx` 의 `useAttachmentUrl`), 링크 미리보기 카드도
   * fetch 가 끝난 뒤에 붙고(`MessageBody` → `LinkPreview`), 접힌 진행·주고받기가 펴지고,
   * 글꼴이 늦게 오면 모든 줄이 함께 자란다. 바닥으로 내려간 다음 그런 것들이 몇백 px 자라면
   * **스크롤 이벤트는 일어나지 않는다**(내용이 자란 것이지 사람이 움직인 것이 아니다) —
   * 화면은 그 자리에 남고, 자란 만큼이 그대로 "내려가야 하는 거리"가 된다.
   *
   * 그래서 **바닥 표식이 상자 밖으로 나가는 순간**을 신호로 삼는다. `root` 를 스크롤 상자로
   * 주는 것이 핵심이다 — 기준은 창이 아니라 이 상자다.
   *
   * 딸림값이 `[threadRootId]` 인 것도 채널과 같은 이유다: 뿌리가 없으면 이 컴포넌트는 아래
   * 이른 반환(`if (!threadRootId) return null`)을 타므로 스크롤 상자도 바닥 표식도 없다.
   * `[]` 로 두면 관찰자가 **영원히 안 붙는다.**
   */
  useEffect(() => {
    const root = listRef.current;
    const marker = bottomRef.current;
    // jsdom 에는 `IntersectionObserver` 가 없다. 없으면 이 보정만 빠지고 줄 수로 도는 위의
    // 효과는 그대로 돈다 — `scrollIntoView?.()` 의 옵셔널과 같은 태도다.
    if (!root || !marker || typeof IntersectionObserver === 'undefined') return;
    const io = new IntersectionObserver(
      (entries) => {
        if (!stickyRef.current) return;
        if (entries.some((e) => e.isIntersecting)) return;
        scrollToBottom();
      },
      { root },
    );
    io.observe(marker);
    return () => io.disconnect();
    }, [threadRootId]);

  /**
   * **입력창이 자라 목록 상자가 줄어도 바닥에 남는다**(#1427). 상자가 줄면 `scrollTop` 은 그대로라 마지막 답글이
   * 입력창 뒤로 밀린다. 위의 바닥 표식 관찰자도 결국 내려가지만 비동기라 한 프레임 늦다 — `ResizeObserver` 는
   * 그리기 전에 돈다. 사람이 위를 읽는 중(`stickyRef` 거짓)이면 건드리지 않는다.
   */
  useEffect(() => {
    const el = listRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => {
      if (stickyRef.current && distanceFromBottom(el) > 0) scrollToBottom();
    });
    ro.observe(el);
    return () => ro.disconnect();
    }, [threadRootId]);

  /** 굴리는 중 새 답글을 따라 내려가면 채널과 똑같이 어긋난다(시험용 WKWebView 실측 31/32, `lib/scrollResync.ts`). */
  useEffect(() => {
    const el = listRef.current;
    return el ? watchScrollResync(el, 'thread') : undefined;
  }, [threadRootId]);

  /**
   * 바닥 여부를 ref 에 담는 이유도 채널과 같다: 이 값은 그리는 데 쓰이지 않으므로 상태로
   * 두면 스크롤 한 번에 패널이 프레임마다 다시 그려진다.
   */
  const onListScroll = () => {
    const el = listRef.current;
    if (!el) return;
    // 맞추기가 민 1px 은 사람의 스크롤이 아니다 — 읽으면 바닥 추종이 꺼진다.
    if (isResyncing(el)) return;
    const prevTop = lastScrollTopRef.current;
    lastScrollTopRef.current = el.scrollTop;
    const near = isNearBottom(el);
    atBottomRef.current = near;
    // 사람이 손으로 바닥까지 내려왔으면 다시 붙는다.
    if (near) {
      stickyRef.current = true;
      setJumpVisible(false);
      setNewCount(0);
      return;
    }
    // 한 화면 넘게 위다 — 돌아갈 길을 보인다(시안 #1). 그보다 가까우면 손으로 굴려도 금방이다.
    if (distanceFromBottom(el) > el.clientHeight) setJumpVisible(true);
    /**
     * 바닥에서 떨어져 있다 — **누가 떨어뜨렸는지**가 갈린다. 사람이 위로 올렸으면
     * `scrollTop` 이 **줄어든다.** 내용이 자라서 멀어진 경우에는 줄지 않는다(아래로 자라면
     * 그대로이고, 위쪽에 그림이 붙으면 브라우저의 스크롤 앵커링이 오히려 밀어 준다).
     * 후자를 "사람이 올렸다"로 읽으면 고정이 풀려 위의 관찰자 보정이 죽는다.
     */
    if (el.scrollTop < prevTop) stickyRef.current = false;
  };

  /**
   * 받아 둔 창 아래가 비었는가 — 링크·검색으로 옛 답글 둘레만 받아 온 경우다. 뿌리의 `lastReplyAt` 이
   * 손에 든 마지막 답글보다 늦으면 그 사이를 모른다. 이때 알약은 바닥이 아니라 **최신 페이지**로 간다.
   */
  // 서버의 `lastReplyAt` 은 진행·깨움 줄을 빼고 잰다(`services/messages.ts`) — 같은 줄을 빼고 견준다.
  const lastHeld = [...thread].reverse().find((m) => m.id !== threadRootId && m.kind !== 'progress' && m.kind !== 'wake');
  const tailKey = `${threadRootId}|${rootRow?.lastReplyAt ?? ''}`;
  const [fetchedTail, setFetchedTail] = useState<string | null>(null);
  const tailMissing = !!rootRow?.lastReplyAt && !!lastHeld && fetchedTail !== tailKey
    && replyStamp(rootRow.lastReplyAt) > replyStamp(lastHeld.createdAt) + 1;
  const jumpToLatest = async () => {
    if (!tailMissing || !threadRootId) { scrollToBottom(); return; }
    setJumpLoading(true);
    try {
      // `aroundSeq` 없이 열면 최신 페이지를 받아 손에 든 줄에 합친다(`controller.openThread`).
      // 새 창은 **자기 몫으로만** 받는다(`loadThreadForWindow`) — `openThread` 는 메인의 채널·스레드를 바꾼다
      // (2026-12-09: 새 창의 이 알약을 누르면 메인이 그 스레드로 옮겨 갔다).
      if (view.windowKey !== null && activeChannelId) await getController().loadThreadForWindow(activeChannelId, threadRootId);
      else await getController().openThread(threadRootId, { channelId: activeChannelId ?? undefined });
    } finally {
      setJumpLoading(false);
    }
    // 한 번 받았으면 같은 `lastReplyAt` 에 다시 「비었다」고 하지 않는다 — 마지막 답글이 지워져 시각이
    // 남은 스레드에서 알약이 영영 서 있지 않게.
    setFetchedTail(tailKey);
    scrollToBottom();
  };

  // 스레드 패널에서 연 그림은 이 스레드(루트+답글)의 그림을 넘긴다(그림 넘겨 보기 사양 1).
  const gallery = useMemo<GalleryScope | null>(() => (threadRootId ? { kind: 'thread', rootId: threadRootId } : null), [threadRootId]);

  const threadTitleNow = useThreadTitle(activeChannelId, threadRootId, 120);

  if (!threadRootId) return null;

  /** 계획 단계를 묻는 중이면 그 단계 링크를 붙인다 — 지금 보내는 글도, 예약하는 글도 같다. */
  const askBody = (typed: string): string => {
    if (!planAsk) return typed;
    const stepTitle = useActiveStore.getState().threadPlans[threadRootId]?.doc.steps.find((x) => x.id === planAsk.stepId)?.title ?? '';
    return withAskLink(typed, threadRootId, planAsk.stepId, stepTitle);
  };

  // 받는 중에는 상태를 말하지 않는다 — 머리 글만 보고 「끝남」이라 하면 틀린 말이 된다.
  const chipState = loading ? null : headChip({ progress: stripShown ? progress : null, state, unsure: stale, unfetched: unfetchedEmpty,
    planBlocked: planProgress?.blocked ?? 0, noReplies: replies === 0,
    elsewhere: elsewhereState });
  const awaitedHandle = chipState === 'waiting' && stripShown ? accounts[awaitedAccount(workItems) ?? '']?.handle : undefined;
  const chipFull = chipState ? (awaitedHandle ? t('thread.chip.awaiting', { handle: awaitedHandle }) : t(CHIP_LABEL[chipState])) : undefined;
  const where = alsoChannel ? `# ${alsoChannel.name}` : alsoDm ? t('thread.alsoDmTarget') : null;
  const place = [
    where,
    // 받아 둔 글을 세지 않는다 — 긴 스레드는 최신 쪽만 받아 채널의 「답글 N개」와 어긋난다. 채널과 같은 서버 값이다.
    rootRow?.replyCount ? t('message.summary.replies', { count: rootRow.replyCount }) : null,
  ].filter(Boolean).join(' · ');
  const copyLink = async () => {
    const url = messagePermalink(threadRootId);
    // 이 패널이 그려진 창의 클립보드로 쓴다(`lib/clipboard`). 실패하면 링크 글자를 알림에 실어 손으로 옮길 길을 남긴다.
    if (await copyText(url, null, paneEl?.ownerDocument.defaultView ?? undefined) !== 'copied') {
      useActiveStore.getState().pushNotice(t('message.copyLinkFailed', { link: url }));
    }
  };
  const oneTerminal = terminals.length === 1 ? terminals[0]! : null;
  const openTerminals = terminals.filter((x) => !x.blocked);
  const menu: MenuItem[] = [
    ...(terminals.length > 0 ? [{
      label: t('thread.menu.terminal'),
      separatorBefore: true,
      disabled: openTerminals.length === 0,
      detail: openTerminals.length === 0 ? t('agents.lane.terminalBlocked') : undefined,
      onSelect: () => oneTerminal?.open(),
      options: openTerminals.length > 0 && !oneTerminal
        ? openTerminals.map((x) => ({ label: `@${x.handle}`, checked: x.current, onSelect: x.open }))
        : undefined,
    }] : []),
    ...(latestPreview ? [{ label: t('thread.menu.preview'), separatorBefore: terminals.length === 0, onSelect: () => side.select('preview') }] : []),
    // 이어 가기(C8) — 옛 서버(라우트 없음)면 없다. 이미 앞 스레드가 있어도 이 스레드에서 다시 이어 갈 수 있다.
    ...(continuation.supported && activeChannelId
      ? [{ label: t('thread.menu.continue'), separatorBefore: true, onSelect: () => setContinueOpen(true) }] : []),
    // 새 창으로 떼어 낸다 — **옮긴다**(W1): 창이 열리면 이 패널은 닫는다. 초안은 키가 `thread:<뿌리>` 라 따라간다.
    ...(!fill && activeChannelId ? [{
      label: t('window.openThread'),
      separatorBefore: !continuation.supported,
      onSelect: () => {
        const opened = openWindow({ kind: 'thread', channelId: activeChannelId, rootId: threadRootId });
        if (opened.kind === 'opened' || opened.kind === 'focused') view.closeThread();
      },
    }] : []),
    { label: t('thread.menu.copyLink'), separatorBefore: fill && !continuation.supported, onSelect: () => { void copyLink(); } },
  ];
  const costTotal = costRead.kind === 'known' ? costRead.value.total : null;
  const runFacts = stripShown ? [
    progress.running === null ? t('thread.progress.runningUnknown') : progress.running > 0 ? t('thread.progress.running', { n: progress.running }) : null,
    progress.waitingUnknown ? t('thread.progress.waitingUnknown') : progress.waiting > 0 ? t('thread.progress.waiting', { n: progress.waiting }) : null,
    progress.doneToday > 0 ? t('thread.progress.doneToday', { n: progress.doneToday }) : null,
    elsewhereState !== null ? t(ELSEWHERE_FACT[elsewhereState]) : isIdle(progress) ? t('thread.progress.idle') : null,
    // 빈 스레드는 「언제 끝났는지」를 함께 말한다 — 완료 보고가 없던 스레드는 마지막 답의 시각으로 대신한다.
    elsewhereState !== null || !isIdle(progress) ? null
      : progress.lastDoneAt != null ? t('thread.progress.lastDone', { time: stampLabel(progress.lastDoneAt, locale) })
        : progress.lastReplyAt != null ? t('thread.progress.lastReply', { time: stampLabel(progress.lastReplyAt, locale) }) : null,
    costTotal ? t('thread.detail.turns', { count: costTotal.turns }) : null,
    costTotal ? t('thread.detail.tokens', { value: tokenLabel(costTotal.weighted, locale) }) : null,
  ].filter((x): x is string => x !== null) : [];

  // 끝줄이 「일하는 중」을 말하는 에이전트 — 목록 안의 진행 줄과 접힌 띠는 같은 말을 되풀이하지 않는다.
  const runningBelow = new Set(stripShown ? runningLineItems(workItems, accounts).map((i) => i.actorId!) : []);
  // 옛/새 경계 줄은 한 번만 — 목록을 그리는 동안 처음 표지 글이 든 자리에서 켠다(아래 map).
  let boundaryDrawn = false;
  // s127 A ④ — 같은 미리보기의 옛 버전은 띠 안으로, 최신 카드에 「vN · N개 버전」.
  const versionFold = collapseArtifactVersions(groupAgentExchanges(groupProgress(hideMyPressLinesUnderCards(thread, me?.id)), isAgent, threadRootId ?? undefined));
  return (
    /**
     * 폭: 고정 `w-96`(384px) → **가변 + 최소 480px**(계획 Task 10 Step 3) → 이제 **사람이
     * 끄는 값**이다. 선택지 카드 · 완료 보고 · 대기 사슬이 들어갈 자리가 필요한데 얼마나
     * 필요한지는 화면 크기와 지금 하는 일에 달렸다 — `max-w-[640px]` 상한은 그 답을 우리가
     * 대신 고른 것이었다.
     *
     * `flex-1` 을 버린 이유: `flex-1` 은 `flex-basis: 0%` 라 `width` 를 덮는다. 대신
     * `flex-shrink` 기본값(1)을 그대로 둬서, 창이 좁아지면 고른 폭보다 줄어들되
     * `minWidth` 아래로는 안 간다 — 전에 `min-w-[480px] flex-1` 이 하던 일과 같다.
     *
     * **스레드 창(`fill`)의 `min-h-0`**: 창에서는 이 패널이 세로(`flex-col`) 칸의 자식이라 `flex-1` 이
     * **높이**를 정한다. flex 칸의 기본 최소 높이는 내용 높이라서, 없으면 패널이 답글 전체 높이로 자라고
     * 창 뿌리의 `overflow-hidden` 이 그것을 잘라 목록이 스크롤되지 않았다(2026-10-06 소유자 실기,
     * WebKit 실측 680px 창에 스크롤 상자 5326px). 메인에서는 가로 칸의 자식이라 늘이기로 높이를 받는다.
     */
    <GalleryScopeContext.Provider value={gallery}>
    <section
      /* `ChannelPane` 과 같은 이유로 붙은 손잡이다(그 파일의 주석) — 인박스가 자리가 되면서
         한 줄의 형제가 셋이 되었고, 그 순서를 재는 회귀선이 생겼다. */
      data-testid="thread-pane"
      ref={setPaneEl}
      inert={paneCovered}
      aria-hidden={paneCovered || undefined}
      className={`relative flex bg-surface-raised ${fill ? 'min-h-0 min-w-0 flex-1' : solo ? 'min-w-0 flex-1' : 'border-l border-border'} ${paneCovered ? 'invisible' : ''}`}
      /* 상한은 `paneMaxWidth` 가 적는다(그 함수의 주석) — 터미널과 **같은 결함**을 여기서도
         막는다: 넓은 창에서 고른 폭이 좁은 창에서 그대로 서면 대화가 폭 0 으로 밀린다. */
      style={fill || solo ? undefined : { width: paneWidth, minWidth: paneMin, maxWidth: paneMaxWidth(paneMin, paneReserve) }}
    >
      {!fill && !solo && <PaneResizer
        label={t('thread.resizeHandle')}
        width={paneWidth}
        min={paneMin}
        max={MAX_THREAD_WIDTH}
        /* 이 구분선 왼쪽에는 대화(또는 인박스) 하나만 있다. */
        minRoomLeft={paneReserve}
        onWidth={onPaneWidth}
      />}
      {/* 대화 칸. 옆 칸이 덮는 동안에도 **마운트한 채** 감춘다 — 내리면 스크롤 자리와 쓰던 답글의 선택을 잃는다.
          `inert` 라 감춘 동안 포커스를 받지 않는다. */}
      <div data-testid="thread-body" inert={covered} aria-hidden={covered || undefined}
        className={`@container flex min-h-0 min-w-0 flex-1 flex-col ${covered ? 'invisible' : ''}`}>
      <ThreadHeader
        title={<ThreadTitleLine channelId={activeChannelId} rootId={threadRootId} />}
        chip={chipState && {
          state: chipState,
          // 좁은 칸에서는 이름을 뺀 짧은 낱말이다 — 이름까지 적으면 제목이 한 글자만 남고 ✕ 가 화면 밖으로 밀린다.
          label: bareChip ? t(CHIP_LABEL_NARROW[chipState]) : chipFull!,
          hint: chipFull,
          parts: awaitedHandle && !bareChip ? awaitingParts(t, awaitedHandle) : undefined,
        }}
        place={place}
        under={solo ? where : null}
        faces={<ThreadParticipants messages={thread} live={live} onMore={() => { setDetailOpen(true); setAgentsPanelOpen(true); }} />}
        detail={{ open: detailOpen, onToggle: () => setDetailOpen((v) => !v) }}
        detailInMenu={narrowHead}
        // 루트 행에 `planProgress` 가 있을 때만 선다 — 옛 서버·계획 없는 스레드는 아무것도 그리지 않는다.
        plan={<ThreadPlanButton panel={side.plan} visible={side.active === 'plan'} onToggle={side.togglePlan} />}
        menu={menu}
        onClose={() => view.closeThread()}
      />
      {activeChannelId && (
        <ThreadContinueDialog channelId={activeChannelId} rootId={threadRootId} open={continueOpen} onOpenChange={setContinueOpen}
          onDone={() => { void continuation.reload(); }} />
      )}
      {/* 이어 가기 띠(C8) — 머리 바로 아래, 진행 띠보다 위: 「어디서 왔나」는 상태보다 먼저 읽힌다.
          앞 스레드가 있으면 「이어 옴」(+ 이음 풀기), 이어 간 스레드가 있으면 「다음 스레드로 이어짐」. 제목은 받아 둔 머리 글에서만 뽑는다. */}
      <ThreadContinuationBands rootId={threadRootId} view={continuation.view} titleOf={continuationTitleOf} openedAtOf={continuationOpenedAtOf}
        onChanged={() => { void continuation.reload(); }} />
      {stripShown && (
        <ThreadExceptions
          value={exceptions}
          stale={staleModels}
          planUndisposed={planShown && planProgress ? planUndisposedCount(planProgress) : 0}
          onGo={exceptions.firstMessageId ? () => openWorkMessage(exceptions.firstMessageId!) : undefined}
          onDetail={() => setDetailOpen(true)}
          onPlan={() => side.select('plan')}
          onBlocked={exceptions.blockedInPlan && side.canOpen.plan ? () => side.select('plan') : undefined}
        />
      )}
      {detailOpen && (
        <section data-testid="thread-detail" aria-label={t('thread.detail.title')} className="border-b border-border bg-surface-sunken py-1 text-sub">
          {activeChannelId && (
            <ThreadModelRow channelId={activeChannelId} rootId={threadRootId} thread={thread} expanded onOpenSettings={onOpenSettings}
              credentials={credentials.rows} onCredentialChanged={credentials.reload}
              panelOpen={agentsPanelOpen} onPanelOpenChange={setAgentsPanelOpen} />
          )}
          {/* 「맡긴 일」 칩 줄(위임 재설계 v1 P6). 위임이 없으면 줄이 없다. */}
          <DelegationChips rootId={threadRootId} summaries={delegationSummaries} onOpenMessage={openWorkMessage} />
          <div data-testid="thread-detail-run" className="flex flex-wrap items-center gap-x-2 gap-y-1 px-5 py-1.5">
            <span className="text-fg-muted">{t('thread.detail.run')}</span>
            <span className="text-fg">{runFacts.length > 0 ? runFacts.join(' · ') : t('thread.detail.noRun')}</span>
            {stripShown && (
              // 작업 목록은 글 칸 옆에 서므로 좁은 칸에는 없다.
              <span className="ml-auto hidden @[700px]:flex">
                <ActionButton size="sm" variant="quiet" data-testid="thread-work-toggle" aria-expanded={drawerShown} onClick={() => setDrawerOpen(!drawerShown)}>
                  {t(drawerShown ? 'thread.work.close' : 'thread.work.open')}
                </ActionButton>
              </span>
            )}
          </div>
        </section>
      )}
      {/* 사슬은 머리 바로 아래다 — "무엇을 기다리는가"는 대화를 읽기 전에 알아야 한다. 에이전트가 낀 스레드에서는 상태 칩이
          말하므로 교착만 남긴다: 사람만 풀 수 있고 다른 자리에는 그 사실이 없다. */}
      {(!stripShown || chain.end === 'deadlock') && <WaitChainLine chain={chain} />}
      {/* 글 목록과 작업 서랍이 나란히 선다(R2-b). 서랍은 넓은 폭에서만 보인다 — 좁으면 이 줄은 글 목록 하나다. */}
      <div className="flex min-h-0 flex-1">
      {/* 알약이 목록 위에 뜨려면 목록을 감싸는 기준 상자가 필요하다 — 작성창 위 오른쪽(시안 #5). */}
      <div className="relative flex min-h-0 min-w-0 flex-1 flex-col">
      {/* 「결과물」 보기(s132 D) — 글 목록 위를 덮는다. 목록은 그대로 두어 「자리로」로 돌아오면 스크롤·펼침이 그대로다. */}
      {resultsView && activeChannelId && (
        <div className="absolute inset-0 z-10 flex flex-col bg-surface">
          <ThreadResults channelId={activeChannelId} rootId={threadRootId} refreshKey={thread.length} />
        </div>
      )}
      <div
        ref={listRef}
        onScroll={onListScroll}
        /* 회귀선(`threadScroll.test.tsx`)이 이 상자의 스크롤 수치를 가짜로 세워야 한다 —
           jsdom 은 레이아웃을 재지 않아 `scrollHeight` 가 늘 0 이다(채널의 `channel-scroll`
           과 같은 이유). */
        data-testid="thread-scroll"
        onCopy={copyWithChipHrefsInList}
        className="flex-1 overflow-y-auto py-2"
      >
        {/* 글과 답글 칸은 960px 까지만 — 넓은 창에서 한 줄이 끝없이 길어지지 않게 가운데에 세운다(시안 6판). */}
        <div className="mx-auto w-full max-w-[960px]">
        {/* 채널과 **같은 함수**로 접는다 — 두 곳이 다른 판정을 쓰면 같은 대화가 자리마다
            다르게 보인다(`lib/progressGroup`·`lib/agentExchange`). 순서도 채널과 같아야 한다:
            진행을 먼저 접고 그 위에 주고받기를 접는다. */}
        {/* 지난 목적 확인 줄은 맨 끝에 접는다 — 앞 두 묶음이 낸 자리는 건드리지 않는다(`lib/loopWake`). */}
        {/* 내가 누른 에이전트 그림의 누름 줄은 그 카드가 이 스레드에 보이면 감춘다 — 카드 안 ✓ 가 대신한다(선택지 A안 #6). */}
        {/* 같은 실행 자격 넘김 줄은 마지막 하나만 남긴다(「×N」) — 이웃하지 않아도 묶는다(`lib/credFailoverFold`). */}
        <ElsewhereStatesContext.Provider value={elsewhereStates}>
        {foldCredFailovers(foldLoopWakes(versionFold.slots), credFoldOpen, highlightedId).map((slot) => {
          // 옛/새 경계 줄은 경계 글이 든 자리 **바로 앞에** 한 번(시안 s350 ③, `lib/laneBoundary`).
          const rows: readonly MessageRow[] = slot.kind === 'credFold' || slot.kind === 'message'
            ? [slot.message]
            : slot.kind === 'exchange' ? exchangeRows(slot) : slot.messages;
          // 경계 글 자체가 감춰졌을 수 있어서(누름 줄 감춤) id 가 아니라 **표지 글이 처음 든 자리**로 찾는다.
          const boundaryHere = laneBoundary !== null && !boundaryDrawn && rows.some((m) => m.lane != null);
          if (boundaryHere) boundaryDrawn = true;
          return (
          <Fragment key={rows[0]!.id}>
          {boundaryHere && <LaneBoundary />}
          {slot.kind === 'credFold'
            ? (
              <MessageItem
                key={slot.message.id}
                message={slot.message}
                inThread
                onOpenProfile={onOpenProfile}
                onOpenSettings={onOpenSettings}
                foldKey={slot.foldKey}
                foldCount={slot.count}
                foldFirstAt={slot.firstAt}
                foldOpen={slot.open}
                onFoldToggle={toggleCredFold}
              />
            )
            : slot.kind === 'loopFold'
            ? <LoopFoldRow key={slot.messages[0]!.id} messages={slot.messages} />
            : slot.kind === 'progress'
            ? <ProgressRow key={slot.messages[0]!.id} messages={slot.messages} endedAt={slot.endedAt} saidBelow={runningBelow.has(slot.messages[0]!.authorId)} />
            : slot.kind === 'exchange'
              ? (
                <AgentExchange
                  key={exchangeRows(slot)[0]!.id}
                  messages={slot.messages}
                  items={slot.items}
                  lane={slot.lane}
                  runningBelow={runningBelow}
                  inThread
                  onOpenProfile={onOpenProfile}
                  onOpenSettings={onOpenSettings}
                />
              )
              : (
                <>
                <MessageItem
                  key={slot.message.id}
                  message={slot.message}
                  inThread
                  onOpenProfile={onOpenProfile}
                  onOpenSettings={onOpenSettings}
                />
                <ResultTags tag={versionFold.tags.get(slot.message.id)} answer={answered.get(slot.message.id)} />
                </>
              )}
          </Fragment>
          );
        })}
        </ElsewhereStatesContext.Provider>
        {/* 답글이 하나도 없는 스레드 — 머리 하나만 서 있으면 "열렸다"가 아니라 "빈 화면"으로
            읽힌다. 머리는 목록에 포함되므로 길이 1 이 곧 '답글 없음'이다. */}
        {loading && <div className="px-5 py-3"><LoadingState testId="thread-loading" label={t('thread.loading')} shape="messages" /></div>}
        {thread.length <= 1 && !unfetchedEmpty && !loading && (
          <EmptyState testId="thread-empty" icon={<ChatGlyph />} title={t('thread.empty')} detail={t('thread.empty.detail')} />
        )}
        {stripShown && (
          <ThreadRunningLines items={workItems} onDetail={(id) => openTerminals.find((x) => x.id === id)?.open ?? null} />
        )}
        {stripShown && elsewhere && <ElsewhereLines key={threadRootId} work={elsewhere} onOpen={openWorkThread} />}
        {/* ② 받아 둔 답글의 끝. 그 아래는 비어 있는 것이 아니라 **모른다.** */}
        {replies > 0 && stale && fetchHere !== 'noResponse' && (
          <div data-testid="thread-held-boundary" role="note"
            className="mx-4 my-2 flex items-center gap-2 text-meta text-fg-subtle">
            <span aria-hidden="true" className="h-px flex-1 border-t border-dashed border-border" />
            <span>{t('thread.heldBoundary', { time: boundaryAt != null && !Number.isNaN(boundaryAt) ? stampLabel(new Date(boundaryAt).toISOString(), locale) : '' })}</span>
            <span aria-hidden="true" className="h-px flex-1 border-t border-dashed border-border" />
          </div>
        )}
        {/* ④ 끊긴 채 열었는데 답글을 하나도 못 받았다 — 「답글 없음」이 아니다. */}
        {unfetchedEmpty && fetchHere === 'offline' && (
          // `border-border` 점선은 어둡게에서 바닥에 묻힌다(designer n3) — 한 단계 진한 선 `border-strong`.
          <div data-testid="thread-unfetched" className="mx-4 my-2 rounded-row border border-dashed border-strong px-3 py-3 text-center">
            <p className="text-fg-muted">
              {rootRow?.replyCount ? t('thread.unfetched.title', { count: rootRow.replyCount }) : t('thread.unfetched.titleUnknown')}
            </p>
            <p className="mt-1 text-meta text-fg-subtle">{t('thread.unfetched.detail')}</p>
          </div>
        )}
        {/* ⑥ 소켓은 붙어 있는데 이 조회만 답이 없다 — 앱 띠 없이 이 패널 안에서만 말한다. */}
        {fetchHere === 'noResponse' && replies === 0 && (
          <ErrorState testId="thread-no-response" title={t('thread.noResponse')} detail={t('thread.noResponse.safe')}
            action={<ActionButton size="sm" data-testid="thread-retry" onClick={retry}>{t('thread.noResponse.retry')}</ActionButton>} />
        )}
        {fetchHere === 'noResponse' && replies > 0 && (
          <div data-testid="thread-no-response" role="alert"
            className="mx-4 my-2 flex items-center gap-2 rounded-row border border-border px-3 py-2 text-meta text-fg-muted">
            {/* 둘째 줄이 원인을 말한다(designer n1) — 없으면 끊김(④)과 구분되지 않는다. 받아 둔 답글이 있으면
                못 불러온 것은 「새」 답글이다(n5). */}
            <span className="flex-1">
              <span className="block text-fg">{t('thread.noResponse.titleHeld')}</span>
              <span className="block">{t('thread.noResponse.detail')}</span>
            </span>
            {/* 앱 띠의 [다시]와 같은 동작이니 같은 모양이다(designer n2). */}
            <button type="button" data-testid="thread-retry" onClick={retry}
              className="shrink-0 rounded-row border border-border px-2 py-0.5 font-medium text-fg hover:bg-surface-hover">
              {t('thread.noResponse.retry')}
            </button>
          </div>
        )}
        {/* 바닥 표식. 관찰자 보정이 지켜보는 대상이라 회귀선이 집을 손잡이가 필요하다
            (채널의 `channel-bottom` 과 같다). */}
        <div ref={bottomRef} data-testid="thread-bottom" />
        </div>
      </div>
      {(jumpVisible || tailMissing) && (
        <JumpToLatestPill
          testId="thread-jump-to-latest"
          label={t('thread.jumpLatest')}
          newLabel={(count) => t('thread.jumpLatest.new', { count })}
          ariaLabel={t('thread.jumpLatest.aria')}
          ariaNewLabel={(count) => t('thread.jumpLatest.ariaNew', { count })}
          count={newCount}
          loading={jumpLoading}
          onClick={() => { void jumpToLatest(); }}
        />
      )}
      </div>
      {drawerShown && (
        <ThreadWorkDrawer
          items={workItems}
          work={workRead.kind === 'off' ? 'off' : workRead.kind === 'unknown' ? 'unknown' : 'ok'}
          onOpenMessage={openWorkMessage}
          onClose={() => setDrawerOpen(false)}
        >
          <WorkCostSection
            model={costRead.kind === 'known' ? costRead.value : null}
            unreadable={costRead.kind === 'unknown'}
            onOpenMessage={openWorkMessage}
          />
        </ThreadWorkDrawer>
      )}
      </div>
      <TypingLine />
      {threadRootId && (
        <RequestedTurns
          key={threadRootId}
          read={visibleTurns}
          rootId={threadRootId}
          handleOf={(id) => accounts[id]?.handle ?? '?'}
          stop={stopRequested}
        />
      )}
      <div className="border-t border-border p-3">
        <div className="mx-auto w-full max-w-[960px]">
        <PlanAskBar rootId={threadRootId} />
        <Composer
          scopeKey={`thread:${threadRootId}`}
          focusRequest={planAsk?.focus}
          // 스레드도 그 채널 안이다 — 채널이 부르는 에이전트는 스레드 답글에서도 불린다(#173).
          autoMentionChannelId={activeChannelId ?? undefined}
          // 답글 예약(시안 6판). 채널만 넘기면 예약한 답글이 채널 본문으로 나간다 — 뿌리를 늘 함께 넘긴다.
          channelId={activeChannelId ?? undefined}
          reply={{
            threadRootId,
            title: threadTitleNow?.text ?? null,
            bodyFor: (typed) => askBody(typed),
            onScheduled: () => { setAlsoInChannel(false); if (planAsk) getController().clearPlanAsk(threadRootId); },
          }}
          placeholder={planAsk ? t('plan.ask.hint') : t('chat.replyPlaceholder')}
          // 이 체크박스를 켜면 말이 채널에도 나간다 — 보내는 글에 딸린 선택이라 입력 상자 안 본문 아래·동작줄 위에 둔다(입력창 개편 P3 시안).
          // 읽고 정하는 자리라 본문단이다(앱 기본값 13px 이라 크기를 안 적는다).
          // 어느 채널인지 이름으로 말한다: 「채널에도」만으로는 스레드 창에서 어디로 가는지 안 보인다.
          belowText={(
            /*
              한 줄로 둔다 — 긴 채널 이름이 두 줄로 꺾이면 체크가 두 줄 가운데에 떠서 첫 줄과 어긋났다(#1441 designer n8).
              이름은 말줄임하고 전체는 마우스 올림으로 보인다. 체크는 강조색·다크 색 체계를 따른다(n9 — 다크에서 흰 네모로 튀었다).
            */
            <label className="flex min-w-0 items-center gap-2 text-fg-muted" title={alsoPost ? alsoPost.parts.join(alsoPost.target) : undefined}>
              <input
                type="checkbox"
                checked={alsoInChannel}
                onChange={(e) => setAlsoInChannel(e.target.checked)}
                className="shrink-0 rounded-row border-border accent-[var(--app-accent)] dark:[color-scheme:dark]"
              />
              {/* 채널 이름만 말줄임한다 — 「에도 올리기」/「Also post to」가 잘리면 무엇을 켜는 체크인지 사라진다(#1491 designer 1). */}
              {alsoPost ? (
                <span className="flex min-w-0">
                  {alsoPost.parts[0] ? <span className="shrink-0 whitespace-pre">{alsoPost.parts[0]}</span> : null}
                  <strong className="min-w-0 truncate font-semibold text-fg">{alsoPost.target}</strong>
                  {alsoPost.parts[1] ? <span className="shrink-0 whitespace-pre">{alsoPost.parts[1]}</span> : null}
                </span>
              ) : (
                <span className="min-w-0 truncate">{t('thread.alsoPostFallback')}</span>
              )}
            </label>
          )}
          // 「…에도 올리기」는 **이번 글에만** 딸린 선택이다 — 보내면 끈다(Slack 과 같다). 켠 채 남으면 다음 답글들이 모르는 사이
          // 채널에도 나갔다(#1441 security n1). 보낸 글은 누른 순간의 값으로 이미 붙잡혀 있다(`onSend` 클로저).
          onSubmitted={() => setAlsoInChannel(false)}
          // 채널과 스레드 뿌리를 지금 것으로 붙인다(#223) — 창이 도는 동안 패널을 닫으면
          // 스토어의 `threadRootId` 는 null 이 되어 답글이 조용히 사라진다.
          onSend={(typed, attachmentIds, agentModels) => {
            // 단계에 대해 묻는 중이면 링크를 붙여 보낸다. 실패하면 초안처럼 띠도 남는다.
            const ask = planAsk;
            const body = askBody(typed);
            return Promise.resolve(            (agentModels?.length
              ? getCommunityController(communityId).reply(body, attachmentIds, activeChannelId ?? undefined, threadRootId, alsoInChannel, agentModels)
              : getCommunityController(communityId).reply(body, attachmentIds, activeChannelId ?? undefined, threadRootId, alsoInChannel))
            ).then((res) => { if (ask && threadRootId) getController().clearPlanAsk(threadRootId); return res; });
          }}
        />
        </div>
      </div>
      </div>
      <ThreadSide side={side} />
    </section>
    </GalleryScopeContext.Provider>
  );
}

/**
 * 서버 시각 글자를 밀리초로. 요약 칸은 Postgres `::text` 꼴(`2026-10-29 12:24:07.118123+00`)로 올 수 있는데,
 * WebKit 의 `Date.parse` 는 공백·`+00` 꼴을 못 읽어 NaN 을 준다 — ISO 로 고쳐 읽는다. 못 읽으면 0(=비었다고 보지 않는다).
 */
function replyStamp(at: string): number {
  const iso = at.replace(' ', 'T').replace(/([+-]\d\d)$/, '$1:00');
  const ms = Date.parse(iso);
  return Number.isNaN(ms) ? 0 : ms;
}

/** 결과 카드 밑의 작은 표지 — 버전 수(④)와 사람의 답(⑤). 둘 다 없으면 그리지 않는다. */
function ResultTags({ tag, answer }: { tag: { version: number; count: number } | undefined; answer: ResultAnswer | undefined }) {
  const t = useT();
  if (!tag && !answer) return null;
  return (
    <div data-testid="result-tags" className="flex gap-2 px-4 pb-1 pl-14 text-meta text-fg-muted">
      {tag && <span data-testid="result-versions">{t('thread.result.versions', { version: tag.version, count: tag.count })}</span>}
      {answer && (
        <span data-testid="result-answered" className="text-state-done">
          {answer.label == null ? t('thread.result.answered') : t('thread.result.answeredWith', { label: answer.label })}
        </span>
      )}
    </div>
  );
}
