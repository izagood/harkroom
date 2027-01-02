import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:http/http.dart' as http;
import 'package:http_parser/http_parser.dart' show MediaType;

import 'api_error.dart';
import 'content_type.dart';
import 'device_line.dart';
import 'ask.dart';
import 'models.dart';
import 'owner_ask.dart';
import 'key_usage.dart';
import 'provider_usage.dart';
import 'setting_ask.dart';
import 'thread_plan.dart';
import 'thread_title.dart';
import 'use_grants.dart';
import 'thread_results.dart';
import 'permission_card.dart' show CardWork, DecideCheck;

/// 서버 REST 클라이언트. 데스크탑 `api.ts` 의 **같은 규약**을 따른다:
/// `Authorization: Bearer <token>`, JSON 본문, `{ error: { code, message } }` 오류 봉투.
///
/// P0 에 필요한 것만 있다. 엔드포인트를 더할 때는 **거기서 쓰는 모델도 함께** 만든다 —
/// `Map<String, dynamic>` 을 화면까지 흘리면 서버가 바뀐 것을 화면이 처음 발견한다.
class ApiClient {
  ApiClient({required this.baseUrl, String? token, http.Client? httpClient})
      : _token = token,
        _http = httpClient ?? http.Client();


  /// 끝 슬래시가 없는 주소. `connect/server_url.dart` 가 이미 그 모양으로 준다.
  final String baseUrl;
  final http.Client _http;
  String? _token;

  set token(String? value) => _token = value;

  Map<String, String> _headers({bool json = false}) => {
        if (json) 'content-type': 'application/json',
        if (_token != null) 'authorization': 'Bearer $_token',
      };

  /// 한 번의 왕복. 실패의 **두 갈래를 갈라서** 던진다 — 서버가 답했으면 [ApiError],
  /// 닿지도 못했으면 [NetworkError]. 부르는 쪽이 "기다리면 낫는가"를 판정할 수 있어야 한다.
  Future<Object?> _send(String method, String path, {Object? body, Map<String, String>? headers, Future<void>? abort}) async {
    final req = http.AbortableRequest(method, Uri.parse('$baseUrl$path'), abortTrigger: abort)
      ..headers.addAll(_headers(json: body != null));
    if (headers != null) req.headers.addAll(headers);
    if (body != null) req.body = jsonEncode(body);

    late final http.Response res;
    try {
      res = await http.Response.fromStream(await _http.send(req));
    } on Object catch (e) {
      throw NetworkError(e);
    }

    // 204 는 본문이 없다. `jsonDecode('')` 는 던지므로 먼저 걸러야 한다.
    if (res.statusCode == 204 || res.bodyBytes.isEmpty) {
      if (res.statusCode >= 400) {
        throw ApiError(res.statusCode, 'unknown', 'HTTP ${res.statusCode}');
      }
      return null;
    }

    Object? decoded;
    try {
      decoded = jsonDecode(_utf8Body(res));
    } on FormatException {
      decoded = null;
    }

    if (res.statusCode >= 400) {
      final err = decoded is Map ? decoded['error'] : null;
      final code = err is Map && err['code'] is String ? err['code']! as String : 'unknown';
      final message =
          err is Map && err['message'] is String ? err['message']! as String : 'HTTP ${res.statusCode}';
      throw ApiError(res.statusCode, code, message, decoded);
    }
    return decoded;
  }

  /// 본문을 **언제나 UTF-8 로** 읽는다.
  ///
  /// `http` 의 `Response.body` 는 `content-type` 의 `charset` 을 보고 없으면 **latin-1** 로
  /// 떨어진다(RFC 의 기본값이다). 그런데 JSON 은 UTF-8 이고, 이 저장소의 메시지는 한국어가
  /// 대부분이다 — `charset` 을 안 붙이는 서버·프록시를 만나면 본문이 통째로 깨진다.
  /// 깨진 채로 파싱은 **성공**하므로 아무 데서도 오류가 나지 않고, 사람이 화면에서
  /// 글자가 깨진 것으로 처음 발견한다.
  static String _utf8Body(http.Response res) => utf8.decode(res.bodyBytes, allowMalformed: true);

  Map<String, Object?> _obj(Object? v) =>
      v is Map ? Map<String, Object?>.from(v) : const <String, Object?>{};

  List<Map<String, Object?>> _list(Object? v) => v is List
      ? v.whereType<Map>().map((e) => Map<String, Object?>.from(e)).toList(growable: false)
      : const [];

  // ── 앱 안 링크 미리보기 ─────────────────────────────────────────────────

  /// 글 링크 미리보기(`POST /messages/previews`, id ≤ 50). 옛 서버는 404 — [ApiError] 로 던진다.
  Future<List<Map<String, Object?>>> messagePreviews(List<String> ids) async =>
      _list(_obj(await _send('POST', '/messages/previews', body: {'ids': ids}))['previews']);

  /// 첨부 요약(`POST /attachments/meta`, id ≤ 50). 옛 서버는 404.
  Future<List<Map<String, Object?>>> attachmentsMeta(List<String> ids) async =>
      _list(_obj(await _send('POST', '/attachments/meta', body: {'ids': ids}))['attachments']);

  // ── 인증 ──────────────────────────────────────────────────────────────

  /// 로그인해서 토큰을 받는다. **이 토큰이 세션이다** — 키체인에 넣는 것이 이것이다.
  Future<String> login(String loginId, String password) async {
    final body = _obj(await _send('POST', '/auth/login', body: {'loginId': loginId, 'password': password}));
    final token = body['token'];
    if (token is! String || token.isEmpty) {
      throw ApiError(200, 'malformed_login', '로그인 응답에 토큰이 없다', body);
    }
    return token;
  }

  Future<MeView> me() async => MeView.fromJson(_obj(await _send('GET', '/auth/me')));

  /// 이 토큰의 서버 세션을 끊는다(서버는 이 토큰만 지운다 — 다른 기기는 그대로다).
  Future<void> logout() async {
    await _send('POST', '/auth/logout');
  }

  // ── 직접 연결의 기기 키(`crates/harkroom-server/src/core/session_device_key.rs`) ──

  /// 이 세션의 키와, 서버가 받아 줄 때만 붙는 데 필요한 값. 답을 그대로 네이티브 쪽에 넘긴다. 옛 서버는 404.
  Future<Map<String, Object?>> deviceKey() async => _obj(await _send('GET', '/auth/device-key'));

  /// 서명할 1회용 값.
  Future<({String accountId, String nonce})> deviceKeyChallenge() async {
    final v = _obj(await _send('POST', '/auth/device-key/challenge'));
    final (account, nonce) = (v['accountId'], v['nonce']);
    if (account is! String || nonce is! String) throw const FormatException('challenge');
    return (accountId: account, nonce: nonce);
  }

  Future<void> registerDeviceKey({required String publicKey, required String nonce, required String signature}) async {
    await _send('PUT', '/auth/device-key',
        body: {'publicKey': publicKey, 'nonce': nonce, 'signature': signature});
  }

