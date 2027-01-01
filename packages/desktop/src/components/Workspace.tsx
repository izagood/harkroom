import { useState, useEffect, useCallback } from 'react';
import { useActiveStore, useCommunityRegistry } from '../state/communities';
import { dumpEnterTrace, enterTraceSnapshot, isEnterTraceDumpShortcut } from '../lib/enterTrace';
import { copyText } from '../lib/clipboard';
import { getController } from '../state/controller';
import { sidebarStorage, MIN_CHANNEL_WIDTH } from '../lib/prefs';
import { coversSide, foldsChannel } from '../lib/channelFold';
import { useElementWidth } from '../lib/useElementWidth';
import { usePrefsStore } from '../state/prefsStore';
import { DEFAULT_ZOOM, stepZoom } from '../lib/zoom';
// `isMacOS`·`MAC_TRAFFIC_LIGHT_PL` 이 여기 있었다 — 좌상단은 이제 늘 레일이다(아래 주석).
import { TOP_BAR_BG, TOP_BAR_H, macTopBarMinHeight, macTrafficLightInset } from '../lib/platform';
import { Rail, RAIL_W_PX, type RailPanel } from './Rail';
import { Sidebar } from './Sidebar';
import { SidebarToggleIcon } from './SidebarToggleIcon';
import { ChannelPane } from './ChannelPane';
import { MyTurnPane } from './MyTurnPane';
import { ProposalsPane } from './ProposalsPane';
import { AgentTower } from './AgentTower';
import { SavedReader } from './SavedReader';
import { SavedListProvider } from '../state/savedList';
import { Notice } from './Notice';
import { SaveToast } from './SaveToast';
import { AttentionStack } from './AuthWarningCards';
import { ReloginPanel, type ReloginDone } from './ReloginPanel';
import { PROJECTION_SECTION, ProjectionBanner } from './ProjectionBanner';
import { PasswordResetNoticeBanner } from './PasswordReset';
import { FullDiskAccessHost } from './FullDiskAccessHost';
import { LoginItemHost } from './LoginItemHost';
import { ServerCompatBanner } from './ServerCompatBanner';
import { ConnectionBanner } from './ConnectionBanner';
import { OperatorStartupBanner } from './OperatorStartupBanner';
import { UpdateToast } from './UpdateToast';
import { ThreadPanel } from './ThreadPanel';
import { openWindow, popOutChannel } from '../lib/windowActions';
import { TerminalPanel } from './TerminalPanel';
import { ArtifactPanel } from './ArtifactPreview';
import { previewLayout, terminalInThread } from '../lib/previewLayout';
import { SearchPalette, type SearchScope } from './SearchPalette';
import { ChannelSettingsSheet } from './ChannelSettingsSheet';
import { Profile } from './Profile';
import { ChannelDirectory } from './ChannelDirectory';
import type { SectionId } from './settings/sections';
import { useT } from '../i18n/useT';
import { appChordYields } from '../lib/appChord';
import { noteRailPanel, takePlace } from '../lib/idleUpdate';
import { historyShortcut } from '../lib/historyShortcut';

const reloginNotWired: ReloginDone = async () => { throw new Error('relogin is not wired'); };

