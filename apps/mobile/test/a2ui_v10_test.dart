import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_v10.dart';
import 'package:harkroom/a2ui/a2ui_view.dart' show a2uiLinkOpenerForTest;
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// R2m — A2UI v10 모바일 렌더러: 입력 4종·{path} 바인딩·표시/검사 함수·Button context·링크 버튼.

List<Object?> _tree(List<Map<String, Object?>> components, [Map<String, Object?>? data]) => [
      {'version': '1.0', 'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 's1', 'components': components}},
      if (data != null) {'version': '1.0', 'updateDataModel': {'surfaceId': 's1', 'path': '/', 'value': data}},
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
    });

class _Server {
  final calls = <String>[];
  final bodies = <Object?>[];
  late final api = ApiClient(
    baseUrl: 'http://h',
    token: 't',
    httpClient: MockClient((req) async {
      calls.add('${req.method} ${req.url.path}');
      bodies.add(req.body.isEmpty ? null : jsonDecode(req.body));
      return http.Response('{}', 200);
    }),
  );
}

Widget _host(Widget child, {String lang = 'en'}) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(strings: stringsFor(lang), child: Scaffold(body: SingleChildScrollView(child: child))),
    );

Future<_Server> _pump(WidgetTester tester, List<Object?> ui) async {
  expect(checkUi(ui).ok, isTrue, reason: '${checkUi(ui).code} ${checkUi(ui).id}');
  final s = _Server();
  await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui), api: s.api)));
  await tester.pump();
  expect(tester.takeException(), isNull);
  return s;
}

final _form = _tree([
  {'id': 'root', 'component': 'Column', 'children': ['name', 'hello', 'agree', 'when', 'qty', 'go']},
  {
    'id': 'name',
    'component': 'TextField',
    'label': 'Name',
    'placeholder': 'Your name',
    'maxLength': 20,
    'value': {'path': '/name'},
    'checks': [
      {'condition': {'call': 'required', 'args': {'value': {'path': '/name'}}}, 'message': 'Name is required'},
    ],
  },
  {
    'id': 'hello',
    'component': 'Text',
    'text': {'call': 'formatString', 'args': {'value': r'Hi ${/name}'}},
  },
  {'id': 'agree', 'component': 'CheckBox', 'label': 'I agree', 'value': {'path': '/agree'}},
  {'id': 'when', 'component': 'DateTimeInput', 'label': 'Day', 'value': {'path': '/day'}},
  {'id': 'qty', 'component': 'Slider', 'label': 'Qty', 'min': 0, 'max': 10, 'step': 1, 'value': {'path': '/qty'}},
  {
    'id': 'go',
    'component': 'Button',
    'label': 'Send',
    'value': 'send',
    'context': {
      'name': {'path': '/name'},
      'agree': {'path': '/agree'},
      'qty': {'path': '/qty'},
    },
    'checks': [
      {'condition': {'call': 'required', 'args': {'value': {'path': '/name'}}}, 'message': 'Name is required'},
    ],
  },
], {'name': '', 'agree': false, 'qty': 3});

