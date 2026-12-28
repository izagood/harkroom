import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/card_press.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// R5 카드 통합 B — Q3 모바일. 층 검사·B 틀·누름 길(닫힌 표)·B2·B3·B6·B9·P5.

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

class _Server {
  final calls = <String>[];
  final bodies = <Object?>[];
  late final api = ApiClient(
    baseUrl: 'http://h',
    token: 't',
    httpClient: MockClient((req) async {
      calls.add('${req.method} ${req.url.path}');
      bodies.add(req.body.isEmpty ? null : jsonDecode(req.body));
      if (req.url.path.endsWith('/merge-accounts')) {
        return http.Response(jsonEncode({'operatorId': null, 'report': {'logins': ['bot-a', 'bot-b'], 'reportedAt': 'x'}}), 200);
      }
      if (req.url.path.contains('ask-answer')) return http.Response(jsonEncode(_msg().toJsonForTest()), 200);
      return http.Response('{}', 200);
    }),
  );
}

extension on MessageRow {
  Map<String, Object?> toJsonForTest() =>
      {'id': id, 'seq': seq, 'channelId': channelId, 'authorId': authorId, 'body': body, 'kind': 'user', 'createdAt': '2026-11-01T00:00:00Z'};
}

Widget _host(Widget child) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(strings: stringsFor('en'), child: Scaffold(body: SingleChildScrollView(child: child))),
    );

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
    'once': {'number': 7, 'headSha': 'abc123', 'reason': 'ci_not_green', 'failedChecks': ['lint']},
  },
};

