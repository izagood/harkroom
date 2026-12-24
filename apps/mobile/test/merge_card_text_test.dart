import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/merge_card_text.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/ask_card.dart';

/// 머지 권한 카드의 서버 글이 앱 언어로 나오는가 — 데스크톱 test/mergeCardText.test.tsx 와 짝이다.
void main() {
  final en = stringsFor('en');
  final ko = stringsFor('ko');
  final hangul = RegExp('[가-힣]');
  const reason = 'PR 12 머지가 권한 없음(notgranted)으로 막혔다 — ready';
  const body = '권한 요청 · @lead\n머지 `example/todo-app`\n이유: $reason';
  Map<String, Object?> meta(String kind) => {
        'kind': 'ask',
        'ask': {
          'to': {'kind': 'human'},
          'options': [
            {'id': 'approve_new_mandate', 'label': '이 스레드로 위임장 만들고 더하기'},
            {'id': 'deny', 'label': '거절'},
          ],
        },
        'permissionRequest': {
          'kind': kind,
          'status': 'pending',
          'line': {'cap': kind, 'scope': 'repo:example/todo-app', 'limits': <String, Object?>{}},
          'bodyTargetLine': '머지 `example/todo-app`',
        },
      };

  test('본문: 영어 앱은 영어, 한국어 앱은 한국어, 다른 카드는 그대로', () {
    expect(permissionCardBody(body, meta('merge'), t: en),
        'Permission request · @lead\nReason: Merging PR #12 was blocked: no permission yet (not_granted) — ready');
    expect(permissionCardBody(body, meta('merge'), t: ko), '권한 요청 · @lead\n이유: PR #12 머지가 권한 없음(not_granted)으로 막혔다 — ready');
    expect(permissionCardBody(body, meta('tool'), t: en), '권한 요청 · @lead\n이유: $reason');
  });

  test('네 거절 까닭과 CI 카드 줄·물음·답한 이름에 한국어가 남지 않는다', () {
    for (final why in ['사람이 띄운 턴이 아니라서(causenothuman)', 'CI 가 초록이 아니라서(cinotgreen)', '위임장에 맞는 머지 줄이 없어서(nomandateline)', '권한 없음(notgranted)으로']) {
      expect(mergeReasonText('PR 12 머지가 $why 막혔다 — ready', en), allOf(contains('PR #12'), endsWith(' — ready'), isNot(contains(hangul))));
    }
    const ci = '권한 요청 · @lead\nCI 실패 무시하고 이번 한 번 머지 `example/todo-app` PR #12 · head 0123abcde\n실패한 체크: `build`\n이유: ready';
    expect(mergeBodyText(ci, en), isNot(contains(hangul)));
    expect(mergePromptText('CI 실패를 무시하고 이번 한 번 머지할까?', en), isNot(contains(hangul)));
    for (final id in ['approve_mandate', 'approve_new_mandate', 'deny']) {
      expect(mergeOptionLabel(id, en), isNot(contains(hangul)));
    }
  });

  test('모르는 꼴과 에이전트가 쓴 말은 그대로', () {
    expect(mergeReasonText('PR 12 머지가 새로운 까닭으로 막혔다 — x', en), 'PR 12 머지가 새로운 까닭으로 막혔다 — x');
    expect(mergeReasonText('PR 12 머지가 권한 없음(notgranted)으로 막혔다 — 검토 끝', en), endsWith(' — 검토 끝'));
  });
}
