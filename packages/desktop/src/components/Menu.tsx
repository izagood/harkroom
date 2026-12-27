import { Fragment, useId, useState, useRef, useEffect, useCallback, useLayoutEffect, type MouseEvent as ReactMouseEvent, type ReactNode } from 'react';
import { useHostDocument, viewOf } from '../lib/hostDocument';

export interface MenuItem {
  label: string;
  /** 라벨 아래 흐린 한 줄. 접근성 이름에는 넣지 않고 설명으로 읽힌다. */
  detail?: string;
  onSelect: () => void;
  disabled?: boolean;
  /**
   * 이 항목과 같은 일을 하는 단축키(#488 A1). 오른쪽 끝에 흐리게 선다.
   *
   * **아이콘 슬롯은 두지 않았다.** #488 문서가 계정 메뉴에서 12px 글리프를 "정보가 아니라
   * 장식"이라고 명시해 뺐고, 남긴 것은 `⌘,` 하나다 — 그것은 장식이 아니라 **가르치는
   * 정보**이기 때문이다(메뉴는 단축키를 가르치는 자리다). 그래서 프리미티브에도 가르치는
   * 쪽만 슬롯으로 낸다.
   *
   * 접근성 이름에서는 **빠진다** — `aria-hidden` 이다. 항목의 이름은 `Settings` 이지
   * `Settings ⌘,` 가 아니고, 스크린리더는 글리프를 "커맨드 콤마"로 읽지 못한다.
   */
  shortcut?: string;
  /**
   * 이 항목 **앞에** 구분선을 긋는다(UX ⑦, designer 사양: 채널 우클릭 메뉴를 묶음으로 나눈다).
   * 묶음을 배열의 배열로 받지 않고 항목의 표시로 둔 이유: 조건부로 빠지는 항목이 많아(권한·상태)
   * 묶음 첫 항목이 그때그때 다르다 — 그래서 소비자가 **실제로 남은** 항목 중 첫 것에 단다.
   * 맨 앞 항목에 달려 있으면 긋지 않는다(빈 위쪽에 선만 서는 것을 막는다).
   */
  separatorBefore?: boolean;
  /** 되돌리기 어려운 동작(삭제)을 빨간 글씨로(UX ⑦b, designer). 기본은 보통 항목이다. */
  tone?: 'danger';
  /**
   * 고를 수 있는 줄 중 **지금 고르지 않은** 줄 — 라벨 앞에 `✓ ` 폭의 보이지 않는 칸을 둔다. 고른 줄은 라벨이
   * 이미 `✓ ` 로 시작하므로 세 줄의 글자 시작이 맞는다. 칸은 CSS 의사 요소라 접근성 이름·textContent 에 안 섞인다.
   */
  checkable?: boolean;
  /** 지금 값(알림 수준·내 상태) — 오른쪽에 흐리게 선다. 이름이 아니라 설명으로 읽힌다(`aria-description`). */
  value?: string;
  /**
   * 고를 값들. 있으면 이 줄은 `onSelect` 대신 **그 자리에서 펼쳐진다**(대화 쪽 11판 「알림」) — 메뉴는 열린 채
   * 남고, 값을 고르면 닫힌다. → 로 펼치고 ← 로 접는다.
   */
  options?: MenuOption[];
  /**
   * 이 줄은 **묶음 이름**이다 — 누를 수 없고 화살표도 건너뛰며, `options` 가 늘 펼쳐져 있다(스레드 ⋯ 의 「보이는 글」).
   */
  heading?: boolean;
}

/** 펼친 줄 안에서 하나만 고르는 값. */
export interface MenuOption {
  label: string;
  /** 고르면 무엇이 달라지는지 한 구절. */
  detail?: string;
  checked: boolean;
  onSelect: () => void;
}

/** 화면에 선 줄 하나 — 항목이거나, 펼친 항목 밑의 값이다. 화살표는 이 순서로 돈다. */
type MenuLine = { item: MenuItem; option?: MenuOption };

/**
 * 트리거에 붙일 속성. 소비자가 자기 요소에 그대로 펼친다.
 *
 * **왜 프리미티브가 트리거를 직접 렌더하지 않는가**: 트리거 방식이 소비자마다 다르다.
 * 계정 메뉴(#113)는 클릭이고, 채널 컨텍스트 메뉴(#111)는 우클릭이다. 프리미티브가
 * `<button onClick>` 을 강제하면 #111 은 이것을 못 쓰고 메뉴를 다시 만들게 된다 —
 * 그 중복을 피하는 것이 이 프리미티브를 만든 이유다(#113 이슈가 그렇게 적었다).
 * 그래서 트리거 **요소**는 소비자가 만들고, 접근성 속성과 ref 는 여기서 준다.
 */