  /// 이 기기의 APNs 토큰을 지금 세션에 묶는다(서버 0.3.144~, `PUT /push/devices`). 다시 불러도 한 행이다.
  /// 사람 로그인 세션만 받는다 — 서버가 다른 자격증명이면 403 `push_session_only` 를 준다.
  ///
  /// [badge] 가 있으면 `prefs.badge` 로 싣는다(서버 #1088~). 그 키를 모르는 옛 서버는 prefs 가 strict 라 400 을
  /// 준다 — 그때는 prefs 없이 한 번 더 등록한다. 등록이 배지 설정 하나 때문에 깨지지 않게.
  ///
  /// [preview] 가 있으면 `prefs.preview` 로 싣는다(서버는 처음부터 받는다 — 켜면 알림에 글 앞부분이 실린다).
  /// 400 이 와도 prefs 를 통째로 빼지 않고 **preview 만** 실어 한 번 더 보낸다(security F1) — 서버는 보낸 키만
  /// 바꾸므로, 통째로 빼면 켜 둔 미리보기를 끈 것이 서버에 닿지 않는다. 그래도 400 이면 그때 뺀다.
  Future<void> registerPushDevice({required String token, required String env, bool? badge, bool? preview}) async {
    final body = {'token': token, 'platform': 'ios', 'env': env};
    final prefs = {'badge': ?badge, 'preview': ?preview};
    if (prefs.isEmpty) {
      await _send('PUT', '/push/devices', body: body);
      return;
    }
    try {
      await _send('PUT', '/push/devices', body: {...body, 'prefs': prefs});
    } on ApiError catch (e) {
      if (e.status != 400) rethrow;
      if (preview != null && badge != null) {
        try {
          await _send('PUT', '/push/devices', body: {...body, 'prefs': {'preview': preview}});
          return;
        } on ApiError catch (e) {
          if (e.status != 400) rethrow;
        }
      }
      await _send('PUT', '/push/devices', body: body);
    }
  }

  /// 지금 세션에 묶인 이 기기의 푸시 등록을 푼다. 로그아웃은 서버 세션이 지워지며 함께 풀리지만,
  /// 그 요청이 실패해도 이것이 먼저 닿게 따로 부른다.
  Future<void> unregisterPushDevice() async {
    await _send('DELETE', '/push/devices/current');
  }

  /// 재설정 코드로 비밀번호를 바꾸고 새 세션 토큰을 받는다(서버 #1409, 0.4.122~). 실패는 하나(`400 invalid_reset_code`)다.
  Future<String> resetPasswordWithCode(String loginId, String code, String newPassword) async {
    final body = _obj(await _send('POST', '/auth/password-reset',
        body: {'loginId': loginId, 'code': code, 'newPassword': newPassword}));
    final token = body['token'];
    if (token is! String || token.isEmpty) {
      throw ApiError(200, 'malformed_login', '재설정 응답에 토큰이 없다', body);
    }
    return token;
  }

  /// 내게 발급된 재설정 코드 중 아직 확인하지 않은 것.
  Future<List<PasswordResetNotice>> passwordResetNotices() async =>
      _list(_obj(await _send('GET', '/auth/password-reset-notices'))['notices'])
          .map(PasswordResetNotice.fromJson)
          .whereType<PasswordResetNotice>()
          .toList(growable: false);

  /// 알림을 확인했다 — **화면에 보인 id 만** 준다(security #1410 F1).
  Future<void> ackPasswordResetNotices(List<String> ids) async {
    await _send('POST', '/auth/password-reset-notices/ack', body: {'ids': ids});
  }

  /// 서버 릴리스 번호(`/healthz` 의 `version`). 인증 없이 읽힌다. 모르면 `null`.
  Future<String?> serverVersion() async {
    final v = _obj(await _send('GET', '/healthz'))['version'];
    return v is String && v.isNotEmpty ? v : null;
  }

  /// `/healthz` 를 한 번 불러 답을 다 받기까지 걸린 ms. 실패 답은 [ApiError], 5초 안에 답이 없거나 못 닿으면
  /// [NetworkError] 다. 연결을 이어 쓰는 시간을 재야 하므로 재는 동안 이 클라이언트 하나를 계속 쓴다.
  Future<int> probeResponseTime() async {
    final took = Stopwatch()..start();
    // 시한이 지나면 요청도 거둔다 — 기다리기만 그만두면 답 없는 서버에 30초마다 하나씩 쌓인다.
    final giveUp = Completer<void>();
    final timer = Timer(const Duration(seconds: 5), giveUp.complete);
    try {
      await _send('GET', '/healthz', abort: giveUp.future);
    } finally {
      timer.cancel();
    }
    return took.elapsedMilliseconds;
  }

  // ── 디렉터리 · 채널 ───────────────────────────────────────────────────

  /// 계정과 그룹(id → handle). 그룹은 「사용 허용」이 이름을 적을 때 쓴다.
  Future<({List<AccountView> accounts, Map<String, String> groups})> directory() async {
    final got = _obj(await _send('GET', '/accounts'));
    return (
      accounts: _list(got['accounts']).map(AccountView.fromJson).toList(growable: false),
      groups: {
        for (final g in _list(got['groups']))
          if (g['id'] is String && g['handle'] is String) g['id']! as String: g['handle']! as String,
      },
    );
  }

  // ── 사용 허용(보기와 거두기) ───────────────────────────────────────────

  Future<UseGrantList> useGrants(String agentId) async =>
      UseGrantList.fromJson(await _send('GET', '/accounts/agents/${Uri.encodeComponent(agentId)}/use-grants'));

  /// 거둔다. [seen] 은 화면이 보여 준 앞날([UseAfter.seen]) — 그 사이 늘었으면 서버가 거두지 않고 새 앞날을 준다.
  Future<UseRevokeResult> revokeUseGrant(String agentId, String grantId, Object? seen) async => UseRevokeResult.fromJson(await _send(
        'POST',
        '/accounts/agents/${Uri.encodeComponent(agentId)}/use-grants/${Uri.encodeComponent(grantId)}/revoke',
        body: {'seen': seen},
      ));

  /// 미리 허락한 명령(`tool.allow`)만 추린다.
  Future<List<ToolAllow>> toolAllows(String agentId) async => [
        for (final g in _list(_obj(await _send('GET', '/accounts/${Uri.encodeComponent(agentId)}/grants'))['grants']))
          if (g['capability'] == 'tool.allow') ToolAllow.fromJson(g),
      ];

  /// 줄 id 로 거둔다. 새 서버만 싣는 칸([ToolAllow.hidden]·[ToolAllow.hasPrincipal])이 있는 줄에서만 부른다.
  Future<void> revokeToolAllow(String agentId, ToolAllow g) => g.id != null && (g.hidden || g.hasPrincipal)
      ? _send('DELETE', '/accounts/${Uri.encodeComponent(agentId)}/grants/by-id/${Uri.encodeComponent(g.id!)}')
      : _send('DELETE', '/accounts/${Uri.encodeComponent(agentId)}/grants/tool.allow?scope=${Uri.encodeQueryComponent(g.scope)}');

  Future<List<ChannelRow>> channels() async =>
      _list(_obj(await _send('GET', '/channels'))['channels'])
          .map(ChannelRow.fromJson)
          .toList(growable: false);

