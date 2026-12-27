import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/message_ref_chip.dart';
import 'package:harkroom/screens/message_ref_sheet.dart';
import 'package:harkroom/screens/message_tile.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

http.Response _json(Object body, [int status = 200]) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status, headers: {'content-type': 'application/json'});

const _ok = '11111111-1111-4111-8111-111111111111';
const _locked = '22222222-2222-4222-8222-222222222222';
const _deleted = '33333333-3333-4333-8333-333333333333';
const _missing = '44444444-4444-4444-8444-444444444444';
const _att = '55555555-5555-4555-8555-555555555555';

var _previewStatus = 200;
var _attStatus = 200;

MockClient _client() => MockClient((req) async {
      final path = req.url.path;
      if (path == '/auth/me') return _json({'id': 'me-1', 'handle': 'bob', 'displayName': 'bob', 'isAdmin': false});
      if (path == '/accounts') {
        return _json({
          'accounts': [
            {'id': 'me-1', 'handle': 'bob', 'displayName': 'bob', 'kind': 'human'},
            {'id': 'alice', 'handle': 'alice', 'displayName': 'alice', 'kind': 'human'},
          ],
        });
      }
      if (path == '/messages/previews') {
        if (_previewStatus != 200) return _json({'error': {'code': 'x', 'message': 'x'}}, _previewStatus);
        final ids = ((jsonDecode(req.body) as Map)['ids'] as List).cast<String>();
        return _json({
          'previews': [
            for (final id in ids)
              switch (id) {
                _ok => {
                    'id': id,
                    'state': 'ok',
                    'channelId': 'c1',
                    'threadRootId': 'root-1',
                    'authorId': 'alice',
                    'createdAt': '2026-12-01T09:00:00Z',
                    'kind': 'user',
                    'excerpt': '**Deploy** notes for today',
                    'attachmentCount': 0,
                  },
                _locked => {'id': id, 'state': 'locked'},
                _deleted => {'id': id, 'state': 'deleted'},
                _ => {'id': id, 'state': 'missing'},
              },
          ],
        });
      }
      if (path == '/attachments/meta') {
        if (_attStatus != 200) return _json({'error': {'code': 'x', 'message': 'x'}}, _attStatus);
        return _json({
          'attachments': [
            {'id': _att, 'state': 'ok', 'filename': 'report.pdf', 'contentType': 'application/pdf', 'sizeBytes': 43008, 'messageId': null},
          ],
        });
      }
      if (path == '/channels') return _json({'channels': <Object?>[]});
      return _json({'error': {'code': 'not_found', 'message': path}}, 404);
    });

Future<AppState> _boot() async {
  final app = AppState(
    sessions: SessionStore.inMemory(
      seed: jsonEncode({
        'active': 'me-1',
        'communities': [
          {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': 'tok', 'handle': 'bob'},
        ],
      }),
    ),
    apiFactory: (b, t) => ApiClient(baseUrl: b, token: t, httpClient: _client()),
    connector: (_) async => throw StateError('no socket'),
  );
  await app.boot();
  return app;
}

Future<void> _pump(WidgetTester tester, AppState app, Widget child) async {
  await tester.pumpWidget(MaterialApp(
    theme: harkroomTheme(Brightness.light),
    builder: (context, c) => I18n(strings: stringsFor('ko'), child: AppScope(state: app, child: c!)),
    home: Scaffold(body: child),
  ));
}

Future<void> _settle(WidgetTester tester) async {
  await tester.pump();
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 30)));
  await tester.pump();
}

Widget _chip(String id, {String? root, DateTime? before, VoidCallback? onOpen}) =>
    MessageRefChip(messageId: id, text: 'harkroom://message/$id', onOpen: onOpen ?? () {}, currentRootId: root, before: before);

Widget _body(String body) => Builder(
      builder: (context) => messageMarkdownBody(
        context,
        body,
        MessageRow(
          id: 'self', seq: 1, channelId: 'c1', threadRootId: null, authorId: 'me-1', body: body, kind: MessageKind.user,
          meta: const {}, createdAt: DateTime.utc(2026, 12, 2), editedAt: null, reactions: const [],
          attachments: const [], replyCount: 0,
        ),
      ),
    );

