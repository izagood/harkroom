import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/screens/message_list_screen.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// **실기기 #task 에서 채널에 맨 아래 글 하나만 보였다.** 서버는 최상위와 스레드 답글을 섞어
/// 최근 N 줄을 주고, 채널 화면은 최상위만 그린다. 앱이 50 줄만 한 번 읽어서, 답글이 많은
/// 채널은 걸러 내면 한두 줄만 남았다. 이 파일이 그 모양의 채널을 가짜로 세운다.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status,
        headers: {'content-type': 'application/json'});

/// seq 1..[total] 중 [rootEvery] 번째마다 최상위, 나머지는 그 앞 최상위의 답글.
List<Map<String, Object?>> _channel(int total, int rootEvery) {
  final out = <Map<String, Object?>>[];
  String? root;
  for (var seq = 1; seq <= total; seq++) {
    final isRoot = seq % rootEvery == 1;
    final id = 'm$seq';
    if (isRoot) root = id;
    out.add({
      'id': id,
      'seq': seq,
      'channelId': 'c1',
      'threadRootId': isRoot ? null : root,
      'authorId': 'a1',
      'body': '말 $seq',
      'kind': 'user',
      'createdAt': DateTime.utc(2026, 10, 1).add(Duration(minutes: seq)).toIso8601String(),
    });
  }
  return out;
}

class _Server {
  _Server(this.all);
  final List<Map<String, Object?>> all;
  final asked = <Map<String, String>>[];

  /// 참이면 `before` 가 붙은 요청(이전 페이지)에 500 으로 답한다.
  bool failOlder = false;

  /// 있으면 `before` 가 붙은 요청의 답을 이것이 끝날 때까지 미룬다.
  Future<void>? holdOlder;

  /// 있으면 `before` 없는 채널 요청(첫 페이지)의 답을 미룬다.
  Future<void>? holdFirst;

  /// 있으면 본문 줄 페이지를 이만큼만 준다(서버가 줄을 덜 주고 `hasMore` 만 말하는 경우).
  int? feedCap;

  /// 있으면 인박스 답을 미룬다.
  Future<void>? holdInbox;

  /// 있으면 **다음 한 번의** `/channels` 답을 이것이 끝날 때까지 미루고, 401 로 끝낸다.
  Future<void>? holdChannelsThen401;

  MockClient get client => MockClient((req) async {
        final path = req.url.path;
        if (path == '/auth/me') {
          return _json({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false});
        }
        if (path == '/auth/login') return _json({'token': 'tok-b'});
        if (path == '/channels') {
          final held = holdChannelsThen401;
          if (held != null) {
            holdChannelsThen401 = null;
            await held;
            return _json({'error': {'code': 'unauthorized', 'message': 'expired'}}, 401);
          }
          return _json({
            'channels': [
              {'id': 'c1', 'name': 'task', 'kind': 'standard'},
            ],
          });
        }
        if (path == '/accounts') return _json({'accounts': <Object?>[]});
        if (path == '/reads') return _json({'reads': <Object?>[]});
        if (path.startsWith('/inbox')) {
          if (holdInbox != null) await holdInbox;
          return _json({'entries': <Object?>[]});
        }
        if (path.endsWith('/read')) return _json(<String, Object?>{});
        if (path == '/channels/c1/messages') {
          // 서버와 같은 뜻: 최신 limit 줄(before 가 있으면 그보다 오래된 것 중 최신 limit 줄),
          // 오름차순, hasMore = 그보다 오래된 것이 남았는가.
          final q = req.url.queryParameters;
          asked.add(q);
          // `feed=1` 이면 본문 줄(최상위)만, 한 번에 100 줄까지, hasMore 도 본문 줄 기준이다(msg_list.rs).
          final feed = q['feed'] == '1';
          final before = q['before'] == null ? null : int.parse(q['before']!);
          // 첫 열기의 본문 줄 페이지는 `before` 가 어떤 seq 보다 크다 — 이전 페이지가 아니라 첫 페이지다.
          final older = before != null && before < AppState.feedHeadBefore;
          var limit = int.parse(q['limit'] ?? '200');
          if (feed) limit = min(limit, feedCap ?? 100);
          if (older && holdOlder != null) await holdOlder;
          if (!older && holdFirst != null) await holdFirst;
          if (older && failOlder) {
            return _json({'error': {'code': 'internal', 'message': 'boom'}}, 500);
          }
          bool inFeed(Map<String, Object?> m) => !feed || m['threadRootId'] == null;
          final pool = all.where((m) => inFeed(m) && (before == null || (m['seq']! as int) < before)).toList();
          final page = pool.length > limit ? pool.sublist(pool.length - limit) : pool;
          final hasMore = page.isNotEmpty &&
              all.any((m) => inFeed(m) && (m['seq']! as int) < (page.first['seq']! as int));
          return _json({'messages': page, 'hasMore': hasMore});
        }
        if (path == '/ws-ticket') return _json({'ticket': 'tk'});
        return _json({'error': {'code': 'not_found', 'message': path}}, 404);
      });
}

