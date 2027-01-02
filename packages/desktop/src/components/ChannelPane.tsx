import { copyWithChipHrefsInList } from '../lib/chipCopy';
import { ElsewhereStatesContext, useChannelElsewhere } from '../lib/elsewhereStates';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { GalleryScopeContext } from './Attachments';
import type { GalleryScope } from '../lib/imageGallery';
import { getCommunityController, useActiveStore, useCommunityRegistry } from '../state/communities';
import { useHighlightedId, useWindowView } from '../state/windowView';
import { popOutChannel } from '../lib/windowActions';
import { getController } from '../state/controller';
import { MessageRows, OLDER_SKELETON_ROWS } from './MessageRows';
import { groupProgress } from '../lib/progressGroup';
import { groupAgentExchanges } from '../lib/agentExchange';
import { Composer } from './Composer';
import { DmAvatar } from './DmAvatar';
import { DmLoginNotice } from './DmLoginNotice';
import { TypingLine } from './TypingLine';
import { JumpToLatestPill } from './JumpToLatestPill';
import { ChannelFiles } from './ChannelFiles';
import { ChannelDocPanel } from './ChannelDocPanel';
import { ChannelEmptyState } from './ChannelEmptyState';
import { RunnerStatusLine } from './RunnerStatus';
import { distanceFromBottom, isNearBottom, shouldPrefetchOlder } from '../lib/stickyBottom';
import { appendedFromHere } from '../lib/ownSends';
import { isResyncing, noteScrollWrite, watchScrollResync } from '../lib/scrollResync';
import { anchorShiftedScrollTop, anchoredScrollTop, needsAnchorFix, pickAnchor, type ScrollAnchor } from '../lib/scrollAnchor';
import { useLocale, useT } from '../i18n/useT';
import { displayBody } from '../lib/mention';
import { selectAccountNames, shownHandle } from '../lib/accountNames';
import { mentionedHandles, mentionedIds } from '@harkroom/shared';
import { ActionButton } from './ui/ActionButton';
import { ErrorState, Skeleton } from './ui/PaneState';
import { SearchGlyph } from './ui/glyphs';
import { viewOf } from '../lib/hostDocument';
import type { SectionId } from './settings/sections';
import { ExternalChannelNotice } from './ExternalTag';

/**
 * 채널을 연 직후 **바닥에 붙여 두는 정착 창**(ms).
 *
 * 왜 창이 필요한가(사용자 보고 2026-09-11: "채널 열면 항상 채널의 가장 최신 채팅이 보이도록"):
 * 채널을 열 때 바닥으로 내려가는 길은 이미 셋이지만(채널이 바뀔 때 한 번, 줄 수가 바뀔 때,
 * 바닥 표식이 상자를 벗어날 때) 셋 모두 **어떤 사건이 오기를 기다린다.** 여는 순간의 1초는
 * 사건이 가장 많이 몰리는 구간이다 — 첫 페이지가 도착하고, 그림과 링크 카드가 붙고, 글꼴이
 * 늦게 오고, 작성창·입력 중 줄이 높이를 바꾼다. 그 중 하나라도 신호를 놓치면(교차 관찰자는
 * 경계에 걸친 1px 표식을 브라우저마다 다르게 판정하고, WKWebView 에는 스크롤 앵커링이
 * 없다) 사람은 어중간한 자리에서 채널을 만난다.
 *
 * 그래서 이 창 동안에는 **사건을 기다리지 않고** 매 프레임 "바닥에서 떨어졌는가"를 직접
 * 보고 떨어져 있으면 붙인다. 창은 짧고, 사람이 손을 대면(휠·터치, 또는 바닥이 아닌 자리를
 * 알리는 스크롤 이벤트) 그 즉시 닫힌다 — 읽던 자리를 빼앗지 않는다는 규율
 * (`jumpToBottom.test.tsx`)이 이 창보다 위에 있다.
 */
const OPEN_SETTLE_MS = 1200;

/**
 * 상자 폭이 바뀐 뒤, 줄 높이 재기가 멎고 이만큼 프레임이 지나면 읽던 줄을 놓아 준다. 시각이 아니라 프레임으로 세는
 * 이유: 바쁜 기기에서는 한 프레임이 수백 ms 라 시각으로 끊으면 다시 재기도 전에 놓는다.
 */
const REFLOW_QUIET_FRAMES = 12;

/**
 * 과거 받기가 이보다 오래 걸릴 때만 자리표시를 세운다(ms). 서버 왕복은 300~800ms 라 짧은 받기에서
 * 번쩍이지 않게 하는 문턱이다(designer 안, 스레드 1a06bdce).
 */
const OLDER_SKELETON_DELAY_MS = 300;
/** 한번 선 자리표시를 두는 최소 시간(ms). */
const OLDER_SKELETON_MIN_MS = 300;

interface ChannelPaneProps {
  /**
   * 검색 팔레트를 여는 요청. `scoped` 는 "지금 보는 대화로 좁혀서" 라는 뜻이다.
   *
   * 옵셔널인 이유는 이 컴포넌트를 홀로 띄우는 기존 테스트가 많아서다. 안 넘기면 버튼이
   * 아무 일도 하지 않으므로 배선이 끊기면 조용히 죽은 버튼이 된다 —
   * `test/searchEntryPoint.test.tsx` 가 Workspace 를 통째로 띄워 그 배선을 지킨다.
   */
  onOpenSearch?: (scoped: boolean) => void;
  /**
   * 멘션을 눌렀을 때 갈 곳(#279). `onOpenSearch` 와 같은 이유로 옵셔널이고 같은 위험을 진다 —
   * 넘기지 않으면 멘션이 버튼이 아니게 되고 화면에서는 조용하다. `test/mentionClick.test.tsx`
   * 가 `Workspace` 를 통째로 띄워 그 배선을 지킨다.
   */
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
}

/** 빈 배열 리터럴을 매 렌더 새로 만들지 않는다. */
const CHANNEL_NO_TEAMS: never[] = [];

/** 채널 본문에서 연 그림은 채널 최상위 글의 그림을 넘긴다(그림 넘겨 보기 사양 1). */
const CHANNEL_GALLERY: GalleryScope = { kind: 'channel' };
/**
 * 뒤채움 동안 줄을 그리지 않을 최상위 줄 수의 문턱(#1226 designer n1, `holdForBackfill`). 이보다
 * 적으면 화면 한 장을 못 채워 창 위쪽에 선다 — 대략 한 화면의 줄 수다.
 */
const BACKFILL_HOLD_ROOTS = 20;
/** 붙잡는 동안 넘기는 빈 자리 — 매 렌더 새 배열이면 목록이 다시 잰다. */
const NO_SLOTS: ReturnType<typeof groupAgentExchanges> = [];

