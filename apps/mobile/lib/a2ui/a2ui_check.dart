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
const harkroomA2uiComponents = ['Column', 'Text', 'Table', 'Stat'];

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
  return const UiCheck.ok();
}

/// 크기 → 스키마 → 구조. 렌더러가 부르는 한 곳.
UiCheck checkUi(Object? ui) {
  final size = checkUiSize(ui);
  if (!size.ok) return size;
  if (!checkUiSchema(ui)) return const UiCheck.fail('schema');
  return checkUiStructure(ui! as List);
}
