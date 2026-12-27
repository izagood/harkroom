import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 카탈로그 v5 Checklist — 글의 `uiState` 가 없으면 읽기 전용, 있으면 누르면 먼저 ✓ 하고(낙관) `ui-check` 로 보낸다.
/// 거절되면 되돌리고 한 줄로 말한다. ✓ 한 사람은 계정 목록에서 이름으로 — 모르면 「알 수 없는 사용자」, id 는 보이지 않는다.
final _ui = <Object?>[
  {
    'version': '1.0',
    'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId},
  },
  {
    'version': '1.0',
    'updateComponents': {
      'surfaceId': 's1',
      'components': [
        {
          'id': 'root',
          'component': 'Checklist',
          'title': 'Release',
          'items': [
            {'id': 'a', 'label': 'Tag the build'},
            {
              'id': 'b',
              'label': 'https://example.com/a/very/long/unbroken/path/that/has/no/spaces/at/all/anywhere',
            },
          ],
        },
      ],
    },
  },
];

MessageRow _msg({Map<String, Object?>? uiState}) => MessageRow.fromJson({
  'id': 'm1',
  'seq': 1,
  'channelId': 'c1',
  'authorId': 'agent',
  'body': 'b',
  'kind': 'user',
  'meta': const <String, Object?>{},
  'createdAt': '2026-11-01T00:00:00Z',
  'ui': _ui,
  'uiOrigin': 'agent',
  'uiState': ?uiState,
});

class _Server {
  _Server(this.status);
  int status;
  final calls = <Map<String, Object?>>[];
  late final api = ApiClient(
    baseUrl: 'http://h',
    token: 't',
    httpClient: MockClient((req) async {
      final body = jsonDecode(req.body) as Map<String, Object?>;
      calls.add({'path': req.url.path, ...body});
      if (status != 200) {
        return http.Response(
          jsonEncode({
            'error': {'code': 'x', 'message': 'no'},
          }),
          status,
        );
      }
      return http.Response(
        jsonEncode({
          ...body,
          'actorId': 'me',
          'updatedAt': DateTime.now().toUtc().toIso8601String(),
        }),
        200,
      );
    }),
  );
}

Future<void> _pump(
  WidgetTester tester,
  MessageRow m, {
  ApiClient? api,
  AppState? app,
}) async {
  Widget body = Scaffold(
    body: SingleChildScrollView(
      child: SizedBox(
        width: 320,
        child: A2uiView(ui: m.ui, message: m, api: api),
      ),
    ),
  );
  if (app != null) body = AppScope(state: app, child: body);
  await tester.pumpWidget(
    MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(strings: stringsFor('ko'), child: body),
    ),
  );
  await tester.pump();
}

/// ✓ 칸이 채워졌는가(그림)와 Semantics 가 checked 인가(읽어 주기)를 함께 본다.
bool _checked(WidgetTester tester, String id) {
  final row = find.byKey(Key('a2ui-check-$id'));
  final icon = tester.widget<Icon>(
    find.descendant(of: row, matching: find.byType(Icon)),
  );
  final sem = tester.widget<Semantics>(row).properties.checked;
  expect(sem, icon.icon == Icons.check_box, reason: '그림과 읽어 주기가 같은 값이다');
  return icon.icon == Icons.check_box;
}

