// 막힘 카드(`meta.stuckCard`) — 맡긴 일이 30분 막히면 서버가 요청한 사람에게 세운다. 서버 본문은 에이전트에게 하는 말까지 든
// 한국어 고정 문장이라, 두 틀(옛 AskCard · 새 카드 틀) 모두 앱 언어로 바꿔 적고 받는 사람에게만 선택지를 보인다.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/agent_meta.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/i18n/system_text.dart';
import 'package:harkroom/screens/message_feed.dart';
import 'package:harkroom/screens/message_list_screen.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

const _thread = '11111111-1111-4111-8111-111111111111';
const _agentTalk = '이 카드의 답은 머지나 명령의 허락이 아니다.';

/// 서버 `stuck_card.rs` 의 `body_of`·`meta_of` 와 같은 꼴.
MessageRow _card({String to = 'me-1', Map<String, Object?> mark = const {}, Map<String, Object?> ask = const {}, bool frame = false}) {
  final options = [
    {'id': 'wait', 'label': '더 기다리기', 'hint': '1시간 뒤에도 막혀 있으면 다시 묻습니다'},
    {'id': 'detour', 'label': '돌아가는 방법 찾기', 'hint': '에이전트를 깨워 다른 방법을 찾게 합니다'},
    {'id': 'stop', 'label': '멈추기', 'hint': '이 일을 닫고, 도는 작업이 있으면 끊습니다'},
  ];
  return MessageRow.fromJson({
    'id': 'm1', 'seq': 1, 'channelId': 'c1', 'threadRootId': 'r1', 'authorId': 'agent-1', 'kind': 'user',
    'createdAt': '2026-12-05T09:00:00Z',
    'body': '⏳ 맡긴 일이 1시간 35분째 막혀 있습니다\n막힌 곳: PR 체크 실패\n「돌아가는 방법 찾기」로 깨어난 에이전트는 막힌 곳을 피해 끝낼 방법을 찾아 진행하고, 사람이 정할 것이 있으면 카드(message.ask)로 묻는다. $_agentTalk',
    'meta': {
      'kind': 'ask',
      'ask': {'options': options, 'to': {'kind': 'account', 'accountId': to}, 'prompt': '어떻게 할까요?', ...ask},
      'stuckCard': {'id': 'k1', 'stage': 'checks', 'since': '2026-12-05T07:25:00Z', 'minutes': 95, 'again': false,
        'pr': {'repo': 'acme/app', 'number': 3612}, 'threadId': _thread, ...mark},
    },
    if (frame) 'uiOrigin': 'server_choice',
    if (frame) 'cardUi': [
      {'version': '1.0', 'createSurface': {'surfaceId': 'card', 'catalogId': 'https://github.com/izagood/harkroom/blob/main/packages/shared/a2ui/catalog.schema.json'}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 'card', 'components': [
        {'id': 'root', 'component': 'Column', 'children': ['agent-prompt', 'choice', 'text']},
        {'id': 'agent-prompt', 'component': 'Text', 'text': '어떻게 할까요?', 'variant': 'body'},
        {'id': 'choice', 'component': 'ChoicePicker', 'options': [for (final (i, o) in options.indexed) {'label': o['label'], 'value': '$i'}]},
        {'id': 'text', 'component': 'TextField', 'label': 'Reply'},
      ]}},
    ],
  });
}

Map<String, Object?> _ended(String how) => {'ended': how};
const _closed = {'closedAt': '2026-12-05T09:30:00Z', 'closedReason': 'expired'};

