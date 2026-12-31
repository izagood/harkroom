//! 메시지 `ui` 칸(A2UI v1.0 선언형 그림 답) 검증 — harkroom 카탈로그 v2(v1 + Button·ChoicePicker, R5).
//!
//! 계약 원본은 `packages/shared` 에 있다: `a2ui/catalog.schema.json`(모양·상한), `src/a2ui.ts`
//! (`checkUiSize`·`checkUiStructure`), `a2ui/cases.json`(받을 것·거절할 것과 그 코드). 여기는 그 셋을
//! Rust 로 옮긴 것이고, 시험이 **같은 cases.json** 을 돌려 ajv(TS)와 갈라지지 않는지 본다.
//!
//! 순서가 곧 우선순위다: 바이트 상한 → 스키마 → 구조. 첫 위반에서 멈춘다(코드가 하나로 정해지게).
//! 바이트 상한을 먼저 보는 까닭: 스키마의 칸별 상한(컴포넌트 100 × 표 2,400칸 × 500자)을 다 채우면
//! 수십 MB 가 스키마를 통과한다 — 그 크기를 끝까지 걷기 전에 자른다.
//!
//! 스키마는 JSON Schema 검증기 크레이트 대신 손으로 옮겼다(새 의존성 없음). 손 포팅이 스키마와
//! 어긋나는 것은 시험 둘이 잡는다 — cases.json 전부, 그리고 상한 숫자·컴포넌트 목록을 스키마 파일에서
//! 읽어 아래 상수와 대조하는 것.
//!
//! 글자 수(`maxLength`)는 ajv 처럼 유니코드 코드 포인트로 센다(`chars().count()`).
//!
//! 카탈로그 v3(R5 카드 통합 B, Q0): 스키마는 서버 전용 컴포넌트 5개(TextField·BundleRow·ScopeList·GrantButton·
//! AccountSelect)의 모양도 안다. **누가 어느 컴포넌트를 쓰나는 층 허용 목록**([`UiTier`], 스키마의
//! `x-harkroom-tiers`)이 정하고, 층 검사는 스키마 **앞**이다(security B1): 크기 → 층(`unsupported`) → 스키마 → 구조.
//! 에이전트 입구([`check_ui`]·[`check_ui_for`])는 언제나 [`UiTier::Agent`] 다. 누름 길 표(B5①)는 [`press_route`].
//!
//! 카탈로그 v4(링크): Text `spans`·Table 링크 칸 `{text, href}`. 목적지는 `https://`·`harkroom://` 만, 모양은 [`href_ok`](`bad_link`).
//!
//! 카탈로그 v5(Checklist, 에이전트 층만): `title?`·`items`(1~20, `{id, label}`)·`allowedClickers?`·`notify?`.
//! 누르는 컴포넌트가 아니다 — [`ACTION_COMPONENTS`]·누름 길 표에 없고 `too_many_actions` 에 세지 않는다.
//! 구조: 제목·항목 라벨 `label_chars` → 항목 id 중복 `duplicate_option`.
//!
//! 카탈로그 v6(Row, 에이전트 층만): A2UI v1.0 기본 카탈로그 Row 의 표준 칸 그대로 — `children`(0~50)·`justify`·`align`.
//! 표준의 자식 쪽 칸 `weight`(0 초과 ≤100)는 에이전트 층 컴포넌트 모두가 받는다([`component_ok`] 에서 먼저 본다).
//! 구조는 Column 과 같다(children 로 나무를 이룬다).
//!
//! 카탈로그 v7(에이전트 층만, A2UI v1.0 기본 카탈로그 그대로): Column 이 표준 `justify`·`align`(Row 와 같은 값)을 받고,
//! Divider(`axis` horizontal·vertical)와 Card(자식 하나 `child`)를 더한다. Card 의 `child` 는 구조 검사에서
//! `children` 과 똑같이 따라간다(부모 하나·고리·닿지 않음·깊이).
//!
//! 카탈로그 v8(에이전트 층만): A2UI v1.0 기본 카탈로그 Image 에서 `url` 대신 `attachmentId`(소문자 uuid)만 받는다.
//! 표준 `description`(대체 글)은 필수이고 `label_chars` 를 탄다. `fit`·`variant` 는 표준 값 그대로.
//! 첨부 참조(같은 채널의 그림 첨부인가)는 모양 검사가 아니라 저장 때 DB 를 보고 판정한다([`image_attachment_ids`] →
//! `msg_post`, 거절 `bad_image`).
//!
//! 카탈로그 v9(에이전트 층만): 기본 카탈로그의 나머지 표시·배치 6개 — List(`children`·`direction`·`align`),
//! Tabs(`tabs` 1~10개, 제목 + 자식 하나), Modal(`trigger`·`content`, 열기는 로컬), Icon(표준 이름 또는 `{svgPath}`
//! path 글자만), Video·AudioPlayer(`url` 대신 `attachmentId`, Video 포스터는 `posterAttachmentId`). 자식 참조는
//! 구조 검사가 `children` 처럼 따라간다. 첨부 참조는 저장 때 DB 로 본다([`media_attachment_refs`], 거절 `bad_media`).
//!
//! 카탈로그 v10(입력·바인딩·함수): 에이전트 층에 입력 4개(CheckBox·TextField·DateTimeInput·Slider, 값은 `{path}` 바인딩 필수)를
//! 더한다. 바인딩 경로는 `^(/[A-Za-z0-9_-]{1,32}){1,4}$`(`bad_binding`). 함수는 닫힌 14개([`FUNCTIONS`], 인자 닫힘, 깊이 ≤4,
//! 놓인 자리 — checks·Text.text·Button action — 에 맞아야 한다, `bad_function`). Button 은 `context`(키 → 같은 나무 입력의
//! 값 경로, `unbound_context`)·`action`(openUrl 링크, 서버로 누르지 않는다)·`checks` 를 받는다. 선택 셋째 메시지
//! `updateDataModel`(경로 "/", 객체, 8 KiB·깊이 4·배열 없음, `bad_data_model`). 입력 ≤20(`too_many_inputs`), 입력 모양 규칙
//! `bad_input`. 데이터는 보는 쪽 화면에만 있고 서버로는 버튼 누름의 `values` 로만 돌아온다([`input_value_ok`] 로 다시 본다).

use serde_json::{Map, Value};

/// createSurface 의 catalogId. 식별자일 뿐이라 내려받지 않는다.
pub const CATALOG_ID: &str =
    "https://github.com/izagood/harkroom/blob/main/packages/shared/a2ui/catalog.schema.json";
/// 간격 없는 JSON 의 UTF-8 바이트 상한(shared `A2UI_UI_MAX_BYTES`).
pub const UI_MAX_BYTES: usize = 65_536;
/// 카탈로그(스키마)가 모양을 아는 컴포넌트 전부. 누가 쓰나는 [`UiTier::allowed`].
pub const COMPONENTS: [&str; 25] = [
    "Column",
    "Text",
    "Table",
    "Stat",
    "Button",
    "ChoicePicker",
    "TextField",
    "BundleRow",
    "ScopeList",
    "GrantButton",
    "AccountSelect",
    "Checklist",
    "Row",
    "Divider",
    "Card",
    "Image",
    "List",
    "Tabs",
    "Modal",
    "Icon",
    "Video",
    "AudioPlayer",
    "CheckBox",
    "DateTimeInput",
    "Slider",
];
/// 에이전트 층 — 에이전트가 쓰는 `ui`, 저장된 `message.ui`. 허용 목록이다(B1). 늘리는 것은 보안 결정이다.
pub const AGENT_COMPONENTS: [&str; 21] = [
    "Column",
    "Text",
    "Table",
    "Stat",
    "Button",
    "ChoicePicker",
    "Checklist",
    "Row",
    "Divider",
    "Card",
    "Image",
    "List",
    "Tabs",
    "Modal",
    "Icon",
    "Video",
    "AudioPlayer",
    "CheckBox",
    "TextField",
    "DateTimeInput",
    "Slider",
];
const SERVER_CHOICE_COMPONENTS: [&str; 8] = [
    "Column",
    "Text",
    "Table",
    "Stat",
    "Button",
    "ChoicePicker",
    "TextField",
    "BundleRow",
];
const SERVER_GRANT_COMPONENTS: [&str; 7] = [
    "Column",
    "Text",
    "Table",
    "Stat",
    "ScopeList",
    "GrantButton",
    "AccountSelect",
];
/// 누르는(또는 라벨을 단 입력) 컴포넌트 — 개수 상한·라벨 글자 규칙의 대상. v2 의 Button·ChoicePicker 는
/// 서버 권한 카드를 대신하지 않고, 누르면 그린 에이전트 턴을 깨울 뿐이다.
pub const ACTION_COMPONENTS: [&str; 4] = ["Button", "ChoicePicker", "TextField", "GrantButton"];
/// GrantButton 의 `grant` — 리터럴 낱말만(레코드 id·URL·식 없음, security B2).
pub const GRANT_KINDS: [&str; 6] = [
    "approve",
    "decline",
    "reapprove",
    "grant_7d",
    "approve_once",
    "approve_turn",
];
const SCOPE_FIELDS: [&str; 7] = [
    "repo", "pr", "head", "rule", "account", "channel", "expires",
];
const TEXT_FIELD_PLACEHOLDER_MAX: usize = 80;
const BUNDLE_ITEM_MAX: u64 = 49;
const SCOPE_ROWS_MAX: usize = 12;
const CHECKLIST_ITEMS_MIN: usize = 1;
const CHECKLIST_ITEMS_MAX: usize = 20;
const CHECKLIST_LABEL_MAX: usize = 200;
const CHECKLIST_NOTIFY: [&str; 2] = ["none", "all_done"];
/// v6 Row 표준 값(A2UI v1.0 기본 카탈로그).
const ROW_JUSTIFY: [&str; 7] = [
    "start",
    "center",
    "end",
    "spaceBetween",
    "spaceAround",
    "spaceEvenly",
    "stretch",
];
const ROW_ALIGN: [&str; 4] = ["start", "center", "end", "stretch"];
/// v7 Divider `axis` 표준 값.
const DIVIDER_AXIS: [&str; 2] = ["horizontal", "vertical"];
/// v8 Image `fit`·`variant` 표준 값.
const IMAGE_FIT: [&str; 5] = ["contain", "cover", "fill", "none", "scaleDown"];
const IMAGE_VARIANT: [&str; 6] = [
    "icon",
    "avatar",
    "smallFeature",
    "mediumFeature",
    "largeFeature",
    "header",
];
/// v8 Image 대체 글 상한(스키마 `$defs.Image.properties.description.maxLength`).
const IMAGE_DESCRIPTION_MAX: usize = 200;
/// v8 서버가 Image 로 받는 첨부 형식(shared `A2UI_IMAGE_CONTENT_TYPES`). svg 는 문서라서 뺀다.
pub const IMAGE_CONTENT_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
/// v9 List `direction` 표준 값.
const LIST_DIRECTION: [&str; 2] = ["vertical", "horizontal"];
/// v9 Tabs 탭 수 상한.
const TABS_MAX: usize = 10;
/// v9 Icon 표준 이름(A2UI v1.0 기본 카탈로그, shared `A2UI_ICON_NAMES`).
const ICON_NAMES: [&str; 59] = [
    "accountCircle",
    "add",
    "arrowBack",
    "arrowForward",
    "attachFile",
    "calendarToday",
    "call",
    "camera",
    "check",
    "close",
    "delete",
    "download",
    "edit",
    "event",
    "error",
    "fastForward",
    "favorite",
    "favoriteOff",
    "folder",
    "help",
    "home",
    "info",
    "locationOn",
    "lock",
    "lockOpen",
    "mail",
    "menu",
    "moreVert",
    "moreHoriz",
    "notificationsOff",
    "notifications",
    "pause",
    "payment",
    "person",
    "phone",
    "photo",
    "play",
    "print",
    "refresh",
    "rewind",
    "search",
    "send",
    "settings",
    "share",
    "shoppingCart",
    "skipNext",
    "skipPrevious",
    "star",
    "starHalf",
    "starOff",
    "stop",
    "upload",
    "visibility",
    "visibilityOff",
    "volumeDown",
    "volumeMute",
    "volumeOff",
    "volumeUp",
    "warning",
];
/// v9 Icon `svgPath` 길이 상한.
const ICON_SVG_PATH_MAX: usize = 4000;
/// v9 서버가 Video 로 받는 첨부 형식(shared `A2UI_VIDEO_CONTENT_TYPES`).
pub const VIDEO_CONTENT_TYPES: [&str; 3] = ["video/mp4", "video/webm", "video/quicktime"];
/// v9 서버가 AudioPlayer 로 받는 첨부 형식(shared `A2UI_AUDIO_CONTENT_TYPES`).
pub const AUDIO_CONTENT_TYPES: [&str; 8] = [
    "audio/mpeg",
    "audio/mp4",
    "audio/ogg",
    "audio/wav",
    "audio/x-wav",
    "audio/webm",
    "audio/aac",
    "audio/flac",
];
/// v10 입력 컴포넌트 — 값을 `{path}` 에 묶는다. 누르는 컴포넌트가 아니다(`too_many_actions` 에 세지 않는다).
pub const INPUT_COMPONENTS: [&str; 4] = ["CheckBox", "TextField", "DateTimeInput", "Slider"];
const INPUT_LABEL_MAX: usize = 100;
const INPUTS_MAX: usize = 20;
const CHECKS_MAX: usize = 5;
const CHECK_MESSAGE_MAX: usize = 200;
const TEXT_FIELD_VARIANTS: [&str; 3] = ["shortText", "longText", "number"];
const TEXT_FIELD_MAX_LENGTH_MAX: u64 = 1000;
const TEXT_FIELD_MAX_LENGTH_DEFAULT: usize = 200;
const SLIDER_ABS_MAX: f64 = 1e9;
const SLIDER_STEPS_MAX: f64 = 10_000.0;
const CONTEXT_MAX: usize = 10;
const DATA_MODEL_MAX_BYTES: usize = 8192;
const DATA_MODEL_DEPTH_MAX: usize = 4;
const DATA_LEAF_MAX: usize = 1000;
/// v10 함수 — 닫힌 표. checks 자리(검사·논리), Text.text 자리(표시), Button action 자리(openUrl).
pub const CHECK_FUNCTIONS: [&str; 8] = [
    "required", "regex", "length", "numeric", "email", "and", "or", "not",
];
pub const DISPLAY_FUNCTIONS: [&str; 5] = [
    "formatString",
    "formatNumber",
    "formatCurrency",
    "formatDate",
    "pluralize",
];
pub const FUNCTIONS: [&str; 14] = [
    "required",
    "regex",
    "length",
    "numeric",
    "email",
    "and",
    "or",
    "not",
    "formatString",
    "formatNumber",
    "formatCurrency",
    "formatDate",
    "pluralize",
    "openUrl",
];
const FUNCTION_DEPTH_MAX: usize = 4;
const LOGIC_VALUES_MIN: usize = 2;
const LOGIC_VALUES_MAX: usize = 5;
const REGEX_PATTERN_MAX: usize = 100;
const LENGTH_ARG_MAX: u64 = 1000;
const DECIMALS_MAX: u64 = 10;
const DATE_FORMATS: [&str; 5] = ["short", "medium", "long", "time", "datetime"];
const PLURAL_MAX: usize = 200;
const FORMAT_STRING_MAX: usize = 1000;
/// 스키마 `$defs.binding.properties.path.maxLength`(글꼴은 구조 단계).
const BINDING_PATH_SCHEMA_MAX: usize = 200;
/// 스키마 `$defs.functionCall` — 이름 길이·인자 수.
const CALL_NAME_MAX: usize = 64;
const CALL_ARGS_MAX: usize = 8;
/// 스키마 DateTimeInput `min`·`max` 길이.
const DATE_BOUND_MAX: usize = 16;
/// v6 `weight` 상한(스키마 `$defs.weight.maximum`). 하한은 0 초과.
const WEIGHT_MAX: f64 = 100.0;

