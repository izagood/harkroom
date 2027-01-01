// 스레드에서 연결의 모델 고르기 — 옛 서버 물러남과 「저장된 척」 막기.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/agent_model.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

const _pool = ThreadLineOption(id: 'p1', name: 'main pool', kind: 'pool', tier: 1, pickable: true, isDefault: true, harness: 'claude-code');
const _key = ThreadLineOption(
    id: 'k1', name: 'team key', kind: 'key', tier: 1, pickable: true, harness: 'claude-code', model: 'glm-4.6', custom: true);

class _App extends AppState {
  _App(this.first) : super(sessions: SessionStore.inMemory());
  final String? first;
  final List<Object?> picked = [];

  @override
  Future<List<ThreadLineOption>> threadLineOptions(String channelId, String rootId, String agentId) async => const [_key, _pool];

  @override
  Future<String?> threadFirstLine(String channelId, String rootId, String agentId, {String? fallback}) async => first;

  @override
  Future<AgentModelOptions> agentModelOptions(String agentId) async => const AgentModelOptions(
      harness: 'claude-code', model: 'opus', models: [HarnessModelOption(id: 'opus'), HarnessModelOption(id: 'sonnet')]);

  @override
  Future<void> setThreadAgentModel(String channelId, String rootId, String agentId, String? model, String? effort,
      {String? credentialId}) async {
    picked.add((model, credentialId));
  }
}

Future<_App> _openSheet(WidgetTester tester, {String? first, ThreadAgentModel? row}) async {
  tester.view.physicalSize = const Size(375 * 3, 812 * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.reset);
  final app = _App(first);
  addTearDown(app.dispose);
  app.accounts['a1'] = AccountView(
      id: 'a1', handle: 'coder', displayName: 'coder', isAgent: true, isDisabled: false, avatarAttachmentId: null);
  app.threadAgentModels['r'] = [row ?? const ThreadAgentModel(agentId: 'a1', model: null, effort: null, stale: false)];
  await tester.pumpWidget(MaterialApp(
    theme: harkroomTheme(Brightness.light),
    builder: (context, child) => I18n(strings: stringsFor('ko'), child: AppScope(state: app, child: child!)),
    home: const Scaffold(body: ThreadModelBar(channelId: 'c', rootId: 'r', agentIds: ['a1'])),
  ));
  await tester.pumpAndSettle();
  await tester.tap(find.byKey(const Key('thread-model-chip-coder')));
  await tester.pumpAndSettle();
  return app;
}

bool _selected(WidgetTester tester, String key) => tester.widget<ChoiceChip>(find.byKey(Key(key))).selected;

void main() {
  testWidgets('먼저 쓸 연결을 안 정했으면 지금 연결(기본)을 골라 둔 채 열고 그 연결에 저장한다', (tester) async {
    final app = await _openSheet(tester);
    expect(_selected(tester, 'model-line-p1'), isTrue);
    expect(find.text('main pool · 지금 연결 · 1단계'), findsOneWidget);
    expect(find.byKey(const Key('model-reset-keeps')), findsNothing);
    expect(find.text('! 모델을 고른다'), findsOneWidget);
    await tester.tap(find.byKey(const Key('model-option-sonnet')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('model-line-needs')), findsNothing);
    await tester.tap(find.byKey(const Key('model-apply')));
    await tester.pumpAndSettle();
    expect(app.picked, [('sonnet', 'p1')]);
  });

  testWidgets('먼저 쓰는 연결이 있으면 그 연결로 열고, 되돌리기는 모델만이라고 적는다', (tester) async {
    final app = await _openSheet(tester, first: 'k1');
    expect(_selected(tester, 'model-line-k1'), isTrue);
    expect(find.text('모델만 되돌리기'), findsOneWidget);
    expect(find.text('모델을 되돌려도 먼저 쓰는 연결은 team key 그대로다.'), findsOneWidget);
    await tester.tap(find.byKey(const Key('model-line-any')));
    await tester.pumpAndSettle();
    expect(tester.widget<Text>(find.byKey(const Key('model-line-any-note'))).data, contains('모델을 비운 연결에만 쓴다'));
    await tester.tap(find.byKey(const Key('model-reset')));
    await tester.pumpAndSettle();
    expect(app.picked, [(null, null)]);
  });

  testWidgets('연결을 모르는 옛 지정보다 연결의 모델을 보인다', (tester) async {
    await _openSheet(tester,
        first: 'k1', row: const ThreadAgentModel(agentId: 'a1', model: 'sonnet', effort: null, stale: false));
    expect(tester.widget<TextField>(find.byKey(const Key('model-custom'))).controller!.text, 'glm-4.6');
  });

  test('pickable 이 없는 옛 서버의 연결은 읽지 않는다', () {
    expect(ThreadLineOption.fromJson({'id': 'p1', 'name': 'main', 'kind': 'pool', 'isDefault': true}), isNull);
    final line = ThreadLineOption.fromJson({
      'id': 'k1', 'name': 'team key', 'kind': 'key', 'tier': 2, 'pickable': false, 'needsModel': true, 'custom': true,
    })!;
    expect((line.tier, line.pickable, line.needsModel, line.custom), (2, false, true, true));
  });

  Future<(ApiClient, List<Object?>)> client(Map<String, Object?> row) async {
    final sent = <Object?>[];
    final c = ApiClient(
      baseUrl: 'https://example.com',
      httpClient: MockClient((req) async {
        sent.add(jsonDecode(req.body));
        return http.Response(jsonEncode({'row': row}), 200, headers: {'content-type': 'application/json'});
      }),
    );
    return (c, sent);
  }

  test('연결을 실어 보내고, 옛 서버가 연결을 버리면 저장된 것으로 읽지 않는다', () async {
    final (ok, sent) = await client({'agentId': 'a1', 'model': 'glm-4.6', 'credentialId': 'k1'});
    expect((await ok.setThreadAgentModel('c1', 'r1', 'a1', 'glm-4.6', null, credentialId: 'k1'))?.credentialId, 'k1');
    expect(sent.single, {'model': 'glm-4.6', 'effort': null, 'credentialId': 'k1'});

    final (old, _) = await client({'agentId': 'a1', 'model': 'glm-4.6'});
    await expectLater(old.setThreadAgentModel('c1', 'r1', 'a1', 'glm-4.6', null, credentialId: 'k1'), throwsA(isA<LineNotSaved>()));
  });

  test('연결을 고르지 않으면 지금처럼 credentialId 를 싣지 않는다', () async {
    final (c, sent) = await client({'agentId': 'a1', 'model': 'opus'});
    await c.setThreadAgentModel('c1', 'r1', 'a1', 'opus', null);
    expect(sent.single, {'model': 'opus', 'effort': null});
  });
}
