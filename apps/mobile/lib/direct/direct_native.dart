/// `crates/harkroom-phone` 의 C 함수를 부르는 얇은 층. 라이브러리가 없는 빌드(시험·리눅스)에서는 [DirectNative.load] 가 null 이다.
library;

import 'dart:convert';
import 'dart:ffi';
import 'dart:io';

import 'package:ffi/ffi.dart';

typedef _Tell = Void Function(Int32);

@Native<Pointer<Utf8> Function()>(symbol: 'hk_new_key')
external Pointer<Utf8> _newKey();
@Native<Pointer<Utf8> Function(Pointer<Utf8>, Pointer<Utf8>, Pointer<Utf8>)>(symbol: 'hk_prove')
external Pointer<Utf8> _prove(Pointer<Utf8> secret, Pointer<Utf8> account, Pointer<Utf8> nonce);
@Native<Pointer<Void> Function(Pointer<Utf8>, Pointer<NativeFunction<_Tell>>, Pointer<Pointer<Utf8>>)>(symbol: 'hk_open')
external Pointer<Void> _open(Pointer<Utf8> want, Pointer<NativeFunction<_Tell>> tell, Pointer<Pointer<Utf8>> answer);
@Native<Void Function(Pointer<Void>)>(symbol: 'hk_close')
external void _close(Pointer<Void> handle);
@Native<Void Function(Pointer<Utf8>)>(symbol: 'hk_free')
external void _free(Pointer<Utf8> text);

/// 붙어 있는 동안의 손잡이.
class DirectHandle {
  DirectHandle({required this.socket, required void Function() close}) : _close = close;

  /// 앱의 요청을 넣는 Unix 소켓의 경로.
  final String socket;
  final void Function() _close;
  bool _closed = false;

  /// 여러 번 불러도 된다.
  void close() {
    if (_closed) return;
    _closed = true;
    _close();
  }
}

/// 시험이 대역으로 바꿔 끼운다.
abstract class DirectNative {
  ({String secret, String publicKey}) newKey();

  /// 등록 서명(hex).
  String prove({required String secret, required String account, required String nonce});

  /// 한 번 붙는다. [onUsable] 은 요청을 실어도 되는지, [onEnded] 는 끝(마지막 한 번)이다. 못 열면 [StateError].
  DirectHandle open(Map<String, Object?> want,
      {required void Function(bool usable) onUsable, required void Function() onEnded});

  static DirectNative? load() {
    if (!Platform.isIOS) return null;
    try {
      _free(nullptr);
      return _Library();
    } on ArgumentError {
      return null; // 라이브러리를 넣지 않은 빌드다.
    }
  }
}

class _Library implements DirectNative {
  static String? _take(Pointer<Utf8> p) {
    if (p == nullptr) return null;
    try {
      return p.toDartString();
    } finally {
      _free(p);
    }
  }

  @override
  ({String secret, String publicKey}) newKey() {
    final v = jsonDecode(_take(_newKey()) ?? 'null');
    if (v is! Map) throw StateError('no key');
    return (secret: v['secret'] as String, publicKey: v['publicKey'] as String);
  }

  @override
  String prove({required String secret, required String account, required String nonce}) => using((a) =>
      _take(_prove(secret.toNativeUtf8(allocator: a), account.toNativeUtf8(allocator: a), nonce.toNativeUtf8(allocator: a))) ??
      (throw StateError('no signature')));

  @override
  DirectHandle open(Map<String, Object?> want,
      {required void Function(bool usable) onUsable, required void Function() onEnded}) {
    late final NativeCallable<_Tell> tell;
    late final Pointer<Void> handle;
    tell = NativeCallable<_Tell>.listener((int said) {
      if (said != 2) return onUsable(said == 1);
      tell.close();
      onEnded();
    });
    return using((a) {
      final answer = a<Pointer<Utf8>>()..value = nullptr;
      handle = _open(jsonEncode(want).toNativeUtf8(allocator: a), tell.nativeFunction, answer);
      final said = jsonDecode(_take(answer.value) ?? 'null');
      if (handle == nullptr) {
        tell.close();
        throw StateError('direct: ${said is Map ? said['error'] : 'unknown'}');
      }
      return DirectHandle(socket: (said as Map)['socket'] as String, close: () => _close(handle));
    });
  }
}
