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

/// **링크 미리보기 갤러리.** 앱 안 링크 칩의 상태(불러오는 중·불러오지 못함·글·긴 이름·🔒·🗑·⛓·📎·계획)와
/// 칩을 탭했을 때의 시트, 글 링크가 하나뿐인 글 아래의 카드를 라이트·다크로 찍는다.
///
/// 찍는 법(`gallery_test.dart` 와 같다):
/// ```
/// flutter drive --driver=test_driver/integration_test.dart \
///   --target=integration_test/link_preview_gallery_test.dart -d <시뮬레이터>
/// ```
/// 결과는 `build/gallery/lp-*.png`. 데이터는 전부 지어낸 값이다.
void main() {
  final binding = IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  Future<void> settle(WidgetTester tester, [int frames = 12]) async {
    for (var i = 0; i < frames; i++) {
      await tester.pump(const Duration(milliseconds: 60));
    }
  }

  Future<void> shot(WidgetTester tester, String name) async {
    await settle(tester, 10);
    await binding.takeScreenshot(name);
  }

  testWidgets('링크 미리보기', (tester) async {
    final srv = _PreviewServer();
    final app = _app(srv.client);
    addTearDown(app.dispose);
    await tester.pumpWidget(HarkroomApp(state: app));
    await settle(tester);

    Future<void> pass(String tag) async {
      // 1) 불러오는 중 — 서버가 답을 쥐고 있다.
      srv.hold = Completer<void>();
      await tester.tap(find.byKey(const Key('channel-c1')));
      await settle(tester, 6);
      await shot(tester, 'lp-$tag-1-loading');
      // 2) 불러오지 못함 — 쥐고 있던 요청을 500 으로 끝낸다.
      srv.fail = true;
      srv.hold!.complete();
      srv.hold = null;
      await shot(tester, 'lp-$tag-2-failed');
      // 3) 다시 묻는다(다시 연결과 같은 길) → 칩 상태 전부와 카드.
      srv.fail = false;
      app.messagePreviews.retryFailed();
      app.attachmentPreviews.retryFailed();
      await settle(tester);
      await shot(tester, 'lp-$tag-3-chips');
      // 4) 글 칩 탭 → 시트.
      await tester.tap(find.byKey(const Key('msg-ref-chip-$_ok')).first);
      await shot(tester, 'lp-$tag-4-sheet');
      await tester.tapAt(const Offset(20, 120));
      await settle(tester);
      // 5) 🔒 칩 탭 → 「링크 복사」만 있는 시트.
      await tester.tap(find.byKey(const Key('msg-ref-chip-$_locked')).first);
      await shot(tester, 'lp-$tag-5-sheet-locked');
      await tester.tapAt(const Offset(20, 120));
      await settle(tester);
      await tester.tap(find.byType(BackButton));
      await settle(tester);
      // 다음 판을 위해 잊는다.
      app.messagePreviews.clear();
      app.attachmentPreviews.clear();
    }

    await pass('light');
    tester.platformDispatcher.platformBrightnessTestValue = Brightness.dark;
    addTearDown(tester.platformDispatcher.clearPlatformBrightnessTestValue);
    await settle(tester, 20);
    await pass('dark');
  });
}

const _me = '00000000-0000-4000-8000-000000000001';
const _alice = '00000000-0000-4000-8000-000000000002';
const _longName = '00000000-0000-4000-8000-000000000003';
const _ok = '11111111-1111-4111-8111-111111111111';
const _long = '22222222-2222-4222-8222-222222222222';
const _locked = '33333333-3333-4333-8333-333333333333';
const _deleted = '44444444-4444-4444-8444-444444444444';
const _missing = '55555555-5555-4555-8555-555555555555';
const _planRoot = '77777777-7777-4777-8777-777777777777';
const _att = '66666666-6666-4666-8666-666666666666';

AppState _app(http.Client client) => AppState(
      sessions: SessionStore.inMemory(
        seed: jsonEncode({
          'active': _me,
          'communities': [
            {'accountId': _me, 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
          ],
        }),
      ),
      apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: client),
      connector: (_) async => _IdleConnection(),
    );

String _ago(int minutes) => DateTime.now().toUtc().subtract(Duration(minutes: minutes)).toIso8601String();

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

Map<String, Object?> _m(String id, int seq, String author, String body, int ago) => {
      'id': id,
      'seq': seq,
      'channelId': 'c1',
      'authorId': author,
      'body': body,
      'kind': 'user',
      'createdAt': _ago(ago),
      'reactions': <Object?>[],
      'attachments': <Object?>[],
    };

