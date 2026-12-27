/// 메시지 `ui`(A2UI v1.0, harkroom 카탈로그 v6 — v4 는 Text spans·Table 링크 칸, v5 는 Checklist, v6 은 표준 Row·weight, v7 은 Column 정렬·Divider·Card, v8 은 Image — url 대신 첨부 id)를 **그리기 전에** 다시 본다.
///
/// 순서는 계약(`packages/shared/src/a2ui.ts`)과 같다: 크기 → 스키마(`a2ui/catalog.schema.json`) →
/// 구조(`checkUiStructure`). 거절 코드도 같은 낱말이다 — `cases.json` 시험이 그것을 못 박는다.
/// 서버가 이미 봤어도 앱은 다시 본다: 옛 서버·중간에 바뀐 값이 렌더러를 죽이면 안 된다.
library;

import 'dart:convert';

const harkroomA2uiCatalogId =
    'https://github.com/izagood/harkroom/blob/main/packages/shared/a2ui/catalog.schema.json';
const a2uiRootId = 'root';
const a2uiMaxDepth = 8;
const a2uiUiMaxBytes = 65536;
/// 에이전트 층(security B1) — 메시지 `ui` 는 언제나 이 층이다. v2 의 6개 + v5 Checklist + v6 Row + v7 Divider·Card + v8 Image.
const harkroomA2uiComponents = [
  'Column', 'Text', 'Table', 'Stat', 'Button', 'ChoicePicker', 'Checklist', 'Row', 'Divider', 'Card', 'Image',
  // v9 — 기본 카탈로그의 나머지 표시·배치 6개.
  'List', 'Tabs', 'Modal', 'Icon', 'Video', 'AudioPlayer',
  // v10 — 입력 4개(값은 보는 사람의 렌더러 상태에만, 서버로는 Button 누름 `values` 로만).
  'CheckBox', 'TextField', 'DateTimeInput', 'Slider',
];

/// v6 Row 표준 값(A2UI v1.0 기본 카탈로그). 기본 justify=start, align=stretch.
const a2uiRowJustify = ['start', 'center', 'end', 'spaceBetween', 'spaceAround', 'spaceEvenly', 'stretch'];
const a2uiRowAlign = ['start', 'center', 'end', 'stretch'];
/// v6 표준 자식 쪽 칸 `weight` 상한(스키마 `$defs.weight`). 하한은 0 초과.
const a2uiWeightMax = 100;
/// v7 Divider `axis` 표준 값. 기본 horizontal.
const a2uiDividerAxis = ['horizontal', 'vertical'];
/// v8 Image 표준 값(A2UI v1.0 기본 카탈로그). 기본 fit=fill, variant=mediumFeature.
const a2uiImageFit = ['contain', 'cover', 'fill', 'none', 'scaleDown'];
const a2uiImageVariant = ['icon', 'avatar', 'smallFeature', 'mediumFeature', 'largeFeature', 'header'];
/// v9 List `direction` 표준 값. 기본 vertical.
const a2uiListDirection = ['vertical', 'horizontal'];
/// v9 Icon 표준 이름(A2UI v1.0 기본 카탈로그, shared `A2UI_ICON_NAMES`).
const a2uiIconNames = [
  'accountCircle', 'add', 'arrowBack', 'arrowForward', 'attachFile', 'calendarToday', 'call', 'camera', 'check',
  'close', 'delete', 'download', 'edit', 'event', 'error', 'fastForward', 'favorite', 'favoriteOff', 'folder',
  'help', 'home', 'info', 'locationOn', 'lock', 'lockOpen', 'mail', 'menu', 'moreVert', 'moreHoriz',
  'notificationsOff', 'notifications', 'pause', 'payment', 'person', 'phone', 'photo', 'play', 'print', 'refresh',
  'rewind', 'search', 'send', 'settings', 'share', 'shoppingCart', 'skipNext', 'skipPrevious', 'star', 'starHalf',
  'starOff', 'stop', 'upload', 'visibility', 'visibilityOff', 'volumeDown', 'volumeMute', 'volumeOff', 'volumeUp',
  'warning',
];
/// v9 Icon `svgPath` — path 명령·숫자·구분 글자만(URL·스크립트가 들어갈 수 없다).
final _svgPathRe = RegExp(r'^[MmLlHhVvCcSsQqTtAaZzEe0-9.,+\- ]+$');
/// v10 입력 컴포넌트. 누르는 컴포넌트가 아니다(too_many_actions 에 세지 않는다) — 그림 하나에 [a2uiMaxInputs] 개까지.
const a2uiInputComponents = ['CheckBox', 'TextField', 'DateTimeInput', 'Slider'];
const a2uiMaxInputs = 20;
/// v10 TextField `variant`. 가려 쓰는(obscured·password) 값은 없다 — 피싱.
const a2uiTextFieldVariants = ['shortText', 'longText', 'number'];
const a2uiTextFieldMaxLengthDefault = 200;
/// v10 데이터 모델 상한(직렬화 바이트·중첩·잎 글자).
const a2uiDataModelMaxBytes = 8192;
const a2uiDataModelMaxDepth = 4;
const a2uiDataModelLeafMax = 1000;
/// v10 함수 호출 중첩 상한.
const a2uiFunctionMaxDepth = 4;
/// v10 바인딩 경로 `/a/b`(`~` 이스케이프 없음, 깊이 ≤ 4).
final a2uiBindingPathRe = RegExp(r'^(/[A-Za-z0-9_-]{1,32}){1,4}$');
/// 바인딩 경로에 쓸 수 없는 마디(shared `A2UI_BINDING_PATH_RESERVED`).
const a2uiBindingPathReserved = ['__proto__', 'constructor', 'prototype'];
/// 바인딩 경로 규칙(shared `a2uiBindingPathOk`): [a2uiBindingPathRe] + 예약어 마디 거절.
bool a2uiBindingPathOk(String p) =>
    a2uiBindingPathRe.hasMatch(p) && !p.substring(1).split('/').any(a2uiBindingPathReserved.contains);
/// 그림 하나의 checks 안 regex 호출 상한(shared `A2UI_MAX_REGEX_CALLS`, too_many_regex).
const a2uiMaxRegexCalls = 20;

/// 함수 호출 트리 안 regex 호출 수(shared `a2uiCountRegexCalls`).
int a2uiCountRegexCalls(Object? call) {
  if (call is! Map || call['call'] is! String) return 0;
  var n = call['call'] == 'regex' ? 1 : 0;
  final args = call['args'];
  if (args is Map) {
    for (final v in args.values) {
      if (v is List) {
        for (final x in v) {
          n += a2uiCountRegexCalls(x);
        }
      } else {
        n += a2uiCountRegexCalls(v);
      }
    }
  }
  return n;
}
/// 데이터 모델 키 — 바인딩 경로 한 마디와 같은 꼴.
final _dataKeyRe = RegExp(r'^[A-Za-z0-9_-]{1,32}$');
final _contextKeyRe = RegExp(r'^[a-z][A-Za-z0-9_]{0,31}$');
final _currencyRe = RegExp(r'^[A-Z]{3}$');
final _dateRe = RegExp(r'^\d{4}-\d{2}-\d{2}$');
final _timeRe = RegExp(r'^\d{2}:\d{2}$');
final _dateTimeRe = RegExp(r'^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$');
const a2uiCheckFunctions = ['required', 'regex', 'length', 'numeric', 'email', 'and', 'or', 'not'];
const a2uiDisplayFunctions = ['formatString', 'formatNumber', 'formatCurrency', 'formatDate', 'pluralize'];
const a2uiDateFormats = ['short', 'medium', 'long', 'time', 'datetime'];
final _attachmentIdRe = RegExp(r'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$');

