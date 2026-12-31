import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/ws.dart';
import 'package:harkroom/i18n/en.dart';
import 'package:harkroom/i18n/ko.dart';
import 'package:harkroom/main.dart';
import 'package:harkroom/screens/agents_screen.dart';
import 'package:harkroom/screens/thread_screen.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/state/thread_root_cache.dart';
import 'package:harkroom/ui/tokens.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 에이전트 탭 — 스레드별 묶음 · 예약 다섯 줄 · 제목 읽기 · 빈 상태 · 못 읽음.
class _Socket implements WsConnection {
  @override
  Stream<String> get messages => StreamController<String>().stream;
  @override
  int? get closeCode => null;
  @override
  void send(String data) {}
  @override
  Future<void> close() async {}
}

http.Response _json(Object body, [int status = 200]) =>
    http.Response(jsonEncode(body), status, headers: {'content-type': 'application/json; charset=utf-8'});
http.Response _error(int status) => _json({'error': {'code': 'x', 'message': 'x'}}, status);

Map<String, Object?> _turn(String agent, String? root, int minutes, {String channel = 'c1', bool requested = false}) => {
      'agentAccountId': agent, 'channelId': channel, 'threadRootId': root, 'harness': 'claude-code',
      'startedAt': DateTime.now().subtract(Duration(minutes: minutes, seconds: 5)).toUtc().toIso8601String(),
      'owned': true, if (requested) 'requested': true,
    };

Map<String, Object?> _wake(String id, String root, {String? title, Duration after = const Duration(minutes: 10, seconds: 30)}) => {
      'id': id, 'agentAccountId': 'x', 'channelId': 'c1', 'threadRootId': root, 'messageId': 'm-$id',
      'wakeAt': DateTime.now().add(after).toUtc().toIso8601String(), 'reason': '사유 원문 $id',
      'threadTitle': title == null ? null : {'agent': title, 'manual': null},
    };

Map<String, Object?> _root(String id, {String body = '', String? title}) => {
      'id': id, 'seq': 1, 'channelId': 'c1', 'threadRootId': null, 'authorId': 'x', 'kind': 'user', 'body': body,
      'meta': <String, Object?>{}, 'createdAt': '2026-01-01T00:00:00Z',
      if (title != null) 'threadTitle': {'agent': title, 'manual': null},
    };

class _World {
  List<Map<String, Object?>>? turns = [];
  List<Map<String, Object?>>? wakes = [];

  /// 첫 글. 값이 int 면 그 상태 코드로 실패한다. 없는 id 는 404.
  final roots = <String, Object>{};
  final asked = <String>[];
  late final AppState app;