export interface MenuTriggerProps {
  ref: (el: HTMLElement | null) => void;
  onClick: () => void;
  /**
   * 우클릭으로 커서 위치에 연다(#111). `openOnContextMenu` 를 준 소비자에게만 넘어온다 —
   * 안 준 소비자에게는 `undefined` 라 우클릭 동작이 붙지 않는다.
   */
  onContextMenu?: (e: ReactMouseEvent<HTMLElement>) => void;
  'aria-haspopup': 'menu';
  'aria-expanded': boolean;
}

interface MenuPosition {
  x: number;
  y: number;
}

interface MenuProps {
  /** 트리거 요소를 만든다. 받은 props 를 그 요소에 그대로 펼쳐라. */
  renderTrigger: (props: MenuTriggerProps) => ReactNode;
  items: MenuItem[];
  /**
   * 메뉴가 트리거의 위로 열릴지 아래로 열릴지. 기본은 위('top') 다 — 첫 소비자가
   * 사이드바 **푸터**라 아래로 열면 화면 밖으로 나간다. 커서 위치에 여는 것(#111)은
   * 이 열거형으로 표현되지 않는다 — 그 요구가 실제로 생길 때 좌표 기반 배치를 더한다
   * (지금 추측으로 만들면 틀린 추상이 된다).
   *
   * `openOnContextMenu` 로 열린 경우에는 이 값이 무시되고 커서 좌표가 쓰인다.
   *
   * **희망 사항이지 확정이 아니다.** 여는 쪽에 자리가 없으면 반대쪽으로 뒤집는다
   * (`useResolvedPlacement`). 자리가 있으면 여기 적은 대로 연다.
   */
  placement?: 'top' | 'bottom';
  /**
   * 우클릭 진입점을 켠다(#111). 좌표는 소비자가 주지 않는다 — `contextmenu` 이벤트의
   * `clientX`/`clientY` 를 쓴다. 초판은 `position?: MenuPosition` 이었는데 소비자가
   * `{x: 0, y: 0}` 같은 **무시되는 더미**를 넘겨야 했다. 값이 쓰이지 않는 데이터는
   * 플래그로 적어야 읽는 사람이 속지 않는다.
   */
  openOnContextMenu?: boolean;
  /**
   * 항목 위에 서는 머리(#488 A1). 계정 메뉴가 "지금 이게 누구인가"를 말해야 해서 생겼다 —
   * 얼굴 · 이름 · `@handle` · 어느 워크스페이스인지.
   *
   * **항목이 아니다.** `MenuItem` 으로 넣으면 눌리는 것이 되고 화살표 이동에도 걸린다 —
   * 머리는 읽는 것이지 고르는 것이 아니다. 그래서 `role="menuitem"` 밖에 둔다.
   */
  header?: ReactNode;
  className?: string;
}

/** `absolute` 배치와 트리거 사이의 간격(`mt-1`/`mb-1`) — 뒤집을지 잴 때 함께 센다. */
export const PLACEMENT_GAP = 4;
/** 목록 밖으로 꺼낸 메뉴(`floatAt`)와 창 가장자리 사이 — 좌표로 연 메뉴의 `EDGE_GAP` 과 같다. */
const FLOAT_EDGE_GAP = 8;

/**
 * 메뉴가 실제로 잘리는 상자. 화면(뷰포트)과 **스크롤되는 조상들**의 교집합이다.
 *
 * 뷰포트만 보면 안 된다: 메시지 툴바의 `⋯` 메뉴는 화면 한복판에 있어도 메시지 목록
 * (`overflow-y: auto`)의 아래 테두리에서 잘린다. 목록 맨 아래 메시지에서 메뉴를 열면
 * 항목 대부분이 그 테두리 밖으로 나가 **누를 수 없었다** — 이 함수가 없으면 그 사실을
 * 알 방법이 없다.
 *
 * 조상 하나에서 멈추지 않고 끝까지 올라가며 교집합을 좁힌다. 스크롤 상자 안에 스크롤
 * 상자가 있는 배치(스레드 패널 안의 목록)에서 바깥 상자가 더 좁을 수 있다.
 *
 * 뷰포트는 **그 요소가 그려지는 창**의 것이다(`viewOf`) — 새 창 안의 메뉴를 메인 창 높이로 자르면
 * 작은 창에서 아래로 나간다.
 */