/// 자식 id — `children`(Column·Row·List) 다음에 `child`(Card, v7), `tabs[].child`(Tabs, v9), `trigger`·`content`
/// (Modal, v9). shared `a2uiChildIds` 와 같은 순서. 구조 검사·렌더러가 같이 쓴다.
List<String> a2uiChildIds(Map? c) {
  final out = <String>[...((c?['children'] as List?) ?? const []).whereType<String>()];
  final child = c?['child'];
  if (child is String) out.add(child);
  final tabs = c?['tabs'];
  if (tabs is List) {
    for (final t in tabs) {
      if (t is Map && t['child'] is String) out.add(t['child'] as String);
    }
  }
  for (final k in const ['trigger', 'content']) {
    final v = c?[k];
    if (v is String) out.add(v);
  }
  return out;
}

/// 카탈로그 v3 이 모양을 아는 컴포넌트 전부(서버 전용 5개 포함, R5 카드 통합 B). 층 검사가 「카탈로그에는 있지만
/// 이 층에는 없는」 이름을 `unsupported` 로 거절하는 데 쓴다 — 카탈로그 밖 이름은 스키마 거절(`schema`)이다.
const harkroomA2uiCatalogComponents = [
  'Column', 'Text', 'Table', 'Stat', 'Button', 'ChoicePicker',
  'TextField', 'BundleRow', 'ScopeList', 'GrantButton', 'AccountSelect',
  'Checklist', 'Row', 'Divider', 'Card', 'Image',
  'List', 'Tabs', 'Modal', 'Icon', 'Video', 'AudioPlayer',
  'CheckBox', 'DateTimeInput', 'Slider',
];

/// 누름 길 표(security B5①) — `packages/shared/a2ui/press-routes.json` 의 `routes` 와 같다(시험이 대조한다).
/// (출처 도장, 컴포넌트) 쌍으로만 찾는다. ChoicePicker 는 agent 에서 ui_action, server_choice 에서 ask_answer 다.
const a2uiPressRoutes = <(String, String, String)>[
  ('agent', 'Button', 'ui_action'),
  ('agent', 'ChoicePicker', 'ui_action'),
  ('server_choice', 'ChoicePicker', 'ask_answer'),
  ('server_choice', 'TextField', 'ask_answer'),
  ('server_choice', 'Button', 'plan_start'),
  ('server_choice', 'BundleRow', 'open_bundle_source'),
  ('server_grant', 'GrantButton', 'grant_decision'),
];

/// GrantButton `grant` → 지금의 사람 세션 라우트 이름. 레코드 id·head 는 같은 글의 meta 에서 읽는다(B2).
const a2uiGrantRoutes = <(String, String)>[
  ('approve', 'grant_approve'),
  ('decline', 'grant_decline'),
  ('reapprove', 'grant_reapprove'),
  ('grant_7d', 'merge_denial_grant'),
  ('approve_once', 'permission_approve_once'),
  ('approve_turn', 'grant_approve_turn'),
];

/// 누름 길 찾기. 표에 없는 쌍은 null — 부르는 쪽은 아무것도 하지 않는다(대체 길 없음).
String? a2uiPressRoute(String origin, String component) {
  for (final (o, c, r) in a2uiPressRoutes) {
    if (o == origin && c == component) return r;
  }
  return null;
}

/// 층 허용 목록(`catalog.schema.json` 의 `x-harkroom-tiers`, security B1). 목록이지 금지표가 아니다.
const a2uiTiers = <String, List<String>>{
  'agent': harkroomA2uiComponents,
  'server_choice': ['Column', 'Text', 'Table', 'Stat', 'Button', 'ChoicePicker', 'TextField', 'BundleRow'],
  'server_grant': ['Column', 'Text', 'Table', 'Stat', 'ScopeList', 'GrantButton', 'AccountSelect'],
};

/// 층 검사(B1) — 크기 다음, 스키마 앞. 카탈로그에 있지만 이 층에 없는 이름은 `unsupported`.
/// 모르는 층 이름은 아무것도 허락하지 않는다(닫힌 표).
UiCheck checkUiTier(Object? ui, String tier) {
  final allowed = a2uiTiers[tier] ?? const <String>[];
  if (ui is! List || ui.length < 2) return const UiCheck.ok();
  final update = ui[1];
  final uc = update is Map ? update['updateComponents'] : null;
  final comps = uc is Map ? uc['components'] : null;
  if (comps is! List) return const UiCheck.ok();
  for (final c in comps) {
    if (c is! Map) continue;
    final name = c['component'];
    if (name is! String || !harkroomA2uiCatalogComponents.contains(name) || allowed.contains(name)) continue;
    final id = c['id'];
    return UiCheck.fail('unsupported', id is String ? id : null);
  }
  return const UiCheck.ok();
}

/// 메시지 `ui` 는 언제나 에이전트 층이다.
UiCheck checkUiAgentTier(Object? ui) => checkUiTier(ui, 'agent');

/// 누르는 컴포넌트(카탈로그 v2·v3). 개수 상한·라벨 글자 검사가 센다(shared `HARKROOM_A2UI_ACTION_COMPONENTS`).
const harkroomA2uiActionComponents = ['Button', 'ChoicePicker', 'TextField', 'GrantButton'];

/// GrantButton `grant` 낱말(카탈로그 `grantKind`). 이 밖의 값은 스키마 거절이다.
const a2uiGrantKinds = ['approve', 'decline', 'reapprove', 'grant_7d', 'approve_once', 'approve_turn'];
const a2uiScopeFields = ['repo', 'pr', 'head', 'rule', 'account', 'channel', 'expires'];
const a2uiMaxActions = 10;

/// 라벨에 못 넣는 글자(제어·서식·bidi·줄 구분자). shared `A2UI_LABEL_FORBIDDEN` 과 같은 표다.
const a2uiLabelForbidden = <List<int>>[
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

bool _forbiddenLabel(String s) => s.runes.any((cp) => a2uiLabelForbidden.any((r) => cp >= r[0] && cp <= r[1]));

/// 링크 목적지(카탈로그 v4, shared `parseA2uiHref` 와 같은 규칙). 허용 스킴은 `https://`·`harkroom://` 둘뿐이다.
/// - `https://<host>[:port][/?#…]` — 시스템 브라우저로 연다. 렌더러는 링크 옆에 목적지 host 를 늘 보인다.
///   userinfo(`@`)·빈 host·host 밖 글자는 거절(`https://good.example.com@evil.example.net` 꼴).
/// - `harkroom://message/<uuid>` · `harkroom://plan/<스레드 uuid>[/<단계 id>]` — 앱 안에서 연다.
/// 렌더러도 그리기 전에 다시 부른다 — null 이면 링크 없이 글자만 그린다.
sealed class A2uiHref {
  const A2uiHref(this.href);
  final String href;
}

class A2uiHttpsHref extends A2uiHref {
  const A2uiHttpsHref(super.href, this.host);
  final String host;
}

class A2uiMessageHref extends A2uiHref {
  const A2uiMessageHref(super.href, this.messageId);
  final String messageId;
}

class A2uiPlanHref extends A2uiHref {
  const A2uiPlanHref(super.href, this.threadRootId, this.stepId);
  final String threadRootId;
  final String? stepId;
}

const a2uiHrefMax = 2000;
const _uuidRe = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}';
final _hkMessageRe = RegExp('^harkroom://message/($_uuidRe)\$');
final _hkPlanRe = RegExp('^harkroom://plan/($_uuidRe)(?:/(s[1-9][0-9]{0,3}))?\$');
final _httpsRe = RegExp(
  r'^https://([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*)(?::[0-9]{1,5})?(?:[/?#][!-~]*)?$',
  caseSensitive: false,
);
final _printableAsciiRe = RegExp(r'^[!-~]+$');

