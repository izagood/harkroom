import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_error.dart';
import 'package:harkroom/screens/message_ref_chip.dart';
import 'package:harkroom/state/ref_preview_cache.dart';

String _id(int i) => '00000000-0000-4000-8000-${i.toString().padLeft(12, '0')}';

void main() {
  test('같은 틱의 요청을 모아 50개씩 나눠 묻고, 묻는 중인 id 는 다시 묻지 않는다', () async {
    final calls = <List<String>>[];
    final cache = RefPreviewCache((ids) async {
      calls.add(ids);
      return [for (final id in ids) {'id': id, 'state': 'locked'}];
    });
    for (var i = 0; i < 60; i++) {
      cache.request(_id(i));
    }
    cache.request(_id(0));
    await Future<void>.delayed(Duration.zero);
    cache.request(_id(1)); // 묻는 중
    await Future<void>.delayed(Duration.zero);
    expect(calls.map((c) => c.length), [50, 10]);
    expect(cache[_id(59)]?.state, 'locked');
    cache.request(_id(1)); // 이미 있다
    await Future<void>.delayed(Duration.zero);
    expect(calls.length, 2);
  });

  test('evict 는 그 id 만 잊고 다음 요청에서 다시 묻는다', () async {
    var n = 0;
    final cache = RefPreviewCache((ids) async {
      n++;
      return [for (final id in ids) {'id': id, 'state': 'ok', 'authorId': 'alice', 'excerpt': 'v$n'}];
    });
    cache..request(_id(1))..request(_id(2));
    await Future<void>.delayed(Duration.zero);
    expect(cache[_id(1)]?.str('excerpt'), 'v1');
    cache.evict(_id(1));
    expect(cache[_id(1)], isNull);
    expect(cache[_id(2)], isNotNull);
    cache.request(_id(1));
    await Future<void>.delayed(Duration.zero);
    expect(cache[_id(1)]?.str('excerpt'), 'v2');
  });

  test('404 면 unsupported — 더는 묻지 않는다. 그 밖의 실패는 failed', () async {
    var status = 404;
    var calls = 0;
    final cache = RefPreviewCache((ids) async {
      calls++;
      throw ApiError(status, 'x', 'x');
    });
    cache.request(_id(1));
    await Future<void>.delayed(Duration.zero);
    expect(cache.unsupported, isTrue);
    cache.request(_id(2));
    await Future<void>.delayed(Duration.zero);
    expect(calls, 1);

    cache.clear();
    expect(cache.unsupported, isFalse);
    status = 500;
    cache.request(_id(3));
    await Future<void>.delayed(Duration.zero);
    expect(cache.failed(_id(3)), isTrue);
    expect(cache.unsupported, isFalse);
  });

  test('clear 전에 떠난 요청의 답은 버린다', () async {
    final cache = RefPreviewCache((ids) async {
      await Future<void>.delayed(const Duration(milliseconds: 5));
      return [for (final id in ids) {'id': id, 'state': 'ok'}];
    });
    cache.request(_id(1));
    await Future<void>.delayed(Duration.zero);
    cache.clear();
    await Future<void>.delayed(const Duration(milliseconds: 20));
    expect(cache[_id(1)], isNull);
  });

  test('답에 빠진 id 는 missing', () async {
    final cache = RefPreviewCache((ids) async => const []);
    cache.request(_id(1));
    await Future<void>.delayed(Duration.zero);
    expect(cache[_id(1)]?.state, 'missing');
  });

  test('첫 줄 요약은 마크다운·멘션·링크를 걷고 24자에서 자른다', () {
    expect(refExcerptLine('**hi** @bob see [doc](https://x.io) `code`\nsecond'), 'hi see doc code');
    expect(refExcerptLine('a' * 30), '${'a' * 24}…');
    expect(formatRefBytes(42 * 1024), '42KB');
  });

  test('답이 timeout 안에 안 오면 failed — retryFailed 뒤 다시 묻는다(n3)', () async {
    var calls = 0;
    final slow = Completer<List<Map<String, Object?>>>();
    final cache = RefPreviewCache((ids) {
      calls++;
      if (calls == 1) return slow.future;
      return Future.value([for (final id in ids) {'id': id, 'state': 'deleted'}]);
    }, timeout: const Duration(milliseconds: 20));
    cache.request('a');
    await Future<void>.delayed(const Duration(milliseconds: 60));
    expect(cache.failed('a'), isTrue);
    cache.request('a');
    await Future<void>.delayed(Duration.zero);
    expect(calls, 1, reason: '실패한 id 는 retryFailed 전에는 다시 묻지 않는다');
    cache.retryFailed();
    expect(cache.failed('a'), isFalse);
    cache.request('a');
    await Future<void>.delayed(const Duration(milliseconds: 5));
    expect(calls, 2);
    expect(cache['a']?.state, 'deleted');
  });
}
