import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/ask.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/permission_card.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/ask_card.dart';
import 'package:harkroom/screens/card_decision.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

// 승인 카드의 단추 — 서버가 준 「이 사람이 이 카드를 어디까지 정할 수 있나」만 따른다. 데스크톱 test/cardDecide.test.tsx 와 짝이다.

const _week = {'upTo': 'week', 'options': ['approve_once', 'approve_turn', 'approve_exact_7d', 'approve_mandate', 'approve_new_mandate', 'approve_work', 'deny'], 'why': null, 'stage': 3};
const _once = {'upTo': 'once', 'options': ['approve_once', 'approve_turn', 'deny'], 'why': 'stage', 'stage': 2};
Map<String, Object?> _none(String why, int? stage) => {'upTo': 'none', 'options': <String>[], 'why': why, 'stage': stage};
Map<String, Object?> _reply([Object? card, bool can = true]) =>
    {'viewerCanDecide': can, 'asOwner': false, 'decideScope': 'list', 'ownerAccountId': 'owner-9', 'card': ?card};

/// 차례로 주는 답. 마지막 것은 되풀이한다. 숫자는 그 상태로 거절한다.
List<Object> _answers = [];
final _asked = <String>[];
int _answerStatus = 200;
Map<String, Object?>? _root;

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

Future<AppState> _open({String me = 'me-1'}) async {
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': me,
        'communities': [
          {'accountId': me, 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'},
        ],
      }),
    ),
    apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: MockClient((req) async {
          final path = req.url.path;
          if (path == '/auth/me') return _json({'id': me, 'handle': 'carol', 'displayName': '', 'isAdmin': false});
          if (path == '/channels') return _json({'channels': <Object?>[]});
          if (path == '/accounts') {
            return _json({
              'accounts': [
                {'id': 'me-1', 'handle': 'carol', 'displayName': '', 'isAgent': false, 'isDisabled': false},
                {'id': 'owner-9', 'handle': 'alice', 'displayName': '', 'isAgent': false, 'isDisabled': false},
              ],
            });
          }
          if (path == '/reads') return _json({'reads': <Object?>[]});
          if (path.startsWith('/inbox')) return _json({'entries': <Object?>[]});
          if (path == '/messages/root1' && _root != null) return _json(_root!);
          if (path == '/agents/ag1/decide-check') {
            _asked.add(req.url.query);
            final a = _answers.length > 1 ? _answers.removeAt(0) : _answers.first;
            return a is int ? _json({'error': {'code': 'x', 'message': ''}}, a) : _json(a);
          }
          if (req.method == 'POST') return _json({'error': {'code': 'forbidden', 'message': ''}}, _answerStatus);
          return _json({'error': {'code': 'not_found', 'message': path}}, 404);
        })),
    connector: (_) async => throw StateError('소켓 없음'),
  );
  await app.boot();
  return app;
}

Map<String, Object?> _command([List<String> options = const ['approve_once', 'approve_turn', 'approve_exact_7d', 'deny'], Map<String, Object?> pr = const {}]) => {
      'kind': 'ask',
      'ask': {
        'to': {'kind': 'human'},
        'options': [for (final o in options) {'id': o, 'label': o}],
      },
      'permissionRequest': {
        'requestId': 'r1', 'agentId': 'ag1', 'ownerAccountId': 'owner-9', 'channelId': 'c1', 'kind': 'command', 'target': 'kubectl get pods', 'status': 'pending',
        'line': {'cap': 'command', 'scope': 'kubectl get pods', 'limits': {'approve_once': {'uses': 1}}},
        'approval': {'week': options.contains('approve_exact_7d')},
        'askerAccountId': 'me-1',
        ...pr,
      },
    };

Map<String, Object?> _row(Map<String, Object?> meta, {String id = 'm1', String channel = 'c1', Object? cardUi}) => {
      'id': id, 'seq': 1, 'channelId': channel, 'threadRootId': null, 'authorId': 'ag1', 'body': '', 'kind': 'user', 'createdAt': '2026-10-21T05:41:00Z', 'meta': meta,
      if (cardUi != null) ...{'uiOrigin': 'server_grant', 'cardUi': cardUi},
    };

