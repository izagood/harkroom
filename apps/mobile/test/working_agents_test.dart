import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/ws.dart';
import 'package:harkroom/i18n/en.dart';
import 'package:harkroom/main.dart';
import 'package:harkroom/screens/home_screen.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/working_chip.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 탭 바의 돌고 있는 일의 수 — 세는 법·모름·신호·커뮤니티 전환·큰 글자.
class _Socket implements WsConnection {
  final _in = StreamController<String>();
  void drop() => unawaited(_in.close());
  @override
  Stream<String> get messages => _in.stream;
  @override
  int? get closeCode => 1006;
  @override
  void send(String data) {}
  @override
  Future<void> close() async {}
}

http.Response _json(Object body, [int status = 200]) =>
    http.Response(jsonEncode(body), status, headers: {'content-type': 'application/json; charset=utf-8'});

Map<String, Object?> _turn(String agent, [String? root, String startedAt = '2026-01-01T00:00:00Z']) => {
      'agentAccountId': agent, 'channelId': 'c1', 'threadRootId': root, 'harness': 'claude-code',
      'startedAt': startedAt, 'owned': false,
    };

Map<String, Object?> _wake(String id, String agent, String root) => {
      'id': id, 'agentAccountId': agent, 'channelId': 'c1', 'threadRootId': root, 'messageId': 'm-$id',
      'wakeAt': '2030-01-01T00:00:00Z', 'reason': '예약 $id',
    };

class _World {
  /// 서버 주소 → 도는 일. null 이면 500, 없는 주소면 답하지 않는다.
  final Map<String, List<Map<String, Object?>>?> turns = {'a.example.com': []};
  List<Map<String, Object?>> wakes = [];
  int asked = 0;
  _Socket socket = _Socket();
  late final AppState app;

  Future<void> open(WidgetTester tester) async {
    tester.platformDispatcher.accessibilityFeaturesTestValue = const FakeAccessibilityFeatures(disableAnimations: true);
    addTearDown(tester.platformDispatcher.clearAccessibilityFeaturesTestValue);
    tester.platformDispatcher.localesTestValue = const [Locale('ko')];
    addTearDown(tester.platformDispatcher.clearLocalesTestValue);
    app = AppState(
      sessions: SessionStore.inMemory(
        seed: jsonEncode({
          'active': 'me-a',
          'communities': [
            for (final x in ['a', 'b'])
              {'accountId': 'me-$x', 'baseUrl': 'https://$x.example.com', 'token': 't-$x', 'handle': 'me'},
          ],
        }),
      ),
      apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: MockClient((req) async {
        final path = req.url.path;
        if (path == '/auth/me') {
          return _json({'id': 'me-${req.url.host[0]}', 'handle': 'me', 'displayName': 'me', 'isAdmin': false});
        }
        if (path == '/channels') return _json({'channels': [{'id': 'c1', 'name': 'task', 'kind': 'standard'}]});
        if (path == '/dms') return _json({'dms': <Object?>[]});
        if (path == '/accounts') return _json({'accounts': <Object?>[]});
        if (path == '/reads') return _json({'reads': <Object?>[]});
        if (path == '/agent-wakes') return _json({'wakes': wakes});
        if (path == '/ws-ticket') return _json({'ticket': 'tk'});
        if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
        if (path == '/agent-sessions') {
          asked++;
          if (!turns.containsKey(req.url.host)) return Completer<http.Response>().future;
          final got = turns[req.url.host];
          return got == null ? _json({'error': {'code': 'internal', 'message': 'x'}}, 500) : _json({'sessions': got});
        }
        return _json({'error': {'code': 'not_found', 'message': path}}, 404);
      })),
      connector: (_) async => socket,
    );
    addTearDown(app.dispose);
    await tester.pumpWidget(HarkroomApp(state: app));
    await tester.pumpAndSettle();
  }

  void signal() => app.applyEvent({'type': 'thread.turns.changed', 'channelId': 'c1', 'rootId': 'r1'});
}

