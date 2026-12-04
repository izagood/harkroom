/// 메시지 `ui` 그림(harkroom A2UI 카탈로그 v1: Column·Text·Table·Stat, v4 링크)을 **a2ui_flutter 라이브러리를 거쳐** 그린다.
///
/// 문은 둘이다. ① 우리 검증기 [checkUi](크기 → 스키마 → 구조, 서버와 같은 `cases.json` 계약)가 먼저 본다.
/// ② 통과하면 a2ui_core 의 [MessageProcessor] 에 harkroom 카탈로그([harkroomA2uiLibraryCatalog])를 등록해
/// 메시지를 먹이고, 만들어진 표면을 [A2uiSurface] 로 그린다. 라이브러리가 거절해도(처리 오류·표면 없음·
/// 뿌리/컴포넌트 없음·모르는 타입·빌더 예외) 결과는 같은 **점선 상자 한 줄**이다 — 반쯤 그린 그림도, 원문 JSON 도,
/// 빨간색도 없다. 본문은 그대로 남는다.
///
/// 모양은 designer 시안(카탈로그 v1 채팅 그림, 모바일 375pt)을 따른다: 카드 raised·1px·8px, 이어진 Stat 형제는
/// 두 칸 타일, trend 는 색 없이 ▲▼–, 표는 JSON 숫자만 오른쪽, 20행 접기, 0행은 「행 없음」. 새 색 토큰은 없다.
/// 데스크톱(R2)과 같은 규칙이다 — 특히 Stat 묶기는 스키마에 없는 렌더러 규칙이라 둘이 같게 한다.
///
/// 보고 성격(P4, designer 성격별 시안 A안): 스키마는 그대로 두고 **값·앞글자로** 가른다([a2uiShapeOf]).
/// 숫자 지표 Stat 은 타일, 글 값 Stat 은 목록 줄+배지, `☐ ` Text 는 「할 일」 상자, ✅/❌/⚠️ Text 는 결과 한 줄,
/// 나머지는 글 그대로. 이어진 같은 성격은 한 덩이, 덩이 사이 12. 판정 표는 `cases.json` 의 `shapes`(데스크톱과 같은 표).
library;

import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:url_launcher/url_launcher.dart';

import 'package:a2ui_core/a2ui_core.dart';
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:a2ui_flutter/basic_catalog.dart' show BasicComponents;
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:json_schema_builder/json_schema_builder.dart' show Schema;

import '../api/api_client.dart';
import '../api/api_error.dart';
import '../api/models.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../time.dart' show clockLabel;
import '../ui/tokens.dart';
import '../screens/message_link.dart';
import '../screens/thread_plan_sheet.dart';
import 'a2ui_check.dart';
import 'a2ui_row_layout.dart';
import 'a2ui_v9.dart';

/// 이 글에 `ui` 그림을 그리는가. 시스템 줄은 서버가 만든 기록이라 그림을 싣지 않는다 — 실려 와도
/// 그리지 않는다(데스크톱 MessageItem 의 `!isSystem` 과 같다, R5 security 조건 10).
bool showsMessageUi(MessageRow m) => m.ui != null && m.kind != MessageKind.system;

/// 카탈로그 밖 컴포넌트 이름(거절 상자가 이름을 댄다). 못 찾으면 null.
String? unknownA2uiComponent(Object? ui) {
  try {
    final comps = ((ui as List)[1] as Map)['updateComponents']['components'] as List;
    for (final c in comps) {
      final name = c is Map ? c['component'] : null;
      if (name is String && !harkroomA2uiComponents.contains(name)) return _clip(name);
    }
  } catch (_) {
    // 이름을 못 찾으면 이름 없이 거절한다.
  }
  return null;
}

String _clip(String name) => name.runes.length > 40 ? String.fromCharCodes(name.runes.take(40)) : name;

// ---------------------------------------------------------------------------------------------------------------
// 라이브러리 카탈로그
// ---------------------------------------------------------------------------------------------------------------

final _shortText = Schema.fromMap({'type': 'string', 'maxLength': 200});

/// 빌더가 쓰는 평범한 Map 으로 바꾼다. 라이브러리 props(값 또는 바인딩)든 모델의 원래 properties 든 같은 모양.
Map<String, Object?> _plain(String id, Map<String, Object?> props) => {
  for (final e in props.entries) e.key: ComponentProps.unwrap(e.value),
  'id': id,
};

/// 타입마다 빌더가 기대하는 모양을 **그리기 전에** 동기로 확인한다(빌더가 쓰는 것과 같은 캐스트).
/// 실패하면 던진다 — [A2uiView] 가 받아 거절 상자로 바꾼다. 그래서 빌더 예외로 반쯤 그린 그림이 나오지 않는다.
final Map<String, void Function(Map<String, Object?> c)> _shapeChecks = {
  'Column': (c) {
    (c['children'] as List).cast<String>();
    c['justify'] as String?;
    c['align'] as String?;
  },
  'Divider': (c) => c['axis'] as String?,
  'Image': (c) {
    c['attachmentId'] as String;
    c['description'] as String;
    c['fit'] as String?;
    c['variant'] as String?;
  },
  // 빌더 쪽에서는 라이브러리가 `child` 를 노드로 풀어 둔다(문자열이 아니다) — 있는지만 본다. 모양은 [checkUi] 가 봤다.
  'Card': (c) {
    if (c['child'] == null) throw const FormatException('child');
  },
  'Row': (c) {
    (c['children'] as List).cast<String>();
    c['justify'] as String?;
    c['align'] as String?;
  },
  'Text': (c) {
    c['text'] as String?;
    for (final sp in (c['spans'] as List?) ?? const []) {
      (sp as Map)['text'] as String;
      sp['href'] as String?;
    }
    if (c['text'] == null && c['spans'] == null) throw const FormatException('text');
    c['variant'] as String?;
  },
  'Table': (c) {
    (c['columns'] as List).cast<String>();
    for (final r in (c['rows'] as List).cast<List>()) {
      for (final v in r) {
        if (v is Map) {
          v['text'] as String;
          v['href'] as String;
          continue;
        }
        if (v is! String && v is! num) throw const FormatException('cell');
      }
    }
    c['caption'] as String?;
  },
  'Stat': (c) {
    c['label'] as String;
    c['value'] as String;
    c['unit'] as String?;
    c['delta'] as String?;
    c['trend'] as String?;
  },
  // v9 — 자식 칸은 모델에서는 id 문자열, 빌더에서는 라이브러리가 푼 노드다. 둘 다 받는다(모양은 [checkUi] 가 봤다).
  'List': (c) {
    if (c['children'] is! List) throw const FormatException('children');
    c['direction'] as String?;
    c['align'] as String?;
  },
  'Tabs': (c) {
    final tabs = c['tabs'] as List;
    if (tabs.isEmpty) throw const FormatException('tabs');
    for (final tab in tabs) {
      // 빌더 쪽 제목은 라이브러리가 푼 값(바인딩일 수 있다) — 글자로 읽히는지만 본다.
      if (ComponentProps.asString((tab as Map)['title']) == null) throw const FormatException('title');
      if (tab['child'] == null) throw const FormatException('child');
    }
  },
  'Modal': (c) {
    if (c['trigger'] == null || c['content'] == null) throw const FormatException('modal');
  },
  'Icon': (c) {
    final n = c['name'];
    if (n is! String && !(n is Map && n['svgPath'] is String)) throw const FormatException('name');
  },
  'Video': (c) {
    c['attachmentId'] as String;
    c['posterAttachmentId'] as String?;
    c['description'] as String?;
  },
  'AudioPlayer': (c) {
    c['attachmentId'] as String;
    c['description'] as String?;
  },
  'Checklist': (c) {
    c['title'] as String?;
    final items = c['items'] as List;
    if (items.isEmpty) throw const FormatException('items');
    for (final it in items) {
      (it as Map)['id'] as String;
      it['label'] as String;
    }
  },
};

/// 빌더가 던지면(검증을 지나왔는데도) 그 사실을 [A2uiView] 에 알린다.
class _FailScope extends InheritedWidget {
  const _FailScope({required this.onFail, required super.child});
  final void Function(Object error) onFail;

  static void report(BuildContext context, Object error) =>
      context.getInheritedWidgetOfExactType<_FailScope>()?.onFail(error);

  @override
  bool updateShouldNotify(_FailScope old) => false;
}

ComponentWidgetBuilder _guard(
  Widget Function(
    BuildContext,
    ComponentNode<ComponentImplementation>,
    Map<String, Object?>,
    ComponentProps,
    ChildWidgetBuilder,
  )
  build,
) => (context, node, props, buildChild) {
  try {
    final c = _plain(node.componentId, props);
    _shapeChecks[node.type]!(c);
    return build(context, node, c, props, buildChild);
  } catch (e) {
    _FailScope.report(context, e);
    return const SizedBox.shrink();
  }
};

/// 카탈로그의 모든 빌더를 감싼다: 던지면 [_FailScope] 로 알리고 빈 칸을 낸다(곧 거절 상자로 바뀐다).
/// 시험이 바꿔 넣는 카탈로그도 같은 그물을 지난다.
CatalogImplementation _guardCatalog(CatalogImplementation catalog) => CatalogImplementation(
  id: catalog.id,
  protocolVersion: catalog.protocolVersion,
  components: [
    for (final c in catalog.components.values)
      ComponentImplementation(
        name: c.name,
        schema: c.schema,
        allowedParents: c.allowedParents,
        allowedChildren: c.allowedChildren,
        builder: (context, node, props, buildChild) {
          try {
            return c.builder(context, node, props, buildChild);
          } catch (e) {
            _FailScope.report(context, e);
            return const SizedBox.shrink();
          }
        },
      ),
  ],
);

final _guardedHarkroomCatalog = _guardCatalog(harkroomA2uiLibraryCatalog);

