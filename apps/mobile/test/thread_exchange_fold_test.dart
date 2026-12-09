import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/agent_exchange.dart';
import 'package:harkroom/screens/thread_screen.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 스레드 화면이 에이전트 주고받기를 **판정대로** 접어 그리는지 — 판정 자체는 계약 시험
/// (`agent_exchange_contract_test.dart`)이 데스크톱 표로 지킨다. 여기서는 화면이 그 판정을 쓰는지,
/// 접힌 줄을 누르면 펼쳐지고 다시 누르면 접히는지, 찾기·링크로 온 줄이 접힌 구간 안이면 펼친 채 여는지를 본다.

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

// 원글이 에이전트(forge)인 모양 — 원글 뒤 첫 답 예외에 기대지 않고 접힘만 본다.
const _shortLast = '다시 돌렸다 전부 통과';

/// 구간의 마지막 말(r4). 긴 말에서도 횟수가 보이는지 볼 때 바꾼다.
var _lastBody = _shortLast;

/// 글 id → 서버 칸 표지(CL-6). 비면 표지 없는 옛 글이다(규칙 04).
var _lanes = <String, String>{};

List<(String, String, String)> get _rows => [
      ('root', 'forge', '원글: 테스트 돌려 줘'),
      ('r2', 'codex', '돌리는 중이다'),
      ('r3', 'forge', '실패 둘 고쳤다'),
      ('r4', 'codex', _lastBody),
      ('r5', 'me-1', '사람 말: 고마워'),
    ];

MockClient _client() => MockClient((req) async {
      final path = req.url.path;
      if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false});
      if (path == '/channels') return _json({'channels': [{'id': 'c1', 'name': 'task', 'kind': 'standard'}]});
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
        var seq = 0;
        return _json({
          'messages': [
            for (final (id, author, body) in _rows)
              {
                'id': id,
                'seq': ++seq,
                'channelId': 'c1',
                'threadRootId': id == 'root' ? null : 'root',
                'authorId': author,
                'body': body,
                'kind': 'user',
                if (_lanes[id] != null) 'lane': _lanes[id],
                'replyCount': id == 'root' ? _rows.length - 1 : null,
                'createdAt': DateTime.utc(2026, 10, 13, 9).add(Duration(minutes: seq)).toIso8601String(),
              },
          ],
          'hasMore': false,
        });
      }
      if (path == '/ws-ticket') return _json({'ticket': 'tk'});
      return _json({'error': {'code': 'not_found', 'message': path}}, 404);
    });

Future<AppState> _boot() async {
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
  );
  await app.boot();
  return app;
}

Future<void> _open(WidgetTester tester, {String? highlightId, int? highlightSeq}) async {
  final app = (await tester.runAsync(_boot))!;
  addTearDown(app.dispose);
  await tester.pumpWidget(MaterialApp(
    theme: harkroomTheme(Brightness.light),
    builder: (context, child) => I18n(strings: stringsFor('ko'), child: AppScope(state: app, child: child!)),
    home: ThreadScreen(channelId: 'c1', rootId: 'root', highlightId: highlightId, highlightSeq: highlightSeq),
  ));
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 400));
  expect(app.threadLoad['root'], LoadState.loaded);
}

final _fold = find.byKey(const Key('exchange-r2'));
final _count = find.byKey(const Key('exchange-count-r2'));

