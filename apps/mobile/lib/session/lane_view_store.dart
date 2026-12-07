import 'package:flutter_secure_storage/flutter_secure_storage.dart';

import 'keychain.dart';

/// 스레드 머리 「대화 / 전체」 스위치(CL-6b)를 **이 기기·이 커뮤니티 계정**에 기억한다 — 데스크톱 `laneView.ts` 가
/// 내 계정 id 를 붙인 키로 기억하는 것과 같다(커뮤니티 키가 곧 그 계정이다).
///
/// 키체인에 두는 이유는 [PlanFoldStore] 와 같다. 읽기·쓰기 실패는 **삼킨다** — 기억이 비면 기본값 「대화」로 그린다.
/// `all` 만 적고 「대화」는 지운다(기본값을 굳이 적지 않는다).
abstract class LaneViewStore {
  const LaneViewStore();

  factory LaneViewStore.keychain() = KeychainLaneViewStore;

  factory LaneViewStore.inMemory() = MemoryLaneViewStore;

  Future<bool> loadAll(String communityKey);

  Future<void> saveAll(String communityKey, bool all);

  /// 로그아웃할 때 지운다.
  Future<void> delete(String communityKey);
}

class KeychainLaneViewStore extends LaneViewStore {
  KeychainLaneViewStore();

  static const _options = harkroomKeychainOptions;
  final _storage = const FlutterSecureStorage();

  String _key(String communityKey) => 'harkroom.laneView.$communityKey';

  @override
  Future<bool> loadAll(String communityKey) async {
    try {
      await ensureKeychainMigrated(_storage);
      return await _storage.read(key: _key(communityKey), iOptions: _options) == 'all';
    } on Object {
      return false;
    }
  }

  @override
  Future<void> saveAll(String communityKey, bool all) async {
    try {
      await ensureKeychainMigrated(_storage);
      if (all) {
        await _storage.write(key: _key(communityKey), value: 'all', iOptions: _options);
      } else {
        await _storage.delete(key: _key(communityKey), iOptions: _options);
      }
    } on Object {
      /* 기억 못 해도 이번 화면은 바뀐다 */
    }
  }

  @override
  Future<void> delete(String communityKey) => saveAll(communityKey, false);
}

class MemoryLaneViewStore extends LaneViewStore {
  MemoryLaneViewStore();

  final Map<String, bool> values = {};

  @override
  Future<bool> loadAll(String communityKey) async => values[communityKey] ?? false;

  @override
  Future<void> saveAll(String communityKey, bool all) async {
    if (all) {
      values[communityKey] = true;
    } else {
      values.remove(communityKey);
    }
  }

  @override
  Future<void> delete(String communityKey) async => values.remove(communityKey);
}