/// 카탈로그 층(스키마 `x-harkroom-tiers`). 층마다 따로 적은 허용 목록이다 — 누적이 아니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiTier {
    /// 에이전트가 쓰는 `ui` 와 저장된 `message.ui` 전부.
    Agent,
    /// 서버가 ask·askBundle·계획판에서 읽을 때 짓는 트리(Q1). 저장하지 않는다.
    ServerChoice,
    /// 서버가 권한·머지 거절·CI 무시 카드에서 읽을 때 짓는 트리(Q1). 저장하지 않는다.
    ServerGrant,
}

impl UiTier {
    pub const ALL: [UiTier; 3] = [UiTier::Agent, UiTier::ServerChoice, UiTier::ServerGrant];

    /// 스키마·누름 길 표에 적는 이름(출처 도장 값과 같다).
    pub fn name(self) -> &'static str {
        match self {
            UiTier::Agent => "agent",
            UiTier::ServerChoice => "server_choice",
            UiTier::ServerGrant => "server_grant",
        }
    }

    pub fn allowed(self) -> &'static [&'static str] {
        match self {
            UiTier::Agent => &AGENT_COMPONENTS,
            UiTier::ServerChoice => &SERVER_CHOICE_COMPONENTS,
            UiTier::ServerGrant => &SERVER_GRANT_COMPONENTS,
        }
    }
}

/// 누름 길(B5①). `packages/shared/a2ui/press-routes.json` 의 `routes` 와 같은 닫힌 표다(시험이 대조한다).
/// (출처 도장, 컴포넌트) 쌍으로만 찾는다 — ChoicePicker 는 agent 에서 ui_action, server_choice 에서 ask_answer 다.
pub const PRESS_ROUTES: [(&str, &str, &str); 7] = [
    ("agent", "Button", "ui_action"),
    ("agent", "ChoicePicker", "ui_action"),
    ("server_choice", "ChoicePicker", "ask_answer"),
    ("server_choice", "TextField", "ask_answer"),
    ("server_choice", "Button", "plan_start"),
    ("server_choice", "BundleRow", "open_bundle_source"),
    ("server_grant", "GrantButton", "grant_decision"),
];

/// GrantButton `grant` → 지금의 사람 세션 라우트 이름(press-routes.json `grantRoutes`). 레코드 id·head 는 같은 글의 meta 에서(B2).
pub const GRANT_ROUTES: [(&str, &str); 6] = [
    ("approve", "grant_approve"),
    ("decline", "grant_decline"),
    ("reapprove", "grant_reapprove"),
    ("grant_7d", "merge_denial_grant"),
    ("approve_once", "permission_approve_once"),
    ("approve_turn", "grant_approve_turn"),
];

/// 누름 길 찾기. 표에 없는 쌍은 `None` — 부르는 쪽은 아무것도 하지 않는다(대체 길 없음).
pub fn press_route(origin: &str, component: &str) -> Option<&'static str> {
    PRESS_ROUTES
        .iter()
        .find(|(o, c, _)| *o == origin && *c == component)
        .map(|(_, _, r)| *r)
}
const ROOT_ID: &str = "root";
const MAX_DEPTH: usize = 8;

const ID_MAX: usize = 64;
const COMPONENTS_MAX: usize = 100;
const CHILDREN_MAX: usize = 50;
const TEXT_MAX: usize = 2000;
const SHORT_TEXT_MAX: usize = 200;
const CELL_MAX: usize = 500;
/// v4 링크(shared `$defs.href`·`span`).
const HREF_MIN: usize = 12;
const HREF_MAX: usize = 2000;
const SPANS_MAX: usize = 50;
const COLUMNS_MAX: usize = 12;
const ROWS_MAX: usize = 200;
const STAT_VALUE_MAX: usize = 40;
const STAT_UNIT_MAX: usize = 20;
const STAT_DELTA_MAX: usize = 40;
const ACTION_LABEL_MAX: usize = 40;
/// ChoicePicker 선택지 라벨(`choiceOptionLabel`) — message.ask 입구 상한과 같다. 서버가 지은 ask 카드가 선택지를 자르지 않게.
pub const CHOICE_OPTION_LABEL_MAX: usize = 200;
/// 에이전트 층 선택지 라벨은 actionLabel 과 같은 40 을 지킨다(스키마의 층별 갈래 — 거절 코드는 `schema`).
pub(super) const AGENT_OPTION_LABEL_MAX: usize = ACTION_LABEL_MAX;
const ACTION_VALUE_MAX: usize = 32;
const OPTIONS_MIN: usize = 2;
const OPTIONS_MAX: usize = 8;
const ACTIONS_MAX: usize = 10;
const CLICKERS: [&str; 2] = ["thread_viewers", "requester"];

/// 라벨에 못 넣는 글자 — 제어(Cc)·서식(Cf, 폭 없는 글자·bidi 제어)·줄/문단 구분자. shared
/// `A2UI_LABEL_FORBIDDEN` 과 같은 표다(시험이 대조한다). [시작, 끝] 닫힌 구간.
pub const LABEL_FORBIDDEN: [(u32, u32); 23] = [
    (0x0000, 0x001f),
    (0x007f, 0x009f),
    (0x00ad, 0x00ad),
    (0x0600, 0x0605),
    (0x061c, 0x061c),
    (0x06dd, 0x06dd),
    (0x070f, 0x070f),
    (0x0890, 0x0891),
    (0x08e2, 0x08e2),
    (0x180e, 0x180e),
    (0x200b, 0x200f),
    (0x2028, 0x202e),
    (0x2060, 0x2064),
    (0x2066, 0x206f),
    (0xfeff, 0xfeff),
    (0xfff9, 0xfffb),
    (0x110bd, 0x110bd),
    (0x110cd, 0x110cd),
    (0x13430, 0x1343f),
    (0x1bca0, 0x1bca3),
    (0x1d173, 0x1d17a),
    (0xe0001, 0xe0001),
    (0xe0020, 0xe007f),
];

fn has_forbidden_label_char(s: &str) -> bool {
    s.chars().any(|c| {
        let cp = c as u32;
        LABEL_FORBIDDEN.iter().any(|&(a, b)| (a..=b).contains(&cp))
    })
}

/// 거절. `code` 는 shared `UiRejectCode` 와 같은 낱말이다. `id` 는 구조 거절에서 걸린 컴포넌트.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiReject {
    pub code: &'static str,
    pub id: Option<String>,
}

fn reject(code: &'static str) -> UiReject {
    UiReject { code, id: None }
}
fn reject_at(code: &'static str, id: &str) -> UiReject {
    UiReject {
        code,
        id: Some(id.to_string()),
    }
}

/// 그 `ui` 를 싣는 입구·짓는 쪽이 어느 층인가(R5 security 조건 10, 카드 통합 B Q1).
/// 에이전트 입구는 언제나 [`UiTier::Agent`] 다 — 에이전트의 보통 글(MCP `message.post`)만 `ui` 를 받는다.
/// 서버 층 둘은 읽을 때 서버가 지은 트리(`cardUi`)의 단언에만 쓴다(저장하지 않는다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiUse {
    /// MCP `message.post` — 에이전트 층, 버튼을 실을 수 있다.
    Agent,
    /// 에이전트 층의 보기 전용 입구(카드·시스템 줄·앞으로 생길 입구) — 누르는 컴포넌트 거절.
    ViewOnly,
    /// 서버가 ask·askBundle 에서 지은 트리(`server_choice`).
    ServerChoice,
    /// 서버가 권한·머지 거절·막힘 카드에서 지은 트리(`server_grant`).
    ServerGrant,
}

impl UiUse {
    /// 이 쓰임이 검사받는 카탈로그 층.
    pub fn tier(self) -> UiTier {
        match self {
            UiUse::Agent | UiUse::ViewOnly => UiTier::Agent,
            UiUse::ServerChoice => UiTier::ServerChoice,
            UiUse::ServerGrant => UiTier::ServerGrant,
        }
    }
}

/// `ui` 한 벌을 본다: 크기 → 층 → 스키마 → 구조 → (보기 전용 입구면) 누르는 컴포넌트 거절 `actions_not_allowed`.
pub fn check_ui_for(ui: &Value, usage: UiUse) -> Result<(), UiReject> {
    check_ui_tier(ui, usage.tier())?;
    if usage == UiUse::ViewOnly
        && let Some(id) = first_action_id(ui)
    {
        return Err(reject_at("actions_not_allowed", &id));
    }
    Ok(())
}

/// 서버가 지은 트리(Q1 `cardUi`)의 단언 — 서버 층만 받는다. 에이전트 층을 주면 거절(`unsupported`)이다:
/// 서버 트리를 에이전트 층으로 재는 실수가 조용히 지나가지 않게.
pub fn assert_server_tree(ui: &Value, usage: UiUse) -> Result<(), UiReject> {
    match usage {
        UiUse::ServerChoice | UiUse::ServerGrant => check_ui_for(ui, usage),
        UiUse::Agent | UiUse::ViewOnly => Err(reject("unsupported")),
    }
}

/// 누르는 컴포넌트가 있으면 그 첫 id. 스키마를 지난 에이전트 층 값에 부른다 — 에이전트 층의 TextField 는 입력(v10)이라 세지 않는다.
pub fn first_action_id(ui: &Value) -> Option<String> {
    ui.get(1)?["updateComponents"]["components"]
        .as_array()?
        .iter()
        .find(|c| {
            c["component"]
                .as_str()
                .is_some_and(|n| ACTION_COMPONENTS.contains(&n) && n != "TextField")
        })
        .and_then(|c| c["id"].as_str().map(str::to_string))
}

/// 에이전트 입구의 `ui` 한 벌을 본다: 크기 → 층([`UiTier::Agent`]) → 스키마 → 구조.
/// 어느 입구인지 모르면 [`check_ui_for`] 에 [`UiUse::ViewOnly`] 를 쓴다.
pub fn check_ui(ui: &Value) -> Result<(), UiReject> {
    check_ui_tier(ui, UiTier::Agent)
}

/// 간격 없는 JSON 의 크기가 상한 안인가.
pub fn check_size(ui: &Value) -> Result<(), UiReject> {
    let bytes = serde_json::to_vec(ui)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    if bytes > UI_MAX_BYTES {
        return Err(reject("too_large"));
    }
    Ok(())
}

/// 층을 정해 본다: 크기 → 층(`unsupported`) → 스키마 → 구조. 서버가 지은 트리(Q1 투영)의 단언에 쓴다.
pub fn check_ui_tier(ui: &Value, tier: UiTier) -> Result<(), UiReject> {
    check_size(ui)?;
    check_tier(ui, tier)?;
    if !schema_ok(ui) || (tier == UiTier::Agent && !agent_option_labels_ok(ui)) {
        return Err(reject("schema"));
    }
    check_structure(ui, tier)
}

/// 에이전트 층 ChoicePicker 선택지 라벨 ≤ 40 코드포인트(shared `checkUiStructure` 머리와 같은 규칙).
fn agent_option_labels_ok(ui: &Value) -> bool {
    let Some(comps) = ui[1]["updateComponents"]["components"].as_array() else {
        return true;
    };
    comps
        .iter()
        .filter(|c| c["component"] == "ChoicePicker")
        .flat_map(|c| c["options"].as_array().into_iter().flatten())
        .all(|o| {
            o["label"]
                .as_str()
                .is_none_or(|l| l.chars().count() <= AGENT_OPTION_LABEL_MAX)
        })
}

/// 층 검사(B1) — 스키마 앞. 카탈로그가 아는 컴포넌트인데 이 층에 없으면 `unsupported`. 카탈로그 밖 이름·
/// 모양이 틀린 값은 건드리지 않고 스키마에 맡긴다(스키마를 안 거친 값이라 모양을 믿지 않는다).
fn check_tier(ui: &Value, tier: UiTier) -> Result<(), UiReject> {
    let Some(comps) = ui
        .get(1)
        .and_then(|u| u.get("updateComponents"))
        .and_then(|u| u.get("components"))
        .and_then(Value::as_array)
    else {
        return Ok(());
    };
    for c in comps {
        let Some(name) = c.get("component").and_then(Value::as_str) else {
            continue;
        };
        if COMPONENTS.contains(&name) && !tier.allowed().contains(&name) {
            return Err(match c.get("id").and_then(Value::as_str) {
                Some(id) => reject_at("unsupported", id),
                None => reject("unsupported"),
            });
        }
    }
    Ok(())
}

// ---- 스키마(catalog.schema.json) ----

fn schema_ok(ui: &Value) -> bool {
    let Some(list) = ui.as_array() else {
        return false;
    };
    if !(2..=3).contains(&list.len()) {
        return false;
    }
    create_surface_ok(&list[0])
        && update_components_ok(&list[1])
        && list.get(2).is_none_or(data_model_msg_ok)
}

/// v10 셋째 메시지 `updateDataModel` 의 겉모양(경로 "/"·값 객체). 크기·깊이·키·잎은 구조 단계(`bad_data_model`).
fn data_model_msg_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["version", "updateDataModel"],
        &["version", "updateDataModel"],
    ) else {
        return false;
    };
    if !version_ok(o) {
        return false;
    }
    let keys = ["surfaceId", "path", "value"];
    closed(&o["updateDataModel"], &keys, &keys).is_some_and(|d| {
        id_ok(&d["surfaceId"]) && d["path"].as_str() == Some("/") && d["value"].is_object()
    })
}

/// v10 바인딩 `{path}` 의 겉모양. 경로 글꼴은 구조 단계(`bad_binding`).
fn binding_shape_ok(v: &Value) -> bool {
    closed(v, &["path"], &["path"])
        .is_some_and(|o| str_len_ok(&o["path"], 1, BINDING_PATH_SCHEMA_MAX))
}

/// v10 함수 부름 `{call, args}` 의 겉모양. 이름·인자·자리·깊이는 구조 단계(`bad_function`).
fn call_shape_ok(v: &Value) -> bool {
    closed(v, &["call", "args"], &["call"]).is_some_and(|o| {
        str_len_ok(&o["call"], 1, CALL_NAME_MAX)
            && opt_ok(o, "args", |a| {
                a.as_object().is_some_and(|m| m.len() <= CALL_ARGS_MAX)
            })
    })
}

