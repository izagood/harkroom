import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/ws.dart';
import 'package:harkroom/main.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:integration_test/integration_test.dart';

/// 에이전트 탭 그림 — `flutter drive --driver=test_driver/integration_test.dart
/// --target=integration_test/agents_gallery_test.dart -d <시뮬레이터 id>` → `build/gallery/50-agents-*.png`.
/// 이름과 제목은 전부 지어낸 것이다.
/// 붙어 있기만 한 소켓 — 끊기면 머리에 띠가 서고 건수가 빠진다.
class _IdleConnection implements WsConnection {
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

String _at(int minutes) => DateTime.now().add(Duration(minutes: minutes, seconds: 20)).toUtc().toIso8601String();

enum _Scene { full, long, empty, failed }

const _titles = {
  'r1': '결제 화면 오류 원인 찾기',
  'r2': '주간 보고서 자동 정리 — 표·그림·링크까지 한 번에 만드는 방법',
  'r3': '답변 속도 측정',
  'r4': '앱이 밤새 켜져 있어도 연결이 끊기지 않는지 확인하고, 끊기면 사용자가 모르게 다시 붙도록 고치기',
};

http.Client _server(_Scene scene) => MockClient((req) async {
      final path = req.url.path;
      Map<String, Object?> turn(String agent, String channel, String? root, int minutes) => {
            'agentAccountId': agent, 'channelId': channel, 'threadRootId': root, 'harness': 'claude-code',
            'startedAt': _at(-minutes - 1), 'owned': true,
          };
      Map<String, Object?> wake(int i, String agent, String channel, String root, int minutes) => {
            'id': 'w$i', 'agentAccountId': agent, 'channelId': channel, 'threadRootId': root, 'messageId': 'm$i',
            'wakeAt': _at(minutes), 'reason': null, 'threadTitle': {'agent': _titles[root], 'manual': null},
          };
      if (path == '/auth/me') return _json({'id': 'me', 'handle': 'me', 'displayName': 'me', 'isAdmin': true});
      if (path == '/channels') {
        return _json({'channels': [
          {'id': 'c1', 'name': 'task', 'kind': 'standard'},
          {'id': 'c2', 'name': 'mobile-release-planning', 'kind': 'standard'},
        ]});
      }
      if (path == '/dms') return _json({'dms': <Object?>[]});
      if (path == '/accounts') {
        return _json({'accounts': [
          for (final (id, handle) in [('a', 'planner'), ('b', 'builder'), ('c', 'customer-support-triage-assistant')])
            {'id': id, 'handle': handle, 'displayName': handle, 'kind': 'agent'},
        ]});
      }
      if (path == '/ws-ticket') return _json({'ticket': 'tk'});
      if (path == '/reads') return _json({'reads': <Object?>[]});
      if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
      if (scene == _Scene.failed && path.startsWith('/agent-')) return _json({'error': {'code': 'x', 'message': 'x'}}, 500);
      if (path == '/agent-sessions') {
        return _json({'sessions': switch (scene) {
          _Scene.full => [
              turn('a', 'c1', 'r1', 6), turn('b', 'c1', 'r1', 5), turn('a', 'c1', 'r2', 3),
              turn('b', 'c1', 'r3', 2), turn('a', 'c1', 'r3', 0),
            ],
          _Scene.long => [turn('c', 'c2', 'r4', 72), turn('b', 'c2', 'r4', 0), turn('a', 'c1', 'gone', 4)],
          _ => <Object?>[],
        }});
      }
      if (path == '/agent-wakes') {
        return _json({'wakes': switch (scene) {
          _Scene.full => [
              wake(1, 'b', 'c1', 'r1', 0), wake(2, 'a', 'c1', 'r2', 2), wake(3, 'a', 'c1', 'r3', 4),
              wake(4, 'b', 'c1', 'r1', 25), wake(5, 'a', 'c1', 'r4', 200), wake(6, 'a', 'c1', 'r1', 300), wake(7, 'b', 'c1', 'r2', 2000),
            ],
          _Scene.long => [wake(1, 'c', 'c2', 'r4', 2000)],
          _ => <Object?>[],
        }});
      }
      final root = path.startsWith('/messages/') ? path.split('/').last : null;
      if (_titles[root] case final String title) {
        return _json({
          'id': root, 'seq': 1, 'channelId': 'c1', 'threadRootId': null, 'authorId': 'me', 'kind': 'user', 'body': title,
          'meta': <String, Object?>{}, 'createdAt': '2026-01-01T00:00:00Z',
        });
      }
      return _json({'error': {'code': 'not_found', 'message': path}}, 404);
    });

void main() {
  final binding = IntegrationTestWidgetsFlutterBinding.ensureInitialized();
  for (final scene in _Scene.values) {
    testWidgets('에이전트 탭 ${scene.name}', (tester) async {
      final d = tester.platformDispatcher;
      addTearDown(d.clearPlatformBrightnessTestValue);
      final app = AppState(
        sessions: SessionStore.inMemory(
          seed: jsonEncode({
            'active': 'me',
            'communities': [
              {'accountId': 'me', 'baseUrl': 'https://h.example.com', 'token': 't', 'handle': 'me'},
            ],
          }),
        ),
        apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: _server(scene)),
        connector: (_) async => _IdleConnection(),
      );
      addTearDown(app.dispose);
      Future<void> shot(String name) async {
        for (var i = 0; i < 15; i++) {
          await tester.pump(const Duration(milliseconds: 60));
        }
        await binding.takeScreenshot('50-agents-${scene.name}-$name');
      }

      d.platformBrightnessTestValue = Brightness.light;
      await tester.pumpWidget(HarkroomApp(state: app));
      for (var i = 0; i < 15; i++) {
        await tester.pump(const Duration(milliseconds: 60));
      }
      await tester.tap(find.byKey(const Key('tab-agents')));
      await shot('light');
      d.platformBrightnessTestValue = Brightness.dark;
      await shot('dark');
      final more = find.byKey(const Key('agents-waiting-more'));
      if (scene != _Scene.full) return;
      await tester.scrollUntilVisible(more, 200,
          scrollable: find.descendant(of: find.byKey(const Key('agents-list')), matching: find.byType(Scrollable)).first);
      await tester.drag(find.byKey(const Key('agents-list')), const Offset(0, -160));
      await shot('more-dark');
      await tester.tap(more);
      await shot('expanded-dark');
    });
  }
}
