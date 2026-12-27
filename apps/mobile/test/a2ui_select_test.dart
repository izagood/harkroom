import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// s283(12-01 실기기): 그림 속 글자(Stat 타일·Text·Table)를 길게 눌러도 골라지지 않아 복사할 길이 없었다.
/// 이제 그림 안은 [SelectionArea] 다 — 길게 누르면 고르기 도구 줄이 뜨고, 복사하면 그 글자가 클립보드에 간다.
/// 버튼·선택지는 고르기에서 빠지고 누름은 그대로, 링크 누름·표 가로 스크롤·목록 세로 스크롤도 그대로다.
List<Object?> _tree(List<Map<String, Object?>> components) => [
      {'version': '1.0', 'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 's1', 'components': components}},
    ];

MessageRow _msg(List<Object?> ui) => MessageRow.fromJson({
      'id': 'm1',
      'seq': 1,
      'channelId': 'c1',
      'authorId': 'a1',
      'body': 'b',
      'kind': 'user',
      'meta': const <String, Object?>{},
      'createdAt': '2026-11-01T00:00:00Z',
      'ui': ui,
      'uiOrigin': 'agent',
    });

Widget _host(Widget child) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(strings: stringsFor('en'), child: Scaffold(body: SingleChildScrollView(child: child))),
    );

// 실기기 캡처와 같은 꼴(글자는 가짜 값): 제목 · Stat 타일 둘 · 링크 조각 · 넓은 표.
final _tiles = _tree([
  {'id': 'root', 'component': 'Column', 'children': ['h', 's1', 's2', 'l', 'tb']},
  {'id': 'h', 'component': 'Text', 'text': 'Needs a hand', 'variant': 'heading'},
  {'id': 's1', 'component': 'Stat', 'label': 's262 · w2 server NIC', 'value': 'Cable', 'delta': '100M → 1G', 'trend': 'down'},
  {'id': 's2', 'component': 'Stat', 'label': 's241 · second device', 'value': 'Register'},
  {
    'id': 'l',
    'component': 'Text',
    'spans': [
      {'text': 'see '},
      {'text': 'the report', 'href': 'harkroom://message/00000000-0000-4000-8000-000000000001'},
    ],
  },
  {
    'id': 'tb',
    'component': 'Table',
    'columns': ['step', 'what', 'owner', 'state', 'note', 'link'],
    'rows': [
      ['s262', 'check the cable and switch port of w2', 'person', 'open', 'DB waits 6 of 7', 'n/a'],
    ],
  },
]);

final _withButtons = _tree([
  {'id': 'root', 'component': 'Column', 'children': ['s1', 'go', 'pick']},
  {'id': 's1', 'component': 'Stat', 'label': 's262 · w2 server NIC', 'value': 'Cable'},
  {'id': 'go', 'component': 'Button', 'label': 'Done it', 'value': 'done'},
  {
    'id': 'pick',
    'component': 'ChoicePicker',
    'options': [
      {'label': 'Today', 'value': 't'},
      {'label': 'Later', 'value': 'l'},
    ],
  },
]);

/// 누름이 서버까지 갔는지만 센다.
class _Server {
  final calls = <String>[];
  late final api = ApiClient(
    baseUrl: 'http://h',
    token: 't',
    httpClient: MockClient((req) async {
      calls.add('${req.method} ${req.url.path}');
      return http.Response('{}', 200);
    }),
  );
}

/// 클립보드에 들어간 글.
String? _clip;

void _mockClipboard(WidgetTester tester) {
  _clip = null;
  tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
    if (call.method == 'Clipboard.setData') _clip = (call.arguments as Map)['text'] as String?;
    if (call.method == 'Clipboard.getData') return {'text': _clip};
    if (call.method == 'Clipboard.hasStrings') return {'value': _clip != null};
    return null;
  });
  addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, null));
}

/// 길게 누른 뒤 「모두 선택」→「복사」. 도구 줄 낱말은 플랫폼마다 대소문자가 다르다.
Future<void> _selectAllAndCopy(WidgetTester tester, Finder at) async {
  await tester.longPress(at);
  await tester.pumpAndSettle();
  final all = find.textContaining(RegExp('^Select [Aa]ll\$'));
  expect(all, findsOneWidget, reason: '길게 누르면 고르기 도구 줄이 뜬다');
  await tester.tap(all);
  await tester.pumpAndSettle();
  await tester.tap(find.text('Copy'));
  await tester.pumpAndSettle();
}