export function ChannelPane({ onOpenSearch, onOpenProfile, onOpenSettings }: ChannelPaneProps) {
  // 날짜 구분선은 **앱 언어**를 따른다(`lib/day.ts` 의 근거).
  const locale = useLocale();
  const t = useT();
  // 작성창이 보낼 커뮤니티(아래 `onSend`). 보낸 순간의 것을 붙잡아야 한다.
  const communityId = useCommunityRegistry((s) => s.activeId);
  // `groups`·`teams` 는 고정 메시지 미리보기의 집합·팀 토큰을 이름으로 되돌리는 데 쓴다(#845).
  //
  // **필드마다 selector 로 구독한다**(채널 전환 버벅임, 2026-09-29). 예전에는 인자 없는
  // `useActiveStore()` 로 스토어 전체를 구독해서, 입력 중 표시·접속 상태·**다른 채널**에 온
  // 메시지까지 모든 변경이 이 목록을 통째로 다시 그렸다. 메시지·핀·`hasMore`·구분선은
  // **활성 채널의 것만** 읽는다 — 다른 채널의 배열이 바뀌어도 이 값들은 같은 참조다.
  // 보는 채널은 **이 창의 것**이다(새 창 — `state/windowView`). 메인이면 스토어의 활성 채널 그대로다.
  const windowView = useWindowView();
  const activeChannelId = windowView.channelId;
  const channels = useActiveStore((s) => s.channels);
  const dms = useActiveStore((s) => s.dms);
  const accounts = useActiveStore((s) => s.accounts);
  const me = useActiveStore((s) => s.me);
  const elsewhere = useChannelElsewhere(activeChannelId, communityId, useActiveStore((s) => s.connected));
  const channelMessages = useActiveStore((s) => (activeChannelId ? s.messages[activeChannelId] : undefined));
  const channelHasMore = useActiveStore((s) => (activeChannelId ? s.hasMore[activeChannelId] : undefined));
  // 첫 페이지를 기다리는 동안은 빈 상태를 그리지 않는다(#1223 n1). 400ms 를 넘기면 한 줄만 말한다 —
  // 대부분 그 전에 끝나므로 스피너·뼈대로 화면을 흔들지 않는다.
  const firstPageLoading = useActiveStore((s) => (activeChannelId ? !!s.firstPageLoading[activeChannelId] : false));
  // 첫 창의 뒤채움(#1226)이 도는 중인가. 최상위 줄이 화면을 못 채우면 아래 `holdForBackfill` 이
  // 이 동안을 첫 페이지 대기처럼 다룬다.
  const backfilling = useActiveStore((s) => (activeChannelId ? !!s.backfilling[activeChannelId] : false));
  // 이전 메시지 받기가 실패했는가 — 「이전 메시지」 버튼 자리에 실패 문구와 「다시 시도」를 세운다.
  const olderFailed = useActiveStore((s) => (activeChannelId ? !!s.olderFailed[activeChannelId] : false));
  const channelDividerSeq = useActiveStore((s) => (windowView.kind !== 'main' ? windowView.dividerSeq : activeChannelId ? s.dividerSeq[activeChannelId] : undefined));
  const channelPinsRaw = useActiveStore((s) => (activeChannelId ? s.pins[activeChannelId] : undefined));
  const runnerStates = useActiveStore((s) => s.runnerStates);
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? CHANNEL_NO_TEAMS;
  /**
   * 강조 점프가 걸린 커밋에 **이 화면도 함께 커밋되게** 구독한다. 그려지는 데는 쓰지 않는다 —
   * `jumpedThisCommitRef` 를 그 커밋 끝에서 지우는 효과가 돌려면 이 컴포넌트가 커밋돼야 한다.
   */
  useHighlightedId();
  const bottomRef = useRef<HTMLDivElement>(null);
  /** 스크롤 상자 자체. 바닥에서 얼마나 떨어졌는지는 이 요소만 안다. */
  const listRef = useRef<HTMLDivElement>(null);
  /**
   * 지금 바닥을 보고 있는가. **기본값이 참인 것이 중요하다** — 채널을 처음 열면 바닥에
   * 서므로, 첫 메시지가 도착할 때까지는 "따라 내려간다"가 맞다.
   */
  const atBottomRef = useRef(true);
  /**
   * 바닥에 **붙어 있기로 했는가.** 위의 `atBottomRef`("지금 바닥이 보이는가")와 갈리는
   * 순간이 실제로 있다: 늦게 붙은 그림이 대화를 아래로 늘리면 **바닥은 안 보이는데 사람은
   * 아무것도 하지 않았다.** 그때 관찰자 보정(아래)이 `atBottomRef` 만 보면 "사람이 위를
   * 보는 중"이라고 오해해 보정을 건너뛴다 — 그것이 #693 이 남긴 구멍이었다.
   *
   * 그래서 이 값은 **사람이 위로 올렸을 때만** 거짓이 된다(`onListScroll`). 보정은 이 값을
   * 보고, 줄 수로 도는 효과는 그대로 `atBottomRef` 를 본다(읽던 자리를 빼앗지 않는 규율은
   * "지금 바닥이 보이는가"로 판단하는 것이 맞다 — `jumpToBottom.test.tsx`).
   */
  const stickyRef = useRef(true);
  /**
   * 직전 스크롤 위치. **사람이 올린 것과 브라우저가 옮긴 것을 가르는 데만** 쓴다 —
   * 근거는 `onListScroll` 의 주석.
   */
  const lastScrollTopRef = useRef(0);
  /**
   * 직전 스크롤 이벤트 때의 **내용 높이.** 사람의 손과 브라우저의 잘라내기를 가르는 데 쓴다 —
   * 근거는 `onListScroll` 의 주석.
   */
  const lastScrollHeightRef = useRef(0);
  /**
   * 과거 한 페이지를 **받는 중인가.** 스크롤 이벤트는 손짓 한 번에 수십 번 오므로, 이 문이
   * 없으면 맨 위에 닿는 순간 같은 페이지를 여러 번 요청한다.
   */
  const loadingOlderRef = useRef(false);
  /**
   * 과거 받기의 **세대**. 채널을 옮기면 하나 올린다 — 떠난 채널의 받기가 늦게 끝나도 그 `finally` 가
   * 새 채널의 받는 중 표시·자리표시를 걷지 않게 한다(#1463 security s1).
   */
  const olderGenRef = useRef(0);
  /**
   * 과거를 받는 동안 맨 위의 자리표시(스켈레톤)를 세울지(designer 안, 스레드 1a06bdce). 받는 것이
   * `OLDER_SKELETON_DELAY_MS` 안에 끝나면 아예 세우지 않고, 한번 섰으면 `OLDER_SKELETON_MIN_MS` 는
   * 둔다 — 잠깐 번쩍이고 사라지는 것이 기다림보다 더 거슬린다.
   *
   * 과거가 붙을 때 보던 자리를 붙잡는 일은 여기가 아니라 줄 창(`MessageRows`, `lib/holdTopRow.ts`)이
   * 한다. 예전에는 여기서 **요청할 때** 잰 `scrollHeight`·`scrollTop` 으로 되돌렸는데, 기다리는 동안
   * 굴린 만큼 도로 끌려갔고(−222px) 창의 첫 측정 보정과 같은 줄을 두 번 셌다(−2.1k px).
   */
  const [olderSkeleton, setOlderSkeleton] = useState(false);
  const skeletonTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const skeletonShownAtRef = useRef(0);
  /**
   * 줄들을 담은 상자. **스크롤 상자와 따로 두는 이유**는 높이 변화를 지켜볼 대상이 필요해서다 —
   * 스크롤 상자는 창이라 높이가 안 변하고(`ResizeObserver` 가 아무 말도 하지 않는다), 자라는
   * 것은 그 **안의 내용**이다. 바닥 표식과 `Load older` 버튼은 이 상자 밖에 둔다: 붙잡을
   * 후보는 대화 줄이지 그 둘이 아니다.
   */
  const contentRef = useRef<HTMLDivElement>(null);
  /**
   * 지금 붙잡고 있는 줄(`lib/scrollAnchor.ts` 의 근거). 바닥에 붙어 있을 때는 null 이다 —
   * 그때 옳은 것은 "읽던 자리"가 아니라 "가장 최신"이다.
   */
  const anchorRef = useRef<{ id: string; anchor: ScrollAnchor } | null>(null);
  /**
   * 정착 창이 **끝나는 시각**(`Date.now()` 기준 ms). 0 이면 창은 닫혀 있다 —
   * 사람이 손을 댔거나, 아직 채널을 열지 않았다는 뜻이다.
   */
  const settleUntilRef = useRef(0);
  /** 도는 프레임의 손잡이. null 이면 정착 루프가 돌고 있지 않다. */
  const settleFrameRef = useRef<number | null>(null);
  /** "아래로 내려가기" 버튼을 세울지. 목록이 늘었지만 사람이 위를 보고 있을 때만 참이다. */
  const [jumpVisible, setJumpVisible] = useState(false);
  /** 위를 읽는 동안 끝에 붙은 남의 새 글 수 — 알약에 단다(스레드 알약과 같은 부품, 2026-10-29). */
  const [newCount, setNewCount] = useState(0);
  // 파일 색인(#232)은 채널 안에서 열고 닫는 패널이다 — 새 최상위 화면이 아니다. 그래서
  // 열림 상태도 채널 화면이 들고 있고, 채널이 바뀌면 `key` 로 패널이 다시 만들어진다.
  /**
   * 고정 목록은 **접힌 채로 시작한다**(#218). 핀은 "필요할 때 찾아가는 자리"이지 늘 읽는
   * 것이 아니고, 펼친 채로 두면 핀이 몇 개만 쌓여도 대화가 화면 아래로 밀린다.
   * 채널을 옮기면 다시 접힌다 — 이 상태는 지금 보는 채널에 대한 것이라 들고 다닐 뜻이 없다.
   */
  const [pinsOpen, setPinsOpen] = useState(false);
  /**
   * 문서 패널(#188)도 채널을 옮기면 닫는다 — 열린 채로 두면 방금 떠난 채널의 문서가 잠깐
   * 남아 어느 채널의 전제인지 오해할 여지가 생긴다(파일 패널과 같은 이유다).
   */
  /**
   * 채널 칸이 **무엇을 보여 주는가** — 대화·문서·파일은 채널 머리의 탭이다(UX ①, H1).
   *
   * 문서와 파일이 오른쪽 곁창(`w-80 shrink-0`)이던 때에는 스레드 패널이 넓게 선 창에서
   * 채널 열이 하한(`MIN_CHANNEL_WIDTH`)까지 줄고, 그 안에서 곁창이 320px 을 먼저 가져가
   * 작성창이 20px 로 무너졌다(placeholder 가 세로로 쪼개지고 "편집" 이 작성창에 겹쳤다).
   * 탭이면 셋이 **같은 폭을 나눠 쓰지 않는다** — 고른 것 하나가 채널 칸 전체를 쓴다.
   *
   * 채널을 옮기면 대화로 돌아온다 — 열린 채로 두면 방금 떠난 채널의 문서·파일이 잠깐
   * 남아 어느 채널의 것인지 오해할 여지가 생긴다.
   */
  const [view, setView] = useState<'messages' | 'doc' | 'files'>('messages');
  useEffect(() => { setPinsOpen(false); setView('messages'); }, [activeChannelId]);

  const channel = channels.find((c) => c.id === activeChannelId);
  const dm = dms.find((d) => d.id === activeChannelId);
  const title = channel
    ? `# ${channel.name}`
    : dm
      ? dm.memberIds.filter((id) => id !== me?.id).map((id) => shownHandle(accounts[id], t)).join(', ')
      : null;
  const dmName = dm ? title || t('sidebar.dm.justMe') : undefined;
  // DM은 채널이 아니다 — '#'을 붙이면 존재하지 않는 채널 이름을 가리키게 된다.
  const composerTarget = channel ? `#${channel.name}` : (title ?? '');

  /**
   * #368: 이 채널에서 **부른** 에이전트의 러너가 기동에 실패했으면 그 사유를 여기, 부른
   * 자리에 그린다. 사유 문구는 러너 실행기가 상태에 실어 준 `state.message` 를 그대로
   * 지나보낸다 — 화면이 문구를 새로 쓰면 설정 화면의 것과 갈라져 한쪽만 고치는 사고가
   * 난다(`runnerLauncher.ts` 가 유일한 출처다).
   *
   * **'불렀다'의 판정은 채널 설정이 아니라 실제 본문이다.** 자동 멘션 설정
   * (`channelAutoMentions`, #173)만 보면 이슈가 적은 재현 — 일반 채널에서 사람이 손으로
   * `@forge` 를 치는 경우 — 가 통째로 빠진다. 그 설정은 "이 채널이 누구를 자동으로 부르나"
   * 이지 "방금 누가 불렸나"가 아니다. 자동 멘션은 작성창이 보낼 때 본문 앞에 멘션을 실제로
   * 붙이므로(`Composer.tsx::autoActive` → `withStickyMentions`), 본문만 보면 손으로 친 것과
   * 자동으로 붙은 것이 **둘 다** 잡힌다.
   *
   * id 토큰(`<@uuid>`)과 평문 `@handle` 을 모두 보는 이유: 정규화는 보내는 쪽에 계정 지도가
   * 있을 때만 일어나고(`normalizeMentions` 는 지도가 비면 본문을 그대로 돌려준다), 없으면
   * 평문이 그대로 저장된다. 한쪽만 보면 그 경로에서 조용히 안 뜬다.
   *
   * DM 은 멘션이 없어도 부른 것으로 친다 — 상대가 그 에이전트뿐이라 보낸 글은 전부 그
   * 에이전트에게 간 것이다.
   */
  const runnerFailureInChannel = useMemo(() => {
    if (!activeChannelId) return null;
    const agentIdByHandle = new Map<string, string>();
    for (const a of Object.values(accounts)) {
      if (a.kind === 'agent') agentIdByHandle.set(a.handle.toLowerCase(), a.id);
    }
    const called = new Set<string>();
    if (dm) {
      for (const memberId of dm.memberIds) {
        if (accounts[memberId]?.kind === 'agent') called.add(memberId);
      }
    }
    for (const m of channelMessages ?? []) {
      for (const id of mentionedIds(m.body)) {
        if (accounts[id]?.kind === 'agent') called.add(id);
      }
      for (const handle of mentionedHandles(m.body)) {
        const id = agentIdByHandle.get(handle);
        if (id) called.add(id);
      }
    }
    for (const agentId of called) {
      const state = runnerStates[agentId];
      // 정상인 러너의 상태를 늘 띄우면 그것은 안내가 아니라 소음이고, 소음이 되면 진짜
      // 실패도 같이 안 읽힌다. 그래서 **사람이 할 일이 있는 상태**만 여기 선다.
      //
      // `needs_harness` 가 `#476` 이 더한 것이다. 앞 판본은 `failed` 하나만 봤는데,
      // 하네스가 없어 물러난 러너는 `needs_harness` 라서 **이 띠가 서지 않았다** —
      // 사람은 멘션을 보내고 답을 기다리다 포기했고, 사유는 사이드바 점의 `title` 에만
      // 있었다. `#368` 이 고쳤다던 실패 방식("보내고 기다리다 포기했다")이 새 상태에서
      // 그대로 되살아나 있었던 것이다.
      //
      // **새 사용자의 기본 상태가 이것**이라 더 중요하다(`claude`·`codex` 는 사용자가
      // 직접 설치한다, 2026-09-06 방침). 처음 멘션한 사람이 가장 먼저 만나는 상태가
      // 화면에서 가장 조용했다.
      //
      // `needs_reissue` 는 **넣지 않는다.** 그쪽은 설정 화면에 재발급 버튼이 서고,
      // 그 버튼 없이 여기서 사유만 읽어도 사람이 할 수 있는 일이 없다 — 그리고 그것은
      // `#473` 이전부터 이 띠에 없었으므로 이 이슈가 바꿀 자리가 아니다.
      // `needs_login` 도 같은 이유로 든다(2026-09-07): 하네스 로그인이 풀린 러너는
      // 78 로 물러나는데, 이 띠가 안 서면 `#476` 이 고친 실패 방식이 그대로 되살아난다 —
      // 사람은 멘션을 보내고 답을 기다리다 포기하고, 사유는 사이드바 점의 `title` 에만 남는다.
      // 실측이 그것이었다: "(답변에 실패했습니다 — 운영자 확인이 필요합니다)" 두 줄뿐이었다.
      if (state?.status === 'failed' || state?.status === 'needs_harness' || state?.status === 'needs_login') {
        return { agentId, state };
      }
    }
    return null;
  }, [activeChannelId, dm, accounts, channelMessages, runnerStates]);

  const roots = useMemo(
    () => (activeChannelId ? (channelMessages ?? []).filter((m) => m.threadRootId === null || m.alsoInChannel) : []),
    [channelMessages, activeChannelId],
  );

  /**
   * 연속된 진행(progress)을 한 줄로 접는다(#144, 규칙 02). 판정은 `lib/progressGroup` 의
   * 순수 함수가 하고, 스레드 패널도 **같은 함수**를 쓴다 — 두 곳에 두면 조용히 갈라진다.
   */
  // 접힘 판정이 읽는 것은 "에이전트인가"뿐이다 — 이름 쪽 지도를 쓴다. `accounts` 를 딸림값으로
  // 두면 누구의 상태·아바타가 바뀔 때마다 자리 배열이 새로 생겨 보이는 줄이 전부 다시 그려진다.
  const accountNames = useActiveStore(selectAccountNames);
  const slots = useMemo(() => {
    // **순서가 중요하다**: 진행을 먼저 접고, 그 위에 에이전트끼리의 주고받기를 접는다.
    // 반대로 하면 진행 묶음이 주고받기 안으로 삼켜져 두 규칙이 한 줄에 뭉친다.
    const isAgent = (id: string): boolean => accountNames[id]?.kind === 'agent';
    return groupAgentExchanges(groupProgress(roots), isAgent);
  }, [roots, accountNames]);

  /**
   * 뒤채움이 오기 전 최상위 줄이 화면을 못 채우면 **줄을 그리지 않는다**(#1226 designer n1).
   * 목록은 바닥 정렬이 아니라서 짧은 내용은 창 위쪽에 선다 — 답글·progress 가 많은 채널은 첫 50행의
   * 최상위가 몇 줄뿐이라, 그 몇 줄이 위에 섰다가 뒤채움이 오면 바닥으로 미끄러진다. 사람이 읽기
   * 시작한 줄이 자리를 옮기므로 첫 페이지 대기와 똑같이 비워 두고, 400ms 를 넘기면 한 줄만 말한다.
   * 최상위가 넉넉한 보통 채널은 50행으로 바로 그린다 — 나눠 받는 이득은 그대로다.
   */
  const holdForBackfill = backfilling && roots.length < BACKFILL_HOLD_ROOTS;
  const waitingFirstWindow = firstPageLoading || holdForBackfill;
  const [slowFirstPage, setSlowFirstPage] = useState(false);
  useEffect(() => {
    setSlowFirstPage(false);
    if (!waitingFirstWindow) return;
    const id = setTimeout(() => setSlowFirstPage(true), 400);
    return () => clearTimeout(id);
  }, [waitingFirstWindow, activeChannelId]);

  /**
   * 구분선을 그릴 메시지. **채널을 열 때 얼려 둔 위치**(`dividerSeq`)를 쓴다 — 라이브 읽음
   * 상태를 쓰면 열자마자 읽음 처리가 돌아 선이 즉시 사라진다. 내가 쓴 메시지는 기준에서
   * 빼는데, 자기 발화 위에 "안 읽음"이 뜨면 무의미하기 때문이다.
   */
  const dividerBeforeId = useMemo(() => {
    if (!activeChannelId) return null;
    const frozen = channelDividerSeq ?? 0;
    return roots.find((m) => m.seq > frozen && m.authorId !== me?.id)?.id ?? null;
  }, [roots, channelDividerSeq, activeChannelId, me?.id]);

  /**
   * **`block: 'nearest'` 는 필수다.** 인자를 안 주면 `block: 'start'` 이고, 그것은 이 요소가
   * 맨 위에 오도록 **문서를 포함한 모든 스크롤 조상**을 민다 — 문서가 어떤 이유로든
   * 스크롤 가능해진 순간(실측: `Identity` 의 `sr-only` 가 컨테이닝 블록을 벗어났을 때)
   * 이 한 줄이 앱 껍데기 전체를 창 위로 끌어올린다. `nearest` 는 필요한 만큼만 움직여
   * 바깥 상자를 끌지 않고, 바닥 표식을 보이게 하는 이 자리의 목적은 그대로 이룬다.
   * 회귀선은 `test/shellScroll.test.tsx`.
   */
  const scrollToBottom = () => {
    atBottomRef.current = true;
    stickyRef.current = true;
    setJumpVisible(false);
    setNewCount(0);
    bottomRef.current?.scrollIntoView?.({ block: 'nearest' });
    noteScrollWrite(listRef.current, 'scrollToBottom');
    // 방금 **우리가** 옮긴 자리를 직전 위치로 적어 둔다. 이 두 줄이 없으면 다음 스크롤을
    // 재는 기준이 0 으로 남아, 사람이 위로 올린 것을 "내용이 자랐다"로 오해한다 —
    // 그러면 읽던 자리를 빼앗는다.
    const el = listRef.current;
    if (el) { lastScrollTopRef.current = el.scrollTop; lastScrollHeightRef.current = el.scrollHeight; }
  };

  /** 붙잡을 후보 줄들. DOM 순서가 곧 세로 순서라 이분 탐색이 그대로 듣는다. */
  const anchorRows = (): HTMLElement[] => {
    const box = contentRef.current;
    return box ? Array.from(box.querySelectorAll<HTMLElement>('[data-anchor-id]')) : [];
  };

  /**
   * 지금 시야 맨 위의 줄을 **적어 둔다.** 자라기 전에 적어야 뜻이 있으므로 스크롤이 움직일
   * 때마다 갱신한다 — 커밋 시점에 적으면 이미 자란 뒤라 되돌릴 기준이 없다.
   */
  const captureAnchor = () => {
    const el = listRef.current;
    const rows = anchorRows();
    if (!el || !rows.length) { anchorRef.current = null; return; }
    const anchor = pickAnchor(rows.map((r) => ({ top: r.offsetTop })), el.scrollTop);
    if (!anchor) { anchorRef.current = null; return; }
    // 노드가 아니라 **메시지 id** 로 든다 — 줄은 창(`MessageRows`)이 마운트했다 뗐다 하므로, 노드를 들면
    // 창 밖으로 나갔다 돌아온 같은 줄을 남으로 본다.
    const id = rows.find((r) => r.offsetTop === anchor.top)?.dataset.anchorId ?? null;
    anchorRef.current = id ? { id, anchor } : null;
  };

  /**
   * 붙잡아 둔 줄이 **같은 자리에 오도록** 되돌린다(`lib/scrollAnchor.ts` 의 근거).
   *
   * 바닥에 붙어 있으면 아무것도 하지 않는다 — 그 규율은 이 보정보다 위에 있고, 둘 다 손을
   * 대면 새 줄이 올 때마다 바닥과 읽던 자리가 한 프레임씩 다툰다.
   */
  /**
   * **상자 폭이 바뀌는 중인가**(스레드를 여닫음·구분선·창 크기). 폭이 바뀌면 화면 밖 줄까지 높이가 모두 달라진다. 그때는
   * 줄이 움직인 만큼 더하는 보정으로는 모자라, 다시 재기가 멎을 때까지 읽던 줄을 **원래 자리에 박아 둔다**(`restoreAnchor`).
   */
  const widthRef = useRef(0);
  /** 놓아 줄 때까지 남은 프레임. 0 이면 박아 두지 않는다. */
  const reflowFramesRef = useRef(0);
  const reflowLoopRef = useRef(false);
  const rowTopRef = useRef<((id: string) => number | null) | null>(null);
  const reflowing = (): boolean => {
    const el = listRef.current;
    const width = el?.clientWidth ?? 0;
    if (el && width > 0 && width !== widthRef.current) {
      if (widthRef.current > 0 && !stickyRef.current && anchorRef.current) {
        reflowFramesRef.current = REFLOW_QUIET_FRAMES;
        // 이 목록이 선 창의 프레임을 센다 — 새 창이면 메인 창의 프레임은 멈춰 있을 수 있다.
        const view = viewOf(el.ownerDocument);
        const tick = () => {
          reflowLoopRef.current = reflowFramesRef.current > 0 && el.isConnected;
          if (!reflowLoopRef.current) return;
          reflowFramesRef.current -= 1;
          restoreAnchor();
          view.requestAnimationFrame(tick);
        };
        if (!reflowLoopRef.current) { reflowLoopRef.current = true; view.requestAnimationFrame(tick); }
      }
      widthRef.current = width;
    }
    return reflowFramesRef.current > 0;
  };
  /** 줄 하나를 재기 직전 — 아직 재고 있으면 놓아 줄 때를 미룬다. */
  const onMeasureRow = (): boolean => {
    const held = reflowing();
    if (held) reflowFramesRef.current = REFLOW_QUIET_FRAMES;
    return held;
  };

  const restoreAnchor = () => {
    const el = listRef.current;
    const held = anchorRef.current;
    if (!el || !held || stickyRef.current) return;
    // 여는 중에는 붙잡지 않는다 — 그 1.2초의 주인은 "가장 최신"이고, 여기서 손을 대면
    // 들어오다 잡힌 어중간한 자리에 **사람이 아무것도 안 했는데** 못이 박힌다.
    if (Date.now() < settleUntilRef.current) return;
    // 지금 마운트된 줄 가운데서 찾는다. 없으면(삭제·창 밖) 건드리지 않는다 — 사라진 줄을 기준으로 삼으면
    // `offsetTop` 이 0 이라 맨 위로 튄다. 기준은 그대로 두어, 창이 그 줄을 다시 그리면 다시 듣는다.
    const node = anchorRows().find((r) => r.dataset.anchorId === held.id);
    const pinning = reflowing();
    // 폭이 바뀌는 중에는 창이 엉뚱한 자리를 그려 그 줄을 잠깐 내릴 수 있다 — 창이 아는 위치로 되찾아 온다.
    const top = node ? node.offsetTop : pinning ? rowTopRef.current?.(held.id) ?? null : null;
    if (top === null) return;
    // **그 줄이 움직인 만큼만** 옮긴다. 줄이 그대로면 쓰지 않는다 — 마지막 scroll 이벤트 뒤에
    // 바뀐 `scrollTop` 은 관성 스크롤(사람의 손)이고, 절대값으로 되쓰면 그것을 되감아 멈춘다(S2).
    // 폭이 바뀌는 중에는 스크롤 위치를 믿을 수 없다(높이가 줄면 브라우저가 잘라 낸다) — 적어 둔 화면 자리로 되돌린다.
    const pinned = pinning ? anchoredScrollTop(held.anchor, top) : null;
    const next = pinned === null ? anchorShiftedScrollTop(held.anchor, top, el.scrollTop)
      : needsAnchorFix(el.scrollTop, pinned) ? pinned : null;
    if (next === null) {
      if (pinned !== null) held.anchor = { top, offset: held.anchor.offset };
      return;
    }
    el.scrollTop = next;
    noteScrollWrite(el, 'restoreAnchor');
    // 방금 **우리가** 옮긴 자리다 — 적어 두지 않으면 다음 스크롤을 "사람이 올렸다"로 읽는다.
    lastScrollTopRef.current = el.scrollTop;
    held.anchor = { top, offset: held.anchor.offset };
  };

  /**
   * 정착 창을 **닫는다.** 사람이 손을 댄 순간이 곧 이 창의 끝이다 — 여기서부터는 화면을
   * 건드리지 않고, 기존 판정(`atBottomRef`·`stickyRef`)만 남는다.
   */
  const endSettle = () => { settleUntilRef.current = 0; reflowFramesRef.current = 0; };

  /**
   * 강조 점프(`MessageRows`)가 목록을 옮기기 **직전**에 부른다. 바닥 추종을 끄고 정착 창을
   * 닫는다 — 안 끄면 정착 루프·바닥 관찰자가 방금 옮긴 자리를 바닥으로 되끌어 간다. 사람이
   * 스스로 위로 올린 것과 같은 상태가 되므로 "아래로 내려가기" 버튼도 선다.
   */
  /**
   * **이 커밋에서 강조 점프가 일어났는가**(2026-10-01, Saved 클릭 이동이 중간에 멈춤).
   *
   * `openMessage` 는 around 창을 합치는 것과 강조를 거는 것을 같은 동기 구간에서 하므로 React 가
   * 둘을 **한 커밋**으로 묶는다. 그 커밋에서는 자식(`MessageRows`)의 점프 효과가 먼저 돌아
   * `onJump` 를 부르고, 이어서 이 화면의 `[roots.length]` 효과가 돈다. 그 효과의 "내가 쓴 것은
   * 따라 내려간다" 예외가 마지막 뿌리 메시지의 작성자만 보므로, 마지막 최상위 글이 내 것인
   * 채널에서는 방금 옮긴 자리를 바닥으로 되끌어 갔다(에이전트 답은 스레드에 달려 그런 채널이
   * 흔하다). 줄 수가 는 까닭이 내가 보낸 글이 아니라 **점프가 불러온 창**이면 따라가지 않는다.
   *
   * 지우는 곳은 `[roots.length]` 효과 뒤의 딸림값 없는 효과다 — 남겨 두면 다음에 내가 보낸
   * 글까지 안 따라간다.
   */
  const jumpedThisCommitRef = useRef(false);

  const onJump = () => {
    jumpedThisCommitRef.current = true;
    endSettle();
    // 붙잡아 둔 줄은 **떠날 자리**다. 두면 옮긴 직후 높이 관찰자가 그 줄로 되돌려 놓는다.
    anchorRef.current = null;
    reflowFramesRef.current = 0;
    atBottomRef.current = false;
    stickyRef.current = false;
    setJumpVisible(true);
  };

  /**
   * 정착 창을 **연다**(또는 이미 열려 있으면 끝 시각을 미룬다).
   *
   * 루프가 하나만 돌게 손잡이를 둔다 — 채널을 열면 layout 효과와 줄 수 효과가 같은 커밋에서
   * 둘 다 이것을 부르므로, 확인 없이 걸면 프레임마다 두 번 도는 루프가 생긴다.
   *
   * `stickyRef` 가 거짓이면(사람이 위로 올렸다) 붙이지 않는다. 판정을 `atBottomRef` 로 하지
   * 않는 이유는 그 ref 의 주석에 있다 — 내용이 자라 바닥이 멀어진 것은 사람이 한 일이 아니고,
   * 이 창이 있는 이유가 정확히 그 경우다.
   */
  const startSettle = () => {
    settleUntilRef.current = Date.now() + OPEN_SETTLE_MS;
    if (settleFrameRef.current !== null) return;
    // 프레임이 없는 환경(테스트·서버 렌더)에서는 이 보정만 빠진다 — `scrollIntoView?.()` 와
    // `IntersectionObserver` 의 `typeof` 확인과 같은 태도다.
    if (typeof requestAnimationFrame === 'undefined') return;
    const tick = () => {
      settleFrameRef.current = null;
      const el = listRef.current;
      if (!el || Date.now() >= settleUntilRef.current) return;
      // 이미 바닥이면 아무것도 하지 않는다 — 붙일 것이 있을 때만 손을 댄다.
      if (stickyRef.current && distanceFromBottom(el) > 0) scrollToBottom();
      settleFrameRef.current = requestAnimationFrame(tick);
    };
    settleFrameRef.current = requestAnimationFrame(tick);
  };

  // 떠날 때 도는 프레임을 거둔다. 안 거두면 컴포넌트가 사라진 뒤에도 최대 한 창 동안
  // 콜백이 살아 남는다(테스트에서는 그것이 다음 테스트의 화면을 건드린다).
  useEffect(() => () => {
    if (settleFrameRef.current !== null && typeof cancelAnimationFrame !== 'undefined') {
      cancelAnimationFrame(settleFrameRef.current);
    }
    settleFrameRef.current = null;
  }, []);

  /**
   * 목록이 한 줄 늘었을 때 **따라 내려갈지 버튼을 세울지** 가르는 자리다(2026-09-09).
   *
   * 예전에는 조건이 없었다 — 늘면 무조건 바닥으로 갔다. 그래서 위쪽을 읽는 중에 남이 한 줄
   * 쓰거나, "Remove from channel" 처럼 시스템 메시지를 낳는 조작을 하기만 해도 화면이
   * 바닥으로 끌려가 읽던 자리를 잃었다. 지금은 바닥에 붙어 있을 때만 따라 내려간다.
   *
   * **내가 쓴 것은 예외로 따라간다.** 위쪽을 보다가 뭔가 보내면 그 사람의 관심은 방금
   * 보낸 것에 있다 — 거기서 버튼을 세우면 자기 발화를 보려고 한 번 더 눌러야 한다.
   *
   * 딸림값이 `roots.length` 뿐인 것은 예전과 같다(내용이 바뀌어도 스크롤을 건드릴 일은
   * 없다). 바닥 여부와 마지막 작성자는 이 렌더의 값을 클로저로 읽으므로 딸림값이 아니다.
   */
  /**
   * **직전 커밋의 마지막 뿌리.** "내가 쓴 것은 따라간다"는 **끝에 새로 붙은** 내 글에만 든다 — 줄 수는
   * 과거 페이지(`loadOlder`)·점프 창·스레드 뿌리처럼 **위에** 붙어도 늘고, 그때 마지막 뿌리는 그대로
   * 내 것이다. 그것까지 따라가면 위를 읽던 자리와 방금 점프한 자리가 바닥으로 끌려간다(2026-10-06,
   * 링크 이동이 되끌림 — #task 처럼 마지막 최상위 글이 내 것인 채널에서 매번). 아래 효과보다 뒤에
   * 적어야(같은 커밋에서 아래가 먼저 읽는다) 비교 대상이 직전 커밋의 값이다.
   */
  const lastRootIdRef = useRef<string | null>(null);
  useEffect(() => {
    const last = roots[roots.length - 1];
    // 「내 글」= **이 기기의 작성칸에서 보낸** 글(`lib/ownSends.ts`). 자동화·다른 기기가 내 이름으로 끝에 붙인
    // 글은 남의 글과 같이 — 위를 읽던 사람을 끌어내리지 않는다(2026-10-06, #1191 후속).
    const appendedMine = appendedFromHere(last, lastRootIdRef.current, me?.id, activeChannelId ?? '', useActiveStore.getState());
    if (jumpedThisCommitRef.current) setJumpVisible(true);
    else if (atBottomRef.current || appendedMine) {
      scrollToBottom();
      // 첫 페이지가 정착 창보다 늦게 올 수 있다(느린 서버·찬 채널). 도착한 줄과 **함께**
      // 자라는 그림·링크 카드가 같은 보정을 필요로 하므로 창을 다시 연다.
      startSettle();
    }
    // 목록이 늘었는데 사람이 위를 보고 있다 — 화면은 그대로 두고 내려갈 길만 준다.
    else setJumpVisible(true);
    // 위를 보는 동안 끝에 붙은 남의 글은 알약에 센다. 앞에 붙은 옛 페이지(과거 불러오기)는 새 글이 아니다.
    if (!jumpedThisCommitRef.current && !atBottomRef.current && !appendedMine) {
      const at = roots.findIndex((m) => m.id === lastRootIdRef.current);
      // 진행·깨움 줄은 글로 세지 않는다 — 스레드 알약과 같은 기준(designer f1).
      const added = at >= 0
        ? roots.slice(at + 1).filter((m) => m.authorId !== me?.id && m.kind !== 'progress' && m.kind !== 'wake').length
        : 0;
      if (added > 0) setNewCount((c) => c + added);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [roots.length]);
  useEffect(() => { lastRootIdRef.current = roots[roots.length - 1]?.id ?? null; });
  // 점프 표식은 **그 커밋 한 번**만 산다 — 위 효과보다 뒤에 선언해야 같은 커밋에서 위가 먼저 읽는다.
  useEffect(() => { jumpedThisCommitRef.current = false; });

  /**
   * 채널을 옮기면 **바닥에서 시작한다.** 이 두 줄이 없으면 위를 보다 채널을 옮겼을 때
   * `atBottomRef` 가 거짓으로 남아, 새 채널의 최신 대화가 아닌 어중간한 자리에 서고
   * 버튼도 그대로 남는다(스크롤 상자는 채널이 바뀌어도 같은 DOM 이라 `scrollTop` 이
   * 0 으로 돌아가지도 않는다).
   *
   * `useLayoutEffect` 인 이유(2026-09-09): 그리기 **전에** 내려간다. `useEffect` 는 화면이
   * 한 번 나온 뒤에 도므로, 이전 채널의 `scrollTop` 이 남은 어중간한 자리가 한 프레임
   * 보였다가 튄다 — 채널을 자주 옮기는 사람에게는 그 깜빡임이 곧 "가운데로 들어왔다"다.
   */
  useLayoutEffect(() => {
    // 대기 중인 앵커는 **떠난 채널의 자리**다 — 들고 가면 새 채널에서 엉뚱한 곳을 잡는다.
    reflowFramesRef.current = 0;
    anchorRef.current = null;
    // 떠난 채널의 받기와 자리표시는 들고 가지 않는다 — 세대를 올려 그 받기의 끝맺음이 여기를 건드리지 못하게 한다.
    olderGenRef.current += 1;
    loadingOlderRef.current = false;
    clearOlderSkeleton();
    scrollToBottom();
    // 여는 순간부터 짧게 바닥에 붙여 둔다 — 근거는 `OPEN_SETTLE_MS` 의 주석.
    startSettle();
  }, [activeChannelId]);

  /**
   * **늦게 자라는 내용까지 따라간다**(사용자 보고 2026-09-09: "채널에 들어오면 항상 어중간한
   * 가운데 시점으로 들어와서 항상 밑으로 내려가야 한다").
   *
   * 위의 두 효과는 목록이 **몇 줄인지** 바뀔 때만 돈다. 그런데 줄 수는 그대로인 채 높이가
   * 자라는 길이 여럿 있다 — 첨부 그림은 URL 을 받아온 **뒤에** `<img>` 가 생기고
   * (`Attachments.tsx`), 링크 미리보기 카드도 fetch 가 끝난 뒤에 붙고(`LinkPreview.tsx`),
   * 글꼴이 늦게 오면 모든 줄이 함께 자란다. 바닥으로 내려간 다음 그런 것들이 몇백 px 자라면
   * **스크롤 이벤트는 일어나지 않는다**(내용이 자란 것이지 사람이 움직인 것이 아니다) —
   * 화면은 그 자리에 남고, 아래로 자란 만큼이 그대로 "내려가야 하는 거리"가 된다. 그림과
   * 링크가 많은 채널일수록 그 거리가 길어 정말로 가운데쯤에 서게 된다.
   *
   * 그래서 **바닥 표식이 화면에서 벗어나는 순간**을 신호로 삼는다. 여기서 알고 싶은 것은
   * 내용의 높이가 아니라 "바닥이 아직 보이는가" 이고, 그 질문은 표식 하나로 정확히 답이
   * 된다(`ResizeObserver` 로 높이를 재려면 목록을 감싸는 상자를 하나 더 넣어야 한다).
   * `root` 를 스크롤 상자로 주는 것이 핵심이다 — 기준은 창이 아니라 이 상자다.
   *
   * **`stickyRef` 가 참일 때만 움직인다.** 사람이 위를 보고 있으면 표식은 당연히 안 보이고,
   * 그때 따라 내려가면 `jumpToBottom.test.tsx` 가 지키는 규율(읽던 자리를 빼앗지 않는다)을
   * 정면으로 깬다. 판정을 `atBottomRef` 가 아니라 `stickyRef` 로 하는 이유는 그 ref 의
   * 주석에 있다 — 내용이 자라서 바닥이 멀어진 것은 사람이 한 일이 아니다.
   *
   * **딸림값이 `[activeChannelId]` 인 것이 이 보정을 살리는 자리다**(사용자 보고
   * 2026-09-09: "채널간 이동할 때는 기존처럼 애매한 위치에서 열린다"). `[]` 로 두면
   * 관찰자가 영원히 안 붙는다: 앱을 켜면 `activeChannelId` 가 null 이고
   * (`appStore.ts`, 기동은 채널을 열지 않는다) 그 첫 커밋에서 이 컴포넌트는 아래 이른
   * 반환(`Pick a channel to start`)을 타므로 스크롤 상자도 바닥 표식도 아직 없다 →
   * `listRef.current === null` 로 여기서 `return` 하고, 딸림값이 비었으니 **다시 돌지
   * 않는다.** 상자가 생기는 시점이 정확히 채널이 활성이 되는 때이므로 그것을 딸림값으로
   * 삼는다(채널을 옮길 때 같은 요소에 다시 매다는 것은 값이 싸고 해가 없다).
   */
  useEffect(() => {
    const root = listRef.current;
    const marker = bottomRef.current;
    // jsdom 에는 `IntersectionObserver` 가 없다. 없으면 이 보정만 빠지는 것이고 줄 수로
    // 도는 위의 효과는 그대로 돈다 — `scrollIntoView?.()` 의 옵셔널과 같은 태도다.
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
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeChannelId]);

  /**
   * **위로 올리면 과거가 이어진다**(사용자 보고 2026-09-10: "이전 메시지들 다 어디갔어").
   *
   * 그전까지 최신 창 밖으로 나간 대화에 닿는 길은 목록 맨 위의 버튼 하나뿐이었다. 버튼은
   * 남겨 둔다(스크롤이 아예 없는 짧은 채널에서는 스크롤 이벤트가 영원히 안 오므로 그때는
   * 버튼만이 길이다). 다만 사람이 이미 "위로 올린다"는 손짓으로 같은 뜻을 말했으면 그
   * 손짓을 신호로 받는다 — 버튼을 찾아 누르게 하는 것은 한 단계 더 요구하는 것이다.
   *
   * `hasMore` 가 거짓이면 요청하지 않는다(컨트롤러도 같은 문을 한 번 더 잠근다).
   */
  const maybeLoadOlder = (el: HTMLElement) => {
    if (!shouldPrefetchOlder(el)) return;
    loadOlderPage();
  };

  /**
   * 과거 한 페이지를 받는다 — 스크롤로 오든 `Load older` 버튼으로 오든 **이 한 길**이다(#1463 designer d2).
   * 버튼이 컨트롤러를 바로 부르면 받는 중 문·자리표시를 건너뛰어, 짧은 채널에서 누르면 아무 표시가 없고
   * 연달아 누를 수 있었다.
   */
  const loadOlderPage = () => {
    if (!activeChannelId || !channelHasMore || loadingOlderRef.current) return;
    loadingOlderRef.current = true;
    const channelId = activeChannelId;
    const gen = olderGenRef.current;
    skeletonTimerRef.current = setTimeout(() => {
      skeletonTimerRef.current = null;
      skeletonShownAtRef.current = Date.now();
      setOlderSkeleton(true);
    }, OLDER_SKELETON_DELAY_MS);
    void getController().loadOlder(channelId).finally(() => {
      // 그사이 채널을 옮겼으면 이 받기는 떠난 채널의 것이다 — 지금 채널의 상태에 손대지 않는다.
      if (gen !== olderGenRef.current) return;
      loadingOlderRef.current = false;
      hideOlderSkeleton();
    });
  };

  /** 자리표시를 지금 걷는다(채널을 옮겼다·화면이 사라진다). */
  const clearOlderSkeleton = () => {
    if (skeletonTimerRef.current !== null) clearTimeout(skeletonTimerRef.current);
    skeletonTimerRef.current = null;
    setOlderSkeleton(false);
  };

  /** 받기가 끝났다. 아직 안 섰으면 세우지 않고, 섰으면 최소 시간을 채운 뒤 걷는다. */
  const hideOlderSkeleton = () => {
    if (skeletonTimerRef.current !== null) {
      clearTimeout(skeletonTimerRef.current);
      skeletonTimerRef.current = null;
      return;
    }
    const left = skeletonShownAtRef.current + OLDER_SKELETON_MIN_MS - Date.now();
    if (left <= 0) { setOlderSkeleton(false); return; }
    skeletonTimerRef.current = setTimeout(() => {
      skeletonTimerRef.current = null;
      setOlderSkeleton(false);
    }, left);
  };
  useEffect(() => () => { if (skeletonTimerRef.current !== null) clearTimeout(skeletonTimerRef.current); }, []);

  /**
   * **커밋마다 읽던 자리를 되돌린다.** 딸림값이 없는 것이 요점이다 — 목록의 줄 수가 그대로인
   * 채로 높이만 바뀌는 길이 많고(답글 요약 줄이 서는 것이 그 중 가장 흔하다), 그때 도는
   * 딸림값은 없기 때문이다.
   *
   * `useLayoutEffect` 여야 한다: 그리기 **전에** 되돌려야 튀는 한 프레임이 안 보인다.
   */
  useLayoutEffect(() => { restoreAnchor(); });

  /**
   * **React 를 거치지 않는 성장까지 잡는다.** 첨부 그림은 URL 을 받아온 뒤에 `<img>` 가
   * 붙고(`Attachments.tsx`), 링크 카드도 fetch 가 끝난 뒤에 붙는데, 그 상태는 자식 컴포넌트
   * 안에 있으므로 **이 컴포넌트는 다시 그려지지 않는다** — 위의 커밋 보정이 돌 일이 없다.
   * 그래서 줄 상자의 높이를 직접 지켜본다.
   *
   * 딸림값이 `[activeChannelId]` 인 이유는 바닥 표식 관찰자와 같다 — 채널이 활성이 되는
   * 때가 곧 상자가 생기는 때다(`[]` 로 두면 영원히 안 붙는다).
   */
  useEffect(() => {
    const box = contentRef.current;
    // jsdom 에는 `ResizeObserver` 가 없다. 없으면 이 보정만 빠진다 — 커밋으로 도는 위의
    // 효과는 그대로 돈다(`IntersectionObserver` 의 `typeof` 확인과 같은 태도다).
    if (!box || typeof ResizeObserver === 'undefined') return;
    // 바닥에 붙어 있으면 **그리기 전에** 바닥으로 되붙인다. 창이 바닥 근처 줄을 재면서 위쪽
    // 어림 높이가 실제 높이로 바뀌는 일이 채널을 열 때마다 생긴다 — 바닥 표식 관찰자만 기다리면
    // 한 프레임 밀린 화면이 보인다.
    const ro = new ResizeObserver(() => {
      const el = listRef.current;
      if (stickyRef.current && el && distanceFromBottom(el) > 0) scrollToBottom();
      else restoreAnchor();
    });
    ro.observe(box);
    // 스크롤 상자 자체도 본다(#1427) — 입력창이 글을 따라 자라면 이 상자가 그만큼 **줄어들고**, 바닥에 붙어 있던
    // 마지막 줄이 입력창 뒤로 밀려난다. 내용은 그대로라 위의 관찰만으로는 모른다. 바닥 표식 관찰자도 결국
    // 잡지만 한 프레임 늦어 마지막 줄이 깜빡인다.
    if (listRef.current) ro.observe(listRef.current);
    return () => ro.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeChannelId]);

  /**
   * 스크롤 위치를 ref 에 담는 이유: 이 값은 **그리는 데 쓰이지 않는다.** 상태로 두면
   * 스크롤 한 번에 채널 화면이 프레임마다 다시 그려진다(목록이 수백 줄인 자리다).
   * 화면에 나오는 것은 버튼의 유무뿐이고, 그것만 상태로 둔다.
   */
  /** 굴리는 중 앱이 쓴 위치와 화면이 엇갈린 채 멈추지 않게 한다(`lib/scrollResync.ts` 의 근거). */
  useEffect(() => {
    const el = listRef.current;
    return el ? watchScrollResync(el, 'channel') : undefined;
  }, [activeChannelId]);

  const onListScroll = () => {
    const el = listRef.current;
    if (!el) return;
    // 맞추기가 민 1px 은 사람의 스크롤이 아니다 — 읽으면 바닥 추종이 꺼진다.
    if (isResyncing(el)) return;
    // 폭이 바뀌는 중의 스크롤은 우리와 브라우저가 낸 것이다 — 여기서 새로 적으면 밀린 자리를 읽던 자리로 삼는다.
    if (reflowing()) {
      lastScrollTopRef.current = el.scrollTop;
      lastScrollHeightRef.current = el.scrollHeight;
      return;
    }
    // **바닥 판정보다 먼저 본다.** 스크롤이 없는 짧은 상자에서는 위와 아래가 같은 자리라,
    // 바닥 분기의 이른 반환 뒤에 두면 그 채널에서는 영원히 돌지 않는다.
    maybeLoadOlder(el);
    // **자라기 전에** 적어 둔다 — 스크롤이 멎은 지금이 마지막 기회다(`restoreAnchor` 의 근거).
    captureAnchor();
    const prevTop = lastScrollTopRef.current;
    const prevHeight = lastScrollHeightRef.current;
    lastScrollTopRef.current = el.scrollTop;
    lastScrollHeightRef.current = el.scrollHeight;
    const near = isNearBottom(el);
    atBottomRef.current = near;
    // 사람이 손으로 바닥까지 내려왔으면 버튼은 할 일이 없다. 다시 붙는다.
    if (near) {
      stickyRef.current = true;
      setJumpVisible(false);
      setNewCount(0);
      return;
    }
    /**
     * **내용의 높이가 방금 바뀌었으면 이 이벤트는 사람이 낸 것이 아니다**(사용자 보고
     * 2026-09-22, #852 뒤에도 남은 증상: "채널에 들어간 다음에 위쪽으로 스크롤이 쭉 올라간다").
     *
     * 채널에 들어가는 1초는 높이가 가장 많이 흔들리는 구간이다 — 스크롤 상자는 채널이 바뀌어도
     * **같은 DOM** 이라 떠난 채널의 `scrollTop` 을 그대로 들고 있고, 새 채널의 첫 페이지가
     * 아직 없으면 브라우저가 그 값을 내용 높이에 맞춰 **잘라낸다.** 잘린 값은 `scrollTop` 이
     * 줄어든 것으로 보이므로 아래 판정이 "사람이 위로 올렸다"로 읽었고, 그 한 번에
     * **바닥 추종(`stickyRef`)이 꺼졌다.** 그러면 뒤이어 도착하는 대화가 전부 아래로 쌓이는
     * 동안 화면은 들어오다 잡힌 자리에 남고, 사람 눈에는 대화가 위로 쭉 올라가 버린다.
     *
     * 그래서 **높이가 바뀐 이벤트는 읽지 않는다.** 사람의 손은 `wheel`·`touchmove` 로 오고
     * (그쪽이 정착 창을 닫는다), 스크롤 막대를 끄는 손은 높이를 바꾸지 않는다 — 가려낼 것이
     * 정확히 이 한 가지다.
     */
    if (el.scrollHeight !== prevHeight) return;

    /**
     * **정착 창은 여기서 닫는다.** 우리가 스스로 붙인 자리는 늘 바닥이므로, 높이가 그대로인데
     * "바닥이 아니다"를 알리는 스크롤 이벤트는 우리가 낸 것이 아니다 — 사람이 움직였다는
     * 뜻이다. 창을 시각만으로 닫으면 그 1.2초 동안 사람의 스크롤과 다투게 된다.
     */
    endSettle();

    /**
     * 바닥에서 떨어져 있다 — 그런데 **누가 떨어뜨렸는지**가 갈린다.
     *
     * 사람이 위로 올렸으면 `scrollTop` 이 **줄어든다.** 반면 내용이 자라서 멀어진 경우에는
     * 줄지 않는다: 아래로 자라면 그대로이고(그때는 스크롤 이벤트조차 안 뜬다), 화면 위쪽
     * 메시지에 그림이 붙으면 브라우저의 스크롤 앵커링이 보이던 자리를 붙잡느라 오히려
     * 밀어 준다. 후자를 "사람이 올렸다"로 읽으면 고정이 풀려 관찰자 보정이 죽는다 —
     * 그러면 그림·링크가 많은 채널에서 다시 가운데쯤에 서게 된다.
     */
    if (el.scrollTop < prevTop) stickyRef.current = false;
    /**
     * **내려갈 길은 늘 세워 둔다.** 예전에는 이 버튼이 `roots.length` 가 바뀔 때만 섰다 —
     * 그런데 에이전트의 답은 **스레드**에 달리므로 뿌리 줄 수는 그대로다(`roots` 필터).
     * 그래서 대화가 한참 이어져도 위를 보는 사람에게는 버튼이 한 번도 안 떴고, 내려갈 길은
     * 손으로 긁어 내리는 것뿐이었다(사용자 보고 2026-09-22).
     */
    if (!stickyRef.current) setJumpVisible(true);
  };


  if (!activeChannelId) {
    return <main className="flex flex-1 items-center justify-center text-fg-muted">{t('chat.pickChannel')}</main>;
  }

  const isArchived = channel?.archivedAt != null;
  const nothingLoaded = roots.length === 0 && !!channelHasMore && olderFailed && !olderSkeleton && !backfilling;
  const channelPins = channelPinsRaw ?? [];

  return (
    <GalleryScopeContext.Provider value={CHANNEL_GALLERY}>
    {/* `data-testid` 는 **자리를 재는 회귀선**의 손잡이다(`inboxPane.test.tsx`). 인박스가
       자리가 되면서 한 가로줄에 서는 형제가 셋(인박스·채널·스레드)이 되었고, "누가 누구의
       왼쪽인가"를 잴 방법이 필요해졌다 — 글자(`#general` 같은 제목)로 잡으면 채널 이름이
       바뀔 때마다 그 회귀선이 함께 흔들린다. */}
    <div data-testid="channel-pane" className="flex min-w-0 flex-1">
    <main className="flex min-w-0 flex-1 flex-col bg-surface-raised">
      <header className="@container flex items-center gap-2 border-b border-border px-4 py-2">
        {/* 채널 이름은 **이름줄단 15px** — 지금 무엇을 보고 있는지 말하는 자리이고,
            `MessageItem` 의 작성자 이름과 같은 단이다. 화면 제목단(17px)은 설정·로그인처럼
            화면 하나를 여는 자리에만 준다. 옆의 주제·꼬리표는 아랫단 11px 이다. */}
        {/* `shrink-0 whitespace-nowrap`: 좁은 열에서 "# task" 가 두 줄로 꺾이지 않는다 — 줄어야 하는 것은 옆의 주제다. */}
        {/* 채널이면 제목이 **채널 설정 시트를 여는 버튼**이다(UX ⑦b, designer: "# task ⌄"). DM 에는 시트가 없다. */}
        {channel ? (
          <button
            data-testid="channel-title"
            onClick={() => useActiveStore.getState().set({ channelSheetId: channel.id })}
            aria-label={t('channelSheet.open', { name: channel.name ?? '' })}
            className="shrink-0 whitespace-nowrap rounded-sm px-1 text-name font-semibold hover:bg-surface-sunken @max-[20rem]:min-w-0 @max-[20rem]:shrink @max-[20rem]:truncate"
          >
            {title} <span aria-hidden="true" className="text-meta text-fg-subtle">⌄</span>
          </button>
        ) : (
          <>
            {/* 이름은 바로 옆에 글자로 서 있다 — 아바타는 읽지 않는다. 상태는 적지 않는다(모르는 때가 있다). */}
            {dm && (
              <span aria-hidden="true" data-testid="dm-header-avatar" className="shrink-0">
                <DmAvatar peers={dm.memberIds.filter((id) => id !== me?.id)} accounts={accounts} me={me} />
              </span>
            )}
            {/* 「나」는 혼자 쓰는 메모일 때만이다 — 목록에 아직 없는 대화(`dm` 없음)는 상대를 모르니 비워 둔다.
                이름이 길면 이름이 준다: 옆의 [찾기]·⧉ 를 화면 밖으로 밀지 않는다. */}
            <span data-testid="dm-header-name" title={dmName} className="min-w-0 truncate text-name font-semibold">{dmName}</span>
          </>
        )}
        {channel?.topic && <span data-testid="channel-topic" className="truncate text-meta text-fg-subtle @max-[20rem]:hidden">{channel.topic}</span>}
        {channel?.repo && <span className="rounded-row bg-surface-sunken px-1.5 text-meta text-fg-muted">{channel.repo}</span>}
        {channel && <ExternalChannelNotice channelId={channel.id} />}
        {isArchived && <span className="rounded-row bg-surface-hover px-1.5 text-meta text-fg-muted">{t('channel.header.archived')}</span>}
        {/* 검색은 ⌘K 로도 열리지만 단축키만으로는 보이지 않는다(#258). 헤더 버튼은
            **지금 보는 대화로 좁힌 채** 열고, ⌘K 는 전역으로 남는다 — 두 진입점이 서로
            다른 뜻을 가지므로 title 에 그 차이를 적는다. DM 에도 같은 버튼이 나온다. */}
        <span className="ml-auto shrink-0">
          <ActionButton
            size="sm"
            icon={<SearchGlyph />}
            onClick={() => onOpenSearch?.(true)}
            aria-label={t('channel.header.searchLabel')}
            title={t('channel.header.searchTitle')}
          >
            {/* 칸이 가장 좁을 때는 돋보기만 남긴다 — 이름은 `aria-label` 이 말한다. */}
            <span className="@max-[20rem]:hidden">{t('channel.header.search')}</span>
          </ActionButton>
        </span>
        {/* ⧉ 채널을 새 창으로(판 3 C1, 채널 머리). 메인에만 있다 — 채널 창은 이미 창이다. 옮긴다(W1). */}
        {windowView.kind === 'main' && (
          <button
            data-testid="channel-pop-out"
            className="shrink-0 rounded-row px-2 text-fg-subtle hover:bg-surface-sunken"
            title={t('window.popOut')}
            aria-label={t('window.popOut')}
            onClick={() => { void popOutChannel(activeChannelId); }}
          >
            ⧉
          </button>
        )}
      </header>
      {/* 메시지·문서·파일 탭(UX ①) — **머리 아래 한 줄**이다(designer 사양). 머리 안에 두면
          주제·저장소 꼬리표와 한 줄을 다툰다. 문서는 채널에 붙는다(#188) — DM 에는 없다.
          `channel` 이 없을 때 문서 탭을 그리면 눌러도 아무 일이 없는 죽은 탭이 된다(아래
          덮개와 같은 조건이어야 한다). DM 에도 파일 탭이 있어 묶음은 선다. */}
      <div role="tablist" aria-label={t('channel.header.views')} className="flex shrink-0 items-center gap-1 border-b border-border px-3">
        {([
          ['messages', t('channel.header.messages')],
          ...(channel ? [['doc', t('channel.header.doc')] as const] : []),
          ['files', t('channel.header.files')],
        ] as const).map(([value, label]) => (
          <button
            key={value}
            role="tab"
            aria-selected={view === value}
            data-testid={`channel-view-${value}`}
            onClick={() => setView(value)}
            // 밑줄 탭: 고른 것만 강조색 밑줄. 칩 모양으로 두면 인박스 필터와 헷갈린다.
            className={`-mb-px border-b-2 px-2.5 py-2 text-sub ${view === value
              ? 'border-accent font-semibold text-fg'
              : 'border-transparent text-fg-muted hover:text-fg'}`}
          >
            {label}
          </button>
        ))}
      </div>
      {/* 헤더 아래 전부를 한 겹 싼다 — 문서·파일 탭은 이 상자를 **덮는다**(`absolute inset-0`).
          대화를 내리지(unmount) 않는 이유: 스크롤 자리·가상 목록의 측정·쓰던 초안이 그 안에
          산다. 내렸다가 다시 세우면 대화 탭으로 돌아올 때 바닥 고정이 처음부터 다시 돈다.
          덮인 동안은 `inert` 로 포커스·클릭이 밑으로 새지 않게 한다. */}
      <div className="relative flex min-h-0 flex-1 flex-col">
      <div className="flex min-h-0 flex-1 flex-col" inert={view !== 'messages'}>
      {/* 고정된 메시지(#218). 핀이 하나도 없으면 아무것도 그리지 않는다 — 늘 있는 빈 줄은
          "여기에 뭔가 있다"는 거짓 신호이고, 헤더 아래 세로 공간을 그냥 먹는다. */}
      {channelPins.length > 0 && (
        <div className="border-b border-border bg-surface">
          <button
            className="flex w-full items-center gap-1 px-4 py-1 text-left text-meta text-fg-muted"
            aria-expanded={pinsOpen}
            onClick={() => setPinsOpen((v) => !v)}
          >
            <span aria-hidden="true">{pinsOpen ? '▾' : '▸'}</span>
            <span>{t('chat.pinnedCount', { count: channelPins.length })}</span>
          </button>
          {pinsOpen && (
            <ul className="pb-1">
              {channelPins.map((p) => (
                <li key={p.messageId}>
                  {/* 누르면 그 메시지로 간다. `openMessage` 를 쓰는 이유: 답글이면 스레드
                      패널까지 열고 강조를 거는 일이 이미 거기 한 곳에 있다(#178). */}
                  <button
                    className="flex w-full gap-2 px-6 py-0.5 text-left text-body text-fg hover:bg-surface-sunken"
                    onClick={() => void windowView.openMessage(p.messageId).catch(() => {})}
                  >
                    <span className="shrink-0 font-semibold">{p.message.kind === 'system' ? t('message.system.author') : accounts[p.message.authorId]?.handle ?? '…'}</span>
                    {/* 본문은 한 줄만 미리 보여 준다 — 목록이 대화를 두 번 그리는 자리가 되면
                        접어 둔 이유가 사라진다. 첨부만 있는 메시지는 본문이 빈 문자열이라
                        그대로 두면 누를 곳이 handle 뿐인 줄이 된다.
                        `displayBody` 를 지나는 이유(#329): 시스템 메시지는 본문에 이름이 없고
                        자리표시자만 있어, 원본을 그대로 쓰면 이 줄에만 그 글자가 남는다. */}
                    <span className="truncate">{displayBody(p.message, accounts, groups, teams).trim().split('\n')[0] || '(attachment)'}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
      {/* 스크롤 상자를 한 겹 감싸는 이유는 **버튼을 그 위에 띄우기 위해서**다. 버튼을 상자
          안에 두면 목록과 함께 스크롤되어 정작 위를 볼 때 화면 밖에 있고, 상자 밖 형제로
          두면 대화 높이를 그만큼 깎는다(버튼은 잠깐만 서는 것이라 자리를 차지할 이유가
          없다). `min-h-0` 이 필요한 것은 flex 칸의 기본 최소 높이가 내용 높이라서다 —
          없으면 목록이 길어질 때 상자가 자라 `overflow-y-auto` 가 듣지 않는다. */}
      <div className="relative flex min-h-0 flex-1 flex-col">
      <div
        ref={listRef}
        onScroll={onListScroll}
        /* 휠·터치는 **의도 그 자체**다. 스크롤 이벤트로 사람의 뜻을 추론하는 것보다 정확하고,
           손을 대는 순간 정착 창이 닫히므로 여는 직후에 위로 올리는 사람과 다투지 않는다. */
        onWheel={endSettle}
        // 스크롤 막대를 잡았다 — 박아 두면 끄는 손과 다툰다.
        onPointerDown={() => { reflowFramesRef.current = 0; }}
        onTouchMove={endSettle}
        /* 회귀선(`jumpToBottom.test.tsx`)이 이 상자의 스크롤 수치를 가짜로 세워야 한다 —
           jsdom 은 레이아웃을 재지 않아 `scrollHeight` 가 늘 0 이다. 글자로는 잡을 수
           없는 상자다(안에 대화가 다 들어 있다). */
        data-testid="channel-scroll"
        className="flex-1 overflow-y-auto py-2"
      >
        {/* 뒤채움 중에는 숨긴다 — 곧 그 구간이 채워져 사라질 버튼이다(#1226 designer n2). */}
        {/* 한 줄도 못 받은 채 실패했으면 버튼 위 한 줄이 아니라 화면이 말한다(시안 11판). */}
        {nothingLoaded && (
          <ErrorState
            testId="channel-load-failed"
            title={t('channel.loadFailed')}
            detail={t('channel.loadFailedDetail')}
            action={<ActionButton size="sm" onClick={loadOlderPage}>{t('common.retry')}</ActionButton>}
          />
        )}
        {activeChannelId && channelHasMore && !backfilling && !nothingLoaded && (
          // 서버 히스토리 창(최신 N개) 밖으로 밀려난 대화로 돌아가는 유일한 경로다.
          <div data-testid="load-older-row" className={`px-4 py-2 text-center ${roots.length > 0 ? 'max-w-[960px]' : ''}`}>
            {/* 받는 중(자리표시가 선 동안)에는 **숨기지 않고** 비활성 + 「불러오는 중」으로 바꾼다(#1463 designer
                d1) — 숨기면 줄 상자의 시작 위치가 바뀌어 보던 줄이 튄다. 바뀌는 때를 자리표시와 같게 두는 것은
                짧은 받기에서 글자가 번쩍이지 않게 하려는 것이다. 연달아 누르기는 `loadOlderPage` 의 문이 막는다. */}
            {/* 받기가 실패했으면 그 사실을 말하고 같은 버튼을 「다시 시도」로 바꾼다 — 예전에는 실패를 삼켜
                최신 몇 줄만 보인 채 아무 표시가 없었다. 자리는 같은 버튼이라 줄 상자가 튀지 않는다. */}
            {olderFailed && !olderSkeleton && (
              <div className="mb-1 text-meta text-warning" role="status" data-testid="load-older-failed">
                {t('chat.loadOlderFailed')}
              </div>
            )}
            <button
              className="rounded-row border border-border px-2 py-1 text-meta text-fg-muted disabled:cursor-default disabled:opacity-60"
              disabled={olderSkeleton}
              data-testid="load-older"
              onClick={loadOlderPage}
            >
              {olderSkeleton ? t('chat.loadingOlder') : olderFailed ? t('common.retry') : t('chat.loadOlder')}
            </button>
          </div>
        )}
        {/*
          빈 상태는 **메시지가 없을 때만**이다. `hasMore` 가 참이면 과거가 서버에 더 있고 아직
          안 받아온 것뿐이라, 그때 "아직 메시지가 없다"를 그리면 거짓말이 된다(#234).
        */}
        {roots.length === 0 && !channelHasMore && !firstPageLoading && (
          <ChannelEmptyState channel={channel} isArchived={isArchived} />
        )}
        {(roots.length === 0 || holdForBackfill) && waitingFirstWindow && slowFirstPage && (
          <div role="status" data-testid="channel-loading" className="max-w-[960px] px-4 py-2">
            {/* 늦게 세우는 일(400ms)은 `slowFirstPage` 가 이미 한다 — `LoadingState` 를 쓰면 두 번 늦는다. */}
            <span className="sr-only">{t('channel.loadingMessages')}</span>
            {[0, 1, 2].map((i) => (
              <div key={i} aria-hidden="true" className="flex gap-3 py-2.5">
                <Skeleton className="size-8 shrink-0" />
                <div className="flex flex-1 flex-col gap-2 pt-1"><Skeleton className="h-3 w-1/4" /><Skeleton className="h-3 w-3/4" /></div>
              </div>
            ))}
          </div>
        )}
        {/* 줄들을 한 상자에 담는다 — 높이 변화를 지켜볼 대상이자, 붙잡을 후보의 범위다
            (`contentRef` 주석). */}
        {/* 글도 글쓰기 칸과 같은 960px 까지만. 상한은 글 목록에만 준다 — 빈 채널 안내는 창 가운데에 선다. 「이전 메시지」 단추는 글이 있으면 글과 같은 폭의 가운데, 없으면 창 가운데다. */}
        <div ref={contentRef} data-testid="channel-messages" className="max-w-[960px]" onCopy={copyWithChipHrefsInList}>
        {/* 줄은 창으로 좁혀 그린다(`MessageRows` 의 근거). 채널마다 새로 만드는 이유: 잰 높이·
            창 위치는 그 채널의 것이다 — 들고 가면 새 채널의 첫 계산이 남의 높이로 시작한다. */}
        <ElsewhereStatesContext.Provider value={elsewhere}>
        <MessageRows
          key={activeChannelId}
          slots={holdForBackfill ? NO_SLOTS : slots}
          scrollRef={listRef}
          dividerBeforeId={dividerBeforeId}
          locale={locale}
          hasMore={!!channelHasMore}
          skeleton={olderSkeleton ? OLDER_SKELETON_ROWS : 0}
          onJump={onJump}
              reflowing={onMeasureRow}
              rowTopRef={rowTopRef}
          onOpenProfile={onOpenProfile}
          onOpenSettings={onOpenSettings}
        />
        </ElsewhereStatesContext.Provider>
        </div>
        {/* 바닥 표식. **높이 1px 을 주는 이유**: 위의 관찰자가 이 요소로 "바닥이 보이는가"를
            판정한다 — 높이가 0 인 상자의 교차 판정은 브라우저마다 다르게 굴러 신호가 조용히
            죽을 수 있다. 1px 은 화면에서 보이지 않고 줄 간격도 바꾸지 않는다. */}
        <div ref={bottomRef} data-testid="channel-bottom" className="h-px" />
      </div>
      {/* 작성창 **조금 위**에 선다(사용자 요청 그대로). 오른쪽에 붙이는 것은 본문 글줄을
          가리지 않기 위해서다 — 대화는 왼쪽 정렬이다. */}
      {jumpVisible && (
        <JumpToLatestPill
          testId="channel-jump-to-bottom"
          label={t('channel.pane.jumpToBottom')}
          newLabel={(count) => t('channel.pane.jumpNew', { count })}
          ariaLabel={t('channel.pane.jumpAria')}
          ariaNewLabel={(count) => t('channel.pane.jumpAriaNew', { count })}
          count={newCount}
          onClick={scrollToBottom}
        />
      )}
      </div>
      <TypingLine />
      {/* #368: 부른 에이전트의 러너가 안 떴다는 사실은 **부른 자리 바로 위**에 둔다. 헤더에
          두면 답을 기다리며 보는 곳(작성창 위)에서 눈이 닿지 않는다 — 이슈가 적은 실패
          방식이 정확히 "보내고 기다리다 포기했다" 였다. `TypingLine`(누가 입력 중) 옆에
          서는 것도 같은 이유다: 둘 다 "지금 답이 오는 중인가"에 답하는 줄이다. */}
      {runnerFailureInChannel && (() => {
        // `#476`: 하네스 부재는 **고장이 아니라 설치가 아직 안 된 것**이다. `RunnerStatus.tsx`
        // 의 `TONE` 이 같은 판단을 이미 적어 뒀다("러너는 떴는데 사람이 한 단계를 해야
        // 한다"). 붉은 띠로 세우면 사람은 앱이 망가진 줄 알고 사유 줄을 안 읽는다 —
        // 그런데 **사람이 할 일은 정확히 그 줄에만 있다**(무엇을 어디서 설치하는가).
        // 하네스 부재와 로그인 만료는 **같은 톤**이다 — 둘 다 "고장이 아니라 사람이 한
        // 단계를 해야 한다"이고, 할 일은 정확히 사유 줄에만 있다. 이름을 `harness` 에서
        // 바꾸지 않는 이유: 이 변수가 재는 것은 하네스 여부가 아니라 **톤**이다.
        const needsStep = runnerFailureInChannel.state.status === 'needs_harness'
          || runnerFailureInChannel.state.status === 'needs_login';
        return (
          <div
            data-testid="channel-runner-failure"
            data-runner-status={runnerFailureInChannel.state.status}
            className={`border-t bg-surface-sunken px-4 py-1.5 ${needsStep ? 'border-warning-border' : 'border-danger-border'}`}
          >
            <span className={`text-meta font-medium ${needsStep ? 'text-warning' : 'text-danger'}`}>
              {t('channel.pane.runnerFailureLine', {
                handle: accounts[runnerFailureInChannel.agentId]?.handle
                  ?? t('channel.pane.runnerFailureAgent'),
              })}
            </span>
            {/* 사유·설치 안내는 **이 줄이 들고 있다**(`RunnerStatusLine` → `state.message`).
                띠가 자기 문구를 새로 쓰지 않는 것이 규율이다 — 쓰는 순간 실행기가 만든
                문구(설치 주소가 그 안에 있다)가 화면에서 사라진다. */}
            <RunnerStatusLine state={runnerFailureInChannel.state} />
          </div>
        );
      })()}
      <div className="border-t border-border p-3">
        {dm && <DmLoginNotice onOpenSettings={onOpenSettings} />}
        {isArchived ? (
          <div className="rounded-row bg-surface-sunken p-2 text-center text-fg-subtle">
            {t('channel.pane.archived')}
          </div>
        ) : (
          // 글쓰기 칸은 960px 까지만 — 넓은 창에서 한 줄이 끝없이 길어지지 않게 한다(스레드와 같은 상한).
          <div data-testid="channel-composer-column" className="w-full max-w-[960px]">
          <Composer
            scopeKey={activeChannelId}
            channelId={activeChannelId}
            // 같은 값을 두 번 넘긴다 — 뜻이 둘이라서다(Composer 의 prop 주석): 여기는
            // 채널에 직접 올리는 자리라 예약도 되고 자동 멘션도 그 채널의 것을 본다.
            autoMentionChannelId={activeChannelId}
            placeholder={dm && title === ''
              // 혼자 쓰는 메모는 상대 이름이 없다.
              ? t('channel.pane.composerPlaceholderMemo')
              : t(channel ? 'channel.pane.composerPlaceholder' : 'channel.pane.composerPlaceholderDm', { target: composerTarget })}
            // 채널을 **지금 렌더된 것으로 붙여 준다**(#223). 보냄 취소 창이 도는 동안
            // 채널을 옮겨도 이 클로저가 든 채널로 나간다 — 컨트롤러가 스토어를 다시 읽으면
            // 옮긴 채널로 새어 나간다.
            // 커뮤니티도 **지금 렌더된 것으로** 붙인다(PR #997). 글이 첨부를 기다리는 사이에
            // 커뮤니티를 옮기면 `getController()` 는 남의 서버를 가리킨다.
            onSend={(body, attachmentIds, agentModels) => (agentModels?.length
              ? getCommunityController(communityId).send(body, attachmentIds, activeChannelId, agentModels)
              : getCommunityController(communityId).send(body, attachmentIds, activeChannelId))}
          />
          </div>
        )}
      </div>
      </div>
      {/* `activeChannelId` 는 위에서 이미 이른 반환으로 걸러졌다 — 여기서 또 보면
          "널일 수도 있다" 는 거짓 신호가 남는다. */}
      {view === 'files' && (
        <div className="absolute inset-0 z-10 flex">
          <ChannelFiles key={activeChannelId} channelId={activeChannelId} />
        </div>
      )}
      {view === 'doc' && channel && (
        <div className="absolute inset-0 z-10 flex">
          <ChannelDocPanel
            key={activeChannelId}
            channelId={activeChannelId}
            // 채널 문서의 본문도 멘션을 담는다(#279) — 여기서 신호를 끊으면 같은 `@handle` 이
            // 대화에서는 눌리고 문서에서는 안 눌린다.
            onOpenProfile={onOpenProfile}
            onOpenSettings={onOpenSettings}
          />
        </div>
      )}
      </div>
    </main>
    </div>
    </GalleryScopeContext.Provider>
  );
}
