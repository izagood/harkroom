import 'package:flutter_secure_storage/flutter_secure_storage.dart';

import 'keychain.dart';

/// 「API 키 사용량」에서 마지막에 고른 기간(1 · 7 · 30). 이 기기에 하나이고 서버로 보내지 않는다.
///
/// 키체인에 두는 이유는 찾기 순서와 같다 — 이 앱에는 다른 기기 저장소가 없다. 읽기·쓰기 실패는 삼키고 기본값으로 연다.
abstract class UsageDaysStore {
  const UsageDaysStore();

  factory UsageDaysStore.keychain() = _KeychainUsageDaysStore;

  factory UsageDaysStore.inMemory([int? days]) = _MemoryUsageDaysStore;

  Future<int?> load();

  Future<void> save(int days);
}

class _KeychainUsageDaysStore extends UsageDaysStore {
  _KeychainUsageDaysStore();

  static const _key = 'harkroom.keyUsage.days';
  final _storage = const FlutterSecureStorage();

  @override
  Future<int?> load() async {
    try {
      await ensureKeychainMigrated(_storage);
      return int.tryParse(await _storage.read(key: _key, iOptions: harkroomKeychainOptions) ?? '');
    } on Object {
      return null;
    }
  }

  @override
  Future<void> save(int days) async {
    try {
      await ensureKeychainMigrated(_storage);
      await _storage.write(key: _key, value: '$days', iOptions: harkroomKeychainOptions);
    } on Object {
      /* 못 쓰면 다음에 기본값으로 연다 */
    }
  }
}

class _MemoryUsageDaysStore extends UsageDaysStore {
  _MemoryUsageDaysStore([this._days]);

  int? _days;

  @override
  Future<int?> load() async => _days;

  @override
  Future<void> save(int days) async => _days = days;
}