/// harkroom 카탈로그 v1 을 a2ui_flutter 컴포넌트로 — 스키마는 느슨하게(엄격한 문은 [checkUi]),
/// 위젯은 시안 그대로.
final CatalogImplementation harkroomA2uiLibraryCatalog = CatalogImplementation(
  id: harkroomA2uiCatalogId,
  protocolVersion: A2uiProtocolVersion.v1_0,
  components: [
    ComponentImplementation(
      name: 'Column',
      schema: Schema.object(
        properties: {
          'children': Schema.fromMap({r'$ref': r'common_types.json#/$defs/ChildList'}),
          'justify': Schema.fromMap({'enum': a2uiRowJustifies}),
          'align': Schema.fromMap({
            'enum': ['start', 'center', 'end', 'stretch'],
          }),
        },
        required: ['children'],
      ),
      builder: _guard((context, node, c, props, buildChild) => _buildColumn(context, c, props, buildChild)),
    ),
    ComponentImplementation(
      name: 'Divider',
      schema: Schema.object(
        properties: {
          'axis': Schema.fromMap({'enum': a2uiDividerAxis}),
        },
      ),
      builder: _guard((context, node, c, props, buildChild) => A2uiDivider(vertical: c['axis'] == 'vertical')),
    ),
    ComponentImplementation(
      name: 'Image',
      schema: Schema.object(
        properties: {
          'attachmentId': Schema.fromMap({'type': 'string'}),
          'description': Schema.fromMap({'type': 'string', 'maxLength': 200}),
          'fit': Schema.fromMap({'enum': a2uiImageFit}),
          'variant': Schema.fromMap({'enum': a2uiImageVariant}),
        },
        required: ['attachmentId', 'description'],
      ),
      builder: _guard((context, node, c, props, buildChild) => A2uiImage(c: c)),
    ),
    ComponentImplementation(
      name: 'Card',
      schema: Schema.object(
        properties: {
          'child': Schema.fromMap({r'$ref': r'common_types.json#/$defs/ComponentId'}),
        },
        required: ['child'],
      ),
      builder: _guard((context, node, c, props, buildChild) => _buildCard(context, c, props, buildChild)),
    ),
    ComponentImplementation(
      name: 'Row',
      schema: Schema.object(
        properties: {
          'children': Schema.fromMap({r'$ref': r'common_types.json#/$defs/ChildList'}),
          'justify': Schema.fromMap({'enum': a2uiRowJustifies}),
          'align': Schema.fromMap({
            'enum': ['start', 'center', 'end', 'stretch'],
          }),
        },
        required: ['children'],
      ),
      builder: _guard((context, node, c, props, buildChild) => _buildRow(context, c, props, buildChild)),
    ),
    ComponentImplementation(
      name: 'Text',
      schema: Schema.object(
        properties: {
          'text': Schema.fromMap({'type': 'string', 'maxLength': 2000}),
          'spans': Schema.fromMap({
            'type': 'array',
            'items': {
              'type': 'object',
              'properties': {
                'text': {'type': 'string'},
                'href': {'type': 'string'},
              },
              'required': ['text'],
            },
          }),
          'variant': Schema.fromMap({
            'enum': ['body', 'heading', 'caption'],
          }),
        },
      ),
      builder: _guard((context, node, c, props, buildChild) {
        final shape = a2uiShapeOf({...c, 'component': 'Text'});
        final Widget? row = switch (shape) {
          A2uiShape.todo => _A2uiTodoRow(c: c, n: 1),
          A2uiShape.result => _A2uiResultRow(c: c),
          _ => null,
        };
        if (row == null) return A2uiText(c: c);
        // Column 안이면 Column 이 덩이로 묶고 번호를 매긴다. 뿌리 하나면 여기서 상자로 감싼다.
        final surface = A2uiSurface.maybeOf(context);
        if (node.componentId != (surface?.rootId ?? a2uiRootId)) return row;
        return shape == A2uiShape.todo ? _TodoBox(children: [row]) : _ResultStack(children: [row]);
      }),
    ),
    ComponentImplementation(
      name: 'Table',
      schema: Schema.object(
        properties: {
          'caption': _shortText,
          'columns': Schema.fromMap({
            'type': 'array',
            'items': {'type': 'string'},
          }),
          'rows': Schema.fromMap({
            'type': 'array',
            'items': {
              'type': 'array',
              'items': {
                'type': ['string', 'number', 'object'],
              },
            },
          }),
        },
        required: ['columns', 'rows'],
      ),
      builder: _guard((context, node, c, props, buildChild) => A2uiTable(c: c)),
    ),
    ComponentImplementation(
      name: 'Stat',
      schema: Schema.object(
        properties: {
          'label': _shortText,
          'value': _shortText,
          'unit': _shortText,
          'delta': _shortText,
          'trend': Schema.fromMap({
            'enum': ['up', 'down', 'flat'],
          }),
        },
        required: ['label', 'value'],
      ),
      builder: _guard((context, node, c, props, buildChild) {
        final stat = a2uiStatOf(c);
        // 뿌리가 Stat 하나여도 덩이 한 칸으로 그린다(Column 안의 외톨이 Stat 과 같은 모양).
        final surface = A2uiSurface.maybeOf(context);
        if (node.componentId != (surface?.rootId ?? a2uiRootId)) return stat;
        return a2uiStatBlock(a2uiShapeOf({...c, 'component': 'Stat'}), [stat]);
      }),
    ),
    // v9 — 스키마는 라이브러리 기본 카탈로그 것(자식 참조를 노드로 풀게), 그림은 harkroom 위젯([a2ui_v9.dart]).
    ComponentImplementation(
      name: 'List',
      schema: BasicComponents.list.schema,
      builder: _guard((context, node, c, props, buildChild) => A2uiList(
            direction: c['direction'],
            align: c['align'],
            children: [
              for (final n in props.children('children')) KeyedSubtree(key: NodeKey(n.instanceId), child: buildChild(n)),
            ],
          )),
    ),
    ComponentImplementation(
      name: 'Tabs',
      schema: BasicComponents.tabs.schema,
      builder: _guard((context, node, c, props, buildChild) {
        final tabs = [for (final t in props.list('tabs')) t as Map];
        return A2uiTabs(
          titles: [for (final t in tabs) ComponentProps.asString(t['title']) ?? ''],
          buildTab: (i) => switch (tabs[i]['child']) {
            final ComponentNode<ComponentImplementation> n => KeyedSubtree(key: NodeKey(n.instanceId), child: buildChild(n)),
            _ => const SizedBox.shrink(),
          },
        );
      }),
    ),
    ComponentImplementation(
      name: 'Modal',
      schema: BasicComponents.modal.schema,
      builder: _guard((context, node, c, props, buildChild) {
        final trigger = props.child('trigger');
        final content = props.child('content');
        if (trigger == null || content == null) throw const FormatException('modal');
        return A2uiModal(
          from: a2uiAuthorName(context),
          trigger: buildChild(trigger),
          buildContent: (_) => buildChild(content),
        );
      }),
    ),
    ComponentImplementation(
      name: 'Icon',
      schema: BasicComponents.icon.schema,
      builder: _guard((context, node, c, props, buildChild) => A2uiIcon(name: c['name'])),
    ),
    ComponentImplementation(
      name: 'Video',
      schema: Schema.object(
        properties: {
          'attachmentId': Schema.fromMap({'type': 'string'}),
          'posterAttachmentId': Schema.fromMap({'type': 'string'}),
          'description': _shortText,
        },
        required: ['attachmentId'],
      ),
      builder: _guard((context, node, c, props, buildChild) => A2uiVideo(c: c)),
    ),
    ComponentImplementation(
      name: 'AudioPlayer',
      schema: Schema.object(
        properties: {
          'attachmentId': Schema.fromMap({'type': 'string'}),
          'description': _shortText,
        },
        required: ['attachmentId'],
      ),
      builder: _guard((context, node, c, props, buildChild) => A2uiAudio(c: c)),
    ),
    ComponentImplementation(
      name: 'Checklist',
      schema: Schema.object(
        properties: {
          'title': _shortText,
          'items': Schema.fromMap({
            'type': 'array',
            'items': {
              'type': 'object',
              'properties': {
                'id': {'type': 'string'},
                'label': {'type': 'string'},
              },
              'required': ['id', 'label'],
            },
          }),
          'allowedClickers': Schema.fromMap({}),
          'notify': Schema.fromMap({}),
        },
        required: ['items'],
      ),
      // 누름은 고르기에서 뺀다 — 길게 누른 줄 글자가 골라지면 ✓ 누름과 헷갈린다(s283).
      builder: _guard(
        (context, node, c, props, buildChild) =>
            A2uiUnselectable(child: A2uiChecklist(c: c)),
      ),
    ),
  ],
);

/// Column: 자식은 id 로 표면의 컴포넌트 모델에서 타입·값을 찾아 성격([a2uiShapeOf])을 가르고, 이어진 같은 성격을
/// 한 덩이로 묶는다(P4). 쓴 순서는 바꾸지 않는다. 덩이 사이 12.
Widget _buildColumn(
  BuildContext context,
  Map<String, Object?> c,
  ComponentProps props,
  ChildWidgetBuilder buildChild,
) {
  final model = A2uiSurface.of(context).componentsModel;
  // 빈 Row 는 아무것도 그리지 않는다 — 덩이 사이 간격도 두지 않게 아예 뺀다(Row v1 6).
  final nodes = [
    for (final n in props.children('children'))
      if (!_isEmptyRow(model.get(n.componentId))) n,
  ];
  final shapes = <A2uiShape>[
    for (final n in nodes)
      () {
        final m = model.get(n.componentId);
        if (m == null) return A2uiShape.text;
        return a2uiShapeOf({..._plain(n.componentId, m.properties), 'component': m.type});
      }(),
  ];
  final ids = [for (final n in nodes) n.componentId];
  final nodeById = {for (final n in nodes) n.componentId: n};
  Widget child(String id) {
    final n = nodeById[id]!;
    return KeyedSubtree(key: NodeKey(n.instanceId), child: buildChild(n));
  }

  // 할 일 줄은 덩이 안에서 번호가 필요해 Column 이 직접 그린다(같은 모양 검사를 지난 값이다).
  Widget todo(String id, int n) {
    final m = model.get(id)!;
    return _A2uiTodoRow(key: Key('a2ui-todo-row-$id'), c: _plain(id, m.properties), n: n);
  }

  final out = <Widget>[
    for (final b in groupA2uiShapes(shapes))
      switch (b.shape) {
        A2uiShape.metric => _StatGrid(children: [for (final i in b.indexes) child(ids[i])]),
        A2uiShape.status => _StatusList(children: [for (final i in b.indexes) child(ids[i])]),
        A2uiShape.todo => _TodoBox(children: [
            for (var j = 0; j < b.indexes.length; j++) todo(ids[b.indexes[j]], j + 1),
          ]),
        A2uiShape.result => _ResultStack(children: [for (final i in b.indexes) child(ids[i])]),
        A2uiShape.text => child(ids[b.indexes.single]),
      },
  ];
  // v7 표준 justify·align. 기본(start·stretch)이면 v6 과 같은 그림이다.
  return Column(
    mainAxisAlignment: a2uiColumnJustify(c['justify']),
    crossAxisAlignment: a2uiColumnAlign(c['align']),
    children: [
      for (var j = 0; j < out.length; j++) ...[if (j > 0) const SizedBox(height: 12), out[j]],
    ],
  );
}

/// v7 Column `justify` → 세로 배치. 카드에는 고정 높이가 없어 늘어난 Row 칸 안에서만 차이가 난다. `stretch` 는 start.
MainAxisAlignment a2uiColumnJustify(Object? v) => switch (v) {
      'center' => MainAxisAlignment.center,
      'end' => MainAxisAlignment.end,
      'spaceBetween' => MainAxisAlignment.spaceBetween,
      'spaceAround' => MainAxisAlignment.spaceAround,
      'spaceEvenly' => MainAxisAlignment.spaceEvenly,
      _ => MainAxisAlignment.start,
    };

/// v7 Column `align` → 가로 자리. 기본 stretch(v6 그대로).
CrossAxisAlignment a2uiColumnAlign(Object? v) => switch (v) {
      'start' => CrossAxisAlignment.start,
      'center' => CrossAxisAlignment.center,
      'end' => CrossAxisAlignment.end,
      _ => CrossAxisAlignment.stretch,
    };

/// v7 Card: 테두리와 안쪽 여백뿐인 상자(머리·표지·버튼 줄 없음 — 권한·머지 카드처럼 보이지 않게).
/// 자식 하나가 Stat·할 일·결과 줄이면 뿌리 하나일 때처럼 제 덩이로 감싼다.
Widget _buildCard(BuildContext context, Map<String, Object?> c, ComponentProps props, ChildWidgetBuilder buildChild) {
  final model = A2uiSurface.of(context).componentsModel;
  final node = props.child('child');
  Widget inner = const SizedBox.shrink();
  if (node != null) {
    final m = model.get(node.componentId);
    final kc = m == null ? const {'component': 'Text'} : {..._plain(node.componentId, m.properties), 'component': m.type};
    final built = buildChild(node);
    inner = KeyedSubtree(
      key: NodeKey(node.instanceId),
      child: switch (a2uiShapeOf(kc)) {
        A2uiShape.metric when kc['component'] == 'Stat' => _StatGrid(children: [built]),
        A2uiShape.status when kc['component'] == 'Stat' => _StatusList(children: [built]),
        A2uiShape.todo when kc['component'] == 'Text' => _TodoBox(children: [built]),
        A2uiShape.result when kc['component'] == 'Text' => _ResultStack(children: [built]),
        _ => built,
      },
    );
  }
  return A2uiCardBox(key: Key('a2ui-cardbox-${c['id']}'), child: inner);
}

