import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_row_layout.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';

/// 카드 안쪽 폭 = 바깥 폭 − 좌우 여백 12·12 − 테두리 1·1.
Widget _host(Widget child, {double inner = 250}) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(
        strings: stringsFor('ko'),
        child: Scaffold(
          body: SingleChildScrollView(
            child: Align(alignment: Alignment.topLeft, child: SizedBox(width: inner + 26, child: child)),
          ),
        ),
      ),
    );

List<Object?> _ui(List<Map<String, Object?>> components) => [
      {'version': '1.0', 'createSurface': {'surfaceId': 's', 'catalogId': harkroomA2uiCatalogId}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 's', 'components': components}},
    ];

Map<String, Object?> _stat(String id, [String value = '1']) =>
    {'id': id, 'component': 'Stat', 'label': id.toUpperCase(), 'value': value};

Future<void> _pump(WidgetTester tester, List<Map<String, Object?>> comps, {double inner = 250}) async {
  await tester.pumpWidget(_host(A2uiView(ui: _ui(comps)), inner: inner));
  await tester.pump();
  expect(find.byKey(const Key('a2ui-rejected')), findsNothing, reason: 'Row 그림이 거절되면 안 된다');
}

Rect _r(WidgetTester tester, String key) => tester.getRect(find.byKey(Key(key)));

