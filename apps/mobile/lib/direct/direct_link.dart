/// 로그인 세션 하나의 직접 연결 — 서버에 묻고, 필요하면 등록하고, 붙고, 끊기면 다시 붙는다.
///
/// - 묻기와 등록은 늘 https 로 한다. **서버가 이 키를 받아 준다고 답한 뒤에만** 네이티브 쪽을 연다.
/// - 앱이 뒤로 가면([pause]) 바로 닫고, 돌아오면([resume]) https 로 시작해 뒤에서 다시 붙는다.
/// - 못 붙는 것은 고장이 아니다. 요청은 https 로 간다.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';

import '../api/api_client.dart';
import '../api/api_error.dart';
import '../session/keychain.dart';
import 'direct_client.dart';
import 'direct_native.dart';

/// 기기 키를 두는 자리. 이 기기에서만, 첫 잠금 해제 뒤에([harkroomKeychainOptions]).
abstract class DirectKeyStore {
  Future<String?> read(String community);
  Future<void> write(String community, String secret);
  Future<void> delete(String community);
}

class KeychainDirectKeys implements DirectKeyStore {
  const KeychainDirectKeys([this._storage = const FlutterSecureStorage()]);

  final FlutterSecureStorage _storage;
  static String _at(String community) => 'harkroom.direct.$community';

  @override
  Future<String?> read(String community) => _storage.read(key: _at(community), iOptions: harkroomKeychainOptions);
  @override
  Future<void> write(String community, String secret) =>
      _storage.write(key: _at(community), value: secret, iOptions: harkroomKeychainOptions);
  @override
  Future<void> delete(String community) => _storage.delete(key: _at(community), iOptions: harkroomKeychainOptions);
}

const Duration directRetryFirst = Duration(seconds: 5);
const Duration directRetryMax = Duration(minutes: 5);

/// 이만큼 쓸 수 있었으면 잘 되던 길이다 — 기다림을 처음부터 센다.
const Duration directHeldWell = Duration(minutes: 1);

class DirectLink {
  DirectLink({
    required this.baseUrl,
    required this.community,
    required ApiClient https,
    required DirectNative native,
    required DirectKeyStore keys,
    this.onChange,
    String? folder,
  })  : _https = https,
        _native = native,
        _keys = keys,
        _folder = folder ?? '${Directory.systemTemp.path.replaceAll(RegExp(r'/+$'), '')}/hk';

  final String baseUrl;
  final String community;

  /// 묻기와 등록에 쓴다. 직접 길을 타지 않는 클라이언트여야 한다.
  final ApiClient _https;
  final DirectNative _native;
  final DirectKeyStore _keys;
  final String _folder;

  /// 쓸 수 있는지가 바뀌었다.
  final void Function(bool usable)? onChange;

  DirectHandle? _handle;
  DirectRoute? _route;
  Timer? _retry;
  Duration _wait = directRetryFirst;
  Stopwatch? _usableFor;

  /// 올릴 때마다 앞서 돌던 붙기는 버려진다.
  int _turn = 0;
  bool _running = false;
  bool _over = false;

  DirectRoute? get route => _route;

  void resume() {
    if (_running || _over) return;
    _running = true;
    _wait = directRetryFirst;
    unawaited(_attach(++_turn));
  }

  void pause() {
    _running = false;
    _turn++;
    _retry?.cancel();
    _drop();
  }

  /// 다시 쓰지 않는다(로그아웃·전환).
  void dispose() {
    pause();
    if (_over) return;
    _over = true;
    _https.close();
  }

  void _drop() {
    final was = _route != null;
    _route = null;
    _handle?.close();
    _handle = null;
    if (was) onChange?.call(false);
  }

  void _later(int turn) {
    if (turn != _turn) return;
    if ((_usableFor?.elapsed ?? Duration.zero) >= directHeldWell) _wait = directRetryFirst;
    _usableFor = null;
    _drop();
    _retry?.cancel();
    _retry = Timer(_wait, () => unawaited(_attach(turn)));
    final next = _wait * 2;
    _wait = next > directRetryMax ? directRetryMax : next;
  }

