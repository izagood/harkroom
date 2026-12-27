import 'dart:async';
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/ws.dart';
import 'package:harkroom/direct/direct_link.dart';
import 'package:harkroom/direct/direct_native.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 앱을 내렸다 돌아온 뒤의 소켓(2026-12-27 실기기).
///
/// 앱을 내리면 직접 길이 닫히며 소켓이 새 티켓을 받으러 간다. 그 도중에 iOS 가 앱을 멈추면 돌아왔을 때 손에 든 티켓은 30초가 지난
/// 것이고, 서버는 그것을 폐기된 세션과 **같은 4401** 로 닫는다.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

class _Conn implements WsConnection {
  final _c = StreamController<String>();
  @override
  int? closeCode;
  @override
  Stream<String> get messages => _c.stream;
  @override
  void send(String payload) {}
  @override
  Future<void> close() async => unawaited(_c.close());
  void push(Object frame) => _c.add(jsonEncode(frame));
  void refuse(int code) {
    closeCode = code;
    unawaited(_c.close());
  }
}

/// 서버 대역. 티켓은 `core/tickets.rs` 처럼 1회용이고 30초 산다. 시계는 시험이 돌린다.
class _Server {
  Duration now = Duration.zero;
  bool sessionAlive = true;
  final _live = <String, Duration>{};
  int issued = 0;
  final closes = <int>[];
  final seqs = [1];
  _Conn? open;

  /// 있으면 티켓 답을 이것이 끝날 때까지 붙든다 — 서버는 이미 발급했다.
  Completer<void>? holdTicket;

  /// 있으면 소켓이 서는 것을 붙든다.
  Completer<void>? holdConnect;

  late final client = MockClient((r) async {
    final path = r.url.path;
    if (!sessionAlive) return _json({'error': {'code': 'unauthorized', 'message': ''}}, 401);
    if (path == '/ws-ticket') {
      final t = 't${++issued}';
      _live[t] = now + const Duration(seconds: 30);
      await holdTicket?.future;
      return _json({'ticket': t});
    }
    if (path == '/auth/device-key') return _json({'publicKey': 'p', 'direct': {'requests': true}});
    if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'me', 'displayName': 'me', 'isAdmin': false});
    if (path == '/channels') {
      return _json({'channels': [{'id': 'c1', 'name': 'c1', 'kind': 'standard'}]});
    }
    if (path == '/accounts') return _json({'accounts': <Object?>[]});
    if (path == '/reads') return _json({'reads': <Object?>[]});
    if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
    if (path == '/channels/c1/messages') {
      return _json({
        'messages': [
          for (final s in seqs)
            {'id': 'm$s', 'seq': s, 'channelId': 'c1', 'authorId': 'a1', 'body': 'b$s', 'kind': 'user', 'createdAt': '2026-12-27T00:00:00Z'},
        ],
        'hasMore': false,
      });
    }
    return _json({'error': {'code': 'not_found', 'message': path}}, 404);
  });

  Future<WsConnection> connect(Uri url) async {
    await holdConnect?.future;
    final until = _live.remove(url.queryParameters['ticket']);
    final conn = _Conn();
    if (until == null || until <= now) {
      closes.add(wsCloseCredential);
      scheduleMicrotask(() => conn.refuse(wsCloseCredential));
    } else {
      open = conn;
      conn.push({'type': 'presence.snapshot', 'online': <String>[]});
    }
    return conn;
  }
}

class _Keys implements DirectKeyStore {
  @override
  Future<String?> read(String c) async => '{"secret":"s","publicKey":"p"}';
  @override
  Future<void> write(String c, String s) async {}
  @override
  Future<void> delete(String c) async {}
}

/// 소켓 파일이 없어 이 길로 보낸 것은 모두 https 로 돌아간다.
class _Native implements DirectNative {
  int opened = 0, closed = 0;
  late void Function(bool) usable;
  @override
  ({String secret, String publicKey}) newKey() => throw StateError('둔 키를 쓴다');
  @override
  String prove({required String secret, required String account, required String nonce}) => throw StateError('둔 키를 쓴다');
  @override
  DirectHandle open(Map<String, Object?> want,
      {required void Function(bool usable) onUsable, required void Function() onEnded}) {
    opened++;
    usable = onUsable;
    return DirectHandle(socket: '/nonexistent/hk', close: () => closed++);
  }
}

