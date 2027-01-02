// 사용자 설정 보관 지점 — sessionStore 와 같은 모양의 단일 표면. 저장 매체(localStorage)를
// 이 파일 밖으로 드러내지 않아서, 나중에 Tauri store 로 갈아끼울 때 여기만 고치면 된다.
//
// `runnerRepoPath`·`runnerCommand`(#250·#305·#425)는 `#431` 1단계에서 없앴다. 러너가
// 소스 체크아웃을 `pnpm --filter @harkroom/agent start` 로 실행하던 시절엔 "그 소스가 어디
// 있나"(`runnerRepoPath`)와 "`pnpm` 이 어디 있나"(`runnerCommand`)를 앱이 알아야 했다.
// 러너가 Tauri sidecar 로 배포되면서 그 물음 자체가 사라졌다 — sidecar 는 자기 위치를
// 스스로 알고 `pnpm` 을 거치지 않는다. 에이전트가 **일할 저장소**는 이 값들과 다른
// 것이었고(`workingDir`, DB, 에이전트별) 그대로 남는다.


import { DEFAULT_ZOOM, normalizeZoom } from './zoom';

export interface NotificationPrefs {
  enabled: boolean;
  mention: boolean;
  threadReply: boolean;
  dm: boolean;
  /** 알림 본문에 메시지 내용을 실을지. 끄면 제목(누가·어디서)만 남는다. */
  showPreview: boolean;
}

export type ColorMode = 'system' | 'light' | 'dark';

/**
 * 화면에 쓸 언어. `'system'` 은 **브라우저에게 묻는다**(`detectLocale`) — 색 모드의
 * `'system'` 과 같은 규약이라 설정 화면에서 둘이 같은 것을 뜻한다.
 *
 * 값을 `Locale` 로 좁히지 않고 문자열로 두는 이유: 이 파일은 **저장 매체**를 다루고
 * 저장본에는 **우리가 지운 언어**가 남아 있을 수 있다(언어를 하나 빼는 날). 좁은 타입은
 * 그 값을 읽는 순간 거짓말이 되므로, 좁히는 일은 읽는 쪽(`loadLocale`)이 한다.
 */
export type LocalePref = 'system' | string;

export interface Prefs {
  notifications: NotificationPrefs;
  sidebarWidth: number;
  sidebarCollapsed: boolean;
  colorMode: ColorMode;
  /** 화면 언어. 기본은 `'system'` — 브라우저가 말하는 것을 따른다. */
  locale: LocalePref;
  /**
   * 화면 배율(퍼센트 눈금). **기기 로컬이다** — 패널 폭과 같은 종류의 값이라 계정을 따라
   * 다니면 화면 크기가 다른 기기에서 남의 배율을 물려받는다(`design.md`: 값은 전부 기기
   * 로컬이다). 눈금과 그 뜻은 `lib/zoom.ts` 가 정한다.
   */
  zoom: number;
}

const KEY = 'harkroom.prefs';
const DRAFTS_KEY = 'harkroom.drafts';
const STICKY_MENTIONS_KEY = 'harkroom.stickyMentions';
const SIDEBAR_WIDTH_KEY = 'harkroom.sidebarWidth';
const SIDEBAR_COLLAPSED_KEY = 'harkroom.sidebarCollapsed';
const UNDO_SEND_KEY = 'harkroom.undoSendMs';
const THREAD_WIDTH_KEY = 'harkroom.threadWidth';
const TERMINAL_WIDTH_KEY = 'harkroom.terminalWidth';
const PREVIEW_WIDTH_KEY = 'harkroom.previewWidth';
const SIDE_WIDTH_KEY = 'harkroom.threadSideWidth';
const LAST_WORKSPACE_URL_KEY = 'harkroom.lastWorkspaceUrl';
const LAST_CHANNEL_KEY = 'harkroom.lastChannel';
const RECENT_PLACES_KEY = 'harkroom.recentPlaces';
const AUTO_REGISTERED_KEY = 'harkroom.operatorAutoRegistered';

export const MIN_SIDEBAR_WIDTH = 200;
export const MAX_SIDEBAR_WIDTH = 480;