/// Card 상자 — 테마 테두리·면 색, 둥근 6, 안쪽 12.
class A2uiCardBox extends StatelessWidget {
  const A2uiCardBox({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return Container(
      decoration: BoxDecoration(
        color: k.surface,
        border: Border.all(color: k.border),
        borderRadius: BorderRadius.circular(6),
      ),
      padding: const EdgeInsets.all(12),
      child: child,
    );
  }
}

/// v8 Image 상자(shared `A2UI_IMAGE_SIZES`·cases.json `imageSizes` 와 같다 — 시험이 대조한다). 폭·높이 모두 px 고정이고
/// 칸보다 넓으면 칸 폭으로 줄인다. fluid = Row 안에서 자기 폭 대신 상태 최소 폭을 쓴다(칸에 맞춰 줄어드는 variant).
const a2uiImageSizes = <String, ({double width, double height, bool fluid, bool round})>{
  'icon': (width: 24, height: 24, fluid: false, round: false),
  'avatar': (width: 40, height: 40, fluid: false, round: true),
  'smallFeature': (width: 100, height: 100, fluid: false, round: false),
  'mediumFeature': (width: 360, height: 200, fluid: true, round: false),
  'largeFeature': (width: 560, height: 320, fluid: true, round: false),
  'header': (width: 560, height: 160, fluid: true, round: false),
};

({double width, double height, bool fluid, bool round}) a2uiImageSizeOf(Object? variant) =>
    a2uiImageSizes[variant] ?? a2uiImageSizes['mediumFeature']!;

BoxFit a2uiImageBoxFit(Object? fit) => switch (fit) {
  'contain' => BoxFit.contain,
  'cover' => BoxFit.cover,
  'none' => BoxFit.none,
  'scaleDown' => BoxFit.scaleDown,
  _ => BoxFit.fill,
};

/// v8 Image: 첨부 id 로 **기존 첨부 받기 길**(`/attachments/:id` + 로그인 헤더)에서만 바이트를 받는다. 외부 URL 은
/// 칸이 없어 올 수 없다. variant 마다 고정 상자라 그림이 오기 전·뒤의 높이가 같다. 대체 글은 화면 읽기 라벨이다.
class A2uiImage extends StatelessWidget {
  const A2uiImage({super.key, required this.c});
  final Map<String, Object?> c;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final id = c['attachmentId'] as String;
    final description = c['description'] as String;
    final size = a2uiImageSizeOf(c['variant']);
    final scope = A2uiMessageScope.maybeOf(context);
    final app = context.getInheritedWidgetOfExactType<AppScope>()?.notifier;
    final api = scope?.api ?? app?.api;
    final placeholder = ColoredBox(color: k.surfaceSunken);
    Widget img = api == null
        ? placeholder
        : Image.network(
            api.attachmentUrl(id),
            headers: api.authHeaders,
            fit: a2uiImageBoxFit(c['fit']),
            width: size.width,
            height: size.height,
            gaplessPlayback: true,
            frameBuilder: (context, child, frame, sync) => frame == null && !sync ? placeholder : child,
            // 받기 실패: 데스크톱처럼 같은 상자에 대체 글(높이 60 이상만). icon·avatar 는 빈 sunken 상자.
            errorBuilder: (context, _, _) => ColoredBox(
              key: const Key('a2ui-image-failed'),
              color: k.surfaceSunken,
              child: size.height >= 60
                  ? Center(
                      child: Padding(
                        padding: const EdgeInsets.all(4),
                        child: Text(
                          description,
                          textAlign: TextAlign.center,
                          maxLines: 3,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(fontSize: HarkroomType.meta, height: HarkroomType.metaHeight, color: k.fgSubtle),
                        ),
                      ),
                    )
                  : const SizedBox.expand(),
            ),
          );
    img = size.round ? ClipOval(child: img) : ClipRRect(borderRadius: BorderRadius.circular(6), child: img);
    // 폭은 px 고정, 칸보다 넓으면 칸 폭(느슨한 제약 안의 SizedBox 는 최대 폭으로 줄어든다).
    final Widget box = Align(
      alignment: AlignmentDirectional.centerStart,
      child: SizedBox(width: size.width, height: size.height, child: img),
    );
    return Semantics(
      key: Key('a2ui-image-${c['id']}'),
      image: true,
      label: description,
      excludeSemantics: true,
      child: box,
    );
  }
}

/// v7 Divider: 테마 구분선 색의 1px 줄. 가로는 폭 전체, 세로는 줄 높이(늘이지 않으면 24).
class A2uiDivider extends StatelessWidget {
  const A2uiDivider({super.key, required this.vertical});
  final bool vertical;

  @override
  Widget build(BuildContext context) {
    final color = context.tokens.border;
    if (!vertical) return Divider(key: const Key('a2ui-divider-h'), height: 1, thickness: 1, color: color);
    return Container(
      key: const Key('a2ui-divider-v'),
      width: 1,
      constraints: const BoxConstraints(minHeight: 24),
      color: color,
    );
  }
}

bool _isEmptyRow(ComponentModel? m) =>
    m != null && m.type == 'Row' && ((ComponentProps.unwrap(m.properties['children']) as List?)?.isEmpty ?? true);

/// Row 자식 한 칸의 줄 나누기 규칙(designer Row v1 2-3절, 모바일): Text 96 · 숫자 Stat 112 · 글 값 Stat 160 ·
/// Button/ChoicePicker 라벨 폭(줄이지 않음) · Table/Checklist 줄 전체 · Column/Row 는 자식 최소 폭 중 가장 큰 것
/// (자식 하나라도 줄 전체면 줄 전체). [lookup] 은 id → `{...props, component}`.
({double min, bool full, bool button}) a2uiRowSpecOf(
  Map c,
  Map? Function(String id) lookup, [
  int depth = 0,
]) {
  final m = a2uiRowMinWidthsMobile;
  switch (c['component']) {
    case 'Table' || 'Checklist':
      return (min: 0, full: true, button: false);
    case 'Button' || 'ChoicePicker':
      return (min: m['button']!, full: false, button: true);
    case 'Stat':
      final metric = a2uiShapeOf(c) == A2uiShape.metric;
      return (min: metric ? m['metric']! : m['status']!, full: false, button: false);
    case 'Divider':
      // 구분선은 1px — 줄 나누기에서 자리를 거의 차지하지 않는다.
      return (min: 1, full: false, button: false);
    case 'Image':
      // 고정 폭 variant 는 그 폭, 폭을 채우는 variant 는 글 값 Stat 과 같은 최소 폭.
      final size = a2uiImageSizeOf(c['variant']);
      return (min: size.fluid ? m['status']! : size.width, full: false, button: false);
    case 'Column' || 'Row' || 'Card':
      var min = 0.0;
      if (depth > A2uiRowLimits.depth) return (min: min, full: false, button: false);
      for (final id in a2uiChildIds(c)) {
        final kid = lookup(id);
        if (kid == null) continue;
        final s = a2uiRowSpecOf(kid, lookup, depth + 1);
        if (s.full) return (min: 0, full: true, button: false);
        min = math.max(min, s.min);
      }
      return (min: min, full: false, button: false);
  }
  return (min: m['text']!, full: false, button: false);
}

abstract final class A2uiRowLimits {
  /// 겹친 Column/Row 를 몇 겹까지 따라가나(검증기의 깊이 상한 8 과 같다).
  static const depth = 8;
}

/// Row(카탈로그 v6): 넘치면 줄바꿈(간격 8), weight·justify·align 은 [layoutA2uiRow] 와 [A2uiRowBox] 가 정한다.
/// 직계 자식은 덩이로 묶지 않는다(Stat 은 타일 하나 그대로) — 다만 글 값 Stat·할 일·결과 줄은 뿌리 하나일 때처럼
/// 제 상자 하나로 감싼다. 빈 children 이면 아무것도 그리지 않는다.
Widget _buildRow(BuildContext context, Map<String, Object?> c, ComponentProps props, ChildWidgetBuilder buildChild) {
  final model = A2uiSurface.of(context).componentsModel;
  Map? lookup(String id) {
    final m = model.get(id);
    return m == null ? null : {..._plain(id, m.properties), 'component': m.type};
  }

  final nodes = [
    for (final n in props.children('children'))
      if (!_isEmptyRow(model.get(n.componentId))) n,
  ];
  if (nodes.isEmpty) return const SizedBox.shrink();
  final kids = <Widget>[];
  for (final n in nodes) {
    final kc = lookup(n.componentId) ?? const {'component': 'Text'};
    final spec = a2uiRowSpecOf(kc, lookup);
    final w = kc['weight'];
    Widget child = buildChild(n);
    child = switch (a2uiShapeOf(kc)) {
      A2uiShape.status => _StatusList(children: [child]),
      A2uiShape.todo => _TodoBox(children: [child]),
      A2uiShape.result => _ResultStack(children: [child]),
      _ => child,
    };
    kids.add(KeyedSubtree(
      key: NodeKey(n.instanceId),
      child: A2uiRowSlot(
        min: spec.min,
        full: spec.full,
        button: spec.button,
        weight: w is num && w > 0 ? w.toDouble() : null,
        child: child,
      ),
    ));
  }
  final justify = c['justify'];
  final align = c['align'];
  return A2uiRowBox(
    key: Key('a2ui-row-${c['id']}'),
    justify: justify is String && a2uiRowJustifies.contains(justify) ? justify : 'start',
    align: align is String ? align : 'stretch',
    children: kids,
  );
}

// ---------------------------------------------------------------------------------------------------------------
// 라이브러리에 먹이기
// ---------------------------------------------------------------------------------------------------------------

/// 라이브러리 단계의 결과. [surface] 가 있으면 그린다. 없으면 [reason](시험·로그용)과 [component](이름을 댈 때).
class A2uiLibraryResult {
  A2uiLibraryResult._(this.processor, this.surface, this.reason, this.component);
  final MessageProcessor<ComponentImplementation>? processor;
  final SurfaceModel<ComponentImplementation>? surface;
  final String? reason;
  final String? component;
  bool get ok => surface != null;

  void dispose() => processor?.dispose();
}

