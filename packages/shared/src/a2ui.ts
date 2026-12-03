/**
 * 메시지 `ui` 칸 — A2UI v1.0 선언형 그림 답의 **harkroom 카탈로그 v1**.
 *
 * 에이전트는 글 대신(정확히는 글과 함께) 컴포넌트 JSON 을 보내고, 데스크톱(React)·모바일(Flutter)이
 * 각자의 네이티브 컴포넌트로 그린다. 스크립트도 외부 fetch 도 없다 — 그릴 수 있는 것은 이 카탈로그에
 * 적힌 컴포넌트뿐이다.
 *
 * ## 계약은 세 조각이다
 *
 * 1. `a2ui/catalog.schema.json` — JSON Schema(2020-12). 모양·허용 컴포넌트·길이 상한. 서버(Rust)는
 *    이 파일을 그대로 읽어 검증한다(R1b).
 * 2. 이 파일의 `checkUiStructure` — 스키마로는 못 적는 규칙(id 중복·없는 자식·root·나무 모양·
 *    표 칸 수·한 surface).
 * 3. `a2ui/cases.json` — 받아야 할 것·거절해야 할 것과 그 **코드**. TS 시험이 이 표가 1·2 와 맞는지
 *    보고, 서버·렌더러 시험이 같은 표를 읽는다(`mentionCases.json` 과 같은 방식).
 *
 * 2 는 서버에서 한 번 더 구현된다. 갈라지면 데스크톱은 그리는데 서버는 거절하거나(그건 괜찮다)
 * 서버가 받았는데 렌더러가 죽는다(그건 안 된다). 그래서 거절 코드까지 표에 못 박는다.
 *
 * ## v1 에서 일부러 뺀 것
 *
 * - 데이터 바인딩(`{path}`)·`updateDataModel`·`deleteSurface` — 채팅 글은 한 번 쓰고 끝나는 정적 그림이다.
 * - 다른 카탈로그 섞기(`@catalogId`) — "카탈로그 밖 컴포넌트는 거절"을 한 줄로 지키려고.
 * - 색·간격·글꼴 — A2UI v1.0 도 theme 을 뺐다. 모양은 앱 테마가 정한다.
 * - 자유 입력(TextField)·클라이언트 함수(`functionCall`·`openUrl`) — 카탈로그에 없다.
 *
 * ## v2 에서 더한 것 — Button·ChoicePicker (R5)
 *
 * 누르면 그 그림을 그린 에이전트의 턴을 깨운다. 라벨은 리터럴 글자(≤40자, 제어·서식·bidi 글자 거절),
 * 값은 짧은 기계 낱말(`^[a-z0-9_-]{1,32}$`)뿐이다. `action`·`functionCall`·자식·바인딩·식 키는 스키마에
 * 아예 없어 거절된다. 에이전트가 받는 것은 클라이언트가 보낸 값이 아니라 서버가 저장된 `ui` 에서 다시 꺼낸
 * `{componentId, label, value}` 다. 서버 권한 카드(`message.ask`)를 대신하지 않는다.
 *
 * ## v3 에서 더한 것 — 서버 전용 컴포넌트 5개와 층(R5 카드 통합 B, Q0)
 *
 * 모든 카드(에이전트 버튼·ask·askBundle·계획 시작·권한/머지 거절/CI 무시)를 A2UI 트리로 그리려고
 * TextField·BundleRow·ScopeList·GrantButton·AccountSelect 를 스키마에 더했다. 스키마는 **모양**만 말하고,
 * **누가 어느 컴포넌트를 쓸 수 있나**는 층(`x-harkroom-tiers`)의 허용 목록이 정한다(security B1):
 *
 * - `agent` — 에이전트가 쓰는 모든 `ui`, 저장된 모든 `message.ui`. v2 의 6개 그대로다(시험이 못 박는다).
 * - `server_choice` — 서버가 ask·askBundle·계획판에서 읽을 때 짓는 트리(+TextField·BundleRow).
 * - `server_grant` — 서버가 권한·머지 거절·CI 무시 카드에서 짓는 트리(+ScopeList·GrantButton·AccountSelect).
 *
 * 층 검사는 스키마 **앞**이다: 크기 → 층(`unsupported`) → 스키마 → 구조. 그래서 에이전트 입구는 서버 전용
 * 컴포넌트의 모양이 맞든 틀리든 같은 코드로 거절되고, 렌더러는 서버 전용 컴포넌트의 스키마를 몰라도 된다.
 *
 * 누름 길은 (출처 도장, 컴포넌트) 쌍의 **닫힌 표**(`a2ui/press-routes.json`, B5①)다. 표에 없는 쌍은 아무것도
 * 하지 않는다. 도장은 서버가 계산하는 값이지 트리 안 값이 아니다.
 *
 * ## v5 에서 더한 것 — Checklist (에이전트 층)
 *
 * 사람이 하나씩 체크하는 목록. `title?`(≤200자)·`items`(1~20개, `{id, label}` — id 는 `^[a-z0-9_-]{1,32}$`,
 * label 1~200자)·`allowedClickers?`·`notify?`(`none` 기본 | `all_done`). 자식·바인딩·action 키는 없다.
 * 체크는 자기 길(✓)로 가므로 누름 길 표(`press-routes.json`)에 없고, 누르는 컴포넌트 개수(`too_many_actions`)에도
 * 세지 않는다. 구조 검사: 제목·항목 라벨은 버튼 라벨과 같은 금지 글자 표(`label_chars`), 항목 id 는 한 목록 안에서
 * 서로 달라야 한다(`duplicate_option` — 선택지 값 중복과 같은 코드). 에이전트 층은 이로써 7개다(시험이 못 박는다).
 *
 * ## v6 에서 더한 것 — Row (에이전트 층, A2UI v1.0 기본 카탈로그 Row 그대로)
 *
 * 표준 칸만 받는다: `children`(id 배열, 0~50개 — 템플릿 객체는 데이터 모델이 없어 스키마가 거절)·`justify`
 * (start 기본·center·end·spaceBetween·spaceAround·spaceEvenly·stretch)·`align`(start·center·end·stretch 기본).
 * 표준의 자식 쪽 칸 `weight`(양수)는 에이전트 층 컴포넌트 모두가 받는다(Row 직계 자식이 아니면 그림에 영향 없음).
 * 구조 검사는 Column 과 같다(children 로 나무를 이룬다). 그리는 규칙(줄바꿈)은 [`layoutA2uiRow`] 와
 * cases.json 의 `rowLayout` 이 정하고, 두 렌더러가 같은 표로 맞춘다. 에이전트 층은 이로써 8개다.
 *
 * ## v7 에서 더한 것 — Column 정렬·Divider·Card (에이전트 층, A2UI v1.0 기본 카탈로그 그대로)
 *
 * - Column 이 표준 `justify`·`align` 을 받는다(값과 기본은 Row 와 같다). 카드에는 고정 높이가 없어 `justify` 는
 *   늘어난 Row 칸 안에서만 뜻이 있고, `align` 은 자식을 가로로 어디 둘지 정한다.
 * - Divider: `axis`(horizontal 기본·vertical). 테마의 구분선 색 가는 줄.
 * - Card: 자식 하나(`child`, id 글자). 구조 검사는 `children` 과 똑같이 따라간다([`a2uiChildIds`]) — 부모 하나·
 *   고리·닿지 않음·깊이 8 이 그대로 걸린다. 그림은 테두리와 안쪽 여백뿐인 상자다(머리·표지·버튼 줄 없음) — 권한·머지
 *   카드처럼 보이지 않게. 서버 층(server_choice·server_grant)에는 넣지 않는다. 에이전트 층은 이로써 10개다.
 *
 * ## v8 에서 더한 것 — Image (에이전트 층, A2UI v1.0 기본 카탈로그 Image 에서 `url` 만 바꿈)
 *
 * 표준 `url` 대신 **첨부 id**(`attachmentId`, 소문자 uuid)만 받는다 — 외부 URL·`data:` 가 들어갈 칸이 없다.
 * 표준 `description`(대체 글, 1~200자)은 여기서 **필수**이고 라벨과 같은 금지 글자 표(`label_chars`)를 탄다.
 * `fit`(contain·cover·fill 기본·none·scaleDown)·`variant`(icon·avatar·smallFeature·mediumFeature 기본·largeFeature·header)는
 * 표준 값 그대로다. variant 마다 고정 상자([`A2UI_IMAGE_SIZES`], cases.json `imageSizes`)에 그려 그림이 늦게 와도
 * 줄 높이가 바뀌지 않는다.
 *
 * 첨부 참조는 모양만으론 못 본다 — **서버가 저장할 때** 그 id 가 같은 채널의 그림 첨부인지 본다(이 글의
 * attachmentIds 이거나 같은 채널의 살아 있는 글에 이미 붙은 것, 형식은 [`A2UI_IMAGE_CONTENT_TYPES`]).
 * 아니면 `ui_invalid`(reason `bad_image`). 렌더러는 기존 첨부 받기 길(로그인 세션·서명 URL)로만 바이트를 받는다.
 *
 * ## v9 에서 더한 것 — 기본 카탈로그의 나머지 표시·배치 6개 (에이전트 층)
 *
 * - List: 표준 `children`(id 배열 1~50, 템플릿 없음)·`direction`(vertical 기본·horizontal)·`align`(stretch 기본).
 *   가로 List 는 줄을 바꾸지 않고 옆으로 흐른다(줄바꿈은 Row 몫).
 * - Tabs: `tabs` 1~10개, 각각 글자 `title`(라벨 규칙)과 자식 id 하나 `child`. 탭 바꾸기는 보는 사람 화면 안에서만.
 * - Modal: `trigger`(제자리에 그리는 id, 누르면 열림)·`content`(안에 그리는 id). 열고 닫기는 로컬이고 서버로 가지 않는다.
 *   렌더러는 창 머리에 글쓴 에이전트를 적어 시스템·권한 창처럼 보이지 않게 한다.
 * - Icon: 표준 `name` 낱말(앱 자체 아이콘으로 그림) 또는 `{ svgPath }`(24×24 안에 글자색으로 그리는 path `d` —
 *   명령 글자·숫자만이라 URL·스크립트·스타일이 들어갈 수 없다).
 * - Video·AudioPlayer: Image 처럼 표준 `url`·`posterUrl` 대신 `attachmentId`·`posterAttachmentId`. 서버가 저장할 때
 *   같은 채널의 영상·소리 첨부인지([`A2UI_VIDEO_CONTENT_TYPES`]·[`A2UI_AUDIO_CONTENT_TYPES`]) 본다 — 아니면 `bad_media`
 *   (포스터는 `bad_image`). 렌더러는 첨부 길로만 받고 자동 재생하지 않는다.
 *
 * 자식 참조(List children·Tabs child·Modal trigger/content)는 [`a2uiChildIds`] 가 모두 내놓아 구조 검사(부모 하나·
 * 고리·닿지 않음·깊이)를 그대로 탄다. 에이전트 층은 이로써 17개다.
 */