/*
 * 스레드·터미널 패널의 폭. 사이드바 폭과 **같은 종류의 값**이라 같은 매체에
 * 둔다 — 어느 패널을 얼마나 벌려 두는지는 이 기기에서 일하는 방식이고, 계정을 따라
 * 다니면 화면 크기가 다른 기기에서 남의 창 설정을 물려받는다(`design.md`: 값은 전부
 * 기기 로컬이다).
 *
 * 기본값은 **오늘 화면 그대로**다: 스레드는 `max-w-[640px]` 가 넓은 창에서 실제로
 * 만들던 폭, 터미널은 `w-[38rem]`(608px). 기능이 들어오면서 레이아웃이 조용히 달라지면
 * 사람은 폭 조절이 아니라 "화면이 망가졌다"를 먼저 본다.
 */
export const DEFAULT_THREAD_WIDTH = 780;
export const MIN_THREAD_WIDTH = 400;
/**
 * 스레드의 상한은 **거의 걸리지 않도록** 크게 둔다. 실질 상한은 이 상수가 아니라 대화에
 * 남길 최소 폭이어야 한다(`MIN_CHANNEL_WIDTH`) — 스레드는 일이 사는 곳이라 화면에서 가장
 * 커야 하고(설치본 확인, 2026-09-07), 900px 였을 때 넓은 화면에서 **남는 자리를 두고도**
 * 더 끌리지 않았다.
 *
 * 그래도 상수를 0 으로 두지 않는 이유: 이 값은 `style.width` 로 나가는 숫자다. 기하
 * 계산이 무엇을 잘못 재든(사각형이 0 인 환경, 형제 패널이 겹친 순간) 화면이 4K 밖으로
 * 나가지는 않게 붙잡아 두는 마지막 난간이다.
 */
export const MAX_THREAD_WIDTH = 2000;
export const DEFAULT_TERMINAL_WIDTH = 676;
export const MIN_TERMINAL_WIDTH = 400;
export const MAX_TERMINAL_WIDTH = 1000;
/**
 * 미리보기(아티팩트) 패널. 끌기 전에는 숫자가 아니라 CSS 기본 폭(`PREVIEW_DEFAULT_CSS`)으로 선다 — 시안은 대개
 * 데스크톱 폭으로 그려져 640px 이면 첫 화면부터 잘렸다(소유자 신고 2026-10-05, designer 답). 손잡이를 끌면
 * 그 숫자를 기억하고, 더블클릭하면 기억을 지워 기본 폭으로 돌아간다. 상한은 스레드처럼 난간으로만 둔다 —
 * 실질 상한은 왼쪽에 남길 폭이다.
 */
export const PREVIEW_DEFAULT_CSS = 'min(48rem, 50vw)';
export const MIN_PREVIEW_WIDTH = 360;
export const MAX_PREVIEW_WIDTH = 2000;
/**
 * 스레드의 옆 칸(계획·터미널·미리보기 탭). 탭이 바뀌어도 칸은 하나라 폭도 하나다. 실질 상한은 왼쪽 대화에
 * 남길 폭(`MIN_THREAD_WIDTH`)이고, 이 상한은 스레드처럼 마지막 난간이다.
 */
export const DEFAULT_SIDE_WIDTH = 380;
export const MIN_SIDE_WIDTH = 320;
export const MAX_SIDE_WIDTH = 2000;

/**
 * 대화에 반드시 남겨 두는 폭. 상한이 상수뿐이면 스레드·터미널이 대화를 폭 0 으로 밀어낼
 * 수 있고, 사람은 그것을 "채널이 사라졌다"로 읽는다 — 되돌릴 손잡이는 사라진 그 자리에
 * 있으니 빠져나올 길도 없다. 그래서 끌 수 있는 최대는 상수와 **남은 자리** 중 작은
 * 쪽이다(`PaneResizer`).
 *
 * 이 값이 지키는 것은 **되돌릴 수 있음**이지 편안함이 아니다. 200px 의 대화는 좁지만
 * 거기 있다는 것이 보이고 구분선을 다시 잡을 수 있다 — 편안한 폭이 얼마인지는 앉은
 * 사람이 끌어서 정한다. 그래서 320px 에서 내렸다: 스레드에 줄 자리를 우리가 쥐고 있을
 * 근거가 "대화도 넓어야 한다"는 우리 취향뿐이었다.
 *
 * **구분선마다 남길 자리가 다르다.** 스레드 구분선 왼쪽에는 대화만 있지만, 터미널
 * 구분선 왼쪽에는 대화**와 스레드**가 있다. 그래서 이 상수를 `PaneResizer` 가 직접
 * 읽지 않고 각 호출부가 자기 몫을 계산해 넘긴다 — 하나로 뭉치면 터미널을 끌 때 스레드의
 * `min-width` 와 부딪쳐 줄이 넘치고, 부모가 `overflow-hidden` 이라 그것이 조용히 잘린다.
 */
