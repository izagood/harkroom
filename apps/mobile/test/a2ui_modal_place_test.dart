import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';

/// 모바일 A2UI 재발 막기 — Modal 창은 탭 바·홈 인디케이터에 가리지 않고 화면 안전 영역 안 가운데에 뜬다.

void main() {
  group('Modal 창 자리', () {
    // 실제 앱 꼴: 탭 바가 있는 바깥 Scaffold 안에 탭마다 Navigator, 탭 안쪽 MediaQuery 는 아래 여백이 지워져 있다.
    Widget shell(Widget content) => MaterialApp(
          theme: harkroomTheme(Brightness.light),
          home: I18n(
            strings: stringsFor('ko'),
            child: Scaffold(
              body: Navigator(
                onGenerateRoute: (_) => MaterialPageRoute<void>(
                  builder: (context) => MediaQuery.removePadding(
                    context: context,
                    removeBottom: true,
                    child: Scaffold(body: SingleChildScrollView(child: content)),
                  ),
                ),
              ),
              bottomNavigationBar: const SizedBox(key: Key('tab-bar'), height: 80, child: ColoredBox(color: Colors.blue)),
            ),
          ),
        );

    final ui = [
      {'version': '1.0', 'createSurface': {'surfaceId': 's', 'catalogId': harkroomA2uiCatalogId}},
      {
        'version': '1.0',
        'updateComponents': {
          'surfaceId': 's',
          'components': [
            {'id': 'root', 'component': 'Modal', 'trigger': 'tr', 'content': 'in'},
            {'id': 'tr', 'component': 'Text', 'text': 'open me'},
            {'id': 'in', 'component': 'Text', 'text': 'inside'},
          ],
        },
      },
    ];

    testWidgets('탭 바 위·홈 인디케이터 위, 화면 가운데에 뜨고 바깥(탭 바 자리 포함)을 누르면 닫힌다', (tester) async {
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      tester.view.padding = const FakeViewPadding(top: 47, bottom: 34);
      addTearDown(tester.view.reset);
      final handle = tester.ensureSemantics();

      await tester.pumpWidget(shell(A2uiView(ui: ui)));
      await tester.tap(find.text('open me'));
      await tester.pump();

      final sheet = tester.getRect(find.byKey(const Key('a2ui-modal-sheet')));
      final bar = tester.getRect(find.byKey(const Key('tab-bar')));
      // 바닥에 붙지 않는다: 홈 인디케이터(34) + 여백 16 위에서 끝난다.
      expect(sheet.bottom, lessThanOrEqualTo(844 - 34 - 16));
      expect(sheet.left, greaterThanOrEqualTo(16));
      expect(sheet.right, lessThanOrEqualTo(390 - 16));
      // 가운데.
      expect((sheet.center.dy - (47 + (844 - 34 - 47) / 2)).abs(), lessThan(1));
      // 창이 탭 바보다 위 겹층이다: 아래 탭 바 자리를 누르면 탭 바가 아니라 바깥(닫기)이 받아 창이 닫힌다(맨 아래 tapAt).
      // 화면 읽기: 바깥은 「닫기」 버튼으로 읽힌다.
      expect(find.bySemanticsLabel('닫기'), findsWidgets);
      await tester.tapAt(bar.center);
      await tester.pump();
      expect(find.text('inside'), findsNothing);
      handle.dispose();
    });

    testWidgets('키보드가 올라오면 그 위로 비킨다', (tester) async {
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      tester.view.padding = const FakeViewPadding(top: 47, bottom: 34);
      tester.view.viewInsets = const FakeViewPadding(bottom: 300);
      addTearDown(tester.view.reset);
      await tester.pumpWidget(shell(A2uiView(ui: ui)));
      await tester.tap(find.text('open me'));
      await tester.pump();
      expect(tester.getRect(find.byKey(const Key('a2ui-modal-sheet'))).bottom, lessThanOrEqualTo(844 - 300 - 16));
    });
  });
}
