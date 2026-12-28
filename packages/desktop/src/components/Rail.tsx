import { useEffect, useState, type ReactElement, type ReactNode, type Ref } from 'react';
import { communityLabel, useActiveStore, useCommunityRegistry } from '../state/communities';
import { getController } from '../state/controller';
import { unreadMentionCount } from '../state/unread';
import { Identity, StatusMark } from './Identity';
import { Menu } from './Menu';
import { RailAgents } from './RailAgents';
import { LABEL_KEY, StatusPicker } from './StatusPicker';
import { CommunitySwitcher } from './CommunitySwitcher';
import { TOP_BAR_BG, TOP_BAR_H, macTopBarMinHeight } from '../lib/platform';
import { AgentsIcon, DmIcon, HomeIcon, SavedIcon } from './RailIcons';
import type { SectionId } from './settings/sections';
import { useT } from '../i18n/useT';
import { appChordYields } from '../lib/appChord';
import type { MessageKey, Translate } from '../i18n';

/**
 * 레일이 고른 칸. **북마크도 칸이다**(소유자, 2026-10-15) — 예전에는 오버레이를 열고 곧 원래
 * 칸으로 돌아왔는데, 줄을 누르면 오버레이가 닫혀 다음 것을 보려면 다시 열어야 했다. 이제
 * DM 칸처럼 사이드바에 목록(`SavedMessages`)이 서고 본문만 바뀐다.
 */
export type RailPanel = 'home' | 'dm' | 'agents' | 'saved';

/**
 * 레일 폭. **62px 에서 70px 로 넓혔다**(사용자 요청 1·3, 2026-09-08 — "제일 오른쪽 버튼이
 * 선과 딱 붙어 있다", "제일 왼쪽 레일에 양쪽 여백을 조금 주는 게 UI 적으로 좋아 보여").
 *
 * 실측(이 판 직전): 칸은 54px 이고 레일이 62px 이라 좌우 여백이 **4px** 이었다. 고른 칸의
 * 면이 레일을 거의 꽉 채워서, 기둥이 아니라 기둥에 붙은 띠처럼 보였다. 70 − 54 = 16 이라
 * 좌우가 **8px** 씩 된다.
 *
 * **여백을 칸에서 짜내지 않고 레일을 넓혔다.** 칸 폭 54px 은 라벨을 재어 고른 값이고
 * (`RailButton` 주석: 가장 긴 `Agents` 가 11px 에서 32.89px), 여백을 그 안에서 빼면 라벨이
 * 다시 위험해진다. 레일을 8px 내주는 쪽은 본문이 8px 좁아지는 것으로 끝난다.
 *
 * Tailwind 척도(`w-16`=64px, `w-20`=80px)에 70 이 없어 임의값을 쓴다 — 문서의 숫자를 척도로
 * 반올림해 버리면 문서가 계산해 둔 값과 화면의 값이 갈린다.
 *
 * 문서(`docs/desktop-rail.html`)는 62px 을 「치르는 값」으로 못박아 두었다. 그 숫자의 근거는
 * "본문이 그만큼 좁아진다"는 손해 계산이었고, 8px 을 더 내주는 판단은 화면을 보고 고르는
 * 것이라 사람의 몫이다 — 이 판이 그 요청을 받았다. 문서의 숫자를 함께 고치는 것은 이
 * 변경의 범위가 아니라 남긴다.
 */
const RAIL_W = 'w-[70px]';
/** `RAIL_W` 의 숫자. 레일 오른쪽에서 시작하는 바가 신호등 여백을 셀 때 쓴다(`macTrafficLightInset`). */
export const RAIL_W_PX = 70;

/**
 * 칸 하나의 정의. 배열 하나로 두는 이유는 **숫자 단축키가 레일 순서를 그대로 따라야**
 * 하기 때문이다(문서: "숫자 단축키가 순서를 그대로 따른다"). 순서를 두 곳(그리는 곳·
 * 단축키 매는 곳)에 적으면 한쪽만 고쳐 `⌘3` 이 두 번째 칸을 여는 날이 온다.
 */
