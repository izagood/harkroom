import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/a2ui_v9.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/a2ui/card_ui_view.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:video_player/video_player.dart';

/// 카탈로그 v9 모바일 렌더러(List·Tabs·Modal·Icon·Video·AudioPlayer) — 두 입구(라이브러리 [A2uiView]·B 틀
/// [CardUiView])가 같은 위젯으로 그리고, #2793 security 조건(첨부 길만·svgPath 재검사·로컬 상태·자동 재생 없음)을 지킨다.

const _vid = '00000000-0000-4000-8000-0000000000a1';
const _poster = '00000000-0000-4000-8000-0000000000a2';
const _aud = '00000000-0000-4000-8000-0000000000a3';

List<Object?> _ui(List<Map<String, Object?>> components) => [
      {'version': '1.0', 'createSurface': {'surfaceId': 's', 'catalogId': harkroomA2uiCatalogId}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 's', 'components': components}},
    ];

MessageRow _msg(List<Object?> ui) => MessageRow.fromJson({
      'id': 'm1',
      'seq': 1,
      'channelId': 'c1',
      'authorId': 'a1',
      'body': 'b',
      'kind': 'user',
      'meta': const <String, Object?>{},
      'createdAt': '2026-12-01T00:00:00Z',
      'ui': ui,
      'uiOrigin': 'agent',
    });

Widget _host(Widget child, {String locale = 'ko'}) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(strings: stringsFor(locale), child: Scaffold(body: SingleChildScrollView(child: child))),
    );

final _api = ApiClient(baseUrl: 'https://harkroom.example.com', token: 't');

