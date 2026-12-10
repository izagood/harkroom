// 자동화 글 알약(시안 v2) — 접힌 「⚡ 이름 ›」 한 줄, 누르면 같은 본문이 그 자리에 펼쳐진다.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/screens/message_tile.dart';

import 'automation_pill_common.dart';

void main() {
  test('automationName — id·name 이 문자열일 때만', () {
    expect(automationName({'automation': {'id': 'a1', 'name': '주간 보고'}}), '주간 보고');
    expect(automationName({'automation': {'name': '주간 보고'}}), isNull);
    expect(automationName({'automation': 'x'}), isNull);
    expect(automationName(const {}), isNull);
  });

  testWidgets('기본은 접힘 — 이름 한 줄과 ⚡ 자동 칩만, 본문은 안 보인다(375pt)', (tester) async {
    final app = (await tester.runAsync(bootApp))!;
    await pumpTiles(tester, app, [row('m1', 1, autoBody, replies: 1)]);
    expect(find.byKey(const Key('automation-chip-m1')), findsOneWidget);
    expect(find.text('Rebelro 일일 요약 → Slack'), findsOneWidget);
    expect(find.byKey(const Key('automation-pill-body')), findsNothing);
    expect(find.textContaining('절차', findRichText: true), findsNothing);
    expect(find.text('답글 1개'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('누르면 펼쳐지고 다시 누르면 접힌다', (tester) async {
    final app = (await tester.runAsync(bootApp))!;
    await pumpTiles(tester, app, [row('m1', 1, autoBody)]);
    await tester.tap(find.byKey(const Key('automation-pill-toggle')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('automation-pill-body')), findsOneWidget);
    expect(find.textContaining('절차', findRichText: true), findsWidgets);
    expect(tester.takeException(), isNull);
    await tester.tap(find.byKey(const Key('automation-pill-toggle')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('automation-pill-body')), findsNothing);
  });

  testWidgets('사람이 친 글은 칩·알약 없이 본문 그대로', (tester) async {
    final app = (await tester.runAsync(bootApp))!;
    await pumpTiles(tester, app, [row('m3', 3, '그냥 말', auto: false)]);
    expect(find.byKey(const Key('automation-chip-m3')), findsNothing);
    expect(find.byKey(const Key('automation-pill-toggle')), findsNothing);
    expect(find.textContaining('그냥 말', findRichText: true), findsOneWidget);
  });
}
