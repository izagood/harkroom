import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/agent_exchange.dart';
import 'package:harkroom/screens/lane_log.dart';
import 'package:harkroom/screens/thread_screen.dart';
import 'package:harkroom/session/lane_view_store.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/time.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// CL-6b — 스레드 머리 「대화 / 전체」 스위치 · 옛/새 경계 줄 · 펼친 작업 로그 띠의 한 줄 목록 · 1시간 묶음 ·
/// 띠 끝 마지막 시각(designer n1) · 긴 구간 요약(n2). 접기 판정 자체는 `agent_exchange_contract_test.dart` 가 지킨다.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

/// 답글 한 줄: (id, 작성자, 본문, 칸, 분 간격, meta).
typedef _Row = ({String id, String author, String body, String? lane, int gap, Map<String, Object?>? meta, String kind, Map<String, Object?>? work});

_Row _r(String id, String author, String body,
        {String? lane, int gap = 1, Map<String, Object?>? meta, String kind = 'user', Map<String, Object?>? work}) =>
    (id: id, author: author, body: body, lane: lane, gap: gap, meta: meta, kind: kind, work: work);

/// 작업 로그 피드(`lane=work`)를 못 읽게 한다.

var _replies = <_Row>[];

/// 원글의 칸 표지 — 표지 없는 원글은 옛 글로 친다(데스크톱 `laneBoundaryId` 도 원글부터 센다).
String? _rootLane = 'human';

/// 원글 작성자 — 옛 접기 시험은 에이전트끼리 주고받는 스레드(원글도 에이전트)로 본다.
var _rootAuthor = 'me-1';

/// 채널 보관 시각 — 있으면 보관된 채널이다.
String? _archivedAt;

final DateTime _t0 = DateTime.utc(2026, 10, 13, 0, 5);

MockClient _client() => MockClient((req) async {
      final path = req.url.path;
      if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false});
      if (path == '/channels') return _json({'channels': [{'id': 'c1', 'name': 'task', 'kind': 'standard', 'archivedAt': ?_archivedAt}]});
      if (path == '/accounts') {
        return _json({
          'accounts': [
            {'id': 'me-1', 'handle': 'me', 'displayName': '나', 'kind': 'human'},
            {'id': 'forge', 'handle': 'forge', 'displayName': 'forge', 'kind': 'agent'},
            {'id': 'codex', 'handle': 'codex', 'displayName': 'codex', 'kind': 'agent'},
          ],
        });
      }
      if (path == '/reads') return _json({'reads': <Object?>[]});
      if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
      if (path.contains('/agent-models') || path.contains('/auto-mentions')) {
        return _json({'agentModels': <Object?>[], 'autoMentions': <Object?>[]});
      }
      if (path == '/channels/c1/messages') {
        if (req.url.queryParameters['thread'] != 'root') return _json({'messages': <Object?>[], 'hasMore': false});
        final lane = req.url.queryParameters['lane'];
        var seq = 1;
        var at = _t0;
        final all = [
          for (final r in _replies)
            {
              'id': r.id,
              'seq': ++seq,
              'channelId': 'c1',
              'threadRootId': 'root',
              'authorId': r.author,
              'body': r.body,
              'kind': r.kind,
              'meta': ?r.meta,
              'lane': ?r.lane,
              if (lane == 'work') 'work': r.work,
              'createdAt': (at = at.add(Duration(minutes: r.gap))).toIso8601String(),
            },
        ];
        // CL-9 N4 — 작업 로그 피드는 작업 칸 글만, 원글 없이.
        if (lane == 'work') return _json({'messages': [for (final m in all) if (m['lane'] == 'work') m], 'hasMore': false});
        seq = 1;
        at = _t0;
        return _json({
          'messages': [
            {
              'id': 'root',
              'seq': 1,
              'channelId': 'c1',
              'threadRootId': null,
              'authorId': _rootAuthor,
              'body': '원글: 이거 해 줘',
              'kind': 'user',
              'lane': ?_rootLane,
              'replyCount': _replies.length,
              'createdAt': at.toIso8601String(),
            },
            for (final r in _replies)
              {
                'id': r.id,
                'seq': ++seq,
                'channelId': 'c1',
                'threadRootId': 'root',
                'authorId': r.author,
                'body': r.body,
                'kind': r.kind,
                'meta': ?r.meta,
                'lane': ?r.lane,
                'createdAt': (at = at.add(Duration(minutes: r.gap))).toIso8601String(),
              },
          ],
          'hasMore': false,
        });
      }
      if (path == '/ws-ticket') return _json({'ticket': 'tk'});
      return _json({'error': {'code': 'not_found', 'message': path}}, 404);
    });