interface RailCell {
  panel: RailPanel;
  /** 화면에 서는 이름의 사전 키. 11px 한 줄 — 문서: "아이콘에 글자를 붙인다". */
  label: MessageKey;
  /** 접근성 이름의 사전 키. 그림은 `aria-hidden` 이라 이름을 여기서 준다. */
  ariaLabel: MessageKey;
  /** 칸의 그림. 선 아이콘이고 색은 칸에서 물려받는다(`RailIcons.tsx`). */
  Icon: () => ReactElement;
  testId: string;
}

/**
 * 네 칸(문서 「레일 네 칸」).
 *
 * **첫 칸이 `채널` 이 아니라 `홈` 이다** — 문서가 그 이유를 길게 적었다: 그 자리에는
 * 채널이 아닌 것도 들어간다(Inbox·디렉터리, 앞으로 생길 것들). `채널` 로 못 박으면
 * 새로 생기는 것마다 갈 곳이 없어 "다시 아래로 매다는 짓"을 반복하게 되고, 지금
 * 사이드바가 정확히 그렇게 된 것이다.
 *
 * 그림은 문서가 그려 둔 것을 따른다 — DM 은 말풍선, 북마크는 책갈피, Inbox 트레이는
 * 홈이 받는다. 문서가 "홈과 에이전트는 아직 자리만 잡은 글리프"라고 적어 이모지를 대신
 * 세워 두었던 자리를, 이제 **선 아이콘**이 받는다(사용자 요청 2 · `RailIcons.tsx` 에
 * 이모지를 버린 이유가 있다).
 */
const RAIL_CELLS: RailCell[] = [
  { panel: 'home', label: 'rail.cell.home', ariaLabel: 'rail.cell.homeName', Icon: HomeIcon, testId: 'rail-home' },
  { panel: 'dm', label: 'rail.cell.dm', ariaLabel: 'rail.cell.dmName', Icon: DmIcon, testId: 'rail-dm' },
  { panel: 'agents', label: 'rail.cell.agents', ariaLabel: 'rail.cell.agentsName', Icon: AgentsIcon, testId: 'rail-agents' },
  { panel: 'saved', label: 'rail.cell.savedLabel', ariaLabel: 'rail.cell.savedName', Icon: SavedIcon, testId: 'rail-saved' },
];

/**
 * 칸의 포커스 표시. **`Menu.tsx` 의 `MENU_ITEM_FOCUS` 와 같은 조합이다**(#488 B3) —
 * 그 파일의 주석이 함정을 적어 뒀다: Tailwind v4 에서 `outline-none` 은
 * `--tw-outline-style: none` 을 남기고 `outline-2` 는 굵기만 정하면서 스타일을 그 변수에서
 * 읽으므로, 둘만 쓰면 `focus-visible` 에서도 링이 그려지지 않는다. `outline-solid` 로
 * 변수를 되돌리는 클래스가 있어야 2px 이 실제로 선다.
 *
 * 링은 안쪽에 그린다(`-outline-offset-2`). 레일은 폭 62px 에 칸이 꽉 차서 바깥으로 밀어낸
 * 링은 레일 경계에서 잘리고 위아래 칸끼리 겹친다.
 */
const RAIL_FOCUS = 'outline-none focus-visible:outline-solid focus-visible:outline-2 focus-visible:outline-accent focus-visible:-outline-offset-2';

