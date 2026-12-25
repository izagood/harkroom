import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/thread_title.dart';
import 'package:harkroom/api/ws.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/mention/render.dart';
import 'package:harkroom/screens/thread_title_sheet.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

const _root = '00000000-0000-4000-8000-000000000001';

Map<String, Object?> _rootRow({Object? title, bool withTitle = false, bool listRow = true}) => {
      'id': _root,
      'seq': 10,
      'channelId': 'c1',
      'threadRootId': null,
      'authorId': 'me-1',
      'body': '@builder 이거 봐 줘',
      'kind': 'user',
      'meta': <String, Object?>{},
      'createdAt': '2026-11-04T00:00:00.000Z',
      'reactions': <Object?>[],
      'attachments': <Object?>[],
      'replyCount': 2,
      if (listRow) 'planProgress': null,
      if (withTitle) 'threadTitle': title,
    };

http.Response _json(Object? body, [int status = 200]) =>
    http.Response(jsonEncode(body), status, headers: {'content-type': 'application/json; charset=utf-8'});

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

class _Server {
  Map<String, Object?> root = _rootRow(withTitle: true, title: {'agent': '썸네일 크기 정하기', 'manual': null});
  final titleCalls = <(String, Object?)>[];
  http.Response Function(String method, Object? body) titleAnswer = (m, b) => _json({
        'ok': true,
        'title': m == 'DELETE' || (b as Map)['title'] == '' ? {'agent': '썸네일 크기 정하기', 'manual': null} : {'agent': '썸네일 크기 정하기', 'manual': b['title']},
        'changed': true,
      });

  MockClient client() => MockClient((req) async {
        final path = req.url.path;
        if (path == '/threads/$_root/title') {
          final body = req.body.isEmpty ? null : jsonDecode(req.body);
          titleCalls.add((req.method, body));
          return titleAnswer(req.method, body);
        }
        if (path == '/auth/me') {
          return _json({'id': 'me-1', 'handle': 'me', 'displayName': 'Me', 'isAgent': false, 'isAdmin': false, 'mustChangePassword': false, 'avatarAttachmentId': null});
        }
        if (path == '/channels') return _json({'channels': [{'id': 'c1', 'name': 'general', 'type': 'public'}]});
        if (path == '/ws-ticket') return _json({'ticket': 'tk'});
        if (path.endsWith('/messages')) return _json({'messages': [root], 'hasMore': false});
        if (path == '/accounts') return _json({'accounts': <Object?>[]});
        if (path.contains('/agent-models') || path.contains('/auto-mentions')) return _json({'agentModels': <Object?>[], 'autoMentions': <Object?>[]});
        if (path == '/reads') return _json({'reads': <Object?>[]});
        if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
        return _json({'messages': <Object?>[], 'hasMore': false});
      });
}

Future<(AppState, _Sock)> _boot(_Server s) async {
  final sock = _Sock();
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
        ],
      }),
    ),
    apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: s.client()),
    connector: (_) async => sock,
  );
  await app.boot();
  await app.openChannel('c1');
  return (app, sock);
}

void _emit(_Sock s, Map<String, Object?> e) => s.c.add(jsonEncode(e));

Future<void> _tick() => Future<void>.delayed(const Duration(milliseconds: 5));

