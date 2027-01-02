// 묶음 카드 화면(선택 카드 P1, #1288 designer s1·s2·n1) — 「추천대로」는 5초 뒤에 보내고 그 안에 취소할 수 있다.
// 서버가 언제나 빼는 줄(되돌릴 수 없음·링크)은 n 에서 빠지고, 다 빠지면 버튼이 숨는다.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_check.dart';
import 'package:harkroom/a2ui/card_ui_view.dart' show showsServerCardUi;
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/api_error.dart';
import 'package:harkroom/api/ask.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/permission_card.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/ask_bundle_card.dart';
import 'package:harkroom/screens/ask_card.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_scope.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:harkroom/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

final _t0 = DateTime.utc(2026, 10, 10, 12);
const _heldAt = '2026-12-05T09:07:00Z';
String _hm(String iso) {
  final l = DateTime.parse(iso).toLocal();
  return '${l.hour.toString().padLeft(2, '0')}:${l.minute.toString().padLeft(2, '0')}';
}
const _opts = [
  {'id': 'a', 'label': '줄인다', 'recommended': true},
  {'id': 'b', 'label': '그대로'},
];
MessageRow _row(String id, String channel, String author, Map<String, Object?> meta) => MessageRow.fromJson({
      'id': id, 'seq': 1, 'channelId': channel, 'threadRootId': null, 'authorId': author, 'body': '골라 줘',
      'kind': 'user', 'meta': meta, 'createdAt': _t0.toIso8601String(),
    });
MessageRow _root(String id, [Map<String, Object?> ask = const {}]) =>
    _row(id, 'cw', 'sec', {'kind': 'ask', 'ask': {'options': _opts, 'to': {'kind': 'human'}, ...ask}});

const _line = {'cap': 'tool', 'scope': 'Bash(kubectl logs:*)', 'limits': {'approve_new_mandate': {'untilMs': 604800000}}};
MessageRow _perm(String id, {String owner = 'me', Map<String, Object?> ask = const {}, Map<String, Object?> pr = const {}}) => MessageRow.fromJson({
      'id': id, 'seq': 1, 'channelId': 'cw', 'threadRootId': null, 'authorId': 'sec', 'kind': 'user', 'createdAt': _t0.toIso8601String(),
      'body': '권한 요청 · @sec\n명령 허용 `Bash(kubectl logs:*)`\n이유: 로그를 봐야 한다',
      'meta': {
        'kind': 'ask',
        'ask': {'options': [{'id': 'approve_new_mandate', 'label': 'x'}, {'id': 'deny', 'label': 'y'}], 'to': {'kind': 'human'}, ...ask},
        'permissionRequest': {'kind': 'tool', 'agentId': 'sec', 'channelId': 'cw', 'ownerAccountId': owner, 'status': 'pending', 'line': _line, 'bodyTargetLine': '명령 허용 `Bash(kubectl logs:*)`', ...pr},
      },
    });

const _canDecide = DecideCheck(viewerCanDecide: true, asOwner: true, decideScope: 'owner', ownerAccountId: 'me');

class _FakeApp extends AppState {
  _FakeApp(this.roots, this.results, {this.decide = false, this.check}) : super(sessions: SessionStore.inMemory());
  final Map<String, MessageRow> roots;
  final List<BundleAcceptResult> results;
  final bool decide;
  final DecideCheck? check;
  int acceptCalls = 0;
  final List<String> httpCalls = [];
  late final ApiClient _fakeApi = ApiClient(
    baseUrl: 'http://h',
    token: 't',
    httpClient: MockClient((req) async {
      httpCalls.add('${req.method} ${req.url.path}');
      return http.Response('{}', 200);
    }),
  );
  @override
  ApiClient? get api => _fakeApi;
  final List<String> answered = [];
  final List<String> closed = [];
  final List<String> checkedChannels = [];
  Object? answerError;
  @override
  Future<bool> bundleDecideSupported() async => decide;
  @override
  DecideCheck? decideCheckFor(String agentId, String channelId, {String? requestId}) {
    checkedChannels.add(channelId);
    return check;
  }
  @override
  Future<void> answerBundleItem(String channelId, String bundleId, String rootId, String optionId) async {
    if (answerError != null) throw answerError!;
    answered.add('$channelId/$bundleId/$rootId/$optionId');
  }

  final declined = <String>[];
  @override
  Future<void> closeBundleRoot(String rootChannelId, String rootId) async => declined.add('$rootChannelId/$rootId');