/**
 * 사이드바 **왼쪽**의 레일(정본 문서 `docs/desktop-rail.html` 1단계).
 *
 * ## 왜 있는가
 *
 * 문서의 진단을 코드로 확인했다(2026-09-07, `Sidebar.tsx`): `nav` 하나가
 * `overflow-y-auto` 이고 그 안에 묶음이 **세로로만** 쌓인다 — 채널 · 보관 · 숨김 · 이동
 * (Inbox·Saved·Directory) · DM · 에이전트 · `LeasePanel`. 채널이 서른이면 그 아래 있는
 * 것은 전부 스크롤 밖으로 나가고, **밀려나는 쪽이 하필 DM 과 에이전트**다. 접기·정렬·
 * 즐겨찾기는 사람에게 관리를 시키는 회피책이고 한 열이라는 제약은 그대로여서, 축을
 * 하나 더 만든다.
 *
 * ## 커뮤니티 전환도 이 레일이 한다 (2026-09-30, 레일 통합 안 A)
 *
 * 전에는 커뮤니티가 둘 이상이면 `CommunityRail`(56px)이 이 레일 왼쪽에 하나 더 섰다.
 * 이제 맨 위 타일(`CommunitySwitcher`)이 지금 커뮤니티를 말하고, 호버·클릭으로 전환
 * 팝오버를 연다. 커뮤니티가 몇 개든 왼쪽 기둥은 이것 하나다.
 *
 * ## 세로를 쓰는 것은 네 칸뿐이다
 *
 * 문서: "레일에서 세로를 쓰는 것은 네 칸뿐이어야 한다." 그래서 커뮤니티 마크와 내 얼굴은
 * 스크롤에 들어가지 않고 위아래에 **고정**이고, 가운데 네 칸만 필요하면 스크롤한다.
 */
