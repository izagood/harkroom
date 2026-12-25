import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/owner_ask.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/owner_ask_card.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

// 소유자 확인 카드 — 소유자만 내용을 받는다 · 내용이 보인 뒤에만 허락이 풀린다 · 보인 내용의 해시를 보낸다 · 끝난 카드의 결과.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

final calls = <String>[];
late http.Response Function() detail;
late http.Response Function() approve;

Map<String, Object?> row(Map<String, Object?> pr) => {
      'id': 'm1', 'seq': 1, 'channelId': 'c1', 'threadRootId': null, 'authorId': 'ag1', 'body': '', 'kind': 'user',
      'createdAt': '2026-12-26T05:41:00Z',
      'meta': {
        'permissionRequest': {'agentId': 'ag1', 'ownerAccountId': 'me-1', 'askerAccountId': 'mh', 'kind': 'secret', ...pr},
      },
    };

Future<AppState> _open() async {
  calls.clear();
  final client = MockClient((req) async {
    final path = req.url.path;
    if (path.startsWith('/owner-approvals') || req.method == 'POST') calls.add('${req.method} $path ${req.body}');
    if (path == '/owner-approvals/m1') return detail();
    if (path == '/owner-approvals/m1/approve') return approve();
    if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false});
    if (path == '/channels') return _json({'channels': <Object?>[]});
    if (path == '/accounts') {
      return _json({
        'accounts': [
          {'id': 'me-1', 'handle': 'jo', 'displayName': 'jo', 'isAgent': false, 'isDisabled': false},
          {'id': 'own-2', 'handle': 'kim', 'displayName': 'kim', 'isAgent': false, 'isDisabled': false},
          {'id': 'mh', 'handle': 'mh', 'displayName': '지훈', 'isAgent': false, 'isDisabled': false},
          {'id': 'ag1', 'handle': 'builder', 'displayName': 'builder', 'isAgent': true, 'isDisabled': false},
        ],
      });
    }
    if (path == '/reads') return _json({'reads': <Object?>[]});
    if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
    return _json({'error': {'code': 'not_found', 'message': path}}, 404);
  });
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
        ],
      }),
    ),
    apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: client),
    connector: (_) async => throw StateError('소켓 없음'),
  );
  await app.boot();
  return app;
}

Future<AppState> show(WidgetTester tester, Map<String, Object?> pr, {String lang = 'ko'}) async {
  final app = await tester.runAsync(_open);
  final m = MessageRow.fromJson(row(pr));
  await tester.pumpWidget(MaterialApp(
    theme: harkroomTheme(Brightness.light),
    builder: (context, nav) => I18n(strings: stringsFor(lang), child: AppScope(state: app!, child: nav!)),
    home: Scaffold(body: SingleChildScrollView(child: OwnerAskCard(message: m, ask: OwnerAsk.read(m.meta)!))),
  ));
  await tester.pump();
  return app!;
}

bool allowed(WidgetTester tester) =>
    tester.widget<FilledButton>(find.byKey(const Key('owner-ask-allow-m1'))).onPressed != null;

void main() {
  setUp(() {
    detail = () => _json({'requestId': 'r', 'kind': 'secret', 'name': 'prod-db', 'digest': 'd1'});
    approve = () => _json(row({'status': 'granted'}));
  });

  testWidgets('소유자가 아니면 내용을 묻지 않고 버튼도 없다', (tester) async {
    await show(tester, {'ownerAccountId': 'own-2'});
    expect(calls, isEmpty);
    expect(find.byKey(const Key('owner-ask-allow-m1')), findsNothing);
    expect(find.byKey(const Key('owner-ask-deny-m1')), findsNothing);
    expect(find.text('소유자 kim의 결정을 기다린다'), findsOneWidget);
  });

  testWidgets('내용이 보이고 0.5초 뒤에 풀리고 보인 내용의 해시를 보낸다', (tester) async {
    await show(tester, {});
    expect(find.textContaining('prod-db', findRichText: true), findsOneWidget);
    expect(allowed(tester), isFalse);
    await tester.pump(const Duration(milliseconds: 600));
    expect(allowed(tester), isTrue);
    await tester.tap(find.byKey(const Key('owner-ask-allow-m1')));
    await tester.pumpAndSettle();
    expect(calls.last, 'POST /owner-approvals/m1/approve {"digest":"d1"}');
  });

  testWidgets('내용이 바뀌었으면 다시 받고 잠근다', (tester) async {
    approve = () => _json({'error': {'code': 'content_changed', 'message': 'x'}}, 409);
    await show(tester, {});
    await tester.pump(const Duration(milliseconds: 600));
    await tester.tap(find.byKey(const Key('owner-ask-allow-m1')));
    await tester.pump();
    await tester.pump();
    expect(find.byKey(const Key('owner-ask-note-m1')), findsOneWidget);
    expect(calls.where((c) => c.startsWith('GET /owner-approvals')), hasLength(2));
    expect(allowed(tester), isFalse);
    await tester.pump(const Duration(milliseconds: 600));
  });

  testWidgets('못 받으면 허락만 잠긴다, 권한이 바뀌었으면 버튼을 거둔다', (tester) async {
    detail = () => _json({'error': {'code': 'internal', 'message': 'x'}}, 500);
    await show(tester, {});
    expect(find.byKey(const Key('owner-ask-failed-m1')), findsOneWidget);
    expect(allowed(tester), isFalse);
    expect(tester.widget<OutlinedButton>(find.byKey(const Key('owner-ask-deny-m1'))).onPressed, isNotNull);
    detail = () => _json({'error': {'code': 'forbidden', 'message': 'x'}}, 403);
    await tester.tap(find.byKey(const Key('owner-ask-retry-m1')));
    await tester.pump();
    await tester.pump();
    expect(find.byKey(const Key('owner-ask-gone-m1')), findsOneWidget);
    expect(find.text('builder가 jo의 비밀 하나를 읽으려 한다'), findsOneWidget);
    expect(find.text('—', findRichText: true), findsNothing);
    expect(find.byKey(const Key('owner-ask-allow-m1')), findsNothing);
  });

  testWidgets('주소는 칸 이름만, 끝난 카드는 결과를 보인다', (tester) async {
    detail = () => _json({
          'requestId': 'r', 'kind': 'api', 'name': 'billing', 'digest': 'd2', 'method': 'GET',
          'url': 'https://api.example.com/v1/x', 'query': ['customer', null],
        });
    await show(tester, {'kind': 'api', 'status': 'denied', 'decidedBy': 'me-1', 'decidedAt': '2026-12-25T13:31:00'});
    expect(find.text('GET https://api.example.com/v1/x?customer=•••&(이름 없는 칸)=•••', findRichText: true), findsOneWidget);
    expect(find.text('✕ 거절함 · jo · 13:31 · 외부 API를 부르지 않았다'), findsOneWidget);
    expect(find.byKey(const Key('owner-ask-allow-m1')), findsNothing);
    await tester.pump(const Duration(milliseconds: 600));
  });

  testWidgets('서버 승인 틀 안에 서고 시킨 사람의 핸들을 같이 보인다', (tester) async {
    await show(tester, {'ownerAccountId': 'own-2'});
    expect(find.byKey(const Key('card-seal-header')), findsOneWidget);
    expect(find.text('③ 서버 승인'), findsOneWidget);
    expect(find.text('권한을 연다 · 소유자 kim만'), findsOneWidget);
    expect(find.text('지훈 @mh', findRichText: true), findsOneWidget);
  });
}
