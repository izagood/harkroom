import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/merge_card_text.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/ask_card.dart';
import 'package:harkroom/theme.dart';

/// 머지 권한 카드의 서버 글이 앱 언어로 나오는가 — 데스크톱 test/mergeCardText.test.tsx 와 짝이다.
void main() {
  final en = stringsFor('en');
  final ko = stringsFor('ko');
  final hangul = RegExp('[가-힣]');
  const reason = 'PR 12 머지가 권한 없음(notgranted)으로 막혔다 — ready';
  const body = '권한 요청 · @lead\n머지 `example/todo-app`\n이유: $reason';
  Map<String, Object?> meta(String kind, {Object? once = const {'number': 12, 'reason': 'not_granted'}}) => {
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
          'once': once,
          'line': {'cap': kind, 'scope': 'repo:example/todo-app', 'limits': <String, Object?>{}},
          'bodyTargetLine': '머지 `example/todo-app`',
        },
      };

  test('본문: 영어 앱은 영어, 한국어 앱은 한국어, 다른 카드는 그대로', () {
    expect(permissionCardBody(body, meta('merge'), t: en),
        'Permission request · @lead\nReason: Merging PR #12 was blocked because the agent doesn\'t have permission yet (not_granted) — ready');
    expect(permissionCardBody(body, meta('merge'), t: ko), '권한 요청 · @lead\n이유: PR #12 머지가 권한 없음(not_granted)으로 막혔다 — ready');
    expect(permissionCardBody(body, meta('tool'), t: en), '권한 요청 · @lead\n이유: $reason');
  });

  test('네 거절 까닭과 CI 카드 줄·물음·답한 이름에 한국어가 남지 않는다', () {
    for (final (why, code) in [
      ('사람이 띄운 턴이 아니라서(causenothuman)', 'cause_not_human'),
      ('CI 가 초록이 아니라서(cinotgreen)', 'ci_not_green'),
      ('위임장에 맞는 머지 줄이 없어서(nomandateline)', 'no_mandate_line'),
      ('권한 없음(notgranted)으로', 'not_granted'),
    ]) {
      expect(mergeReasonText('PR 12 머지가 $why 막혔다 — ready', meta('merge', once: {'number': 12, 'reason': code}), en), allOf(contains('PR #12'), endsWith(' — ready'), isNot(contains(hangul))));
    }
    const ci = '권한 요청 · @lead\nCI 실패 무시하고 이번 한 번 머지 `example/todo-app` PR #12 · head 0123abcde\n실패한 체크: `build`\n이유: ready';
    expect(mergeBodyText(ci, meta('merge'), en), isNot(contains(hangul)));
    expect(mergePromptText('CI 실패를 무시하고 이번 한 번 머지할까?', en), isNot(contains(hangul)));
    for (final id in ['approve_mandate', 'approve_new_mandate', 'deny']) {
      expect(mergeOptionLabel(id, en), isNot(contains(hangul)));
    }
  });

  test('모르는 꼴과 에이전트가 쓴 말은 그대로', () {
    expect(mergeReasonText('PR 12 머지가 새로운 까닭으로 막혔다 — x', meta('merge'), en), 'PR 12 머지가 새로운 까닭으로 막혔다 — x');
    expect(mergeReasonText('PR 12 머지가 권한 없음(notgranted)으로 막혔다 — 검토 끝', meta('merge'), en), endsWith(' — 검토 끝'));
  });

  test('서버 기록의 PR 번호·까닭과 맞을 때만 번역한다', () {
    for (final once in [null, <String, Object?>{}, {'number': 13, 'reason': 'not_granted'}, {'number': 12, 'reason': 'ci_not_green'}, {'number': 12}]) {
      expect(mergeReasonText(reason, meta('merge', once: once), en), reason, reason: '$once');
    }
    expect(permissionCardBody(body, meta('merge', once: null), t: en), endsWith('Reason: $reason'));
    // 서버는 모르는 까닭을 not_granted 로 적는다.
    expect(mergeReasonText(reason, meta('merge', once: {'number': 12, 'reason': 'something_new'}), en), contains('(not_granted)'));
    // 거울 카드에도 같은 칸이 실린다.
    final mirror = meta('merge');
    mirror['permissionMirror'] = mirror.remove('permissionRequest');
    expect(mergeReasonText(reason, mirror, en), contains('(not_granted)'));
  });

  test('만료 시각은 보는 사람의 시간대와 앱 언어로, 읽을 수 없는 값은 그대로', () {
    const iso = '2026-12-25T14:00:00.000Z';
    DateTime Function(DateTime) zone(int hours) => (at) => at.toUtc().add(Duration(hours: hours));
    expect(mergeExpiryText(iso, en, toLocal: zone(9)), 'Dec 25, 11:00 PM');
    expect(mergeExpiryText(iso, ko, toLocal: zone(9)), '12월 25일 오후 11:00');
    expect(mergeExpiryText(iso, en, toLocal: zone(-8)), 'Dec 25, 6:00 AM');
    expect(mergeExpiryText(iso, ko, toLocal: zone(14)), '12월 26일 오전 4:00');
    expect(mergeExpiryText(iso, en, toLocal: zone(-2)), 'Dec 25, 12:00 PM');
    expect(mergeExpiryText(iso, en), en.mergeCardExpiry(DateTime.parse(iso).toLocal()));
    for (final bad in ['', 'soon', '1', '2026-13-45T99:00:00Z', '2026-12-25', '2026-12-25T14:00:00']) {
      expect(mergeExpiryText(bad, en), bad);
    }
  });

  testWidgets('카드 화면: 기한은 보는 사람의 시각, once 없는 카드의 흉내 낸 문장과 다른 카드의 기한은 원문', (tester) async {
    const iso = '2026-12-25T14:00:00.000Z';
    Future<void> show(Map<String, Object?> m, String lang, {String expires = iso}) async {
      final tree = <Object?>[
        {'version': '1.0', 'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId}},
        {
          'version': '1.0',
          'updateComponents': {
            'surfaceId': 's1',
            'components': [
              {'id': 'root', 'component': 'Column', 'children': ['agent-note', 'scope']},
              {'id': 'agent-note', 'component': 'Text', 'text': reason, 'variant': 'body'},
              {'id': 'scope', 'component': 'ScopeList', 'rows': [{'field': 'repo', 'value': 'example/todo-app'}, {'field': 'expires', 'value': expires}]},
            ],
          },
        },
      ];
      final msg = MessageRow.fromJson({
        'id': 'm1', 'seq': 1, 'channelId': 'c1', 'authorId': 'a1', 'body': 'b', 'kind': 'user', 'meta': m,
        'createdAt': '2026-12-24T14:00:00Z', 'uiOrigin': 'server_grant', 'cardUi': tree,
      });
      await tester.pumpWidget(MaterialApp(
        theme: harkroomTheme(Brightness.light),
        home: I18n(
          strings: stringsFor(lang),
          child: Scaffold(body: CardUiView(message: msg, origin: 'server_grant', tree: tree, api: ApiClient(baseUrl: 'http://h', token: 't'))),
        ),
      ));
    }

    await show(meta('merge'), 'en');
    expect(find.text('Expires: ${mergeExpiryText(iso, en)}'), findsOneWidget);
    expect(find.textContaining('Merging PR #12'), findsOneWidget);
    await show(meta('merge'), 'ko');
    expect(find.text('기한: ${mergeExpiryText(iso, ko)}'), findsOneWidget);
    await show(meta('merge', once: null), 'en', expires: 'soon');
    expect(find.text('Expires: soon'), findsOneWidget);
    expect(find.text(reason), findsOneWidget);
    await show(meta('tool'), 'en');
    expect(find.text('Expires: $iso'), findsOneWidget);
  });
}
