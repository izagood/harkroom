// A2UI v11 — createSurface width·height(그림 상자 크기).
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';

Widget _host(Widget child, {double column = 343}) => MaterialApp(
  theme: harkroomTheme(Brightness.light),
  home: I18n(
    strings: stringsFor('ko'),
    child: Scaffold(
      body: SingleChildScrollView(
        child: Align(
          alignment: Alignment.topLeft,
          child: SizedBox(width: column, child: child),
        ),
      ),
    ),
  ),
);

List<Object?> _ui(Map<String, Object?> size, int lines) => [
  {
    'version': '1.0',
    'createSurface': {'surfaceId': 's', 'catalogId': harkroomA2uiCatalogId, ...size},
  },
  {
    'version': '1.0',
    'updateComponents': {
      'surfaceId': 's',
      'components': [
        {'id': 'root', 'component': 'Column', 'children': [for (var i = 0; i < lines; i++) 't$i']},
        for (var i = 0; i < lines; i++) {'id': 't$i', 'component': 'Text', 'text': '줄 $i'},
      ],
    },
  },
];

void main() {
  test('상자 규칙은 cases.json surfaceSize 의 phone 칸과 같다', () {
    final table = jsonDecode(File('../../packages/shared/a2ui/cases.json').readAsStringSync()) as Map;
    final rows = (table['surfaceSize'] as Map)['rows'] as List;
    expect(rows, isNotEmpty);
    for (final r in rows.cast<Map>()) {
      final box = a2uiSurfaceBox(
        (width: r['width'] as int?, height: r['height'] as int?),
        (r['column'] as num).toDouble(),
        (r['screen'] as num).toDouble(),
      );
      final want = r['phone'] as Map;
      expect(box.width, (want['width'] as num).toDouble(), reason: '$r');
      if (want['height'] == null) {
        expect(box.height, isNull, reason: '$r');
      } else {
        expect(box.height, closeTo((want['height'] as num).toDouble(), 1e-6), reason: '$r');
      }
    }
  });

  test('범위는 스키마와 같다', () {
    final schema = jsonDecode(File('../../packages/shared/a2ui/catalog.schema.json').readAsStringSync()) as Map;
    final p = (((schema[r'$defs'] as Map)['createSurfaceMessage'] as Map)['properties'] as Map)['createSurface'] as Map;
    final props = p['properties'] as Map;
    expect([(props['width'] as Map)['minimum'], (props['width'] as Map)['maximum']], [a2uiSurfaceWidthMin, a2uiSurfaceWidthMax]);
    expect([(props['height'] as Map)['minimum'], (props['height'] as Map)['maximum']], [a2uiSurfaceHeightMin, a2uiSurfaceHeightMax]);
  });

  test('240.0 은 정수로 받고 240.5 는 거절', () {
    expect(checkUi(_ui({'width': 240.0}, 1)).ok, isTrue);
    expect(checkUi(_ui({'width': 240.5}, 1)).ok, isFalse);
  });

  testWidgets('크기가 없으면 상자 없이 v10 그대로(칸 폭·내용 높이)', (tester) async {
    await tester.pumpWidget(_host(A2uiView(ui: _ui({}, 2))));
    expect(find.byKey(const Key('a2ui-box')), findsNothing);
    expect(find.byKey(const Key('a2ui-box-scroll')), findsNothing);
    expect(tester.getSize(find.byKey(const Key('a2ui-card'))).width, 343);
  });

  testWidgets('width 는 칸 폭을 넘지 않는다', (tester) async {
    await tester.pumpWidget(_host(A2uiView(ui: _ui({'width': 1600}, 1))));
    expect(tester.getSize(find.byKey(const Key('a2ui-box'))).width, 343);
    await tester.pumpWidget(_host(A2uiView(ui: _ui({'width': 200}, 1))));
    await tester.pump();
    expect(tester.getSize(find.byKey(const Key('a2ui-box'))).width, 200);
    expect(find.byKey(const Key('a2ui-box-scroll')), findsNothing);
  });

  testWidgets('height 는 고정 상자이고 넘치는 내용은 안에서 스크롤된다', (tester) async {
    await tester.pumpWidget(_host(A2uiView(ui: _ui({'height': 160}, 30))));
    expect(tester.takeException(), isNull);
    expect(tester.getSize(find.byKey(const Key('a2ui-box'))).height, 160);
    expect(tester.getSize(find.byKey(const Key('a2ui-card'))).height, 160);
    expect(find.byKey(const Key('a2ui-box-scroll')), findsOneWidget);
    expect(find.text('줄 29').hitTestable(), findsNothing);
    await tester.drag(find.byKey(const Key('a2ui-box-scroll')), const Offset(0, -2000));
    await tester.pumpAndSettle();
    expect(find.text('줄 29').hitTestable(), findsOneWidget);
  });

  testWidgets('짧은 내용도 정한 높이만큼 차지한다', (tester) async {
    await tester.pumpWidget(_host(A2uiView(ui: _ui({'height': 300}, 1))));
    expect(tester.getSize(find.byKey(const Key('a2ui-card'))).height, 300);
  });

  testWidgets('폰 화면 높이의 60% 로 묶는다', (tester) async {
    tester.view.physicalSize = const Size(375, 667);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(_host(A2uiView(ui: _ui({'height': 720}, 1))));
    expect(tester.getSize(find.byKey(const Key('a2ui-box'))).height, closeTo(400.2, 1e-6));
  });

  testWidgets('범위 밖이면 거절 상자', (tester) async {
    await tester.pumpWidget(_host(A2uiView(ui: _ui({'height': 721}, 1))));
    expect(find.byKey(const Key('a2ui-card')), findsNothing);
  });
}