void main() {
  _p1Tests();

  testWidgets('Q4 approve_turn: 같은 글 선택지에 있을 때만 보이고 ask-answer 로 approve_turn 을 보낸다', (tester) async {
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['g']},
      {'id': 'g', 'component': 'GrantButton', 'grant': 'approve_turn'},
    ]);
    expect(checkUiForTier(card, 'server_grant').ok, isTrue);
    // 선택지에 approve_turn 없음 → 버튼 없음.
    final s = _Server();
    final without = _msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: card);
    await tester.pumpWidget(_host(CardUiView(message: without, origin: 'server_grant', tree: card, api: s.api)));
    expect(find.byKey(const Key('card-grant-approve_turn')), findsNothing);
    final meta = {
      ..._permMeta,
      'ask': {
        'options': [
          {'id': 'approve_mandate', 'label': 'Approve'},
          {'id': 'approve_turn', 'label': 'This turn only'},
          {'id': 'deny', 'label': 'Deny'},
        ],
      },
    };
    final m = _msg(meta: meta, uiOrigin: 'server_grant', cardUi: card);
    await tester.pumpWidget(_host(CardUiView(key: const Key('k2'), message: m, origin: 'server_grant', tree: card, api: s.api)));
    expect(find.text('This turn only'), findsOneWidget);
    await tester.tap(find.byKey(const Key('card-grant-approve_turn')));
    await tester.pumpAndSettle();
    expect(s.calls.single, contains('ask-answer'));
    expect(jsonEncode(s.bodies.single), contains('approve_turn'));
  });

  test('위치나 7일이 없는 까닭이 실린 도구 카드는 서버 그림 대신 앱의 카드가 그린다', () {
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['g']},
      {'id': 'g', 'component': 'GrantButton', 'grant': 'approve'},
    ]);
    bool server(Map<String, Object?> more) => showsServerCardUi(_msg(
        meta: {..._permMeta, 'permissionRequest': {...(_permMeta['permissionRequest']! as Map), 'kind': 'tool', ...more}}, uiOrigin: 'server_grant', cardUi: card));
    expect(server(const {}), isTrue);
    expect(server(const {'place': {'repo': 'acme/web', 'path': 'packages/api'}}), isFalse);
    expect(server(const {'noWeek': 'place_unknown'}), isFalse);
  });

  testWidgets('③ 권한 카드: 모르는 거절 코드는 버튼 아래 ⓘ 한 줄에 code 를 그대로 보인다(시안 v1 ③)', (tester) async {
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['g']},
      {'id': 'g', 'component': 'GrantButton', 'grant': 'approve'},
    ]);
    final api = ApiClient(
      baseUrl: 'http://h',
      token: 't',
      httpClient: MockClient((req) async =>
          http.Response(jsonEncode({'error': {'code': 'request_not_pending', 'message': 'x'}}), 409)),
    );
    final m = _msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: card);
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'server_grant', tree: card, api: api)));
    await tester.tap(find.byKey(const Key('card-grant-approve')));
    await tester.pumpAndSettle();
    expect(find.text("ⓘ Couldn't decide: request_not_pending"), findsOneWidget);
  });

  testWidgets('③ 권한 카드: 다른 길로 결정된 요청(status≠pending)은 버튼이 꺼진다', (tester) async {
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['g', 'o']},
      {'id': 'g', 'component': 'GrantButton', 'grant': 'approve'},
      {'id': 'o', 'component': 'GrantButton', 'grant': 'approve_once'},
    ]);
    final meta = {
      ..._permMeta,
      'permissionRequest': {...(_permMeta['permissionRequest']! as Map), 'status': 'approved_once'},
    };
    final s = _Server();
    final m = _msg(meta: meta, uiOrigin: 'server_grant', cardUi: card);
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'server_grant', tree: card, api: s.api)));
    for (final k in ['card-grant-approve', 'card-grant-approve_once']) {
      final b = tester.widget<ButtonStyleButton>(find.byKey(Key(k)));
      expect(b.onPressed, isNull, reason: k);
    }
    // 버튼만 꺼지면 고장으로 읽힌다 — 결정된 상태를 상태 줄로 보인다(designer #2801).
    expect(find.byKey(const Key('card-status')), findsOneWidget);
    expect(find.text('Approved just this once'), findsOneWidget);
    expect(s.calls, isEmpty);
  });

  testWidgets('Q4 답한 ② 카드: 선택지 접힘, 상태 줄, 남이 답하면 id 앞 8자', (tester) async {
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['p']},
      {'id': 'p', 'component': 'ChoicePicker', 'label': 'Pick', 'options': [
        {'label': 'Red', 'value': 'r'},
        {'label': 'Blue', 'value': 'b'},
      ]},
    ]);
    final meta = {
      'kind': 'ask',
      'ask': {
        'options': [
          {'id': 'o1', 'label': 'Red'},
          {'id': 'o2', 'label': 'Blue'},
        ],
        'answeredWith': 'o2',
        'answeredBy': 'acct-0123456789',
        'answeredAt': '2026-11-01T01:02:00Z',
      },
    };
    final m = _msg(meta: meta, uiOrigin: 'server_choice', cardUi: card);
    expect(showsServerCardUi(m), isTrue);
    final s = _Server();
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'server_choice', tree: card, api: s.api)));
    // 답하면 접는다(12-01) — 선택지 대신 상태 줄이 고른 것을 말한다.
    expect(find.text('○ Red'), findsNothing);
    expect(find.text('◉ Blue'), findsNothing);
    expect(find.byKey(const Key('card-choice-hint-p')), findsNothing);
    final status = tester.widget<Text>(find.byKey(const Key('card-status'))).data!;
    expect(status, startsWith('✓ Blue '));
    expect(status, endsWith(' · acct-012'));
    expect(find.byKey(const Key('card-choice-p-0')), findsNothing);
    expect(s.calls, isEmpty);
  });

  testWidgets('Q4 열린 ② 카드: 힌트가 보이고 누르면 보낸다', (tester) async {
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['p']},
      {'id': 'p', 'component': 'ChoicePicker', 'label': 'Pick', 'options': [
        {'label': 'Red', 'value': 'r'},
        {'label': 'Blue', 'value': 'b'},
      ]},
    ]);
    final meta = {
      'kind': 'ask',
      'ask': {
        'options': [
          {'id': 'o1', 'label': 'Red'},
          {'id': 'o2', 'label': 'Blue'},
        ],
      },
    };
    final m = _msg(meta: meta, uiOrigin: 'server_choice', cardUi: card);
    final s = _Server();
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'server_choice', tree: card, api: s.api)));
    expect(find.text('Picking one sends it right away'), findsOneWidget);
    expect(find.byKey(const Key('card-status')), findsNothing);
    await tester.tap(find.byKey(const Key('card-choice-p-0')));
    await tester.pumpAndSettle();
    expect(s.calls.single, contains('ask-answer'));
  });

  testWidgets('Q4 B4·선택지 A안 #5: ① 그림 버튼을 누르고 성공하면 버튼을 거두고 「✓ 라벨 · 시각」 한 줄로 접는다', (tester) async {
    final ui = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['b']},
      {'id': 'b', 'component': 'Button', 'label': 'Go', 'value': 'go'},
    ]);
    final m = _msg(ui: ui);
    final s = _Server();
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'agent', tree: ui, api: s.api)));
    expect(find.byKey(const Key('card-status')), findsNothing);
    await tester.tap(find.byKey(const Key('card-button-b')));
    await tester.pumpAndSettle();
    expect(s.calls.single, contains('ui-action'));
    final st = tester.widget<Text>(find.byKey(const Key('card-status')));
    expect(st.textSpan!.toPlainText(), startsWith('✓ Go'));
    expect(find.byKey(const Key('card-button-b')), findsNothing);
    expect(find.byKey(const Key('card-caption')), findsNothing);
  });

  testWidgets('선택지 A안 #1·#4: ① 그림 ChoicePicker 는 목록 한 덩이, 머리 없이 꼬리 한 줄', (tester) async {
    final ui = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['q', 'p']},
      {'id': 'q', 'component': 'Text', 'text': 'Which?'},
      {'id': 'p', 'component': 'ChoicePicker', 'options': [
        {'label': 'Red', 'value': 'r'},
        {'label': 'Blue', 'value': 'b'},
      ]},
    ]);
    final s = _Server();
    await tester.pumpWidget(_host(CardUiView(message: _msg(ui: ui), origin: 'agent', tree: ui, api: s.api)));
    expect(find.byKey(const Key('card-grade-badge')), findsNothing);
    expect(find.byKey(const Key('card-choice-hint-p')), findsNothing);
    expect(find.byKey(const Key('card-choice-list-p')), findsOneWidget);
    // 글자 ○ 가 아니라 그린 원 — 라벨만 글자다.
    expect(find.text('Red'), findsOneWidget);
    expect(find.textContaining('○'), findsNothing);
    final caption = tester.widget<Text>(find.byKey(const Key('card-caption'))).data!;
    expect(caption, 'Sends to a1 right away · opens no permission');
    // 꼬리는 선택지 아래다.
    expect(tester.getTopLeft(find.byKey(const Key('card-caption'))).dy,
        greaterThan(tester.getTopLeft(find.byKey(const Key('card-choice-p-1'))).dy));
    // 줄 높이 44 이상(터치 영역).
    expect(tester.getSize(find.byKey(const Key('card-choice-p-0'))).height, greaterThanOrEqualTo(44));

    await tester.tap(find.byKey(const Key('card-choice-p-1')));
    await tester.pumpAndSettle();
    expect(s.bodies.single, {'componentId': 'p', 'value': 'b', 'uiRev': 0});
    expect(find.byKey(const Key('card-choice-list-p')), findsNothing);
    expect(tester.widget<Text>(find.byKey(const Key('card-status'))).textSpan!.toPlainText(), startsWith('✓ Blue'));
  });

  test('선택지 A안 #5: 접는 근거는 내가 누른 이 카드·이 판의 누름 줄뿐이다', () {
    final card = _msg(ui: _tree([{'id': 'root', 'component': 'Button', 'label': 'Go', 'value': 'go'}]));
    MessageRow line(String by, {String messageId = 'm1', int rev = 0}) => MessageRow.fromJson({
          'id': 'l-$by-$messageId-$rev',
          'seq': 2,
          'channelId': 'c1',
          'threadRootId': 'm1',
          'authorId': by,
          'body': '「Go」',
          'kind': 'system',
          'meta': {
            'uiAction': {'messageId': messageId, 'componentId': 'root', 'label': 'Go', 'value': 'go', 'uiRev': rev},
          },
          'createdAt': '2026-11-01T00:05:00Z',
        });
    expect(myPressOf([line('me')], card, 'me')?.label, 'Go');
    // 남이 누른 것은 나에게 열려 있다.
    expect(myPressOf([line('other')], card, 'me'), isNull);
    // 다른 카드·옛 판의 누름은 이 카드를 접지 않는다.
    expect(myPressOf([line('me', messageId: 'm2')], card, 'me'), isNull);
    expect(myPressOf([line('me', rev: 5)], card, 'me'), isNull);
    expect(myPressOf([line('me')], card, null), isNull);
  });

  testWidgets('선택지 A안 #3: ① 그림 누름이 실패하면 선택지를 되살리고 꼬리에 한 줄', (tester) async {
    final ui = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['p']},
      {'id': 'p', 'component': 'ChoicePicker', 'options': [
        {'label': 'Red', 'value': 'r'},
        {'label': 'Blue', 'value': 'b'},
      ]},
    ]);
    final api = ApiClient(baseUrl: 'http://h', token: 't', httpClient: MockClient((_) async => http.Response('{"error":"x"}', 500)));
    await tester.pumpWidget(_host(CardUiView(message: _msg(ui: ui), origin: 'agent', tree: ui, api: api)));
    await tester.tap(find.byKey(const Key('card-choice-p-0')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('card-choice-list-p')), findsOneWidget);
    expect(find.byKey(const Key('card-status')), findsNothing);
    expect(find.byKey(const Key('card-press-failed')), findsOneWidget);
  });

  test('tier-cases.json 과 같은 판정', () {
    final d = jsonDecode(File('../../packages/shared/a2ui/tier-cases.json').readAsStringSync()) as Map;
    for (final c in (d['cases'] as List).cast<Map>()) {
      final r = checkUiForTier(c['ui'], c['tier'] as String);
      expect(r.ok, c['valid'], reason: c['name'] as String);
      if (c['valid'] != true) expect(r.code, c['code'], reason: c['name'] as String);
    }
  });

  test('nit: 라벨 상한은 글자(코드 포인트) 수 — 아스트랄 이모지 40개 통과, 41개 거절', () {
    List<Object?> withLabel(String l) => _tree([
          {'id': 'root', 'component': 'Column', 'children': ['b']},
          {'id': 'b', 'component': 'Button', 'label': l, 'value': 'go'},
        ]);
    final forty = List.filled(40, '😀').join();
    expect(forty.length, 80); // UTF-16 단위로는 80
    expect(a2uiCharCount(forty), 40);
    expect(checkUi(withLabel(forty)).ok, isTrue);
    expect(checkUi(withLabel('$forty😀')).code, 'schema');
  });

  testWidgets('m.ui 에 GrantButton → 트리 전체 거절 상자(에이전트 층)', (tester) async {
    final ui = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['g']},
      {'id': 'g', 'component': 'GrantButton', 'grant': 'approve'},
    ]);
    // uiOrigin 이 server_grant 라고 와도 m.ui 는 에이전트 층이다.
    final m = _msg(ui: ui, uiOrigin: 'server_grant', meta: _permMeta);
    expect(checkUi(ui).code, 'unsupported');
    await tester.pumpWidget(_host(A2uiTierView.agent(message: m, api: _Server().api)));
    expect(find.byKey(const Key('a2ui-rejected')), findsOneWidget);
    expect(find.byKey(const Key('card-grant-approve')), findsNothing);
  });

  testWidgets('B2: enum·meta 가 안 맞으면 버튼이 없다', (tester) async {
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['g1', 'g2']},
      {'id': 'g1', 'component': 'GrantButton', 'grant': 'grant_7d'}, // mergeDenial 없음
      {'id': 'g2', 'component': 'GrantButton', 'grant': 'approve'},
    ]);
    final m = _msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: card);
    expect(showsServerCardUi(m), isTrue);
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'server_grant', tree: card, api: _Server().api)));
    expect(find.byKey(const Key('card-grant-grant_7d')), findsNothing);
    expect(find.byKey(const Key('card-grant-approve')), findsOneWidget);
    expect(find.byKey(const Key('card-seal-header')), findsOneWidget);
  });

  test('B6: cardUi 가 없거나 틀리면 옛 카드(서버 카드 아님)', () {
    expect(showsServerCardUi(_msg(meta: _permMeta, uiOrigin: 'server_grant')), isFalse);
    final wrongTier = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['b']},
      {'id': 'b', 'component': 'Button', 'label': 'x', 'value': 'x'},
    ]);
    expect(showsServerCardUi(_msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: wrongTier)), isFalse);
    expect(showsServerCardUi(_msg(meta: _permMeta, cardUi: wrongTier)), isFalse); // 옛 서버: uiOrigin 없음
    // 판정을 못 지나면 입구도 그리지 않는다(security n1) — 부르는 쪽이 확인을 빼먹어도 옛 카드로 간다.
    expect(serverCardEntry(_msg(meta: _permMeta, uiOrigin: 'server_grant')), isNull);
    expect(serverCardEntry(_msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: wrongTier)), isNull);
    expect(serverCardEntry(_msg(meta: _permMeta, cardUi: wrongTier)), isNull);
  });

  testWidgets('B3: 계정 목록은 누를 때만 받아 온다', (tester) async {
    final s = _Server();
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['acc', 'g']},
      {'id': 'acc', 'component': 'AccountSelect'},
      {'id': 'g', 'component': 'GrantButton', 'grant': 'approve_once'},
    ]);
    final m = _msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: card);
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'server_grant', tree: card, api: s.api)));
    expect(s.calls, isEmpty);
    await tester.tap(find.byKey(const Key('card-account-acc')));
    await tester.pumpAndSettle();
    expect(s.calls, ['GET /agents/ag1/merge-accounts']);
    await tester.tap(find.byKey(const Key('card-account-opt-bot-b')));
    await tester.pump();
    await tester.tap(find.byKey(const Key('card-grant-approve_once')));
    await tester.pumpAndSettle();
    expect(s.calls.last, 'POST /agents/ag1/permission-requests/r1/approve-once');
    expect(s.bodies.last, {'ghUser': 'bot-b', 'relaxChecks': true, 'number': 7, 'headSha': 'abc123', 'failedChecks': ['lint']});
  });

  testWidgets('B9: agent- 글은 평문(자동 링크 없음), 봉인 머리 밖', (tester) async {
    const note = 'see https://example.com/x and [link](https://evil.example)';
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['agent-note', 'g']},
      {'id': 'agent-note', 'component': 'Text', 'text': note},
      {'id': 'g', 'component': 'GrantButton', 'grant': 'decline'},
    ]);
    final m = _msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: card);
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'server_grant', tree: card, api: _Server().api)));
    final w = tester.widget<Text>(find.byKey(const Key('card-text-agent-note')));
    expect(w.data, note); // 마크다운으로 바뀌지 않은 원문
    expect(find.descendant(of: find.byKey(const Key('card-text-agent-note')), matching: find.byType(GestureDetector)), findsNothing);
    expect(find.descendant(of: find.byKey(const Key('card-seal-header')), matching: find.text(note)), findsNothing);
  });

  test('plan_start: 메시지 카드 호스트에서는 0 요청', () async {
    final s = _Server();
    final m = _msg(meta: const {'kind': 'ask', 'ask': {'options': []}}, uiOrigin: 'server_choice');
    var started = 0;
    final r = CardPressRouter(api: s.api, message: m, origin: 'server_choice', planStart: () async => started++);
    final sent = await r.press({'id': 'start', 'component': 'Button', 'label': 'Start', 'value': '0'});
    expect(sent, isFalse);
    expect(s.calls, isEmpty);
    expect(started, 0);
    final board = CardPressRouter(api: s.api, message: m, origin: 'server_choice', host: CardHost.planBoard, planStart: () async => started++);
    expect(await board.press({'id': 'start', 'component': 'Button', 'label': 'Start', 'value': '0'}), isTrue);
    expect(started, 1);
  });

  test('merge-denials/grant · approve-once 는 데스크톱과 같은 길·본문', () async {
    final s = _Server();
    final denial = _msg(meta: const {'mergeDenial': {'agentId': 'ag1', 'denialId': 'd1', 'repo': 'o/r'}}, uiOrigin: 'server_grant');
    final r = CardPressRouter(api: s.api, message: denial, origin: 'server_grant');
    expect(await r.press({'id': 'g', 'component': 'GrantButton', 'grant': 'grant_7d'}), isTrue);
    expect(s.calls.single, 'POST /agents/ag1/merge-denials/d1/grant');
    expect(s.bodies.single, isNull); // 데스크톱도 본문을 보내지 않는다
    // grant_7d 가 아닌 낱말은 이 meta 에서 아무것도 하지 않는다(B2).
    expect(await r.press({'id': 'g', 'component': 'GrantButton', 'grant': 'approve_once'}), isFalse);

    final once = _msg(meta: {
      ..._permMeta,
      'permissionRequest': {'kind': 'merge', 'requestId': 'r1', 'agentId': 'ag1', 'once': {'number': 3, 'headSha': 'h'}},
    }, uiOrigin: 'server_grant');
    await CardPressRouter(api: s.api, message: once, origin: 'server_grant')
        .press({'id': 'g', 'component': 'GrantButton', 'grant': 'approve_once'});
    expect(s.calls.last, 'POST /agents/ag1/permission-requests/r1/approve-once');
    expect(s.bodies.last, {'relaxChecks': false, 'number': 3, 'headSha': 'h'});
  });

  test('ask 답은 트리 값이 아니라 meta 의 option id', () async {
    final s = _Server();
    final m = _msg(meta: const {
      'kind': 'ask',
      'ask': {'options': [{'id': 'opt-yes', 'label': 'Yes'}, {'id': 'opt-no', 'label': 'No'}]},
    }, uiOrigin: 'server_choice');
    final r = CardPressRouter(api: s.api, message: m, origin: 'server_choice');
    final picker = {
      'id': 'choice',
      'component': 'ChoicePicker',
      'options': [{'label': 'Yes', 'value': '0'}, {'label': 'No', 'value': '1'}],
    };
    expect(await r.press(picker, index: 1), isTrue);
    expect(s.calls.single, 'POST /channels/c1/messages/m1/ask-answer');
    expect(s.bodies.single, {'optionId': 'opt-no'});
    expect(await r.press(picker, index: 5), isFalse); // meta 밖 → 요청 없음
    expect(s.calls, hasLength(1));
  });

  test('P5: 에이전트 Button·ChoicePicker → ui-action, 표에 없는 쌍은 아무것도 안 함', () async {
    final s = _Server();
    final m = _msg(ui: const [], uiOrigin: 'agent');
    final r = CardPressRouter(api: s.api, message: m, origin: 'agent');
    expect(await r.press({'id': 'b', 'component': 'Button', 'label': 'Go', 'value': 'go'}), isTrue);
    expect(s.calls.single, 'POST /messages/m1/ui-action');
    expect(s.bodies.single, {'componentId': 'b', 'uiRev': 0});
    expect(await r.press({'id': 'g', 'component': 'GrantButton', 'grant': 'approve'}), isFalse);
    expect(await r.press({'id': 't', 'component': 'TextField', 'label': 'x'}, text: 'hi'), isFalse);
    expect(s.calls, hasLength(1));
  });

  testWidgets('designer Q3-1·2: 거절은 outline, 버튼은 꽉 찬 폭·높이 44', (tester) async {
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['ok', 'no']},
      {'id': 'ok', 'component': 'GrantButton', 'grant': 'approve'},
      {'id': 'no', 'component': 'GrantButton', 'grant': 'decline'},
    ]);
    final m = _msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: card);
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'server_grant', tree: card, api: _Server().api)));
    expect(find.byWidgetPredicate((w) => w is FilledButton && w.key == const Key('card-grant-approve')), findsOneWidget);
    expect(find.byWidgetPredicate((w) => w is OutlinedButton && w.key == const Key('card-grant-decline')), findsOneWidget);
    final ok = tester.getSize(find.byKey(const Key('card-grant-approve')));
    final no = tester.getSize(find.byKey(const Key('card-grant-decline')));
    expect(ok.height, greaterThanOrEqualTo(44));
    expect(ok.width, no.width);
    // 세로로 쌓인다.
    expect(tester.getTopLeft(find.byKey(const Key('card-grant-decline'))).dy,
        greaterThan(tester.getTopLeft(find.byKey(const Key('card-grant-approve'))).dy));
  });

  testWidgets('designer Q3-3·C1: 봉인·배지 문구와 고정 캡션', (tester) async {
    final card = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['ok']},
      {'id': 'ok', 'component': 'GrantButton', 'grant': 'approve'},
    ]);
    final m = _msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: card);
    await tester.pumpWidget(_host(CardUiView(message: m, origin: 'server_grant', tree: card, api: _Server().api)));
    final en = stringsFor('en');
    expect(find.text(en.cardSealHeader), findsOneWidget);
    expect(find.text(en.cardGradeGrant), findsOneWidget);
    expect(en.cardGradeGrant.contains('🔒'), isFalse);
    expect(find.byKey(const Key('card-caption')), findsOneWidget);
    final ko = stringsFor('ko');
    expect(ko.cardSealHeader, '🔒 서버 승인 · 하크룸이 확인한 요청');
    expect(ko.cardGradeGrant, '③ 서버 승인');
    expect(ko.cardPressFailed, '보내지 못했다. 다시 누른다.');
    expect(ko.cardCaptionAgent('bot'), '고르면 바로 bot에게 보냄 · 권한은 열리지 않음');
  });

  test('designer Q3-4: 묶음 줄은 원본 질문, 없을 때만 번호', () {
    final meta = <String, Object?>{
      'askBundle': {
        'items': [
          {'rootId': 'r1', 'prompt': 'Merge #7?'},
          {'rootId': 'r2'},
        ],
      },
    };
    expect(bundlePromptOf(meta, 0), 'Merge #7?');
    expect(bundlePromptOf(meta, 1), isNull);
    expect(bundlePromptOf(meta, 5), isNull);
  });
}

