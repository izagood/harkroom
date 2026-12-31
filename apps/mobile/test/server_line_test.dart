// 서버가 에이전트 이름으로 세운 알림 한 줄(`meta.quietLine`·`meta.stuckResolved`) — 진행 줄이 아니라 본문 한 줄로 선다(데스크톱 serverLine.test.tsx).
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/i18n/system_text.dart';
import 'package:harkroom/screens/agent_exchange.dart';
import 'package:harkroom/screens/message_feed.dart';
import 'package:harkroom/screens/message_list_screen.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/time.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

MessageRow _row(String id, {String author = 'lead', String kind = 'progress', Map<String, Object?> meta = const {}}) => MessageRow.fromJson({
      'id': id, 'seq': 1, 'channelId': 'c1', 'threadRootId': 'r', 'authorId': author, 'kind': kind, 'lane': 'work',
      'body': '⏱ 서버 본문', 'meta': meta, 'createdAt': '2026-12-05T09:00:00Z',
    });
MessageRow _quiet([Map<String, Object?> over = const {}]) => _row('q1', meta: {
      'quietLine': {'minutes': 95, 'hidden': false, 'agentId': 'bot', 'why': 'turn', 'last': {'text': '시험 중', 'minutes': 35}, ...over},
    });

void main() {
  final ko = stringsFor('ko'), en = stringsFor('en');
  final accounts = {
    'bot': AccountView.fromJson(const {'id': 'bot', 'handle': 'builder', 'displayName': '', 'kind': 'agent'}),
  };
  final resolved = _row('r1', meta: const {'stuckResolved': {'cardId': 'k1'}});
  String? text(MessageRow m, Strings t) => quietLineText(m, accounts, t, (s) => s);

  test('진행 묶음에 들지 않고, 글쓴이의 도는 진행을 끝내지도 않는다', () {
    final feed = buildFeed([_row('p1'), _quiet(), resolved]);
    expect(feed.map((it) => it.runtimeType), [FeedProgressRun, FeedMessage, FeedMessage]);
    expect((feed.first as FeedProgressRun).ended, isFalse);
    final slots = groupProgress([_row('p1'), _quiet()]);
    expect(slots.map((s) => s.runtimeType), [FoldProgress, FoldMessage]);
    expect((slots.first as FoldProgress).endedAt, isNull);
  });

  test('작업 로그 띠로 접히지 않는다', () {
    final rows = [_row('w1', author: 'bot', kind: 'user'), _quiet(), _row('w2', author: 'bot', kind: 'user')];
    expect(groupAgentExchanges(groupProgress(rows), (_) => true).map((s) => s.runtimeType), [FoldExchange, FoldMessage, FoldExchange]);
  });

  test('본문만 앱 언어로 적는다', () {
    expect(text(_quiet(), ko), '⏱ builder · 1시간 35분째 작업 중 · 막힌 곳 없음 · 마지막 진행(35분 전): 시험 중');
    expect(text(_quiet(), en), '⏱ builder · working for 1 hour 35 minutes · nothing is blocked · last update (35 minutes ago): 시험 중');
    expect(text(_quiet({'why': 'ci'}), ko), endsWith('막힌 곳 없음 · PR의 CI가 도는 중'));
  });

  test('가린 줄은 실려 온 칸도 그리지 않고, 표지를 못 읽거나 모르는 담당이면 서버 본문이다', () {
    expect(text(_quiet({'hidden': true}), ko), '⏱ 1시간 35분째 작업 중 · 막힌 곳 없음 · 다른 채널에서 하는 일이라 내용은 싣지 않았습니다');
    expect(text(_quiet({'minutes': '95'}), ko), isNull);
    expect(text(_quiet({'agentId': 'gone'}), ko), isNull);
  });

  testWidgets('줄이 선 시각을 기호 바로 뒤에 보인다', (tester) async {
    final state = AppState(
      sessions: SessionStore.inMemory(),
      apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: MockClient((_) async => http.Response('{}', 404))),
      connector: (Uri _) async => throw StateError('소켓을 열지 않는다'),
    );
    addTearDown(state.dispose);
    final stamp = stampLabel(resolved.createdAt, DateTime.now());
    Future<String> shown(MessageRow m, String locale) async {
      await tester.pumpWidget(MaterialApp(
        theme: harkroomTheme(Brightness.light),
        home: I18n(
          strings: stringsFor(locale),
          child: AppScope(state: state, child: Scaffold(body: Builder(builder: (c) => buildFeedItem(c, FeedMessage(m))))),
        ),
      ));
      return tester.widget<Text>(find.descendant(of: find.byKey(Key('server-line-${m.id}')), matching: find.byType(Text))).data!;
    }

    expect(await shown(resolved, 'ko'), '✓ $stamp · 막힌 곳이 풀렸습니다');
    expect(await shown(resolved, 'en'), '✓ $stamp · No longer blocked');
    expect(await shown(_quiet({'hidden': true}), 'ko'), startsWith('⏱ $stamp · 1시간 35분째 작업 중 · 막힌 곳 없음'));
    // 표지를 못 읽어 서버 본문으로 물러난 줄도 같다.
    expect(await shown(_quiet({'agentId': 'gone'}), 'ko'), '⏱ $stamp · 서버 본문');
  });
}
