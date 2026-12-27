import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';

/// 누르는 컴포넌트(ChoicePicker)가 있는 에이전트 그림은 B 틀([CardUiView])로 그린다. 그 안의 Text 가
/// v4 `spans`(링크 조각)만 갖고 `text` 가 없거나, 표 칸이 `{text, href}` 이면 예외 없이 그려야 한다 —
/// 예외가 나면 릴리스 빌드는 그 자리를 회색 ErrorWidget 으로 채우고, 높이가 정해지지 않은 피드 안에서
/// 그 상자는 화면 몇 장 높이로 커진다.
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

// 실제로 회색 상자가 된 그림과 같은 모양(글자·주소는 가짜 값).
final _spansWithPicker = _tree([
  {'id': 'root', 'component': 'Column', 'children': ['t', 'b', 'tb', 'pick']},
  {'id': 't', 'component': 'Text', 'text': 'heading', 'variant': 'heading'},
  {
    'id': 'b',
    'component': 'Text',
    'variant': 'body',
    'spans': [
      {'text': 'see → '},
      {'text': 'the report', 'href': 'harkroom://message/00000000-0000-4000-8000-000000000001'},
      {'text': ' · '},
      {'text': 'docs', 'href': 'https://docs.example.com/a'},
    ],
  },
  {
    'id': 'tb',
    'component': 'Table',
    'columns': ['what', 'link'],
    'rows': [
      ['release', {'text': 'v1', 'href': 'https://example.com/r'}],
    ],
  },
  {
    'id': 'pick',
    'component': 'ChoicePicker',
    'options': [
      {'label': 'one', 'value': '1'},
      {'label': 'two', 'value': '2'},
    ],
  },
]);

void main() {
  test('시험 그림은 검사를 지나고 누르는 컴포넌트가 있다 — B 틀로 가는 길', () {
    expect(checkUi(_spansWithPicker).ok, isTrue);
  });

  testWidgets('B 틀: spans 만 있는 Text·링크 표 칸을 예외 없이 그리고, 링크 글자가 보인다', (tester) async {
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(_spansWithPicker))));
    expect(tester.takeException(), isNull);
    expect(find.byType(ErrorWidget), findsNothing);
    expect(find.byKey(const Key('card-ui-m1')), findsOneWidget);
    expect(find.textContaining('the report', findRichText: true), findsOneWidget);
    expect(find.textContaining('docs.example.com', findRichText: true), findsWidgets);
    expect(find.textContaining('v1', findRichText: true), findsWidgets);
    // 칸이 Map 의 toString 으로 새지 않는다.
    expect(find.textContaining('{text:', findRichText: true), findsNothing);
  });

  testWidgets('B 틀: 그리다 예외가 나는 트리는 회색 ErrorWidget 이 아니라 점선 상자 한 줄', (tester) async {
    // 검사를 거치지 않고 B 틀에 바로 들어온 틀린 트리(글자 없는 Text).
    final bad = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['x']},
      {'id': 'x', 'component': 'Text'},
    ]);
    await tester.pumpWidget(_host(CardUiView(message: _msg(bad), origin: 'agent', tree: bad)));
    expect(tester.takeException(), isNotNull); // 보고는 남긴다(조용히 삼키지 않는다)
    expect(find.byType(ErrorWidget), findsNothing);
    expect(find.byType(A2uiRejected), findsOneWidget);
    final h = tester.getSize(find.byKey(const Key('card-ui-m1'))).height;
    expect(h, lessThan(200));
  });

  testWidgets('f2: B 틀 안의 링크 없는 표도 격자(A2uiTable)로 그린다 — 칸을 「 · 」로 잇지 않는다', (tester) async {
    final plain = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['tb', 'pick']},
      {
        'id': 'tb',
        'component': 'Table',
        'columns': ['PR', 'CI'],
        'rows': [
          ['#1', 'green'],
          ['#2', 3],
        ],
      },
      {'id': 'pick', 'component': 'ChoicePicker', 'options': [{'label': 'ok', 'value': '1'}, {'label': 'no', 'value': '2'}]},
    ]);
    expect(checkUi(plain).ok, isTrue);
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(plain))));
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('card-table-tb')), findsOneWidget);
    expect(find.byType(A2uiTable), findsOneWidget);
    expect(find.byKey(const Key('a2ui-th-tb-0')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-td-tb-1-1')), findsOneWidget);
    expect(find.textContaining('PR · CI'), findsNothing);
  });

  testWidgets('security nit: 모양이 틀린 표 칸(글자 아닌 text·짧은 줄·글자 아닌 머리)은 예외 없이 빈 칸', (tester) async {
    // 검사를 거치지 않고 바로 들어온 표 — build 안의 `as String` 실패는 _safeNode 가 못 잡는다.
    final bad = {
      'id': 'tb',
      'component': 'Table',
      'columns': ['a', 7, 'c'],
      'rows': [
        [{'text': 5, 'href': 'https://example.com/x'}, true],
        'not-a-row',
      ],
      'caption': 3,
    };
    await tester.pumpWidget(_host(A2uiTable(c: bad)));
    expect(tester.takeException(), isNull);
    expect(find.byType(ErrorWidget), findsNothing);
    expect(find.byKey(const Key('a2ui-td-tb-0-2')), findsOneWidget);
    expect(find.byKey(const Key('a2ui-td-tb-1-0')), findsNothing); // 줄이 아닌 것은 뺀다
  });
}