  /// 보류에 서버가 돌려줄 원본 행(없으면 보류된 행). [holdError] 가 있으면 던진다.
  MessageRow? holdResult;
  Object? holdError;
  @override
  Future<MessageRow> holdBundleRoot(String rootChannelId, String rootId) async {
    closed.add('$rootChannelId/$rootId');
    if (holdError != null) throw holdError!;
    return roots[rootId] = holdResult ?? _root(rootId, const {'closedAt': _heldAt, 'closedBy': 'me', 'closedReason': 'held'});
  }
  @override
  Future<MessageRow> fetchMessage(String messageId) async => roots[messageId]!;
  @override
  Future<List<BundleAcceptResult>> acceptRecommendedBundle(String channelId, String bundleId) async {
    acceptCalls += 1;
    return results;
  }
}

void main() {
  late _FakeApp app;

  Future<void> pump(WidgetTester tester, List<String> ids) async {
    final bundle = _row('m-bundle', 'ct', 'pm', {
      'kind': 'askBundle',
      'askBundle': {
        'items': [
          for (final id in ids)
            {'rootId': id, 'askerId': 'sec', 'channelId': 'cw', 'threadRootId': null, 'prompt': '$id 물음', 'options': _opts, 'link': app.roots[id]?.meta['permissionRequest'] != null},
        ],
      },
    });
    app.accounts['me'] = const AccountView(
        id: 'me', handle: 'alice', displayName: 'alice', isAgent: false, isDisabled: false, avatarAttachmentId: null);
    await tester.pumpWidget(MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(
        strings: stringsFor('ko'),
        child: AppScope(
          state: app,
          child: Scaffold(body: SingleChildScrollView(child: AskBundleCard(message: bundle, bundle: AskBundleMeta.read(bundle.meta)!))),
        ),
      ),
    ));
    await tester.pump();
    await tester.pump();
  }

  testWidgets('권한 줄: 같은 요청을 기다리는 스레드가 더 있으면 7일 허락과 거절이 몇 곳에 적용되는지 적는다', (tester) async {
    final reach = find.byKey(const Key('perm-reach-deny'));
    final wide = find.byKey(const Key('perm-reach-wide'));
    final button = find.byKey(const Key('ask-option-r1-approve_new_mandate'));
    for (final (also, check, shown) in [
      (['t2', 't3'], _canDecide, true),
      (<String>[], _canDecide, false),
      (['t2'], const DecideCheck(viewerCanDecide: false, asOwner: false, decideScope: 'owner', ownerAccountId: 'sec'), false),
    ]) {
      app = _FakeApp({'r1': _perm('r1', owner: check.ownerAccountId!, pr: {'alsoThreads': also})}, const [], decide: true, check: check);
      await pump(tester, ['r1']);
      await tester.pump();
      expect(reach, shown ? findsOneWidget : findsNothing);
      if (shown) {
        expect(tester.widget<Text>(reach).data, '거절: 스레드 3곳에 모두 적용된다');
        expect(tester.getBottomLeft(reach).dy <= tester.getTopLeft(button).dy, isTrue);
        // 버튼과 같은 이름으로, 거절 줄 위에 선다.
        final name = tester.widget<Text>(find.descendant(of: button, matching: find.byType(Text))).data;
        expect(tester.widget<Text>(wide).data, '$name: 스레드 3곳에 모두 적용된다');
        expect(tester.getBottomLeft(wide).dy <= tester.getTopLeft(reach).dy, isTrue);
      } else {
        expect(wide, findsNothing);
      }
      expect(find.byKey(const Key('perm-also-threads')), findsNothing);
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('권한 줄: 대상·이유·버튼을 펼쳐 그 자리에서 묶음 길로 정한다. 결정권은 요청 채널로 묻고 일괄에는 안 든다', (tester) async {
    app = _FakeApp({'r1': _perm('r1')}, const [], decide: true, check: _canDecide);
    await pump(tester, ['r1']);
    await tester.pump();
    expect(find.text('Bash(kubectl logs:*)', findRichText: true), findsWidgets);
    expect(find.text('이유: 로그를 봐야 한다'), findsOneWidget);
    expect(find.text('원 스레드로 위임장 만들고 더하기'), findsOneWidget);
    expect(find.byKey(const Key('ask-bundle-accept-m-bundle')), findsNothing);
    expect(app.checkedChannels.toSet(), {'cw'});
    await tester.tap(find.byKey(const Key('ask-option-r1-approve_new_mandate')));
    await tester.pump();
    expect(app.answered, ['ct/m-bundle/r1/approve_new_mandate']);
    expect(find.byKey(const Key('ask-bundle-original-r1')), findsOneWidget);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('Q4 결정 줄: 원본 글에 cardUi 가 있으면 B 틀로 그리고, 고르면 원본 글이 아니라 묶음 길로 보낸다', (tester) async {
    final tree = [
      {'version': '1.0', 'createSurface': {'surfaceId': 's1', 'catalogId': harkroomA2uiCatalogId}},
      {'version': '1.0', 'updateComponents': {'surfaceId': 's1', 'components': [
        {'id': 'root', 'component': 'Column', 'children': ['a', 'd']},
        {'id': 'a', 'component': 'GrantButton', 'grant': 'approve'},
        {'id': 'd', 'component': 'GrantButton', 'grant': 'decline'},
      ]}},
    ];
    final plain = _perm('r1');
    final root = MessageRow.fromJson({
      'id': 'r1', 'seq': 1, 'channelId': 'cw', 'threadRootId': null, 'authorId': 'sec', 'kind': 'user',
      'createdAt': _t0.toIso8601String(), 'body': plain.body, 'meta': plain.meta, 'uiOrigin': 'server_grant', 'cardUi': tree,
    });
    expect(checkUiForTier(tree, 'server_grant').ok, isTrue);
    app = _FakeApp({'r1': root}, const [], decide: true, check: _canDecide);
    await pump(tester, ['r1']);
    await tester.pump();
    expect(find.byKey(const Key('ask-bundle-cardui-r1')), findsOneWidget);
    expect(find.byKey(const Key('ask-option-r1-approve_new_mandate')), findsNothing);
    expect(find.byKey(const Key('ask-bundle-original-r1')), findsOneWidget);
    await tester.tap(find.byKey(const Key('card-grant-approve')));
    await tester.pumpAndSettle();
    expect(app.answered, ['ct/m-bundle/r1/approve_new_mandate']);
    expect(app.httpCalls, isEmpty);
  });

  test('서버가 그림을 실어 준 묶음: 허락 줄이 있으면 앱 카드로, 선택 줄만 있으면 서버 그림으로 그린다', () {
    MessageRow bundle({required bool link}) => MessageRow.fromJson({
          'id': 'm-bundle', 'seq': 1, 'channelId': 'ct', 'threadRootId': null, 'authorId': 'pm', 'kind': 'user', 'body': '모음',
          'createdAt': _t0.toIso8601String(),
          'meta': {'kind': 'askBundle', 'askBundle': {'items': [
            {'rootId': 'r1', 'askerId': 'sec', 'prompt': '물음', 'options': _opts},
            {'rootId': 'r2', 'askerId': 'sec', 'prompt': '권한을 줄까?', 'options': _opts, if (link) 'link': true},
          ]}},
          'uiOrigin': 'server_choice',
          'cardUi': [
            {'version': '1.0', 'createSurface': {'surfaceId': 'card', 'catalogId': harkroomA2uiCatalogId}},
            {'version': '1.0', 'updateComponents': {'surfaceId': 'card', 'components': [
              {'id': 'root', 'component': 'Column', 'children': ['item-0', 'item-1']},
              {'id': 'item-0', 'component': 'BundleRow', 'item': 0},
              {'id': 'item-1', 'component': 'BundleRow', 'item': 1},
            ]}},
          ],
        });
    expect(showsServerCardUi(bundle(link: false)), isTrue);
    expect(showsServerCardUi(bundle(link: true)), isFalse);
  });

  testWidgets('권한 줄: 결정권이 없으면 버튼 없이 기다리는 줄만 선다', (tester) async {
    app = _FakeApp({'r1': _perm('r1', owner: 'other')}, const [], decide: true,
        check: const DecideCheck(viewerCanDecide: false, asOwner: false, decideScope: 'owner', ownerAccountId: 'other'));
    await pump(tester, ['r1']);
    await tester.pump();
    expect(find.byKey(const Key('perm-readonly-r1')), findsOneWidget);
    expect(find.byKey(const Key('ask-option-r1-approve_new_mandate')), findsNothing);
    expect(find.byKey(const Key('ask-bundle-original-r1')), findsNothing);
  });

  testWidgets('권한 줄: 실패하면 그 줄 안에 이유가 선다', (tester) async {
    app = _FakeApp({'r1': _perm('r1')}, const [], decide: true, check: _canDecide)..answerError = ApiError(403, 'forbidden', 'no');
    await pump(tester, ['r1']);
    await tester.pump();
    await tester.tap(find.byKey(const Key('ask-option-r1-approve_new_mandate')));
    await tester.pump();
    await tester.pump();
    expect(find.byKey(const Key('ask-inline-error-r1')), findsOneWidget);
  });

  testWidgets('접힌 줄: 위임장 줄 없이 7일 허락으로 끝났으면 기한을 쓴다', (tester) async {
    app = _FakeApp({
      'r1': _perm('r1', ask: {'answeredWith': 'approve_new_mandate', 'answeredBy': 'me'}, pr: {'status': 'granted', 'grantExpiresAt': '2099-11-09T00:00:00.000Z'}),
    }, const [], decide: true);
    await pump(tester, ['r1']);
    await tester.pump();
    expect(find.textContaining('까지 허락함'), findsOneWidget);
    expect(find.textContaining('위임장을 만들고 더함'), findsNothing);
  });

  testWidgets('접힌 줄: 단추가 셋인 명령 카드는 단추와 같은 말로 끝난다', (tester) async {
    Map<String, Object?> pr(String? until) => {'status': 'granted', 'kind': 'command', 'approval': {'week': true, 'noWeek': null, 'runsFileCode': false, 'byPrincipal': true}, 'grantExpiresAt': ?until};
    app = _FakeApp({
      'r1': _perm('r1', ask: {'answeredWith': 'approve_turn', 'answeredBy': 'me'}, pr: pr(null)),
      'r2': _perm('r2', ask: {'answeredWith': 'approve_exact_7d', 'answeredBy': 'me'}, pr: pr('2099-11-09T00:00:00.000Z')),
    }, const [], decide: true);
    await pump(tester, ['r1', 'r2']);
    await tester.pump();
    expect(find.textContaining('이번 실행만 허락함'), findsOneWidget);
    expect(find.textContaining('까지 허락함'), findsOneWidget);
  });

  testWidgets('접힌 줄: 위치나 7일이 없는 까닭이 실린 도구 카드도 「이번 실행만」으로 끝나고, 보통 도구 카드는 「이번 턴만」이다', (tester) async {
    MessageRow row(String id, Map<String, Object?> pr) => _perm(id, ask: {'answeredWith': 'approve_turn', 'answeredBy': 'me'}, pr: {'status': 'granted', 'kind': 'tool', ...pr});
    app = _FakeApp({
      'r1': row('r1', {'place': {'repo': 'acme/shop', 'path': 'apps/web'}}),
      'r2': row('r2', {'noWeek': 'unread'}),
      'r3': row('r3', const {}),
    }, const [], decide: true);
    await pump(tester, ['r1', 'r2', 'r3']);
    await tester.pump();
    expect(find.textContaining('이번 실행만 허락함'), findsNWidgets(2));
    expect(find.textContaining('이번 턴만 허락함'), findsOneWidget);
  });

  testWidgets('권한 줄은 위에서 1개만 펼치고, 나머지는 버튼 없이 대상 한 줄로 서며 눌러야 펼쳐지고, 앞 줄이 끝나면 다음 줄이 펼쳐진다', (tester) async {
    final bigApp = {'r1': _perm('r1'), 'r2': _perm('r2'), 'r3': _perm('r3'), 'r4': _perm('r4')};
    app = _FakeApp(bigApp, const [], decide: true, check: _canDecide);
    await pump(tester, ['r1', 'r2', 'r3', 'r4']);
    await tester.pump();
    expect(find.byKey(const Key('ask-option-r1-approve_new_mandate')), findsOneWidget);
    expect(find.byKey(const Key('ask-option-r2-approve_new_mandate')), findsNothing);
    expect(find.byKey(const Key('ask-bundle-target-r2')), findsOneWidget);
    final expand = find.byKey(const Key('ask-bundle-expand-r2'));
    await tester.ensureVisible(expand);
    await tester.pump();
    await tester.tap(expand);
    await tester.pump();
    expect(find.byKey(const Key('ask-option-r2-approve_new_mandate')), findsOneWidget);
    // r1 이 끝나면 r3 이 아니라 남은 첫 줄(r2)이 펼쳐진 자리를 받는다 — 묶음 행이 바뀌면 카드가 원본을 다시 읽는다.
    bigApp['r1'] = _perm('r1', ask: {'answeredWith': 'deny', 'answeredBy': 'me'}, pr: {'status': 'denied'});
    await pump(tester, ['r1', 'r2', 'r3', 'r4']);
    await tester.pump();
    expect(find.byKey(const Key('ask-option-r1-approve_new_mandate')), findsNothing);
  });

  testWidgets('거울: 원본을 읽으면 중립 거울에 내용이 서고, 소유자 아닌 결정권자도 버튼을 보며, 결정권은 요청 채널로 묻는다', (tester) async {
    app = _FakeApp({'r1': _perm('r1', owner: 'other')}, const [], check: const DecideCheck(viewerCanDecide: true, asOwner: false, decideScope: 'community', ownerAccountId: 'other'));
    final mirror = _row('m1', 'ct', 'pm', {
      'kind': 'ask',
      'ask': {'options': [{'id': 'approve_new_mandate', 'label': 'x'}, {'id': 'deny', 'label': 'y'}], 'to': {'kind': 'human'}},
      'permissionMirror': {'rootId': 'r1', 'neutral': true},
    });
    await tester.pumpWidget(MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(strings: stringsFor('ko'), child: AppScope(state: app, child: Scaffold(body: SingleChildScrollView(child: AskCard(message: mirror, ask: AskMeta.read(mirror.meta)!))))),
    ));
    await tester.pump();
    await tester.pump();
    expect(find.byKey(const Key('perm-neutral-m1')), findsNothing);
    expect(find.text('이유: 로그를 봐야 한다'), findsOneWidget);
    expect(find.text('원 스레드로 위임장 만들고 더하기'), findsOneWidget);
    expect(app.checkedChannels.toSet(), {'cw'});
  });

  testWidgets('옛 서버면 권한 줄은 링크다', (tester) async {
    app = _FakeApp({'r1': _perm('r1')}, const []);
    await pump(tester, ['r1']);
    await tester.pump();
    expect(find.byKey(const Key('ask-bundle-link-r1')), findsOneWidget);
    expect(find.byKey(const Key('ask-option-r1-approve_new_mandate')), findsNothing);
  });

  testWidgets('끝난 권한 줄은 한 줄로 접히고 어느 스레드의 위임장인지와 대상을 남긴다', (tester) async {
    app = _FakeApp({'r1': _perm('r1', ask: {'answeredWith': 'approve_new_mandate', 'answeredBy': 'me'}, pr: {'status': 'granted', 'lineId': 'l1'})}, const [], decide: true);
    await pump(tester, ['r1']);
    await tester.pump();
    expect(find.textContaining('✓ 원 스레드에 위임장을 만들고 더함 · alice'), findsOneWidget);
    expect(find.textContaining('tool Bash(kubectl logs:*)'), findsOneWidget);
    expect(find.byKey(const Key('ask-option-r1-approve_new_mandate')), findsNothing);
  });

  testWidgets('보통 줄의 「보류」는 원본 채널의 그 카드를 보류한다 — 「⏸ 보류함 · 시각」 + 「그래도 고르기」, 「추천대로」에서 빠진다', (tester) async {
    app = _FakeApp({'r1': _root('r1'), 'r2': _root('r2')}, const []);
    await pump(tester, ['r1', 'r2']);
    await tester.pump();
    expect(find.text('답하지 않기'), findsNothing);
    expect(find.text('남은 2개 추천대로'), findsOneWidget);
    expect(find.descendant(of: find.byKey(const Key('ask-bundle-hold-r1')), matching: find.text('보류')), findsOneWidget);
    await tester.tap(find.byKey(const Key('ask-bundle-hold-r1')));
    await tester.pump();
    await tester.pump();
    expect(app.closed, ['cw/r1']);
    expect(tester.widget<Text>(find.byKey(const Key('ask-bundle-held-r1'))).data, '⏸ 보류함 · ${_hm(_heldAt)}');
    expect(find.byKey(const Key('ask-bundle-option-r1-a')), findsNothing);
    expect(find.byKey(const Key('ask-bundle-hold-r1')), findsNothing);
    // 보류한 줄은 「추천대로」의 n 에 들지 않는다.
    expect(find.text('남은 1개 추천대로'), findsOneWidget);

    // 「그래도 고르기」 — 그 줄의 선택지가 다시 서고 묶음 길로 답한다. 「보류」는 다시 서지 않는다.
    expect(tester.getSize(find.byKey(const Key('ask-bundle-pick-anyway-r1'))).height, greaterThanOrEqualTo(44));
    await tester.tap(find.byKey(const Key('ask-bundle-pick-anyway-r1')));
    await tester.pump();
    expect(find.byKey(const Key('ask-bundle-pick-anyway-r1')), findsNothing);
    expect(find.byKey(const Key('ask-bundle-hold-r1')), findsNothing);
    expect(find.text('남은 1개 추천대로'), findsOneWidget);
    await tester.tap(find.byKey(const Key('ask-bundle-option-r1-b')));
    await tester.pump();
    expect(app.answered, ['ct/m-bundle/r1/b']);
  });

  testWidgets('묶음 줄: 200 이어도 돌아온 원본이 보류가 아니면 「보류함」을 그리지 않는다', (tester) async {
    app = _FakeApp({'r1': _root('r1')}, const [])
      ..accounts['h2'] = const AccountView(id: 'h2', handle: 'tester', displayName: 'tester', isAgent: false, isDisabled: false, avatarAttachmentId: null)
      ..holdResult = _root('r1', const {'answeredWith': 'b', 'answeredBy': 'h2'});
    await pump(tester, ['r1']);
    await tester.pump();
    await tester.tap(find.byKey(const Key('ask-bundle-hold-r1')));
    await tester.pump();
    await tester.pump();
    expect(find.textContaining('보류함'), findsNothing);
    expect(find.byKey(const Key('ask-bundle-held-r1')), findsNothing);
    expect(find.byKey(const Key('ask-bundle-pick-anyway-r1')), findsNothing);
    expect(find.textContaining('그대로'), findsOneWidget);
  });

  testWidgets('묶음 줄: 서버가 보류를 거절하면(409) 회색 안내 한 줄, 닿지 못하면 빨간 줄', (tester) async {
    app = _FakeApp({'r1': _root('r1')}, const [])..holdError = ApiError(409, 'hold_not_allowed', 'x');
    await pump(tester, ['r1']);
    await tester.pump();
    await tester.tap(find.byKey(const Key('ask-bundle-hold-r1')));
    await tester.pump();
    await tester.pump();
    expect(tester.widget<Text>(find.byKey(const Key('ask-bundle-note-hold-r1'))).data, contains('이 카드는 보류할 수 없다'));
    expect(find.byKey(const Key('ask-bundle-error-r1')), findsNothing);
    expect(find.byKey(const Key('ask-bundle-hold-r1')), findsOneWidget);

    app.holdError = ApiError(409, 'already_answered', 'x');
    await tester.tap(find.byKey(const Key('ask-bundle-hold-r1')));
    await tester.pump();
    await tester.pump();
    expect(tester.widget<Text>(find.byKey(const Key('ask-bundle-note-hold-r1'))).data, contains('보류하지 못했다 — 그 사이 답이 왔거나 카드가 닫혔다'));

    app.holdError = NetworkError('offline');
    await tester.tap(find.byKey(const Key('ask-bundle-hold-r1')));
    await tester.pump();
    await tester.pump();
    expect(find.byKey(const Key('ask-bundle-note-hold-r1')), findsNothing);
    expect(find.byKey(const Key('ask-bundle-error-r1')), findsOneWidget);
    expect(find.textContaining('보류함'), findsNothing);
  });

  testWidgets('묶음 줄: 보류할 수 없는 원본(멈춤 카드·특정 계정 앞)에는 「보류」 대신 옛 「답하지 않기」가 남는다', (tester) async {
    app = _FakeApp({
      'r1': _row('r1', 'cw', 'sec', {'kind': 'ask', 'ask': {'options': _opts, 'to': {'kind': 'human'}}, 'loopStall': <String, Object?>{}}),
      'r2': _row('r2', 'cw', 'sec', {'kind': 'ask', 'ask': {'options': _opts, 'to': {'kind': 'account', 'accountId': 'me'}}}),
    }, const []);
    await pump(tester, ['r1', 'r2']);
    await tester.pump();
    expect(find.byKey(const Key('ask-bundle-option-r1-a')), findsOneWidget);
    expect(find.byKey(const Key('ask-bundle-hold-r1')), findsNothing);
    expect(find.byKey(const Key('ask-bundle-hold-r2')), findsNothing);
    expect(find.descendant(of: find.byKey(const Key('ask-bundle-decline-r1')), matching: find.text('답하지 않기')), findsOneWidget);
    await tester.tap(find.byKey(const Key('ask-bundle-decline-r2')));
    await tester.pump();
    expect(app.declined, ['cw/r2']);
    expect(app.closed, isEmpty);
  });

  testWidgets('「추천대로」는 5초 뒤에 한 번 보내고, 그 안에 취소하면 보내지 않는다(s2)', (tester) async {
    app = _FakeApp({'r1': _root('r1'), 'r2': _root('r2')}, const []);
    await pump(tester, ['r1', 'r2']);
    expect(find.text('남은 2개 추천대로'), findsOneWidget);

    await tester.tap(find.byKey(const Key('ask-bundle-accept-m-bundle')));
    await tester.pump();
    expect(find.text('2개를 추천대로 고른다 · 5'), findsOneWidget);
    await tester.pump(const Duration(seconds: 2));
    expect(find.text('2개를 추천대로 고른다 · 3'), findsOneWidget);
    await tester.tap(find.byKey(const Key('ask-bundle-cancel-m-bundle')));
    await tester.pump();
    await tester.pump(const Duration(seconds: 6));
    expect(app.acceptCalls, 0);
    expect(find.text('남은 2개 추천대로'), findsOneWidget);

    await tester.tap(find.byKey(const Key('ask-bundle-accept-m-bundle')));
    await tester.pump();
    await tester.pump(const Duration(seconds: 5));
    await tester.pump();
    expect(app.acceptCalls, 1);
  });

  testWidgets('언제나 빠지는 줄은 n 에서 빠진다(s1)', (tester) async {
    app = _FakeApp({'r1': _root('r1'), 'r2': _root('r2')}, const [
      BundleAcceptResult(rootId: 'r1', outcome: 'skipped_irreversible'),
      BundleAcceptResult(rootId: 'r2', outcome: 'skipped_no_recommendation'),
    ]);
    await pump(tester, ['r1', 'r2']);
    await tester.tap(find.byKey(const Key('ask-bundle-accept-m-bundle')));
    await tester.pump();
    await tester.pump(const Duration(seconds: 5));
    await tester.pump();
    expect(find.byKey(const Key('ask-bundle-skip-r1')), findsOneWidget);
    expect(find.text('남은 1개 추천대로'), findsOneWidget);
  });

  testWidgets('소유자 확인 카드의 줄은 원 스레드 링크뿐이고 빠진 까닭도 원 스레드를 가리킨다', (tester) async {
    app = _FakeApp({'r1': _root('r1'), 'r2': _perm('r2', pr: const {'kind': 'secret', 'line': null})},
        const [BundleAcceptResult(rootId: 'r1', outcome: 'answered'), BundleAcceptResult(rootId: 'r2', outcome: 'skipped_link')]);
    await pump(tester, ['r1', 'r2']);
    expect(find.byKey(const Key('ask-bundle-link-r2')), findsOneWidget);
    await tester.tap(find.byKey(const Key('ask-bundle-accept-m-bundle')));
    await tester.pump();
    await tester.pump(const Duration(seconds: 5));
    await tester.pump();
    expect(find.text('내용을 보고 정해야 해서 일괄에서 뺐다 — 원 스레드에서 정해 줘'), findsOneWidget);
  });

  testWidgets('다시 눌러도 같은 줄만 남으면 버튼이 숨는다(s1)', (tester) async {
    app = _FakeApp({'r1': _root('r1')}, const [BundleAcceptResult(rootId: 'r1', outcome: 'skipped_link')]);
    await pump(tester, ['r1']);
    await tester.tap(find.byKey(const Key('ask-bundle-accept-m-bundle')));
    await tester.pump();
    await tester.pump(const Duration(seconds: 5));
    await tester.pump();
    expect(find.byKey(const Key('ask-bundle-accept-m-bundle')), findsNothing);
  });

  testWidgets('고른 줄은 조사 없이 「라벨 · 이름」(n1)', (tester) async {
    app = _FakeApp({'r1': _root('r1', {'answeredWith': 'b', 'answeredBy': 'me'})}, const []);
    await pump(tester, ['r1']);
    expect(find.text('그대로 · alice'), findsOneWidget);
  });
}