export function Rail({ panel, onPanelChange, onOpenSettings, onManageCommunities, onLogout }: {
  /** 지금 펼친 칸. `null` 은 「어느 칸도 보이지 않는다」 — 다시 로그인 패널이 그 자리를 덮은 동안이다(designer n5). */
  panel: RailPanel | null;
  onPanelChange: (panel: RailPanel) => void;
  onOpenSettings: (section?: SectionId) => void;
  /** 전환 팝오버의 「커뮤니티 추가」·「커뮤니티 관리…」가 가는 곳(설정 › 커뮤니티). */
  onManageCommunities: () => void;
  onLogout: () => void;
}) {
  const t = useT();

  /**
   * 홈 칸의 배지 — **나를 막는 것만 센다**(문서: "배지는 나를 막는 것만 센다").
   * 안 읽음까지 세면 배지가 늘 켜져 있어서 아무 말도 하지 않게 된다.
   *
   * 값은 스토어의 `unread`(`InboxEntry[]`, 안 읽은 것만 담긴다)에서 **`mention`·`dm`
   * 만** 센다: 이 앱에서 내 답을 기다린다고 서버가 판정한 것이 그 둘이고, 나머지 사유는
   * "새 대화가 있다"에 가깝다. 사이드바의 채널별 `UnreadBadge` 와 같은 배열을 쓰므로
   * 두 표시가 갈라지지 않는다.
   *
   * 세는 규칙은 `state/unread::unreadMentionCount` 하나다 — 독·커뮤니티 타일이
   * 같은 함수를 읽는다. 여기서 다시 적으면 화면의 숫자와 독의 숫자가 갈라진다.
   *
   * **이 배지가 홈 칸에 있는 것이 문서의 요구다** — 어느 칸에 있든 "나를 기다리는 것 2개"가
   * 계속 보인다. 음소거 채널의 것은 빠진다(`unreadMentionCount`).
   */
  // 안 읽은 멘션·DM 수(`unreadMentionCount`).
  const blockingCount = useActiveStore((s) => unreadMentionCount(s));

  /**
   * 담아 둔 메시지 수(#219). **배지로 그리지 않는다** — 문서: *"배지는 나를 막는 것만
   * 센다."* 담아 둔 것은 내가 스스로 미뤄 둔 것이고 나를 막지 않는다. 예전 사이드바에는
   * 이 자리에 강조색 배지가 있었는데, 그것이 문서가 지적한 "배지가 늘 켜져 있어서 아무 말도
   * 하지 않게 된다"의 실례다(#488 B2 의 강조색 회수와 같은 진단).
   *
   * **수치를 버리지도 않는다.** 칸의 접근 가능한 이름과 `title` 로 옮긴다 — 알고 싶은
   * 사람은 알 수 있고, 화면은 조용하다.
   */
  const savedCount = useActiveStore((s) => s.savedCount);

  const me = useActiveStore((s) => s.me);
  /**
   * 상태 고르기 패널이 열려 있는가. `Sidebar` 가 쓰던 것과 같은 규약이다 — **여는 쪽이
   * 닫는 쪽**이라야 메뉴 항목의 이름과 패널의 존재가 갈리지 않는다(`StatusPicker` 주석).
   */
  const [statusOpen, setStatusOpen] = useState(false);
  // 메뉴 「상태 바꾸기」 오른쪽의 지금 값 — 적어 둔 문구가 먼저, 기본 상태(대화 가능)는 정한 것이 아니다.
  const statusValue = me?.statusText
    || (me && me.status !== 'available' ? t(LABEL_KEY[me.status]) : t('rail.me.statusUnset'));

  /**
   * 숫자 단축키(문서: "숫자 단축키가 레일 순서를 그대로 따른다"). `⌘1`~`⌘4` 다 —
   * `⌘1` 은 문서가 커뮤니티 스위처 그림에서 이미 쓴 표기이고, 이 앱의 다른 전역
   * 단축키(`⌘K`·`⌘[`·`⌘]`·`⌘\`·`⌘,`)와 같은 modifier 를 쓴다.
   *
   * `Workspace` 의 전역 핸들러와 같은 규칙을 따른다: **입력 중에도 먹는다**(`lib/appChord`). ⌘ 를 누른
   * 숫자는 타이핑하는 글자가 아니고, 포커스는 대개 작성창에 있어서 거기서 안 들으면 키가 없는 것과 같다.
   */
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent): void => {
      // ⌥ 가 붙으면 커뮤니티 전환(⌥⌘1~9, `CommunitySwitcher`)이다 — 칸이 가로채지 않는다.
      if (!(e.metaKey || e.ctrlKey) || e.altKey) return;
      const index = Number(e.key) - 1;
      const cell = RAIL_CELLS[index];
      if (!Number.isInteger(index) || !cell) return;
      if (appChordYields(e)) return;
      e.preventDefault();
      onPanelChange(cell.panel);
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [onPanelChange]);

  /**
   * `⌘,` 로 설정을 연다(#488 A1). **`Sidebar` 에서 그대로 옮겨 왔다** — 메뉴에 `⌘,` 를
   * 적기로 한 이상 그 글자가 참이어야 하고(가르치는 정보가 거짓이면 장식보다 나쁘다),
   * 그래서 배선은 그것을 여는 자리와 **같은 컴포넌트**에 있어야 한다. 계정 메뉴가 레일로
   * 왔으니 이 효과도 함께 온다.
   *
   * 위 숫자 단축키와 한 효과로 합치지 않는다: 두 단축키가 사는 이유가 다르고(하나는
   * 메뉴가 가르치는 약속, 하나는 레일 순서), 합치면 한쪽을 고칠 때 다른 쪽 조건을 읽어야
   * 한다. 입력 중에도 먹는 규칙은 숫자 단축키와 같다(`lib/appChord`).
   */
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent): void => {
      if (!(e.metaKey || e.ctrlKey) || e.key !== ',') return;
      if (appChordYields(e)) return;
      e.preventDefault();
      onOpenSettings();
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [onOpenSettings]);

  return (
    <nav
      data-testid="rail"
      aria-label={t('rail.nav.label')}
      /*
        **레일의 면은 사이드바와 다른 색이다**(사용자 요청 5, 2026-09-08 — "레일별로 색상을
        약간 다르게 해서 UI 적으로 구분되는 느낌을 줘"). 세 기둥이 `rail < sunken < surface`
        순으로 밝아지므로(`index.css`), 왼쪽으로 갈수록 한 단 가라앉는다 — 경계를 테두리
        하나에만 맡기지 않고 면 차이가 먼저 말한다.
      */
      className={`flex ${RAIL_W} shrink-0 flex-col bg-surface-rail`}
    >
      {/*
        창 최상단 띠의 레일 구간(사용자 요청 1·4).

        **테두리가 신호등을 지나가지 않게 하는 것이 이 조각의 일이다.** 앞 판은 레일 전체에
        `border-r` 이 걸려 있어 그 세로선이 창 맨 위까지 올라왔고, macOS 신호등은 78px 을
        쓰는데 레일은 62px 이라 **초록 버튼이 그 선 위에 걸쳐** 있었다 — 사용자가 첨부
        스크린샷에서 지적한 것이 그것이다. 레일을 신호등만큼 넓히는 것(86px+)은 본문을 그만큼
        먹으므로, 대신 **선을 띠 아래에서 시작**한다: `border-r` 이 이 띠에는 없고 아래 몸통에
        붙는다. 그러면 창 위 36px 은 세로선이 없는 한 줄이 되고, 신호등은 어느 선에도 닿지
        않는다.

        색도 여기서 통일된다(요청 4) — 이 띠 · 사이드바 브랜드 바 · `Workspace` 헤더 셋이
        같은 `TOP_BAR_BG` 를 쓰므로, 가로로 이어 붙은 한 줄이 한 색이다.

        `data-tauri-drag-region` 을 주는 이유: 창 좌상단은 원래 OS 타이틀바가 끌리던 자리다.
        신호등 옆 빈 자리를 끌 수 없으면 사람은 창을 옮길 자리를 잃는다(브랜드 바가 같은
        이유로 손잡이다). 안이 비어 있어 글자가 선택될 걱정은 없다.
      */}
      <div
        data-testid="rail-titlebar"
        data-tauri-drag-region
        aria-hidden="true"
        className={`shrink-0 ${TOP_BAR_H} border-b border-border ${TOP_BAR_BG}`}
        // 브랜드 바·헤더와 한 줄이라 높이도 같이 지킨다(`macTopBarMinHeight`).
        style={macTopBarMinHeight()}
      />
      {/*
        몸통. 오른쪽 테두리가 **여기**에 붙는다(위 띠 주석). `min-h-0` 은 아래 네 칸의
        `overflow-y-auto` 가 실제로 스크롤하게 하는 조건이다 — flex 자식의 기본
        `min-height: auto` 는 내용만큼 늘어나 스크롤이 창 밖으로 밀린다.
        `relative` 는 커뮤니티 전환 팝오버의 기준이다 — 팝오버가 이 몸통의 오른쪽 바깥에
        선다(`CommunitySwitcher`).
      */}
      <div className="relative flex min-h-0 flex-1 flex-col items-center gap-1 border-r border-border pb-1 pt-2">
        <CommunitySwitcher onManage={onManageCommunities} />
        {/* 어느 곳(커뮤니티)과 무엇(칸)을 가르는 선 — 목업의 구분선이다. */}
        <div aria-hidden="true" className="mt-1 w-8 shrink-0 border-t border-border" />
        {/* 네 칸만 스크롤한다 — 위아래 둘은 패널이 무엇을 보여주든 자리가 안 변한다
            (문서: "레일에서 그 둘만 고정이다"). */}
        <div className="flex w-full flex-1 flex-col items-center gap-1 overflow-y-auto py-2">
          {RAIL_CELLS.map((cell) => cell.panel === 'agents' ? (
            <RailAgents key={cell.testId} name={t(cell.ariaLabel)}>
              {(agents) => (
                <RailButton
                  cell={cell} active={cell.panel === panel} badge={0} t={t}
                  onClick={() => { agents.close(); onPanelChange(cell.panel); }}
                  {...agents.button}
                />
              )}
            </RailAgents>
          ) : (
            <RailButton
              key={cell.testId}
              cell={cell}
              active={cell.panel === panel}
              badge={cell.panel === 'home' ? blockingCount : 0}
              /* 북마크 수는 배지가 아니라 이름으로만 간다(위 `savedCount` 주석). */
              countInName={cell.testId === 'rail-saved' && savedCount > 0
                ? t('rail.cell.saved', { count: savedCount })
                : undefined}
              t={t}
              onClick={() => onPanelChange(cell.panel)}
            />
          ))}
        </div>
        {/*
          내 얼굴이 레일 맨 아래다(문서 「레일 맨 아래 · 나」). **메뉴 자체는 그대로다** —
          문서: "여기서 달라지는 것은 자리뿐이다 — 사이드바 맨 아래에서 레일 맨 아래로."
          그래서 항목도 `Sidebar` 의 계정 메뉴와 같은 넷(내 프로필 · 상태 바꾸기 · Settings
          `⌘,` · Sign out)을 그대로 옮겼고, 화살표도 톱니도 두지 않는다.

          레일은 62px 이라 메뉴가 그 폭에 갇히면 항목 글자가 잘린다. `left-0` 만 주고 오른쪽은
          놓아 메뉴가 자기 폭(`min-w-32`)으로 레일 밖으로 펼쳐지게 한다.
        */}
        <div className="relative w-full px-1 pb-1">
          <Menu
            className="left-0 w-[272px]"
            header={<MeMenuHeader />}
            renderTrigger={(props) => (
              <button
                {...props}
                /* testid 를 `me-row` 로 **그대로 둔다** — 이 자리의 계약(#488 A1: 행 전체가
                   트리거 · 톱니 없음 · 상태를 메뉴에서 고른다)이 한 글자도 바뀌지 않았고
                   자리만 옮겼다. 이름을 바꾸면 그 계약을 재는 테스트가 통째로 끊겨,
                   옮긴 것과 잃은 것을 구별할 수 없게 된다. */
                data-testid="me-row"
                aria-label={me
                  ? t('rail.me.menuFor', { handle: me.handle })
                  : t('rail.me.menu')}
                className={`flex h-11 w-full items-center justify-center rounded-row hover:bg-surface-raised ${RAIL_FOCUS}`}
              >
                <span className="relative">
                  <Identity account={me ?? undefined} variant="avatar" className="h-7 w-7 shrink-0" />
                  {/* 자리를 비웠을 때만 표식이 선다 — `StatusMark` 가 `available` 에 `null` 을
                      주므로 판정을 여기서 복제하지 않는다(`Sidebar` 의 계정 행과 같은 규칙). */}
                  <StatusMark account={me ?? undefined} className="absolute -bottom-1 -right-1" />
                </span>
              </button>
            )}
            items={[
              { label: t('rail.me.profile'), onSelect: () => onOpenSettings('profile') },
              { label: t('rail.me.status'), value: statusValue, onSelect: () => setStatusOpen(true) },
              { label: t('rail.me.settings'), shortcut: '⌘,', onSelect: () => onOpenSettings() },
              { label: t('rail.me.signOut'), separatorBefore: true, onSelect: () => { getController().logout(); onLogout(); } },
            ]}
          />
          {/* 상태 고르기는 메뉴 항목이 **여는 것**이다. 레일 안에 두면 62px 에 눌려 입력칸이
              못 서므로 레일 오른쪽으로 띄운다 — 열려 있는 동안에만 그린다. */}
          {statusOpen && (
            <div className="absolute bottom-full left-full z-20 mb-1 w-64 rounded-card bg-surface-raised p-2 shadow-float">
              <StatusPicker onDone={() => setStatusOpen(false)} />
            </div>
          )}
        </div>
      </div>
    </nav>
  );
}