/// v10 `checks` — `[{condition, message}]` ≤5.
fn checks_ok(v: &Value) -> bool {
    v.as_array().is_some_and(|a| {
        (1..=CHECKS_MAX).contains(&a.len())
            && a.iter().all(|c| {
                closed(c, &["condition", "message"], &["condition", "message"]).is_some_and(|c| {
                    call_shape_ok(&c["condition"])
                        && str_len_ok(&c["message"], 1, CHECK_MESSAGE_MAX)
                })
            })
    })
}

fn input_label_ok(v: &Value) -> bool {
    str_len_ok(v, 1, INPUT_LABEL_MAX)
}

/// v10 CheckBox.
fn check_box_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "label", "value", "checks"],
        &["id", "component", "label"],
    ) else {
        return false;
    };
    input_label_ok(&o["label"])
        && opt_ok(o, "value", binding_shape_ok)
        && opt_ok(o, "checks", checks_ok)
}

/// v10 DateTimeInput. 형식·범위·켜기 조합은 구조 단계(`bad_input`).
fn date_time_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &[
            "id",
            "component",
            "label",
            "value",
            "enableDate",
            "enableTime",
            "min",
            "max",
            "checks",
        ],
        &["id", "component", "label"],
    ) else {
        return false;
    };
    input_label_ok(&o["label"])
        && opt_ok(o, "value", binding_shape_ok)
        && opt_ok(o, "enableDate", Value::is_boolean)
        && opt_ok(o, "enableTime", Value::is_boolean)
        && opt_ok(o, "min", |x| str_len_ok(x, 0, DATE_BOUND_MAX))
        && opt_ok(o, "max", |x| str_len_ok(x, 0, DATE_BOUND_MAX))
        && opt_ok(o, "checks", checks_ok)
}

/// v10 Slider. min < max·눈금 수는 구조 단계(`bad_input`).
fn slider_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &[
            "id",
            "component",
            "label",
            "value",
            "min",
            "max",
            "step",
            "checks",
        ],
        &["id", "component", "label", "min", "max"],
    ) else {
        return false;
    };
    let bound = |x: &Value| {
        x.as_f64()
            .is_some_and(|f| f.is_finite() && f.abs() <= SLIDER_ABS_MAX)
    };
    input_label_ok(&o["label"])
        && opt_ok(o, "value", binding_shape_ok)
        && bound(&o["min"])
        && bound(&o["max"])
        && opt_ok(o, "step", |x| {
            x.as_f64().is_some_and(|f| f.is_finite() && f > 0.0)
        })
        && opt_ok(o, "checks", checks_ok)
}

/// 닫힌 객체: 모르는 키가 없고 필수 키가 다 있다.
fn closed<'a>(v: &'a Value, allowed: &[&str], required: &[&str]) -> Option<&'a Map<String, Value>> {
    let o = v.as_object()?;
    if o.keys().any(|k| !allowed.contains(&k.as_str())) {
        return None;
    }
    if required.iter().any(|k| !o.contains_key(*k)) {
        return None;
    }
    Some(o)
}

fn id_ok(v: &Value) -> bool {
    // `^[A-Za-z0-9_-]{1,64}$` — 전부 ASCII 라 바이트 수 = 글자 수.
    v.as_str().is_some_and(|s| {
        (1..=ID_MAX).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

fn str_len_ok(v: &Value, min: usize, max: usize) -> bool {
    v.as_str()
        .is_some_and(|s| (min..=max).contains(&s.chars().count()))
}

fn opt_ok(o: &Map<String, Value>, key: &str, ok: impl Fn(&Value) -> bool) -> bool {
    o.get(key).is_none_or(ok)
}

fn enum_ok(v: &Value, allowed: &[&str]) -> bool {
    v.as_str().is_some_and(|s| allowed.contains(&s))
}

fn version_ok(o: &Map<String, Value>) -> bool {
    o.get("version").and_then(Value::as_str) == Some("1.0")
}

fn create_surface_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["version", "createSurface"],
        &["version", "createSurface"],
    ) else {
        return false;
    };
    if !version_ok(o) {
        return false;
    }
    let Some(cs) = closed(
        &o["createSurface"],
        &["surfaceId", "catalogId", "width", "height"],
        &["surfaceId", "catalogId"],
    ) else {
        return false;
    };
    id_ok(&cs["surfaceId"])
        && cs["catalogId"].as_str() == Some(CATALOG_ID)
        && opt_ok(cs, "width", |v| {
            int_of(v).is_some_and(|w| (SURFACE_WIDTH_MIN..=SURFACE_WIDTH_MAX).contains(&w))
        })
        && opt_ok(cs, "height", |v| {
            int_of(v).is_some_and(|h| (SURFACE_HEIGHT_MIN..=SURFACE_HEIGHT_MAX).contains(&h))
        })
}

/// v11 — createSurface `width`·`height`(그림 상자 px, 선택). 스키마 `minimum`·`maximum` 과 같다(시험이 대조).
pub const SURFACE_WIDTH_MIN: u64 = 160;
pub const SURFACE_WIDTH_MAX: u64 = 1600;
pub const SURFACE_HEIGHT_MIN: u64 = 120;
pub const SURFACE_HEIGHT_MAX: u64 = 720;

fn update_components_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["version", "updateComponents"],
        &["version", "updateComponents"],
    ) else {
        return false;
    };
    if !version_ok(o) {
        return false;
    }
    let Some(uc) = closed(
        &o["updateComponents"],
        &["surfaceId", "components"],
        &["surfaceId", "components"],
    ) else {
        return false;
    };
    if !id_ok(&uc["surfaceId"]) {
        return false;
    }
    let Some(comps) = uc["components"].as_array() else {
        return false;
    };
    (1..=COMPONENTS_MAX).contains(&comps.len()) && comps.iter().all(component_ok)
}

fn component_ok(v: &Value) -> bool {
    let Some(o) = v.as_object() else { return false };
    if !o.get("id").is_some_and(id_ok) {
        return false;
    }
    // v6 표준 자식 쪽 칸 `weight` — 에이전트 층 컴포넌트만 받는다. 보고 나면 떼고 각 모양을 본다.
    if let Some(w) = o.get("weight") {
        let agent = o
            .get("component")
            .and_then(Value::as_str)
            .is_some_and(|n| AGENT_COMPONENTS.contains(&n));
        if !agent || !weight_ok(w) {
            return false;
        }
        let mut rest = o.clone();
        rest.remove("weight");
        return component_shape_ok(&Value::Object(rest));
    }
    component_shape_ok(v)
}

fn weight_ok(v: &Value) -> bool {
    v.as_f64().is_some_and(|w| w > 0.0 && w <= WEIGHT_MAX)
}

fn component_shape_ok(v: &Value) -> bool {
    match v.get("component").and_then(Value::as_str) {
        Some("Column") => column_ok(v),
        Some("Row") => row_ok(v),
        Some("Divider") => divider_ok(v),
        Some("Card") => card_ok(v),
        Some("Image") => image_ok(v),
        Some("List") => list_ok(v),
        Some("Tabs") => tabs_ok(v),
        Some("Modal") => modal_ok(v),
        Some("Icon") => icon_ok(v),
        Some("Video") => video_ok(v),
        Some("AudioPlayer") => audio_ok(v),
        Some("Text") => text_ok(v),
        Some("Table") => table_ok(v),
        Some("Stat") => stat_ok(v),
        Some("Button") => button_ok(v),
        Some("ChoicePicker") => choice_ok(v),
        Some("TextField") => text_field_ok(v),
        Some("BundleRow") => bundle_row_ok(v),
        Some("ScopeList") => scope_list_ok(v),
        Some("GrantButton") => grant_button_ok(v),
        Some("AccountSelect") => closed(v, &["id", "component"], &["id", "component"]).is_some(),
        Some("Checklist") => checklist_ok(v),
        Some("CheckBox") => check_box_ok(v),
        Some("DateTimeInput") => date_time_ok(v),
        Some("Slider") => slider_ok(v),
        _ => false,
    }
}

fn column_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "children", "justify", "align"],
        &["id", "component", "children"],
    ) else {
        return false;
    };
    o["children"]
        .as_array()
        .is_some_and(|c| (1..=CHILDREN_MAX).contains(&c.len()) && c.iter().all(id_ok))
        && opt_ok(o, "justify", |j| enum_ok(j, &ROW_JUSTIFY))
        && opt_ok(o, "align", |a| enum_ok(a, &ROW_ALIGN))
}

/// v7 Divider — 표준 칸 `axis` 만.
fn divider_ok(v: &Value) -> bool {
    let Some(o) = closed(v, &["id", "component", "axis"], &["id", "component"]) else {
        return false;
    };
    opt_ok(o, "axis", |a| enum_ok(a, &DIVIDER_AXIS))
}

/// v7 Card — 자식 하나(`child`, id 글자)뿐. 머리·제목 칸이 없다(권한 카드 흉내 금지).
fn card_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "child"],
        &["id", "component", "child"],
    ) else {
        return false;
    };
    id_ok(&o["child"])
}

/// v8 Image — 표준 칸에서 `url` 을 `attachmentId`(소문자 uuid)로 바꿨다. 외부 URL·data: 가 들어갈 칸이 없다.
fn image_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &[
            "id",
            "component",
            "attachmentId",
            "description",
            "fit",
            "variant",
        ],
        &["id", "component", "attachmentId", "description"],
    ) else {
        return false;
    };
    o["attachmentId"].as_str().is_some_and(is_lower_uuid)
        && str_len_ok(&o["description"], 1, IMAGE_DESCRIPTION_MAX)
        && opt_ok(o, "fit", |f| enum_ok(f, &IMAGE_FIT))
        && opt_ok(o, "variant", |x| enum_ok(x, &IMAGE_VARIANT))
}

/// v9 List — 표준 칸만. 템플릿 객체(데이터 모델)는 받지 않는다.
fn list_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "children", "direction", "align"],
        &["id", "component", "children"],
    ) else {
        return false;
    };
    o["children"]
        .as_array()
        .is_some_and(|c| (1..=CHILDREN_MAX).contains(&c.len()) && c.iter().all(id_ok))
        && opt_ok(o, "direction", |d| enum_ok(d, &LIST_DIRECTION))
        && opt_ok(o, "align", |a| enum_ok(a, &ROW_ALIGN))
}

/// v9 Tabs — 탭 1~10개, 각각 글자 제목(버튼 라벨과 같은 길이)과 자식 하나.
fn tabs_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "tabs"],
        &["id", "component", "tabs"],
    ) else {
        return false;
    };
    o["tabs"].as_array().is_some_and(|tabs| {
        (1..=TABS_MAX).contains(&tabs.len())
            && tabs.iter().all(|t| {
                closed(t, &["title", "child"], &["title", "child"])
                    .is_some_and(|t| action_label_ok(&t["title"]) && id_ok(&t["child"]))
            })
    })
}

/// v9 Modal — 여는 것(`trigger`)과 안 내용(`content`) id 둘. 열고 닫기는 보는 쪽 화면 안에서만.
fn modal_ok(v: &Value) -> bool {
    let keys = ["id", "component", "trigger", "content"];
    let Some(o) = closed(v, &keys, &keys) else {
        return false;
    };
    id_ok(&o["trigger"]) && id_ok(&o["content"])
}

/// v9 Icon — 표준 이름 낱말, 또는 `{svgPath}`(path 명령·숫자·구분 글자만 — URL·스크립트가 들어갈 수 없다).
fn icon_ok(v: &Value) -> bool {
    let keys = ["id", "component", "name"];
    let Some(o) = closed(v, &keys, &keys) else {
        return false;
    };
    match &o["name"] {
        Value::String(n) => ICON_NAMES.contains(&n.as_str()),
        n @ Value::Object(_) => closed(n, &["svgPath"], &["svgPath"]).is_some_and(|p| {
            p["svgPath"].as_str().is_some_and(|d| {
                (1..=ICON_SVG_PATH_MAX).contains(&d.len())
                    && d.bytes()
                        .all(|b| b"MmLlHhVvCcSsQqTtAaZzEe0123456789.,+- ".contains(&b))
            })
        }),
        _ => false,
    }
}

/// v9 Video — `url`·`posterUrl` 대신 첨부 id. 대체 글은 선택.
fn video_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &[
            "id",
            "component",
            "attachmentId",
            "posterAttachmentId",
            "description",
        ],
        &["id", "component", "attachmentId"],
    ) else {
        return false;
    };
    o["attachmentId"].as_str().is_some_and(is_lower_uuid)
        && opt_ok(o, "posterAttachmentId", |p| {
            p.as_str().is_some_and(is_lower_uuid)
        })
        && opt_ok(o, "description", |d| {
            str_len_ok(d, 1, IMAGE_DESCRIPTION_MAX)
        })
}

/// v9 AudioPlayer — `url` 대신 첨부 id. 표준 `description`(제목·요약)은 선택.
fn audio_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "attachmentId", "description"],
        &["id", "component", "attachmentId"],
    ) else {
        return false;
    };
    o["attachmentId"].as_str().is_some_and(is_lower_uuid)
        && opt_ok(o, "description", |d| {
            str_len_ok(d, 1, IMAGE_DESCRIPTION_MAX)
        })
}

/// 그림 안 영상·소리·포스터 첨부(v9). [`check_ui`] 를 지난 값에 부른다 — 저장 때 같은 채널의 영상·소리·그림
/// 첨부인지 DB 로 판정하는 입력이다(shared `a2uiMediaAttachmentRefs`). 각 목록은 중복 없이 처음 나온 순서.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MediaRefs {
    pub video: Vec<String>,
    pub audio: Vec<String>,
    pub poster: Vec<String>,
}

pub fn media_attachment_refs(ui: &Value) -> MediaRefs {
    let mut out = MediaRefs::default();
    let push = |v: &mut Vec<String>, id: &str| {
        if !v.iter().any(|x| x == id) {
            v.push(id.to_string());
        }
    };
    let comps = ui
        .get(1)
        .and_then(|m| m.get("updateComponents"))
        .and_then(|u| u.get("components"))
        .and_then(Value::as_array);
    for c in comps.into_iter().flatten() {
        let att = c.get("attachmentId").and_then(Value::as_str);
        match c.get("component").and_then(Value::as_str) {
            Some("Video") => {
                if let Some(id) = att {
                    push(&mut out.video, id);
                }
                if let Some(p) = c.get("posterAttachmentId").and_then(Value::as_str) {
                    push(&mut out.poster, p);
                }
            }
            Some("AudioPlayer") => {
                if let Some(id) = att {
                    push(&mut out.audio, id);
                }
            }
            _ => {}
        }
    }
    out
}

/// 그림 안 Image 가 가리키는 첨부 id 전부(중복 없이, 처음 나온 순서). [`check_ui`] 를 지난 값에 부른다 —
/// 저장 때 같은 채널의 그림 첨부인지 DB 로 판정하는 입력이다(shared `a2uiImageAttachmentIds`).
pub fn image_attachment_ids(ui: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let comps = ui
        .get(1)
        .and_then(|m| m.get("updateComponents"))
        .and_then(|u| u.get("components"))
        .and_then(Value::as_array);
    for c in comps.into_iter().flatten() {
        if c.get("component").and_then(Value::as_str) != Some("Image") {
            continue;
        }
        if let Some(id) = c.get("attachmentId").and_then(Value::as_str)
            && !out.iter().any(|x| x == id)
        {
            out.push(id.to_string());
        }
    }
    out
}

