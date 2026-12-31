import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/api/ws.dart';
import 'package:harkroom/session/session_store.dart';
import 'package:harkroom/state/app_state.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// `charset` 을 **일부러 붙이지 않는다.** `http` 는 그때 latin-1 로 떨어지므로, 한국어
/// 본문이 깨지지 않는지가 여기서 함께 시험된다(`ApiClient._utf8Body`).
http.Response _json(Object body, int status) =>
    http.Response.bytes(utf8.encode(jsonEncode(body)), status,
        headers: {'content-type': 'application/json'});

/// 서버 대역. 경로별로 답을 정해 두고, 안 정한 경로는 404 로 떨군다 —
/// 시험이 모르는 왕복을 하면 조용히 통과하는 대신 눈에 보이게.
MockClient _server({
  int meStatus = 200,
  List<Map<String, Object?>> channels = const [],
  List<Map<String, Object?>> accounts = const [],
  List<Map<String, Object?>> messages = const [],
  List<Map<String, Object?>> reads = const [],
  List<Map<String, Object?>> inbox = const [],
}) {
  return MockClient((req) async {
    final path = req.url.path;
    if (path == '/auth/login') return _json({'token': 'tok'}, 200);
    if (path == '/auth/me') {
      if (meStatus != 200) {
        return _json({'error': {'code': 'expired', 'message': '폐기됨'}}, meStatus);
      }
      return _json({'id': 'me-1', 'handle': 'me', 'displayName': '나', 'isAdmin': false}, 200);
    }
    if (path == '/channels') return _json({'channels': channels}, 200);
    if (path == '/accounts') return _json({'accounts': accounts}, 200);
    if (path == '/reads') return _json({'reads': reads}, 200);
    if (path.startsWith('/inbox') && req.method == 'GET') {
      return _json({'entries': inbox}, 200);
    }
    if (path == '/inbox/read') return http.Response('', 204);
    if (path == '/uploads') {
      _uploaded.add(req.contentLength);
      return _json({
        'id': 'att-${_uploaded.length}',
        'filename': '사진.png',
        'contentType': 'image/png',
        'sizeBytes': 10,
      }, 200);
    }
    if (path.endsWith('/read') && req.method == 'PUT') return http.Response('', 204);
    if (path.endsWith('/messages') && req.method == 'GET') {
      return _json({'messages': messages, 'hasMore': false}, 200);
    }
    if (path.endsWith('/messages') && req.method == 'POST') {
      final body = jsonDecode(req.body) as Map<String, Object?>;
      _postedAttachmentIds.add(
        (body['attachmentIds'] as List?)?.cast<String>().toList() ?? const <String>[],
      );
      _postedAgentModels.add(body['agentModels']);
      return _json({
        'id': 'posted',
        'seq': 99,
        'channelId': 'c1',
        'authorId': 'me-1',
        'body': body['body'],
        'kind': 'user',
      }, 200);
    }
    if (path == '/ws-ticket') return _json({'ticket': 'tk'}, 200);
    return _json({'error': {'code': 'not_found', 'message': path}}, 404);
  });
}

/// 열리지 않는 소켓. P0 의 상태 기계 자체는 `ws_test.dart` 가 본다 —
/// 여기서는 소켓이 상태를 어지럽히지 않는 것만 보장하면 된다.
Future<WsConnection> _noSocket(Uri _) async => throw StateError('시험에서는 소켓을 열지 않는다');

AppState _app({SessionStore? store, MockClient? client}) => AppState(
      sessions: store ?? SessionStore.inMemory(),
      apiFactory: (base, token) =>
          ApiClient(baseUrl: base, token: token, httpClient: client ?? _server()),
      connector: _noSocket,
    );

String _seed({String token = 'tok'}) => jsonEncode({
      'active': 'me-1',
      'communities': [
        {'accountId': 'me-1', 'baseUrl': 'https://h.example.com', 'token': token, 'handle': 'me'},
      ],
    });

final _uploaded = <int>[];
final _postedAttachmentIds = <List<String>>[];
final _postedAgentModels = <Object?>[];

