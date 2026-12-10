import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/ws.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/message_tile.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

class _Sock implements WsConnection {
  final c = StreamController<String>();
  @override
  int? get closeCode => null;
  @override
  Stream<String> get messages => c.stream;
  @override
  void send(String payload) {}
  @override
  Future<void> close() async => c.close();
}

http.Response _json(Object o) => http.Response(jsonEncode(o), 200, headers: {'content-type': 'application/json; charset=utf-8'});

MockClient _client() => MockClient((req) async {
      final path = req.url.path;
      if (path == '/auth/me') {
        return _json({'id': 'me-1', 'handle': 'alice', 'displayName': 'alice', 'isAgent': false, 'isAdmin': false, 'mustChangePassword': false, 'avatarAttachmentId': null});
      }
      if (path == '/channels') return _json({'channels': [{'id': 'c1', 'name': 'task', 'type': 'public'}]});
      if (path == '/ws-ticket') return _json({'ticket': 'tk'});
      if (path == '/accounts') {
        return _json({'accounts': [
          {'id': 'me-1', 'handle': 'alice', 'displayName': 'alice', 'kind': 'human', 'isDisabled': false},
          {'id': 'g1', 'handle': 'task_manager', 'displayName': 'task_manager', 'kind': 'agent', 'isDisabled': false},
        ]});
      }
      if (path.contains('/agent-models') || path.contains('/auto-mentions')) return _json({'agentModels': <Object?>[], 'autoMentions': <Object?>[]});
      if (path == '/reads') return _json({'reads': <Object?>[]});
      if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
      return _json({'messages': <Object?>[], 'hasMore': false});
    });

Future<AppState> bootApp() async {
  final sock = _Sock();
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'alice'},
        ],
      }),
    ),
    apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: _client()),
    connector: (_) async => sock,
  );
  await app.boot();
  await app.openChannel('c1');
  return app;
}

const autoBody = '@task_manager 오늘 09:00 「Rebelro 모니터링 일일 요약」 회차에서 rebelro가 #task에 올린 그래프형 HTML의 **뷰(그림)만** Slack 채널에 보내 줘.\n\n'
    '**절차**\n1. #task에서 오늘(KST) 09:00 이후 rebelro가 올린 일일 요약 글을 찾는다. 없으면 10분 간격으로 세 번까지 다시 본다.\n'
    '2. attachment.fetch로 HTML을 받아 `html,body{height:auto}` 를 덧대 전체 높이로 펼친다.\n3. 헤드리스 Chrome으로 PNG를 찍는다(폭 1200, 기기 배율 2).\n'
    '4. Slack 채널에 PNG만 올리고, 본문에는 날짜 한 줄만 쓴다.\n5. 끝나면 이 글에 ✅ 반응을 단다.';

MessageRow row(String id, int seq, String body, {bool auto = true, List<Object?> reactions = const [], int? replies}) => MessageRow.fromJson({
      'id': id,
      'seq': seq,
      'channelId': 'c1',
      'threadRootId': null,
      'authorId': 'me-1',
      'body': body,
      'kind': 'user',
      'meta': auto
          ? {'automation': {'id': 'acecfd48', 'name': 'Rebelro 일일 요약 → Slack', 'trigger': 'schedule', 'runId': 'r1'}}
          : <String, Object?>{},
      'createdAt': DateTime.now().toUtc().subtract(Duration(minutes: 60 - seq * 10)).toIso8601String(),
      'reactions': reactions,
      'attachments': <Object?>[],
      'replyCount': replies,
      if (replies != null) 'lastReplyAt': DateTime.now().toUtc().subtract(const Duration(minutes: 3)).toIso8601String(),
      if (replies != null) 'participantIds': ['g1'],
    });

Future<void> pumpTiles(WidgetTester tester, AppState app, List<MessageRow> rows, {double width = 375, double height = 812, Key? boundary}) async {
  tester.view.physicalSize = Size(width * 3, height * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(MaterialApp(
    debugShowCheckedModeBanner: false,
    theme: harkroomTheme(Brightness.light),
    builder: (context, child) => I18n(strings: stringsFor('ko'), child: AppScope(state: app, child: child!)),
    home: RepaintBoundary(
      key: boundary,
      child: Scaffold(body: ListView(children: [for (final m in rows) MessageTile(message: m, onOpenThread: () {})])),
    ),
  ));
  await tester.pump();
}
