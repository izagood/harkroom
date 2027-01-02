// 채널 목록의 상태 칸 — 다른 스레드에 일이 남았으면 서버가 단 ✅ 대신 그 상태를 말한다. 데스크톱 `channelElsewhere.test.tsx` 와 같은 규칙이다.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/channel_elsewhere.dart';
import 'package:harkroom/screens/message_list_screen.dart';
import 'package:harkroom/screens/message_tile.dart';
import 'package:harkroom/screens/thread_screen.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

class _Server {
  Object? threads = <String, Object?>{};
  int status = 200;

  /// 서버에 닿지 못한다.
  bool down = false;
  int asked = 0;

  /// `/threads/m1/progress` 의 답.
  Map<String, Object?> thread = {};
  int threadAsked = 0;
  List<Object?> reactions = [
    {'emoji': '✅', 'accountIds': ['bot']},
  ];

  MockClient get client => MockClient((req) async {
        final path = req.url.path;
        if (down) throw http.ClientException('down');
        if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false});
        if (path == '/channels') return _json({'channels': [{'id': 'c1', 'name': 'task', 'kind': 'standard'}]});
        if (path == '/accounts') return _json({'accounts': [{'id': 'bot', 'handle': 'builder', 'displayName': '', 'kind': 'agent'}]});
        if (path == '/channels/c1/progress') {
          asked += 1;
          return status == 200 ? _json({'threads': threads}) : _json({'error': {'code': 'x', 'message': 'x'}}, status);
        }
        if (path == '/threads/m1/progress') {
          threadAsked += 1;
          return status == 200 ? _json(thread) : _json({'error': {'code': 'x', 'message': 'x'}}, status);
        }
        if (path == '/channels/c1/messages') {
          return _json({
            'messages': [
              {
                'id': 'm1', 'seq': 1, 'channelId': 'c1', 'authorId': 'me-1', 'kind': 'user', 'body': '배포까지 해줘',
                'createdAt': '2026-12-05T09:00:00Z', 'reactions': reactions, 'replyCount': 2,
                'statusReaction': {'status': 'done', 'emoji': '✅', 'accountId': 'bot', 'reason': null},
              },
            ],
          });
        }
        return _json(<String, Object?>{});
      });
}