/** createSurface 의 catalogId. 식별자일 뿐이라 이 URL 을 내려받지 않는다. */
export const HARKROOM_A2UI_CATALOG_ID =
  'https://github.com/izagood/harkroom/blob/main/packages/shared/a2ui/catalog.schema.json';

/** 카탈로그(스키마)가 모양을 아는 컴포넌트 전부. 누가 쓸 수 있나는 [`A2UI_TIERS`] 가 정한다. */
export const HARKROOM_A2UI_COMPONENTS = [
  'Column',
  'Text',
  'Table',
  'Stat',
  'Button',
  'ChoicePicker',
  'TextField',
  'BundleRow',
  'ScopeList',
  'GrantButton',
  'AccountSelect',
  'Checklist',
  'Row',
  'Divider',
  'Card',
  'Image',
  'List',
  'Tabs',
  'Modal',
  'Icon',
  'Video',
  'AudioPlayer',
] as const;

/** 에이전트 층 — 에이전트가 쓰는 `ui` 와 저장된 `message.ui` 는 언제나 이 층이다. 허용 목록(B1). */
export const A2UI_AGENT_COMPONENTS = [
  'Column',
  'Text',
  'Table',
  'Stat',
  'Button',
  'ChoicePicker',
  'Checklist',
  'Row',
  'Divider',
  'Card',
  'Image',
  'List',
  'Tabs',
  'Modal',
  'Icon',
  'Video',
  'AudioPlayer',
] as const;