class _PreviewServer {
  Completer<void>? hold;
  bool fail = false;

  late final MockClient client = MockClient((req) async {
    final path = req.url.path;
    if (path == '/auth/me') return _json({'id': _me, 'handle': 'me', 'displayName': 'me', 'isAdmin': false});
    if (path == '/channels') {
      return _json({
        'channels': [
          {'id': 'c1', 'name': 'task', 'kind': 'standard', 'visibility': 'public'},
        ],
      });
    }
    if (path == '/accounts') {
      return _json({
        'accounts': [
          {'id': _me, 'handle': 'me', 'displayName': 'me', 'kind': 'human'},
          {'id': _alice, 'handle': 'alice', 'displayName': 'alice', 'kind': 'human'},
          {'id': _longName, 'handle': 'release_coordinator', 'displayName': 'release_coordinator_bot', 'kind': 'agent'},
        ],
      });
    }
    if (path == '/reads') return _json({'reads': <Object?>[]});
    if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
    if (path.endsWith('/read')) return _json(<String, Object?>{});
    if (path == '/channels/c1/messages') {
      return _json({
        'messages': [
          _m('m1', 1, _alice, '어제 정리한 배포 순서야 harkroom://message/$_ok', 30),
          _m('m2', 2, _me,
              '긴 이름 harkroom://message/$_long\n잠긴 글 harkroom://message/$_locked\n지운 글 harkroom://message/$_deleted\n없는 글 harkroom://message/$_missing',
              20),
          _m('m3', 3, _alice, '첨부 $_att 랑 계획 단계 harkroom://plan/$_planRoot/s1 같이 봐 줘', 10),
        ],
        'hasMore': false,
      });
    }
    if (path == '/threads/$_planRoot/plan') {
      return _json({
        'plan': {
          'rootId': _planRoot,
          'channelId': 'c1',
          'rev': 1,
          'updatedAt': _ago(5),
          'updatedBy': _alice,
          'flagged': null,
          'doc': {
            'goal': '모바일 내보내기',
            'groups': <Object?>[],
            'steps': [
              {'id': 's1', 'title': '빌드 서명 확인', 'state': 'active', 'links': <Object?>[], 'dependsOn': <Object?>[]},
            ],
          },
        },
      });
    }
    if (path == '/messages/previews' || path == '/attachments/meta') {
      final h = hold;
      if (h != null) await h.future;
      if (fail) return _json({'error': {'code': 'unavailable', 'message': 'x'}}, 503);
      final ids = ((jsonDecode(req.body) as Map)['ids'] as List).cast<String>();
      if (path == '/attachments/meta') {
        return _json({
          'attachments': [
            for (final id in ids)
              {'id': id, 'state': 'ok', 'filename': 'deploy-checklist.pdf', 'contentType': 'application/pdf', 'sizeBytes': 43008, 'messageId': null},
          ],
        });
      }
      return _json({
        'previews': [
          for (final id in ids)
            switch (id) {
              _ok => {
                  'id': id,
                  'state': 'ok',
                  'channelId': 'c1',
                  'threadRootId': null,
                  'authorId': _alice,
                  'createdAt': _ago(240),
                  'kind': 'user',
                  'excerpt': '배포 순서: 1) 서버 판올림 2) 데스크톱 릴리스 3) 모바일 내보내기. 막히면 이 스레드에 적어 줘',
                  'attachmentCount': 1,
                },
              _long => {
                  'id': id,
                  'state': 'ok',
                  'channelId': 'c1',
                  'threadRootId': null,
                  'authorId': _longName,
                  'createdAt': _ago(300),
                  'kind': 'user',
                  'excerpt': '릴리스 노트 초안을 올렸다 — 고칠 곳이 있으면 답글로',
                  'attachmentCount': 0,
                },
              _locked => {'id': id, 'state': 'locked'},
              _deleted => {'id': id, 'state': 'deleted'},
              _ => {'id': id, 'state': 'missing'},
            },
        ],
      });
    }
    if (path == '/ws-ticket') return _json({'ticket': 'tk'});
    return _json({'error': {'code': 'not_found', 'message': path}}, 404);
  });
}

class _IdleConnection implements WsConnection {
  final _ctrl = StreamController<String>();

  @override
  int? get closeCode => null;

  @override
  Stream<String> get messages => _ctrl.stream;

  @override
  void send(String payload) {}

  @override
  Future<void> close() async {
    if (!_ctrl.isClosed) await _ctrl.close();
  }
}
