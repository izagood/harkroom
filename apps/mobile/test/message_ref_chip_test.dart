import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/markdown/markdown_view.dart';
import 'package:harkroom/screens/message_ref_chip.dart';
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

Widget _chip(String id, {String? root}) =>
    MessageRefChip(messageId: id, text: 'harkroom://message/$id', onTap: () {}, currentRootId: root);

void main() {
  setUp(() => _previewStatus = 200);

  testWidgets('ok·locked·deleted·missing 칩 — 잠긴 칩에는 작성자가 없다', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    await _pump(tester, app, Column(children: [_chip(_ok, root: 'root-1'), _chip(_locked), _chip(_deleted), _chip(_missing)]));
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
    final del = tester.widget<Text>(find.byKey(const Key('msg-ref-deleted-$_deleted')));
    expect(del.style?.decoration, TextDecoration.lineThrough);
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

  testWidgets('본문의 맨 글 링크는 칩, 첨부 id 는 ok 일 때 📎 칩, https 는 그대로', (tester) async {
    final app = (await tester.runAsync(_boot))!;
    addTearDown(app.dispose);
    await _pump(
      tester,
      app,
      ListenableBuilder(
        listenable: app.attachmentPreviews,
        builder: (context, _) => MarkdownBody(
          'see harkroom://message/$_ok and $_att and $_missing and https://example.com',
          openMessage: (_) async {},
          messageRefChip: (id, text, onTap) => MessageRefChip(messageId: id, text: text, onTap: onTap),
          attachmentRefChip: (id, text) {
            final p = app.attachmentPreviews[id];
            if (p != null && p.ok) return AttachmentRefChip(attachmentId: id, text: text);
            app.attachmentPreviews.request(id);
            return null;
          },
        ),
      ),
    );
    await _settle(tester);
    await _settle(tester);
    expect(find.byKey(const Key('msg-ref-chip-$_ok')), findsOneWidget);
    expect(find.text('📎 report.pdf · 42KB'), findsOneWidget);
    expect(find.byKey(const Key('att-ref-chip-$_missing')), findsNothing);
  });
}
