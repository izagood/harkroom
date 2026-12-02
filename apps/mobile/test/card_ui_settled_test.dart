import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/card_flags.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/tokens.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// ② 선택 카드(server_choice)의 답한 뒤 모양 — 12-01 실기기 신고 두 건:
/// ① 답을 골라 「✓ 라벨 시각」 줄이 섰는데 선택지와 Reply 칸이 그대로 남는다(옛 AskCard 는 접었다).
/// ② Reply 에 쓰고 보내기를 누르면 보내지지만 입력칸 글이 남는다.

List<Object?> _tree(List<Map<String, Object?>> components) => [
      {'version': '1.0', 'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 's1', 'components': components}},
    ];

// 서버가 ② 카드에 세우는 모양: 물음 Text + ChoicePicker + Reply TextField.
final _card = _tree([
  {'id': 'root', 'component': 'Column', 'children': ['q', 'p', 'r']},
  {'id': 'q', 'component': 'Text', 'text': 'When?'},
  {'id': 'p', 'component': 'ChoicePicker', 'options': [
    {'label': 'Tomorrow', 'value': 'o1'},
    {'label': 'Today', 'value': 'o2'},
  ]},
  {'id': 'r', 'component': 'TextField', 'label': 'Reply'},
]);

Map<String, Object?> _ask({String? answeredWith, String? answeredText, String? closedAt}) => {
      'kind': 'ask',
      'ask': {
        'options': [
          {'id': 'o1', 'label': 'Tomorrow'},
          {'id': 'o2', 'label': 'Today'},
        ],
        'answeredWith': ?answeredWith,
        'answeredText': ?answeredText,
        'answeredAt': answeredWith == null ? null : '2026-12-01T08:58:00Z',
        'closedAt': ?closedAt,
      },
    };

MessageRow _msg(Map<String, Object?> meta) => MessageRow.fromJson({
      'id': 'm1',
      'seq': 1,
      'channelId': 'c1',
      'authorId': 'a1',
      'body': 'b',
      'kind': 'user',
      'meta': meta,
      'createdAt': '2026-12-01T08:00:00Z',
      'uiOrigin': 'server_choice',
      'cardUi': _card,
    });

class _Server {
  final bodies = <Object?>[];
  int status = 200;
  late final api = ApiClient(
    baseUrl: 'http://h',
    token: 't',
    httpClient: MockClient((req) async {
      bodies.add(req.body.isEmpty ? null : jsonDecode(req.body));
      if (status != 200) return http.Response('{"error":"x"}', status);
      return http.Response(
        jsonEncode({'id': 'm1', 'seq': 1, 'channelId': 'c1', 'authorId': 'a1', 'body': 'b', 'kind': 'user', 'createdAt': '2026-12-01T08:00:00Z'}),
        200,
      );
    }),
  );
}

Widget _host(Widget child) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(strings: stringsFor('en'), child: Scaffold(body: SingleChildScrollView(child: child))),
    );

String _fieldText(WidgetTester tester) => tester.widget<TextField>(find.byType(TextField)).controller!.text;

