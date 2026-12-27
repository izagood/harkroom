import 'dart:async';
import 'dart:convert';

import 'package:fake_async/fake_async.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/ws.dart';
import 'package:harkroom/direct/direct_link.dart';
import 'package:harkroom/direct/direct_native.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

class _Keys implements DirectKeyStore {
  final kept = <String, String>{};
  @override
  Future<String?> read(String c) async => kept[c];
  @override
  Future<void> write(String c, String s) async => kept[c] = s;
  @override
  Future<void> delete(String c) async => kept.remove(c);
}

class _Native implements DirectNative {
  int made = 0;
  int closed = 0;
  final opened = <Map<String, Object?>>[];
  late void Function(bool) usable;
  late void Function() ended;

  @override
  ({String secret, String publicKey}) newKey() => (secret: 's${++made}', publicKey: 'p$made');
  @override
  String prove({required String secret, required String account, required String nonce}) => '$secret/$account/$nonce';
  @override
  DirectHandle open(Map<String, Object?> want,
      {required void Function(bool usable) onUsable, required void Function() onEnded}) {
    opened.add(want);
    usable = onUsable;
    ended = onEnded;
    return DirectHandle(socket: '/s', close: () => closed++);
  }
}

/// 서버 대역 — 세션 하나의 키.
class _Server {
  String? registered;
  bool canRegister = true;
  bool direct = true;
  int status = 200;
  final calls = <String>[];

  late final client = ApiClient(
    baseUrl: 'https://a.example.com',
    token: 't',
    httpClient: MockClient((r) async {
      calls.add('${r.method} ${r.url.path}');
      if (status != 200) return http.Response('{}', status);
      if (r.url.path.endsWith('/challenge')) return http.Response('{"accountId":"acc","nonce":"n"}', 200);
      if (r.method == 'PUT') {
        final b = jsonDecode(r.body) as Map;
        expect(b['signature'], 's${(b['publicKey'] as String).substring(1)}/acc/n');
        registered = b['publicKey'] as String;
        return http.Response('{}', 200);
      }
      return http.Response(
          jsonEncode({
            'publicKey': registered,
            'canRegister': canRegister,
            'direct': registered != null && direct ? {'requests': true} : null,
          }),
          200);
    }),
  );
}