export const MIN_CHANNEL_WIDTH = 222;

/**
 * 오른쪽 패널(스레드·터미널)이 **실제로 커질 수 있는 상한**을 CSS 로 적는다.
 *
 * `MIN_CHANNEL_WIDTH` 는 지금까지 **끄는 순간에만** 지켜졌다(`PaneResizer.roomBound`).
 * 그런데 패널의 폭은 기기에 저장돼 다음에도 그 값으로 서고, 창은 그 사이에 좁아진다 —
 * 넓은 창에서 고른 608px(또는 끌어 둔 900px)이 반쪽 창에서 그대로 서면 `shrink-0` 인
 * 터미널이 대화를 폭 0 으로 밀어낸다. 사람에게는 *"채널 자체가 보이지 않는다"* 이고,
 * 되돌릴 손잡이(구분선)는 사라진 그 자리에 있으므로 빠져나올 길도 없다.
 * 그래서 약속을 **레이아웃 쪽에도** 적는다: 끌 때와 창이 줄 때가 같은 규칙을 따른다.
 *
 * `%` 는 flex 컨테이너(패널들이 선 가로줄)의 폭이라, 창 크기가 바뀌면 브라우저가 다시
 * 잰다 — `ResizeObserver` 를 새로 달지 않는 이유다. 세 겹인 이유는 각각 다른 것을 막는다:
 * - `calc(100% - reserve)` — 왼쪽 이웃의 몫을 남긴다(본래의 약속).
 * - `max(min…)` — 그 몫을 남기다 패널 자신이 못 쓸 만큼 좁아지지 않게 한다.
 * - `min(100%…)` — 그래도 **줄 밖으로는 나가지 않는다.** 이것이 없으면 아주 좁은 창에서
 *   패널의 오른쪽 끝(= 닫기 버튼)이 부모의 `overflow-hidden` 에 잘려 사라진다.
 */
export function paneMaxWidth(minWidth: number, reserveLeft: number): string {
  return `min(100%, max(${minWidth}px, calc(100% - ${reserveLeft}px)))`;
}

/**
 * 보냄 취소 창의 기본 길이(#223, 기본값은 #274 에서 0 으로). **0 이라 기본 동작은 즉시
 * 발송**이고, 되돌리기는 켜는 사람의 선택이다.
 *
 * 켜 두는 것을 기본으로 하지 않는 이유: 창이 늦추는 것은 잘못 보낸 그 한 통이 아니라
 * **모든 메시지**다. 잘못 보내는 일은 드물게 일어나므로, 항상 켜 두면 드문 실수 하나를 위해
 * 평소의 모든 대화가 창 길이만큼 밀린다. 값을 이미 고른 기기의 저장값은 이 기본값이 바뀌어도
 * 덮이지 않는다(`loadWindowMs`).
 */
export const DEFAULT_UNDO_SEND_MS = 0;
/** 이보다 길게 두면 자기가 보낸 것이 언제 나갈지 모르는 상태로 앉아 있게 된다. */
export const MAX_UNDO_SEND_MS = 30_000;

export const DEFAULT_PREFS: Prefs = {
  notifications: { enabled: true, mention: true, threadReply: true, dm: true, showPreview: true },
  sidebarWidth: 240,
  sidebarCollapsed: false,
  colorMode: 'system',
  locale: 'system',
  zoom: DEFAULT_ZOOM,
};

