import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';

/// 버튼·고르기가 섞인 에이전트 그림은 B 틀([CardUiView])로 간다. 그 안의 Stat·표·고르기 제목도 예전 그림([A2uiView])과
/// 같은 모양이어야 한다 — 12-02 실기기 목킹(mock2)에서 숫자 Stat 이 글 한 줄, 글 값 Stat 에 배지 없음, 표 긴 칸이
/// 줄바꿈 없이 잘림, 고르기 제목 빠짐이 나왔다. 아래 그림은 그 목킹과 같은 모양이다(글자·주소는 가짜 값).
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

Widget _host(Widget child) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(strings: stringsFor('en'), child: Scaffold(body: SingleChildScrollView(child: child))),
    );

// 시험 글꼴은 글자마다 정사각이라 낱말을 짧게 둔다(실기기 글꼴은 훨씬 좁다).
const _long = 'mock B — a long cell that has to wrap in the card and not run off its edge at all';

final _mixed = _tree([
  {'id': 'root', 'component': 'Column', 'children': ['h', 'b2', 's12', 's2', 's3', 's4', 's6', 's8']},
  {'id': 'h', 'component': 'Text', 'text': 'mock board', 'variant': 'heading'},
  {'id': 'b2', 'component': 'Button', 'label': 'press me', 'value': 'v', 'allowedClickers': 'requester'},
  {
    'id': 's12',
    'component': 'ChoicePicker',
    'label': 'pick one',
    'allowedClickers': 'requester',
    'options': [
      {'label': 'A', 'value': 'a'},
      {'label': 'B', 'value': 'b'},
    ],
  },
  {'id': 's2', 'component': 'Stat', 'label': 'CI green', 'value': '11', 'unit': '/11', 'delta': '+2', 'trend': 'up'},
  {'id': 's3', 'component': 'Stat', 'label': 'build', 'value': '9.4', 'unit': 'min', 'delta': '-1.2', 'trend': 'down'},
  {'id': 's4', 'component': 'Stat', 'label': 'cards', 'value': '0', 'delta': 'none', 'trend': 'flat'},
  {'id': 's6', 'component': 'Column', 'children': ['st1', 'st2']},
  {'id': 'st1', 'component': 'Stat', 'label': 'security', 'value': 'OK'},
  {'id': 'st2', 'component': 'Stat', 'label': 'designer', 'value': 'in review'},
  {
    'id': 's8',
    'component': 'Table',
    'caption': 'fake PRs',
    'columns': ['PR', 'what', 'CI', 'ok'],
    'rows': [
      [{'text': '#1', 'href': 'https://e.io/1'}, 'mock A', 11, 'y'],
      [{'text': '#2', 'href': 'https://e.io/2'}, _long, 7, 'n'],
    ],
  },
]);

final _wide = _tree([
  {'id': 'root', 'component': 'Column', 'children': ['t', 'b']},
  {
    'id': 't',
    'component': 'Table',
    'columns': ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j'],
    'rows': [
      [1000001, 1000002, 1000003, 1000004, 1000005, 1000006, 1000007, 1000008, 1000009, 1000010],
    ],
  },
  {'id': 'b', 'component': 'Button', 'label': 'go', 'value': 'v'},
]);

Future<void> _phone(WidgetTester tester) async {
  tester.view.physicalSize = const Size(390 * 3, 2400 * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.reset);
}