/// v6 Row — 표준 칸만. children 은 0개도 된다(그리지 않음).
fn row_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "children", "justify", "align"],
        &["id", "component", "children"],
    ) else {
        return false;
    };
    o["children"]
        .as_array()
        .is_some_and(|c| c.len() <= CHILDREN_MAX && c.iter().all(id_ok))
        && opt_ok(o, "justify", |j| enum_ok(j, &ROW_JUSTIFY))
        && opt_ok(o, "align", |a| enum_ok(a, &ROW_ALIGN))
}

/// `$defs.href` — 스킴(`https://`·`harkroom://`)과 출력 가능한 ASCII 만. 모양은 [`parse_href`](구조 단계, `bad_link`).
fn href_schema_ok(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        (HREF_MIN..=HREF_MAX).contains(&s.chars().count())
            && (s.starts_with("https://") || s.starts_with("harkroom://"))
            && s.bytes().all(|b| (b'!'..=b'~').contains(&b))
    })
}

/// `$defs.link` — 표 칸 `{text, href}`.
fn link_cell_ok(v: &Value) -> bool {
    closed(v, &["text", "href"], &["text", "href"])
        .is_some_and(|o| str_len_ok(&o["text"], 1, CELL_MAX) && href_schema_ok(&o["href"]))
}

/// `$defs.span` — Text 의 `spans` 한 조각.
fn span_ok(v: &Value) -> bool {
    closed(v, &["text", "href"], &["text"])
        .is_some_and(|o| str_len_ok(&o["text"], 1, TEXT_MAX) && opt_ok(o, "href", href_schema_ok))
}

fn text_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "text", "spans", "variant"],
        &["id", "component"],
    ) else {
        return false;
    };
    // oneOf: text 또는 spans 중 하나만.
    let body_ok = match (o.get("text"), o.get("spans")) {
        (Some(t), None) => str_len_ok(t, 1, TEXT_MAX) || binding_shape_ok(t) || call_shape_ok(t),
        (None, Some(sp)) => sp
            .as_array()
            .is_some_and(|a| (1..=SPANS_MAX).contains(&a.len()) && a.iter().all(span_ok)),
        _ => false,
    };
    body_ok
        && opt_ok(o, "variant", |x| {
            enum_ok(x, &["heading", "body", "caption"])
        })
}

fn table_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "caption", "columns", "rows"],
        &["id", "component", "columns", "rows"],
    ) else {
        return false;
    };
    let short = |x: &Value| str_len_ok(x, 0, SHORT_TEXT_MAX);
    let cell = |x: &Value| x.is_number() || str_len_ok(x, 0, CELL_MAX) || link_cell_ok(x);
    let columns_ok = o["columns"]
        .as_array()
        .is_some_and(|c| (1..=COLUMNS_MAX).contains(&c.len()) && c.iter().all(short));
    let rows_ok = o["rows"].as_array().is_some_and(|rows| {
        rows.len() <= ROWS_MAX
            && rows.iter().all(|r| {
                r.as_array()
                    .is_some_and(|cells| cells.len() <= COLUMNS_MAX && cells.iter().all(cell))
            })
    });
    opt_ok(o, "caption", short) && columns_ok && rows_ok
}

fn stat_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &[
            "id",
            "component",
            "label",
            "value",
            "unit",
            "delta",
            "trend",
        ],
        &["id", "component", "label", "value"],
    ) else {
        return false;
    };
    str_len_ok(&o["label"], 0, SHORT_TEXT_MAX)
        && str_len_ok(&o["value"], 1, STAT_VALUE_MAX)
        && opt_ok(o, "unit", |x| str_len_ok(x, 0, STAT_UNIT_MAX))
        && opt_ok(o, "delta", |x| str_len_ok(x, 0, STAT_DELTA_MAX))
        && opt_ok(o, "trend", |x| enum_ok(x, &["up", "down", "flat"]))
}

fn action_label_ok(v: &Value) -> bool {
    str_len_ok(v, 1, ACTION_LABEL_MAX)
}

/// `^[a-z0-9_-]{1,32}$` — ASCII 라 바이트 수 = 글자 수.
fn action_value_ok(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        (1..=ACTION_VALUE_MAX).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    })
}

/// v10 Button context 키 `^[a-z][A-Za-z0-9_]{0,31}$`.
pub fn context_key_ok(k: &str) -> bool {
    let b = k.as_bytes();
    (1..=32).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// Button — 누름 값(`value`, v10 `context` 를 곁들일 수 있다) 또는 링크(`action`, v10) 중 하나.
fn button_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &[
            "id",
            "component",
            "label",
            "value",
            "allowedClickers",
            "context",
            "action",
            "checks",
        ],
        &["id", "component", "label"],
    ) else {
        return false;
    };
    let body_ok = match (o.get("value"), o.get("action")) {
        (Some(val), None) => {
            action_value_ok(val)
                && opt_ok(o, "context", |c| {
                    c.as_object().is_some_and(|m| {
                        (1..=CONTEXT_MAX).contains(&m.len())
                            && m.iter()
                                .all(|(k, p)| context_key_ok(k) && binding_shape_ok(p))
                    })
                })
        }
        // 링크 꼴은 누름 칸(value·context·checks·allowedClickers)을 받지 않는다.
        (None, Some(a)) => {
            ["context", "checks", "allowedClickers"]
                .iter()
                .all(|k| !o.contains_key(*k))
                && closed(a, &["functionCall"], &["functionCall"])
                    .is_some_and(|f| call_shape_ok(&f["functionCall"]))
        }
        _ => false,
    };
    action_label_ok(&o["label"])
        && body_ok
        && opt_ok(o, "allowedClickers", |x| enum_ok(x, &CLICKERS))
        && opt_ok(o, "checks", checks_ok)
}

fn choice_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "label", "options", "allowedClickers"],
        &["id", "component", "options"],
    ) else {
        return false;
    };
    let option_ok = |x: &Value| {
        closed(x, &["label", "value"], &["label", "value"]).is_some_and(|p| {
            str_len_ok(&p["label"], 1, CHOICE_OPTION_LABEL_MAX) && action_value_ok(&p["value"])
        })
    };
    let options_ok = o["options"]
        .as_array()
        .is_some_and(|a| (OPTIONS_MIN..=OPTIONS_MAX).contains(&a.len()) && a.iter().all(option_ok));
    options_ok
        && opt_ok(o, "label", action_label_ok)
        && opt_ok(o, "allowedClickers", |x| enum_ok(x, &CLICKERS))
}

/// v5 Checklist. 항목 id 는 actionValue 와 같은 낱말 꼴(`^[a-z0-9_-]{1,32}$`).
fn checklist_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &[
            "id",
            "component",
            "title",
            "items",
            "allowedClickers",
            "notify",
        ],
        &["id", "component", "items"],
    ) else {
        return false;
    };
    let item_ok = |x: &Value| {
        closed(x, &["id", "label"], &["id", "label"]).is_some_and(|i| {
            action_value_ok(&i["id"]) && str_len_ok(&i["label"], 1, CHECKLIST_LABEL_MAX)
        })
    };
    let items_ok = o["items"].as_array().is_some_and(|a| {
        (CHECKLIST_ITEMS_MIN..=CHECKLIST_ITEMS_MAX).contains(&a.len()) && a.iter().all(item_ok)
    });
    items_ok
        && opt_ok(o, "title", |x| str_len_ok(x, 0, SHORT_TEXT_MAX))
        && opt_ok(o, "allowedClickers", |x| enum_ok(x, &CLICKERS))
        && opt_ok(o, "notify", |x| enum_ok(x, &CHECKLIST_NOTIFY))
}

// ---- v3 서버 전용 컴포넌트(R5 카드 통합 B) ----

/// TextField — 서버 층(v3, ask 답 칸)과 에이전트 층(v10 입력)이 같이 쓴다. 에이전트 층은 `value` 바인딩이 필수다
/// (구조 단계 `bad_input`). 가림(비밀번호) 변형은 없다(피싱).
fn text_field_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &[
            "id",
            "component",
            "label",
            "placeholder",
            "value",
            "variant",
            "maxLength",
            "checks",
        ],
        &["id", "component", "label"],
    ) else {
        return false;
    };
    input_label_ok(&o["label"])
        && opt_ok(o, "placeholder", |x| {
            str_len_ok(x, 0, TEXT_FIELD_PLACEHOLDER_MAX)
        })
        && opt_ok(o, "value", binding_shape_ok)
        && opt_ok(o, "variant", |x| enum_ok(x, &TEXT_FIELD_VARIANTS))
        && opt_ok(o, "maxLength", |x| {
            int_of(x).is_some_and(|n| (1..=TEXT_FIELD_MAX_LENGTH_MAX).contains(&n))
        })
        && opt_ok(o, "checks", checks_ok)
}

/// JSON Schema `integer`(0 이상) — 1.0 도 정수로 받는다.
fn int_of(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => match (n.as_u64(), n.as_f64()) {
            (Some(i), _) => Some(i),
            (None, Some(f)) if f.fract() == 0.0 && f >= 0.0 && f <= u32::MAX as f64 => {
                Some(f as u64)
            }
            _ => None,
        },
        _ => None,
    }
}

/// `item` 은 같은 글 bundle meta 의 몇 번째 줄인가(정수 0..=49). JSON Schema `integer` 처럼 1.0 도 정수로 받는다.
fn bundle_row_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "item"],
        &["id", "component", "item"],
    ) else {
        return false;
    };
    match &o["item"] {
        Value::Number(n) => match (n.as_u64(), n.as_f64()) {
            (Some(i), _) => i <= BUNDLE_ITEM_MAX,
            (None, Some(f)) => f.fract() == 0.0 && (0.0..=BUNDLE_ITEM_MAX as f64).contains(&f),
            _ => false,
        },
        _ => false,
    }
}

fn scope_list_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "rows"],
        &["id", "component", "rows"],
    ) else {
        return false;
    };
    let row_ok = |x: &Value| {
        closed(x, &["field", "value"], &["field", "value"]).is_some_and(|r| {
            enum_ok(&r["field"], &SCOPE_FIELDS) && str_len_ok(&r["value"], 0, SHORT_TEXT_MAX)
        })
    };
    o["rows"]
        .as_array()
        .is_some_and(|a| (1..=SCOPE_ROWS_MAX).contains(&a.len()) && a.iter().all(row_ok))
}

/// `grant` 는 리터럴 enum 하나뿐이다 — id·URL·식·객체는 거절(B2).
fn grant_button_ok(v: &Value) -> bool {
    closed(
        v,
        &["id", "component", "grant"],
        &["id", "component", "grant"],
    )
    .is_some_and(|o| enum_ok(&o["grant"], &GRANT_KINDS))
}

// ---- 구조(shared `checkUiStructure` 와 같은 순서) ----

/// 링크 목적지(v4, shared `parseA2uiHref` 와 같은 규칙). 허용: `https://<host>[:port][/?#…]`(userinfo 없음),
/// `harkroom://message/<uuid>`, `harkroom://plan/<uuid>[/s<n>]`. 그 밖은 `None` → `bad_link`.
pub fn href_ok(href: &str) -> bool {
    if href.chars().count() > HREF_MAX
        || href.is_empty()
        || !href.bytes().all(|b| (b'!'..=b'~').contains(&b))
    {
        return false;
    }
    if let Some(id) = href.strip_prefix("harkroom://message/") {
        return is_lower_uuid(id);
    }
    if let Some(rest) = href.strip_prefix("harkroom://plan/") {
        let (thread, step) = match rest.split_once('/') {
            Some((t, s)) => (t, Some(s)),
            None => (rest, None),
        };
        return is_lower_uuid(thread) && step.is_none_or(step_ok);
    }
    let Some(rest) = href.strip_prefix("https://") else {
        return false;
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let port_ok =
        port.is_none_or(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()));
    let label_ok = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    !host.is_empty() && host.split('.').all(label_ok) && port_ok
}

fn is_lower_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(c),
        })
}

/// `s[1-9][0-9]{0,3}`
fn step_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=5).contains(&b.len())
        && b[0] == b's'
        && (b'1'..=b'9').contains(&b[1])
        && b[2..].iter().all(u8::is_ascii_digit)
}