export const prefsStorage = {
  load(): Prefs {
    try {
      const raw = localStorage.getItem(KEY);
      if (!raw) return DEFAULT_PREFS;
      const parsed = JSON.parse(raw) as Partial<Prefs>;
      // 저장본을 그대로 쓰지 않고 기본값과 병합한다 — 없는 키를 undefined 로 두면
      // 나중에 추가된 설정이 기존 사용자에게 꺼진 채로 시작한다.
      return {
        notifications: { ...DEFAULT_PREFS.notifications, ...(parsed.notifications ?? {}) },
        sidebarWidth: parsed.sidebarWidth ?? DEFAULT_PREFS.sidebarWidth,
        sidebarCollapsed: parsed.sidebarCollapsed ?? DEFAULT_PREFS.sidebarCollapsed,
        colorMode: parsed.colorMode ?? DEFAULT_PREFS.colorMode,
        // `runnerAutoStart`(#250)는 저장본에 남아 있어도 읽지 않는다 — 앱은 러너를 띄우지 않는다.
        locale: parsed.locale ?? DEFAULT_PREFS.locale,
        // 배율만 `??` 로 끝내지 않는다 — 이 값은 웹뷰에 그대로 나가는 숫자라, 손으로
        // 고친 저장본이나 표 밖의 옛 값이 들어오면 화면이 읽을 수 없는 크기로 선다.
        // 그때 되돌릴 손잡이는 그 화면 안에 있으므로 빠져나올 길이 없다.
        zoom: normalizeZoom(parsed.zoom ?? DEFAULT_PREFS.zoom),
      };
    } catch {
      return DEFAULT_PREFS;
    }
  },
  save(p: Prefs): void {
    try { localStorage.setItem(KEY, JSON.stringify(p)); } catch { /* 저장 불가 환경 허용 */ }
  },
};

export const sidebarStorage = {
  loadWidth(): number {
    try {
      const raw = localStorage.getItem(SIDEBAR_WIDTH_KEY);
      if (!raw) return DEFAULT_PREFS.sidebarWidth;
      const parsed = parseInt(raw, 10);
      if (isNaN(parsed)) return DEFAULT_PREFS.sidebarWidth;
      return Math.max(MIN_SIDEBAR_WIDTH, Math.min(MAX_SIDEBAR_WIDTH, parsed));
    } catch {
      return DEFAULT_PREFS.sidebarWidth;
    }
  },
  saveWidth(width: number): void {
    try {
      const clamped = Math.max(MIN_SIDEBAR_WIDTH, Math.min(MAX_SIDEBAR_WIDTH, width));
      localStorage.setItem(SIDEBAR_WIDTH_KEY, String(clamped));
    } catch { /* 저장 불가 환경 허용 */ }
  },
  loadCollapsed(): boolean {
    try {
      const raw = localStorage.getItem(SIDEBAR_COLLAPSED_KEY);
      if (!raw) return DEFAULT_PREFS.sidebarCollapsed;
      return raw === 'true';
    } catch {
      return DEFAULT_PREFS.sidebarCollapsed;
    }
  },
  saveCollapsed(collapsed: boolean): void {
    try { localStorage.setItem(SIDEBAR_COLLAPSED_KEY, String(collapsed)); } catch { /* 저장 불가 환경 허용 */ }
  },
};

/**
 * 로그인 화면의 "Workspace URL" 칸이 처음에 보여 줄 값.
 *
 * 로그인에 **성공한** 주소만 적는다 — 틀린 주소로 실패한 시도까지 적으면 다음 기동에 그
 * 틀린 주소가 다시 채워진다. 세션 레지스트리(`session.ts`)에서 꺼내 쓰지 않는 이유: 로그아웃
 * 하면 그 항목이 지워지는데, 이 값이 가장 필요한 때가 바로 로그아웃 뒤 다시 들어올 때다.
 * 토큰이 아니라 주소뿐이라 키체인이 아니라 `localStorage` 에 둔다.
 *
 * 저장본이 없으면(이 기기에서 한 번도 로그인한 적이 없다) `DEFAULT_WORKSPACE_URL` 로 떨어진다 —
 * 같은 기계에서 서버를 띄운 self-host 첫 실행의 주소다.
 */
export const DEFAULT_WORKSPACE_URL = 'http://localhost:3400';

export const lastWorkspaceUrlStorage = {
  load(): string {
    try {
      const raw = localStorage.getItem(LAST_WORKSPACE_URL_KEY);
      return raw && raw.trim() !== '' ? raw : DEFAULT_WORKSPACE_URL;
    } catch {
      return DEFAULT_WORKSPACE_URL;
    }
  },
  save(url: string): void {
    const trimmed = url.trim();
    if (trimmed === '') return;
    try { localStorage.setItem(LAST_WORKSPACE_URL_KEY, trimmed); } catch { /* 저장 불가 환경 허용 */ }
  },
};

