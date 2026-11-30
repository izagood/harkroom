import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';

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
      if (c['valid'] == true) {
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
    await tester.pumpWidget(_host(A2uiView(ui: ui), locale: 'en'));
    expect(find.text('No rows'), findsOneWidget);
  });
}