/** 메뉴 머리 — 얼굴 · 이름 · `@handle` · 어느 커뮤니티인지. `Sidebar` 의 그것을 그대로 옮겼다. */
function MeMenuHeader() {
  const me = useActiveStore((s) => s.me);
  const workspaceLabel = useCommunityRegistry((r) => {
    const entry = r.entries.find((e) => e.id === r.activeId);
    return entry ? communityLabel(entry) : '';
  });
  return (
    <div className="flex items-center gap-2">
      <Identity account={me ?? undefined} variant="avatar" className="h-8 w-8 shrink-0" />
      <div className="min-w-0">
        {/*
          **굵은 줄은 `displayName` 이다**(실측 2026-09-07, 사용자가 화면에서 발견).
          두 줄이 **똑같이 `handle` 을 쓰고 있어** `alice / @alice` 처럼 같은 값이 두 번
          섰다. 필드는 이미 있었고(`AccountView.displayName`) 화면이 안 쓴 것이다 —
          이름을 `앨리스` 로 바꿔 두면 `앨리스 / @alice` 로 갈린다.

          `displayName` 이 비어 있으면 `handle` 로 떨어진다: 서버가 기본값으로 `handle` 을
          넣지만(빈 문자열이 오는 경로가 있다) 그때 굵은 줄이 사라지면 메뉴 머리가
          "누구의 것인지" 말하지 못한다.
        */}
        {/* **이름줄단 15px** — 이 메뉴 머리가 답하는 것이 "누구의 것인가" 하나이고, 아래
            `@handle · 워크스페이스` 는 이미 아랫단 11px 이다. 4단에서 둘째 단의 이름이
            그대로 이름줄이고(`MessageItem` 의 작성자 이름이 같은 단), 여기를 본문단으로
            두면 두 줄이 4px 차이로 붙어 어느 쪽이 이름인지 눈이 못 가른다. */}
        <div className="truncate text-name font-medium text-fg">{me?.displayName || me?.handle}</div>
        <div className="truncate text-meta text-fg-subtle">@{me?.handle} · {workspaceLabel}</div>
      </div>
    </div>
  );
}