A2uiHref? parseA2uiHref(Object? href) {
  if (href is! String || href.length > a2uiHrefMax || !_printableAsciiRe.hasMatch(href)) return null;
  final m = _hkMessageRe.firstMatch(href);
  if (m != null) return A2uiMessageHref(href, m.group(1)!);
  final p = _hkPlanRe.firstMatch(href);
  if (p != null) return A2uiPlanHref(href, p.group(1)!, p.group(2));
  final h = _httpsRe.firstMatch(href);
  if (h != null) return A2uiHttpsHref(href, h.group(1)!.toLowerCase());
  return null;
}

/// 컴포넌트 하나에 든 링크 `(text, href)` 전부(Text 의 spans·Table 칸).
List<({String text, String href})> a2uiLinksOf(Map c) {
  final out = <({String text, String href})>[];
  if (c['component'] == 'Text') {
    for (final sp in (c['spans'] as List?) ?? const []) {
      if (sp is Map && sp['href'] is String) out.add((text: sp['text'] as String, href: sp['href'] as String));
    }
  } else if (c['component'] == 'Table') {
    for (final row in (c['rows'] as List?) ?? const []) {
      for (final cell in row as List) {
        if (cell is Map) out.add((text: cell['text'] as String, href: cell['href'] as String));
      }
    }
  }
  return out;
}

class UiCheck {
  const UiCheck.ok()
      : ok = true,
        code = null,
        id = null;
  const UiCheck.fail(this.code, [this.id]) : ok = false;
  final bool ok;
  final String? code;
  final String? id;
}

/// 간격 없는 JSON 의 UTF-8 길이(JS `JSON.stringify`·`serde_json::to_vec` 과 같다).
UiCheck checkUiSize(Object? ui) {
  final bytes = utf8.encode(jsonEncode(ui)).length;
  return bytes > a2uiUiMaxBytes ? const UiCheck.fail('too_large') : const UiCheck.ok();
}

final _idRe = RegExp(r'^[A-Za-z0-9_-]{1,64}$');

bool _isId(Object? v) => v is String && _idRe.hasMatch(v);
bool _str(Object? v, {int min = 0, required int max}) =>
    v is String && _len(v) >= min && _len(v) <= max;

/// JSON Schema 의 maxLength 는 코드 포인트 수다(UTF-16 단위가 아니다) — Rust `chars().count()`·ajv 와 같다.
/// 아스트랄 평면 글자(이모지 등) 하나는 UTF-16 두 단위지만 한 글자로 센다.
int a2uiCharCount(String s) => s.runes.length;
int _len(String s) => a2uiCharCount(s);

bool _keysOnly(Map m, Set<String> allowed) => m.keys.every(allowed.contains);

bool _version(Object? v) => v == '1.0';

final _valueRe = RegExp(r'^[a-z0-9_-]{1,32}$');
bool _actionLabel(Object? v) => _str(v, min: 1, max: 40);
/// ChoicePicker 선택지 라벨(`choiceOptionLabel`) — message.ask 입구 상한과 같은 200. 에이전트 층은 40(아래 [_agentOptionLabelsOk]).
bool _choiceOptionLabel(Object? v) => _str(v, min: 1, max: 200);

/// 에이전트 층 ChoicePicker 선택지 라벨 ≤ 40 코드포인트(shared `checkUiStructure` 머리와 같은 규칙, 거절 코드 schema).
bool _agentOptionLabelsOk(Object? ui) {
  final comps = ((ui! as List)[1] as Map)['updateComponents']['components'] as List;
  for (final c in comps.whereType<Map>()) {
    if (c['component'] != 'ChoicePicker') continue;
    for (final o in (c['options'] as List? ?? const []).whereType<Map>()) {
      final l = o['label'];
      if (l is String && l.runes.length > 40) return false;
    }
  }
  return true;
}
bool _actionValue(Object? v) => v is String && _valueRe.hasMatch(v);
bool _clickers(Map c) => !c.containsKey('allowedClickers') || const ['thread_viewers', 'requester'].contains(c['allowedClickers']);

/// `$defs.href` — 스킴(`https://`·`harkroom://`)과 출력 가능한 ASCII 만. 모양은 [parseA2uiHref](구조 단계, `bad_link`).
final _hrefSchemaRe = RegExp(r'^(?:https|harkroom)://[!-~]+$');
bool _hrefSchema(Object? v) => v is String && _len(v) >= 12 && _len(v) <= a2uiHrefMax && _hrefSchemaRe.hasMatch(v);

/// `$defs.link` — 표 칸 `{text, href}`.
bool _linkCell(Map m) =>
    _keysOnly(m, {'text', 'href'}) && m.containsKey('href') && _str(m['text'], min: 1, max: 500) && _hrefSchema(m['href']);

/// `$defs.span` — Text 의 `spans` 한 조각.
bool _span(Object? v) =>
    v is Map &&
    _keysOnly(v, {'text', 'href'}) &&
    _str(v['text'], min: 1, max: 2000) &&
    (!v.containsKey('href') || _hrefSchema(v['href']));

/// v11 — createSurface `width`·`height` 범위(스키마와 같다, 시험이 대조).
const int a2uiSurfaceWidthMin = 160;
const int a2uiSurfaceWidthMax = 1600;
const int a2uiSurfaceHeightMin = 120;
const int a2uiSurfaceHeightMax = 720;

bool _intIn(Object? v, int min, int max) {
  if (v is int) return v >= min && v <= max;
  if (v is double) return v.isFinite && v == v.truncateToDouble() && v >= min && v <= max;
  return false;
}

/// 폰에서 그림 높이 상한 = 화면 높이 × 이 비율(글 안 HTML 뷰어와 같은 값).
const double a2uiSurfacePhoneScreenFraction = 0.6;

/// v11 그림 상자 힌트 — 검증을 통과한 `ui` 의 createSurface `width`·`height`. 없으면 null.
({int? width, int? height}) a2uiSurfaceHint(Object? ui) {
  int? read(Object? v) => v is num && v.isFinite ? v.toInt() : null;
  if (ui is! List || ui.isEmpty) return (width: null, height: null);
  final create = ui[0];
  final cs = create is Map ? create['createSurface'] : null;
  if (cs is! Map) return (width: null, height: null);
  return (width: read(cs['width']), height: read(cs['height']));
}

/// 그림 상자 — 렌더러 규칙(cases.json `surfaceSize`). 폭은 글 칸([column])을 넘지 않고, 없으면 칸 폭이다.
/// 높이는 없으면 null(내용 높이), 있으면 고정 상자 — 폰이라 화면 높이의 60%(120 아래로는 안 줄임)로 묶는다.
({double width, double? height}) a2uiSurfaceBox(({int? width, int? height}) hint, double column, double screen) {
  final w = hint.width;
  final width = w == null ? column : (w.toDouble() < column ? w.toDouble() : column);
  final h = hint.height;
  if (h == null) return (width: width, height: null);
  final cap = screen * a2uiSurfacePhoneScreenFraction;
  final capped = cap < a2uiSurfaceHeightMin ? a2uiSurfaceHeightMin.toDouble() : cap;
  return (width: width, height: h.toDouble() < capped ? h.toDouble() : capped);
}

