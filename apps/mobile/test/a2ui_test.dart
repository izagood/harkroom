import 'dart:convert';
import 'dart:io';

import 'package:a2ui_core/a2ui_core.dart';
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/a2ui/a2ui_v9.dart';
import 'package:harkroom/a2ui/card_ui_view.dart' show cardAgentDrawable, cardUsesV10;
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/tokens.dart';

/// 계약 표(`packages/shared/a2ui/cases.json`)를 그대로 읽는다 — TS·서버와 같은 표.
final List<Map<String, Object?>> cases = () {
  final d = jsonDecode(File('../../packages/shared/a2ui/cases.json').readAsStringSync()) as Map;
  return (d['cases'] as List).cast<Map<String, Object?>>();
}();

Widget _host(Widget child, {String locale = 'ko'}) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(strings: stringsFor(locale), child: Scaffold(body: SingleChildScrollView(child: child))),
    );

List<Object?> _ui(List<Map<String, Object?>> components) => [
      {'version': '1.0', 'createSurface': {'surfaceId': 's', 'catalogId': harkroomA2uiCatalogId}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 's', 'components': components}},
    ];

void main() {
  // R5 security 조건 10: 시스템 줄은 `ui` 가 실려 와도 그리지 않는다(데스크톱 `!isSystem` 과 같다).
  test('시스템 줄에는 그림을 그리지 않는다 — 사람·에이전트 글만', () {
    MessageRow row(MessageKind kind, List<Object?>? ui) => MessageRow(
          id: 'm1', seq: 1, channelId: 'c1', threadRootId: null, authorId: 'a1', body: 'b',
          kind: kind, meta: const {}, createdAt: DateTime.utc(2026, 12, 1), editedAt: null,
          reactions: const [], attachments: const [], replyCount: null, ui: ui,
        );
    final ui = _ui([{'id': 'root', 'component': 'Text', 'text': 'x'}]);
    expect(showsMessageUi(row(MessageKind.user, ui)), isTrue);
    expect(showsMessageUi(row(MessageKind.system, ui)), isFalse);
    expect(showsMessageUi(row(MessageKind.user, null)), isFalse);
  });

  // R5 카드 통합 B Q0 — security B5①: 누름 길 표가 shared 파일과 같고, 표에 없는 쌍은 null(아무것도 안 함).
  test('누름 길 표가 press-routes.json 과 같다', () {
    final p = jsonDecode(File('../../packages/shared/a2ui/press-routes.json').readAsStringSync()) as Map;
    final rows = [for (final r in p['routes'] as List) ((r as Map)['origin'], r['component'], r['route'])];
    expect(rows, a2uiPressRoutes);
    final grants = [for (final g in p['grantRoutes'] as List) ((g as Map)['grant'], g['route'])];
    expect(grants, a2uiGrantRoutes);
    for (final c in (p['cases'] as List).cast<Map>()) {
      expect(a2uiPressRoute(c['origin'] as String, c['component'] as String), c['route'], reason: '$c');
    }
  });

  test('카탈로그 목록·에이전트 층이 스키마와 같다(B1)', () {
    final s = jsonDecode(File('../../packages/shared/a2ui/catalog.schema.json').readAsStringSync()) as Map;
    expect((s['x-harkroom-catalog'] as Map)['components'], harkroomA2uiCatalogComponents);
    expect((s['x-harkroom-tiers'] as Map)['agent'], harkroomA2uiComponents);
    for (final n in harkroomA2uiCatalogComponents.where((n) => !harkroomA2uiComponents.contains(n))) {
      final c = cases.firstWhere((x) => x['name'] == 'agent-refuses-${n.toLowerCase()}');
      expect(checkUi(c['ui']).code, 'unsupported', reason: n);
    }
  });

  test('v5 Checklist — 에이전트 층 7개, 서버 층에는 없다, 누름 길·누르는 컴포넌트 아님', () {
    expect(harkroomA2uiComponents, [
      'Column', 'Text', 'Table', 'Stat', 'Button', 'ChoicePicker', 'Checklist', 'Row', 'Divider', 'Card', 'Image',
      'List', 'Tabs', 'Modal', 'Icon', 'Video', 'AudioPlayer', // v9
      'CheckBox', 'TextField', 'DateTimeInput', 'Slider', // v10
    ]);
    expect(a2uiTiers['server_choice'], isNot(contains('Checklist')));
    expect(a2uiTiers['server_grant'], isNot(contains('Checklist')));
    expect(harkroomA2uiActionComponents, isNot(contains('Checklist')));
    expect(a2uiPressRoute('agent', 'Checklist'), isNull);
    // 같은 그림 안 Button 10개 + Checklist 는 too_many_actions 가 아니다.
    final ui = _ui([
      {'id': 'root', 'component': 'Column', 'children': [for (var i = 0; i < 10; i++) 'b$i', 'c']},
      for (var i = 0; i < 10; i++) {'id': 'b$i', 'component': 'Button', 'label': 'B$i', 'value': 'v$i'},
      {'id': 'c', 'component': 'Checklist', 'items': [{'id': 'a', 'label': 'A'}]},
    ]);
    expect(checkUi(ui).ok, isTrue);
    final dup = checkUi(_ui([
      {'id': 'root', 'component': 'Checklist', 'items': [{'id': 'a', 'label': 'A'}, {'id': 'a', 'label': 'B'}]},
    ]));
    expect((dup.code, dup.id), ('duplicate_option', 'root'));
  });

  test('v10 — 서버 층 답 상자 TextField 는 바인딩 없이 지나고, 에이전트 층은 value {path} 필수', () {
    final ask = _ui([
      {'id': 'root', 'component': 'Column', 'children': ['tf']},
      {'id': 'tf', 'component': 'TextField', 'label': 'Answer'},
    ]);
    expect(checkUiForTier(ask, 'server_choice').ok, isTrue);
    final r = checkUi(ask);
    expect((r.code, r.id), ('bad_binding', 'tf'));
    final bound = _ui([
      {'id': 'root', 'component': 'Column', 'children': ['tf']},
      {'id': 'tf', 'component': 'TextField', 'label': 'Answer', 'value': {'path': '/a'}},
    ]);
    expect(checkUi(bound).ok, isTrue);
  });

  test('v10 — B 틀은 바인딩·함수 쓰는 Text·Button 을 그리지 않는다(R2m 전)', () {
    expect(cardUsesV10({'component': 'Text', 'text': 'x'}), isFalse);
    expect(cardUsesV10({'component': 'Text', 'text': {'path': '/a'}}), isTrue);
    expect(cardUsesV10({'component': 'Button', 'label': 'B', 'value': 'v'}), isFalse);
    expect(cardUsesV10({'component': 'Button', 'label': 'B', 'action': {}}), isTrue);
    expect(cardUsesV10({'component': 'Button', 'label': 'B', 'value': 'v', 'context': {}}), isTrue);
  });

  test('cases.json 표가 Dart 검증기와 맞다(코드까지)', () {
    expect(cases, isNotEmpty);
    for (final c in cases) {
      final r = checkUi(c['ui']);
      expect(r.ok, c['valid'], reason: c['name'] as String);
      if (c['valid'] != true) expect(r.code, c['code'], reason: c['name'] as String);
    }
  });

  for (final c in cases) {
    testWidgets('case ${c['name']} — ${c['valid'] == true ? '그린다' : '점선 한 줄'}', (tester) async {
      await tester.pumpWidget(_host(A2uiView(ui: c['ui'])));
      expect(tester.takeException(), isNull);
      // v2 누르는 컴포넌트(actions=true)는 이 앱이 아직 그리지 않는다(R5 P5 전) — 모르는 컴포넌트 점선 상자다.
      // v9 처럼 계약이 렌더러보다 먼저 는 컴포넌트도 이 앱이 그리기 전까지는 이름을 대는 점선 상자다.
      if (c['valid'] == true && c['actions'] != true && !_usesUndrawable(c) && !_hasPress(c)) {
        expect(find.byKey(const Key('a2ui-rejected')), findsNothing);
        expect(find.byKey(const Key('a2ui-card')), findsOneWidget);
      } else {
        expect(find.byKey(const Key('a2ui-rejected')), findsOneWidget);
        expect(find.byKey(const Key('a2ui-card')), findsNothing);
        // 원문 JSON 이 새지 않는다.
        expect(find.textContaining('{'), findsNothing);
        expect(find.textContaining('component'), findsNothing);
      }
    });
  }

  testWidgets('잇달은 Stat 형제는 두 칸 타일로 묶인다', (tester) async {
    await tester.pumpWidget(_host(A2uiView(
      ui: _ui([
        {'id': 'root', 'component': 'Column', 'children': ['a', 'b', 'c', 't']},
        {'id': 'a', 'component': 'Stat', 'label': 'A', 'value': '1', 'trend': 'up', 'delta': '+1'},
        {'id': 'b', 'component': 'Stat', 'label': 'B', 'value': '2'},
        {'id': 'c', 'component': 'Stat', 'label': 'C', 'value': '3'},
        {'id': 't', 'component': 'Text', 'text': 'tail'},
      ]),
    )));
    expect(find.byKey(const Key('a2ui-stat-grid')), findsOneWidget);
    final a = tester.getTopLeft(find.byKey(const Key('a2ui-stat-a')));
    final b = tester.getTopLeft(find.byKey(const Key('a2ui-stat-b')));
    final c = tester.getTopLeft(find.byKey(const Key('a2ui-stat-c')));
    expect(a.dy, b.dy);
    expect(b.dx, greaterThan(a.dx));
    expect(c.dx, a.dx);
    expect(c.dy, greaterThan(a.dy));
    expect(find.text('▲ +1'), findsOneWidget);
    // trend 는 색 없이 muted — 화살표에 초록·빨강을 쓰지 않는다.
    final delta = tester.widget<Text>(find.byKey(const Key('a2ui-stat-delta-a')));
    final ctx = tester.element(find.byKey(const Key('a2ui-stat-a')));
    expect(delta.style!.color, ctx.tokens.fgMuted);
    // 읽어 줄 때는 화살표가 아니라 말로.
    expect(find.bySemanticsLabel('A, 1, +1 증가'), findsOneWidget);
  });

  testWidgets('Text 사이에 끊긴 Stat 은 따로 묶이고, 외톨이 Stat 도 타일 한 칸', (tester) async {
    await tester.pumpWidget(_host(A2uiView(
      ui: _ui([
        {'id': 'root', 'component': 'Column', 'children': ['a', 't', 'b']},
        {'id': 'a', 'component': 'Stat', 'label': 'A', 'value': '1'},
        {'id': 't', 'component': 'Text', 'text': 'mid'},
        {'id': 'b', 'component': 'Stat', 'label': 'B', 'value': '2'},
      ]),
    )));
    expect(find.byKey(const Key('a2ui-stat-grid')), findsNWidgets(2));
    await tester.pumpWidget(_host(A2uiView(
      ui: _ui([
        {'id': 'root', 'component': 'Stat', 'label': 'R', 'value': '9', 'unit': '%'},
      ]),
    )));
    expect(find.byKey(const Key('a2ui-stat-grid')), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  // P4 보고 성격: 판정 표(cases.json `shapes`)를 데스크톱과 같이 읽는다.
  final shapes = (jsonDecode(File('../../packages/shared/a2ui/cases.json').readAsStringSync()) as Map)['shapes'] as Map;

  test('a2uiShapeOf: cases.json shapes.items 와 같다', () {
    final items = (shapes['items'] as List).cast<Map>();
    expect(items, isNotEmpty);
    for (final it in items) {
      expect(a2uiShapeOf(it['component'] as Map).name, it['shape'], reason: it['name'] as String);
    }
  });

  test('groupA2uiShapes: cases.json shapes.runs 와 같다(이어진 같은 성격만 한 덩이, text 는 늘 따로)', () {
    for (final r in (shapes['runs'] as List).cast<Map>()) {
      final got = groupA2uiShapes([
        for (final n in (r['children'] as List).cast<String>()) A2uiShape.values.byName(n),
      ]);
      expect([for (final b in got) [b.shape.name, b.indexes.length]], r['blocks'], reason: r['name'] as String);
    }
  });

  testWidgets('P4: 글 값 Stat 은 목록 줄+배지, ☐ 는 할 일 상자, ✅ 는 결과 줄 — 큰 글씨 타일은 숫자만', (tester) async {
    await tester.pumpWidget(_host(A2uiView(
      ui: _ui([
        {'id': 'root', 'component': 'Column', 'children': ['r', 'w', 't1', 't2', 'm', 's1', 's2', 'x']},
        {'id': 'r', 'component': 'Text', 'text': '✅ #2677 머지 · 22:31'},
        {'id': 'w', 'component': 'Text', 'text': '⚠️ rebase 필요'},
        {'id': 't1', 'component': 'Text', 'text': '☐ 머지 승인 — 카드 위'},
        {'id': 't2', 'component': 'Text', 'text': '☐ 캡처 확인'},
        {'id': 'm', 'component': 'Stat', 'label': '올라온 PR', 'value': '2/3', 'delta': 'P3 아직'},
        {'id': 's1', 'component': 'Stat', 'label': 'P1 · 줄 키', 'value': '#2677', 'delta': 'CI 10/11', 'trend': 'up'},
        {'id': 's2', 'component': 'Stat', 'label': '소유자 할 일', 'value': '없음'},
        {'id': 'x', 'component': 'Text', 'text': '원인은 줄 키다'},
      ]),
    )));
    expect(tester.takeException(), isNull);
    // 숫자만 타일.
    expect(find.byKey(const Key('a2ui-stat-grid')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-stat-m')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-stat-s1')), findsNothing);
    // 글 값은 한 목록, 값은 작은 배지, trend 기호 없음.
    expect(find.byKey(const Key('a2ui-status-list')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-status-badge-s1')), findsOneWidget);
    final badge = tester.widget<Text>(
        find.descendant(of: find.byKey(const Key('a2ui-status-badge-s1')), matching: find.byType(Text)));
    expect(badge.style!.fontSize, lessThan(15));
    expect(find.textContaining('▲'), findsNothing);
    expect(find.byKey(const Key('a2ui-status-delta-s1')), findsOneWidget);
    // 할 일 상자 하나에 두 줄, 동작·이유가 갈린다.
    expect(find.byKey(const Key('a2ui-todo')), findsOneWidget);
    expect(find.text('할 일'), findsOneWidget);
    expect(find.text('머지 승인'), findsOneWidget);
    expect(find.text('카드 위'), findsOneWidget);
    expect(find.text('2'), findsOneWidget);
    // 결과 줄: 이모지 대신 기호, 마지막 「 · 」 뒤는 따로.
    expect(find.byKey(const Key('a2ui-results')), findsOneWidget);
    expect(find.text('#2677 머지'), findsOneWidget);
    expect(find.text('22:31'), findsOneWidget);
    expect(tester.widget<Text>(find.byKey(const Key('a2ui-result-glyph-r'))).data, '✓');
    expect(tester.widget<Text>(find.byKey(const Key('a2ui-result-glyph-w'))).data, '!');
    // 쓴 순서 유지: 결과 → 할 일 → 타일 → 목록 → 글.
    double y(String k) => tester.getTopLeft(find.byKey(Key(k))).dy;
    expect(y('a2ui-results'), lessThan(y('a2ui-todo')));
    expect(y('a2ui-todo'), lessThan(y('a2ui-stat-grid')));
    expect(y('a2ui-stat-grid'), lessThan(y('a2ui-status-list')));
    expect(tester.getTopLeft(find.text('원인은 줄 키다')).dy, greaterThan(y('a2ui-status-list')));
  });

  testWidgets('P4: 뿌리 하나짜리 글 값 Stat·할 일·결과도 덩이 모양', (tester) async {
    await tester.pumpWidget(_host(A2uiView(ui: _ui([
      {'id': 'root', 'component': 'Stat', 'label': '상태', 'value': '검토 중'},
    ]))));
    expect(find.byKey(const Key('a2ui-status-list')), findsOneWidget);
    await tester.pumpWidget(_host(A2uiView(ui: _ui([
      {'id': 'root', 'component': 'Text', 'text': '☐ 머지 승인'},
    ]))));
    expect(find.byKey(const Key('a2ui-todo')), findsOneWidget);
    await tester.pumpWidget(_host(A2uiView(ui: _ui([
      {'id': 'root', 'component': 'Text', 'text': '❌ build-ios 실패 · a1b2c3d'},
    ]))));
    expect(find.byKey(const Key('a2ui-results')), findsOneWidget);
    expect(tester.widget<Text>(find.byKey(const Key('a2ui-result-glyph-root'))).data, '✕');
    expect(tester.takeException(), isNull);
  });

  testWidgets('거절: 모르는 컴포넌트는 이름을 대고, 구조 실패는 「올바르지 않습니다」', (tester) async {
    final unknown = _ui([
      {'id': 'root', 'component': 'Column', 'children': ['h', 'ch']},
      {'id': 'h', 'component': 'Text', 'text': '응답 시간', 'variant': 'heading'},
      {'id': 'ch', 'component': 'Chart', 'series': <Object?>[]},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: unknown)));
    expect(find.byKey(const Key('a2ui-card')), findsNothing);
    expect(find.text('응답 시간'), findsNothing); // 부분 렌더 없음
    final rich = tester.widget<Text>(find.byKey(const Key('a2ui-rejected-text')));
    expect(rich.textSpan!.toPlainText(),
        '이 그림은 표시할 수 없습니다 · Chart — 이 앱이 모르는 컴포넌트입니다. 앱을 업데이트하면 보일 수 있습니다.');
    await tester.pumpWidget(_host(A2uiView(ui: unknown), locale: 'en'));
    expect(tester.widget<Text>(find.byKey(const Key('a2ui-rejected-text'))).textSpan!.toPlainText(),
        "This picture can't be shown · Chart — a component this app doesn't know. Updating the app may show it.");
    // 뿌리 없는 그림(구조 실패)
    await tester.pumpWidget(_host(A2uiView(ui: _ui([
      {'id': 'x', 'component': 'Text', 'text': 'hi'},
    ]))));
    expect(tester.widget<Text>(find.byKey(const Key('a2ui-rejected-text'))).textSpan!.toPlainText(),
        '이 그림은 표시할 수 없습니다 · 그림 데이터가 올바르지 않습니다');
    // 위험 색 없음
    final ctx = tester.element(find.byKey(const Key('a2ui-rejected')));
    expect(rich.textSpan!.style!.color, isNot(ctx.tokens.danger));
  });

  testWidgets('표: JSON 숫자만 오른쪽 정렬·고정폭 숫자, 글자는 왼쪽', (tester) async {
    await tester.pumpWidget(_host(A2uiView(
      ui: _ui([
        {'id': 'root', 'component': 'Table', 'columns': ['name', 'n'], 'rows': [['alpha', 12], ['42', 3.5]]},
      ]),
    )));
    Text cell(int r, int i) => tester.widget<Text>(find.byKey(Key('a2ui-td-root-$r-$i')));
    expect(cell(0, 0).textAlign, TextAlign.left);
    expect(cell(0, 1).textAlign, TextAlign.right);
    expect(cell(0, 1).style!.fontFeatures, contains(const FontFeature.tabularFigures()));
    // 숫자처럼 보이는 글자는 글자다.
    expect(cell(1, 0).textAlign, TextAlign.left);
    expect(cell(1, 1).data, '3.5');
  });

  testWidgets('표: 20행 넘으면 접고 「나머지 N행 보기」', (tester) async {
    await tester.pumpWidget(_host(A2uiView(
      ui: _ui([
        {
          'id': 'root',
          'component': 'Table',
          'columns': ['i'],
          'rows': [for (var i = 0; i < 25; i++) [i]],
        },
      ]),
    )));
    expect(find.byKey(const Key('a2ui-td-root-19-0')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-td-root-20-0')), findsNothing);
    expect(find.text('나머지 5행 보기'), findsOneWidget);
    await tester.ensureVisible(find.byKey(const Key('a2ui-more-rows')));
    await tester.tap(find.byKey(const Key('a2ui-more-rows')));
    await tester.pump();
    expect(find.byKey(const Key('a2ui-td-root-24-0')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-more-rows')), findsNothing);
  });

  testWidgets('표: 0행이면 「행 없음」(en: No rows)', (tester) async {
    final ui = _ui([
      {'id': 'root', 'component': 'Table', 'columns': ['a'], 'rows': <Object?>[]},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: ui)));
    expect(find.text('행 없음'), findsOneWidget);
    // 「행 없음」은 머리줄과 같은 폭의 표 안 한 칸이다.
    expect(tester.getSize(find.byKey(const Key('a2ui-no-rows'))).width,
        lessThanOrEqualTo(tester.getSize(find.byType(Table)).width));
    await tester.pumpWidget(_host(A2uiView(ui: ui), locale: 'en'));
    expect(find.text('No rows'), findsOneWidget);
  });
  // ---- 라이브러리(a2ui_flutter 0.5.0 / a2ui_core 0.9.0)를 거쳐 그린다 ----

  /// 라이브러리가 거절하는 accept 샘플. 샘플을 고치지 않고 여기 이름과 까닭을 적어 눈에 보이게 둔다.
  /// 지금은 없다 — 생기면 `name: 라이브러리 까닭` 을 넣는다.
  const knownLibraryMismatches = <String, String>{};

  for (final c in cases.where((c) => c['valid'] == true && c['actions'] != true && !_usesUndrawable(c) && !_hasPress(c))) {
    final name = c['name'] as String;
    testWidgets('accept $name — 라이브러리 표면으로 그린다', (tester) async {
      final lib = feedA2uiLibrary(c['ui']);
      addTearDown(lib.dispose);
      if (knownLibraryMismatches.containsKey(name)) {
        expect(lib.ok, isFalse, reason: '알려진 불일치가 풀렸다면 목록에서 지운다: $name');
        return;
      }
      expect(lib.ok, isTrue, reason: '$name: ${lib.reason}');
      await tester.pumpWidget(_host(A2uiView(ui: c['ui'])));
      await tester.pump();
      expect(tester.takeException(), isNull);
      expect(find.byKey(const Key('a2ui-rejected')), findsNothing);
      expect(find.byType(A2uiSurface), findsOneWidget);
      // 뿌리 노드까지 실제로 그려졌다(빈 표면이 아니다). v8 Image 만 있는 그림은 글자 대신 그림 상자다.
      expect(
        find.descendant(
          of: find.byType(A2uiSurface),
          matching: find.byWidgetPredicate(
            (w) =>
                w is Text ||
                // v9 — 글자 없이 아이콘·영상·소리 상자만 있는 그림.
                w is A2uiIcon ||
                w is A2uiVideo ||
                w is A2uiAudio ||
                (w.key is ValueKey<String> && (w.key as ValueKey<String>).value.startsWith('a2ui-image-')),
          ),
        ),
        findsWidgets,
      );
    });
  }

  // 카탈로그 v2 버튼(R5): 검증기는 받지만 이 앱은 아직 그리지 않는다(P5 전) — 이름을 대는 점선 상자, 원문 없음.
  for (final c in cases.where((c) => c['valid'] == true && c['actions'] == true)) {
    testWidgets('v2 ${c['name']} — 검증은 지나고, 그리기는 점선 상자', (tester) async {
      expect(checkUi(c['ui']).ok, isTrue);
      await tester.pumpWidget(_host(A2uiView(ui: c['ui'])));
      await tester.pump();
      expect(tester.takeException(), isNull);
      expect(find.byKey(const Key('a2ui-rejected')), findsOneWidget);
      expect(find.textContaining('{'), findsNothing);
    });
  }

  testWidgets('라이브러리가 거절하면(카탈로그에 없는 컴포넌트) 같은 점선 한 줄', (tester) async {
    final noTable = CatalogImplementation(
      id: harkroomA2uiCatalogId,
      protocolVersion: A2uiProtocolVersion.v1_0,
      components: harkroomA2uiLibraryCatalog.components.values.where((c) => c.name != 'Table').toList(),
    );
    final ui = _ui([
      {
        'id': 'root',
        'component': 'Column',
        'children': ['h', 't'],
      },
      {'id': 'h', 'component': 'Text', 'text': '보이면 안 된다'},
      {
        'id': 't',
        'component': 'Table',
        'columns': ['a'],
        'rows': <Object?>[],
      },
    ]);
    expect(checkUi(ui).ok, isTrue); // 우리 문은 통과한다 — 거절은 라이브러리 몫.
    final lib = feedA2uiLibrary(ui, catalog: noTable);
    expect(lib.ok, isFalse);
    expect(lib.reason, isNotNull);
    await tester.pumpWidget(_host(A2uiView(ui: ui, catalog: noTable)));
    await tester.pump();
    expect(find.byKey(const Key('a2ui-rejected')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-card')), findsNothing);
    expect(find.text('보이면 안 된다'), findsNothing);
    expect(find.textContaining('{'), findsNothing);
  });

  testWidgets('라이브러리 빌더가 던지면 같은 점선 한 줄(부분 렌더 없음)', (tester) async {
    final throwing = CatalogImplementation(
      id: harkroomA2uiCatalogId,
      protocolVersion: A2uiProtocolVersion.v1_0,
      components: [
        for (final c in harkroomA2uiLibraryCatalog.components.values)
          if (c.name == 'Stat')
            ComponentImplementation(
              name: 'Stat',
              schema: c.schema,
              builder: (context, node, props, buildChild) => throw StateError('boom'),
            )
          else
            c,
      ],
    );
    final ui = _ui([
      {
        'id': 'root',
        'component': 'Column',
        'children': ['h', 's'],
      },
      {'id': 'h', 'component': 'Text', 'text': '머리'},
      {'id': 's', 'component': 'Stat', 'label': 'A', 'value': '1'},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: ui, catalog: throwing)));
    tester.takeException(); // 던진 예외는 거절 상자로 바뀐다
    await tester.pump();
    expect(find.byKey(const Key('a2ui-rejected')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-card')), findsNothing);
    expect(find.text('머리'), findsNothing);
    expect(
      tester.widget<Text>(find.byKey(const Key('a2ui-rejected-text'))).textSpan!.toPlainText(),
      '이 그림은 표시할 수 없습니다 · 그림 데이터가 올바르지 않습니다',
    );
  });

  // 카탈로그 v4 링크 -------------------------------------------------------------------------------------------
  group('v4 링크', () {
    const mid = 'abcdef12-2222-4333-8444-555555555555';
    tearDown(() => a2uiLinkOpenerForTest = null);

    test('parseA2uiHref — 허용 둘·나머지 거절', () {
      expect(parseA2uiHref('https://example.com/a?b#c'), isA<A2uiHttpsHref>().having((h) => h.host, 'host', 'example.com'));
      expect(parseA2uiHref('harkroom://message/$mid'), isA<A2uiMessageHref>());
      expect(parseA2uiHref('harkroom://plan/$mid/s3'), isA<A2uiPlanHref>().having((h) => h.stepId, 'step', 's3'));
      for (final bad in [
        'javascript:alert(1)', 'http://example.com', 'data:text/html,x', 'file:///etc/passwd',
        'https://good.example.com@evil.example.net/', 'https://', 'harkroom://channel/$mid', 'harkroom://message/${mid.toUpperCase()}',
        'https://exa mple.com',
      ]) {
        expect(parseA2uiHref(bad), isNull, reason: bad);
      }
    });

    testWidgets('Text spans 링크를 누르면 그 목적지로 열고 host 를 옆에 보인다', (tester) async {
      final opened = <String>[];
      a2uiLinkOpenerForTest = (_, h) async => opened.add(h.href);
      await tester.pumpWidget(_host(A2uiView(ui: _ui([
        {'id': 'root', 'component': 'Text', 'spans': [
          {'text': '자세히: '},
          {'text': '문서', 'href': 'https://docs.example.com/x'},
        ]},
      ]))));
      await tester.pumpAndSettle();
      expect(find.textContaining('(docs.example.com)', findRichText: true), findsOneWidget);
      // host 는 LRI…PDI 로 격리한다 — 같은 문단의 방향 글자가 뒤집지 못하게(security #1 겹 방어).
      expect(find.textContaining('\u2066(docs.example.com)\u2069', findRichText: true), findsOneWidget);
      await tester.tapOnText(find.textRange.ofSubstring('문서'));
      expect(opened, ['https://docs.example.com/x']);
    });

    testWidgets('표 링크 칸을 누르면 harkroom 메시지로 간다', (tester) async {
      final opened = <A2uiHref>[];
      a2uiLinkOpenerForTest = (_, h) async => opened.add(h);
      await tester.pumpWidget(_host(A2uiView(ui: _ui([
        {'id': 'root', 'component': 'Table', 'columns': ['PR', '글'], 'rows': [
          ['#1', {'text': '보고', 'href': 'harkroom://message/$mid'}],
        ]},
      ]))));
      await tester.pumpAndSettle();
      await tester.tap(find.text('보고'));
      expect(opened.single, isA<A2uiMessageHref>().having((h) => h.messageId, 'id', mid));
    });

    testWidgets('스킴·모양이 틀린 링크는 그림 전체를 거절한다(schema·bad_link) — 누를 것이 없다', (tester) async {
      for (final href in ['javascript:alert(1)', 'https://a.example.com@b.example.net/']) {
        await tester.pumpWidget(_host(A2uiView(ui: _ui([
          {'id': 'root', 'component': 'Text', 'spans': [{'text': '눌러', 'href': href}]},
        ]))));
        await tester.pumpAndSettle();
        expect(find.text('눌러', findRichText: true), findsNothing, reason: href);
      }
    });
  });
}

/// 버튼·선택이 섞인 사례(`actions` 표시가 없는 v9 Modal trigger Button 포함) — [A2uiView] 가 아니라 B 틀([CardUiView])이 그린다.
bool _hasPress(Map c) {
  final comps = (((c['ui'] as List)[1] as Map)['updateComponents'] as Map)['components'] as List;
  return comps.any((x) => x is Map && const ['Button', 'ChoicePicker'].contains(x['component']));
}

/// 이 앱이 아직 못 그리는 컴포넌트(계약에는 있음)를 쓴 사례. 렌더러가 들어오면 [cardAgentDrawable] 에 이름이 더해져 빠진다.
/// v10 Text `{path}` 바인딩도 렌더러(R2m) 전까지는 그리지 않는다(라이브러리가 값 없는 경로를 거절한다).
bool _usesUndrawable(Map c) {
  final comps = (((c['ui'] as List)[1] as Map)['updateComponents'] as Map)['components'] as List;
  return comps.any(
    (x) =>
        x is Map &&
        (!cardAgentDrawable.contains(x['component']) ||
            (x['component'] == 'Text' && x['text'] is Map && (x['text'] as Map).containsKey('path'))),
  );
}
