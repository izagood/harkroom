// 보류 줄(「지금은 안 고름」, `ask-close` `reason: held`) — 옛 AskCard 가 진짜 AppState·ApiClient 로 보내고,
// **서버가 돌려준 글의 `ask.closedReason` 으로만** 「보류함」을 그린다(200 이었다는 것만으로 그리지 않는다).
import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/ask.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/ws.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/ask_card.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/tokens.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

const _opts = [
  {'id': 'a', 'label': '줄인다'},
  {'id': 'b', 'label': '그대로'},
];

const _heldAt = '2026-12-05T09:07:00Z';

Map<String, Object?> _meta([Map<String, Object?> ask = const {}, Map<String, Object?> top = const {}]) => {
      'kind': 'ask',
      'ask': {'options': _opts, 'to': {'kind': 'human'}, ...ask},
      ...top,
    };

Map<String, Object?> _json(Map<String, Object?> meta) => {
      'id': 'm1', 'seq': 1, 'channelId': 'c1', 'threadRootId': null, 'authorId': 'agent-1', 'body': '골라 줘',
      'kind': 'user', 'meta': meta, 'createdAt': '2026-12-05T09:00:00Z',
    };

String _hm(String iso) {
  final l = DateTime.parse(iso).toLocal();
  return '${l.hour.toString().padLeft(2, '0')}:${l.minute.toString().padLeft(2, '0')}';
}

http.Response _res(Object body, int status) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

/// 서버 대역 — `ask-close` 의 답과 다시 받기(`GET /messages/m1`)의 답을 시험이 정한다.
class _Server {
  /// `ask-close` 로 온 본문.
  final closes = <Object?>[];
  Future<http.Response> Function()? onClose;
  Map<String, Object?> refetch = _json(_meta());

  late final client = MockClient((req) async {
    final path = req.url.path;
    if (path == '/auth/me') return _res({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false}, 200);
    if (path == '/channels') return _res({'channels': <Object?>[]}, 200);
    if (path == '/accounts') return _res({'accounts': <Object?>[]}, 200);
    if (path == '/reads') return _res({'reads': <Object?>[]}, 200);
    if (path.startsWith('/inbox') && req.method == 'GET') return _res({'entries': <Object?>[]}, 200);
    if (path == '/channels/c1/messages/m1/ask-close' && req.method == 'POST') {
      closes.add(jsonDecode(req.body));
      return onClose!();
    }
    if (path == '/messages/m1' && req.method == 'GET') return _res(refetch, 200);
    return _res({'error': {'code': 'not_found', 'message': path}}, 404);
  });
}

Future<WsConnection> _noSocket(Uri _) async => throw StateError('시험에서는 소켓을 열지 않는다');