void main() {
  tearDown(() {
    a2uiMediaControllerForTest = null;
    a2uiMediaFetchForTest = null;
  });

  testWidgets('List·Icon: 세로 목록과 표준 이름 아이콘을 그린다', (tester) async {
    final ui = _ui([
      {'id': 'root', 'component': 'List', 'children': ['a', 'i']},
      {'id': 'a', 'component': 'Text', 'text': 'first'},
      {'id': 'i', 'component': 'Icon', 'name': 'warning'},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: ui)));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('a2ui-rejected')), findsNothing);
    expect(find.byType(A2uiList), findsOneWidget);
    expect(find.text('first'), findsOneWidget);
    expect(find.byIcon(Icons.warning_amber_outlined), findsOneWidget);
  });

  test('svgPath 는 그리기 직전에 다시 본다 — 규칙 밖 글자·길이·해석 실패는 그리지 않는다', () {
    expect(a2uiSvgPath('M4 4 L20 20 Z'), isNotNull);
    expect(a2uiSvgPath('M0 0 url(x)'), isNull);
    expect(a2uiSvgPath('<path d="M0 0"/>'), isNull);
    expect(a2uiSvgPath('M${'1 ' * 2100}'), isNull);
    expect(a2uiSvgPath(''), isNull);
    expect(a2uiSvgPath(3), isNull);
  });

  testWidgets('Tabs: 첫 탭만 그리고, 누르면 이 화면 안에서 바뀐다', (tester) async {
    final ui = _ui([
      {
        'id': 'root',
        'component': 'Tabs',
        'tabs': [
          {'title': 'Summary', 'child': 'a'},
          {'title': 'Details', 'child': 'b'},
        ],
      },
      {'id': 'a', 'component': 'Text', 'text': 'sum body'},
      {'id': 'b', 'component': 'Text', 'text': 'detail body'},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: ui)));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.text('sum body'), findsOneWidget);
    expect(find.text('detail body'), findsNothing);
    await tester.tap(find.byKey(const Key('a2ui-tab-1')));
    await tester.pump();
    expect(find.text('sum body'), findsNothing);
    expect(find.text('detail body'), findsOneWidget);
  });

  testWidgets('Modal: trigger 를 누르면 겹창, 머리는 「에이전트가 보낸 창」, 닫기로 닫힌다', (tester) async {
    final ui = _ui([
      {'id': 'root', 'component': 'Modal', 'trigger': 't', 'content': 'c'},
      {'id': 't', 'component': 'Text', 'text': 'open me'},
      {'id': 'c', 'component': 'Text', 'text': 'inside'},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: ui)));
    await tester.pump();
    expect(find.text('inside'), findsNothing);
    await tester.tap(find.text('open me'));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.text('inside'), findsOneWidget);
    expect(find.text('에이전트가 보낸 창'), findsOneWidget);
    await tester.tap(find.byKey(const Key('a2ui-modal-close')));
    await tester.pump();
    expect(find.text('inside'), findsNothing);
    // 바깥을 눌러도 닫힌다.
    await tester.tap(find.text('open me'));
    await tester.pump();
    await tester.tapAt(const Offset(5, 5));
    await tester.pump();
    expect(find.text('inside'), findsNothing);
  });

  testWidgets('Video: 누르기 전에는 영상을 받지 않고(포스터만), 누른 뒤 첨부 길 + 로그인 헤더로 한 번 받는다', (tester) async {
    final calls = <String>[];
    final opened = <String>[];
    a2uiMediaFetchForTest = (api, id) async {
      calls.add(id);
      return File('/nonexistent/$id.mp4');
    };
    a2uiMediaControllerForTest = (file) {
      opened.add(file.path);
      // 시험 환경에는 재생기 플랫폼이 없다 — initialize 가 실패해 「받지 못했습니다」 줄로 간다.
      return VideoPlayerController.file(file);
    };
    final ui = _ui([
      {'id': 'root', 'component': 'Video', 'attachmentId': _vid, 'posterAttachmentId': _poster, 'description': 'demo'},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: ui, api: _api)));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(calls, isEmpty);
    final poster = tester.widget<Image>(find.byKey(const Key('a2ui-video-poster')));
    expect((poster.image as NetworkImage).url, 'https://harkroom.example.com/attachments/$_poster');
    await tester.tap(find.byKey(const Key('a2ui-video-play')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(calls, [_vid]);
    // 첨부 주소를 재생기에 직접 넘기지 않고, 받은 파일(확장자 붙음)을 연다 — iOS 재생기는 Range 없는 http 를 못 연다.
    expect(opened, ['/nonexistent/$_vid.mp4']);
    expect(find.byKey(const Key('a2ui-media-failed')), findsOneWidget);
    expect(find.text('첨부를 받지 못했습니다'), findsOneWidget);
  });

  testWidgets('AudioPlayer: 누른 뒤에만 받는다', (tester) async {
    var n = 0;
    a2uiMediaFetchForTest = (api, id) async {
      n++;
      expect(id, _aud);
      return File('/nonexistent/$id.m4a');
    };
    a2uiMediaControllerForTest = VideoPlayerController.file;
    final ui = _ui([
      {'id': 'root', 'component': 'AudioPlayer', 'attachmentId': _aud, 'description': 'memo'},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: ui, api: _api), locale: 'en'));
    await tester.pump();
    expect(n, 0);
    expect(find.text('memo'), findsOneWidget);
    await tester.tap(find.byKey(const Key('a2ui-audio-play')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(n, 1);
    expect(find.text("Couldn't load the attachment"), findsOneWidget);
    // n14 — 실패해도 어느 오디오였는지 이름이 남는다.
    expect(find.text('memo'), findsOneWidget);
  });

  testWidgets('B 틀: 버튼이 섞인 v9 그림도 같은 위젯으로 그린다(Tabs 안 Button)', (tester) async {
    final ui = _ui([
      {
        'id': 'root',
        'component': 'Tabs',
        'tabs': [
          {'title': 'A', 'child': 'col'},
          {'title': 'B', 'child': 'i'},
        ],
      },
      {'id': 'col', 'component': 'List', 'children': ['x', 'go']},
      {'id': 'x', 'component': 'Text', 'text': 'pick one'},
      {'id': 'go', 'component': 'Button', 'label': 'Go', 'value': 'go'},
      {'id': 'i', 'component': 'Icon', 'name': {'svgPath': 'M4 4 L20 20 Z'}},
    ]);
    expect(checkUi(ui).ok, isTrue);
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui))));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.byType(CardUiView), findsOneWidget);
    expect(find.byKey(const Key('a2ui-rejected')), findsNothing);
    expect(find.text('pick one'), findsOneWidget);
    expect(find.text('Go'), findsOneWidget);
    await tester.tap(find.byKey(const Key('a2ui-tab-1')));
    await tester.pump();
    expect(find.byKey(const Key('a2ui-icon-path')), findsOneWidget);
  });

  testWidgets('B 틀 Modal: trigger Button 은 열기만 — 누름을 안 보내고, 「보냄」 캡션 없고, 닫은 뒤 다시 열린다', (tester) async {
    final calls = <String>[];
    final api = ApiClient(
      baseUrl: 'http://h',
      token: 't',
      httpClient: MockClient((req) async {
        calls.add('${req.method} ${req.url.path}');
        return http.Response('{}', 200);
      }),
    );
    final ui = _ui([
      {'id': 'root', 'component': 'Modal', 'trigger': 't', 'content': 'c'},
      {'id': 't', 'component': 'Button', 'label': 'Open', 'value': 'open'},
      {'id': 'c', 'component': 'Column', 'children': ['x']},
      {'id': 'x', 'component': 'Text', 'text': 'inside'},
    ]);
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui), api: api)));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.byType(CardUiView), findsOneWidget);
    // 라벨만 빌린 열기 자리 — 진짜 버튼(누름 길)이 아니다. 대화형 겹침 없음.
    expect(find.byKey(const Key('card-modal-open-t')), findsOneWidget);
    expect(find.byKey(const Key('card-button-t')), findsNothing);
    expect(find.descendant(of: find.byKey(const Key('a2ui-modal-trigger')), matching: find.byType(ButtonStyleButton)), findsNothing);
    expect(find.byKey(const Key('a2ui-modal-open-label-mark')), findsOneWidget);
    // 글자 trigger 용 ⧉ 표지는 겹쳐 달지 않는다.
    expect(find.byKey(const Key('a2ui-modal-open-mark')), findsNothing);
    // trigger 밖에 서버로 갈 누름이 없다 — 「고르면 바로 …에게 보냄」 캡션을 달지 않는다.
    expect(find.byKey(const Key('card-caption')), findsNothing);
    for (var i = 0; i < 2; i++) {
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();
      expect(find.text('inside'), findsOneWidget);
      await tester.tap(find.byKey(const Key('a2ui-modal-close')));
      await tester.pumpAndSettle();
      expect(find.text('inside'), findsNothing);
      expect(find.text('Open'), findsOneWidget);
      expect(find.byKey(const Key('card-status')), findsNothing);
    }
    expect(calls, isEmpty);
  });

  testWidgets('B 틀 Modal: ChoicePicker trigger 도 열기만, 다른 버튼 누름으로 카드가 접혀도 trigger 는 남는다', (tester) async {
    final calls = <String>[];
    final api = ApiClient(
      baseUrl: 'http://h',
      token: 't',
      httpClient: MockClient((req) async {
        calls.add('${req.method} ${req.url.path}');
        return http.Response('{}', 200);
      }),
    );
    final ui = _ui([
      {'id': 'root', 'component': 'Column', 'children': ['m', 'm2', 'go']},
      {'id': 'm', 'component': 'Modal', 'trigger': 't', 'content': 'c'},
      {'id': 't', 'component': 'Button', 'label': 'Open', 'value': 'open'},
      {'id': 'c', 'component': 'Text', 'text': 'inside'},
      {'id': 'm2', 'component': 'Modal', 'trigger': 'p', 'content': 'c2'},
      {
        'id': 'p',
        'component': 'ChoicePicker',
        'label': 'Details',
        'options': [
          {'label': 'A', 'value': 'a'},
          {'label': 'B', 'value': 'b'},
        ],
      },
      {'id': 'c2', 'component': 'Text', 'text': 'more'},
      {'id': 'go', 'component': 'Button', 'label': 'Go', 'value': 'go'},
    ]);
    expect(checkUi(ui).ok, isTrue);
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui), api: api)));
    await tester.pump();
    expect(tester.takeException(), isNull);
    // ChoicePicker 는 제 라벨을 빌린 열기 자리 — 선택지 줄이 없다.
    expect(find.byKey(const Key('card-modal-open-p')), findsOneWidget);
    expect(find.text('Details'), findsOneWidget);
    expect(find.byKey(const Key('card-choice-list-p')), findsNothing);
    // trigger 밖에 진짜 버튼(Go)이 있으니 캡션은 그대로.
    expect(find.byKey(const Key('card-caption')), findsOneWidget);
    await tester.tap(find.text('Details'));
    await tester.pumpAndSettle();
    expect(find.text('more'), findsOneWidget);
    await tester.tap(find.byKey(const Key('a2ui-modal-close')));
    await tester.pumpAndSettle();
    expect(calls, isEmpty);
    // 진짜 버튼을 누르면 서버로 가고 카드가 접힌다 — 그래도 두 trigger 는 남아 다시 열린다.
    await tester.tap(find.text('Go'));
    await tester.pumpAndSettle();
    expect(calls, ['POST /messages/m1/ui-action']);
    expect(find.byKey(const Key('card-button-go')), findsNothing);
    expect(find.byKey(const Key('card-status')), findsOneWidget);
    expect(find.text('Open'), findsOneWidget);
    expect(find.text('Details'), findsOneWidget);
    await tester.tap(find.text('Open'));
    await tester.pumpAndSettle();
    expect(find.text('inside'), findsOneWidget);
    expect(calls, hasLength(1));
  });

  testWidgets('B 틀 Modal: trigger 안 Modal 의 content 버튼은 진짜 버튼 — 캡션이 남는다(security n1)', (tester) async {
    final ui = _ui([
      {'id': 'root', 'component': 'Modal', 'trigger': 'inner', 'content': 'c'},
      {'id': 'inner', 'component': 'Modal', 'trigger': 't', 'content': 'ic'},
      {'id': 't', 'component': 'Text', 'text': 'open me'},
      {'id': 'ic', 'component': 'Button', 'label': 'Send', 'value': 'send'},
      {'id': 'c', 'component': 'Text', 'text': 'outer'},
    ]);
    final byId = <String, Map>{
      for (final c in ((ui[1] as Map)['updateComponents'] as Map)['components'] as List) (c as Map)['id'] as String: c,
    };
    expect(modalTriggerIds(byId), {'inner', 't'});
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui), api: _api)));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('card-caption')), findsOneWidget);
  });

  testWidgets('B 틀 Modal: Column 안 Button trigger 는 ⧉ 하나만(designer n8), 라벨 없는 ChoicePicker 는 「열기」(n9)', (tester) async {
    final ui = _ui([
      {'id': 'root', 'component': 'Column', 'children': ['m', 'm2']},
      {'id': 'm', 'component': 'Modal', 'trigger': 'col', 'content': 'c'},
      {'id': 'col', 'component': 'Column', 'children': ['hd', 'b']},
      {'id': 'hd', 'component': 'Text', 'text': 'head'},
      {'id': 'b', 'component': 'Button', 'label': 'Open', 'value': 'open'},
      {'id': 'c', 'component': 'Text', 'text': 'inside'},
      {'id': 'm2', 'component': 'Modal', 'trigger': 'p', 'content': 'c2'},
      {
        'id': 'p',
        'component': 'ChoicePicker',
        'options': [
          {'label': 'A', 'value': 'a'},
          {'label': 'B', 'value': 'b'},
        ],
      },
      {'id': 'c2', 'component': 'Text', 'text': 'more'},
    ]);
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui), api: _api)));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('a2ui-modal-open-label-mark')), findsNWidgets(2));
    expect(find.byKey(const Key('a2ui-modal-open-mark')), findsNothing);
    expect(find.text('열기'), findsOneWidget);
    expect(find.text('A'), findsNothing);
  });

  testWidgets('Modal: 글자 trigger 에 ⧉ 열기 표지, 화면 읽기에 버튼·「창 열기」', (tester) async {
    final handle = tester.ensureSemantics();
    final ui = _ui([
      {'id': 'root', 'component': 'Modal', 'trigger': 't', 'content': 'c'},
      {'id': 't', 'component': 'Text', 'text': 'open me'},
      {'id': 'c', 'component': 'Text', 'text': 'inside'},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: ui)));
    await tester.pump();
    expect(find.byKey(const Key('a2ui-modal-open-mark')), findsOneWidget);
    expect(
      tester.getSemantics(find.byKey(const Key('a2ui-modal-trigger'))),
      matchesSemantics(isButton: true, hint: '창 열기', label: 'open me', hasTapAction: true),
    );
    handle.dispose();
  });

  testWidgets('n3·n4·n5: 받는 중 스피너, 표준 아이콘은 화면 읽기에서 빠짐, 탭은 역할·「탭 i/n」', (tester) async {
    final handle = tester.ensureSemantics();
    final init = Completer<void>();
    a2uiMediaFetchForTest = (api, id) async => File('/nonexistent/$id.mp4');
    a2uiMediaControllerForTest = (file) => _FakeController(file, init.future);
    final ui = _ui([
      {
        'id': 'root',
        'component': 'Tabs',
        'tabs': [
          {'title': 'One', 'child': 'col'},
          {'title': 'Two', 'child': 'x'},
        ],
      },
      {'id': 'col', 'component': 'List', 'children': ['ic', 'v']},
      {'id': 'ic', 'component': 'Icon', 'name': 'accountCircle'},
      {'id': 'v', 'component': 'Video', 'attachmentId': _vid},
      {'id': 'x', 'component': 'Text', 'text': 'two'},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: ui, message: _msg(ui), api: _api)));
    await tester.pump();
    expect(find.bySemanticsLabel(RegExp('accountCircle')), findsNothing);
    final tab = tester.getSemantics(find.byKey(const Key('a2ui-tab-1')));
    expect(tab.getSemanticsData().hint, '탭 2/2');
    expect(find.byKey(const Key('a2ui-media-loading')), findsNothing);
    await tester.tap(find.byKey(const Key('a2ui-video-play')));
    await tester.pump();
    expect(find.byKey(const Key('a2ui-media-loading')), findsOneWidget);
    init.complete();
    await tester.pump();
    handle.dispose();
  });

  testWidgets('막힘 2: 가로 List 안 Button·Modal(Text·Button)·Audio·Video 가 무한 폭에서 깨지지 않고, 버튼은 제 폭', (tester) async {
    final ui = _ui([
      {'id': 'root', 'component': 'List', 'direction': 'horizontal', 'children': ['yes', 'no', 'm', 'm2', 'au', 'vi']},
      {'id': 'yes', 'component': 'Button', 'label': '예', 'value': 'y'},
      {'id': 'no', 'component': 'Button', 'label': '아니오', 'value': 'n'},
      {'id': 'm', 'component': 'Modal', 'trigger': 't', 'content': 'c'},
      {'id': 't', 'component': 'Text', 'text': 'open me'},
      {'id': 'c', 'component': 'Button', 'label': 'Inside', 'value': 'i'},
      {'id': 'm2', 'component': 'Modal', 'trigger': 'b', 'content': 'c2'},
      {'id': 'b', 'component': 'Button', 'label': 'More', 'value': 'more'},
      {'id': 'c2', 'component': 'Text', 'text': 'more'},
      {'id': 'au', 'component': 'AudioPlayer', 'attachmentId': _aud, 'description': 'memo'},
      {'id': 'vi', 'component': 'Video', 'attachmentId': _vid, 'description': 'clip'},
    ]);
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui), api: _api)));
    await tester.pump();
    expect(tester.takeException(), isNull);
    final yes = tester.getSize(find.widgetWithText(OutlinedButton, '예'));
    final screen = tester.getSize(find.byType(Scaffold));
    expect(yes.width, lessThan(screen.width / 2)); // 꽉 찬 폭이 아니라 제 폭
    expect(yes.height, greaterThanOrEqualTo(44));
    expect(find.byKey(const Key('a2ui-modal-open-label-mark')), findsOneWidget);
    // n11 — 글자 trigger 누르는 자리 높이 44 이상.
    expect(tester.getSize(find.byKey(const Key('a2ui-modal-trigger')).first).height, greaterThanOrEqualTo(44));
    // 겹창 안은 다시 꽉 찬 폭(시트 폭) 버튼.
    await tester.tap(find.text('open me'));
    await tester.pump();
    expect(tester.takeException(), isNull);
    final inside = tester.getSize(find.widgetWithText(OutlinedButton, 'Inside'));
    expect(inside.width, greaterThan(screen.width / 2));
  });

  testWidgets('n12·n13: 탭 줄 높이 44, Video 설명은 아래 muted 한 줄', (tester) async {
    final ui = _ui([
      {'id': 'root', 'component': 'Column', 'children': ['tb', 'vi']},
      {'id': 'tb', 'component': 'Tabs', 'tabs': [{'title': 'One', 'child': 'x'}, {'title': 'Two', 'child': 'y'}]},
      {'id': 'x', 'component': 'Text', 'text': 'x'},
      {'id': 'y', 'component': 'Text', 'text': 'y'},
      {'id': 'vi', 'component': 'Video', 'attachmentId': _vid, 'description': 'clip'},
    ]);
    await tester.pumpWidget(_host(A2uiView(ui: ui, api: _api)));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(tester.getSize(find.byKey(const Key('a2ui-tab-0'))).height, greaterThanOrEqualTo(44));
    expect(find.byKey(const Key('a2ui-video-description')), findsOneWidget);
  });

  testWidgets('n1: 버튼이 섞인 그림의 거절 상자는 Button 이 아니라 모르는 그 이름을 댄다', (tester) async {
    final ui = _ui([
      {'id': 'root', 'component': 'Column', 'children': ['go', 'ch']},
      {'id': 'go', 'component': 'Button', 'label': 'Go', 'value': 'go'},
      {'id': 'ch', 'component': 'Chart'},
    ]);
    // 계약 밖이라 검증기가 먼저 거절해도, 계약 안인데 앱이 모르는 이름이어도 같은 상자다 — 둘 다 Chart 를 댄다.
    await tester.pumpWidget(_host(A2uiTierView.agent(message: _msg(ui))));
    await tester.pump();
    final text = tester.widget<Text>(find.byKey(const Key('a2ui-rejected-text'))).textSpan!.toPlainText();
    expect(text, contains('Chart'));
    expect(text, isNot(contains('Button')));
    expect(text, contains('Chart — 이 앱이 모르는 컴포넌트입니다'));
  });
}

/// 받기를 시험이 정한 때까지 붙잡는 재생기 — 받는 동안의 모양(스피너)을 본다. 끝나면 실패로 떨어진다(플랫폼 없음).
class _FakeController extends VideoPlayerController {
  _FakeController(super.file, this._gate) : super.file();
  final Future<void> _gate;

  @override
  Future<void> initialize() async {
    await _gate;
    throw StateError('no player in tests');
  }
}