Widget _host(AppState app, Widget child, {String lang = 'ko'}) => AppScope(
      state: app,
      child: MaterialApp(
        theme: harkroomTheme(Brightness.light),
        home: I18n(
          strings: stringsFor(lang),
          child: Scaffold(body: SizedBox(width: 375, child: SingleChildScrollView(child: child))),
        ),
      ),
    );

Future<void> _settle(WidgetTester t) async {
  for (var i = 0; i < 6; i++) {
    await t.pump(const Duration(milliseconds: 20));
  }
}

Future<AppState> _show(WidgetTester t, Map<String, Object?> meta, {String me = 'me-1', String lang = 'ko'}) async {
  t.view.physicalSize = const Size(375, 1200);
  t.view.devicePixelRatio = 1;
  addTearDown(t.view.reset);
  final app = (await t.runAsync(() => _open(me: me)))!;
  final m = MessageRow.fromJson(_row(meta));
  await t.pumpWidget(_host(app, AskCard(message: m, ask: AskMeta.read(meta)!), lang: lang));
  await _settle(t);
  return app;
}

List<String> _options(WidgetTester t) => [
      for (final e in find.byWidgetPredicate((w) => w is ButtonStyleButton && w.key.toString().contains('ask-option-m1-')).evaluate())
        (e.widget.key! as ValueKey<String>).value.substring('ask-option-m1-'.length),
    ];
String _text(WidgetTester t, String key) => t.widget<Text>(find.byKey(Key(key))).textSpan!.toPlainText();
const _level2 = '책임자 @alice만 줄 수 있다 (너는 2단계)';