export const A2UI_TIER_NAMES = ['agent', 'server_choice', 'server_grant'] as const;
export type A2uiTier = (typeof A2UI_TIER_NAMES)[number];

/** 층마다 쓸 수 있는 컴포넌트(스키마의 `x-harkroom-tiers` 와 같다 — 시험이 대조한다). 누적이 아니라 층마다 따로 적은 허용 목록이다. */
export const A2UI_TIERS: Readonly<Record<A2uiTier, readonly HarkroomA2uiComponentName[]>> = {
  agent: A2UI_AGENT_COMPONENTS,
  server_choice: ['Column', 'Text', 'Table', 'Stat', 'Button', 'ChoicePicker', 'TextField', 'BundleRow'],
  server_grant: ['Column', 'Text', 'Table', 'Stat', 'ScopeList', 'GrantButton', 'AccountSelect'],
};

/** GrantButton 의 `grant` — 리터럴 낱말만(레코드 id·URL·식 없음, B2). */
export const A2UI_GRANT_KINDS = ['approve', 'decline', 'reapprove', 'grant_7d', 'approve_once', 'approve_turn'] as const;
export type A2uiGrantKind = (typeof A2UI_GRANT_KINDS)[number];

/** 누르는(또는 라벨을 단 입력) 컴포넌트. 한 `ui` 에 몇 개까지 있을 수 있나·라벨 글자 규칙의 대상. */
export const HARKROOM_A2UI_ACTION_COMPONENTS = ['Button', 'ChoicePicker', 'TextField', 'GrantButton'] as const;
export const A2UI_MAX_ACTIONS = 10;

/**
 * 버튼·선택지 라벨에 못 넣는 글자 — 제어(Cc)·서식(Cf, 폭 없는 글자·bidi 제어 포함)·줄/문단 구분자.
 * 보이는 라벨과 실제 글자가 갈라지는 길(라벨 위장)을 막는다. 서버(Rust)·모바일(Dart)이 같은 표를 쓴다.
 * [시작, 끝] 닫힌 구간이다.
 */
export const A2UI_LABEL_FORBIDDEN: ReadonlyArray<readonly [number, number]> = [
  [0x0000, 0x001f],
  [0x007f, 0x009f],
  [0x00ad, 0x00ad],
  [0x0600, 0x0605],
  [0x061c, 0x061c],
  [0x06dd, 0x06dd],
  [0x070f, 0x070f],
  [0x0890, 0x0891],
  [0x08e2, 0x08e2],
  [0x180e, 0x180e],
  [0x200b, 0x200f],
  [0x2028, 0x202e],
  [0x2060, 0x2064],
  [0x2066, 0x206f],
  [0xfeff, 0xfeff],
  [0xfff9, 0xfffb],
  [0x110bd, 0x110bd],
  [0x110cd, 0x110cd],
  [0x13430, 0x1343f],
  [0x1bca0, 0x1bca3],
  [0x1d173, 0x1d17a],
  [0xe0001, 0xe0001],
  [0xe0020, 0xe007f],
];

/** 라벨이 못 넣는 글자를 품었나. */
export function hasForbiddenLabelChar(label: string): boolean {
  for (const ch of label) {
    const cp = ch.codePointAt(0) as number;
    if (A2UI_LABEL_FORBIDDEN.some(([a, b]) => cp >= a && cp <= b)) return true;
  }
  return false;
}
export type HarkroomA2uiComponentName = (typeof HARKROOM_A2UI_COMPONENTS)[number];

/** 그림의 시작점. A2UI 는 id 가 `root` 인 컴포넌트부터 그린다. */
export const A2UI_ROOT_ID = 'root';

/** Column 을 몇 겹까지 겹칠 수 있나. 채팅 안 그림이 그 이상 깊을 이유가 없다. */
export const A2UI_MAX_DEPTH = 8;

/**
 * `ui` 한 벌의 바이트 상한 — 간격 없는 JSON(`JSON.stringify`)의 UTF-8 길이. 스키마의 칸별 상한을 다 채우면
 * 수십 MB 가 스키마를 통과하므로, 서버는 스키마로 검증하기 **전에** 이것부터 본다. 표 하나·수치 몇 개짜리
 * 채팅 그림은 수 KB 다.
 */