/// 컴포넌트 하나에 든 링크 `(글자, 목적지)` — Text 의 spans·Table 칸(shared `a2uiLinksOf`).
fn links_of(c: &Map<String, Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    match c.get("component").and_then(Value::as_str) {
        Some("Text") => {
            for sp in c
                .get("spans")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let (Some(t), Some(h)) = (sp["text"].as_str(), sp["href"].as_str()) {
                    out.push((t.to_string(), h.to_string()));
                }
            }
        }
        Some("Table") => {
            for row in c
                .get("rows")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                for cell in row.as_array().into_iter().flatten() {
                    if let (Some(t), Some(h)) = (cell["text"].as_str(), cell["href"].as_str()) {
                        out.push((t.to_string(), h.to_string()));
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// 스키마를 통과한 값에만 부른다.
fn check_structure(ui: &Value, tier: UiTier) -> Result<(), UiReject> {
    use std::collections::{HashMap, VecDeque};

    let create = &ui[0]["createSurface"];
    let update = &ui[1]["updateComponents"];
    if create["surfaceId"] != update["surfaceId"] {
        return Err(reject("surface_mismatch"));
    }
    // v10 셋째 메시지도 같은 표면이어야 한다.
    if let Some(dm) = ui.get(2)
        && dm["updateDataModel"]["surfaceId"] != create["surfaceId"]
    {
        return Err(reject("surface_mismatch"));
    }
    let comps: Vec<&Map<String, Value>> = update["components"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .collect();
    let id_of = |c: &Map<String, Value>| {
        c.get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    // 자식 id — `children`(Column·Row·List) 다음에 `child`(Card, v7), `tabs[].child`(Tabs, v9),
    // `trigger`·`content`(Modal, v9). shared `a2uiChildIds` 와 같은 순서.
    let children_of = |c: &Map<String, Value>| -> Vec<String> {
        let mut out: Vec<String> = c
            .get("children")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(child) = c.get("child").and_then(Value::as_str) {
            out.push(child.to_string());
        }
        for t in c
            .get("tabs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(child) = t.get("child").and_then(Value::as_str) {
                out.push(child.to_string());
            }
        }
        for key in ["trigger", "content"] {
            if let Some(child) = c.get(key).and_then(Value::as_str) {
                out.push(child.to_string());
            }
        }
        out
    };

    let mut by_id: HashMap<String, &Map<String, Value>> = HashMap::new();
    for c in &comps {
        let id = id_of(c);
        if by_id.contains_key(&id) {
            return Err(reject_at("duplicate_id", &id));
        }
        by_id.insert(id, c);
    }
    if !by_id.contains_key(ROOT_ID) {
        return Err(reject("no_root"));
    }

    let mut parent_of: HashMap<String, String> = HashMap::new();
    for c in &comps {
        for child in children_of(c) {
            if !by_id.contains_key(&child) {
                return Err(reject_at("unknown_child", &child));
            }
            if child == ROOT_ID {
                return Err(reject_at("root_is_child", &id_of(c)));
            }
            if parent_of.contains_key(&child) {
                return Err(reject_at("shared_child", &child));
            }
            parent_of.insert(child, id_of(c));
        }
    }

    let mut depth_of: HashMap<String, usize> = HashMap::from([(ROOT_ID.to_string(), 1)]);
    let mut queue: VecDeque<String> = VecDeque::from([ROOT_ID.to_string()]);
    while let Some(id) = queue.pop_front() {
        let depth = depth_of[&id];
        if depth > MAX_DEPTH {
            return Err(reject_at("too_deep", &id));
        }
        for child in by_id.get(&id).map(|c| children_of(c)).unwrap_or_default() {
            depth_of.insert(child.clone(), depth + 1);
            queue.push_back(child);
        }
    }
    for c in &comps {
        let id = id_of(c);
        if !depth_of.contains_key(&id) {
            return Err(reject_at("unreachable", &id));
        }
    }

    for c in &comps {
        if c.get("component").and_then(Value::as_str) != Some("Table") {
            continue;
        }
        let width = c
            .get("columns")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let rows = c
            .get("rows")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if rows
            .iter()
            .any(|r| r.as_array().map_or(0, Vec::len) != width)
        {
            return Err(reject_at("table_row_width", &id_of(c)));
        }
    }

    // v2 누르는 컴포넌트(R5). 개수 → 라벨 글자 → 선택지 값 중복 순서(shared 와 같다).
    // 에이전트 층의 TextField 는 v10 입력이라 세지 않는다(서버 층에서는 ask 답 칸이라 센다).
    let is_action = |c: &&&Map<String, Value>| {
        c.get("component").and_then(Value::as_str).is_some_and(|n| {
            ACTION_COMPONENTS.contains(&n) && !(tier == UiTier::Agent && n == "TextField")
        })
    };
    let actions: Vec<&&Map<String, Value>> = comps.iter().filter(is_action).collect();
    if actions.len() > ACTIONS_MAX {
        return Err(reject("too_many_actions"));
    }
    let options_of = |c: &Map<String, Value>| -> Vec<Value> {
        c.get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    for c in &actions {
        let mut labels: Vec<String> = c
            .get("label")
            .and_then(Value::as_str)
            .map(str::to_string)
            .into_iter()
            .collect();
        labels.extend(
            options_of(c)
                .iter()
                .filter_map(|o| o["label"].as_str().map(str::to_string)),
        );
        if labels.iter().any(|l| has_forbidden_label_char(l)) {
            return Err(reject_at("label_chars", &id_of(c)));
        }
    }
    for c in &actions {
        let values: Vec<String> = options_of(c)
            .iter()
            .filter_map(|o| o["value"].as_str().map(str::to_string))
            .collect();
        let distinct: std::collections::HashSet<&String> = values.iter().collect();
        if distinct.len() != values.len() {
            return Err(reject_at("duplicate_option", &id_of(c)));
        }
    }
    // v4 링크: 목적지 모양 → 보이는 글자(라벨 금지 글자) 순서.
    for c in &comps {
        for (text, href) in links_of(c) {
            if !href_ok(&href) {
                return Err(reject_at("bad_link", &id_of(c)));
            }
            if has_forbidden_label_char(&text) {
                return Err(reject_at("label_chars", &id_of(c)));
            }
        }
        // spans 는 한 문단으로 그린다 — 링크 아닌 조각의 bidi 글자가 뒤 링크·host 표시를 뒤집지 못하게 모든 조각에 건다.
        if c.get("component").and_then(Value::as_str) == Some("Text")
            && c.get("spans")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|sp| sp["text"].as_str().is_some_and(has_forbidden_label_char))
        {
            return Err(reject_at("label_chars", &id_of(c)));
        }
    }
    // v5 Checklist: 제목·항목 라벨 글자(label_chars) → 항목 id 중복(duplicate_option). 누르는 컴포넌트 개수에 세지 않는다.
    let checklists: Vec<&&Map<String, Value>> = comps
        .iter()
        .filter(|c| c.get("component").and_then(Value::as_str) == Some("Checklist"))
        .collect();
    let items_of = |c: &Map<String, Value>| -> Vec<Value> {
        c.get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    for c in &checklists {
        let title_bad = c
            .get("title")
            .and_then(Value::as_str)
            .is_some_and(has_forbidden_label_char);
        let label_bad = items_of(c)
            .iter()
            .any(|i| i["label"].as_str().is_some_and(has_forbidden_label_char));
        if title_bad || label_bad {
            return Err(reject_at("label_chars", &id_of(c)));
        }
    }
    for c in &checklists {
        let ids: Vec<String> = items_of(c)
            .iter()
            .filter_map(|i| i["id"].as_str().map(str::to_string))
            .collect();
        let distinct: std::collections::HashSet<&String> = ids.iter().collect();
        if distinct.len() != ids.len() {
            return Err(reject_at("duplicate_option", &id_of(c)));
        }
    }
    // v8 Image·v9 Video·AudioPlayer: 대체 글은 라벨과 같은 금지 글자 표(label_chars). 첨부 참조는 저장 때 DB 로 본다.
    // v9 Tabs 제목도 같은 표를 탄다.
    for c in &comps {
        let tab_bad = c
            .get("tabs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|t| t["title"].as_str().is_some_and(has_forbidden_label_char));
        if c.get("component").and_then(Value::as_str) == Some("Tabs") && tab_bad {
            return Err(reject_at("label_chars", &id_of(c)));
        }
    }
    for c in &comps {
        if matches!(
            c.get("component").and_then(Value::as_str),
            Some("Image" | "Video" | "AudioPlayer")
        ) && c
            .get("description")
            .and_then(Value::as_str)
            .is_some_and(has_forbidden_label_char)
        {
            return Err(reject_at("label_chars", &id_of(c)));
        }
    }
    check_v10(ui, &comps, tier)
}

// ---- v10 입력·바인딩·함수(shared `checkUiStructure` 의 v10 갈래와 같은 순서) ----

/// 바인딩 경로 `^(/[A-Za-z0-9_-]{1,32}){1,4}$`(`~` 이스케이프 없음, 깊이 ≤4).
pub fn binding_path_ok(p: &str) -> bool {
    let Some(rest) = p.strip_prefix('/') else {
        return false;
    };
    let segs: Vec<&str> = rest.split('/').collect();
    (1..=4).contains(&segs.len())
        && segs.iter().all(|s| {
            (1..=32).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                && !BINDING_PATH_RESERVED.contains(s)
        })
}

/// 바인딩 경로에 쓸 수 없는 마디(shared `A2UI_BINDING_PATH_RESERVED`).
const BINDING_PATH_RESERVED: [&str; 3] = ["__proto__", "constructor", "prototype"];

/// 그림 하나의 checks 안 regex 호출 상한(shared `A2UI_MAX_REGEX_CALLS`, too_many_regex).
const REGEX_CALLS_MAX: usize = 20;

/// 함수 호출 트리 안 regex 호출 수(shared `a2uiCountRegexCalls`).
fn count_regex_calls(call: &Value) -> usize {
    let Some(name) = call.get("call").and_then(Value::as_str) else {
        return 0;
    };
    let own = usize::from(name == "regex");
    own + call
        .get("args")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|m| m.values())
        .map(|v| match v {
            Value::Array(a) => a.iter().map(count_regex_calls).sum(),
            _ => count_regex_calls(v),
        })
        .sum::<usize>()
}

/// 함수가 놓인 자리(shared `CallPlace`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Check,
    Display,
    Action,
}

/// 인자 종류(shared `ArgKind`).
#[derive(Clone, Copy)]
enum Arg {
    Operand,
    Calls,
    Call,
    Pattern,
    Int1000,
    Number,
    Decimals,
    Bool,
    Currency,
    DateFormat,
    Short,
    Template,
    Url,
}

/// 함수 표(shared `FUNCTION_ARGS`) — (이름, 자리, 필수 인자, 인자와 종류).
type FnSpec = (
    &'static str,
    Place,
    &'static [&'static str],
    &'static [(&'static str, Arg)],
);
const FUNCTION_ARGS: [FnSpec; 14] = [
    (
        "required",
        Place::Check,
        &["value"],
        &[("value", Arg::Operand)],
    ),
    (
        "regex",
        Place::Check,
        &["value", "pattern"],
        &[("value", Arg::Operand), ("pattern", Arg::Pattern)],
    ),
    (
        "length",
        Place::Check,
        &["value"],
        &[
            ("value", Arg::Operand),
            ("min", Arg::Int1000),
            ("max", Arg::Int1000),
        ],
    ),
    (
        "numeric",
        Place::Check,
        &["value"],
        &[
            ("value", Arg::Operand),
            ("min", Arg::Number),
            ("max", Arg::Number),
        ],
    ),
    (
        "email",
        Place::Check,
        &["value"],
        &[("value", Arg::Operand)],
    ),
    ("and", Place::Check, &["values"], &[("values", Arg::Calls)]),
    ("or", Place::Check, &["values"], &[("values", Arg::Calls)]),
    ("not", Place::Check, &["value"], &[("value", Arg::Call)]),
    (
        "formatString",
        Place::Display,
        &["value"],
        &[("value", Arg::Template)],
    ),
    (
        "formatNumber",
        Place::Display,
        &["value"],
        &[
            ("value", Arg::Operand),
            ("decimals", Arg::Decimals),
            ("grouping", Arg::Bool),
        ],
    ),
    (
        "formatCurrency",
        Place::Display,
        &["value", "currency"],
        &[("value", Arg::Operand), ("currency", Arg::Currency)],
    ),
    (
        "formatDate",
        Place::Display,
        &["value"],
        &[("value", Arg::Operand), ("format", Arg::DateFormat)],
    ),
    (
        "pluralize",
        Place::Display,
        &["value", "one", "other"],
        &[
            ("value", Arg::Operand),
            ("zero", Arg::Short),
            ("one", Arg::Short),
            ("other", Arg::Short),
        ],
    ),
    ("openUrl", Place::Action, &["url"], &[("url", Arg::Url)]),
];

/// JS `string.length`(UTF-16 단위) — shared 가 손으로 재는 글자 수와 같게.
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// shared `isA2uiBinding` — 키가 `path` 하나뿐이고 글자.
fn path_of(v: &Value) -> Option<&str> {
    v.as_object()
        .filter(|o| o.len() == 1)
        .and_then(|o| o.get("path"))
        .and_then(Value::as_str)
}

/// shared `Number.isInteger(v) && 0 <= v <= max`.
fn int_upto(v: &Value, max: u64) -> bool {
    int_of(v).is_some_and(|n| n <= max)
}

/// formatString 의 `${...}` 칸은 `${/path}` 뿐이다(shared `formatStringSlotsOk`). 닫히지 않은 `${` 도 거절.
fn format_string_slots_ok(s: &str) -> bool {
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        let after = &rest[i + 2..];
        let Some(end) = after.find('}') else {
            return false;
        };
        if !binding_path_ok(&after[..end]) {
            return false;
        }
        rest = &after[end + 1..];
    }
    true
}

const REGEX_REPEAT_MAX: u32 = 100;
const RX_SYNTAX: &str = "^$\\.|?*+()[]{}";
const RX_CLASS_ESC: &str = "dDwWsS";

/// regex 검사 패턴의 안전한 부분집합(shared `a2uiRegexPatternSafe` 와 같은 규칙·같은 순서).
/// 렌더러(JS·Dart)는 되돌아가며 찾는 엔진이라 중첩 반복 꼴과 세 엔진이 다르게 읽는 문법을 막는다.
fn regex_pattern_safe(p: &str) -> bool {
    let cs: Vec<char> = p.chars().collect();
    let n = cs.len();
    let at = |k: usize| cs.get(k).copied();
    let bad = |c: char| (c as u32) < 0x20 || c as u32 == 0x7f;
    let mut i = 0usize;
    let mut unbounded = 0u32;
    let mut product: u64 = 1;
    let mut alts: Vec<u64> = vec![1];
    let mut quantifiable = false;
    macro_rules! mul {
        ($k:expr) => {{
            product = product.saturating_mul($k);
            if product > 1024 {
                return false;
            }
        }};
    }
    if at(0) != Some('^') {
        return false;
    }
    while i < n {
        let c = cs[i];
        match c {
            '(' => {
                if at(i + 1) == Some('?') {
                    if at(i + 2) != Some(':') {
                        return false;
                    }
                    i += 3;
                } else {
                    i += 1;
                }
                alts.push(1);
                quantifiable = false;
            }
            ')' => {
                if alts.len() < 2 {
                    return false;
                }
                let a = alts.pop().unwrap_or(1);
                mul!(a);
                i += 1;
                quantifiable = false;
            }
            '|' => {
                if alts.len() < 2 {
                    return false;
                }
                if let Some(last) = alts.last_mut() {
                    *last += 1;
                }
                i += 1;
                quantifiable = false;
            }
            '^' | '$' => {
                i += 1;
                quantifiable = false;
            }
            '*' | '+' | '?' | '{' => {
                if !quantifiable {
                    return false;
                }
                quantifiable = false;
                if c == '*' || c == '+' {
                    unbounded += 1;
                    i += 1;
                } else if c == '?' {
                    mul!(2);
                    i += 1;
                } else {
                    let mut j = i + 1;
                    let num = |j: &mut usize| -> Option<u32> {
                        let mut s = String::new();
                        while let Some(d) = cs.get(*j).copied().filter(char::is_ascii_digit) {
                            if s.len() >= 4 {
                                break;
                            }
                            s.push(d);
                            *j += 1;
                        }
                        if s.is_empty() || s.len() > 3 {
                            return None;
                        }
                        s.parse::<u32>().ok().filter(|v| *v <= REGEX_REPEAT_MAX)
                    };
                    let Some(lo) = num(&mut j) else { return false };
                    match at(j) {
                        Some('}') => j += 1,
                        Some(',') => {
                            j += 1;
                            if at(j) == Some('}') {
                                unbounded += 1;
                                j += 1;
                            } else {
                                let Some(hi) = num(&mut j) else { return false };
                                if hi < lo || at(j) != Some('}') {
                                    return false;
                                }
                                j += 1;
                                mul!(u64::from(hi - lo + 1));
                            }
                        }
                        _ => return false,
                    }
                    i = j;
                }
            }
            '[' => {
                i += 1;
                if at(i) == Some('^') {
                    i += 1;
                }
                let mut items = 0usize;
                // 한 원소: (한 글자인가, 코드값, 맨몸 '-' 인가)
                let atom = |i: &mut usize| -> Option<(bool, u32, bool)> {
                    let e = cs.get(*i).copied()?;
                    if e == '[' || e == ']' || bad(e) {
                        return None;
                    }
                    let next = cs.get(*i + 1).copied();
                    if (e == '&' && next == Some('&')) || (e == '~' && next == Some('~')) {
                        return None;
                    }
                    if e == '\\' {
                        let f = next?;
                        *i += 2;
                        if RX_CLASS_ESC.contains(f) {
                            return Some((false, 0, false));
                        }
                        if f == 'n' {
                            return Some((true, 10, false));
                        }
                        if f == 't' {
                            return Some((true, 9, false));
                        }
                        if RX_SYNTAX.contains(f) || f == '-' {
                            return Some((true, f as u32, false));
                        }
                        return None;
                    }
                    *i += 1;
                    Some((true, e as u32, e == '-'))
                };
                loop {
                    let Some(d) = at(i) else { return false };
                    if d == ']' {
                        if items == 0 {
                            return false;
                        }
                        i += 1;
                        break;
                    }
                    if d == '-' && !(items == 0 || at(i + 1) == Some(']')) {
                        return false;
                    }
                    let Some(a) = atom(&mut i) else { return false };
                    items += 1;
                    if at(i) == Some('-') && i + 1 < n && at(i + 1) != Some(']') {
                        if !a.0 || a.2 {
                            return false;
                        }
                        i += 1;
                        if at(i) == Some('-') {
                            return false;
                        }
                        let Some(b) = atom(&mut i) else { return false };
                        if !b.0 || b.1 < a.1 {
                            return false;
                        }
                        if at(i) == Some('-') && at(i + 1) != Some(']') {
                            return false;
                        }
                    }
                }
                quantifiable = true;
            }
            '\\' => {
                let Some(f) = at(i + 1) else { return false };
                if !(RX_CLASS_ESC.contains(f) || f == 'n' || f == 't' || RX_SYNTAX.contains(f)) {
                    return false;
                }
                i += 2;
                quantifiable = true;
            }
            ']' | '}' => return false,
            _ if bad(c) => return false,
            _ => {
                i += 1;
                quantifiable = true;
            }
        }
    }
    if alts.len() != 1 {
        return false;
    }
    mul!(alts[0]);
    if unbounded > 1 {
        return false;
    }
    product <= if unbounded == 1 { 16 } else { 1024 }
}

/// JS `new RegExp(p, 'u')` 의 근사 — Rust regex 로 컴파일되면 받는다(크기 상한 둠).
fn regex_pattern_ok(p: &str) -> bool {
    regex::RegexBuilder::new(p)
        .size_limit(1 << 20)
        .build()
        .is_ok()
}

/// 함수 부름 하나(와 중첩)를 본다. 문제가 있으면 코드(shared `checkCall`). `depth` 는 1부터.
fn check_call(call: &Value, place: Place, depth: usize) -> Option<&'static str> {
    let name = call.get("call").and_then(Value::as_str);
    let (Some(name), true) = (name, depth <= FUNCTION_DEPTH_MAX && call.is_object()) else {
        return Some("bad_function");
    };
    let Some((_, p, required, kinds)) = FUNCTION_ARGS.iter().find(|f| f.0 == name) else {
        return Some("bad_function");
    };
    if *p != place {
        return Some("bad_function");
    }
    let empty = Map::new();
    let args = match call.get("args") {
        None => &empty,
        Some(Value::Object(m)) => m,
        Some(_) => return Some("bad_function"),
    };
    if required.iter().any(|k| !args.contains_key(*k)) {
        return Some("bad_function");
    }
    for (k, v) in args {
        let Some((_, kind)) = kinds.iter().find(|(n, _)| n == k) else {
            return Some("bad_function");
        };
        if let Some(code) = check_arg(*kind, v, place, depth) {
            return Some(code);
        }
    }
    None
}

