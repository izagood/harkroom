import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/key_usage.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/key_usage_section.dart';
import 'package:harkroom/screens/me_screen.dart';
import 'package:harkroom/screens/usage_screen.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/session/usage_days_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/tokens.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

import 'key_usage_fixture.dart';
import 'provider_usage_fixture.dart';

http.Response _json(Object? body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});
http.Response _error(int status) => _json({'error': {'code': 'x', 'message': 'x'}}, status);

class KeyServer {
  KeyServer({this.usage = keyUsageBody, this.keys = const [], this.devices = const [], this.needsNotice = false});

  /// 기간 → 답 본문.
  Object? Function(int days) usage;
  List<Object?> keys;
  List<Object?> devices;
  bool needsNotice;
  int usageStatus = 200;
  int keysStatus = 200;
  String accountId = 'me-1';
  final asked = <int>[];
  int deviceReads = 0;

  /// 다음 사용량 답 하나를 붙잡는다.
  Completer<void>? hold;

  MockClient get client => MockClient((req) async {
        final path = req.url.path;
        if (path == '/accounts/me/key-usage') {
          final days = int.parse(req.url.queryParameters['days']!);
          asked.add(days);
          final out = usageStatus == 200 ? _json(usage(days)) : _error(usageStatus);
          final wait = hold;
          hold = null;
          if (wait != null) await wait.future;
          return out;
        }
        return switch (path) {
          '/exec/keys' => keysStatus == 200 ? _json({'keys': keys}) : _error(keysStatus),
          '/accounts/me/provider-usage' => () {
              deviceReads++;
              return _json({'devices': devices, 'needsNotice': needsNotice});
            }(),
          '/auth/login' => _json({'token': 'tok-new'}),
          '/auth/me' => _json({'id': accountId, 'handle': 'mina', 'displayName': 'Mina'}),
          '/channels' => _json({'channels': <Object?>[]}),
          '/accounts' => _json({
              'accounts': [
                {'id': 'ag-1', 'handle': 'writer', 'displayName': 'writer', 'kind': 'agent'},
                {'id': 'ag-2', 'handle': 'scout', 'displayName': 'scout', 'kind': 'agent'},
              ],
            }),
          '/reads' => _json({'reads': <Object?>[]}),
          '/ws-ticket' => _json({'ticket': 'tk'}),
          _ when path.startsWith('/inbox') => _json({'entries': <Object?>[]}),
          _ => _error(404),
        };
      });
}

/// [second] 는 다른 커뮤니티다. [sameServer] 면 주소가 같고 계정만 다르다 — 서버는 토큰으로 가른다.
Future<AppState> _open(KeyServer server, {KeyServer? second, bool sameServer = false, UsageDaysStore? days}) async {
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'mina'},
          if (second != null) {'accountId': 'me-2', 'baseUrl': 'https://${sameServer ? 'h' : 'k'}.example.com', 'token': 'tok2', 'handle': 'mina'},
        ],
      }),
    ),
    usageDaysStore: days,
    apiFactory: (b, t) =>
        ApiClient(baseUrl: b, token: t, httpClient: (t == 'tok2' ? second! : server).client),
    connector: (_) async => throw StateError('소켓 없음'),
  );
  await app.boot();
  await app.loadProviderUsage();
  return app;
}

Widget _host(AppState app, Widget child, {String locale = 'ko'}) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      builder: (_, nav) => I18n(strings: stringsFor(locale), child: AppScope(state: app, child: nav!)),
      home: child,
    );

Future<void> _settle(WidgetTester tester) async {
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 400));
}

Future<AppState> _show(WidgetTester tester, KeyServer server,
    {String locale = 'ko', double width = 375, UsageDaysStore? days}) async {
  tester.view.physicalSize = Size(width, 3000);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final app = (await tester.runAsync(() => _open(server, days: days)))!;
  await tester.pumpWidget(_host(app, UsageScreen(clock: () => usageNow), locale: locale));
  await _settle(tester);
  return app;
}

