import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_row_layout.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';

/// 버튼이 섞인 Row 는 B 틀([CardUiView])로 간다 — 예전 그림과 같은 줄 나누기([A2uiRowBox]).
List<Object?> _tree(List<Map<String, Object?>> components) => [
      {'version': '1.0', 'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 's1', 'components': components}},
    ];

MessageRow _msg(List<Object?> ui) => MessageRow.fromJson({
      'id': 'm1',
      'seq': 1,
      'channelId': 'c1',
      'authorId': 'a1',
      'body': 'b',
      'kind': 'user',
      'meta': const <String, Object?>{},
      'createdAt': '2026-11-01T00:00:00Z',
      'ui': ui,
      'uiOrigin': 'agent',
    });

Widget _host(Widget child, double width) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(
        strings: stringsFor('en'),
        child: Scaffold(
          body: SingleChildScrollView(
            child: Align(alignment: Alignment.topLeft, child: SizedBox(width: width, child: child)),
          ),
        ),
      ),
    );

List<Object?> _ui(String title) => _tree([
      {'id': 'root', 'component': 'Column', 'children': ['r', 'e', 'tail']},
      {'id': 'r', 'component': 'Row', 'justify': 'spaceBetween', 'align': 'center', 'children': ['h', 'b']},
      {'id': 'h', 'component': 'Text', 'text': title, 'variant': 'heading'},
      {'id': 'b', 'component': 'Button', 'label': 'Go', 'value': 'go', 'allowedClickers': 'requester'},
      {'id': 'e', 'component': 'Row', 'children': <String>[]},
      {'id': 'tail', 'component': 'Text', 'text': 'tail'},
    ]);

void main() {
  testWidgets('넓은 폭: Text + Button 이 한 줄에 나란히(spaceBetween)', (tester) async {
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(_ui('Deploy'))), 640));
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('card-row-r')), findsOneWidget);
    final row = tester.getRect(find.byKey(const Key('card-row-r')));
    final h = tester.getRect(find.ancestor(of: find.byKey(const Key('card-text-h')), matching: find.byType(A2uiRowSlot)));
    final b = tester.getRect(find.ancestor(of: find.byKey(const Key('card-button-b')), matching: find.byType(A2uiRowSlot)));
    expect(h.center.dy, closeTo(b.center.dy, 0.01));
    expect(h.left, row.left);
    expect(b.right, closeTo(row.right, 0.01));
    // 버튼은 라벨 폭(줄 전체로 늘지 않는다).
    expect(b.width, lessThan(row.width / 2));
    // 빈 Row 는 그리지 않는다.
    expect(find.byKey(const Key('card-row-e')), findsNothing);
  });

  testWidgets('~250 폭: 긴 제목이면 버튼이 다음 줄로, 넘침 없음', (tester) async {
    await tester.pumpWidget(
        _host(A2uiTierView.agent(message: _msg(_ui('A rather long heading that needs the whole line'))), 276));
    expect(tester.takeException(), isNull);
    final row = tester.getRect(find.byKey(const Key('card-row-r')));
    expect(row.width, inInclusiveRange(240, 276));
    final h = tester.getRect(find.ancestor(of: find.byKey(const Key('card-text-h')), matching: find.byType(A2uiRowSlot)));
    final b = tester.getRect(find.ancestor(of: find.byKey(const Key('card-button-b')), matching: find.byType(A2uiRowSlot)));
    expect(h.width, closeTo(row.width, 0.01));
    expect(b.top - h.bottom, closeTo(8, 0.01));
    expect(b.right, lessThanOrEqualTo(row.right + 0.01));
  });

  testWidgets('v11 크기: 버튼 카드도 폭은 칸까지, 높이는 고정 상자 안 스크롤', (tester) async {
    final ui = _ui('Deploy');
    (ui[0] as Map)['createSurface'] = {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId, 'width': 1600, 'height': 120};
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui)), 300));
    expect(tester.takeException(), isNull);
    final box = tester.getSize(find.byKey(const Key('a2ui-card-box')));
    expect(box.width, 300);
    expect(box.height, 120);
    expect(find.byKey(const Key('a2ui-card-box-scroll')), findsOneWidget);
    expect(find.byKey(const Key('card-button-b')), findsOneWidget);
    // 틀(테두리·바탕)이 상자 전체다 — 스크롤 상자가 틀 **안**에 있다(designer #2843: 바깥이면 틀이 잘리거나 아래가 투명).
    final frame = find.byKey(const Key('card-ui-m1'));
    expect(tester.getRect(frame), tester.getRect(find.byKey(const Key('a2ui-card-box'))));
    expect(find.descendant(of: frame, matching: find.byKey(const Key('a2ui-card-box-scroll'))), findsOneWidget);
  });

  testWidgets('v11 짧은 내용: 틀이 정한 높이를 채운다(틀 아래 투명 빈칸 없음)', (tester) async {
    final ui = _ui('Deploy');
    (ui[0] as Map)['createSurface'] = {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId, 'height': 400};
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui)), 300));
    expect(tester.takeException(), isNull);
    // 시험 화면(600) 60% 상한으로 360 — 틀이 그 상자 전체다.
    expect(tester.getSize(find.byKey(const Key('a2ui-card-box'))).height, 360);
    expect(tester.getRect(find.byKey(const Key('card-ui-m1'))), tester.getRect(find.byKey(const Key('a2ui-card-box'))));
  });

  testWidgets('v11 크기 없음: 상자 없이 그대로', (tester) async {
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(_ui('Deploy'))), 300));
    expect(find.byKey(const Key('a2ui-card-box')), findsNothing);
  });
}