void main() {
  testWidgets('입력 4종을 그린다 — 처음 값은 updateDataModel', (tester) async {
    await _pump(tester, _form);
    expect(find.byKey(const Key('card-input-name')), findsOneWidget);
    expect(find.byKey(const Key('card-checkbox-agree')), findsOneWidget);
    expect(find.byKey(const Key('card-datetime-when')), findsOneWidget);
    expect(find.byKey(const Key('card-slider-qty')), findsOneWidget);
    expect(find.text('Qty · 3'), findsOneWidget);
    expect(find.text('Your name'), findsOneWidget);
    // 가림(password) 칸은 없다.
    final tf = tester.widget<TextField>(find.descendant(of: find.byKey(const Key('card-input-name')), matching: find.byType(TextField)));
    expect(tf.obscureText, isFalse);
  });

  testWidgets('바인딩 — 입력이 Text 를 바꾼다', (tester) async {
    await _pump(tester, _form);
    expect(find.text('Hi '), findsOneWidget);
    await tester.enterText(find.byKey(const Key('card-input-name')), 'Ann');
    await tester.pump();
    expect(find.text('Hi Ann'), findsOneWidget);
  });

  testWidgets('실패한 검사 — 문구가 보이고 버튼이 꺼진다, 지나면 켜진다', (tester) async {
    await _pump(tester, _form);
    expect(find.byKey(const Key('card-check-name')), findsOneWidget);
    OutlinedButton btn() => tester.widget<OutlinedButton>(find.byKey(const Key('card-button-go')));
    expect(btn().onPressed, isNull);
    await tester.enterText(find.byKey(const Key('card-input-name')), 'Ann');
    await tester.pump();
    expect(find.byKey(const Key('card-check-name')), findsNothing);
    expect(btn().onPressed, isNotNull);
  });

  testWidgets('누름은 context 값을 values 로 보낸다 + 힌트', (tester) async {
    final s = await _pump(tester, _form);
    expect(find.text('What you enter is visible to people and agents in this channel'), findsOneWidget);
    await tester.enterText(find.byKey(const Key('card-input-name')), 'Ann');
    await tester.tap(find.byKey(const Key('card-checkbox-agree')));
    await tester.pump();
    await tester.tap(find.byKey(const Key('card-button-go')));
    await tester.pumpAndSettle();
    expect(s.calls, ['POST /messages/m1/ui-action']);
    final body = s.bodies.single as Map;
    expect(body['componentId'], 'go');
    expect(body['values'], {'name': 'Ann', 'agree': true, 'qty': 3});
  });

  testWidgets('링크 버튼 — 기기에서 열고 서버를 부르지 않는다, host 를 보인다', (tester) async {
    final opened = <A2uiHref>[];
    a2uiLinkOpenerForTest = (_, h) async => opened.add(h);
    addTearDown(() => a2uiLinkOpenerForTest = null);
    final ui = _tree([
      {'id': 'root', 'component': 'Column', 'children': ['t', 'open']},
      {'id': 't', 'component': 'Text', 'text': 'Docs'},
      {
        'id': 'open',
        'component': 'Button',
        'label': 'Open docs',
        'action': {
          'functionCall': {'call': 'openUrl', 'args': {'url': 'https://example.com/docs'}},
        },
      },
    ]);
    final s = await _pump(tester, ui);
    expect(find.byKey(const Key('card-link-host-open')), findsOneWidget);
    await tester.tap(find.byKey(const Key('card-link-open')));
    await tester.pumpAndSettle();
    expect(opened.single, isA<A2uiHttpsHref>());
    expect(s.calls, isEmpty);
  });

  testWidgets('ko 힌트 문구', (tester) async {
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(_form), api: _Server().api), lang: 'ko'));
    expect(find.text('입력한 값은 이 채널 사람과 에이전트에게 보입니다'), findsOneWidget);
  });

  test('표시·검사 함수', () {
    final dm = A2uiDataModel({'n': 1234.5, 'c': 1, 'd': '2026-12-04T09:05', 'e': 'a@b.co', 's': 'abc'});
    expect(a2uiTextOf({'call': 'formatNumber', 'args': {'value': {'path': '/n'}, 'decimals': 1}}, dm), '1,234.5');
    expect(a2uiTextOf({'call': 'formatCurrency', 'args': {'value': 1234, 'currency': 'USD'}}, dm), r'$1,234.00');
    expect(a2uiTextOf({'call': 'formatDate', 'args': {'value': {'path': '/d'}, 'format': 'datetime'}}, dm), '2026-12-04 09:05');
    expect(a2uiTextOf({'call': 'pluralize', 'args': {'value': {'path': '/c'}, 'one': 'one item', 'other': 'items'}}, dm), 'one item');
    expect(a2uiTextOf({'path': '/s'}, dm), 'abc');
    bool check(Map c) => a2uiCall(c, dm) == true;
    expect(check({'call': 'email', 'args': {'value': {'path': '/e'}}}), isTrue);
    expect(check({'call': 'regex', 'args': {'value': {'path': '/s'}, 'pattern': r'^a'}}), isTrue);
    // 안전한 부분집합 밖(그룹 반복·인라인 플래그)은 평가하지 않고 검사 실패.
    expect(check({'call': 'regex', 'args': {'value': {'path': '/s'}, 'pattern': r'^(a+)+$'}}), isFalse);
    expect(check({'call': 'regex', 'args': {'value': {'path': '/s'}, 'pattern': r'(?i)A'}}), isFalse);
    expect(check({'call': 'length', 'args': {'value': {'path': '/s'}, 'max': 2}}), isFalse);
    expect(check({'call': 'numeric', 'args': {'value': {'path': '/n'}, 'min': 0, 'max': 2000}}), isTrue);
    expect(
      check({
        'call': 'and',
        'args': {
          'values': [
            {'call': 'required', 'args': {'value': {'path': '/s'}}},
            {'call': 'not', 'args': {'value': {'call': 'required', 'args': {'value': {'path': '/missing'}}}}},
          ],
        },
      }),
      isTrue,
    );
    expect(check({'call': 'or', 'args': {'values': [
      {'call': 'email', 'args': {'value': {'path': '/s'}}},
      {'call': 'required', 'args': {'value': {'path': '/missing'}}},
    ]}}), isFalse);
  });
}