export const A2UI_UI_MAX_BYTES = 65_536;

export interface A2uiComponent {
  grant?: A2uiGrantKind;
  item?: number;
  id: string;
  component: HarkroomA2uiComponentName;
  children?: string[];
  /** Card 의 자식 하나(v7). */
  child?: string;
  /** Divider 방향(v7). */
  axis?: A2uiDividerAxis;
  columns?: string[];
  rows?: A2uiCell[][];
  text?: string;
  spans?: A2uiSpan[];
  label?: string;
  value?: string;
  options?: { label: string; value: string }[];
  title?: string;
  items?: A2uiChecklistItem[];
  notify?: A2uiChecklistNotify;
  justify?: A2uiRowJustify;
  align?: A2uiRowAlign;
  weight?: number;
  /** Image 의 첨부 id(v8). */
  attachmentId?: string;
  /** Image 대체 글(v8, 필수). */
  description?: string;
  fit?: A2uiImageFit;
  variant?: A2uiImageVariant;
  /** List 방향(v9). */
  direction?: A2uiListDirection;
  /** Tabs 의 탭들(v9). */
  tabs?: A2uiTab[];
  /** Modal 의 여는 것·안 내용(v9). */
  trigger?: string;
  content?: string;
  /** Icon 이름(v9) — 표준 낱말 또는 path. */
  name?: A2uiIconName | { svgPath: string };
  /** Video 포스터 그림 첨부 id(v9). */
  posterAttachmentId?: string;
  [key: string]: unknown;
}

/** Image `fit`(v8, 표준 값 그대로 — CSS object-fit). 기본 `fill`. */
export const A2UI_IMAGE_FIT = ['contain', 'cover', 'fill', 'none', 'scaleDown'] as const;
export type A2uiImageFit = (typeof A2UI_IMAGE_FIT)[number];
/** Image `variant`(v8, 표준 값 그대로). 기본 `mediumFeature`. */
export const A2UI_IMAGE_VARIANT = ['icon', 'avatar', 'smallFeature', 'mediumFeature', 'largeFeature', 'header'] as const;
export type A2uiImageVariant = (typeof A2UI_IMAGE_VARIANT)[number];

/**
 * variant 마다 그리는 상자(v8, cases.json `imageSizes` 와 같다). `width: null` 은 칸 폭 전부(최대 폭은 `maxWidth`),
 * 높이는 언제나 고정 — 그림이 오기 전과 뒤의 줄 높이가 같다. 값은 A2UI web_core 기본(icon 24·avatar 40·smallFeature 100·
 * largeFeature 400·header 200)에서 채팅 카드 폭에 맞게 largeFeature 만 줄였다.
 */
export const A2UI_IMAGE_SIZES: Readonly<Record<A2uiImageVariant, { width: number; height: number; fluid?: boolean; round?: boolean }>> = {
  icon: { width: 24, height: 24 },
  avatar: { width: 40, height: 40, round: true },
  smallFeature: { width: 100, height: 100 },
  mediumFeature: { width: 360, height: 200, fluid: true },
  largeFeature: { width: 560, height: 320, fluid: true },
  header: { width: 560, height: 160, fluid: true },
};

/** 서버가 Image 로 받는 첨부 형식(v8). svg 는 넣지 않는다(문서라서). */
export const A2UI_IMAGE_CONTENT_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'] as const;

/** 그림 안 Image 가 가리키는 첨부 id 전부(서버 참조 검증·렌더러가 쓴다). */
export function a2uiImageAttachmentIds(components: readonly A2uiComponent[]): string[] {
  return components.filter((c) => c.component === 'Image' && typeof c.attachmentId === 'string').map((c) => c.attachmentId as string);
}

/** 서버가 Video 로 받는 첨부 형식(v9). */
export const A2UI_VIDEO_CONTENT_TYPES = ['video/mp4', 'video/webm', 'video/quicktime'] as const;
/** 서버가 AudioPlayer 로 받는 첨부 형식(v9). */
export const A2UI_AUDIO_CONTENT_TYPES = [
  'audio/mpeg',
  'audio/mp4',
  'audio/ogg',
  'audio/wav',
  'audio/x-wav',
  'audio/webm',
  'audio/aac',
  'audio/flac',
] as const;

/** 그림 안 Video·AudioPlayer 가 가리키는 첨부(v9). 포스터는 그림 첨부로 [`a2uiImageAttachmentIds`] 쪽이 아니라 여기 `poster` 로 따로 준다. */
export function a2uiMediaAttachmentRefs(
  components: readonly A2uiComponent[],
): { video: string[]; audio: string[]; poster: string[] } {
  const out = { video: [] as string[], audio: [] as string[], poster: [] as string[] };
  for (const c of components) {
    if (c.component === 'Video' && typeof c.attachmentId === 'string') out.video.push(c.attachmentId);
    if (c.component === 'Video' && typeof c.posterAttachmentId === 'string') out.poster.push(c.posterAttachmentId);
    if (c.component === 'AudioPlayer' && typeof c.attachmentId === 'string') out.audio.push(c.attachmentId);
  }
  return out;
}

/** List `direction`(v9, 표준 값 그대로). 기본 `vertical`. */
export const A2UI_LIST_DIRECTION = ['vertical', 'horizontal'] as const;
export type A2uiListDirection = (typeof A2UI_LIST_DIRECTION)[number];

/** Tabs 의 탭 하나(v9). */
export interface A2uiTab {
  title: string;
  child: string;
}

