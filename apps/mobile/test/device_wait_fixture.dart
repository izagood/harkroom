import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/agent_meta.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/ask.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/agent_rows.dart';
import 'package:harkroom/screens/ask_card.dart';
import 'package:harkroom/screens/message_tile.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 꺼진 기기를 기다리는 줄·옮기기·스레드의 기기·7일 뒤 물음의 시험 재료. 기기 이름은 모두 지어낸 것이다.

/// 부른 글의 id — 링크는 UUID 일 때만 링크가 된다.
const callId = '11111111-1111-4111-8111-111111111111';

final now = DateTime.now().toUtc();

MessageRow deviceRow(String kind, Map<String, Object?> meta, {String body = 'x'}) => MessageRow.fromJson({
      'id': 'line',
      'seq': 1,
      'channelId': 'c1',
      'authorId': 'a1',
      'body': body,
      'kind': kind,
      'meta': meta,
      'reactions': <Object?>[],
      'createdAt': now.subtract(const Duration(hours: 2, minutes: 5)).toIso8601String(),
    });

/// 대기 줄 — [mark] 는 `deviceWait` 칸, [wake] 는 그 밖의 칸.
MessageRow waitRow({Map<String, Object?> mark = const {}, Map<String, Object?> wake = const {}, int askInDays = 6}) =>
    deviceRow('wake', {
      'kind': 'wake',
      'wake': {
        'wakeAt': now.add(Duration(days: askInDays)).toIso8601String(),
        'reason': '서버 글',
        'deviceWait': {'callId': callId, ...mark},
        ...wake,
      },
    });

MessageRow moveRow({Map<String, Object?> wake = const {}}) => deviceRow('wake', {
      'kind': 'wake',
      'wake': {'wakeAt': now.toIso8601String(), 'reason': '화면을 이어서 확인한다', 'deviceMove': <String, Object?>{}, ...wake},
    });

MessageRow endedRow(String why) => deviceRow('system', {
      'deviceWaitEnded': {'lineId': 'l', 'callId': callId, 'why': why},
    }, body: '서버 글: harkroom://message/$callId');

MessageRow cardRow() => deviceRow('user', {
      'kind': 'ask',
      'ask': {
        'options': [
          for (final id in ['keep', 'release', 'stop']) {'id': id, 'label': '서버 $id', 'hint': '서버 설명'},
        ],
        'to': {'kind': 'account', 'accountId': 'me'},
        'prompt': '서버 물음',
      },
      'deviceWaitCard': {'lineId': 'line', 'callId': callId, 'days': 7},
    }, body: '서버 본문');

const offDevice = {'id': 'd1', 'name': 'desk-one', 'live': false, 'usable': true, 'picked': true, 'order': 0};
const onDevice = {'id': 'd2', 'name': 'home-two', 'live': true, 'usable': true, 'picked': false};
const noLineDevice = {'id': 'd3', 'name': 'lab-three', 'live': true, 'usable': false, 'why': 'no_connection', 'picked': false};

http.Response jsonRes(Object? v, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(v)), status, headers: {'content-type': 'application/json'});
http.Response errRes(int status, String code) => jsonRes({'error': {'code': code, 'message': code}}, status);
http.Response lineRes(List<Map<String, Object?>> devices, {bool canMove = true}) =>
    jsonRes({'agentId': 'a1', 'kind': 'wait', 'state': 'waiting', 'devices': devices, 'canMove': canMove});

typedef Serve = http.Response Function(String method, String path);

class DeviceApp extends AppState {
  DeviceApp(Serve serve, this.calls)
      : _client = ApiClient(
          baseUrl: 'https://chat.example.com',
          token: 't',
          httpClient: MockClient((r) async {
            final path = r.url.path;
            if (path.startsWith('/device-lines') || path.endsWith('/device')) {
              calls.add('${r.method} $path ${r.body}'.trim());
              return serve(r.method, path);
            }
            return jsonRes({}, 404);
          }),
        ),
        super(sessions: SessionStore.inMemory());

  final ApiClient _client;
  final List<String> calls;

  @override
  ApiClient? get api => _client;

  @override
  Future<AgentModelOptions> agentModelOptions(String agentId) async => const AgentModelOptions();

  @override
  Future<void> setThreadAgentModel(String channelId, String rootId, String agentId, String? model, String? effort,
      {String? credentialId}) async {
    calls.add('MODEL $agentId ${model ?? '-'}');
  }
}

/// [child] 를 세우고 그 사이 부른 요청을 돌려준다.
Future<List<String>> pumpDevice(
  WidgetTester tester,
  Widget child,
  Serve serve, {
  String locale = 'ko',
  Brightness brightness = Brightness.light,
  double width = 375,
}) async {
  tester.view.physicalSize = Size(width * 3, 812 * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.reset);
  final calls = <String>[];
  final app = DeviceApp(serve, calls);
  addTearDown(app.dispose);
  app.accounts['a1'] = const AccountView(
      id: 'a1', handle: 'builder', displayName: 'builder', isAgent: true, isDisabled: false, avatarAttachmentId: null);
  app.threadAgentModels['r'] = const [];
  await tester.pumpWidget(MaterialApp(
    debugShowCheckedModeBanner: false,
    theme: harkroomTheme(brightness),
    builder: (_, nav) => I18n(strings: stringsFor(locale), child: AppScope(state: app, child: nav!)),
    home: Scaffold(body: SafeArea(child: SingleChildScrollView(child: child))),
  ));
  await settle(tester);
  return calls;
}

/// 도는 표시가 있을 수 있어 정해진 만큼만 흘린다.
Future<void> settle(WidgetTester tester) async {
  for (var i = 0; i < 8; i++) {
    await tester.pump(const Duration(milliseconds: 80));
  }
}

Widget wakeOf(MessageRow m) => WakeRow(message: m, wake: WakeMeta.read(m.meta)!);
Widget tileOf(MessageRow m) {
  final ask = AskMeta.read(m.meta);
  return MessageTile(message: m, card: ask == null ? null : AskCard(message: m, ask: ask));
}

/// 화면의 글자 전부.
String shown(WidgetTester tester) =>
    tester.widgetList<RichText>(find.byType(RichText)).map((r) => r.text.toPlainText()).join('\n');

http.Response http204() => http.Response('', 204);