export function Workspace({ onLogout, onOpenSettings, onRelogin = reloginNotWired }: {
  onLogout: () => void;
  /**
   * 보고 있는 커뮤니티의 세션이 끝났을 때 그 자리 패널에서 다시 로그인했다(designer 시안 ④ B). App 은 늘 넘긴다.
   * 옵셔널인 것은 세션 없이 화면만 그리는 시험 때문이고, 빠지면 조용히 넘어가지 않고 패널에 오류로 보인다.
   */
  onRelogin?: ReloginDone;
  /** #279: `targetId` 는 "이 에이전트가 선택된 상태로" 라는 뜻이다. */
  onOpenSettings: (section?: SectionId, targetId?: string) => void;
}) {
  const t = useT();
  const activeEntry = useCommunityRegistry((r) => r.entries.find((e) => e.id === r.activeId));
  const threadRootId = useActiveStore((s) => s.threadRootId);
  /** 본문을 채널에게 돌려 달라는 요구. 올라갈 때마다 아래 `useEffect` 가 자리를 비운다. */
  const channelRevealSeq = useActiveStore((s) => s.channelRevealSeq);
  const terminalTarget = useActiveStore((s) => s.terminalTarget);
  // 미리보기가 열린 동안 내용 칸은 둘 — 누른 칸 + 미리보기(`lib/previewLayout.ts`, designer 수정 1).
  const previewFrom = useActiveStore((s) => (s.artifactPreview ? s.artifactPreviewFrom ?? 'channel' : null));
  const { hideThread, hideTerminal } = previewLayout(previewFrom);
  const history = useActiveStore((s) => s.history);
  const historyIndex = useActiveStore((s) => s.historyIndex);
  const [searchOpen, setSearchOpen] = useState(false);
  const [fdaDialogOpen, setFdaDialogOpen] = useState(false);
  const [searchInitialScope, setSearchInitialScope] = useState<SearchScope>('all');
  const [channelDirectoryOpen, setChannelDirectoryOpen] = useState(false);
  const [profileAccountId, setProfileAccountId] = useState<string | null>(null);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(() => sidebarStorage.loadCollapsed());
  /**
   * 레일이 고른 칸(정본 문서 `docs/desktop-rail.html` 1단계). **레일 안이 아니라 여기서
   * 든다** — 레일과 사이드바가 같은 값을 봐야 하고, 둘 중 하나가 가지면 다른 쪽이 그것을
   * 되받는 배선이 생긴다. 형제 둘의 공통 부모가 이 화면이다.
   *
   * **영속하지 않는다.** 다시 열었을 때 DM 칸에서 시작하면 "채널이 사라졌다"로 읽히고,
   * 홈은 즐겨찾기·채널이 모두 있는 칸이라 어디로 갈지 고르기에 가장 나은 출발점이다.
   * 기억해 둘 값이라는 근거가 실제로 생기면 `prefs` 에 넣는다(지금 넣으면 추측이다).
   */
  const [railPanel, setRailPanel] = useState<RailPanel>('home');
  /**
   * 「내 차례」(s219) 화면이 본문을 빌렸나. **관제탑과 같은 규칙**이다: 채널로 가는 이동이 나면
   * (`channelRevealSeq`) 내려놓는다 — 사이드바에서 채널을 눌렀는데 이 화면이 그대로 서 있으면
   * 클릭이 안 먹은 것으로 읽힌다. 영속하지 않는다(다시 열면 채널에서 시작).
   */
  const myTurnOpen = useActiveStore((s) => s.myTurnOpen);
  const proposalsOpen = useActiveStore((s) => s.proposalsOpen);
  const threadShown = !!threadRootId && !hideThread;
  const terminalShown = !!terminalTarget && !hideTerminal && !terminalInThread(terminalTarget, threadRootId);
  // 좁은 창에서 스레드를 열면 채널 칸을 접는다. 관제탑·저장·내 차례·변경 제안은 레일에서 **누른 것**이라 거꾸로 스레드를 덮는다.
  const [bodyRow, setBodyRow] = useState<HTMLElement | null>(null);
  const bodyWidth = useElementWidth(bodyRow);
  const bodyRowState = { rowWidth: bodyWidth, threadShown, terminalShown };
  const threadSolo = foldsChannel(bodyRowState);
  const paneOpen = railPanel === 'agents' || railPanel === 'saved' || myTurnOpen || proposalsOpen;
  const channelFolded = threadSolo && !paneOpen;
  const sideCovered = paneOpen && coversSide(bodyRowState);
  const setMyTurnOpen = useCallback((open: boolean) => useActiveStore.getState().set({ myTurnOpen: open }), []);

  /**
   * **누른 것은 반드시 보인다** — 본문 자리에 대한 그 규칙의 정본이다(2026-09-16).
   *
   * 관제탑을 열어 둔 채 사이드바에서 채널을 누르면 채널이 관제탑 **뒤로** 열렸다 — 화면에는
   * 아무 일도 일어나지 않아, 사람은 클릭이 먹지 않았다고 읽는다.
   *
   * 여기서 듣는 이유: 채널로 가는 길은 이 앱에 스무 곳이 넘고(사이드바·검색·링크·대기
   * 줄·뒤로/앞으로 …), 그 전부가 `controller.openChannel` 하나로 모인다. 그 자리에서 난
   * 신호 하나를 **본문을 쥐고 있는 이 화면**이 받는다(`channelRevealSeq` 주석).
   *
   * 답글로 가는 이동은 이 수를 올리지 않는다 — 스레드 패널은 오른쪽에 **형제로** 서므로
   * 본문을 바꿀 이유가 없다(#783 이 세운 기본 동작).
   *
   * 마운트에도 한 번 돈다. `set` 이 그때의 값과 같아(홈) 아무 일도 일어나지 않으므로
   * 첫 실행을 따로 건너뛰지 않는다 — 건너뛰는 장치(ref)가 하나 더 있는 편이 더 틀리기 쉽다.
   */
  const leavePane = useCallback(() => {
    setRailPanel((p) => (p === 'agents' || p === 'saved' ? 'home' : p));
    useActiveStore.getState().set({ myTurnOpen: false, proposalsOpen: false });
  }, []);
  useEffect(leavePane, [channelRevealSeq, leavePane]);

  // 쓰지 않을 때의 자동 업데이트(`lib/idleUpdate.ts`)가 다시 띄웠으면 보던 자리로 돌아간다. 위 effect 가 첫 실행에 본문을
  // 비우므로 그 **뒤에** 둔다.
  useEffect(() => { noteRailPanel(railPanel); }, [railPanel]);
  useEffect(() => {
    const place = takePlace();
    if (!place) return;
    setRailPanel(place.railPanel);
    if (place.myTurnOpen || place.proposalsOpen) {
      useActiveStore.getState().set({ myTurnOpen: place.myTurnOpen, proposalsOpen: place.proposalsOpen });
    }
    if (place.channelId && place.threadRootId) {
      void getController().openThread(place.threadRootId, { channelId: place.channelId }).catch(() => undefined);
    }
  }, []);

  /**
   * 같은 규칙의 옆 칸(스레드·터미널) 쪽. 넓은 창에서는 옆에 서므로 본문을 그대로 두지만, 이 화면이 옆 칸을 **덮고 있으면**
   * 새로 연 것이 안 보인다 — 그때만 비켜 준다. 터미널은 문이 여럿이고(카드·DM 줄·타워·자동 열기) 모두 새
   * `terminalTarget` 객체를 넣으므로, 이미 열린 자리를 다시 열어도 여기로 온다. 닫을 때(null)는 비킬 것이 없다.
   */
  const threadOpenSeq = useActiveStore((s) => s.threadOpenSeq);
  useEffect(() => {
    if (sideCovered) leavePane();
    // 덮인 채로 있는 것은 정상이다 — **열었을 때만** 본다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [threadOpenSeq]);
  useEffect(() => {
    if (terminalTarget && sideCovered) leavePane();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [terminalTarget]);

  // 덮인 옆 칸은 보고 있는 것이 아니다 — 컨트롤러가 관문 카드와 안 읽은 수를 그렇게 다룬다.
  useEffect(() => { useActiveStore.getState().set({ sideCovered }); }, [sideCovered, activeEntry?.id]);

  /**
   * 접힌 채널에 온 새 글은 안 읽은 수로 센다. 채널이 **다시 보일 때** 지운다 — 접힌 채 다른 화면이 덮으면
   * 채널은 여전히 안 보이므로 그대로 둔다.
   */
  useEffect(() => {
    const next = threadSolo ? true : paneOpen ? null : false;
    if (next !== null && useActiveStore.getState().channelFolded !== next) getController().setChannelFolded(next);
  }, [threadSolo, paneOpen, activeEntry?.id]);

  /**
   * 레일 칸 고르기. **북마크 칸은 접힌 사이드바를 편다** — 북마크가 오버레이였을 때는 접혀
   * 있어도 목록이 떴다. 칸으로 옮기면서 접힌 채 누르면 아무것도 안 보이는 클릭이 되므로
   * 그 동작만은 지킨다. 다른 칸은 예전처럼 접힘을 건드리지 않는다.
   */
  const handleRailPanel = useCallback((next: RailPanel) => {
    // 「내 차례」·「변경 제안」은 홈 칸 안에서 열려 칸만 바꾸면 그대로 남는다 — 홈을 누르면 네 화면 모두 내려놓는다.
    if (next === 'home') leavePane();
    setRailPanel(next);
    // 스레드에서 연 미리보기는 본문을 접는다(`hideMain`) — 두면 읽기 칸이 안 서고, 글을 골라도 아무 일도 안 일어난다.
    if (next === 'saved' && useActiveStore.getState().artifactPreview) getController().closeArtifactPreview();
    if (next === 'saved' && sidebarCollapsed) {
      setSidebarCollapsed(false);
      sidebarStorage.saveCollapsed(false);
    }
  }, [sidebarCollapsed, leavePane]);

  const canGoBack = historyIndex > 0;
  const canGoForward = historyIndex < history.length - 1;

  const handleToggleSidebar = useCallback(() => {
    setSidebarCollapsed((prev) => {
      const newValue = !prev;
      sidebarStorage.saveCollapsed(newValue);
      return newValue;
    });
  }, []);

  const handleOpenSearch = useCallback((scoped: boolean) => {
    setSearchInitialScope(scoped ? 'channel' : 'all');
    setSearchOpen(true);
  }, []);

  const handleGoBack = useCallback(async () => {
    await getController().goBack();
  }, []);

  const handleGoForward = useCallback(async () => {
    await getController().goForward();
  }, []);

  /**
   * 이름을 누르면 **프로필**이 열린다(identity 문서 · Task 14). 아무도 지목하지 않은 부름은
   * 디렉터리(검색 목록) 겹창을 열었는데, 그 겹창은 지웠다(소유자 결정 2026-11-23) — 사람·에이전트
   * 찾기는 사이드바 맨 위 찾기(`SidebarFind`)가 한다. 그래서 이 함수는 id 를 반드시 받는다.
   */
  const handleOpenProfile = useCallback((accountId: string) => {
    setProfileAccountId(accountId);
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent): void => {
      // ⌘⌥⇧E: 입력창 Enter 기록을 클립보드로(진단 — `lib/enterTrace`). 증상을 본 그 자리에서 한 번에 꺼낸다.
      if (isEnterTraceDumpShortcut(e)) {
        e.preventDefault();
        const n = enterTraceSnapshot().length;
        void copyText(dumpEnterTrace()).then((r) => {
          useActiveStore.getState().pushNotice(r === 'copied' ? t('composer.enterTrace.copied', { n }) : t('composer.enterTrace.failed'));
        });
        return;
      }
      /**
       * ⌘F 는 **입력 중에도** 먹는다. 브라우저·에디터에서 ⌘F 는 글을 쓰다가도 찾기를 여는
       * 키라, 여기서만 안 되면 사람은 키가 없는 줄 안다. 나머지 단축키는 아래 가드대로
       * 입력 요소에 포커스가 있으면 가로채지 않는다.
       *
       * ⌘K(전체)와 다른 물음이다: ⌘F 는 **지금 보고 있는 것 안에서** 찾는다 — 스레드
       * 패널이 열려 있으면 그 스레드, 없으면 활성 채널이다. ⌘K 의 두 번째 입구가 되면
       * 두 키를 나눠 둔 뜻이 없어진다.
       */
      if ((e.metaKey || e.ctrlKey) && e.key === 'f') {
        e.preventDefault();
        setSearchInitialScope(threadRootId ? 'thread' : 'channel');
        setSearchOpen(true);
        return;
      }

      /**
       * 확대/축소도 **입력 중에 먹는다** — ⌘F 와 같은 이유다. 글을 쓰다가 작아서 안 보이는
       * 것이 이 기능이 생긴 이유인데, 하필 그 자리(작성창)에서만 안 들으면 키가 없는 것과
       * 같다. 조합키라 타이핑과 부딪치지 않는다.
       *
       * **Tauri 의 `zoomHotkeysEnabled` 를 쓰지 않고 여기서 잡는다.** 그 폴리필은 20% 씩
       * 제멋대로 오가면서 프런트엔드에 값을 알려주지 않아, 설정 화면의 라디오는 100% 인데
       * 화면은 140% 인 상태를 만든다. 여기서 `prefs.zoom` 을 고치면 손잡이가 하나다 —
       * 설정 화면과 단축키가 같은 값을 읽고 쓴다(`lib/zoom.ts`).
       *
       * `=`·`+` 를 함께 받는 이유: macOS 에서 ⌘+ 는 Shift 를 함께 눌러야 `+` 가 되고,
       * 그냥 누르면 `=` 가 온다. 사람은 둘 다 "키우기"로 누른다.
       */
      // 그림 보기처럼 자기 배율을 가진 겹창이 이미 받은 키는 앱 배율로 다시 쓰지 않는다(#1099 designer 수정 1).
      if ((e.metaKey || e.ctrlKey) && e.defaultPrevented) return;
      if (e.metaKey || e.ctrlKey) {
        const zoomKey = e.key === '=' || e.key === '+' ? 1 : e.key === '-' || e.key === '_' ? -1 : 0;
        if (zoomKey !== 0) {
          e.preventDefault();
          const { zoom, setZoom } = usePrefsStore.getState();
          setZoom(stepZoom(zoom, zoomKey === 1 ? 1 : -1));
          return;
        }
        if (e.key === '0') {
          e.preventDefault();
          usePrefsStore.getState().setZoom(DEFAULT_ZOOM);
          return;
        }
      }

      /**
       * 뒤로·앞으로도 **입력 중에 먹는다** — 채널에 있는 동안 포커스는 대개 작성창에 있어서, 여기서 안 들으면 키가
       * 없는 것과 같다. 예외 둘: 터미널에서 Ctrl+[ 는 ESC 이므로 터미널이 갖고, 겹창이 열려 있으면 뒤의 버튼을
       * 누를 수 없는 것과 같게 아무것도 하지 않는다.
       */
      const historyKey = historyShortcut(e);
      if (historyKey) {
        if ((e.target as Partial<Element>).closest?.('.xterm') || document.querySelector('[aria-modal="true"]')) return;
        e.preventDefault();
        void (historyKey === 'back' ? handleGoBack() : handleGoForward());
        return;
      }

      /*
       * 아래 단축키도 **입력 중에 먹는다** — 예전에는 입력 요소에 포커스가 있으면 통째로 돌아가서, 작성창에 커서가
       * 있는 동안 ⌘⇧O·⌘K·⌘\ 가 죽어 있었다. 모두 ⌘/Ctrl 조합이라 타이핑과 부딪치지 않는다. 안쪽 처리기가 이미
       * 쓴 키(작성창의 ⌘K 링크)·조합 중·터미널·겹창 입력칸은 양보한다(`lib/appChord`).
       */
      if (!(e.metaKey || e.ctrlKey) || appChordYields(e)) return;

      /**
       * ⌘⇧O — **포커스가 있는 쪽**을 새 창으로 뗀다(판 3). 스레드 패널 안이면 그 스레드를, 아니면 채널을 옮긴다(W1:
       * 창이 열리면 메인의 그 자리는 비운다). ⌘K·⌘[·⌘]·⌘\\·⌘⇧M 과 겹치지 않는다.
       */
      if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === 'o') {
        const s = useActiveStore.getState();
        if (!s.activeChannelId) return;
        e.preventDefault();
        // 포커스가 스레드 패널 안이면 스레드를, 아니면 채널을 뗀다.
        const inThread = !!(document.activeElement as HTMLElement | null)?.closest?.('[data-testid="thread-pane"]');
        if (s.threadRootId && inThread) {
          const r = openWindow({ kind: 'thread', channelId: s.activeChannelId, rootId: s.threadRootId });
          if (r.kind === 'opened' || r.kind === 'focused') getController().closeThread();
        } else {
          void popOutChannel(s.activeChannelId);
        }
        return;
      }
      if ((e.metaKey || e.ctrlKey) && e.key === 'k') {
        e.preventDefault();
        setSearchInitialScope('all');
        setSearchOpen(true);
        return;
      }

      // 사이드바 토글: Cmd/Ctrl + \
      if ((e.metaKey || e.ctrlKey) && e.key === '\\') {
        e.preventDefault();
        handleToggleSidebar();
        return;
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [handleGoBack, handleGoForward, handleToggleSidebar, threadRootId]);

  /*
   * 신호등 여백은 **창의 좌상단에 실제로 있는 바**가 진다(#270). 그 자리가 이제 늘
   * 레일이다 — 사이드바를 접어도 레일은 남으므로 이 헤더가 좌상단이 되는 경우가 없어졌다.
   * 그래서 `headerNeedsTrafficLightRoom` 판정을 지웠다: 조건이 항상 거짓인 분기를 남겨
   * 두면 다음 사람이 그 분기가 살아 있다고 읽는다.
   */

  /*
   * **앱 기본 글자 크기는 여기 한 줄이 정한다** — 타이포 4단의 본문단 13px 이다.
   *
   * 14px(`text-sm`)이었다. 그 값은 4단(11 / 13 / 15 / 17) 중 아무것도 아니었고, 그래서
   * 화면 아래쪽 자리마다 `text-xs`·`text-sm` 으로 다시 덮어야 했다 — 덮는 쪽도 12·14px
   * 이라 어휘가 둘로 갈렸다. 이 한 줄을 13px 로 내리면 **본문 자리는 아무것도 안 적어도
   * 맞다**. 실제로 이 작업에서 아래쪽의 중복 선언 여러 곳이 그래서 사라졌다.
   *
   * **`text-body` 는 `@theme` 토큰이다**(`index.css`). 한동안 임의값(`text-[13px]`)이었고,
   * 그때의 이유는 척도 이름이 v4 기본값 12 / 14 / 16px 이라 4단 중 아무것도 가리킬 수
   * 없다는 것이었다. v4 기본 척도를 재정의하는 길(`text-sm` 을 13px 로)은 지금도 택하지
   * 않는다 — 그러면 `text-sm` 이 문서의 14px 과 다른 값이 되어 사람이 두 뜻을 계속
   * 구분해야 한다. 대신 4단에 **역할 이름**을 새로 줬다. 회귀선은 `test/typeScale.test.ts` 다.
   */
  // 보고 있는 커뮤니티의 세션이 끝났다 — 레일은 남기고 사이드바+본문 자리에 다시 로그인 패널을 세운다.
  // 레일이 남아야 다른 커뮤니티로 갈 길이 있다(2026-10-27: 전체 로그인 화면이 그 길을 지웠다).
  if (activeEntry?.signedOut) {
    return (
      <div className="flex h-full text-body">
        {/* 패널이 칸 내용을 덮고 있으니 어느 칸도 선택된 것으로 그리지 않는다(designer n5). */}
        <Rail
          panel={null}
          onPanelChange={handleRailPanel}
          onOpenSettings={onOpenSettings}
          onManageCommunities={() => onOpenSettings('communities')}
          onLogout={onLogout}
        />
        <ReloginPanel key={activeEntry.id} entry={activeEntry} onDone={onRelogin} />
      </div>
    );
  }
  return (
    /* 저장 화면은 사이드바의 목록과 본문의 읽기 칸이 **같은 목록**을 본다 — 둘의 공통 부모가 여기다. */
    <SavedListProvider active={railPanel === 'saved'}>
    <div data-testid="workspace" className="flex h-full text-body">
      {/*
        레일은 **사이드바 밖**이다(정본 문서 1단계): 사이드바 안에 넣으면 사이드바를 접는
        순간(폭 0) 레일까지 함께 사라져, 칸을 바꾸려면 먼저 사이드바를 펴야 한다. 커뮤니티
        전환기도 이 레일 맨 위 타일이라(`CommunitySwitcher`, 2026-09-30 레일 통합) 같은
        이유로 접기와 무관하게 남는다. 예전의 별도 `CommunityRail`(56px)은 없어졌다.

        문서가 스스로 적어 둔 손해가 여기서 갈린다 — *"좁은 창에서는 레일만 남기고 패널을
        접는 단계가 하나 더 필요하다."* 그 단계가 이미 있다: `⌘\` 로 사이드바를 접으면
        62px 레일만 남는다. 문서가 "필요하다"고 적은 것을 새로 만들지 않고 기존 접기에
        얹은 것이 이 배치의 값이다.
      */}
      <Rail
        panel={railPanel}
        onPanelChange={handleRailPanel}
        onOpenSettings={onOpenSettings}
        onManageCommunities={() => onOpenSettings('communities')}
        onLogout={onLogout}
      />
      {/*
        업데이트 팝업의 **앵커**다. 폭 0 이므로 칸을 차지하지 않지만, 흐름 안에 있으니
        왼쪽 끝이 곧 "레일 오른쪽 = 사이드바 칸의 시작"이다. 팝업은 이 안에서
        `absolute` 로 서서 레이아웃을 밀지 않는다.

        원래는 팝업 자신이 `fixed bottom-4 right-4` 였고, 그 자리가 컴포저의 `전송` 을
        덮었다. 왼쪽으로 옮기면서 `fixed left-[62px]` 로 레일 폭을 베낄 수도 있었지만,
        커뮤니티가 둘 이상이면 56px 레일이 하나 더 서던 때가 있었듯(`CommunityRail`, 지금은
        없다) 그런 숫자는 곧 틀린다. 폭을 아는 것은 레이아웃이니 자리도 레이아웃이 정하게 둔다.

        사이드바 **안**에 넣지 않는 이유는 `Rail` 이 사이드바 밖에 있는
        것과 같다: 사이드바를 접으면(폭 0) 팝업까지 사라져, 업데이트를 알리는 자리가
        접기 상태에 따라 없어진다.
      */}
      {/* 펼친 사이드바에서는 이 자리가 아니라 **사이드바 맨 아래 칸**이다(`footer`, UX ③ M5 —
          떠 있는 알약이 목록을 덮었다). 접었을 때만 여기 떠 있다(위 주석의 이유). */}
      {sidebarCollapsed && (
        <div className="relative w-0 shrink-0">
          <UpdateToast placement="floating" />
        </div>
      )}
      <Sidebar
        panel={railPanel}
        onOpenSearch={() => { setSearchInitialScope('all'); setSearchOpen(true); }}
        /* 에이전트 격자의 카드가 여는 곳. 신호는 `#279` 의 `onOpenSettings(section, targetId)`
           를 **재사용**한다 — 프로필의 `에이전트 설정` 버튼과 본문 멘션이 이미 그것으로 같은
           자리를 열고 있으므로, 새 신호를 만들면 같은 문에 손잡이가 셋이 된다. */
        onOpenAgentConfig={(agentId) => onOpenSettings('agents', agentId)}
        onOpenClaudeReauth={() => onOpenSettings('claude-accounts')}
        /* 설정을 볼 수 없는 사람이 카드를 눌렀을 때. 프로필을 여는 함수는 이미 하나다
           (`handleOpenProfile` — id 를 주면 프로필). */
        onOpenProfile={(accountId) => handleOpenProfile(accountId)}
        collapsed={sidebarCollapsed}
        onToggleCollapse={handleToggleSidebar}
        footer={<UpdateToast placement="footer" />}
      />
      <div className="flex flex-1 flex-col overflow-hidden">
        {/* 헤더: 뒤로/앞으로 버튼과 사이드바 펼치기 버튼(#270 에서 창 손잡이가 되었다).
            `data-tauri-drag-region` 은 **그 속성이 있는 요소 자체**를 눌렀을 때만 드래그를
            시작한다 — 자식 버튼을 누르면 이벤트 대상이 버튼이므로 창은 움직이지 않고 버튼이
            그대로 눌린다. 그래서 손잡이는 루트에만 두고 버튼·입력에는 붙이지 않는다.

            신호등 여백은 여기가 지지 않는다 — 창의 좌상단은 늘 레일이다(위 주석). */}
        <div
          data-testid="app-header"
          data-tauri-drag-region
          /*
            면 색은 `TOP_BAR_BG` 가 정한다(요청 4). 값은 이 판 전과 같은 `raised` 지만, 이제
            **여기서 정하지 않는다** — 레일의 띠·브랜드 바와 한 줄로 보이는 조각이라 한 곳에서
            같이 바뀌어야 한다. 여기 색을 손으로 적으면 다음에 한쪽만 고쳐지고, 그 어긋남이
            방금 사용자가 지적한 것이다.
          */
          className={`flex ${TOP_BAR_H} items-center gap-2 border-b border-border ${TOP_BAR_BG} pl-2 pr-2`}
          /*
            사이드바가 접히면 이 헤더가 레일 바로 오른쪽이다 — 펼치기 버튼이 신호등 쪽 첫 내용이
            되므로 브랜드 바와 같은 이유로 배율에 맞춰 여백을 지킨다. 펴져 있으면 사이드바가 그
            사이에 있어 여백을 늘리지 않는다(높이는 세 조각이 한 줄이라 늘 같이 맞춘다).
          */
          style={{ ...(sidebarCollapsed ? macTrafficLightInset(RAIL_W_PX, 'calc(var(--spacing) * 2)') : undefined), ...macTopBarMinHeight() }}
        >
          {sidebarCollapsed && (
            <button
              onClick={handleToggleSidebar}
              className="rounded-row px-2 py-1 hover:bg-surface-hover"
              aria-label={t('workspace.showSidebar')}
              title={t('workspace.showSidebar')}
            >
              <SidebarToggleIcon />
            </button>
          )}
          <button
            onClick={handleGoBack}
            disabled={!canGoBack}
            className={`rounded-row px-2 py-1 ${canGoBack ? 'hover:bg-surface-hover' : 'text-fg-muted cursor-not-allowed'}`}
            aria-label={t('workspace.back')}
            title={t('workspace.backTitle')}
          >
            ←
          </button>
          <button
            onClick={handleGoForward}
            disabled={!canGoForward}
            className={`rounded-row px-2 py-1 ${canGoForward ? 'hover:bg-surface-hover' : 'text-fg-muted cursor-not-allowed'}`}
            aria-label={t('workspace.forward')}
            title={t('workspace.forwardTitle')}
          >
            →
          </button>
        </div>
        {/*
          투영 고장은 **여기**서 말한다(#488 A3-a). 전에는 사이드바 `ACTIVE WORK` 안에
          있었는데, 그 칸은 "지금 무슨 일이 벌어지는가"를 말하는 자리라 **고장이 일처럼**
          보였고 고치는 문(설정 열기)도 그 좁은 칸에 들어가지 못했다.
        */}
        {/* 끊김 띠는 **맨 위**다(A3 시안 ①) — 끊긴 동안에는 아래 띠들이 말하는 상태도 최신이 아닐 수 있다. */}
        <ConnectionBanner />
        <ProjectionBanner onOpenSettings={onOpenSettings} />
        <OperatorStartupBanner onOpenSettings={onOpenSettings} />
        {/* 호환 하한보다 낮은 서버도 **고장**이라 같은 자리에서 말한다(#693 후속).
            투영 띠와 나란히 두는 이유: 둘 다 "지금 무언가 돌지 않는다"는 말이고, 자리를
            갈라 두면 사람이 화면의 두 곳을 봐야 한다. */}
        <ServerCompatBanner onOpenSettings={onOpenSettings} />
        {/* 내 계정에 재설정 코드가 발급됐다는 알림(R7) — 확인할 때까지 남는다. */}
        <PasswordResetNoticeBanner />
        {/* 전체 디스크 접근 — 첫 안내 창과, 켜졌는데 다시 시작해야 할 때만 서는 띠(`FullDiskAccessHost`). */}
        <FullDiskAccessHost onDialogChange={setFdaDialogOpen} />
        {/* 로그인할 때 자동으로 시작 — 첫 등록 뒤 한 번 묻는 띠와, 승인 대기·켜지 못함일 때만 서는 주의 띠(`LoginItemHost`). */}
        <LoginItemHost fdaDialogOpen={fdaDialogOpen} onOpenSettings={onOpenSettings} />
        <div ref={setBodyRow} className="relative flex flex-1 overflow-hidden">
          {/* 관문 카드·실패 토스트는 본문 위에 **겹쳐** 그린다(2026-10-09 A안). 전에는 헤더 아래
              흐름 안의 띠라 뜰 때마다 화면 전체가 한 줄 내려갔다. 채널 안이 아니라 여기인 이유는
              그대로다 — 채널을 못 연 실패를 보여 줄 자리가 채널 안에는 없다. */}
          <AttentionStack onOpenSettings={onOpenSettings} />
          <Notice />
          {/* 저장 성공은 아래쪽 토스트로 말한다 — Notice 는 실패 자리다(`SaveToast` 머리 주석). */}
          <SaveToast />
          {/* 멘션 이동(#279)의 배선은 **여기**다. 초판이 이 두 줄을 빼먹어 앱에서 모든
              멘션이 눌러도 아무 일이 없는 버튼이었다 — 단위 테스트는 props 를 손으로
              넘겨 그 사실을 볼 수 없었다. `test/mentionClick.test.tsx` 가 이 화면을
              통째로 띄워 지킨다. */}
          {/*
            **Agents 칸은 본문까지 바꾼다.** 다른 칸(홈·DM)은 사이드바만 갈아 끼우고 본문은
            보던 채널을 그대로 두는데, 이 칸은 다르다: 답하는 물음이 *"지금 우리 팀이 무슨
            일을 하고 있고 무엇을 멈출 수 있나"* 여서 상세와 위험한 동작이 본문 폭을
            필요로 한다(개편 컨셉의 셋째 열, `AgentTower` 주석). 300px 에 접어 넣었던 것이
            사람이 지적한 어긋남이다.

            `ThreadPanel`·`TerminalPanel` 은 **형제로 그대로** 남는다 — 관제탑에서 문을
            열면 그 오른쪽에 서므로, 목록에서 방금 누른 줄이 밀려나지 않는다.
          */}
          {paneOpen ? (
            /* 좁으면 옆 칸 **위에** 줄 전체 폭으로 선다. 옆 칸은 제자리에 남아 쓰던 답글과 읽던 자리가 그대로다. */
            <div data-testid="pane-slot" className={sideCovered ? 'absolute inset-0 flex' : 'flex min-w-0 flex-1'}>
          {railPanel === 'agents' ? (
            <AgentTower
              onOpenThread={(rootId) => {
                // 칸을 **되돌린 뒤** 연다. 관제탑이 본문을 쥔 채로 스레드를 열면 스레드
                // 패널만 서고 정작 그 대화가 있는 채널은 관제탑에 가린다. 이동은
                // `openMessage` 하나에 맡긴다(채널 전환·스레드 패널·실패 통지가 그 길이다).
                setRailPanel('home');
                void getController().openMessage(rootId);
              }}
            />
          ) : railPanel === 'saved' ? (
            <SavedReader
              onOpenThread={(messageId) => {
                // 관제탑과 같은 까닭으로 칸을 먼저 되돌린다 — 이 칸이 본문을 쥔 채면 채널이 가려진다.
                setRailPanel('home');
                void getController().openMessage(messageId, undefined, { thread: true });
              }}
              onOpenProfile={handleOpenProfile}
              onOpenSettings={onOpenSettings}
            />
          ) : myTurnOpen ? (
            <MyTurnPane
              onOpenThread={(messageId) => {
                // 화면을 **먼저 내려놓고** 연다 — 이 화면이 본문을 쥔 채로 스레드를 열면 그 대화가
                // 있는 채널이 가려진다(관제탑과 같은 이유). 이동은 `openMessage` 하나에 맡긴다.
                setMyTurnOpen(false);
                void getController().openMessage(messageId);
              }}
            />
          ) : (
            <ProposalsPane onOpenConnection={() => onOpenSettings(PROJECTION_SECTION)} />
          )}
            </div>
          ) : (
            /* 접어도 **내리지 않고** 줄 전체 폭으로 뒤에 둔다 — 쓰던 글과 읽던 자리가 그대로 남고, 스레드를 닫으면
               다시 줄을 바꿀 것이 없어 자리가 밀리지 않는다. `inert` 라 접힌 동안 포커스를 받지 않는다. */
            <div data-testid="channel-slot" inert={channelFolded} aria-hidden={channelFolded || undefined}
              className={channelFolded ? 'invisible absolute inset-0 flex' : 'flex min-w-0 flex-1'}>
              <ChannelPane
                onOpenSearch={handleOpenSearch}
                onOpenProfile={handleOpenProfile}
                onOpenSettings={onOpenSettings}
              />
            </div>
          )}
          {threadShown && (
            <ThreadPanel
              onOpenProfile={handleOpenProfile}
              onOpenSettings={onOpenSettings}
              reserveLeft={MIN_CHANNEL_WIDTH}
              solo={threadSolo}
              covered={sideCovered}
            />
          )}
          {/* #141: 터미널은 스레드 패널과 **같은 자리**를 쓰고 둘이 나란히 열린다.
              채널 레이아웃 안에 심지 않는다 — `#189`(앱 안 터미널 패널이 어디서 도는가)가
              열려 있어서, 지금 심으면 그 결정이 코드로 먼저 굳는다. */}
          {terminalShown && <TerminalPanel covered={sideCovered} />}
          {/* 채널 카드의 미리보기 패널(④) — 오른쪽 줄. 스레드 카드의 것은 스레드의 옆 칸이 그린다(`ThreadSide`). */}
          <ArtifactPanel place="channel" />
        </div>
      </div>
      {/* 커뮤니티가 바뀌면 새로 선다 — 앞 커뮤니티의 결과·스레드 id 를 새 서버에 들고 가지 않는다. */}
      <SearchPalette key={activeEntry?.id} open={searchOpen} onClose={() => setSearchOpen(false)} initialScope={searchInitialScope}
        onOpenChannelDirectory={() => setChannelDirectoryOpen(true)} />
      <ChannelSettingsSheet />
      {profileAccountId && (
        <Profile
          accountId={profileAccountId}
          onClose={() => setProfileAccountId(null)}
          onOpenSettings={onOpenSettings}
        />
      )}
      <ChannelDirectory open={channelDirectoryOpen} onClose={() => setChannelDirectoryOpen(false)} />
    </div>
    </SavedListProvider>
  );
}