/**
 * 칸 하나.
 *
 * **`aria-current` 로 지금 어느 칸인지 말한다.** 색과 굵기만으로 표시하면 그 구분이
 * 스크린리더에는 없는 것과 같다 — `CommunitySwitcher` 의 행이 이미 같은 규칙을 쓴다.
 * 배지도 같은 이유로 접근 가능한 이름에 수치를 싣는다: 주황 원 하나는 읽히지 않는다.
 *
 * 글자를 붙이는 것이 문서의 요구다 — "Slack 도 아이콘만 두지 않는다. 하물며 `에이전트` 는
 * 이 앱이 처음 쓰는 말이라 그림만으로는 배울 수 없다." 그 대신 레일에는 그 밖에 아무것도
 * 두지 않는다.
 */
function RailButton({ cell, active, badge, countInName, onClick, t, fullName, chip, describedBy, buttonRef }: {
  cell: RailCell;
  active: boolean;
  badge: number;
  /** 배지 없이 이름에만 싣는 수치(북마크 개수). 없으면 이름은 칸 이름 그대로다. */
  countInName?: string;
  onClick: () => void;
  t: Translate;
  /** 칸이 스스로 정한 접근 이름. 주면 `title` 을 달지 않는다 — 자기 도움말 창이 따로 있어 둘이 겹쳐 뜬다. */
  fullName?: string;
  /** 이름 밑에 늘 서는 것(일하는 에이전트 수). */
  chip?: ReactNode;
  describedBy?: string;
  buttonRef?: Ref<HTMLButtonElement>;
}) {
  /* 칸 이름과 수치를 잇는 방식이 언어의 것이라 **사전이 그 문장을 진다** — 코드가
     ` — ` 를 붙이면 그 자리가 한 언어의 어순으로 굳는다. 칸 이름도 사전이 진다(P3-i) —
     옮기기 전에는 한국어 화면에도 `Home`·`Saved` 가 영어로 섰다. */
  const ariaName = t(cell.ariaLabel);
  const name = fullName ?? (badge > 0
    ? t('rail.cell.withCount', {
      name: ariaName,
      count: t('rail.cell.unreadMentions', { count: badge }),
    })
    : countInName
      ? t('rail.cell.withCount', { name: ariaName, count: countInName })
      : ariaName);
  return (
    <button
      type="button"
      data-testid={cell.testId}
      aria-current={active ? 'page' : undefined}
      aria-label={name}
      title={fullName ? undefined : name}
      aria-describedby={describedBy}
      ref={buttonRef}
      onClick={onClick}
      className={`relative flex w-[54px] flex-col items-center gap-0.5 rounded-card py-1.5 ${RAIL_FOCUS} ${
        active ? 'bg-surface-raised text-fg' : 'text-fg-muted hover:bg-surface-hover'
      }`}
    >
      {/*
        **그림은 이제 이모지가 아니라 선 아이콘이다**(사용자 요청 2 — 참고 화면을 첨부했다).
        `RailIcons.tsx` 에 이모지를 버린 이유가 길게 있다: 폰트가 정하는 그림이라 OS 마다
        다른 집이 뜨고, 자기 색을 들고 오므로 고른 칸(`text-fg`)과 안 고른 칸(`text-fg-muted`)
        에서 **글자만 밝아지고 그림은 그대로**였다.

        크기가 `width`/`height` 속성으로 정해지므로 타이포 4단의 예외가 더 필요하지 않다 —
        `test/typeScale.test.ts` 의 `ALLOWED` 에서 이 줄 항목을 이 판에서 지웠다.
      */}
      <cell.Icon />
      {/*
        라벨은 타이포 4단의 맨 아랫단(11px)이다. 9px 이었고, 62px 레일에서 잘릴까가
        이 자리의 유일한 걱정이었다 — **재고 올렸다.** 버튼 내부 폭은 54px 이고 좌우
        패딩이 없다. SF(시스템 폰트)의 실제 전진폭으로 가장 긴 라벨 `Agents` 가 11px 에서
        32.89px 이라 21px 이 남는다(`Home` 28.00 · `Saved` 29.08 · `DM` 16.61).
        라벨은 이 배열이 정하는 닫힌 집합이라, 여기에 긴 이름을 새로 더할 때만 다시 재면
        된다. 한국어는 가장 긴 `에이전트` 가 한글 네 자(11px 에서 약 44px)라 54px 안에 든다.
        `truncate` 를 달지 않는 이유도 그것이다 — 잘릴 수 없는 폭이면 말줄임은
        일어나지 않을 코드이고, 있으면 "잘려도 된다"로 읽힌다.
      */}
      <span aria-hidden="true" className="text-meta leading-none">{t(cell.label)}</span>
      {chip}
      {badge > 0 && (
        /*
          칸의 모서리에 걸친다 — 안쪽에 두면 세 자리 수가 아이콘을 가린다. 99 를 넘으면 `99+` 로 줄이고,
          정확한 수는 버튼의 이름(`aria-label`·`title`)이 말한다. 레일 배경색 테두리가 아이콘과 떼어 놓는다.
        */
        <span
          aria-hidden="true"
          data-testid={`${cell.testId}-badge`}
          className="absolute -right-1 -top-1 min-w-4 rounded-full bg-accent px-1 text-center text-meta font-semibold leading-4 ring-2 ring-surface-rail text-fg-on-strong"
        >
          {badge > 99 ? '99+' : badge}
        </span>
      )}
    </button>
  );
}
