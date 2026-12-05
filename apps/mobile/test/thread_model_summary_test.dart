// 스레드 머리 모델 줄의 요약(디자인 B) — 에이전트 4명 이상이면 한 줄로 접고, 누르면 시트에서 고친다.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/agent_model.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';

AccountView _acc(String id, String handle) => AccountView(
      id: id, handle: handle, displayName: handle, isAgent: true, isDisabled: false, avatarAttachmentId: null,
    );

ThreadAgentModel _row(String id, String? model, String? effort, {bool stale = false}) =>
    ThreadAgentModel(agentId: id, model: model, effort: effort, stale: stale, currentHarness: 'codex');

Future<AppState> _pump(
  WidgetTester tester, {
  required int agents,
  required List<ThreadAgentModel> rows,
  String lang = 'ko',
  Brightness brightness = Brightness.light,
}) async {
  tester.view.physicalSize = const Size(375 * 3, 812 * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.reset);
  final app = AppState(sessions: SessionStore.inMemory());
  addTearDown(app.dispose);
  final ids = [for (var i = 0; i < agents; i++) 'a$i'];
  for (final id in ids) {
    app.accounts[id] = _acc(id, 'bot$id');
  }
  app.threadAgentModels['r'] = rows;
  await tester.pumpWidget(MaterialApp(
    theme: harkroomTheme(brightness),
    builder: (context, child) => I18n(strings: stringsFor(lang), child: AppScope(state: app, child: child!)),
    home: Scaffold(body: ThreadModelBar(channelId: 'c', rootId: 'r', agentIds: ids)),
  ));
  await tester.pumpAndSettle();
  return app;
}

String _label(WidgetTester tester) =>
    tester.widget<Text>(find.byKey(const Key('thread-models-summary-label'))).data!;

void main() {
  testWidgets('4명 이상이면 에이전트 칩 대신 요약 한 줄 — 지정 없으면 모두 기본', (tester) async {
    await _pump(tester, agents: 38, rows: const []);
    expect(find.byKey(const Key('thread-models-summary')), findsOneWidget);
    expect(find.byKey(const Key('thread-models-collapsed')), findsNothing);
    expect(find.byKey(const Key('thread-model-chip-bota0')), findsNothing);
    expect(_label(tester), '모델 모두 기본');
  });

  testWidgets('요약은 값끼리 묶어 세고, 누르면 시트가 지정만 거르개로 열린다', (tester) async {
    await _pump(tester, agents: 38, rows: [
      _row('a5', 'opus', 'high'),
      _row('a30', 'opus', 'high'),
      _row('a7', 'sonnet', null, stale: true),
    ]);
    expect(_label(tester), '모델 opus·high 2 · sonnet 1 · 기본 35');
    expect(find.byKey(const Key('thread-model-chip-bota5')), findsNothing);
    // 무효 안내는 제자리에 남는다.
    expect(find.byKey(const Key('thread-models-stale')), findsOneWidget);

    await tester.tap(find.byKey(const Key('thread-models-summary')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('thread-models-sheet')), findsOneWidget);
    expect(find.text('에이전트 38 · 지정 3'), findsOneWidget);
    expect(find.text('지정만 3'), findsOneWidget);
    expect(find.text('전체 38'), findsOneWidget);
    // 기본은 지정만 — 지정된 셋만, 원래 순서대로.
    expect(find.byKey(const Key('thread-models-sheet-chip-bota5')), findsOneWidget);
    expect(find.byKey(const Key('thread-models-sheet-chip-bota0')), findsNothing);
    final y5 = tester.getTopLeft(find.byKey(const Key('thread-models-row-bota5'))).dy;
    final y7 = tester.getTopLeft(find.byKey(const Key('thread-models-row-bota7'))).dy;
    final y30 = tester.getTopLeft(find.byKey(const Key('thread-models-row-bota30'))).dy;
    expect(y5 < y7 && y7 < y30, isTrue);

    // 전체로 바꾸면 지정된 것이 먼저, 그다음 나머지가 원래 순서다.
    await tester.tap(find.text('전체 38'));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('thread-models-sheet-chip-bota0')), findsOneWidget);
    final y0 = tester.getTopLeft(find.byKey(const Key('thread-models-row-bota0'))).dy;
    final y30b = tester.getTopLeft(find.byKey(const Key('thread-models-row-bota30'))).dy;
    expect(y30b < y0, isTrue);
  });

  testWidgets('지정 값이 셋보다 많으면 종류 수로 접는다(영어)', (tester) async {
    await _pump(tester, agents: 10, lang: 'en', brightness: Brightness.dark, rows: [
      _row('a0', 'opus', 'high'),
      _row('a1', 'opus', 'low'),
      _row('a2', 'sonnet', null),
      _row('a3', null, 'xhigh'),
    ]);
    expect(_label(tester), 'Model 4 kinds specified 4 · default 6');
    await tester.tap(find.byKey(const Key('thread-models-summary')));
    await tester.pumpAndSettle();
    expect(find.text('Agents 10 · specified 4'), findsOneWidget);
    expect(find.text('Specified only 4'), findsOneWidget);
  });

  testWidgets('지정만에서 기본으로 되돌린 줄은 시트를 닫을 때까지 남는다', (tester) async {
    final app = await _pump(tester, agents: 38, rows: [_row('a5', 'opus', 'high')]);
    await tester.tap(find.byKey(const Key('thread-models-summary')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('thread-models-row-bota5')), findsOneWidget);
    // 마지막 지정을 기본으로 되돌린다 — 줄이 사라지지도, 거르개가 전체로 튀지도 않는다.
    app.threadAgentModels['r'] = const [];
    // ignore: invalid_use_of_protected_member, invalid_use_of_visible_for_testing_member
    app.notifyListeners();
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('thread-models-row-bota5')), findsOneWidget);
    expect(find.byKey(const Key('thread-models-row-bota0')), findsNothing);
    expect(find.text('에이전트 38 · 지정 0'), findsOneWidget);
  });

  testWidgets('지정이 없으면 시트는 전체로 열린다', (tester) async {
    await _pump(tester, agents: 4, rows: const []);
    await tester.tap(find.byKey(const Key('thread-models-summary')));
    await tester.pumpAndSettle();
    expect(find.text('지정만 0'), findsOneWidget);
    expect(find.byKey(const Key('thread-models-sheet-chip-bota3')), findsOneWidget);
  });

  testWidgets('3명 이하는 예전 그대로 — 접힌 칩, 펴면 에이전트 칩', (tester) async {
    await _pump(tester, agents: 3, rows: const []);
    expect(find.byKey(const Key('thread-models-summary')), findsNothing);
    await tester.tap(find.byKey(const Key('thread-models-collapsed')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('thread-model-chip-bota0')), findsOneWidget);
  });
}
