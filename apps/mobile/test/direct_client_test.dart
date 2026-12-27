import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/api_error.dart';
import 'package:harkroom/api/ws.dart';
import 'package:harkroom/api/ws_socket.dart';
import 'package:harkroom/direct/direct_client.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 진짜 Unix 소켓 위의 앱 입구 대역과, 받은 것을 적는 https 대역.
void main() {
  late Directory dir;
  late HttpServer door;
  final direct = <String>[];
  final https = <http.Request>[];
  late Future<void> Function(HttpRequest) answer;
  var gaveUp = 0;
  final key = DirectRoute.newDoor();
  DirectRoute? route;

  setUp(() async {
    dir = await Directory.systemTemp.createTemp('hk');
    final at = '${dir.path}/s';
    door = await HttpServer.bind(InternetAddress(at, type: InternetAddressType.unix), 0);
    direct.clear();
    https.clear();
    gaveUp = 0;
    answer = (r) async {
      r.response
        ..headers.contentType = ContentType.json
        ..contentLength = 2
        ..write('{}');
      await r.response.close();
    };
    door.listen((r) async {
      expect(r.headers.host, 'localhost');
      expect(r.headers['origin'], isNull);
      expect(r.uri.pathSegments.first, key);
      direct.add('${r.method} ${r.uri.toString().substring(key.length + 1)} ${r.headers.value('idempotency-key') ?? ''}'.trim());
      await answer(r);
    });
    route = DirectRoute(socket: at, door: key, giveUp: () => gaveUp++);
  });
  tearDown(() async {
    await door.close(force: true);
    await dir.delete(recursive: true);
  });

  ApiClient api() => ApiClient(
        baseUrl: 'https://a.example.com',
        token: 't',
        httpClient: DirectFirstClient(
          baseUrl: 'https://a.example.com',
          route: () => route,
          https: MockClient((r) async {
            https.add(r);
            return http.Response('{}', 200);
          }),
        ),
      );

  // 오류의 글에 경로 열쇠가 실리지 않는다.
  final noDoor = isA<NetworkError>().having((e) => '$e', 'text', isNot(contains(key)));

  Future<void> cut(HttpRequest r) async => (await r.response.detachSocket(writeHeaders: false)).destroy();
  Future<void> code(HttpRequest r, int status, String code) async {
    r.response
      ..statusCode = status
      ..write(jsonEncode({'error': {'code': code, 'message': ''}}));
    await r.response.close();
  }

  test('직접 길이 있으면 그리로 보내고, 열쇠는 경로 첫 칸에만 싣는다', () async {
    await api().markInboxRead([1]);
    expect(direct, ['POST /inbox/read']);
    expect(https, isEmpty);
  });

  test('직접 길이 없으면 https 로 보낸다', () async {
    route = null;
    await api().markInboxRead([1]);
    expect(https.single.url.toString(), 'https://a.example.com/inbox/read');
  });

  test('로그아웃과 기기 키는 직접 길이 있어도 https 로만 간다', () async {
    await api().logout();
    await api().deviceKey();
    expect(direct, isEmpty);
    expect(https.map((r) => r.url.path), ['/auth/logout', '/auth/device-key']);
    expect(staysOnHttps('DELETE', '/accounts/me'), isTrue);
    expect(staysOnHttps('GET', '/attachments/x'), isTrue);
    expect(staysOnHttps('POST', '/attachments/meta'), isFalse);
  });

  test('보낸 뒤 끊기면 글은 같은 중복 방지 열쇠로 https 에 다시 보낸다', () async {
    answer = cut;
    await api().postMessage('c', 'hi', idempotencyKey: 'k1').then((_) {}, onError: (_) {});
    expect(direct, ['POST /channels/c/messages k1']);
    expect(https.single.headers['idempotency-key'], 'k1');
    expect(jsonDecode(https.single.body)['body'], 'hi');
  });

  test('보낸 뒤 끊기면 읽기는 다시 하고, 열쇠 없는 쓰기는 다시 보내지 않는다', () async {
    answer = cut;
    await api().inbox();
    expect(https.single.method, 'GET');
    https.clear();
    await expectLater(api().markInboxRead([1]), throwsA(noDoor));
    expect(https, isEmpty);
  });

  test('답이 중간에 잘리면 온전한 답으로 넘기지 않는다', () async {
    answer = (r) async {
      final s = await r.response.detachSocket(writeHeaders: false);
      s.write('HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n{"entries":');
      await s.flush();
      s.destroy();
    };
    await api().inbox();
    expect(https, hasLength(1));
  });

  test('소켓에 붙지 못했거나 보내지 않았다는 답이면 쓰기도 https 로 보낸다', () async {
    answer = (r) async {
      r.response
        ..statusCode = 503
        ..headers.set('x-harkroom-not-sent', '1');
      await r.response.close();
    };
    await api().markInboxRead([1]);
    expect(https, hasLength(1));
    route = DirectRoute(socket: '${dir.path}/none', door: key, giveUp: () {});
    await api().markInboxRead([2]);
    expect(https, hasLength(2));
  });

  test('세션 불일치 403 은 길을 버리고 https 로 다시 보낸다. 다른 403 은 그대로다', () async {
    answer = (r) => code(r, 403, 'direct_session_mismatch');
    await api().markInboxRead([1]);
    expect((gaveUp, https.length), (1, 1));
    answer = (r) => code(r, 403, 'forbidden');
    await expectLater(api().markInboxRead([1]), throwsA(isA<ApiError>().having((e) => e.status, 'status', 403)));
    expect((gaveUp, https.length), (1, 1));
  });

  test('응답 시간 재기는 시한이 지나면 요청을 거둔다', () async {
    answer = (r) async {
      await r.response.done.then((_) {}, onError: (_) {});
    };
    final client = api();
    final took = Stopwatch()..start();
    await expectLater(client.probeResponseTime(), throwsA(noDoor));
    expect(took.elapsed, lessThan(const Duration(seconds: 9)));
    expect(https, isEmpty);
  }, timeout: const Timeout(Duration(seconds: 20)));

  group('소켓', () {
    test('직접 길로 붙고, 4403 은 길을 버리는 끊김으로 낸다', () async {
      answer = (r) async {
        final ws = await WebSocketTransformer.upgrade(r);
        ws.add('hello');
        await ws.close(wsCloseOrigin);
      };
      final c = await RealWsConnection.connectBy(route, Uri.parse('wss://a.example.com/ws?ticket=x'), (_) => throw StateError('https'));
      expect(await c.messages.toList(), ['hello']);
      expect(direct, ['GET /ws?ticket=x']);
      expect((c.closeCode, gaveUp), (null, 1));
    });

    test('보낸 뒤 실패하면 같은 티켓을 https 에 쓰지 않는다. 붙지 못했을 때만 쓴다', () async {
      answer = (r) => code(r, 403, 'direct_session_mismatch');
      var viaHttps = 0;
      Future<WsConnection> other(Uri _) {
        viaHttps++;
        throw const SocketException('x');
      }

      final url = Uri.parse('wss://a.example.com/ws?ticket=x');
      await expectLater(RealWsConnection.connectBy(route, url, other), throwsA(isA<DirectCut>()));
      expect((viaHttps, gaveUp), (0, 1));
      final none = DirectRoute(socket: '${dir.path}/none', door: key, giveUp: () {});
      await expectLater(RealWsConnection.connectBy(none, url, other), throwsA(isA<SocketException>()));
      expect(viaHttps, 1);
    });
  });
}