/// 스키마 단계. 통과하면 true.
bool checkUiSchema(Object? ui) {
  // v10: 셋째 메시지 `updateDataModel` 은 선택(prefixItems 2~3).
  if (ui is! List || ui.length < 2 || ui.length > 3) return false;
  final create = ui[0];
  final update = ui[1];
  if (create is! Map || !_keysOnly(create, {'version', 'createSurface'})) return false;
  if (!_version(create['version'])) return false;
  final cs = create['createSurface'];
  if (cs is! Map || !_keysOnly(cs, {'surfaceId', 'catalogId', 'width', 'height'})) return false;
  if (!_isId(cs['surfaceId']) || cs['catalogId'] != harkroomA2uiCatalogId) return false;
  // v11 — 그림 상자 크기(선택). JSON Schema `integer` 처럼 240.0 도 정수로 받는다.
  if (cs.containsKey('width') && !_intIn(cs['width'], a2uiSurfaceWidthMin, a2uiSurfaceWidthMax)) return false;
  if (cs.containsKey('height') && !_intIn(cs['height'], a2uiSurfaceHeightMin, a2uiSurfaceHeightMax)) return false;

  if (update is! Map || !_keysOnly(update, {'version', 'updateComponents'})) return false;
  if (!_version(update['version'])) return false;
  final uc = update['updateComponents'];
  if (uc is! Map || !_keysOnly(uc, {'surfaceId', 'components'})) return false;
  if (!_isId(uc['surfaceId'])) return false;
  final comps = uc['components'];
  if (comps is! List || comps.isEmpty || comps.length > 100) return false;
  if (!comps.every(_component)) return false;
  if (ui.length == 3) {
    final dm = ui[2];
    if (dm is! Map || !_keysOnly(dm, {'version', 'updateDataModel'}) || !_version(dm['version'])) return false;
    final u = dm['updateDataModel'];
    if (u is! Map || !_keysOnly(u, {'surfaceId', 'path', 'value'})) return false;
    // path 는 "/" 만, value 는 객체. 크기·중첩·잎·키는 구조 단계(bad_data_model).
    if (!_isId(u['surfaceId']) || u['path'] != '/' || u['value'] is! Map) return false;
  }
  return true;
}

/// v10 입력 라벨(1~100자). 금지 글자는 구조 단계 `label_chars`.
bool _inputLabel(Object? v) => _str(v, min: 1, max: 100);

/// v10 입력 `value` — 있으면 객체(리터럴 거절). 경로 규칙·에이전트 층 필수는 구조 단계(bad_binding).
bool _valueShape(Map c) => !c.containsKey('value') || c['value'] is Map;

bool _sliderNum(Object? v) => v is num && v.isFinite && v.abs() <= 1e9;

/// v10 `checks` 모양: 0~5개, `{condition, message}`. 함수·글자 규칙은 구조 단계.
bool _checksShape(Map c) {
  if (!c.containsKey('checks')) return true;
  final ch = c['checks'];
  if (ch is! List || ch.length > 5) return false;
  return ch.every(
    (x) => x is Map && _keysOnly(x, {'condition', 'message'}) && x.containsKey('condition') && _str(x['message'], min: 1, max: 200),
  );
}

bool _weight(Object? v) => v is num && v.isFinite && v > 0 && v <= a2uiWeightMax;

bool _component(Object? c) {
  if (c is! Map) return false;
  if (!_isId(c['id'])) return false;
  // v6 표준 자식 쪽 칸 `weight` — 에이전트 층 컴포넌트만 받는다. 보고 나면 떼고 각 모양을 본다.
  if (c.containsKey('weight')) {
    if (!harkroomA2uiComponents.contains(c['component']) || !_weight(c['weight'])) return false;
    return _componentShape(Map.of(c)..remove('weight'));
  }
  return _componentShape(c);
}