void main() {
  setUp(() => CardUiFlags.cardUiB.value = true);
  tearDown(() => CardUiFlags.cardUiB.value = CardUiFlags.defaultCardUiB);

  testWidgets('열린 ② 카드: 선택지·Reply 칸이 보인다', (tester) async {
    await tester.pumpWidget(_host(CardUiView(message: _msg(_ask()), origin: 'server_choice', tree: _card, api: _Server().api)));
    expect(find.byKey(const Key('card-choice-p-0')), findsOneWidget);
    expect(find.byType(TextField), findsOneWidget);
    expect(find.byKey(const Key('card-status')), findsNothing);
  });

  testWidgets('① 선택지로 답한 ② 카드는 접힌다 — 선택지·Reply 칸 없이 물음과 「✓ 라벨 시각」 줄만', (tester) async {
    await tester.pumpWidget(_host(CardUiView(message: _msg(_ask(answeredWith: 'o2')), origin: 'server_choice', tree: _card, api: _Server().api)));
    expect(find.byKey(const Key('card-text-q')), findsOneWidget);
    expect(find.byKey(const Key('card-choice-p-0')), findsNothing);
    expect(find.byKey(const Key('card-choice-p-1')), findsNothing);
    expect(find.byType(TextField), findsNothing);
    expect(tester.widget<Text>(find.byKey(const Key('card-status'))).data, startsWith('✓ Today '));
  });

  testWidgets('① 글로 답했거나 답 없이 닫힌 ② 카드도 접힌다', (tester) async {
    await tester.pumpWidget(_host(CardUiView(
        message: _msg(_ask(answeredWith: '__text__', answeredText: 'later pls')), origin: 'server_choice', tree: _card, api: _Server().api)));
    expect(find.byKey(const Key('card-choice-p-0')), findsNothing);
    expect(find.byType(TextField), findsNothing);
    expect(tester.widget<Text>(find.byKey(const Key('card-status'))).data, startsWith('✓ later pls '));

    await tester.pumpWidget(_host(CardUiView(
        key: const Key('k2'), message: _msg(_ask(closedAt: '2026-12-01T09:00:00Z')), origin: 'server_choice', tree: _card, api: _Server().api)));
    expect(find.byKey(const Key('card-choice-p-0')), findsNothing);
    expect(find.byType(TextField), findsNothing);
    expect(find.byKey(const Key('card-status')), findsOneWidget);
  });

  // 소유자 지적 2026-12-02: 사람이 스레드에 새 글을 써서 답 없이 닫힌(`replied`) 카드를 다시 열어 고를 수 없었다 — 옛 AskCard 의
  // 「그래도 고르기」가 B 틀에 없었다. 서버는 이 사유로 닫힌 카드의 늦은 답을 받는다(ask.rs answer_ask_row).
  Widget hostAsMe(Widget child) {
    final app = AppState(sessions: SessionStore.inMemory())
      ..me = const MeView(id: 'me', handle: 'me', displayName: 'Me', isAdmin: false);
    return MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(strings: stringsFor('en'), child: AppScope(state: app, child: Scaffold(body: SingleChildScrollView(child: child)))),
    );
  }

  Map<String, Object?> closedBy(String reason, {String? answeredWith}) {
    final m = _ask(closedAt: '2026-12-01T09:00:00Z', answeredWith: answeredWith);
    (m['ask'] as Map)
      ..['to'] = {'kind': 'human'}
      ..['closedReason'] = reason;
    return m;
  }

  testWidgets('글로 답해 닫힌 ② 카드는 「그래도 고르기」로 다시 열어 고른다 — 답이 그 카드로 간다', (tester) async {
    final s = _Server();
    await tester.pumpWidget(hostAsMe(CardUiView(message: _msg(closedBy('replied')), origin: 'server_choice', tree: _card, api: s.api)));
    expect(find.byKey(const Key('card-choice-p-1')), findsNothing);
    expect(find.byKey(const Key('card-status')), findsOneWidget);
    // 누르는 칸은 44pt 이상(designer n2)
    expect(tester.getSize(find.byKey(const Key('card-pick-anyway-m1'))).height, greaterThanOrEqualTo(44));
    // 제목처럼 보이지 않게 흐린 글색 + 점선 밑줄(데스크톱과 같은 꼴, designer nit)
    final pickStyle = tester.widget<Text>(find.descendant(of: find.byKey(const Key('card-pick-anyway-m1')), matching: find.byType(Text))).style!;
    expect(pickStyle.color, HarkroomTokens.light.fgMuted);
    expect(pickStyle.decoration, TextDecoration.underline);
    expect(pickStyle.decorationStyle, TextDecorationStyle.dashed);
    await tester.tap(find.byKey(const Key('card-pick-anyway-m1')));
    await tester.pump();
    expect(find.byKey(const Key('card-pick-anyway-m1')), findsNothing);
    await tester.tap(find.byKey(const Key('card-choice-p-1')));
    await tester.pumpAndSettle();
    expect(s.bodies.single, {'optionId': 'o2'});
  });

  testWidgets('답한 카드·대체·만료·답하지 않기로 닫힌 카드는 다시 열 수 없다', (tester) async {
    for (final meta in [
      closedBy('replied', answeredWith: 'o1'),
      closedBy('superseded'),
      closedBy('expired'),
      closedBy('declined'),
    ]) {
      await tester.pumpWidget(hostAsMe(CardUiView(key: UniqueKey(), message: _msg(meta), origin: 'server_choice', tree: _card, api: _Server().api)));
      expect(find.byKey(const Key('card-pick-anyway-m1')), findsNothing, reason: '$meta');
      expect(find.byKey(const Key('card-choice-p-0')), findsNothing, reason: '$meta');
    }
  });

  testWidgets('② 보내기가 성공하면 입력칸을 비운다', (tester) async {
    final s = _Server();
    await tester.pumpWidget(_host(CardUiView(message: _msg(_ask()), origin: 'server_choice', tree: _card, api: s.api)));
    await tester.enterText(find.byType(TextField), 'later pls');
    await tester.tap(find.text('Send'));
    await tester.pumpAndSettle();
    expect(s.bodies.single, {'text': 'later pls'});
    expect(_fieldText(tester), isEmpty);
  });

  testWidgets('② 보내기가 실패하면 쓴 글을 남긴다(다시 보낼 수 있게)', (tester) async {
    final s = _Server()..status = 500;
    await tester.pumpWidget(_host(CardUiView(message: _msg(_ask()), origin: 'server_choice', tree: _card, api: s.api)));
    await tester.enterText(find.byType(TextField), 'later pls');
    await tester.tap(find.text('Send'));
    await tester.pumpAndSettle();
    expect(_fieldText(tester), 'later pls');
  });
}