/**
 * 스레드·터미널 패널의 폭을 기기 로컬에 둔다.
 *
 * 읽을 때도 clamp 한다 — 상수를 나중에 좁히면 예전 기기에 남은 값이 범위 밖이 되는데,
 * 그것을 그대로 style 에 넘기면 다음 사람은 "clamp 이 왜 안 걸리나"를 드래그 코드에서
 * 찾는다. 깨진 값(NaN)은 기본값으로 되돌린다: `sidebarStorage` 와 같은 규약이다.
 */
const loadWidth = (key: string, fallback: number, min: number, max: number): number => {
  try {
    const raw = localStorage.getItem(key);
    if (raw === null) return fallback;
    const parsed = parseInt(raw, 10);
    if (isNaN(parsed)) return fallback;
    return Math.max(min, Math.min(max, parsed));
  } catch {
    return fallback;
  }
};

const saveWidth = (key: string, width: number, min: number, max: number): void => {
  try {
    localStorage.setItem(key, String(Math.max(min, Math.min(max, width))));
  } catch { /* 저장 불가 환경 허용 */ }
};

export const paneStorage = {
  loadThreadWidth(): number {
    return loadWidth(THREAD_WIDTH_KEY, DEFAULT_THREAD_WIDTH, MIN_THREAD_WIDTH, MAX_THREAD_WIDTH);
  },
  saveThreadWidth(width: number): void {
    saveWidth(THREAD_WIDTH_KEY, width, MIN_THREAD_WIDTH, MAX_THREAD_WIDTH);
  },
  loadTerminalWidth(): number {
    return loadWidth(TERMINAL_WIDTH_KEY, DEFAULT_TERMINAL_WIDTH, MIN_TERMINAL_WIDTH, MAX_TERMINAL_WIDTH);
  },
  saveTerminalWidth(width: number): void {
    saveWidth(TERMINAL_WIDTH_KEY, width, MIN_TERMINAL_WIDTH, MAX_TERMINAL_WIDTH);
  },
  loadSideWidth(): number {
    return loadWidth(SIDE_WIDTH_KEY, DEFAULT_SIDE_WIDTH, MIN_SIDE_WIDTH, MAX_SIDE_WIDTH);
  },
  saveSideWidth(width: number): void {
    saveWidth(SIDE_WIDTH_KEY, width, MIN_SIDE_WIDTH, MAX_SIDE_WIDTH);
  },
  /** `null` 은 "끈 적 없음" — 기본 폭(`PREVIEW_DEFAULT_CSS`)으로 선다. */
  loadPreviewWidth(): number | null {
    const w = loadWidth(PREVIEW_WIDTH_KEY, -1, -1, MAX_PREVIEW_WIDTH);
    return w < 0 ? null : Math.max(MIN_PREVIEW_WIDTH, w);
  },
  savePreviewWidth(width: number | null): void {
    if (width !== null) { saveWidth(PREVIEW_WIDTH_KEY, width, MIN_PREVIEW_WIDTH, MAX_PREVIEW_WIDTH); return; }
    try { localStorage.removeItem(PREVIEW_WIDTH_KEY); } catch { /* 저장 불가 환경 허용 */ }
  },
};

/**
 * 보냄 취소 창의 길이를 기기 로컬에 둔다(#223).
 *
 * 계정 설정이 아닌 이유: 얼마나 기다릴지는 이 기기에서 일하는 방식이다 — `design.md` 의
 * "값은 전부 기기 로컬이다" 가 그대로 적용된다. 같은 사람이 노트북에서는 창을 두고
 * 데스크톱에서는 끌 수 있어야 한다.
 *
 * **0 이면 창을 끈다** — 그때는 예전처럼 누른 즉시 나간다. 끄기를 별도 토글로 두지 않는
 * 이유는, 길이와 켜짐 여부가 한 값이면 "켜져 있는데 0초" 같은 모순 상태가 아예 없기
 * 때문이다.
 */
export const undoSendStorage = {
  loadWindowMs(): number {
    try {
      const raw = localStorage.getItem(UNDO_SEND_KEY);
      if (raw === null) return DEFAULT_UNDO_SEND_MS;
      const parsed = parseInt(raw, 10);
      // 깨진 값은 기본값으로 되돌린다 — NaN 을 그대로 setTimeout 에 넘기면 즉시 실행되어
      // 창이 조용히 사라진다(끈 것과 구분되지 않는다).
      if (isNaN(parsed)) return DEFAULT_UNDO_SEND_MS;
      return Math.max(0, Math.min(MAX_UNDO_SEND_MS, parsed));
    } catch {
      return DEFAULT_UNDO_SEND_MS;
    }
  },
  saveWindowMs(ms: number): void {
    try {
      const clamped = Math.max(0, Math.min(MAX_UNDO_SEND_MS, ms));
      localStorage.setItem(UNDO_SEND_KEY, String(clamped));
    } catch { /* 저장 불가 환경 허용 */ }
  },
};