  Future<void> _attach(int turn) async {
    try {
      final plan = await _ask(turn);
      if (turn != _turn) return;
      if (plan == null) {
        _wait = directRetryMax;
        return _later(turn);
      }
      final door = DirectRoute.newDoor();
      final uri = Uri.parse(baseUrl);
      late final DirectHandle handle;
      handle = _handle = _native.open(
        {
          'secret': plan.secret,
          'view': plan.view,
          'host': uri.hasPort ? '${uri.host}:${uri.port}' : uri.host,
          'dir': _folder,
          'door': door,
        },
        onUsable: (usable) {
          if (turn != _turn || !identical(_handle, handle)) return;
          if (usable == (_route != null)) return;
          _route = usable ? DirectRoute(socket: handle.socket, door: door, giveUp: () => _refused(turn, handle)) : null;
          if (usable) _usableFor = Stopwatch()..start();
          onChange?.call(usable);
        },
        onEnded: () {
          handle.close();
          if (identical(_handle, handle)) _later(turn);
        },
      );
    } on ApiError catch (e) {
      // 401 은 로그인이 끝난 것, 404 는 이 길을 모르는 옛 서버다. 로그인 판정은 앱의 다른 요청이 한다.
      if (turn == _turn && e.status < 500) _wait = directRetryMax;
      _later(turn);
    } on Object catch (e) {
      if (kDebugMode) debugPrint('direct: ${e.runtimeType}');
      _later(turn);
    }
  }

  void _refused(int turn, DirectHandle handle) {
    if (turn != _turn || !identical(_handle, handle)) return;
    _usableFor = null;
    _wait = directRetryMax;
    _later(turn);
  }

  /// 붙어도 되면 비밀 키와 서버의 답을, 아니면 null. **물을 때마다 새로 받는다** — 폐기·꺼짐이 여기서 드러난다.
  Future<({String secret, Map<String, Object?> view})?> _ask(int turn) async {
    var view = await _https.deviceKey();
    var kept = _Kept.parse(await _keys.read(community));
    if (turn != _turn) return null;
    // 키는 로그인 세션마다 새로 만든다. 새 세션이면 서버에 키가 없으니 옛 키를 다시 쓰지 않는다.
    if (kept == null || view['publicKey'] != kept.publicKey) {
      if (view['canRegister'] != true) return null;
      final made = _native.newKey();
      kept = _Kept(made.secret, made.publicKey);
      final c = await _https.deviceKeyChallenge();
      final sig = _native.prove(secret: made.secret, account: c.accountId, nonce: c.nonce);
      if (turn != _turn) return null;
      // 등록보다 먼저 둔다 — 등록한 뒤 못 적으면 다음에 또 등록해야 한다.
      await _keys.write(community, kept.encode());
      if (turn != _turn) return null;
      await _https.registerDeviceKey(publicKey: made.publicKey, nonce: c.nonce, signature: sig);
      view = await _https.deviceKey();
    }
    final direct = view['direct'];
    if (view['publicKey'] != kept.publicKey || direct is! Map || direct['requests'] != true) return null;
    return (secret: kept.secret, view: view);
  }
}

class _Kept {
  const _Kept(this.secret, this.publicKey);

  final String secret;
  final String publicKey;

  static _Kept? parse(String? raw) {
    if (raw == null) return null;
    try {
      final v = jsonDecode(raw);
      if (v is Map && v['secret'] is String && v['publicKey'] is String) {
        return _Kept(v['secret'] as String, v['publicKey'] as String);
      }
    } on FormatException {
      // 새로 만든다.
    }
    return null;
  }

  String encode() => jsonEncode({'secret': secret, 'publicKey': publicKey});
}

/// 앱이 직접 연결을 쓰는 데 필요한 것. [AppState] 에 넘긴다.
class DirectSetup {
  const DirectSetup({required this.native, required this.keys});

  final DirectNative native;
  final DirectKeyStore keys;

  /// 라이브러리가 든 iOS 빌드에서만 있다.
  static DirectSetup? forApp() {
    final native = DirectNative.load();
    return native == null ? null : DirectSetup(native: native, keys: const KeychainDirectKeys());
  }

  DirectLink link(String baseUrl, String community, ApiClient https, void Function(bool usable) onChange) =>
      DirectLink(baseUrl: baseUrl, community: community, https: https, native: native, keys: keys, onChange: onChange);

  /// 로그아웃 — 이 기기의 키를 지운다. 못 지워도 로그아웃을 막지 않는다: 서버 쪽 키는 세션과 함께 죽는다.
  Future<void> forget(String community) async {
    try {
      await keys.delete(community);
    } on Object {
      // 다음 로그인은 이 키를 쓰지 않는다(새 세션이면 새로 만든다).
    }
  }
}