// 카드 통합 P1 — A2uiTierView 입구의 B1 두 겹. 에이전트 그림(m.ui)에 서버 전용 5종을 하나씩 넣는다.
// 첫 겹은 층 판정(거절 상자), 둘째 겹은 그리기 등록(판정을 건너 CardUiView 에 바로 넣어도 5종의 칸이 없다).
final _p1Meta = <String, Object?>{
  ..._permMeta,
  'permissionRequest': {
    'kind': 'merge', 'requestId': 'req-1', 'agentId': 'agent-1', 'target': 'o/r', 'ownerAccountId': 'me',
    'once': {'number': 7, 'headSha': 'abc123'},
  },
};
final _p1Bundle = <String, Object?>{
  'kind': 'askBundle',
  'askBundle': {
    'items': [
      {'rootId': 'r1', 'prompt': 'P', 'options': <Object?>[]},
    ],
  },
};
final _p1ServerOnly = <(String, Map<String, Object?>, Map<String, Object?>, String)>[
  ('TextField', {'component': 'TextField', 'label': 'Reply'}, const {}, 'card-textfield-x'),
  ('BundleRow', {'component': 'BundleRow', 'item': 0}, _p1Bundle, 'card-bundle-x'),
  ('ScopeList', {'component': 'ScopeList', 'rows': [{'field': 'repo', 'value': 'o/r'}]}, const {}, 'card-scope-x'),
  ('GrantButton', {'component': 'GrantButton', 'grant': 'approve'}, _p1Meta, 'card-grant-approve'),
  ('AccountSelect', {'component': 'AccountSelect'}, _p1Meta, 'card-account-x'),
];