  /// 채널 만들기(`POST /channels`, `channel.create` 능력). private 이면 만든 사람이 첫 멤버다(서버가 넣는다).
  Future<ChannelRow> createChannel({required String name, String? topic, required bool isPrivate}) async =>
      ChannelRow.fromJson(_obj(await _send('POST', '/channels', body: {
        'name': name,
        if (topic != null && topic.isNotEmpty) 'topic': topic,
        'visibility': isPrivate ? 'private' : 'public',
      })));

  /// 채널 고치기(`PATCH /channels/:id`, `channel.manage` 능력). **바뀐 키만** 싣는다 — 이름을 늘 실으면
  /// 서버가 매번 유니크 검사·감사 대상으로 삼는다(데스크톱 `ChannelEditForm` 과 같은 규칙).
  /// 이름 충돌은 409 `channel_name_taken`.
  Future<ChannelRow> updateChannel(String id, {String? name, String? topic, bool? archived}) async =>
      ChannelRow.fromJson(_obj(await _send('PATCH', '/channels/$id', body: {
        'name': ?name,
        'topic': ?topic,
        'archived': ?archived,
      })));

  Future<List<ChannelMember>> channelMembers(String channelId) async =>
      _list(_obj(await _send('GET', '/channels/$channelId/members'))['members'])
          .map(ChannelMember.fromJson)
          .toList(growable: false);

  /// 멤버 넣기 — 그 채널을 볼 수 있으면 누구나(private 은 멤버만). 갱신된 명단을 돌려준다.
  Future<List<ChannelMember>> addChannelMember(String channelId, String accountId) async =>
      _list(_obj(await _send('POST', '/channels/$channelId/members', body: {'accountId': accountId}))['members'])
          .map(ChannelMember.fromJson)
          .toList(growable: false);

  /// 멤버 빼기 — 나 자신(나가기)은 누구나, 남은 admin 만(서버 판정).
  Future<void> removeChannelMember(String channelId, String accountId) async {
    await _send('DELETE', '/channels/$channelId/members/$accountId');
  }

  /// 내 DM 들(최근 말 순). 데스크탑 사이드바의 DM 묶음과 같은 출처다.
  Future<List<ChannelRow>> dms() async =>
      _list(_obj(await _send('GET', '/dms'))['dms'])
          .map(ChannelRow.fromDmJson)
          .toList(growable: false);

  /// 사람들과의 DM 을 열거나 만든다(`POST /dms` — 이미 있으면 그것을 준다). 나는 서버가 더한다.
  Future<String> openDm(List<String> accountIds) async {
    final id = _obj(await _send('POST', '/dms', body: {'accountIds': accountIds}))['id'];
    if (id is! String || id.isEmpty) throw const FormatException('dm without id');
    return id;
  }

  /// 지금 도는 에이전트 턴들 — **그 채널을 볼 수 있는 것만**(`?scope=visible`, 서버 0.3.154~).
  /// 이 범위만 쓴다: 기본 범위는 attach 용 세션 id 를 싣는 소유자 표면이다.
  Future<List<AgentActivity>> agentActivity() async =>
      _list(_obj(await _send('GET', '/agent-sessions?scope=visible'))['sessions'])
          .map(AgentActivity.fromJson)
          .toList(growable: false);

  /// 이 스레드에서 시작해 다른 스레드에서 도는 일. 꺼져 있거나 이 길이 없는 서버는 404 다.
  Future<ElsewhereWork> threadElsewhere(String rootId) async =>
      ElsewhereWork.fromJson(_obj(await _send('GET', '/threads/${Uri.encodeComponent(rootId)}/progress')));

  /// 채널의 스레드마다 다른 스레드에 남은 일의 상태 하나. 꺼져 있거나 이 길이 없는 서버는 404 다.
  Future<Map<String, ElsewhereState>> channelElsewhere(String channelId) async =>
      ElsewhereState.readAll(_obj(await _send('GET', '/channels/${Uri.encodeComponent(channelId)}/progress')));

  /// 내가 시킨 턴 하나를 멈추게 한다. 202 는 접수일 뿐이고, 끝은 목록에서 사라지는 것으로 안다.
  Future<void> stopAgentSession(String sessionId) async {
    await _send('POST', '/agent-sessions/${Uri.encodeComponent(sessionId)}/cancel');
  }

  /// 앞으로 올 에이전트 깨움들(같은 범위).
  Future<List<AgentWake>> agentWakes() async =>
      _list(_obj(await _send('GET', '/agent-wakes?scope=visible'))['wakes'])
          .map(AgentWake.fromJson)
          .toList(growable: false);

  /// 이 스레드에서 에이전트가 도는 기기 — 그 에이전트의 주인만(403). 꺼진 서버는 409, 옛 서버는 404.
  Future<DeviceChoice> threadDevice(String agentId, String rootId) async => DeviceChoice.fromJson(_obj(await _send(
      'GET', '/exec/agents/${Uri.encodeComponent(agentId)}/device?threadRootId=${Uri.encodeQueryComponent(rootId)}')));

  /// 스레드의 기기를 정한다. [pick] 이 없으면 에이전트 설정대로 되돌린다.
  Future<void> setThreadDevice(String agentId, String rootId, DevicePref? pick) async {
    await _send('PUT', '/exec/agents/${Uri.encodeComponent(agentId)}/device', body: {
      'deviceId': pick?.deviceId,
      if (pick != null) 'only': pick.only,
      'threadRootId': rootId,
    });
  }

  /// 대기 줄이 기다리는 기기 — 그 에이전트의 주인만.
  Future<DeviceLine> deviceLine(String messageId) async =>
      DeviceLine.fromJson(_obj(await _send('GET', '/device-lines/${Uri.encodeComponent(messageId)}')));

  /// 기다리는 일 하나를 고른 기기에서 지금 시작한다.
  Future<void> startDeviceLine(String messageId, String deviceId) async {
    await _send('POST', '/device-lines/${Uri.encodeComponent(messageId)}/start', body: {'deviceId': deviceId});
  }

  /// 기다리는 일 하나를 그만둔다.
  Future<void> stopDeviceLine(String messageId) async {
    await _send('POST', '/device-lines/${Uri.encodeComponent(messageId)}/stop');
  }

  /// 내 채널 선호(즐겨찾기·섹션·순서·치움). 데스크탑 사이드바와 같은 값이다.
  Future<List<ChannelPref>> channelPrefs() async => (await channelPrefsAndSections()).prefs;

  /// 선호와 섹션을 한 번에. `sections` 가 null 이면 옛 서버(0.4.140 전) — 홈은 이름으로 묶는다.
  Future<({List<ChannelPref> prefs, List<ChannelSection>? sections})> channelPrefsAndSections() async {
    final o = _obj(await _send('GET', '/channels/prefs'));
    final prefs = _list(o['prefs']).map(ChannelPref.fromJson).toList(growable: false);
    final raw = o['sections'];
    final sections = raw is List ? _list(raw).map(ChannelSection.fromJson).toList(growable: false) : null;
    return (prefs: prefs, sections: sections);
  }

  /// 채널을 섹션에 넣거나(id) 뺀다(null).
  Future<void> setChannelSection(String channelId, String? sectionId) =>
      _send('PATCH', '/channels/$channelId/pref', body: {'sectionId': sectionId});

