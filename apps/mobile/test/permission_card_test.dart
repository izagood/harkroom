import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/ask.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/permission_card.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/ask_card.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

// 권한 카드(W4 위임장) — 칩 · 줄 상자 · 세로 44pt 선택지 · 끝난 상태 · 거울.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

final calls = <String>[];

/// `GET /agents/:id/decide-check` 가 돌려줄 값(채널 c1). null 이면 404 — 받기 전·옛 서버처럼 소유자만 꼴.
Map<String, Object?>? decideCheck;

/// `GET /messages/root1`(거울의 원본)이 돌려줄 meta. null 이면 404 — 원본을 볼 수 없는 사람.
Map<String, Object?>? rootMeta;

/// `GET /messages/root-t`(같이 기다리는 스레드의 첫 글). null 이면 404 — 볼 수 없는 스레드.
Map<String, Object?>? threadRoot;

/// 「어느 일」 답. 던지면 502.
Future<Map<String, Object?>> Function()? cardWork;

MockClient _client() => MockClient((req) async {
      final path = req.url.path;
      if (req.method != 'GET') calls.add('${req.method} $path ${req.body}');
      if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false});
      if (path == '/channels') return _json({'channels': <Object?>[]});
      if (path == '/accounts') {
        return _json({
          'accounts': [
            {'id': 'me-1', 'handle': 'alice', 'displayName': '', 'isAgent': false, 'isDisabled': false},
            {'id': 'owner-9', 'handle': 'bob', 'displayName': '', 'isAgent': false, 'isDisabled': false},
          ],
        });
      }
      if (path == '/messages/root-owner') {
        return _json({
          'id': 'root-owner', 'seq': 1, 'channelId': 'c2', 'threadRootId': null, 'authorId': 'ag1', 'body': '', 'kind': 'user', 'createdAt': '2026-10-21T05:41:00Z',
          'meta': permMeta(pr: {'kind': 'secret', 'agentId': 'owner-9', 'line': null, 'mandate': null, 'once': null, 'target': ''}),
        });
      }
      if (path == '/reads') return _json({'reads': <Object?>[]});
      if (path == '/agents/ag1/decide-check' && decideCheck != null && req.url.queryParameters['channelId'] == 'c1') {
        return _json(decideCheck!);
      }
      if (path == '/messages/root-t' && threadRoot != null) return _json(threadRoot!);
      if (path == '/messages/root1' && rootMeta != null) return _json(_row(rootMeta!, 'root1'));
      if (path == '/agents/ag1/permission-requests/r1/work' && cardWork != null) {
        try {
          return _json(await cardWork!());
        } on StateError {
          return _json({'error': {'code': 'bad_gateway', 'message': ''}}, 502);
        }
      }
      if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
      return _json({'error': {'code': 'not_found', 'message': path}}, 404);
    });

Future<AppState> _open() async {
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
    connector: (_) async => throw StateError('소켓 없음'),
  );
  await app.boot();
  return app;
}

const _mandate = {'id': 'md1', 'name': 'M2.7 전환', 'ownerId': 'me-1', 'startedAt': '2026-10-21T05:00:00Z'};
const _line = {
  'cap': 'merge',
  'scope': 'repo:acme/rebelro',
  'limits': {
    'approve_mandate': {'untilMs': 604800000},
    'approve_once': {'uses': 1, 'pr': 404, 'head': '7b7dd25aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'},
  },
};