void main() {
  late _Keys keys;
  late _Native native;
  late _Server server;
  late List<bool> said;
  late DirectLink link;

  setUp(() {
    keys = _Keys();
    native = _Native();
    server = _Server();
    said = [];
    link = DirectLink(
        baseUrl: 'https://a.example.com', community: 'c', https: server.client, native: native, keys: keys, onChange: said.add, folder: '/f');
  });

  void run(void Function(FakeAsync t) body) => fakeAsync((t) {
        link.resume();
        t.flushMicrotasks();
        body(t);
        link.dispose();
      });

  test('새 세션이면 키를 만들어 등록하고, 서버가 받아 준 뒤에만 연다', () => run((t) {
        expect(server.calls, ['GET /auth/device-key', 'POST /auth/device-key/challenge', 'PUT /auth/device-key', 'GET /auth/device-key']);
        expect(native.opened.single['secret'], 's1');
        expect(native.opened.single['host'], 'a.example.com');
        expect((native.opened.single['door'] as String).length, 64);
        expect(link.route, isNull);
        native.usable(true);
        expect(link.route!.socket, '/s');
        expect(said, [true]);
      }));

  test('같은 세션이면 둔 키를 다시 쓰고, 다시 로그인했으면 새로 만든다', () {
    keys.kept['c'] = '{"secret":"s9","publicKey":"p9"}';
    server.registered = 'p9';
    run((t) {
      expect(native.made, 0);
      expect(native.opened.single['secret'], 's9');
      server.registered = null; // 새 세션
      native.ended();
      t.elapse(directRetryFirst);
      expect(native.made, 1);
      expect(native.opened.last['secret'], 's1');
    });
  });

  test('등록할 수 없거나 직접 연결이 꺼졌거나 옛 서버면 열지 않는다', () {
    server.canRegister = false;
    run((t) => expect(native.opened, isEmpty));
    link = DirectLink(baseUrl: 'https://a.example.com', community: 'c', https: (server = _Server()..direct = false).client, native: native, keys: keys);
    run((t) => expect(native.opened, isEmpty));
    link = DirectLink(baseUrl: 'https://a.example.com', community: 'c', https: (server = _Server()..status = 404).client, native: native, keys: keys);
    run((t) {
      expect(native.opened, isEmpty);
      t.elapse(directRetryMax - const Duration(seconds: 1));
      expect(server.calls, hasLength(1));
    });
  });

  test('뒤로 가면 바로 닫고 붙지 않으며, 돌아오면 https 로 시작해 다시 붙는다', () => run((t) {
        native.usable(true);
        link.pause();
        expect((link.route, native.closed), (null, 1));
        expect(said, [true, false]);
        native.usable(true); // 늦게 온 알림
        native.ended();
        t.elapse(const Duration(hours: 1));
        expect(link.route, isNull);
        expect(native.opened, hasLength(1));
        link.resume();
        t.flushMicrotasks();
        expect(native.opened, hasLength(2));
        expect(link.route, isNull);
        expect(native.made, 1);
      }));

  test('묻는 사이 뒤로 가면 열지 않는다', () => fakeAsync((t) {
        link.resume();
        link.pause();
        t.flushMicrotasks();
        expect(native.opened, isEmpty);
        expect(server.registered, isNull);
      }));

  test('끊기면 기다림을 늘려 가며 다시 묻고 붙는다', () => run((t) {
        for (final wait in [5, 10, 20]) {
          final n = native.opened.length;
          native.ended();
          t.elapse(Duration(seconds: wait - 1));
          expect(native.opened, hasLength(n));
          t.elapse(const Duration(seconds: 1));
          expect(native.opened, hasLength(n + 1));
        }
      }));

  test('서버가 이 길을 거절하면 버리고 오래 기다린다', () => run((t) {
        native.usable(true);
        link.route!.giveUp();
        expect((link.route, native.closed), (null, 1));
        t.elapse(const Duration(minutes: 4));
        expect(native.opened, hasLength(1));
      }));

  group('소켓 갈아타기', () {
    test('끊김을 알리지 않고 새 티켓으로 바로 다시 연다', () async {
      final opened = <_Conn>[];
      var downs = 0, opens = 0, tickets = 0;
      final ws = WsClient(
        baseUrl: 'https://a.example.com',
        getTicket: () async => 't${++tickets}',
        connect: (_) async => (opened..add(_Conn())).last,
        onOpen: () => opens++,
        onDown: (_) => downs++,
        sleep: (_) => fail('기다리지 않는다'),
      );
      unawaited(ws.start());
      await pumpEventQueue();
      ws.hop();
      await pumpEventQueue();
      expect((opened.length, opens, downs, tickets), (2, 2, 0, 2));
      expect((opened.first.closed, opened.last.closed), (true, false));
      await ws.close();
    });

    test('붙는 중에 길이 바뀌면 그 소켓은 쓰지 않는다', () async {
      final first = Completer<WsConnection>();
      final stale = _Conn();
      var n = 0, opens = 0;
      final ws = WsClient(
        baseUrl: 'https://a.example.com',
        getTicket: () async => 't',
        connect: (_) => n++ == 0 ? first.future : Future.value(_Conn()),
        onOpen: () => opens++,
      );
      unawaited(ws.start());
      await pumpEventQueue();
      ws.hop();
      first.complete(stale);
      await pumpEventQueue();
      expect((n, opens, stale.closed), (2, 1, true));
      await ws.close();
    });
  });
}

class _Conn implements WsConnection {
  final _c = StreamController<String>();
  bool closed = false;
  @override
  Stream<String> get messages => _c.stream;
  @override
  int? get closeCode => null;
  @override
  void send(String payload) {}
  @override
  Future<void> close() async => closed = true;
}
