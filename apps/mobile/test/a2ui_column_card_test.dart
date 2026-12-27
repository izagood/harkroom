// A2UI v7 — Column justify·align, Divider, Card(표준 기본 카탈로그).
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';

Widget _host(Widget child) => MaterialApp(
  theme: harkroomTheme(Brightness.light),
  home: I18n(
    strings: stringsFor('ko'),
    child: Scaffold(
      body: SingleChildScrollView(
        child: Align(
          alignment: Alignment.topLeft,
          child: SizedBox(width: 276, child: child),
        ),
      ),
    ),
  ),
);

List<Object?> _ui(List<Map<String, Object?>> components) => [
  {
    'version': '1.0',
    'createSurface': {'surfaceId': 's', 'catalogId': harkroomA2uiCatalogId},
  },
  {
    'version': '1.0',
    'updateComponents': {'surfaceId': 's', 'components': components},
  },
];

Future<void> _pump(
  WidgetTester tester,
  List<Map<String, Object?>> comps,
) async {
  await tester.pumpWidget(_host(A2uiView(ui: _ui(comps))));
  await tester.pump();
  expect(tester.takeException(), isNull);
  expect(find.byKey(const Key('a2ui-rejected')), findsNothing);
}

void main() {
  test('Column 정렬 값 → Flutter 배치', () {
    expect(a2uiColumnAlign(null), CrossAxisAlignment.stretch);
    expect(a2uiColumnAlign('center'), CrossAxisAlignment.center);
    expect(a2uiColumnJustify(null), MainAxisAlignment.start);
    expect(a2uiColumnJustify('stretch'), MainAxisAlignment.start);
    expect(a2uiColumnJustify('spaceBetween'), MainAxisAlignment.spaceBetween);
  });

  testWidgets('Column align=center 면 자식이 가운데에 선다', (tester) async {
    await _pump(tester, [
      {
        'id': 'root',
        'component': 'Column',
        'align': 'center',
        'children': ['a'],
      },
      {'id': 'a', 'component': 'Text', 'text': 'mid'},
    ]);
    final col = tester.widget<Column>(
      find.ancestor(of: find.text('mid'), matching: find.byType(Column)).first,
    );
    expect(col.crossAxisAlignment, CrossAxisAlignment.center);
  });

  testWidgets('Divider 가로·세로', (tester) async {
    await _pump(tester, [
      {
        'id': 'root',
        'component': 'Column',
        'children': ['a', 'd', 'r'],
      },
      {'id': 'a', 'component': 'Text', 'text': 'a'},
      {'id': 'd', 'component': 'Divider'},
      {
        'id': 'r',
        'component': 'Row',
        'align': 'center',
        'children': ['x', 'v', 'y'],
      },
      {'id': 'x', 'component': 'Text', 'text': 'x'},
      {'id': 'v', 'component': 'Divider', 'axis': 'vertical'},
      {'id': 'y', 'component': 'Text', 'text': 'y'},
    ]);
    expect(find.byKey(const Key('a2ui-divider-h')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-divider-v')), findsOneWidget);
    expect(tester.getSize(find.byKey(const Key('a2ui-divider-v'))).width, 1);
  });

  testWidgets('Card 는 자식 하나를 테두리 상자로 감싼다 — 버튼·머리 없음', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Card', 'child': 't'},
      {'id': 't', 'component': 'Text', 'text': 'inside'},
    ]);
    final box = find.byKey(const Key('a2ui-cardbox-root'));
    expect(box, findsOneWidget);
    expect(
      find.descendant(of: box, matching: find.text('inside')),
      findsOneWidget,
    );
    expect(
      find.descendant(of: box, matching: find.byType(ButtonStyleButton)),
      findsNothing,
    );
  });

  testWidgets('Card 안 글 값 Stat 은 제 상태 상자를 쓴다', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Card', 'child': 's'},
      {'id': 's', 'component': 'Stat', 'label': 'state', 'value': 'review'},
    ]);
    expect(
      find.descendant(
        of: find.byKey(const Key('a2ui-cardbox-root')),
        matching: find.byKey(const Key('a2ui-status-list')),
      ),
      findsOneWidget,
    );
  });

  group('글 값 Stat 배지는 좁은 폭에서 줄어든다(Card 안)', () {
    const long = 'security 게이트 확인 기다리는 중';
    final cases = <String, List<Map<String, Object?>>>{
      'Card 안': [
        {'id': 'root', 'component': 'Card', 'child': 's'},
        {'id': 's', 'component': 'Stat', 'label': 'P1 #2761', 'value': long},
      ],
      'Card 안 Row': [
        {'id': 'root', 'component': 'Card', 'child': 'r'},
        {
          'id': 'r',
          'component': 'Row',
          'children': ['s', 't'],
        },
        {'id': 's', 'component': 'Stat', 'label': 'P1 #2761', 'value': long},
        {
          'id': 't',
          'component': 'Stat',
          'label': 'R1 #2760',
          'value': 'merged',
        },
      ],
    };
    for (final width in [343.0, 276.0]) {
      for (final e in cases.entries) {
        testWidgets('${e.key} · 폭 $width — 예외 0, 배지는 줄 반 이하·상자 안', (
          tester,
        ) async {
          await tester.pumpWidget(
            MaterialApp(
              theme: harkroomTheme(Brightness.light),
              home: I18n(
                strings: stringsFor('ko'),
                child: Scaffold(
                  body: Align(
                    alignment: Alignment.topLeft,
                    child: SizedBox(
                      width: width,
                      child: A2uiView(ui: _ui(e.value)),
                    ),
                  ),
                ),
              ),
            ),
          );
          await tester.pump();
          expect(tester.takeException(), isNull);
          final badge = find.byKey(const Key('a2ui-status-badge-s'));
          final row = find.byKey(const Key('a2ui-status-s'));
          expect(badge, findsOneWidget);
          final b = tester.getRect(badge);
          final r = tester.getRect(row);
          expect(b.width, lessThanOrEqualTo(r.width / 2));
          expect(b.right, lessThanOrEqualTo(r.right));
        });
      }
    }
  });

  testWidgets('짧은 값 배지는 지금처럼 줄 오른쪽 끝에 선다', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Card', 'child': 's'},
      {'id': 's', 'component': 'Stat', 'label': 'state', 'value': 'ok'},
    ]);
    final b = tester.getRect(find.byKey(const Key('a2ui-status-badge-s')));
    final r = tester.getRect(find.byKey(const Key('a2ui-status-s')));
    // 줄 안쪽 여백(가로 10) 만큼만 떨어진다.
    expect(r.right - b.right, closeTo(10, 0.5));
  });
}