bool _componentShape(Map c) {
  switch (c['component']) {
    case 'Row':
      if (!_keysOnly(c, {'id', 'component', 'children', 'justify', 'align'})) return false;
      final rch = c['children'];
      if (rch is! List || rch.length > 50 || !rch.every(_isId)) return false;
      if (c.containsKey('justify') && !a2uiRowJustify.contains(c['justify'])) return false;
      if (c.containsKey('align') && !a2uiRowAlign.contains(c['align'])) return false;
      return true;
    case 'Column':
      if (!_keysOnly(c, {'id', 'component', 'children', 'justify', 'align'})) return false;
      final ch = c['children'];
      if (ch is! List || ch.isEmpty || ch.length > 50 || !ch.every(_isId)) return false;
      if (c.containsKey('justify') && !a2uiRowJustify.contains(c['justify'])) return false;
      if (c.containsKey('align') && !a2uiRowAlign.contains(c['align'])) return false;
      return true;
    case 'Divider':
      if (!_keysOnly(c, {'id', 'component', 'axis'})) return false;
      return !c.containsKey('axis') || a2uiDividerAxis.contains(c['axis']);
    case 'Image':
      // v8: url 대신 첨부 id(소문자 uuid)만 — 외부 URL·data: 가 들어갈 칸이 없다. 대체 글 필수.
      if (!_keysOnly(c, {'id', 'component', 'attachmentId', 'description', 'fit', 'variant'})) return false;
      final aid = c['attachmentId'];
      if (aid is! String || !_attachmentIdRe.hasMatch(aid)) return false;
      if (!_str(c['description'], min: 1, max: 200)) return false;
      if (c.containsKey('fit') && !a2uiImageFit.contains(c['fit'])) return false;
      if (c.containsKey('variant') && !a2uiImageVariant.contains(c['variant'])) return false;
      return true;
    case 'List':
      // v9: 표준 칸만, 템플릿(데이터 모델) 없음.
      if (!_keysOnly(c, {'id', 'component', 'children', 'direction', 'align'})) return false;
      final lch = c['children'];
      if (lch is! List || lch.isEmpty || lch.length > 50 || !lch.every(_isId)) return false;
      if (c.containsKey('direction') && !a2uiListDirection.contains(c['direction'])) return false;
      if (c.containsKey('align') && !a2uiRowAlign.contains(c['align'])) return false;
      return true;
    case 'Tabs':
      // v9: 탭 1~10개, 글자 제목(버튼 라벨 길이) + 자식 하나.
      if (!_keysOnly(c, {'id', 'component', 'tabs'})) return false;
      final tabs = c['tabs'];
      if (tabs is! List || tabs.isEmpty || tabs.length > 10) return false;
      return tabs.every(
        (t) => t is Map && _keysOnly(t, {'title', 'child'}) && _str(t['title'], min: 1, max: 40) && _isId(t['child']),
      );
    case 'Modal':
      // v9: 여는 것·안 내용 id 둘. 열고 닫기는 로컬.
      if (!_keysOnly(c, {'id', 'component', 'trigger', 'content'})) return false;
      return _isId(c['trigger']) && _isId(c['content']);
    case 'Icon':
      // v9: 표준 이름 또는 {svgPath}(path 글자만).
      if (!_keysOnly(c, {'id', 'component', 'name'})) return false;
      final n = c['name'];
      if (n is String) return a2uiIconNames.contains(n);
      if (n is Map && _keysOnly(n, {'svgPath'})) {
        final d = n['svgPath'];
        return d is String && d.isNotEmpty && d.length <= 4000 && _svgPathRe.hasMatch(d);
      }
      return false;
    case 'Video':
      // v9: url·posterUrl 대신 첨부 id. 대체 글은 선택.
      if (!_keysOnly(c, {'id', 'component', 'attachmentId', 'posterAttachmentId', 'description'})) return false;
      final vid = c['attachmentId'];
      if (vid is! String || !_attachmentIdRe.hasMatch(vid)) return false;
      if (c.containsKey('posterAttachmentId')) {
        final p = c['posterAttachmentId'];
        if (p is! String || !_attachmentIdRe.hasMatch(p)) return false;
      }
      return !c.containsKey('description') || _str(c['description'], min: 1, max: 200);
    case 'AudioPlayer':
      // v9: url 대신 첨부 id. 표준 description 은 선택.
      if (!_keysOnly(c, {'id', 'component', 'attachmentId', 'description'})) return false;
      final aud = c['attachmentId'];
      if (aud is! String || !_attachmentIdRe.hasMatch(aud)) return false;
      return !c.containsKey('description') || _str(c['description'], min: 1, max: 200);
    case 'Card':
      // 자식 하나뿐, 머리·제목 칸 없음(권한 카드 흉내 금지).
      if (!_keysOnly(c, {'id', 'component', 'child'})) return false;
      return _isId(c['child']);
    case 'Text':
      if (!_keysOnly(c, {'id', 'component', 'text', 'spans', 'variant'})) return false;
      // v4: text 또는 spans 중 하나만(oneOf).
      final hasText = c.containsKey('text');
      final hasSpans = c.containsKey('spans');
      if (hasText == hasSpans) return false;
      // v10: text 는 글자·{path}·표시 함수 호출. 바인딩·함수 모양은 구조 단계(bad_binding·bad_function).
      if (hasText && c['text'] is! Map && !_str(c['text'], min: 1, max: 2000)) return false;
      if (hasSpans) {
        final sp = c['spans'];
        if (sp is! List || sp.isEmpty || sp.length > 50 || !sp.every(_span)) return false;
      }
      return !c.containsKey('variant') || const ['heading', 'body', 'caption'].contains(c['variant']);
    case 'Table':
      if (!_keysOnly(c, {'id', 'component', 'caption', 'columns', 'rows'})) return false;
      if (c.containsKey('caption') && !_str(c['caption'], max: 200)) return false;
      final cols = c['columns'];
      if (cols is! List || cols.isEmpty || cols.length > 12) return false;
      if (!cols.every((x) => _str(x, max: 200))) return false;
      final rows = c['rows'];
      if (rows is! List || rows.length > 200) return false;
      for (final r in rows) {
        if (r is! List || r.length > 12) return false;
        for (final cell in r) {
          if (cell is num) continue;
          if (cell is Map) {
            if (!_linkCell(cell)) return false;
            continue;
          }
          if (!_str(cell, max: 500)) return false;
        }
      }
      return true;
    case 'Stat':
      if (!_keysOnly(c, {'id', 'component', 'label', 'value', 'unit', 'delta', 'trend'})) return false;
      if (!_str(c['label'], max: 200) || !_str(c['value'], min: 1, max: 40)) return false;
      if (c.containsKey('unit') && !_str(c['unit'], max: 20)) return false;
      if (c.containsKey('delta') && !_str(c['delta'], max: 40)) return false;
      return !c.containsKey('trend') || const ['up', 'down', 'flat'].contains(c['trend']);
    case 'Button':
      if (!_keysOnly(c, {'id', 'component', 'label', 'value', 'allowedClickers', 'context', 'action', 'checks'})) {
        return false;
      }
      if (!_actionLabel(c['label']) || !_clickers(c) || !_checksShape(c)) return false;
      // v10: 링크 버튼(`action.functionCall`)은 value·context 가 없다. 그 밖에는 value 필수.
      if (c.containsKey('action')) {
        final a = c['action'];
        return a is Map && _keysOnly(a, {'functionCall'}) && a['functionCall'] is Map &&
            !c.containsKey('value') && !c.containsKey('context');
      }
      if (!_actionValue(c['value'])) return false;
      if (c.containsKey('context')) {
        final ctx = c['context'];
        if (ctx is! Map || ctx.isEmpty || ctx.length > 10) return false;
        if (!ctx.keys.every((k) => k is String && _contextKeyRe.hasMatch(k))) return false;
      }
      return true;
    case 'ChoicePicker':
      if (!_keysOnly(c, {'id', 'component', 'label', 'options', 'allowedClickers'})) return false;
      if (c.containsKey('label') && !_actionLabel(c['label'])) return false;
      final opts = c['options'];
      if (opts is! List || opts.length < 2 || opts.length > 8) return false;
      for (final o in opts) {
        if (o is! Map || !_keysOnly(o, {'label', 'value'})) return false;
        if (!_choiceOptionLabel(o['label']) || !_actionValue(o['value'])) return false;
      }
      return _clickers(c);
    case 'TextField':
      // v3 서버 층(label·placeholder) + v10 에이전트 입력(value·variant·maxLength·checks). 가려 쓰는 variant 없음(피싱).
      if (!_keysOnly(c, {'id', 'component', 'label', 'placeholder', 'value', 'variant', 'maxLength', 'checks'})) {
        return false;
      }
      if (!_inputLabel(c['label']) || !_valueShape(c) || !_checksShape(c)) return false;
      if (c.containsKey('variant') && !a2uiTextFieldVariants.contains(c['variant'])) return false;
      if (c.containsKey('maxLength')) {
        final m = c['maxLength'];
        if (m is! int || m < 1 || m > 1000) return false;
      }
      return !c.containsKey('placeholder') || _str(c['placeholder'], max: 80);
    case 'CheckBox':
      if (!_keysOnly(c, {'id', 'component', 'label', 'value', 'checks'})) return false;
      return _inputLabel(c['label']) && _valueShape(c) && _checksShape(c);
    case 'DateTimeInput':
      if (!_keysOnly(c, {'id', 'component', 'label', 'value', 'checks', 'enableDate', 'enableTime', 'min', 'max'})) {
        return false;
      }
      if (!_inputLabel(c['label']) || !_valueShape(c) || !_checksShape(c)) return false;
      for (final k in const ['enableDate', 'enableTime']) {
        if (c.containsKey(k) && c[k] is! bool) return false;
      }
      for (final k in const ['min', 'max']) {
        if (c.containsKey(k) && c[k] is! String) return false;
      }
      return true;
    case 'Slider':
      if (!_keysOnly(c, {'id', 'component', 'label', 'value', 'checks', 'min', 'max', 'step'})) return false;
      if (!_inputLabel(c['label']) || !_valueShape(c) || !_checksShape(c)) return false;
      // |x| ≤ 1e9 유한 수, step > 0 은 스키마. min < max·칸 수는 구조(bad_input).
      if (!_sliderNum(c['min']) || !_sliderNum(c['max'])) return false;
      if (!c.containsKey('step')) return true;
      final step = c['step'];
      return _sliderNum(step) && (step as num) > 0;
    case 'BundleRow':
      if (!_keysOnly(c, {'id', 'component', 'item'})) return false;
      final item = c['item'];
      return item is int && item >= 0 && item <= 49;
    case 'ScopeList':
      if (!_keysOnly(c, {'id', 'component', 'rows'})) return false;
      final rows = c['rows'];
      if (rows is! List || rows.isEmpty || rows.length > 12) return false;
      for (final r in rows) {
        if (r is! Map || !_keysOnly(r, {'field', 'value'})) return false;
        if (!a2uiScopeFields.contains(r['field']) || !_str(r['value'], max: 200)) return false;
      }
      return true;
    case 'GrantButton':
      if (!_keysOnly(c, {'id', 'component', 'grant'})) return false;
      return a2uiGrantKinds.contains(c['grant']);
    case 'AccountSelect':
      return _keysOnly(c, {'id', 'component'});
    case 'Checklist':
      // v5. 항목 1~20, 항목 id 는 actionValue 와 같은 낱말 꼴, label 1~200자.
      if (!_keysOnly(c, {'id', 'component', 'title', 'items', 'allowedClickers', 'notify'})) return false;
      if (c.containsKey('title') && !_str(c['title'], max: 200)) return false;
      final items = c['items'];
      if (items is! List || items.isEmpty || items.length > 20) return false;
      for (final i in items) {
        if (i is! Map || !_keysOnly(i, {'id', 'label'})) return false;
        if (!_actionValue(i['id']) || !_str(i['label'], min: 1, max: 200)) return false;
      }
      if (c.containsKey('notify') && !const ['none', 'all_done'].contains(c['notify'])) return false;
      return _clickers(c);
    default:
      return false;
  }
}

