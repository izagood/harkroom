import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/thread_results.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/agent_exchange.dart';
import 'package:harkroom/screens/thread_results_screen.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// s132 E — 스레드 결과물: 페이지 잇기, 버전 묶기, 거르기, 모양 어긋난 카드.

Map<String, Object?> _row(String id, int seq, String kind,
        {String body = '', String? artifactId, int version = 1, String title = '', Map<String, Object?>? meta}) =>
    {
      'id': id, 'seq': seq, 'channelId': 'c1', 'threadRootId': 'root', 'authorId': 'codex', 'body': body,
      'kind': 'user', 'createdAt': DateTime.utc(2026, 12, 1).toIso8601String(), 'meta': ?meta,
      if (artifactId != null)
        'attachments': [
          {'id': 'f-$id', 'filename': 'p.html', 'contentType': 'text/html', 'sizeBytes': 1,
            'artifact': {'artifactId': artifactId, 'version': version, 'latestVersion': version, 'title': title}},
        ],
      'result': {
        'kind': kind,
        'artifacts': [
          if (artifactId != null) {'artifactId': artifactId, 'version': version, 'latestVersion': 3, 'isLatest': version == 3},
        ],
      },
    };

http.Response _json(Object body) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), 200, headers: {'content-type': 'application/json'});

void main() {
  test('fetchAllThreadResults — hasMore 가 거짓이 될 때까지 nextBefore 로 잇고 오름차순으로 돌려준다', () async {
    final seen = <String?>[];
    final api = ApiClient(
      baseUrl: 'http://test.invalid',
      token: 't',
      httpClient: MockClient((req) async {
        expect(req.url.path, '/channels/c1/threads/root/results');
        final before = req.url.queryParameters['before'];
        seen.add(before);
        return switch (before) {
          null => _json({'messages': [_row('m5', 5, 'report'), _row('m6', 6, 'merge')], 'hasMore': true, 'nextBefore': 5}),
          '5' => _json({'messages': [_row('m3', 3, 'ask'), _row('m4', 4, 'report')], 'hasMore': true, 'nextBefore': 3}),
          _ => _json({'messages': [_row('m1', 1, 'report'), _row('bad', 2, 'nope')], 'hasMore': false, 'nextBefore': null}),
        };
      }),
    );
    final rows = await fetchAllThreadResults(api, 'c1', 'root', limit: 2);
    expect(seen, [null, '5', '3']);
    expect(rows.map((r) => r.message.id), ['m1', 'm3', 'm4', 'm5', 'm6']);
    expect(rows[1].kind, ThreadResultKind.ask);
  });

  List<ThreadResultRow> rows(List<Map<String, Object?>> json) =>
      json.map(ThreadResultRow.fromJson).whereType<ThreadResultRow>().toList();

  test('groupThreadResults — 같은 artifactId 는 최신 버전 한 항목 + 「v3 · 버전 3개」', () {
    final entries = groupThreadResults(rows([
      _row('a1', 1, 'artifact', artifactId: 'A', version: 1, title: '로그인 시안'),
      _row('r1', 2, 'report', body: '보고: 끝'),
      _row('a2', 3, 'artifact', artifactId: 'A', version: 2, title: '로그인 시안'),
      _row('b1', 4, 'artifact', artifactId: 'B', version: 1, title: '홈 시안'),
      _row('a3', 5, 'artifact', artifactId: 'A', version: 3, title: '로그인 시안'),
    ]));
    expect(entries.map((e) => e.message.id), ['r1', 'b1', 'a3']);
    expect(entries.last.versions, (version: 3, count: 3));
    expect(entries[1].versions, isNull);
    expect(stringsFor('ko').resultVersions(3, 3), 'v3 · 버전 3개');
  });

  test('filterThreadResults — 갈래 칩과 이름·본문 찾기', () {
    final entries = groupThreadResults(rows([
      _row('a1', 1, 'artifact', artifactId: 'A', title: 'Login Draft'),
      _row('r1', 2, 'report', body: '배포 보고'),
      _row('m1', 3, 'merge', body: 'PR #12 merged'),
      _row('q1', 4, 'ask', body: '어느 쪽?'),
    ]));
    ids(List<ResultEntry> l) => l.map((e) => e.message.id).toList();
    expect(ids(filterThreadResults(entries, '', ResultFilter.all)), ['a1', 'r1', 'm1', 'q1']);
    expect(ids(filterThreadResults(entries, '', ResultFilter.pr)), ['m1']);
    expect(ids(filterThreadResults(entries, '', ResultFilter.card)), ['q1']);
    expect(ids(filterThreadResults(entries, '', ResultFilter.artifact)), ['a1']);
    expect(ids(filterThreadResults(entries, 'login', ResultFilter.all)), ['a1']);
    expect(ids(filterThreadResults(entries, '보고', ResultFilter.all)), ['r1']);
    expect(ids(filterThreadResults(entries, '보고', ResultFilter.pr)), isEmpty);
  });

  test('answeredResults — 모양이 어긋난 카드는 죽지 않고 건너뛴다', () {
    MessageRow row(String id, String body, Map<String, Object?>? meta, {bool preview = false}) => MessageRow.fromJson({
          'id': id, 'seq': 1, 'channelId': 'c1', 'threadRootId': 'root', 'authorId': 'codex', 'body': body,
          'kind': 'user', 'createdAt': DateTime.utc(2026, 12, 1).toIso8601String(), 'meta': ?meta,
          if (preview)
            'attachments': [
              {'id': 'f-$id', 'filename': 'p.html', 'contentType': 'text/html', 'sizeBytes': 1,
                'artifact': {'artifactId': 'art-$id', 'version': 1}},
            ],
        });
    Map<String, Object?> ask(Object? options) => {
          'kind': 'ask',
          'ask': {'options': options, 'to': {'kind': 'human'}, 'answeredWith': 'go', 'answeredBy': 'me'},
        };
    final out = answeredResults([
      row('p1', '시안', null, preview: true),
      row('q1', 'harkroom://message/p1', ask('not-a-list')),
      row('q2', 'harkroom://message/p1', ask([{'id': 'go', 'label': 7}, {'id': 'no', 'label': 'x'}])),
      row('q3', 'harkroom://message/p1', ask(['go', 'no'])),
    ], (id) => id == 'me');
    expect(out, isEmpty);
  });

  test('resultEntryName — 멘션으로 시작하는 보고는 앞 멘션·링크·** 를 떼고 이름을 단다(designer 1)', () {
    final e = groupThreadResults(rows([
      _row('r1', 1, 'report', body: '<@00000000-0000-4000-8000-000000000001> **s9 끝** — 근거 harkroom://message/abc\n둘째 줄 https://example.com/x'),
    ])).single;
    // displayBody 를 거친 본문(`<@id>` → `@handle`)을 주면 그것으로 만든다.
    expect(resultEntryName(e, shown: '@bob **s9 끝** — 근거 harkroom://message/abc\n둘째 줄'), 's9 끝 — 근거 ↗');
    // 안 줘도(모르는 계정) 토큰을 떼어 낸다.
    expect(resultEntryName(e), 's9 끝 — 근거 ↗');
    expect(cleanResultText('@bob 보고 `x`\n둘째 https://a.b/c'), '@bob 보고 x\n둘째 ↗');
    // 찾기는 원문 기준 그대로.
    expect(filterThreadResults([e], 'example.com', ResultFilter.all), hasLength(1));
  });
}