void main() {
  testWidgets('에이전트끼리 주고받은 답글은 한 줄로 접히고, 원글과 사람 말은 그대로 선다', (tester) async {
    await _open(tester);
    expect(_fold, findsOneWidget);
    // 접힌 줄: 참여자 → 마지막 말 → 횟수.
    final line = tester.widget<Text>(find.byKey(const Key('exchange-line-r2'))).textSpan!.toPlainText();
    expect(line, contains('codex ↔ forge'));
    expect(line, contains('다시 돌렸다 전부 통과'));
    expect(tester.widget<Text>(_count).data, contains(stringsFor('ko').exchangeCount(3)));
    for (final hidden in ['돌리는 중이다', '실패 둘 고쳤다']) {
      expect(find.textContaining(hidden), findsNothing, reason: hidden);
    }
    // 머리 제목도 원글에서 뽑은 규칙 제목이라 같은 글이 선다 — 피드 안만 센다.
    expect(find.descendant(of: find.byKey(const Key('thread-feed')), matching: find.textContaining('원글: 테스트 돌려 줘')), findsOneWidget);
    expect(find.textContaining('사람 말: 고마워'), findsOneWidget);
  });

  testWidgets('마지막 말이 길어도 횟수는 말줄임에 잘리지 않고 줄 끝에 보인다(designer d1)', (tester) async {
    _lastBody = '전부 다시 돌렸다 ' * 20;
    addTearDown(() => _lastBody = _shortLast);
    tester.view.physicalSize = const Size(320, 700);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await _open(tester);
    // 횟수는 미리보기 글(말줄임 대상) 밖의 따로 선 글이다.
    expect(find.descendant(of: find.byKey(const Key('exchange-line-r2')), matching: find.textContaining('주고받음')),
        findsNothing);
    expect(tester.widget<Text>(_count).data, contains(stringsFor('ko').exchangeCount(3)));
    // 화면 안, 미리보기 오른쪽에 온전히 선다.
    final count = tester.getRect(_count);
    expect(count.right, lessThanOrEqualTo(320));
    expect(count.left, greaterThanOrEqualTo(tester.getRect(find.byKey(const Key('exchange-line-r2'))).right));
    expect(tester.takeException(), isNull);
  });

  testWidgets('접힌 줄을 누르면 펼쳐지고, 다시 누르면 접힌다', (tester) async {
    await _open(tester);
    await tester.tap(_fold);
    await tester.pump();
    for (final shown in ['돌리는 중이다', '실패 둘 고쳤다']) {
      expect(find.textContaining(shown), findsOneWidget, reason: shown);
    }
    expect(tester.widget<Semantics>(find.ancestor(of: _fold, matching: find.byType(Semantics)).first).properties.expanded, isTrue);
    await tester.tap(_fold);
    await tester.pump();
    expect(find.textContaining('돌리는 중이다'), findsNothing);
  });

  testWidgets('찾기·링크로 온 줄이 접힌 구간 안이면 펼친 채 연다', (tester) async {
    await _open(tester, highlightId: 'r3', highlightSeq: 3);
    expect(_fold, findsOneWidget);
    expect(find.textContaining('실패 둘 고쳤다'), findsOneWidget);
    // 강조가 걸린 동안은 눌러도 닫히지 않는다 — 가리킨 줄이 사라지면 안 된다.
    await tester.tap(_fold);
    await tester.pump();
    expect(find.textContaining('실패 둘 고쳤다'), findsOneWidget);
  });

  testWidgets('칸 표지가 work 인 글은 채팅 제자리에서 작업 로그 띠로 접힌다(s127)', (tester) async {
    _lanes = {'r2': 'work', 'r3': 'work', 'r4': 'work', 'r5': 'human'};
    addTearDown(() => _lanes = {});
    await _open(tester);
    expect(find.byKey(const Key('exchange-r2')), findsOneWidget);
    expect(find.textContaining('실패 둘 고쳤다'), findsNothing);
    expect(find.textContaining('사람 말: 고마워'), findsOneWidget);
    expect(find.byKey(const Key('thread-work-log')), findsNothing);
  });

  testWidgets('human 칸 에이전트 글은 work 띠를 둘로 끊고 펼쳐 선다(CL-6 · s127)', (tester) async {
    _lanes = {'r2': 'work', 'r3': 'human', 'r4': 'work'};
    addTearDown(() => _lanes = {});
    await _open(tester);
    expect(find.textContaining('실패 둘 고쳤다'), findsOneWidget);
    expect(find.byKey(const Key('exchange-r2')), findsOneWidget);
    expect(find.byKey(const Key('exchange-r4')), findsOneWidget);
  });

  test('결과는 띠를 쪼개고, 같은 미리보기 옛 버전은 앞 띠로 옮기며 최신에 버전 표지가 붙는다(s127 ②④)', () {
    MessageRow m(String id, {Map<String, Object?>? meta, String body = '', Map<String, Object?>? artifact}) =>
        MessageRow.fromJson({
          'id': id, 'seq': 1, 'channelId': 'c1', 'threadRootId': 'root', 'authorId': 'codex', 'body': body.isEmpty ? id : body,
          'kind': 'user', 'lane': 'work', 'meta': ?meta,
          'createdAt': DateTime.utc(2026, 12, 1).toIso8601String(),
          if (artifact != null)
            'attachments': [
              {'id': 'f-$id', 'filename': 'p.html', 'contentType': 'text/html', 'sizeBytes': 1, 'artifact': artifact},
            ],
        });
    final rows = [
      m('a'),
      m('v1', artifact: {'artifactId': 'art', 'version': 1}),
      m('b'),
      m('fail', meta: {'kind': 'failure', 'failure': {'retryable': true}}),
      m('v2', artifact: {'artifactId': 'art', 'version': 2, 'latestVersion': 3}),
      m('c'),
    ];
    final folded = collapseArtifactVersions(groupAgentExchanges(groupProgress(rows), {'codex'}.contains));
    String enc(FoldSlot s) => switch (s) {
          FoldMessage(:final message) => message.id,
          FoldExchange(:final messages) => '[${messages.map((x) => x.id).join(',')}]',
          FoldProgress() => 'p',
        };
    expect(folded.slots.map(enc), ['[a,v1,b]', 'fail', 'v2', '[c]']);
    expect(folded.tags, {'v2': (version: 2, count: 2)});
    expect(bandChips((folded.slots.first as FoldExchange).rows), (previews: 1, merges: 0, cards: 0));
    expect(stringsFor('ko').resultVersions(3, 2), 'v3 · 버전 2개');
    expect(stringsFor('en').resultVersions(3, 2), 'v3 · 2 versions');
  });

  test('answeredResults — 사람이 답한 카드가 링크로 가리킨 미리보기에 고른 라벨만(s127 ⑤)', () {
    MessageRow row(String id, String body, {Map<String, Object?>? meta, bool preview = false}) => MessageRow.fromJson({
          'id': id, 'seq': 1, 'channelId': 'c1', 'threadRootId': 'root', 'authorId': 'codex', 'body': body,
          'kind': 'user', 'createdAt': DateTime.utc(2026, 12, 1).toIso8601String(), 'meta': ?meta,
          if (preview)
            'attachments': [
              {'id': 'f-$id', 'filename': 'p.html', 'contentType': 'text/html', 'sizeBytes': 1,
                'artifact': {'artifactId': 'art-$id', 'version': 1}},
            ],
        });
    MessageRow ask(String id, String body, {String? answered, String by = 'me', String? prompt}) => row(id, body, meta: {
          'kind': 'ask',
          'ask': {
            'options': [
              {'id': 'go', 'label': '이대로 가'},
              {'id': 'no', 'label': '거절'},
            ],
            'to': {'kind': 'human'},
            'answeredWith': ?answered,
            'answeredBy': answered == null ? null : by,
            'prompt': ?prompt,
          },
        });
    final out = answeredResults([
      row('p1', '시안', preview: true),
      row('p2', '시안2', preview: true),
      row('p3', '시안3', preview: true),
      row('p4', '시안4', preview: true),
      row('rep', '보고'),
      ask('q1', '이거 괜찮아? harkroom://message/p1', answered: 'go'),
      ask('q2', '본문', answered: 'no', prompt: 'harkroom://message/p2 봐 줘'),
      ask('q3', '아직 harkroom://message/p3'),
      ask('q4', 'harkroom://message/p4', answered: '__text__'),
      ask('q5', '근거: harkroom://message/rep', answered: 'go'),
      ask('q6', 'harkroom://message/p3', answered: 'go', by: 'codex'),
    ], (id) => id == 'me');
    expect(out, {'p1': (label: '이대로 가'), 'p2': (label: '거절'), 'p4': (label: null)});
    expect(stringsFor('ko').resultAnsweredWith('거절'), '✓답함 · 거절');
    expect(stringsFor('en').resultAnswered, '✓ answered');
  });

  test('bandWindow — 21줄부터 앞 3 · 뒤 3, 찾은 줄 ±3 을 합친다(s127 ⑥)', () {
    expect(bandWindow(20, null), [(0, 20)]);
    expect(bandWindow(30, null), [(0, 3), (27, 30)]);
    expect(bandWindow(30, 15), [(0, 3), (12, 19), (27, 30)]);
    expect(bandWindow(30, 4), [(0, 8), (27, 30)]);
  });

  testWidgets('작업 로그 띠 문구 — en', (tester) async {
    expect(stringsFor('en').laneWorkLog(1), 'Work log · 1 line');
    expect(stringsFor('en').laneWorkLog(4), 'Work log · 4 lines');
  });
}
