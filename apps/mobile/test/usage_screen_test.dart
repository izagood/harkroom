import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/provider_usage.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/me_screen.dart';
import 'package:harkroom/screens/usage_screen.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/states.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

import 'provider_usage_fixture.dart';

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

http.Response _pressed(Map<String, String> states, {int? started}) => _json({
      'started': started ?? states.values.where((s) => s == 'reading').length,
      'devices': [for (final e in states.entries) {'operatorId': e.key, 'state': e.value}],
    });

class UsageServer {
  UsageServer(this.devices, {this.needsNotice, this.status = 200});

  List<Object?> devices;

  /// null 이면 칸을 아예 싣지 않는다(안내가 없는 서버).
  bool? needsNotice;
  int status;

  /// 서버 시각. 비면 칸을 싣지 않는다.
  DateTime? now;
  int confirmStatus = 200;
  bool offline = false;

  /// 확인을 적은 뒤 답만 끊긴다.
  bool dropConfirmReply = false;
  Completer<void>? holdConfirm;
  String accountId = 'me-1';
  Completer<void>? holdRead;
  int reads = 0;

  /// 새로고침을 받은 본문들과, 받은 뒤 서버가 할 일. 기본은 모든 기기가 읽기 시작한 답이다.
  final presses = <Object?>[];
  http.Response Function()? onPress;
  Completer<void>? holdPress;
  final confirms = <Object?>[];

  MockClient get client => MockClient((req) async {
        final path = req.url.path;
        if (path == '/accounts/me/provider-usage') {
          reads++;
          final hold = holdRead;
          // 답은 요청을 받은 때의 것이다 — 붙잡힌 사이 바뀐 값을 싣지 않는다.
          final body = {'devices': devices, 'needsNotice': ?needsNotice, 'now': ?now?.toUtc().toIso8601String()};
          if (hold != null) await hold.future;
          if (offline) throw http.ClientException('down');
          return status == 200 ? _json(body) : _json({'error': {'code': 'x', 'message': 'x'}}, status);
        }
        if (path == '/accounts/me/provider-usage/refresh' && req.method == 'POST') {
          presses.add(req.body.isEmpty ? null : jsonDecode(req.body));
          if (offline) throw http.ClientException('down');
          final out = onPress?.call() ?? _pressed({for (final d in devices.cast<Map<String, Object?>>()) '${d['operatorId']}': 'reading'});
          if (holdPress case final hold?) await hold.future;
          return out;
        }
        if (path == '/accounts/me/provider-usage/notice' && req.method == 'PUT') {
          confirms.add(jsonDecode(req.body));
          if (confirmStatus != 200) return _json({'error': {'code': 'x', 'message': 'x'}}, confirmStatus);
          needsNotice = false;
          if (holdConfirm case final hold?) await hold.future;
          if (dropConfirmReply) throw http.ClientException('dropped');
          return _json({'needsNotice': false});
        }
        return switch (path) {
          '/auth/login' => _json({'token': 'tok-new'}),
          '/auth/me' => _json({'id': accountId, 'handle': 'mina', 'displayName': 'Mina'}),
          '/channels' => _json({'channels': <Object?>[]}),
          '/accounts' => _json({'accounts': <Object?>[]}),
          '/reads' => _json({'reads': <Object?>[]}),
          '/ws-ticket' => _json({'ticket': 'tk'}),
          _ when path.startsWith('/inbox') => _json({'entries': <Object?>[]}),
          _ => _json({'error': {'code': 'not_found', 'message': path}}, 404),
        };
      });
}

Future<AppState> _open(UsageServer server, {UsageServer? second}) async {
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'mina'},
          if (second != null) {'accountId': 'me-2', 'baseUrl': 'https://k.example.com', 'token': 'tok2', 'handle': 'mina'},
        ],
      }),
    ),
    apiFactory: (b, t) =>
        ApiClient(baseUrl: b, token: t, httpClient: (b.contains('k.example') ? second! : server).client),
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

Future<AppState> _show(WidgetTester tester, UsageServer server, {UsageServer? second, String locale = 'ko', double width = 375}) async {
  tester.view.physicalSize = Size(width, 1600);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final app = (await tester.runAsync(() => _open(server, second: second)))!;
  await tester.pumpWidget(_host(app, UsageScreen(clock: () => usageNow), locale: locale));
  await _settle(tester);
  return app;
}

Finder _says(String text) => find.textContaining(text, findRichText: true);