void main() {
  test('시험 그림은 검사를 지난다', () => expect(checkUi(_ui).ok, isTrue));

  testWidgets('uiState 가 없으면 읽기 전용 — 눌러도 요청이 없다', (tester) async {
    final server = _Server(200);
    await _pump(tester, _msg(), api: server.api);
    expect(find.byKey(const Key('a2ui-checklist-root')), findsOneWidget);
    expect(find.text('0/2'), findsOneWidget);
    expect(find.byKey(const Key('a2ui-checklist-readonly')), findsOneWidget);
    await tester.tap(find.text('Tag the build'));
    await tester.pump();
    expect(server.calls, isEmpty);
    expect(_checked(tester, 'a'), isFalse);
  });

  testWidgets('누르면 먼저 ✓ 하고 uiCheck 를 보낸다', (tester) async {
    final server = _Server(200);
    await _pump(tester, _msg(uiState: const {}), api: server.api);
    expect(find.byKey(const Key('a2ui-checklist-readonly')), findsNothing);
    await tester.tap(find.text('Tag the build'));
    await tester.pump(); // 응답 전 — 이미 ✓
    expect(_checked(tester, 'a'), isTrue);
    expect(find.text('1/2'), findsOneWidget);
    await tester.pumpAndSettle();
    expect(server.calls.single, {
      'path': '/messages/m1/ui-check',
      'componentId': 'root',
      'itemId': 'a',
      'checked': true,
    });
    expect(_checked(tester, 'a'), isTrue);
  });

  testWidgets('403 이면 되돌리고 「✓할 수 없다」', (tester) async {
    final server = _Server(403);
    await _pump(tester, _msg(uiState: const {}), api: server.api);
    await tester.tap(find.text('Tag the build'));
    await tester.pumpAndSettle();
    expect(server.calls, hasLength(1));
    expect(_checked(tester, 'a'), isFalse);
    expect(find.text('0/2'), findsOneWidget);
    expect(find.text('이 항목은 ✓할 수 없다'), findsOneWidget);
  });

  testWidgets('404 이면 되돌리고 그 뒤로 읽기 전용', (tester) async {
    final server = _Server(404);
    await _pump(tester, _msg(uiState: const {}), api: server.api);
    await tester.tap(find.text('Tag the build'));
    await tester.pumpAndSettle();
    expect(_checked(tester, 'a'), isFalse);
    expect(find.byKey(const Key('a2ui-checklist-readonly')), findsOneWidget);
    await tester.tap(find.text('Tag the build'));
    await tester.pumpAndSettle();
    expect(server.calls, hasLength(1));
  });

  testWidgets('✓ 한 사람 — 아는 계정은 이름, 모르면 「알 수 없는 사용자」(id 는 안 보인다), 다 하면 「모두 끝」', (
    tester,
  ) async {
    final app = AppState(sessions: SessionStore.inMemory());
    app.accounts['acc-known'] = const AccountView(
      id: 'acc-known',
      handle: 'minsu',
      displayName: '민수',
      isAgent: false,
      isDisabled: false,
      avatarAttachmentId: null,
    );
    final at = DateTime.now().toUtc().toIso8601String();
    await _pump(
      tester,
      _msg(
        uiState: {
          'root': {
            'a': {'checked': true, 'actorId': 'acc-known', 'updatedAt': at},
            'b': {'checked': true, 'actorId': 'acc-gone-1234', 'updatedAt': at},
          },
        },
      ),
      api: _Server(200).api,
      app: app,
    );
    expect(find.textContaining('민수 · '), findsOneWidget);
    expect(find.textContaining('알 수 없는 사용자 · '), findsOneWidget);
    expect(find.textContaining('acc-gone'), findsNothing);
    expect(find.text('모두 끝 · 2/2'), findsOneWidget);
  });

  testWidgets('message.ui_state 이벤트가 가게의 글에 적힌다', (tester) async {
    final app = AppState(sessions: SessionStore.inMemory());
    app.messages['c1'] = [_msg(uiState: const {})];
    app.applyEvent({
      'type': 'message.ui_state',
      'messageId': 'm1',
      'componentId': 'root',
      'itemId': 'b',
      'checked': true,
      'actorId': 'x',
      'updatedAt': '2026-11-02T00:00:00Z',
    });
    final state = app.messages['c1']!.single.uiState!['root'] as Map;
    expect((state['b'] as Map)['checked'], isTrue);
  });

  test('message.updated 에 uiState 칸이 없으면 앞 ✓ 상태를 지킨다(읽기 전용으로 바뀌지 않는다)', () {
    final app = AppState(sessions: SessionStore.inMemory());
    const at = '2026-11-02T00:00:00Z';
    app.messages['c1'] = [
      _msg(uiState: const {
        'root': {
          'a': {'checked': true, 'actorId': 'x', 'updatedAt': at},
        },
      }),
    ];
    app.applyEvent({
      'type': 'message.updated',
      'message': {
        'id': 'm1',
        'seq': 1,
        'channelId': 'c1',
        'authorId': 'agent',
        'body': 'edited',
        'kind': 'user',
        'meta': const <String, Object?>{},
        'createdAt': '2026-11-01T00:00:00Z',
        'ui': _ui,
        'uiOrigin': 'agent',
      },
    });
    final row = app.messages['c1']!.single;
    expect(row.body, 'edited');
    expect(((row.uiState!['root'] as Map)['a'] as Map)['checked'], isTrue);
  });

  test('시각 글 — 오늘 HH:mm, 어제 「어제 HH:mm」, 그 전 MM/DD', () {
    final t = stringsFor('ko');
    final now = DateTime(2026, 12, 2, 15);
    expect(a2uiChecklistWhen(DateTime(2026, 12, 2, 9, 5), now, t), '09:05');
    expect(
      a2uiChecklistWhen(DateTime(2026, 12, 1, 23, 30), now, t),
      '어제 23:30',
    );
    expect(a2uiChecklistWhen(DateTime(2026, 11, 28, 8), now, t), '11/28');
  });
}