export function clipBounds(el: HTMLElement): { top: number; bottom: number } {
  const view = viewOf(el.ownerDocument);
  let top = 0;
  let bottom = view.innerHeight;
  for (let p = el.parentElement; p; p = p.parentElement) {
    const overflowY = view.getComputedStyle(p).overflowY;
    if (overflowY === 'visible' || overflowY === '') continue;
    const r = p.getBoundingClientRect();
    top = Math.max(top, r.top);
    bottom = Math.min(bottom, r.bottom);
  }
  return { top, bottom };
}

/**
 * `clipBounds` 의 가로판 — **가로로 자르는 조상들**의 교집합.
 *
 * 사이드바 섹션의 `⋯` 메뉴가 사이드바 오른쪽 테두리(`overflow-hidden`·`overflow-y-auto` — 세로만 굴려도
 * 가로가 `auto` 로 계산돼 자른다)에서 잘려 「섹션 삭제 — 채널 N개는 Ch…」가 안 보였다(2026-10-22).
 * 세로만 재서는 그 사실을 알 방법이 없었다. 세로판과 따로 두는 것은 세로판의 모양(`{top, bottom}`)을
 * 다른 소비자(`Reactions`)가 그대로 쓰기 때문이다.
 *
 * **창 폭은 넣지 않는다** — 조상이 자르지 않는데 창 가장자리에 걸린 메뉴는 예전 동작 그대로 둔다.
 */
export function clipBoundsX(el: HTMLElement): { left: number; right: number } {
  const view = viewOf(el.ownerDocument);
  let left = -Infinity;
  let right = Infinity;
  for (let p = el.parentElement; p; p = p.parentElement) {
    const overflowX = view.getComputedStyle(p).overflowX;
    if (overflowX === 'visible' || overflowX === '') continue;
    const r = p.getBoundingClientRect();
    left = Math.max(left, r.left);
    right = Math.min(right, r.right);
  }
  return { left, right };
}

/**
 * 항목의 포커스 표시(#488 B3). 정본 문서가 "시스템 파란 포커스 링"을 결함으로 적었고
 * 고친 모습을 **"포커스 링은 앱의 강조색이다"** 라고 못박았다.
 *
 * **`outline-none` 만 두면 안 된다.** 그것은 파란 링을 지우는 동시에 키보드로 옮기는
 * 사람에게서 "지금 어디에 있는지"를 통째로 빼앗는다 — 메뉴는 ↑/↓ 로 도는 자리라
 * 그 표시가 없으면 쓸 수 없는 것이 된다. 그래서 기본 링은 끄고 **`focus-visible` 에만**
 * 우리 링을 다시 켠다: 브라우저가 "이 포커스는 키보드에서 왔다"고 판정한 경우에만
 * 그리는 의사 클래스라, 마우스 클릭 뒤에 남던 사각형은 사라지고 화살표 이동에서는 선다.
 * `focus` 가 아니라 `focus-visible` 인 것이 이 결함의 핵심이다.
 *
 * 링은 안쪽에 그린다(`-outline-offset-1`). 항목은 메뉴 테두리에 가로로 꽉 차서, 바깥으로
 * 밀어낸 링은 메뉴 밖으로 잘려 나가고 위아래 항목끼리 겹친다.
 *
 * 색은 토큰(`outline-accent` → `--color-accent`)이다. 하드코딩한 색을 쓰면 라이트에서
 * 고른 값이 다크에서 안 맞는다 — 이 저장소가 색 이름을 화면 코드에서 없앤 이유가 그것이다.
 *
 * **`focus-visible:outline-solid` 가 왜 붙어 있는가**(빼면 링이 안 그려진다): Tailwind v4 의
 * `outline-none` 은 `--tw-outline-style: none` 을 남기고, `outline-2` 는 굵기만 정하면서
 * 스타일을 `outline-style: var(--tw-outline-style)` 로 그 변수에서 읽는다. 그래서 둘만
 * 쓰면 `focus-visible` 에서도 스타일이 `none` 으로 계산되어 2px 가 보이지 않는다.
 * 변수를 `solid` 로 되돌리는 한 클래스가 있어야 링이 실제로 선다.
 */