/** Icon 표준 이름(v9, A2UI v1.0 기본 카탈로그 그대로 59개). */
export const A2UI_ICON_NAMES = [
  'accountCircle',
  'add',
  'arrowBack',
  'arrowForward',
  'attachFile',
  'calendarToday',
  'call',
  'camera',
  'check',
  'close',
  'delete',
  'download',
  'edit',
  'event',
  'error',
  'fastForward',
  'favorite',
  'favoriteOff',
  'folder',
  'help',
  'home',
  'info',
  'locationOn',
  'lock',
  'lockOpen',
  'mail',
  'menu',
  'moreVert',
  'moreHoriz',
  'notificationsOff',
  'notifications',
  'pause',
  'payment',
  'person',
  'phone',
  'photo',
  'play',
  'print',
  'refresh',
  'rewind',
  'search',
  'send',
  'settings',
  'share',
  'shoppingCart',
  'skipNext',
  'skipPrevious',
  'star',
  'starHalf',
  'starOff',
  'stop',
  'upload',
  'visibility',
  'visibilityOff',
  'volumeDown',
  'volumeMute',
  'volumeOff',
  'volumeUp',
  'warning',
] as const;
export type A2uiIconName = (typeof A2UI_ICON_NAMES)[number];

/** Icon `svgPath` 에 쓸 수 있는 글자(v9) — path 명령·숫자·구분만. 스키마 pattern 과 같다. */
export const A2UI_ICON_SVG_PATH_RE = /^[MmLlHhVvCcSsQqTtAaZzEe0-9.,+\- ]+$/;

/** Divider `axis`(v7, 표준 값 그대로). 기본 `horizontal`. */
export const A2UI_DIVIDER_AXIS = ['horizontal', 'vertical'] as const;
export type A2uiDividerAxis = (typeof A2UI_DIVIDER_AXIS)[number];

/**
 * 컴포넌트의 자식 id — `children`(Column·Row·List) 다음에 `child`(Card, v7), `tabs[].child`(Tabs, v9),
 * `trigger`·`content`(Modal, v9). 구조 검사와 렌더러가 같은 순서로 따라간다.
 */
export function a2uiChildIds(
  c: Pick<A2uiComponent, 'children' | 'child' | 'tabs' | 'trigger' | 'content'> | undefined,
): string[] {
  if (!c) return [];
  const out = Array.isArray(c.children) ? [...c.children] : [];
  if (typeof c.child === 'string') out.push(c.child);
  if (Array.isArray(c.tabs)) for (const t of c.tabs) if (t && typeof t.child === 'string') out.push(t.child);
  if (typeof c.trigger === 'string') out.push(c.trigger);
  if (typeof c.content === 'string') out.push(c.content);
  return out;
}

/** Row·Column `justify`(v6·v7, 표준 값 그대로). 기본 `start`. */
export const A2UI_ROW_JUSTIFY = ['start', 'center', 'end', 'spaceBetween', 'spaceAround', 'spaceEvenly', 'stretch'] as const;
export type A2uiRowJustify = (typeof A2UI_ROW_JUSTIFY)[number];
/** Row·Column `align`(v6·v7, 표준 값 그대로). 기본 `stretch`. */
export const A2UI_ROW_ALIGN = ['start', 'center', 'end', 'stretch'] as const;
export type A2uiRowAlign = (typeof A2UI_ROW_ALIGN)[number];

/** Row 줄바꿈 간격(가로·세로). StatRow·card-grant-row 와 같다. */
export const A2UI_ROW_GAP = 8;

/** Row 자식 종류별 최소 폭(designer Row v1 2-3절, cases.json `rowLayout.minWidths` 와 같다). Table·Checklist 는 줄 전체. */
export const A2UI_ROW_MIN_WIDTHS = {
  desktop: { text: 96, metric: 140, status: 160, button: 0 },
  mobile: { text: 96, metric: 112, status: 160, button: 0 },
} as const;

/** 줄 나누기 입력 — 자식 하나. `content` 는 내용 한 줄 폭, `full` 이면 줄을 혼자 쓴다(weight 무시). */
export interface A2uiRowItem {
  min: number;
  content: number;
  weight?: number;
  full?: boolean;
}
export interface A2uiRowLine {
  /** 이 줄에 놓인 자식 index(원래 순서). */
  items: number[];
  widths: number[];
  /** 줄 안 왼쪽 끝에서의 위치. */
  xs: number[];
}

/**
 * Row 줄 나누기(designer Row v1 2-2절 = CSS flex-wrap). 데스크톱은 CSS 가 같은 규칙으로 그리고, 모바일은
 * 같은 식을 Dart 로 옮겨 그린다. 둘 다 cases.json 의 `rowLayout` 기대값으로 맞춘다.
 */
