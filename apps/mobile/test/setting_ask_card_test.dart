import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/setting_ask.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/setting_ask_card.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

// 설정 변경 승인 카드 — 정하는 사람만 내용을 받는다 · 내용이 보인 뒤에만 승인이 풀린다 · 보인 내용의 해시를 보낸다 · 끝난 카드의 결과.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

final calls = <String>[];
late http.Response Function() detail;
late http.Response Function() approve;

Map<String, Object?> row(Map<String, Object?> pr) => {
      'id': 'm1', 'seq': 1, 'channelId': 'c1', 'threadRootId': null, 'authorId': 'ag1', 'body': '', 'kind': 'user',
      'createdAt': '2026-12-26T05:41:00Z',
      'meta': {
        'permissionRequest': {'agentId': 'ag1', 'ownerAccountId': 'me-1', 'kind': 'setting', ...pr},
      },
    };

Future<AppState> _open() async {
  calls.clear();
  final client = MockClient((req) async {
    final path = req.url.path;
    if (path.startsWith('/setting-approvals') || req.method == 'POST') calls.add('${req.method} $path ${req.body}');
    if (path == '/setting-approvals/m1') return detail();
    if (path == '/setting-approvals/m1/approve') return approve();
    if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false});
    if (path == '/channels') return _json({'channels': <Object?>[]});
    if (path == '/accounts') {
      return _json({
        'accounts': [
          {'id': 'me-1', 'handle': 'jo', 'displayName': 'jo', 'isAgent': false, 'isDisabled': false},
          {'id': 'own-2', 'handle': 'kim', 'displayName': 'kim', 'isAgent': false, 'isDisabled': false},
          {'id': 'mh', 'handle': 'mh', 'displayName': '지훈', 'isAgent': false, 'isDisabled': false},
          {'id': 'ag1', 'handle': 'builder', 'displayName': 'builder', 'isAgent': true, 'isDisabled': false},
        ],
      });
    }
    if (path == '/reads') return _json({'reads': <Object?>[]});
    if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
    return _json({'error': {'code': 'not_found', 'message': path}}, 404);
  });
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
        ],
      }),
    ),
    apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: client),
    connector: (_) async => throw StateError('소켓 없음'),
  );
  await app.boot();
  return app;
}

Future<AppState> show(WidgetTester tester, Map<String, Object?> pr, {String lang = 'ko'}) async {
  final app = await tester.runAsync(_open);
  final m = MessageRow.fromJson(row(pr));
  await tester.pumpWidget(MaterialApp(
    theme: harkroomTheme(Brightness.light),
    builder: (context, nav) => I18n(strings: stringsFor(lang), child: AppScope(state: app!, child: nav!)),
    home: Scaffold(body: SingleChildScrollView(child: SettingAskCard(message: m, ask: SettingAsk.read(m.meta)!))),
  ));
  await tester.pump();
  return app!;
}

const _edit = {
  'requestId': 'r', 'digest': 'd1', 'why': ['self_change'], 'losses': null, 'pausedSecretGrants': 0,
  'changes': [
    {
      'action': 'agent.updated', 'agentId': 'ag1', 'name': 'builder',
      'fields': {
        'instructions': {'before': 'one\ntwo\nthree', 'after': 'one\n2\nthree'},
        'model': {'beforeWithheld': true, 'after': 'm2'},
      },
    },
  ],
};
const _delete = {
  'requestId': 'r', 'digest': 'd2', 'why': ['delete'], 'pausedSecretGrants': 0,
  'changes': [
    {'action': 'agent.deleted', 'agentId': 'x', 'name': 'old-bot', 'fields': <String, Object?>{}},
  ],
  'losses': {
    'memories': 3, 'tokens': null, 'secretGrants': 0, 'reservations': 1,
    'automations': {'names': ['weekly'], 'others': 2},
  },
};

bool allowed(WidgetTester tester) =>
    tester.widget<FilledButton>(find.byKey(const Key('setting-ask-approve-m1'))).onPressed != null;

