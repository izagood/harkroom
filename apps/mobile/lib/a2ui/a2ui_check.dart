/// 메시지 `ui`(A2UI v1.0, harkroom 카탈로그 v1)를 **그리기 전에** 다시 본다.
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
/// 에이전트 층(security B1) — 메시지 `ui` 는 언제나 이 층이다. 이 앱의 스키마 검사도 이 6개만 안다.
const harkroomA2uiComponents = ['Column', 'Text', 'Table', 'Stat', 'Button', 'ChoicePicker'];

/// 카탈로그 v3 이 모양을 아는 컴포넌트 전부(서버 전용 5개 포함, R5 카드 통합 B). 층 검사가 「카탈로그에는 있지만
/// 이 층에는 없는」 이름을 `unsupported` 로 거절하는 데 쓴다 — 카탈로그 밖 이름은 스키마 거절(`schema`)이다.
const harkroomA2uiCatalogComponents = [
  'Column', 'Text', 'Table', 'Stat', 'Button', 'ChoicePicker',
  'TextField', 'BundleRow', 'ScopeList', 'GrantButton', 'AccountSelect',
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
];

/// 누름 길 찾기. 표에 없는 쌍은 null — 부르는 쪽은 아무것도 하지 않는다(대체 길 없음).
String? a2uiPressRoute(String origin, String component) {
  for (final (o, c, r) in a2uiPressRoutes) {
    if (o == origin && c == component) return r;
  }
  return null;
}

/// 층 검사(B1) — 크기 다음, 스키마 앞. 메시지 `ui` 는 에이전트 층이라 서버 전용 컴포넌트가 섞이면 `unsupported`.
UiCheck checkUiAgentTier(Object? ui) {
  if (ui is! List || ui.length < 2) return const UiCheck.ok();
  final update = ui[1];
  final uc = update is Map ? update['updateComponents'] : null;
  final comps = uc is Map ? uc['components'] : null;
  if (comps is! List) return const UiCheck.ok();
  for (final c in comps) {
    if (c is! Map) continue;
    final name = c['component'];
    if (name is! String || !harkroomA2uiCatalogComponents.contains(name) || harkroomA2uiComponents.contains(name)) continue;
    final id = c['id'];
    return UiCheck.fail('unsupported', id is String ? id : null);
  }
  return const UiCheck.ok();
}

/// 누르는 컴포넌트(카탈로그 v2, R5). 이 앱은 아직 그리지 않는다 — 렌더러에서는 모르는 컴포넌트 점선 상자다.
const harkroomA2uiActionComponents = ['Button', 'ChoicePicker'];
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

/// JSON Schema 의 maxLength 는 코드 포인트 수다(UTF-16 단위가 아니다).
int _len(String s) => s.runes.length;

bool _keysOnly(Map m, Set<String> allowed) => m.keys.every(allowed.contains);

bool _version(Object? v) => v == '1.0';

final _valueRe = RegExp(r'^[a-z0-9_-]{1,32}$');
bool _actionLabel(Object? v) => _str(v, min: 1, max: 40);
bool _actionValue(Object? v) => v is String && _valueRe.hasMatch(v);
bool _clickers(Map c) => !c.containsKey('allowedClickers') || const ['thread_viewers', 'requester'].contains(c['allowedClickers']);

/// 스키마 단계. 통과하면 true.
bool checkUiSchema(Object? ui) {
  if (ui is! List || ui.length != 2) return false;
  final create = ui[0];
  final update = ui[1];
  if (create is! Map || !_keysOnly(create, {'version', 'createSurface'})) return false;
  if (!_version(create['version'])) return false;
  final cs = create['createSurface'];
  if (cs is! Map || !_keysOnly(cs, {'surfaceId', 'catalogId'})) return false;
  if (!_isId(cs['surfaceId']) || cs['catalogId'] != harkroomA2uiCatalogId) return false;

  if (update is! Map || !_keysOnly(update, {'version', 'updateComponents'})) return false;
  if (!_version(update['version'])) return false;
  final uc = update['updateComponents'];
  if (uc is! Map || !_keysOnly(uc, {'surfaceId', 'components'})) return false;
  if (!_isId(uc['surfaceId'])) return false;
  final comps = uc['components'];
  if (comps is! List || comps.isEmpty || comps.length > 100) return false;
  return comps.every(_component);
}

bool _component(Object? c) {
  if (c is! Map) return false;
  if (!_isId(c['id'])) return false;
  switch (c['component']) {
    case 'Column':
      if (!_keysOnly(c, {'id', 'component', 'children'})) return false;
      final ch = c['children'];
      return ch is List && ch.isNotEmpty && ch.length <= 50 && ch.every(_isId);
    case 'Text':
      if (!_keysOnly(c, {'id', 'component', 'text', 'variant'})) return false;
      if (!_str(c['text'], min: 1, max: 2000)) return false;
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
      if (!_keysOnly(c, {'id', 'component', 'label', 'value', 'allowedClickers'})) return false;
      return _actionLabel(c['label']) && _actionValue(c['value']) && _clickers(c);
    case 'ChoicePicker':
      if (!_keysOnly(c, {'id', 'component', 'label', 'options', 'allowedClickers'})) return false;
      if (c.containsKey('label') && !_actionLabel(c['label'])) return false;
      final opts = c['options'];
      if (opts is! List || opts.length < 2 || opts.length > 8) return false;
      for (final o in opts) {
        if (o is! Map || !_keysOnly(o, {'label', 'value'})) return false;
        if (!_actionLabel(o['label']) || !_actionValue(o['value'])) return false;
      }
      return _clickers(c);
    default:
      return false;
  }
}

/// 스키마를 **통과한** 값의 구조 규칙. `a2ui.ts` 의 `checkUiStructure` 와 같은 순서로 첫 위반에서 멈춘다.
UiCheck checkUiStructure(List ui) {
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

  List<String> childrenOf(Map? c) => ((c?['children'] as List?) ?? const []).cast<String>();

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
  final actions = components.where((c) => harkroomA2uiActionComponents.contains(c['component'])).toList();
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
  return const UiCheck.ok();
}

/// 크기 → 층(에이전트) → 스키마 → 구조. 렌더러가 부르는 한 곳.
UiCheck checkUi(Object? ui) {
  final size = checkUiSize(ui);
  if (!size.ok) return size;
  final tier = checkUiAgentTier(ui);
  if (!tier.ok) return tier;
  if (!checkUiSchema(ui)) return const UiCheck.fail('schema');
  return checkUiStructure(ui! as List);
}
