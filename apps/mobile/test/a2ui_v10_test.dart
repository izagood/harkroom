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

  testWidgets('실패한 검사 — 입력 문구는 건드린 뒤에만, 버튼 까닭은 처음부터 · 버튼이 꺼진다, 지나면 켜진다', (tester) async {
    await _pump(tester, _form);
    // 처음 그림 — 입력 밑 문구는 없다. 버튼 밑 까닭(ⓘ, danger)은 처음부터 있고 값 힌트보다 위다.
    expect(find.byKey(const Key('card-check-name')), findsNothing);
    final why = find.byKey(const Key('card-button-check-go'));
    expect(why, findsOneWidget);
    expect(tester.widget<Text>(why).data, 'ⓘ Name is required');
    final danger = tester.widget<Text>(why).style!.color;
    expect(tester.getTopLeft(why).dy, lessThan(tester.getTopLeft(find.byKey(const Key('card-values-hint-go'))).dy));
    OutlinedButton btn() => tester.widget<OutlinedButton>(find.byKey(const Key('card-button-go')));
    expect(btn().onPressed, isNull);
    // 건드린 뒤(썼다가 지움) — 입력 밑에 ⓘ 문구, 같은 danger 색.
    await tester.enterText(find.byKey(const Key('card-input-name')), 'A');
    await tester.enterText(find.byKey(const Key('card-input-name')), '');
    await tester.pump();
    final check = find.byKey(const Key('card-check-name'));
    expect(check, findsOneWidget);
    expect(tester.widget<Text>(check).data, 'ⓘ Name is required');
    expect(tester.widget<Text>(check).style!.color, danger);
    await tester.enterText(find.byKey(const Key('card-input-name')), 'Ann');
    await tester.pump();
    expect(find.byKey(const Key('card-check-name')), findsNothing);
    expect(find.byKey(const Key('card-button-check-go')), findsNothing);
    expect(btn().onPressed, isNotNull);
  });

  testWidgets('포커스가 떠나면 건드린 것 — 바꾸지 않아도 문구가 보인다', (tester) async {
    await _pump(tester, _form);
    await tester.tap(find.byKey(const Key('card-input-name')));
    await tester.pump();
    expect(find.byKey(const Key('card-check-name')), findsNothing);
    FocusManager.instance.primaryFocus?.unfocus();
    await tester.pump();
    expect(find.byKey(const Key('card-check-name')), findsOneWidget);
  });

  testWidgets('TextField — 이름표는 위 한 줄, placeholder 는 hintText', (tester) async {
    await _pump(tester, _form);
    final tf = tester.widget<TextField>(find.descendant(of: find.byKey(const Key('card-input-name')), matching: find.byType(TextField)));
    expect(tf.decoration!.labelText, isNull);
    expect(tf.decoration!.hintText, 'Your name');
    final label = tester.widget<Text>(find.text('Name'));
    expect(label.style!.fontSize, 13);
  });

  testWidgets('Slider step 없음 — 보이는 값은 소수 둘째 자리까지', (tester) async {
    await _pump(tester, _tree([
      {'id': 'root', 'component': 'Column', 'children': ['s']},
      {'id': 's', 'component': 'Slider', 'label': 'Level', 'min': 0, 'max': 1, 'value': {'path': '/v'}},
    ], {'v': 0.123456}));
    expect(find.text('Level · 0.12'), findsOneWidget);
  });

  testWidgets('시각만 고르는 DateTimeInput — 범위 밖은 버리고 SnackBar 로 알린다', (tester) async {
    await _pump(tester, _tree([
      {'id': 'root', 'component': 'Column', 'children': ['t']},
      {
        'id': 't',
        'component': 'DateTimeInput',
        'label': 'At',
        'enableDate': false,
        'enableTime': true,
        'min': '09:00',
        'max': '12:00',
        'value': {'path': '/at'},
      },
    ], {'at': '18:30'}));
    await tester.tap(find.byKey(const Key('card-datetime-t')));
    await tester.pumpAndSettle();
    // 고르기 창은 지금 값(18:30)으로 열린다 — 그대로 확인하면 범위 밖이다.
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(find.text('Pick a time between 09:00 and 12:00'), findsOneWidget);
    expect(find.text('18:30'), findsOneWidget);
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

  test('context 값 — 모델에 없으면 묶인 입력의 기본값, 객체는 null(데스크톱과 같다)', () {
    final comps = <Map>[
      {'id': 'a', 'component': 'CheckBox', 'label': 'A', 'value': {'path': '/a'}},
      {'id': 'b', 'component': 'Slider', 'label': 'B', 'min': 2, 'max': 9, 'value': {'path': '/b'}},
      {'id': 'b0', 'component': 'Slider', 'label': 'B0', 'min': 0, 'max': 9, 'value': {'path': '/b0'}},
      {'id': 'c', 'component': 'TextField', 'label': 'C', 'value': {'path': '/c'}},
      {'id': 'd', 'component': 'DateTimeInput', 'label': 'D', 'value': {'path': '/d'}},
    ];
    final button = {
      'id': 'go',
      'component': 'Button',
      'label': 'Go',
      'context': {
        'a': {'path': '/a'},
        'b': {'path': '/b'},
        'b0': {'path': '/b0'},
        'c': {'path': '/c'},
        'd': {'path': '/d'},
        'obj': {'path': '/obj'},
        'list': {'path': '/list'},
        'none': {'path': '/none'},
        'kept': {'path': '/kept'},
      },
    };
    final dm = A2uiDataModel({'obj': {'x': 1}, 'list': [1, 2], 'kept': 'k'});
    expect(a2uiContextValues(button, dm, comps), {
      'a': false,
      'b': 2,
      'b0': 0,
      'c': '',
      'd': '',
      'obj': null,
      'list': null,
      'none': null,
      'kept': 'k',
    });
    expect(a2uiInputDefault({'component': 'Slider', 'max': 3}), 0);
  });

  testWidgets('누름 — 모델에 없는 입력 값은 기본값으로 보낸다', (tester) async {
    final s = await _pump(tester, _tree([
      {'id': 'root', 'component': 'Column', 'children': ['agree', 'qty', 'go']},
      {'id': 'agree', 'component': 'CheckBox', 'label': 'I agree', 'value': {'path': '/agree'}},
      {'id': 'qty', 'component': 'Slider', 'label': 'Qty', 'min': 1, 'max': 10, 'step': 1, 'value': {'path': '/qty'}},
      {
        'id': 'go',
        'component': 'Button',
        'label': 'Send',
        'value': 'send',
        'context': {'agree': {'path': '/agree'}, 'qty': {'path': '/qty'}},
      },
    ], {'other': 'x'}));
    await tester.tap(find.byKey(const Key('card-button-go')));
    await tester.pumpAndSettle();
    expect((s.bodies.single as Map)['values'], {'agree': false, 'qty': 1});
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
    expect(find.text('입력한 값은 이 채널 사람과 에이전트에게 보인다'), findsOneWidget);
  });

  test('시각 범위 문구 ko·en', () {
    expect(stringsFor('ko').a2uiTimeOutOfRange('09:00', '12:00'), '09:00~12:00 사이로 고른다');
    expect(stringsFor('en').a2uiTimeOutOfRange('09:00', '12:00'), 'Pick a time between 09:00 and 12:00');
  });

  test('표시·검사 함수', () {
    final dm = A2uiDataModel({'n': 1234.5, 'c': 1, 'd': '2026-12-04T09:05', 'e': 'a@example.com', 's': 'abc'});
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
    // 시작 고정이 아니거나 맨 바깥 가지는 평가하지 않는다.
    expect(check({'call': 'regex', 'args': {'value': {'path': '/s'}, 'pattern': r'a'}}), isFalse);
    expect(check({'call': 'regex', 'args': {'value': {'path': '/s'}, 'pattern': r'^x|a'}}), isFalse);
    // 같은 (패턴, 값)은 메모에서 꺼낸다.
    a2uiRegexMemoClear();
    expect(a2uiRegexTest(r'^[a-z]{1,9}$', 'memo'), isTrue);
    expect(a2uiRegexTest(r'^[a-z]{1,9}$', 'memo'), isTrue);
    expect(a2uiRegexMemoSize, 1);
    expect(a2uiRegexTest(r'^[a-z]{1,9}$', 'Memo'), isFalse);
    expect(a2uiRegexMemoSize, 2);
    // 경로 예약어 마디는 바인딩이 아니다.
    expect(a2uiBindingPath({'path': '/form/__proto__'}), isNull);
    expect(a2uiBindingPath({'path': '/form/protoType2'}), '/form/protoType2');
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