export function layoutA2uiRow(children: readonly A2uiRowItem[], line: number, justify: A2uiRowJustify = 'start', gap = A2UI_ROW_GAP): A2uiRowLine[] {
  const L = Math.max(0, line);
  const weightOf = (c: A2uiRowItem) => (c.full ? 0 : c.weight !== undefined && c.weight > 0 ? c.weight : justify === 'stretch' ? 1 : 0);
  const basisOf = (c: A2uiRowItem) => (c.full ? L : weightOf(c) > 0 ? Math.min(c.min, L) : Math.min(Math.max(c.content, c.min), L));
  const lines: number[][] = [];
  let cur: number[] = [];
  let used = 0;
  children.forEach((c, i) => {
    const b = basisOf(c);
    if (cur.length > 0 && used + gap + b > L) {
      lines.push(cur);
      cur = [];
      used = 0;
    }
    used += cur.length > 0 ? gap + b : b;
    cur.push(i);
  });
  if (cur.length > 0) lines.push(cur);
  return lines.map((items) => {
    const n = items.length;
    const widths = items.map((i) => basisOf(children[i] as A2uiRowItem));
    const free = Math.max(0, L - widths.reduce((a, b) => a + b, 0) - gap * (n - 1));
    const ws = items.map((i) => weightOf(children[i] as A2uiRowItem));
    const sumW = ws.reduce((a, b) => a + b, 0);
    let lead = 0;
    let extra = 0;
    if (sumW > 0) {
      items.forEach((_, k) => {
        widths[k] = (widths[k] as number) + (free * (ws[k] as number)) / sumW;
      });
    } else if (justify === 'center') lead = free / 2;
    else if (justify === 'end') lead = free;
    else if (justify === 'spaceBetween') extra = n > 1 ? free / (n - 1) : 0;
    else if (justify === 'spaceAround') {
      extra = free / n;
      lead = extra / 2;
    } else if (justify === 'spaceEvenly') {
      extra = free / (n + 1);
      lead = extra;
    }
    const xs: number[] = [];
    let x = lead;
    widths.forEach((w) => {
      xs.push(x);
      x += w + gap + extra;
    });
    return { items, widths, xs };
  });
}

/** Checklist 한 항목(v5). `id` 는 한 목록 안에서 서로 다르다(`duplicate_option`). */
export interface A2uiChecklistItem {
  id: string;
  label: string;
}
/** Checklist 를 다 체크했을 때 그린 에이전트를 깨우나(v5). 기본 `none`. */
export type A2uiChecklistNotify = 'none' | 'all_done';

/** 표 칸 — 글자·수 또는 링크 칸 `{text, href}`(v4). */
export type A2uiCell = string | number | A2uiLink;
export interface A2uiLink {
  text: string;
  href: string;
}
/** Text 의 `spans` 한 조각 — `href` 가 있으면 인라인 링크다(v4). */
export interface A2uiSpan {
  text: string;
  href?: string;
}

/**
 * 링크 목적지(v4) — 허용 스킴은 `https://` 와 `harkroom://` 둘뿐이다. 스키마가 스킴을 거르고, 여기서 모양을 본다.
 *
 * - `https://<host>[:port][/…]` — 시스템 브라우저로 연다. 렌더러는 링크 옆에 **목적지 host 를 늘 보인다**(보이는
 *   글자와 목적지가 갈라지는 길). userinfo(`@`)·빈 host·host 밖 글자는 거절한다 — `https://good.example.com@evil.example.net` 꼴.
 * - `harkroom://message/<uuid>` · `harkroom://plan/<스레드 uuid>[/<단계 id>]` — 앱 안에서 연다. 그 밖 경로는 거절.
 *
 * 서버(Rust)·모바일(Dart)이 같은 규칙을 쓴다(cases.json 의 `bad_link`). 렌더러도 그리기 전에 다시 부른다 —
 * `null` 이면 링크 없이 글자만 그린다.
 */
export type A2uiHref =
  | { kind: 'https'; href: string; host: string }
  | { kind: 'message'; href: string; messageId: string }
  | { kind: 'plan'; href: string; threadRootId: string; stepId?: string };