  Future<void> open(WidgetTester tester, {Size size = const Size(375, 1600), double scale = 1, Locale locale = const Locale('ko')}) async {
    await tester.binding.setSurfaceSize(size);
    addTearDown(() => tester.binding.setSurfaceSize(null));
    final d = tester.platformDispatcher
      ..accessibilityFeaturesTestValue = const FakeAccessibilityFeatures(disableAnimations: true)
      ..localesTestValue = [locale]
      ..textScaleFactorTestValue = scale;
    addTearDown(d.clearAccessibilityFeaturesTestValue);
    addTearDown(d.clearLocalesTestValue);
    addTearDown(d.clearTextScaleFactorTestValue);
    app = AppState(
      sessions: SessionStore.inMemory(
        seed: jsonEncode({
          'active': 'me',
          'communities': [
            {'accountId': 'me', 'baseUrl': 'https://h.example.com', 'token': 't', 'handle': 'me'},
          ],
        }),
      ),
      apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: MockClient((req) async {
        final path = req.url.path;
        if (path == '/auth/me') return _json({'id': 'me', 'handle': 'me', 'displayName': 'me', 'isAdmin': false});
        if (path == '/channels') {
          return _json({'channels': [
            {'id': 'c1', 'name': 'task', 'kind': 'standard'},
            {'id': 'c2', 'name': 'a-very-long-channel-name-for-release', 'kind': 'standard'},
          ]});
        }
        if (path == '/dms') return _json({'dms': <Object?>[]});
        if (path == '/accounts') {
          return _json({'accounts': [
            {'id': 'x', 'handle': 'alpha', 'displayName': '', 'kind': 'agent'},
            {'id': 'y', 'handle': 'customer-support-triage-assistant', 'displayName': '', 'kind': 'agent'},
          ]});
        }
        if (path == '/reads') return _json({'reads': <Object?>[]});
        if (path == '/ws-ticket') return _json({'ticket': 'tk'});
        if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
        if (path == '/agent-wakes') return wakes == null ? _error(500) : _json({'wakes': wakes});
        if (path == '/agent-sessions') return turns == null ? _error(500) : _json({'sessions': turns});
        final m = RegExp(r'^/messages/([^/]+)$').firstMatch(path);
        if (m != null) {
          asked.add(m.group(1)!);
          final got = roots[m.group(1)!] ?? 404;
          return got is int ? _error(got) : _json(got);
        }
        return _error(404);
      })),
      connector: (_) async => _Socket(),
    );
    addTearDown(app.dispose);
    await tester.pumpWidget(HarkroomApp(state: app));
    await tester.pumpAndSettle();
  }

  Future<void> tab(WidgetTester tester) async {
    await tester.tap(find.byKey(const Key('tab-agents')));
    await tester.pumpAndSettle();
  }
}

const _ko = StringsKo();
Finder _group(String root) => find.byKey(Key('agent-group-c1-$root'));
Finder _wakeRow(String id) => find.byKey(Key('agent-wake-$id'));
Finder _in(Finder row, String text) => find.descendant(of: row, matching: find.text(text));

