import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/use_grants.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/i18n/ko.dart' show withParticle;
import 'package:harkroom/screens/agents_screen.dart';
import 'package:harkroom/screens/use_grants_screen.dart';
import 'package:harkroom/screens/use_revoke_sheet.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 폰의 「사용 허용」 — 보기와 거두기, 그리고 에이전트 탭의 단추와 「누구의 일」. 이름은 모두 예시다.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

const _none = {'secrets': <Object>[], 'apis': <Object>[], 'memory': false, 'mcp': <Object>[]};
Map<String, Object?> _items({List<String> mcp = const [], List<Object> secrets = const [], bool memory = false}) =>
    {'secrets': secrets, 'apis': const <Object>[], 'memory': memory, 'mcp': mcp};
Map<String, Object?> _level(int stage, {Object items = _none, String? until}) => {'stage': stage, 'items': items, 'expiresAt': until};
Map<String, Object?> _known(List<Object> rows) => {'kind': 'known', 'rows': rows};
Map<String, Object?> _after(Object? before, Object? after, {Object why = const {'kind': 'none'}, Object place = const {'kind': 'all'}, Object? gains, String key = 'k'}) =>
    {'key': key, 'place': place, 'before': before, 'after': after, 'why': why, 'gains': ?gains};

const _research = {'kind': 'group', 'groupId': 'g1'};
final _soon = DateTime.now().add(const Duration(days: 9, hours: 12)).toUtc().toIso8601String();

Map<String, Object?> _grant(String id, Object subject, int stage,
        {Object items = _none, Object place = const {'kind': 'all'}, String? until, bool expired = false, Object? after, String revoke = 'allowed'}) =>
    {
      'id': id, 'rev': '1', 'subject': subject, 'place': place, 'stage': stage, 'items': items, 'expiresAt': until, 'expired': expired,
      'grantedBy': 'me-1', 'grantedAt': '2026-01-05T03:00:00.000Z', 'belowGroupId': null,
      'after': after ?? _known([_after(_level(stage, items: items, until: until), null)]), 'revoke': revoke,
    };

const _bob = {'kind': 'person', 'id': 'bob'};
const _carol = {'kind': 'person', 'id': 'carol'};
final _bobItems = _items(mcp: ['github'], secrets: [{'id': 's1', 'name': 'team-key'}], memory: true);
final _wider = _after(_level(3, until: _soon), _level(2, items: _items(mcp: ['notes'])),
    why: _research, place: const {'kind': 'channel', 'channelId': 'c1'}, gains: {'items': _items(mcp: ['notes']), 'expiry': true});

List<Map<String, Object?>> _grants({String carolRevoke = 'allowed'}) => [
      _grant('u1', _bob, 2, items: _bobItems),
      _grant('u2', _carol, 3, place: const {'kind': 'channel', 'channelId': 'c1'}, until: _soon, after: _known([_wider]), revoke: carolRevoke),
      _grant('u3', const {'kind': 'person', 'id': 'dave'}, 2,
          until: '2026-01-08T03:00:00.000Z', expired: true, after: _known([_after(null, _level(2, items: _items(mcp: ['notes'])), why: _research)])),
      _grant('u4', const {'kind': 'group', 'id': 'g1'}, 2, items: _items(mcp: ['github'])),
      _grant('u5', const {'kind': 'channel_members', 'id': null}, 1, place: const {'kind': 'hidden'}),
    ];

class _Server {
  String viewer = 'owner';
  int listStatus = 200;
  bool canOpen = true;
  List<Map<String, Object?>> grants = _grants();
  List<Map<String, Object?>> tools = [];
  List<Map<String, Object?>> sessions = [];

  /// 거두기의 답을 차례로. 다 쓰면 거둔다.
  final answers = <http.Response>[];
  final seen = <Object?>[];
  final deleted = <String>[];

