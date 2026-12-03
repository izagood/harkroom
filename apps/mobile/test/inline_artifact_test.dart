import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/attachments.dart';
import 'package:harkroom/screens/inline_artifact.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:webview_flutter/webview_flutter.dart';

/// 글 안 뷰어(`display: "inline"`) — 데스크톱 InlineArtifact(V2) 와 같은 규칙.

const _base = 'https://server.example.com';

AppState _state() {
  final client = MockClient((req) async {
    if (req.url.path.endsWith('/preview')) {
      return http.Response.bytes(utf8.encode(jsonEncode({'path': '/preview/tok', 'title': '폭 비교', 'version': 1})), 201);
    }
    return http.Response('not found', 404);
  });
  final s = AppState(
    sessions: SessionStore.inMemory(),
    apiFactory: (base, token) => ApiClient(baseUrl: base, token: token, httpClient: client),
    connector: (Uri _) async => throw StateError('시험에서는 소켓을 열지 않는다'),
  );
  s.setServer(_base);
  return s;
}

AttachmentRow _inline({int? width, int? height}) => AttachmentRow(
      id: 'i1',
      filename: 'w.html',
      contentType: 'text/html',
      byteSize: 686,
      artifact: ArtifactRef(
        artifactId: 'art-i',
        version: 1,
        latestVersion: 1,
        title: '폭 비교',
        display: 'inline',
        width: width,
        height: height,
      ),
    );

Widget _wrap(Widget child, {double colWidth = 343}) {
  final state = _state();
  return MaterialApp(
    theme: harkroomTheme(Brightness.light),
    // 밀어 올린 전체 화면도 I18n·AppScope 아래에 있도록 builder 로 감싼다.
    builder: (context, nav) => I18n(strings: stringsFor('ko'), child: AppScope(state: state, child: nav!)),
    home: Scaffold(
      body: SingleChildScrollView(child: Align(alignment: Alignment.topLeft, child: SizedBox(width: colWidth, child: child))),
    ),
  );
}

Widget _view(AttachmentRow a) =>
    InlineArtifactView(attachment: a, frameBuilder: (context, url) => Text('frame:$url', key: const Key('fake-frame')));

void main() {
  test('모델: display·width·height 를 읽는다', () {
    final a = AttachmentRow.fromJson({
      'id': 'i', 'filename': 'w.html', 'contentType': 'text/html', 'sizeBytes': 686,
      'artifact': {'artifactId': 'a', 'version': 1, 'title': 't', 'display': 'inline', 'width': 160, 'height': 200},
    });
    expect(a.artifact!.isInline, isTrue);
    expect(a.artifact!.width, 160);
    expect(a.artifact!.height, 200);
  });

  group('폭', () {
    test('칸보다 넓은 힌트는 칸 폭으로 줄인다 · 없으면 640(칸이 좁으면 칸 폭) · 하한 160', () {
      expect(inlineViewerWidth(1600, 343), 343);
      expect(inlineViewerWidth(null, 343), 343);
      expect(inlineViewerWidth(null, 900), 640);
      expect(inlineViewerWidth(40, 343), 160);
      expect(inlineViewerWidth(200, 343), 200);
    });
    testWidgets('글 칸 343 에 width 1600 → 칸 폭 343 으로 그린다', (tester) async {
      await tester.pumpWidget(_wrap(_view(_inline(width: 1600))));
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byKey(const Key('inline-artifact-i1'))).width, 343);
      expect(find.text('frame:$_base/preview/tok'), findsOneWidget);
    });
    testWidgets('width 160 은 그 폭 그대로', (tester) async {
      await tester.pumpWidget(_wrap(_view(_inline(width: 160))));
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byKey(const Key('inline-artifact-i1'))).width, 160);
    });
  });

  group('높이', () {
    test('120~720, 기본 360', () {
      expect(clampInlineHeight(null), 360);
      expect(clampInlineHeight(5000), 720);
      expect(clampInlineHeight(10), 120);
    });
    testWidgets('height 5000 → 칸 높이 720 에서 멈춘다', (tester) async {
      await tester.pumpWidget(_wrap(_view(_inline(height: 5000))));
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byKey(const Key('inline-artifact-box'))).height, 720);
    });
  });

  group('격리', () {
    test('스크립트는 꺼져 있다', () {
      expect(inlineJavaScriptMode, JavaScriptMode.disabled);
    });
    test('첫 로드만 받고, 그 뒤 이동·다른 호스트·하위 프레임은 모두 막는다(밖으로 넘기지도 않는다)', () {
      const initial = '$_base/preview/tok';
      bool d(String u, {bool main = true, bool loaded = false}) =>
          decideInlineNavigation(requested: u, initial: initial, isMainFrame: main, initialLoaded: loaded);
      expect(d(initial), isTrue);
      expect(d(initial, loaded: true), isFalse);
      expect(d('https://example.com/'), isFalse);
      expect(d('https://example.com/', main: false), isFalse);
      expect(d('javascript:alert(1)'), isFalse);
    });
  });

  testWidgets('머리줄을 누르면 크게 보기(기존 전체 화면 미리보기 길)로 연다', (tester) async {
    final opened = <String>[];
    await tester.pumpWidget(_wrap(InlineArtifactView(
      attachment: _inline(),
      frameBuilder: (context, url) => const SizedBox(),
      onExpand: (_, a) => opened.add(a.id),
    )));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('inline-artifact-expand')));
    expect(opened, ['i1']);
  });

  testWidgets('AttachmentStrip: inline 은 글 안 뷰어, 아니면 카드', (tester) async {
    final card = AttachmentRow(
      id: 'c1', filename: 'b.html', contentType: 'text/html', byteSize: 10,
      artifact: const ArtifactRef(artifactId: 'a', version: 1, latestVersion: 1, title: '카드'),
    );
    await tester.pumpWidget(_wrap(AttachmentStrip(attachments: [card])));
    expect(find.byKey(const Key('artifact-card-c1')), findsOneWidget);
    expect(find.byType(InlineArtifactView), findsNothing);
  });
}