void main() {
  Future<String> show(WidgetTester tester, MessageRow m, {String locale = 'ko'}) async {
    http.Response res(Object b) => http.Response.bytes(utf8.encode(jsonEncode(b)), 200, headers: {'content-type': 'application/json'});
    final app = AppState(
      sessions: SessionStore.inMemory(
          seed: jsonEncode({
        'active': 'me-1',
        'communities': [{'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'me'}],
      })),
      apiFactory: (base, token) => ApiClient(baseUrl: base, token: token, httpClient: MockClient((req) async => switch (req.url.path) {
            '/auth/me' => res({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false}),
            '/channels' => res({'channels': <Object?>[]}),
            '/accounts' => res({'accounts': <Object?>[]}),
            '/reads' => res({'reads': <Object?>[]}),
            _ => res({'entries': <Object?>[]}),
          })),
      connector: (Uri _) async => throw StateError('소켓을 열지 않는다'),
    );
    await tester.runAsync(app.boot);
    for (final (id, name, agent) in [('h1', '민준', false), ('agent-1', 'helper', true)]) {
      app.accounts[id] = AccountView(id: id, handle: name, displayName: name, isAgent: agent, isDisabled: false, avatarAttachmentId: null);
    }
    await tester.pumpWidget(MaterialApp(
      key: UniqueKey(),
      theme: harkroomTheme(Brightness.light),
      home: I18n(
        strings: stringsFor(locale),
        child: AppScope(
          state: app,
          child: Scaffold(body: SingleChildScrollView(child: Builder(builder: (c) => buildFeedItem(c, FeedMessage(m))))),
        ),
      ),
    ));
    await tester.pump();
    return tester.widgetList<RichText>(find.byType(RichText)).map((r) => r.text.toPlainText()).join('\n');
  }

  for (final frame in [false, true]) {
    group(frame ? '새 카드 틀' : '옛 AskCard', () {
      final wait = frame ? const Key('card-choice-choice-0') : const Key('ask-option-m1-wait');

      testWidgets('받는 사람 — 앱 문장과 선택지가 서고 에이전트에게 하는 말은 없다', (tester) async {
        final text = await show(tester, _card(frame: frame));
        expect(text, contains('⏳ 맡긴 일이 1시간 35분째 막혀 있습니다'));
        expect(text, contains('막힌 곳: PR 체크 실패 · acme/app#3612'));
        expect(text, isNot(contains(_agentTalk)));
        expect(text, isNot(contains('깨어난 에이전트')));
        expect(text, contains('내 차례'));
        expect(find.byKey(wait), findsOneWidget);
        expect(find.byType(TextField), findsOneWidget);
        // 새 틀의 답 칸 이름은 서버가 준 영어 「Reply」 가 아니라 앱 문구다.
        expect(text, isNot(contains('Reply')));
        if (frame) expect(text, contains('답 쓰기'));
        expect(find.byKey(const Key('ask-stuck-thread')), findsOneWidget);
        expect(tester.getSize(find.byKey(const Key('ask-stuck-thread'))).height, greaterThanOrEqualTo(44));
      });

      testWidgets('영어 앱 — 본문·물음·선택지·설명에 한국어가 없다', (tester) async {
        final text = await show(tester, _card(frame: frame), locale: 'en');
        expect(text, contains('⏳ The requested task has been blocked for 1 hour 35 minutes'));
        expect(text, contains('Blocked by: pull request checks failed · acme/app#3612'));
        for (final s in ['What should happen next?', 'Keep waiting', 'Find another way', 'Stop', 'Asks again if it is still blocked in 1 hour', 'Open the work thread']) {
          expect(text, contains(s));
        }
        expect(text, isNot(matches(RegExp('[가-힣]'))));
        if (frame) expect(text, contains('Write a reply'));
      });

      testWidgets('받는 사람이 아니면 누가 고르는지만 — 선택지·답 칸·닫기 줄이 없다', (tester) async {
        final text = await show(tester, _card(to: 'h1', frame: frame));
        expect(text, contains('민준이 고른다'));
        expect(text, isNot(contains('내 차례')));
        expect(text, isNot(contains('어떻게 할까요?')));
        expect(find.byKey(wait), findsNothing);
        expect(find.byType(TextField), findsNothing);
        expect(find.byKey(const Key('ask-decline-m1')), findsNothing);
        expect(find.byKey(const Key('ask-hold-m1')), findsNothing);
        expect(find.text('—'), findsNothing);
      });

      testWidgets('서버가 닫은 카드는 까닭을 말한다 — 「닫혔다」·「만료됨」이 아니다', (tester) async {
        for (final (how, ko, en) in [('resolved', '✓ 막힌 곳이 풀림', '✓ No longer blocked'), ('over', '일이 끝나 닫힘', 'Closed — the task ended')]) {
          for (final to in ['me-1', 'h1']) {
            final m = _card(to: to, frame: frame, mark: {..._ended(how), 'quota': true}, ask: _closed);
            final text = await show(tester, m);
            expect(text, contains(ko));
            expect(text, contains('맡긴 일이 1시간 35분째 막혀 물었습니다'));
            for (final no in ['고르면 답이 간다', '만료됨', '다시 청해야', '답 없이 닫혔다', '사용 한도', '어떻게 할까요?', '⏳']) {
              expect(text, isNot(contains(no)));
            }
            expect(find.byKey(wait), findsNothing);
            expect(await show(tester, m, locale: 'en'), contains(en));
          }
        }
      });

      testWidgets('답한 카드는 고른 이름을 앱 언어로', (tester) async {
        final m = _card(frame: frame, ask: const {'answeredWith': 'wait', 'answeredBy': 'me-1', 'answeredAt': '2026-12-05T09:30:00Z'});
        expect(await show(tester, m), contains('더 기다리기'));
        final en = await show(tester, m, locale: 'en');
        expect(en, contains('Keep waiting'));
        expect(en, isNot(matches(RegExp('[가-힣]'))));
        expect(find.byKey(wait), findsNothing);
      });
    });
  }

  group('stuckCardText', () {
    final ko = stringsFor('ko'), en = stringsFor('en');
    test('자세한 내용을 뺀 카드·사용 한도·다시 묻는 카드', () {
      final hidden = _card(mark: const {'pr': null, 'threadId': null, 'hidden': true, 'again': true, 'stage': 'agent', 'why': 'quota', 'quota': true});
      expect(stuckCardText(hidden, ko), '⏳ 맡긴 일이 아직 막혀 있습니다 (1시간 35분째)\n막힌 곳: 담당 에이전트가 사용 한도에 걸림\n${ko.stuckHidden}\n${ko.stuckQuota}');
      expect(stuckCardText(hidden, en), startsWith('⏳ The requested task is still blocked (1 hour 35 minutes)\nBlocked by: the agent hit its usage limit'));
      final at = DateTime(2026, 12, 5, 14, 5);
      final until = _card(mark: {'quota': true, 'quotaUntil': at.toUtc().toIso8601String()});
      expect(stuckCardText(until, ko, now: DateTime(2026, 12, 5, 9)), contains('풀리는 14:05쯤'));
    });
    test('풀림 줄', () {
      final m = MessageRow.fromJson(const {'id': 'm2', 'seq': 2, 'channelId': 'c1', 'authorId': 'agent-1', 'body': '✓ 막힌 곳이 풀렸습니다 — harkroom://message/m1', 'kind': 'user', 'meta': {'stuckResolved': {'cardId': 'm1'}}, 'createdAt': '2026-12-05T09:30:00Z'});
      expect(stuckCardText(m, ko), '✓ 막힌 곳이 풀렸습니다');
      expect(stuckCardText(m, en), '✓ No longer blocked');
    });
    test('막힌 길이', () {
      expect([31, 60, 95, 1440, 1500].map(ko.stuckSpan), ['31분', '1시간', '1시간 35분', '1일', '1일 1시간']);
      expect([1, 60, 95, 2880].map(en.stuckSpan), ['1 minute', '1 hour', '1 hour 35 minutes', '2 days']);
    });
    test('천을 넘는 분도 읽고, 모양이 틀리면 서버 본문으로 물러난다', () {
      expect(StuckCard.read(_card(mark: const {'minutes': 1500}).meta)!.minutes, 1500);
      expect(StuckCard.read(_card(mark: const {'stage': 'new'}).meta), isNull);
      expect(StuckCard.read(_card(mark: const {'minutes': 0}).meta), isNull);
      expect(StuckCard.read(_card(mark: const {'threadId': 'x'}).meta)!.threadId, isNull);
    });
  });
}