void main() {
  group('규칙 제목', () {
    test('앞머리 @이름·harkroom 링크·굵게·코드 표를 걷는다', () {
      expect(ruleThreadTitle('@builder harkroom://message/abc 이거 봐 줘'), '이거 봐 줘');
      expect(ruleThreadTitle('@a @b, 썸네일 **크기** `정하기`'), '썸네일 크기 정하기');
      expect(ruleThreadTitle('[이 글](harkroom://message/abc) 다시 보기'), '이 글 다시 보기');
    });

    test('줄 머리 표 — `# ` 만 머리표다(`#채널` 은 남는다)', () {
      expect(ruleThreadTitle('> 인용한 말'), '인용한 말');
      expect(ruleThreadTitle('- 목록 한 줄'), '목록 한 줄');
      expect(ruleThreadTitle('* 별 목록'), '별 목록');
      expect(ruleThreadTitle('# 제목 줄'), '제목 줄');
      expect(ruleThreadTitle('#task 에서 본 것'), '#task 에서 본 것');
    });

    test('걷고 빈 줄이면 다음 줄로 간다', () {
      expect(ruleThreadTitle('@builder harkroom://message/abc\n\n둘째 줄이 제목'), '둘째 줄이 제목');
    });

    test('남는 것이 없으면 null — 링크만 있는 줄은 채널 이름으로 물러난다', () {
      expect(ruleThreadTitle(''), isNull);
      expect(ruleThreadTitle('   \n  '), isNull);
      expect(ruleThreadTitle('@a harkroom://message/x'), isNull);
    });

    test('`]` 없는 긴 `[` 줄도 금방 끝난다 — md 링크 정규식이 되돌아가지 않는다', () {
      final watch = Stopwatch()..start();
      expect(ruleThreadTitle('[' * 8000), '[' * 59 + '…');
      expect(watch.elapsedMilliseconds, lessThan(100));
      expect(ruleThreadTitle('[a](harkroom://message/x) b'), 'a b');
    });

    test('닫는 괄호 없는 링크가 되풀이돼도 금방 끝난다', () {
      final body = '[a](harkroom://' * 533;
      ruleThreadTitle(body);
      final watch = Stopwatch()..start();
      for (var i = 0; i < 10; i++) {
        ruleThreadTitle(body);
      }
      expect(watch.elapsedMilliseconds, lessThan(100));
    });

    test('서버 본문의 `<@계정id>` 는 displayBody 를 거쳐 앞 이름으로 걷힌다', () {
      const id = '00000000-0000-4000-8000-000000000001';
      final row = MessageRow.fromJson({..._rootRow(), 'body': '<@$id> 요청 정리해 줘'});
      final accounts = {
        id: const AccountView(id: id, handle: 'helper', displayName: 'Helper', isAgent: true, isDisabled: false, avatarAttachmentId: null),
      };
      final shown = displayBody(row, accounts, unknownMention: '@?', unknownAccount: '?');
      expect(ruleThreadTitle(shown), '요청 정리해 줘');
    });

    test('이름만 있는 줄은 그 이름을 쓴다(데스크톱과 같다)', () {
      expect(ruleThreadTitle('@murmur'), '@murmur');
    });

    test('60 코드 포인트에서 「…」 로 자른다 — 이모지를 반쪽 내지 않는다', () {
      final long = '가' * 70;
      final out = ruleThreadTitle(long)!;
      expect(out.runes.length, 60);
      expect(out.endsWith('…'), isTrue);
      final emoji = '😀' * 61;
      final cut = clipTitle(emoji);
      expect(cut.runes.length, 60);
      expect(cut, '${'😀' * 59}…');
      expect(clipTitle('짧다'), '짧다');
    });
  });

  group('보이는 제목 고르기', () {
    test('사람 > 계획판 목표 > 에이전트 > 규칙', () {
      const both = ThreadTitle(agent: '에이전트 제목', manual: '사람 제목');
      var e = effectiveThreadTitle(title: both, planGoal: '목표', rootBody: '첫 글');
      expect((e.text, e.source), ('사람 제목', ThreadTitleSource.manual));
      e = effectiveThreadTitle(title: const ThreadTitle(agent: '에이전트 제목'), planGoal: '목표\n둘째 줄', rootBody: '첫 글');
      expect((e.text, e.source), ('목표', ThreadTitleSource.plan));
      e = effectiveThreadTitle(title: const ThreadTitle(agent: '에이전트 제목'), planGoal: '  ', rootBody: '첫 글');
      expect((e.text, e.source), ('에이전트 제목', ThreadTitleSource.agent));
      e = effectiveThreadTitle(rootBody: '@x 첫 글');
      expect((e.text, e.source), ('첫 글', ThreadTitleSource.rule));
      e = effectiveThreadTitle(rootBody: '@x harkroom://message/1');
      expect((e.text, e.source), (null, ThreadTitleSource.none));
    });

    test('서버 값 읽기 — 맵이 아니거나 두 칸이 다 비면 null', () {
      expect(ThreadTitle.fromJson(null), isNull);
      expect(ThreadTitle.fromJson({'agent': null, 'manual': null}), isNull);
      expect(ThreadTitle.fromJson({'agent': 'a', 'manual': null}), const ThreadTitle(agent: 'a'));
      expect(ThreadTitle.fromJson({'agent': 'a', 'manual': 'm'})!.manual, 'm');
    });
  });

  group('상태층', () {
    test('목록 행의 threadTitle 을 싣고, 사본이 잃지 않는다', () {
      final m = MessageRow.fromJson(_rootRow(withTitle: true, title: {'agent': 'a', 'manual': 'm'}));
      expect(m.threadTitle, const ThreadTitle(agent: 'a', manual: 'm'));
      expect(m.withReplyCount(3).threadTitle, m.threadTitle);
      expect(m.withStatus(null).threadTitle, m.threadTitle);
      expect(m.withPlanProgress(null).threadTitle, m.threadTitle);
      expect(m.withUiState(null).threadTitle, m.threadTitle);
      expect(m.withReaction(emoji: '👍', accountId: 'x', added: true).threadTitle, m.threadTitle);
    });

    test('thread.title.changed 가 루트 행을 바꾸고, 칸 없는 실시간 갱신은 제목을 지우지 않는다', () async {
      final s = _Server();
      final (app, sock) = await _boot(s);
      MessageRow row() => app.messages['c1']!.firstWhere((m) => m.id == _root);
      expect(row().threadTitle?.agent, '썸네일 크기 정하기');

      _emit(sock, {'type': 'thread.title.changed', 'channelId': 'c1', 'rootId': _root, 'title': {'agent': '썸네일 크기 정하기', 'manual': '사람 제목'}});
      await _tick();
      expect(row().threadTitle?.manual, '사람 제목');

      _emit(sock, {'type': 'message.updated', 'message': _rootRow(listRow: false)});
      await _tick();
      expect(row().threadTitle?.manual, '사람 제목', reason: '키 없는 갱신은 「모른다」다');

      _emit(sock, {'type': 'thread.title.changed', 'channelId': 'c1', 'rootId': _root, 'title': null});
      await _tick();
      expect(row().threadTitle, isNull);
    });

    test('사람이 정하기(PUT)·자동으로(DELETE) — 받은 값을 바로 싣는다', () async {
      final s = _Server();
      final (app, _) = await _boot(s);
      MessageRow row() => app.messages['c1']!.firstWhere((m) => m.id == _root);
      await app.setThreadTitle('c1', _root, '새 제목');
      expect((s.titleCalls.last.$1, (s.titleCalls.last.$2! as Map)['title']), ('PUT', '새 제목'));
      expect(row().threadTitle?.manual, '새 제목');
      await app.clearThreadTitle('c1', _root);
      expect(s.titleCalls.last.$1, 'DELETE');
      expect(row().threadTitle, const ThreadTitle(agent: '썸네일 크기 정하기'));
    });
  });

  group('머리·시트', () {
    Widget host(AppState app, Widget child, {String locale = 'ko'}) => MaterialApp(
          theme: harkroomTheme(Brightness.light),
          builder: (context, c) => I18n(strings: stringsFor(locale), child: AppScope(state: app, child: c!)),
          home: Scaffold(body: child),
        );

    testWidgets('고칠 수 있으면 연필과 44 높이의 누르는 자리, 못 고치면 둘 다 없다', (tester) async {
      final app = AppState(sessions: SessionStore.inMemory());
      var taps = 0;
      await tester.pumpWidget(host(app, Center(child: ThreadTitleHeader(title: '제목', subtitle: '# general', onTap: () => taps++))));
      expect(find.text('제목'), findsOneWidget);
      expect(find.text('# general'), findsOneWidget);
      expect(find.text('자동'), findsNothing);
      expect(tester.getSize(find.byKey(const Key('thread-title-edit'))).width, 14);
      expect(tester.getSize(find.byKey(const Key('thread-title'))).height, greaterThanOrEqualTo(44));
      await tester.tap(find.byKey(const Key('thread-title-edit')));
      expect(taps, 1);
      await tester.pumpWidget(host(app, const Center(child: ThreadTitleHeader(title: '제목', subtitle: '# general', onTap: null))));
      expect(find.byKey(const Key('thread-title-edit')), findsNothing);
      expect(find.byKey(const Key('thread-title')), findsNothing);
    });

    testWidgets('시트 — 도움말은 자동·사람·없음마다 다르고, 칸은 줄바꿈 없이 늘어나며 「완료」로 저장한다', (tester) async {
      final s = _Server();
      late AppState app;
      await tester.runAsync(() async {
        (app, _) = await _boot(s);
      });
      Future<void> open(ThreadTitle? current, String shown) async {
        await tester.pumpWidget(host(app, Builder(builder: (context) => TextButton(
              onPressed: () => openThreadTitleSheet(context, channelId: 'c1', rootId: _root, current: current, shown: shown),
              child: const Text('open'),
            ))));
        await tester.tap(find.text('open'));
        await tester.pumpAndSettle();
      }

      Future<void> cancel() async {
        await tester.tap(find.byKey(const Key('thread-title-cancel')));
        await tester.pumpAndSettle();
      }

      await open(const ThreadTitle(agent: 'a', manual: '사람 제목'), '사람 제목');
      expect(find.text('비우면 자동 제목으로 돌아가요'), findsOneWidget);
      await cancel();
      await open(null, '');
      expect(find.text('제목을 정하면 채널 이름 대신 보여요'), findsOneWidget);

      final field = find.byKey(const Key('thread-title-field'));
      final one = tester.getSize(field).height;
      await tester.enterText(field, '가나다라 마바사아 ' * 8);
      await tester.pump();
      expect(tester.getSize(field).height, greaterThan(one), reason: '긴 제목은 칸이 늘어난다');
      await tester.enterText(field, '앞줄\n뒷줄');
      await tester.pump();
      await tester.runAsync(() async {
        await tester.testTextInput.receiveAction(TextInputAction.done);
        await Future<void>.delayed(const Duration(milliseconds: 20));
      });
      await tester.pumpAndSettle();
      expect((s.titleCalls.last.$1, (s.titleCalls.last.$2! as Map)['title']), ('PUT', '앞줄 뒷줄'));
      expect(field, findsNothing, reason: '저장되면 닫힌다');
    });

    testWidgets('시트 — 「자동으로」는 사람 제목이 있을 때만, 저장은 PUT 으로 간다', (tester) async {
      final s = _Server();
      late AppState app;
      await tester.runAsync(() async {
        (app, _) = await _boot(s);
      });
      Future<void> open(ThreadTitle? current) async {
        await tester.pumpWidget(host(app, Builder(builder: (context) => TextButton(
              onPressed: () => openThreadTitleSheet(context, channelId: 'c1', rootId: _root, current: current, shown: '보이는 제목'),
              child: const Text('open'),
            ))));
        await tester.tap(find.text('open'));
        await tester.pumpAndSettle();
      }

      await open(const ThreadTitle(agent: 'a'));
      expect(find.byKey(const Key('thread-title-auto-reset')), findsNothing);
      expect(find.text('자동으로 붙은 제목이에요. 고치면 그 제목으로 고정돼요'), findsOneWidget);
      await tester.tap(find.byKey(const Key('thread-title-cancel')));
      await tester.pumpAndSettle();

      // 자동 제목을 고치지 않고 [저장] — 사람 제목으로 잠그지 않고 그냥 닫는다.
      await open(const ThreadTitle(agent: 'a'));
      await tester.tap(find.byKey(const Key('thread-title-save')));
      await tester.pumpAndSettle();
      expect(s.titleCalls, isEmpty);
      expect(find.byKey(const Key('thread-title-field')), findsNothing);

      await open(const ThreadTitle(agent: 'a', manual: '사람 제목'));
      expect(find.byKey(const Key('thread-title-auto-reset')), findsOneWidget);
      await tester.enterText(find.byKey(const Key('thread-title-field')), '고친 제목');
      await tester.runAsync(() async {
        await tester.tap(find.byKey(const Key('thread-title-save')));
        await Future<void>.delayed(const Duration(milliseconds: 20));
      });
      await tester.pumpAndSettle();
      expect((s.titleCalls.last.$1, (s.titleCalls.last.$2! as Map)['title']), ('PUT', '고친 제목'));
      expect(find.byKey(const Key('thread-title-field')), findsNothing, reason: '저장되면 닫힌다');
    });
  });
}
