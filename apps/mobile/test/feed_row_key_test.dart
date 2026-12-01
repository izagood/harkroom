import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/card_flags.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/thread_screen.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 피드 줄은 메시지 id 키로 선다 — 2026-12-01 실기기 신고: 에이전트 그림 버튼을 누르면 「✓ 라벨 시각」이 잠깐 섰다가,
/// 서버가 그 아래에 누름 줄을 붙이는 순간 사라졌다. 줄에 키가 없어 자리가 밀리면 카드 상태가 새로 지어졌다.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

final _ui = [
  {'version': '1.0', 'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId}},
  {
    'version': '1.0',
    'updateComponents': {
      'surfaceId': 's1',
      'components': [
        {'id': 'root', 'component': 'Column', 'children': ['q', 'go']},
        {'id': 'q', 'component': 'Text', 'text': 'Ready?'},
        {'id': 'go', 'component': 'Button', 'label': 'Start', 'value': 'start'},
      ],
    },
  },
];

Map<String, Object?> _row(String id, int seq, String author, String body, {String? root, Object? ui, String kind = 'user', Map? meta}) => {
      'id': id,
      'seq': seq,
      'channelId': 'c1',
      'threadRootId': root,
      'authorId': author,
      'body': body,
      'kind': kind,
      'meta': ?meta,
      'ui': ?ui,
      'replyCount': root == null ? 1 : null,
      'createdAt': DateTime.utc(2026, 12, 1, 9).add(Duration(minutes: seq)).toIso8601String(),
    };

var _pressed = 0;

MockClient _client() => MockClient((req) async {
      final path = req.url.path;
      if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'me', 'displayName': 'Me', 'isAdmin': false});
      if (path == '/channels') return _json({'channels': [{'id': 'c1', 'name': 'task', 'kind': 'standard'}]});
      if (path == '/accounts') {
        return _json({
          'accounts': [
            {'id': 'me-1', 'handle': 'me', 'displayName': 'Me', 'kind': 'human'},
            {'id': 'bot', 'handle': 'bot', 'displayName': 'bot', 'kind': 'agent'},
          ],
        });
      }
      if (path == '/reads') return _json({'reads': <Object?>[]});
      if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
      if (path.contains('/agent-models') || path.contains('/auto-mentions')) {
        return _json({'agentModels': <Object?>[], 'autoMentions': <Object?>[]});
      }
      if (path == '/messages/card/ui-action') {
        _pressed++;
        return _json({'ok': true});
      }
      if (path == '/channels/c1/messages') {
        if (req.url.queryParameters['thread'] != 'root') return _json({'messages': <Object?>[], 'hasMore': false});
        return _json({
          'messages': [
            _row('root', 1, 'me-1', 'root post'),
            _row('card', 2, 'bot', 'pick one', root: 'root', ui: _ui),
          ],
          'hasMore': false,
        });
      }
      if (path == '/ws-ticket') return _json({'ticket': 'tk'});
      return _json({'error': {'code': 'not_found', 'message': path}}, 404);
    });

Future<AppState> _boot() async {
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
        ],
      }),
    ),
    apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: _client()),
    connector: (_) async => throw StateError('no socket'),
  );
  await app.boot();
  return app;
}

void main() {
  setUp(() {
    _pressed = 0;
    CardUiFlags.cardUiB.value = true;
  });
  tearDown(() => CardUiFlags.cardUiB.value = CardUiFlags.defaultCardUiB);

  testWidgets('누름 줄이 붙은 뒤에도 카드의 ✓ 상태가 남는다', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    await tester.pumpWidget(MaterialApp(
      theme: harkroomTheme(Brightness.light),
      builder: (context, child) => I18n(strings: stringsFor('en'), child: AppScope(state: app, child: child!)),
      home: const ThreadScreen(channelId: 'c1', rootId: 'root'),
    ));
    await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    expect(app.threadLoad['root'], LoadState.loaded);

    // 누르면 카드가 접혀 버튼이 걷히고 「✓ Start 시각」만 남는다(선택지 A안 #5).
    await tester.tap(find.byKey(const Key('card-button-go')));
    await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
    await tester.pump();
    expect(_pressed, 1);
    expect(find.byKey(const Key('card-status')), findsOneWidget);
    expect(find.byKey(const Key('card-button-go')), findsNothing);

    // 서버가 카드 아래에 누름 시스템 줄을 붙인다(R5 설계) — 줄 자리가 하나씩 밀린다.
    app.applyEvent({
      'type': 'message.created',
      'message': _row('press', 3, 'me-1', 'Start', root: 'root', kind: 'system', meta: {
        'uiAction': {'kind': 'pressed', 'messageId': 'card', 'componentId': 'go', 'label': 'Start'},
      }),
    });
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));

    expect(find.byKey(const Key('card-status')), findsOneWidget);
    expect(find.byKey(const Key('card-button-go')), findsNothing);
  });
}
