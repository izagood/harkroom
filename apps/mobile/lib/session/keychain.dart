import 'package:flutter_secure_storage/flutter_secure_storage.dart';

/// 이 앱이 키체인에 두는 모든 항목의 접근성 — **이 기기에서만**, 첫 잠금 해제 뒤에.
///
/// - `first_unlock` 계열인 이유: 화면이 잠긴 동안 백그라운드에서 깨어난 코드(푸시)가 세션을 읽어야 한다.
///   `unlocked` 면 그때 못 읽고, 앱은 그것을 "로그아웃"으로 오해한다.
/// - `_this_device` 인 이유(SEC-6): 세션 토큰·찾은 말이 iCloud 키체인·암호화 백업을 타고 **다른 기기로
///   옮겨지지 않게** 한다. 새 폰에서는 다시 로그인한다.
const IOSOptions harkroomKeychainOptions =
    IOSOptions(accessibility: KeychainAccessibility.first_unlock_this_device);

/// 옮기기를 마쳤다는 표시. 값은 [_migratedValue] 하나뿐이다 — 다른 값이면 다시 옮긴다.
const String keychainMigrationMarkerKey = 'harkroom.keychain.accessibility';
const String _migratedValue = 'first_unlock_this_device';

/// 옛 판(`first_unlock`)으로 저장된 항목을 [harkroomKeychainOptions] 로 옮긴다 — 프로세스마다 한 번만 돈다.
///
/// 플러그인(flutter_secure_storage_darwin 0.4.3)은 읽을 때 다른 접근성으로 저장된 항목도 찾고, 쓸 때 그런
/// 항목을 지운 뒤 새 접근성으로 다시 넣는다. 그래서 "전부 읽고 같은 값으로 다시 쓰기"가 곧 옮기기다.
/// 쓰지 않고 두면 옛 항목은 다음에 그 키를 쓸 때까지 `first_unlock`(기기 밖으로 옮겨질 수 있음)으로 남는다.
///
/// 실패는 **삼킨다** — 표시를 남기지 않으니 다음 기동에 다시 돈다. 옮기기가 실패해도 읽기는 옛 항목을 찾으므로
/// 세션이 사라지지 않는다.
Future<void> ensureKeychainMigrated([FlutterSecureStorage storage = const FlutterSecureStorage()]) =>
    _migration ??= migrateKeychainAccessibility(storage);

Future<void>? _migration;

/// [ensureKeychainMigrated] 의 본체 — 시험이 직접 부른다.
Future<void> migrateKeychainAccessibility(FlutterSecureStorage storage) async {
  try {
    final marker = await storage.read(key: keychainMigrationMarkerKey, iOptions: harkroomKeychainOptions);
    if (marker == _migratedValue) return;
    final all = await storage.readAll(iOptions: harkroomKeychainOptions);
    for (final e in all.entries) {
      if (e.key == keychainMigrationMarkerKey) continue;
      await storage.write(key: e.key, value: e.value, iOptions: harkroomKeychainOptions);
    }
    await storage.write(key: keychainMigrationMarkerKey, value: _migratedValue, iOptions: harkroomKeychainOptions);
  } on Object {
    // 기기가 아직 한 번도 안 풀렸거나 키체인이 잠깐 막힌 것 — 다음 기동에 다시 한다.
  }
}