/// [ui](우리 검증기를 이미 통과한 값)를 라이브러리 프로세서에 먹인다. 라이브러리가 거절하면 그 까닭을 돌려준다.
///
/// 거절로 보는 것: 처리 중 [A2uiError]/예외, 처리 오류 메시지, 표면이 안 생김, 뿌리 없음, 카탈로그 밖 타입,
/// 끊긴 자식 참조, 빌더가 기대하는 모양과 다른 props([_shapeChecks]).
A2uiLibraryResult feedA2uiLibrary(Object? ui, {CatalogImplementation? catalog}) {
  MessageProcessor<ComponentImplementation>? processor;
  A2uiLibraryResult fail(String reason, [String? component]) {
    processor?.dispose();
    return A2uiLibraryResult._(null, null, reason, component);
  }

  try {
    processor = MessageProcessor<ComponentImplementation>(
      catalogs: [catalog == null ? _guardedHarkroomCatalog : _guardCatalog(catalog)],
    );
    final known = (catalog ?? harkroomA2uiLibraryCatalog).components;
    // 라이브러리가 넘겨받은 값을 고쳐도 메시지 원본은 그대로 두게 깊은 복사를 넘긴다.
    final payload = jsonDecode(jsonEncode(ui)) as List;
    // v11 상자 크기는 harkroom 칸이다 — 라이브러리에는 표준 createSurface 만 넘긴다(크기는 A2uiView 가 그린다).
    ((payload[0] as Map)['createSurface'] as Map)
      ..remove('width')
      ..remove('height');
    final errors = processor.processMessagesWithErrors(payload);
    if (errors.isNotEmpty) return fail('processor: ${errors.first.error.code}: ${errors.first.error.message}');
    final surfaceId = ((payload[0] as Map)['createSurface'] as Map)['surfaceId'] as String;
    final surface = processor.model.getSurface(surfaceId);
    if (surface == null) return fail('surface not created');
    final model = surface.componentsModel;
    if (model.get(surface.rootId) == null) return fail('root missing');
    for (final comp in model.all) {
      final check = _shapeChecks[comp.type];
      if (check == null || !known.containsKey(comp.type)) {
        return fail('unknown component ${comp.type}', _clip(comp.type));
      }
      final c = _plain(comp.id, comp.properties);
      check(c);
      if (const {'Column', 'Row', 'Card', 'List', 'Tabs', 'Modal'}.contains(comp.type)) {
        for (final id in a2uiChildIds(c)) {
          if (model.get(id) == null) return fail('missing child $id');
        }
      }
    }
    return A2uiLibraryResult._(processor, surface, null, null);
  } catch (e) {
    return fail('throws: $e');
  }
}

/// v11 — 누르는 칸·입력이 있는 에이전트 그림(B 틀 카드)에 createSurface `width`·`height` 를 준다.
/// 폭은 글 칸을 넘지 않고(폰 높이는 화면 60% 상한), 높이가 있으면 [builder] 에 그 높이를 넘긴다 — 카드가 **자기 틀 안**을
/// 스크롤한다(테두리·바탕·모서리는 고정, designer #2843). 바깥을 스크롤 상자로 감싸면 짧을 땐 틀 아래 투명 빈칸,
/// 길 땐 아래 테두리가 잘리고 스크롤하면 위 테두리가 사라진다. 크기가 없으면 `builder(null)` 그대로.
class A2uiSurfaceSizeBox extends StatelessWidget {
  const A2uiSurfaceSizeBox({super.key, required this.ui, required this.builder});

  final Object? ui;
  final Widget Function(double? height) builder;

  @override
  Widget build(BuildContext context) {
    final hint = a2uiSurfaceHint(ui);
    if (hint.width == null && hint.height == null) return builder(null);
    final screen = MediaQuery.sizeOf(context).height;
    return LayoutBuilder(
      builder: (context, constraints) {
        final box = a2uiSurfaceBox(hint, constraints.maxWidth, screen);
        return Align(
          alignment: AlignmentDirectional.centerStart,
          widthFactor: 1,
          heightFactor: 1,
          child: SizedBox(
            key: const Key('a2ui-card-box'),
            width: box.width,
            height: box.height,
            child: builder(box.height),
          ),
        );
      },
    );
  }
}

/// v11 고정 상자 안쪽 — 세로 스크롤 + 스크롤 막대(designer #2843 n1: iOS 는 막대가 없으면 더 있는지 모른다).
/// 막대는 내용이 넘칠 때만 그려진다. 컨트롤러를 따로 쥐어 피드의 PrimaryScrollController 와 엉키지 않게 한다.
class A2uiBoxScroll extends StatefulWidget {
  const A2uiBoxScroll({super.key, required this.child});

  final Widget child;

  @override
  State<A2uiBoxScroll> createState() => _A2uiBoxScrollState();
}

class _A2uiBoxScrollState extends State<A2uiBoxScroll> {
  final _controller = ScrollController();

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Scrollbar(
        controller: _controller,
        thumbVisibility: true,
        child: SingleChildScrollView(controller: _controller, child: widget.child),
      );
}

class A2uiView extends StatefulWidget {
  const A2uiView({super.key, required this.ui, this.message, this.api, @visibleForTesting this.catalog});

  final Object? ui;

  /// 그림이 실린 글 — Checklist 가 ✓ 상태(`uiState`)와 글 id 를 여기서 읽는다. 없으면 체크리스트는 읽기 전용이다.
  final MessageRow? message;

  /// 시험이 넣는다. 없으면 [AppScope] 의 api.
  final ApiClient? api;

  /// 시험용: 라이브러리에 등록할 카탈로그를 바꾼다(라이브러리 단계 거절을 재현할 때). 앱은 쓰지 않는다.
  final CatalogImplementation? catalog;

  @override
  State<A2uiView> createState() => _A2uiViewState();
}

class _A2uiViewState extends State<A2uiView> {
  bool _rejected = false;
  String? _component;
  A2uiLibraryResult? _lib;
  void Function()? _offError;

  @override
  void initState() {
    super.initState();
    _prepare();
  }

  @override
  void didUpdateWidget(A2uiView old) {
    super.didUpdateWidget(old);
    if (!identical(old.ui, widget.ui)) {
      _release();
      _prepare();
    }
  }

  @override
  void dispose() {
    _release();
    super.dispose();
  }

  void _release() {
    _offError?.call();
    _offError = null;
    _lib?.dispose();
    _lib = null;
  }

  void _prepare() {
    _rejected = false;
    _component = null;
    // ① 우리 검증기(서버와 같은 계약)가 첫 문이다.
    final check = checkUi(widget.ui);
    if (!check.ok) {
      _rejected = true;
      _component = unknownA2uiComponent(widget.ui);
      return;
    }
    // ② 라이브러리.
    final lib = feedA2uiLibrary(widget.ui, catalog: widget.catalog);
    if (!lib.ok) {
      _rejected = true;
      _component = lib.component;
      return;
    }
    _lib = lib;
    // 그리는 중 라이브러리가 표면 오류를 내면(끊긴 참조·모르는 타입 등) 거절 상자로 바꾼다.
    final sub = lib.surface!.onError.subscribe((_) => _fail());
    _offError = sub.unsubscribe;
  }

  void _fail([Object? _]) {
    if (_rejected || !mounted) return;
    // 빌드 중에 올 수 있으므로 다음 프레임에 바꾼다.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _rejected) return;
      setState(() {
        _rejected = true;
        _release();
      });
    });
  }

  @override
  Widget build(BuildContext context) {
    final surface = _lib?.surface;
    if (_rejected || surface == null) return A2uiRejected(component: _component);
    final k = context.tokens;
    final hint = a2uiSurfaceHint(widget.ui);
    if (hint.width == null && hint.height == null) return _card(k, surface, null);
    // v11 — 에이전트가 정한 상자 크기. 폭은 글 칸을 넘지 않고, 높이는 고정 상자(넘치면 안에서 세로 스크롤).
    final screen = MediaQuery.sizeOf(context).height;
    return LayoutBuilder(
      builder: (context, constraints) {
        final box = a2uiSurfaceBox(hint, constraints.maxWidth, screen);
        return Align(
          alignment: AlignmentDirectional.centerStart,
          widthFactor: 1,
          heightFactor: 1,
          child: SizedBox(
            key: const Key('a2ui-box'),
            width: box.width,
            height: box.height,
            child: _card(k, surface, box.height),
          ),
        );
      },
    );
  }

  Widget _card(HarkroomTokens k, SurfaceModel<ComponentImplementation> surface, double? height) {
    Widget body = A2uiSelectable(child: A2uiSurface(key: ObjectKey(surface), surface: surface));
    if (height != null) {
      body = A2uiBoxScroll(key: const Key('a2ui-box-scroll'), child: body);
    }
    return Container(
      key: const Key('a2ui-card'),
      width: double.infinity,
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(
        color: k.surfaceRaised,
        border: Border.all(color: k.borderStrong),
        borderRadius: BorderRadius.circular(8),
      ),
      child: _FailScope(
        onFail: _fail,
        // 그림 속 글자는 길게 눌러 고르고 복사한다(s283) — 메시지 길게 누르기 시트보다 안쪽이 먼저 잡는다.
        child: A2uiMessageScope(
          message: widget.message,
          api: widget.api,
          child: body,
        ),
      ),
    );
  }

}

// ---------------------------------------------------------------------------------------------------------------
// Checklist(카탈로그 v5)
// ---------------------------------------------------------------------------------------------------------------

/// 그림 안의 컴포넌트가 자기가 실린 글을 찾는 자리(Checklist 의 ✓ 상태·글 id). 라이브러리 빌더는 글을 모른다.
class A2uiMessageScope extends InheritedWidget {
  const A2uiMessageScope({
    super.key,
    required this.message,
    this.api,
    required super.child,
  });
  final MessageRow? message;
  final ApiClient? api;

  static A2uiMessageScope? maybeOf(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<A2uiMessageScope>();

  @override
  bool updateShouldNotify(A2uiMessageScope old) =>
      !identical(old.message, message) || old.api != api;
}

/// ✓ 한 칸의 값(서버가 적은 것 또는 내가 막 누른 것).
class _CheckEntry {
  const _CheckEntry(
    this.checked,
    this.actorId,
    this.at, {
    this.pending = false,
  });
  final bool checked;
  final String? actorId;
  final DateTime? at;
  final bool pending;

  static _CheckEntry? read(Object? v) {
    if (v is! Map || v['checked'] is! bool) return null;
    final actor = v['actorId'];
    return _CheckEntry(
      v['checked'] as bool,
      actor is String ? actor : null,
      DateTime.tryParse('${v['updatedAt']}'),
    );
  }
}

/// ✓ 한 시각의 짧은 글: 오늘 `HH:mm`, 어제 `어제 HH:mm`, 그 전 `MM/DD`.
String a2uiChecklistWhen(DateTime at, DateTime now, Strings t) {
  final l = at.toLocal();
  final n = now.toLocal();
  final day = DateTime(l.year, l.month, l.day);
  final today = DateTime(n.year, n.month, n.day);
  if (day == today) return clockLabel(at);
  if (day == DateTime(today.year, today.month, today.day - 1)) {
    return t.a2uiChecklistYesterday(clockLabel(at));
  }
  return '${l.month.toString().padLeft(2, '0')}/${l.day.toString().padLeft(2, '0')}';
}

/// 체크리스트 — 줄 전체가 누름 칸(최소 44pt), ✓ 한 줄은 글자만 흐리고(취소선 없음) 아래에 「누가 · 언제」.
/// 머리는 제목(있으면)·「n/m」·얇은 진행 막대, 다 ✓ 하면 「모두 끝」. 글의 `uiState` 가 없으면(옛 서버·스위치 꺼짐)
/// 읽기 전용이고, 누르면 먼저 바꾸고(낙관) 서버가 거절하면 되돌린다.
class A2uiChecklist extends StatefulWidget {
  const A2uiChecklist({super.key, required this.c});
  final Map<String, Object?> c;

  @override
  State<A2uiChecklist> createState() => _A2uiChecklistState();
}

class _A2uiChecklistState extends State<A2uiChecklist> {
  /// 내가 누른 값 — 보내는 중(pending)이거나, 서버가 받았는데 가게(store)에 아직 안 적힌 것.
  final Map<String, _CheckEntry> _local = {};

  /// 404 를 받았다 — 이 서버는 ✓ 를 모른다. 이 뒤로 읽기 전용.
  bool _gone = false;

  /// 마지막 실패 문구(목록 아래 한 줄). 다시 누르면 지운다.
  String? _error;

