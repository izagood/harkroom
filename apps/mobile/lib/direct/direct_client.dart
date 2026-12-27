/// 직접 길이 있으면 그리로, 없으면 https 로 보내는 HTTP 클라이언트.
///
/// 되돌아가는 규칙은 데스크톱 `packages/desktop/src/lib/api.ts` 와 같다:
/// - **서버에 닿지 않은 것이 분명하면** 무엇이든 https 로 보낸다.
/// - 보낸 뒤 끊겼으면 읽기와 **중복 방지 열쇠가 실린 요청만** https 로 다시 보낸다. 같은 요청을 그대로 다시 보내므로 열쇠도 같다.
///   그 밖의 쓰기는 서버가 받았는지 모르니 실패로 둔다.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:http/http.dart' as http;
import 'package:http/io_client.dart';

/// 앱 입구가 「서버로 아무것도 보내지 않았다」고 답할 때의 머리(`crates/harkroom-direct` 의 `NOT_SENT`).
const String _notSent = 'x-harkroom-not-sent';

/// 소켓에 붙지 못했다 — 보낸 것이 없다.
class DirectNotReached implements Exception {}

/// 직접 길로 보낸 뒤 끊겼다. 원래 오류의 글에는 [DirectRoute.door] 가 든 주소가 붙을 수 있어 옮기지 않는다.
class DirectCut implements Exception {
  @override
  String toString() => 'direct connection cut';
}

/// 지금 열려 있는 직접 길 하나.
class DirectRoute {
  DirectRoute({required this.socket, required this.door, required this.giveUp});

  final String socket;

  /// 경로 첫 칸에 싣는 열쇠. 로그에도 서버로도 나가지 않는다.
  final String door;

  /// 이 길을 버린다 — 서버가 이 로그인을 이 길로 받지 않는다고 했을 때.
  final void Function() giveUp;

  static String newDoor() {
    final r = Random.secure();
    return [for (var i = 0; i < 32; i++) r.nextInt(256).toRadixString(16).padLeft(2, '0')].join();
  }

  HttpClient newClient() => HttpClient()
    ..findProxy = ((_) => 'DIRECT')
    // 앱 입구는 압축을 풀지 않은 길이로 답이 온전한지 가린다.
    ..autoUncompress = false
    ..connectionFactory = (_, _, _) async {
      final task = await Socket.startConnect(InternetAddress(socket, type: InternetAddressType.unix), 0);
      return ConnectionTask.fromSocket(
          task.socket.onError((Object _, _) => throw DirectNotReached()), task.cancel);
    };

  Uri at(Uri url, {String scheme = 'http'}) =>
      Uri.parse('$scheme://localhost/$door${url.path}${url.hasQuery ? '?${url.query}' : ''}');
}

/// 직접 길로 보내지 않는 요청.
///
/// - `/auth/`(로그인·로그아웃·비밀번호·기기 키): 세션이 지워지는 순간 연결도 닫혀 답을 잃는다.
/// - 계정 삭제도 같다.
/// - 첨부 바이트: 큰 파일은 https 에 남긴다.
bool staysOnHttps(String method, String path) {
  if (path.startsWith('/auth/') && path != '/auth/me') return true;
  if (method == 'DELETE' && path.startsWith('/accounts/')) return true;
  if (path == '/uploads') return true;
  return method == 'GET' && path.startsWith('/attachments/');
}

class DirectFirstClient extends http.BaseClient {
  DirectFirstClient({required String baseUrl, required this.route, http.Client? https})
      : _base = Uri.parse(baseUrl),
        _https = https ?? http.Client();

  final Uri _base;
  final http.Client _https;

  /// 지금 쓸 수 있는 직접 길. 요청마다 묻는다.
  final DirectRoute? Function() route;

  @override
  Future<http.StreamedResponse> send(http.BaseRequest request) async {
    final r = route();
    final url = request.url;
    if (r == null || request is! http.Request || url.origin != _base.origin || staysOnHttps(request.method, url.path)) {
      return _https.send(request);
    }
    final again = _copy(request, url);
    final read = request.method == 'GET' || request.method == 'HEAD';
    final keyed = request.headers.keys.any((k) => k.toLowerCase() == 'idempotency-key');
    try {
      final res = await _direct(r, request);
      if (res != null) return res;
    } on http.RequestAbortedException {
      throw http.RequestAbortedException(url);
    } on Object catch (e) {
      if (!read && !keyed && e is! DirectNotReached) throw DirectCut();
    }
    return _https.send(again);
  }

  /// 답을 끝까지 받아 돌려준다. 서버가 이 요청을 다루지 않은 것이 분명하면 null.
  Future<http.StreamedResponse?> _direct(DirectRoute r, http.Request request) async {
    final client = IOClient(r.newClient());
    try {
      final res = await client.send(_copy(request, r.at(request.url)));
      final chunked = res.headers['transfer-encoding']?.toLowerCase() == 'chunked';
      final body = await res.stream.toBytes();
      if (res.headers.containsKey(_notSent)) return null;
      // 길이를 모르는 답은 잘렸는지 가릴 수 없다.
      if (res.contentLength == null && !chunked && body.isNotEmpty) throw const HttpException('reply cut');
      if (res.statusCode == HttpStatus.forbidden && _refusedHere(body)) {
        r.giveUp();
        return null;
      }
      return http.StreamedResponse(http.ByteStream.fromBytes(body), res.statusCode,
          contentLength: body.length, request: request, headers: res.headers, reasonPhrase: res.reasonPhrase);
    } finally {
      client.close();
    }
  }

  /// 직접 길이라서 거절했다 — 라우트에 닿기 전이라 다시 보내도 두 번이 아니다. 로그아웃이 아니다.
  static bool _refusedHere(List<int> body) {
    try {
      final v = jsonDecode(utf8.decode(body, allowMalformed: true));
      final code = v is Map && v['error'] is Map ? (v['error'] as Map)['code'] : null;
      return code == 'direct_session_mismatch' || code == 'direct_not_allowed';
    } on FormatException {
      return false;
    }
  }

  static http.Request _copy(http.Request from, Uri url) {
    final trigger = from is http.Abortable ? (from as http.Abortable).abortTrigger : null;
    return http.AbortableRequest(from.method, url, abortTrigger: trigger)
      ..headers.addAll(from.headers)
      ..bodyBytes = from.bodyBytes;
  }

  @override
  void close() => _https.close();
}