void _p1Tests() {
  for (final (name, node, meta, key) in _p1ServerOnly) {
    final ui = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['b', 'x']},
      {'id': 'b', 'component': 'Button', 'label': 'Go', 'value': 'go'},
      {'id': 'x', ...node},
    ]);
    testWidgets('P1 첫 겹: m.ui 에 $name → 거절 상자, 누를 칸 0', (tester) async {
      await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui: ui, meta: meta), api: _Server().api)));
      expect(find.byKey(const Key('a2ui-rejected')), findsOneWidget);
      expect(find.byType(ButtonStyleButton), findsNothing);
      expect(find.byType(EditableText), findsNothing);
      expect(find.byType(InkWell), findsNothing);
    });
    testWidgets('P1 둘째 겹: 판정을 건너도 agent 층에서 $name 는 그려지지 않는다', (tester) async {
      await tester.pumpWidget(_host(CardUiView(message: _msg(ui: ui, meta: meta), origin: 'agent', tree: ui, api: _Server().api)));
      expect(find.byKey(Key(key)), findsNothing);
      expect(find.byType(EditableText), findsNothing);
      // 에이전트 버튼 하나만 남는다.
      expect(find.text('Go'), findsOneWidget);
      expect(find.byKey(const Key('card-button-b')), findsOneWidget);
    });
  }
  test('P1 등록 표: agent 층은 비고 server 층은 자기 것만', () {
    for (final (name, _, _, _) in _p1ServerOnly) {
      expect(serverOnlyAllowed('agent', name), isFalse);
    }
    expect(serverOnlyAllowed('server_choice', 'TextField'), isTrue);
    expect(serverOnlyAllowed('server_choice', 'GrantButton'), isFalse);
    expect(serverOnlyAllowed('server_grant', 'GrantButton'), isTrue);
    expect(serverOnlyAllowed('server_grant', 'TextField'), isFalse);
    expect(serverOnlyAllowed('nope', 'TextField'), isFalse);
  });

  // 카드 통합 P2~P4: server_choice·server_grant 둘 다 새 입구(A2uiTierView.server)를 지나 CardUiView 를 그린다.
  testWidgets('serverCardEntry: server_choice·server_grant 은 A2uiTierView.server 를 지나 그린다', (tester) async {
    final choice = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['p']},
      {'id': 'p', 'component': 'ChoicePicker', 'label': 'Pick', 'options': [
        {'label': 'Red', 'value': 'r'},
        {'label': 'Blue', 'value': 'b'},
      ]},
    ]);
    final grant = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['g2']},
      {'id': 'g2', 'component': 'GrantButton', 'grant': 'approve'},
    ]);
    final cases = <String, MessageRow>{
      'server_choice': _msg(meta: const {'kind': 'ask', 'ask': {'options': [{'id': 'o1', 'label': 'Red'}, {'id': 'o2', 'label': 'Blue'}]}}, uiOrigin: 'server_choice', cardUi: choice),
      'server_grant': _msg(meta: _permMeta, uiOrigin: 'server_grant', cardUi: grant),
    };
    for (final e in cases.entries) {
      expect(showsServerCardUi(e.value), isTrue, reason: e.key);
      await tester.pumpWidget(_host(serverCardEntry(e.value, key: Key('entry-${e.key}'))!));
      final viaTierView = find.byWidgetPredicate((w) => w is A2uiTierView && w.tier == e.key);
      expect(viaTierView, findsOneWidget, reason: e.key);
      expect(find.byType(CardUiView), findsOneWidget, reason: e.key);
      final card = tester.widget<CardUiView>(find.byType(CardUiView));
      expect(card.origin, e.key);
      expect(find.byKey(Key('entry-${e.key}')), findsOneWidget);
    }
  });
}