  MockClient get client => MockClient((req) async {
        final path = req.url.path;
        if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'alice', 'displayName': '', 'isAdmin': viewer == 'admin'});
        if (path == '/channels') return _json({'channels': [{'id': 'c1', 'name': 'release', 'kind': 'standard'}]});
        if (path == '/accounts') {
          Map<String, Object?> acc(String id, String handle, [String kind = 'human']) => {'id': id, 'handle': handle, 'displayName': handle, 'kind': kind};
          return _json({
            'accounts': [
              acc('me-1', 'alice'), acc('own', 'olivia'), acc('bob', 'bob'), acc('carol', 'carol'), acc('dave', 'dave'),
              {...acc('ag', 'writer', 'agent'), 'ownerAccountId': viewer == 'owner' ? 'me-1' : 'own', if (canOpen) 'canOpenUseGrants': true},
              acc('ag2', 'a-very-long-agent-name-that-does-not-fit-on-one-line', 'agent'),
            ],
            'groups': [{'id': 'g1', 'handle': 'research'}],
          });
        }
        if (path == '/agent-sessions') return _json({'sessions': sessions});
        if (path == '/agent-wakes') return _json({'wakes': <Object>[]});
        if (path == '/accounts/agents/ag/use-grants') {
          return listStatus == 200 ? _json({'viewer': viewer, 'grants': grants}) : _json({'error': {'code': 'x', 'message': 'x'}}, listStatus);
        }
        final m = RegExp(r'^/accounts/agents/ag/use-grants/(.+)/revoke$').firstMatch(path);
        if (m != null) {
          seen.add((jsonDecode(req.body) as Map)['seen']);
          if (answers.isNotEmpty) return answers.removeAt(0);
          grants = [for (final g in grants) if (g['id'] != m.group(1)) g];
          return _json({'outcome': 'revoked', 'after': _known([]), 'stopping': {'count': 2, 'unreachable': <Object>[]}});
        }
        if (req.method == 'DELETE') {
          deleted.add(req.url.toString().replaceFirst('https://h.example.com', ''));
          tools = [];
          return http.Response('', 204);
        }
        if (path == '/accounts/ag/grants') return _json({'grants': tools});
        return _json(<String, Object?>{});
      });
}