/// 스키마를 **통과한** 값의 구조 규칙. `a2ui.ts` 의 `checkUiStructure` 와 같은 순서로 첫 위반에서 멈춘다.
///
/// [requireInputBinding] — 에이전트 층: 입력은 모두 value `{path}` 가 있어야 한다(서버 층 답 상자 TextField 는 없다).
UiCheck checkUiStructure(List ui, {bool requireInputBinding = false}) {
  final create = (ui[0] as Map)['createSurface'] as Map;
  final update = (ui[1] as Map)['updateComponents'] as Map;
  if (create['surfaceId'] != update['surfaceId']) return const UiCheck.fail('surface_mismatch');

  final components = (update['components'] as List).cast<Map>();
  final byId = <String, Map>{};
  for (final c in components) {
    final id = c['id'] as String;
    if (byId.containsKey(id)) return UiCheck.fail('duplicate_id', id);
    byId[id] = c;
  }
  if (!byId.containsKey(a2uiRootId)) return const UiCheck.fail('no_root');

  List<String> childrenOf(Map? c) => a2uiChildIds(c);

  final parentOf = <String, String>{};
  for (final c in components) {
    for (final child in childrenOf(c)) {
      if (!byId.containsKey(child)) return UiCheck.fail('unknown_child', child);
      if (child == a2uiRootId) return UiCheck.fail('root_is_child', c['id'] as String);
      if (parentOf.containsKey(child)) return UiCheck.fail('shared_child', child);
      parentOf[child] = c['id'] as String;
    }
  }

  final depthOf = <String, int>{a2uiRootId: 1};
  final queue = <String>[a2uiRootId];
  while (queue.isNotEmpty) {
    final id = queue.removeAt(0);
    final depth = depthOf[id]!;
    if (depth > a2uiMaxDepth) return UiCheck.fail('too_deep', id);
    for (final child in childrenOf(byId[id])) {
      depthOf[child] = depth + 1;
      queue.add(child);
    }
  }
  for (final c in components) {
    if (!depthOf.containsKey(c['id'])) return UiCheck.fail('unreachable', c['id'] as String);
  }

  for (final c in components) {
    if (c['component'] != 'Table') continue;
    final width = (c['columns'] as List?)?.length ?? 0;
    if (((c['rows'] as List?) ?? const []).any((row) => (row as List).length != width)) {
      return UiCheck.fail('table_row_width', c['id'] as String);
    }
  }

  // v2 누르는 컴포넌트. 개수 → 라벨 글자 → 선택지 값 중복(shared 와 같은 순서).
  // v10 에이전트 TextField(value 바인딩이 있는 것)는 입력이지 누르는 컴포넌트가 아니다.
  final actions = components
      .where((c) => harkroomA2uiActionComponents.contains(c['component']) && !(c['component'] == 'TextField' && c.containsKey('value')))
      .toList();
  if (actions.length > a2uiMaxActions) return const UiCheck.fail('too_many_actions');
  List<Map> optionsOf(Map c) => ((c['options'] as List?) ?? const []).cast<Map>();
  for (final c in actions) {
    final labels = [if (c['label'] is String) c['label'] as String, for (final o in optionsOf(c)) o['label'] as String];
    if (labels.any(_forbiddenLabel)) return UiCheck.fail('label_chars', c['id'] as String);
  }
  for (final c in actions) {
    final values = [for (final o in optionsOf(c)) o['value']];
    if (values.toSet().length != values.length) return UiCheck.fail('duplicate_option', c['id'] as String);
  }
  // v4 링크. 목적지 모양 → 보이는 글자(라벨 금지 글자) 순서.
  for (final c in components) {
    for (final l in a2uiLinksOf(c)) {
      if (parseA2uiHref(l.href) == null) return UiCheck.fail('bad_link', c['id'] as String);
      if (_forbiddenLabel(l.text)) return UiCheck.fail('label_chars', c['id'] as String);
    }
    // spans 는 한 문단으로 그린다 — 링크 아닌 조각의 bidi 글자가 뒤 링크·host 표시를 뒤집지 못하게 모든 조각에 건다.
    if (c['component'] == 'Text' &&
        ((c['spans'] as List?) ?? const []).any((sp) => sp is Map && sp['text'] is String && _forbiddenLabel(sp['text'] as String))) {
      return UiCheck.fail('label_chars', c['id'] as String);
    }
  }
  // v5 Checklist. 제목·항목 라벨 글자 → 항목 id 중복(shared 와 같은 순서). 누르는 컴포넌트 개수에 세지 않는다.
  final checklists = components.where((c) => c['component'] == 'Checklist').toList();
  List<Map> itemsOf(Map c) => ((c['items'] as List?) ?? const []).cast<Map>();
  for (final c in checklists) {
    final labels = [if (c['title'] is String) c['title'] as String, for (final i in itemsOf(c)) i['label'] as String];
    if (labels.any(_forbiddenLabel)) return UiCheck.fail('label_chars', c['id'] as String);
  }
  for (final c in checklists) {
    final ids = [for (final i in itemsOf(c)) i['id']];
    if (ids.toSet().length != ids.length) return UiCheck.fail('duplicate_option', c['id'] as String);
  }
  // v9 Tabs 제목은 라벨과 같은 금지 글자 표.
  for (final c in components) {
    final tabs = c['tabs'];
    if (c['component'] == 'Tabs' &&
        tabs is List &&
        tabs.any((t) => t is Map && t['title'] is String && _forbiddenLabel(t['title'] as String))) {
      return UiCheck.fail('label_chars', c['id'] as String);
    }
  }
  // v8 Image·v9 Video·AudioPlayer. 대체 글은 라벨과 같은 금지 글자 표. 첨부 참조는 서버가 저장 때 본다.
  for (final c in components) {
    final described = c['component'] == 'Image' || c['component'] == 'Video' || c['component'] == 'AudioPlayer';
    if (described && c['description'] is String && _forbiddenLabel(c['description'] as String)) {
      return UiCheck.fail('label_chars', c['id'] as String);
    }
  }
  return _checkV10(ui, components, requireInputBinding);
}

/// v10 구조 규칙: 입력 → 바인딩 → 함수 → Button context → 데이터 모델.
UiCheck _checkV10(List ui, List<Map> components, bool requireInputBinding) {
  final inputs = components.where((c) => a2uiInputComponents.contains(c['component'])).toList();
  if (inputs.length > a2uiMaxInputs) return const UiCheck.fail('too_many_inputs');
  final boundPaths = <String>{};
  for (final c in inputs) {
    final id = c['id'] as String;
    final label = c['label'];
    if (label is String && _forbiddenLabel(label)) return UiCheck.fail('label_chars', id);
    // 에이전트 층은 value {path} 필수. 서버 층 TextField(답 상자)는 값 칸이 없다.
    if (c.containsKey('value') || requireInputBinding) {
      final v = c['value'];
      if (!_binding(v)) return UiCheck.fail('bad_binding', id);
      boundPaths.add((v as Map)['path'] as String);
    }
    final bad = _inputRules(c);
    if (bad != null) return UiCheck.fail(bad, id);
    final f = _checksRules(c);
    if (f != null) return UiCheck.fail(f, id);
  }
  for (final c in components) {
    final id = c['id'] as String;
    if (c['component'] == 'Text' && c['text'] is Map) {
      final t = c['text'] as Map;
      if (t.containsKey('call')) {
        final e = _call(t, a2uiDisplayFunctions, 1);
        if (e != null) return UiCheck.fail(e, id);
      } else if (!_binding(t)) {
        return UiCheck.fail('bad_binding', id);
      }
    }
    if (c['component'] == 'Button') {
      final f = _checksRules(c);
      if (f != null) return UiCheck.fail(f, id);
      final a = c['action'];
      if (a is Map) {
        final e = _call(a['functionCall'], const ['openUrl'], 1);
        if (e != null) return UiCheck.fail(e, id);
      }
      final ctx = c['context'];
      if (ctx is Map) {
        for (final v in ctx.values) {
          if (!_binding(v)) return UiCheck.fail('bad_binding', id);
        }
        for (final v in ctx.values) {
          if (!boundPaths.contains((v as Map)['path'])) return UiCheck.fail('unbound_context', id);
        }
      }
    }
  }
  var regexCalls = 0;
  for (final c in components) {
    for (final ch in (c['checks'] as List?) ?? const []) {
      if (ch is Map) regexCalls += a2uiCountRegexCalls(ch['condition']);
    }
  }
  if (regexCalls > a2uiMaxRegexCalls) return const UiCheck.fail('too_many_regex');
  if (ui.length == 3) {
    final create = (ui[0] as Map)['createSurface'] as Map;
    final dm = (ui[2] as Map)['updateDataModel'] as Map;
    if (dm['surfaceId'] != create['surfaceId']) return const UiCheck.fail('surface_mismatch');
    if (!_dataModelOk(dm)) return const UiCheck.fail('bad_data_model');
  }
  return const UiCheck.ok();
}