  /// 섹션 만들기(맨 뒤). [channelIds] 를 만들면서 넣는다.
  Future<ChannelSection> createSection(String name, {List<String> channelIds = const []}) async =>
      ChannelSection.fromJson(_obj(_obj(await _send('POST', '/channel-sections',
          body: {'name': name, 'channelIds': channelIds}))['section']));

  /// 섹션 접기·펴기(기기 사이에 같다).
  Future<void> setSectionCollapsed(String sectionId, bool collapsed) =>
      _send('PATCH', '/channel-sections/$sectionId', body: {'collapsed': collapsed});

  /// 채널 자동 멘션(#173). 채널을 볼 수 있는 사람 누구나 읽는다 — 작성칸이 칩을 그려야 한다.
  Future<List<ChannelAutoMention>> channelAutoMentions(String channelId) async =>
      _list(_obj(await _send('GET', '/channels/$channelId/auto-mentions'))['autoMentions'])
          .map(ChannelAutoMention.fromJson)
          .toList(growable: false);

  // ── 메시지 ────────────────────────────────────────────────────────────

  /// 한 페이지를 읽는다.
  ///
  /// [before] 는 **역방향 커서**다(그 `seq` 보다 앞). 서버가 desc 로 잡아 오름차순으로
  /// 되돌려 주므로 받은 순서를 그대로 그리면 된다.
  /// [thread] 를 주면 **그 스레드의 답글**만 온다. 채널 목록에는 루트만 실리므로
  /// 답글은 스레드를 열 때 따로 읽는다.
  /// [around] 는 **점프 창**이다 — 그 `seq` 를 가운데 두고 앞뒤 절반씩 온다(데스크톱의
  /// 검색·링크 점프와 같은 인자). `before`·`since` 와는 서로 다른 방향이라 함께 주지 않는다.
  /// [feed] 를 켜면 **본문에 서는 줄만**(최상위·채널에도 올린 답글) 온다 — 줄마다 스레드 집계(답글 수 등)를
  /// 달고 오고 `hasMore` 도 본문 줄 기준이다. 서버는 `before` 와만 받고 한 번에 100 줄까지 준다.
  /// [lane] 은 [thread] 와 함께일 때만 싣는다(CL-9 N4 두 피드).
  Future<MessagePage> messages(
    String channelId, {
    int? before,
    int? since,
    int? around,
    int? limit,
    String? thread,
    bool feed = false,
    String? lane,
  }) async {
    assert(!feed || (before != null && thread == null), 'feed 는 채널 before 페이지에만 붙는다');
    final q = <String, String>{
      if (before != null) 'before': '$before',
      if (feed) 'feed': '1',
      if (since != null) 'since': '$since',
      if (around != null) 'around': '$around',
      if (limit != null) 'limit': '$limit',
      'thread': ?thread,
      // CL-9 N4 — 스레드 두 피드(`human` 채팅 · `work` 작업 로그). 스레드와만 쓴다(서버가 거절한다).
      if (lane != null && thread != null) 'lane': lane,
    };
    final qs = q.isEmpty ? '' : '?${Uri(queryParameters: q).query}';
    return MessagePage.fromJson(_obj(await _send('GET', '/channels/$channelId/messages$qs')));
  }

  /// 메시지 찾기(`GET /search`). 데스크톱 `SearchPalette` 와 **같은 라우트·같은 인자**다.
  ///
  /// 순서는 서버가 정한다(접두 일치 > ts_rank > 최신순) — 받은 순서를 그대로 그린다. 그래서
  /// 페이지는 seq 커서가 아니라 [offset] 이다(서버 천장 1000, `hasMore` 가 이미 그 천장을 안다).
  /// [threadRootId] 를 줄 때도 [channelId] 를 같이 준다 — 서버의 403 판정이 채널 단위다.
  ///
  /// [sort] 가 없으면 서버 기본(관련도)이다. 최신순이면 서버가 `created_at desc` 로 준다.
  Future<MessagePage> search(String query,
      {String? channelId, String? threadRootId, int offset = 0, SearchSort? sort}) async {
    final q = <String, String>{
      'q': query,
      'channelId': ?channelId,
      'threadRootId': ?threadRootId,
      if (offset > 0) 'offset': '$offset',
      if (sort != null) 'sort': sort.name,
    };
    return MessagePage.fromJson(_obj(await _send('GET', '/search?${Uri(queryParameters: q).query}')));
  }

  /// 링크(`harkroom://message/<id>`)가 가리키는 메시지 하나(#178 의 `GET /messages/:id`). 링크를 받은
  /// 사람은 채널을 모른다 — 그것을 알려 주는 것이 이 라우트다. 없으면 404, 못 보는 대화면 403.
  Future<MessageRow> message(String messageId) async =>
      MessageRow.fromJson(_obj(await _send('GET', '/messages/${Uri.encodeComponent(messageId)}')));

  /// 말한다. 멘션이 들어 있으면 **이것이 에이전트를 부르는 방법**이다 — 별도
  /// 엔드포인트가 없고, 서버가 본문을 훑어 턴을 띄운다.
  ///
  /// [attachmentIds] 는 **먼저 올려 둔** 첨부의 id 다(`upload`). 업로드가 메시지보다
  /// 먼저 존재하는 이 순서가 서버의 결정이고, 되돌릴 수 있는 실패를 고른 것이다 —
  /// 올리다 만 파일은 고아로 남아 치울 수 있지만, 가리키는 파일이 없는 메시지는
  /// **깨진 첨부**다.
  ///
  /// [idempotencyKey] 가 같은 요청은 서버가 글을 하나만 만들고 먼저 만든 글을 돌려준다.
  Future<MessageRow> postMessage(
    String channelId,
    String body, {
    String? threadRootId,
    List<String> attachmentIds = const [],
    List<Map<String, Object?>> agentModels = const [],
    String? idempotencyKey,
  }) async {
    final res = await _send('POST', '/channels/$channelId/messages', headers: {
      'idempotency-key': ?idempotencyKey,
    }, body: {
      'body': body,
      'threadRootId': ?threadRootId,
      if (attachmentIds.isNotEmpty) 'attachmentIds': attachmentIds,
      // 작성칸 모델 칩(서버 079). 빈 목록은 싣지 않는다 — 옛 서버는 모르는 키를 받지 않는다.
      if (agentModels.isNotEmpty) 'agentModels': agentModels,
    });
    return MessageRow.fromJson(_obj(res));
  }

  /// 내 글을 고친다(`PATCH`). 서버가 작성자만 받는다 — 화면도 내 글에만 줄을 세운다.
  Future<MessageRow> editMessage(String channelId, String messageId, String body) async => MessageRow.fromJson(
      _obj(await _send('PATCH', '/channels/$channelId/messages/$messageId', body: {'body': body})));

  /// 지운다. 작성자 또는 admin 만 — 서버가 다시 본다.
  ///
  /// 답글이 남은 스레드 머리는 서버가 본문을 뗀 자리표시자로 남기고 **그 행을 200 으로** 돌려준다.
  /// 정말 사라졌으면 204 라 `null` 이다.
  Future<MessageRow?> deleteMessage(String channelId, String messageId) async {
    final res = await _send('DELETE', '/channels/$channelId/messages/$messageId');
    return res == null ? null : MessageRow.fromJson(_obj(res));
  }

