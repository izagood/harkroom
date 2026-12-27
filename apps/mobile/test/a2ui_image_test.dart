// A2UI v8 — Image(표준 기본 카탈로그 Image, url 대신 첨부 id).
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';
import 'package:harkroom/ui/tokens.dart';

const _aid = '3f2a9c1e-5b7d-4e8f-a1b2-c3d4e5f60718';

Widget _host(Widget child) => MaterialApp(
  theme: harkroomTheme(Brightness.light),
  home: I18n(
    strings: stringsFor('ko'),
    child: Scaffold(
      body: SingleChildScrollView(
        child: Align(
          alignment: Alignment.topLeft,
          child: SizedBox(width: 276, child: child),
        ),
      ),
    ),
  ),
);

List<Object?> _ui(List<Map<String, Object?>> components) => [
  {
    'version': '1.0',
    'createSurface': {'surfaceId': 's', 'catalogId': harkroomA2uiCatalogId},
  },
  {
    'version': '1.0',
    'updateComponents': {'surfaceId': 's', 'components': components},
  },
];

void main() {
  final api = ApiClient(baseUrl: 'https://harkroom.example.com', token: 't');

  test('variant 상자 크기는 cases.json imageSizes 와 같다', () {
    final table = jsonDecode(File('../../packages/shared/a2ui/cases.json').readAsStringSync()) as Map;
    final sizes = Map.of(table['imageSizes'] as Map)..remove('_comment');
    expect(sizes.keys.toList(), a2uiImageVariant);
    for (final v in a2uiImageVariant) {
      final want = sizes[v] as Map;
      final got = a2uiImageSizeOf(v);
      expect(got.width, (want['width'] as num).toDouble(), reason: v);
      expect(got.height, (want['height'] as num).toDouble(), reason: v);
      expect(got.fluid, want['fluid'] == true, reason: v);
      expect(got.round, want['round'] == true, reason: v);
    }
    // 모르는 variant 는 표준 기본(mediumFeature).
    expect(a2uiImageSizeOf(null), a2uiImageSizes['mediumFeature']);
  });

  test('fit → BoxFit(표준 기본 fill)', () {
    expect(a2uiImageBoxFit(null), BoxFit.fill);
    expect(a2uiImageBoxFit('contain'), BoxFit.contain);
    expect(a2uiImageBoxFit('cover'), BoxFit.cover);
    expect(a2uiImageBoxFit('scaleDown'), BoxFit.scaleDown);
  });

  testWidgets('첨부 받기 길로만 그리고, 대체 글을 라벨로, 고정 높이 상자에', (tester) async {
    await tester.pumpWidget(
      _host(
        A2uiView(
          api: api,
          ui: _ui([
            {'id': 'root', 'component': 'Image', 'attachmentId': _aid, 'description': '빌드 시간 그래프', 'fit': 'cover'},
          ]),
        ),
      ),
    );
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('a2ui-rejected')), findsNothing);
    final image = tester.widget<Image>(find.byType(Image));
    final provider = image.image as NetworkImage;
    expect(provider.url, 'https://harkroom.example.com/attachments/$_aid');
    expect(provider.headers, api.authHeaders);
    expect(image.fit, BoxFit.cover);
    expect(tester.getSize(find.byKey(const Key('a2ui-image-root'))).height, 200);
    expect(find.bySemanticsLabel('빌드 시간 그래프'), findsOneWidget);
  });

  testWidgets('avatar 는 40×40', (tester) async {
    await tester.pumpWidget(
      _host(
        A2uiView(
          api: api,
          ui: _ui([
            {'id': 'root', 'component': 'Image', 'attachmentId': _aid, 'description': 'a', 'variant': 'avatar'},
          ]),
        ),
      ),
    );
    await tester.pump();
    expect(tester.takeException(), isNull);
    final img = tester.widget<Image>(find.byType(Image));
    expect(img.width, 40);
    expect(img.height, 40);
  });

  Future<Widget> failedOf(WidgetTester tester, String variant) async {
    await tester.pumpWidget(
      _host(
        A2uiView(
          api: api,
          ui: _ui([
            {'id': 'root', 'component': 'Image', 'attachmentId': _aid, 'description': '받기 실패 대체 글', 'variant': variant},
          ]),
        ),
      ),
    );
    await tester.pump();
    final image = tester.widget<Image>(find.byType(Image));
    return image.errorBuilder!(tester.element(find.byType(Image)), Exception('403'), null);
  }

  testWidgets('받기 실패: 높이 60 이상이면 같은 상자 가운데에 대체 글(3줄)', (tester) async {
    final failed = await failedOf(tester, 'mediumFeature');
    await tester.pumpWidget(_host(SizedBox(width: 300, height: 200, child: failed)));
    final text = tester.widget<Text>(find.text('받기 실패 대체 글'));
    expect(text.maxLines, 3);
    expect(text.style?.fontSize, HarkroomType.meta);
    expect(find.byIcon(Icons.broken_image_outlined), findsNothing);
  });

  testWidgets('받기 실패: icon·avatar 는 빈 sunken 상자', (tester) async {
    final failed = await failedOf(tester, 'avatar');
    await tester.pumpWidget(_host(SizedBox(width: 40, height: 40, child: failed)));
    expect(find.text('받기 실패 대체 글'), findsNothing);
    expect(find.byKey(const Key('a2ui-image-failed')), findsOneWidget);
  });

  testWidgets('largeFeature 는 560 폭이고 좁은 칸(300)에서는 칸 폭으로 줄어든다', (tester) async {
    await tester.pumpWidget(
      _host(
        SizedBox(
          width: 300,
          child: A2uiView(
            api: api,
            ui: _ui([
              {'id': 'root', 'component': 'Image', 'attachmentId': _aid, 'description': 'a', 'variant': 'largeFeature'},
            ]),
          ),
        ),
      ),
    );
    await tester.pump();
    expect(tester.takeException(), isNull);
    final size = tester.getSize(find.byType(Image));
    expect(size.height, 320);
    expect(size.width, lessThanOrEqualTo(300));
  });

  testWidgets('url 칸이 있는 Image 는 그리지 않고 거절 상자로', (tester) async {
    await tester.pumpWidget(
      _host(
        A2uiView(
          api: api,
          ui: _ui([
            {'id': 'root', 'component': 'Image', 'attachmentId': _aid, 'description': 'a', 'url': 'https://evil.example.net/x.png'},
          ]),
        ),
      ),
    );
    await tester.pump();
    expect(find.byKey(const Key('a2ui-rejected')), findsOneWidget);
    expect(find.byType(Image), findsNothing);
  });
}