void main() {
  Future<void> settle(WidgetTester tester) async {
    await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 30)));
    await tester.pump();
  }

  Future<AppState> open(WidgetTester tester, _Server server, {Widget home = const MessageListScreen(channelId: 'c1'), bool channel = true}) async {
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
      if (channel) await app.openChannel('c1');
      return app;
    });
    await tester.pumpWidget(MaterialApp(
      key: UniqueKey(),
      theme: harkroomTheme(Brightness.light),
      builder: (context, child) => I18n(strings: stringsFor('ko'), child: AppScope(state: app!, child: child!)),
      home: home,
    ));
    await settle(tester);
    return app!;
  }

  Finder chip(String emoji) => find.byKey(Key('reaction-m1-$emoji'));
  String? said(WidgetTester tester, String emoji) => tester.widget<ActionChip>(chip(emoji)).tooltip;

  testWidgets('다른 스레드의 상태가 이모지와 길게 누른 문장을 함께 바꾼다', (tester) async {
    for (final (state, emoji, words) in [
      ('stuck', '🚨', '막힘 · 다른 스레드의 일이 막힘'),
      ('working', '💬', '일하는 중 · 다른 스레드에서 일하는 중'),
      ('waiting', '⏳', '기다림 · 다른 스레드의 일을 기다리는 중'),
    ]) {
      await open(tester, _Server()..threads = {'m1': state});
      expect(said(tester, emoji), words);
      expect(chip('✅'), findsNothing);
    }
  });

  testWidgets('남은 일이 없거나 모르는 상태면 서버가 단 그대로다', (tester) async {
    for (final threads in <Object?>[<String, Object?>{}, {'other': 'stuck'}, {'m1': 'someday'}, null, 'x']) {
      await open(tester, _Server()..threads = threads);
      expect(said(tester, '✅'), '끝남 · builder');
    }
  });

  testWidgets('다른 사람이 단 ✅ 는 남고 상태를 말하지 않는다', (tester) async {
    await open(
        tester,
        _Server()
          ..threads = {'m1': 'waiting'}
          ..reactions = [
            {'emoji': '✅', 'accountIds': ['bot', 'me-1']},
          ]);
    expect(chip('⏳'), findsOneWidget);
    expect(find.text('✅ 1'), findsOneWidget);
    expect(said(tester, '✅'), isNull);
  });

  testWidgets('주기마다 다시 읽고, 꺼진 서버(404)면 그만 묻는다', (tester) async {
    final server = _Server()..threads = {'m1': 'working'};
    await open(tester, server);
    expect(server.asked, 1);
    server.threads = <String, Object?>{};
    await tester.pump(ChannelElsewhere.poll);
    await settle(tester);
    expect(server.asked, 2);
    expect(chip('✅'), findsOneWidget);
    // 잠깐 못 읽으면 다음 주기에 다시 묻는다.
    server.status = 500;
    await tester.pump(ChannelElsewhere.poll);
    await settle(tester);
    server.status = 404;
    await tester.pump(ChannelElsewhere.poll);
    await settle(tester);
    expect(server.asked, 4);
    await tester.pump(ChannelElsewhere.poll * 3);
    await settle(tester);
    expect(server.asked, 4);
    expect(chip('✅'), findsOneWidget);
  });

  Map<String, Object?> wait({Object? blocked}) =>
      {'kind': 'merge', 'repo': 'o/app', 'number': 7, 'channelId': 'c2', 'threadRootId': 'w1', 'blocked': blocked};
  const turn = {'agentAccountId': 'bot', 'channelId': 'c2', 'threadRootId': 'w1'};
  const thread = ThreadScreen(channelId: 'c1', rootId: 'm1');

  testWidgets('스레드를 열어도 첫 글이 목록과 같은 상태를 말한다 — 채널을 거치지 않고 바로 열어도', (tester) async {
    for (final channel in [true, false]) {
      for (final (progress, emoji, words) in [
        ({'turns': [turn], 'waits': [wait(blocked: {'stage': 'merge'})]}, '🚨', '막힘 · 다른 스레드의 일이 막힘'),
        ({'turns': [turn], 'waits': [wait()]}, '💬', '일하는 중 · 다른 스레드에서 일하는 중'),
        ({'waits': [wait()]}, '⏳', '기다림 · 다른 스레드의 일을 기다리는 중'),
        ({'elsewhere': true}, '⏳', '기다림 · 다른 스레드의 일을 기다리는 중'),
        (<String, Object?>{}, '✅', '끝남 · builder'),
      ]) {
        await open(tester, _Server()..thread = progress, home: thread, channel: channel);
        await settle(tester);
        expect(said(tester, emoji), words);
        if (emoji != '✅') expect(chip('✅'), findsNothing);
      }
    }
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('앱이 앞으로 돌아오면 주기를 기다리지 않고 바로 읽는다 — 꺼진 서버에는 묻지 않는다', (tester) async {
    Future<void> away() async {
      for (final s in [AppLifecycleState.inactive, AppLifecycleState.hidden, AppLifecycleState.paused]) {
        tester.binding.handleAppLifecycleStateChanged(s);
      }
    }

    Future<void> back() async {
      for (final s in [AppLifecycleState.hidden, AppLifecycleState.inactive, AppLifecycleState.resumed]) {
        tester.binding.handleAppLifecycleStateChanged(s);
      }
      await settle(tester);
    }

    for (final home in [const MessageListScreen(channelId: 'c1'), thread]) {
      final server = _Server();
      int asked() => server.asked + server.threadAsked;
      await open(tester, server, home: home);
      expect(chip('✅'), findsOneWidget);
      final before = asked();
      server
        ..threads = {'m1': 'stuck'}
        ..thread = {'waits': [wait(blocked: {'stage': 'merge'})]};
      await away();
      expect(asked(), before);
      await back();
      expect(asked(), before + 1);
      expect(chip('🚨'), findsOneWidget);
      server.status = 404;
      await away();
      await back();
      expect(asked(), before + 2);
      await away();
      await back();
      expect(asked(), before + 2);
    }
    await tester.pumpWidget(const SizedBox());
  });

  const working = {
    'turns': [turn],
  };
  final homes = <Widget>[const MessageListScreen(channelId: 'c1'), thread];

  testWidgets('잠깐 못 읽으면 앞 상태를 두고, 오래되면 걷는다', (tester) async {
    for (final home in homes) {
      for (final status in [500, 429, null]) {
        final server = _Server()
          ..threads = {'m1': 'working'}
          ..thread = working;
        await open(tester, server, home: home);
        expect(chip('💬'), findsOneWidget);
        if (status == null) {
          server.down = true;
        } else {
          server.status = status;
        }
        await tester.pump(ChannelElsewhere.poll);
        await settle(tester);
        expect(chip('💬'), findsOneWidget, reason: '$status');
        await tester.pump(ChannelElsewhere.hold - ChannelElsewhere.poll);
        await settle(tester);
        expect(chip('💬'), findsNothing, reason: '$status');
        expect(chip('✅'), findsOneWidget);
        await tester.pumpWidget(const SizedBox());
      }
    }
  });

  testWidgets('거절이면 앞 상태를 바로 걷는다', (tester) async {
    for (final home in homes) {
      for (final status in [403, 404]) {
        final server = _Server()
          ..threads = {'m1': 'working'}
          ..thread = working;
        await open(tester, server, home: home);
        server.status = status;
        await tester.pump(ChannelElsewhere.poll);
        await settle(tester);
        expect(chip('💬'), findsNothing, reason: '$status');
        await tester.pumpWidget(const SizedBox());
      }
    }
  });

  testWidgets('신호가 오면 주기를 기다리지 않고 한 번만 읽는다 — 남의 신호와 꺼진 서버에는 묻지 않는다', (tester) async {
    void signal(AppState app, String channelId, String rootId) =>
        app.applyEvent({'type': 'thread.progress.changed', 'channelId': channelId, 'rootId': rootId, 'audience': 'all'});
    const wait = Duration(seconds: 6);
    for (final home in homes) {
      final server = _Server();
      int asked() => home == thread ? server.threadAsked : server.asked;
      final app = await open(tester, server, home: home);
      expect(asked(), 1);
      server
        ..threads = {'m1': 'working'}
        ..thread = working;
      signal(app, 'c9', 'x1');
      app.applyEvent({'type': 'thread.progress.changed', 'channelId': 1});
      await tester.pump(wait);
      await settle(tester);
      expect(asked(), 1);
      for (var i = 0; i < 5; i++) {
        signal(app, 'c1', 'm1');
      }
      await tester.pump(ChannelElsewhere.signalMin - const Duration(milliseconds: 1));
      expect(asked(), 1);
      await tester.pump(wait);
      await settle(tester);
      expect(asked(), 2);
      expect(chip('💬'), findsOneWidget);
      server.status = 404;
      signal(app, 'c1', 'm1');
      await tester.pump(wait);
      await settle(tester);
      expect(asked(), 3);
      signal(app, 'c1', 'm1');
      await tester.pump(wait);
      await settle(tester);
      expect(asked(), 3);
      await tester.pumpWidget(const SizedBox());
    }
  });

  test('상태를 얹는 차례 — 내 차례 → 막힘 → 일하는 중 → 기다림 → 끝남', () {
    ThreadStatusMark mark(String s, [String? reason]) => ThreadStatusMark(status: s, emoji: '?', accountId: 'bot', reason: reason);
    const want = {
      'my-turn': [null, null, null],
      'stuck': [null, null, null],
      'running': ['stuck', null, null],
      'received': ['stuck', null, null],
      'waiting': ['stuck', 'running', null],
      'done': ['stuck', 'running', 'waiting'],
    };
    for (final MapEntry(key: own, value: over) in want.entries) {
      expect([for (final e in ElsewhereState.values) mark(own).withElsewhere(e)?.status], over, reason: own);
      expect(mark(own).withElsewhere(null), isNull);
    }
    // 사람이 멈춘 스레드도 「멈춤」 대신 남은 일을 말한다.
    final stopped = mark('done', 'stopped').withElsewhere(ElsewhereState.waiting)!;
    expect(threadStatusSentence(stopped, stringsFor('en'), (_) => null), 'Waiting · Waiting on work in another thread');
  });
}