const UUID_RE = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}';
const HARKROOM_MESSAGE_RE = new RegExp(`^harkroom://message/(${UUID_RE})$`);
const HARKROOM_PLAN_RE = new RegExp(`^harkroom://plan/(${UUID_RE})(?:/(s[1-9][0-9]{0,3}))?$`);
const HTTPS_RE = /^https:\/\/([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*)(?::[0-9]{1,5})?(?:[/?#][!-~]*)?$/i;
export const A2UI_HREF_MAX = 2000;

export function parseA2uiHref(href: unknown): A2uiHref | null {
  if (typeof href !== 'string' || href.length > A2UI_HREF_MAX) return null;
  if (!/^[!-~]+$/.test(href)) return null;
  const m = HARKROOM_MESSAGE_RE.exec(href);
  if (m) return { kind: 'message', href, messageId: m[1] as string };
  const p = HARKROOM_PLAN_RE.exec(href);
  if (p) return p[2] ? { kind: 'plan', href, threadRootId: p[1] as string, stepId: p[2] } : { kind: 'plan', href, threadRootId: p[1] as string };
  const h = HTTPS_RE.exec(href);
  if (h) return { kind: 'https', href, host: (h[1] as string).toLowerCase() };
  return null;
}

/** 컴포넌트 하나에 든 링크 `{text, href}` 전부(Text 의 spans·Table 칸). */
export function a2uiLinksOf(c: A2uiComponent): A2uiLink[] {
  const out: A2uiLink[] = [];
  if (c.component === 'Text') {
    for (const sp of c.spans ?? []) if (sp.href !== undefined) out.push({ text: sp.text, href: sp.href });
  } else if (c.component === 'Table') {
    for (const row of c.rows ?? []) for (const cell of row) if (cell !== null && typeof cell === 'object') out.push(cell);
  }
  return out;
}

export type HarkroomUiPayload = [
  { version: '1.0'; createSurface: { surfaceId: string; catalogId: string } },
  { version: '1.0'; updateComponents: { surfaceId: string; components: A2uiComponent[] } },
];

/**
 * 스키마 뒤에 보는 규칙의 거절 코드. 서버가 사람·에이전트에게 돌려주는 코드와 같은 낱말을 쓴다.
 * `schema` 는 스키마 단계의 거절이다(어느 자리가 틀렸는지는 검증기마다 말이 달라 표에 싣지 않는다).
 */
export type UiRejectCode =
  | 'too_large'
  | 'unsupported'
  | 'schema'
  | 'surface_mismatch'
  | 'duplicate_id'
  | 'no_root'
  | 'unknown_child'
  | 'shared_child'
  | 'root_is_child'
  | 'unreachable'
  | 'too_deep'
  | 'table_row_width'
  | 'too_many_actions'
  | 'label_chars'
  | 'duplicate_option'
  | 'bad_link'
  /** v8 — 서버만 낸다(저장 때 첨부 참조 검증). 모양 검사(이 파일)는 이 코드를 내지 않는다. */
  | 'bad_image'
  | 'bad_media';

export type UiCheck = { ok: true } | { ok: false; code: UiRejectCode; id?: string };

/**
 * 바이트 상한. 검증 순서는 크기 → 스키마 → `checkUiStructure` 다(cases.json 의 `too_large` 코드).
 * 서버는 같은 값을 `serde_json::to_vec` 길이로 잰다 — 둘 다 간격 없이 쓰고 한글 등은 이스케이프하지 않는다.
 */
export function checkUiSize(ui: unknown): UiCheck {
  const bytes = new TextEncoder().encode(JSON.stringify(ui) ?? '').length;
  return bytes > A2UI_UI_MAX_BYTES ? { ok: false, code: 'too_large' } : { ok: true };
}

/**
 * 층 검사(B1) — 크기 다음, 스키마 **앞**. 카탈로그가 아는 컴포넌트인데 이 층의 허용 목록에 없으면
 * `unsupported`(그 컴포넌트 id). 카탈로그 밖 이름·모양이 틀린 값은 여기서 건드리지 않고 스키마가 거절한다.
 * 스키마를 안 거친 값에 부르므로 모양을 하나도 믿지 않는다.
 */
export function checkUiTier(ui: unknown, tier: A2uiTier): UiCheck {
  const allowed: readonly string[] = A2UI_TIERS[tier];
  const catalog: readonly string[] = HARKROOM_A2UI_COMPONENTS;
  const comps = Array.isArray(ui) ? (ui[1] as { updateComponents?: { components?: unknown } } | undefined)?.updateComponents?.components : undefined;
  if (!Array.isArray(comps)) return { ok: true };
  for (const c of comps) {
    if (c === null || typeof c !== 'object') continue;
    const name = (c as { component?: unknown }).component;
    if (typeof name !== 'string' || !catalog.includes(name) || allowed.includes(name)) continue;
    const id = (c as { id?: unknown }).id;
    return typeof id === 'string' ? { ok: false, code: 'unsupported', id } : { ok: false, code: 'unsupported' };
  }
  return { ok: true };
}

/** 출처 도장 — 서버가 계산한다(트리 안 값이 아니다). 누름 길 표의 열쇠 반쪽. */
export type A2uiOrigin = A2uiTier;

export type A2uiPressRoute = 'ui_action' | 'ask_answer' | 'plan_start' | 'open_bundle_source' | 'grant_decision';

/**
 * 누름 길 표(B5①) — `a2ui/press-routes.json` 의 `routes` 와 같다(시험이 대조한다). 닫힌 표다.
 * 컴포넌트 이름만으로 길을 정하지 않는다: ChoicePicker 는 agent 에서 ui_action, server_choice 에서 ask_answer 다.
 */
export const A2UI_PRESS_ROUTES: ReadonlyArray<{ origin: A2uiOrigin; component: HarkroomA2uiComponentName; route: A2uiPressRoute }> = [
  { origin: 'agent', component: 'Button', route: 'ui_action' },
  { origin: 'agent', component: 'ChoicePicker', route: 'ui_action' },
  { origin: 'server_choice', component: 'ChoicePicker', route: 'ask_answer' },
  { origin: 'server_choice', component: 'TextField', route: 'ask_answer' },
  { origin: 'server_choice', component: 'Button', route: 'plan_start' },
  { origin: 'server_choice', component: 'BundleRow', route: 'open_bundle_source' },
  { origin: 'server_grant', component: 'GrantButton', route: 'grant_decision' },
];

/** GrantButton `grant` → 지금의 사람 세션 라우트 이름. 레코드 id·head 는 같은 글의 meta 에서 읽는다(B2). */
export const A2UI_GRANT_ROUTES: Readonly<Record<A2uiGrantKind, string>> = {
  approve: 'grant_approve',
  decline: 'grant_decline',
  reapprove: 'grant_reapprove',
  grant_7d: 'merge_denial_grant',
  approve_once: 'permission_approve_once',
  approve_turn: 'grant_approve_turn',
};

/**
 * 누름 길 찾기. 표에 없는 쌍은 `null` — 부르는 쪽은 **아무것도 하지 않는다**(요청도 대체 길도 없음).
 * 값은 문자열 비교로만 본다(객체 열쇠 조회가 아니라서 `__proto__` 같은 값이 원형을 타지 않는다).
 */
export function pressRoute(origin: string, component: string): A2uiPressRoute | null {
  return A2UI_PRESS_ROUTES.find((r) => r.origin === origin && r.component === component)?.route ?? null;
}

/**
 * 스키마를 **통과한** payload 의 구조 규칙을 본다. 스키마를 안 거친 값에 부르면 결과는 뜻이 없다.
 *
 * 순서가 곧 우선순위다 — 표(cases.json)의 코드가 하나로 정해지게 첫 위반에서 멈춘다.
 * 서버 구현도 같은 순서로 본다.
 */
export function checkUiStructure(payload: HarkroomUiPayload): UiCheck {
  const [create, update] = payload;
  if (create.createSurface.surfaceId !== update.updateComponents.surfaceId) {
    return { ok: false, code: 'surface_mismatch' };
  }

  const components = update.updateComponents.components;
  const byId = new Map<string, A2uiComponent>();
  for (const c of components) {
    if (byId.has(c.id)) return { ok: false, code: 'duplicate_id', id: c.id };
    byId.set(c.id, c);
  }
  if (!byId.has(A2UI_ROOT_ID)) return { ok: false, code: 'no_root' };

  // 부모는 하나뿐이어야 한다(나무). 그래야 한 컴포넌트가 두 자리에 그려지지 않고 고리도 생기지 않는다.
  const parentOf = new Map<string, string>();
  for (const c of components) {
    for (const child of a2uiChildIds(c)) {
      if (!byId.has(child)) return { ok: false, code: 'unknown_child', id: child };
      if (child === A2UI_ROOT_ID) return { ok: false, code: 'root_is_child', id: c.id };
      if (parentOf.has(child)) return { ok: false, code: 'shared_child', id: child };
      parentOf.set(child, c.id);
    }
  }

  // root 에서 닿지 않는 컴포넌트는 그려지지 않는다 — 조용히 버리지 말고 거절한다.
  // 부모가 하나뿐이고 root 는 자식이 아니므로, root 에서 닿지 않는 것은 고리 안에 있거나 고아다.
  const depthOf = new Map<string, number>([[A2UI_ROOT_ID, 1]]);
  const queue = [A2UI_ROOT_ID];
  while (queue.length > 0) {
    const id = queue.shift() as string;
    const depth = depthOf.get(id) as number;
    if (depth > A2UI_MAX_DEPTH) return { ok: false, code: 'too_deep', id };
    for (const child of a2uiChildIds(byId.get(id))) {
      depthOf.set(child, depth + 1);
      queue.push(child);
    }
  }
  for (const c of components) {
    if (!depthOf.has(c.id)) return { ok: false, code: 'unreachable', id: c.id };
  }

  for (const c of components) {
    if (c.component !== 'Table') continue;
    const width = c.columns?.length ?? 0;
    if ((c.rows ?? []).some((row) => row.length !== width)) {
      return { ok: false, code: 'table_row_width', id: c.id };
    }
  }

  // v2 누르는 컴포넌트(R5). 개수 → 라벨 글자 → 선택지 값 중복 순서.
  const actions = components.filter((c) => (HARKROOM_A2UI_ACTION_COMPONENTS as readonly string[]).includes(c.component));
  if (actions.length > A2UI_MAX_ACTIONS) return { ok: false, code: 'too_many_actions' };
  for (const c of actions) {
    const labels = [c.label, ...(c.options ?? []).map((o) => o.label)].filter((l): l is string => typeof l === 'string');
    if (labels.some(hasForbiddenLabelChar)) return { ok: false, code: 'label_chars', id: c.id };
  }
  for (const c of actions) {
    const values = (c.options ?? []).map((o) => o.value);
    if (new Set(values).size !== values.length) return { ok: false, code: 'duplicate_option', id: c.id };
  }

  // v4 링크. 목적지 모양 → 보이는 글자(라벨과 같은 금지 글자) 순서.
  for (const c of components) {
    for (const l of a2uiLinksOf(c)) {
      if (parseA2uiHref(l.href) === null) return { ok: false, code: 'bad_link', id: c.id };
      if (hasForbiddenLabelChar(l.text)) return { ok: false, code: 'label_chars', id: c.id };
    }
    // spans 는 한 문단으로 그린다 — 링크 아닌 조각의 bidi 글자가 뒤 링크·host 표시를 뒤집지 못하게 모든 조각에 건다.
    if (c.component === 'Text' && (c.spans ?? []).some((sp) => hasForbiddenLabelChar(sp.text))) {
      return { ok: false, code: 'label_chars', id: c.id };
    }
  }

  // v5 Checklist. 제목·항목 라벨 글자(label_chars) → 항목 id 중복(duplicate_option) 순서. 누르는 컴포넌트가 아니라 개수에 세지 않는다.
  const checklists = components.filter((c) => c.component === 'Checklist');
  for (const c of checklists) {
    const labels = [c.title, ...(c.items ?? []).map((i) => i.label)].filter((l): l is string => typeof l === 'string');
    if (labels.some(hasForbiddenLabelChar)) return { ok: false, code: 'label_chars', id: c.id };
  }
  for (const c of checklists) {
    const ids = (c.items ?? []).map((i) => i.id);
    if (new Set(ids).size !== ids.length) return { ok: false, code: 'duplicate_option', id: c.id };
  }

  // v8 Image·v9 Video·AudioPlayer. 대체 글은 라벨과 같은 금지 글자 표(label_chars). 첨부 참조는 서버가 저장 때 본다.
  for (const c of components) {
    const described = c.component === 'Image' || c.component === 'Video' || c.component === 'AudioPlayer';
    if (described && typeof c.description === 'string' && hasForbiddenLabelChar(c.description)) {
      return { ok: false, code: 'label_chars', id: c.id };
    }
  }

  // v9 Tabs 제목(label_chars).
  for (const c of components) {
    if (c.component === 'Tabs' && (c.tabs ?? []).some((t) => typeof t.title === 'string' && hasForbiddenLabelChar(t.title))) {
      return { ok: false, code: 'label_chars', id: c.id };
    }
  }

  return { ok: true };
}