void main() {
  testWidgets('접힌 줄은 가장 찬 한도 하나, 펼치면 한도마다 초기화 시각과 기기별 읽은 때', (tester) async {
    await _show(tester, UsageServer([
      device('linux', pools: [
        pool('main', [account('a', label: 'Main-B', group: 1, session: 64, weekly: 93, model: 40)]),
      ]),
    ]));
    expect(_says('93%'), findsOneWidget);
    expect(_says('64%'), findsNothing);
    // 상태는 줄 오른쪽 끝에 붙는다(가장자리 여백 16).
    expect(tester.getTopRight(_says('곧 참')).dx, closeTo(375 - 16, 1));
    await tester.tap(_says('Main-B'));
    await tester.pump();
    expect(_says('64%'), findsOneWidget);
    expect(_says('Fable 주간'), findsOneWidget);
    expect(_says('16:30에 초기화'), findsOneWidget);
    expect(_says('읽음: linux 13:57'), findsOneWidget);
  });

  testWidgets('초기화 시각을 모르면 %만 보이고 시각은 없다. 지났으면 「초기화됨」', (tester) async {
    await _show(tester, UsageServer([
      device('linux', pools: [
        pool('p', [
          account('a', label: 'NoTime', group: 1, weekly: 40, weeklyResetIn: null),
          account('b', label: 'Passed', group: 2, weekly: 77, weeklyResetIn: -5),
        ]),
      ]),
    ]));
    expect(_says('40%'), findsOneWidget);
    expect(_says('초기화됨'), findsOneWidget);
    expect(_says('77%'), findsNothing);
    await tester.tap(_says('NoTime'));
    await tester.pump();
    expect(_says('40%'), findsOneWidget);
    expect(_says('에 초기화'), findsNothing);
    expect(_says('초기화 시각 모름'), findsOneWidget);
  });

  testWidgets('접힌 줄에는 「초기화 시각 모름」을 적지 않는다', (tester) async {
    await _show(tester, UsageServer([
      device('linux', pools: [pool('p', [account('a', label: 'NoTime', weekly: 40, weeklyResetIn: null)])]),
    ]));
    expect(_says('40%'), findsOneWidget);
    expect(_says('초기화 시각 모름'), findsNothing);
  });

  testWidgets('다른 연결과 같은 구독을 펼치면 「읽음」에 값을 읽은 그 연결의 기기가 최근 순으로 나온다', (tester) async {
    await _show(tester, UsageServer([
      device('macbook', pools: [pool('work', [account('a', label: 'Lime', group: 1, weekly: 72)])]),
      device('home-mac', pools: [pool('home', [account('b', label: 'Lime', group: 1, weekly: 10, readAgo: 890)])]),
    ]));
    await tester.tap(find.byKey(const Key('usage-row-cred-home/g1')));
    await tester.pump();
    expect(_says('읽음: macbook 13:57 · home-mac 어제 23:10'), findsOneWidget);
  });

  testWidgets('이 연결의 기기가 읽은 적이 없어도 「읽음: 」만 남지 않는다', (tester) async {
    await _show(tester, UsageServer([
      device('macbook', pools: [pool('work', [account('a', label: 'Lime', group: 1, weekly: 72)])]),
      device('home-mac', pools: [pool('home', [account('b', label: 'Lime', group: 1)])]),
    ]));
    await tester.tap(find.byKey(const Key('usage-row-cred-home/g1')));
    await tester.pump();
    expect(find.text('읽음: macbook 13:57'), findsOneWidget);
    expect(find.text('읽음: '), findsNothing);
  });

  testWidgets('계정이 모두 「모름」인 연결에는 「여유 0/n」을 적지 않는다', (tester) async {
    await _show(tester, UsageServer([
      device('linux', pools: [
        pool('blank', [account('a', label: 'A', group: 1), account('b', label: 'B', group: 2, failure: 'timeout')]),
        pool('mixed', [account('c', label: 'C', group: 3), account('d', label: 'D', group: 4, failure: 'signed_out')]),
      ]),
    ]));
    expect(_says('여유 0/2'), findsOneWidget, reason: '로그인 풀림은 아는 상태다 — 섞여 있으면 수를 적는다');
    expect(find.descendant(of: find.byKey(const Key('usage-pool-cred-blank')), matching: _says('여유')), findsNothing);
  });

  testWidgets('맨 위 여백은 「읽음」이 있을 때만 있다', (tester) async {
    double gap(Finder f) => tester.getTopLeft(f).dy - tester.getTopLeft(find.byKey(const Key('usage-list'))).dy;
    final server = UsageServer([device('linux', pools: [pool('p', [account('a', label: 'A')])])]);
    final app = await _show(tester, server);
    expect(gap(find.byKey(const Key('usage-pool-cred-p'))), 0);
    server.devices = [device('linux', pools: [pool('p', [account('a', label: 'A', weekly: 5)])])];
    await tester.runAsync(app.loadProviderUsage);
    await tester.pump();
    expect(gap(find.byKey(const Key('usage-read-at'))), 8);
  });

  testWidgets('이름이 빈 계정도 줄로 보이고, 둘이면 순번이 붙는다', (tester) async {
    await _show(tester, UsageServer([
      device('linux', pools: [
        pool('p', [account('slot-a', group: 1, weekly: 10), account('slot-b', group: 2, weekly: 20)]),
      ]),
    ]));
    expect(_says('이름 없는 계정 1'), findsOneWidget);
    expect(_says('이름 없는 계정 2'), findsOneWidget);
    expect(_says('slot-'), findsNothing, reason: '기기 안의 자리 이름은 내보이지 않는다');
  });

  testWidgets('같은 팀의 다른 계정은 「이름 1·2」', (tester) async {
    await _show(tester, UsageServer([
      device('linux', pools: [
        pool('p', [
          account('a', label: 'Org-Lime', group: 1, weekly: 10),
          account('b', label: 'Org-Lime', group: 2, weekly: 20),
        ]),
      ]),
    ]));
    expect(_says('Org-Lime 1'), findsOneWidget);
    expect(_says('Org-Lime 2'), findsOneWidget);
  });

  testWidgets('끈 기기·끊긴 기기·옛 판·로그인 풀림은 막대 대신 까닭을 적는다', (tester) async {
    await _show(tester, UsageServer([
      device('raspberry', upload: false, pools: [pool('nas', [], count: 1)]),
      device('attic', online: false, pools: [pool('spare', [], count: 2)]),
      device('oldbox', canReport: false, pools: [pool('legacy', [])]),
      device('linux', pools: [pool('p', [account('a', label: 'Spare', weekly: 5, failure: 'signed_out')])]),
    ]));
    expect(_says('올리기 꺼짐'), findsOneWidget);
    expect(_says('데스크톱 앱의 설정 › 실행 기기에서 켠다'), findsOneWidget);
    expect(_says('attic: 연결되면 올린다'), findsOneWidget);
    expect(_says('oldbox의 하크룸을 업데이트하면 보인다'), findsOneWidget);
    expect(_says('linux에서 다시 로그인하면 풀린다'), findsOneWidget);
    expect(_says('%'), findsNothing);
  });

  testWidgets('꾸민 이름은 글자 그대로 보인다', (tester) async {
    const evil = '[눌러](https://x.example.com) <b>hi</b>';
    await _show(tester, UsageServer([
      device('linux', pools: [pool('p', [account('a', label: evil, weekly: 5)])]),
    ]));
    expect(_says(evil), findsOneWidget);
  });

  testWidgets('이 기능이 없는 서버(404)면 「나」 시트에 줄이 없고, 열린 화면도 깨지지 않는다', (tester) async {
    final app = await _show(tester, UsageServer([], status: 404));
    expect(app.usageSupported, isFalse);
    expect(tester.takeException(), isNull);
    expect(_says('이 서버에서는 아직 사용량을 볼 수 없다'), findsOneWidget);
    await tester.pumpWidget(_host(app, const Scaffold(body: MeSheetBody())));
    await _settle(tester);
    expect(find.byKey(const Key('me-usage')), findsNothing);
    expect(find.byKey(const Key('me-community-add')), findsOneWidget);
  });

  testWidgets('기능이 꺼진 서버(값이 하나도 없음)에서는 안내 없이 까닭만 보인다', (tester) async {
    await _show(tester, UsageServer([device('linux', pools: [pool('p', [], count: 2)])], needsNotice: false));
    expect(find.byKey(const Key('usage-notice')), findsNothing);
    expect(_says('계정 2개'), findsOneWidget);
    expect(_says('아직 받은 값이 없다'), findsOneWidget);
  });

  testWidgets('못 읽으면 다시 시도. 앞서 받은 값이 있으면 값을 두고 띠만 선다', (tester) async {
    final server = UsageServer([device('linux', pools: [pool('p', [account('a', label: 'Lime', weekly: 5)])])])
      ..offline = true;
    final app = await _show(tester, server);
    expect(find.byType(FailedState), findsOneWidget);
    server.offline = false;
    await tester.tap(find.byKey(const Key('state-retry')));
    await _settle(tester);
    expect(_says('Lime'), findsOneWidget);
    server.offline = true;
    await tester.runAsync(app.loadProviderUsage);
    await tester.pump();
    expect(_says('Lime'), findsOneWidget);
    expect(_says('사용량을 불러오지 못했다'), findsOneWidget);
  });

  testWidgets('「나」 시트 부제: 여유 수 → 확인 전이면 안내 문구', (tester) async {
    final server = UsageServer([
      device('linux', pools: [
        pool('p', [account('a', label: 'A', group: 1, weekly: 5), account('b', label: 'B', group: 2, failure: 'signed_out')]),
      ]),
    ]);
    final app = (await tester.runAsync(() => _open(server)))!;
    await tester.pumpWidget(_host(app, const Scaffold(body: MeSheetBody())));
    await _settle(tester);
    expect(_says('계정 2개 중'), findsOneWidget);
    server.needsNotice = true;
    await tester.runAsync(app.loadProviderUsage);
    await tester.pump();
    expect(_says('안내를 확인하면 보인다'), findsOneWidget);
    server
      ..needsNotice = false
      ..devices = [device('linux', pools: [pool('p', [account('a', label: 'A', group: 1), account('b', label: 'B', group: 2)])])];
    await tester.runAsync(app.loadProviderUsage);
    await tester.pump();
    expect(_says('아직 받은 값이 없다'), findsOneWidget);
  });

  group('새로고침', () {
    final button = find.byKey(const Key('usage-refresh'));
    Finder inBand(String id, String text) =>
        find.descendant(of: find.byKey(Key('usage-band-$id')), matching: _says(text));
    Map<String, Object?> dev(String name, {String? state, int ago = 70, String? failure, double weekly = 20, bool online = true}) =>
        device(name,
            online: online,
            refresh: state == null ? null : refreshed(state, ago: ago),
            pools: [pool('p-$name', [account('a', label: 'Acc-$name', weekly: weekly, readAgo: 9, failure: failure)])]);

    testWidgets('↻ 를 누르면 기기들에 보내고, 읽는 동안 진행이 보이고 단추가 잠긴다', (tester) async {
      final server = UsageServer([dev('mac'), dev('linux')], needsNotice: false);
      await _show(tester, server);
      expect(find.byTooltip('사용량 새로고침'), findsOneWidget);
      server.onPress = () {
        server.devices = [dev('mac', state: 'done'), dev('linux', state: 'reading', ago: 0)];
        return _pressed({'mac': 'reading', 'linux': 'reading'});
      };
      await tester.tap(button);
      await _settle(tester);
      expect(server.presses, [null], reason: '모두 고를 때는 본문이 없다');
      expect(_says('1/2대 읽음 · 읽는 중'), findsOneWidget);
      expect(_says('✓ mac'), findsOneWidget);
      expect(_says('◌ linux 읽는 중'), findsOneWidget);
      expect(find.byKey(const Key('usage-read-at')), findsNothing);
      expect(tester.widget<IconButton>(button).onPressed, isNull);
      expect(find.byTooltip('새로고침 중…'), findsOneWidget);
    });

    testWidgets('당겨도 기기들에 보낸다', (tester) async {
      final server = UsageServer([dev('mac')], needsNotice: false);
      await _show(tester, server);
      await tester.fling(find.byKey(const Key('usage-list')), const Offset(0, 400), 1000);
      await tester.pump(const Duration(seconds: 1));
      await _settle(tester);
      expect(server.presses, hasLength(1));
    });

    testWidgets('옛 서버면 ↻ 가 없고, 당기면 서버의 값만 다시 읽는다', (tester) async {
      final server = UsageServer([{...dev('mac')}..remove('refresh')], needsNotice: false);
      await _show(tester, server);
      expect(button, findsNothing);
      final before = server.reads;
      await tester.fling(find.byKey(const Key('usage-list')), const Offset(0, 400), 1000);
      await tester.pump(const Duration(seconds: 1));
      await _settle(tester);
      expect(server.presses, isEmpty);
      expect(server.reads, greaterThan(before));
    });

    testWidgets('안내를 확인하기 전에는 ↻ 가 없고 당겨도 보내지 않는다', (tester) async {
      final server = UsageServer([dev('mac')], needsNotice: true);
      await _show(tester, server);
      expect(button, findsNothing);
      await tester.fling(find.byKey(const Key('usage-notice')), const Offset(0, 400), 1000);
      await tester.pump(const Duration(seconds: 1));
      await _settle(tester);
      expect(server.presses, isEmpty);
    });

    testWidgets('응답 없음·저장 실패·모두 실패·일부 계정 실패가 띠로 갈리고, 몇 대를 읽었는지는 한 번만 적는다', (tester) async {
      await _show(tester, UsageServer([
        dev('mac', state: 'done'),
        dev('quiet', state: 'no_response'),
        dev('unsaved', state: 'failed'),
        dev('blind', state: 'done', failure: 'network'),
        device('part', refresh: refreshed('done'), pools: [
          pool('part', [
            account('a', label: 'Fresh', group: 1, weekly: 5),
            account('b', label: 'Behind', group: 2, weekly: 6, readAgo: 160, failure: 'timeout'),
          ]),
        ]),
      ], needsNotice: false));
      expect(inBand('quiet', 'quiet 응답 없음'), findsOneWidget);
      expect(inBand('quiet', '5대 중 2대 새로 읽음 · quiet: 13:51 값'), findsOneWidget);
      expect(inBand('unsaved', 'unsaved 값을 저장하지 못함'), findsOneWidget);
      expect(inBand('blind', 'blind 사용량을 읽지 못함'), findsOneWidget);
      expect(inBand('part', '계정 1개를 새로 읽지 못함'), findsOneWidget);
      expect(_says('5대 중 2대'), findsOneWidget);
      expect(_says('Behind  새로\u00a0읽지\u00a0못함'), findsOneWidget);
      expect(_says('옛 값  11:20'), findsOneWidget);
      expect(_says('11:20 값'), findsNothing, reason: '「옛 값」이 적은 시각을 앞에서 또 적지 않는다');
      expect(_says('Acc-blind  새로\u00a0읽지\u00a0못함 · 13:51 값'), findsOneWidget);
      expect(_says('✕ quiet'), findsOneWidget);
      expect(_says('✕ part'), findsNothing, reason: '일부만 못 읽은 기기의 연결 머리에는 표시하지 않는다');
      expect(find.byKey(const Key('usage-band-mac')), findsNothing);
    });

    testWidgets('[다시 읽기]는 그 기기만 보낸다. 시작한 지 60초가 안 됐으면 보내지 않는다', (tester) async {
      final server = UsageServer([dev('mac', state: 'done', ago: 20), dev('quiet', state: 'no_response', ago: 20)], needsNotice: false)
        ..now = usageNow;
      final app = await _show(tester, server);
      await tester.tap(inBand('quiet', '다시 읽기'));
      await _settle(tester);
      expect(server.presses, isEmpty);
      expect(_says('잠시 뒤 다시 누른다'), findsOneWidget);
      // 폰의 시계가 아니라 서버 시계로 잰다.
      server.now = usageNow.add(const Duration(seconds: 41));
      await tester.runAsync(app.loadProviderUsage);
      await tester.tap(inBand('quiet', '다시 읽기'));
      await _settle(tester);
      expect(server.presses, [
        {'operatorIds': ['quiet']},
      ]);
      expect(_says('잠시 뒤 다시 누른다'), findsNothing);
    });

    testWidgets('설정 파일에서 끈 기기는 막대 대신 까닭을 적고, 켜는 곳을 가리키지 않는다', (tester) async {
      await _show(tester, UsageServer([
        device('linux', refresh: refreshed('off'), pools: [pool('p', [], count: 2)]),
      ], needsNotice: false));
      expect(_says('linux: 그 기기의 설정 파일에서 올리기를 껐다'), findsOneWidget);
      expect(_says('linux · 올리기 꺼짐'), findsOneWidget);
      expect(_says('에서 켠다'), findsNothing);
      expect(_says('다시 읽기'), findsNothing);
    });

    testWidgets('값이 있는 옛 판 기기는 회색 한 줄', (tester) async {
      await _show(tester, UsageServer([dev('old', state: 'unsupported')], needsNotice: false));
      expect(_says('old의 하크룸을 업데이트하면 여기서 새로 읽을 수 있다'), findsOneWidget);
      expect(_says('20%'), findsOneWidget);
    });

    testWidgets('읽을 기기가 없으면 까닭을 적는다', (tester) async {
      final server = UsageServer([dev('mac', online: false)], needsNotice: false)
        ..onPress = () => _pressed({'mac': 'offline'});
      await _show(tester, server);
      await tester.tap(button);
      await _settle(tester);
      expect(_says('연결된 기기가 없어 새로 읽지 못했다'), findsOneWidget);
    });

    testWidgets('누른 직후의 한 줄은 1분 뒤 걷힌다. 다시 누르면 그때부터 1분이다', (tester) async {
      final server = UsageServer([dev('mac', state: 'done')], needsNotice: false)
        ..onPress = () => _pressed({'mac': 'done'});
      await _show(tester, server);
      final app = AppScope.read(tester.element(find.byType(UsageScreen)));
      // 시계를 돌려 보려면 답도 시험의 시계 안에서 와야 한다.
      Future<void> press() async {
        unawaited(app.refreshUsage());
        await tester.pump();
        await tester.pump();
      }

      await press();
      expect(_says('방금 읽었다'), findsOneWidget);
      await tester.pump(const Duration(seconds: 40));
      await press();
      await tester.pump(const Duration(seconds: 59));
      expect(_says('방금 읽었다'), findsOneWidget);
      await tester.pump(const Duration(seconds: 2));
      expect(find.byKey(const Key('usage-note')), findsNothing);

      server.offline = true;
      await press();
      await tester.pump(const Duration(minutes: 5));
      expect(_says('새로고침을 시작하지 못했다'), findsOneWidget, reason: '[다시 시도]가 있어 남긴다');
    });

    testWidgets('서버에 닿지 못하면 [다시 시도]. 다시 누르면 문구가 걷힌다', (tester) async {
      final server = UsageServer([dev('mac')], needsNotice: false);
      await _show(tester, server);
      server.offline = true;
      await tester.tap(button);
      await _settle(tester);
      expect(_says('새로고침을 시작하지 못했다'), findsOneWidget);
      server.offline = false;
      await tester.tap(find.descendant(of: find.byKey(const Key('usage-note')), matching: find.text('다시 시도')));
      await _settle(tester);
      expect(server.presses, hasLength(2));
      expect(find.byKey(const Key('usage-note')), findsNothing);
    });

    testWidgets('409 면 실패라고 하지 않고 다시 읽어 안내를 띄운다', (tester) async {
      final server = UsageServer([dev('mac')], needsNotice: false);
      server.onPress = () {
        server.needsNotice = true;
        return _json({'error': {'code': 'notice_required', 'message': 'x'}}, 409);
      };
      await _show(tester, server);
      await tester.tap(button);
      await _settle(tester);
      expect(find.byKey(const Key('usage-notice')), findsOneWidget);
      expect(find.byKey(const Key('usage-note')), findsNothing);
    });

    testWidgets('읽는 동안 줄 순서를 지키고, 끝나면 한 번 바꾼다', (tester) async {
      List<Object?> two(double a, double b, String s1, String s2) => [
            device('d1', refresh: refreshed(s1, ago: 0), pools: [pool('p', [account('a', label: 'First', group: 1, weekly: a)])]),
            device('d2', refresh: refreshed(s2, ago: 0), pools: [pool('p', [account('b', label: 'Second', group: 2, weekly: b)])]),
          ];
      final server = UsageServer(two(10, 20, 'done', 'done'), needsNotice: false);
      final app = await _show(tester, server);
      bool firstOnTop() => tester.getTopLeft(_says('First')).dy < tester.getTopLeft(_says('Second')).dy;
      expect(firstOnTop(), isTrue);
      server.devices = two(80, 20, 'done', 'reading');
      await tester.runAsync(app.loadProviderUsage);
      await tester.pump();
      expect(firstOnTop(), isTrue);
      server.devices = two(80, 20, 'done', 'done');
      await tester.runAsync(app.loadProviderUsage);
      await tester.pump();
      expect(firstOnTop(), isFalse);
    });

    testWidgets('답이 없는 기기는 기다림이 끝나는 때 한 번 다시 읽고, 화면을 떠나면 읽지 않는다', (tester) async {
      final server = UsageServer([dev('mac', state: 'reading', ago: 80)], needsNotice: false)..now = usageNow;
      final app = await _show(tester, server);
      final before = server.reads;
      await tester.pump(const Duration(seconds: 5));
      expect(server.reads, before);
      server.devices = [dev('mac', state: 'no_response', ago: 91)];
      await tester.pump(const Duration(seconds: 7));
      await _settle(tester);
      expect(server.reads, before + 1);
      expect(_says('mac 응답 없음'), findsOneWidget);
      server.devices = [dev('mac', state: 'reading', ago: 80)];
      await tester.runAsync(app.loadProviderUsage);
      await tester.pumpWidget(_host(app, const SizedBox()));
      final left = server.reads;
      await tester.pump(const Duration(seconds: 30));
      expect(server.reads, left);
    });

    testWidgets('다른 커뮤니티로 옮기면 앞 계정의 누른 직후 한 줄이 걷힌다', (tester) async {
      final first = UsageServer([dev('mac', state: 'done')], needsNotice: false)
        ..onPress = () => _pressed({'mac': 'done'});
      final second = UsageServer([dev('other', state: 'done')], needsNotice: false);
      final app = await _show(tester, first, second: second);
      await tester.runAsync(app.refreshUsage);
      await _settle(tester);
      expect(_says('방금 읽었다'), findsOneWidget);

      await tester.runAsync(() async {
        await app.switchTo(app.communities.last.key);
        await app.loadProviderUsage();
      });
      await _settle(tester);
      expect(app.providerUsage!.devices.single.name, 'other');
      expect(find.byKey(const Key('usage-note')), findsNothing);
    });

    test('다른 커뮤니티로 옮긴 뒤 늦게 온 새로고침 답은 버린다', () async {
      final first = UsageServer([dev('box')], needsNotice: false)
        ..holdPress = Completer<void>()
        ..onPress = () => _pressed({'box': 'offline'});
      final second = UsageServer([dev('other')], needsNotice: false);
      final app = await _open(first, second: second);
      final late_ = app.refreshUsage();
      await app.switchTo(app.communities.last.key);
      await app.loadProviderUsage();
      expect(app.usageRefreshing, isFalse, reason: '앞 커뮤니티의 누름이 새 커뮤니티의 단추를 잠그지 않는다');
      first.holdPress!.complete();
      await late_;
      expect(app.usageNote, isNull);
      expect(second.presses, isEmpty);
    });

    testWidgets('좁은 화면·긴 영어 문구에서도 넘치지 않는다', (tester) async {
      await _show(
          tester,
          UsageServer([
            for (final s in ['no_response', 'failed', 'unsupported', 'off', 'reading']) dev('a-device-with-a-rather-long-name-$s', state: s),
          ], needsNotice: false),
          locale: 'en',
          width: 320);
      expect(tester.takeException(), isNull);
    });
  });

  group('올리기 전 안내', () {
    List<Object?> devices() => [
          device('macbook', pools: [pool('work', [])]),
          device('linux-2', upload: false, pools: [pool('main', [])]),
        ];

    testWidgets('목록 대신 안내가 서고, 켠 기기와 끈 기기를 가른다. [나중에]는 없다', (tester) async {
      await _show(tester, UsageServer(devices(), needsNotice: true));
      expect(find.byKey(const Key('usage-notice')), findsOneWidget);
      expect(find.byKey(const Key('usage-list')), findsNothing);
      expect(_says('지금: macbook'), findsOneWidget);
      expect(_says('꺼 둠: linux-2'), findsOneWidget);
      expect(find.text('나중에'), findsNothing);
      expect(
          find.descendant(of: find.byKey(const Key('usage-notice')), matching: find.byKey(const Key('usage-notice-confirm'))),
          findsOneWidget,
          reason: '단추는 글과 함께 굴러간다 — 아래에 고정하지 않는다');
    });

    testWidgets('나갔다 다시 들어와도 확인으로 치지 않는다', (tester) async {
      final server = UsageServer(devices(), needsNotice: true);
      final app = await _show(tester, server);
      await tester.pumpWidget(_host(app, const SizedBox()));
      await tester.pumpWidget(_host(app, UsageScreen(clock: () => usageNow)));
      await _settle(tester);
      expect(find.byKey(const Key('usage-notice')), findsOneWidget);
      expect(server.confirms, isEmpty);
    });

    testWidgets('확인하면 서버에 적고 목록으로 바뀐다', (tester) async {
      final server = UsageServer(devices(), needsNotice: true);
      await _show(tester, server);
      await tester.tap(find.byKey(const Key('usage-notice-confirm')));
      await _settle(tester);
      expect(server.confirms, [{'confirmed': true}]);
      expect(find.byKey(const Key('usage-notice')), findsNothing);
      expect(find.byKey(const Key('usage-confirmed')), findsOneWidget);
    });

    testWidgets('「확인했다」는 첫 값이 오면 사라진다', (tester) async {
      final server = UsageServer(devices(), needsNotice: true);
      final app = await _show(tester, server);
      await tester.tap(find.byKey(const Key('usage-notice-confirm')));
      await _settle(tester);
      expect(find.byKey(const Key('usage-confirmed')), findsOneWidget);
      server.devices = [device('macbook', pools: [pool('work', [account('a', label: 'A', weekly: 5)])])];
      await tester.runAsync(app.loadProviderUsage);
      await tester.pump();
      expect(_says('5%'), findsOneWidget);
      expect(find.byKey(const Key('usage-confirmed')), findsNothing);
    });

    testWidgets('서버는 확인을 적었는데 답만 끊기면 다시 읽어 목록으로 바뀐다', (tester) async {
      final server = UsageServer(devices(), needsNotice: true)..dropConfirmReply = true;
      await _show(tester, server);
      await tester.tap(find.byKey(const Key('usage-notice-confirm')));
      await _settle(tester);
      expect(server.confirms, hasLength(1));
      expect(find.byKey(const Key('usage-notice')), findsNothing);
      expect(find.byKey(const Key('usage-confirmed')), findsOneWidget);
    });

    testWidgets('저장에 실패하면 안내가 남고 까닭이 선다. 다시 누를 수 있다', (tester) async {
      final server = UsageServer(devices(), needsNotice: true)..confirmStatus = 500;
      await _show(tester, server);
      await tester.tap(find.byKey(const Key('usage-notice-confirm')));
      await _settle(tester);
      expect(find.byKey(const Key('usage-notice')), findsOneWidget);
      expect(_says('확인을 저장하지 못했다: 서버가 받지 않았다'), findsOneWidget);
      server.confirmStatus = 200;
      await tester.tap(find.byKey(const Key('usage-notice-confirm')));
      await _settle(tester);
      expect(find.byKey(const Key('usage-notice')), findsNothing);
    });

    testWidgets('서버에 닿지 못해 확인에 실패하면 까닭은 안내에만 선다', (tester) async {
      final server = UsageServer(devices(), needsNotice: true);
      await _show(tester, server);
      server
        ..confirmStatus = 500
        ..offline = true;
      await tester.tap(find.byKey(const Key('usage-notice-confirm')));
      await _settle(tester);
      expect(find.byKey(const Key('usage-notice-failed')), findsOneWidget);
      expect(_says('사용량을 불러오지 못했다'), findsNothing);
    });

    testWidgets('구독 연결이 하나도 없으면 안내 대신 빈 화면', (tester) async {
      await _show(tester, UsageServer([device('linux')], needsNotice: true));
      expect(find.byKey(const Key('usage-notice')), findsNothing);
      expect(_says('AI 연결이 없다'), findsOneWidget);
    });
  });

  testWidgets('좁은 화면·긴 영어 문구에서도 넘치지 않는다', (tester) async {
    await _show(
        tester,
        UsageServer([
          device('a-device-with-a-rather-long-name', online: false, pools: [
            pool('pool-with-a-long-name', [
              account('a', label: 'someone.with.a.long.address@example.com', group: 1, weekly: 100, readAgo: 700),
            ]),
          ]),
          device('linux', pools: [
            pool('pool-with-a-long-name', [account('b', label: 'Team', group: 2, session: 95)]),
          ]),
        ]),
        locale: 'en',
        width: 320);
    expect(tester.takeException(), isNull);
  });

  test('읽는 중에 여러 번 부르면 끝난 뒤 한 번만 더 읽는다', () async {
    final server = UsageServer([]);
    final app = await _open(server);
    final before = server.reads;
    server.holdRead = Completer<void>();
    final done = Future.wait([for (var i = 0; i < 5; i++) app.loadProviderUsage()]);
    server.holdRead!.complete();
    await done;
    expect(server.reads - before, 2);
  });

  test('다른 커뮤니티로 옮기면 앞 커뮤니티의 값과 늦은 답을 버린다', () async {
    final first = UsageServer([device('secret-box', pools: [pool('p', [])])]);
    final second = UsageServer([device('other-box', pools: [pool('q', [])])]);
    final app = await _open(first, second: second);
    first.holdRead = Completer<void>();
    final late_ = app.loadProviderUsage();
    await app.switchTo(app.communities.last.key);
    await app.loadProviderUsage();
    first.holdRead!.complete();
    await late_;
    expect(app.providerUsage!.devices.map((d) => d.name), ['other-box']);
  });

  test('다른 커뮤니티로 옮긴 뒤 늦게 온 확인 답은 새 커뮤니티의 안내를 걷지 않는다', () async {
    final pools = [device('box', pools: [pool('p', [])])];
    final first = UsageServer(pools, needsNotice: true)..holdConfirm = Completer<void>();
    final second = UsageServer(pools, needsNotice: true);
    final app = await _open(first, second: second);
    final late_ = app.confirmUsageNotice();
    await app.switchTo(app.communities.last.key);
    await app.loadProviderUsage();
    first.holdConfirm!.complete();
    await late_;
    expect(app.providerUsage!.needsNotice, isTrue);
    expect(app.usageJustConfirmed, isFalse);
    expect(second.confirms, isEmpty);
  });

  test('같은 서버에 다른 계정으로 로그인하면 앞 계정의 값을 비운다', () async {
    final server = UsageServer([device('secret-box', pools: [pool('p', [])])]);
    final app = await _open(server);
    expect(app.providerUsage, isNotNull);
    server
      ..accountId = 'me-2'
      ..holdRead = Completer<void>();
    final seen = <ProviderUsage?>[];
    app.addListener(() {
      if (app.me?.id == 'me-2') seen.add(app.providerUsage);
    });
    await app.login('other', 'pw');
    expect(app.me!.id, 'me-2');
    expect(app.providerUsage, isNull);
    expect(seen, everyElement(isNull));
    server.holdRead!.complete();
  });

  testWidgets('계정 이름을 로그에 남기지 않는다', (tester) async {
    const name = 'someone@example.com';
    final log = <String>[];
    final before = debugPrint;
    debugPrint = (m, {wrapWidth}) => log.add(m ?? '');
    try {
      await runZoned(() async {
        final server = UsageServer([device('linux', pools: [pool('p', [account('a', label: name, weekly: 5)])])]);
        final app = await _show(tester, server);
        expect(_says(name), findsOneWidget);
        await tester.tap(_says(name));
        await tester.pump();
        server.offline = true;
        await tester.runAsync(app.loadProviderUsage);
        await tester.pump();
      }, zoneSpecification: ZoneSpecification(print: (_, _, _, m) => log.add(m)));
    } finally {
      debugPrint = before;
    }
    expect(log.where((m) => m.contains(name)), isEmpty);
  });
}
