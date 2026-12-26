import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/requested_turns.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/tokens.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 스레드 작성칸 위 「내가 시킨 일」 줄(계획 s79 시안). 서버가 준 칸으로만 서고, 멈춤은 턴이 목록에서 사라져야 말한다.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

class _Server {
  List<Map<String, Object?>> sessions = [];
  final stopped = <String>[];
  int stopStatus = 202;
  String stopCode = 'x';

  MockClient get client => MockClient((req) async {
        final path = req.url.path;
        if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false});
        if (path == '/channels') return _json({'channels': [{'id': 'c1', 'name': 'task', 'kind': 'standard'}]});
        if (path == '/accounts') {
          return _json({
            'accounts': [
              for (final a in ['a', 'b', 'c', 'd', 'e']) {'id': a, 'handle': 'bot-$a', 'displayName': '', 'kind': 'agent'},
            ],
          });
        }
        if (path == '/agent-sessions') {
          if (req.url.queryParameters['scope'] != 'visible') return _json({'error': {'code': 'bad', 'message': 'x'}}, 400);
          return _json({'sessions': sessions});
        }
        final m = RegExp(r'^/agent-sessions/(.+)/cancel$').firstMatch(path);
        if (m != null) {
          stopped.add(m.group(1)!);
          return stopStatus < 400
              ? _json({'ok': true}, stopStatus)
              : _json({'error': {'code': stopCode, 'message': 'x'}}, stopStatus);
        }
        return _json(<String, Object?>{});
      });
}

Map<String, Object?> _row(String agent, {bool asked = true, bool can = true, String root = 'root'}) => {
      'agentAccountId': agent,
      'channelId': 'c1',
      'threadRootId': root,
      'harness': 'claude-code',
      'startedAt': '2026-12-25T08:57:00.000Z',
      'owned': false,
      if (asked) 'requested': true,
      if (asked) 'canStop': can,
      if (asked && can) 'sessionId': 's-$agent',
    };