  /// 스레드 답글을 채널에도 올린다(`PUT …/also-in-channel`). 멱등이다.
  Future<MessageRow> postToChannel(String channelId, String messageId) async => MessageRow.fromJson(
      _obj(await _send('PUT', '/channels/$channelId/messages/$messageId/also-in-channel')));

  /// 채널에 함께 올린 답글을 채널에서만 거둔다. 글은 스레드에 남는다.
  Future<MessageRow> recallFromChannel(String channelId, String messageId) async => MessageRow.fromJson(
      _obj(await _send('DELETE', '/channels/$channelId/messages/$messageId/also-in-channel')));

  /// 스레드 계획판(서버 158). 계획이 없으면 null. 파생 상태·연결 진행률은 서버가 보는 사람 기준으로 센다.
  Future<ThreadPlanView?> threadPlan(String rootId) async {
    final res = _obj(await _send('GET', '/threads/$rootId/plan'));
    return ThreadPlanView.fromJson(res['plan']);
  }

  /// 계획판 「시작」 미리보기. 아무것도 바꾸지 않는다.
  Future<PlanStartPreview> planStartPreview(String rootId, List<Map<String, String>> steps, String locale) async =>
      PlanStartPreview.fromJson(await _send('POST', '/threads/$rootId/plan/start', body: {'steps': steps, 'dryRun': true, 'locale': locale}));

  /// 계획판 「시작」. 미리보기의 판 번호([ifRev])가 없으면 시작할 수 없다 — 그 사이 판이 바뀌면 409 `plan_changed` 다.
  Future<PlanStartDone> planStart(String rootId, List<Map<String, String>> steps, int ifRev, String locale) async =>
      PlanStartDone.fromJson(await _send('POST', '/threads/$rootId/plan/start', body: {'steps': steps, 'ifRev': ifRev, 'locale': locale}));

  /// 관리 에이전트를 바꾸거나 비운다.
  Future<ThreadPlanView?> setPlanManager(String rootId, String? managerId) async {
    final res = _obj(await _send('PUT', '/threads/$rootId/plan/manager', body: {'managerId': managerId}));
    return ThreadPlanView.fromJson(res['plan']);
  }

  /// 스레드 제목을 사람이 정한다(빈 글자 = 비우기). 사람 세션만. 바뀐 뒤의 두 칸을 돌려준다(둘 다 없으면 null).
  Future<ThreadTitle?> setThreadTitle(String rootId, String title) async =>
      ThreadTitle.fromJson(_obj(await _send('PUT', '/threads/$rootId/title', body: {'title': title}))['title']);

  /// 사람이 정한 제목을 비운다 — 자동 제목으로 돌아간다.
  Future<ThreadTitle?> clearThreadTitle(String rootId) async =>
      ThreadTitle.fromJson(_obj(await _send('DELETE', '/threads/$rootId/title'))['title']);

  /// s132 E — 스레드 결과물(시안·보고·PR·카드) 한 페이지. 서버 v0.5.429 부터.
  /// [before] 는 역방향 커서(앞 페이지의 `nextBefore`).
  Future<ThreadResultsPage> threadResults(String channelId, String rootId, {int? before, int? limit}) async {
    final q = <String, String>{
      if (before != null) 'before': '$before',
      if (limit != null) 'limit': '$limit',
    };
    final qs = q.isEmpty ? '' : '?${Uri(queryParameters: q).query}';
    return ThreadResultsPage.fromJson(_obj(await _send('GET', '/channels/$channelId/threads/$rootId/results$qs')));
  }

  /// 스레드 × 에이전트 모델 지정(서버 079).
  Future<List<ThreadAgentModel>> threadAgentModels(String channelId, String rootId) async {
    final res = _obj(await _send('GET', '/channels/$channelId/threads/$rootId/agent-models'));
    final list = res['agentModels'];
    return list is List
        ? list.whereType<Map>().map((m) => ThreadAgentModel.fromJson(Map<String, Object?>.from(m))).toList()
        : const [];
  }

  /// 스레드 칩에서 정한다. 두 축이 다 비면 서버가 푼다. 사람만 된다.
  Future<ThreadAgentModel?> setThreadAgentModel(
    String channelId, String rootId, String agentId, String? model, String? effort, {
    String? credentialId,
  }) async {
    final res = _obj(await _send('PUT', '/channels/$channelId/threads/$rootId/agent-models/$agentId',
        body: {'model': model, 'effort': effort, 'credentialId': ?credentialId}));
    final raw = res['row'];
    final row = raw is Map ? ThreadAgentModel.fromJson(Map<String, Object?>.from(raw)) : null;
    if (credentialId != null && row?.credentialId != credentialId) throw const LineNotSaved();
    return row;
  }

  /// 이 스레드에서 이 에이전트가 먼저 쓰는 연결. 정하지 않았으면 null.
  Future<String?> threadFirstLine(String channelId, String rootId, String agentId) async {
    final list = _obj(await _send('GET', '/channels/$channelId/threads/$rootId/agent-credentials'))['agentCredentials'];
    if (list is List) {
      for (final r in list.whereType<Map>()) {
        if (r['agentId'] == agentId && r['credentialId'] is String) return r['credentialId'] as String;
      }
    }
    return null;
  }

  /// 이 스레드에서 모델을 고를 수 있는 연결들. 옛 서버면 빈 목록이다.
  Future<List<ThreadLineOption>> threadLineOptions(String channelId, String rootId, String agentId) async {
    final res = _obj(await _send('GET', '/channels/$channelId/threads/$rootId/agent-credentials/$agentId/options'));
    final list = res['credentials'];
    return list is List
        ? list.whereType<Map>().map((m) => ThreadLineOption.fromJson(Map<String, Object?>.from(m))).whereType<ThreadLineOption>().toList()
        : const [];
  }

  /// 칩 고르개의 재료 — 하네스가 밝힌 모델 목록과 에이전트 기본값.
  Future<AgentModelOptions> agentModelOptions(String agentId) async =>
      AgentModelOptions.fromJson(_obj(await _send('GET', '/agents/$agentId/model-options')));

