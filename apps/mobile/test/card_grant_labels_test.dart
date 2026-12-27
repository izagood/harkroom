import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/tokens.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 안 B(권한 카드 버튼 이름) 모바일 — 시안 v1 ①이름 ②주 버튼 하나 ③409 까닭 ⑤글로 닫힌 결과 ⑦360pt 배치.
/// 데스크톱 test/cardUi.test.tsx 의 같은 장면과 짝이다.

List<Object?> _tree(List<String> grants) => [
      {'version': '1.0', 'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId}},
      {
        'version': '1.0',
        'updateComponents': {
          'surfaceId': 's1',
          'components': [
            {'id': 'root', 'component': 'Column', 'children': [for (final g in grants) 'grant-$g']},
            for (final g in grants) {'id': 'grant-$g', 'component': 'GrantButton', 'grant': g},
          ],
        },
      },
    ];

Map<String, Object?> _meta(List<String> options, {Map<String, Object?> ask = const {}}) => {
      'kind': 'ask',
      'ask': {
        'options': [for (final o in options) {'id': o, 'label': o}],
        ...ask,
      },
      'permissionRequest': {
        'kind': 'merge',
        'requestId': 'r1',
        'agentId': 'ag1',
        'once': {'number': 7, 'headSha': 'abc123', 'reason': 'mandate_unavailable'},
      },
    };

MessageRow _msg(Map<String, Object?> meta, List<Object?> card) => MessageRow.fromJson({
      'id': 'm1',
      'seq': 1,
      'channelId': 'c1',
      'authorId': 'a1',
      'body': 'b',
      'kind': 'user',
      'meta': meta,
      'createdAt': '2026-11-01T00:00:00Z',
      'uiOrigin': 'server_grant',
      'cardUi': card,
    });

Widget _host(Widget child, {String lang = 'en', double width = 360}) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(
        strings: stringsFor(lang),
        child: Scaffold(body: Center(child: SizedBox(width: width, child: SingleChildScrollView(child: child)))),
      ),
    );

ApiClient _api({int status = 200, String? code}) => ApiClient(
      baseUrl: 'http://h',
      token: 't',
      httpClient: MockClient((req) async => code == null
          ? http.Response('{}', status)
          : http.Response(jsonEncode({'error': {'code': code, 'message': 'x'}}), status)),
    );

bool _filled(WidgetTester t, String grant) => t.widget(find.byKey(Key('card-grant-$grant'))) is FilledButton;
String _label(WidgetTester t, String grant) =>
    t.widget<Text>(find.descendant(of: find.byKey(Key('card-grant-$grant')), matching: find.byType(Text))).data!;