void main() {
  late _Server server;
  late AppState app;

  Future<void> boot(WidgetTester tester, Map<String, Object?> meta) async {
    server = _Server();
    app = AppState(
      sessions: SessionStore.inMemory(
          seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
        ],
      })),
      apiFactory: (base, token) => ApiClient(baseUrl: base, token: token, httpClient: server.client),
      connector: _noSocket,
    );
    await tester.runAsync(app.boot);
    app.accounts['h1'] = const AccountView(
        id: 'h1', handle: 'tester', displayName: '시험자', isAgent: false, isDisabled: false, avatarAttachmentId: null);
    app.messages['c1'] = [MessageRow.fromJson(_json(meta))];
    await tester.pumpWidget(MaterialApp(
      // 한 시험에서 여러 번 세울 때 앞 카드의 화면 상태가 남지 않게.
      key: UniqueKey(),
      theme: harkroomTheme(Brightness.light),
      home: I18n(
        strings: stringsFor('ko'),
        child: AppScope(
          state: app,
          child: Scaffold(
            body: SingleChildScrollView(
              // 카드는 **앱 상태의 글**로 그린다 — 서버가 돌려준 행이 그 자리를 덮으면 다시 그려진다.
              child: Builder(builder: (context) {
                final m = context.app.messages['c1']!.single;
                return AskCard(message: m, ask: AskMeta.read(m.meta)!);
              }),
            ),
          ),
        ),
      ),
    ));
    await tester.pump();
  }

  /// 보류 줄을 누르고 왕복이 끝날 때까지 기다린다.
  Future<void> tapHold(WidgetTester tester) async {
    await tester.tap(find.byKey(const Key('ask-hold-m1')));
    await tester.pumpAndSettle();
  }

  testWidgets('열린 카드 끝에 점선과 보류 줄이 선다 — 44pt, 흐린 글 + 점선 밑줄, 덧말은 아랫줄. 「답하지 않기」는 없다', (tester) async {
    await boot(tester, _meta());
    expect(find.text('답하지 않기'), findsNothing);
    expect(find.byKey(const Key('ask-decline-m1')), findsNothing);
    expect(tester.getSize(find.byKey(const Key('ask-hold-m1'))).height, greaterThanOrEqualTo(44));
    final label = tester.widget<Text>(find.text('지금은 안 고름(보류)'));
    expect(label.style!.fontSize, 13);
    expect(label.style!.color, HarkroomTokens.light.fgMuted);
    expect(label.style!.decorationStyle, TextDecorationStyle.dotted);
    final why = tester.widget<Text>(find.text('카드는 남고 나중에 고를 수 있다'));
    expect(why.style!.fontSize, 12);
    expect(why.style!.color, HarkroomTokens.light.fgSubtle);
    expect(tester.getTopLeft(find.text('카드는 남고 나중에 고를 수 있다')).dy,
        greaterThan(tester.getTopLeft(find.text('지금은 안 고름(보류)')).dy));
    // 점선은 카드 폭 전체, 마지막 선택지·입력칸 아래.
    final card = tester.getRect(find.byKey(const Key('ask-m1')));
    final divider = tester.getRect(find.byKey(const Key('ask-hold-divider-m1')));
    expect(divider.left, card.left);
    expect(divider.right, card.right);
    expect(divider.top, greaterThan(tester.getRect(find.byKey(const Key('ask-write-m1'))).bottom));
  });

  testWidgets('누르면 reason held 를 보내고, 돌아온 글이 보류면 「보류함」 + 「그래도 고르기」 — 펼쳐도 보류 줄은 다시 서지 않는다', (tester) async {
    await boot(tester, _meta());
    server.onClose = () async => _res(_json(_meta({'closedAt': _heldAt, 'closedBy': 'me-1', 'closedReason': 'held'})), 200);
    await tapHold(tester);
    expect(server.closes, [
      {'reason': 'held'},
    ]);
    expect(find.text('⏸ 보류함 ${_hm(_heldAt)} · 나중에 고를 수 있다'), findsOneWidget);
    expect(find.byKey(const Key('ask-option-m1-a')), findsNothing);
    expect(find.byKey(const Key('ask-write-m1')), findsNothing);
    expect(find.byKey(const Key('ask-hold-m1')), findsNothing);
    expect(find.text('—'), findsNothing);
    // 「내 차례」 강조가 빠진다.
    expect(tester.widget<Card>(find.byKey(const Key('ask-m1'))).color, isNull);

    expect(find.text('그래도 고르기 (2)'), findsOneWidget);
    await tester.tap(find.byKey(const Key('ask-pick-anyway-m1')));
    await tester.pump();
    expect(find.byKey(const Key('ask-option-m1-a')), findsOneWidget);
    expect(find.byKey(const Key('ask-hold-m1')), findsNothing);
    expect(find.text('지금은 안 고름(보류)'), findsNothing);
  });

  testWidgets('200 이어도 돌아온 글이 보류가 아니면 「보류함」을 그리지 않는다 — 그 글대로 선다', (tester) async {
    // 그 사이 답이 선 글이 돌아왔다.
    await boot(tester, _meta());
    server.onClose = () async => _res(_json(_meta({'answeredWith': 'b', 'answeredBy': 'h1'})), 200);
    await tapHold(tester);
    expect(find.textContaining('보류함'), findsNothing);
    expect(find.text('그대로'), findsOneWidget);
    expect(find.byKey(const Key('ask-pick-anyway-m1')), findsNothing);

    // 옛 서버가 까닭을 모르고 「답하지 않기」로 닫았다.
    await boot(tester, _meta());
    server.onClose = () async => _res(_json(_meta({'closedAt': _heldAt, 'closedBy': 'me-1', 'closedReason': 'declined'})), 200);
    await tapHold(tester);
    expect(find.textContaining('보류함'), findsNothing);
    expect(find.text('답 없이 닫혔다'), findsOneWidget);
    expect(find.byKey(const Key('ask-pick-anyway-m1')), findsNothing);

    // 글이 아직 열려 있다고 돌아왔다 — 보류 줄이 그대로 선다.
    await boot(tester, _meta());
    server.onClose = () async => _res(_json(_meta()), 200);
    await tapHold(tester);
    expect(find.textContaining('보류함'), findsNothing);
    expect(find.byKey(const Key('ask-hold-m1')), findsOneWidget);
  });

  testWidgets('보내는 중: 「보류하는 중…」, 누를 수 없고 선택지·보내기도 꺼진다', (tester) async {
    await boot(tester, _meta());
    final gate = Completer<http.Response>();
    server.onClose = () => gate.future;
    await tester.enterText(find.byKey(const Key('ask-write-m1')), '다른 길');
    await tester.pump();
    await tester.tap(find.byKey(const Key('ask-hold-m1')));
    await tester.pump();
    expect(find.text('보류하는 중…'), findsOneWidget);
    expect(tester.widget<Text>(find.text('보류하는 중…')).style!.color, HarkroomTokens.light.fgSubtle);
    expect(find.text('지금은 안 고름(보류)'), findsNothing);
    expect(tester.widget<InkWell>(find.byKey(const Key('ask-hold-m1'))).onTap, isNull);
    expect(tester.widget<OutlinedButton>(find.byKey(const Key('ask-option-m1-a'))).onPressed, isNull);
    expect(tester.widget<FilledButton>(find.byKey(const Key('ask-write-send-m1'))).onPressed, isNull);

    gate.complete(_res(_json(_meta({'closedAt': _heldAt, 'closedBy': 'me-1', 'closedReason': 'held'})), 200));
    await tester.pumpAndSettle();
    expect(find.text('보류하는 중…'), findsNothing);
    expect(find.textContaining('⏸ 보류함'), findsOneWidget);
  });

  testWidgets('서버가 거절하면(409) 줄을 되돌리고 회색 안내 한 줄 — hold_not_allowed 는 다른 말', (tester) async {
    await boot(tester, _meta());
    server.onClose = () async => _res({'error': {'code': 'hold_not_allowed', 'message': 'x'}}, 409);
    await tapHold(tester);
    expect(find.text('지금은 안 고름(보류)'), findsOneWidget);
    final note = tester.widget<Text>(find.byKey(const Key('ask-hold-note-m1')));
    expect(note.data, contains('이 카드는 보류할 수 없다'));
    expect(note.style!.color, HarkroomTokens.light.fgMuted);
    expect(find.textContaining('보류함'), findsNothing);

    // 다른 409 — 그 사이 닫혔거나 답이 왔다. 다시 받은 글이 아직 열려 있으면 줄은 그대로 선다.
    server.onClose = () async => _res({'error': {'code': 'already_answered', 'message': 'x'}}, 409);
    await tapHold(tester);
    expect(server.closes.length, 2);
    expect(tester.widget<Text>(find.byKey(const Key('ask-hold-note-m1'))).data, contains('보류하지 못했다 — 그 사이 답이 왔거나 카드가 닫혔다'));
    expect(find.text('지금은 안 고름(보류)'), findsOneWidget);

    // 다시 받은 글에 답이 서 있으면 카드는 그 답을 보이고, 안내 한 줄은 남는다.
    server.refetch = _json(_meta({'answeredWith': 'a', 'answeredBy': 'h1'}));
    await tapHold(tester);
    expect(find.byKey(const Key('ask-hold-m1')), findsNothing);
    expect(find.text('줄인다'), findsOneWidget);
    expect(find.textContaining('보류하지 못했다'), findsOneWidget);
    expect(find.textContaining('보류함'), findsNothing);
  });

  testWidgets('서버에 닿지 못하면 빨간 「보내지 못했다」 한 줄 — 줄은 그대로', (tester) async {
    await boot(tester, _meta());
    server.onClose = () async => throw http.ClientException('offline');
    await tapHold(tester);
    final failed = tester.widget<Text>(find.byKey(const Key('ask-hold-failed-m1')));
    expect(failed.data, '보내지 못했다. 다시 누른다.');
    expect(failed.style!.color, HarkroomTokens.light.danger);
    expect(find.text('지금은 안 고름(보류)'), findsOneWidget);
    expect(find.textContaining('보류함'), findsNothing);
  });

  testWidgets('보류 줄이 없는 카드 — 멈춤·사슬·머지 거절·특정 계정 앞(나 포함)·남에게 간 카드', (tester) async {
    for (final meta in [
      _meta(const {}, const {'loopStall': <String, Object?>{}}),
      _meta(const {}, const {'stuckCard': <String, Object?>{}}),
      _meta(const {}, const {'chainBackstop': <String, Object?>{}}),
      _meta(const {}, const {'mergeDenial': <String, Object?>{}}),
      _meta(const {'to': {'kind': 'account', 'accountId': 'me-1'}}),
      _meta(const {'to': {'kind': 'account', 'accountId': 'agent-2'}}),
    ]) {
      await boot(tester, meta);
      expect(find.byKey(const Key('ask-hold-m1')), findsNothing, reason: '$meta');
      expect(find.text('지금은 안 고름(보류)'), findsNothing, reason: '$meta');
    }
  });

  testWidgets('보류할 수 없는 내 차례 카드에는 옛 「답하지 않기」가 남고, 누르면 까닭 없이 닫는다', (tester) async {
    for (final meta in [
      _meta(const {}, const {'loopStall': <String, Object?>{}}),
      _meta(const {}, const {'stuckCard': <String, Object?>{}}),
      _meta(const {}, const {'chainBackstop': <String, Object?>{}}),
      _meta(const {'to': {'kind': 'account', 'accountId': 'me-1'}}),
    ]) {
      await boot(tester, meta);
      expect(find.byKey(const Key('ask-hold-m1')), findsNothing, reason: '$meta');
      expect(find.descendant(of: find.byKey(const Key('ask-decline-m1')), matching: find.text('답하지 않기')), findsOneWidget,
          reason: '$meta');
    }
    // 꺼진 기기를 기다리는 일의 물음은 서버가 닫기를 받지 않는다 — 둘 다 없다.
    await boot(tester, _meta(const {'to': {'kind': 'account', 'accountId': 'me-1'}}, const {'deviceWaitCard': <String, Object?>{}}));
    expect(find.byKey(const Key('ask-decline-m1')), findsNothing);
    expect(find.byKey(const Key('ask-hold-m1')), findsNothing);
    // 남에게 간 카드에는 둘 다 없다.
    await boot(tester, _meta(const {'to': {'kind': 'account', 'accountId': 'agent-2'}}));
    expect(find.byKey(const Key('ask-decline-m1')), findsNothing);

    final stall = _meta(const {}, const {'loopStall': <String, Object?>{}});
    await boot(tester, stall);
    server.onClose = () async => _res(
        _json(_meta(const {'closedAt': _heldAt, 'closedBy': 'me-1', 'closedReason': 'declined'}, const {'loopStall': <String, Object?>{}})),
        200);
    await tester.tap(find.byKey(const Key('ask-decline-m1')));
    await tester.pumpAndSettle();
    // 본문에 reason 을 싣지 않는다 — 서버가 옛 「답하지 않기」(declined)로 닫는다.
    expect(server.closes, [<String, Object?>{}]);
    expect(find.text('답 없이 닫혔다'), findsOneWidget);
    expect(find.textContaining('보류함'), findsNothing);
    expect(find.byKey(const Key('ask-decline-m1')), findsNothing);
  });

  testWidgets('전에 「답하지 않기」로 닫힌 카드는 그대로 「답 없이 닫혔다」', (tester) async {
    await boot(tester, _meta({'closedAt': _heldAt, 'closedBy': 'h1'}));
    expect(find.text('답 없이 닫혔다'), findsOneWidget);
    expect(find.byKey(const Key('ask-pick-anyway-m1')), findsNothing);
    await boot(tester, _meta({'closedAt': _heldAt, 'closedBy': 'h1', 'closedReason': 'declined'}));
    expect(find.text('답 없이 닫혔다'), findsOneWidget);
    expect(find.byKey(const Key('ask-hold-m1')), findsNothing);
  });
}