void main() {
  test('시험 그림은 검사를 지난다 — B 틀로 가는 길', () {
    expect(checkUi(_mixed).ok, isTrue);
    expect(checkUi(_wide).ok, isTrue);
  });

  testWidgets('B 틀: 숫자 Stat 은 타일(delta·trend), 글 값 Stat 은 상태 배지, 고르기는 제목', (tester) async {
    await _phone(tester);
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(_mixed))));
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('card-ui-m1')), findsOneWidget);
    // 이어진 숫자 Stat 셋은 한 격자, 각 타일에 변화량·추세 기호.
    expect(find.byKey(const Key('a2ui-stat-grid')), findsOneWidget);
    for (final id in ['s2', 's3', 's4']) {
      expect(find.byKey(Key('a2ui-stat-$id')), findsOneWidget);
    }
    expect(tester.widget<Text>(find.byKey(const Key('a2ui-stat-delta-s2'))).data, '▲ +2');
    expect(tester.widget<Text>(find.byKey(const Key('a2ui-stat-delta-s3'))).data, '▼ -1.2');
    // 옛 글 한 줄 꼴(「CI green 11 /11」)은 없다.
    expect(find.text('CI green 11 /11'), findsNothing);
    // 글 값 Stat 둘은 한 상태 목록, 값은 배지.
    expect(find.byKey(const Key('a2ui-status-list')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-status-badge-st1')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-status-badge-st2')), findsOneWidget);
    // 고르기 제목은 목록 위.
    final label = find.byKey(const Key('card-choice-label-s12'));
    expect(tester.widget<Text>(label).data, 'pick one');
    expect(tester.getTopLeft(label).dy, lessThan(tester.getTopLeft(find.byKey(const Key('card-choice-list-s12'))).dy));
  });

  testWidgets('B 틀 표: 긴 글 칸은 카드 안에서 줄바꿈되고, 넘치지 않으면 넘침 표시가 없다', (tester) async {
    await _phone(tester);
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(_mixed))));
    await tester.pump();
    await tester.pump();
    final card = tester.getRect(find.byKey(const Key('card-ui-m1')));
    final table = tester.getRect(find.byType(Table));
    expect(table.right, lessThanOrEqualTo(card.right), reason: '표가 카드 오른쪽으로 넘치지 않는다');
    // 마지막 열(판정)이 카드 안에 보인다.
    expect(tester.getRect(find.byKey(const Key('a2ui-th-s8-3'))).right, lessThanOrEqualTo(card.right));
    // 긴 칸은 여러 줄 — 한 줄 칸(mock A)보다 높다.
    final longH = tester.getSize(find.byKey(const Key('a2ui-td-s8-1-1'))).height;
    final shortH = tester.getSize(find.byKey(const Key('a2ui-td-s8-0-1'))).height;
    expect(longH, greaterThan(shortH * 2));
    expect(find.byKey(const Key('a2ui-table-overflow-s8')), findsNothing);
  });

  testWidgets('B 틀 표: 숫자 열이 많아 카드보다 넓으면 가로로 밀고, 끝까지 밀 때까지 넘침 표시', (tester) async {
    await _phone(tester);
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(_wide))));
    await tester.pump();
    await tester.pump();
    final overflow = find.byKey(const Key('a2ui-table-overflow-t'));
    expect(overflow, findsOneWidget);
    final scroll = find.byKey(const Key('a2ui-table-scroll-t'));
    await tester.drag(scroll, const Offset(-3000, 0));
    await tester.pumpAndSettle();
    expect(overflow, findsNothing);
  });

  testWidgets('예전 그림(A2uiView) 표도 같은 규칙 — 긴 칸 줄바꿈', (tester) async {
    await _phone(tester);
    final onlyTable = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['s8']},
      ...(((_mixed[1] as Map)['updateComponents'] as Map)['components'] as List).cast<Map<String, Object?>>().where((c) => c['id'] == 's8'),
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: onlyTable)));
    await tester.pump();
    await tester.pump();
    expect(tester.takeException(), isNull);
    final longH = tester.getSize(find.byKey(const Key('a2ui-td-s8-1-1'))).height;
    final shortH = tester.getSize(find.byKey(const Key('a2ui-td-s8-0-1'))).height;
    expect(longH, greaterThan(shortH * 2));
    expect(tester.getRect(find.byType(Table)).right, lessThanOrEqualTo(390));
  });
}