  /// 파일 하나를 올린다(`POST /uploads`, multipart 필드 이름은 `file`).
  ///
  /// ## 진행률을 **직접 센다**
  ///
  /// `http` 의 `MultipartRequest` 는 바디가 얼마나 갔는지 알려 주지 않는다. 그대로 두면
  /// 화면은 "올리는 중"을 **길이 없는 스피너**로만 그릴 수 있고, 그러면 큰 파일에서
  /// **멈춘 것과 가는 중인 것이 구별되지 않는다** — 사람이 오류로 읽는 자리다.
  /// 데스크탑이 같은 이유로 `fetch` 대신 XHR 을 골랐고, 여기서는 보내는 스트림을 감싸
  /// 같은 신호를 만든다.
  ///
  /// [onProgress] 는 0~1 이다. 총 길이를 모르면 **부르지 않는다** — 가짜 비율을 그리면
  /// 막대가 거짓말을 한다.
  Future<AttachmentRow> upload(
    Uint8List bytes,
    String filename, {
    String? contentType,
    void Function(double fraction)? onProgress,
  }) async {
    final uri = Uri.parse('$baseUrl/uploads');
    final req = http.MultipartRequest('POST', uri)
      ..headers.addAll(_headers())
      ..files.add(http.MultipartFile.fromBytes(
        'file',
        bytes,
        filename: filename,
        // 형식을 모르면 이름으로 짐작한다 — 비워 보내면 서버가 octet-stream 으로 저장해
        // 사진이 미리보기를 잃는다(`content_type.dart`).
        contentType: switch (contentType ?? contentTypeFor(filename)) {
          final String t => MediaType.parse(t),
          null => null,
        },
      ));

    final total = req.contentLength;
    final body = req.finalize();
    final watched = onProgress == null || total <= 0
        ? body
        : http.ByteStream(_counting(body, total, onProgress));

    final streamedRequest = http.StreamedRequest('POST', uri)
      ..headers.addAll(req.headers)
      ..contentLength = total;
    unawaited(watched.pipe(streamedRequest.sink));

    late final http.StreamedResponse streamed;
    try {
      streamed = await _http.send(streamedRequest);
    } on Object catch (e) {
      throw NetworkError(e);
    }
    final res = await http.Response.fromStream(streamed);
    if (res.statusCode >= 400) {
      final decoded = _tryJson(res);
      final err = decoded is Map ? decoded['error'] : null;
      throw ApiError(
        res.statusCode,
        err is Map && err['code'] is String ? err['code']! as String : 'upload_failed',
        err is Map && err['message'] is String ? err['message']! as String : 'HTTP ${res.statusCode}',
        decoded,
      );
    }
    return AttachmentRow.fromJson(_obj(_tryJson(res)));
  }

  static Object? _tryJson(http.Response res) {
    try {
      return jsonDecode(_utf8Body(res));
    } on FormatException {
      return null;
    }
  }

  /// 보낸 바이트를 세면서 흘려보낸다.
  static Stream<List<int>> _counting(
    Stream<List<int>> source,
    int total,
    void Function(double) onProgress,
  ) async* {
    var sent = 0;
    await for (final chunk in source) {
      sent += chunk.length;
      // 1 을 넘지 않게 — multipart 의 경계 바이트 때문에 실제 총량이 어긋날 수 있다.
      onProgress(sent / total > 1 ? 1 : sent / total);
      yield chunk;
    }
  }

  // ── 받은 것 ───────────────────────────────────────────────────────────

  /// 나를 부른 것들. [unreadOnly] 면 아직 안 본 것만. [since] 를 주면 그 entry id **뒤에** 생긴 것만
  /// (서버 2026-10-12~ — 옛 서버는 이 키를 모르고 전체를 준다. 받는 쪽이 id 로 합치므로 어느 쪽이든 맞다).
  Future<List<InboxEntry>> inbox({bool unreadOnly = false, int? since}) async {
    final query = [if (unreadOnly) 'unread=1', if (since != null) 'since=$since'];
    final body = _obj(await _send('GET', '/inbox${query.isEmpty ? '' : '?${query.join('&')}'}'));
    return _list(body['entries']).map(InboxEntry.fromJson).toList(growable: false);
  }

  /// 읽음 처리. **entry id 로 보낸다** — 메시지 id 가 아니다(같은 메시지로 두 번
  /// 불릴 수 있고, 그때 한 줄만 읽음이 되어야 한다).
  Future<void> markInboxRead(List<int> ids) =>
      _send('POST', '/inbox/read', body: {'ids': ids});

  // ── 첨부 ──────────────────────────────────────────────────────────────

  /// 첨부 바이트를 받는 주소.
  ///
  /// **토큰이 URL 에 들어가지 않는다.** 그래서 이미지를 그릴 때 [authHeaders] 를 함께
  /// 넘겨야 한다 — 쿼리에 토큰을 싣는 쪽이 쉽지만, 그 주소는 로그·캐시·공유에 그대로
  /// 남는다.
  String attachmentUrl(String attachmentId) => '$baseUrl/attachments/$attachmentId';

  /// 첨부 바이트를 흐름으로 받는다(로그인 헤더 포함). 답의 `content-type`(매개변수 뺀 소문자)과 본문 흐름을 준다.
  ///
  /// A2UI Video·AudioPlayer 가 쓴다 — iOS 재생기(AVPlayer)는 http 주소를 직접 열 때 `Range` 요청에 206 을 요구하는데,
  /// `/attachments/:id` 는 Range 를 모르고 늘 200 전체를 낸다(AVFoundation -11850/-12939). 그래서 통째로 받아 파일로 연다.
  Future<(String, Stream<List<int>>)> attachmentStream(String attachmentId) async {
    final req = http.Request('GET', Uri.parse(attachmentUrl(attachmentId)))..headers.addAll(_headers());
    late final http.StreamedResponse res;
    try {
      res = await _http.send(req);
    } on Object catch (e) {
      throw NetworkError(e);
    }
    if (res.statusCode >= 400) {
      await res.stream.drain<void>();
      throw ApiError(res.statusCode, 'attachment_failed', 'HTTP ${res.statusCode}');
    }
    final ct = (res.headers['content-type'] ?? '').split(';').first.trim().toLowerCase();
    return (ct, res.stream);
  }

  /// 계정 프로필 사진의 주소(서버 #159). 첨부 라우트가 아니라 전용 라우트다 — 아바타는 메시지에 붙지 않은 업로드라
  /// `/attachments/:id` 로는 올린 사람 말고 모두 403 이다. 그릴 때 [authHeaders] 를 함께 넘긴다.
  ///
  /// `?v=` 에 **첨부 id** 를 싣는다. 서버는 쿼리를 보지 않지만, 주소가 계정마다 하나면 사진을 바꿔도 같은 주소라
  /// 이미지 캐시(`NetworkImage` 는 주소로 캐시한다)가 옛 사진을 계속 낸다.
  ///
  /// `raster=1`: Flutter `Image` 는 SVG 를 못 그린다 — 걸린 사진이 SVG 면 서버가 PNG 로 굳혀 준다(사진 후속 ③).
  /// 그 쿼리를 모르는 옛 서버는 SVG 를 그대로 내고, 그때는 지금처럼 글자로 남는다.
  String avatarUrl(String accountId, String attachmentId) =>
      '$baseUrl/accounts/${Uri.encodeComponent(accountId)}/avatar?v=${Uri.encodeComponent(attachmentId)}&raster=1';

  /// 미리보기 서명 경로를 받는다(서버 0.3.131~, #1045). WebView 는 Bearer 헤더를 못 싣기 때문에 60초짜리
  /// 서명 경로를 받아 연다 — 토큰은 그 URL 에 없다. 열 때·다시 불러올 때마다 새로 받는다(만료는 오류가 아니다).
  Future<PreviewTicket> issuePreview(String attachmentId) async =>
      PreviewTicket.fromJson(_obj(await _send('POST', '/attachments/$attachmentId/preview')));

  /// 서명 경로 → WebView 에 넣을 절대 URL. 서버는 프록시 뒤라 자기 공개 주소를 모른다.
  String previewUrl(String path) => '$baseUrl$path';