void main() {
  final ko = stringsFor('ko');
  Finder line(String a) => find.byKey(Key('requested-turn-$a'));
  Finder stop(String a) => find.byKey(Key('requested-turn-stop-$a'));

  Future<void> settle(WidgetTester tester) async {
    await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 30)));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
  }

  Future<AppState> open(WidgetTester tester, _Server server) async {
    final app = await tester.runAsync(() async {
      final app = AppState(
        sessions: SessionStore.inMemory(
          seed: jsonEncode({
            'active': 'me-1',
            'communities': [
              {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
            ],
          }),
        ),
        apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: server.client),
        connector: (_) async => throw StateError('소켓 없음'),
      );
      await app.boot();
      return app;
    });
    await tester.pumpWidget(MaterialApp(
      theme: harkroomTheme(Brightness.light),
      builder: (context, child) => I18n(strings: ko, child: AppScope(state: app!, child: child!)),
      home: const Scaffold(body: Column(children: [Spacer(), RequestedTurns(rootId: 'root')])),
    ));
    await settle(tester);
    return app!;
  }

  /// 서버의 값 없는 신호 — 묶는 창이 지난 뒤 다시 읽는다.
  Future<void> changed(WidgetTester tester, AppState app) async {
    app.applyEvent({'type': 'thread.turns.changed', 'channelId': 'c1', 'rootId': 'root'});
    await tester.pump();
    await tester.pump(RequestedTurns.signal);
    await settle(tester);
  }

  Future<void> press(WidgetTester tester, String a) async {
    await tester.tap(stop(a));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    await tester.tap(find.byKey(const Key('requested-confirm-stop')));
    await tester.pump();
    await settle(tester);
  }

  testWidgets('내가 시킨 턴에만 서고, 함께 돌면 단추 대신 까닭을 적는다', (tester) async {
    final server = _Server()
      ..sessions = [_row('a'), _row('b', asked: false), _row('c', root: 'other'), _row('d', can: false)];
    await open(tester, server);
    expect(line('a'), findsOneWidget);
    expect(line('b'), findsNothing);
    expect(line('c'), findsNothing);
    expect(tester.getSize(stop('a')).height, greaterThanOrEqualTo(HarkroomSize.row));
    expect(stop('d'), findsNothing);
    expect(find.descendant(of: line('d'), matching: find.textContaining(ko.requestedMixed, findRichText: true)), findsOneWidget);
  });

  testWidgets('「그대로 두기」는 보내지 않는다', (tester) async {
    final server = _Server()..sessions = [_row('a')];
    await open(tester, server);
    await tester.tap(stop('a'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    expect(find.text(ko.requestedConfirmTitle('bot-a')), findsOneWidget);
    await tester.tap(find.byKey(const Key('requested-confirm-keep')));
    await tester.pump();
    await settle(tester);
    expect(server.stopped, isEmpty);
    expect(stop('a'), findsOneWidget);
  });

  testWidgets('접수는 「멈추는 중」, 사라져야 「멈췄다」, 5초 뒤 걷힌다', (tester) async {
    final server = _Server()..sessions = [_row('a')];
    final app = await open(tester, server);
    await press(tester, 'a');
    expect(server.stopped, ['s-a']);
    expect(find.textContaining(ko.requestedStopping, findRichText: true), findsOneWidget);
    // 임대가 먼저 끝나 표지만 빠진 줄 — 턴은 아직 돈다.
    server.sessions = [_row('a', asked: false)];
    await changed(tester, app);
    expect(find.textContaining(ko.requestedStopping, findRichText: true), findsOneWidget);
    server.sessions = [];
    await changed(tester, app);
    expect(find.textContaining(ko.requestedStopped, findRichText: true), findsOneWidget);
    await tester.pump(RequestedTurns.done);
    await tester.pump();
    expect(line('a'), findsNothing);
  });

  testWidgets('30초가 지나도 남아 있으면 [다시 멈추기]', (tester) async {
    final server = _Server()..sessions = [_row('a')];
    await open(tester, server);
    await press(tester, 'a');
    await tester.pump(RequestedTurns.late);
    await settle(tester);
    expect(find.text(ko.requestedStopAgain), findsOneWidget);
    await tester.tap(find.byKey(const Key('requested-turn-again-a')));
    await settle(tester);
    expect(server.stopped, ['s-a', 's-a']);
  });

  for (final (status, code, text, retry) in [
    (404, 'not_found', ko.requestedEnded, false),
    (409, 'no_runner', ko.requestedOffline, true),
    (409, 'runner_outdated', ko.requestedOutdated, false),
    (403, 'forbidden', ko.requestedDenied, false),
    (500, 'internal', ko.requestedUnsent, true),
  ]) {
    testWidgets('실패는 코드별로 말한다 — $status $code', (tester) async {
      final server = _Server()
        ..sessions = [_row('a')]
        ..stopStatus = status
        ..stopCode = code;
      await open(tester, server);
      await press(tester, 'a');
      expect(find.textContaining(text, findRichText: true), findsOneWidget);
      expect(find.byKey(const Key('requested-turn-again-a')), retry ? findsOneWidget : findsNothing);
    });
  }

  testWidgets('네 줄부터는 셋만 보인다', (tester) async {
    final server = _Server()..sessions = [for (final a in ['a', 'b', 'c', 'd', 'e']) _row(a)];
    await open(tester, server);
    expect(find.byType(OutlinedButton), findsNWidgets(3));
    await tester.tap(find.byKey(const Key('requested-turns-more')));
    await tester.pump();
    expect(find.byType(OutlinedButton), findsNWidgets(5));
  });

  test('세션 id 는 멈출 수 있는 줄에서만 읽는다', () {
    expect(AgentActivity.fromJson(_row('a')).sessionId, 's-a');
    expect(AgentActivity.fromJson({..._row('a', can: false), 'sessionId': 'x'}).sessionId, isNull);
    expect(AgentActivity.fromJson({..._row('a', asked: false), 'sessionId': 'x', 'owned': true}).sessionId, isNull);
  });
}
