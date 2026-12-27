import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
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
  String code = 'x';
  late final api = ApiClient(
    baseUrl: 'http://h',
    token: 't',
    httpClient: MockClient((req) async {
      bodies.add(req.body.isEmpty ? null : jsonDecode(req.body));
      if (status == 0) throw http.ClientException('offline');
      if (status != 200) return http.Response(jsonEncode({'error': {'code': code, 'message': 'x'}}), status);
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
    expect(pickStyle.decorationStyle, TextDecorationStyle.dotted);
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

  // 보류 줄(시안 B) — 옛 「답하지 않기」 자리. `ask-close` 에 reason held.
  Map<String, Object?> openFor(Map<String, Object?> to, [Map<String, Object?> top = const {}]) {
    final m = _ask();
    (m['ask'] as Map)['to'] = to;
    return {...m, ...top};
  }

  String hm(String iso) {
    final l = DateTime.parse(iso).toLocal();
    return '${l.hour.toString().padLeft(2, '0')}:${l.minute.toString().padLeft(2, '0')}';
  }

  testWidgets('열린 ② 카드 끝에 폭 전체 점선과 보류 줄 — 누르면 reason held, 200 만으로는 「보류함」을 그리지 않는다', (tester) async {
    final s = _Server();
    await tester.pumpWidget(hostAsMe(CardUiView(message: _msg(openFor({'kind': 'human'})), origin: 'server_choice', tree: _card, api: s.api)));
    final card = tester.getRect(find.byKey(const Key('card-ui-m1')));
    final divider = tester.getRect(find.byKey(const Key('ask-hold-divider-m1')));
    // 테두리 1px 안쪽 폭 전체, 선택지·Reply 아래.
    expect(divider.left, closeTo(card.left, 1.01));
    expect(divider.right, closeTo(card.right, 1.01));
    expect(divider.top, greaterThan(tester.getRect(find.byType(TextField)).bottom));
    expect(tester.getSize(find.byKey(const Key('ask-hold-m1'))).height, greaterThanOrEqualTo(44));
    final label = tester.widget<Text>(find.text('Not now (hold)'));
    expect(label.style!.fontSize, 13);
    expect(label.style!.color, HarkroomTokens.light.fgMuted);
    expect(label.style!.decorationStyle, TextDecorationStyle.dotted);
    expect(tester.widget<Text>(find.text('The card stays \u2014 you can pick later')).style!.color, HarkroomTokens.light.fgSubtle);

    await tester.tap(find.byKey(const Key('ask-hold-m1')));
    await tester.pumpAndSettle();
    expect(s.bodies.single, {'reason': 'held'});
    // 이 글의 meta 는 그대로다(응답이 200 일 뿐) — 보류라고 그리지 않는다.
    expect(find.textContaining('On hold'), findsNothing);
    expect(find.byKey(const Key('card-status')), findsNothing);
    expect(find.byKey(const Key('card-choice-p-0')), findsOneWidget);
    expect(find.byKey(const Key('ask-hold-m1')), findsOneWidget);
  });

  testWidgets('보류 줄은 답할 사람의 보류할 수 있는 ② 카드에만 — 권한·머지 거절·사슬·멈춤·특정 계정 앞·나를 모를 때는 없다', (tester) async {
    for (final meta in [
      openFor({'kind': 'human'}, {'permissionRequest': <String, Object?>{'status': 'pending'}}),
      openFor({'kind': 'human'}, {'permissionMirror': <String, Object?>{}}),
      openFor({'kind': 'human'}, {'mergeDenial': <String, Object?>{}}),
      openFor({'kind': 'human'}, {'chainBackstop': <String, Object?>{}}),
      openFor({'kind': 'human'}, {'loopStall': <String, Object?>{}}),
      openFor({'kind': 'account', 'accountId': 'me'}),
      openFor({'kind': 'account', 'accountId': 'agent-2'}),
    ]) {
      await tester.pumpWidget(hostAsMe(CardUiView(key: UniqueKey(), message: _msg(meta), origin: 'server_choice', tree: _card, api: _Server().api)));
      expect(find.byKey(const Key('ask-hold-m1')), findsNothing, reason: '$meta');
      expect(find.byKey(const Key('ask-hold-divider-m1')), findsNothing, reason: '$meta');
    }
    // 나를 모르면(계정 없음) 답할 사람인지 알 수 없다.
    await tester.pumpWidget(_host(CardUiView(key: UniqueKey(), message: _msg(openFor({'kind': 'human'})), origin: 'server_choice', tree: _card, api: _Server().api)));
    expect(find.byKey(const Key('ask-hold-m1')), findsNothing);
    // ③ 봉인 카드·묶음 결정 줄에 끼운 카드에도 없다.
    await tester.pumpWidget(hostAsMe(CardUiView(
        key: UniqueKey(), message: _msg(openFor({'kind': 'human'})), origin: 'server_choice', tree: _card, api: _Server().api, answerOption: (_) async {})));
    expect(find.byKey(const Key('ask-hold-m1')), findsNothing);
  });

  testWidgets('보류한 ② 카드: 「⏸ 보류함 시각 · 나중에 고를 수 있다」 + 「그래도 고르기」, 접히고 내 차례가 빠진다 — 펼쳐도 보류 줄은 없다', (tester) async {
    final s = _Server();
    await tester.pumpWidget(hostAsMe(CardUiView(message: _msg(closedBy('held')), origin: 'server_choice', tree: _card, api: s.api)));
    expect(tester.widget<Text>(find.byKey(const Key('card-status'))).data, '\u23F8 On hold ${hm('2026-12-01T09:00:00Z')} · You can still pick');
    expect(find.byKey(const Key('card-choice-p-0')), findsNothing);
    expect(find.byType(TextField), findsNothing);
    expect(find.byKey(const Key('card-my-turn')), findsNothing);
    expect(find.byKey(const Key('ask-hold-m1')), findsNothing);
    expect(find.text('Pick anyway (2)'), findsOneWidget);
    await tester.tap(find.byKey(const Key('card-pick-anyway-m1')));
    await tester.pump();
    expect(find.byKey(const Key('card-choice-p-1')), findsOneWidget);
    expect(find.byKey(const Key('ask-hold-m1')), findsNothing);
    expect(find.text('Not now (hold)'), findsNothing);
    await tester.tap(find.byKey(const Key('card-choice-p-1')));
    await tester.pumpAndSettle();
    expect(s.bodies.single, {'optionId': 'o2'});
  });

  testWidgets('보류한 ② 카드를 답할 사람이 아닌 이가 보면 누가 보류했는지 — 「그래도 고르기」는 없다', (tester) async {
    final meta = closedBy('held');
    (meta['ask'] as Map)
      ..['to'] = {'kind': 'account', 'accountId': 'agent-2'}
      ..['closedBy'] = 'h1';
    final app = AppState(sessions: SessionStore.inMemory())
      ..me = const MeView(id: 'me', handle: 'me', displayName: 'Me', isAdmin: false)
      ..accounts['h1'] = const AccountView(id: 'h1', handle: 'tester', displayName: 'Tester One', isAgent: false, isDisabled: false, avatarAttachmentId: null);
    await tester.pumpWidget(MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(
          strings: stringsFor('en'),
          child: AppScope(
              state: app,
              child: Scaffold(body: CardUiView(message: _msg(meta), origin: 'server_choice', tree: _card, api: _Server().api)))),
    ));
    expect(tester.widget<Text>(find.byKey(const Key('card-status'))).data, '\u23F8 On hold ${hm('2026-12-01T09:00:00Z')} · held by Tester One');
    expect(find.byKey(const Key('card-pick-anyway-m1')), findsNothing);
    expect(find.byKey(const Key('card-choice-p-0')), findsNothing);
  });

  testWidgets('보류 거절(409)은 줄을 되돌리고 회색 안내 한 줄, 닿지 못하면 빨간 줄', (tester) async {
    final s = _Server()
      ..status = 409
      ..code = 'hold_not_allowed';
    await tester.pumpWidget(hostAsMe(CardUiView(message: _msg(openFor({'kind': 'human'})), origin: 'server_choice', tree: _card, api: s.api)));
    await tester.tap(find.byKey(const Key('ask-hold-m1')));
    await tester.pumpAndSettle();
    final note = tester.widget<Text>(find.byKey(const Key('ask-hold-note-m1')));
    expect(note.data, contains('This card can\u2019t be put on hold'));
    expect(note.style!.color, HarkroomTokens.light.fgMuted);
    expect(find.text('Not now (hold)'), findsOneWidget);
    expect(find.byType(SnackBar), findsNothing);

    s.code = 'already_answered';
    await tester.tap(find.byKey(const Key('ask-hold-m1')));
    await tester.pumpAndSettle();
    expect(tester.widget<Text>(find.byKey(const Key('ask-hold-note-m1'))).data,
        contains('Couldn\u2019t hold \u2014 the card was answered or closed meanwhile'));

    s.status = 0;
    await tester.tap(find.byKey(const Key('ask-hold-m1')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('ask-hold-note-m1')), findsNothing);
    expect(tester.widget<Text>(find.byKey(const Key('ask-hold-failed-m1'))).style!.color, HarkroomTokens.light.danger);
    expect(find.text('Not now (hold)'), findsOneWidget);
    expect(find.textContaining('On hold'), findsNothing);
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

  // 멈춤 카드(`meta.loopStall`) — 서버 글자는 한국어 고정이라 이름·설명을 선택지 id 로 앱 사전에서 찾는다. 설명은 이름 아래에 늘 보인다.
  testWidgets('멈춤 카드: 선택지 이름·설명이 앱 언어로, 설명은 이름 아래에 — 모르는 id·보통 카드는 서버 글자 그대로', (tester) async {
    Map<String, Object?> stall(List<Map<String, Object?>> options, {String? answeredWith}) => {
          'kind': 'ask',
          'ask': {
            'options': options,
            'answeredWith': ?answeredWith,
            'answeredAt': answeredWith == null ? null : '2026-12-01T08:58:00Z',
          },
          'loopStall': {'workId': 'w1', 'round': 3, 'idle': 3},
        };
    final three = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['p']},
      {'id': 'p', 'component': 'ChoicePicker', 'options': [
        {'label': '계속', 'value': '0'},
        {'label': '방향 바꿈', 'value': '1'},
        {'label': '목적 닫기', 'value': '2'},
      ]},
    ]);
    final opts = [
      {'id': 'continue', 'label': '계속'},
      {'id': 'redirect', 'label': '방향 바꿈', 'hint': '일은 닫지 않는다'},
      {'id': 'close', 'label': '목적 닫기'},
    ];
    await tester.pumpWidget(_host(CardUiView(message: _msg(stall(opts)), origin: 'server_choice', tree: three, api: _Server().api)));
    expect(find.text('Continue — re-check'), findsOneWidget);
    expect(find.text('Change direction'), findsOneWidget);
    expect(find.text('Close objective'), findsOneWidget);
    expect(find.byKey(const Key('card-choice-option-hint-p-0')), findsNothing);
    expect(tester.widget<Text>(find.byKey(const Key('card-choice-option-hint-p-1'))).data,
        'Keeps the work open — the agent asks you what to change');
    expect(tester.widget<Text>(find.byKey(const Key('card-choice-option-hint-p-2'))).data, "Closes this thread's work without waking the agent");
    // 설명은 이름 아래에 선다.
    expect(tester.getTopLeft(find.byKey(const Key('card-choice-option-hint-p-1'))).dy,
        greaterThan(tester.getTopLeft(find.text('Change direction')).dy));
    // 넘겨받은 일의 [그만두기] + 모르는 id.
    final handed = [
      {'id': 'continue', 'label': '계속'},
      {'id': 'wrap_up', 'label': '그만두기', 'hint': '담당이 실패 보고로 이 일을 닫고 넘긴 쪽에 알린다'},
      {'id': 'later', 'label': '서버 글자', 'hint': '서버 설명'},
    ];
    await tester.pumpWidget(_host(CardUiView(key: UniqueKey(), message: _msg(stall(handed)), origin: 'server_choice', tree: three, api: _Server().api)));
    expect(find.text('Stop this work'), findsOneWidget);
    expect(find.text('The agent closes this work with a failure report and tells whoever handed it off'), findsOneWidget);
    expect(find.text('목적 닫기'), findsOneWidget);
    expect(tester.widget<Text>(find.byKey(const Key('card-choice-option-hint-p-2'))).data, '서버 설명');
    // 답한 뒤의 상태 줄도 같은 이름.
    await tester.pumpWidget(_host(CardUiView(
        key: UniqueKey(), message: _msg(stall(opts, answeredWith: 'redirect')), origin: 'server_choice', tree: three, api: _Server().api)));
    expect(tester.widget<Text>(find.byKey(const Key('card-status'))).data, startsWith('✓ Change direction '));
    // 보통 선택 카드: 서버 이름 그대로, 서버 설명이 있으면 보인다. 선택지 수가 어긋나면 설명 없이 그린다.
    final plain = {
      'kind': 'ask',
      'ask': {
        'options': [
          {'id': 'o1', 'label': 'Tomorrow', 'hint': 'After the release'},
          {'id': 'o2', 'label': 'Today'},
        ],
      },
    };
    await tester.pumpWidget(_host(CardUiView(key: UniqueKey(), message: _msg(plain), origin: 'server_choice', tree: _card, api: _Server().api)));
    expect(tester.widget<Text>(find.byKey(const Key('card-choice-option-hint-p-0'))).data, 'After the release');
    expect(find.byKey(const Key('card-choice-option-hint-p-1')), findsNothing);
    await tester.pumpWidget(_host(CardUiView(key: UniqueKey(), message: _msg(plain), origin: 'server_choice', tree: three, api: _Server().api)));
    expect(find.byKey(const Key('card-choice-option-hint-p-0')), findsNothing);
    expect(find.text('계속'), findsOneWidget);
  });
}