void main() {
  test('묶음은 오래된 일이 있는 스레드가 먼저이고, 같은 id 라도 채널이 다르면 가른다', () {
    AgentActivity at(String agent, String channel, String? root, int? minute) => AgentActivity(
        agentAccountId: agent, channelId: channel, threadRootId: root, harness: '',
        startedAt: minute == null ? null : DateTime.utc(2026, 1, 1, 0, minute), owned: true);
    final got = groupActivityByThread([
      at('a', 'c1', 'r2', 5), at('b', 'c1', null, null), at('c', 'c1', 'r1', 9), at('d', 'c1', 'r1', 1), at('e', 'c2', 'r1', 6),
    ]);
    expect([for (final g in got) '${g.channelId}/${g.threadRootId}:${g.turns.map((x) => x.agentAccountId).join()}'],
        ['c1/r1:dc', 'c1/r2:a', 'c2/r1:e', 'c1/null:b']);
  });

  testWidgets('같은 스레드의 일은 제목 하나 아래에 모이고, 누르면 그 스레드로 간다', (tester) async {
    final w = _World()
      ..turns = [_turn('x', 'r1', 6), _turn('x', 'r2', 3, requested: true), _turn('y', 'r1', 72), _turn('x', 'r1', 0)]
      ..roots['r1'] = _root('r1', title: '정한 제목', body: '첫 글')
      ..roots['r2'] = _root('r2', body: '**첫 글에서** 온 이름\n둘째 줄');
    await w.open(tester);
    await w.tab(tester);
    expect(find.text(_ko.agentsRunningCount(2, 4, 2)), findsOneWidget);
    expect(find.text('정한 제목'), findsOneWidget);
    expect(_in(_group('r1'), '#task'), findsOneWidget);
    expect(find.descendant(of: _group('r1'), matching: find.text('alpha')), findsNWidgets(2));
    for (final time in ['1시간 12분', '6분', '1분 미만']) {
      expect(_in(_group('r1'), time), findsOneWidget);
    }
    expect(_in(_group('r2'), '첫 글에서 온 이름'), findsOneWidget);
    expect(_in(_group('r2'), 'alpha · ${_ko.requestedTag}'), findsOneWidget);
    await tester.tap(_group('r2'));
    await tester.pumpAndSettle();
    expect(tester.widget<ThreadScreen>(find.byType(ThreadScreen)).rootId, 'r2');
  });

  testWidgets('예약은 다섯만 먼저 보이고 펼치면 전부 — 사유 원문은 없고, 누르면 그 스레드로 간다', (tester) async {
    final w = _World()..wakes = [for (var i = 1; i <= 7; i++) _wake('w$i', 'r$i', title: '제목 $i')];
    await w.open(tester);
    await w.tab(tester);
    expect(find.text(_ko.agentsWaitingCount(7)), findsOneWidget);
    expect(_wakeRow('w5'), findsOneWidget);
    expect(_wakeRow('w6'), findsNothing);
    for (final text in ['alpha', '#task', '10분 뒤', '제목 1']) {
      expect(_in(_wakeRow('w1'), text), findsOneWidget);
    }
    expect(find.textContaining('사유 원문'), findsNothing);
    await tester.tap(find.byKey(const Key('agents-waiting-more')));
    await tester.pumpAndSettle();
    expect(_wakeRow('w7'), findsOneWidget);
    expect(find.byKey(const Key('agents-waiting-more')), findsNothing);
    expect(w.asked, isEmpty, reason: '서버가 제목을 실어 준 예약은 첫 글을 묻지 않는다');
    await tester.tap(_wakeRow('w7'));
    await tester.pumpAndSettle();
    expect(tester.widget<ThreadScreen>(find.byType(ThreadScreen)).rootId, 'r7');
  });

  testWidgets('예약 다섯이면 펼치기가 없다. 시각은 곧·남은 시간·시각으로 적는다', (tester) async {
    final w = _World()
      ..wakes = [
        _wake('w1', 'r1', title: 'a', after: const Duration(seconds: 20)),
        _wake('w2', 'r1', title: 'a', after: const Duration(hours: 30)),
        for (var i = 3; i <= 5; i++) _wake('w$i', 'r1', title: 'a'),
      ];
    await w.open(tester);
    await w.tab(tester);
    expect(find.byKey(const Key('agents-waiting-more')), findsNothing);
    expect(_in(_wakeRow('w1'), _ko.agentsWakeSoon), findsOneWidget);
    expect(find.descendant(of: _wakeRow('w2'), matching: find.textContaining(RegExp(r'^\d\d/\d\d \d\d:\d\d$'))), findsOneWidget);
  });

  testWidgets('제목은 스레드마다 한 번만 묻는다 — 탭을 열기 전·접힌 예약은 묻지 않고, 다시 읽어도 다시 묻지 않는다', (tester) async {
    final w = _World()
      ..turns = [_turn('x', 'r1', 6), _turn('y', 'r1', 5), _turn('x', 'gone', 4)]
      ..wakes = [_wake('w0', 'r1'), for (var i = 1; i <= 6; i++) _wake('w$i', 'q$i')];
    for (final id in ['r1', for (var i = 1; i <= 6; i++) 'q$i']) {
      w.roots[id] = _root(id, body: '이름 $id');
    }
    await w.open(tester);
    expect(w.asked, isEmpty);
    await w.tab(tester);
    expect(w.asked..sort(), ['gone', 'q1', 'q2', 'q3', 'q4', 'r1']);
    for (var i = 0; i < 3; i++) {
      await w.app.loadAgents();
      await tester.pumpAndSettle();
    }
    expect(w.asked, hasLength(6), reason: '볼 수 없는 글(404)도 다시 묻지 않는다');
    await tester.tap(find.byKey(const Key('agents-waiting-more')));
    await tester.pumpAndSettle();
    expect(w.asked.skip(6), unorderedEquals(['q5', 'q6']));
  });

  testWidgets('제목을 못 읽은 줄도 남고 눌러서 갈 수 있다. 서버 탓이면 다시 읽을 때 다시 묻는다', (tester) async {
    final w = _World()
      ..turns = [_turn('x', 'r1', 6), _turn('x', 'blank', 5), _turn('x', null, 4)]
      ..wakes = [_wake('w1', 'gone')]
      ..roots['r1'] = 500
      ..roots['blank'] = _root('blank');
    await w.open(tester);
    await w.tab(tester);
    expect(_in(_group('r1'), _ko.agentsTitleMissing), findsOneWidget);
    expect(_in(_group('blank'), _ko.agentsTitleNone), findsOneWidget);
    expect(_in(_group(''), _ko.agentsNoThread), findsOneWidget);
    expect(_in(_wakeRow('w1'), _ko.agentsTitleMissing), findsOneWidget);
    w.roots['r1'] = _root('r1', body: '이제 읽힌다');
    await w.app.loadAgents();
    await tester.pumpAndSettle();
    expect(_in(_group('r1'), '이제 읽힌다'), findsOneWidget);
    expect(w.asked.where((x) => x == 'gone'), hasLength(1));
    await tester.tap(_wakeRow('w1'));
    await tester.pumpAndSettle();
    expect(tester.widget<ThreadScreen>(find.byType(ThreadScreen)).rootId, 'gone');
  });

  testWidgets('제목이 바뀌면 일과 예약의 줄이 함께 바뀌고, 첫 글을 지우면 남의 제목으로 남지 않는다', (tester) async {
    final w = _World()
      ..turns = [_turn('x', 'r1', 6)]
      ..wakes = [_wake('w1', 'r1', title: '옛 제목')]
      ..roots['r1'] = _root('r1', title: '옛 제목');
    await w.open(tester);
    await w.tab(tester);
    expect(find.text('옛 제목'), findsNWidgets(2));
    w.app.applyEvent({'type': 'thread.title.changed', 'channelId': 'c1', 'rootId': 'r1', 'title': {'agent': '옛 제목', 'manual': '새 제목'}});
    await tester.pumpAndSettle();
    expect(find.text('새 제목'), findsNWidgets(2));
    w.app.applyEvent({'type': 'message.deleted', 'channelId': 'c1', 'messageId': 'r1'});
    await tester.pumpAndSettle();
    expect(_in(_group('r1'), _ko.agentsTitleMissing), findsOneWidget);
  });

  testWidgets('아무 일도 없으면 빈 상자 하나만 서고 예약 묶음은 서지 않는다', (tester) async {
    final w = _World();
    await w.open(tester);
    await w.tab(tester);
    expect(find.text(_ko.agentsNoneRunning), findsOneWidget);
    expect(find.byKey(const Key('agents-waiting')), findsNothing);
    expect(find.byIcon(Icons.warning_amber), findsNothing);
  });

  testWidgets('둘을 따로 못 읽는다 — 하나가 실패해도 다른 하나와 에이전트 전체는 보이고, 다시 시도하면 돌아온다', (tester) async {
    final w = _World()
      ..turns = [_turn('x', 'r1', 6)]
      ..wakes = null
      ..roots['r1'] = _root('r1', body: '이름');
    await w.open(tester);
    await w.tab(tester);
    final running = find.byKey(const Key('agents-running-failed'));
    final waiting = find.byKey(const Key('agents-waiting-failed'));
    expect(_group('r1'), findsOneWidget);
    expect(running, findsNothing);
    // 색만으로 말하지 않는다 — 세모와 글자가 함께 선다.
    expect(find.descendant(of: waiting, matching: find.byIcon(Icons.warning_amber)), findsOneWidget);
    expect(_in(waiting, _ko.agentsLoadFailed), findsOneWidget);
    w
      ..turns = null
      ..wakes = [_wake('w1', 'r1', title: '예약 제목')];
    w.app.agentActivity.clear();
    await tester.tap(_in(waiting, _ko.commonRetry));
    await tester.pumpAndSettle();
    expect(running, findsOneWidget);
    expect(waiting, findsNothing);
    expect(find.text('예약 제목'), findsOneWidget);
    expect(find.text(_ko.agentsNoneRunning), findsNothing);
    expect(find.byKey(const Key('agent-x')), findsOneWidget);
    w.turns = [];
    await tester.tap(_in(running, _ko.commonRetry));
    await tester.pumpAndSettle();
    expect(running, findsNothing);
    expect(find.text(_ko.agentsNoneRunning), findsOneWidget);
  });

  for (final width in [375.0, 320.0]) {
    for (final scale in [1.0, 2.0]) {
      testWidgets('긴 이름·제목·채널도 넘치지 않고 누를 자리는 44 이상 — 폭 $width · ×$scale', (tester) async {
        final long = ('실제 앱에서 하루 동안 끊기지 않는지 확인하기 ' * 3).trim();
        final w = _World()
          ..turns = [_turn('y', 'r1', 72, channel: 'c2', requested: true)]
          ..wakes = [{..._wake('w1', 'r1', title: long, after: const Duration(hours: 30)), 'agentAccountId': 'y', 'channelId': 'c2'}, _wake('w2', 'r1', title: 'a')]
          ..roots['r1'] = _root('r1', title: long);
        await w.open(tester, size: Size(width, 2400), scale: scale, locale: const Locale('en'));
        await w.tab(tester);
        expect(tester.takeException(), isNull);
        final title = find.descendant(of: _wakeRow('w1'), matching: find.text(long));
        expect(tester.widget<Text>(title).maxLines, 2);
        for (final row in [find.byKey(const Key('agent-group-c2-r1')), _wakeRow('w1'), _wakeRow('w2')]) {
          expect(tester.getSize(row).height, greaterThanOrEqualTo(HarkroomSize.row));
          expect(tester.getSize(row).width, lessThanOrEqualTo(width));
        }
      });
    }
  }

  test('영어 문구', () {
    const en = StringsEn();
    expect(en.agentsRunningCount(4, 10, 7), 'Agents: 4 · Tasks: 10 · Threads: 7');
    expect(en.agentsWaitingCount(19), 'Scheduled check-ins 19');
    expect((en.agentsWakeSoon, en.agentsUnderMinute, en.elsewhereMore('14')), ('any moment', '<1m', 'Show 14 more'));
  });

  test('동시에 넷까지만 묻고, 묻는 사이 지우거나 세션이 바뀌면 늦은 답을 버린다', () async {
    final open = <String, Completer<MessageRow>>{};
    final cache = ThreadRootCache((id) => (open[id] = Completer()).future);
    for (var i = 0; i < 6; i++) {
      cache
        ..request('r$i')
        ..request('r$i');
    }
    expect(open.keys, ['r0', 'r1', 'r2', 'r3']);
    cache.remove('r0');
    open['r0']!.complete(MessageRow.fromJson(_root('r0', body: '늦은 답')));
    open['r1']!.complete(MessageRow.fromJson(_root('r1', body: '제목')));
    await pumpEventQueue();
    expect(cache['r0'], isNull);
    expect(cache.missing('r0'), isTrue);
    expect(cache['r1']!.body, '제목');
    expect(open.keys, hasLength(6));
    cache.clear();
    open['r2']!.complete(MessageRow.fromJson(_root('r2')));
    await pumpEventQueue();
    expect(cache['r2'], isNull);
    expect(cache.missing('r2'), isFalse);
  });

  test('다시 붙으면 다시 묻되 답이 올 때까지 앞 제목을 두고, 실패해도 잃지 않는다', () async {
    var asked = 0;
    var down = false;
    final cache = ThreadRootCache((id) async {
      asked++;
      if (down) throw StateError('끊김');
      return MessageRow.fromJson(_root(id, body: '제목'));
    });
    cache.request('r');
    await pumpEventQueue();
    down = true;
    cache
      ..refresh()
      ..request('r');
    expect(cache['r']!.body, '제목');
    await pumpEventQueue();
    expect(cache['r']!.body, '제목');
    cache.request('r');
    expect(asked, 2, reason: '실패한 것은 다시 읽기 전까지 되묻지 않는다');
    cache
      ..retryFailed()
      ..request('r');
    expect(asked, 3);
    await pumpEventQueue();
  });
}