/**
 * 미완성 초안을 기기 로컬에 보관한다(#184).
 *
 * `design.md` 가 "설정은 기기의 속성만 담는다"고 제한한 것은 **설정**이고 초안은 설정이
 * 아니다 — 사용자가 쓴 입력 자체다. 같은 매체를 쓰더라도 근거는 따로 세운다: 초안은
 * 그 기기에서 쓰다 만 글이므로 기기에 묶이는 것이 맞다.
 *
 * 이 저장소는 민감도에 따라 매체를 나눠 뒀다 — 세션 토큰은 **키체인**, 알림 토글은 기기
 * 로컬. 초안은 그 사이다: 토큰만큼 비밀은 아니지만 알림 토글과 달리 **사용자가 쓴 문장
 * 전체**다. 그래서 **로그아웃 시 전량 삭제**한다(`appStore.clearDrafts`). 계정이 사라진
 * 뒤에도 그 문장이 디스크에 남으면 `#92`(argv 노출)와 PAT 키체인 결정이 세운 기준과
 * 어긋난다.
 */
export const draftsStorage = {
  load(): Record<string, string> {
    try {
      const raw = localStorage.getItem(DRAFTS_KEY);
      if (!raw) return {};
      return JSON.parse(raw) as Record<string, string>;
    } catch {
      return {};
    }
  },
  save(drafts: Record<string, string>): void {
    try {
      if (Object.keys(drafts).length === 0) {
        localStorage.removeItem(DRAFTS_KEY);
      } else {
        localStorage.setItem(DRAFTS_KEY, JSON.stringify(drafts));
      }
    } catch { /* 저장 불가 환경 허용 */ }
  },
  clear(): void {
    try { localStorage.removeItem(DRAFTS_KEY); } catch { /* noop */ }
  },
};

/**
 * 커뮤니티·계정마다 **마지막으로 연 채널**을 기억한다(콜드 스타트 A안, 2026-10-06).
 *
 * 재시작 뒤 그 채널을 다시 열고, 첫 페이지를 기동 묶음과 **병렬로** 미리 받는다
 * (`Controller.start`). 담는 것은 채널 id 하나뿐이다 — 이름·본문은 싣지 않는다.
 *
 * 열쇠는 `scope`(서버 주소 + 계정 id)다. 같은 기기에서 두 커뮤니티·두 계정을 쓰면 각자의
 * 마지막 채널이 따로 남아야 하고, 한 계정의 채널 id 를 다른 서버에 물으면 404 만 난다.
 * 로그아웃하면 그 scope 의 값을 지운다(`Controller.clearLocal`) — 초안과 같은 수명이다.
 */
export const lastChannelStorage = {
  load(scope: string): string | null {
    try {
      const raw = localStorage.getItem(LAST_CHANNEL_KEY);
      if (!raw) return null;
      const map = JSON.parse(raw) as Record<string, unknown>;
      const id = map[scope];
      return typeof id === 'string' && id ? id : null;
    } catch {
      return null;
    }
  },
  save(scope: string, channelId: string): void {
    try {
      const raw = localStorage.getItem(LAST_CHANNEL_KEY);
      const map = (raw ? JSON.parse(raw) : {}) as Record<string, string>;
      if (map[scope] === channelId) return;
      map[scope] = channelId;
      localStorage.setItem(LAST_CHANNEL_KEY, JSON.stringify(map));
    } catch { /* 저장 불가 환경 허용 */ }
  },
  /** 모든 scope 를 지운다 — 전체 로그아웃(`sessionStore.clear()`)과 같은 수명. */
  clear(): void {
    try { localStorage.removeItem(LAST_CHANNEL_KEY); } catch { /* noop */ }
  },
  remove(scope: string): void {
    try {
      const raw = localStorage.getItem(LAST_CHANNEL_KEY);
      if (!raw) return;
      const map = JSON.parse(raw) as Record<string, string>;
      if (!(scope in map)) return;
      delete map[scope];
      if (Object.keys(map).length === 0) localStorage.removeItem(LAST_CHANNEL_KEY);
      else localStorage.setItem(LAST_CHANNEL_KEY, JSON.stringify(map));
    } catch { /* noop */ }
  },
};