void main() {
  group('부팅', () {
    test('보관된 세션이 없으면 서버 주소부터 묻는다', () async {
      final app = _app();
      await app.boot();
      expect(app.phase, AppPhase.needsServer);
    });

    test('보관된 세션이 있으면 바로 들어간다', () async {
      final app = _app(
        store: SessionStore.inMemory(seed: _seed()),
        client: _server(channels: [
          {'id': 'c1', 'name': 'general', 'kind': 'standard'},
        ], accounts: [
          {'id': 'a1', 'handle': 'forge', 'displayName': 'forge', 'kind': 'agent'},
        ]),
      );
      await app.boot();

      expect(app.phase, AppPhase.ready);
      expect(app.channels.single.name, 'general');
      expect(app.accounts['a1']!.isAgent, isTrue);
    });

    test('토큰이 죽었으면 그 토큰만 비우고 로그인으로 돌린다 — 행은 남는다', () async {
      // 토큰을 안 비우면 다음 기동에 같은 실패를 반복한다. 행을 지우면 「다시 로그인」 자리가 없다.
      final store = SessionStore.inMemory(seed: _seed(token: '폐기된토큰'));
      final app = _app(store: store, client: _server(meStatus: 401));
      await app.boot();

      expect(app.phase, AppPhase.needsLogin);
      final kept = (await store.load())!.communities.single;
      expect(kept.accountId, 'me-1');
      expect(kept.isExpired, isTrue);
      expect(app.communities.single.isExpired, isTrue);
    });
  });

  group('로그인', () {
    test('키체인 저장이 실패해도 로그인을 막지 않고, 대신 말한다', () async {
      final app = _app(store: SessionStore.inMemory(failWrites: true));
      app.setServer('https://h.example.com');
      await app.login('me', 'pw');

      expect(app.phase, AppPhase.ready);
      // 두 가지를 다 말하는 문구의 키다 — 지금은 쓸 수 있고, 다시 켜면 다시 로그인해야 한다.
      expect(app.noticeKey, 'noticeSessionNotSaved');
    });

    test('다른 계정으로 다시 들어오면 앞 계정이 받은 미리보기를 비운다 — 같은 계정이면 둔다(security r1)', () async {
      // 토큰이 끊겨 로그인 화면으로 온 길은 세션 정리를 거치지 않는다. 그 길로 다른 계정이 들어오면
      // 앞 계정만 볼 수 있던 글 요약이 남아 칩으로 보이면 안 된다.
      var meId = 'me-1';
      var previewCalls = 0;
      final client = MockClient((req) async {
        final path = req.url.path;
        if (path == '/auth/login') return _json({'token': 'tok-$meId'}, 200);
        if (path == '/auth/me') {
          return _json({'id': meId, 'handle': meId, 'displayName': meId, 'isAdmin': false}, 200);
        }
        if (path == '/messages/root') {
          return _json({
            'id': 'root', 'seq': 1, 'channelId': 'c1', 'threadRootId': null, 'authorId': 'a1', 'kind': 'user',
            'body': '앞 계정만 보는 제목', 'meta': const <String, Object?>{}, 'createdAt': '2026-01-01T00:00:00Z',
          }, 200);
        }
        if (path == '/messages/previews') {
          previewCalls++;
          return _json({
            'previews': [
              {'id': 'm1', 'state': 'ok', 'authorId': 'a1', 'excerpt': '앞 계정만 보는 글'},
            ],
          }, 200);
        }
        if (path == '/channels') return _json({'channels': const []}, 200);
        if (path == '/accounts') return _json({'accounts': const []}, 200);
        if (path == '/reads') return _json({'reads': const []}, 200);
        if (path.startsWith('/inbox')) return _json({'entries': const []}, 200);
        return _json({'error': {'code': 'not_found', 'message': path}}, 404);
      });
      final app = _app(client: client);
      app.setServer('https://h.example.com');
      await app.login('me-1', 'pw');

      app.messagePreviews.request('m1');
      app.agentThreadRoots.request('root');
      await pumpEventQueue();
      expect(app.messagePreviews['m1']?.state, 'ok');
      expect(app.agentThreadRoots['root']?.body, '앞 계정만 보는 제목');
      expect(previewCalls, 1);

      // 같은 계정으로 다시 들어오면 그대로 둔다 — 쓸데없이 다시 묻지 않는다.
      await app.login('me-1', 'pw');
      expect(app.messagePreviews['m1']?.state, 'ok');
      expect(app.agentThreadRoots['root'], isNotNull);

      meId = 'me-2';
      await app.login('me-2', 'pw');
      expect(app.messagePreviews['m1'], isNull);
      expect(app.agentThreadRoots['root'], isNull);
    });

    test('전환(switchTo)으로 들어간 계정의 미리보기도 앞 계정으로 다시 로그인하면 비운다(security r2)', () async {
      // A 로그인 → B 로그인 → A 로 전환(표지는 B 로 남던 길) → A 가 미리보기를 받음 → 토큰이 끊겨 B 로 다시 로그인.
      // 표지가 B 그대로면 「같은 계정」으로 읽혀 A 가 받은 요약이 B 화면에 남는다.
      final client = MockClient((req) async {
        final path = req.url.path;
        if (path == '/auth/login') {
          final who = (jsonDecode(req.body) as Map)['loginId'];
          return _json({'token': 'tok-$who'}, 200);
        }
        final token = (req.headers['authorization'] ?? '').replaceFirst('Bearer tok-', '');
        if (path == '/auth/me') return _json({'id': token, 'handle': token, 'displayName': token, 'isAdmin': false}, 200);
        if (path == '/messages/previews') {
          return _json({
            'previews': [
              {'id': 'm1', 'state': 'ok', 'authorId': 'a1', 'excerpt': '$token 만 보는 글'},
            ],
          }, 200);
        }
        if (path == '/channels') return _json({'channels': const []}, 200);
        if (path == '/accounts') return _json({'accounts': const []}, 200);
        if (path == '/reads') return _json({'reads': const []}, 200);
        if (path.startsWith('/inbox')) return _json({'entries': const []}, 200);
        return _json({'error': {'code': 'not_found', 'message': path}}, 404);
      });
      final app = _app(client: client);
      app.setServer('https://h.example.com');
      await app.login('me-1', 'pw');
      await app.login('me-2', 'pw');
      final a = app.communities.firstWhere((c) => c.accountId == 'me-1');
      expect(await app.switchTo(a.key), isTrue);
      expect(app.me?.id, 'me-1');

      app.messagePreviews.request('m1');
      await pumpEventQueue();
      expect(app.messagePreviews['m1']?.str('excerpt'), 'me-1 만 보는 글');

      await app.login('me-2', 'pw');
      expect(app.messagePreviews['m1'], isNull);
    });
  });

  group('소켓 이벤트', () {
    late AppState app;

    setUp(() async {
      app = _app(
        store: SessionStore.inMemory(seed: _seed()),
        client: _server(channels: [
          {'id': 'c1', 'name': 'general', 'kind': 'standard'},
        ]),
      );
      await app.boot();
      await app.openChannel('c1');
    });

    Map<String, Object?> created(int seq, String body, {String id = 'm'}) => {
          'type': 'message.created',
          'message': {
            'id': '$id$seq',
            'seq': seq,
            'channelId': 'c1',
            'authorId': 'a1',
            'body': body,
            'kind': 'user',
          },
        };

    test('같은 seq 가 두 번 와도 한 줄만 남는다', () {
      // 두 번 오는 것은 **정상 경로**다: POST 응답으로 한 번, 소켓으로 또 한 번.
      app.applyEvent(created(1, '처음'));
      app.applyEvent(created(1, '처음'));
      expect(app.messages['c1']!.length, 1);
    });

    test('같은 seq 로 다시 오면 덮어쓴다 — 수정이 그 경로다', () {
      app.applyEvent(created(1, '처음'));
      app.applyEvent({
        'type': 'message.updated',
        'message': {
          'id': 'm1',
          'seq': 1,
          'channelId': 'c1',
          'authorId': 'a1',
          'body': '고친 것',
          'kind': 'user',
        },
      });
      expect(app.messages['c1']!.single.body, '고친 것');
    });

    test('순서가 섞여 와도 seq 로 정렬된다', () {
      app.applyEvent(created(3, '셋'));
      app.applyEvent(created(1, '하나'));
      app.applyEvent(created(2, '둘'));
      expect(app.messages['c1']!.map((m) => m.seq), [1, 2, 3]);
    });

    test('열지 않은 채널의 메시지는 쌓지 않는다', () {
      app.applyEvent({
        'type': 'message.created',
        'message': {'id': 'x', 'seq': 1, 'channelId': '안연채널', 'authorId': 'a1', 'body': 'x', 'kind': 'user'},
      });
      expect(app.messages.containsKey('안연채널'), isFalse);
    });

    test('삭제는 그 줄만 지운다', () {
      app.applyEvent(created(1, '하나'));
      app.applyEvent(created(2, '둘'));
      app.applyEvent({'type': 'message.deleted', 'channelId': 'c1', 'messageId': 'm1'});
      expect(app.messages['c1']!.map((m) => m.seq), [2]);
    });

    test('모르는 이벤트는 조용히 지나간다', () {
      // 서버가 이벤트를 하나 더하는 날 옛 앱이 죽지 않게.
      expect(() => app.applyEvent({'type': '아직없는이벤트', 'x': 1}), returnsNormally);
      expect(() => app.applyEvent(const {}), returnsNormally);
    });

    test('모르는 계정의 핸들 변경은 계정을 **지어내지 않는다**', () {
      app.applyEvent({'type': 'account.handle_changed', 'accountId': '없는계정', 'newHandle': 'x'});
      expect(app.accounts.containsKey('없는계정'), isFalse);
    });
  });

  group('리액션은 델타로 온다', () {
    late AppState app;

    setUp(() async {
      app = _app(
        store: SessionStore.inMemory(seed: _seed()),
        client: _server(channels: [
          {'id': 'c1', 'name': 'general', 'kind': 'standard'},
        ]),
      );
      await app.boot();
      await app.openChannel('c1');
      app.applyEvent({
        'type': 'message.created',
        'message': {
          'id': 'm1',
          'seq': 1,
          'channelId': 'c1',
          'authorId': 'a1',
          'body': '하나',
          'kind': 'user',
        },
      });
    });

    Map<String, Object?> delta(String type, String who, [String emoji = '👍']) => {
          'type': type,
          'channelId': 'c1',
          'messageId': 'm1',
          'emoji': emoji,
          'accountId': who,
        };

    test('누르면 칸이 생기고 누가 눌렀는지가 남는다', () {
      app.applyEvent(delta('reaction.added', 'a1'));
      final r = app.messages['c1']!.single.reactions.single;
      expect(r.emoji, '👍');
      expect(r.accountIds, ['a1']);
    });

    test('같은 사람이 두 번 눌러도 한 번이다', () {
      app.applyEvent(delta('reaction.added', 'a1'));
      app.applyEvent(delta('reaction.added', 'a1'));
      expect(app.messages['c1']!.single.reactions.single.accountIds, ['a1']);
    });

    test('마지막 사람이 떼면 칸이 사라진다', () {
      // 아무도 안 누른 이모지가 남아 있으면 그것은 누군가 눌렀다는 거짓 신호다.
      app.applyEvent(delta('reaction.added', 'a1'));
      app.applyEvent(delta('reaction.added', 'b1'));
      app.applyEvent(delta('reaction.removed', 'a1'));
      expect(app.messages['c1']!.single.reactions.single.accountIds, ['b1']);
      app.applyEvent(delta('reaction.removed', 'b1'));
      expect(app.messages['c1']!.single.reactions, isEmpty);
    });

    test('모르는 메시지의 델타는 버린다', () {
      expect(
        () => app.applyEvent({
          'type': 'reaction.added',
          'channelId': 'c1',
          'messageId': '없는메시지',
          'emoji': '👍',
          'accountId': 'a1',
        }),
        returnsNormally,
      );
      expect(app.messages['c1']!.single.reactions, isEmpty);
    });

    test('모양이 깨진 델타는 무시한다', () {
      expect(() => app.applyEvent({'type': 'reaction.added'}), returnsNormally);
    });

    test('thread.status 가 루트의 상태를 갈아 끼우고, 서버가 단 상태 칸을 알아본다(server 108)', () {
      // 서버는 상태를 진짜 리액션으로 단다 — 칸은 리액션 델타로, 상태는 thread.status 로 온다.
      app.applyEvent(delta('reaction.added', 'bot', '💬'));
      app.applyEvent({
        'type': 'thread.status',
        'channelId': 'c1',
        'rootId': 'm1',
        'statusReaction': {'status': 'running', 'emoji': '💬', 'accountId': 'bot', 'reason': null, 'updatedAt': 'x'},
      });
      final m = app.messages['c1']!.single;
      expect(m.status?.status, 'running');
      expect(m.status!.marks(m.reactions.single), isTrue);
      // 같은 이모지라도 주인이 없는 칸(사람만 단 것)은 상태 칸이 아니다.
      expect(m.status!.marks(const ReactionRow(emoji: '💬', accountIds: ['a1'])), isFalse);
      // 리액션 델타가 상태를 지우지 않는다.
      app.applyEvent(delta('reaction.added', 'a1', '👍'));
      expect(app.messages['c1']!.single.status?.status, 'running');

      app.applyEvent({'type': 'thread.status', 'channelId': 'c1', 'rootId': 'm1', 'statusReaction': null});
      expect(app.messages['c1']!.single.status, isNull);
    });

    test('끝남(done) ✅ 도 주인이 들어 있으면 상태 칸이다 — 사람만 단 ✅ 는 보통 칸(B1)', () {
      const done = ThreadStatusMark(status: 'done', emoji: '✅', accountId: 'bot', reason: null);
      expect(done.marks(const ReactionRow(emoji: '✅', accountIds: ['bot', 'a1'])), isTrue);
      expect(done.marks(const ReactionRow(emoji: '✅', accountIds: ['a1'])), isFalse);
      expect(ThreadStatusMark.fromJson('깨진 값'), isNull);
    });
  });

  group('읽음', () {
    test('채널을 열면 그 자리에서 안 읽은 수가 0 이 된다', () async {
      // 서버 왕복을 기다리면 채널을 열었는데 배지가 남고, 그건 "또 있나" 로 읽힌다.
      final app = _app(
        store: SessionStore.inMemory(seed: _seed()),
        client: _server(
          channels: [
            {'id': 'c1', 'name': 'general', 'kind': 'standard'},
          ],
          messages: [
            {'id': 'm1', 'seq': 7, 'channelId': 'c1', 'authorId': 'a1', 'body': 'x', 'kind': 'user'},
          ],
          reads: [
            {'channelId': 'c1', 'lastReadSeq': 3, 'unread': 4},
          ],
        ),
      );
      await app.boot();
      expect(app.reads['c1']!.unread, 4);

      await app.openChannel('c1');
      expect(app.reads['c1']!.unread, 0);
      expect(app.reads['c1']!.lastReadSeq, 7);
    });
  });

  group('받은 것', () {
    Map<String, Object?> entry(int id, {String reason = 'mention', String? readAt}) => {
          'id': id,
          'messageId': 'm$id',
          'reason': reason,
          'channelId': 'c1',
          'authorId': 'a1',
          'body': '@me 봐 줘',
          'createdAt': '2026-09-28T00:00:00.000Z',
          'readAt': readAt,
        };

    Future<AppState> booted(List<Map<String, Object?>> inbox) async {
      final app = _app(
        store: SessionStore.inMemory(seed: _seed()),
        client: _server(channels: const [], inbox: inbox),
      );
      await app.boot();
      // 부팅이 받은 것을 기다리지 않으므로(채널 목록이 먼저 선다) 한 틱 준다.
      await Future<void>.delayed(Duration.zero);
      return app;
    }

    test('안 본 것만 센다', () async {
      final app = await booted([
        entry(1),
        entry(2, readAt: '2026-09-28T00:00:01.000Z'),
        entry(3),
      ]);
      expect(app.inbox.length, 3);
      expect(app.inboxUnread, 2);
    });

    test('읽음은 화면에서 먼저 반영된다', () async {
      // 눌렀는데 배지가 그대로면 사람은 안 눌린 줄 알고 다시 누른다.
      final app = await booted([entry(1), entry(2)]);
      await app.markInboxRead([1]);
      expect(app.inboxUnread, 1);
      expect(app.inbox.firstWhere((e) => e.id == 1).isUnread, isFalse);
    });

    test('이미 읽은 것을 또 읽어도 그대로다', () async {
      final app = await booted([entry(1, readAt: '2026-09-28T00:00:01.000Z')]);
      await app.markInboxRead([1]);
      expect(app.inboxUnread, 0);
    });

    test('모르는 사유도 줄을 지우지 않는다', () async {
      // 서버가 사유를 하나 더하는 날 그 부름이 사라지면 안 된다.
      final app = await booted([entry(1, reason: '아직없는사유')]);
      expect(app.inbox.single.reason, InboxReason.unknown);
      expect(app.inboxUnread, 1);
    });

    test('새 부름 사유(call_*)는 옛 위임 사유와 같은 값으로 읽는다', () {
      expect(InboxReason.parse('call_received'), InboxReason.teamDelegated);
      expect(InboxReason.parse('call_done'), InboxReason.delegationDone);
      expect(InboxReason.parse('call_followup'), InboxReason.delegationDone);
      expect(InboxReason.parse('call_update'),
          InboxReason.parse('delegation_update'));
    });

    test('깨움에는 작성자가 없다 — 사람의 발화가 아니다', () async {
      final app = await booted([
        {
          'id': 9,
          'messageId': 'm9',
          'reason': 'wake',
          'channelId': 'c1',
          'authorId': null,
          'body': '다시 본다',
          'createdAt': '2026-09-28T00:00:00.000Z',
          'readAt': null,
        },
      ]);
      expect(app.inbox.single.authorId, isNull);
      expect(app.inbox.single.reason, InboxReason.wake);
    });
  });

  group('첨부는 고르자마자 올린다', () {
    setUp(() {
      _uploaded.clear();
      _postedAttachmentIds.clear();
    });

    Future<AppState> booted() async {
      final app = _app(
        store: SessionStore.inMemory(seed: _seed()),
        client: _server(channels: [
          {'id': 'c1', 'name': 'general', 'kind': 'standard'},
        ]),
      );
      await app.boot();
      await app.openChannel('c1');
      return app;
    }

    test('올린 id 가 메시지에 실린다', () async {
      // 보낼 때 몰아서 올리면 보내기가 몇 초 멈추고, 그때 실패하면 친 글까지 잃는다.
      final app = await booted();
      await app.attach('c1', PendingAttachment(filename: '사진.png'), Uint8List(10));
      expect(_uploaded, hasLength(1));

      await app.send('c1', '이거 봐');
      expect(_postedAttachmentIds.single, ['att-1']);
      // 보내고 나면 붙여 둔 것이 비워진다 — 다음 메시지에 또 딸려 가면 안 된다.
      expect(app.pending['c1'], isNull);
    });

    test('채널과 스레드의 첨부가 섞이지 않는다', () async {
      // 한 목록을 쓰면 채널에서 고른 사진이 스레드 답글에 딸려 간다.
      final app = await booted();
      await app.attach('c1', PendingAttachment(filename: '채널.png'), Uint8List(10));
      await app.attach('root-1', PendingAttachment(filename: '스레드.png'), Uint8List(10));

      await app.send('c1', '채널에', threadRootId: null);
      expect(_postedAttachmentIds.single, ['att-1']);
      expect(app.pending['root-1'], hasLength(1));
    });

    test('떼면 목록에서 빠진다', () async {
      final app = await booted();
      final item = PendingAttachment(filename: '사진.png');
      await app.attach('c1', item, Uint8List(10));
      app.detach('c1', item);
      expect(app.pending['c1'], isNull);
    });
  });

  group('스레드 응답의 루트', () {
    // 실서버의 `?thread=` 는 **루트를 맨 앞에** 함께 준다(server `listMessages`).
    // 채널 목록은 비워 둔다 — 받은 것 탭에서 오래된 스레드로 들어온 경우다.
    MockClient threadServer() {
      final base = _server(channels: [
        {'id': 'c1', 'name': 'general', 'kind': 'standard'},
      ]);
      return MockClient((req) async {
        if (req.url.path.endsWith('/messages') &&
            req.method == 'GET' &&
            req.url.queryParameters['thread'] == 'm1') {
          return _json({
            'messages': [
              {'id': 'r1', 'seq': 5, 'channelId': 'c1', 'threadRootId': 'm1', 'authorId': 'a1', 'body': '답', 'kind': 'user'},
              {'id': 'm1', 'seq': 1, 'channelId': 'c1', 'authorId': 'a1', 'body': '루트', 'kind': 'user', 'replyCount': 1},
            ],
            'hasMore': false,
          }, 200);
        }
        return base.send(req).then(http.Response.fromStream);
      });
    }

    late AppState app;
    setUp(() async {
      app = _app(store: SessionStore.inMemory(seed: _seed()), client: threadServer());
      await app.boot();
      await app.openChannel('c1');
      await app.openThread('c1', 'm1');
    });

    test('답글 목록에는 루트가 없다 — 있으면 화면이 루트를 두 번 그린다', () {
      expect(app.threads['m1']!.map((m) => m.id), ['r1']);
      expect(app.threadRoots['m1']!.body, '루트');
    });

    test('따로 둔 루트도 리액션·수정을 받는다', () {
      app.applyEvent({'type': 'reaction.added', 'channelId': 'c1', 'messageId': 'm1', 'emoji': '👀', 'accountId': 'a1'});
      expect(app.threadRoots['m1']!.reactions.single.emoji, '👀');
      app.applyEvent({
        'type': 'message.updated',
        'message': {'id': 'm1', 'seq': 1, 'channelId': 'c1', 'authorId': 'a1', 'body': '고친 루트', 'kind': 'user'},
      });
      expect(app.threadRoots['m1']!.body, '고친 루트');
    });

    test('다시 붙어 따라잡아도 루트가 답글로 섞이지 않는다', () async {
      await app.catchUp();
      expect(app.threads['m1']!.map((m) => m.id), ['r1']);
    });
  });

  group('보내기', () {
    test('POST 응답이 바로 목록에 선다', () async {
      final app = _app(
        store: SessionStore.inMemory(seed: _seed()),
        client: _server(channels: [
          {'id': 'c1', 'name': 'general', 'kind': 'standard'},
        ]),
      );
      await app.boot();
      await app.openChannel('c1');
      await app.send('c1', '@forge 이거 해 줘');

      expect(app.messages['c1']!.single.body, '@forge 이거 해 줘');
    });
  });

  test('모델 지정(서버 079): 두 축이 빈 값(스레드 지정 풀기)도 그대로 싣는다 — 걸러 내면 풀리지 않는다', () async {
    final store = SessionStore.inMemory(seed: _seed());
    final app = _app(
      store: store,
      client: _server(channels: [
        {'id': 'c1', 'name': 'general', 'kind': 'standard'},
      ]),
    );
    await app.boot();
    await app.openChannel('c1');
    await app.send('c1', '@forge 이어서', agentModels: {
      'a1': (model: null, effort: null),
      'a2': (model: 'opus', effort: 'xhigh'),
    });
    expect(_postedAgentModels.last, [
      {'agentId': 'a1', 'model': null, 'effort': null},
      {'agentId': 'a2', 'model': 'opus', 'effort': 'xhigh'},
    ]);
    // 고른 것이 없으면 키를 싣지 않는다(옛 서버 호환).
    await app.send('c1', '그냥');
    expect(_postedAgentModels.last, isNull);
  });
}