void main() {
  testWidgets('① 이름: [승인]은 실제로 답할 선택지 이름 — 위임장 줄이면 「For this mandate」', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    await tester.pumpWidget(_host(CardUiView(message: _msg(_meta(['approve_mandate', 'deny']), card), origin: 'server_grant', tree: card, api: _api())));
    expect(_label(tester, 'approve'), 'For this mandate');
  });

  testWidgets('① 이름: 새 위임장 선택지면 「이 스레드로 위임장 만들고 더하기」(ko)', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    await tester.pumpWidget(_host(lang: 'ko', CardUiView(message: _msg(_meta(['approve_new_mandate', 'deny']), card), origin: 'server_grant', tree: card, api: _api())));
    expect(_label(tester, 'approve'), '이 스레드로 위임장 만들고 더하기');
    expect(_label(tester, 'approve_once'), '이번 한 번 머지');
  });

  testWidgets('② 주 버튼 하나: standing 선택지가 있으면 [승인]만 채움, 거절은 맨 끝', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    await tester.pumpWidget(_host(CardUiView(message: _msg(_meta(['approve_mandate', 'deny']), card), origin: 'server_grant', tree: card, api: _api())));
    expect(_filled(tester, 'approve'), isTrue);
    expect(_filled(tester, 'approve_once'), isFalse);
    expect(_filled(tester, 'decline'), isFalse);
    // ⑦ 360pt: 주 버튼은 한 줄 전체, 보조 둘은 아래 반반 — 이번 한 번이 왼쪽, 거절이 오른쪽(맨 끝).
    final p = tester.getRect(find.byKey(const Key('card-grant-approve')));
    final o = tester.getRect(find.byKey(const Key('card-grant-approve_once')));
    final d = tester.getRect(find.byKey(const Key('card-grant-decline')));
    expect(o.top, greaterThan(p.bottom - 1));
    expect(o.top, d.top);
    expect(o.left, lessThan(d.left));
    expect(o.width, lessThan(p.width * 0.6));
    expect(p.width, greaterThan(o.width + d.width));
  });

  testWidgets('② 위임장 끝난 스레드(안 A 뒤 [승인] 없음): [이번 한 번 머지]가 주 버튼', (tester) async {
    final card = _tree(['decline', 'approve_once']);
    await tester.pumpWidget(_host(CardUiView(message: _msg(_meta(['deny']), card), origin: 'server_grant', tree: card, api: _api())));
    expect(_filled(tester, 'approve_once'), isTrue);
    expect(_filled(tester, 'decline'), isFalse);
    final o = tester.getRect(find.byKey(const Key('card-grant-approve_once')));
    final d = tester.getRect(find.byKey(const Key('card-grant-decline')));
    expect(d.top, greaterThan(o.bottom - 1));
  });

  testWidgets('③ 409 mandate_unavailable → 버튼 아래 까닭 한 줄(토스트 아님)', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    await tester.pumpWidget(_host(CardUiView(
        message: _msg(_meta(['approve_new_mandate', 'deny']), card), origin: 'server_grant', tree: card, api: _api(status: 409, code: 'mandate_unavailable'))));
    await tester.tap(find.byKey(const Key('card-grant-approve')));
    await tester.pumpAndSettle();
    final line = tester.widget<Text>(find.byKey(const Key('card-press-rejected')));
    expect(line.data, contains('mandate has ended'));
    expect(find.byType(SnackBar), findsNothing);
  });

  testWidgets('③ 이미 정해진 카드(already_decided)면 까닭 줄을 달지 않는다', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    await tester.pumpWidget(_host(CardUiView(
        message: _msg(_meta(['approve_mandate', 'deny']), card), origin: 'server_grant', tree: card, api: _api(status: 409, code: 'already_decided'))));
    await tester.tap(find.byKey(const Key('card-grant-approve')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('card-press-rejected')), findsNothing);
  });

  testWidgets('⑤ 글 「승인」으로 닫힌 카드: 무엇을 허락했는지 · 누가 · 글로', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    final meta = _meta(['approve_new_mandate', 'deny'], ask: {
      'answeredWith': 'approve_once',
      'answeredBy': 'owner-1',
      'answeredAt': '2026-01-01T04:26:00Z',
      'answeredVia': 'chat',
    });
    await tester.pumpWidget(_host(lang: 'ko', CardUiView(message: _msg(meta, card), origin: 'server_grant', tree: card, api: _api())));
    final s = tester.widget<Text>(find.byKey(const Key('card-status'))).data!;
    expect(s, startsWith('✓ 이번 한 번 허락함 · '));
    expect(s, contains(' · 글로 '));
    expect(s, isNot(contains('approve_once')));
  });

  testWidgets('n1: 409 mandate_unavailable 뒤 [이번 한 번 머지]가 채운 버튼, standing 은 outline — meta 가 다시 오면 풀린다', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    final api = _api(status: 409, code: 'mandate_unavailable');
    await tester.pumpWidget(_host(CardUiView(message: _msg(_meta(['approve_new_mandate', 'deny']), card), origin: 'server_grant', tree: card, api: api)));
    final before = tester.getRect(find.byKey(const Key('card-grant-approve')));
    await tester.tap(find.byKey(const Key('card-grant-approve')));
    await tester.pumpAndSettle();
    expect(_filled(tester, 'approve'), isFalse);
    expect(_filled(tester, 'approve_once'), isTrue);
    expect(_filled(tester, 'decline'), isFalse);
    // 자리는 그대로(까닭 줄이 붙어 카드 높이만 바뀐다) — 방금 누른 자리에 다른 버튼이 오지 않는다.
    final after = tester.getRect(find.byKey(const Key('card-grant-approve')));
    expect((after.left, after.width), (before.left, before.width));
    expect(after.bottom, lessThan(tester.getRect(find.byKey(const Key('card-grant-approve_once'))).top + 1));
    // 카드 meta 가 다시 오면 처음 상태로.
    await tester.pumpWidget(_host(CardUiView(message: _msg(_meta(['approve_new_mandate', 'deny']), card), origin: 'server_grant', tree: card, api: api)));
    expect(_filled(tester, 'approve'), isTrue);
    expect(_filled(tester, 'approve_once'), isFalse);
  });

  testWidgets('n1: 다른 거절 코드(mandate_line_failed)는 주 버튼을 바꾸지 않는다', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    await tester.pumpWidget(_host(CardUiView(
        message: _msg(_meta(['approve_mandate', 'deny']), card), origin: 'server_grant', tree: card, api: _api(status: 409, code: 'mandate_line_failed'))));
    await tester.tap(find.byKey(const Key('card-grant-approve')));
    await tester.pumpAndSettle();
    expect(_filled(tester, 'approve'), isTrue);
    expect(_filled(tester, 'approve_once'), isFalse);
  });

  testWidgets('n2: 닫힌 카드에서 고른 버튼에 ✓ — 글 승인(approve_once)', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    final meta = _meta(['approve_new_mandate', 'deny'], ask: {'answeredWith': 'approve_once', 'answeredBy': 'owner-1', 'answeredVia': 'chat'});
    await tester.pumpWidget(_host(CardUiView(message: _msg(meta, card), origin: 'server_grant', tree: card, api: _api())));
    expect(_label(tester, 'approve_once'), '✓ Merge this once');
    expect(_label(tester, 'approve'), isNot(startsWith('✓')));
    expect(_label(tester, 'decline'), isNot(startsWith('✓')));
  });

  testWidgets('n2: standing 답으로 닫힌 카드는 그 버튼에 ✓, 열린 카드에는 ✓ 없음', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    await tester.pumpWidget(_host(CardUiView(
        message: _msg(_meta(['approve_mandate', 'deny'], ask: {'answeredWith': 'approve_mandate'}), card), origin: 'server_grant', tree: card, api: _api())));
    expect(_label(tester, 'approve'), '✓ For this mandate');
    expect(_label(tester, 'approve_once'), isNot(startsWith('✓')));
    await tester.pumpWidget(_host(CardUiView(message: _msg(_meta(['approve_mandate', 'deny']), card), origin: 'server_grant', tree: card, api: _api())));
    expect(_label(tester, 'approve'), 'For this mandate');
  });

  testWidgets('n6: 닫힌 카드의 고른 버튼은 꺼져도 흐리지 않다 — 글자 fg·테두리 success, 안 고른 버튼은 그대로 꺼진 색', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    final meta = _meta(['approve_new_mandate', 'deny'], ask: {'answeredWith': 'approve_once', 'answeredBy': 'owner-1', 'answeredVia': 'chat'});
    await tester.pumpWidget(_host(CardUiView(message: _msg(meta, card), origin: 'server_grant', tree: card, api: _api())));
    const off = {WidgetState.disabled};
    final chosen = tester.widget<OutlinedButton>(find.byKey(const Key('card-grant-approve_once')));
    expect(chosen.onPressed, isNull);
    final k = harkroomTheme(Brightness.light).extension<HarkroomTokens>()!;
    expect(chosen.style!.foregroundColor!.resolve(off), k.fg);
    expect(chosen.style!.side!.resolve(off)!.color, k.success);
    final other = tester.widget<OutlinedButton>(find.byKey(const Key('card-grant-decline')));
    expect(other.style!.side!.resolve(off)!.color, k.border);
    expect(other.style!.foregroundColor?.resolve(off), isNot(k.fg));
  });

  testWidgets('B3: 서버 안내 칸 — 위임장 끝남 + 글 승인 = 이번 한 번, 열린 카드에만', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    Map<String, Object?> withNotes(Map<String, Object?> notes, {Map<String, Object?> ask = const {}}) {
      final m = _meta(['approve_new_mandate', 'deny'], ask: ask);
      return {...m, 'permissionRequest': {...(m['permissionRequest'] as Map<String, Object?>), ...notes}};
    }
    await tester.pumpWidget(_host(CardUiView(
        message: _msg(withNotes({'chatApproves': 'approve_once', 'standingNote': 'mandate_ended'}), card), origin: 'server_grant', tree: card, api: _api()),
        lang: 'ko'));
    expect(tester.widget<Text>(find.byKey(const Key('card-grant-hint-mandateEnded'))).data, startsWith('이 스레드의 위임장은 끝났다'));
    expect(tester.widget<Text>(find.byKey(const Key('card-grant-hint-chatOnce'))).data, '글로 「승인」 = [이번 한 번 머지]');
    await tester.pumpWidget(_host(CardUiView(
        message: _msg(withNotes({'standingNote': 'thread_closed', 'chatApproves': 'x'}), card), origin: 'server_grant', tree: card, api: _api())));
    expect(find.byKey(const Key('card-grant-hint-threadClosed')), findsOneWidget);
    expect(find.byKey(const Key('card-grant-hint-chatOnce')), findsNothing);
    // 닫힌 카드에는 없다
    await tester.pumpWidget(_host(CardUiView(
        message: _msg(withNotes({'chatApproves': 'approve_once'}, ask: {'answeredWith': 'approve_once'}), card), origin: 'server_grant', tree: card, api: _api())));
    expect(find.byKey(const Key('card-grant-hint-chatOnce')), findsNothing);
  });

  testWidgets('n4: 글 승인 줄 — 누구도 시각도 없으면 꼬리 「 · 」가 없다', (tester) async {
    final card = _tree(['approve', 'decline', 'approve_once']);
    final meta = _meta(['approve_new_mandate', 'deny'], ask: {'answeredWith': 'approve_once', 'answeredVia': 'chat'});
    await tester.pumpWidget(_host(lang: 'ko', CardUiView(message: _msg(meta, card), origin: 'server_grant', tree: card, api: _api())));
    expect(tester.widget<Text>(find.byKey(const Key('card-status'))).data, '✓ 이번 한 번 허락함');
  });

  testWidgets('① [다시 승인]도 보내는 standing 선택지 이름(만료 카드)', (tester) async {
    final card = _tree(['reapprove']);
    await tester.pumpWidget(_host(CardUiView(message: _msg(_meta(['approve_mandate', 'deny']), card), origin: 'server_grant', tree: card, api: _api())));
    expect(_label(tester, 'reapprove'), 'For this mandate');
    await tester.pumpWidget(_host(CardUiView(message: _msg(_meta(['approve', 'deny']), card), origin: 'server_grant', tree: card, api: _api())));
    expect(_label(tester, 'reapprove'), isNot('For this mandate'));
  });
}