  String get _componentId => widget.c['id'] as String;

  Map<String, _CheckEntry> _server(MessageRow? m) {
    final comp = m?.uiState?[_componentId];
    if (comp is! Map) return const {};
    return {
      for (final e in comp.entries)
        if (e.key is String && _CheckEntry.read(e.value) != null)
          e.key as String: _CheckEntry.read(e.value)!,
    };
  }

  _CheckEntry? _entryOf(String itemId, Map<String, _CheckEntry> server) {
    final mine = _local[itemId];
    final theirs = server[itemId];
    if (mine == null) return theirs;
    if (mine.pending || theirs == null) return mine;
    // 서버 값이 내 값보다 늦거나 같으면 가게 쪽이 맞다.
    if (theirs.at != null && mine.at != null && !theirs.at!.isBefore(mine.at!)) {
      return theirs;
    }
    return mine;
  }

  Future<void> _toggle(
    MessageRow message,
    ApiClient api,
    String itemId,
    bool next,
  ) async {
    if (_local[itemId]?.pending ?? false) return;
    final app = context.getInheritedWidgetOfExactType<AppScope>()?.notifier;
    setState(() {
      _error = null;
      _local[itemId] = _CheckEntry(
        next,
        app?.me?.id,
        DateTime.now().toUtc(),
        pending: true,
      );
    });
    try {
      final res = await api.uiCheck(
        message.id,
        componentId: _componentId,
        itemId: itemId,
        checked: next,
      );
      if (!mounted) return;
      final checked = res['checked'] is bool ? res['checked'] as bool : next;
      final actor = res['actorId'] is String
          ? res['actorId'] as String
          : app?.me?.id;
      final at = res['updatedAt'] is String
          ? res['updatedAt'] as String
          : DateTime.now().toUtc().toIso8601String();
      if (app != null && actor != null) {
        app.applyUiCheck(
          message.id,
          componentId: _componentId,
          itemId: itemId,
          checked: checked,
          actorId: actor,
          updatedAt: at,
        );
      }
      setState(
        () =>
            _local[itemId] = _CheckEntry(checked, actor, DateTime.tryParse(at)),
      );
    } catch (e) {
      if (!mounted) return;
      final t = context.t;
      final status = e is ApiError ? e.status : null;
      setState(() {
        _local.remove(itemId);
        if (status == 404) {
          _gone = true;
        } else {
          _error = switch (status) {
            403 => t.a2uiChecklistForbidden,
            429 => t.a2uiChecklistRateLimited,
            _ => t.a2uiChecklistFailed,
          };
        }
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final scope = A2uiMessageScope.maybeOf(context);
    final message = scope?.message;
    final app = context.getInheritedWidgetOfExactType<AppScope>()?.notifier;
    final api = scope?.api ?? app?.api;
    final interactive =
        !_gone && message != null && message.uiState != null && api != null;
    final server = _server(message);
    final items = [
      for (final it in (widget.c['items'] as List).cast<Map>())
        (id: it['id'] as String, label: it['label'] as String),
    ];
    final entries = {for (final it in items) it.id: _entryOf(it.id, server)};
    final done = entries.values.where((e) => e?.checked ?? false).length;
    final total = items.length;
    final allDone = total > 0 && done == total;
    final title = widget.c['title'];
    final base = DefaultTextStyle.of(context).style.fontSize ?? 15;
    final now = DateTime.now();

    String who(String? id) {
      if (id == null || app == null || !app.accounts.containsKey(id)) {
        return t.a2uiChecklistUnknownUser;
      }
      return app.displayNameOf(id);
    }

    Widget row(({String id, String label}) it) {
      final e = entries[it.id];
      final checked = e?.checked ?? false;
      final meta = checked && e != null && !e.pending
          ? [
              who(e.actorId),
              if (e.at != null) a2uiChecklistWhen(e.at!, now, t),
            ].join(' · ')
          : null;
      final color = interactive ? (checked ? k.fgMuted : k.fg) : k.fgMuted;
      final box = Icon(
        checked ? Icons.check_box : Icons.check_box_outline_blank,
        size: 22,
        color: interactive ? (checked ? k.accent : k.fgMuted) : k.fgSubtle,
      );
      return Semantics(
        key: Key('a2ui-check-${it.id}'),
        container: true,
        checked: checked,
        enabled: interactive,
        label: it.label,
        excludeSemantics: true,
        onTap: interactive
            ? () => _toggle(message, api, it.id, !checked)
            : null,
        child: InkWell(
          onTap: interactive
              ? () => _toggle(message, api, it.id, !checked)
              : null,
          borderRadius: BorderRadius.circular(6),
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 44),
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 8, horizontal: 2),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  box,
                  const SizedBox(width: 10),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Padding(
                          padding: const EdgeInsets.only(top: 1),
                          // 공백 없는 긴 낱말(URL 등)도 Expanded 폭에서 글자 단위로 줄을 넘긴다.
                          child: Text(
                            it.label,
                            softWrap: true,
                            style: TextStyle(color: color),
                          ),
                        ),
                        if (meta != null)
                          Text(
                            meta,
                            key: Key('a2ui-check-meta-${it.id}'),
                            style: TextStyle(
                              color: k.fgSubtle,
                              fontSize: base * 0.8,
                            ),
                          ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
    }

    return Column(
      key: Key('a2ui-checklist-$_componentId'),
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            Expanded(
              child: title is String && title.isNotEmpty
                  ? Text(
                      title,
                      style: TextStyle(
                        color: k.fg,
                        fontWeight: FontWeight.w600,
                      ),
                    )
                  : const SizedBox.shrink(),
            ),
            Text(
              allDone
                  ? '${t.a2uiChecklistAllDone} · $done/$total'
                  : '$done/$total',
              key: const Key('a2ui-checklist-count'),
              style: TextStyle(
                color: allDone ? k.success : k.fgMuted,
                fontSize: base * 0.85,
              ),
            ),
          ],
        ),
        const SizedBox(height: 6),
        ClipRRect(
          borderRadius: BorderRadius.circular(2),
          child: LinearProgressIndicator(
            value: total == 0 ? 0 : done / total,
            minHeight: 3,
            backgroundColor: k.surfaceSunken,
            color: allDone ? k.success : k.accent,
          ),
        ),
        const SizedBox(height: 4),
        for (final it in items) row(it),
        if (!interactive)
          Text(
            t.a2uiChecklistReadOnly,
            key: const Key('a2ui-checklist-readonly'),
            style: TextStyle(color: k.fgSubtle, fontSize: base * 0.8),
          ),
        if (interactive && _error != null)
          Text(
            _error!,
            key: const Key('a2ui-checklist-error'),
            style: TextStyle(color: k.danger, fontSize: base * 0.85),
          ),
      ],
    );
  }
}


/// 그림 속 글자(Text·Stat·Table·표 링크 칸)를 길게 눌러 고르고 복사하게 한다(s283, 12-01 실기기: 타일 글자를 복사할 길이
/// 없었다). 메시지 줄 전체를 감싼 길게 누르기(행동 시트)보다 **안쪽이라 먼저 잡는다** — 그림 밖 본문을 길게 누르면
/// 예전처럼 시트가 뜬다. 끌기는 고른 글자가 있을 때만 선택을 늘리므로 목록 세로 스크롤·표 가로 스크롤은 그대로다.
/// 누르는 것(버튼·선택지·입력 칸)은 [A2uiUnselectable] 로 감싸 고르기에서 뺀다.
class A2uiSelectable extends StatelessWidget {
  const A2uiSelectable({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) => SelectionArea(key: const Key('a2ui-selectable'), child: child);
}

/// 고르기에서 빼는 칸 — 버튼 글자가 길게 누르기로 골라지면 누름과 헷갈린다.
class A2uiUnselectable extends StatelessWidget {
  const A2uiUnselectable({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) => SelectionContainer.disabled(child: child);
}

/// 그릴 수 없을 때의 점선 상자 한 줄(시안 9). 모르는 컴포넌트면 그 이름을, 아니면 「데이터가 올바르지 않다」.
class A2uiRejected extends StatelessWidget {
  const A2uiRejected({super.key, this.component});

  final String? component;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final base = DefaultTextStyle.of(context).style.fontSize ?? 15;
    final style = TextStyle(color: k.fgMuted, fontSize: base * 0.92);
    final name = component;
    final label = name != null
        ? '${t.a2uiRejected} · $name${t.a2uiUnknownComponentTail}'
        : '${t.a2uiRejected} · ${t.a2uiRejectedInvalid}';
    return Semantics(
      container: true,
      label: label,
      excludeSemantics: true,
      child: CustomPaint(
        key: const Key('a2ui-rejected'),
        // 모바일 토큰에는 border-strong 이 없다 — 한 단계 짙은 fgSubtle 로 점선을 긋는다(새 색 아님).
        painter: _DashedBorder(k.fgSubtle),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
          child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Padding(
              padding: const EdgeInsets.only(top: 2, right: 8),
              child: Icon(Icons.hide_image_outlined, size: 16, color: k.fgMuted),
            ),
            Expanded(
              child: Text.rich(
                key: const Key('a2ui-rejected-text'),
                TextSpan(style: style, children: [
                  TextSpan(text: '${t.a2uiRejected} · '),
                  if (name != null) ...[
                    TextSpan(
                      text: name,
                      style: TextStyle(
                          color: k.fg, backgroundColor: k.surfaceSunken, fontFamily: 'monospace', fontSize: base * 0.88),
                    ),
                    TextSpan(text: t.a2uiUnknownComponentTail),
                  ] else
                    TextSpan(text: t.a2uiRejectedInvalid),
                ]),
              ),
            ),
          ]),
        ),
      ),
    );
  }
}

class _DashedBorder extends CustomPainter {
  _DashedBorder(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final paint = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1;
    final path = Path()..addRRect(RRect.fromRectAndRadius(Offset.zero & size, const Radius.circular(8)));
    for (final m in path.computeMetrics()) {
      for (var d = 0.0; d < m.length; d += 7) {
        canvas.drawPath(m.extractPath(d, d + 4), paint);
      }
    }
  }

  @override
  bool shouldRepaint(_DashedBorder old) => old.color != color;
}

/// 보고 그림의 성격(P4). 이름은 `cases.json` `shapes` 표의 shape 값과 같다.
enum A2uiShape { metric, status, todo, result, text }

const _metricLead = {'+', '-', '\u2212', '\u00b1', '~', '\u2248'};

/// 컴포넌트 하나의 성격. 스키마는 그대로이고 렌더러가 값·앞글자로 가른다(데스크톱 `shapeOf` 와 같은 규칙).
/// - metric: Stat 값(앞뒤 공백 뺌)이 12자 이하이고, 앞의 +·-·−·±·~·≈ 를 지난 첫 글자가 ASCII 숫자
/// - status: 그 밖의 Stat
/// - todo: `text`(spans 아님)가 앞 공백 뒤 `☐ ` 로 시작
/// - result: `text` 가 앞 공백 뒤 ✅·❌·⚠ 로 시작(U+FE0F 허용)
/// - text: 그 밖
A2uiShape a2uiShapeOf(Map c) {
  switch (c['component']) {
    case 'Stat':
      final v = c['value'];
      if (v is! String) return A2uiShape.status;
      final runes = v.trim().runes.toList();
      if (runes.isEmpty || runes.length > 12) return A2uiShape.status;
      var i = 0;
      while (i < runes.length && _metricLead.contains(String.fromCharCode(runes[i]))) {
        i++;
      }
      if (i < runes.length && runes[i] >= 0x30 && runes[i] <= 0x39) return A2uiShape.metric;
      return A2uiShape.status;
    case 'Text':
      final t = c['text'];
      if (t is! String || c['spans'] != null) return A2uiShape.text;
      final s = t.trimLeft();
      if (s.startsWith('\u2610 ')) return A2uiShape.todo;
      if (_resultKind(s) != null) return A2uiShape.result;
      return A2uiShape.text;
  }
  return A2uiShape.text;
}