Future<AppState> _open(_Server server, {bool openFirst = true}) async {
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
        ],
      }),
    ),
    apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: server.client),
    connector: (_) async => throw StateError('소켓 없음'),
  );
  await app.boot();
  if (openFirst) await app.openChannel('c1');
  return app;
}

int _roots(AppState app) => app.messages['c1']!.where((m) => m.inChannelFeed).length;

void main() {
  test('첫 열기는 본문 줄(feed) 100 줄과 최신 섞인 행 100 개를 함께 묻는다 — 섞인 500 행을 받지 않는다', () async {
    final server = _Server(_channel(100, 1));
    final app = await _open(server);
    addTearDown(app.dispose);
    final first = server.asked.take(2).toList();
    expect(
        first.where((q) =>
            q['feed'] == '1' && q['before'] == '${AppState.feedHeadBefore}' && q['limit'] == '${AppState.feedPageSize}'),
        hasLength(1));
    expect(first.where((q) => q['feed'] == null && q['before'] == null && q['limit'] == '${AppState.latestPageSize}'),
        hasLength(1));
    expect(server.asked.where((q) => q['limit'] == '500'), isEmpty);
    expect(AppState.feedPageSize, 100);
  });

  test('답글이 몰린 채널도 첫 열기 한 번에 본문 줄이 서고, 이어 받기를 하지 않는다', () async {
    // 30000 줄 중 100 줄마다 최상위 → 최근 500 섞인 행이면 최상위 5개뿐이던 채널.
    final server = _Server(_channel(30000, 100));
    final app = await _open(server);
    addTearDown(app.dispose);
    expect(_roots(app), AppState.feedPageSize);
    expect(server.asked, hasLength(2));
    expect(app.channelHasMore['c1'], isTrue);
    // 최신 끝(답글 포함)도 손에 있다 — 읽음 위치가 최신 seq 까지 간다.
    expect(app.messages['c1']!.last.seq, 30000);
  });

  test('본문 줄이 화면에 모자라면 더 받지만 상한이 있다 — 서버가 줄을 덜 주고 hasMore 만 말해도 멈춘다', () async {
    final server = _Server(_channel(10000, 50))..feedCap = 1;
    final app = await _open(server);
    addTearDown(app.dispose);
    expect(server.asked.length, 2 + AppState.maxBackfillPages);
    expect(server.asked.skip(2).every((q) => q['feed'] == '1' && q['before'] != null), isTrue);
  });

  test('loadOlder 는 가장 오래된 본문 줄 앞을 feed 100 줄로 묻는다', () async {
    // 10 줄마다 최상위: 최상위 300 개, 최신 100 섞인 행(2901..3000)보다 본문 줄 페이지가 더 아래(2001)서 시작한다.
    final server = _Server(_channel(3000, 10));
    final app = await _open(server);
    addTearDown(app.dispose);
    expect(await app.loadOlder('c1'), isTrue);
    final q = server.asked.last;
    expect(q['feed'], '1');
    expect(q['before'], '2001');
    expect(q['limit'], '${AppState.feedPageSize}');
    expect(_roots(app), 200);
    expect(app.channelHasMore['c1'], isTrue);
  });

  test('loadOlder: 겹치지 않게 앞에 붙고, 끝에 닿으면 더 부르지 않는다', () async {
    final server = _Server(_channel(250, 1)); // 전부 최상위
    final app = await _open(server);
    addTearDown(app.dispose);
    expect(app.messages['c1']!.length, 100);
    expect(app.channelHasMore['c1'], isTrue);

    expect(await app.loadOlder('c1'), isTrue);
    expect(app.messages['c1']!.length, 200);
    expect(app.channelHasMore['c1'], isTrue);
    expect(await app.loadOlder('c1'), isTrue);
    final seqs = app.messages['c1']!.map((m) => m.seq).toList();
    expect(seqs.length, 250);
    expect(seqs.toSet().length, 250);
    expect(seqs.first, 1);
    expect(app.channelHasMore['c1'], isFalse);
    expect(feedTopOf(app, 'c1'), FeedTop.start);

    final before = server.asked.length;
    expect(await app.loadOlder('c1'), isFalse);
    expect(server.asked.length, before);
  });

  test('미리 부르는 문턱은 화면 1.5장이다(데스크톱 stickyBottom 과 같다)', () {
    ScrollMetrics at(double fromTop, double viewport) => FixedScrollMetrics(
        minScrollExtent: 0,
        maxScrollExtent: 10000,
        pixels: 10000 - fromTop,
        viewportDimension: viewport,
        axisDirection: AxisDirection.up,
        devicePixelRatio: 1);
    // 800 높이 화면: 1200px 안쪽이면 부른다(전에는 400px).
    expect(shouldPrefetchOlder(at(1000, 800)), isTrue);
    expect(shouldPrefetchOlder(at(1200, 800)), isTrue);
    expect(shouldPrefetchOlder(at(1300, 800)), isFalse);
    // 아주 작은 화면도 240px 보다 좁히지 않는다.
    expect(shouldPrefetchOlder(at(230, 100)), isTrue);
    expect(shouldPrefetchOlder(at(300, 100)), isFalse);
  });

  test('loadOlder 를 겹쳐 부르면 한 번만 간다', () async {
    final server = _Server(_channel(1200, 1));
    final app = await _open(server);
    addTearDown(app.dispose);
    final before = server.asked.length;
    await Future.wait([app.loadOlder('c1'), app.loadOlder('c1')]);
    expect(server.asked.length, before + 1);
  });

  test('이전 페이지를 못 받으면 olderFailed 에 남고, 스크롤로는 다시 부르지 않는다 — 다시 시도만 간다', () async {
    final server = _Server(_channel(1200, 1));
    final app = await _open(server);
    addTearDown(app.dispose);
    server.failOlder = true;
    expect(await app.loadOlder('c1'), isFalse);
    expect(app.olderFailed, contains('c1'));
    expect(app.messages['c1']!.length, 100); // 보이던 것은 그대로다.

    final before = server.asked.length;
    expect(await app.loadOlder('c1'), isFalse); // 스크롤이 다시 불러도
    expect(server.asked.length, before); // 서버에 가지 않는다.

    expect(feedTopOf(app, 'c1'), FeedTop.failed);
    server.failOlder = false;
    expect(await app.retryOlder('c1'), isTrue);
    expect(server.asked.length, before + 1);
    expect(app.olderFailed, isNot(contains('c1')));
  });

  test('받는 사이에 로그아웃하면 그 응답은 합치지 않는다(세션 세대)', () async {
    final server = _Server(_channel(1200, 1));
    final app = await _open(server);
    addTearDown(app.dispose);
    final gate = Completer<void>();
    server.holdOlder = gate.future;
    final pending = app.loadOlder('c1');
    await Future<void>.delayed(Duration.zero);
    await app.signOut();
    gate.complete();
    expect(await pending, isFalse);
    expect(app.messages['c1'], isNull);
    expect(app.channelHasMore, isEmpty);
    expect(app.olderFailed, isEmpty);
  });

  test('로그아웃 도중에 연 채널의 답도 버린다(security F1)', () async {
    final server = _Server(_channel(50, 1));
    final app = await _open(server, openFirst: false);
    addTearDown(app.dispose);
    final gate = Completer<void>();
    server.holdFirst = gate.future;
    // signOut 은 첫 줄에서 세대를 올린 뒤 소켓·보관본을 기다린다. 그 틈에 화면이 채널을 연다.
    final out = app.signOut();
    final open = app.openChannel('c1');
    await out;
    gate.complete();
    await open;
    expect(app.messages['c1'], isNull);
    expect(app.channelHasMore, isEmpty);
  });

  test('로그아웃 뒤 늦게 온 인박스는 붓지 않는다(security F2)', () async {
    final server = _Server(_channel(50, 1));
    final app = await _open(server);
    addTearDown(app.dispose);
    final gate = Completer<void>();
    server.holdInbox = gate.future;
    final pending = app.loadInbox();
    await Future<void>.delayed(Duration.zero);
    await app.signOut();
    gate.complete();
    await pending;
    // 옛 답이 들어왔다면 loaded 로 바뀐다. 로그아웃이 둔 읽는 중 그대로여야 한다.
    expect(app.inboxLoad, LoadState.loading);
    expect(app.inbox, isEmpty);
  });

  test('들어가던 옛 세션의 늦은 401 이 새로 로그인한 계정의 보관본을 지우지 않는다(security 🟡)', () async {
    final server = _Server(_channel(50, 1));
    final store = SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
        ],
      }),
    );
    final app = AppState(
      sessions: store,
      apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: server.client),
      connector: (_) async => throw StateError('소켓 없음'),
    );
    addTearDown(app.dispose);
    final gate = Completer<void>();
    server.holdChannelsThen401 = gate.future;
    // A 로 들어가는 중(`/channels` 가 매달림) → 로그아웃 → B 로 로그인.
    final booting = app.boot();
    await Future<void>.delayed(Duration.zero);
    await app.signOut();
    // 마지막 커뮤니티를 빼면 연결 화면이다(여러 커뮤니티 M1, designer ⑨) — 주소부터 다시 넣는다.
    expect(app.phase, AppPhase.needsServer);
    app.setServer('https://h.example.com');
    await app.login('b', 'pw');
    expect(app.phase, AppPhase.ready);
    // 이제 A 의 `/channels` 가 401 로 늦게 끝난다.
    gate.complete();
    await booting;
    expect(app.phase, AppPhase.ready, reason: '옛 세션의 실패가 B 의 화면을 로그인으로 내리면 안 된다');
    expect((await store.load())?.communities, isNotEmpty, reason: 'B 의 보관본이 남아 있어야 한다');
  });
}