Future<void> _settle() => Future<void>.delayed(const Duration(milliseconds: 50));

void main() {
  late _Server server;
  late _Native native;
  late AppState app;
  late List<SocketState> seen;

  /// 직접 길로 붙어 있고 채널 하나를 열어 둔 앱.
  Future<void> ready() async {
    server = _Server();
    native = _Native();
    await http.runWithClient(() async {
      app = AppState(
        sessions: SessionStore.inMemory(
          seed: jsonEncode({
            'active': 'me-1',
            'communities': [
              {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
            ],
          }),
        ),
        apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: server.client),
        connector: server.connect,
        direct: DirectSetup(native: native, keys: _Keys()),
      );
      await app.boot();
    }, () => server.client);
    addTearDown(app.dispose);
    await app.openChannel('c1');
    await _settle();
    native.usable(true);
    await _settle();
    expect((app.connection, native.opened), (SocketState.online, 1));
    seen = [];
    app.addListener(() => seen.add(app.connection));
  }

  /// 앱이 멈춘 사이 1분이 지나고 새 글이 하나 온다.
  void asleep() {
    server.now += const Duration(minutes: 1);
    server.seqs.add(2);
  }

  Future<void> back() async {
    expect(app.connection, SocketState.online);
    expect(seen, isNot(contains(SocketState.dead)));
    expect(app.messages['c1']!.map((m) => m.seq), [1, 2]);
    expect(native.opened, 2, reason: '직접 연결을 다시 연다');
    native.usable(true);
    await _settle();
    expect(app.connection, SocketState.online);
    // 다시 선 소켓이 정말 이벤트를 나른다.
    server.open!.push({
      'type': 'message.created',
      'message': {'id': 'm3', 'seq': 3, 'channelId': 'c1', 'authorId': 'a1', 'body': 'b3', 'kind': 'user', 'createdAt': '2026-12-27T00:01:00Z'},
    });
    await _settle();
    expect(app.messages['c1']!.map((m) => m.seq), [1, 2, 3]);
  }

  test('티켓을 받던 중에 멈췄고, 낡은 티켓으로 먼저 붙어 4401 을 받아도 다시 붙는다', () async {
    await ready();
    final hold = server.holdTicket = Completer();
    app.onHidden();
    await _settle();
    asleep();
    server.holdTicket = null;
    app.onShown();
    hold.complete();
    await _settle();
    await back();
  });

  test('소켓을 세우던 중에 멈췄고, 앱이 돌아왔다는 알림보다 4401 이 먼저 와도 다시 붙는다', () async {
    await ready();
    final hold = server.holdConnect = Completer();
    app.onHidden();
    await _settle();
    asleep();
    server.holdConnect = null;
    hold.complete();
    await _settle();
    app.onShown();
    await _settle();
    expect(server.closes, [wsCloseCredential]);
    await back();
  });

  test('멈춘 사이 끊긴 요청의 답이 오지 않아도 돌아오면 새로 붙고, 뒤늦은 실패는 끊김으로 보이지 않는다', () async {
    await ready();
    final hold = server.holdTicket = Completer();
    app.onHidden();
    await _settle();
    asleep();
    server.holdTicket = null;
    app.onShown();
    await _settle();
    await back();
    hold.completeError(const FormatException('cut'));
    await _settle();
    expect(app.connection, SocketState.online);
  });

  test('내린 사이 세션이 폐기됐으면 「다시 로그인」이 뜨고 더 붙지 않는다', () async {
    await ready();
    final hold = server.holdConnect = Completer();
    app.onHidden();
    await _settle();
    asleep();
    server.sessionAlive = false;
    server.holdConnect = null;
    hold.complete();
    app.onShown();
    await _settle();
    expect(app.connection, SocketState.dead);
    final issued = server.issued;
    app.onHidden();
    app.onShown();
    await _settle();
    expect((app.connection, server.issued), (SocketState.dead, issued));
  });
}