fn check_arg(kind: Arg, v: &Value, place: Place, depth: usize) -> Option<&'static str> {
    let fail = |ok: bool| if ok { None } else { Some("bad_function") };
    match kind {
        Arg::Operand => {
            if let Some(p) = path_of(v) {
                return (!binding_path_ok(p)).then_some("bad_binding");
            }
            match v {
                Value::String(s) => fail(js_len(s) <= DATA_LEAF_MAX),
                Value::Number(n) => fail(n.as_f64().is_some_and(f64::is_finite)),
                Value::Bool(_) | Value::Null => None,
                _ => Some("bad_function"),
            }
        }
        Arg::Call => check_call(v, place, depth + 1),
        Arg::Calls => {
            let Some(a) = v
                .as_array()
                .filter(|a| (LOGIC_VALUES_MIN..=LOGIC_VALUES_MAX).contains(&a.len()))
            else {
                return Some("bad_function");
            };
            a.iter().find_map(|x| check_call(x, place, depth + 1))
        }
        Arg::Pattern => fail(v.as_str().is_some_and(|p| {
            (1..=REGEX_PATTERN_MAX).contains(&js_len(p))
                && regex_pattern_safe(p)
                && regex_pattern_ok(p)
        })),
        Arg::Int1000 => fail(int_upto(v, LENGTH_ARG_MAX)),
        Arg::Number => fail(v.as_f64().is_some_and(f64::is_finite)),
        Arg::Decimals => fail(int_upto(v, DECIMALS_MAX)),
        Arg::Bool => fail(v.is_boolean()),
        Arg::Currency => fail(
            v.as_str()
                .is_some_and(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase())),
        ),
        Arg::DateFormat => fail(enum_ok(v, &DATE_FORMATS)),
        Arg::Short => fail(
            v.as_str()
                .is_some_and(|s| js_len(s) <= PLURAL_MAX && !has_forbidden_label_char(s)),
        ),
        Arg::Template => fail(
            v.as_str()
                .is_some_and(|s| js_len(s) <= FORMAT_STRING_MAX && format_string_slots_ok(s)),
        ),
        Arg::Url => (!v.as_str().is_some_and(href_ok)).then_some("bad_link"),
    }
}

/// `YYYY-MM-DD`·`HH:MM`·`YYYY-MM-DDTHH:MM` — 켜진 칸에 맞는 꼴(shared `a2uiDateTimeFormat`).
fn date_time_str_ok(s: &str, date: bool, time: bool) -> bool {
    let digits = |x: &str| x.bytes().all(|b| b.is_ascii_digit());
    let num = |x: &str| x.parse::<u32>().unwrap_or(u32::MAX);
    let date_ok = |d: &str| {
        let b = d.as_bytes();
        b.len() == 10
            && b[4] == b'-'
            && b[7] == b'-'
            && digits(&d[0..4])
            && digits(&d[5..7])
            && digits(&d[8..10])
            && (1..=12).contains(&num(&d[5..7]))
            && (1..=31).contains(&num(&d[8..10]))
    };
    let time_ok = |t: &str| {
        let b = t.as_bytes();
        b.len() == 5
            && b[2] == b':'
            && digits(&t[0..2])
            && digits(&t[3..5])
            && num(&t[0..2]) <= 23
            && num(&t[3..5]) <= 59
    };
    match (date, time) {
        (true, false) => date_ok(s),
        (false, true) => time_ok(s),
        (true, true) => {
            s.len() == 16
                && s.is_char_boundary(10)
                && s.as_bytes()[10] == b'T'
                && date_ok(&s[..10])
                && time_ok(&s[11..])
        }
        (false, false) => false,
    }
}

fn date_flags(c: &Map<String, Value>) -> (bool, bool) {
    (
        c.get("enableDate").and_then(Value::as_bool).unwrap_or(true),
        c.get("enableTime")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    )
}

/// 입력 하나의 범위·꼴(`bad_input`, shared `checkInputShape`). 문제가 있으면 참.
fn input_shape_bad(c: &Map<String, Value>) -> bool {
    match c.get("component").and_then(Value::as_str) {
        Some("Slider") => {
            let f = |k: &str| c.get(k).and_then(Value::as_f64);
            let (Some(min), Some(max)) = (f("min"), f("max")) else {
                return true;
            };
            min >= max || f("step").is_some_and(|st| (max - min) / st > SLIDER_STEPS_MAX)
        }
        Some("DateTimeInput") => {
            let (date, time) = date_flags(c);
            if !date && !time {
                return true;
            }
            let bound = |k: &str| c.get(k).and_then(Value::as_str);
            let (min, max) = (bound("min"), bound("max"));
            min.is_some_and(|m| !date_time_str_ok(m, date, time))
                || max.is_some_and(|m| !date_time_str_ok(m, date, time))
                || matches!((min, max), (Some(a), Some(b)) if a > b)
        }
        _ => false,
    }
}

/// 입력 컴포넌트인가 — 서버 층 TextField(ask 답 칸, 바인딩 없음)는 입력이 아니라 누름이다.
fn is_input(c: &Map<String, Value>, tier: UiTier) -> bool {
    c.get("component").and_then(Value::as_str).is_some_and(|n| {
        INPUT_COMPONENTS.contains(&n) && !(n == "TextField" && tier != UiTier::Agent)
    })
}