Finder _says(String text) => find.textContaining(text, findRichText: true);
final _section = find.byKey(const Key('key-usage'));
final _failed = find.byKey(const Key('key-usage-failed'));
Finder _card(String id) => find.byKey(Key('key-usage-$id'));
Finder _in(Finder of, String text) => find.descendant(of: of, matching: _says(text));

List<Object?> _subscriptions() => [
      device('linux', pools: [pool('p', [account('a', label: 'Lime', weekly: 5)])]),
    ];

KeyServer _one(Map<String, Object?> row, {Map<String, Object?> more = const {}}) =>
    KeyServer(usage: (d) => {...keyUsageBody(d, [row]), ...more}, keys: [execKey('k1')]);

void main() {
  group('읽기 규칙', () {
    test('줄인 수는 데스크톱과 같다', () {
      String ko(int n) => shortCount(n, korean: true);
      String en(int n) => shortCount(n, korean: false);
      expect([0, 840, 3900, 184200, 12345678, 12700000, 214000000, 99999999].map(ko),
          ['0', '840', '3.9천', '18.4만', '1,234.6만', '1,270만', '2.1억', '1억']);
      expect([840, 3900, 184200, 12345678, 214000000, 999949, 999950].map(en),
          ['840', '3.9K', '184.2K', '12.3M', '214M', '999.9K', '1M']);
      expect(groupedCount(1234567), '1,234,567');
    });

    test('꺼진 서버는 null, 모르는 모양은 던진다 — 0 으로 채우지 않는다', () {
      expect(KeyUsage.fromJson({'enabled': false}), isNull);
      for (final bad in <Object?>[
        null,
        <String, Object?>{},
        {'enabled': true},
        {...keyUsageBody(7), 'days': 5},
        {...keyUsageBody(7), 'keys': null},
        keyUsageBody(7, [usageKey('k1', [{...modelUse('m', 1, 1), 'input': null}])]),
        keyUsageBody(7, [usageKey('k1', [modelUse('m', -1, 1)])]),
      ]) {
        expect(() => KeyUsage.fromJson(bad), throwsFormatException, reason: '$bad');
      }
    });

    test('모델은 입력 + 출력이 많은 순서이고 이름을 모르는 것은 맨 끝이다', () {
      final u = KeyUsage.fromJson(keyUsageBody(7, [
        usageKey('k1', [modelUse(null, 900, 0), modelUse('small', 1, 1, cacheRead: 5000), modelUse('big', 50, 50)]),
      ]))!;
      expect(u.keys.single.models.map((m) => m.model), ['big', 'small', null]);
      expect(u.keys.single.total.cacheRead, 5000);
    });

    test('같은 이름의 키가 둘이면 이름표를 붙인다. 주소의 포트도 적는다', () {
      final keys = ExecKey.listFrom({
        'keys': [
          execKey('k1', name: 'API key · x · 1a2b3c4d'),
          execKey('k2', name: 'renamed'),
          execKey('k3', provider: 'custom', baseUrl: 'https://gateway.example.com:8443/v1'),
        ],
      });
      expect(keyTitles(keys, stringsFor('ko')),
          ['Anthropic API 키 · 1a2b3c4d', 'Anthropic API 키 · k2', 'gateway.example.com:8443의 API 키']);
    });
  });

  group('칸을 두는가', () {
    for (final (name, status, body) in [
      ('꺼진 서버(enabled: false)', 200, {'enabled': false}),
      ('옛 서버(404)', 404, null),
    ]) {
      testWidgets('$name 면 칸도 수도 없고 고장이라고 하지 않는다', (tester) async {
        final server = KeyServer(usage: (_) => body, keys: [execKey('k1')], devices: _subscriptions())
          ..usageStatus = status;
        await _show(tester, server);
        expect(_says('Lime'), findsOneWidget);
        expect(_section, findsNothing);
        expect(_failed, findsNothing);
        expect(_says('API 키 사용량'), findsNothing);
      });
    }

    testWidgets('읽기 실패(500)면 실패 띠와 키 이름만 서고 수는 비운다. 다시 시도하면 수가 선다', (tester) async {
      final server = KeyServer(
          usage: (d) => keyUsageBody(d, [usageKey('k1', [modelUse('m', 1840000, 642000)])]),
          keys: [execKey('k1')],
          devices: _subscriptions())
        ..usageStatus = 500;
      await _show(tester, server);
      expect(_failed, findsOneWidget);
      expect(_in(_card('k1'), 'Anthropic API 키'), findsOneWidget);
      expect(_in(_card('k1'), '입력'), findsNothing);
      expect(_in(_card('k1'), '0'), findsNothing);
      expect(find.byKey(const Key('key-usage-none')), findsNothing);
      server.usageStatus = 200;
      await tester.tap(find.byKey(const Key('key-usage-retry')));
      await _settle(tester);
      expect(_failed, findsNothing);
      expect(_in(_card('k1'), '184만'), findsOneWidget);
    });

    testWidgets('첫 읽기가 실패한 뒤 다시 시도하면, 답이 올 때까지 단추를 끄고 읽는 중이라고 한다', (tester) async {
      final server = _one(usageKey('k1', [modelUse('m', 1840000, 1)]))..usageStatus = 500;
      await _show(tester, server);
      final retry = find.byKey(const Key('key-usage-retry'));
      final loading = find.text('API 키 사용량을 읽는 중…');
      expect(loading, findsNothing);
      final hold = server.hold = Completer<void>();
      await tester.tap(retry);
      await _settle(tester);
      expect(loading, findsOneWidget);
      expect(tester.widget<TextButton>(retry).onPressed, isNull);
      hold.complete();
      await _settle(tester);
      expect(loading, findsNothing);
      expect(tester.widget<TextButton>(retry).onPressed, isNotNull, reason: '또 실패하면 다시 누를 수 있다');
      server.usageStatus = 200;
      await tester.tap(retry);
      await _settle(tester);
      expect(_failed, findsNothing);
      expect(_says('184만'), findsOneWidget);
    });

    testWidgets('키만 있어도 ↻ 가 있고, 누르면 키 사용량만 다시 읽는다', (tester) async {
      final server = _one(usageKey('k1', [modelUse('m', 1840000, 1)]));
      await _show(tester, server);
      final button = find.byKey(const Key('usage-refresh'));
      final (devices, keys) = (server.deviceReads, server.asked.length);
      server.usage = (d) => keyUsageBody(d, [usageKey('k1', [modelUse('m', 2500000, 1)])]);
      final hold = server.hold = Completer<void>();
      await tester.tap(button);
      await _settle(tester);
      expect(tester.widget<IconButton>(button).onPressed, isNull);
      expect(_says('184만'), findsOneWidget, reason: '읽는 동안 앞 수를 둔다');
      hold.complete();
      await _settle(tester);
      expect(tester.widget<IconButton>(button).onPressed, isNotNull);
      expect(_says('250만'), findsOneWidget);
      expect((server.deviceReads, server.asked.length), (devices, keys + 1));
    });

    testWidgets('구독도 키도 없으면 ↻ 가 없다', (tester) async {
      await _show(tester, KeyServer());
      expect(find.byKey(const Key('usage-refresh')), findsNothing);
    });

    testWidgets('앞서 받은 수가 있으면 실패해도 그 수를 두고 띠만 선다', (tester) async {
      final server = _one(usageKey('k1', [modelUse('m', 1840000, 1)]));
      final app = await _show(tester, server);
      server.usageStatus = 500;
      await tester.runAsync(app.loadKeyUsage);
      await tester.pump();
      expect(_failed, findsOneWidget);
      expect(_says('184만'), findsOneWidget);
    });

    testWidgets('모양이 다른 답도 실패다', (tester) async {
      await _show(tester, KeyServer(usage: (_) => {'enabled': true, 'days': 7}, keys: [execKey('k1')]));
      expect(_failed, findsOneWidget);
    });

    testWidgets('키 목록만 못 읽어도 실패로 보인다. 키를 둘 수 없는 사람(403)이면 칸이 없다', (tester) async {
      final server = _one(usageKey('k1', [modelUse('m', 1, 1)]))..keysStatus = 500;
      final app = await _show(tester, server);
      expect(_failed, findsOneWidget);
      server.keysStatus = 403;
      await tester.runAsync(app.loadKeyUsage);
      await tester.pump();
      expect(_section, findsNothing);
    });

    testWidgets('구독도 키도 없으면 「AI 연결이 없다」, 구독만 있으면 키 칸이 없다', (tester) async {
      final server = KeyServer();
      final app = await _show(tester, server);
      expect(find.text('AI 연결이 없다'), findsOneWidget);
      expect(_section, findsNothing);
      server.devices = _subscriptions();
      await tester.runAsync(app.loadProviderUsage);
      await tester.pump();
      expect(_says('Lime'), findsOneWidget);
      expect(_section, findsNothing);
    });

    testWidgets('키만 있으면 키 칸만 보이고 「나」 시트도 연결이 없다고 하지 않는다', (tester) async {
      final app = await _show(tester, _one(usageKey('k1', [modelUse('m', 1, 1)])));
      expect(_section, findsOneWidget);
      expect(_says('AI 연결이 없다'), findsNothing);
      await tester.pumpWidget(_host(app, const Scaffold(body: MeSheetBody())));
      await _settle(tester);
      expect(find.descendant(of: find.byKey(const Key('me-usage')), matching: find.text('API 키 사용량')), findsOneWidget);
    });

    testWidgets('살아 있는 키가 없어도 최근에 쓴 지운 키가 있으면 칸을 보인다', (tester) async {
      await _show(
          tester,
          KeyServer(
              usage: (d) => {
                    ...keyUsageBody(d, [if (d == 7) goneKey('g1', '12-27 17:30', [modelUse('m', 1, 1)])]),
                    'deletedKeyUsedRecently': true,
                  }));
      expect(_says('12/27까지 쓴 키'), findsOneWidget);
      await tester.tap(find.text('오늘'));
      await _settle(tester);
      expect(find.byKey(const Key('key-usage-empty')), findsOneWidget);
    });

    testWidgets('구독 안내 바로 아래에 이어지고, 수보다 먼저 구독과 따로 센다고 말한다', (tester) async {
      final server = _one(usageKey('k1', [modelUse('m', 1840000, 1)]))
        ..devices = [device('macbook', pools: [pool('work', [])])]
        ..needsNotice = true;
      await _show(tester, server);
      double y(Finder f) => tester.getTopLeft(f).dy;
      final button = y(find.byKey(const Key('usage-notice-confirm')));
      final separate = y(_says('구독과 따로 센다'));
      expect(button, lessThan(separate));
      expect(separate, lessThan(y(_says('184만'))));
      expect(_says('서버에는 토큰 기록이 그 뒤에도 남는다'), findsOneWidget);
    });
  });

  group('서버 값과 화면', () {
    for (final (name, days, since, line) in [
      ('첫 기록이 기간보다 늦으면 그 날을 말한다', 7, '2026-12-29', '이 기간의 첫 기록은 12/29 · 한국 시간'),
      ('countedSince 가 없으면 평소 문구', 7, null, '12/25부터 오늘까지 · 한국 시간'),
      ('기간의 첫날과 같으면 평소 문구', 7, '2026-12-25', '12/25부터 오늘까지 · 한국 시간'),
      ('기간보다 이르면 평소 문구', 30, '2026-11-20', '12/2부터 오늘까지 · 한국 시간'),
      ('오늘은 00:00부터', 1, '2026-11-20', '12/31 00:00부터 · 한국 시간'),
    ]) {
      testWidgets('기간 줄: $name', (tester) async {
        await _show(tester, _one(usageKey('k1', [modelUse('m', 1, 1)]), more: {'countedSince': since}),
            days: UsageDaysStore.inMemory(days));
        expect(tester.widget<Text>(find.byKey(const Key('key-usage-range'))).data, line);
      });
    }

    testWidgets('마지막 사용은 한국 시간이고, 비어 있으면 줄을 뺀다', (tester) async {
      final server = _one(usageKey('k1', [modelUse('m', 1, 1)]));
      final app = await _show(tester, server);
      expect(_says('마지막 사용 오늘 14:02'), findsOneWidget);
      server.usage = (d) => keyUsageBody(d, [usageKey('k1', [], last: null)]);
      await tester.runAsync(app.loadKeyUsage);
      await tester.pump();
      expect(find.byKey(const Key('key-usage-none')), findsOneWidget);
      expect(_says('마지막 사용'), findsNothing);
      expect(_says('쓴 적'), findsNothing);
    });

    testWidgets('이 기간에 안 쓴 키는 0을 늘어놓지 않고 기간 밖의 마지막 사용을 남긴다', (tester) async {
      await _show(tester, _one(usageKey('k1', [], last: '12-11 09:20')));
      expect(_in(_card('k1'), '이 기간에 쓴 기록이 없다'), findsOneWidget);
      expect(_in(_card('k1'), '마지막 사용 12/11 09:20'), findsOneWidget);
      expect(_in(_card('k1'), '입력'), findsNothing);
    });

    testWidgets('못 센 턴: 접으면 한 줄, 펼치면 까닭까지. 모두 못 셌으면 수 대신 적는다', (tester) async {
      final server = _one(usageKey('k1', [modelUse('m', 5, 5)], missed: 3));
      final app = await _show(tester, server);
      expect(_says('? 토큰 기록이 없는 턴 3번'), findsOneWidget);
      expect(_says('이 턴에서 쓴 토큰이 있어도'), findsNothing);
      await tester.tap(_says('Anthropic API 키'));
      await tester.pump();
      expect(_says('? 토큰 기록이 없는 턴 3번'), findsOneWidget);
      expect(_says('이 턴에서 쓴 토큰이 있어도'), findsOneWidget);
      server.usage = (d) => keyUsageBody(d, [usageKey('k1', [], missed: 12)]);
      await tester.runAsync(app.loadKeyUsage);
      await tester.pump();
      expect(_says('토큰 기록이 없는 턴만 12번 있다'), findsOneWidget);
      expect(_says('이 기간에 쓴 기록이 없다'), findsNothing);
    });

    testWidgets('지운 키: 못 센 턴이 null 이면 줄을 빼고, 최근 것부터, 같은 날에만 시각, 넷부터 접는다', (tester) async {
      await _show(
          tester,
          KeyServer(
            usage: (d) => keyUsageBody(d, [
              usageKey('k1', [modelUse('m', 1, 1)]),
              goneKey('g3', '12-26 10:05', [modelUse('mini', 9, 9), modelUse('fast', 1, 1)]),
              goneKey('g2', '12-27 09:12', [modelUse(null, 1, 1)]),
              goneKey('g1', '12-27 17:30', [modelUse('sonnet', 1, 1)]),
              goneKey('g4', '12-25 08:30', [modelUse('quill', 1, 1)]),
            ]),
            keys: [execKey('k1')],
          ));
      double y(String s) => tester.getTopLeft(_says(s)).dy;
      expect(y('Anthropic API 키'), lessThan(y('12/27 17:30까지 쓴 키')));
      expect(y('12/27 17:30까지 쓴 키'), lessThan(y('12/27 09:12까지 쓴 키')));
      expect(y('12/27 09:12까지 쓴 키'), lessThan(y('12/26까지 쓴 키')));
      expect(find.text('– 지운 키'), findsNWidgets(3));
      expect(find.text('mini 외 1개'), findsOneWidget);
      expect(find.text('모델 이름 모름'), findsOneWidget);
      expect(_says('토큰 기록이 없는'), findsNothing);
      expect(_says('12/25까지'), findsNothing);
      await tester.tap(find.text('지운 키 1개 더 보기'));
      await tester.pump();
      expect(_says('12/25까지 쓴 키'), findsOneWidget);
      await tester.tap(_says('12/26까지 쓴 키'));
      await tester.pump();
      expect(_says('키를 지우면 이름도 지워진다'), findsOneWidget);
      expect(find.text('mini 외 1개'), findsNothing);
    });

    testWidgets('펼치면 모델 8개까지와 쓰는 에이전트, 나머지는 눌러서 본다', (tester) async {
      await _show(
          tester,
          KeyServer(
            usage: (d) => keyUsageBody(d, [usageKey('k1', [for (var i = 0; i < 11; i++) modelUse('model-$i', 1000 - i, 0)])]),
            keys: [execKey('k1', agents: ['ag-1', 'ag-2'])],
          ));
      expect(_says('model-0'), findsNothing);
      await tester.tap(_says('Anthropic API 키'));
      await tester.pump();
      expect(_says('model-7'), findsOneWidget);
      expect(_says('model-8'), findsNothing);
      expect(_says('이 키에 연결된 에이전트: writer, scout'), findsOneWidget);
      await tester.tap(find.text('3개 더 보기'));
      await tester.pump();
      expect(_says('model-10'), findsOneWidget);
    });

    testWidgets('꾸민 모델 이름은 글자 그대로 보인다', (tester) async {
      const evil = '[눌러](https://x.example.com) <b>hi</b>';
      await _show(tester, _one(usageKey('k1', [modelUse(evil, 1, 1)])));
      await tester.tap(_says('Anthropic API 키'));
      await tester.pump();
      expect(_says(evil), findsOneWidget);
    });

    testWidgets('화면 낭독기에는 줄이지 않은 수를 읽어 준다', (tester) async {
      final handle = tester.ensureSemantics();
      await _show(tester, _one(usageKey('k1', [modelUse('m', 1840000, 1)])));
      expect(find.bySemanticsLabel(RegExp('입력 1,840,000 토큰')), findsWidgets);
      handle.dispose();
    });

    testWidgets('화면 낭독기는 제목 · 설명 · 기간 · 키 · 90일 안내를 보이는 순서로 따로 읽는다', (tester) async {
      final handle = tester.ensureSemantics();
      await _show(
          tester,
          KeyServer(
            usage: (d) => keyUsageBody(d, [usageKey('k1', [modelUse('m', 1840000, 1)], missed: 2)]),
            keys: [execKey('k1', agents: ['ag-1'])],
          ));
      void inOrder(List<String> starts) {
        final read = [
          for (final n in tester.semantics.simulatedAccessibilityTraversal())
            if (n.label.isNotEmpty) n.label,
        ];
        expect(read.sublist(read.length - starts.length), [for (final s in starts) startsWith(s)]);
        expect(read.where((l) => l.contains('90일이 지난')), hasLength(1));
      }

      const top = ['API 키 사용량', '구독과 따로 센다', '사용량을 볼 기간', '12/25부터', 'Anthropic API 키'];
      inOrder([...top, '90일이 지난']);
      await tester.tap(_says('Anthropic API 키'));
      await tester.pump();
      inOrder([...top, 'm  ', '토큰 기록이 없는 턴 2번', '이 키에 연결된 에이전트: writer', '90일이 지난']);
      handle.dispose();
    });

    for (final (width, scale, rows) in [(390.0, 1.0, 1), (375.0, 1.0, 2), (375.0, 1.1, 2), (360.0, 1.0, 2)]) {
      testWidgets('폭 $width·글자 $scale배에서 네 칸은 $rows줄이고, 양옆 여백은 구독 목록과 같다', (tester) async {
        tester.platformDispatcher.textScaleFactorTestValue = scale;
        addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
        await _show(tester, _one(usageKey('k1', [modelUse('m', 12345678, 1, cacheRead: 2, cacheWrite: 3)])), width: width);
        await tester.tap(_says('Anthropic API 키'));
        await tester.pump();
        for (final of in [_card('k1'), find.byKey(const Key('key-usage-model-m'))]) {
          final tops = {
            for (final label in ['입력', '출력', '캐시 읽기', '캐시 쓰기'])
              tester.getTopLeft(find.descendant(of: of, matching: find.text(label)).first).dy,
          };
          expect(tops.length, rows);
        }
        expect(tester.getRect(_card('k1')).left, HarkroomSize.gutter);
        expect(tester.getRect(_card('k1')).right, width - HarkroomSize.gutter);
      });
    }

    for (final (width, scale) in [(320.0, 1.0), (375.0, 2.0)]) {
      testWidgets('폭 $width·글자 $scale배 영어에서도 넘치지 않는다', (tester) async {
        tester.platformDispatcher.textScaleFactorTestValue = scale;
        addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
        await _show(
            tester,
            KeyServer(
              usage: (d) => {
                    ...keyUsageBody(d, [
                      usageKey('k1', [modelUse('acme-long-context-coder-preview-20261120-256k-instruct', 1234567890, 999999999, cacheRead: 12345678901)], missed: 3),
                      goneKey('g1', '12-27 17:30', [modelUse('m', 1, 1)]),
                    ]),
                    'countedSince': '2026-12-29',
                  },
              keys: [execKey('k1', provider: 'custom', baseUrl: 'https://a-rather-long-gateway-name.internal.example.com/v1')],
            ),
            locale: 'en',
            width: width);
        await tester.tap(_says('API key for'));
        await tester.pump();
        expect(tester.takeException(), isNull);
      });
    }
  });

  group('기간', () {
    testWidgets('처음은 7일. 바꾸면 앞 기간의 수를 바로 걷고, 다음에 그 기간으로 연다', (tester) async {
      final days = UsageDaysStore.inMemory();
      final server = KeyServer(
          usage: (d) => keyUsageBody(d, [usageKey('k1', [modelUse('m', d == 30 ? 30000 : 70000, 0)])]),
          keys: [execKey('k1')]);
      await _show(tester, server, days: days);
      expect(server.asked.toSet(), {7});
      expect(_says('7만'), findsOneWidget);
      final hold = server.hold = Completer<void>();
      await tester.tap(find.text('30일'));
      await _settle(tester);
      expect(_says('7만'), findsNothing);
      expect(_card('k1'), findsOneWidget, reason: '키 이름은 남는다');
      expect(find.text('API 키 사용량을 읽는 중…'), findsOneWidget);
      hold.complete();
      await _settle(tester);
      expect(_says('3만'), findsOneWidget);
      expect(await days.load(), 30);
    });

    test('기간을 잇달아 바꾸면 늦게 온 앞 기간의 답을 버린다', () async {
      final server = _one(usageKey('k1', [modelUse('m', 1, 1)]));
      final app = await _open(server);
      await app.loadKeyUsage();
      final hold = server.hold = Completer<void>();
      final late_ = app.setKeyUsagePeriod(30);
      await pumpEventQueue();
      await app.setKeyUsagePeriod(1);
      hold.complete();
      await late_;
      expect(app.keyUsage.usage!.days, 1);
    });
  });

  group('누구의 값인가', () {
    KeyServer named(String host) => KeyServer(
        usage: (d) => keyUsageBody(d, [usageKey('k-$host', [modelUse('model-$host', 1, 1)])]),
        keys: [execKey('k-$host', provider: 'custom', baseUrl: 'https://$host.example.com')]);

    test('다른 커뮤니티로 옮기면 앞 값을 걷고, 늦게 온 답을 버린다', () async {
      final first = named('first');
      final second = named('second');
      final app = await _open(first, second: second);
      await app.loadKeyUsage();
      expect(app.keyUsage.keys.single.id, 'k-first');
      final hold = first.hold = Completer<void>();
      final late_ = app.loadKeyUsage();
      await pumpEventQueue();
      final leaked = <String>[];
      app.addListener(() {
        if (app.baseUrl!.contains('k.example')) leaked.addAll(app.keyUsage.keys.map((k) => k.id));
      });
      await app.switchTo(app.communities.last.key);
      expect(app.keyUsage.keys, isEmpty);
      hold.complete();
      await late_;
      expect(app.keyUsage.keys, isEmpty, reason: '새 값을 읽기 전에 늦은 답이 와도 그리지 않는다');
      await app.loadKeyUsage();
      expect(app.keyUsage.keys.single.id, 'k-second');
      expect(leaked, isNot(contains('k-first')));
    });

    test('새 커뮤니티의 값이 선 뒤 앞 커뮤니티의 답이 와도 덮지 않는다', () async {
      final first = named('first');
      final app = await _open(first, second: named('second'));
      final hold = first.hold = Completer<void>();
      final late_ = app.loadKeyUsage();
      await pumpEventQueue();
      await app.switchTo(app.communities.last.key);
      await app.loadKeyUsage();
      hold.complete();
      await late_;
      expect(app.keyUsage.keys.single.id, 'k-second');
      expect(app.keyUsage.usage!.keys.single.credentialId, 'k-second');
    });

    test('같은 서버에 다른 사람으로 로그인하면 앞사람의 값과 늦은 답을 버린다', () async {
      final server = named('mine');
      final app = await _open(server);
      await app.loadKeyUsage();
      expect(app.keyUsage.visible, isTrue);
      final hold = server.hold = Completer<void>();
      final late_ = app.loadKeyUsage();
      await pumpEventQueue();
      server.accountId = 'me-2';
      final leaked = <String>[];
      app.addListener(() {
        if (app.me?.id == 'me-2') leaked.addAll(app.keyUsage.keys.map((k) => k.id));
      });
      await app.login('other', 'pw');
      expect(app.me!.id, 'me-2');
      hold.complete();
      await late_;
      expect(app.keyUsage.usage, isNull);
      expect(app.keyUsage.visible, isFalse);
      expect(leaked, isEmpty);
    });

    for (final lateFirst in [true, false]) {
      test('같은 서버의 계정 둘을 커뮤니티 전환으로 오가도 앞 계정의 값이 남지 않는다 (늦은 답이 새 값보다 ${lateFirst ? '먼저' : '나중'})', () async {
        final first = named('first');
        final second = named('second');
        final app = await _open(first, second: second, sameServer: true);
        final (mine, other) = (app.communities.first, app.communities.last);
        expect(mine.baseUrl, other.baseUrl);
        // 전환할 때마다 앞 계정의 읽기를 하나 띄워 두고, 화면이 그릴 때마다 남의 키가 있는지 본다.
        final leaked = <String>[];
        app.addListener(() {
          final own = app.me?.id == 'me-2' ? 'k-second' : 'k-first';
          leaked.addAll([
            ...app.keyUsage.keys.map((k) => k.id),
            ...?app.keyUsage.usage?.keys.map((k) => k.credentialId),
          ].where((id) => id != own));
        });
        second.accountId = 'me-2';
        await app.loadKeyUsage();
        for (final (from, to, id) in [(first, other, 'k-second'), (second, mine, 'k-first')]) {
          final hold = from.hold = Completer<void>();
          final late_ = app.loadKeyUsage();
          await pumpEventQueue();
          await app.switchTo(to.key);
          expect(app.keyUsage.keys, isEmpty);
          expect(app.keyUsage.usage, isNull);
          expect(app.keyUsageReading, isFalse);
          if (lateFirst) {
            hold.complete();
            await late_;
            expect(app.keyUsage.keys, isEmpty);
          }
          await app.loadKeyUsage();
          if (!lateFirst) {
            hold.complete();
            await late_;
          }
          expect(app.keyUsage.keys.single.id, id);
          expect(app.keyUsage.usage!.keys.single.credentialId, id);
        }
        expect(leaked, isEmpty);
      });
    }

    test('값의 주인이 지금 사람과 다르면 내주지 않는다', () async {
      final app = await _open(named('mine'));
      await app.loadKeyUsage();
      expect(app.keyUsage.usage, isNotNull);
      app.baseUrl = 'https://k.example.com';
      expect(app.keyUsage.usage, isNull);
      expect(app.keyUsage.keys, isEmpty);
    });

    testWidgets('키 주소와 모델 이름을 로그에 남기지 않는다', (tester) async {
      final lines = <String>[];
      final before = debugPrint;
      debugPrint = (m, {wrapWidth}) => lines.add('$m');
      try {
        final server = named('secret-host');
        final app = await _show(tester, server);
        server.usageStatus = 500;
        await tester.runAsync(app.loadKeyUsage);
      } finally {
        debugPrint = before;
      }
      expect(lines.join(), isNot(contains('secret-host')));
    });
  });
}