/// `{path}` 꼴 바인딩 — 키는 path 하나, 경로 규칙([a2uiBindingPathRe]).
bool _binding(Object? v) => v is Map && v.length == 1 && v['path'] is String && a2uiBindingPathOk(v['path'] as String);

bool _finite(Object? v) => v is num && v.isFinite;

/// 입력마다의 값 규칙. 어기면 `bad_input`.
String? _inputRules(Map c) {
  switch (c['component']) {
    case 'DateTimeInput':
      final d = c['enableDate'] != false;
      final t = c['enableTime'] == true;
      if (!d && !t) return 'bad_input';
      final re = d && t ? _dateTimeRe : (d ? _dateRe : _timeRe);
      final min = c['min'];
      final max = c['max'];
      for (final v in [min, max]) {
        if (v != null && !_dateTimeValid(v as String, re, d, t)) return 'bad_input';
      }
      // 같은 꼴(0 채운 고정 길이)이라 글자 비교가 곧 시각 비교다.
      if (min is String && max is String && min.compareTo(max) > 0) return 'bad_input';
      return null;
    case 'Slider':
      final min = c['min'] as num;
      final max = c['max'] as num;
      if (!_finite(min) || !_finite(max) || min.abs() > 1e9 || max.abs() > 1e9 || min >= max) return 'bad_input';
      if (c.containsKey('step')) {
        final step = c['step'] as num;
        if (!_finite(step) || step <= 0 || (max - min) / step > 10000) return 'bad_input';
      }
      return null;
  }
  return null;
}

bool _dateTimeValid(String v, RegExp re, bool date, bool time) {
  if (!re.hasMatch(v)) return false;
  if (date) {
    final y = int.parse(v.substring(0, 4));
    final m = int.parse(v.substring(5, 7));
    final day = int.parse(v.substring(8, 10));
    if (m < 1 || m > 12 || day < 1) return false;
    final dim = DateTime.utc(y, m + 1, 0).day;
    if (day > dim) return false;
  }
  if (time) {
    final hm = v.substring(v.length - 5);
    final h = int.parse(hm.substring(0, 2));
    final mi = int.parse(hm.substring(3, 5));
    if (h > 23 || mi > 59) return false;
  }
  return true;
}

/// `checks` 규칙: 조건은 검사 함수 호출, 메시지는 라벨 금지 글자 표.
String? _checksRules(Map c) {
  for (final ch in (c['checks'] as List?) ?? const []) {
    final m = ch as Map;
    final e = _call(m['condition'], a2uiCheckFunctions, 1);
    if (e != null) return e;
    if (_forbiddenLabel(m['message'] as String)) return 'label_chars';
  }
  return null;
}

/// 함수 호출 `{call, args}` 하나. 이름·인자는 닫힌 표, 중첩 ≤ [a2uiFunctionMaxDepth]. 맞으면 null, 아니면 거절 코드.
String? _call(Object? v, List<String> allowed, int depth) {
  if (depth > a2uiFunctionMaxDepth) return 'bad_function';
  if (v is! Map || !_keysOnly(v, {'call', 'args'})) return 'bad_function';
  final name = v['call'];
  final args = v['args'];
  if (name is! String || !allowed.contains(name) || args is! Map) return 'bad_function';
  final spec = _fnArgs[name]!;
  for (final k in args.keys) {
    if (!spec.containsKey(k)) return 'bad_function';
  }
  for (final e in spec.entries) {
    final (required, rule) = e.value;
    if (!args.containsKey(e.key)) {
      if (required) return 'bad_function';
      continue;
    }
    final a = args[e.key];
    switch (rule) {
      case _Arg.calls:
        if (a is! List || a.length < 2 || a.length > 5) return 'bad_function';
        for (final x in a) {
          final r = _call(x, a2uiCheckFunctions, depth + 1);
          if (r != null) return r;
        }
      case _Arg.call:
        final r = _call(a, a2uiCheckFunctions, depth + 1);
        if (r != null) return r;
      default:
        if (a is Map) {
          // 리터럴 대신 {path}. 경로가 틀리면 bad_binding.
          if (!a.containsKey('path') || !_bindableArg(rule)) return 'bad_function';
          if (!_binding(a)) return 'bad_binding';
          continue;
        }
        if (!_literalArg(rule, a)) return 'bad_function';
    }
  }
  if (name == 'openUrl' && parseA2uiHref(args['url']) == null) return 'bad_link';
  if (name == 'length' || name == 'numeric') {
    final lo = args['min'];
    final hi = args['max'];
    if (lo is num && hi is num && lo > hi) return 'bad_function';
  }
  return null;
}

enum _Arg { any, pattern, count, number, string1000, decimals, boolean, currency, dateFormat, string200, url, call, calls }

bool _bindableArg(_Arg r) => r == _Arg.any;

final _slotRe = RegExp(r'\$\{([^}]*)\}');

const a2uiRegexRepeatMax = 100;
const _rxSyntax = r'^$\.|?*+()[]{}';
const _rxClassEsc = 'dDwWsS';