const MENU_ITEM_FOCUS = 'outline-none focus-visible:outline-solid focus-visible:outline-2 focus-visible:outline-accent focus-visible:-outline-offset-1';

export function Menu({ renderTrigger, items, placement = 'top', openOnContextMenu = false, header, className = '' }: MenuProps) {
  // 새 창 안이면 그 창의 문서를 듣는다(`lib/hostDocument`).
  const hostDoc = useHostDocument();
  const detailId = useId();
  const [open, setOpen] = useState(false);
  const [openAt, setOpenAt] = useState<MenuPosition | null>(null);
  const triggerRef = useRef<HTMLElement | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const itemRefs = useRef<(HTMLButtonElement | null)[]>([]);
  /**
   * 실제로 연 방향. `placement` 는 희망이고 이것이 결과다 — 여는 쪽에 자리가 없으면
   * 반대쪽으로 뒤집힌다.
   */
  const [resolvedPlacement, setResolvedPlacement] = useState(placement);
  /**
   * 위·아래 **어느 쪽도 잘리는 상자 안에 다 들어가지 않을 때** 메뉴를 띄울 창 좌표(`position: fixed`).
   *
   * 메뉴는 보통 트리거 옆의 `absolute` 라 스크롤 상자(메시지 목록) 안에 산다. 목록이 메뉴보다 낮으면
   * 뒤집어도 잘린다 — 520×480 채널 창은 목록이 230px 남짓이라 맨 아래 글의 ⋯ 에서 Pin·Edit·Delete 를
   * 누를 수 없었다(2026-10-06, designer #1224 수정 1). 그때만 목록 밖으로 꺼내 **그 창** 안으로 자른다.
   * 들어가는 평소 경우는 예전 그대로 `absolute` 다 — 메인 창 동작을 바꾸지 않는다. 메뉴 안 스크롤
   * (`max-height`)은 쓰지 않는다: 여덟 줄 메뉴가 세 줄짜리 스크롤 상자가 된다.
   */
  const [floatAt, setFloatAt] = useState<{ left: number; top: number } | null>(null);

  const close = useCallback(() => {
    setOpen(false);
    setOpenAt(null);
    setFloatAt(null);
    triggerRef.current?.focus();
  }, []);

  /** 펼친 항목의 라벨. 메뉴가 닫히면 접힌다. */
  const [expanded, setExpanded] = useState<string | null>(null);
  useEffect(() => { if (!open) setExpanded(null); }, [open]);
  const lines: MenuLine[] = items.flatMap((item): MenuLine[] => [
    { item },
    ...(item.options && (item.heading || item.label === expanded) ? item.options.map((option) => ({ item, option })) : []),
  ]);
  const enabledIndexes = lines.flatMap(({ item, option }, i) => (item.disabled || (item.heading && !option) ? [] : [i]));

  // 열리면 첫 활성 항목으로 포커스를 옮긴다 — 키보드로 연 사람이 곧바로 ↑/↓ 를 쓸 수 있어야
  // 하고, Escape·화살표 처리가 메뉴 안의 포커스에 달려 있다.
  useLayoutEffect(() => {
    if (!open) return;
    itemRefs.current[enabledIndexes[0] ?? 0]?.focus();
    // enabledIndexes 는 매 렌더 새 배열이라 의존성에 넣으면 매 렌더 재실행된다 — 열림 전이만 본다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  /**
   * 자리가 없으면 반대쪽으로 뒤집는다.
   *
   * **왜 필요한가**: 메시지 툴바의 `⋯` 는 `placement="bottom"` 인데, 목록 **맨 아래**
   * 메시지에서 열면 메뉴가 목록의 아래 테두리에서 잘린다. 첫 항목만 반쯤 보이고 나머지는
   * 누를 수 없다 — 스크롤을 올려 그 메시지를 위로 보내야만 쓸 수 있었다. 목록의 마지막
   * 메시지는 **가장 자주 다루는 메시지**라 이 결함은 늘 걸린다.
   *
   * **왜 렌더 뒤에 재는가**: 메뉴 높이는 항목 수와 머리 유무에 따라 다르고, 여는 순간에는
   * 아직 없다. 좌표로 여는 경로(`openAt`)가 `items.length * 28` 로 어림하는 것과 달리
   * 여기서는 진짜 높이를 잴 수 있다 — `useLayoutEffect` 는 **그리기 전에** 돌므로
   * 뒤집혀도 사람 눈에는 깜빡임이 없다.
   *
   * **왜 두 방향을 한 번에 계산하는가**: "지금 넘쳤나"로 판단하면 뒤집힌 뒤 다시 재면서
   * 왔다 갔다 할 수 있다. 그래서 렌더된 위치가 아니라 **트리거 기준 남은 자리**로만
   * 정한다 — 같은 입력에 늘 같은 답이 나온다.
   *
   * 양쪽 다 모자라면 **더 넓은 쪽**으로 연다. 뒤집어도 다 안 보이는 상황에서 원래 방향을
   * 고집할 이유가 없다.
   */
  useLayoutEffect(() => {
    if (!open) return;
    // 좌표로 연 메뉴는 `position: fixed` 라 조상에 잘리지 않고, 이미 화면 안으로 잘라 둔다.
    if (openAt) {
      setResolvedPlacement(placement);
      // 어림한 높이(`menuStyle`)보다 실제가 크면 아래가 잘린다 — 값을 펼쳤을 때도. 잰 만큼만 위로 올린다.
      const rect = menuRef.current?.getBoundingClientRect();
      const over = rect ? rect.bottom - (viewOf(hostDoc).innerHeight - FLOAT_EDGE_GAP) : 0;
      if (rect && over > 0) setOpenAt({ x: openAt.x, y: Math.max(FLOAT_EDGE_GAP, rect.top - over) });
      return;
    }
    const menu = menuRef.current;
    const trigger = triggerRef.current;
    if (!menu || !trigger) return;

    const menuRect = menu.getBoundingClientRect();
    const height = menuRect.height;
    const triggerRect = trigger.getBoundingClientRect();
    const clip = clipBounds(menu);
    const roomBelow = clip.bottom - triggerRect.bottom - PLACEMENT_GAP;
    const roomAbove = triggerRect.top - clip.top - PLACEMENT_GAP;

    // 원하는 쪽에 들어가면 그대로 둔다. 안 들어갈 때만, 반대쪽이 더 넓으면 뒤집는다.
    const wantsBelow = placement === 'bottom';
    const room = wantsBelow ? roomBelow : roomAbove;
    const other = wantsBelow ? roomAbove : roomBelow;
    const resolved = height > room && other > room ? (wantsBelow ? 'top' : 'bottom') : placement;
    setResolvedPlacement(resolved);

    // 세로로 어느 쪽도 다 안 들어가거나, **가로로** 자르는 조상을 넘으면(사이드바 오른쪽 테두리 — `clipBoundsX`)
    // 목록 밖으로 꺼낸다(`floatAt` 의 주석). 세로로 들어가면 고른 쪽(`resolved`) 그대로 두고, 아니면 원하는
    // 쪽에 창 자리가 있으면 그쪽에, 없으면 반대쪽에 둔다. 끝으로 창 안으로 자른다 — 창보다 큰 메뉴는 위를 맞춘다.
    const clipX = clipBoundsX(menu);
    const fitsVertically = height <= roomBelow || height <= roomAbove;
    const fitsHorizontally = menuRect.left >= clipX.left && menuRect.right <= clipX.right;
    if (!fitsVertically || !fitsHorizontally) {
      const view = viewOf(hostDoc);
      const below = triggerRect.bottom + PLACEMENT_GAP;
      const above = triggerRect.top - PLACEMENT_GAP - height;
      const fitsBelow = below + height <= view.innerHeight - FLOAT_EDGE_GAP;
      const fitsAbove = above >= FLOAT_EDGE_GAP;
      const top = fitsVertically ? (resolved === 'bottom' ? below : above)
        : wantsBelow ? (fitsBelow || !fitsAbove ? below : above) : (fitsAbove || !fitsBelow ? above : below);
      setFloatAt({
        top: Math.max(FLOAT_EDGE_GAP, Math.min(top, view.innerHeight - height - FLOAT_EDGE_GAP)),
        left: Math.max(FLOAT_EDGE_GAP, Math.min(menuRect.left, view.innerWidth - menuRect.width - FLOAT_EDGE_GAP)),
      });
    } else {
      setFloatAt(null);
    }
    // 항목이 바뀌면 높이도 바뀐다 — 열려 있는 동안 항목이 바뀌는 소비자는 아직 없지만,
    // 길이를 의존성에 두면 그때 조용히 틀리지 않는다.
  }, [open, openAt, placement, lines.length, header]);

  // 바깥 클릭으로 닫는다. document 리스너라 **네이티브** MouseEvent 다 — React 의 합성
  // 이벤트 타입을 쓰면 캐스트로 타입을 속이게 된다(초판이 그랬다).
  // 우클릭으로 여는 경우에도 이 리스너가 그 이벤트를 잡지 않는다 — 순서가 보장한다:
  // `mousedown`(button=2) 이 먼저 오고 `contextmenu` 가 뒤에 오는데, 메뉴는 후자에서
  // 열린다. 즉 여는 시점에는 이 리스너가 아직 붙어 있지 않다.
  //
  // 초판은 `e.button !== 0` 로 우클릭을 통째로 무시했는데, 그러면 메뉴가 열린 상태에서
  // **다른 곳을 우클릭해도 닫히지 않는다.** jsdom 은 `contextMenu` 만 발사해서 그
  // 차이가 테스트에 드러나지 않는다.
  useEffect(() => {
    if (!open) return;
    const onMouseDown = (e: MouseEvent): void => {
      const target = e.target as Node | null;
      if (!target) return;
      if (menuRef.current?.contains(target)) return;
      if (triggerRef.current?.contains(target)) return;
      close();
    };
    hostDoc.addEventListener('mousedown', onMouseDown);
    return () => hostDoc.removeEventListener('mousedown', onMouseDown);
  }, [open, close]);

  /**
   * **띄운 메뉴(`floatAt`)는 그 창이 굴리면 닫는다**(designer f1·security nit, #1224 후속). 띄운 메뉴는 창 좌표에
   * 고정돼 목록을 굴려도 제자리에 남는다 — 그러면 ⋯ 를 누른 글과 떨어져 **옆에 보이는 글**의 메뉴처럼
   * 읽히고, 그 상태에서 Delete 를 누르면 사람이 생각한 글이 아닌 원래 글에 걸린다. macOS 메뉴도 굴리면 닫힌다.
   * `scroll` 은 거품이 일지 않으므로 그 창 문서에 **캡처 단계**로 건다. 메뉴 자신의 스크롤은 빼고,
   * 평소(`absolute`) 메뉴는 목록과 함께 움직이므로 손대지 않는다.
   */
  useEffect(() => {
    if (!open || !floatAt) return;
    const onScroll = (e: Event): void => {
      const target = e.target as Node | null;
      if (target && menuRef.current?.contains(target)) return;
      close();
    };
    hostDoc.addEventListener('scroll', onScroll, true);
    return () => hostDoc.removeEventListener('scroll', onScroll, true);
  }, [open, floatAt, close, hostDoc]);

  /** 메뉴 안에서의 키보드 이동. 항목 버튼에 직접 걸어 리스너 재부착을 피한다. */
  const onMenuKeyDown = (e: React.KeyboardEvent<HTMLElement>, index: number): void => {
    if (e.key === 'Escape') {
      e.preventDefault();
      close();
      return;
    }
    const line = lines[index];
    if (line?.item.options && (e.key === 'ArrowRight' || e.key === 'ArrowLeft')) {
      e.preventDefault();
      setExpanded(e.key === 'ArrowRight' ? line.item.label : null);
      // 값 줄에서 접으면 그 줄이 사라진다 — 포커스를 접힌 항목으로 돌려준다.
      if (e.key === 'ArrowLeft') itemRefs.current[lines.findIndex((l) => l.item === line.item)]?.focus();
      return;
    }
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    e.preventDefault();
    if (!enabledIndexes.length) return;
    const at = enabledIndexes.indexOf(index);
    const step = e.key === 'ArrowDown' ? 1 : -1;
    const next = enabledIndexes[(((at === -1 ? 0 : at) + step) + enabledIndexes.length) % enabledIndexes.length]!;
    itemRefs.current[next]?.focus();
  };

  const triggerProps: MenuTriggerProps = {
    ref: (el) => { triggerRef.current = el; },
    onClick: () => setOpen((v) => !v),
    onContextMenu: openOnContextMenu
      ? (e: ReactMouseEvent<HTMLElement>) => {
          // 브라우저 기본 메뉴를 막는다.
          e.preventDefault();
          setOpen(true);
          setOpenAt({ x: e.clientX, y: e.clientY });
        }
      : undefined,
    'aria-haspopup': 'menu',
    'aria-expanded': open,
  };

  /**
   * 좌표로 열렸을 때만 인라인 스타일을 쓴다. **좌표가 없으면 예전 Tailwind 클래스를
   * 그대로 둔다** — 초판은 두 경로를 모두 인라인 스타일로 바꾸면서 `left: 0`/`right: 0`
   * 을 새로 넣었고, 그건 기존 소비자(#113 계정 메뉴, #121 메시지 툴바)의 가로 정렬을
   * 바꾼다. 좌표를 안 준 소비자는 지금과 똑같이 동작해야 한다.
   *
   * 화면 밖으로 나가지 않게 자른다. 메뉴 높이는 항목 수에 따라 다르니 실제 높이를 재서
   * 자르는 것이 정확하지만, 여는 순간에는 아직 렌더되지 않았다. 항목 하나가 약 28px 이라
   * 항목 수로 어림한다 — 300px 같은 고정값은 항목 셋짜리 메뉴를 화면 아래에서
   * 불필요하게 위로 밀어 올린다.
   */
  const MENU_WIDTH = 128;
  const EDGE_GAP = 8;
  const menuStyle = openAt
    ? (() => {
        // 머리가 있으면 그만큼 더 높다(약 44px). 좌표로 여는 소비자(#111)는 아직 머리를
        // 쓰지 않지만, 어림값을 항목 수에만 매어 두면 다음 소비자가 조용히 화면 밖으로 나간다.
        const height = items.length * 28 + items.filter((it, i) => i > 0 && it.separatorBefore).length * 9 + (header ? 44 : 0) + 8;
        // 자르는 기준은 메뉴가 그려지는 창이다(`viewOf`) — 새 창이면 그 창의 크기.
        const view = viewOf(hostDoc);
        const width = menuRef.current?.offsetWidth || MENU_WIDTH;
        const x = Math.max(EDGE_GAP, Math.min(openAt.x, view.innerWidth - width - EDGE_GAP));
        const y = Math.max(EDGE_GAP, Math.min(openAt.y, view.innerHeight - height - EDGE_GAP));
        return { position: 'fixed' as const, left: x, top: y };
      })()
    : undefined;

  return (
    <>
      {renderTrigger(triggerProps)}
      {open && (
        <div
          ref={menuRef}
          role="menu"
          onKeyDown={(e) => { if (e.key === 'Escape') { e.preventDefault(); close(); } }}
          className={`${openAt || floatAt ? '' : `absolute ${resolvedPlacement === 'top' ? 'bottom-full mb-1' : 'top-full mt-1'}`} ${floatAt || openAt ? 'z-50' : 'z-10'} ${openAt ? 'max-h-[calc(100vh-16px)] overflow-y-auto' : ''} w-max min-w-32 max-w-[calc(100vw-16px)] rounded-card bg-surface-raised py-1 shadow-float ${className}`}
          style={menuStyle ?? (floatAt ? { position: 'fixed', left: floatAt.left, top: floatAt.top } : undefined)}
        >
          {/*
            머리와 항목은 **같은 가로 축**에 선다 — 둘 다 `px-3` 이다. 항목만 넓히면
            (예: `px-4`) 이름이 머리의 이름보다 오른쪽으로 밀려 두 줄이 어긋나 보인다.
            좁아 보이던 것은 가로가 아니라 **세로**였다: 항목이 `py-1.5`(6px) 라 줄 높이가
            29px 밖에 안 됐고, 그래서 글자가 테두리에 눌린 것처럼 왼쪽 위로 쏠려 읽혔다.
            `py-2`(8px) 로 올려 33px 을 준다 — 머리(`pb-2 pt-1`)와 같은 8px 축을 쓰고,
            줄끼리 붙지 않으면서 네 줄짜리 메뉴가 길어지지도 않는 최소치다.
          */}
          {/*
            `z-50`: 목록 밖으로 꺼낸 메뉴(`floatAt`)는 사이드바를 벗어나 본문 위에 서야 한다 — 본문은 DOM 에서 더 뒤라
            같은 `z-10` 인 Files·Doc 보기 패널(`ChannelPane`)과 토스트 줄(`Notice`, `z-40`) 밑에 깔렸다(designer #1457).
            업데이트 토스트(`UpdateToast`, `z-50`)와는 같은 층이라 DOM 순서로 갈린다 — 둘이 겹치는 자리(레일 아래 왼쪽)는
            메뉴가 열려 있는 짧은 동안뿐이라 더 올리지 않는다. 평소(`absolute`) 메뉴는 `z-10` 그대로다.
          */}
          {/*
            `w-max`: 메뉴 폭은 항목 글자가 정한다 — 담는 상자 폭에 눌려 접히지 않는다. 사이드바 오른쪽 끝의 `⋯` 에서
            연 메뉴는 남은 폭에 눌려 「섹션 삭제 — 채널 N개는 Ch…」가 두 줄로 접힌 채 잘렸다. 접히지 않아야 꺼내기
            전에 잰 크기(`floatAt`)가 꺼낸 뒤 크기와 같다. 창보다 넓어지지는 않게 막는다.
          */}
          {header && (
            <div className="border-b border-border px-3 pb-2 pt-1">{header}</div>
          )}
          {lines.map(({ item, option }, index) => (option ? (
            <button
              key={`${item.label}/${option.label}`}
              ref={(el) => { itemRefs.current[index] = el; }}
              role="menuitemradio"
              aria-checked={option.checked}
              aria-label={option.label}
              aria-description={option.detail}
              onClick={() => { option.onSelect(); close(); }}
              onKeyDown={(e) => onMenuKeyDown(e, index)}
              className={`flex w-full items-start gap-2 py-1.5 pl-5 pr-3 text-left hover:bg-surface-hover ${MENU_ITEM_FOCUS}`}
            >
              <span aria-hidden="true" className="w-3 shrink-0 text-fg">{option.checked ? '✓' : ''}</span>
              <span className="min-w-0">
                <span className={`block text-fg ${option.checked ? 'font-semibold' : ''}`}>{option.label}</span>
                {option.detail && <span className="block text-meta text-fg-muted">{option.detail}</span>}
              </span>
            </button>
          ) : (
            <Fragment key={item.label}>
            {index > 0 && item.separatorBefore && (
              <div role="separator" className="my-1 border-t border-border" />
            )}
            {item.heading ? (
              <div role="presentation" className="px-3 pb-0.5 pt-1.5 text-meta font-semibold text-fg-muted">{item.label}</div>
            ) : (
            <button
              ref={(el) => { itemRefs.current[index] = el; }}
              role="menuitem"
              aria-describedby={item.detail ? `${detailId}-${index}` : undefined}
              disabled={item.disabled}
              aria-expanded={item.options ? item.label === expanded : undefined}
              aria-description={item.value}
              onClick={() => {
                if (item.disabled) return;
                if (item.options) { setExpanded((v) => (v === item.label ? null : item.label)); return; }
                item.onSelect();
                close();
              }}
              onKeyDown={(e) => onMenuKeyDown(e, index)}
              // 항목은 본문단(앱 기본값 13px), 단축키는 이미 아랫단 11px 이다 — 고르려면
              // 항목을 읽어야 하고 단축키는 한 번 배우면 안 읽는다.
              className={`flex w-full items-center gap-4 px-3 py-2 text-left ${MENU_ITEM_FOCUS} ${
                item.disabled ? 'cursor-not-allowed text-fg-subtle'
                  : item.tone === 'danger' ? 'text-danger hover:bg-danger-surface'
                  : 'text-fg-muted hover:bg-surface-hover hover:text-fg'
              }`}
            >
              <span className={item.checkable ? "before:invisible before:content-['✓_']" : undefined}>
                {item.label}
                {item.detail && <span id={`${detailId}-${index}`} aria-hidden="true" className="block max-w-72 text-meta text-fg-muted">{item.detail}</span>}
              </span>
              {(item.value || item.options) && (
                <span aria-hidden="true" className="ml-auto flex min-w-0 max-w-40 items-center gap-1.5 text-meta text-fg-subtle">
                  <span className="truncate">{item.value}</span>
                  {item.options && <span className={item.label === expanded ? 'rotate-90' : ''}>›</span>}
                </span>
              )}
              {item.shortcut && (
                <span aria-hidden="true" className="ml-auto text-meta text-fg-subtle">{item.shortcut}</span>
              )}
            </button>
            )}
            </Fragment>
          )))}
        </div>
      )}
    </>
  );
}
