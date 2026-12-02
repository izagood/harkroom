import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/card_flags.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/tokens.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 카드 조작 경계 대비(모바일) — 카드 안 outline 버튼·선택지 목록 바깥·계정 고르기의 테두리는 fgSubtle(바탕 대비 3:1 이상),
/// 비활성은 border(데스크톱 `disabled:border-border`). 줄 사이 구분선과 앱 전체 outlinedButtonTheme 은 그대로.

List<Object?> _tree(List<Map<String, Object?>> components) => [
      {'version': '1.0', 'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 's1', 'components': components}},
    ];

MessageRow _msg({Map<String, Object?> meta = const {}, List<Object?>? ui, String? uiOrigin, List<Object?>? cardUi}) =>
    MessageRow.fromJson({
      'id': 'm1',
      'seq': 1,
      'channelId': 'c1',
      'authorId': 'a1',
      'body': 'b',
      'kind': 'user',
      'meta': meta,
      'createdAt': '2026-11-01T00:00:00Z',
      'ui': ?ui,
      'uiOrigin': ?uiOrigin,
      'cardUi': ?cardUi,
    });

/// 누름이 끝나지 않는 서버 — 누른 뒤 _busy(비활성) 모양을 붙잡아 본다.
ApiClient _hangingApi(Completer<http.Response> gate) =>
    ApiClient(baseUrl: 'http://h', token: 't', httpClient: MockClient((req) => gate.future));

Widget _host(Widget child, Brightness b) => MaterialApp(
      theme: harkroomTheme(b),
      home: I18n(strings: stringsFor('en'), child: Scaffold(body: SingleChildScrollView(child: child))),
    );

final _agentCard = _tree([
  {'id': 'root', 'component': 'Column', 'children': ['b', 'p']},
  {'id': 'b', 'component': 'Button', 'label': 'Go', 'value': 'x'},
  {'id': 'p', 'component': 'ChoicePicker', 'options': [
    {'label': 'Yes', 'value': '0'},
    {'label': 'No', 'value': '1'},
  ]},
]);

final _permMeta = <String, Object?>{
  'kind': 'ask',
  'ask': {
    'options': [
      {'id': 'approve_mandate', 'label': 'Approve'},
      {'id': 'deny', 'label': 'Deny'},
    ],
  },
  'permissionRequest': {
    'kind': 'merge',
    'requestId': 'r1',
    'agentId': 'ag1',
    'once': {'number': 7, 'headSha': 'abc123'},
  },
};

BorderSide _side(WidgetTester tester, Key key, Set<WidgetState> states) {
  final w = tester.widget<OutlinedButton>(find.byKey(key));
  return w.style!.side!.resolve(states)!;
}

Color _listBorder(WidgetTester tester) {
  final c = tester.widget<Container>(find.byKey(const Key('card-choice-list-p')));
  return ((c.decoration! as BoxDecoration).border! as Border).top.color;
}

void main() {
  setUp(() => CardUiFlags.cardUiB.value = true);
  tearDown(() => CardUiFlags.cardUiB.value = CardUiFlags.defaultCardUiB);

  for (final (b, k) in [(Brightness.light, HarkroomTokens.light), (Brightness.dark, HarkroomTokens.dark)]) {
    testWidgets('$b: outline 버튼·선택지 목록 바깥은 fgSubtle, 누르는 중(비활성)엔 border', (tester) async {
      final gate = Completer<http.Response>();
      final m = _msg(ui: _agentCard);
      await tester.pumpWidget(_host(CardUiView(message: m, origin: 'agent', tree: _agentCard, api: _hangingApi(gate)), b));

      final btn = tester.widget<OutlinedButton>(find.byKey(const Key('card-button-b')));
      expect(btn.onPressed, isNotNull);
      expect(_side(tester, const Key('card-button-b'), {}).color, k.fgSubtle);
      expect(_side(tester, const Key('card-button-b'), {WidgetState.disabled}).color, k.border);
      expect(_listBorder(tester), k.fgSubtle);
      // 줄 사이 구분선은 border 그대로
      final row1 = find.descendant(of: find.byKey(const Key('card-choice-p-1')), matching: find.byType(Container)).first;
      final sep = (tester.widget<Container>(row1).decoration! as BoxDecoration).border! as Border;
      expect(sep.top.color, k.border);

      await tester.tap(find.byKey(const Key('card-button-b')));
      await tester.pump();
      expect(tester.widget<OutlinedButton>(find.byKey(const Key('card-button-b'))).onPressed, isNull);
      expect(_listBorder(tester), k.border);
      gate.complete(http.Response('{}', 500));
      await tester.pumpAndSettle();
    });
  }

  testWidgets('계정 고르기 버튼도 카드 안에서만 fgSubtle — 앱 전체 outlinedButtonTheme 은 border 그대로', (tester) async {
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['acc', 'g']},
      {'id': 'acc', 'component': 'AccountSelect'},
      {'id': 'g', 'component': 'GrantButton', 'grant': 'decline'},
    ]);
    final m = _msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: card);
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'server_grant', tree: card, api: _hangingApi(Completer())), Brightness.light));
    const k = HarkroomTokens.light;
    expect(_side(tester, const Key('card-account-acc'), {}).color, k.fgSubtle);
    expect(_side(tester, const Key('card-account-acc'), {WidgetState.disabled}).color, k.border);
    // 거절(outline) 결정 버튼도 같은 테두리
    expect(_side(tester, const Key('card-grant-decline'), {}).color, k.fgSubtle);
    final appSide = harkroomTheme(Brightness.light).outlinedButtonTheme.style!.side!.resolve({})!;
    expect(appSide.color, k.border);
  });
}