/// 결과 한 줄의 종류: ok(✅)·fail(❌)·warn(⚠). 아니면 null.
String? _resultKind(String s) {
  if (s.startsWith('\u2705')) return 'ok';
  if (s.startsWith('\u274c')) return 'fail';
  if (s.startsWith('\u26a0')) return 'warn';
  return null;
}

/// 덩이 하나: 같은 성격이 이어진 자식들의 자리(쓴 순서). text 는 묶지 않는다(늘 하나).
typedef A2uiBlock = ({A2uiShape shape, List<int> indexes});

List<A2uiBlock> groupA2uiShapes(List<A2uiShape> shapes) {
  final out = <A2uiBlock>[];
  for (var i = 0; i < shapes.length; i++) {
    final s = shapes[i];
    if (s != A2uiShape.text && out.isNotEmpty && out.last.shape == s) {
      out.last.indexes.add(i);
    } else {
      out.add((shape: s, indexes: [i]));
    }
  }
  return out;
}


/// Stat 하나를 성격대로 — 숫자 지표는 타일([_A2uiStat]), 글 값은 상태 줄+배지([_A2uiStatusRow]).
/// B 틀([CardUiView])도 이것을 그대로 쓴다 — 버튼·고르기가 섞인 그림도 같은 모양이어야 한다(12-02 mock2 T1·T2).
Widget a2uiStatOf(Map c) =>
    a2uiShapeOf({...c, 'component': 'Stat'}) == A2uiShape.metric ? _A2uiStat(c: c) : _A2uiStatusRow(c: c);

/// 이어진 같은 성격 Stat 덩이 — metric 은 두 칸 타일 격자, status 는 테두리 하나의 상태 목록.
Widget a2uiStatBlock(A2uiShape shape, List<Widget> children) =>
    shape == A2uiShape.metric ? _StatGrid(children: children) : _StatusList(children: children);

/// 숫자 지표 타일 격자(간격 8). 칸 수는 폭으로 정한다: `clamp(floor((폭+8)/(112+8)), 1, 2)` — 카드 폭에서는 늘 두 칸,
/// Row 안의 좁은 Column 에서는 한 칸(designer Row v1 5). 한 줄의 타일은 높이를 맞춘다.
class _StatGrid extends StatelessWidget {
  const _StatGrid({required this.children});
  final List<Widget> children;

  @override
  Widget build(BuildContext context) => _StatGridBox(key: const Key('a2ui-stat-grid'), children: children);
}

class _StatGridBox extends MultiChildRenderObjectWidget {
  const _StatGridBox({super.key, required super.children});

  @override
  RenderObject createRenderObject(BuildContext context) => _RenderStatGrid();
}

class _StatGridParentData extends ContainerBoxParentData<RenderBox> {}

class _RenderStatGrid extends RenderBox
    with
        ContainerRenderObjectMixin<RenderBox, _StatGridParentData>,
        RenderBoxContainerDefaultsMixin<RenderBox, _StatGridParentData> {
  static const _gap = 8.0;

  @override
  void setupParentData(RenderBox child) {
    if (child.parentData is! _StatGridParentData) child.parentData = _StatGridParentData();
  }

  List<RenderBox> get _kids {
    final out = <RenderBox>[];
    var c = firstChild;
    while (c != null) {
      out.add(c);
      c = childAfter(c);
    }
    return out;
  }

  static int _cols(double width) =>
      width.isFinite ? ((width + _gap) / (a2uiRowMinWidthsMobile['metric']! + _gap)).floor().clamp(1, 2) : 2;

  static double _tile(double width, int cols) => math.max(0, (width - _gap * (cols - 1)) / cols);

  @override
  double computeMinIntrinsicWidth(double height) {
    var w = 0.0;
    for (final c in _kids) {
      w = math.max(w, c.getMinIntrinsicWidth(height));
    }
    return w;
  }

  // 예전 두 칸 Row(Expanded 둘 + 8) 와 같은 값.
  @override
  double computeMaxIntrinsicWidth(double height) {
    var w = 0.0;
    for (final c in _kids) {
      w = math.max(w, c.getMaxIntrinsicWidth(height));
    }
    return w * 2 + _gap;
  }

  double _height(double width, double Function(RenderBox c, double w) h) {
    final kids = _kids;
    final cols = _cols(width);
    final tile = _tile(width, cols);
    var total = 0.0;
    for (var i = 0; i < kids.length; i += cols) {
      var rh = 0.0;
      for (var j = i; j < i + cols && j < kids.length; j++) {
        rh = math.max(rh, h(kids[j], tile));
      }
      total += rh + (i > 0 ? _gap : 0);
    }
    return total;
  }

  @override
  double computeMinIntrinsicHeight(double width) => _height(width, (c, w) => c.getMinIntrinsicHeight(w));

  @override
  double computeMaxIntrinsicHeight(double width) => _height(width, (c, w) => c.getMaxIntrinsicHeight(w));

  @override
  Size computeDryLayout(covariant BoxConstraints constraints) =>
      constraints.constrain(Size(constraints.maxWidth, _height(constraints.maxWidth, (c, w) => c.getMinIntrinsicHeight(w))));

  @override
  void performLayout() {
    final kids = _kids;
    final width = constraints.maxWidth;
    final cols = _cols(width);
    final tile = _tile(width, cols);
    var y = 0.0;
    for (var i = 0; i < kids.length; i += cols) {
      if (i > 0) y += _gap;
      final row = kids.sublist(i, math.min(i + cols, kids.length));
      // 예전 IntrinsicHeight + stretch 와 같다: 줄 높이는 타일들의 intrinsic 높이 중 가장 큰 것.
      var rh = 0.0;
      for (final c in row) {
        rh = math.max(rh, c.getMaxIntrinsicHeight(tile));
      }
      for (var j = 0; j < row.length; j++) {
        row[j].layout(BoxConstraints.tightFor(width: tile, height: rh), parentUsesSize: true);
        (row[j].parentData! as _StatGridParentData).offset = Offset(j * (tile + _gap), y);
      }
      y += rh;
    }
    size = constraints.constrain(Size(width, y));
  }

  @override
  void paint(PaintingContext context, Offset offset) => defaultPaint(context, offset);

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) =>
      defaultHitTestChildren(result, position: position);
}

/// 상태 목록(P4 ②): 이어진 글 값 Stat 을 테두리 하나로 묶고 줄 사이 1px.
class _StatusList extends StatelessWidget {
  const _StatusList({required this.children});
  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return Container(
      key: const Key('a2ui-status-list'),
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: k.surface,
        border: Border.all(color: k.borderStrong),
        borderRadius: BorderRadius.circular(6),
      ),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        for (var j = 0; j < children.length; j++) ...[
          if (j > 0) Divider(height: 1, thickness: 1, color: k.border),
          children[j],
        ],
      ]),
    );
  }
}

/// 상태 목록의 한 줄: 라벨(muted) + 오른쪽 작은 중립 배지(value) / 아래 delta 본문 글. trend 기호는 그리지 않는다.
class _A2uiStatusRow extends StatelessWidget {
  const _A2uiStatusRow({required this.c});
  final Map c;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final size = _baseSize(context);
    final label = c['label'] as String;
    final unit = (c['unit'] as String?) ?? '';
    final value = '${c['value'] as String}${unit.isEmpty ? '' : ' $unit'}'.trim();
    final delta = (c['delta'] as String?) ?? '';
    final spoken = [label, value, delta].where((s) => s.isNotEmpty).join(', ');
    return Semantics(
      container: true,
      label: spoken,
      excludeSemantics: true,
      child: Padding(
        key: Key('a2ui-status-${c['id']}'),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
        child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          Row(crossAxisAlignment: CrossAxisAlignment.center, children: [
            Expanded(
              child: Text(label,
                  maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: size * 0.88, color: k.fgMuted)),
            ),
            if (value.isNotEmpty) ...[
              const SizedBox(width: 8),
              // 배지는 이름(Expanded)과 1:1 로 나눠 반을 넘지 않는다 — 좁은 폭(Card 안 등)에서 긴 값은 말줄임.
              // Align 으로 오른쪽에 붙여 짧은 값은 지금처럼 줄 끝에 선다(데스크톱 max-w-[50%] truncate 와 같은 꼴).
              Flexible(
                child: Align(
                  alignment: Alignment.centerRight,
                  child: Container(
                    key: Key('a2ui-status-badge-${c['id']}'),
                    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 1),
                    decoration: BoxDecoration(
                      border: Border.all(color: k.border),
                      borderRadius: BorderRadius.circular(999),
                    ),
                    child: Text(value,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(fontSize: size * 0.8, color: k.fgMuted)),
                  ),
                ),
              ),
            ],
          ]),
          if (delta.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(top: 2),
              child: Text(delta, key: Key('a2ui-status-delta-${c['id']}'), style: TextStyle(color: k.fg)),
            ),
        ]),
      ),
    );
  }
}

/// 「할 일」 상자(P4 ③): state-turn 왼선 3, accent-surface 면, 고정 머리 「할 일」, 줄마다 번호.
class _TodoBox extends StatelessWidget {
  const _TodoBox({required this.children});
  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final size = _baseSize(context);
    return Container(
      key: const Key('a2ui-todo'),
      decoration: BoxDecoration(
        color: k.accentSurface,
        borderRadius: BorderRadius.circular(6),
        border: Border(left: BorderSide(color: k.stateTurn, width: 3)),
      ),
      padding: const EdgeInsets.fromLTRB(12, 6, 12, 8),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        Text(context.t.a2uiTodoHeading,
            style: TextStyle(fontSize: size * 0.8, fontWeight: FontWeight.w600, color: k.stateTurn)),
        for (final c in children) Padding(padding: const EdgeInsets.only(top: 6), child: c),
      ]),
    );
  }
}

/// 할 일 한 줄: `☐ 동작 — 이유` → 번호 원 + 동작(굵게) / 이유(muted). 「 — 」가 없으면 전부 동작.
class _A2uiTodoRow extends StatelessWidget {
  const _A2uiTodoRow({super.key, required this.c, required this.n});
  final Map c;
  final int n;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final size = _baseSize(context);
    final body = (c['text'] as String).trimLeft().substring(2).trimLeft();
    final cut = body.indexOf(' \u2014 ');
    final act = cut < 0 ? body : body.substring(0, cut);
    final why = cut < 0 ? '' : body.substring(cut + 3).trim();
    return Semantics(
      container: true,
      label: [context.t.a2uiTodoHeading, act, why].where((s) => s.isNotEmpty).join(', '),
      excludeSemantics: true,
      child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Container(
          width: 18,
          height: 18,
          margin: const EdgeInsets.only(top: 2, right: 8),
          alignment: Alignment.center,
          decoration: BoxDecoration(shape: BoxShape.circle, border: Border.all(color: k.stateTurn, width: 1.5)),
          child: Text('$n', style: TextStyle(fontSize: 11, height: 1, fontWeight: FontWeight.w700, color: k.stateTurn)),
        ),
        Expanded(
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Text(act, key: Key('a2ui-todo-act-${c['id']}'), style: TextStyle(fontWeight: FontWeight.w600, color: k.fg)),
            if (why.isNotEmpty) Text(why, style: TextStyle(fontSize: size * 0.92, color: k.fgMuted)),
          ]),
        ),
      ]),
    );
  }
}