/**
 * 이 기계를 **자동으로** 커뮤니티에 세운 적이 있는지 커뮤니티마다 기억한다(격리 C P8).
 *
 * 자동 등록은 커뮤니티마다 **한 번뿐**이다. 사람이 그 뒤에 이 기계를 뺐으면 다음 기동에 다시 세우지 않는다 —
 * 뺀 것이 그 사람의 뜻이다. 열쇠는 커뮤니티 주소(끝 슬래시를 뗀 값)이고 담는 것은 처음 표시한 시각뿐이다.
 * 로그아웃해도 지우지 않는다 — 계정이 아니라 이 기계의 사실이다.
 */
export const operatorAutoRegisteredStorage = {
  has(baseUrl: string): boolean {
    try {
      const raw = localStorage.getItem(AUTO_REGISTERED_KEY);
      if (!raw) return false;
      const map = JSON.parse(raw) as Record<string, unknown>;
      return typeof map[communityKeyOf(baseUrl)] === 'string';
    } catch {
      return false;
    }
  },
  mark(baseUrl: string): void {
    try {
      const raw = localStorage.getItem(AUTO_REGISTERED_KEY);
      const map = (raw ? JSON.parse(raw) : {}) as Record<string, string>;
      const key = communityKeyOf(baseUrl);
      if (key in map) return;
      map[key] = new Date().toISOString();
      localStorage.setItem(AUTO_REGISTERED_KEY, JSON.stringify(map));
    } catch { /* 저장 불가 환경 허용 */ }
  },
};

function communityKeyOf(baseUrl: string): string {
  return baseUrl.replace(/\/+$/, '');
}

/** 최근 간 곳 하나 — 채널이면 `c` 뿐이고, 스레드면 뿌리 글 id 가 `t` 에 같이 선다. */
export interface RecentPlace { c: string; t?: string }

/** 기억하는 최근 간 곳 수. 화면에는 이 중 지금 볼 수 있는 앞쪽 몇만 선다. */
export const RECENT_PLACES_MAX = 12;

/**
 * 커뮤니티·계정마다 **최근 간 곳**(⌘K 를 빈칸으로 열었을 때의 목록). 새것이 앞이다.
 *
 * 담는 것은 **id 뿐**이다 — 이름·제목·본문은 그릴 때 스토어에서 읽는다. 기기에 글이 남지 않고, 이름이
 * 바뀌거나 볼 수 없게 된 곳은 저절로 새 이름이 되거나 빠진다. 열쇠와 수명은 `lastChannelStorage` 와 같다.
 */
export const recentPlacesStorage = {
  load(scope: string): RecentPlace[] {
    try {
      const list = (JSON.parse(localStorage.getItem(RECENT_PLACES_KEY) ?? '{}') as Record<string, unknown>)[scope];
      if (!Array.isArray(list)) return [];
      return list.flatMap((p: Partial<RecentPlace> | null): RecentPlace[] =>
        !p || typeof p.c !== 'string' || !p.c ? []
          : typeof p.t === 'string' && p.t ? [{ c: p.c, t: p.t }] : [{ c: p.c }]);
    } catch {
      return [];
    }
  },
  push(scope: string, place: RecentPlace): void {
    try {
      const map = JSON.parse(localStorage.getItem(RECENT_PLACES_KEY) ?? '{}') as Record<string, RecentPlace[]>;
      const rest = recentPlacesStorage.load(scope).filter((p) => p.c !== place.c || p.t !== place.t);
      map[scope] = [place, ...rest].slice(0, RECENT_PLACES_MAX);
      localStorage.setItem(RECENT_PLACES_KEY, JSON.stringify(map));
    } catch { /* 저장 불가 환경 허용 */ }
  },
  remove(scope: string): void {
    try {
      const map = JSON.parse(localStorage.getItem(RECENT_PLACES_KEY) ?? '{}') as Record<string, unknown>;
      if (!(scope in map)) return;
      delete map[scope];
      if (Object.keys(map).length === 0) localStorage.removeItem(RECENT_PLACES_KEY);
      else localStorage.setItem(RECENT_PLACES_KEY, JSON.stringify(map));
    } catch { /* noop */ }
  },
  clear(): void {
    try { localStorage.removeItem(RECENT_PLACES_KEY); } catch { /* noop */ }
  },
};