void main() {
  setUp(() {
    _previewStatus = 200;
    _attStatus = 200;
  });

  testWidgets('ok·locked·deleted·missing 칩 — 잠긴 칩에는 작성자가 없다', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    await _pump(tester, app, Column(children: [_chip(_ok, root: 'root-1', before: DateTime.utc(2026, 12, 2)), _chip(_locked), _chip(_deleted), _chip(_missing)]));
    expect(find.byKey(const Key('msg-ref-loading-$_ok')), findsOneWidget);
    await _settle(tester);

    final ok = tester.widget<Text>(find.byKey(const Key('msg-ref-ok-$_ok'))).textSpan!.toPlainText();
    expect(ok, contains('alice'));
    expect(ok, contains('Deploy notes for today'));
    expect(ok, contains('↑ 위 글'));
    expect(
      find.byWidgetPredicate((w) => w is Semantics && w.properties.label == 'alice의 글: Deploy notes for today'),
      findsOneWidget,
    );

    expect(find.byKey(const Key('msg-ref-locked-$_locked')), findsOneWidget);
    expect(find.descendant(of: find.byKey(const Key('msg-ref-chip-$_locked')), matching: find.textContaining('alice')), findsNothing);
    expect(find.text('🔒 볼 수 없는 글'), findsOneWidget);
    // 줄 긋기는 글자에만 — 🗑 은 긋지 않는다(designer n5).
    final del = tester.widget<Text>(find.byKey(const Key('msg-ref-deleted-$_deleted'))).textSpan! as TextSpan;
    final parts = del.children!.cast<TextSpan>();
    expect(parts.first.text, '🗑 ');
    expect(parts.first.style?.decoration, isNot(TextDecoration.lineThrough));
    expect(parts.last.style?.decoration, TextDecoration.lineThrough);
    expect(find.byKey(const Key('msg-ref-missing-$_missing')), findsOneWidget);
  });

  testWidgets('미리보기 실패(500)면 「불러오지 못함」, 404 면 맨 링크', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    _previewStatus = 500;
    await _pump(tester, app, _chip(_ok));
    await _settle(tester);
    expect(find.text('💬 글 · 불러오지 못함'), findsOneWidget);

    app.messagePreviews.clear();
    _previewStatus = 404;
    await _settle(tester);
    expect(find.byKey(const Key('msg-ref-plain-$_ok')), findsOneWidget);
    expect(app.messagePreviews.unsupported, isTrue);
  });

  testWidgets('본문의 맨 글 링크는 칩, 첨부 id 는 묻는 중이면 막대 칩·ok 면 📎 칩·없으면 글자, https 는 그대로', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    await _pump(tester, app, _body('see harkroom://message/$_ok and $_att and $_missing and https://example.com'));
    // 묻는 중 — 맨 uuid 가 아니라 회색 막대 칩이 자리를 잡는다(designer n1).
    expect(find.byKey(const Key('att-ref-loading-$_att')), findsOneWidget);
    expect(find.textContaining(_att), findsNothing);
    await _settle(tester);
    await _settle(tester);
    expect(find.byKey(const Key('msg-ref-chip-$_ok')), findsOneWidget);
    expect(find.text('📎 report.pdf · 42KB'), findsOneWidget);
    // 첨부가 아닌 uuid(답이 missing)는 글자 그대로 돌아간다.
    expect(find.byKey(const Key('att-ref-chip-$_missing')), findsNothing);
    expect(find.byKey(const Key('att-ref-loading-$_missing')), findsNothing);
  });

  testWidgets('첨부 요약을 못 받으면 「📎 첨부 · 불러오지 못함」 칩 — 맨 uuid 를 그리지 않는다(designer n1)', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    _attStatus = 500;
    await _pump(tester, app, _body('file $_att'));
    await _settle(tester);
    await _settle(tester);
    expect(find.byKey(const Key('att-ref-failed-$_att')), findsOneWidget);
    expect(find.text('📎 첨부 · 불러오지 못함'), findsOneWidget);
    expect(find.textContaining(_att), findsNothing);
  });

  testWidgets('「↑ 위 글」은 스레드 화면에서 링크한 글이 앞일 때만(n4)', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    // 링크한 글(12-01 09:00)이 지금 글(11-30)보다 뒤 · 채널 화면(root 없음) — 둘 다 안 붙는다.
    await _pump(tester, app, Column(children: [_chip(_ok, root: 'root-1', before: DateTime.utc(2026, 11, 30)), _chip(_ok)]));
    await _settle(tester);
    for (final e in find.byKey(const Key('msg-ref-ok-$_ok')).evaluate()) {
      expect((e.widget as Text).textSpan!.toPlainText(), isNot(contains('↑ 위 글')));
    }
  });

  testWidgets('칩 크기는 계획 칩과 같은 13pt·반지름 7(n1)', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    await _pump(tester, app, _chip(_ok));
    await _settle(tester);
    final box = tester.widget<DecoratedBox>(find.byKey(const Key('msg-ref-chip-$_ok')));
    expect((box.decoration as BoxDecoration).borderRadius, BorderRadius.circular(7));
    final span = tester.widget<Text>(find.byKey(const Key('msg-ref-ok-$_ok'))).textSpan! as TextSpan;
    expect((span.children!.first as TextSpan).style?.fontSize, 13);
  });

  testWidgets('칩을 탭하면 시트(원문·스레드·복사), 길게 누르면 원문', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    var opened = 0;
    await _pump(tester, app, _chip(_ok, onOpen: () => opened++));
    await _settle(tester);
    await tester.longPress(find.byKey(const Key('msg-ref-chip-$_ok')));
    await tester.pump();
    expect(opened, 1);

    await tester.tap(find.byKey(const Key('msg-ref-chip-$_ok')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('msg-ref-sheet-ok-$_ok')), findsOneWidget);
    expect(find.byKey(const Key('msg-ref-sheet-thread')), findsOneWidget);
    expect(find.byKey(const Key('msg-ref-sheet-copy')), findsOneWidget);
    expect(find.text('사람 · 12/01 ${DateTime.utc(2026, 12, 1, 9).toLocal().hour.toString().padLeft(2, '0')}:00'), findsOneWidget);
    expect(find.text('Deploy notes for today'), findsOneWidget);
    await tester.tap(find.byKey(const Key('msg-ref-sheet-open')));
    await tester.pumpAndSettle();
    expect(opened, 2);
    expect(find.byKey(const Key('msg-ref-sheet-ok-$_ok')), findsNothing);
  });

  testWidgets('🔒·🗑·⛓ 칩을 탭하면 「링크 복사」만 있는 시트 — 작성자·채널 없음(n2)', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    var opened = 0;
    await _pump(tester, app, Column(children: [for (final id in [_locked, _deleted, _missing]) _chip(id, onOpen: () => opened++)]));
    await _settle(tester);
    for (final id in [_locked, _deleted, _missing]) {
      await tester.tap(find.byKey(Key('msg-ref-chip-$id')));
      await tester.pumpAndSettle();
      expect(find.byKey(Key('msg-ref-sheet-hidden-$id')), findsOneWidget);
      expect(find.byKey(const Key('msg-ref-sheet-open')), findsNothing);
      expect(find.byKey(const Key('msg-ref-sheet-thread')), findsNothing);
      expect(find.descendant(of: find.byKey(Key('msg-ref-sheet-hidden-$id')), matching: find.textContaining('alice')), findsNothing);
      await tester.tap(find.byKey(const Key('msg-ref-sheet-copy')));
      await tester.pumpAndSettle();
    }
    expect(opened, 0);
  });

  test('카드는 글 링크가 정확히 한 글일 때만 — 계획·첨부는 세지 않는다', () {
    expect(singleMessageLinkId('see harkroom://message/$_ok'), _ok);
    expect(singleMessageLinkId('[a](harkroom://message/$_ok) and harkroom://message/$_ok'), _ok);
    expect(singleMessageLinkId('harkroom://message/$_ok harkroom://message/$_locked'), isNull);
    expect(singleMessageLinkId('harkroom://message/$_ok harkroom://plan/r1/s1 $_att'), _ok);
    expect(singleMessageLinkId('nothing here $_att'), isNull);
  });

  testWidgets('카드는 ok 일 때만 — 🔒·🗑 이면 그리지 않는다', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    await _pump(tester, app, Column(children: [
      for (final id in [_ok, _locked, _deleted]) ...[
        MessageRefChip(messageId: id, text: id, onOpen: () {}),
        MessageRefCard(messageId: id, onOpen: () {}),
      ],
    ]));
    await _settle(tester);
    expect(find.byKey(const Key('msg-ref-card-$_ok')), findsOneWidget);
    expect(find.byKey(const Key('msg-ref-card-$_locked')), findsNothing);
    expect(find.byKey(const Key('msg-ref-card-$_deleted')), findsNothing);
    await tester.tap(find.byKey(const Key('msg-ref-card-$_ok')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('msg-ref-sheet-ok-$_ok')), findsOneWidget);
  });
}