/// 결과 줄 묶음(P4 ④): 이어진 결과 줄은 4 간격으로 붙인다.
class _ResultStack extends StatelessWidget {
  const _ResultStack({required this.children});
  final List<Widget> children;

  @override
  Widget build(BuildContext context) => Column(
        key: const Key('a2ui-results'),
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (var j = 0; j < children.length; j++) ...[if (j > 0) const SizedBox(height: 4), children[j]],
        ],
      );
}

/// 결과 한 줄: ✅→✓ success · ❌→✕ danger · ⚠️→! warning 면. 마지막 「 · 」 뒤는 오른쪽 muted.
class _A2uiResultRow extends StatelessWidget {
  const _A2uiResultRow({required this.c});
  final Map c;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final size = _baseSize(context);
    final raw = (c['text'] as String).trimLeft();
    final kind = _resultKind(raw)!;
    var rest = raw.substring(1);
    if (rest.startsWith('\ufe0f')) rest = rest.substring(1);
    rest = rest.trim();
    final cut = rest.lastIndexOf(' \u00b7 ');
    final main = cut < 0 ? rest : rest.substring(0, cut);
    final tail = cut < 0 ? '' : rest.substring(cut + 3).trim();
    final (glyph, fg, bg, word) = switch (kind) {
      'ok' => ('\u2713', k.success, k.successSurface, t.a2uiResultOk),
      'fail' => ('\u2715', k.danger, k.dangerSurface, t.a2uiResultFail),
      _ => ('!', k.warning, k.warningSurface, t.a2uiResultWarn),
    };
    return Semantics(
      container: true,
      label: [word, main, tail].where((s) => s.isNotEmpty).join(', '),
      excludeSemantics: true,
      child: Container(
        key: Key('a2ui-result-${c['id']}'),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
        decoration: BoxDecoration(color: bg, borderRadius: BorderRadius.circular(6)),
        child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
          SizedBox(
            width: 18,
            child: Text(glyph,
                key: Key('a2ui-result-glyph-${c['id']}'),
                textAlign: TextAlign.center,
                style: TextStyle(fontWeight: FontWeight.w700, color: fg)),
          ),
          const SizedBox(width: 8),
          Expanded(child: Text(main, style: TextStyle(fontWeight: FontWeight.w600, color: k.fg))),
          if (tail.isNotEmpty) ...[
            const SizedBox(width: 8),
            Text(tail, style: TextStyle(fontSize: size * 0.88, color: k.fgMuted)),
          ],
        ]),
      ),
    );
  }
}

double _baseSize(BuildContext context) => DefaultTextStyle.of(context).style.fontSize ?? 15;

// ---------------------------------------------------------------------------------------------------------------
// 링크(카탈로그 v4)
// ---------------------------------------------------------------------------------------------------------------

/// 링크를 여는 길. 시험이 바꿔 끼운다 — 기본은 [a2uiOpenLink].
@visibleForTesting
Future<void> Function(BuildContext context, A2uiHref href)? a2uiLinkOpenerForTest;

/// 그리기 직전에 목적지를 **다시** 본 것만 연다: https → 시스템 브라우저(외부 앱),
/// `harkroom://message` → 앱 안 그 메시지, `harkroom://plan` → 계획판 시트.
Future<void> a2uiOpenLink(BuildContext context, A2uiHref href) async {
  final o = a2uiLinkOpenerForTest;
  if (o != null) return o(context, href);
  switch (href) {
    case A2uiHttpsHref():
      await launchUrl(Uri.parse(href.href), mode: LaunchMode.externalApplication);
    case A2uiMessageHref(:final messageId):
      await openMessageLink(context, messageId);
    case A2uiPlanHref(:final threadRootId, :final stepId):
      await openThreadPlanSheet(context, threadRootId, focusStepId: stepId);
  }
}

/// 글자 한 덩이(`text` 또는 v4 `spans`). B 틀([CardUiView])도 `spans` 를 이것으로 그린다 — 두 곳의 링크 규칙이 갈라지지 않게.
class A2uiText extends StatefulWidget {
  const A2uiText({super.key, required this.c});
  final Map c;

  @override
  State<A2uiText> createState() => _A2uiTextState();
}

class _A2uiTextState extends State<A2uiText> {
  final _recognizers = <TapGestureRecognizer>[];

  void _dropRecognizers() {
    for (final r in _recognizers) {
      r.dispose();
    }
    _recognizers.clear();
  }

  @override
  void dispose() {
    _dropRecognizers();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = widget.c;
    final k = context.tokens;
    final size = _baseSize(context);
    final style = switch (c['variant']) {
      'heading' => TextStyle(fontSize: size * 1.05, fontWeight: const FontWeight(650), color: k.fg),
      'caption' => TextStyle(fontSize: size * 0.88, color: k.fgMuted),
      _ => TextStyle(color: k.fg),
    };
    final spans = c['spans'] as List?;
    if (spans == null) {
      // 글자 그대로 — 마크다운·링크를 지나지 않는다.
      return Text(c['text'] as String, style: style);
    }
    // v4 spans: 조각마다 글자 그대로. href 가 다시 보기를 통과한 조각만 링크(밑줄 글자, 버튼 모양 아님).
    // https 면 목적지 host 를 바로 옆에 늘 보인다(보이는 글자와 목적지가 갈라지는 길을 막는다).
    _dropRecognizers();
    final children = <InlineSpan>[];
    for (final sp in spans.cast<Map>()) {
      final text = sp['text'] as String;
      final href = parseA2uiHref(sp['href']);
      if (href == null) {
        children.add(TextSpan(text: text));
        continue;
      }
      final r = TapGestureRecognizer()..onTap = () => unawaited(a2uiOpenLink(context, href));
      _recognizers.add(r);
      children.add(TextSpan(
        text: text,
        recognizer: r,
        style: TextStyle(color: k.link, decoration: TextDecoration.underline, decorationColor: k.link),
      ));
      if (href is A2uiHttpsHref) {
        children.add(TextSpan(
          // LRI…PDI 로 감싼다 — 같은 문단의 방향 글자가 host 표시를 뒤집지 못하게(검사기 label_chars 의 겹 방어).
          text: ' \u2066(${href.host})\u2069',
          style: TextStyle(fontSize: (style.fontSize ?? size) * 0.88, color: k.fgMuted),
        ));
      }
    }
    return Text.rich(TextSpan(children: children), style: style);
  }
}

/// 표의 링크 칸. 밑줄 글자 + https 면 목적지 host 를 다음 줄에 늘 보인다.
class _A2uiLinkCell extends StatelessWidget {
  const _A2uiLinkCell({required this.text, required this.href, required this.size, required this.textKey});
  final String text;
  final A2uiHref? href;
  final double size;
  final Key textKey;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final h = href;
    if (h == null) {
      return Text(text, key: textKey, style: TextStyle(fontSize: size, color: k.fg));
    }
    final host = h is A2uiHttpsHref ? h.host : null;
    final linkStyle =
        TextStyle(fontSize: size, color: k.link, decoration: TextDecoration.underline, decorationColor: k.link);
    return Semantics(
      link: true,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: () => unawaited(a2uiOpenLink(context, h)),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(text, key: textKey, style: linkStyle),
            if (host != null) Text('\u2066$host\u2069', style: TextStyle(fontSize: size * 0.85, color: k.fgMuted)),
          ],
        ),
      ),
    );
  }
}

const _trendGlyph = {'up': '▲', 'down': '▼', 'flat': '–'};

class _A2uiStat extends StatelessWidget {
  const _A2uiStat({required this.c});
  final Map c;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final size = _baseSize(context);
    final glyph = _trendGlyph[c['trend']];
    final delta = (c['delta'] as String?) ?? '';
    final unit = (c['unit'] as String?) ?? '';
    final label = c['label'] as String;
    final value = c['value'] as String;
    final trendWord = switch (c['trend']) {
      'up' => t.a2uiTrendUp,
      'down' => t.a2uiTrendDown,
      'flat' => t.a2uiTrendFlat,
      _ => '',
    };
    // 한 덩어리로 읽는다: 「평균 CI 시간, 11.4분, 1.2분 감소」 — trend 는 화살표가 아니라 말로.
    final spoken = [
      label,
      '$value$unit',
      if (delta.isNotEmpty || trendWord.isNotEmpty) [delta, trendWord].where((s) => s.isNotEmpty).join(' '),
    ].join(', ');
    const tabular = [FontFeature.tabularFigures()];
    final muted = TextStyle(fontSize: size * 0.88, color: k.fgMuted, fontFeatures: tabular);
    final valueSize = size * 1.6;
    return Semantics(
      container: true,
      label: spoken,
      excludeSemantics: true,
      child: Container(
        key: Key('a2ui-stat-${c['id']}'),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
        decoration: BoxDecoration(
          color: k.surface,
          border: Border.all(color: k.borderStrong),
          borderRadius: BorderRadius.circular(6),
        ),
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: muted),
          Text.rich(
            TextSpan(children: [
              TextSpan(text: value),
              if (unit.isNotEmpty)
                TextSpan(
                  text: ' $unit',
                  style: TextStyle(fontSize: valueSize * 0.55, fontWeight: FontWeight.w500, color: k.fgMuted),
                ),
            ]),
            key: Key('a2ui-stat-value-${c['id']}'),
            style: TextStyle(
                fontSize: valueSize, fontWeight: const FontWeight(650), height: 1.25, color: k.fg, fontFeatures: tabular),
          ),
          if (glyph != null || delta.isNotEmpty)
            Text([?glyph, if (delta.isNotEmpty) delta].join(' '),
                key: Key('a2ui-stat-delta-${c['id']}'), style: muted),
        ]),
      ),
    );
  }
}

/// 표. 20행 넘으면 접고 「나머지 N행 보기」, 0행이면 표 안 한 칸 「행 없음」. 넓으면 카드 안에서 가로로 민다.
class A2uiTable extends StatefulWidget {
  const A2uiTable({super.key, required this.c});
  final Map c;
  static const fold = 20;

  @override
  State<A2uiTable> createState() => _A2uiTableState();
}

class _A2uiTableState extends State<A2uiTable> {
  bool _open = false;

  /// 카드 폭을 넘쳐 가로로 밀 수 있고 아직 오른쪽 끝이 아니면 true — 오른쪽 끝에 넘침 그늘을 둔다(12-02 mock2 T3).
  final _h = ScrollController();
  bool _more = false;

  @override
  void initState() {
    super.initState();
    _h.addListener(_sync);
  }

  @override
  void dispose() {
    _h.dispose();
    super.dispose();
  }