final _chip = find.descendant(of: find.byKey(const Key('tab-agents')), matching: find.byKey(const Key('working-chip')));
Finder _says(String s) => find.descendant(of: _chip, matching: find.text(s));

void main() {
  testWidgets('한 에이전트가 여러 일을 돌리면 그 수만큼 센다 — 채널 최상위의 일도 세고, 탭과 화면의 수가 같고, 화면 읽기 이름이 말한다', (tester) async {
    final semantics = tester.ensureSemantics();
    final w = _World()..turns['a.example.com'] = [_turn('x', 'r1'), _turn('x', 'r2'), _turn('x'), _turn('y', 'r1')];
    await w.open(tester);
    expect(_says('4'), findsOneWidget);
    expect(find.bySemanticsLabel('에이전트 — 4건 일하는 중'), findsOneWidget);
    await tester.tap(find.byKey(const Key('tab-agents')));
    await tester.pumpAndSettle();
    expect(find.text('에이전트 2개 · 4건 · 스레드 3개'), findsOneWidget);
    semantics.dispose();
  });

  testWidgets('다른 탭에 있어도 신호를 받으면 2초 안에 바뀌고, 줄지은 신호는 한 번만 읽는다', (tester) async {
    final w = _World();
    await w.open(tester);
    expect(_says('0'), findsOneWidget);
    final before = w.asked;
    w.turns['a.example.com'] = [_turn('x', 'r1')];
    for (var i = 0; i < 5; i++) {
      w.signal();
    }
    await tester.pump(const Duration(milliseconds: 1100));
    await tester.pump();
    expect(_says('1'), findsOneWidget);
    expect(w.asked - before, 1);
  });

  testWidgets('신호가 없어도 30초 안에 맞추고, 못 읽으면 0 이 아니라 「?」다', (tester) async {
    final w = _World();
    await w.open(tester);
    w.turns['a.example.com'] = [_turn('x')];
    await tester.pump(const Duration(seconds: 30));
    await tester.pump();
    expect(_says('1'), findsOneWidget);
    w.turns['a.example.com'] = null;
    await tester.pump(const Duration(seconds: 30));
    await tester.pump();
    expect(_says('?'), findsOneWidget);
    expect(w.app.agentsLoad, isNot(LoadState.failed));
  });

  testWidgets('에이전트 화면은 「0개」와 「모름」을 다른 말로 적는다', (tester) async {
    final w = _World();
    await w.open(tester);
    await tester.tap(find.byKey(const Key('tab-agents')));
    await tester.pumpAndSettle();
    const none = '지금 일하는 에이전트가 없다.';
    const unknown = '불러오지 못했다';
    expect(_says('0'), findsOneWidget);
    expect(find.text(none), findsOneWidget);
    expect(find.text(unknown), findsNothing);
    w.turns['a.example.com'] = null;
    await tester.pump(const Duration(seconds: 30));
    await tester.pump();
    expect(_says('?'), findsOneWidget);
    expect(find.text(unknown), findsOneWidget);
    expect(find.text(none), findsNothing);
    w.turns['a.example.com'] = [];
    await tester.pump(const Duration(seconds: 30));
    await tester.pump();
    expect(_says('0'), findsOneWidget);
    expect(find.text(none), findsOneWidget);
    expect(find.text(unknown), findsNothing);
  });

  // 겹친 두 줄 사이에 다른 줄이 있고 앞 줄이 끝나면, 줄 key 가 같을 때 목록 전체가 사라졌다.
  testWidgets('같은 스레드에서 도는 두 일 사이에 다른 일이 있고 앞 일이 끝나도 목록이 남는다', (tester) async {
    final first = _turn('x', 'r1');
    final rest = [_turn('x', 'r2', '2026-01-01T00:01:00Z'), _turn('x', 'r1', '2026-01-01T00:02:00Z')];
    final w = _World()..turns['a.example.com'] = [first, ...rest];
    await w.open(tester);
    await tester.tap(find.byKey(const Key('tab-agents')));
    await tester.pumpAndSettle();
    final rows = find.descendant(of: find.byKey(const Key('agents-list')), matching: find.byWidgetPredicate((w) => '${w.key}'.contains('agent-group-')));
    expect(rows, findsNWidgets(2));
    w.turns['a.example.com'] = rest;
    w.signal();
    await tester.pump(const Duration(milliseconds: 1100));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(rows, findsNWidgets(2));
    expect(find.byKey(const Key('agents-all')), findsOneWidget);
  });

  testWidgets('같은 스레드에 건 두 예약 사이에 다른 예약이 있고 앞 예약이 끝나도 목록이 남는다', (tester) async {
    final w = _World()..wakes = [_wake('w1', 'x', 'r1'), _wake('w2', 'x', 'r2'), _wake('w3', 'x', 'r1')];
    await w.open(tester);
    await tester.tap(find.byKey(const Key('tab-agents')));
    await tester.pumpAndSettle();
    for (final id in ['w1', 'w2', 'w3']) {
      expect(find.byKey(Key('agent-wake-$id')), findsOneWidget);
    }
    w.wakes = w.wakes.sublist(1);
    await w.app.loadAgents();
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('agent-wake-w1')), findsNothing);
    expect(find.byKey(const Key('agent-wake-w2')), findsOneWidget);
    expect(find.byKey(const Key('agent-wake-w3')), findsOneWidget);
    expect(find.byKey(const Key('agents-all')), findsOneWidget);
  });

  testWidgets('영어도 「0개」와 「모름」이 다른 말이고, 화면 읽기 이름은 일의 수라고 말한다', (tester) async {
    const en = StringsEn();
    expect(en.tabAgentsWorking(1), 'Agents — 1 task running');
    expect(en.tabAgentsWorking(4), 'Agents — 4 tasks running');
    expect(en.agentsNoneRunning, 'No agents are working right now.');
    expect(en.agentsLoadFailed, "Couldn't load");
  });

  testWidgets('앱이 가려진 동안에는 신호를 받아도 읽지 않고, 다시 보이면 최신 수로 맞춘다', (tester) async {
    final w = _World();
    await w.open(tester);
    // 신호를 받은 뒤 1초 안에 가려져도 읽지 않는다.
    w.signal();
    w.app.onHidden();
    final before = w.asked;
    w.turns['a.example.com'] = [_turn('x', 'r1'), _turn('y', 'r1')];
    await tester.pump(const Duration(milliseconds: 1100));
    w.signal();
    await tester.pump(const Duration(milliseconds: 1100));
    expect(w.asked, before);
    expect(_says('0'), findsOneWidget);
    w.app.onShown();
    await tester.pump();
    await tester.pump();
    expect(w.asked, before + 1);
    expect(_says('2'), findsOneWidget);
    // 돌아온 뒤에는 신호가 다시 통한다.
    w.turns['a.example.com'] = [_turn('x', 'r1')];
    w.signal();
    await tester.pump(const Duration(milliseconds: 1100));
    await tester.pump();
    expect(_says('1'), findsOneWidget);
  });

  testWidgets('끊기면 「?」, 다시 붙으면 바로 다시 읽는다', (tester) async {
    final w = _World()..turns['a.example.com'] = [_turn('x', 'r1')];
    await w.open(tester);
    final old = w.socket;
    w.socket = _Socket();
    old.drop();
    // 소켓 구독을 걷는 일은 가짜 시계 밖에서 끝난다.
    for (var i = 0; i < 5 && w.app.connection == SocketState.online; i++) {
      await tester.pump();
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 5)));
    }
    expect(w.app.connection, SocketState.reconnecting);
    await tester.pump();
    expect(_says('?'), findsOneWidget);
    w.turns['a.example.com'] = [_turn('x', 'r1'), _turn('y', 'r1')];
    await tester.pump(const Duration(seconds: 3));
    await tester.pumpAndSettle();
    expect(_says('2'), findsOneWidget);
  });

  testWidgets('커뮤니티를 바꾸면 앞 커뮤니티의 수가 남지 않는다', (tester) async {
    final w = _World()..turns['a.example.com'] = [_turn('x', 'r1')];
    await w.open(tester);
    expect(_says('1'), findsOneWidget);
    final key = w.app.communities.firstWhere((c) => c.baseUrl.contains('b.example')).key;
    await tester.runAsync(() => w.app.switchTo(key));
    await tester.pumpAndSettle();
    expect(_chip, findsOneWidget);
    expect(find.descendant(of: _chip, matching: find.byType(Text)), findsNothing, reason: '첫 답 전에는 자리만 비운다');
  });

  for (final width in [375.0, 320.0]) {
    for (final scale in [1.0, 1.3, 2.0]) {
      for (final count in [0, 12, 100, null]) {
        testWidgets('넘치지 않는다 — 폭 $width · ×$scale · ${count ?? '모름'}', (tester) async {
          await tester.binding.setSurfaceSize(Size(width, 667));
          addTearDown(() => tester.binding.setSurfaceSize(null));
          Widget bar(int? n) => MaterialApp(
                key: ValueKey(n),
                theme: harkroomTheme(Brightness.dark),
                home: MediaQuery(
                  data: MediaQueryData(size: Size(width, 667), textScaler: TextScaler.linear(scale), disableAnimations: true),
                  child: Scaffold(
                    body: Center(
                      child: Padding(
                        padding: const EdgeInsets.only(left: 12, right: 78),
                        child: FloatingTabBar(selected: 0, onSelect: (_) {}, items: [
                          const TabItem(key: Key('h'), icon: Icons.home, selectedIcon: Icons.home, label: '홈'),
                          const TabItem(key: Key('d'), icon: Icons.mail, selectedIcon: Icons.mail, label: 'DM'),
                          TabItem(key: const Key('tab-agents'), icon: Icons.smart_toy, selectedIcon: Icons.smart_toy,
                              label: '에이전트', working: WorkingChip(count: n, unknown: n == null)),
                        ]),
                      ),
                    ),
                  ),
                ),
              );
          await tester.pumpWidget(bar(count));
          expect(tester.takeException(), isNull);
          expect(_says(count == null ? '?' : (count > 99 ? '99+' : '$count')), findsOneWidget);
          final tab = tester.getRect(find.byKey(const Key('tab-agents')));
          final chip = tester.getRect(_chip);
          expect(chip.left >= tab.left && chip.right <= tab.right, isTrue);
          expect(tab.height, 48);
          final label = tester.getRect(find.text('에이전트'));
          await tester.pumpWidget(bar(3));
          expect(tester.getRect(find.text('에이전트')), label, reason: '수가 바뀌어도 이름이 움직이지 않는다');
        });
      }
    }
  }

  testWidgets('「동작 줄이기」를 켜면 점이 멈춘다 — iOS 는 reduceMotion 만 켠다', (tester) async {
    await tester.pumpWidget(MaterialApp(
        theme: harkroomTheme(Brightness.light), home: const Center(child: WorkingChip(count: 1, unknown: false))));
    await tester.pump(const Duration(seconds: 1));
    expect(tester.hasRunningAnimations, isTrue);
    addTearDown(tester.platformDispatcher.clearAccessibilityFeaturesTestValue);
    for (final still in const [FakeAccessibilityFeatures(reduceMotion: true), FakeAccessibilityFeatures(disableAnimations: true)]) {
      tester.platformDispatcher.accessibilityFeaturesTestValue = still;
      await tester.pump(const Duration(milliseconds: 100));
      await tester.pump(const Duration(milliseconds: 100));
      expect(tester.hasRunningAnimations, isFalse);
      tester.platformDispatcher.accessibilityFeaturesTestValue = const FakeAccessibilityFeatures();
      await tester.pump(const Duration(milliseconds: 100));
      expect(tester.hasRunningAnimations, isTrue);
    }
  });
}