void main() {
  final ko = stringsFor('ko');
  Finder byKey(String k) => find.byKey(Key(k));

  Future<void> settle(WidgetTester tester) async {
    for (var i = 0; i < 3; i++) {
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 15)));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
    }
  }

  Future<AppState> open(WidgetTester tester, _Server server, Widget home, {Brightness brightness = Brightness.light, double scale = 1, String lang = 'ko'}) async {
    tester.view.physicalSize = const Size(375 * 2, 812 * 2);
    tester.view.devicePixelRatio = 2;
    addTearDown(tester.view.reset);
    final app = await tester.runAsync(() async {
      final app = AppState(
        sessions: SessionStore.inMemory(
          seed: jsonEncode({
            'active': 'me-1',
            'communities': [
              {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'alice'},
            ],
          }),
        ),
        apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: server.client),
        connector: (_) async => throw StateError('소켓 없음'),
      );
      await app.boot();
      await app.loadAgents();
      return app;
    });
    await tester.pumpWidget(MaterialApp(
      theme: harkroomTheme(brightness),
      builder: (context, child) => MediaQuery(
        data: MediaQuery.of(context).copyWith(textScaler: TextScaler.linear(scale)),
        child: I18n(strings: stringsFor(lang), child: AppScope(state: app!, child: child!)),
      ),
      home: home,
    ));
    await settle(tester);
    return app!;
  }

  Future<void> tap(WidgetTester tester, String key) async {
    if (byKey(key).evaluate().isEmpty) await tester.scrollUntilVisible(byKey(key), 200, scrollable: find.byType(Scrollable).last);
    await tester.ensureVisible(byKey(key));
    await tester.pump();
    await tester.tap(byKey(key));
    await settle(tester);
  }

  /// 목록 → 한 줄 → [허용 거두기].
  Future<void> sheet(WidgetTester tester, String id) async {
    await tap(tester, 'use-row-$id');
    await tap(tester, 'use-revoke');
  }

  const screen = UseGrantsScreen(agentId: 'ag');

  group('에이전트 탭', () {
    final run = {'agentAccountId': 'ag', 'channelId': 'c1', 'threadRootId': 'r', 'harness': 'x', 'owned': true};

    testWidgets('서버가 칸을 준 에이전트에만 단추가 서고, 줄은 그대로 DM 이다', (tester) async {
      final server = _Server()..sessions = [run];
      final handle = tester.ensureSemantics();
      await open(tester, server, const AgentsScreen());
      expect(byKey('agent-use-ag'), findsOneWidget);
      expect(byKey('agent-use-ag2'), findsNothing);
      expect(find.bySemanticsLabel('writer 사용 허용'), findsOneWidget);
      expect(tester.getSize(byKey('agent-use-ag')).height, greaterThanOrEqualTo(44));
      // 점은 이름 바로 뒤.
      final dot = find.descendant(of: byKey('agent-ag'), matching: find.byIcon(Icons.circle));
      expect(tester.getCenter(dot).dx, lessThan(tester.getTopLeft(byKey('agent-use-ag')).dx));
      await tap(tester, 'agent-use-ag');
      expect(find.text('writer · 사용 허용'), findsOneWidget);
      handle.dispose();
    });

    testWidgets('칸이 없으면 단추도 없고 점은 오른쪽 끝 그대로다', (tester) async {
      await open(tester, _Server()..canOpen = false..sessions = [run], const AgentsScreen());
      expect(find.text('사용 허용'), findsNothing);
      final tile = tester.widget<ListTile>(byKey('agent-ag'));
      expect(tile.trailing, isA<Icon>());
      expect(byKey('requested-by'), findsNothing);
    });

    testWidgets('큰 글자에서는 단추가 이름 아래로 간다', (tester) async {
      await open(tester, _Server()..sessions = [run], const AgentsScreen(), scale: 2);
      expect(tester.takeException(), isNull);
      expect(tester.getTopLeft(byKey('agent-use-ag')).dy, greaterThan(tester.getCenter(find.text('writer').last).dy));
    });

    testWidgets('누구의 일 — 받은 대로만 그린다', (tester) async {
      await open(
        tester,
        _Server()
          ..sessions = [
            {...run, 'threadRootId': 'r1', 'requested': true, 'requestedBy': {'accountIds': ['me-1'], 'unknown': false}},
            {...run, 'threadRootId': 'r2', 'requestedBy': {'accountIds': ['bob'], 'unknown': false}},
            {...run, 'threadRootId': 'r3', 'requestedBy': {'accountIds': ['bob', 'carol'], 'unknown': true}},
            {...run, 'threadRootId': 'r4', 'requestedBy': {'accountIds': <String>[], 'unknown': true}},
          ],
        const AgentsScreen(),
        brightness: Brightness.dark,
      );
      expect(find.text(ko.requestedMine), findsOneWidget);
      expect(find.text(ko.requestedTag), findsNothing);
      expect(find.text('bob 가 시킨 일'), findsOneWidget);
      expect(find.text('bob 와 carol 가 시킨 일'), findsOneWidget);
      expect(find.text(ko.agentTurnsByUnknown), findsNWidgets(2));
    });
  });

  group('목록', () {
    testWidgets('한 줄에 한 대상 — 만료된 줄은 거두면 무엇이 되는지 적는다', (tester) async {
      await open(tester, _Server(), screen);
      expect(find.text(ko.useNoteMine), findsOneWidget);
      expect(find.text('항목 3개 · 모든 채널'), findsOneWidget);
      expect(find.text('#release에서만 · 10일 남음'), findsOneWidget);
      expect(find.text('만료됨 · 거두면 그룹의 2단계'), findsOneWidget);
      expect(find.text('볼 수 없는 채널에서만'), findsOneWidget);
      expect(find.textContaining('@research'), findsOneWidget);
      expect(find.text(ko.useDesktopOnly), findsOneWidget);
    });

    testWidgets('못 읽은 것을 「나만」으로 그리지 않는다', (tester) async {
      final server = _Server()..listStatus = 500;
      await open(tester, server, screen);
      expect(find.text(ko.useListFailed), findsOneWidget);
      expect(find.text(ko.useOnlyMe), findsNothing);
      server.listStatus = 200;
      await tap(tester, 'state-retry');
      expect(byKey('use-row-u1'), findsOneWidget);
    });

    testWidgets('길이 없으면 쓸 수 없다고 말하고, 허용이 없으면 나만이라고 말한다', (tester) async {
      await open(tester, _Server()..listStatus = 404, screen);
      expect(find.text(ko.useFailOff), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
      await open(tester, _Server()..grants = [], screen);
      expect(find.text(ko.useOnlyMe), findsOneWidget);
    });

    testWidgets('관리자가 거둘 수 없는 줄 — 단추가 없고 까닭이 보인다', (tester) async {
      await open(tester, _Server()..viewer = 'admin'..grants = _grants(carolRevoke: 'owner_only'), screen);
      expect(find.text(ko.useNoteOwner('olivia')), findsOneWidget);
      expect(find.text('🔒 ${ko.useOwnerOnlyHead}'), findsOneWidget);
      await tap(tester, 'use-row-u2');
      expect(byKey('use-revoke'), findsNothing);
      expect(find.text('+ MCP notes'), findsOneWidget);
      expect(find.text(ko.useOwnerOnlyHow('olivia', 'carol', 'writer')), findsOneWidget);
    });
  });

  group('거두기', () {
    testWidgets('본 앞날을 그대로 돌려보내고, 거두면 목록으로 돌아와 알린다', (tester) async {
      final server = _Server();
      await open(tester, server, screen);
      await tap(tester, 'use-row-u1');
      await tap(tester, 'use-revoke');
      expect(find.text('bob의 허용을 거둘까?'), findsOneWidget);
      await tap(tester, 'use-revoke-do');
      expect(server.seen.single, [{'key': 'k', 'after': null}]);
      expect(find.text(ko.useDoneStopping('bob', '2')), findsOneWidget);
      expect(byKey('use-row-u1'), findsNothing);
    });

    testWidgets('늘어나는 것이 있으면 단추가 그것을 말한다', (tester) async {
      final server = _Server();
      await open(tester, server, screen);
      await sheet(tester, 'u2');
      expect(find.text('2단계가 남고, 항목과 기한이 늘어난다'), findsOneWidget);
      expect(find.text('거두고 MCP 켜기'), findsOneWidget);
      expect(find.text(ko.useLowerDesktop), findsOneWidget);
      await tap(tester, 'use-revoke-keep');
      expect(server.seen, isEmpty);
      expect(byKey('use-detail'), findsOneWidget);
    });

    testWidgets('만료된 줄 — 다시 쓸 수 있게 된다고 먼저 말한다', (tester) async {
      await open(tester, _Server(), screen);
      await sheet(tester, 'u3');
      expect(find.text(ko.useRevokeRevives), findsOneWidget);
      expect(find.text('거두고 2단계 되살리기'), findsOneWidget);
      expect(find.text(ko.useStopsSoon), findsNothing);
    });

    testWidgets('그 사이 늘었으면 거두지 않고 다시 묻고, 새 내용은 잠깐 잠근 뒤에만 눌린다', (tester) async {
      final now = _known([_after(_level(2, items: _bobItems), _level(2, items: _items(mcp: ['notes'])), why: _research)]);
      final server = _Server()..answers.add(_json({'outcome': 'more_remains', 'after': now}));
      await open(tester, server, screen, brightness: Brightness.dark);
      await sheet(tester, 'u1');
      await tester.tap(byKey('use-revoke-do'));
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 15)));
      await tester.pump();
      expect(find.text(ko.useRevokeChangedHead), findsOneWidget);
      expect(tester.widget<FilledButton>(byKey('use-revoke-do')).onPressed, isNull);
      await tester.pump(UseRevokeSheet.lock);
      await settle(tester);
      expect(find.text('2단계가 남아도 거두기'), findsOneWidget);
      await tap(tester, 'use-revoke-do');
      expect((server.seen.last! as List).single, {'key': 'k', 'after': _level(2, items: _items(mcp: ['notes']))});
      expect(byKey('use-done'), findsOneWidget);
    });

    testWidgets('모르는 앞날 — 책임자는 모른 채 거둘 수 있고, 관리자는 다시 확인만 된다', (tester) async {
      List<Map<String, Object?>> unknown() => [_grant('u1', _bob, 2, after: {'kind': 'unknown'})];
      final server = _Server()..grants = unknown();
      await open(tester, server, screen);
      await sheet(tester, 'u1');
      expect(find.text(ko.useRevokeUnknownHead), findsOneWidget);
      await tap(tester, 'use-revoke-blind');
      expect(server.seen, [null]);

      await tester.pumpWidget(const SizedBox());
      final admin = _Server()..viewer = 'admin'..grants = unknown();
      await open(tester, admin, screen);
      await sheet(tester, 'u1');
      expect(byKey('use-revoke-blind'), findsNothing);
      admin.grants = _grants();
      await tap(tester, 'use-revoke-recheck');
      expect(byKey('use-revoke-do'), findsOneWidget);
    });

    testWidgets('누른 뒤 거절되면 까닭을 보이고 닫기만 남는다', (tester) async {
      final server = _Server()
        ..viewer = 'admin'
        ..answers.add(_json({'outcome': 'owner_only', 'after': _known([_after(_level(1), _level(2, items: _items(mcp: ['notes'])), why: _research)])}));
      await open(tester, server, screen);
      await sheet(tester, 'u1');
      await tap(tester, 'use-revoke-do');
      expect(find.text(ko.useRevokeRefusedTitle('bob')), findsOneWidget);
      expect(find.text('지금 거두면 2단계로 오르고 MCP notes 가 켜진다'), findsOneWidget);
      expect(byKey('use-revoke-do'), findsNothing);
      expect(find.text(ko.useClose), findsOneWidget);
    });

    testWidgets('안 됐을 때 — 「안 거뒀다」와 「모른다」를 가른다', (tester) async {
      final server = _Server()
        ..answers.addAll([_json({'error': {'code': 'busy', 'message': 'x'}}, 503), _json({'error': {'code': 'x', 'message': 'x'}}, 502)]);
      await open(tester, server, screen);
      await sheet(tester, 'u1');
      await tap(tester, 'use-revoke-do');
      expect(find.text(ko.useRevokeBusy('bob')), findsOneWidget);
      await tap(tester, 'use-again');
      await tap(tester, 'use-revoke-do');
      expect(find.text(ko.useRevokeUnsure), findsOneWidget);
      expect(byKey('use-again'), findsNothing);
      // 실은 거둬졌다 — 다시 확인하면 목록으로 돌아간다.
      server.grants = [];
      await tap(tester, 'use-check');
      expect(find.text(ko.useGone), findsOneWidget);
    });

    testWidgets('커뮤니티가 바뀌면 보내지 않는다', (tester) async {
      final server = _Server();
      final app = await open(tester, server, screen);
      await sheet(tester, 'u1');
      await tester.runAsync(app.signOut);
      await tester.pump();
      if (byKey('use-revoke-do').evaluate().isNotEmpty) {
        await tester.tap(byKey('use-revoke-do'), warnIfMissed: false);
        await settle(tester);
      }
      expect(server.seen, isEmpty);
    });

    testWidgets('폭 375·글자 2배·영어에서도 넘치지 않는다', (tester) async {
      await open(tester, _Server(), screen, scale: 2, lang: 'en');
      await sheet(tester, 'u2');
      expect(tester.takeException(), isNull);
    });
  });

  testWidgets('미리 허락한 명령 — 못 보는 채널의 줄은 기한과 거두기뿐이고 줄 id 로 거둔다', (tester) async {
    const ch = '11111111-1111-4111-8111-111111111111';
    final server = _Server()
      ..viewer = 'admin'
      ..tools = [
        {'capability': 'tool.allow', 'id': 't2', 'scope': '', 'hidden': true, 'grantedBy': '', 'grantedAt': '', 'expiresAt': _soon},
        {'capability': 'tool.allow', 'id': 't1', 'scope': 'tool:$ch:Bash(pnpm test:*)', 'grantedBy': 'own', 'grantedAt': '2026-01-08T03:00:00.000Z', 'expiresAt': _soon, 'principal': {'accountId': 'bob'}},
        {'capability': 'repo.merge', 'id': 'x', 'scope': 'repo:a/b', 'grantedBy': 'own', 'grantedAt': '2026-01-08T03:00:00.000Z', 'expiresAt': null},
      ];
    await open(tester, server, screen);
    await tap(tester, 'use-tools');
    expect(find.text('Bash(pnpm test:*)'), findsOneWidget);
    expect(find.text('bob 가 시킨 일에만'), findsOneWidget);
    expect(find.text(ko.toolAllowForHidden), findsOneWidget);
    await tap(tester, 'tool-allow-revoke-t2');
    await tap(tester, 'tool-allow-revoke-ok');
    expect(server.deleted, ['/accounts/ag/grants/by-id/t2']);
    expect(find.text(ko.toolAllowEmpty), findsOneWidget);
  });

  test('모르는 값을 넓혀 읽지 않는다', () {
    expect(UsePlace.fromJson({'kind': 'team'}).kind, 'hidden');
    expect(() => UseLevel.fromJson({'stage': 9}), throwsFormatException);
    expect(UseAfter.fromJson(_known([_after(null, {'stage': 9})])).unknown, isTrue);
    expect(UseGrant.fromJson(_grant('u', _bob, 1, revoke: 'later')).canRevoke, isFalse);
    expect(UseRevokeResult.fromJson({'outcome': 'other'}).outcome, UseOutcome.unsure);
  });

  test('조사 — 한글은 받침, 숫자는 읽는 소리, 나머지는 띄운다', () {
    expect(withParticle('민준', '이', '가'), '민준이');
    expect(withParticle('철수', '이', '가'), '철수가');
    expect(withParticle('linux-2', '을', '를'), 'linux-2를');
    expect(withParticle('bob', '이', '가'), 'bob 가');
  });
}