void main() {
  setUp(() {
    _answers = [_reply(_once)];
    _asked.clear();
    _answerStatus = 403;
    _root = null;
  });

  testWidgets('3단계 — 단추가 다 있다', (t) async {
    _answers = [_reply(_week)];
    await _show(t, _command());
    expect(_options(t), ['approve_once', 'approve_turn', 'approve_exact_7d', 'deny']);
    expect(_asked.single, 'channelId=c1&requestId=r1');
    expect(find.textContaining('책임자 @alice만', findRichText: true), findsNothing);
  });

  testWidgets('2단계 — [7일]만 빠지고 까닭 한 줄, 폭 375 에서 넘치지 않는다', (t) async {
    await _show(t, _command());
    expect(_options(t), ['approve_once', 'approve_turn', 'deny']);
    expect(find.textContaining(_level2, findRichText: true), findsOneWidget);
    expect(find.textContaining('7일 허락 없음', findRichText: true), findsWidgets);
    expect(t.takeException(), isNull);
  });

  testWidgets('2단계, 7일만 있는 카드 — [거절]만, 정할 수 있다고 하지 않는다', (t) async {
    await _show(t, _command(['approve_exact_7d', 'deny'], {'line': {'cap': 'command', 'scope': 'x', 'limits': <String, Object?>{}}}));
    expect(_options(t), ['deny']);
    expect(find.textContaining('7일 허락만 있는 카드이고', findRichText: true), findsOneWidget);
    expect(find.textContaining('네가 정할 수 있다'), findsNothing);
  });

  for (final (name, card, line) in [
    ('1단계', _none('stage', 1), '책임자 @alice가 정한다 (너는 1단계)'),
    ('남이 시킨 일', _none('not_asker', 3), '책임자 @alice가 정한다 (네가 시킨 일이 아니다)'),
    ('누가 시킨 일인지 모름', _none('asker_unknown', 2), '책임자 @alice가 정한다 (누가 시킨 일인지 모른다)'),
  ]) {
    testWidgets('$name — 단추 없이 누가 정하고 왜 나는 아닌지', (t) async {
      _answers = [_reply(card, false)];
      await _show(t, _command());
      expect(_options(t), isEmpty);
      expect(_text(t, 'card-decide-owner'), line);
    });
  }

  testWidgets('소유자는 그 값에 막히지 않는다', (t) async {
    _answers = [_reply(_none('stage', 1))];
    await _show(t, _command(), me: 'owner-9');
    expect(_options(t), ['approve_once', 'approve_turn', 'approve_exact_7d', 'deny']);
  });

  testWidgets('옛 서버 — 지금 화면 그대로', (t) async {
    _answers = [_reply()];
    await _show(t, _command());
    expect(_options(t), ['approve_once', 'approve_turn', 'approve_exact_7d', 'deny']);
    expect(find.textContaining('책임자 @alice만', findRichText: true), findsNothing);
  });

  testWidgets('404 — 소유자를 기다리는 지금 줄', (t) async {
    _answers = [404];
    await _show(t, _command());
    expect(_options(t), isEmpty);
    expect(find.byKey(const Key('perm-readonly-m1')), findsOneWidget);
    expect(find.byKey(const Key('card-decide-failed')), findsNothing);
    expect(_asked, hasLength(1));
  });

  testWidgets('확인 실패 — 단추를 짐작하지 않고 다시 시도한다', (t) async {
    _answers = [502, _reply(_once)];
    await _show(t, _command());
    expect(_options(t), isEmpty);
    expect(_text(t, 'card-decide-failed'), '! 네가 정할 수 있는지 확인하지 못했다');
    expect(_asked, hasLength(1));
    await t.tap(find.byKey(const Key('card-decide-retry')));
    await _settle(t);
    expect(_options(t), ['approve_once', 'approve_turn', 'deny']);
  });

  Future<AppState> press(WidgetTester t, Object after, [Map<String, Object?>? meta]) async {
    _answers = [_reply(_week), after];
    final app = await _show(t, meta ?? _command());
    await t.tap(find.byKey(const Key('ask-option-m1-approve_exact_7d')));
    await _settle(t);
    return app;
  }

  testWidgets('거절됨, 2단계로 — 까닭이 카드에 남고 단추는 잠깐 잠긴다', (t) async {
    await press(t, _reply(_once));
    expect(_text(t, 'card-decide-refused'), '! 정하지 못했다 — 카드를 보는 사이 2단계로 바뀌어 7일은 줄 수 없다. 이번 한 번은 허락할 수 있다');
    expect(find.byType(SnackBar), findsNothing);
    ButtonStyleButton once() => t.widget(find.byKey(const Key('ask-option-m1-approve_once')));
    expect(once().onPressed, isNull);
    await t.pump(refusedLock);
    await t.pump();
    expect(once().onPressed, isNotNull);
  });

  for (final (stage, why) in [(1, '1단계로 바뀌었다'), (null, '허용이 끝났다')]) {
    testWidgets('거절됨, $why — 단추가 모두 사라진다', (t) async {
      await press(t, _reply(_none('stage', stage), false));
      expect(_text(t, 'card-decide-refused'), '! 정하지 못했다 — 카드를 보는 사이 $why. 책임자 @alice가 정한다');
      expect(_options(t), isEmpty);
      expect(find.byKey(const Key('card-decide-owner')), findsNothing);
      await t.pump(refusedLock);
    });
  }

  testWidgets('뒤에서 다시 묻다 실패하면 보던 단추를 그대로 둔다', (t) async {
    _answers = [_reply(_once), 502];
    final app = await _show(t, _command());
    await app.recheckDecide('ag1', 'c1', requestId: 'r1');
    await _settle(t);
    expect(_asked, hasLength(2));
    expect(_options(t), ['approve_once', 'approve_turn', 'deny']);
    expect(find.byKey(const Key('card-decide-failed')), findsNothing);
  });

  testWidgets('거절 뒤 다시 읽지 못했으면, 뒤에서 또 실패해도 단추를 되살리지 않는다', (t) async {
    _answers = [_reply(_week), 502];
    final app = await _show(t, _command());
    final a = app.recheckDecide('ag1', 'c1', requestId: 'r1', doubt: true);
    final b = app.recheckDecide('ag1', 'c1', requestId: 'r1');
    await Future.wait([a, b]);
    await _settle(t);
    expect(_options(t), isEmpty);
    expect(find.byKey(const Key('card-decide-failed')), findsOneWidget);
  });

  testWidgets('거절됨, 다시 읽어도 그대로 — 「바뀌었다」고 하지 않는다', (t) async {
    await press(t, _reply(_week));
    expect(_text(t, 'card-decide-refused'), '! 정하지 못했다 — 서버가 이 선택을 받지 않았다');
    expect(_options(t), ['approve_once', 'approve_turn', 'approve_exact_7d', 'deny']);
    await t.pump(refusedLock);
  });

  testWidgets('거절됨, 단계는 그대로인데 누를 수 있는 것이 달라짐', (t) async {
    await press(t, _reply({..._once, 'why': null, 'stage': 3}));
    expect(_text(t, 'card-decide-refused'), '! 정하지 못했다 — 네가 정할 수 있는 범위가 바뀌었다');
    await t.pump(refusedLock);
  });

  testWidgets('거절됐는데 다시 읽지도 못함 — [다시 확인]', (t) async {
    await press(t, 502);
    expect(_text(t, 'card-decide-refused'), '! 정하지 못했다 — 네가 정할 수 있는 범위가 바뀌었을 수 있다');
    expect(_options(t), isEmpty);
    _answers = [_reply(_once)];
    await t.tap(find.byKey(const Key('card-decide-recheck')));
    await _settle(t);
    expect(_options(t), ['approve_once', 'approve_turn', 'deny']);
    expect(find.byKey(const Key('card-decide-refused')), findsNothing);
    await t.pump(refusedLock);
  });

  testWidgets('다시 읽지 못했다고 적은 뒤, 뒤에서 새 답을 받으면 단추가 돌아오고 그 줄은 지운다', (t) async {
    final app = await press(t, 502);
    expect(find.byKey(const Key('card-decide-recheck')), findsOneWidget);
    _answers = [_reply(_once)];
    await app.recheckDecide('ag1', 'c1', requestId: 'r1');
    await _settle(t);
    expect(_options(t), ['approve_once', 'approve_turn', 'deny']);
    expect(find.byKey(const Key('card-decide-refused')), findsNothing);
    await t.pump(refusedLock);
  });

  testWidgets('거울 — 원본의 채널과 요청으로 묻는다', (t) async {
    _root = _row(_command(['approve_mandate', 'approve_turn', 'deny'], {'channelId': 'c-origin', 'requestId': 'r-origin', 'kind': 'tool', 'approval': null}), id: 'root1', channel: 'c-origin');
    final meta = _command(['approve_mandate', 'approve_turn', 'deny'])..remove('permissionRequest');
    meta['permissionMirror'] = {'rootId': 'root1', 'neutral': false, 'kind': 'tool', 'ownerAccountId': 'owner-9', 'line': {'cap': 'tool', 'scope': 'x', 'limits': <String, Object?>{}}};
    await _show(t, meta);
    expect(_asked.last, 'channelId=c-origin&requestId=r-origin');
    expect(_options(t), ['approve_turn', 'deny']);
    expect(find.textContaining(_level2, findRichText: true), findsOneWidget);
  });

  testWidgets('묶음 줄 — 정할 수 없어도 원 스레드로 가는 길은 남는다', (t) async {
    _answers = [_reply(_none('not_asker', 3), false)];
    final app = (await t.runAsync(_open))!;
    final meta = _command();
    await t.pumpWidget(_host(app, AskCard(
      message: MessageRow.fromJson(_row(meta)), ask: AskMeta.read(meta)!, embeddedAnswer: (_) async {}, embeddedTrailing: const Text('원 스레드', key: Key('trail')),
    )));
    await _settle(t);
    expect(_options(t), isEmpty);
    expect(find.byKey(const Key('trail')), findsOneWidget);
  });

  group('머지 카드', () {
    final tree = [
      {'version': '1.0', 'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 's1', 'components': [
        {'id': 'root', 'component': 'Column', 'children': ['a', 'o', 'n']},
        {'id': 'a', 'component': 'GrantButton', 'grant': 'approve'},
        {'id': 'o', 'component': 'GrantButton', 'grant': 'approve_once'},
        {'id': 'n', 'component': 'GrantButton', 'grant': 'decline'},
      ]}},
    ];
    final meta = _command(['approve_new_mandate', 'deny'], {
      'kind': 'merge', 'approval': null, 'chatApproves': 'approve_once',
      'once': {'number': 7, 'headSha': 'abc123', 'reason': 'not_granted'},
      'line': {'cap': 'merge', 'scope': 'repo:o/r', 'limits': {'approve_new_mandate': {'untilMs': 604800000}}},
    });
    Future<void> show(WidgetTester t) async {
      final app = (await t.runAsync(_open))!;
      await t.pumpWidget(_host(app, CardUiView(message: MessageRow.fromJson(_row(meta, cardUi: tree)), origin: 'server_grant', tree: tree)));
      await _settle(t);
    }

    bool has(String g) => find.byKey(Key('card-grant-$g')).evaluate().isNotEmpty;
    String caption(WidgetTester t) => t.widget<Text>(find.byKey(const Key('card-caption'))).data!;

    testWidgets('2단계 — [이번 한 번 머지]가 채운 단추가 되고 까닭은 단추 아래', (t) async {
      await show(t);
      expect(has('approve'), isFalse);
      expect(t.widget(find.byKey(const Key('card-grant-approve_once'))), isA<FilledButton>());
      expect(caption(t), '권한을 연다 · 너는 이번 한 번까지');
      expect(_text(t, 'card-no-week'), '· 7일 허락 없음 — $_level2');
      expect(t.getTopLeft(find.byKey(const Key('card-no-week'))).dy, greaterThan(t.getBottomLeft(find.byKey(const Key('card-grant-decline'))).dy - 1));
    });
    testWidgets('3단계·1단계·옛 서버', (t) async {
      _answers = [_reply(_week)];
      await show(t);
      expect([has('approve'), has('approve_once'), has('decline')], [true, true, true]);
      expect(caption(t), '권한을 연다 · 너는 7일까지');
      _answers = [_reply(_none('stage', 1), false)];
      await t.pumpWidget(const SizedBox());
      await show(t);
      expect([has('approve'), has('approve_once'), has('decline')], [false, false, false]);
      expect(_text(t, 'card-decide-owner'), '책임자 @alice가 정한다 (너는 1단계)');
      expect(find.byKey(const Key('card-grant-hint-chatOnce')), findsNothing);
      _answers = [_reply()];
      await t.pumpWidget(const SizedBox());
      await show(t);
      expect([has('approve'), has('approve_once'), has('decline')], [true, true, true]);
      expect(caption(t), contains('책임자'));
      expect(find.byKey(const Key('card-grant-hint-chatOnce')), findsOneWidget);
    });
    testWidgets('계정은 책임자만 고른다 — 다른 사람에게는 누가 고르는지만 적는다', (t) async {
      final withAccount = [tree[0], {'version': '1.0', 'updateComponents': {'surfaceId': 's1', 'components': [
        {'id': 'root', 'component': 'Column', 'children': ['acc', 'o']},
        {'id': 'acc', 'component': 'AccountSelect'},
        {'id': 'o', 'component': 'GrantButton', 'grant': 'approve_once'},
      ]}}];
      Future<void> draw(String me) async {
        final app = (await t.runAsync(() => _open(me: me)))!;
        await t.pumpWidget(_host(app, CardUiView(message: MessageRow.fromJson(_row(meta, cardUi: withAccount)), origin: 'server_grant', tree: withAccount)));
        await _settle(t);
      }

      await draw('me-1');
      expect(t.widget<Text>(find.byKey(const Key('card-account-operator-acc'))).data, '계정은 실행 기기가 고름');
      expect(find.byKey(const Key('card-account-acc')), findsNothing);
      await t.pumpWidget(const SizedBox());
      _answers = [{..._reply(), 'asOwner': true}];
      await draw('owner-9');
      expect(find.byKey(const Key('card-account-acc')), findsOneWidget);
      expect(find.byKey(const Key('card-account-operator-acc')), findsNothing);
    });
    testWidgets('거절됨 — 단추와 까닭을 같이 바꾼다', (t) async {
      _answers = [_reply(_week), _reply(_once)];
      await show(t);
      await t.tap(find.byKey(const Key('card-grant-approve')));
      await _settle(t);
      expect(_text(t, 'card-decide-refused'), contains('이번 한 번은 허락할 수 있다'));
      expect(has('approve'), isFalse);
      expect(find.byKey(const Key('card-press-rejected')), findsNothing);
      await t.pump(refusedLock);
    });
  });

  test('모르는 꼴은 없는 것으로 본다', () {
    expect(CardDecide.read(null), isNull);
    expect(CardDecide.read({'upTo': 'month', 'options': <String>[]}), isNull);
    expect(CardDecide.read({'upTo': 'once', 'options': 'deny'}), isNull);
    final c = CardDecide.read({'upTo': 'none', 'options': ['deny'], 'why': 'later', 'stage': 9})!;
    expect([c.options, c.why, c.stage], [isEmpty, null, null]);
  });
}