void main() {
  setUp(() {
    detail = () => _json(_edit);
    approve = () => _json(row({'status': 'granted', 'decidedBy': 'me-1'}));
  });

  testWidgets('정하는 사람이 아니면 내용을 묻지 않고 버튼도 없다', (tester) async {
    await show(tester, {'ownerAccountId': 'own-2'});
    expect(calls, isEmpty);
    expect(find.byKey(const Key('setting-ask-approve-m1')), findsNothing);
    expect(find.byKey(const Key('setting-ask-deny-m1')), findsNothing);
    expect(find.byKey(const Key('setting-ask-waiting-m1')), findsOneWidget);
  });

  testWidgets('자동화를 만드는 카드는 내 이름으로 나간다고 알리고, 지우는 카드는 자동화라고 말한다', (tester) async {
    detail = () => _json({
          ..._edit,
          'changes': [
            {
              'action': 'automation.created', 'agentId': null, 'automationId': null, 'name': 'morning',
              'fields': {
                'body': {'before': null, 'after': '@builder look'},
                'enabled': {'before': null, 'after': true},
                'trigger': {'before': null, 'after': {'kind': 'schedule', 'freq': 'daily', 'time': '09:00', 'tz': 'UTC'}},
              },
            },
          ],
        });
    await show(tester, {});
    expect(find.text('morning · 자동화를 새로 만든다'), findsOneWidget);
    expect(find.text('+ @builder look'), findsOneWidget);
    expect(find.textContaining('schedule · daily · 09:00 · UTC', findRichText: true), findsOneWidget);
    expect(find.byKey(const Key('setting-ask-speaks-m1')), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    detail = () => _json({
          ..._delete, 'losses': null,
          'changes': [
            {'action': 'automation.deleted', 'agentId': null, 'automationId': 'a1', 'name': 'nightly', 'fields': <String, Object?>{}},
          ],
        });
    await show(tester, {});
    expect(find.textContaining('「nightly」 자동화를 지우려 한다'), findsOneWidget);
    expect(find.byKey(const Key('setting-ask-speaks-m1')), findsNothing);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('바뀐 줄이 보이고 0.5초 뒤에 풀리고 보인 내용의 해시를 보낸다', (tester) async {
    await show(tester, {});
    expect(find.text('… 1줄은 그대로다\n− two\n+ 2\n… 1줄은 그대로다'), findsOneWidget);
    expect(find.text('3줄 가운데 1줄 추가, 1줄 삭제'), findsOneWidget);
    expect(find.textContaining('가린 값', findRichText: true), findsOneWidget);
    expect(allowed(tester), isFalse);
    await tester.pump(const Duration(milliseconds: 600));
    expect(allowed(tester), isTrue);
    await tester.ensureVisible(find.byKey(const Key('setting-ask-approve-m1')));
    await tester.tap(find.byKey(const Key('setting-ask-approve-m1')));
    await tester.pumpAndSettle();
    expect(calls.last, 'POST /setting-approvals/m1/approve {"digest":"d1"}');
  });

  testWidgets('쓰는 차례는 지금과 바꾼 뒤를 줄마다 회사·개인과 함께 적는다', (tester) async {
    detail = () => _json({
          ..._edit,
          'why': ['pool_crosses'],
          'changes': [
            {
              'action': 'agent.updated', 'agentId': 'ag1', 'name': 'builder',
              'fields': {
                'pool': {
                  'before': [{'id': 'a', 'name': 'pool a1', 'kind': 'pool', 'pool': 'main', 'side': 'company', 'order': 1}],
                  'after': [
                    {'id': 'b', 'name': 'pool b2', 'kind': 'pool', 'pool': 'home', 'side': 'personal', 'order': 1},
                    {'id': 'c', 'name': 'local', 'kind': 'local', 'anyDevice': true, 'order': 2},
                    {'id': 'd', 'name': 'claude-code login 11e413', 'kind': 'local', 'side': 'company', 'order': 3},
                    {'id': 'e', 'name': 'theirs', 'kind': 'pool', 'order': 4},
                  ],
                },
              },
            },
          ],
        });
    await show(tester, {});
    expect(find.text('쓰는 차례'), findsOneWidget);
    expect(find.text('1. main (pool a1) · 회사'), findsOneWidget);
    expect(
      find.text('1. home (pool b2) · 개인\n2. 돌릴 기기에 로그인한 계정 · 회사/개인 표시 없음\n'
          '3. 기기 로그인 (claude-code login 11e413) · 회사\n4. theirs · 회사/개인 모름'),
      findsOneWidget,
    );
    await tester.pump(const Duration(milliseconds: 600));
  });

  testWidgets('한 묶음에 줄이 둘이면 지금과 바꾼 뒤를 모두 단계로 적는다', (tester) async {
    Map<String, Object?> line(String name, int order) => {'id': name, 'name': name, 'kind': 'pool', 'side': 'company', 'order': order};
    detail = () => _json({
          ..._edit,
          'why': ['pool_crosses'],
          'changes': [
            {
              'action': 'agent.updated', 'agentId': 'ag1', 'name': 'builder',
              'fields': {
                'pool': {'before': [line('A', 1), line('B', 2)], 'after': [line('A', 1), line('B', 1)]},
              },
            },
          ],
        });
    await show(tester, {});
    expect(find.text('1단계 · A · 회사\n2단계 · B · 회사'), findsOneWidget);
    expect(find.text('1단계 · A · 회사\n1단계 · B · 회사'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 600));
  });

  testWidgets('지우기는 함께 사라지는 것을 적고, 세지 못한 것은 모름이라고 한다', (tester) async {
    detail = () => _json(_delete);
    await show(tester, {});
    expect(find.text('기억 · 3개'), findsOneWidget);
    expect(find.text('토큰 · 모름(세지 못했다)'), findsOneWidget);
    expect(find.text('이 에이전트를 부르는 자동화 · weekly, 다른 사람의 것 2개'), findsOneWidget);
    expect(find.text('승인하고 지우기'), findsOneWidget);
    expect(find.text('builder가 「old-bot」 에이전트를 지우려 한다'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 600));
    await tester.pumpWidget(const SizedBox());
    await show(tester, {'status': 'granted', 'decidedBy': 'me-1'});
    expect(find.textContaining('✓ 승인하고 지웠다'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 600));
  });

  testWidgets('저장하지 못하면 까닭을 적고 다시 누를 수 있다', (tester) async {
    approve = () => _json({'error': {'code': 'internal', 'message': 'x'}}, 503);
    await show(tester, {});
    await tester.pump(const Duration(milliseconds: 600));
    await tester.ensureVisible(find.byKey(const Key('setting-ask-approve-m1')));
    await tester.tap(find.byKey(const Key('setting-ask-approve-m1')));
    await tester.pumpAndSettle();
    expect(find.textContaining('저장됐는지 확인하지 못했다'), findsOneWidget);
    expect(allowed(tester), isTrue);
    // 서버가 거절한 것은 저장되지 않은 것이다.
    approve = () => _json({'error': {'code': 'setting_change_off', 'message': 'x'}}, 409);
    await tester.tap(find.byKey(const Key('setting-ask-approve-m1')));
    await tester.pumpAndSettle();
    expect(find.textContaining('저장하지 못했다'), findsOneWidget);
  });

  testWidgets('끝난 카드의 결과', (tester) async {
    for (final (pr, want) in [
      ({'status': 'granted', 'decidedBy': 'me-1'}, '✓ 승인하고 바꿨다'),
      ({'status': 'denied', 'decidedBy': 'me-1'}, '✗ 거절함'),
      ({'status': 'obsolete', 'obsoleteReason': 'revoked'}, '▲ 닫힘 · 설정 변경을 맡긴 것을 거뒀다'),
      ({'status': 'expired'}, '▲ 만료됨'),
    ]) {
      await tester.pumpWidget(const SizedBox());
      await show(tester, pr);
      expect(find.textContaining(want), findsOneWidget);
      expect(find.byKey(const Key('setting-ask-approve-m1')), findsNothing);
      await tester.pump(const Duration(milliseconds: 600));
    }
  });

  testWidgets('영어에서도 좁은 폭에 넘치지 않는다', (tester) async {
    tester.view.physicalSize = const Size(320, 700);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    detail = () => _json(_delete);
    await show(tester, {}, lang: 'en');
    expect(find.text('Approve and delete'), findsOneWidget);
    expect(tester.takeException(), isNull);
    await tester.pump(const Duration(milliseconds: 600));
  });

  testWidgets('끝난 카드에는 정하기 전의 안내가 남지 않는다', (tester) async {
    detail = () => _json({..._edit, 'pausedSecretGrants': 2});
    await show(tester, {});
    expect(find.textContaining('비밀 허락 2건이 멈추고'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 600));
    await tester.pumpWidget(const SizedBox());
    await show(tester, {'status': 'obsolete', 'obsoleteReason': 'changed'});
    expect(find.textContaining('비밀 허락'), findsNothing);
    await tester.pump(const Duration(milliseconds: 600));
  });

  test('떨어진 두 곳을 바꾸면 그 사이의 안 바뀐 줄은 수로 접는다', () {
    final a = [for (var i = 1; i <= 40; i++) 'line $i'];
    final b = [...a]..[2] = 'third'..[36] = 'late';
    final d = changedLines(a.join('\n'), b.join('\n'), (n) => '$n');
    expect(d.lines, ['… 2', '− line 3', '+ third', '… 33', '− line 37', '+ late', '… 3']);
    expect((d.total, d.added, d.removed), (40, 2, 2));
  });
}