Future<AppState> _boot(LaneViewStore store) async {
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
        ],
      }),
    ),
    apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: _client()),
    connector: (_) async => throw StateError('소켓 없음'),
    laneViewStore: store,
  );
  await app.boot();
  return app;
}

Future<AppState> _open(WidgetTester tester, {LaneViewStore? store, String? highlightId}) async {
  final app = (await tester.runAsync(() => _boot(store ?? MemoryLaneViewStore())))!;
  addTearDown(app.dispose);
  await tester.pumpWidget(MaterialApp(
    theme: harkroomTheme(Brightness.light),
    builder: (context, child) => I18n(strings: stringsFor('ko'), child: AppScope(state: app, child: child!)),
    home: ThreadScreen(channelId: 'c1', rootId: 'root', highlightId: highlightId, highlightSeq: highlightId == null ? null : 2),
  ));
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 400));
  expect(app.threadLoad['root'], LoadState.loaded);
  return app;
}

final _ko = stringsFor('ko');

/// 사람 원글 뒤 작업 로그 셋(위임 · 진행 아닌 글 · 보고) + 사람 칸 답.
List<_Row> _short() => [
      _r('r2', 'forge', '@codex 테스트 맡아 줘', lane: 'work', meta: {
        'kind': 'delegation',
        'delegation': {'to': ['codex'], 'open': <Object?>[]},
      }),
      _r('r3', 'codex', '돌리는 중이다\n둘째 줄', lane: 'work'),
      _r('r4', 'codex', '끝냈다', lane: 'work', meta: {
        'kind': 'report',
        'report': {'checks': ['테스트 통과']},
      }),
      _r('r5', 'forge', '<@me-1> 다 됐어', lane: 'human'),
    ];

/// 칸 표지 없는 옛 글로 같은 주고받기 — 채팅 창에서 옛 접기(규칙 04 추측)로 띠가 선다. 작업 칸(`work`) 글은
/// CL-9 N7 부터 채팅 창에 서지 않으므로, 채팅 창의 띠·「대화 / 전체」 시험은 이 옛 글로 본다(옛 접기 걷기는 s43).
List<_Row> _old() {
  _rootLane = null;
  _rootAuthor = 'forge';
  addTearDown(() {
    _rootLane = 'human';
    _rootAuthor = 'me-1';
  });
  return [
    _r('r2', 'codex', '돌리는 중이다'),
    _r('r3', 'forge', '실패 둘 고쳤다'),
    _r('r4', 'codex', '끝냈다'),
    _r('r5', 'me-1', '사람 말: 고마워'),
  ];
}

/// 일이 붙은 작업 로그: 단계 s7(위임·글·보고) + 일 없는 글 하나 + 사람 칸 답.
List<_Row> _worked() => [
      for (final r in _short().take(3)) _r(r.id, r.author, r.body, lane: 'work', meta: r.meta, work: {'id': 'w-1', 'delegationId': 'd-1', 'planStepId': 's7'}),
      _r('r6', 'codex', '옛 일 모름', lane: 'work'),
      _r('r5', 'forge', '<@me-1> 다 됐어', lane: 'human'),
    ];

final _band = find.byKey(const ValueKey('x:r2:open'));

