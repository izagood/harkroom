import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/session/keychain.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('이 앱의 키체인 항목은 이 기기에서만, 첫 잠금 해제 뒤에 읽힌다(SEC-6)', () {
    expect(harkroomKeychainOptions.params['accessibility'], 'first_unlock_this_device');
  });

  test('옮기기는 값을 그대로 두고 끝났다는 표시를 남긴다 — 두 번째는 다시 쓰지 않는다', () async {
    FlutterSecureStorage.setMockInitialValues({
      'harkroom.sessions': '{"active":"k1"}',
      'harkroom.search.recent.k1': '["a"]',
    });
    const storage = FlutterSecureStorage();
    await migrateKeychainAccessibility(storage);
    final all = await storage.readAll();
    expect(all['harkroom.sessions'], '{"active":"k1"}');
    expect(all['harkroom.search.recent.k1'], '["a"]');
    expect(all[keychainMigrationMarkerKey], 'first_unlock_this_device');

    // 표시가 있으면 손대지 않는다: 그 사이 지운 키가 되살아나지 않는다.
    await storage.delete(key: 'harkroom.search.recent.k1');
    await migrateKeychainAccessibility(storage);
    expect((await storage.readAll()).containsKey('harkroom.search.recent.k1'), isFalse);
  });
}
