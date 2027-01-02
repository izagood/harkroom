import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/i18n/system_text.dart';

/// 외부 봇 표지 — 옛 서버(칸 없음)에서는 외부가 아니고, 부른 줄은 표지로 글을 만든다.
void main() {
  Map<String, Object?> account([Map<String, Object?> more = const {}]) =>
      {'id': 'x1', 'handle': 'outbot', 'displayName': 'Out Bot', 'kind': 'agent', ...more};

  test('external 칸이 없거나 거짓이면 외부가 아니다', () {
    expect(AccountView.fromJson(account()).isExternal, isFalse);
    expect(AccountView.fromJson(account({'external': false})).isExternal, isFalse);
    expect(AccountView.fromJson(account({'external': true})).isExternal, isTrue);
  });

  test('부른 줄의 상태와 까닭을 글로 적고, 모르는 까닭은 코드로 둔다', () {
    final accounts = {'x1': AccountView.fromJson(account({'external': true}))};
    MessageRow row(Map<String, Object?> call) => MessageRow.fromJson({
          'id': 'm1', 'seq': 1, 'channelId': 'c1', 'authorId': 'u1', 'body': 'fallback', 'kind': 'system',
          'createdAt': '2027-01-01T00:00:00.000Z', 'meta': {'externalCall': call},
        });
    String? text(Map<String, Object?> call) => externalCallText(row({'agentId': 'x1', ...call}), accounts, stringsFor('ko'));
    expect(text({'state': 'answered', 'seconds': 8}), contains('8초'));
    expect(text({'state': 'failed', 'reason': 'unreachable'}), contains('닿지 못했다'));
    expect(text({'state': 'failed', 'reason': 'brand_new'}), contains('brand_new'));
    expect(text({'state': 'later'}), isNull);
  });
}