/// 데이터 모델 키 한 칸(= 경로 한 조각) `^[A-Za-z0-9_-]{1,32}$`.
fn data_key_ok(k: &str) -> bool {
    (1..=32).contains(&k.len())
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// updateDataModel value(shared `checkDataModel`): 크기·깊이·키·잎.
fn data_model_ok(value: &Value) -> bool {
    fn walk(v: &Value, depth: usize) -> bool {
        match v {
            Value::Null | Value::Bool(_) => true,
            Value::String(s) => js_len(s) <= DATA_LEAF_MAX,
            Value::Number(n) => n.as_f64().is_some_and(f64::is_finite),
            Value::Array(_) => false,
            Value::Object(o) => {
                depth <= DATA_MODEL_DEPTH_MAX
                    && o.iter().all(|(k, x)| data_key_ok(k) && walk(x, depth + 1))
            }
        }
    }
    value.is_object()
        && serde_json::to_vec(value).map_or(usize::MAX, |b| b.len()) <= DATA_MODEL_MAX_BYTES
        && walk(value, 1)
}

/// v10 — 입력·바인딩·함수·context·데이터 모델. 구조 검사의 마지막 단계(shared `checkUiV10` 과 같은 순서).
fn check_v10(ui: &Value, comps: &[&Map<String, Value>], tier: UiTier) -> Result<(), UiReject> {
    let id_of = |c: &Map<String, Value>| {
        c.get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let inputs: Vec<&&Map<String, Value>> = comps.iter().filter(|c| is_input(c, tier)).collect();
    if inputs.len() > INPUTS_MAX {
        return Err(reject("too_many_inputs"));
    }
    let mut input_paths: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for c in &inputs {
        match c.get("value").and_then(path_of) {
            Some(p) if binding_path_ok(p) => {
                input_paths.insert(p);
            }
            _ => return Err(reject_at("bad_binding", &id_of(c))),
        }
        if c.get("label")
            .and_then(Value::as_str)
            .is_some_and(has_forbidden_label_char)
        {
            return Err(reject_at("label_chars", &id_of(c)));
        }
        if input_shape_bad(c) {
            return Err(reject_at("bad_input", &id_of(c)));
        }
    }
    for c in comps {
        let name = c.get("component").and_then(Value::as_str);
        for ch in c
            .get("checks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if ch["message"].as_str().is_some_and(has_forbidden_label_char) {
                return Err(reject_at("label_chars", &id_of(c)));
            }
            if let Some(code) = check_call(&ch["condition"], Place::Check, 1) {
                return Err(reject_at(code, &id_of(c)));
            }
        }
        if name == Some("Text")
            && let Some(t) = c.get("text").filter(|t| !t.is_string())
        {
            if t.get("call").is_some_and(Value::is_string) {
                if let Some(code) = check_call(t, Place::Display, 1) {
                    return Err(reject_at(code, &id_of(c)));
                }
            } else if !path_of(t).is_some_and(binding_path_ok) {
                return Err(reject_at("bad_binding", &id_of(c)));
            }
        }
        if name == Some("Button") {
            if let Some(f) = c.get("action").map(|a| &a["functionCall"])
                && let Some(code) = check_call(f, Place::Action, 1)
            {
                return Err(reject_at(code, &id_of(c)));
            }
            for b in c
                .get("context")
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(|m| m.values())
            {
                let p = path_of(b).unwrap_or("");
                if !binding_path_ok(p) {
                    return Err(reject_at("bad_binding", &id_of(c)));
                }
                if !input_paths.contains(p) {
                    return Err(reject_at("unbound_context", &id_of(c)));
                }
            }
        }
    }
    let regex_calls: usize = comps
        .iter()
        .flat_map(|c| {
            c.get("checks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .map(|ch| count_regex_calls(&ch["condition"]))
        .sum();
    if regex_calls > REGEX_CALLS_MAX {
        return Err(reject("too_many_regex"));
    }
    if let Some(dm) = ui.get(2)
        && !data_model_ok(&dm["updateDataModel"]["value"])
    {
        return Err(reject("bad_data_model"));
    }
    Ok(())
}

/// 누름 `values` 의 값 하나를 저장된 `ui` 의 입력(바인딩된 컴포넌트)에 대어 다시 본다(서버, 누름 길).
/// CheckBox 참거짓 · TextField 글자 ≤ maxLength(number 변형은 유한 수로 읽혀야) · Slider 범위·눈금 · DateTimeInput 꼴·범위.
/// 그 밖 컴포넌트는 거짓.
pub fn input_value_ok(comp: &Value, v: &Value) -> bool {
    let Some(c) = comp.as_object() else {
        return false;
    };
    match c.get("component").and_then(Value::as_str) {
        Some("CheckBox") => v.is_boolean(),
        Some("TextField") => {
            let Some(s) = v.as_str() else { return false };
            let max = c
                .get("maxLength")
                .and_then(int_of)
                .map_or(TEXT_FIELD_MAX_LENGTH_DEFAULT, |n| n as usize);
            s.chars().count() <= max
                && (c.get("variant").and_then(Value::as_str) != Some("number")
                    || s.trim().parse::<f64>().is_ok_and(f64::is_finite))
        }
        Some("Slider") => {
            let Some(x) = v.as_f64().filter(|x| x.is_finite()) else {
                return false;
            };
            let f = |k: &str| c.get(k).and_then(Value::as_f64);
            let (Some(min), Some(max)) = (f("min"), f("max")) else {
                return false;
            };
            if !(min..=max).contains(&x) {
                return false;
            }
            f("step").is_none_or(|st| {
                let k = (x - min) / st;
                (k - k.round()).abs() <= 1e-9 * k.abs().max(1.0)
            })
        }
        Some("DateTimeInput") => {
            let Some(s) = v.as_str() else { return false };
            let (date, time) = date_flags(c);
            let bound = |k: &str| c.get(k).and_then(Value::as_str);
            date_time_str_ok(s, date, time)
                && bound("min").is_none_or(|m| m <= s)
                && bound("max").is_none_or(|m| s <= m)
        }
        _ => false,
    }
}

/// 저장된 `ui` 에서 바인딩 경로가 `path` 인 입력 컴포넌트(첫째).
pub fn input_bound_to<'a>(ui: &'a Value, path: &str) -> Option<&'a Value> {
    ui.get(1)?["updateComponents"]["components"]
        .as_array()?
        .iter()
        .find(|c| {
            c["component"]
                .as_str()
                .is_some_and(|n| INPUT_COMPONENTS.contains(&n))
                && path_of(&c["value"]) == Some(path)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CASES: &str = include_str!("../../../../packages/shared/a2ui/cases.json");
    const TIER_CASES: &str = include_str!("../../../../packages/shared/a2ui/tier-cases.json");
    const PRESS: &str = include_str!("../../../../packages/shared/a2ui/press-routes.json");

    fn tier_named(n: &str) -> UiTier {
        *UiTier::ALL.iter().find(|t| t.name() == n).unwrap()
    }

    #[test]
    fn surface_size_range_matches_schema() {
        let s: Value = serde_json::from_str(include_str!(
            "../../../../packages/shared/a2ui/catalog.schema.json"
        ))
        .unwrap();
        let p = &s["$defs"]["createSurfaceMessage"]["properties"]["createSurface"]["properties"];
        assert_eq!(p["width"]["minimum"].as_u64(), Some(SURFACE_WIDTH_MIN));
        assert_eq!(p["width"]["maximum"].as_u64(), Some(SURFACE_WIDTH_MAX));
        assert_eq!(p["height"]["minimum"].as_u64(), Some(SURFACE_HEIGHT_MIN));
        assert_eq!(p["height"]["maximum"].as_u64(), Some(SURFACE_HEIGHT_MAX));
    }

    /// 서버 층 트리(tier-cases.json)도 TS 와 같은 판정·같은 코드다 — `grant` 에 id·URL·식은 schema 거절.
    #[test]
    fn tier_cases_json_like_ts() {
        let table: Value = serde_json::from_str(TIER_CASES).unwrap();
        assert_eq!(table["catalogId"], CATALOG_ID);
        let cases = table["cases"].as_array().unwrap();
        assert!(cases.len() >= 40, "tier-cases.json shrank: {}", cases.len());
        let mut failed = Vec::new();
        for c in cases {
            let name = c["name"].as_str().unwrap();
            let got = check_ui_tier(&c["ui"], tier_named(c["tier"].as_str().unwrap()));
            let ok = if c["valid"] == true {
                got.is_ok()
            } else {
                got.as_ref().err().map(|r| r.code) == c["code"].as_str()
            };
            if !ok {
                failed.push(format!(
                    "{name}: want valid={} code={:?}, got {got:?}",
                    c["valid"], c["code"]
                ));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// B1: 에이전트 입구(`message.post` = AgentPost)는 서버 전용 컴포넌트 5개를 모두 `unsupported` 로 거절한다.
    #[test]
    fn agent_entrance_refuses_server_only_components() {
        let table: Value = serde_json::from_str(CASES).unwrap();
        let server_only: Vec<&str> = COMPONENTS
            .iter()
            .copied()
            .filter(|n| !AGENT_COMPONENTS.contains(n))
            .collect();
        assert_eq!(
            server_only,
            ["BundleRow", "ScopeList", "GrantButton", "AccountSelect"]
        );
        for n in server_only {
            let name = format!("agent-refuses-{}", n.to_lowercase());
            let ui = table["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == name.as_str())
                .unwrap_or_else(|| panic!("{name}"))["ui"]
                .clone();
            for usage in [UiUse::Agent, UiUse::ViewOnly] {
                assert_eq!(
                    check_ui_for(&ui, usage).unwrap_err().code,
                    "unsupported",
                    "{n} {usage:?}"
                );
            }
            // 스키마만으로는 받는다 — 층 검사가 빠지면 위 단언이 빨개진다.
            assert!(schema_ok(&ui), "{n}");
        }
        // 서버가 지은 트리도 에이전트 입구에서는 통째로 거절이다 — 서버 전용 컴포넌트는 `unsupported`, v10 부터 에이전트
        // 층에도 있는 TextField 의 ask 꼴(바인딩 없음)은 `bad_binding`, 에이전트 상한(40)을 넘는 선택지는 `schema`.
        let tiers: Value = serde_json::from_str(TIER_CASES).unwrap();
        for c in tiers["cases"].as_array().unwrap() {
            if c["valid"] == true && c["name"] != "choice-plan-start" {
                let code = check_ui(&c["ui"]).unwrap_err().code;
                assert!(
                    ["unsupported", "bad_binding", "schema"].contains(&code),
                    "{}: {code}",
                    c["name"]
                );
            }
        }
    }

    /// 층 표가 스키마 `x-harkroom-tiers` 와 같고, 에이전트 층은 v2 의 6개 그대로다.
    #[test]
    fn tiers_match_schema_file() {
        let s: Value = serde_json::from_str(SCHEMA).unwrap();
        let t = &s["x-harkroom-tiers"];
        for tier in UiTier::ALL {
            assert_eq!(
                t[tier.name()],
                serde_json::json!(tier.allowed()),
                "{}",
                tier.name()
            );
        }
        let mut keys: Vec<&String> = t
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| *k != "description")
            .collect();
        keys.sort();
        assert_eq!(keys, ["agent", "server_choice", "server_grant"]);
        assert_eq!(
            AGENT_COMPONENTS,
            [
                "Column",
                "Text",
                "Table",
                "Stat",
                "Button",
                "ChoicePicker",
                "Checklist",
                "Row",
                "Divider",
                "Card",
                "Image",
                "List",
                "Tabs",
                "Modal",
                "Icon",
                "Video",
                "AudioPlayer",
                "CheckBox",
                "TextField",
                "DateTimeInput",
                "Slider"
            ]
        );
        assert_eq!(
            s["$defs"]["grantKind"]["enum"],
            serde_json::json!(GRANT_KINDS)
        );
    }

    /// B5①: 누름 길 표가 shared 파일과 같고, 표에 없는 쌍(cases 의 null)은 None 이다.
    #[test]
    fn press_routes_match_shared() {
        let p: Value = serde_json::from_str(PRESS).unwrap();
        let rows: Vec<(String, String, String)> = p["routes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let f = |k: &str| r[k].as_str().unwrap().to_string();
                (f("origin"), f("component"), f("route"))
            })
            .collect();
        let mine: Vec<(String, String, String)> = PRESS_ROUTES
            .iter()
            .map(|(o, c, r)| (o.to_string(), c.to_string(), r.to_string()))
            .collect();
        assert_eq!(rows, mine);
        let names: Vec<&str> = UiTier::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(p["origins"], serde_json::json!(names));
        let grants: Vec<(String, String)> = p["grantRoutes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| {
                (
                    g["grant"].as_str().unwrap().to_string(),
                    g["route"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        let mine_g: Vec<(String, String)> = GRANT_ROUTES
            .iter()
            .map(|(g, r)| (g.to_string(), r.to_string()))
            .collect();
        assert_eq!(grants, mine_g);
        for c in p["cases"].as_array().unwrap() {
            let got = press_route(
                c["origin"].as_str().unwrap(),
                c["component"].as_str().unwrap(),
            );
            assert_eq!(got, c["route"].as_str(), "{c}");
        }
        for (o, comp, _) in PRESS_ROUTES {
            assert!(tier_named(o).allowed().contains(&comp), "{o}.{comp}");
        }
    }
    const SCHEMA: &str = include_str!("../../../../packages/shared/a2ui/catalog.schema.json");

    /// cases.json 을 그대로 돌린다 — ajv + `checkUiStructure`(TS) 와 같은 판정·같은 코드여야 한다.
    #[test]
    fn cases_json_like_ts() {
        let table: Value = serde_json::from_str(CASES).unwrap();
        assert_eq!(table["catalogId"], CATALOG_ID);
        let cases = table["cases"].as_array().unwrap();
        assert!(cases.len() >= 32, "cases.json shrank: {}", cases.len());
        let mut failed = Vec::new();
        for c in cases {
            let name = c["name"].as_str().unwrap();
            let got = check_ui(&c["ui"]);
            let ok = if c["valid"] == true {
                got.is_ok()
            } else {
                got.as_ref().err().map(|r| r.code) == c["code"].as_str()
            };
            if !ok {
                failed.push(format!(
                    "{name}: want valid={} code={:?}, got {got:?}",
                    c["valid"], c["code"]
                ));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// 손 포팅한 상한·목록이 스키마 파일과 같은지 — 스키마만 고치고 여기를 잊으면 빨개진다.
    #[test]
    fn limits_match_schema_file() {
        let s: Value = serde_json::from_str(SCHEMA).unwrap();
        let d = &s["$defs"];
        let n = |v: &Value| v.as_u64().unwrap() as usize;
        assert_eq!(s["x-harkroom-catalog"]["catalogId"], CATALOG_ID);
        assert_eq!(
            d["createSurfaceMessage"]["properties"]["createSurface"]["properties"]["catalogId"]["const"],
            CATALOG_ID
        );
        let names: Vec<&str> = d["component"]["properties"]["component"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(names, COMPONENTS);
        assert_eq!(d["id"]["pattern"], "^[A-Za-z0-9_-]{1,64}$");
        assert_eq!(n(&d["shortText"]["maxLength"]), SHORT_TEXT_MAX);
        assert_eq!(n(&d["cell"]["oneOf"][0]["maxLength"]), CELL_MAX);
        let uc = &d["updateComponentsMessage"]["properties"]["updateComponents"]["properties"]["components"];
        assert_eq!(n(&uc["maxItems"]), COMPONENTS_MAX);
        assert_eq!(
            n(&d["Column"]["properties"]["children"]["maxItems"]),
            CHILDREN_MAX
        );
        assert_eq!(
            n(&d["Text"]["properties"]["text"]["anyOf"][0]["maxLength"]),
            TEXT_MAX
        );
        assert_eq!(
            n(&d["Table"]["properties"]["columns"]["maxItems"]),
            COLUMNS_MAX
        );
        assert_eq!(n(&d["Table"]["properties"]["rows"]["maxItems"]), ROWS_MAX);
        assert_eq!(
            n(&d["Table"]["properties"]["rows"]["items"]["maxItems"]),
            COLUMNS_MAX
        );
        assert_eq!(
            n(&d["Stat"]["properties"]["value"]["maxLength"]),
            STAT_VALUE_MAX
        );
        assert_eq!(
            n(&d["Stat"]["properties"]["unit"]["maxLength"]),
            STAT_UNIT_MAX
        );
        assert_eq!(
            n(&d["Stat"]["properties"]["delta"]["maxLength"]),
            STAT_DELTA_MAX
        );
        // 닫힌 객체의 키 목록도 대조한다(모르는 속성 거절의 바탕).
        let keys = |name: &str| -> Vec<String> {
            let mut k: Vec<String> = d[name]["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            k.sort();
            k
        };
        assert_eq!(
            keys("Column"),
            ["align", "children", "component", "id", "justify", "weight"]
        );
        // v7 Column 정렬은 Row 와 같은 값, Divider·Card 는 표준 칸만.
        assert_eq!(
            d["Column"]["properties"]["justify"]["enum"],
            serde_json::json!(ROW_JUSTIFY)
        );
        assert_eq!(
            d["Column"]["properties"]["align"]["enum"],
            serde_json::json!(ROW_ALIGN)
        );
        assert_eq!(keys("Divider"), ["axis", "component", "id", "weight"]);
        assert_eq!(
            d["Divider"]["properties"]["axis"]["enum"],
            serde_json::json!(DIVIDER_AXIS)
        );
        assert_eq!(keys("Card"), ["child", "component", "id", "weight"]);
        // v8 Image: url 대신 attachmentId, 표준 fit·variant 값, 대체 글 상한.
        assert_eq!(
            keys("Image"),
            [
                "attachmentId",
                "component",
                "description",
                "fit",
                "id",
                "variant",
                "weight"
            ]
        );
        assert_eq!(
            d["Image"]["properties"]["fit"]["enum"],
            serde_json::json!(IMAGE_FIT)
        );
        assert_eq!(
            d["Image"]["properties"]["variant"]["enum"],
            serde_json::json!(IMAGE_VARIANT)
        );
        assert_eq!(
            n(&d["Image"]["properties"]["description"]["maxLength"]),
            IMAGE_DESCRIPTION_MAX
        );
        assert_eq!(
            d["Image"]["required"],
            serde_json::json!(["id", "component", "attachmentId", "description"])
        );
        assert_eq!(
            keys("Text"),
            ["component", "id", "spans", "text", "variant", "weight"]
        );
        assert_eq!(
            keys("Table"),
            ["caption", "columns", "component", "id", "rows", "weight"]
        );
        assert_eq!(
            keys("Stat"),
            [
                "component",
                "delta",
                "id",
                "label",
                "trend",
                "unit",
                "value",
                "weight"
            ]
        );
        // v6 Row — 표준 칸만, 값 목록·상한이 스키마와 같다.
        assert_eq!(
            keys("Row"),
            ["align", "children", "component", "id", "justify", "weight"]
        );
        assert_eq!(
            d["Row"]["properties"]["justify"]["enum"],
            serde_json::json!(ROW_JUSTIFY)
        );
        assert_eq!(
            d["Row"]["properties"]["align"]["enum"],
            serde_json::json!(ROW_ALIGN)
        );
        assert_eq!(
            n(&d["Row"]["properties"]["children"]["maxItems"]),
            CHILDREN_MAX
        );
        assert_eq!(d["weight"]["maximum"].as_f64(), Some(WEIGHT_MAX));
        assert_eq!(d["weight"]["exclusiveMinimum"].as_f64(), Some(0.0));
        for name in AGENT_COMPONENTS {
            assert_eq!(
                d[name]["properties"]["weight"]["$ref"], "#/$defs/weight",
                "{name}"
            );
        }
        for name in COMPONENTS.iter().filter(|n| !AGENT_COMPONENTS.contains(n)) {
            assert!(d[*name]["properties"].get("weight").is_none(), "{name}");
        }
    }

    /// v2 누르는 컴포넌트의 키·상한이 스키마와 같고, 라벨 금지 글자 표가 shared 와 같다(R5 security 4·7).
    #[test]
    fn action_defs_match_schema_and_shared() {
        let s: Value = serde_json::from_str(SCHEMA).unwrap();
        let d = &s["$defs"];
        let keys = |name: &str| -> Vec<String> {
            let mut k: Vec<String> = d[name]["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            k.sort();
            k
        };
        assert_eq!(
            keys("Button"),
            [
                "action",
                "allowedClickers",
                "checks",
                "component",
                "context",
                "id",
                "label",
                "value",
                "weight"
            ]
        );
        assert_eq!(
            keys("ChoicePicker"),
            [
                "allowedClickers",
                "component",
                "id",
                "label",
                "options",
                "weight"
            ]
        );
        assert_eq!(
            d["actionLabel"]["maxLength"].as_u64(),
            Some(ACTION_LABEL_MAX as u64)
        );
        assert_eq!(
            d["choiceOptionLabel"]["maxLength"].as_u64(),
            Some(CHOICE_OPTION_LABEL_MAX as u64)
        );
        assert_eq!(
            d["ChoicePicker"]["properties"]["options"]["items"]["properties"]["label"]["$ref"],
            "#/$defs/choiceOptionLabel"
        );
        assert_eq!(d["actionValue"]["pattern"], "^[a-z0-9_-]{1,32}$");
        let opts = &d["ChoicePicker"]["properties"]["options"];
        assert_eq!(opts["minItems"].as_u64(), Some(OPTIONS_MIN as u64));
        assert_eq!(opts["maxItems"].as_u64(), Some(OPTIONS_MAX as u64));
        assert_eq!(d["allowedClickers"]["enum"], serde_json::json!(CLICKERS));
        // v5 Checklist — 키·상한·notify 가 스키마와 같고, 누르는 컴포넌트·서버 층·누름 길 표에 없다.
        assert_eq!(
            keys("Checklist"),
            [
                "allowedClickers",
                "component",
                "id",
                "items",
                "notify",
                "title",
                "weight"
            ]
        );
        let items = &d["Checklist"]["properties"]["items"];
        assert_eq!(items["minItems"].as_u64(), Some(CHECKLIST_ITEMS_MIN as u64));
        assert_eq!(items["maxItems"].as_u64(), Some(CHECKLIST_ITEMS_MAX as u64));
        assert_eq!(
            items["items"]["properties"]["label"]["maxLength"].as_u64(),
            Some(CHECKLIST_LABEL_MAX as u64)
        );
        assert_eq!(
            items["items"]["properties"]["id"]["pattern"],
            "^[a-z0-9_-]{1,32}$"
        );
        assert_eq!(
            d["Checklist"]["properties"]["notify"]["enum"],
            serde_json::json!(CHECKLIST_NOTIFY)
        );
        assert!(!ACTION_COMPONENTS.contains(&"Checklist"));
        assert!(!SERVER_CHOICE_COMPONENTS.contains(&"Checklist"));
        assert!(!SERVER_GRANT_COMPONENTS.contains(&"Checklist"));
        assert!(PRESS_ROUTES.iter().all(|(_, c, _)| *c != "Checklist"));
        let ts = include_str!("../../../../packages/shared/src/a2ui.ts");
        assert!(ts.contains(&format!("export const A2UI_MAX_ACTIONS = {ACTIONS_MAX};")));
        for (a, b) in LABEL_FORBIDDEN {
            let line = format!("[0x{a:04x}, 0x{b:04x}],");
            assert!(
                ts.contains(&line),
                "shared A2UI_LABEL_FORBIDDEN lacks {line}"
            );
        }
        assert_eq!(ts.matches("  [0x").count(), LABEL_FORBIDDEN.len());
    }

    /// 보기 전용 입구는 버튼을 받지 않는다(조건 10). 에이전트 글은 받는다.
    #[test]
    fn view_only_use_refuses_actions() {
        let table: Value = serde_json::from_str(CASES).unwrap();
        let case = |n: &str| {
            table["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == n)
                .unwrap()["ui"]
                .clone()
        };
        let button = case("button");
        assert!(check_ui_for(&button, UiUse::Agent).is_ok());
        let e = check_ui_for(&button, UiUse::ViewOnly).unwrap_err();
        assert_eq!(
            (e.code, e.id.as_deref()),
            ("actions_not_allowed", Some("b"))
        );
        assert!(check_ui_for(&case("text-only"), UiUse::ViewOnly).is_ok());
        assert_eq!(
            check_ui_for(&case("choice-picker"), UiUse::ViewOnly)
                .unwrap_err()
                .code,
            "actions_not_allowed"
        );
    }

    /// v10 상한·목록이 스키마·shared 와 같다.
    #[test]
    fn v10_limits_match_schema_and_shared() {
        let s: Value = serde_json::from_str(SCHEMA).unwrap();
        let d = &s["$defs"];
        let n = |v: &Value| v.as_u64().unwrap() as usize;
        assert_eq!(s["maxItems"].as_u64(), Some(3));
        assert_eq!(n(&d["checks"]["maxItems"]), CHECKS_MAX);
        assert_eq!(
            n(&d["checks"]["items"]["properties"]["message"]["maxLength"]),
            CHECK_MESSAGE_MAX
        );
        assert_eq!(n(&d["inputLabel"]["maxLength"]), INPUT_LABEL_MAX);
        assert_eq!(
            n(&d["binding"]["properties"]["path"]["maxLength"]),
            BINDING_PATH_SCHEMA_MAX
        );
        assert_eq!(
            n(&d["functionCall"]["properties"]["call"]["maxLength"]),
            CALL_NAME_MAX
        );
        assert_eq!(
            n(&d["functionCall"]["properties"]["args"]["maxProperties"]),
            CALL_ARGS_MAX
        );
        let tf = &d["TextField"]["properties"];
        assert_eq!(
            tf["variant"]["enum"],
            serde_json::json!(TEXT_FIELD_VARIANTS)
        );
        assert_eq!(
            tf["maxLength"]["maximum"].as_u64(),
            Some(TEXT_FIELD_MAX_LENGTH_MAX)
        );
        assert_eq!(
            n(&tf["maxLength"]["default"]),
            TEXT_FIELD_MAX_LENGTH_DEFAULT
        );
        assert_eq!(
            n(&d["DateTimeInput"]["properties"]["max"]["maxLength"]),
            DATE_BOUND_MAX
        );
        assert_eq!(
            d["Slider"]["properties"]["max"]["maximum"].as_f64(),
            Some(SLIDER_ABS_MAX)
        );
        assert_eq!(
            n(&d["Button"]["properties"]["context"]["maxProperties"]),
            CONTEXT_MAX
        );
        let ts = include_str!("../../../../packages/shared/src/a2ui.ts");
        for line in [
            format!("export const A2UI_MAX_INPUTS = {INPUTS_MAX};"),
            format!("export const A2UI_DATA_MODEL_MAX_BYTES = {DATA_MODEL_MAX_BYTES};"),
            format!("export const A2UI_DATA_MODEL_MAX_DEPTH = {DATA_MODEL_DEPTH_MAX};"),
            format!("export const A2UI_DATA_MODEL_STRING_MAX = {DATA_LEAF_MAX};"),
            format!("export const A2UI_MAX_CALL_DEPTH = {FUNCTION_DEPTH_MAX};"),
            format!("export const A2UI_REGEX_PATTERN_MAX = {REGEX_PATTERN_MAX};"),
            format!("export const A2UI_REGEX_REPEAT_MAX = {REGEX_REPEAT_MAX};"),
            format!("export const A2UI_MAX_REGEX_CALLS = {REGEX_CALLS_MAX};"),
            "export const A2UI_BINDING_PATH_RESERVED: readonly string[] = ['__proto__', 'constructor', 'prototype'];".to_string(),
            format!("export const A2UI_FORMAT_STRING_MAX = {FORMAT_STRING_MAX};"),
            "export const A2UI_BINDING_PATH_RE = /^(\\/[A-Za-z0-9_-]{1,32}){1,4}$/;".to_string(),
            "export const A2UI_SLIDER_MAX_STEPS = 10_000;".to_string(),
        ] {
            assert!(ts.contains(&line), "shared lacks {line}");
        }
        let names: Vec<&str> = FUNCTION_ARGS.iter().map(|f| f.0).collect();
        assert_eq!(names, FUNCTIONS);
        let mut joined: Vec<&str> = CHECK_FUNCTIONS.to_vec();
        joined.extend(DISPLAY_FUNCTIONS);
        joined.push("openUrl");
        assert_eq!(joined, FUNCTIONS);
    }

    fn v10_ui(components: Value, data: Option<Value>) -> Value {
        let mut v = serde_json::json!([
            {"version":"1.0","createSurface":{"surfaceId":"s","catalogId":CATALOG_ID}},
            {"version":"1.0","updateComponents":{"surfaceId":"s","components":components}}
        ]);
        if let Some(d) = data {
            v.as_array_mut().unwrap().push(
                serde_json::json!({"version":"1.0","updateDataModel":{"surfaceId":"s","path":"/","value":d}}),
            );
        }
        v
    }

    /// v10 갈래 — 입력·함수·context·데이터 모델의 받음과 거절 코드.
    #[test]
    fn v10_rules() {
        use serde_json::json;
        let form = |extra: Value| {
            let mut comps = vec![
                json!({"id":"root","component":"Column","children":["n","ok"]}),
                json!({"id":"n","component":"TextField","label":"Name","value":{"path":"/form/name"},"maxLength":20,
                    "checks":[{"condition":{"call":"and","args":{"values":[
                        {"call":"required","args":{"value":{"path":"/form/name"}}},
                        {"call":"length","args":{"value":{"path":"/form/name"},"min":2,"max":20}}]}},"message":"2-20 chars"}]}),
                json!({"id":"ok","component":"Button","label":"Send","value":"send","context":{"name":{"path":"/form/name"}}}),
            ];
            if let Value::Object(e) = extra {
                for (k, v) in e {
                    comps[2][k] = v;
                }
            }
            v10_ui(Value::Array(comps), Some(json!({"form":{"name":"Kim"}})))
        };
        assert_eq!(check_ui(&form(json!({}))), Ok(()));
        let code = |ui: &Value| check_ui(ui).err().map(|r| r.code);
        assert_eq!(
            code(&form(json!({"context":{"name":{"path":"/form/other"}}}))),
            Some("unbound_context")
        );
        assert_eq!(
            code(&form(json!({"context":{"name":{"path":"/form/a~b"}}}))),
            Some("bad_binding")
        );
        assert_eq!(
            code(&form(
                json!({"checks":[{"condition":{"call":"formatNumber","args":{"value":1}},"message":"x"}]})
            )),
            Some("bad_function")
        );
        // 깊이 5
        let deep = json!({"call":"not","args":{"value":{"call":"not","args":{"value":{"call":"not","args":{"value":
            {"call":"not","args":{"value":{"call":"required","args":{"value":true}}}}}}}}}});
        assert_eq!(
            code(&form(json!({"checks":[{"condition":deep,"message":"x"}]}))),
            Some("bad_function")
        );
        // 링크 버튼
        let link = |url: &str| {
            v10_ui(
                json!([{"id":"root","component":"Button","label":"Open","action":{"functionCall":{"call":"openUrl","args":{"url":url}}}}]),
                None,
            )
        };
        assert_eq!(check_ui(&link("https://example.com/x")), Ok(()));
        assert_eq!(code(&link("http://example.com/x")), Some("bad_link"));
        // 입력 규칙
        let one = |c: Value| v10_ui(json!([c]), None);
        assert_eq!(
            code(&one(
                json!({"id":"root","component":"Slider","label":"S","value":{"path":"/s"},"min":5,"max":5})
            )),
            Some("bad_input")
        );
        assert_eq!(
            code(&one(
                json!({"id":"root","component":"Slider","label":"S","value":{"path":"/s"},"min":0,"max":1e6,"step":1})
            )),
            Some("bad_input")
        );
        assert_eq!(
            code(&one(
                json!({"id":"root","component":"DateTimeInput","label":"D","value":{"path":"/d"},"min":"2026-13-01"})
            )),
            Some("bad_input")
        );
        assert_eq!(
            code(&one(
                json!({"id":"root","component":"DateTimeInput","label":"D","value":{"path":"/d"},"enableDate":false})
            )),
            Some("bad_input")
        );
        assert_eq!(
            code(&one(
                json!({"id":"root","component":"CheckBox","label":"C"})
            )),
            Some("bad_binding")
        );
        assert_eq!(
            code(&one(
                json!({"id":"root","component":"TextField","label":"P","value":{"path":"/p"},"variant":"obscured"})
            )),
            Some("schema")
        );
        // 데이터 모델
        let dm = |d: Value| {
            v10_ui(
                json!([{"id":"root","component":"Text","text":{"path":"/a"}}]),
                Some(d),
            )
        };
        assert_eq!(check_ui(&dm(json!({"a":"x"}))), Ok(()));
        assert_eq!(code(&dm(json!({"a":[1]}))), Some("bad_data_model"));
        assert_eq!(
            code(&dm(json!({"a":{"b":{"c":{"d":{"e":1}}}}}))),
            Some("bad_data_model")
        );
        assert_eq!(
            code(&dm(json!({"a":"x".repeat(8200)}))),
            Some("bad_data_model")
        );
        // 입력 21개
        let mut comps = vec![
            json!({"id":"root","component":"Column","children":(0..21).map(|i| format!("c{i}")).collect::<Vec<_>>()}),
        ];
        comps.extend((0..21).map(|i| json!({"id":format!("c{i}"),"component":"CheckBox","label":"x","value":{"path":format!("/c{i}")}})));
        assert_eq!(
            code(&v10_ui(Value::Array(comps), None)),
            Some("too_many_inputs")
        );
    }

    /// 누름 값 다시 보기(서버 누름 길).
    #[test]
    fn input_values_are_rechecked() {
        use serde_json::json;
        let tf = json!({"component":"TextField","maxLength":3});
        assert!(input_value_ok(&tf, &json!("abc")));
        assert!(!input_value_ok(&tf, &json!("abcd")));
        assert!(!input_value_ok(&tf, &json!(1)));
        let num = json!({"component":"TextField","variant":"number"});
        assert!(input_value_ok(&num, &json!("1.5")));
        assert!(!input_value_ok(&num, &json!("x")));
        assert!(!input_value_ok(&num, &json!("inf")));
        let sl = json!({"component":"Slider","min":0,"max":10,"step":0.5});
        assert!(input_value_ok(&sl, &json!(2.5)));
        assert!(!input_value_ok(&sl, &json!(2.3)));
        assert!(!input_value_ok(&sl, &json!(11)));
        assert!(!input_value_ok(&sl, &json!("5")));
        assert!(input_value_ok(
            &json!({"component":"CheckBox"}),
            &json!(true)
        ));
        assert!(!input_value_ok(
            &json!({"component":"CheckBox"}),
            &json!("true")
        ));
        let dt = json!({"component":"DateTimeInput","enableTime":true,"min":"2026-01-01T00:00"});
        assert!(input_value_ok(&dt, &json!("2026-05-01T09:30")));
        assert!(!input_value_ok(&dt, &json!("2025-05-01T09:30")));
        assert!(!input_value_ok(&dt, &json!("2026-05-01")));
    }

    /// 상한은 shared 와 같은 값이다.
    #[test]
    fn byte_cap_matches_shared() {
        let ts = include_str!("../../../../packages/shared/src/a2ui.ts");
        assert!(ts.contains("export const A2UI_UI_MAX_BYTES = 65_536;"));
        assert_eq!(UI_MAX_BYTES, 65_536);
    }

    /// 글자 수는 코드 포인트로 센다 — 한글·이모지 2,000자는 받고 2,001자는 거절한다.
    #[test]
    fn max_length_counts_code_points() {
        let ui = |text: String| {
            serde_json::json!([
                {"version":"1.0","createSurface":{"surfaceId":"s","catalogId":CATALOG_ID}},
                {"version":"1.0","updateComponents":{"surfaceId":"s","components":[{"id":"root","component":"Text","text":text}]}}
            ])
        };
        assert!(check_ui(&ui("😀".repeat(TEXT_MAX))).is_ok());
        assert_eq!(
            check_ui(&ui("가".repeat(TEXT_MAX + 1))).unwrap_err().code,
            "schema"
        );
    }
}
