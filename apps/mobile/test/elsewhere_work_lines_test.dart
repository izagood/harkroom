import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/channel_elsewhere.dart';
import 'package:harkroom/screens/elsewhere_work_lines.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/working_chip.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 처음 요청한 스레드에서 보는, 다른 스레드의 일과 기다림. 데스크톱 `elsewhereLines.test.tsx` 와 같은 규칙이다.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

class _Server {
  Map<String, Object?> progress = {'turns': <Object>[], 'waits': <Object>[], 'elsewhere': false};
  int status = 200;
  int asked = 0;

  MockClient get client => MockClient((req) async {
        final path = req.url.path;
        if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false});
        if (path == '/channels') return _json({'channels': [{'id': 'c1', 'name': 'task', 'kind': 'standard'}]});
        if (path == '/accounts') {
          return _json({'accounts': [{'id': _builder, 'handle': 'builder', 'displayName': '', 'kind': 'agent'}]});
        }
        if (path == '/threads/root/progress') {
          asked += 1;
          return status == 200 ? _json(progress) : _json({'error': {'code': 'x', 'message': 'x'}}, status);
        }
        return _json(<String, Object?>{});
      });
}

const _builder = '00000000-0000-4000-8000-0000000000a1';

String _ago(int minutes) => DateTime.now().toUtc().subtract(Duration(minutes: minutes, seconds: 5)).toIso8601String();

Map<String, Object?> _turn([String doing = '시험 고치는 중']) =>
    {'agentAccountId': _builder, 'startedAt': _ago(3), 'doing': doing, 'channelId': 'c2', 'threadRootId': 'w1'};

Map<String, Object?> _idle(String root, {Object? blocked}) =>
    {'kind': 'agent', 'agentAccountId': _builder, 'title': null, 'since': _ago(5), 'blocked': blocked, 'channelId': 'c2', 'threadRootId': root};

Map<String, Object?> _pr(String kind, {int number = 7, Object? blocked, bool? known, String? checks}) => {
      'kind': kind, 'repo': 'o/app', 'number': number, 'checks': checks ?? (blocked == null ? 'running' : 'failed'), 'since': _ago(12),
      'blocked': blocked, 'channelId': 'c2', 'threadRootId': 'w2', 'known': ?known,
    };