  /// 이미지 위젯에 넘길 헤더.
  Map<String, String> get authHeaders => _headers();

  // ── 리액션 ────────────────────────────────────────────────────────────

  /// 이모지를 누른다. 같은 것을 이미 눌렀으면 서버가 조용히 넘어간다.
  ///
  /// 이모지가 경로에 들어가므로 **반드시 인코딩한다** — 안 하면 대부분의 이모지가
  /// 잘못된 URL 이 된다.
  Future<void> addReaction(String channelId, String messageId, String emoji) => _send(
        'PUT',
        '/channels/$channelId/messages/$messageId/reactions/${Uri.encodeComponent(emoji)}',
      );

  Future<void> removeReaction(String channelId, String messageId, String emoji) => _send(
        'DELETE',
        '/channels/$channelId/messages/$messageId/reactions/${Uri.encodeComponent(emoji)}',
      );

  // ── 읽음 ──────────────────────────────────────────────────────────────

  /// 채널별 읽음 위치와 안 읽은 수.
  Future<List<ReadState>> reads() async {
    final body = _obj(await _send('GET', '/reads'));
    return _list(body['reads']).map(ReadState.fromJson).toList(growable: false);
  }

  /// 여기부터 안 읽음. 읽음(`/read`)과 **다른 라우트**다 — 서버가 자동 전진과 사람의 표시를 가른다.
  /// 보내는 것은 그 메시지의 seq 다(그 메시지부터 안 읽은 것이 된다).
  Future<void> markUnread(String channelId, int seq) =>
      _send('PUT', '/channels/$channelId/unread', body: {'seq': seq});

  /// 여기까지 읽었다고 알린다.
  ///
  /// **`seq` 를 보낸다** — 시각이 아니다. 시각으로 하면 기기 시계가 틀린 만큼 읽음이
  /// 앞뒤로 흔들리고, 그 오차는 사람에게 "안 읽은 것이 사라졌다"로 보인다.
  Future<void> markRead(String channelId, int seq) =>
      _send('PUT', '/channels/$channelId/read', body: {'seq': seq});

  // ── 선택 요청 ─────────────────────────────────────────────────────────

  /// 선택지를 고른다.
  ///
  /// **답은 원본을 고치지 않는다** — 고른 결과가 `meta.ask.answeredWith/By/At` 로
  /// 덧붙고 본문과 `editedAt` 은 그대로다. 사람이 글을 고친 것이 아니기 때문이다.
  /// 이 채널에서 이 에이전트의 권한 카드를 내가 정할 수 있나(서버 0.4.315~, P1). [requestId] 를 주면 그 카드의 `card` 도 받는다. 화면은 판정하지 않고 이 값으로 버튼을 그린다.
  Future<DecideCheck> decideCheck(String agentId, String channelId, {String? requestId}) async =>
      DecideCheck.fromJson(_obj(await _send('GET', '/agents/$agentId/decide-check?channelId=${Uri.encodeQueryComponent(channelId)}${requestId == null ? '' : '&requestId=${Uri.encodeQueryComponent(requestId)}'}')));

  /// 이 머지 카드가 어느 일에 더하는지(서버 0.5.641~). 서버가 표지를 단 카드에서만 묻는다.
  Future<CardWork> cardWork(String agentId, String requestId) async =>
      CardWork.fromJson(_obj(await _send('GET', '/agents/$agentId/permission-requests/$requestId/work')));

  /// 소유자 확인 카드의 내용 — 소유자의 사람 세션에만 온다. 저장하지 않는다.
  Future<OwnerApprovalView> ownerApproval(String messageId) async =>
      OwnerApprovalView.fromJson(_obj(await _send('GET', '/owner-approvals/$messageId')));

  /// 이번 한 번 허락. [digest] 는 화면에 보인 내용의 것이다 — 그 사이 바뀌었으면 409 `content_changed`.
  Future<MessageRow> approveOwnerApproval(String messageId, String digest) async =>
      MessageRow.fromJson(_obj(await _send('POST', '/owner-approvals/$messageId/approve', body: {'digest': digest})));

  /// 설정 변경 승인 카드의 내용 — 설정 변경을 맡긴 사람에게만 온다.
  Future<SettingApprovalView> settingApproval(String messageId) async =>
      SettingApprovalView.fromJson(_obj(await _send('GET', '/setting-approvals/$messageId')));

  /// 보인 변경을 승인한다 — 그 사이 설정이 바뀌었으면 409 이고 아무것도 적용되지 않는다.
  Future<MessageRow> approveSettingApproval(String messageId, String digest) async =>
      MessageRow.fromJson(_obj(await _send('POST', '/setting-approvals/$messageId/approve', body: {'digest': digest})));

  Future<MessageRow> answerAsk(String channelId, String messageId, String optionId) async {
    final res = await _send(
      'POST',
      '/channels/$channelId/messages/$messageId/ask-answer',
      body: {'optionId': optionId},
    );
    return MessageRow.fromJson(_obj(res));
  }

  /// 선택지 대신 직접 쓴 답 — 그 카드 하나의 답이다. 같은 문이고 `optionId` 대신 `text` 를 싣는다.
  Future<MessageRow> answerAskText(String channelId, String messageId, String text) async {
    final res = await _send(
      'POST',
      '/channels/$channelId/messages/$messageId/ask-answer',
      body: {'text': text},
    );
    return MessageRow.fromJson(_obj(res));
  }

  /// **답하지 않기로 한다.**
  ///
  /// 고르기만 있으면 그 작업을 그만두기로 한 사람에게 남는 수단이 **메시지를 지우는
  /// 것**뿐이고, 지우면 무엇을 물었는지까지 사라진다. 물음이 닫히는 길을 하나 더 둔다.
  ///
  /// [reason] 이 `held` 면 **보류**(「지금은 안 고름」)다 — 카드는 남고 늦은 답을 받는다. 없으면 옛 「답하지 않기」(`declined`).
  /// 돌아온 행의 `ask.closedReason` 이 서버가 실제로 적은 까닭이다 — 화면은 그것으로만 그린다.
  Future<MessageRow> closeAsk(String channelId, String messageId, {String? reason}) async {
    final res = await _send(
      'POST',
      '/channels/$channelId/messages/$messageId/ask-close',
      body: <String, Object?>{'reason': ?reason},
    );
    return MessageRow.fromJson(_obj(res));
  }

  /// 묶음 카드의 한 줄에 답한다(선택 카드 P1) — 서버가 원본에 누른 사람 이름으로 적는다. 돌아오는 것은 묶음 행이다.
  Future<MessageRow> answerBundleItem(String channelId, String bundleId, String rootId, String optionId) async {
    final res = await _send(
      'POST',
      '/channels/$channelId/messages/$bundleId/ask-bundle/answer',
      body: {'rootId': rootId, 'optionId': optionId},
    );
    return MessageRow.fromJson(_obj(res));
  }

  // ── 카드 그림 누름(R5 카드 통합 B, Q3) ──────────────────────────────────────