Map<String, Object?> permMeta({
  Map<String, Object?> pr = const {},
  Map<String, Object?> ask = const {},
  List<Map<String, Object?>>? options,
  Map<String, Object?>? mirror,
}) =>
    {
      'kind': 'ask',
      'ask': {
        'to': {'kind': 'human'},
        'options': options ??
            [
              {'id': 'approve_mandate', 'label': '이 위임장 동안'},
              {'id': 'deny', 'label': '거절'},
            ],
        ...ask,
      },
      if (mirror == null)
        'permissionRequest': {
          'requestId': 'r1',
          'agentId': 'ag1',
          'ownerAccountId': 'me-1',
          'kind': 'merge',
          'target': 'acme/rebelro',
          'status': 'pending',
          'mandate': _mandate,
          'line': _line,
          'once': {'number': 404, 'headSha': '7b7dd25aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'reason': 'not_granted'},
          ...pr,
        },
      'permissionMirror': ?mirror,
    };

Map<String, Object?> _row(Map<String, Object?> meta, String id) => {
      'id': id,
      'seq': 1,
      'channelId': 'c1',
      'threadRootId': null,
      'authorId': 'ag1',
      'body': '',
      'kind': 'user',
      'meta': meta,
      'createdAt': '2026-10-21T05:41:00Z',
    };

MessageRow msg(Map<String, Object?> meta, {String id = 'm1'}) => MessageRow.fromJson(_row(meta, id));

Widget wrap(AppState app, Widget child, {Brightness b = Brightness.light, String lang = 'ko'}) => MaterialApp(
      theme: harkroomTheme(b),
      builder: (context, nav) => I18n(strings: stringsFor(lang), child: AppScope(state: app, child: nav!)),
      home: Scaffold(body: SingleChildScrollView(padding: const EdgeInsets.all(16), child: child)),
    );

Widget card(Map<String, Object?> meta, {String id = 'm1'}) {
  final m = msg(meta, id: id);
  return AskCard(message: m, ask: AskMeta.read(m.meta)!);
}

void main() {
  late AppState app;
  setUp(() async {
    calls.clear();
    rootMeta = null;
    app = await _open();
  });
  tearDown(() => app.dispose());

  test('원본·진짜 거울·중립 거울을 읽는다', () {
    final o = PermissionCardInfo.read(permMeta())!;
    expect(o.mandate!.name, 'M2.7 전환');
    expect(o.line!.cap, 'merge');
    expect(o.line!.limits['approve_once']!.pr, 404);
    expect(o.once!.number, 404);
    final g = PermissionCardInfo.read(permMeta(mirror: {'rootId': 'root1', 'neutral': false, 'kind': 'merge', 'line': _line, 'mandate': _mandate}))!;
    expect(g.isMirror && !g.neutral, isTrue);
    expect(g.ownerId, 'me-1');
    final n = PermissionCardInfo.read(permMeta(mirror: {'rootId': 'root1', 'neutral': true}))!;
    expect(n.neutral, isTrue);
    expect(PermissionCardInfo.read(const {'kind': 'ask'}), isNull);
  });

  Map<String, Object?> commandMeta({required String? asker, bool week = true, String? noWeek, bool runs = true, Map<String, Object?> pr = const {}, Map<String, Object?> ask = const {}}) => permMeta(
        ask: ask,
        options: [
          for (final o in ['approve_once', 'approve_turn', if (week) 'approve_exact_7d', 'deny']) {'id': o, 'label': o},
        ],
        pr: {
          'kind': 'command', 'target': 'npm run build', 'mandate': null, 'once': null, 'askerAccountId': asker,
          'approval': {'week': week, 'noWeek': noWeek, 'runsFileCode': runs, 'byPrincipal': true},
          'line': {'cap': 'command', 'scope': 'npm run build', 'limits': {'approve_once': {'uses': 1}}},
          ...pr,
        },
      );

  testWidgets('명령 카드: 좁은 것부터 세 단추, 시킨 사람, 7일 경고 원문', (tester) async {
    await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'owner-9'))));
    double dy(String o) => tester.getTopLeft(find.byKey(Key('ask-option-m1-$o'))).dy;
    expect(dy('approve_once') < dy('approve_turn') && dy('approve_turn') < dy('approve_exact_7d') && dy('approve_exact_7d') < dy('deny'), isTrue);
    expect(tester.widget(find.byKey(const Key('ask-option-m1-approve_once'))), isA<FilledButton>());
    expect(find.text('다른 사람'), findsOneWidget);
    expect(find.textContaining('허락 요청'), findsOneWidget);
    expect(find.text('이번 실행만 허락'), findsOneWidget);
    expect(find.textContaining('머지·push·배포도 포함돼.', findRichText: true), findsOneWidget);
    expect(find.textContaining('시킨 일에만 통한다', findRichText: true), findsOneWidget);
  });

  testWidgets('명령 카드: 7일 단추가 없으면 까닭, 시킨 사람을 모르면 모름', (tester) async {
    await tester.pumpWidget(wrap(app, card(commandMeta(asker: null, week: false, noWeek: 'unread', runs: false))));
    expect(find.byKey(const Key('ask-option-m1-approve_exact_7d')), findsNothing);
    expect(find.text('모름'), findsOneWidget);
    expect(find.textContaining('7일 허락 없음', findRichText: true), findsOneWidget);
  });

  testWidgets('명령 카드: 승인이 파일 내용에 묶이지 않으면 묶인다고 말하지 않는다', (tester) async {
    await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1', week: false, pr: {
      'approval': {'week': false, 'noWeek': 'reads_files', 'runsFileCode': false, 'byPrincipal': true, 'filesUnchecked': true},
    }))));
    expect(find.textContaining('파일 내용은 확인하지 않았다', findRichText: true), findsOneWidget);
    expect(find.textContaining('지금 내용에 묶인다', findRichText: true), findsNothing);
  });

  testWidgets('명령 카드: 일부 파일만 묶이면 다시 묻는다는 줄을 빼고 나머지를 말한다', (tester) async {
    await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1', week: false, pr: {
      'warnings': ['mutates_remote', 'reads_file'],
      'approval': {'week': false, 'noWeek': 'reads_files', 'runsFileCode': false, 'byPrincipal': true, 'filesUnchecked': true},
    }))));
    expect(find.textContaining('일부 파일은 내용을 확인하지 않았다 — 그 파일은', findRichText: true), findsOneWidget);
    expect(find.textContaining('읽는 파일에 따라 하는 일이 달라지는', findRichText: true), findsOneWidget);
    expect(find.byKey(const Key('perm-warning-mutates_remote')), findsOneWidget);
    expect(find.byKey(const Key('perm-warning-reads_file')), findsNothing);
  });

  testWidgets('명령 카드: 차트가 묶이지 않으면 차트도 말한다', (tester) async {
    const approval = {'week': false, 'noWeek': 'reads_files', 'runsFileCode': false, 'byPrincipal': true, 'filesUnchecked': true, 'chartUnchecked': true};
    await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1', week: false, pr: {'approval': approval}))));
    expect(find.textContaining('파일이나 차트의 내용은 확인하지 않았다 — 승인한 뒤에', findRichText: true), findsOneWidget);
    await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1', week: false, pr: {'warnings': ['reads_file'], 'approval': approval}))));
    expect(find.textContaining('일부 파일이나 차트는 내용을 확인하지 않았다 — 그 파일이나 차트는', findRichText: true), findsOneWidget);
  });

  const placed = {'repo': 'acme/web', 'path': 'packages/api'};
  Finder rich(String s) => find.textContaining(s, findRichText: true);
  String? shownAt(WidgetTester tester, String key) => tester.widget<Text>(find.byKey(Key(key))).data;
  Map<String, Object?> toolMeta({List<String> opts = const ['approve_mandate', 'approve_turn', 'deny'], Map<String, Object?> pr = const {}, Map<String, Object?> ask = const {}}) => permMeta(
        ask: ask,
        options: [for (final o in opts) {'id': o, 'label': o}],
        pr: {
          'kind': 'tool', 'target': 'Bash(make test)', 'once': null,
          'line': {'cap': 'tool', 'scope': 'Bash(make test)', 'limits': {'approve_mandate': {'untilMs': 604800000}, 'approve_turn': {'turn': true}}},
          ...pr,
        },
      );

  group('같은 요청을 여러 스레드가 기다리는 카드', () {
    const known = 'root-t';
    Map<String, Object?> shared(List<String> also, {List<String> opts = const ['approve_mandate', 'approve_turn', 'deny'], Map<String, Object?> ask = const {}, Map<String, Object?> pr = const {}}) =>
        toolMeta(opts: opts, ask: ask, pr: {'place': placed, 'alsoThreads': also, ...pr});
    final box = find.byKey(const Key('perm-also-threads'));

    testWidgets('버튼 위에 버튼마다 적용되는 곳을 적고, 아는 스레드는 제목으로 잇는다', (tester) async {
      threadRoot = {..._row(const {}, known), 'body': '어제 배포한 것 이상 없는지 봐 줄래?', 'threadTitle': {'agent': '배포 뒤 점검', 'manual': null}};
      addTearDown(() => threadRoot = null);
      await tester.pumpWidget(wrap(app, card(shared([known, 'hidden-1']))));
      await tester.pumpAndSettle();
      expect(find.text('이 명령만 7일 허락: 스레드 3곳에 모두 적용된다'), findsOneWidget);
      expect(find.text('이번 실행만 허락: 이 스레드에만 적용된다. 다른 2곳은 다시 묻는다'), findsOneWidget);
      expect(find.text('거절: 스레드 3곳에 모두 적용된다'), findsOneWidget);
      expect(find.descendant(of: find.byKey(const Key('perm-also-$known')), matching: find.text('배포 뒤 점검')), findsOneWidget);
      // 볼 수 없는 스레드는 수만 적고, 하나뿐이면 그 수가 링크다.
      expect(find.descendant(of: find.byKey(const Key('perm-also-hidden-1')), matching: find.text('그 밖의 1곳')), findsOneWidget);
      expect(tester.getBottomLeft(box).dy <= tester.getTopLeft(find.byKey(const Key('ask-option-m1-approve_turn'))).dy, isTrue);
    });

    testWidgets('줄은 버튼과 같은 순서로 선다', (tester) async {
      for (final place in [placed, null]) {
        await tester.pumpWidget(wrap(app, card(shared(['hidden-1'], pr: {'place': place}))));
        await tester.pumpAndSettle();
        double line(Pattern part) => tester.getTopLeft(find.descendant(of: box, matching: find.textContaining(part))).dy;
        double button(String o) => tester.getTopLeft(find.byKey(Key('ask-option-m1-$o'))).dy;
        final lines = [line('다시 묻는다'), line(RegExp('(허락|동안): 스레드 2곳')), line('거절:')];
        final buttons = [button('approve_turn'), button('approve_mandate'), button('deny')];
        expect(lines[0] < lines[1], buttons[0] < buttons[1], reason: '$place');
        expect(lines[2] > lines[0] && lines[2] > lines[1], isTrue);
        await tester.pumpWidget(const SizedBox());
      }
    });

    testWidgets('스레드 이름에서 방향을 바꾸거나 보이지 않는 문자를 지운다', (tester) async {
      threadRoot = {..._row(const {}, known), 'body': '글', 'threadTitle': {'agent': '배포\u202e 뒤\u200b 점검\u2066', 'manual': null}};
      addTearDown(() => threadRoot = null);
      await tester.pumpWidget(wrap(app, card(shared([known]))));
      await tester.pumpAndSettle();
      expect(find.descendant(of: find.byKey(const Key('perm-also-$known')), matching: find.text('배포 뒤 점검')), findsOneWidget);
      // 지우고 나면 남는 것이 없는 이름은 모르는 이름으로 센다.
      threadRoot = {..._row(const {}, 'root-blank'), 'body': '글', 'threadTitle': {'agent': '\u202e\u200b', 'manual': null}};
      await tester.pumpWidget(wrap(app, card(shared(['root-blank']))));
      await tester.pumpAndSettle();
      expect(find.descendant(of: find.byKey(const Key('perm-also-root-blank')), matching: find.text('1곳')), findsOneWidget);
    });

    testWidgets('이름을 모르는 스레드가 둘이면 수만 적고, 없는 버튼은 말하지 않는다', (tester) async {
      await tester.pumpWidget(wrap(app, card(shared(['hidden-1', 'hidden-2'], opts: ['approve_turn', 'deny']))));
      await tester.pumpAndSettle();
      expect(find.text('2곳'), findsOneWidget);
      expect(find.descendant(of: box, matching: find.byType(InkWell)), findsNothing);
      expect(find.textContaining('7일 허락:'), findsNothing);
    });

    testWidgets('영어 단수', (tester) async {
      await tester.pumpWidget(wrap(app, card(shared(['hidden-1'])), lang: 'en'));
      await tester.pumpAndSettle();
      expect(find.text('Allow this run only: applies to this thread only. The other thread will ask again'), findsOneWidget);
      expect(find.text('Deny: applies to all 2 threads'), findsOneWidget);
      expect(find.text('1 thread'), findsOneWidget);
    });

    testWidgets('혼자 기다리거나, 답했거나, 정할 수 없는 사람에게는 없다', (tester) async {
      for (final meta in [
        shared(const []),
        shared(const ['hidden-1'], ask: {'answeredWith': 'deny', 'answeredBy': 'me-1'}, pr: {'status': 'denied'}),
        shared(const ['hidden-1'], pr: {'ownerAccountId': 'owner-9'}),
      ]) {
        await tester.pumpWidget(wrap(app, card(meta)));
        await tester.pumpAndSettle();
        expect(box, findsNothing);
        await tester.pumpWidget(const SizedBox());
      }
    });
  });

  testWidgets('위치가 적힌 명령 카드: 저장소와 위치, 다른 브랜치 경고', (tester) async {
    await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1', pr: {'place': placed}))));
    expect(find.text('7일 허락은 이 폴더에서만 통한다'), findsOneWidget);
    expect(shownAt(tester, 'perm-place-repo'), 'acme/web');
    expect(shownAt(tester, 'perm-place-path'), 'packages/api');
    expect(rich('다른 브랜치에도 통한다 — '), findsOneWidget);
    // 값이 없는 서버면 칸도 경고도 없다.
    await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1'))));
    expect(find.byKey(const Key('perm-place')), findsNothing);
    expect(rich('다른 브랜치에도'), findsNothing);
    expect(find.byKey(const Key('ask-option-m1-approve_exact_7d')), findsOneWidget);
  });

  testWidgets('위치 칸: 맨 위 폴더 · 저장소 모름 · 서식 글자와 긴 경로는 온 글자 그대로', (tester) async {
    tester.view.physicalSize = const Size(375, 2000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final long = 'docs/**important**/[open](x)/`run`/<b>api</b>/${'very-long-folder-name/' * 12}end';
    for (final (repo, path, repoShown, pathShown, warn) in [
      ('acme/web', '.', 'acme/web', '저장소의 맨 위 폴더', '다른 브랜치에도 통한다'),
      ('', '/work/tools/report-maker', '? 알 수 없음', '/work/tools/report-maker', '받아 둔 코드에도 통한다'),
      ('acme/web', long, 'acme/web', long, '다른 브랜치에도 통한다'),
    ]) {
      await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1', pr: {'place': {'repo': repo, 'path': path}}))));
      expect(shownAt(tester, 'perm-place-repo'), repoShown);
      expect(shownAt(tester, 'perm-place-path'), pathShown);
      expect(rich(warn), findsOneWidget);
      final p = tester.renderObject<RenderParagraph>(find.descendant(of: find.byKey(const Key('perm-place-path')), matching: find.byType(RichText)));
      expect(p.didExceedMaxLines, isFalse);
      expect(p.maxLines, isNull);
      expect(tester.takeException(), isNull);
    }
  });

  testWidgets('7일이 없는 명령 카드: 위치 때문인 까닭을 적고 위치 칸은 없다', (tester) async {
    for (final (code, why) in const [('place_unknown', '어느 폴더에서 실행하는지 확인하지 못했다'), ('moves_folder', '다른 폴더의 파일을 쓸 수 있는 명령이다')]) {
      await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1', week: false, noWeek: code, runs: false))));
      expect(rich('7일 허락 없음 — $why'), findsOneWidget);
      expect(find.byKey(const Key('perm-place')), findsNothing);
    }
  });

  testWidgets('위치가 적힌 도구 카드: 좁은 것부터, 7일 단추는 명령 카드와 같은 이름이고 위임장을 말하지 않는다', (tester) async {
    for (final option in ['approve_mandate', 'approve_new_mandate']) {
      await tester.pumpWidget(wrap(app, card(toolMeta(opts: [option, 'approve_turn', 'deny'], pr: {'place': placed}))));
      final week = find.byKey(Key('ask-option-m1-$option'));
      final turn = find.byKey(const Key('ask-option-m1-approve_turn'));
      expect(find.descendant(of: week, matching: find.text('이 명령만 7일 허락')), findsOneWidget);
      expect(find.descendant(of: turn, matching: find.text('이번 실행만 허락')), findsOneWidget);
      expect(tester.widget(turn), isA<FilledButton>());
      expect(tester.getTopLeft(turn).dy < tester.getTopLeft(week).dy, isTrue);
      expect(rich('위임장'), findsNothing);
      expect(find.byKey(const Key('perm-place')), findsOneWidget);
      expect(find.text('이 명령만 7일 허락: 허락한 때부터 7일'), findsOneWidget);
      calls.clear();
      await tester.ensureVisible(week);
      await tester.tap(week);
      await tester.pump();
      expect(calls.single, contains(option));
      await tester.pumpWidget(const SizedBox());
    }
    // 위치가 없는 도구 카드는 지금 그대로다.
    await tester.pumpWidget(wrap(app, card(toolMeta())));
    expect(find.text('이 위임장 동안'), findsOneWidget);
    expect(find.text('이번 턴만'), findsOneWidget);
    expect(find.byKey(const Key('perm-mandate-chip')), findsOneWidget);
  });

  testWidgets('위치가 적힌 도구 카드: 7일로 끝나면 기한을 말하고, 이번 실행으로 끝나면 위치 칸이 없다', (tester) async {
    await tester.pumpWidget(wrap(app, card(toolMeta(pr: {'place': placed, 'status': 'granted', 'grantExpiresAt': '2999-11-09T12:00:00.000Z'}, ask: {'answeredWith': 'approve_mandate', 'answeredBy': 'me-1'}))));
    expect(shownAt(tester, 'ask-head-m1'), contains('까지 허락함'));
    expect(find.byKey(const Key('perm-place')), findsOneWidget);
    expect(rich('위임장'), findsNothing);
    await tester.pumpWidget(wrap(app, card(toolMeta(pr: {'place': placed, 'status': 'granted'}, ask: {'answeredWith': 'approve_turn', 'answeredBy': 'me-1'}))));
    expect(shownAt(tester, 'ask-head-m1'), contains('이번 실행만 허락함'));
    expect(find.byKey(const Key('perm-place')), findsNothing);
  });

  testWidgets('7일이 없는 도구 카드: 까닭 한 줄과 이번 실행만', (tester) async {
    await tester.pumpWidget(wrap(app, card(toolMeta(opts: ['approve_turn', 'deny'], pr: {'noWeek': 'moves_folder'}))));
    expect(rich('7일 허락 없음 — 다른 폴더의 파일을 쓸 수 있는 명령이다'), findsOneWidget);
    expect(find.text('이번 실행만 허락'), findsOneWidget);
    expect(find.text('이번 실행이 끝날 때까지, 최대 1시간'), findsOneWidget);
    // 모르는 까닭은 지어내지 않는다.
    await tester.pumpWidget(wrap(app, card(toolMeta(opts: ['approve_turn', 'deny'], pr: {'noWeek': 'later'}))));
    expect(rich('7일 허락 없음'), findsNothing);
  });

  testWidgets('7일을 줄 수 없는 사람에게는 위치 칸과 경고가 없다', (tester) async {
    decideCheck = {'viewerCanDecide': true, 'asOwner': false, 'decideScope': 'list', 'ownerAccountId': 'owner-9', 'card': {'upTo': 'once', 'options': ['approve_once', 'approve_turn', 'deny'], 'why': 'stage', 'stage': 2}};
    addTearDown(() => decideCheck = null);
    for (final m in [
      commandMeta(asker: 'me-1', pr: {'ownerAccountId': 'owner-9', 'place': placed}),
      toolMeta(pr: {'ownerAccountId': 'owner-9', 'place': placed}),
    ]) {
      await tester.pumpWidget(wrap(app, card(m)));
      await tester.pumpAndSettle();
      expect(find.byKey(const Key('ask-option-m1-approve_turn')), findsOneWidget);
      expect(find.byKey(const Key('perm-place')), findsNothing);
      expect(rich('다른 브랜치에도'), findsNothing);
      expect(rich('7일 허락 없음'), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('거울도 실린 위치를 그린다', (tester) async {
    await tester.pumpWidget(wrap(app, card(permMeta(
      options: [for (final o in ['approve_mandate', 'approve_turn', 'deny']) {'id': o, 'label': o}],
      mirror: {'rootId': 'root1', 'neutral': false, 'kind': 'tool', 'ownerAccountId': 'me-1', 'place': placed, 'line': {'cap': 'tool', 'scope': 'Bash(make test)', 'limits': <String, Object?>{}}},
    ))));
    expect(shownAt(tester, 'perm-place-path'), 'packages/api');
    expect(find.text('이 명령만 7일 허락'), findsOneWidget);
  });

  testWidgets('명령 카드: 7일로 끝나면 기한을 말한다', (tester) async {
    final until = DateTime.now().add(const Duration(days: 6));
    await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1', pr: {'status': 'granted', 'grantExpiresAt': until.toUtc().toIso8601String()}, ask: {'answeredWith': 'approve_exact_7d', 'answeredBy': 'me-1'}))));
    expect(find.textContaining('까지 허락함'), findsOneWidget);
    expect(find.textContaining('머지·push·배포도 포함돼.', findRichText: true), findsOneWidget);
  });

  testWidgets('7일 기한이 지난 카드에는 「7일 허락하면」 경고가 없고, 남은 카드에는 있다', (tester) async {
    Map<String, Object?> command(String until) => commandMeta(asker: 'owner-9', pr: {'status': 'granted', 'grantExpiresAt': until, 'place': placed}, ask: {'answeredWith': 'approve_exact_7d', 'answeredBy': 'me-1'});
    Map<String, Object?> tool(String until) => toolMeta(pr: {'status': 'granted', 'grantExpiresAt': until, 'place': placed}, ask: {'answeredWith': 'approve_mandate', 'answeredBy': 'me-1'});
    for (final meta in [command, tool]) {
      for (final (until, warned) in const [('2999-11-09T12:00:00.000Z', findsOneWidget), ('2020-11-09T12:00:00.000Z', findsNothing)]) {
        await tester.pumpWidget(wrap(app, card(meta(until))));
        expect(find.textContaining('7일 허락하면', findRichText: true), warned, reason: until);
        expect(find.textContaining('다른 브랜치에도 통한다', findRichText: true), warned, reason: until);
        // 어디에서 통했는지는 기록이라 남는다.
        expect(find.byKey(const Key('perm-place')), findsOneWidget);
      }
    }
  });

  testWidgets('명령 카드: 7일이 아닌 답으로 끝나면 7일 줄이 없고, 못 읽은 명령의 경고는 남는다', (tester) async {
    for (final (chose, status) in const [('approve_once', 'approved_once'), ('approve_turn', 'granted'), ('deny', 'denied')]) {
      final ask = {'answeredWith': chose, 'answeredBy': 'me-1'};
      await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'owner-9', pr: {'status': status}, ask: ask))));
      expect(find.byKey(const Key('perm-line')), findsOneWidget);
      expect(find.textContaining('머지·push·배포도 포함돼.', findRichText: true), findsNothing, reason: chose);
      expect(find.textContaining('시킨 일에만 통한다', findRichText: true), findsNothing, reason: chose);
      await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'owner-9', week: false, noWeek: 'unread', runs: false, pr: {'status': status}, ask: ask))));
      expect(find.textContaining('명령을 다 읽지 못했다', findRichText: true), findsOneWidget, reason: chose);
      expect(find.textContaining('7일 허락 없음', findRichText: true), findsNothing, reason: chose);
    }
  });

  testWidgets('명령 카드: 무엇을 칸은 사람 말로, 답한 사람을 몰라도 지난 7일 허락은 끝났다고 말한다', (tester) async {
    Future<void> head(String until, String text, String cap, String lang) async {
      await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1', pr: {'status': 'granted', 'grantExpiresAt': until}, ask: {'answeredWith': 'approve_exact_7d', 'answeredBy': 'gone-1'})), lang: lang));
      expect(tester.widget<Text>(find.byKey(const Key('ask-head-m1'))).data, text);
      expect(find.descendant(of: find.byKey(const Key('perm-cap')), matching: find.text(cap)), findsOneWidget);
    }

    await head('2020-11-09T12:00:00.000Z', '7일 허락 끝남', '명령 실행', 'ko');
    await head('2020-11-09T12:00:00.000Z', '7-day allowance ended', 'Run a command', 'en');
    await head('2999-11-09T12:00:00.000Z', '7일 허락함', '명령 실행', 'ko');
  });

  testWidgets('무엇을 칸은 데스크톱과 같은 말이고, 모르는 값은 온 글자 그대로다', (tester) async {
    for (final (cap, ko, en) in const [
      ('tool', '명령·도구 쓰기', 'Use a command or tool'),
      ('merge', 'PR 머지', 'Merge a pull request'),
      ('bypass', '묻지 않고 실행', 'Run without asking'),
      ('later', 'later', 'later'),
    ]) {
      for (final (lang, text) in [('ko', ko), ('en', en)]) {
        await tester.pumpWidget(wrap(app, card(permMeta(pr: {'line': {..._line, 'cap': cap}})), lang: lang));
        expect(find.descendant(of: find.byKey(const Key('perm-cap')), matching: find.text(text)), findsOneWidget, reason: '$cap $lang');
      }
    }
  });

  testWidgets('명령 카드의 거울: 시킨 사람은 정할 수 있는 사람에게만', (tester) async {
    Map<String, Object?> m(String owner) => permMeta(
          options: [for (final o in ['approve_once', 'approve_turn', 'approve_exact_7d', 'deny']) {'id': o, 'label': o}],
          mirror: {
            'rootId': 'root1', 'neutral': false, 'kind': 'command', 'ownerAccountId': owner, 'askerAccountId': 'owner-9',
            'approval': {'week': true, 'noWeek': null, 'runsFileCode': true, 'byPrincipal': true},
            'line': {'cap': 'command', 'scope': 'npm run build', 'limits': <String, Object?>{}},
          },
        );
    await tester.pumpWidget(wrap(app, card(m('me-1'))));
    expect(find.byKey(const Key('perm-asker')), findsOneWidget);
    expect(find.textContaining('머지·push·배포도 포함돼.', findRichText: true), findsOneWidget);
    await tester.pumpWidget(wrap(app, card(m('someone'))));
    await tester.pump();
    expect(find.byKey(const Key('perm-asker')), findsNothing);
  });

  testWidgets('명령 카드의 거울: 7일로 끝나면 원본의 기한을 쓰고, 원본을 못 읽으면 끝났다고 말하지 않는다', (tester) async {
    const opts = ['approve_once', 'approve_turn', 'approve_exact_7d', 'deny'];
    const week = {'answeredWith': 'approve_exact_7d', 'answeredBy': 'me-1'};
    Map<String, Object?> mirror(bool neutral) => permMeta(
          ask: week,
          options: [for (final o in opts) {'id': o, 'label': o}],
          mirror: neutral
              ? {'rootId': 'root1', 'neutral': true}
              : {
                  'rootId': 'root1', 'neutral': false, 'kind': 'command', 'ownerAccountId': 'me-1', 'askerAccountId': 'owner-9',
                  'approval': {'week': true, 'noWeek': null, 'runsFileCode': true, 'byPrincipal': true},
                  'line': {'cap': 'command', 'scope': 'npm run build', 'limits': <String, Object?>{}},
                },
        );
    Future<String?> head(Map<String, Object?> meta, String id, {String lang = 'ko'}) async {
      await tester.pumpWidget(wrap(app, card(meta, id: id), lang: lang));
      await tester.pumpAndSettle();
      return tester.widget<Text>(find.byKey(Key('ask-head-$id'))).data;
    }

    // 원본을 못 읽음(404).
    expect(await head(mirror(false), 'x1'), '7일 허락함 · alice');
    expect(await head(mirror(false), 'x1', lang: 'en'), 'alice allowed this for 7 days');
    // 원본을 읽음 — 진짜 거울과, 원본 내용을 펼친 중립 거울.
    rootMeta = commandMeta(asker: 'owner-9', pr: {'status': 'granted', 'grantExpiresAt': '2999-11-09T12:00:00.000Z'}, ask: week);
    await tester.pumpWidget(const SizedBox());
    expect(await head(mirror(false), 'x2'), '11/09까지 허락함 · alice');
    expect(find.textContaining('7일 허락하면', findRichText: true), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    expect(await head(mirror(true), 'x3'), '11/09까지 허락함 · alice');
    // 기한이 정말 지났을 때만 「끝남」.
    rootMeta = commandMeta(asker: 'owner-9', pr: {'status': 'granted', 'grantExpiresAt': '2020-11-09T12:00:00.000Z'}, ask: week);
    await tester.pumpWidget(const SizedBox());
    expect(await head(mirror(false), 'x4'), '7일 허락 끝남 · alice');
    expect(find.textContaining('7일 허락하면', findRichText: true), findsNothing);
  });

  testWidgets('명령 카드: [이번 실행만 허락]의 결과는 단추와 같은 말', (tester) async {
    Future<void> head(Map<String, Object?> ask, String text, String lang) async {
      await tester.pumpWidget(wrap(app, card(commandMeta(asker: 'me-1', pr: {'status': 'granted'}, ask: ask)), lang: lang));
      expect(tester.widget<Text>(find.byKey(const Key('ask-head-m1'))).data, text);
    }

    await head({'answeredWith': 'approve_turn', 'answeredBy': 'me-1'}, '이번 실행만 허락함 · alice', 'ko');
    await head({'answeredWith': 'approve_turn', 'answeredBy': 'me-1'}, 'alice allowed it for this run only', 'en');
    await head({'answeredWith': 'approve_turn'}, '이번 실행만 허락함', 'ko');
  });

  test('거울: 위임장이 없어도 서버가 채운 ownerAccountId 로 정할 사람을 안다', () {
    final g = PermissionCardInfo.read(permMeta(mirror: {'rootId': 'root1', 'neutral': false, 'kind': 'command', 'line': _line, 'ownerAccountId': 'owner-x'}))!;
    expect(g.ownerId, 'owner-x');
    final old = PermissionCardInfo.read(permMeta(mirror: {'rootId': 'root1', 'neutral': false, 'kind': 'command', 'line': _line}))!;
    expect(old.ownerId, isNull);
  });

  testWidgets('H4: 경고는 줄 상자 안에 문장으로 — 위험한 것부터, 모르는 코드는 버린다', (tester) async {
    await tester.pumpWidget(wrap(app, card(permMeta(pr: {'warnings': ['uses_github_account', 'short_prefix', 'bogus']}))));
    expect(find.byKey(const Key('perm-warning-short_prefix')), findsOneWidget);
    expect(find.byKey(const Key('perm-warning-uses_github_account')), findsOneWidget);
    expect(find.byKey(const Key('perm-warning-bogus')), findsNothing);
    double dy(String k) => tester.getTopLeft(find.byKey(Key('perm-warning-$k'))).dy;
    expect(dy('short_prefix') < dy('uses_github_account'), isTrue);
    expect(find.textContaining('GitHub 계정으로 돈다', findRichText: true), findsOneWidget);
  });

  testWidgets('판정 모름(unclassified) 경고도 문장으로 — 원격 변경 다음', (tester) async {
    await tester.pumpWidget(wrap(app, card(permMeta(pr: {'warnings': ['unclassified', 'mutates_remote']}))));
    double dy(String k) => tester.getTopLeft(find.byKey(Key('perm-warning-$k'))).dy;
    expect(dy('mutates_remote') < dy('unclassified'), isTrue);
    expect(find.textContaining('무엇을 하는지 판정하지 못했다', findRichText: true), findsOneWidget);
  });

  test('H4: 본문에서 서버 경고 줄(bodyWarningLine)도 뺀다', () {
    const tl = '명령 허용 `Bash(gh pr list)`';
    const wl = '⚠ GitHub 계정으로 돈다';
    const body = '권한 요청 · @ag\n$tl\n$wl\n이유: 확인';
    expect(permissionCardBody(body, permMeta(pr: {'bodyTargetLine': tl, 'bodyWarningLine': wl})), '권한 요청 · @ag\n이유: 확인');
  });

  testWidgets('열린 카드: 칩 · 줄 · 세로 44pt 선택지 · 거절은 글자 버튼', (tester) async {
    await tester.pumpWidget(wrap(app, card(permMeta())));
    expect(find.text('🔑 M2.7 전환 · 10-21'), findsOneWidget);
    expect(find.byKey(const Key('perm-cap')), findsOneWidget);
    expect(find.text('repo:acme/rebelro'), findsOneWidget);
    expect(find.text('7일'), findsOneWidget);
    // 줄 상자는 주 버튼 [이 위임장 동안]의 한도만 — [이번 한 번]의 PR·head 는 싣지 않는다.
    expect(find.text('PR #404'), findsNothing);
    expect(find.text('head 7b7dd25'), findsNothing);
    final primary = find.byKey(const Key('ask-option-m1-approve_mandate'));
    final once = find.byKey(const Key('ask-option-m1-approve_once'));
    final deny = find.byKey(const Key('ask-option-m1-deny'));
    expect(tester.widget(primary), isA<FilledButton>());
    expect(tester.widget(once), isA<OutlinedButton>());
    expect(tester.widget(deny), isA<TextButton>());
    expect(find.text('이번 한 번 (PR #404)'), findsOneWidget);
    for (final f in [primary, once, deny]) {
      expect(tester.getSize(f).height, greaterThanOrEqualTo(44));
    }
    expect(tester.getTopLeft(once).dy, greaterThan(tester.getTopLeft(primary).dy));
    expect(tester.getTopLeft(deny).dy, greaterThan(tester.getTopLeft(once).dy));
  });

  testWidgets('t1: 서버가 실으면 [이번 턴만]이 보조 버튼으로 — 주 버튼 다음, 44pt', (tester) async {
    await tester.pumpWidget(wrap(app, card(permMeta(pr: {'once': null}, options: [
      {'id': 'approve_mandate', 'label': '이 위임장 동안'},
      {'id': 'approve_turn', 'label': '이번 턴만'},
      {'id': 'deny', 'label': '거절'},
    ]))));
    final primary = find.byKey(const Key('ask-option-m1-approve_mandate'));
    final turn = find.byKey(const Key('ask-option-m1-approve_turn'));
    expect(tester.widget(primary), isA<FilledButton>());
    expect(tester.widget(turn), isA<OutlinedButton>());
    expect(find.text('이번 턴만'), findsOneWidget);
    expect(tester.getSize(turn).height, greaterThanOrEqualTo(44));
    expect(tester.getTopLeft(turn).dy, greaterThan(tester.getTopLeft(primary).dy));
    // 열린 카드의 줄 상자는 주 버튼 한도만 — 「이 턴 끝까지」가 섞이지 않는다.
    expect(find.text('이 턴 끝까지'), findsNothing);
  });

  testWidgets('이번 한 번은 gh 계정 없이 approve_once 를 보낸다', (tester) async {
    await tester.pumpWidget(wrap(app, card(permMeta())));
    await tester.tap(find.byKey(const Key('ask-option-m1-approve_once')));
    await tester.pumpAndSettle();
    expect(calls.where((c) => c.contains('approve_once')), isNotEmpty);
    expect(calls.where((c) => c.contains('ghUser')), isEmpty);
  });

  testWidgets('위임 없는 턴: [이 스레드로 위임장 만들고 더하기]', (tester) async {
    await tester.pumpWidget(wrap(
        app,
        card(permMeta(pr: {'mandate': null, 'once': null}, options: [
          {'id': 'approve_new_mandate', 'label': 'x'},
          {'id': 'deny', 'label': '거절'},
        ]))));
    expect(tester.widget(find.byKey(const Key('ask-option-m1-approve_new_mandate'))), isA<FilledButton>());
    expect(find.text('이 스레드로 위임장 만들고 더하기'), findsOneWidget);
    expect(find.byKey(const Key('ask-option-m1-approve_once')), findsNothing);
  });

  testWidgets('이름 없는 칩: 🔑 위임장 · @소유자 · MM-DD 시작', (tester) async {
    await tester.pumpWidget(wrap(app, card(permMeta(pr: {'mandate': {..._mandate, 'name': ''}}))));
    expect(find.text('🔑 위임장 · @alice · 10-21 시작'), findsOneWidget);
  });

  test('ghUserUsed: 카드와 원본을 보는 거울에서 읽는다', () {
    expect(PermissionCardInfo.read({'permissionRequest': {'status': 'approved_once', 'ghUserUsed': 'picked'}})!.ghUserUsed, 'picked');
    expect(PermissionCardInfo.read({'permissionMirror': {'rootId': 'r', 'neutral': false, 'ghUserUsed': 'picked'}})!.ghUserUsed, 'picked');
    expect(PermissionCardInfo.read({'permissionMirror': {'rootId': 'r', 'neutral': true, 'ghUserUsed': 'picked'}})!.ghUserUsed, isNull);
  });

  testWidgets('끝난 상태들', (tester) async {
    Future<void> expectState(Map<String, Object?> pr, String text, {Map<String, Object?> ask = const {}}) async {
      await tester.pumpWidget(wrap(app, card(permMeta(pr: pr, ask: ask))));
      await tester.pump(const Duration(milliseconds: 20));
      await tester.pump(const Duration(milliseconds: 20));
      expect(find.textContaining(text), findsWidgets, reason: text);
      expect(find.byKey(const Key('ask-option-m1-approve_mandate')), findsNothing);
    }

    await expectState({'status': 'granted'}, '위임장에 더함', ask: {'answeredWith': 'approve_mandate'});
    await expectState({'status': 'approved_once', 'approvedOnce': {'ghUser': 'octo'}}, '이번 한 번 승인함 · gh octo', ask: {'answeredWith': 'approve_once'});
    // 끝난 카드는 고른 선택지의 한도 — [이번 한 번]이면 PR·head 가 남는다.
    expect(find.text('PR #404'), findsOneWidget);
    expect(find.text('head 7b7dd25'), findsOneWidget);
    expect(find.text('7일'), findsNothing);
    await expectState({'status': 'approved_once'}, '이번 한 번 승인함', ask: {'answeredWith': 'approve_once'});
    await expectState({'status': 'denied'}, '거절함', ask: {'answeredWith': 'deny'});
    await expectState({'status': 'expired'}, '만료됨 · 에이전트가 다시 청해야 한다', ask: {'closedAt': '2026-10-21T06:00:00Z', 'closedReason': 'expired'});
    await expectState({'status': 'superseded', 'supersededByMessageId': 'm9'}, '새 카드로 바뀜',
        ask: {'closedAt': '2026-10-21T06:00:00Z', 'closedReason': 'superseded'});
    expect(find.byKey(const Key('perm-open-new-m1')), findsOneWidget);
    await expectState({'mandate': {..._mandate, 'endedAt': '2026-10-22T00:00:00Z'}}, '위임장이 끝남');
    await expectState({'status': 'granted', 'decidedVia': {'kind': 'chat', 'messageId': 'x'}}, '위임장에 더함 · 글로 답함',
        ask: {'answeredWith': 'approve_mandate'});
    await expectState({'ownerAccountId': 'someone-else'}, '이 에이전트를 부를 수 있는 사람이 정한다');
    expect(find.byKey(const Key('ask-option-m1-deny')), findsNothing);
  });

  testWidgets('r5: 답한 카드 머리는 결과 — 누가 무엇을 했나(ko·en), 글로 답함·gh 덧말은 남는다', (tester) async {
    Future<void> head(Map<String, Object?> pr, String chose, String text, {String lang = 'ko'}) async {
      await tester.pumpWidget(wrap(app, card(permMeta(pr: pr, ask: {'answeredWith': chose, 'answeredBy': 'me-1'})), lang: lang));
      final shown = tester.widget<Text>(find.byKey(const Key('ask-head-m1'))).data;
      expect(shown, text);
    }

    await head({'status': 'denied'}, 'deny', '거절함 · alice');
    await head({'status': 'granted'}, 'approve_mandate', '이 위임장에 더함 · alice');
    await head({'status': 'granted'}, 'approve_new_mandate', '위임장을 만들고 더함 · alice');
    await head({'status': 'approved_once', 'approvedOnce': {'ghUser': 'octo'}}, 'approve_once', '이번 한 번 허락함 · alice · gh octo');
    await head({'status': 'denied', 'decidedVia': {'kind': 'chat', 'messageId': 'x'}}, 'deny', '거절함 · alice · 글로 답함');
    await head({'status': 'denied'}, 'deny', 'alice denied', lang: 'en');
    await head({'status': 'granted'}, 'approve_mandate', 'alice added this to the mandate', lang: 'en');
    await head({'status': 'approved_once'}, 'approve_once', 'alice allowed it once', lang: 'en');
    await head({'status': 'granted'}, 'approve_new_mandate', 'alice started a mandate and added this', lang: 'en');
    // S2: 위임장을 못 세워 7일로 다시 한 카드 — 줄(lineId)이 없고 7일 기한만 있으면 「7일 허락함」.
    // #1713 nit 1: 기한을 쓴다 — 살아 있으면 「MM/DD까지 허락함」, 지났으면 「7일 허락 끝남」.
    await head({'status': 'granted', 'grantExpiresAt': '2999-11-09T12:00:00.000Z'}, 'approve_new_mandate', '11/09까지 허락함 · alice');
    await head({'status': 'granted', 'grantExpiresAt': '2999-11-09T12:00:00.000Z'}, 'approve_new_mandate', 'alice allowed this until 11/09', lang: 'en');
    await head({'status': 'granted', 'grantExpiresAt': '2020-11-09T12:00:00.000Z'}, 'approve_new_mandate', '7일 허락 끝남 · alice');
    // t1: 「이번 턴만」 결과 머리.
    await head({'status': 'granted', 'lineId': 'l-t1'}, 'approve_turn', '이번 턴만 허락함 · alice');
    await head({'status': 'granted', 'lineId': 'l-t1'}, 'approve_turn', 'alice allowed it for this turn', lang: 'en');
    await head({'status': 'granted', 'grantExpiresAt': '2026-11-09T00:00:00.000Z', 'lineId': 'l1'}, 'approve_new_mandate', '위임장을 만들고 더함 · alice');
    expect(stringsFor('ko').permResultDenied('재빈'), '거절함 · 재빈');
    expect(stringsFor('ko').permResultDenied('나비'), '거절함 · 나비');
  });

  testWidgets('진짜 거울은 같은 카드, 원본을 못 보면 중립 거울은 중립 한 줄만', (tester) async {
    await tester.pumpWidget(wrap(
        app,
        card(permMeta(mirror: {
          'rootId': 'root1',
          'neutral': false,
          'kind': 'merge',
          'line': _line,
          'mandate': _mandate,
          'once': {'number': 404, 'headSha': '7b7dd25aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'reason': 'not_granted'},
        }))));
    expect(find.text('🔑 M2.7 전환 · 10-21'), findsOneWidget);
    expect(find.byKey(const Key('ask-option-m1-approve_mandate')), findsOneWidget);
    expect(find.byKey(const Key('ask-option-m1-approve_once')), findsOneWidget);
    expect(find.byKey(const Key('perm-open-original-m1')), findsOneWidget);

    await tester.pumpWidget(wrap(app, card(permMeta(mirror: {'rootId': 'root1', 'neutral': true}))));
    expect(find.byKey(const Key('perm-neutral-m1')), findsOneWidget);
    // 원본을 못 보는 사람에게는 눌러도 열리지 않는 막다른 길을 두지 않는다.
    expect(find.byKey(const Key('perm-open-original-m1')), findsNothing);
    expect(find.byKey(const Key('perm-mandate-chip')), findsNothing);
    expect(find.byKey(const Key('ask-option-m1-approve_mandate')), findsNothing);
  });

  testWidgets('소유자 확인 카드의 중립 거울: 원본을 볼 수 있으면 안내와 「원래 카드 열기」, 단추는 없다', (tester) async {
    await tester.pumpWidget(wrap(app, card(permMeta(mirror: {'rootId': 'root-owner', 'neutral': true}))));
    await tester.pumpAndSettle();
    expect(find.text('권한 요청 · bob'), findsOneWidget);
    expect(find.text('원래 카드가 있는 채널에서 내용을 확인하고 정해 주세요.'), findsOneWidget);
    expect(find.text('원래 카드 열기'), findsOneWidget);
    expect(find.byKey(const Key('ask-option-m1-deny')), findsNothing);
  });

  testWidgets('끝난 중립 거울은 상태를 적고, 정하라는 안내는 없다', (tester) async {
    const closed = '2026-10-21T05:41:00Z';
    for (final (n, root, ask, want) in [
      (1, 'root-owner', {'answeredWith': 'deny', 'answeredBy': 'me-1'}, '정해졌다'),
      (2, 'root-owner', {'closedAt': closed, 'closedReason': 'expired'}, '만료됨 · 에이전트가 다시 청해야 한다'),
      (3, 'root-owner', {'closedAt': closed, 'closedReason': 'superseded'}, '새 카드로 바뀜'),
      (4, 'root-owner', {'closedAt': closed, 'closedReason': 'replied'}, '글로 답했다'),
      (5, 'root1', {'answeredWith': 'deny', 'answeredBy': 'me-1'}, '정해졌다'),
    ]) {
      await tester.pumpWidget(wrap(app, card(permMeta(ask: ask, mirror: {'rootId': root, 'neutral': true}), id: 'e$n')));
      await tester.pumpAndSettle();
      expect(tester.widget<Text>(find.byKey(Key('perm-neutral-ended-e$n'))).data, want);
      expect(find.byKey(Key('perm-neutral-decide-e$n')), findsNothing);
      expect(find.byKey(Key('perm-open-original-e$n')), root == 'root-owner' ? findsOneWidget : findsNothing);
    }
    await tester.pumpWidget(wrap(app, card(permMeta(mirror: {'rootId': 'root-owner', 'neutral': true}), id: 'e9')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('perm-neutral-ended-e9')), findsNothing);
    expect(find.byKey(const Key('perm-neutral-decide-e9')), findsOneWidget);
  });

  testWidgets('영어', (tester) async {
    await tester.pumpWidget(wrap(app, card(permMeta()), lang: 'en'));
    expect(find.text('For this mandate'), findsOneWidget);
    expect(find.text('Just this once (PR #404)'), findsOneWidget);
    expect(find.text('Deny'), findsOneWidget);
  });

  testWidgets('소유자를 모르면 버튼 없이 읽기 전용', (tester) async {
    await tester.pumpWidget(wrap(app, card(permMeta(pr: {'ownerAccountId': null, 'mandate': null}))));
    await tester.pump(const Duration(milliseconds: 20));
    await tester.pump(const Duration(milliseconds: 20));
    expect(find.byKey(const Key('perm-readonly-m1')), findsOneWidget);
    expect(find.byKey(const Key('ask-option-m1-approve_mandate')), findsNothing);
    expect(find.byKey(const Key('ask-option-m1-deny')), findsNothing);
  });

  testWidgets('r3: 줄 카드 머리는 i18n 키 — 서버의 ask.prompt 는 다시 그리지 않는다(ko·en·위임 없음)', (tester) async {
    final meta = permMeta(ask: {'prompt': '권한을 줄까?'});
    await tester.pumpWidget(wrap(app, card(meta)));
    expect(find.text('위임장에 줄을 더할까? · alice 차례'), findsOneWidget);
    expect(find.text('권한을 줄까?'), findsNothing);
    await tester.pumpWidget(wrap(app, card(meta), lang: 'en'));
    await tester.pump();
    expect(find.text("Add a line to the mandate? · alice's turn"), findsOneWidget);
    expect(find.text('권한을 줄까?'), findsNothing);
    await tester.pumpWidget(wrap(
        app,
        card(permMeta(pr: {'mandate': null, 'once': null}, ask: {'prompt': '권한을 줄까?'}, options: [
          {'id': 'approve_new_mandate', 'label': 'x'},
          {'id': 'deny', 'label': '거절'},
        ])),
        lang: 'en'));
    await tester.pump();
    // r5(designer nit): 새 위임장 머리도 소유자를 알면 「· {owner} 차례」.
    expect(find.text("Start a mandate and add this line? · alice's turn"), findsOneWidget);
    expect(find.text('권한을 줄까?'), findsNothing);
  });

  test('r5(designer F1): 줄 상자를 그리면 본문에서 서버가 쓴 대상 줄(bodyTargetLine) 하나만 뺀다', () {
    const tl = '머지 `acme/rebelro`';
    const body = '권한 요청 · @ag\n$tl\n이유: 확인';
    expect(permissionCardBody(body, permMeta(pr: {'bodyTargetLine': tl})), '권한 요청 · @ag\n이유: 확인');
    // 옛 카드(칸 없음)·줄 없음·중립 거울·밀려난 카드(줄 상자 안 그림)·ask 없음은 그대로.
    expect(permissionCardBody(body, permMeta()), body);
    expect(permissionCardBody(body, permMeta(pr: {'bodyTargetLine': tl, 'line': null})), body);
    expect(permissionCardBody(body, permMeta(mirror: {'rootId': 'root1', 'neutral': true, 'bodyTargetLine': tl})), '');
    expect(permissionCardBody(body, permMeta(pr: {'bodyTargetLine': tl, 'status': 'superseded'})), body);
    final noAsk = Map<String, Object?>.of(permMeta(pr: {'bodyTargetLine': tl}))..remove('ask');
    expect(permissionCardBody(body, noAsk), body);
    // 진짜 거울도 같은 칸을 읽는다.
    expect(
        permissionCardBody(body, permMeta(mirror: {'rootId': 'root1', 'neutral': false, 'kind': 'merge', 'line': _line, 'bodyTargetLine': tl})),
        '권한 요청 · @ag\n이유: 확인');
  });

  group('P4: 누가 정하나는 서버 decide-check 로', () {
    tearDown(() => decideCheck = null);

    Map<String, Object?> other() => permMeta(pr: {'ownerAccountId': 'owner-9', 'mandate': null});

    testWidgets('소유자가 아니어도 정할 수 있으면 버튼 + 「· 네가 정할 수 있다」, 범위 줄 없음', (tester) async {
      decideCheck = {'viewerCanDecide': true, 'asOwner': false, 'decideScope': 'community', 'ownerAccountId': 'owner-9'};
      await tester.pumpWidget(wrap(app, card(other())));
      await tester.pumpAndSettle();
      expect(find.byKey(const Key('ask-option-m1-approve_mandate')), findsOneWidget);
      expect(find.byKey(const Key('ask-option-m1-deny')), findsOneWidget);
      expect(find.byKey(const Key('perm-readonly-m1')), findsNothing);
      expect(find.text('위임장에 줄을 더할까? · 네가 정할 수 있다'), findsOneWidget);
      expect(find.textContaining('책임자 아님'), findsNothing);
    });

    testWidgets('정할 수 없으면 버튼 없이 범위별 한 줄, 머리 꼬리 없음(ko·en)', (tester) async {
      for (final (scope, ko, en) in [
        ('owner', '책임자 @bob 이 정한다', 'Owner @bob decides'),
        ('list', '@bob 또는 명단의 사람이 정한다', '@bob or people on the list decide'),
        ('channel', '@bob 또는 이 채널 멤버가 정한다', '@bob or members of this channel decide'),
        ('community', '@bob 또는 이 커뮤니티 사람이 정한다', '@bob or anyone in this community decides'),
        ('switchOff', '책임자 @bob 이 정한다 · 사용자 승인이 꺼져 있다', 'Owner @bob decides · user approval is off'),
      ]) {
        decideCheck = {'viewerCanDecide': false, 'asOwner': false, 'decideScope': scope, 'ownerAccountId': 'owner-9'};
        addTearDown(() => decideCheck = null);
        app.decideChecks['ag1:c1:r1'] = DecideCheck.fromJson(decideCheck!);
        await tester.pumpWidget(wrap(app, card(other())));
        await tester.pump();
        expect(tester.widget<Text>(find.byKey(const Key('perm-readonly-m1'))).data, ko, reason: scope);
        expect(find.byKey(const Key('ask-option-m1-approve_mandate')), findsNothing);
        expect(find.text('위임장에 줄을 더할까?'), findsOneWidget);
        await tester.pumpWidget(wrap(app, card(other()), lang: 'en'));
        await tester.pump();
        expect(tester.widget<Text>(find.byKey(const Key('perm-readonly-m1'))).data, en, reason: scope);
      }
    });

    testWidgets('n1: 소유자 이름을 모르면 범위를 아는 만큼만 한 줄(ko·en)', (tester) async {
      Map<String, Object?> ghost() => permMeta(pr: {'ownerAccountId': 'ghost', 'mandate': null});
      for (final (scope, ko, en) in [
        ('owner', '책임자가 정한다', 'The owner decides'),
        ('switchOff', '책임자가 정한다 · 사용자 승인이 꺼져 있다', 'The owner decides · user approval is off'),
        ('list', '책임자 또는 명단의 사람이 정한다', 'The owner or people on the list decide'),
        ('channel', '책임자 또는 이 채널 멤버가 정한다', 'The owner or members of this channel decide'),
        ('community', '책임자 또는 이 커뮤니티 사람이 정한다', 'The owner or anyone in this community decides'),
      ]) {
        decideCheck = {'viewerCanDecide': false, 'asOwner': false, 'decideScope': scope, 'ownerAccountId': 'ghost'};
        addTearDown(() => decideCheck = null);
        app.decideChecks['ag1:c1:r1'] = DecideCheck.fromJson(decideCheck!);
        await tester.pumpWidget(wrap(app, card(ghost())));
        await tester.pump();
        expect(tester.widget<Text>(find.byKey(const Key('perm-readonly-m1'))).data, ko, reason: scope);
        await tester.pumpWidget(wrap(app, card(ghost()), lang: 'en'));
        await tester.pump();
        expect(tester.widget<Text>(find.byKey(const Key('perm-readonly-m1'))).data, en, reason: scope);
      }
    });

    testWidgets('n2: decide-check 가 실패하면 그 키를 지워 다음 그릴 때 다시 묻는다', (tester) async {
      decideCheck = null; // 404 — 실패
      app.decideChecks.remove('ag1:c1');
      expect(app.decideCheckFor('ag1', 'c1'), isNull);
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
      decideCheck = {'viewerCanDecide': true, 'asOwner': false, 'decideScope': 'community', 'ownerAccountId': 'owner-9'};
      expect(app.decideCheckFor('ag1', 'c1'), isNull);
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
      expect(app.decideCheckFor('ag1', 'c1')?.viewerCanDecide, isTrue);
    });

    testWidgets('소유자라도 서버가 정할 수 없다고 하면 버튼을 그리지 않는다(화면이 다시 판정하지 않는다)', (tester) async {
      app.decideChecks['ag1:c1:r1'] = const DecideCheck(viewerCanDecide: false, asOwner: false, decideScope: 'owner', ownerAccountId: 'me-1');
      await tester.pumpWidget(wrap(app, card(permMeta())));
      await tester.pump();
      expect(find.byKey(const Key('ask-option-m1-approve_mandate')), findsNothing);
      expect(find.byKey(const Key('perm-readonly-m1')), findsOneWidget);
    });
  });

  group('일에 더하는 머지 카드', () {
    tearDown(() {
      cardWork = null;
      decideCheck = null;
    });
    const add = Key('ask-option-m1-approve_work');
    const once = Key('ask-option-m1-approve_once');
    const deny = Key('ask-option-m1-deny');
    const line = {
      'cap': 'merge',
      'scope': 'repo:acme/rebelro',
      'limits': {
        'approve_work': {'untilMs': 604800000},
        'approve_once': {'uses': 1, 'pr': 404, 'head': '7b7dd25aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'},
      },
    };
    const options = [
      {'id': 'approve_work', 'label': 'x'},
      {'id': 'deny', 'label': '거절'},
    ];
    Map<String, Object?> meta({Map<String, Object?> pr = const {}, Map<String, Object?> ask = const {}}) =>
        permMeta(options: options, ask: ask, pr: {'mandate': null, 'work': <String, Object?>{}, 'line': line, ...pr});
    Map<String, Object?> work([Map<String, Object?> o = const {}]) =>
        {'visible': true, 'canAdd': true, 'why': null, 'name': '배포 정리', 'messageId': 'root-1', 'open': true, ...o};
    const hidden = {'visible': false, 'canAdd': false, 'why': null, 'name': null, 'messageId': null, 'open': null};
    bool enabled(WidgetTester tester, Key k) => tester.widget<ButtonStyleButton>(find.byKey(k)).onPressed != null;

    testWidgets('답을 받기 전에는 허락이 잠기고, 받은 뒤 더하면 approve_work 를 보낸다', (tester) async {
      final app = (await tester.runAsync(_open))!;
      final answer = Completer<Map<String, Object?>>();
      cardWork = () => answer.future;
      await tester.pumpWidget(wrap(app, card(meta())));
      expect(find.text('어느 일인지 확인하는 중'), findsOneWidget);
      expect([enabled(tester, add), enabled(tester, once), enabled(tester, deny)], [false, false, true]);
      final at = tester.getTopLeft(find.byKey(add)).dx;
      answer.complete(work());
      await tester.pumpAndSettle();
      expect(find.text('배포 정리'), findsOneWidget);
      expect(tester.getTopLeft(find.byKey(add)).dx, at);
      expect(find.text('최대 7일. 그 스레드의 위임장이 끝나면 같이 끝난다'), findsOneWidget);
      expect(find.textContaining('이 일이 시작된 스레드에서 내가 시켰거나'), findsOneWidget);
      calls.clear();
      await tester.tap(find.byKey(add));
      await tester.pumpAndSettle();
      expect(calls.single, contains('approve_work'));
    });

    testWidgets('못 받으면 더하기만 잠근 채 첫 자리에 두고 다시 묻는다', (tester) async {
      final app = (await tester.runAsync(_open))!;
      cardWork = () async => throw StateError('x');
      await tester.pumpWidget(wrap(app, card(meta())));
      await tester.pumpAndSettle();
      expect([enabled(tester, add), enabled(tester, once)], [false, true]);
      expect(tester.getTopLeft(find.byKey(add)).dy, lessThan(tester.getTopLeft(find.byKey(once)).dy));
      cardWork = () async => work();
      await tester.tap(find.byKey(const Key('perm-work-retry')));
      await tester.pumpAndSettle();
      expect([enabled(tester, add), enabled(tester, once)], [true, true]);
    });

    testWidgets('볼 수 없거나 시키지 않은 사람에게는 더하기가 없고 까닭을 적는다', (tester) async {
      final app = (await tester.runAsync(_open))!;
      for (final (answer, text) in [
        (hidden, '볼 수 없는 채널의 일이라 더할 수 없다'),
        (work({'canAdd': false, 'why': 'not_requester'}), '이 일을 시킨 사람만 더할 수 있다'),
      ]) {
        cardWork = () async => answer;
        await tester.pumpWidget(const SizedBox());
        await tester.pumpWidget(wrap(app, card(meta())));
        await tester.pumpAndSettle();
        expect(find.text(text), findsOneWidget);
        expect(find.byKey(add), findsNothing);
        expect(find.byKey(once), findsOneWidget);
        expect(find.byKey(const Key('perm-work-applies')), findsNothing);
      }
      // [거절]만 남으면 다음 길을 적고 「네가 정할 수 있다」고 하지 않는다.
      await tester.pumpWidget(const SizedBox());
      await tester.pumpWidget(wrap(app, card(meta(pr: {'once': null}))));
      await tester.pumpAndSettle();
      expect(find.byKey(const Key('perm-work-deny-only')), findsOneWidget);
      expect(find.text('허락 요청'), findsOneWidget);
    });

    testWidgets('누가 쓰는 허락인지 적는다', (tester) async {
      final app = (await tester.runAsync(_open))!;
      final ask = {'answeredWith': 'approve_work', 'answeredBy': 'me-1'};
      Map<String, Object?> added(bool all) => meta(ask: ask, pr: {'status': 'granted', 'decidedBy': 'me-1', 'work': {'everyone': all}});
      for (final (answer, m, all) in [
        (work({'everyone': true}), meta(), true),
        (work(), meta(), false),
        (hidden, added(true), true),
        (work({'everyone': true}), added(false), false),
      ]) {
        cardWork = () async => answer;
        await tester.pumpWidget(const SizedBox());
        await tester.pumpWidget(wrap(app, card(m)));
        await tester.pumpAndSettle();
        expect(find.byKey(const Key('perm-work-applies')), findsOneWidget);
        expect(find.textContaining('다른 스레드로 넘겨받은 에이전트도 쓴다'), all ? findsOneWidget : findsNothing);
      }
    });

    testWidgets('끝난 카드와 뺀 카드', (tester) async {
      final app = (await tester.runAsync(_open))!;
      cardWork = () async => work({'canAdd': false, 'why': 'not_pending'});
      final ask = {'answeredWith': 'approve_work', 'answeredBy': 'me-1'};
      await tester.pumpWidget(wrap(app, card(meta(ask: ask, pr: {'status': 'granted', 'decidedBy': 'me-1'}))));
      await tester.pumpAndSettle();
      expect(find.textContaining('이 일의 스레드에 더함 · '), findsOneWidget);
      expect(find.byKey(const Key('perm-work-applies')), findsOneWidget);
      const remove = Key('perm-work-remove-m1');
      // 서버가 뺄 수 있다고 하지 않은 주인에게는 아무 말도 하지 않는다.
      expect(find.byKey(remove), findsNothing);
      for (final (answer, owner, text) in [
        ({...hidden, 'canRevoke': true}, 'me-1', '허락 빼기는 데스크톱 앱에서 한다'),
        (work({'canAdd': false, 'why': 'not_pending'}), 'other', '빼는 것은 에이전트 주인만 할 수 있다'),
      ]) {
        cardWork = () async => answer;
        await tester.pumpWidget(const SizedBox());
        await tester.pumpWidget(wrap(app, card(meta(ask: ask, pr: {'status': 'granted', 'decidedBy': 'me-1', 'ownerAccountId': owner}))));
        await tester.pumpAndSettle();
        expect(tester.widget<Text>(find.byKey(remove)).data, text);
      }
      await tester.pumpWidget(const SizedBox());
      await tester.pumpWidget(wrap(app, card(meta(ask: ask, pr: {'status': 'granted', 'lineRevokedAt': '2026-12-26T00:00:00Z'}))));
      await tester.pumpAndSettle();
      expect(find.text('이 카드로 더한 허락을 뺐다'), findsOneWidget);
      expect(find.byKey(remove), findsNothing);
    });

    testWidgets('켜기 전에 선 머지 카드에는 [이번 한 번]과 까닭만 남는다', (tester) async {
      final app = (await tester.runAsync(_open))!;
      final on = {'viewerCanDecide': true, 'asOwner': true, 'decideScope': 'owner', 'ownerAccountId': 'me-1'};
      app.decideChecks['ag1:c1:r1'] = DecideCheck.fromJson({...on, 'mergeByWork': true});
      await tester.pumpWidget(wrap(app, card(permMeta(pr: {'channelId': 'c1'}))));
      await tester.pumpAndSettle();
      expect(find.byKey(const Key('ask-option-m1-approve_mandate')), findsNothing);
      expect(find.byKey(once), findsOneWidget);
      expect(find.byKey(const Key('perm-merge-note-m1')), findsOneWidget);
      app.decideChecks['ag1:c1:r1'] = DecideCheck.fromJson(on);
      await tester.pumpWidget(const SizedBox());
      await tester.pumpWidget(wrap(app, card(permMeta(pr: {'channelId': 'c1'}))));
      await tester.pumpAndSettle();
      expect(find.byKey(const Key('ask-option-m1-approve_mandate')), findsOneWidget);
      expect(find.byKey(const Key('perm-merge-note-m1')), findsNothing);
    });
  });
}