/// regex 검사 패턴의 안전한 부분집합(shared `a2uiRegexPatternSafe`·서버 `regex_pattern_safe` 와 같은 규칙·순서).
/// 렌더러가 이 패턴을 되돌아가는 엔진(Dart `RegExp`)으로 돌리므로 중첩 반복 꼴과 엔진마다 다른 문법을 막는다.
bool a2uiRegexPatternSafe(String p) {
  final cs = p.runes.map(String.fromCharCode).toList();
  final n = cs.length;
  String? at(int k) => k >= 0 && k < n ? cs[k] : null;
  bool bad(String c) {
    final cp = c.runes.first;
    return cp < 0x20 || cp == 0x7f || (cp >= 0xd800 && cp <= 0xdfff);
  }

  var i = 0;
  var unbounded = 0;
  var product = 1;
  final alts = <int>[1];
  var quantifiable = false;
  bool mul(int k) {
    product *= k;
    return product <= 1024;
  }

  int? num(int start, void Function(int) setJ) {
    var j = start;
    final b = StringBuffer();
    while (j < n && '0123456789'.contains(cs[j]) && b.length < 4) {
      b.write(cs[j]);
      j++;
    }
    setJ(j);
    if (b.length < 1 || b.length > 3) return null;
    final v = int.parse(b.toString());
    return v <= a2uiRegexRepeatMax ? v : null;
  }

  // 문자 집합 원소 하나: (한 글자인가, 코드값, 맨몸 '-' 인가) 와 다음 위치. 못 읽으면 null.
  (bool, int, bool, int)? atom(int k) {
    final e = at(k);
    if (e == null || e == '[' || e == ']' || bad(e)) return null;
    final next = at(k + 1);
    if ((e == '&' && next == '&') || (e == '~' && next == '~')) return null;
    if (e == r'\') {
      if (next == null) return null;
      if (_rxClassEsc.contains(next)) return (false, 0, false, k + 2);
      if (next == 'n') return (true, 10, false, k + 2);
      if (next == 't') return (true, 9, false, k + 2);
      if (_rxSyntax.contains(next) || next == '-') return (true, next.runes.first, false, k + 2);
      return null;
    }
    return (true, e.runes.first, e == '-', k + 1);
  }

  if (at(0) != '^') return false;
  while (i < n) {
    final c = cs[i];
    if (c == '(') {
      if (at(i + 1) == '?') {
        if (at(i + 2) != ':') return false;
        i += 3;
      } else {
        i += 1;
      }
      alts.add(1);
      quantifiable = false;
    } else if (c == ')') {
      if (alts.length < 2) return false;
      if (!mul(alts.removeLast())) return false;
      i += 1;
      quantifiable = false;
    } else if (c == '|') {
      if (alts.length < 2) return false;
      alts[alts.length - 1] += 1;
      i += 1;
      quantifiable = false;
    } else if (c == '^' || c == r'$') {
      i += 1;
      quantifiable = false;
    } else if (c == '*' || c == '+' || c == '?' || c == '{') {
      if (!quantifiable) return false;
      quantifiable = false;
      if (c == '*' || c == '+') {
        unbounded += 1;
        i += 1;
      } else if (c == '?') {
        if (!mul(2)) return false;
        i += 1;
      } else {
        var j = i + 1;
        final lo = num(j, (v) => j = v);
        if (lo == null) return false;
        if (at(j) == '}') {
          j += 1;
        } else if (at(j) == ',') {
          j += 1;
          if (at(j) == '}') {
            unbounded += 1;
            j += 1;
          } else {
            final hi = num(j, (v) => j = v);
            if (hi == null || hi < lo || at(j) != '}') return false;
            j += 1;
            if (!mul(hi - lo + 1)) return false;
          }
        } else {
          return false;
        }
        i = j;
      }
    } else if (c == '[') {
      i += 1;
      if (at(i) == '^') i += 1;
      var items = 0;
      for (;;) {
        final d = at(i);
        if (d == null) return false;
        if (d == ']') {
          if (items == 0) return false;
          i += 1;
          break;
        }
        if (d == '-' && !(items == 0 || at(i + 1) == ']')) return false;
        final a = atom(i);
        if (a == null) return false;
        i = a.$4;
        items += 1;
        if (at(i) == '-' && i + 1 < n && at(i + 1) != ']') {
          if (!a.$1 || a.$3) return false;
          i += 1;
          if (at(i) == '-') return false;
          final b = atom(i);
          if (b == null || !b.$1 || b.$2 < a.$2) return false;
          i = b.$4;
          if (at(i) == '-' && at(i + 1) != ']') return false;
        }
      }
      quantifiable = true;
    } else if (c == r'\') {
      final f = at(i + 1);
      if (f == null) return false;
      if (!(_rxClassEsc.contains(f) || f == 'n' || f == 't' || _rxSyntax.contains(f))) return false;
      i += 2;
      quantifiable = true;
    } else if (c == ']' || c == '}' || bad(c)) {
      return false;
    } else {
      i += 1;
      quantifiable = true;
    }
  }
  if (alts.length != 1) return false;
  if (!mul(alts[0])) return false;
  if (unbounded > 1) return false;
  return product <= (unbounded == 1 ? 16 : 1024);
}

bool _literalArg(_Arg r, Object? a) {
  switch (r) {
    case _Arg.any:
      return a is String || _finite(a) || a is bool || a == null;
    case _Arg.pattern:
      if (!_str(a, min: 1, max: 100)) return false;
      if (!a2uiRegexPatternSafe(a as String)) return false;
      try {
        RegExp(a, unicode: true);
        return true;
      } catch (_) {
        return false;
      }
    case _Arg.count:
      return a is int && a >= 0 && a <= 1000;
    case _Arg.number:
      return _finite(a);
    case _Arg.string1000:
      // formatString: `${/path}` 칸만. 칸 안이 경로가 아니거나 닫히지 않은 `${` 는 거절.
      if (a is! String || _len(a) > 1000) return false;
      if (_slotRe.allMatches(a).any((m) => !a2uiBindingPathOk(m.group(1)!))) return false;
      return !a.replaceAll(_slotRe, '').contains(r'${');
    case _Arg.decimals:
      return a is int && a >= 0 && a <= 10;
    case _Arg.boolean:
      return a is bool;
    case _Arg.currency:
      return a is String && _currencyRe.hasMatch(a);
    case _Arg.dateFormat:
      return a2uiDateFormats.contains(a);
    case _Arg.string200:
      return _str(a, max: 200);
    case _Arg.url:
      return a is String; // 목적지 모양은 [_call] 끝에서 본다(bad_link).
    case _Arg.call:
    case _Arg.calls:
      return false;
  }
}

/// 함수 14개의 인자 표: 이름 → (필수인가, 규칙).
const _fnArgs = <String, Map<String, (bool, _Arg)>>{
  'required': {'value': (true, _Arg.any)},
  'regex': {'value': (true, _Arg.any), 'pattern': (true, _Arg.pattern)},
  'length': {'value': (true, _Arg.any), 'min': (false, _Arg.count), 'max': (false, _Arg.count)},
  'numeric': {'value': (true, _Arg.any), 'min': (false, _Arg.number), 'max': (false, _Arg.number)},
  'email': {'value': (true, _Arg.any)},
  'and': {'values': (true, _Arg.calls)},
  'or': {'values': (true, _Arg.calls)},
  'not': {'value': (true, _Arg.call)},
  'formatString': {'value': (true, _Arg.string1000)},
  'formatNumber': {'value': (true, _Arg.any), 'decimals': (false, _Arg.decimals), 'grouping': (false, _Arg.boolean)},
  'formatCurrency': {'value': (true, _Arg.any), 'currency': (true, _Arg.currency)},
  'formatDate': {'value': (true, _Arg.any), 'format': (false, _Arg.dateFormat)},
  'pluralize': {
    'value': (true, _Arg.any),
    'zero': (false, _Arg.string200),
    'one': (true, _Arg.string200),
    'other': (true, _Arg.string200),
  },
  'openUrl': {'url': (true, _Arg.url)},
};

/// 데이터 모델: path "/", 값은 객체, 직렬화 ≤ 8192 바이트, 중첩 ≤ 4, 잎은 글자(≤1000)·유한 수·bool·null, 배열 없음.
bool _dataModelOk(Map dm) {
  final v = dm['value'] as Map;
  if (utf8.encode(jsonEncode(v)).length > a2uiDataModelMaxBytes) return false;
  bool node(Object? x, int depth) {
    if (x is Map) {
      if (depth > a2uiDataModelMaxDepth) return false;
      return x.entries.every((e) => e.key is String && _dataKeyRe.hasMatch(e.key as String) && node(e.value, depth + 1));
    }
    if (x is String) return _len(x) <= a2uiDataModelLeafMax;
    if (x is num) return x.isFinite;
    return x is bool || x == null;
  }
  return node(v, 1);
}

/// 크기 → 층(에이전트) → 스키마 → 구조. 메시지 `ui` 렌더러가 부르는 한 곳.
UiCheck checkUi(Object? ui) => checkUiForTier(ui, 'agent');

/// 크기 → 층 → 스키마 → 구조. `cardUi` 는 tier = `uiOrigin` 으로 부른다(에이전트 층으로 넘어가지 않는다).
UiCheck checkUiForTier(Object? ui, String tier) {
  final size = checkUiSize(ui);
  if (!size.ok) return size;
  final tier_ = checkUiTier(ui, tier);
  if (!tier_.ok) return tier_;
  if (!checkUiSchema(ui)) return const UiCheck.fail('schema');
  if (tier == 'agent' && !_agentOptionLabelsOk(ui)) return const UiCheck.fail('schema');
  return checkUiStructure(ui! as List, requireInputBinding: tier == 'agent');
}