  /// 에이전트 그림(`ui`)의 Button·ChoicePicker 누름(P5) — `POST /messages/{id}/ui-action`. 서버는 라벨·값을 **저장된 `ui`** 에서
  /// 다시 꺼낸다. 보내는 것은 컴포넌트 id·고른 값·세대(`uiRev` = 글의 `editedAt` 밀리초, 안 고쳤으면 0)뿐이다.
  /// [values] — v10 Button `context` 의 입력 값(키 → 지금 값). 서버가 저장된 그림의 입력 제약으로 다시 본다.
  Future<void> uiAction(String messageId,
          {required String componentId, String? value, Map<String, Object?>? values, required int uiRev}) =>
      _send('POST', '/messages/$messageId/ui-action', body: {
        'componentId': componentId,
        'value': ?value,
        'values': ?values,
        'uiRev': uiRev,
      });

  /// 그림 속 Checklist 한 칸의 ✓(카탈로그 v5) — `POST /messages/{id}/ui-check`. 돌아오는 것은 서버가 적은 값
  /// `{componentId, itemId, checked, actorId, updatedAt}` 이다. 404 = 서버가 이 길을 모른다(읽기 전용), 403 = 누를 수 없는 사람,
  /// 429 = 너무 잦다 — 모두 [ApiError] 로 던진다.
  Future<Map<String, Object?>> uiCheck(String messageId,
          {required String componentId, required String itemId, required bool checked}) async =>
      _obj(await _send('POST', '/messages/$messageId/ui-check', body: {
        'componentId': componentId,
        'itemId': itemId,
        'checked': checked,
      }));

  /// 머지 거절 카드의 [7일](데스크톱 `grantFromMergeDenial` 과 같은 길). 본문은 보내지 않는다 — scope·기한은 서버가 정한다.
  Future<Map<String, Object?>> grantFromMergeDenial(String agentId, String denialId) async =>
      _obj(await _send('POST', '/agents/$agentId/merge-denials/$denialId/grant'));

  /// 권한 요청 카드의 [이번 한 번 머지](데스크톱 `approvePermissionOnce` 와 같은 길·본문). 저장소·PR·head 는 서버가 다시 잰다.
  Future<Map<String, Object?>> approvePermissionOnce(
    String agentId,
    String requestId, {
    String? ghUser,
    required bool relaxChecks,
    required int number,
    required String headSha,
    List<String>? failedChecks,
  }) async =>
      _obj(await _send('POST', '/agents/$agentId/permission-requests/$requestId/approve-once', body: {
        if (ghUser != null && ghUser.isNotEmpty) 'ghUser': ghUser,
        'relaxChecks': relaxChecks,
        'number': number,
        'headSha': headSha,
        'failedChecks': ?failedChecks,
      }));

  /// 에이전트의 머지 계정 보고(데스크톱 `getMergeAccounts`). AccountSelect 를 **누를 때만** 부른다(B3).
  Future<List<String>> mergeAccounts(String agentId) async {
    final r = _obj(await _send('GET', '/agents/${Uri.encodeComponent(agentId)}/merge-accounts'));
    final report = r['report'];
    final logins = report is Map ? report['logins'] : null;
    return logins is List ? logins.whereType<String>().toList(growable: false) : const [];
  }

  /// 「남은 n개 추천대로」 — 묶음 행과 줄마다의 결과(답함·뺌과 그 까닭). 되돌릴 수 없는 줄은 서버가 뺀다.
  Future<(MessageRow, List<BundleAcceptResult>)> acceptRecommendedBundle(String channelId, String bundleId) async {
    final res = _obj(await _send(
      'POST',
      '/channels/$channelId/messages/$bundleId/ask-bundle/accept-recommended',
      body: const <String, Object?>{},
    ));
    final results = <BundleAcceptResult>[
      for (final r in (res['results'] as List? ?? const [])) ?BundleAcceptResult.fromJson(r),
    ];
    return (MessageRow.fromJson(_obj(res['message'])), results);
  }

  // ── 나중에 볼 메시지(#219) ─────────────────────────────────────────────

  /// 담아 둔 메시지(새로 담은 것 먼저). 경로에 남의 계정이 없다 — 서버가 토큰의 주인 것만 준다.
  Future<List<SavedEntry>> savedMessages(SavedState state) async {
    final body = _obj(await _send('GET', '/saved?state=${state.name}'));
    return _list(body['entries']).map(SavedEntry.fromJson).toList(growable: false);
  }

  Future<SavedSummary> savedSummary() async => SavedSummary.fromJson(_obj(await _send('GET', '/saved/summary')));

  /// 담는다. 이미 담겨 있으면 서버가 할 것으로 되돌린다(행은 하나). 지운 글은 404, 볼 수 없는 글은 403.
  Future<void> saveMessage(String messageId) => _send('PUT', '/saved/$messageId');

  Future<void> setSavedState(String messageId, SavedState state) =>
      _send('PATCH', '/saved/$messageId', body: {'state': state.name});

  Future<void> unsaveMessage(String messageId) => _send('DELETE', '/saved/$messageId');

  // ── AI 사용량 ─────────────────────────────────────────────────────────

  /// 내 기기들의 AI 구독 사용량. 이 기능이 없는 옛 서버는 404 다.
  Future<ProviderUsage> providerUsage() async =>
      ProviderUsage.fromJson(_obj(await _send('GET', '/accounts/me/provider-usage')));

  /// 붙어 있는 내 기기들을 다시 재게 한다. [ids] 를 주면 그 기기만. 진행은 [providerUsage] 의 기기마다의 `refresh` 로 본다.
  Future<UsageRefreshStart> refreshProviderUsage([List<String>? ids]) async => UsageRefreshStart.fromJson(_obj(
      await _send('POST', '/accounts/me/provider-usage/refresh', body: ids == null ? null : {'operatorIds': ids})));

  /// 올리기 전 안내를 확인했다고 적는다 — 이 커뮤니티의 켜 둔 내 기기가 모두 올리기 시작한다.
  Future<void> confirmUsageNotice() =>
      _send('PUT', '/accounts/me/provider-usage/notice', body: {'confirmed': true});

  /// 내 API 키별·모델별 토큰 사용량. 기능이 꺼진 서버는 null, 이 기능이 없는 옛 서버는 404 다.
  Future<KeyUsage?> keyUsage(int days) async => KeyUsage.fromJson(await _send('GET', '/accounts/me/key-usage?days=$days'));

  /// 내가 넣은 API 키. 값은 오지 않는다.
  Future<List<ExecKey>> execKeys() async => ExecKey.listFrom(await _send('GET', '/exec/keys'));

  // ── 소켓 ──────────────────────────────────────────────────────────────

  /// 연결 **시도마다** 새로 받는다. 재사용하면 서버가 거절한다.
  Future<String> wsTicket() async {
    final body = _obj(await _send('POST', '/ws-ticket'));
    final ticket = body['ticket'];
    if (ticket is! String || ticket.isEmpty) {
      throw ApiError(200, 'malformed_ticket', '티켓 응답이 비어 있다', body);
    }
    return ticket;
  }

  void close() => _http.close();
}

/// 찾기 결과 순서. 이름이 곧 서버 `GET /search?sort=` 의 값이다(`relevance` | `recent`).
enum SearchSort { relevance, recent }