void main() {
  test('시험 그림은 검사를 지난다', () {
    expect(checkUi(_tiles).ok, isTrue);
    expect(checkUi(_withButtons).ok, isTrue);
  });

  testWidgets('그림 카드는 고르기 영역 안에 있다', (tester) async {
    await tester.pumpWidget(_host(A2uiView(ui: _tiles)));
    expect(find.byKey(const Key('a2ui-selectable')), findsOneWidget);
    expect(
      find.ancestor(of: find.byKey(const Key('a2ui-status-badge-s1')), matching: find.byType(SelectionArea)),
      findsOneWidget,
    );
  });

  testWidgets('Stat 타일을 길게 누르면 골라지고, 복사하면 라벨·값·변화·표 글자가 다 간다', (tester) async {
    _mockClipboard(tester);
    await tester.pumpWidget(_host(A2uiView(ui: _tiles)));
    await _selectAllAndCopy(tester, find.byKey(const Key('a2ui-status-badge-s1')));
    expect(_clip, isNotNull);
    for (final s in ['Needs a hand', 's262 · w2 server NIC', 'Cable', '100M → 1G', 'Register', 'the report', 'check the cable']) {
      expect(_clip, contains(s));
    }
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  testWidgets('안드로이드에서도 길게 눌러 고른다', (tester) async {
    _mockClipboard(tester);
    await tester.pumpWidget(_host(A2uiView(ui: _tiles)));
    await _selectAllAndCopy(tester, find.byKey(const Key('a2ui-status-badge-s2')));
    expect(_clip, contains('Register'));
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));

  testWidgets('링크 조각은 고르기 영역 안에서도 한 번 누르면 열린다', (tester) async {
    final opened = <A2uiHref>[];
    a2uiLinkOpenerForTest = (_, h) async => opened.add(h);
    addTearDown(() => a2uiLinkOpenerForTest = null);
    await tester.pumpWidget(_host(A2uiView(ui: _tiles)));
    await tester.tapOnText(find.textRange.ofSubstring('the report'));
    await tester.pump();
    expect(opened.single, isA<A2uiMessageHref>());
  });

  testWidgets('넓은 표는 고르기 영역 안에서도 가로로 밀린다(고르지 않고)', (tester) async {
    tester.view.physicalSize = const Size(320 * 3, 800 * 3);
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(_host(A2uiView(ui: _tiles)));
    final first = find.byKey(const Key('a2ui-td-tb-0-0'));
    final last = find.byKey(const Key('a2ui-td-tb-0-5'));
    final before = tester.getTopLeft(last).dx;
    expect(before, greaterThan(320), reason: '표가 화면보다 넓어야 미는 시험이 된다');
    await tester.drag(first, const Offset(-200, 0));
    await tester.pumpAndSettle();
    expect(tester.getTopLeft(last).dx, lessThan(before));
    expect(find.text('Copy'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  testWidgets('목록 세로 스크롤은 그림 위에서 끌어도 그대로다', (tester) async {
    await tester.pumpWidget(MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(
        strings: stringsFor('en'),
        child: Scaffold(
          body: ListView(children: [for (var i = 0; i < 4; i++) A2uiView(key: ValueKey(i), ui: _tiles)]),
        ),
      ),
    ));
    final stat = find.byKey(const Key('a2ui-status-badge-s1')).first;
    final before = tester.getTopLeft(stat).dy;
    await tester.drag(stat, const Offset(0, -300));
    await tester.pumpAndSettle();
    expect(tester.getTopLeft(stat).dy, lessThan(before));
    expect(find.text('Copy'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  group('B 틀(버튼 있는 그림)', () {
    testWidgets('타일 글자는 골라 복사되고, 버튼·선택지 글자는 고르기에서 빠진다', (tester) async {
      _mockClipboard(tester);
      await tester.pumpWidget(_host(CardUiView(message: _msg(_withButtons), origin: 'agent', tree: _withButtons)));
      await _selectAllAndCopy(tester, find.textContaining('Cable'));
      expect(_clip, contains('s262 · w2 server NIC'));
      expect(_clip, isNot(contains('Done it')));
      expect(_clip, isNot(contains('Today')));
    }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

    testWidgets('버튼은 고르기 영역 안에서도 한 번 누르면 서버로 간다', (tester) async {
      final srv = _Server();
      await tester.pumpWidget(_host(CardUiView(message: _msg(_withButtons), origin: 'agent', tree: _withButtons, api: srv.api)));
      expect(
        find.ancestor(of: find.byKey(const Key('card-button-go')), matching: find.byType(SelectionArea)),
        findsOneWidget,
      );
      await tester.tap(find.byKey(const Key('card-button-go')));
      await tester.pumpAndSettle();
      expect(srv.calls.single, contains('ui-action'));
      expect(find.text('Copy'), findsNothing);
    }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

    testWidgets('선택지도 한 번 누르면 서버로 간다', (tester) async {
      final srv = _Server();
      await tester.pumpWidget(_host(CardUiView(message: _msg(_withButtons), origin: 'agent', tree: _withButtons, api: srv.api)));
      await tester.tap(find.byKey(const Key('card-choice-pick-1')));
      await tester.pumpAndSettle();
      expect(srv.calls.single, contains('ui-action'));
    }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

    testWidgets('버튼을 길게 눌러도 버튼 글자는 골라지지 않는다', (tester) async {
      _mockClipboard(tester);
      await tester.pumpWidget(_host(CardUiView(message: _msg(_withButtons), origin: 'agent', tree: _withButtons)));
      await tester.longPress(find.text('Done it'));
      await tester.pumpAndSettle();
      // 도구 줄이 뜨더라도(곁의 글자를 잡는다) 복사되는 것에 버튼 글자는 없다.
      if (find.text('Copy').evaluate().isNotEmpty) {
        await tester.tap(find.text('Copy'));
        await tester.pumpAndSettle();
      }
      expect(_clip ?? '', isNot(contains('Done it')));
    }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));
  });
}