void main() {
  tearDown(() => _replies = []);

  testWidgets('작업 칸 글은 채팅 제자리에서 회색 띠로 접히고, 시트 단추는 없다(s127)', (tester) async {
    _replies = _worked();
    await _open(tester);
    expect(find.byKey(const Key('exchange-r2')), findsOneWidget);
    expect(find.textContaining('다 됐어'), findsOneWidget);
    expect(find.byKey(const Key('thread-work-log')), findsNothing);
    expect(find.byKey(const Key('lane-view-switch')), findsOneWidget);
  });

  testWidgets('결과물(선택 카드)은 띠를 둘로 쪼개고 제자리에 선다(s127)', (tester) async {
    _replies = [
      _r('r2', 'codex', '첫 작업', lane: 'work'),
      _r('r3', 'codex', '고를 것', lane: 'work', meta: {
        'kind': 'ask',
        'ask': {
          'question': '어느 쪽?',
          'options': [
            {'id': 'a', 'label': 'A'},
            {'id': 'b', 'label': 'B'},
          ],
          'to': {'kind': 'human'},
        },
      }),
      _r('r4', 'forge', '다음 작업', lane: 'work'),
    ];
    await _open(tester);
    expect(find.byKey(const Key('exchange-r2')), findsOneWidget);
    expect(find.byKey(const Key('exchange-r4')), findsOneWidget);
    expect(tester.getRect(find.byKey(const Key('exchange-r2'))).top,
        lessThan(tester.getRect(find.byKey(const Key('exchange-r4'))).top));
  });

  testWidgets('21–49줄 띠는 앞 3 · 뒤 3 + 「N줄 더 보기」 하나로 나머지를 연다(s127 ⑥)', (tester) async {
    tester.view.physicalSize = const Size(375, 2000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    _replies = [for (var i = 0; i < 25; i++) _r('w$i', i.isEven ? 'forge' : 'codex', '작업 $i', lane: 'work')];
    await _open(tester);
    await tester.tap(find.byKey(const Key('exchange-w0')));
    await tester.pump();
    final rows = find.byWidgetPredicate((w) => w.key is ValueKey<String> && (w.key! as ValueKey<String>).value.startsWith('lane-log-row-'));
    expect(rows, findsNWidgets(6));
    expect(find.text(_ko.bandMore(19)), findsOneWidget);
    await tester.tap(find.byKey(const Key('band-more-w22')));
    await tester.pump();
    expect(rows, findsNWidgets(25));
    expect(tester.takeException(), isNull);
  });

  testWidgets('스위치 칸은 28 높이로 서고, 누르는 면은 44 다(designer 수1)', (tester) async {
    _replies = _old();
    final app = await _open(tester);
    expect(tester.getSize(find.byKey(const Key('lane-view-chat-box'))).height, 28);
    expect(tester.getSize(find.byKey(const Key('lane-view-all'))).height, 44);
    // 보이는 칸 바깥(위 가장자리)을 눌러도 바뀐다.
    final r = tester.getRect(find.byKey(const Key('lane-view-all')));
    await tester.tapAt(Offset(r.center.dx, r.top + 3));
    await tester.pump();
    expect(app.laneViewAll, isTrue);
  });

  testWidgets('머리 제목은 누르면 고치기 시트가 열리고, 보관된 채널에서는 눌리지 않는다', (tester) async {
    _replies = _short();
    await _open(tester);
    await tester.tap(find.byKey(const Key('thread-title')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    expect(find.byKey(const Key('thread-title-field')), findsOneWidget);

    await tester.pumpWidget(const SizedBox());
    _archivedAt = '2026-10-14T00:00:00.000Z';
    addTearDown(() => _archivedAt = null);
    await _open(tester);
    expect(find.byKey(const Key('thread-title-text')), findsOneWidget);
    expect(find.byKey(const Key('thread-title-edit')), findsNothing);
    expect(find.byKey(const Key('thread-title')), findsNothing);
  });

  testWidgets('작업 로그 띠는 펼치면 한 줄 목록이고, 줄을 누르면 그 자리에서 본문이 열린다', (tester) async {
    _replies = _worked();
    await _open(tester);
    await tester.tap(find.byKey(const Key('exchange-r2')));
    await tester.pump();
    expect(find.byKey(const Key('lane-log-list')), findsOneWidget);
    for (final id in ['r2', 'r3', 'r4']) {
      expect(find.byKey(Key('lane-log-row-$id')), findsOneWidget, reason: id);
    }
    // 종류 칩: 위임 · 글 · 보고. 위임 줄은 「누가 → 누구」.
    expect(find.descendant(of: find.byKey(const Key('lane-log-kind-r2')), matching: find.text(_ko.laneKindDelegation)),
        findsOneWidget);
    expect(find.descendant(of: find.byKey(const Key('lane-log-kind-r4')), matching: find.text(_ko.laneKindReport)),
        findsOneWidget);
    expect(find.text('forge → codex'), findsOneWidget);
    // 한 줄은 첫 줄만 — 둘째 줄은 줄을 열어야 보인다.
    expect(find.textContaining('둘째 줄'), findsNothing);
    await tester.tap(find.byKey(const Key('lane-log-row-r3')));
    await tester.pump();
    expect(find.byKey(const Key('lane-log-open-r3')), findsOneWidget);
    expect(find.textContaining('둘째 줄'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('머리 「전체」는 띠를 모두 펼치고 기억하며, 「대화」로 돌아오면 다시 접는다', (tester) async {
    _replies = _old();
    final store = MemoryLaneViewStore();
    final app = await _open(tester, store: store);
    expect(find.byKey(const Key('lane-view-switch')), findsOneWidget);
    expect(_band, findsNothing);
    await tester.tap(find.byKey(const Key('lane-view-all')));
    await tester.pump();
    expect(app.laneViewAll, isTrue);
    expect(store.values.values, [true]);
    expect(_band, findsOneWidget);
    // 「전체」에서는 띠 머리가 누를 수 없는 머리말이고 「접기」도 없다.
    final line = tester.widget<Text>(find.byKey(const Key('exchange-line-r2'))).textSpan!.toPlainText();
    expect(line, isNot(contains(_ko.exchangeCollapse)));
    await tester.tap(find.byKey(const Key('exchange-r2')));
    await tester.pump();
    expect(_band, findsOneWidget);
    await tester.tap(find.byKey(const Key('lane-view-chat')));
    await tester.pump();
    expect(app.laneViewAll, isFalse);
    expect(store.values, isEmpty);
    expect(_band, findsNothing);
  });

  testWidgets('「대화」로 돌아오면 손으로 펼친 띠도 접는다', (tester) async {
    _replies = _old();
    await _open(tester);
    await tester.tap(find.byKey(const Key('exchange-r2')));
    await tester.pump();
    expect(_band, findsOneWidget);
    await tester.tap(find.byKey(const Key('lane-view-all')));
    await tester.pump();
    await tester.tap(find.byKey(const Key('lane-view-chat')));
    await tester.pump();
    expect(_band, findsNothing);
  });

  testWidgets('저장된 「전체」로 연다', (tester) async {
    _replies = _old();
    final store = MemoryLaneViewStore()..values['https://h.example.com#me-1'] = true;
    final app = await _open(tester, store: store);
    // 커뮤니티 키 꼴이 다르면 이 시험이 먼저 알려 준다.
    expect(app.activeKey, 'https://h.example.com#me-1');
    expect(app.laneViewAll, isTrue);
    expect(_band, findsOneWidget);
  });

  testWidgets('접힌 띠가 없는 스레드에는 스위치를 세우지 않는다', (tester) async {
    _replies = [_r('r2', 'me-1', '사람 말', lane: 'human')];
    await _open(tester);
    expect(find.byKey(const Key('lane-view-switch')), findsNothing);
  });

  testWidgets('옛/새 경계 줄은 첫 표지 글 앞에 한 번만 선다', (tester) async {
    _rootLane = null;
    addTearDown(() => _rootLane = 'human');
    _replies = [
      _r('r2', 'forge', '옛 글 하나'),
      _r('r3', 'codex', '옛 글 둘'),
      ..._short().map((r) => _r('n${r.id}', r.author, r.body, lane: r.lane, meta: r.meta)),
    ];
    await _open(tester);
    expect(find.byKey(const Key('lane-boundary')), findsOneWidget);
    expect(find.text(_ko.laneBoundary), findsOneWidget);
    // 작업 칸 글(nr2~nr4)은 채팅 창에 서지 않으니, 경계 줄은 남은 첫 표지 글(사람 칸 nr5) 위에 선다.
    final boundary = tester.getRect(find.byKey(const Key('lane-boundary')));
    final next = tester.getRect(find.textContaining('다 됐어'));
    expect(boundary.bottom, lessThanOrEqualTo(next.top + 0.5));
  });

  testWidgets('처음부터 표지가 붙은 스레드에는 경계 줄이 없다', (tester) async {
    _replies = _short();
    await _open(tester);
    expect(find.byKey(const Key('lane-boundary')), findsNothing);
  });

  testWidgets('50줄 이상 띠에 칩이 붙어도 구분점이 한 번씩만 찍힌다(designer B 2)', (tester) async {
    tester.view.physicalSize = const Size(375, 2000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    _replies = [
      for (var i = 0; i < 30; i++) _r('w$i', i.isEven ? 'forge' : 'codex', '작업 $i', lane: 'work'),
      // 에이전트에게 온 카드 — 결과가 아니라 띠 안에 남아 「카드 1」 칩이 된다.
      _r('w30', 'codex', '고를 것', lane: 'work', meta: {
        'kind': 'ask',
        'ask': {
          'options': [
            {'id': 'a', 'label': 'A'},
            {'id': 'b', 'label': 'B'},
          ],
          'to': {'kind': 'account', 'accountId': 'forge'},
        },
      }),
      for (var i = 31; i < 55; i++) _r('w$i', 'forge', '작업 $i', lane: 'work'),
    ];
    await _open(tester);
    final line = tester.widget<Text>(find.byKey(const Key('exchange-line-w0'))).textSpan!.toPlainText();
    expect(line, startsWith('${_ko.laneWorkLog(55)} · ${_ko.bandChipCards(1)} · '));
    expect(line, isNot(contains(' ·  · ')));
    expect(line, isNot(contains('·  ·')));
    expect(tester.takeException(), isNull);
  });

  testWidgets('50줄 이상 일: 펼친 띠에서 1시간 묶음 · 40줄 넘는 묶음은 20줄 + 더 보기(n2)', (tester) async {
    tester.view.physicalSize = const Size(375, 2000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    _replies = [
      // 첫 시간: 45줄(1분 간격) — 위임 1 · 보고 1 포함.
      _r('w0', 'forge', '맡긴다', lane: 'work', meta: {
        'kind': 'delegation',
        'delegation': {'to': ['codex'], 'open': <Object?>[]},
      }),
      for (var i = 1; i < 44; i++) _r('w$i', i.isEven ? 'forge' : 'codex', '작업 $i', lane: 'work'),
      _r('w44', 'codex', '보고', lane: 'work', meta: {
        'kind': 'report',
        'report': {'checks': ['됐다']},
      }),
      // 다음 시간으로 넘겨 10줄.
      for (var i = 45; i < 55; i++) _r('w$i', 'forge', '작업 $i', lane: 'work', gap: i == 45 ? 30 : 1),
    ];
    await _open(tester);
    await tester.tap(find.byKey(const Key('exchange-w0')));
    await tester.pump();
    final hours = find.byWidgetPredicate((w) => w.key is ValueKey<String> && (w.key! as ValueKey<String>).value.startsWith('lane-log-hour-'));
    expect(hours, findsNWidgets(2));
    // 묶음은 처음엔 닫혀 있다.
    expect(find.byWidgetPredicate((w) => w.key is ValueKey<String> && (w.key! as ValueKey<String>).value.startsWith('lane-log-row-')),
        findsNothing);
    await tester.tap(hours.first);
    await tester.pump();
    final rows = find.byWidgetPredicate((w) => w.key is ValueKey<String> && (w.key! as ValueKey<String>).value.startsWith('lane-log-row-'));
    expect(rows, findsNWidgets(laneHourPage));
    final more = find.byWidgetPredicate((w) => w.key is ValueKey<String> && (w.key! as ValueKey<String>).value.startsWith('lane-log-more-'));
    expect(more, findsOneWidget);
    expect(find.text(_ko.laneMore(25)), findsOneWidget);
    await tester.tap(more);
    await tester.pump();
    expect(rows, findsNWidgets(45));
    expect(tester.takeException(), isNull);
  });

  group('판정', () {
    MessageRow m(String id, {String? lane, String kind = 'user', Map<String, Object?>? meta}) => MessageRow.fromJson({
          'id': id,
          'seq': 1,
          'channelId': 'c1',
          'authorId': 'forge',
          'body': 'b',
          'kind': kind,
          'meta': ?meta,
          'lane': ?lane,
          'createdAt': _t0.toIso8601String(),
        });

    test('laneBoundaryId — 옛 글 뒤 첫 표지 글, 옛 글만·처음부터 표지면 없음', () {
      expect(laneBoundaryId([m('a'), m('b', lane: 'work'), m('c', lane: 'human')]), 'b');
      expect(laneBoundaryId([m('a'), m('b')]), isNull);
      expect(laneBoundaryId([m('a', lane: 'work'), m('b')]), isNull);
      expect(laneBoundaryId(const []), isNull);
    });

    test('laneRowKind — 진행·예약·머지·시스템·위임·보고·글', () {
      expect(laneRowKind(m('a', kind: 'progress')), LaneRowKind.progress);
      expect(laneRowKind(m('a', kind: 'wake')), LaneRowKind.wake);
      expect(
        laneRowKind(m('a', kind: 'system', meta: {
          'i18n': {'key': 'system.merge.mergedGranted', 'args': <String, Object?>{}},
        })),
        LaneRowKind.merge,
      );
      expect(laneRowKind(m('a', kind: 'system')), LaneRowKind.system);
      expect(
        laneRowKind(m('a', meta: {
          'kind': 'delegation',
          'delegation': {'to': ['codex']},
        })),
        LaneRowKind.delegation,
      );
      expect(
        laneRowKind(m('a', meta: {
          'kind': 'report',
          'report': {'checks': ['ok']},
        })),
        LaneRowKind.report,
      );
      // 빈 checks 는 보고가 아니다(원본 readReportMeta).
      expect(
        laneRowKind(m('a', meta: {
          'kind': 'report',
          'report': {'checks': <String>[]},
        })),
        LaneRowKind.post,
      );
      expect(laneRowKind(m('a')), LaneRowKind.post);
    });

    test('laneHourBlocks — 이어진 같은 시간끼리', () {
      MessageRow at(String id, int h, int min) => MessageRow.fromJson({
            'id': id,
            'seq': 1,
            'channelId': 'c1',
            'authorId': 'forge',
            'body': 'b',
            'createdAt': DateTime(2026, 10, 13, h, min).toUtc().toIso8601String(),
          });
      final blocks = laneHourBlocks([at('a', 9, 1), at('b', 9, 59), at('c', 10, 0), at('d', 11, 5)]);
      expect([for (final b in blocks) (b.start, b.end)], [(0, 2), (2, 3), (3, 4)]);
    });

    test('dayOrClockLabel — 오늘은 시각, 아니면 날짜만 · noBreak 는 보이는 글자를 그대로 둔다', () {
      final now = DateTime(2026, 10, 13, 12);
      expect(dayOrClockLabel(DateTime(2026, 10, 13, 9, 10), now), '09:10');
      expect(dayOrClockLabel(DateTime(2026, 10, 12, 9, 10), now), '10/12');
      final nb = noBreak('1시간 23분');
      expect(nb.replaceAll('\u2060', '').replaceAll('\u00A0', ' '), '1시간 23분');
      expect(nb.contains(' '), isFalse);
    });

    test('문구 — en', () {
      final en = stringsFor('en');
      expect(en.laneLines(1), '1 line');
      expect(en.laneMore(3), '3 more lines');
      expect(en.laneViewChat, 'Chat');
      expect(en.laneViewAll, 'All');
      expect(en.exchangeLast.replaceFirst('{time}', '09:00'), 'last 09:00');
    });
  });
}