  void _sync() {
    if (!mounted || !_h.hasClients) return;
    final p = _h.position;
    final more = p.hasContentDimensions && p.maxScrollExtent - p.pixels > 1;
    if (more != _more) setState(() => _more = more);
  }

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final size = _baseSize(context);
    final c = widget.c;
    // 칸 읽기는 `is` 확인 뒤에만 — checkUi 가 먼저 거르지만, build 안의 `as` 실패는 _safeNode 가 못 잡고 ErrorWidget 이 된다
    // (#2669 security nit). 모양이 틀린 칸은 빈 칸으로 그린다.
    final cols = [for (final v in (c['columns'] is List ? c['columns'] as List : const [])) v is String ? v : ''];
    final rows = [for (final r in (c['rows'] is List ? c['rows'] as List : const [])) if (r is List) r];
    final shown = _open || rows.length <= A2uiTable.fold ? rows : rows.sublist(0, A2uiTable.fold);
    final caption = c['caption'] is String ? c['caption'] as String : null;
    Object? at(List r, int i) => i < r.length ? r[i] : null;
    final cellSize = size * 0.95;
    Widget cell(Object? v, {bool head = false, bool right = false, required Key key}) {
      if (v is Map) {
        final text = v['text'];
        return Padding(
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
          child: _A2uiLinkCell(text: text is String ? text : '', href: parseA2uiHref(v['href']), size: cellSize, textKey: key),
        );
      }
      final isNum = v is num;
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
        child: Text(
          isNum ? _num(v) : (v is String ? v : ''),
          key: key,
          textAlign: isNum || right ? TextAlign.right : TextAlign.left,
          softWrap: !isNum,
          style: TextStyle(
            fontSize: cellSize,
            color: k.fg,
            fontWeight: head ? FontWeight.w600 : null,
            fontFeatures: isNum ? const [FontFeature.tabularFigures()] : null,
          ),
        ),
      );
    }

    final id = c['id'];
    final line = BorderSide(color: k.borderStrong);
    // 글 열(숫자·링크 칸만 있지 않은 열)은 줄어들 수 있다 — 표가 카드 폭을 넘으면 글 열이 먼저 좁아져 줄바꿈된다([_FitTable]).
    final textCols = <int>{
      for (var i = 0; i < cols.length; i++)
        if (rows.isEmpty || rows.any((r) => at(r, i) is String)) i,
    };
    // 값이 모두 숫자인 열은 머리 칸도 오른쪽에 붙인다 — 머리만 왼쪽이면 눈이 칸마다 흔들린다(12-02 designer iOS nit 5).
    final numCols = <int>{
      for (var i = 0; i < cols.length; i++)
        if (rows.isNotEmpty && rows.every((r) => at(r, i) is num)) i,
    };
    final table = Table(
      defaultColumnWidth: const IntrinsicColumnWidth(),
      columnWidths: {
        for (final i in textCols) i: const _WrapColumnWidth(),
        // 숫자 열은 머리가 길면 숫자 폭에 맞춰 여러 줄로 접혔다(「크기(바이트)」 3줄, 12-02 designer iOS n2) —
        // 넘쳐 가장 좁은 폭으로 둘 때도 머리는 한 줄 폭([_minNumCol]~[_maxNumCol])까지는 한 줄로 둔다.
        for (final i in numCols) i: const _NumColumnWidth(),
      },
      border: TableBorder.all(color: k.borderStrong),
      children: [
        TableRow(
          decoration: BoxDecoration(color: k.surfaceSunken),
          // 머리 칸은 세로 가운데 — 기본 top 이면 한글·라틴 머리의 줄 높이 차이가 2~3px 어긋나 보였다(12-02 designer iOS nit 3).
          children: [
            for (var i = 0; i < cols.length; i++)
              TableCell(
                verticalAlignment: TableCellVerticalAlignment.middle,
                child: Align(
                  alignment: numCols.contains(i) ? Alignment.centerRight : Alignment.centerLeft,
                  child: cell(cols[i], head: true, right: numCols.contains(i), key: Key('a2ui-th-$id-$i')),
                ),
              ),
          ],
        ),
        for (var r = 0; r < shown.length; r++)
          TableRow(children: [
            for (var i = 0; i < cols.length; i++)
              Align(
                alignment: at(shown[r], i) is num ? Alignment.centerRight : Alignment.centerLeft,
                child: cell(at(shown[r], i), key: Key('a2ui-td-$id-$r-$i')),
              ),
          ]),
      ],
    );
    // 0행이면 머리줄 아래에 표 폭 그대로 한 칸 — Table 에 colspan 이 없어 같은 폭 상자를 잇는다.
    final body = rows.isEmpty
        ? IntrinsicWidth(
            child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
              table,
              Container(
                decoration: BoxDecoration(border: Border(left: line, right: line, bottom: line)),
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
                child: Text(t.a2uiNoRows,
                    key: const Key('a2ui-no-rows'),
                    textAlign: TextAlign.center,
                    style: TextStyle(fontSize: cellSize, color: k.fgMuted)),
              ),
            ]),
          )
        : table;
    return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
      if (caption != null && caption.isNotEmpty)
        Padding(
          padding: const EdgeInsets.only(bottom: 4),
          child: Text(caption, key: Key('a2ui-caption-$id'), style: TextStyle(fontSize: size * 0.88, color: k.fgMuted)),
        ),
      LayoutBuilder(builder: (context, box) {
        // 폭이 바뀌면 넘침도 다시 본다(첫 그림 포함 — 그 뒤에야 내용 폭을 안다).
        WidgetsBinding.instance.addPostFrameCallback((_) => _sync());
        final scroll = NotificationListener<ScrollMetricsNotification>(
          onNotification: (_) {
            WidgetsBinding.instance.addPostFrameCallback((_) => _sync());
            return false;
          },
          child: SingleChildScrollView(
            key: Key('a2ui-table-scroll-$id'),
            controller: _h,
            scrollDirection: Axis.horizontal,
            child: _FitTable(maxWidth: box.maxWidth, child: body),
          ),
        );
        return Stack(children: [
          scroll,
          if (_more)
            Positioned(
              right: 0,
              top: 0,
              bottom: 0,
              child: IgnorePointer(
                child: Container(
                  key: Key('a2ui-table-overflow-$id'),
                  width: 16,
                  decoration: BoxDecoration(
                    gradient: LinearGradient(colors: [k.fg.withValues(alpha: 0), k.fg.withValues(alpha: 0.12)]),
                  ),
                ),
              ),
            ),
        ]);
      }),
      if (!_open && rows.length > A2uiTable.fold)
        Padding(
          padding: const EdgeInsets.only(top: 6),
          child: GestureDetector(
            key: const Key('a2ui-more-rows'),
            behavior: HitTestBehavior.opaque,
            onTap: () => setState(() => _open = true),
            child: Semantics(
              button: true,
              child: Text(t.a2uiMoreRows(rows.length - A2uiTable.fold),
                  style: TextStyle(fontSize: size * 0.9, color: k.link)),
            ),
          ),
        ),
    ]);
  }
}

/// 글 열의 폭: 내용 폭까지 쓰되, 표가 넘치면 줄어든다(flex). 줄어도 [_minTextCol] 아래로는 안 간다(내용이 그보다
/// 짧으면 내용 폭, 끊을 수 없는 낱말이 더 길면 그 낱말 폭).
class _WrapColumnWidth extends TableColumnWidth {
  const _WrapColumnWidth();

  @override
  double minIntrinsicWidth(Iterable<RenderBox> cells, double containerWidth) {
    var lo = 0.0, hi = 0.0;
    for (final c in cells) {
      lo = math.max(lo, c.getMinIntrinsicWidth(double.infinity));
      hi = math.max(hi, c.getMaxIntrinsicWidth(double.infinity));
    }
    return math.min(hi, math.max(lo, _minTextCol));
  }

  @override
  double maxIntrinsicWidth(Iterable<RenderBox> cells, double containerWidth) {
    var hi = 0.0;
    for (final c in cells) {
      hi = math.max(hi, c.getMaxIntrinsicWidth(double.infinity));
    }
    return hi;
  }

  @override
  double? flex(Iterable<RenderBox> cells) => 1;
}

/// 숫자 열의 폭: 내용 폭 그대로(줄지 않는다). 다만 가장 좁은 폭을 물으면 머리 낱말 폭이 아니라 머리 한 줄 폭을
/// [_minNumCol]~[_maxNumCol] 로 자른 값(내용이 그보다 짧으면 내용 폭)까지는 지킨다 — 표가 넘쳐 [_FitTable] 이 가장 좁은
/// 폭을 고를 때 긴 머리가 접히지 않게. 숫자 칸은 줄바꿈하지 않으므로 칸들의 한 줄 폭 중 가장 넓은 것이 곧 머리 한 줄 폭
/// 이거나 가장 긴 숫자 폭이다(숫자는 [lo] 로 따로 지켜진다).
/// 글 열 최소([_minTextCol])와 같은 96 이면 「응답 시간(밀리초)」 같은 머리가 2줄로 접혔다(12-02 designer n1).
class _NumColumnWidth extends TableColumnWidth {
  const _NumColumnWidth();

  @override
  double minIntrinsicWidth(Iterable<RenderBox> cells, double containerWidth) {
    var lo = 0.0, hi = 0.0;
    for (final c in cells) {
      lo = math.max(lo, c.getMinIntrinsicWidth(double.infinity));
      hi = math.max(hi, c.getMaxIntrinsicWidth(double.infinity));
    }
    return math.min(hi, math.max(lo, hi.clamp(_minNumCol, _maxNumCol)));
  }

  @override
  double maxIntrinsicWidth(Iterable<RenderBox> cells, double containerWidth) {
    var hi = 0.0;
    for (final c in cells) {
      hi = math.max(hi, c.getMaxIntrinsicWidth(double.infinity));
    }
    return hi;
  }
}

const _minTextCol = 96.0;

/// 숫자 열이 넘친 표에서 머리를 한 줄로 지키는 폭의 아래·위(칸 안쪽 여백 포함). 위를 넘는 머리는 접힌다(의도) —
/// 숫자 열 하나가 250pt 카드 안쪽의 절반 넘게 먹지 않게.
const _minNumCol = 96.0;
const _maxNumCol = 140.0;

/// 표 폭 정하기: 내용 폭이 [maxWidth] 안이면 그대로, 넘치면 [maxWidth] 로 맞춰 글 열([_WrapColumnWidth])을 줄바꿈시킨다.
/// 글 열이 다 줄어도 못 들어가면(열이 많거나 숫자 열이 넓다) 가장 좁은 폭으로 두고 가로로 민다.
class _FitTable extends SingleChildRenderObjectWidget {
  const _FitTable({required this.maxWidth, required super.child});
  final double maxWidth;

  @override
  RenderObject createRenderObject(BuildContext context) => _RenderFitTable(maxWidth);

  @override
  void updateRenderObject(BuildContext context, _RenderFitTable r) => r.maxWidth = maxWidth;
}

class _RenderFitTable extends RenderProxyBox {
  _RenderFitTable(this._maxWidth);
  double _maxWidth;
  set maxWidth(double v) {
    if (v == _maxWidth) return;
    _maxWidth = v;
    markNeedsLayout();
  }

  double _width() {
    final natural = child!.getMaxIntrinsicWidth(double.infinity);
    if (!_maxWidth.isFinite || natural <= _maxWidth) return natural;
    return math.max(_maxWidth, child!.getMinIntrinsicWidth(double.infinity));
  }

  @override
  void performLayout() {
    final c = child;
    if (c == null) {
      size = constraints.smallest;
      return;
    }
    c.layout(BoxConstraints.tightFor(width: _width()).enforce(constraints.loosen()), parentUsesSize: true);
    size = constraints.constrain(c.size);
  }
}

String _num(num v) => v is int || v == v.roundToDouble() && v.abs() < 1e15 ? v.toInt().toString() : v.toString();

/// 그림이 실린 글을 보낸 계정의 표시 이름(v9 Modal 머리). 모르면 null — 「에이전트가 보낸 창」.
String? a2uiAuthorName(BuildContext context) {
  final m = A2uiMessageScope.maybeOf(context)?.message;
  final app = context.getInheritedWidgetOfExactType<AppScope>()?.notifier;
  if (m == null || app == null || !app.accounts.containsKey(m.authorId)) return null;
  return app.displayNameOf(m.authorId);
}