void main() {
  final ko = stringsFor('ko');

  Future<void> settle(WidgetTester tester) async {
    await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 30)));
    await tester.pump();
  }

  Future<void> open(WidgetTester tester, _Server server) async {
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
      home: const ThreadElsewhere(rootId: 'root', child: Scaffold(body: Column(children: [Spacer(), ElsewhereWorkLines()]))),
    ));
    await settle(tester);
  }

  testWidgets('막힌 것, 도는 것, 기다리는 것 차례로 서고 막힘은 낱말로도 말한다', (tester) async {
    final server = _Server()
      ..progress = {
        'turns': [_turn(), _turn()],
        'waits': [_pr('merge'), _pr('checks', number: 8, blocked: {'stage': 'checks', 'why': null, 'since': _ago(40)})],
        'elsewhere': false,
      };
    await open(tester, server);
    expect(find.textContaining(RegExp('^builder 다른 스레드에서 일하는 중 · 3분.* — 시험 고치는 중')), findsOneWidget);
    expect(find.byType(WorkingDots), findsOneWidget);
    expect(find.textContaining(RegExp('^app #8 막힘: CI 실패 · 40분')), findsOneWidget);
    expect(find.byIcon(Icons.close), findsOneWidget);
    expect(tester.getTopLeft(find.textContaining('app #8')).dy, lessThan(tester.getTopLeft(find.textContaining('builder')).dy));
    expect(find.textContaining('app #7'), findsNothing);
    await tester.tap(find.byKey(const Key('elsewhere-more')));
    await tester.pump();
    expect(find.textContaining(RegExp('^app #7 머지를 기다리는 중')), findsOneWidget);
    // 편 뒤에는 같은 자리에서 다시 접는다.
    await tester.tap(find.text(ko.elsewhereLess));
    await tester.pump();
    expect(find.textContaining('app #7'), findsNothing);
    expect(find.text(ko.elsewhereMore('2')), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('줄이 많아 넘쳐도 접는 단추는 굴리지 않고 보이고 눌린다', (tester) async {
    await open(tester, _Server()
      ..progress = {'turns': <Object>[], 'waits': [for (var n = 1; n <= 12; n++) _pr('merge', number: n)], 'elsewhere': false});
    await tester.tap(find.byKey(const Key('elsewhere-more')));
    await tester.pump();
    final box = tester.getRect(find.byKey(const Key('elsewhere-work')));
    final less = tester.getRect(find.byKey(const Key('elsewhere-more')));
    expect(box.height, lessThanOrEqualTo(600 * 0.3));
    expect(less.bottom, lessThanOrEqualTo(box.bottom));
    expect(tester.getTopLeft(find.textContaining('app #1 ')).dy, greaterThanOrEqualTo(box.top));
    await tester.tap(find.text(ko.elsewhereLess));
    await tester.pump();
    expect(find.text(ko.elsewhereMore('10')), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('하는 일의 멘션은 이름으로, 굵은 글씨 표는 걷고 적는다', (tester) async {
    await open(tester, _Server()..progress = {'turns': [_turn('**화면** 고치고 `<@$_builder>`에게 보냄')], 'waits': <Object>[], 'elsewhere': false});
    expect(find.textContaining(RegExp(r' — 화면 고치고 @builder에게 보냄$')), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('같은 작업 스레드에 PR 줄이 있으면 쉬는 담당 줄은 빼고, 막힌 담당과 다른 스레드의 담당은 남긴다', (tester) async {
    await open(tester, _Server()..progress = {'turns': <Object>[], 'waits': [_idle('w2'), _pr('checks', checks: 'failed')], 'elsewhere': false});
    expect(find.textContaining('builder'), findsNothing);
    expect(find.textContaining(RegExp('^app #7 CI 실패, 고치기를 기다리는 중 · 12분')), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    final silent = {'stage': 'agent', 'why': 'silent', 'since': _ago(40)};
    await open(tester, _Server()..progress = {'turns': <Object>[], 'waits': [_idle('w2', blocked: silent), _pr('checks')], 'elsewhere': false});
    expect(find.textContaining(RegExp('^builder 막힘: 담당이 멈춰 있음')), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await open(tester, _Server()..progress = {'turns': <Object>[], 'waits': [_idle('w3'), _pr('checks')], 'elsewhere': false});
    expect(find.textContaining(RegExp('^builder 맡은 일이 남음')), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('못 보는 채널의 일은 있다는 것만 말하고 누를 수 없다', (tester) async {
    await open(tester, _Server()..progress = {'turns': <Object>[], 'waits': <Object>[], 'elsewhere': true});
    expect(find.text(ko.elsewhereHidden), findsOneWidget);
    expect(find.byIcon(Icons.chevron_right), findsNothing);
    expect(find.byType(InkWell), findsNothing);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('다시 읽어 바뀐 것을 맞추고, 남은 일이 없으면 걷는다', (tester) async {
    final server = _Server()..progress = {'turns': <Object>[], 'waits': [_pr('release', known: false), _pr('someday')], 'elsewhere': false};
    await open(tester, server);
    expect(find.textContaining('머지됨, 새 버전을 확인하는 중'), findsOneWidget);
    server.progress = {'turns': <Object>[], 'waits': <Object>[], 'elsewhere': false};
    await tester.pump(ChannelElsewhere.poll);
    await settle(tester);
    expect(find.byKey(const Key('elsewhere-work')), findsNothing);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('꺼진 서버(404)에는 다시 묻지 않고, 못 읽으면 다음 주기에 다시 묻는다', (tester) async {
    for (final (status, more) in [(404, 0), (500, 1)]) {
      final server = _Server()..status = status;
      await open(tester, server);
      expect(find.byKey(const Key('elsewhere-work')), findsNothing);
      final before = server.asked;
      await tester.pump(ChannelElsewhere.poll);
      await settle(tester);
      expect(server.asked - before, more);
      await tester.pumpWidget(const SizedBox());
    }
  });
}