void main() {
  testWidgets('숫자 Stat 셋: 250 폭 start → 2+1 줄, 112 폭, 간격 8', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Row', 'children': ['a', 'b', 'c']},
      _stat('a'), _stat('b'), _stat('c'),
    ]);
    final row = _r(tester, 'a2ui-row-root');
    final a = _r(tester, 'a2ui-stat-a'), b = _r(tester, 'a2ui-stat-b'), c = _r(tester, 'a2ui-stat-c');
    expect(row.width, 250);
    expect(a.width, closeTo(112, 0.01));
    expect(b.left - a.left, closeTo(120, 0.01));
    expect(a.top, b.top);
    expect(c.left, a.left);
    expect(c.top - a.bottom, closeTo(8, 0.01));
    expect(c.width, closeTo(112, 0.01));
    // 직계 자식은 묶지 않는다 — _StatGrid 없음.
    expect(find.byKey(const Key('a2ui-stat-grid')), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets('숫자 Stat 셋: stretch → 121/121/250', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Row', 'justify': 'stretch', 'children': ['a', 'b', 'c']},
      _stat('a'), _stat('b'), _stat('c'),
    ]);
    final a = _r(tester, 'a2ui-stat-a'), b = _r(tester, 'a2ui-stat-b'), c = _r(tester, 'a2ui-stat-c');
    expect(a.width, closeTo(121, 0.01));
    expect(b.width, closeTo(121, 0.01));
    expect(b.left - a.left, closeTo(129, 0.01));
    expect(c.width, closeTo(250, 0.01));
  });

  testWidgets('넓은 카드에서는 한 줄', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Row', 'justify': 'stretch', 'children': ['a', 'b', 'c']},
      _stat('a'), _stat('b'), _stat('c'),
    ], inner: 616);
    final a = _r(tester, 'a2ui-stat-a'), b = _r(tester, 'a2ui-stat-b'), c = _r(tester, 'a2ui-stat-c');
    expect([a.top, b.top], [c.top, c.top]);
    expect(a.width, closeTo(200, 0.01));
    expect(c.left - a.left, closeTo(416, 0.01));
  });

  testWidgets('weight 2:1 — 남는 폭을 비율로', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Row', 'children': ['x', 'y']},
      {'id': 'x', 'component': 'Text', 'text': 'L', 'weight': 2},
      {'id': 'y', 'component': 'Text', 'text': 'R', 'weight': 1},
    ]);
    Rect slot(String t) => tester.getRect(find.ancestor(of: find.text(t), matching: find.byType(A2uiRowSlot)));
    final x = slot('L'), y = slot('R');
    // basis 96 + 96 + 8 = 200, 남는 50 → 2:1.
    expect(x.width, closeTo(96 + 50 * 2 / 3, 0.01));
    expect(y.width, closeTo(96 + 50 / 3, 0.01));
    expect(y.left - x.right, closeTo(8, 0.01));
    expect(x.top, y.top);
  });

  testWidgets('Table 은 줄을 혼자 쓴다(weight 무시)', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Row', 'children': ['p', 'tb', 'q']},
      {'id': 'p', 'component': 'Text', 'text': 'P'},
      {'id': 'tb', 'component': 'Table', 'weight': 3, 'columns': ['k', 'v'], 'rows': [['a', 1]]},
      {'id': 'q', 'component': 'Text', 'text': 'Q'},
    ]);
    final slot = tester.getRect(find.ancestor(of: find.byType(A2uiTable), matching: find.byType(A2uiRowSlot)));
    final p = tester.getRect(find.ancestor(of: find.text('P'), matching: find.byType(A2uiRowSlot)));
    final q = tester.getRect(find.ancestor(of: find.text('Q'), matching: find.byType(A2uiRowSlot)));
    expect(slot.width, closeTo(250, 0.01));
    expect(slot.left, p.left);
    expect(slot.top - p.bottom, closeTo(8, 0.01));
    expect(q.top - slot.bottom, closeTo(8, 0.01));
    expect(tester.takeException(), isNull);
  });

  testWidgets('빈 Row 는 아무것도 그리지 않고 Column 간격도 두지 않는다', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Column', 'children': ['a', 'e', 'b']},
      {'id': 'a', 'component': 'Text', 'text': 'A'},
      {'id': 'e', 'component': 'Row', 'children': <String>[]},
      {'id': 'b', 'component': 'Text', 'text': 'B'},
    ]);
    expect(find.byType(A2uiRowBox), findsNothing);
    final a = tester.getRect(find.text('A')), b = tester.getRect(find.text('B'));
    expect(b.top - a.bottom, closeTo(12, 0.01));

    await _pump(tester, [
      {'id': 'root', 'component': 'Row', 'children': <String>[]},
    ]);
    expect(find.byKey(const Key('a2ui-card')), findsOneWidget);
    expect(find.byType(A2uiRowBox), findsNothing);
  });

  testWidgets('Row 안 Stat 은 묶이지 않고, Column 의 묶기는 그대로', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Column', 'children': ['r', 'c1', 'c2']},
      {'id': 'r', 'component': 'Row', 'children': ['a', 's']},
      _stat('a'),
      _stat('s', '진행 중'),
      _stat('c1'), _stat('c2'),
    ]);
    expect(find.ancestor(of: find.byKey(const Key('a2ui-stat-a')), matching: find.byKey(const Key('a2ui-stat-grid'))),
        findsNothing);
    // 글 값 Stat 은 제 상자 하나(뿌리 하나일 때와 같은 모양).
    expect(find.ancestor(of: find.byKey(const Key('a2ui-status-s')), matching: find.byKey(const Key('a2ui-status-list'))),
        findsOneWidget);
    // 112 + 8 + 160 > 250 → 두 줄. 상태 줄은 최소 160.
    final s = tester.getRect(find.byKey(const Key('a2ui-status-list')));
    expect(s.width, closeTo(160, 1));
    expect(find.ancestor(of: find.byKey(const Key('a2ui-stat-c1')), matching: find.byKey(const Key('a2ui-stat-grid'))),
        findsOneWidget);
    final c1 = _r(tester, 'a2ui-stat-c1'), c2 = _r(tester, 'a2ui-stat-c2');
    expect(c1.top, c2.top);
    expect(c1.width, closeTo(121, 0.01));
  });

  testWidgets('Row 안 좁은 Column 의 숫자 Stat 격자는 한 칸', (tester) async {
    await _pump(tester, [
      {'id': 'root', 'component': 'Row', 'children': ['col', 't']},
      {'id': 'col', 'component': 'Column', 'children': ['a', 'b'], 'weight': 1},
      {'id': 't', 'component': 'Text', 'text': 'side', 'weight': 1},
      _stat('a'), _stat('b'),
    ]);
    final a = _r(tester, 'a2ui-stat-a'), b = _r(tester, 'a2ui-stat-b');
    // 줄 250: basis 112 + 96 + 8 = 216, 남는 34 를 1:1 → Column 129 → floor((129+8)/120) = 1 칸.
    expect(a.width, closeTo(129, 0.01));
    expect(b.left, a.left);
    expect(b.top - a.bottom, closeTo(8, 0.01));
  });

  testWidgets('align center/end — 줄 높이 안에서 세로 자리', (tester) async {
    for (final align in ['center', 'end', 'stretch']) {
      await _pump(tester, [
        {'id': 'root', 'component': 'Row', 'align': align, 'children': ['a', 't']},
        _stat('a'),
        {'id': 't', 'component': 'Text', 'text': 'x'},
      ]);
      final a = _r(tester, 'a2ui-stat-a');
      final t = tester.getRect(find.ancestor(of: find.text('x'), matching: find.byType(A2uiRowSlot)));
      switch (align) {
        case 'center':
          expect(t.center.dy, closeTo(a.center.dy, 0.01));
        case 'end':
          expect(t.bottom, closeTo(a.bottom, 0.01));
        default:
          expect(t.height, closeTo(a.height, 0.01));
      }
    }
  });

  testWidgets('긴 글 + 버튼: 넘침 없이 줄을 넘긴다', (tester) async {
    final long = '아주 긴 설명 ' * 20;
    await tester.pumpWidget(MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: Scaffold(
        body: SizedBox(
          width: 250,
          child: A2uiRowBox(children: [
            A2uiRowSlot(min: 96, child: Text(long, key: const Key('long'))),
            A2uiRowSlot(
              min: 0,
              button: true,
              child: OutlinedButton(key: const Key('btn'), onPressed: () {}, child: const Text('승인하기')),
            ),
          ]),
        ),
      ),
    ));
    expect(tester.takeException(), isNull);
    final t = tester.getRect(find.byKey(const Key('long')));
    final b = tester.getRect(find.byKey(const Key('btn')));
    expect(t.width, closeTo(250, 0.01));
    expect(b.top - t.bottom, closeTo(8, 0.01));
    // 버튼은 라벨 폭 그대로(줄이지도 늘리지도 않는다).
    expect(b.width, lessThan(250));
    final natural = tester.renderObject<RenderBox>(find.byKey(const Key('btn'))).getMaxIntrinsicWidth(double.infinity);
    expect(b.width, closeTo(natural, 0.01));

    // A2uiView 안에서도 긴 글이 넘치지 않는다.
    await _pump(tester, [
      {'id': 'root', 'component': 'Row', 'children': ['t', 'a']},
      {'id': 't', 'component': 'Text', 'text': long},
      _stat('a'),
    ]);
    expect(tester.takeException(), isNull);
  });

  test('자식 종류별 최소 폭(모바일)', () {
    Map? none(String _) => null;
    expect(a2uiRowSpecOf({'component': 'Text', 'text': 'x'}, none).min, 96);
    expect(a2uiRowSpecOf({'component': 'Stat', 'label': 'l', 'value': '12'}, none).min, 112);
    expect(a2uiRowSpecOf({'component': 'Stat', 'label': 'l', 'value': '진행 중'}, none).min, 160);
    expect(a2uiRowSpecOf({'component': 'Button', 'label': 'b'}, none).button, isTrue);
    expect(a2uiRowSpecOf({'component': 'Table'}, none).full, isTrue);
    expect(a2uiRowSpecOf({'component': 'Checklist'}, none).full, isTrue);
    final kids = {
      's': {'component': 'Stat', 'label': 'l', 'value': '진행'},
      't': {'component': 'Text', 'text': 'x'},
      'tb': {'component': 'Table'},
    };
    expect(a2uiRowSpecOf({'component': 'Column', 'children': ['s', 't']}, (id) => kids[id]).min, 160);
    expect(a2uiRowSpecOf({'component': 'Row', 'children': ['t', 'tb']}, (id) => kids[id]).full, isTrue);
  });
}