/** `lastChannelStorage` 의 열쇠. 계정 id 가 비면(옛 단일 세션 이관분) 기억하지 않는다. */
export function lastChannelScope(baseUrl: string, accountId: string): string | null {
  return accountId ? `${baseUrl}|${accountId}` : null;
}

/** 이 기기에서 떠난 계정이 *어디를 봤나*를 지운다 — 마지막 채널과 최근 간 곳. 보관본에서 계정을 빼는 자리가 부른다. */
export function forgetPlaces(scope: string | null): void {
  if (!scope) return;
  lastChannelStorage.remove(scope);
  recentPlacesStorage.remove(scope);
}

/**
 * 스코프별 **멘션 고정**을 기기 로컬에 보관한다(#706).
 *
 * 초안과 **같은 매체·같은 수명**인 것이 요점이다. 고정은 "다음 줄도 이 상대를 부른다"는
 * 쓰다 만 입력의 일부다 — 초안만 살아 돌아오고 고정이 사라지면, 사람은 방금까지 부르던
 * 에이전트가 붙어 있다고 믿고 Enter 를 누르고 아무도 깨지 않는다.
 *
 * 로그아웃에서 초안과 함께 지운다(`appStore.clearStickyMentions`). 문장 자체는 아니지만
 * *누구와 이야기하던 자리인가*는 남는 사실이고, 계정이 사라진 뒤 그것만 디스크에 남을
 * 이유가 없다.
 */
export const stickyMentionsStorage = {
  load(): Record<string, string[]> {
    try {
      const raw = localStorage.getItem(STICKY_MENTIONS_KEY);
      if (!raw) return {};
      return JSON.parse(raw) as Record<string, string[]>;
    } catch {
      return {};
    }
  },
  save(sticky: Record<string, string[]>): void {
    try {
      if (Object.keys(sticky).length === 0) {
        localStorage.removeItem(STICKY_MENTIONS_KEY);
      } else {
        localStorage.setItem(STICKY_MENTIONS_KEY, JSON.stringify(sticky));
      }
    } catch { /* 저장 불가 환경 허용 */ }
  },
  clear(): void {
    try { localStorage.removeItem(STICKY_MENTIONS_KEY); } catch { /* noop */ }
  },
};

/**
 * 투영 띠의 "나중에"(UX ②). **꺼짐(`projection-unconfigured`)만** 이 기기에 남긴다 —
 * 꺼 둔 것은 사람이 알고 고른 상태일 수 있어 날마다 다시 띄우면 잡음이다. 멈춤·못 읽음은
 * 지금 벌어진 고장이라 남기지 않는다(스토어의 세션 닫기만 쓴다) — 그것까지 기억하면
 * "나중에" 가 곧 알림 끄기가 된다.
 */
const PROJECTION_SNOOZE_KEY = 'harkroom.projectionBanner.snoozed';
export const projectionBannerStorage = {
  isSnoozed(testid: string): boolean {
    try { return localStorage.getItem(PROJECTION_SNOOZE_KEY) === testid; } catch { return false; }
  },
  snooze(testid: string): void {
    try { localStorage.setItem(PROJECTION_SNOOZE_KEY, testid); } catch { /* 저장 불가 환경 허용 */ }
  },
};

const COMPOSER_TOOLBAR_KEY = 'harkroom.composerToolbar';

/**
 * 입력창 서식 도구줄을 켤지. 기본은 **끔** — 시안 6판에서 「Aa」 를 눌렀을 때만 서도록 바꿨다(그전에는 늘 켜져 있었다).
 * 켜거나 끄면 **이 기기에서** 기억한다(설정은 기기의 속성만 담는다 — `design.md`).
 */
export const composerToolbarStorage = {
  load(): boolean {
    try {
      return localStorage.getItem(COMPOSER_TOOLBAR_KEY) === 'on';
    } catch {
      return false;
    }
  },
  save(on: boolean): void {
    try {
      localStorage.setItem(COMPOSER_TOOLBAR_KEY, on ? 'on' : 'off');
    } catch { /* 저장 불가 환경 허용 */ }
  },
};
