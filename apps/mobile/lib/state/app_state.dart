/// 앱 상태 **한 곳**. 데스크탑의 `state/controller.ts` 가 하는 일의 P0 분량이다.
///
/// ## 왜 한 곳인가
///
/// 같은 사실이 두 곳에 살면 둘은 갈라진다. 특히 여기서는 **소켓 이벤트와 REST 응답이
/// 같은 것을 말한다** — 메시지를 올리면 POST 응답으로 한 번, `message.created` 로 또 한
/// 번 온다. 그 둘이 다른 곳에 쌓이면 말풍선이 두 개가 되거나, 하나가 사라진다.
///
/// 그래서 **들어오는 길이 몇 개든 쌓이는 곳은 하나**이고, 중복은 `seq` 로 가려낸다.
///
/// 상태 관리 라이브러리를 고르지 않았다(계획서 §10) — P0 의 화면 수로는 근거 없이 고르게
/// 된다. `ChangeNotifier` 로 시작하고 P1 에서 되돌아본다.
library;


import 'dart:async' show StreamController, Timer;
import 'dart:math';
import 'package:flutter/foundation.dart';

import '../api/api_client.dart';
import '../api/api_error.dart';
import '../api/ask.dart';
import '../api/models.dart';
import '../api/owner_ask.dart';
import '../api/key_usage.dart';
import '../api/provider_usage.dart';
import '../api/setting_ask.dart';
import '../api/thread_plan.dart';
import '../api/thread_title.dart';
import '../api/permission_card.dart' show DecideLoad, CardWork, DecideCheck;
import '../api/ws.dart';
import '../api/ws_socket.dart';
import '../direct/direct_client.dart';
import '../direct/direct_link.dart';
import '../mention/sticky.dart';
import '../mention/usage.dart';
import '../session/lane_view_store.dart';
import '../session/plan_fold_store.dart';
import '../session/recent_search_store.dart';
import '../session/session_store.dart';
import '../session/usage_days_store.dart';
import 'ref_preview_cache.dart';
import 'thread_root_cache.dart';

/// 앱이 지금 어느 단계에 있나. 화면 하나가 이것만 보고 무엇을 그릴지 정한다.
enum AppPhase {
  /// 보관된 세션을 읽는 중. **키체인 접근은 느릴 수 있다**(사람이 승인해야 할 때가 있다).
  booting,

  /// 붙을 서버를 아직 모른다.
  needsServer,

  /// 서버는 알지만 로그인하지 않았다.
  needsLogin,

  /// 들어왔다.
  ready,

  /// 보관된 세션은 있는데 **서버에 닿지 못했다**(네트워크·서버 다운). 자격증명이 죽은 것이
  /// 아니므로 로그인으로 돌리지 않는다 — 사람에게 "다시 시도"를 준다.
  ///
  /// 이 단계가 없을 때는 부팅 화면의 회전자가 **영원히 돌았다**: `_enter` 가 던진 오류를
  /// 아무도 받지 않아 단계가 `booting` 에 남았다(지하철에서 앱을 켜면 그대로 멈춘 앱이다).
  unreachable,
}

/// 한 화면 분량을 읽는 상태. **셋을 한 문구로 뭉치지 않는다** — 읽는 중·비어 있음·못 읽음은
/// 사람이 할 일이 다르다(기다린다 / 첫 말을 건넨다 / 다시 시도한다). 전에는 셋 다
/// "아직 … 없습니다" 였고, 못 읽은 채널은 다시 읽을 길도 없었다.
enum LoadState { loading, loaded, failed }

/// 못 읽은 **까닭**. 문구가 사람을 엉뚱한 곳으로 보내지 않게 가른다 — 서버가 5xx 를 줬는데
/// "네트워크를 확인하라"고 하면 사람은 와이파이를 껐다 켠다(designer #977 권장).
enum LoadFailure {
  /// 서버에 닿지 못했다.
  network,

  /// 서버가 답했지만 실패다(5xx 등).
  server,

  /// 볼 권한이 없다(403·404). 다시 시도해도 낫지 않는다.
  forbidden;

  static LoadFailure of(Object error) => switch (error) {
        ApiError(status: 403 || 404) => LoadFailure.forbidden,
        ApiError() => LoadFailure.server,
        _ => LoadFailure.network,
      };
}

/// 보내지 못한 말. **작성칸으로 되돌리지 않고** 목록 안에 남긴다(재설계 §3.9) — 작성칸에
/// 되돌리면 사람이 그 사이 새로 친 글과 섞이고, 무엇이 안 갔는지가 화면에서 사라진다.
class FailedSend {
  FailedSend({
    required this.localId,
    required this.channelId,
    required this.body,
    required this.attachmentIds,
    this.threadRootId,
    this.agentModels = const [],
  }) : idempotencyKey = _newKey();

  /// 글 하나에 하나다. **다시 보내도 같은 값**이라, 서버가 이미 받았는데 답만 잃은 글이 두 번 올라가지 않는다.
  final String idempotencyKey;

  static final _random = Random.secure();
  static String _newKey() =>
      [for (var i = 0; i < 16; i++) _random.nextInt(256).toRadixString(16).padLeft(2, '0')].join();

  /// 화면이 줄을 집는 열쇠. 서버 id 가 없으니 앱이 짓는다.
  final String localId;
  final String channelId;
  final String? threadRootId;
  final String body;
  final List<String> attachmentIds;

  /// 이 글과 함께 갈 모델 지정(서버 079). 다시 보낼 때도 같이 간다 — 빠지면 고른 모델이 아니라
  /// 기본값으로 턴이 돈다.
  final List<Map<String, Object?>> agentModels;

  /// 다시 보내는 중이면 버튼을 잠근다 — 두 번 누르면 두 번 간다.
  bool retrying = false;
}

/// 소켓이 지금 어떤가. **끊김을 한 가지로 뭉치지 않는다** — 기다리면 낫는 것과 그렇지
/// 않은 것을 화면이 다르게 말해야 한다(`ws.dart` 의 같은 판단).
///
/// 이름이 `ConnectionState` 가 **아닌** 이유: 그 이름은 Flutter 의 `AsyncSnapshot` 쪽에
/// 이미 있다. 같은 이름을 쓰면 `material.dart` 를 import 한 화면마다 충돌하고, 해결책이
/// `as prefix` 뿐이라 부르는 자리가 전부 지저분해진다.
enum SocketState { connecting, online, reconnecting, dead }

class AppState extends ChangeNotifier {
  AppState({
    required SessionStore sessions,
    ApiClient Function(String baseUrl, String? token)? apiFactory,
    WsConnector? connector,
    this.otherPollEvery = const Duration(seconds: 60),
    this.otherRequestTimeout = const Duration(seconds: 10),
    RecentSearchStore? recentSearchStore,
    UsageDaysStore? usageDaysStore,
    PlanFoldStore? planFoldStore,
    LaneViewStore? laneViewStore,
    DirectSetup? direct,
  })  : _sessions = sessions,
        _laneViewStore = laneViewStore ?? LaneViewStore.inMemory(),
        _recentStore = recentSearchStore ?? RecentSearchStore.inMemory(),
        _usageDaysStore = usageDaysStore ?? UsageDaysStore.inMemory(),
        _foldStore = planFoldStore ?? PlanFoldStore.inMemory(),
        _apiFactory = apiFactory ?? ((b, t) => ApiClient(baseUrl: b, token: t)),
        _directSetup = direct,
        _connector = connector ?? RealWsConnection.connect;

  final SessionStore _sessions;
  final RecentSearchStore _recentStore;
  final UsageDaysStore _usageDaysStore;
  final PlanFoldStore _foldStore;
  final LaneViewStore _laneViewStore;

  /// 스레드 머리 「대화 / 전체」(CL-6b). 참이면 「전체」 — 접힌 작업 로그·주고받기 띠를 모두 펼쳐 그린다.
  /// 지금 커뮤니티의 값이고, [loadLaneView] 가 처음 한 번 키체인에서 채운다(못 읽으면 「대화」).
  bool get laneViewAll => _laneViewFor == (activeKey ?? '') && _laneViewAll;
  bool _laneViewAll = false;
  String? _laneViewFor;

  Future<void> loadLaneView() async {
    final key = activeKey ?? '';
    if (_laneViewFor == key) return;
    final all = await _laneViewStore.loadAll(key);
    if ((activeKey ?? '') != key) return;
    // 기다리는 사이 사람이 스위치를 눌렀으면 그 값이 이긴다(security n1) — 늦게 온 load 로 덮지 않는다.
    if (_laneViewFor == key) return;
    _laneViewAll = all;
    _laneViewFor = key;
    notifyListeners();
  }

  void setLaneViewAll(bool all) {
    final key = activeKey ?? '';
    _laneViewAll = all;
    _laneViewFor = key;
    notifyListeners();
    unawaited(_laneViewStore.saveAll(key, all));
  }

  /// 지금 커뮤니티의 계획판 접힘 기억(스레드 id → 그룹 id → 접힘). [loadPlanFolds] 가 처음 한 번 채운다.
  Map<String, Map<String, bool>>? _planFolds;
  String? _foldsFor;

  /// 기억할 스레드 수 — 넘치면 가장 오래 안 고친 스레드부터 버린다(키체인 한 칸이 끝없이 크지 않게).
  static const int planFoldThreadsMax = 200;

  Future<Map<String, Map<String, bool>>> _folds() async {
    final key = activeKey ?? '';
    if (_foldsFor != key || _planFolds == null) {
      _planFolds = await _foldStore.load(key);
      _foldsFor = key;
    }
    return _planFolds!;
  }

  Future<void> _dropPlanFolds(String key) async {
    if (_laneViewFor == key) {
      _laneViewFor = null;
      _laneViewAll = false;
    }
    await _laneViewStore.delete(key);
    if (_foldsFor == key) {
      _planFolds = null;
      _foldsFor = null;
    }
    await _foldStore.delete(key);
  }

  /// 그 스레드에서 사람이 직접 접거나 편 그룹(그룹 id → 접힘). 없는 그룹은 기본값을 따른다.
  Future<Map<String, bool>> loadPlanFolds(String rootId) async => {...?(await _folds())[rootId]};

  /// 사람이 그룹 머리를 눌러 정한 것을 기억한다. 칩·링크로 찾아가 편 것은 부르지 않는다.
  Future<void> savePlanFold(String rootId, String groupId, bool folded) async {
    final key = activeKey ?? '';
    final all = await _folds();
    final g = all.remove(rootId) ?? <String, bool>{};
    g[groupId] = folded;
    all[rootId] = g; // 맨 뒤로 — 가장 최근에 고친 스레드
    while (all.length > planFoldThreadsMax) {
      all.remove(all.keys.first);
    }
    await _foldStore.save(key, all);
  }

  /// 지금 커뮤니티의 최근 찾은 말(새것이 앞, [recentSearchMax] 개까지). [loadRecentSearches] 가 채운다.
  List<String> recentSearches = const [];
  String? _recentFor;

  /// 최근 찾은 말을 몇 개까지 두나.
  static const int recentSearchMax = 10;

  /// 커뮤니티마다 최근 찾은 말을 **지운 횟수**. 로그아웃이 올린다 — 그 전에 시작한 쓰기를 버리는 표지다.
  final Map<String, int> _recentEpoch = {};

  void _bumpRecent(String key) => _recentEpoch[key] = (_recentEpoch[key] ?? 0) + 1;
  final ApiClient Function(String baseUrl, String? token) _apiFactory;
  final WsConnector _connector;

  AppPhase phase = AppPhase.booting;
  SocketState connection = SocketState.connecting;

  /// 사람 앞에 한 번 세우고 지우는 말(세션 저장 실패 등). **i18n 키**를 담는다 —
  /// 상태가 문장을 짓지 않는다.
  String? noticeKey;

  String? baseUrl;
  MeView? me;

  /// 이 기기에 로그인해 둔 커뮤니티들(보관소와 같은 순서). 토큰이 죽은 것도 남는다
  /// ([StoredCommunity.isExpired]) — 「다시 로그인」 행으로 선다.
  List<StoredCommunity> communities = const [];

  /// 지금 쓰는 커뮤니티의 열쇠([StoredCommunity.key] — origin + 계정 id). 연결 화면에서 새 주소를
  /// 넣은 직후(아직 로그인 전)는 비어 있다.
  String? activeKey;

  /// 홈의 탭(0 홈 · 1 DM · 2 에이전트). **홈 위젯이 아니라 여기 둔다** — 커뮤니티를 옮기는 동안
  /// 부팅 화면이 서면 홈이 통째로 다시 만들어지고, 위젯 안의 탭은 채널로 튄다. 망이 빠르면 안
  /// 튀고 느리면 튀면, 같은 동작이 망 속도에 따라 다르게 보인다(designer #1046).
  int homeTab = 0;

  /// 에이전트 탭의 번호 — 화면 쪽 `TabNavigators.agents` 가 이 값을 쓴다.
  static const agentsTab = 2;

  void selectTab(int tab) {
    if (homeTab == tab) return;
    homeTab = tab;
    notifyListeners();
    // 에이전트 탭은 열 때마다 새로 읽는다 — 도는 턴은 분 단위로 바뀌고 소켓이 알려 주지 않는다.
    if (tab == agentsTab) unawaited(loadAgents());
  }

  /// 쓰던 글(D8): 커뮤니티 열쇠 → 작성칸 키(채널 id · 스레드 루트 id) → 글.
  ///
  /// **열쇠는 커뮤니티 key(origin#계정 id)다** — 채널 id 만으로 두면 다른 서버의 같은 id 작성칸에 글이
  /// 샌다. 커뮤니티를 옮겨도 남고(돌아오면 이어 쓴다), 그 커뮤니티에서 로그아웃하면 지운다(모두
  /// 로그아웃이면 전부). 메모리에만 둔다 — 앱을 껐다 켜면 비는 것은 전과 같다.
  final Map<String, Map<String, String>> _drafts = {};

  /// 지금(또는 [community]) 커뮤니티의 그 작성칸에 쓰던 글. 없으면 빈 글.
  String draftFor(String composerKey, {String? community}) =>
      _drafts[community ?? activeKey]?[composerKey] ?? '';

  /// 쓰던 글을 적어 둔다. [community] 는 **화면이 열릴 때 쥔** 커뮤니티 key 다 — 옮긴 뒤에 닫히는 화면이
  /// 지금 커뮤니티 자리에 앞 커뮤니티의 글을 쓰지 않게. 이미 빠진 커뮤니티면 버린다(로그아웃 뒤에 닫히는
  /// 화면이 지운 글을 되살리지 않게).
  void saveDraft(String community, String composerKey, String text) {
    if (!communities.any((c) => c.key == community)) return;
    if (text.isEmpty) {
      final m = _drafts[community];
      m?.remove(composerKey);
      if (m != null && m.isEmpty) _drafts.remove(community);
      return;
    }
    (_drafts[community] ??= {})[composerKey] = text;
  }

  /// 다른 커뮤니티의 열쇠 → 나를 기다리는 것(안 읽은 부름) 수. 지금 커뮤니티는 [inboxUnread] 가 센다.
  ///
  /// **소켓은 지금 커뮤니티 것만 연다**(D5) — 커뮤니티마다 소켓을 쥐면 배터리가 든다. 나머지는
  /// 들어올 때와 [otherPollEvery] 마다 수만 받는다. 값이 없으면 아직 모른다(점을 그리지 않는다).
  final Map<String, int> otherWaiting = {};

  /// 다른 커뮤니티 수를 다시 받는 간격(홈 화면이 이 간격으로 [refreshOtherCounts] 를 부른다).
  final Duration otherPollEvery;

  /// 다른 커뮤니티 하나에 묻는 시한. 한 서버가 답 없이 매달려도 다음 차례를 막지 않는다(security #1056).
  final Duration otherRequestTimeout;

  /// 지금 다른 커뮤니티 수를 받는 중인가. 앞 차례가 안 끝났으면 다음 차례는 건너뛴다 — 매달린 서버가
  /// 있을 때 60초마다 차례가 쌓이지 않게(security #1056).
  bool _countingOthers = false;

  /// 다른 커뮤니티 중 하나라도 기다리는 것이 있나 — 머리 타일의 점.
  bool get othersWaiting => otherWaiting.values.any((n) => n > 0);

  StoredCommunity? get activeCommunity {
    for (final c in communities) {
      if (c.key == activeKey) return c;
    }
    return null;
  }

  ApiClient? _api;
  WsClient? _ws;

  /// 서버와의 직접 연결. 없으면(시험·라이브러리를 넣지 않은 빌드) https 만 쓴다.
  final DirectSetup? _directSetup;
  DirectLink? _direct;
  bool _hidden = false;

  /// 지금 커뮤니티의 클라이언트. 직접 길이 있으면 그리로, 없으면 https 로 보낸다.
  ApiClient _activeClient(String url, String? token) => _directSetup == null
      ? _apiFactory(url, token)
      : ApiClient(baseUrl: url, token: token, httpClient: DirectFirstClient(baseUrl: url, route: () => _direct?.route));

  void _startDirect() {
    final c = activeCommunity;
    if (c == null || c.isExpired || _direct != null) return;
    _direct = _directSetup?.link(c.baseUrl, c.key, _apiFactory(c.baseUrl, c.token), (_) {
      // 길이 바뀌면 소켓도 옮긴다. 옮기는 사이의 이벤트는 다시 붙은 뒤 읽는다.
      _missedEvents = true;
      _ws?.hop();
    });
    if (!_hidden) _direct?.resume();
  }

  void _dropDirect() {
    final d = _direct;
    _direct = null;
    d?.dispose();
  }

  /// 앱이 뒤로 갔다 — 직접 연결을 바로 닫는다.
  void onHidden() {
    _hidden = true;
    _direct?.pause();
  }

  /// 앱이 돌아왔다 — https 로 시작하고, 뒤에서 다시 붙는다.
  ///
  /// 소켓을 세우던 중에 앱이 멈췄으면 그 시도는 버린다. 손에 든 티켓은 낡았고, 멈춘 사이 끊긴 요청의 답은 영영 안 올 수 있다.
  void onShown() {
    _hidden = false;
    if (_ws?.isOpen == false && connection != SocketState.dead) {
      _missedEvents = true;
      reconnectNow();
    }
    // 뒤에 있던 사이 일하는 에이전트가 바뀌었을 수 있다.
    if (phase == AppPhase.ready) unawaited(loadAgentActivity());
    _direct?.resume();
  }

  final List<ChannelRow> channels = [];
  final Map<String, AccountView> accounts = {};

  /// 나를 부른 것들(새것 먼저). 서버가 준 순서를 뒤집지 않는다.
  final List<InboxEntry> inbox = [];

  /// 아직 안 본 부름(멘션·DM·답글 등)의 수 — 앱 아이콘 배지(푸시)가 읽는다.
  int get inboxUnread => inbox.where((e) => e.isUnread).length;

  /// 채널 id → 읽음 위치와 안 읽은 수. **서버가 센다** — 클라이언트가 세면 열지 않은
  /// 채널에서 틀린다.
  final Map<String, ReadState> reads = {};

  /// 채널 id → 내 선호(즐겨찾기·섹션·치움). 홈 목록이 이것으로 묶인다(S5b). 옛 서버·실패면 비어
  /// 있고, 그때 홈은 지금처럼 이름순 한 묶음이다.
  final Map<String, ChannelPref> channelPrefs = {};

  /// 내 섹션(position 순, 빈 섹션 포함). null 이면 옛 서버(0.4.140 전) — 홈은 [ChannelPref.section]
  /// 이름으로 묶고 섹션 옮기기를 내지 않는다.
  List<ChannelSection>? sections;

  /// 홈에서 접어 둔 묶음(섹션 키). 이 기기·이 세션만 기억한다 — 즐겨찾기·채널 묶음과 옛 서버의 이름 섹션.
  /// 서버 섹션의 접힘은 [ChannelSection.collapsed] 가 정본이다(데스크톱과 같게).
  final Set<String> collapsedSections = {};

  /// 이 묶음이 접혀 있는가. 서버 섹션(`sid:<id>`)이면 서버 값, 아니면 이 기기 값.
  bool isSectionCollapsed(String key) {
    if (key.startsWith('sid:')) {
      final id = key.substring(4);
      return sections?.any((x) => x.id == id && x.collapsed) ?? false;
    }
    return collapsedSections.contains(key);
  }

  /// 이 채널에 아직 안 본 부름(멘션·답글·DM)이 있는가 — 접힌 섹션에도 그 줄은 남는다(D4).
  /// 모바일에는 채널별 멘션 수가 없어서 인박스의 안 읽은 부름으로 가른다.
  bool hasUnreadCallIn(String channelId) => inbox.any((e) => e.isUnread && e.channelId == channelId);

  /// 홈을 「새로 온 것」(안 읽은 채널)만으로 좁혔는가 — 바로가기 카드(S5c)가 켜고 끈다. 세션 동안만.
  bool homeUnreadOnly = false;

  void toggleHomeUnreadOnly() {
    homeUnreadOnly = !homeUnreadOnly;
    notifyListeners();
  }

  /// 지금 DM 을 여는 중인 상대들.
  final Set<String> _openingDm = {};

  /// 그 사람과의 DM 을 열거나 만들고 id 를 준다. 목록에 없던 DM 이면 더한다(이름은 상대로).
  ///
  /// `null` 이면 **아무것도 하지 마라**는 뜻이다. 둘 중 하나다.
  /// - 같은 사람에게 여는 중이다 — 거듭 누르기(designer ③). 서버는 찾기와 만들기가 한 트랜잭션이
  ///   아니라 동시에 두 번 오면 같은 짝 DM 이 둘 생길 수 있다(security L2).
  /// - 기다리는 사이 커뮤니티가 바뀌었다(security L1) — 옛 커뮤니티의 DM 을 새 커뮤니티 목록에
  ///   붙이고 그리로 밀어 넣으면 안 된다.
  Future<String?> openDmWith(String accountId) async {
    if (!_openingDm.add(accountId)) return null;
    final gen = _generation;
    final key = activeKey;
    final String id;
    try {
      id = await _api!.openDm([accountId]);
    } finally {
      _openingDm.remove(accountId);
    }
    if (gen != _generation || key != activeKey) return null;
    if (!channels.any((c) => c.id == id)) {
      final myId = me?.id ?? '';
      final row = ChannelRow(id: id, name: '', isPrivate: true, isDm: true, topic: null, memberIds: [myId, accountId]);
      channels.add(row.withName(dmTitle(row, myId)));
      notifyListeners();
    }
    return id;
  }

  /// 채널 명단 캐시(`GET /channels/:id/members`). 멤버 이벤트가 오면 그 채널 것을 버린다.
  final Map<String, List<ChannelMember>> channelMembers = {};

  /// 채널 행을 넣거나 바꾼다. DM 은 건드리지 않는다 — DM 이름은 상대로 짓고 `channel.*` 이벤트로 오지 않는다.
  void _upsertChannel(ChannelRow row) {
    if (row.isDm) return;
    final i = channels.indexWhere((c) => c.id == row.id);
    if (i >= 0) {
      channels[i] = row;
    } else {
      channels.add(row);
    }
    notifyListeners();
  }

  /// 채널 만들기 — 만든 뒤 [memberIds] 를 차례로 넣는다(서버에 「만들며 넣기」가 없다, 데스크톱 초대와 같은 길).
  /// 채널은 만들어졌는데 몇 명이 실패하면 그 id 들을 돌려준다 — 채널을 되돌리지 않는다(화면이 알린다).
  /// 기다리는 사이 커뮤니티가 바뀌었으면 옛 커뮤니티 채널을 새 목록에 붙이지 않는다(`openDmWith` 와 같은 규칙).
  Future<({ChannelRow channel, List<String> failedMemberIds})?> createChannel({
    required String name,
    String? topic,
    required bool isPrivate,
    List<String> memberIds = const [],
  }) async {
    final api = _api!;
    final gen = _generation;
    final row = await api.createChannel(name: name, topic: topic, isPrivate: isPrivate);
    if (gen != _generation) return null;
    _upsertChannel(row);
    final failed = <String>[];
    for (final id in memberIds) {
      if (id == me?.id) continue;
      try {
        channelMembers[row.id] = await api.addChannelMember(row.id, id);
      } on Object {
        failed.add(id);
      }
      if (gen != _generation) return null;
    }
    return (channel: row, failedMemberIds: failed);
  }

  /// 이름·주제·보관을 고친다. 바뀐 것만 넘긴다(호출부 몫). 응답 행으로 목록을 바로 고친다 — 이벤트가 늦어도.
  Future<void> updateChannel(String id, {String? name, String? topic, bool? archived}) async {
    final gen = _generation;
    final row = await _api!.updateChannel(id, name: name, topic: topic, archived: archived);
    if (gen != _generation) return;
    _upsertChannel(row);
  }

  Future<List<ChannelMember>> loadChannelMembers(String channelId) async {
    final gen = _generation;
    final list = await _api!.channelMembers(channelId);
    if (gen == _generation) {
      channelMembers[channelId] = list;
      notifyListeners();
    }
    return list;
  }

  Future<void> addChannelMember(String channelId, String accountId) async {
    final gen = _generation;
    final list = await _api!.addChannelMember(channelId, accountId);
    if (gen != _generation) return;
    channelMembers[channelId] = list;
    notifyListeners();
  }

  /// 멤버 빼기 — 나 자신이면 나가기다. 목록에서 채널이 빠지는지는 서버가 `channel.deleted` 로 알린다
  /// (비공개 채널만 빠진다 — 공개 채널은 멤버가 아니어도 목록에 있다).
  Future<void> removeChannelMember(String channelId, String accountId) async {
    final gen = _generation;
    await _api!.removeChannelMember(channelId, accountId);
    if (gen != _generation) return;
    final cached = channelMembers[channelId];
    if (cached != null) channelMembers[channelId] = cached.where((m) => m.accountId != accountId).toList();
    notifyListeners();
  }

  /// 목록에 없는 채널이 DM 인지 알아야 할 때(알림으로 막 생긴 DM 이 들어왔다) `GET /dms` 를 다시 받아
  /// 새 DM 을 목록에 붙인다. 알림에는 채널 종류가 실려 오지 않는다 — 목록을 다시 받는 것이 유일한 근거다.
  /// 이미 있는 채널이면 묻지 않는다. 못 받으면 조용히 그대로 둔다(그 채널은 홈 탭에 열린다, 전과 같다).
  static const dmsRefreshTimeout = Duration(seconds: 2);

  Future<void> refreshDmsFor(String channelId) async {
    if (channels.any((c) => c.id == channelId)) return;
    final gen = _generation;
    final api = _api;
    if (api == null) return;
    final List<ChannelRow> rows;
    try {
      // 2초 넘게 걸리면 기다리지 않는다(designer #1371 n2-1) — 알림을 누르고 아무것도 안 열린 채 있으면
      // 사람은 알림이 안 먹혔다고 본다. 넘기면 아래 catch 로 빠져 전처럼 홈 탭에 연다.
      rows = await api.dms().timeout(dmsRefreshTimeout);
    } on Object {
      return;
    }
    // 기다리는 사이 커뮤니티가 바뀌었다 — 옛 커뮤니티의 DM 을 새 목록에 붙이지 않는다.
    if (gen != _generation) return;
    final myId = me?.id ?? '';
    var added = false;
    for (final d in rows) {
      if (channels.any((c) => c.id == d.id)) continue;
      channels.add(d.withName(dmTitle(d, myId)));
      added = true;
    }
    if (added) notifyListeners();
  }

  /// 이 기기에서 이번에 만든 섹션 id. 빈 섹션 안내(「채널을 길게 눌러…」)는 여기 든 섹션에만 선다(designer n7) —
  /// 서버에서 받아 온 빈 섹션마다 안내가 서면 빈 섹션이 많을 때 시끄럽다. 저장하지 않으니 앱을 다시 열면 사라진다.
  final Set<String> freshSections = {};

  void toggleSection(String key) {
    if (key.startsWith('sid:')) {
      final id = key.substring(4);
      final cur = sections?.where((x) => x.id == id).firstOrNull;
      if (cur != null) unawaited(setServerSectionCollapsed(id, !cur.collapsed));
      return;
    }
    if (!collapsedSections.remove(key)) collapsedSections.add(key);
    notifyListeners();
  }

  /// 서버 섹션 접힘을 [collapsed] 로 **정해** 쓴다 — 먼저 그리고(낙관적) 서버에 적는다. 실패하면 되돌린다.
  /// 이미 그 값이면 아무것도 보내지 않는다. 뒤집기가 아니라 정하기인 이유: 옮기기의 「펼침」 이 뒤집기면
  /// 그새 펼쳐진 섹션을 도로 접을 수 있다(security 참고).
  Future<void> setServerSectionCollapsed(String id, bool collapsed) async {
    final list = sections;
    final i = list?.indexWhere((x) => x.id == id) ?? -1;
    if (list == null || i < 0 || list[i].collapsed == collapsed) return;
    sections = [...list]..[i] = list[i].withCollapsed(collapsed);
    notifyListeners();
    try {
      await _api!.setSectionCollapsed(id, collapsed);
    } on Object {
      final now = sections;
      final j = now?.indexWhere((x) => x.id == id) ?? -1;
      if (now == null || j < 0) return;
      sections = [...now]..[j] = now[j].withCollapsed(!collapsed);
      notifyListeners();
    }
  }

  /// 채널을 섹션으로 옮긴다(null 이면 섹션에서 빼기 → 「채널」). 먼저 그리고 서버에 적는다.
  /// 실패하면 원래 자리로 되돌리고 던진다 — 부른 쪽이 알린다.
  Future<void> moveChannelToSection(String channelId, String? sectionId) async {
    final before = channelPrefs[channelId];
    final name = sectionId == null ? null : sections?.where((x) => x.id == sectionId).firstOrNull?.name;
    channelPrefs[channelId] = (before ??
            ChannelPref(channelId: channelId, starred: false, section: null, sortOrder: null, hidden: false))
        .withSection(sectionId, name);
    // 접힌 섹션으로 옮기면 펼친다(designer s2) — 아니면 옮긴 채널이 목록에서 말없이 사라진다.
    if (sectionId != null) unawaited(setServerSectionCollapsed(sectionId, false));
    notifyListeners();
    try {
      await _api!.setChannelSection(channelId, sectionId);
    } on Object {
      if (before == null) {
        channelPrefs.remove(channelId);
      } else {
        channelPrefs[channelId] = before;
      }
      notifyListeners();
      rethrow;
    }
  }

  /// 새 섹션을 만들면서 그 채널을 넣는다(채널 시트의 「새 섹션…」). 같은 이름이 있으면 서버가 409 로 막는다.
  Future<void> createSectionWith(String name, String channelId) async {
    final created = await _api!.createSection(name, channelIds: [channelId]);
    freshSections.add(created.id);
    sections = [...?sections, created]..sort((a, b) => a.position.compareTo(b.position));
    final before = channelPrefs[channelId];
    channelPrefs[channelId] = (before ??
            ChannelPref(channelId: channelId, starred: false, section: null, sortOrder: null, hidden: false))
        .withSection(created.id, created.name);
    notifyListeners();
  }

  /// 채널 id → 그 채널에서 읽어 둔 메시지(오름차순, `seq` 로 유일).
  final Map<String, List<MessageRow>> messages = {};

  /// 지금 열려 있는 채널. 소켓 이벤트를 받아도 **열지 않은 채널은 쌓지 않는다** —
  /// 안 본 채널까지 메모리에 들고 있을 이유가 없다(읽지 않은 수는 서버가 센다).
  String? openChannelId;

  /// 채널 id → 그 채널을 읽는 상태. 없으면 아직 연 적이 없다.
  final Map<String, LoadState> channelLoad = {};

  /// 채널 id → 서버에 더 오래된 메시지가 남아 있는가(첫 페이지의 `hasMore`, 이전 페이지마다 갱신).
  final Map<String, bool> channelHasMore = {};

  /// 채널 id → 이전 페이지를 받는 중인가. 두 번 겹쳐 받지 않는다.
  final Set<String> loadingOlder = {};

  /// 채널 id → 이전 페이지를 못 받았다. 이 채널은 **스크롤로는 다시 부르지 않는다** — 화면이
  /// "다시 시도" 줄을 세우고, 사람이 누를 때만 [retryOlder] 로 다시 간다. 스크롤마다 다시 부르면
  /// 서버가 아플 때 요청이 거듭 간다(security #996).
  final Set<String> olderFailed = {};

  /// 스레드 루트 id → 서버에 더 오래된 답글이 남았는가(스레드 응답의 `hasMore`). 옛 서버는 늘
  /// `false` 를 주므로 그때는 지금처럼 최신 100 줄만 보인다.
  final Map<String, bool> threadHasMore = {};

  /// 스레드 루트 id → 옛 답글을 받는 중. 겹쳐 받지 않는다.
  final Set<String> loadingOlderThread = {};

  /// 스레드 루트 id → **최신 답글이 빠져 있다**(2026-10-06, #1191 후속 d1). 링크·찾기로 옛 답글의 창을
  /// 받았는데 창이 꽉 차서(limit 만큼) 그 뒤의 답글이 더 있을 수 있고, 손에 든 최신 쪽과도 맞닿지 않은
  /// 상태다. 화면은 창 아래에 「최신 답글로 ↓」 띠를 세운다 — 없으면 스레드가 거기서 끝난 것처럼 보인다.
  /// 최신 페이지를 받으면([jumpToLatestReplies]·[catchUp]·창 없는 [openThread]) 지운다.
  final Set<String> threadTailMissing = {};

  /// 스레드 루트 id → 「최신 답글로 ↓」를 눌러 최신 페이지를 **받는 중**(designer m1). 띠는 스피너로 바뀌고
  /// 다시 눌리지 않는다. 겹쳐 부르면 한 번만 간다.
  final Set<String> jumpingToLatest = {};

  /// 스레드 루트 id → 「최신 답글로 ↓」가 **실패했다**(designer m2). 띠가 「못 불러왔다 · 다시 시도」로
  /// 바뀐다. 다시 눌러 성공하거나 최신 페이지가 어떤 길로든 들어오면 지운다.
  final Set<String> latestJumpFailed = {};

  /// 스레드 루트 id → 띠가 선 동안([threadTailMissing]) **소켓으로 온 새 답글의 id**. 옛 창 끝에 이어 붙이면 그
  /// 사이 답글이 빠진 채 새 답글이 서므로 붙이지 않고 여기에 적는다 — 띠가 「최신 답글로 ↓ · 새 답글 n개」로
  /// 알린다. **수가 아니라 id 집합**인 이유: 같은 글이 두 번 오는 것이 정상 경로다(내 답글은 POST 응답과
  /// 소켓으로, 재연결 직후는 겹쳐서, 수정은 같은 길로) — 수만 올리면 두 번 센다. 최신 페이지를 받으면
  /// ([_storeThreadPage]) 그 안에 들어 있으므로 지운다.
  final Map<String, Set<String>> threadTailNew = {};

  /// 띠가 선 채로 **내가 보낸** 답글의 id(POST 응답에서 적는다). [threadTailNew] 에 세지 않고, 그 뒤 소켓으로
  /// 다시 와도 세지 않는다 — "새 답글 n개" 는 남이 말한 수다. m3 가 최신으로 옮기기에 실패했을 때만 생기는
  /// 자리이고, 띠가 「다시 시도」로 남아 있어 거기서 최신으로 가면 내 글이 보인다.
  final Set<String> _ownTailSent = {};

  /// 스레드 루트 id → 옛 답글을 못 받았다. 채널의 [olderFailed] 와 같이 스크롤로는 다시 부르지
  /// 않고 "다시 시도" 를 누를 때만 간다.
  final Set<String> olderThreadFailed = {};

  /// 세션 세대. 로그인·로그아웃·다시 들어오기마다 올린다. 받는 데 걸린 사이에 계정이 바뀌면
  /// **그 응답을 버린다** — 안 버리면 옛 계정의 말이 새 계정 화면에 섞인다(security #996).
  int _generation = 0;

  /// 지금 세대. 화면이 쥐고 있다가 늦게 눌린 동작(토스트의 되돌리기)이 다른 계정에 가지 않게 대 본다.
  int get sessionGeneration => _generation;

  /// 스레드 루트 id → 그 스레드를 읽는 상태.
  final Map<String, LoadState> threadLoad = {};

  /// 인박스를 읽는 상태.
  LoadState inboxLoad = LoadState.loading;

  /// 못 읽은 까닭. 열쇠는 채널 id · 스레드 루트 id · `'inbox'` 다.
  final Map<String, LoadFailure> failures = {};

  /// 작성칸 키(채널 id 또는 스레드 루트 id) → 보내지 못한 말들(오래된 것 먼저).
  final Map<String, List<FailedSend>> failedSends = {};

  /// 작성칸 키(채널 id 또는 스레드 루트 id) → 고정 멘션(**계정 id**, 부른 순서).
  ///
  /// 한 번 부른 상대는 그 작성칸의 다음 줄부터 저절로 불린다(`lib/mention/sticky.dart`).
  /// 화면(`State`)이 아니라 여기 두는 이유: 스레드 화면은 나가면 통째로 버려진다 — 거기 두면
  /// 스레드를 한 번 나갔다 오는 것만으로 칩이 사라지고, 사람은 부르던 줄 알고 보낸 글이
  /// 아무도 깨우지 않는다(데스크탑 #706 이 겪은 것). 앱을 껐다 켜면 비는 것은 작성칸 글과 같다.
  final Map<String, List<String>> stickyMentions = {};

  /// 이 작성칸이 지금 부를 고정 상대. 비활성·지워진 계정과 나는 뺀다(저장본은 그대로 둔다).
  List<AccountView> stickyAccounts(String key) =>
      liveStickyAccounts(stickyMentions[key] ?? const [], accounts, myId: me?.id);

  /// 방금 보낸 글([typed] — 사람이 친 글)에서 새로 부른 상대를 고정에 더한다.
  void keepStickyMentions(String key, String typed) {
    final cur = stickyMentions[key] ?? const <String>[];
    final next = keepMentioned(cur, typed, accounts.values, myId: me?.id);
    if (identical(next, cur)) return;
    stickyMentions[key] = next;
    notifyListeners();
  }

  /// "이 채널의 에이전트"(`available`) 칩을 눌렀다 — 그 상대를 고정한다. 그때부터는 사람이
  /// `@` 로 부른 것과 구분되지 않는다(데스크탑 `callChannelAgent` 와 같다: 부른 것은 사람이다).
  void pinStickyMention(String key, String accountId) {
    final cur = stickyMentions[key] ?? const <String>[];
    if (cur.contains(accountId)) return;
    stickyMentions[key] = [...cur, accountId];
    notifyListeners();
  }

  // ── 채널 자동 멘션(#173) ───────────────────────────────────────────────

  /// 채널 id → 자동 멘션 행. 키가 없으면 아직 못 받았다(그동안은 자동 멘션 없이 보낸다).
  final Map<String, List<ChannelAutoMention>> channelAutoMentions = {};

  /// 작성칸 키 → **이번 글에서만** 뺀 자동 멘션(계정 id). 보내면 비운다 — 다음 글에는 다시 붙는다.
  /// 설정을 지우는 것이 아니다: 설정은 admin 의 것이고, 사람에게 필요한 것은 "이 한 줄은 안 부르기"다.
  final Map<String, Set<String>> autoSkipped = {};

  /// 자동 멘션을 읽는다. 바뀌어도 소켓 이벤트가 없으므로 **채널을 열 때마다** 다시 읽는다(데스크탑도
  /// 채널을 열 때 읽는다). 실패는 삼킨다 — 칩이 안 설 뿐 작성칸은 돈다.
  Future<void> loadChannelAutoMentions(String channelId) async {
    try {
      channelAutoMentions[channelId] = await _api!.channelAutoMentions(channelId);
      notifyListeners();
    } on Object {
      // 끊김·권한. 앞에 받은 것이 있으면 그대로 둔다.
    }
  }

  /// 지금 깨울 수 있는 자동 멘션 상대. 비활성·지워진 계정과 나는 뺀다 — 깨어나지 못하는 상대를 매
  /// 줄에 붙이면 죽은 handle 만 남는다(데스크탑 `liveAutoRows`).
  List<AccountView> _liveAuto(String channelId, {required bool always}) => [
        for (final r in channelAutoMentions[channelId] ?? const <ChannelAutoMention>[])
          if (r.isAlways == always)
            if (accounts[r.agentAccountId] case final a? when !a.isDisabled && a.id != me?.id) a,
      ];

  /// 이 작성칸의 글에 실제로 붙을 자동 멘션(`always` 에서 이번만 뺀 것을 제한 것).
  List<AccountView> autoAccounts(String channelId, String key) {
    final skipped = autoSkipped[key] ?? const <String>{};
    return [for (final a in _liveAuto(channelId, always: true)) if (!skipped.contains(a.id)) a];
  }

  /// 이 작성칸의 고정 칩. **자동 멘션(`always`) 상대는 뺀다** — 같은 상대에 칩이 둘 서면 × 하나로
  /// 어느 쪽이 빠지는지 알 수 없다. 자동 칩이 그 자리를 대신한다(데스크탑 `sticky` 와 같다).
  /// 이번만 뺀 자동 상대도 고정 칩으로 되살아나지 않는다 — 되살아나면 × 가 듣지 않는 것처럼 보인다.
  List<AccountView> composerSticky(String channelId, String key) {
    final auto = {for (final a in _liveAuto(channelId, always: true)) a.id};
    return [for (final a in stickyAccounts(key)) if (!auto.contains(a.id)) a];
  }

  /// "이 채널의 에이전트"(`available`) 중 아직 부르고 있지 않은 상대 — 누르면 고정된다.
  List<AccountView> availableAccounts(String channelId, String key) {
    final stuck = {for (final a in stickyAccounts(key)) a.id};
    return [for (final a in _liveAuto(channelId, always: false)) if (!stuck.contains(a.id)) a];
  }

  /// 보낼 때 본문 앞에 붙일 handle — 자동이 먼저, 고정이 뒤(데스크탑 `[...autoActive, ...sticky]`).
  List<String> composerPrefix(String channelId, String key) => [
        for (final a in [...autoAccounts(channelId, key), ...composerSticky(channelId, key)])
          a.handle.toLowerCase(),
      ];

  /// 자동 칩의 × — 이번 글에서만 뺀다.
  void skipAutoOnce(String key, String accountId) {
    (autoSkipped[key] ??= <String>{}).add(accountId);
    notifyListeners();
  }

  /// 보냈다 — 이번만 뺀 자동 멘션은 이 글로 끝이다.
  void clearAutoSkips(String key) {
    if (autoSkipped.remove(key) != null) notifyListeners();
  }

  /// 칩의 × — 이 상대를 그만 부른다.
  void dropStickyMention(String key, String accountId) {
    final cur = stickyMentions[key];
    if (cur == null || !cur.contains(accountId)) return;
    final next = cur.where((id) => id != accountId).toList(growable: false);
    if (next.isEmpty) {
      stickyMentions.remove(key);
    } else {
      stickyMentions[key] = next;
    }
    notifyListeners();
  }
  int _localSeq = 0;

  ApiClient? get api => _api;

  /// 본문 속 `harkroom://message/<id>` 칩의 미리보기. 세션(서버·로그인)마다 비운다([_resetSession]).
  late final RefPreviewCache messagePreviews = RefPreviewCache((ids) {
    final api = _api;
    if (api == null) return Future.error(StateError('서버 주소가 없다'));
    return api.messagePreviews(ids);
  });

  /// 미리보기·스레드 제목 캐시를 채운 계정. 다른 계정으로 로그인하면 비운다([_signInWith]). 캐시를 비우는
  /// [_resetSession] 이 함께 내린다 — `switchTo`·`boot` 로 들어간 계정은 여기 남지 않으므로, 표지만 남으면
  /// 그 뒤 앞 계정으로 다시 로그인할 때 캐시를 안 비운다(security r2).
  String? _previewsAccountId;

  /// 본문 속 첨부 id 의 `📎 파일명` 칩 요약.
  late final RefPreviewCache attachmentPreviews = RefPreviewCache((ids) {
    final api = _api;
    if (api == null) return Future.error(StateError('서버 주소가 없다'));
    return api.attachmentsMeta(ids);
  });

  /// 에이전트 탭의 스레드 이름에 쓰는 첫 글. 세션마다 비운다([_resetSession]).
  late final ThreadRootCache agentThreadRoots = ThreadRootCache((id) {
    final api = _api;
    if (api == null) return Future.error(StateError('서버 주소가 없다'));
    return api.message(id);
  });

  /// 작성자 id 를 이름으로 푼다. **모르는 id 는 id 를 그대로 보여 준다** — 빈칸을 두면
  /// 말풍선에 작성자가 없어지고, 사람은 누가 말했는지 알 수 없다.
  String displayNameOf(String accountId) =>
      accounts[accountId]?.displayName ?? accounts[accountId]?.handle ?? accountId;

  // ── 부팅 ──────────────────────────────────────────────────────────────

  Future<void> boot() async {
    final stored = await _sessions.load();
    communities = stored?.communities ?? const [];
    final current = stored?.current;
    activeKey = current?.key;
    if (current == null || current.isExpired) {
      phase = current != null ? AppPhase.needsLogin : AppPhase.needsServer;
      baseUrl = current?.baseUrl;
      _api = current == null ? null : _apiFactory(current.baseUrl, null);
      notifyListeners();
      return;
    }
    baseUrl = current.baseUrl;
    _api = _activeClient(current.baseUrl, current.token);
    await _enter();
  }

  /// 닿지 못해 멈춘 부팅을 다시 해 본다.
  Future<void> retryBoot() async {
    if (_api == null) return;
    phase = AppPhase.booting;
    notifyListeners();
    await _enter();
  }

  /// 연결 화면이 주소를 확정했다. 아직 로그인은 아니다.
  void setServer(String url) {
    baseUrl = url;
    _api = _apiFactory(url, null);
    messagePreviews.clear();
    attachmentPreviews.clear();
    phase = AppPhase.needsLogin;
    notifyListeners();
  }

  /// 로그인하고 세션을 보관한다.
  ///
  /// 보관에 실패해도 **로그인을 막지 않는다** — 이번 실행은 메모리의 토큰으로 돈다.
  /// 대신 [noticeKey] 로 사람에게 말한다: 다음 기동에 다시 로그인해야 한다는 것을
  /// 그때 가서 이유 없이 겪게 두지 않는다.
  Future<void> login(String loginId, String password) async {
    final api = _api;
    if (api == null || baseUrl == null) throw StateError('서버 주소가 없다');
    await _signInWith(await api.login(loginId, password));
  }

  /// 관리자가 발급한 재설정 코드로 비밀번호를 바꾸고 곧바로 들어간다(스레드 a6017542, 서버 #1409).
  /// 서버가 0.4.122 보다 옛 판이면 라우트를 부르지 않고 [ResetUnsupported] 를 던진다 — 옛 서버의 404 가
  /// 「코드가 틀렸다」로 읽히지 않게.
  Future<void> resetPasswordWithCode(String loginId, String code, String newPassword) async {
    final api = _api;
    if (api == null || baseUrl == null) throw StateError('서버 주소가 없다');
    final version = await api.serverVersion().catchError((Object _) => null);
    if (version != null && !versionAtLeast(version, passwordResetSince)) throw const ResetUnsupported();
    await _signInWith(await api.resetPasswordWithCode(loginId, code, newPassword));
  }

  /// 내게 발급된 재설정 코드 알림(R7). 전부 들고 있고, 화면이 전부 그린다.
  List<PasswordResetNotice> passwordResetNotices = const [];

  Future<void> _loadPasswordResetNotices() async {
    final api = _api;
    if (api == null) return;
    try {
      passwordResetNotices = await api.passwordResetNotices();
    } on Object {
      // 옛 서버(404)·일시 실패 — 띠를 안 그릴 이유일 뿐이다.
      passwordResetNotices = const [];
    }
    notifyListeners();
  }

  /// [ids] 는 **화면에 보인 것만**(security #1410 F1). 그 사이 새로 온 알림은 남는다.
  Future<void> ackPasswordResetNotices(List<String> ids) async {
    passwordResetNotices = passwordResetNotices.where((n) => !ids.contains(n.id)).toList(growable: false);
    notifyListeners();
    try {
      await _api?.ackPasswordResetNotices(ids);
    } on Object {
      // 못 내렸으면 다음 기동에 다시 보인다 — 숨긴 것을 되살리지는 않는다.
    }
  }

  Future<void> _signInWith(String token) async {
    final api = _api!;
    api.token = token;
    final who = await api.me();
    // 토큰이 끊겨 로그인 화면으로 온 길은 [_resetSession] 을 거치지 않는다 — 같은 서버에 **다른 계정**으로
    // 들어오면 앞 계정이 보던 미리보기가 남는다(security r1). 계정이 바뀌면 비운다.
    if (_previewsAccountId != who.id) {
      messagePreviews.clear();
      attachmentPreviews.clear();
      agentThreadRoots.clear();
      _clearUsage();
    }
    _previewsAccountId = who.id;

    final c = await _remember(StoredCommunity(
      accountId: who.id,
      baseUrl: baseUrl!,
      token: token,
      handle: who.handle,
    ));
    activeKey = c.key;
    me = who;
    await _enter();
  }

  /// 커뮤니티 하나를 보관소와 [communities] 에 넣는다. 같은 열쇠(origin + 계정 id)면 **제자리에서**
  /// 갱신한다(designer 판정 4 — 다시 로그인할 때마다 행이 늘면 사람은 어느 것이 산 것인지 모른다).
  /// origin 이 다르면 계정 id 가 같아도 새 행이다(security F1 — 서버가 대는 id 로 남의 행을 차지하지 못하게).
  ///
  /// 보관에 실패해도 이번 실행의 목록에는 넣는다 — 전환이 메모리의 토큰으로 돈다.
  Future<StoredCommunity> _remember(StoredCommunity community) async {
    final idx = communities.indexWhere((c) => c.key == community.key);
    final merged = idx >= 0 && community.label == null
        ? community.copyWith(label: communities[idx].label)
        : community;
    final next = [...communities];
    if (idx >= 0) {
      next[idx] = merged;
    } else {
      next.add(merged);
    }
    communities = next;
    try {
      await _sessions.upsert(merged);
    } on SessionSaveFailure {
      noticeKey = 'noticeSessionNotSaved';
    }
    return merged;
  }

  // ── 여러 커뮤니티 ──────────────────────────────────────────────────────

  /// 커뮤니티를 하나 더 로그인한다. **지금 커뮤니티는 건드리지 않는다** — 옮기는 것은
  /// 부르는 쪽이 [switchTo] 로 한다(추가 화면이 닫힌 뒤에). 실패는 그대로 던진다 — 추가
  /// 화면이 그 자리에서 사유를 보인다.
  ///
  /// 같은 계정이면 새 행을 만들지 않고 그 행을 갱신한다(만료된 커뮤니티의 「다시 로그인」도 이 길이다).
  Future<StoredCommunity> addCommunity(String url, String loginId, String password) async {
    final api = _apiFactory(url, null);
    final token = await api.login(loginId, password);
    api.token = token;
    final who = await api.me();
    final c = await _remember(StoredCommunity(
      accountId: who.id,
      baseUrl: url,
      token: token,
      handle: who.handle,
    ));
    notifyListeners();
    return c;
  }

  /// 다른 커뮤니티로 옮긴다. API·소켓을 바꾸고 그 커뮤니티의 목록을 새로 읽는다.
  ///
  /// 옮기면 지금 커뮤니티의 화면 상태(읽어 둔 메시지·못 보낸 말·고정 멘션)는 **버린다** — 다른
  /// 계정 이름으로 가면 안 된다는 로그아웃의 판단과 같다. 토큰은 남으므로 돌아오면 다시 읽는다.
  ///
  /// 들어가면 `true`. 만료된 커뮤니티면 아무것도 바꾸지 않고 `false` — 부르는 쪽이 다시 로그인을 띄운다.
  Future<bool> switchTo(String key) async {
    final target = communities.where((c) => c.key == key).firstOrNull;
    if (target == null || target.isExpired) return false;
    if (key == activeKey && phase == AppPhase.ready) return true;
    _generation++;
    _dropSocket();
    _generation++;
    _resetSession();
    activeKey = target.key;
    otherWaiting.remove(target.key);
    baseUrl = target.baseUrl;
    _api = _activeClient(target.baseUrl, target.token);
    phase = AppPhase.booting;
    notifyListeners();
    try {
      await _sessions.setActive(target.key);
    } on SessionSaveFailure {
      // 다음 기동에 앞 커뮤니티가 열릴 뿐이다 — 옮기기는 막지 않는다.
    }
    await _enter();
    return phase == AppPhase.ready && activeKey == target.key;
  }

  /// 이 기기에서만 쓰는 이름을 붙인다. 빈 글이면 이름을 지운다(호스트명으로 돌아간다).
  Future<void> renameCommunity(String key, String label) async {
    final trimmed = label.trim();
    StoredCommunity change(StoredCommunity c) =>
        trimmed.isEmpty ? c.copyWith(clearLabel: true) : c.copyWith(label: trimmed);
    communities = [
      for (final c in communities) c.key == key ? change(c) : c,
    ];
    notifyListeners();
    try {
      await _sessions.update(key, change);
    } on SessionSaveFailure {
      noticeKey = 'noticeSessionNotSaved';
      notifyListeners();
    }
  }

  /// 그 커뮤니티의 토큰으로 서버에 묻는 클라이언트. 지금 커뮤니티가 아니어도 된다 — 푸시 등록은
  /// 로그인해 둔 커뮤니티마다 따로 한다(`lib/push/push_coordinator.dart`).
  ApiClient apiFor(StoredCommunity community) => _apiFactory(community.baseUrl, community.token);

  /// 응답 시간을 재는 클라이언트. 토큰을 싣지 않는다. 다 쓰면 `close` 한다.
  /// 지금 커뮤니티면 앱이 쓰는 길로 잰다.
  ApiClient responseTimeClient(StoredCommunity community) =>
      community.key == activeKey ? _activeClient(community.baseUrl, null) : _apiFactory(community.baseUrl, null);

  /// 그 커뮤니티 서버의 릴리스 번호(`/healthz`). 모르면 `null`.
  Future<String?> serverVersionOf(StoredCommunity community) async {
    try {
      return await _apiFactory(community.baseUrl, null).serverVersion();
    } on Object {
      return null;
    }
  }

  /// 목록을 채우고 소켓을 연다.
  Future<void> _enter() async {
    final gen = ++_generation;
    final api = _api!;
    try {
      final who = me ?? await api.me();
      final results = await Future.wait([
        api.channels(),
        api.accounts(),
        api.reads(),
        // 선호는 **못 받아도 들어간다** — 홈이 묶이지 않을 뿐 채널은 다 보인다(옛 서버·일시 실패).
        api.channelPrefsAndSections().catchError(
            (Object _) => (prefs: const <ChannelPref>[], sections: null as List<ChannelSection>?)),
        // DM 도 못 받으면 채널만으로 들어간다 — DM 탭이 빌 뿐이다.
        api.dms().catchError((Object _) => const <ChannelRow>[]),
      ]);
      // 기다리는 사이 로그아웃했거나 다른 계정으로 들어왔다 — 옛 답을 새 세션에 붓지 않는다.
      if (gen != _generation) return;
      final prefsAndSections = results[3] as ({List<ChannelPref> prefs, List<ChannelSection>? sections});
      channelPrefs
        ..clear()
        ..addEntries(prefsAndSections.prefs.map((p) => MapEntry(p.channelId, p)));
      sections = prefsAndSections.sections == null
          ? null
          : ([...prefsAndSections.sections!]..sort((a, b) => a.position.compareTo(b.position)));
      me = who;
      unawaited(_loadPasswordResetNotices());
      channels
        ..clear()
        ..addAll(results[0] as List<ChannelRow>);
      accounts
        ..clear()
        ..addEntries((results[1] as List<AccountView>).map((a) => MapEntry(a.id, a)));
      // DM 은 따로 온다(`GET /channels` 는 standard 만). 이름은 상대들로 짓는다 — 계정 목록을 받은 뒤라야 한다.
      channels.addAll((results[4] as List<ChannelRow>).map((d) => d.withName(dmTitle(d, who.id))));
      reads
        ..clear()
        ..addEntries((results[2] as List<ReadState>).map((r) => MapEntry(r.channelId, r)));
    } on ApiError catch (e) {
      // 옛 세션의 늦은 실패다 — 그 사이 로그아웃하고 다른 계정으로 들어왔으면 **새 계정의 보관본을
      // 지우거나 화면을 내리면 안 된다**(security #1032 🟡).
      if (gen != _generation) return;
      // 토큰이 죽었다. **보관본을 지우고** 로그인으로 돌린다 — 안 지우면 다음 기동에
      // 같은 실패를 반복한다.
      if (e.isCredentialFailure) {
        // **이 커뮤니티만** 만료로 표시한다. 보관본을 통째로 지우면 셋 중 하나가 만료될 때
        // 나머지 둘의 토큰까지 잃는다(designer 판정 1). 행은 남는다 — 「다시 로그인」.
        if (gen != _generation) return;
        await _markExpired(activeKey);
        _api = _apiFactory(baseUrl!, null);
        me = null;
        phase = AppPhase.needsLogin;
        notifyListeners();
        return;
      }
      // 서버가 답은 했지만 실패다(5xx 등). 기다리면 나을 수 있으니 닿지 못한 것과 같이 둔다.
      phase = AppPhase.unreachable;
      notifyListeners();
      return;
    } on Object {
      if (gen != _generation) return;
      // 서버에 닿지 못했다. **던지지 않는다** — 받을 사람이 없어 부팅 화면이 멈춘다.
      phase = AppPhase.unreachable;
      notifyListeners();
      return;
    }
    phase = AppPhase.ready;
    notifyListeners();
    _openSocket();
    // 부팅을 막지 않는다 — 채널 목록이 먼저 서고 받은 것은 뒤따라 온다.
    unawaited(loadInbox());
    unawaited(loadSavedSummary());
    unawaited(loadProviderUsage());
    _startOtherPolling();
  }

  // ── 다른 커뮤니티의 수(D5) ──────────────────────────────────────────────

  /// 들어온 직후 한 번 받는다. 그 뒤 60초마다는 **홈 화면이** 부른다([HomeScreen]) — 시계를 화면
  /// 수명에 묶어야 화면이 없을 때(로그인·부팅 화면) 돌지 않고, 시험에서도 남지 않는다.
  void _startOtherPolling() {
    if (!communities.any((c) => c.key != activeKey && !c.isExpired)) return;
    unawaited(refreshOtherCounts());
  }

  /// 다른 커뮤니티마다 안 읽은 부름 수만 받는다(`GET /inbox?unread=1`). 그 커뮤니티의 토큰은 그
  /// 커뮤니티 주소로만 간다. 401 이면 그 커뮤니티를 만료로 표시한다 — 전환 시트가 「다시 로그인」을
  /// 미리 보인다. 끊김·5xx 는 앞 수를 그대로 둔다(틀린 0 보다 낡은 수가 낫다).
  Future<void> refreshOtherCounts() async {
    if (phase != AppPhase.ready || _countingOthers) return;
    _countingOthers = true;
    try {
      await _countOthers();
    } finally {
      _countingOthers = false;
    }
  }

  Future<void> _countOthers() async {
    final targets = [
      for (final c in communities)
        if (c.key != activeKey && !c.isExpired) c,
    ];
    final live = {for (final c in communities) c.key};
    otherWaiting.removeWhere((k, _) => !live.contains(k) || k == activeKey);
    for (final c in targets) {
      final api = _apiFactory(c.baseUrl, c.token);
      try {
        final entries = await api.inbox(unreadOnly: true).timeout(otherRequestTimeout);
        // 기다리는 사이 그 커뮤니티로 옮겼거나 뺐다 — 남의 자리에 수를 쓰지 않는다.
        if (c.key == activeKey || !communities.any((x) => x.key == c.key)) continue;
        otherWaiting[c.key] = entries.where((e) => e.isUnread).length;
      } on ApiError catch (e) {
        // 물을 때 쓴 토큰이 **지금도 그 행의 토큰일 때만** 만료로 친다. 그 사이 사람이 다시 로그인해
        // 토큰이 바뀌었으면 늦게 온 401 은 옛 토큰의 것이다 — 새 토큰을 비우면 안 된다(security #1056).
        final now = communities.where((x) => x.key == c.key).firstOrNull;
        if (e.isCredentialFailure && c.key != activeKey && now?.token == c.token) {
          otherWaiting.remove(c.key);
          await _markExpired(c.key);
        }
      } on Object {
        // 다음 차례에 다시 받는다.
      } finally {
        api.close();
      }
    }
    notifyListeners();
  }

  void _openSocket() {
    _startDirect();
    _ws?.close();
    connection = SocketState.connecting;
    _ws = WsClient(
      baseUrl: baseUrl!,
      getTicket: () => _api!.wsTicket(),
      connect: (url) => RealWsConnection.connectBy(_direct?.route, url, _connector),
      onOpen: () {
        connection = SocketState.online;
        notifyListeners();
        // **다시 붙으면 빠진 것을 읽는다.** 끊긴 사이의 이벤트는 서버가 다시 보내 주지
        // 않는다 — 안 읽으면 그 사이의 말이 영영 화면에 없다. 처음 붙을 때는 방금 읽었으므로
        // 하지 않는다. 끊긴 적이 있는지는 [connection] 이 아니라 [_missedEvents] 로 본다 — 띠의
        // 「다시」([reconnectNow])는 상태를 `connecting` 으로 되돌리므로, 상태로 보면 그 길만 따라잡기를 건너뛴다.
        if (_missedEvents) {
          unawaited(loadAgentActivity());
          unawaited(catchUp());
        }
      },
      onDown: (reason) {
        _missedEvents = true;
        // 끊기면 돌고 있는 일의 수를 모른다. 다시 읽을 때까지 앞의 수를 말하지 않는다.
        _activityKnown = false;
        _activityUnknown = true;
        if (reason == WsDownReason.credential) _dropDirect();
        connection =
            reason == WsDownReason.network ? SocketState.reconnecting : SocketState.dead;
        notifyListeners();
      },
      onEvent: applyEvent,
    );
    unawaited(_ws!.start());
  }

  /// 지금 다시 붙어 본다(끊김 띠의 "다시"). 백오프를 기다리지 않는다.
  void reconnectNow() {
    if (phase != AppPhase.ready) return;
    _openSocket();
    notifyListeners();
  }

  /// 끊긴 사이에 빠진 것을 다시 읽는다: 읽어 둔 채널과 열어 둔 스레드는 최신 페이지로 다시,
  /// 그리고 안 읽은 수와 인박스.
  ///
  /// 하나가 실패해도 나머지는 읽는다 — 한 채널 때문에 인박스가 낡은 채로 남으면 안 된다.
  Future<void> catchUp() async {
    final api = _api;
    if (api == null) return;
    final gen = _generation;
    // **한꺼번에 묻는다.** 예전에는 채널 N개·스레드 M개·reads·인박스를 for 문으로 하나씩 기다려
    // N+M+2 왕복이 직렬로 쌓였다 — 왕복 하나가 130~300ms(Cloudflare 해외 PoP 경로)라 열어 둔 것이
    // 열 개면 다시 붙은 뒤 화면이 맞기까지 1.5~3초였다. 각 조회는 서로 다른 자리(채널·스레드·
    // reads)에 쓰므로 어느 것이 먼저 끝나도 결과가 같다. 동시 요청 수는 [catchUpConcurrency] 로 묶는다.
    _missedEvents = false;
    // 끊긴 사이 못 받은 미리보기는 다시 묻는다(designer n3 — 한 번 실패하면 세션 내내 「불러오지 못함」이던 것).
    messagePreviews.retryFailed();
    attachmentPreviews.retryFailed();
    agentThreadRoots.refresh();
    // 못 읽은 채널·스레드. 한 번 더 묻고, 그래도 안 되면 다음에 다시 붙을 때 읽게 표시를 남긴다 —
    // 소켓은 붙어 있어 그 뒤로는 아무도 이 틈을 메우지 않는다.
    final failed = <Future<void> Function()>[];
    Future<void> Function() retried(Future<void> Function() job) => () async {
          try {
            await job();
          } on Object {
            failed.add(job);
          }
        };
    final jobs = <Future<void> Function()>[
      for (final channelId in messages.keys.toList())
        if (channelLoad[channelId] == LoadState.loaded) retried(() => _resyncChannel(api, channelId, gen)),
      for (final rootId in threads.keys.toList())
        if (_channelOfThread(rootId) case final channelId?)
          retried(() async {
            final mark = _liveSeq;
            final page = await api.messages(channelId, thread: rootId, limit: 100);
            if (gen != _generation) return;
            // 최신 페이지로 **통째로 간다**. 밀어 올려 받아 둔 옛 답글은 버리고 `hasMore` 를 다시 세워
            // 다시 밀면 받게 한다 — 남겨 두면 끊긴 사이 지워진 옛 답글이 화면에 남는다(security #1051).
            _storeThreadPage(rootId, page.messages, mark);
            threadHasMore[rootId] = page.hasMore;
          }),
      () async {
        final fresh = await api.reads();
        if (gen != _generation) return;
        reads
          ..clear()
          ..addEntries(fresh.map((r) => MapEntry(r.channelId, r)));
      },
      loadInbox,
      loadSavedSummary,
      if (_usageWatchers > 0) loadProviderUsage,
      if (_usageWatchers > 0) loadKeyUsage,
    ];
    await runLimited(jobs, catchUpConcurrency);
    if (gen != _generation) return;
    if (failed.isNotEmpty) {
      final again = failed.toList();
      failed.clear();
      await runLimited([for (final job in again) retried(job)], catchUpConcurrency);
      if (gen != _generation) return;
      if (failed.isNotEmpty) _missedEvents = true;
    }
    notifyListeners();
  }

  /// 소켓이 끊긴 적이 있고 그 뒤 따라잡기를 아직 끝내지 못했다. 다음에 붙을 때 [catchUp] 이 돈다.
  bool _missedEvents = false;

  /// 다시 붙은 뒤 채널 하나를 맞춘다 — **최신 페이지를 다시 받아 손에 든 줄을 갈아 끼운다.**
  ///
  /// 전에는 손에 든 마지막 줄 뒤(`since`)만 물었다. 그러면 (1) 이미 실린 줄에 끊긴 사이 붙은 반응·
  /// 스레드 상태·답글 수는 영영 오지 않고, (2) 따라잡기보다 먼저 더 새 줄이 실리면(내 글의 응답·다시 붙은
  /// 소켓의 첫 이벤트) 커서가 그 줄로 건너뛰어 사이의 답글까지 빠진다 — 채널 화면에 「답글 n개」 줄과
  /// 이모지가 안 섰다(2026-11-24). 열어 둔 스레드를 통째로 다시 받는 것과 같은 규칙이다.
  ///
  /// 페이지보다 오래된 줄(위로 밀어 받아 둔 것)은 페이지와 맞닿아 있을 때만 남긴다. 사이가 떴으면 버리고
  /// `hasMore` 를 다시 세운다 — 남기면 그 틈을 받았다고 거짓말하게 된다. 페이지가 채널의 전부면(`hasMore`
  /// 거짓) 그보다 오래된 줄은 서버에 없는 줄이다.
  Future<void> _resyncChannel(ApiClient api, String channelId, int gen) async {
    final mark = _liveSeq;
    final page = await api.messages(channelId, limit: channelPageSize);
    if (gen != _generation) return;
    final held = messages[channelId];
    if (held == null || channelLoad[channelId] != LoadState.loaded) return;
    final rows = _pageRows(page.messages, mark);
    final ids = {for (final m in page.messages) m.id};
    final live = _liveAfter(mark, ids, (m) => m.channelId == channelId).toList();
    rows.addAll(live);
    // 페이지를 보낸 뒤 실시간으로 온 답글은 페이지의 루트 답글 수에 없다 — 실시간 쪽이 올려 둔 수를 페이지가
    // 되돌리지 않게 다시 센다. 루트가 그 뒤 실시간으로 바뀌었으면 손에 든 줄을 쓰므로 이미 세어져 있다.
    for (final reply in live) {
      final rootId = reply.threadRootId;
      if (rootId == null || reply.kind == MessageKind.progress || reply.kind == MessageKind.wake) continue;
      if ((_liveTouched[rootId] ?? 0) > mark) continue;
      final at = rows.indexWhere((m) => m.id == rootId);
      if (at >= 0) rows[at] = rows[at].withReplyCount((rows[at].replyCount ?? 0) + 1);
    }
    final pageMin = page.messages.isEmpty ? null : page.messages.map((m) => m.seq).reduce(min);
    final touches = pageMin != null && page.hasMore && held.any((m) => m.seq >= pageMin);
    if (touches) {
      final have = {for (final m in rows) m.id};
      rows.addAll(held.where((m) => m.seq < pageMin && !have.contains(m.id)));
    } else {
      channelHasMore[channelId] = page.hasMore;
      olderFailed.remove(channelId);
    }
    messages[channelId] = rows..sort((a, b) => a.seq.compareTo(b.seq));
  }

  /// 다시 붙은 뒤 따라잡기에서 동시에 내보내는 요청 수 상한. 브라우저의 호스트당 연결 수(6~8)와
  /// 비슷하게 둔다 — 열어 둔 스레드가 수십 개여도 서버에 한꺼번에 몰리지 않게 한다.
  static const catchUpConcurrency = 8;

  String? _channelOfThread(String rootId) {
    for (final entry in messages.entries) {
      for (final m in entry.value) {
        if (m.id == rootId) return entry.key;
      }
    }
    final root = threadRoots[rootId];
    if (root != null) return root.channelId;
    for (final list in threads.values) {
      for (final m in list) {
        if (m.threadRootId == rootId) return m.channelId;
      }
    }
    return null;
  }

  // ── 이벤트 ────────────────────────────────────────────────────────────

  /// 소켓 이벤트를 상태에 반영한다. **모르는 `type` 은 조용히 지나간다** — 서버가 이벤트를
  /// 하나 더하는 날 옛 앱이 죽지 않게. 시험이 이 함수를 직접 부른다.
  @visibleForTesting
  void applyEvent(Map<String, Object?> event) {
    switch (event['type']) {
      case 'message.created':
        final raw = event['message'];
        if (raw is! Map) return;
        _upsertMessage(MessageRow.fromJson(Map<String, Object?>.from(raw)));
      case 'message.updated':
        final raw = event['message'];
        if (raw is! Map) return;
        var row = MessageRow.fromJson(Map<String, Object?>.from(raw));
        // 고친 글 이벤트에는 `uiState` 칸이 없다(s290 서버) — 칸 없음은 「꺼짐」이 아니므로 앞 행의 ✓ 상태를 지킨다.
        if (!raw.containsKey('uiState')) {
          final prev = _findMessage(row.channelId, row.id) ?? _liveRows[row.id];
          if (prev?.uiState != null) row = row.withUiState(prev!.uiState);
        }
        _upsertMessage(row);
        messagePreviews.evict(row.id);
        agentThreadRoots.touch(row.id);
      case 'message.deleted':
        final channelId = event['channelId'];
        final messageId = event['messageId'];
        if (channelId is! String || messageId is! String) return;
        _removeMessage(channelId, messageId);
        messagePreviews.evict(messageId);
        agentThreadRoots.remove(messageId);
      case 'usage.changed':
        // 기기가 올릴 때마다 온다 — 보고 있을 때만 다시 읽는다. 화면을 열 때는 언제나 새로 읽는다.
        if (_usageWatchers > 0) unawaited(loadProviderUsage());
      case 'saved.changed':
        _applySavedChanged(event);
      case 'inbox.updated':
        // 서버는 "바뀌었다"만 알린다. 전에는 그때마다 inbox **전체**(읽은 것까지 수천 줄)를 다시 읽었다.
        // 이제 마지막 줄 **뒤에 생긴 것만** 받아 합친다(2026-10-12 inbox 호출 설계 A, 소유자 승인).
        // 대가: 다른 기기에서 읽은 옛 줄의 읽음 표시는 다음 전체 읽기(시작·따라잡기·당겨서 새로고침)
        // 때 맞춰진다.
        unawaited(loadInboxNew());
      case 'reaction.added':
      case 'reaction.removed':
        _applyReactionDelta(event);
      case 'message.ui_state':
        // Checklist 한 칸의 ✓ — 리액션처럼 델타로 온다. 채널 id 가 없으니 들고 있는 모든 목록에서 찾는다.
        final messageId = event['messageId'];
        final componentId = event['componentId'];
        final itemId = event['itemId'];
        final checked = event['checked'];
        final actorId = event['actorId'];
        final updatedAt = event['updatedAt'];
        if (messageId is! String ||
            componentId is! String ||
            itemId is! String ||
            checked is! bool ||
            actorId is! String ||
            updatedAt is! String) {
          return;
        }
        applyUiCheck(messageId,
            componentId: componentId, itemId: itemId, checked: checked, actorId: actorId, updatedAt: updatedAt);
      case 'thread.status':
        // 스레드 상태가 바뀌었다 — 리액션 칸은 리액션 이벤트로 따로 오고, 이것은 그 칸이 상태 칸인지만 알린다.
        final channelId = event['channelId'];
        final rootId = event['rootId'];
        if (channelId is! String || rootId is! String) return;
        _applyThreadStatus(channelId, rootId, ThreadStatusMark.fromJson(event['statusReaction']));
      case 'thread.turns.changed':
        // 값 없는 신호다. 그 스레드를 보고 있는 화면(「내가 시킨 일」 줄)과 탭 바의 돌고 있는 일의 수가 다시 읽는다.
        final rootId = event['rootId'];
        if (rootId is String) _threadTurns.add(rootId);
      case 'thread.progress.changed':
        // 이 스레드가 맡긴 일의 턴이 다른 스레드에서 시작했거나 끝났다. 값 없는 신호다 — 그 스레드와 그 채널의 목록이 다시 읽는다.
        final channelId = event['channelId'];
        final rootId = event['rootId'];
        if (channelId is String && rootId is String) _threadProgress.add((channelId: channelId, rootId: rootId));
      case 'thread.plan.changed':
        // 계획판. 칩은 이벤트 값 그대로(청중 기준). 판은 여기서 받지 않는다 — 루트 행 rev 가 바뀌면 띠가 받는다(데스크톱 R1).
        final channelId = event['channelId'];
        final rootId = event['rootId'];
        if (channelId is! String || rootId is! String) return;
        _applyThreadPlan(channelId, rootId, event['rev'], event['progress']);
      case 'thread.title.changed':
        // 스레드 제목(사람·에이전트 두 칸). null 이면 둘 다 비었다 — 자동 제목으로 돌아간다.
        final channelId = event['channelId'];
        final rootId = event['rootId'];
        if (channelId is! String || rootId is! String) return;
        _applyThreadTitle(channelId, rootId, ThreadTitle.fromJson(event['title']));
      case 'avatar.changed':
        // 다른 기기(데스크톱)에서 사진을 바꾸면 여기로 온다. 이것을 안 받으면 앱을 다시 켤 때까지 옛 사진(또는 글자)이다.
        final id = event['accountId'];
        final att = event['avatarAttachmentId'];
        if (id is! String || (att != null && att is! String)) return;
        final existing = accounts[id];
        if (existing == null) return;
        accounts[id] = AccountView(
          id: existing.id,
          handle: existing.handle,
          displayName: existing.displayName,
          isAgent: existing.isAgent,
          isDisabled: existing.isDisabled,
          avatarAttachmentId: att as String?,
        );
        notifyListeners();
      case 'account.handle_changed':
        final id = event['accountId'];
        final handle = event['newHandle'];
        if (id is! String || handle is! String) return;
        final existing = accounts[id];
        if (existing == null) return;
        accounts[id] = AccountView(
          id: existing.id,
          handle: handle,
          displayName: existing.displayName,
          isAgent: existing.isAgent,
          isDisabled: existing.isDisabled,
          avatarAttachmentId: existing.avatarAttachmentId,
        );
        notifyListeners();
      case 'grant.changed':
        // 역할·전역 권한이 바뀌었다(서버 `grantRoutes.ts` — grant 주기·거두기·역할 변경이 모두 이 신호다).
        // **나**면 `/auth/me` 를 다시 읽는다(데스크톱 `controller.ts` 와 같다) — 안 읽으면 admin 이 되거나
        // 풀린 사람이 앱을 껐다 켤 때까지 옛 역할로 손잡이(남의 글 지우기 등)를 그린다.
        final id = event['accountId'];
        if (id is! String || id != me?.id) return;
        unawaited(_refreshMe());
      case 'channel.created':
      case 'channel.updated':
        // 남이 만들거나 고친 채널(또는 나를 넣어 목록에 새로 생긴 채널). 이것을 안 받으면 앱을 다시 켤 때까지
        // 목록·이름·보관 상태가 옛것이다(데스크톱 `controller.ts` 와 같은 두 이벤트).
        final raw = event['channel'];
        if (raw is! Map) return;
        _upsertChannel(ChannelRow.fromJson(Map<String, Object?>.from(raw)));
      case 'channel.deleted':
        // 지워졌거나 내가 더는 볼 수 없게 됐다(비공개화·내보내짐) — 그 사람에게는 사라진 것이다.
        final id = event['channelId'];
        if (id is! String) return;
        channelMembers.remove(id);
        channels.removeWhere((c) => c.id == id && !c.isDm);
        if (!channels.any((c) => c.id == id)) _dropChannelAgents(id);
        notifyListeners();
      case 'channel.member_added':
      case 'channel.member_removed':
        // 명단은 화면을 열 때 받는다 — 들고 있던 것은 버리고 다음에 다시 읽게 한다(낡은 명단을 그리지 않는다).
        final id = event['channelId'];
        if (id is! String || channelMembers.remove(id) == null) return;
        notifyListeners();
      case 'thread.agent_model.changed':
        final rootId = event['threadRootId'];
        final agentId = event['agentId'];
        if (rootId is! String || agentId is! String) return;
        final prev = threadAgentModels[rootId];
        if (prev == null) return;
        final rest = prev.where((r) => r.agentId != agentId).toList();
        final row = event['row'];
        if (row is Map) rest.add(ThreadAgentModel.fromJson(Map<String, Object?>.from(row)));
        threadAgentModels[rootId] = rest;
        notifyListeners();
      default:
      // 모르는 이벤트. 무시한다.
    }
  }

  /// 내 계정(`/auth/me`)을 다시 읽는다 — 역할·권한이 바뀐 뒤(`grant.changed`).
  ///
  /// 기다리는 사이 로그아웃했거나 커뮤니티를 옮겼으면 옛 답을 새 세션에 붓지 않는다. 못 읽으면 이전 값을
  /// 둔다 — 다음 시작 때 다시 읽힌다(한 번 실패했다고 `me` 를 지우면 화면이 로그아웃처럼 보인다).
  Future<void> _refreshMe() async {
    final gen = _generation;
    final api = _api;
    if (api == null) return;
    final MeView who;
    try {
      who = await api.me();
    } on Object {
      return;
    }
    if (gen != _generation || who.id != me?.id) return;
    me = who;
    notifyListeners();
  }

  /// 루트의 스레드 상태를 갈아 끼운다. 모르는 루트는 버린다(다음에 읽을 때 서버가 함께 준다).
  void _applyThreadPlan(String channelId, String rootId, Object? rev, Object? progress) {
    _touch(rootId);
    final mark = PlanProgressMark.fromEvent(rev, progress);
    if (rev == null) {
      // 지워졌으면 들고 있던 판도 버린다(R3) — 다시 세운 판(rev 1)을 옛 판이 가리지 않게. 오던 응답도 무효로 한다.
      threadPlans.remove(rootId);
      threadPlanFailed.remove(rootId);
      _threadPlanReq[rootId] = (_threadPlanReq[rootId] ?? 0) + 1;
    }
    for (final list in [messages[channelId], ...threads.values]) {
      if (list == null) continue;
      final idx = list.indexWhere((m) => m.id == rootId);
      if (idx >= 0) list[idx] = list[idx].withPlanProgress(mark?.keepUndisposed(list[idx].planProgress));
    }
    final root = threadRoots[rootId];
    if (root != null && root.channelId == channelId) threadRoots[rootId] = root.withPlanProgress(mark?.keepUndisposed(root.planProgress));
    notifyListeners();
  }

  /// 스레드 응답의 루트가 채널 줄과 같은 사실을 보게 한다 — 스레드 화면은 채널 줄을 먼저 읽는다.
  void _syncRootPlan(MessageRow root) {
    if (!root.planProgressKnown) return;
    final list = messages[root.channelId];
    if (list == null) return;
    final idx = list.indexWhere((m) => m.id == root.id);
    if (idx >= 0) list[idx] = list[idx].withPlanProgress(root.planProgress).withThreadTitle(root.threadTitle);
  }

  /// 루트의 스레드 제목을 갈아 끼운다(`thread.title.changed`·고치기 응답). 모르는 루트는 버린다.
  void _applyThreadTitle(String channelId, String rootId, ThreadTitle? title) {
    _touch(rootId);
    agentThreadRoots.retitle(rootId, title);
    for (var i = 0; i < agentWakes.length; i++) {
      if (agentWakes[i].threadRootId == rootId) agentWakes[i] = agentWakes[i].withThreadTitle(title);
    }
    for (final list in [messages[channelId], ...threads.values]) {
      if (list == null) continue;
      final idx = list.indexWhere((m) => m.id == rootId);
      if (idx >= 0) list[idx] = list[idx].withThreadTitle(title);
    }
    final root = threadRoots[rootId];
    if (root != null && root.channelId == channelId) threadRoots[rootId] = root.withThreadTitle(title);
    notifyListeners();
  }

  /// 사람이 스레드 제목을 정한다. 빈 글자면 비운다(자동 제목으로). 받은 값을 바로 싣는다 — 실패는 던진다.
  /// 답을 기다리는 사이 커뮤니티가 바뀌었으면 버린다.
  Future<void> setThreadTitle(String channelId, String rootId, String title) async {
    final gen = _generation;
    final next = await _api!.setThreadTitle(rootId, title);
    if (gen != _generation) return;
    _applyThreadTitle(channelId, rootId, next);
  }

  /// 사람이 정한 제목을 비워 자동 제목으로 돌아간다. 실패는 던진다.
  Future<void> clearThreadTitle(String channelId, String rootId) async {
    final gen = _generation;
    final next = await _api!.clearThreadTitle(rootId);
    if (gen != _generation) return;
    _applyThreadTitle(channelId, rootId, next);
  }

  /// 앞 행의 계획 진행률을 지킨다 — `planProgress` 키가 없는 응답(실시간·POST·PATCH)은 「모른다」이지 「없다」가 아니다
  /// (데스크톱 `keepThreadFacts`). 키가 있으면 null 이어도 그 값이 맞다.
  /// 키는 있는데 멈춤 수만 없는 응답(쓰기 응답)은 같은 판이면 앞 행의 수를 지킨다.
  MessageRow _keepPlan(MessageRow? prev, MessageRow next) {
    if (prev == null || !prev.planProgressKnown) return next;
    // 제목 칸도 같은 목록 행에만 실린다 — 칸 없음이 「모른다」인 행은 앞 행의 제목을 지킨다.
    if (!next.planProgressKnown) return next.withPlanProgress(prev.planProgress).withThreadTitle(prev.threadTitle);
    final mark = next.planProgress;
    final kept = mark?.keepUndisposed(prev.planProgress);
    return identical(kept, mark) ? next : next.withPlanProgress(kept);
  }

  void _applyThreadStatus(String channelId, String rootId, ThreadStatusMark? status) {
    _touch(rootId);
    for (final list in [messages[channelId], ...threads.values]) {
      if (list == null) continue;
      final idx = list.indexWhere((m) => m.id == rootId);
      if (idx < 0) continue;
      list[idx] = list[idx].withStatus(status);
      notifyListeners();
    }
    final root = threadRoots[rootId];
    if (root != null && root.channelId == channelId) {
      threadRoots[rootId] = root.withStatus(status);
      notifyListeners();
    }
  }

  /// 담기·빼기·상태 바뀜(#219) — 서버는 **내 소켓에만** 보낸다. 다른 기기(데스크톱)에서 담은 것이 폰의
  /// 표식·카드 숫자·열어 둔 목록에 바로 서게 한다.
  ///
  /// 표식(`savedIds`)은 이벤트대로 바로 고치고, 숫자와 목록은 **서버에서 다시 읽는다** — 이벤트에는 줄을
  /// 그릴 본문이 없다. 내가 이 기기에서 한 일도 메아리로 돌아오지만, 다시 읽어도 결과가 같다(목록은 다시
  /// 읽는 동안 그대로 서 있어 깜빡이지 않는다).
  void _applySavedChanged(Map<String, Object?> event) {
    final messageId = event['messageId'];
    final accountId = event['accountId'];
    if (messageId is! String) return;
    // 남의 이벤트는 오지 않지만, 온다면 내 표식을 건드리지 않는다.
    if (accountId is String && me != null && accountId != me!.id) return;
    final state = event['state'];
    if (state == null) {
      savedIds.remove(messageId);
      for (final list in saved.values) {
        list.removeWhere((e) => e.messageId == messageId);
      }
    } else {
      savedIds.add(messageId);
    }
    notifyListeners();
    unawaited(loadSavedSummary());
    for (final s in SavedState.values) {
      if (savedLoad[s] == LoadState.loaded) unawaited(loadSaved(s));
    }
  }

  /// Checklist ✓ 하나를 들고 있는 행에 적는다(`message.ui_state` 이벤트, ui-check 응답). 모르는 글이면 버린다 —
  /// 나중에 읽을 때 서버가 `uiState` 를 함께 준다. 더 늦은 시각의 값이 이미 있으면 덮지 않는다(이벤트·응답 순서가 바뀌어도).
  void applyUiCheck(
    String messageId, {
    required String componentId,
    required String itemId,
    required bool checked,
    required String actorId,
    required String updatedAt,
  }) {
    MessageRow patch(MessageRow m) {
      final comp = m.uiState?[componentId];
      final held = comp is Map ? comp[itemId] : null;
      final heldAt = held is Map ? DateTime.tryParse('${held['updatedAt']}') : null;
      final at = DateTime.tryParse(updatedAt);
      if (heldAt != null && at != null && heldAt.isAfter(at)) return m;
      return m.withUiCheck(
          componentId: componentId, itemId: itemId, checked: checked, actorId: actorId, updatedAt: updatedAt);
    }

    var changed = false;
    for (final list in [...messages.values, ...threads.values]) {
      final idx = list.indexWhere((m) => m.id == messageId);
      if (idx < 0) continue;
      list[idx] = patch(list[idx]);
      changed = true;
    }
    final root = threadRoots[messageId];
    if (root != null) {
      threadRoots[messageId] = patch(root);
      changed = true;
    }
    if (changed) {
      _touch(messageId);
      notifyListeners();
    }
  }

  /// 리액션은 **델타로 온다** — 메시지 전체를 다시 싣지 않는다. 한 번 누를 때마다
  /// 본문이 오가는 것을 막으려는 서버의 결정이고, 받는 쪽도 그 모양대로 고쳐야 한다.
  ///
  /// 모르는 메시지의 델타는 **버린다.** 그 메시지를 나중에 읽을 때 서버가 리액션을
  /// 함께 주므로, 여기서 빈 자리를 만들어 둘 이유가 없다.
  void _applyReactionDelta(Map<String, Object?> event) {
    final channelId = event['channelId'];
    final messageId = event['messageId'];
    final emoji = event['emoji'];
    final accountId = event['accountId'];
    if (channelId is! String || messageId is! String || emoji is! String || accountId is! String) {
      return;
    }
    final added = event['type'] == 'reaction.added';
    _touch(messageId);

    for (final list in [messages[channelId], ...threads.values]) {
      if (list == null) continue;
      final idx = list.indexWhere((m) => m.id == messageId);
      if (idx < 0) continue;
      list[idx] = list[idx].withReaction(emoji: emoji, accountId: accountId, added: added);
      notifyListeners();
    }
    final root = threadRoots[messageId];
    if (root != null && root.channelId == channelId) {
      threadRoots[messageId] = root.withReaction(emoji: emoji, accountId: accountId, added: added);
      notifyListeners();
    }
  }

  /*
    페이지는 **보낸 순간의 스냅숏**이다. 늦게 도착하면 그 사이 실시간으로 바뀐 행을 옛것으로 되돌린다
    (2026-10-24 답한 선택 카드가 다시 열린 사고 — 5.3초 걸린 스레드 페이지가 답 1초 뒤에 도착해 카드를 덮었고,
    다시 누르면 409 만 돌아왔다). 그래서 행마다 마지막 실시간 갱신 차례를 적어 두고, 페이지는 보내기 **직전**의
    차례([_liveSeq])를 들고 가서 그 뒤에 바뀐 행은 덮지 않는다. 데스크톱 `appStore.upsertMessages(asOf)` 와 같은 규칙.
  */
  int _liveSeq = 0;
  final Map<String, int> _liveTouched = {};

  /// 실시간으로 마지막에 받은 행. 그 행을 담을 목록이 아직 없을 때(채널을 읽는 중·인박스에서 답함) 늦은 페이지
  /// 대신 이것을 쓴다. 값이 `null` 이면 지워졌다.
  final Map<String, MessageRow?> _liveRows = {};

  void _touch(String id) => _liveTouched[id] = ++_liveSeq;

  /// 페이지 행 하나를 무엇으로 담을지. 페이지를 보낸 뒤([asOf]) 실시간으로 바뀐 행이면 지금 손에 든 것을
  /// 쓰고, 그 사이 지워졌으면 `null`(되살리지 않는다). 그 뒤의 변화는 이벤트로 온다.
  MessageRow? _fromPage(MessageRow row, int asOf) {
    if ((_liveTouched[row.id] ?? 0) <= asOf) return row;
    // 실시간으로 더 새 행을 들고 있으면 그것이 맞다. 다만 그 행에 비어 오는 계획 진행률은 페이지 것으로 채운다.
    final held = _findMessage(row.channelId, row.id);
    if (held != null) return _keepPlan(row, held);
    if (_liveRows.containsKey(row.id)) {
      final live = _liveRows[row.id];
      return live == null ? null : _keepPlan(row, live);
    }
    return row;
  }

  List<MessageRow> _pageRows(Iterable<MessageRow> page, int asOf) => [
        for (final m in page) ?_fromPage(m, asOf),
      ];

  /// 페이지를 보낸 뒤([asOf]) 실시간으로 들어와 그 페이지에는 없는 행. 페이지로 목록을 **갈아 끼울 때** 같이
  /// 담는다 — 안 담으면 받는 사이 온 새 글이 사라진다.
  Iterable<MessageRow> _liveAfter(int asOf, Set<String> pageIds, bool Function(MessageRow) where) sync* {
    for (final e in _liveRows.entries) {
      final row = e.value;
      if (row == null || pageIds.contains(e.key)) continue;
      if ((_liveTouched[e.key] ?? 0) > asOf && where(row)) yield _findMessage(row.channelId, row.id) ?? row;
    }
  }

  /// 같은 메시지가 두 번 와도 한 줄로 남는다.
  ///
  /// 두 번 오는 것은 **정상 경로**다: 내가 올린 메시지는 POST 응답으로 한 번, 소켓으로 또
  /// 한 번 온다. 재연결 직후에도 겹칠 수 있다. `seq` 가 채널 안에서 유일하므로 그것으로
  /// 가려내고, 이미 있으면 **덮어쓴다**(수정·리액션이 그 경로로 온다).
  ///
  /// [asOf] 는 **페이지 조회**가 줄 때만 쓴다 — 그 조회를 보낸 순간의 [_liveSeq] 다([_fromPage]).
  /// 없으면 실시간 쓰기(소켓·내 동작의 응답)다 — 그 행의 갱신 차례를 올린다.
  void _upsertMessage(MessageRow message, {int? asOf}) {
    if (asOf == null) {
      _touch(message.id);
      if (message.isThreadRoot) {
        message = _keepPlan(_findMessage(message.channelId, message.id) ?? _liveRows[message.id], message);
      }
      _liveRows[message.id] = message;
    } else {
      final row = _fromPage(message, asOf);
      if (row == null) return;
      message = row;
    }
    // 스레드 답글이면 그 스레드에도 넣는다. **둘 다 갱신해야 한다** — 채널 화면의
    // 요약(답글 수)과 열려 있는 스레드가 같은 사실을 봐야 하기 때문이다.
    final rootId = message.threadRootId;
    // 스레드 응답으로 받아 둔 루트도 같은 사실을 본다(수정·리액션이 이 경로로 온다).
    if (rootId == null && threadRoots.containsKey(message.id)) {
      threadRoots[message.id] = message;
      notifyListeners();
    }
    if (rootId != null) {
      final replies = threads[rootId];
      if (replies != null) {
        final at = replies.indexWhere((m) => m.seq == message.seq);
        if (at >= 0) {
          replies[at] = message;
        } else if (threadTailMissing.contains(rootId)) {
          // 옛 답글 창을 보는 중이다 — 끝에 이어 붙이면 그 사이 답글이 빠진 채 새 답글이 선다. 붙이지 않고
          // 세기만 한다. 띠가 알리고, 최신 페이지로 가면 거기 들어 있다. `progress`·`wake` 는 답글로 안 센다.
          if (message.kind != MessageKind.progress &&
              message.kind != MessageKind.wake &&
              !_ownTailSent.contains(message.id)) {
            threadTailNew.putIfAbsent(rootId, () => {}).add(message.id);
          }
        } else {
          replies.add(message);
          replies.sort((a, b) => a.seq.compareTo(b.seq));
        }
        notifyListeners();
      }
    }

    // 열지 않은 채널은 쌓지 않는다 — 열 때 서버에서 읽는다.
    final list = messages[message.channelId];
    if (list == null) return;

    final idx = list.indexWhere((m) => m.seq == message.seq);
    if (idx >= 0) {
      list[idx] = message;
    } else {
      list.add(message);
      // 소켓은 순서를 보장하지만 재연결 직후에는 섞일 수 있다. 꼬리만 보고 넣으므로
      // 대부분 이 정렬은 공짜다.
      list.sort((a, b) => a.seq.compareTo(b.seq));
      // **새 답글이면 루트의 답글 수를 올린다.** 서버는 루트를 다시 보내 주지 않는다 —
      // 안 올리면 답글이 달려도 채널 화면에 "답글 N개" 줄이 안 생기고, 스레드를 열 길이
      // 없다. 처음 들어올 때만 센다: 내 답글은 POST 응답과 소켓으로 **두 번** 온다.
      // `progress`·`wake` 는 답글로 안 센다(데스크탑 `countsAsReply` 와 같은 규칙).
      final root = message.threadRootId;
      if (root != null &&
          message.kind != MessageKind.progress &&
          message.kind != MessageKind.wake) {
        final at = list.indexWhere((m) => m.id == root);
        if (at >= 0) list[at] = list[at].withReplyCount((list[at].replyCount ?? 0) + 1);
      }
    }
    notifyListeners();
  }

  // ── 받은 것 ───────────────────────────────────────────────────────────

  // ── 에이전트 탭(S7) ─────────────────────────────────────────────────────

  final List<AgentActivity> agentActivity = [];
  final List<AgentWake> agentWakes = [];

  /// 예약 목록을 읽은 상태. 도는 일을 못 읽은 것은 [workingAgentsUnknown] 이 말한다 — 하나가 실패해도 다른 하나는 보인다.
  LoadState agentsLoad = LoadState.loading;

  /// 예약을 한 번 읽은 뒤 다시 읽지 못했다 — [agentWakes] 는 앞에 읽은 것이다.
  bool agentWakesStale = false;

  /// 이 세션에서 볼 수 없게 된 채널(`channel.deleted`). 그 전에 물은 답이 늦게 오거나, 서버가 관리자에게 그 줄을
  /// 계속 주어도 다시 세우지 않는다. 채널이 목록에 돌아오면 다시 보인다.
  final _goneChannels = <String>{};

  bool _agentsVisibleIn(String channelId) =>
      !_goneChannels.contains(channelId) || channels.any((c) => c.id == channelId);

  /// 볼 수 없게 된 채널의 일·예약 줄과 스레드 제목을 비운다.
  void _dropChannelAgents(String channelId) {
    _goneChannels.add(channelId);
    final roots = {
      for (final x in agentActivity)
        if (x.channelId == channelId) ?x.threadRootId,
      for (final w in agentWakes)
        if (w.channelId == channelId) w.threadRootId,
    };
    agentActivity.removeWhere((x) => x.channelId == channelId);
    agentWakes.removeWhere((w) => w.channelId == channelId);
    agentThreadRoots.forgetChannel(channelId, roots);
  }

  final _threadTurns = StreamController<String>.broadcast();

  /// 도는 턴이 생기거나 사라진 스레드의 뿌리 id.
  Stream<String> get threadTurnsChanged => _threadTurns.stream;

  final _threadProgress = StreamController<({String channelId, String rootId})>.broadcast();

  /// 맡긴 일의 턴이 다른 스레드에서 시작했거나 끝난 스레드(맡긴 쪽)와 그 채널.
  Stream<({String channelId, String rootId})> get threadProgressChanged => _threadProgress.stream;

  /// 볼 수 있는 채널에서 도는 턴 전부. 못 읽으면 null — 「없다」와 가른다.
  Future<List<AgentActivity>?> visibleTurns() async {
    final gen = _generation;
    try {
      final got = await _api?.agentActivity();
      return gen == _generation ? got : null;
    } on Object {
      return null;
    }
  }

  /// 다른 스레드에서 하는 일. 실패는 그대로 던진다 — 404(꺼진 서버)면 부르는 쪽이 그만 묻는다.
  Future<ElsewhereWork?> threadElsewhere(String rootId) async {
    final gen = _generation;
    final got = await _api?.threadElsewhere(rootId);
    return gen == _generation ? got : null;
  }

  /// 채널의 스레드마다 다른 스레드에 남은 일. 실패는 [threadElsewhere] 처럼 그대로 던진다.
  Future<Map<String, ElsewhereState>?> channelElsewhere(String channelId) async {
    final gen = _generation;
    final got = await _api?.channelElsewhere(channelId);
    return gen == _generation ? got : null;
  }

  /// 내가 시킨 턴을 멈추게 한다. 실패는 그대로 던진다 — 까닭은 줄이 말한다.
  Future<void> stopRequestedTurn(String sessionId) async {
    final api = _api;
    if (api == null) throw NetworkError('not connected');
    await api.stopAgentSession(sessionId);
  }

  /// 도는 일을 받아 둔 것이 지금의 것인가. 첫 답 전에는 둘 다 거짓이고, 못 읽었거나 끊기면 [_activityUnknown] 이다.
  bool _activityKnown = false;
  bool _activityUnknown = false;

  /// 물은 차례 — 늦게 온 앞 답이 새 답을 덮지 않게 한다.
  int _activityAsked = 0;
  int _activityAnswered = 0;

  /// 지금 돌고 있는 일의 수 — 한 에이전트가 셋을 돌리면 셋이다. 탭의 칩과 에이전트 탭 머리의 건수가 이 수다.
  /// 모르면 null(첫 답 전인지 못 읽었는지는 [workingAgentsUnknown]).
  int? get workingTaskCount => _activityKnown ? agentActivity.length : null;

  /// 그 일을 돌리는 에이전트의 수. 한 에이전트가 셋을 돌려도 하나다. 모르면 null.
  int? get workingAgentCount =>
      _activityKnown ? {for (final x in agentActivity) x.agentAccountId}.length : null;

  /// 물었지만 답을 못 받았거나 서버와 끊겼다. 0 으로 말하지 않는다.
  bool get workingAgentsUnknown => _activityUnknown;

  /// 앱이 뒤에 있는가 — 그동안은 수를 맞추러 묻지 않는다.
  bool get isHidden => _hidden;

  /// 도는 일만 다시 읽는다 — 탭 바의 수와 에이전트 탭의 목록이 같은 답을 쓴다.
  Future<void> loadAgentActivity() async {
    final api = _api;
    if (api == null) return;
    try {
      await _readActivity(api);
    } on Object {
      // 모름은 [_readActivity] 가 적었다.
    }
  }

  Future<void> _readActivity(ApiClient api) async {
    final gen = _generation;
    final turn = ++_activityAsked;
    bool stale() => gen != _generation || turn < _activityAnswered;
    try {
      final got = await api.agentActivity();
      if (stale()) return;
      _activityAnswered = turn;
      agentActivity
        ..clear()
        ..addAll(got.where((x) => _agentsVisibleIn(x.channelId)));
      // 끊긴 동안 받은 답은 곧 낡는다 — 신호가 오지 않으므로 수로 말하지 않는다.
      final down = connection == SocketState.reconnecting || connection == SocketState.dead;
      _activityKnown = !down;
      _activityUnknown = down;
      notifyListeners();
    } on Object {
      if (stale()) return;
      _activityAnswered = turn;
      _activityKnown = false;
      _activityUnknown = true;
      notifyListeners();
      rethrow;
    }
  }

  /// 에이전트 탭을 채운다. **탭을 열 때와 당겨 새로 고칠 때** 읽는다(예약은 소켓이 알려 주지 않는다).
  Future<void> loadAgents() async {
    final api = _api;
    if (api == null) return;
    if (agentsLoad != LoadState.loaded) {
      agentsLoad = LoadState.loading;
      notifyListeners();
    }
    final gen = _generation;
    agentThreadRoots.retryFailed();
    final activity = loadAgentActivity();
    try {
      final wakes = await api.agentWakes();
      if (gen != _generation) return;
      agentWakes
        ..clear()
        ..addAll(wakes.where((w) => _agentsVisibleIn(w.channelId)));
      agentsLoad = LoadState.loaded;
      agentWakesStale = false;
    } on Object {
      if (gen != _generation) return;
      if (agentsLoad == LoadState.loaded) {
        agentWakesStale = true;
      } else {
        agentsLoad = LoadState.failed;
      }
    }
    notifyListeners();
    await activity;
  }

  /// inbox 줄 id → 읽은 차례. [loadInbox] 가 제 요청보다 늦게 읽은 줄을 가려낸다.
  final Map<int, int> _inboxReadAt = {};
  int _inboxReadTick = 0;

  Future<void> loadInbox() async {
    final api = _api;
    if (api == null) return;
    // 이미 한 번 읽었으면 다시 읽는 동안 **읽는 중으로 되돌리지 않는다** — 이벤트마다
    // 목록이 자리표시로 깜빡인다.
    if (inboxLoad != LoadState.loaded) {
      inboxLoad = LoadState.loading;
      notifyListeners();
    }
    final gen = _generation;
    final tick = _inboxReadTick;
    try {
      final entries = await api.inbox();
      // 로그인 직후 로그아웃하고 다른 계정으로 들어왔을 때, 옛 계정의 인박스가 늦게 와서
      // 새 화면에 남으면 안 된다.
      if (gen != _generation) return;
      inbox
        ..clear()
        // 이 요청을 보낸 **뒤에** 읽은 줄은 응답이 아직 안 읽음이라 해도 읽음으로 둔다 — 안 그러면 채널을
        // 열어 줄인 배지가 늦은 응답에 되살아난다(알림을 눌러 앱에 돌아올 때가 그렇다).
        ..addAll(entries.map((e) =>
            e.isUnread && (_inboxReadAt[e.id] ?? -1) > tick ? e.withReadAt(DateTime.now().toUtc().toIso8601String()) : e));
      inboxLoad = LoadState.loaded;
    } on Object catch (e) {
      if (gen != _generation) return;
      // 이미 보이는 목록이 있으면 그대로 둔다 — 다시 못 읽었다고 지우면 있던 것까지 사라진다.
      failures['inbox'] = LoadFailure.of(e);
      if (inboxLoad != LoadState.loaded) inboxLoad = LoadState.failed;
    }
    notifyListeners();
  }

  /// [inbox] 의 마지막 줄 뒤에 생긴 것만 받아 합친다(`inbox.updated`). 아직 한 번도 못 읽었으면 전체를 읽는다.
  ///
  /// **id 로 합친다** — 같은 id 면 새 것으로 바꾸고, 새 id 는 더한 뒤 id 순으로 둔다. 옛 서버는 `since` 를 몰라
  /// 전체를 주는데, 그때도 이 합치기가 전체 읽기와 같은 결과를 낸다(지워진 줄만 남는다 — 다음 전체 읽기에서 걷힌다).
  Future<void> loadInboxNew() async {
    final api = _api;
    if (api == null) return;
    if (inboxLoad != LoadState.loaded) return loadInbox();
    final gen = _generation;
    final since = inbox.isEmpty ? 0 : inbox.map((e) => e.id).reduce((a, b) => a > b ? a : b);
    try {
      final fresh = await api.inbox(since: since);
      if (gen != _generation) return;
      if (fresh.isEmpty) return;
      final byId = {for (final e in inbox) e.id: e};
      for (final e in fresh) {
        byId[e.id] = e;
      }
      final merged = byId.values.toList()..sort((a, b) => a.id.compareTo(b.id));
      inbox
        ..clear()
        ..addAll(merged);
    } on Object catch (e) {
      if (gen != _generation) return;
      // 보이는 목록은 그대로 둔다(`loadInbox` 와 같은 판단).
      failures['inbox'] = LoadFailure.of(e);
    }
    notifyListeners();
  }

  /// 이 채널로 온 안 읽은 것을 모두 읽음으로 — **채널을 열었을 때** 부른다(데스크톱 `settleReadPosition` 과 같다).
  /// 채널 읽음(`PUT /channels/:id/read`)은 서버가 inbox 로 옮겨 적지 않으므로, 이것이 없으면 채널을 열어도
  /// 앱 아이콘 배지([inboxUnread])가 줄지 않는다.
  Future<void> markChannelInboxRead(String channelId) => markInboxRead([
        for (final e in inbox)
          if (e.isUnread && e.channelId == channelId) e.id,
      ]);

  /// 여러 줄을 읽음으로 만든다.
  ///
  /// **화면을 먼저 고친다** — 눌렀는데 배지가 그대로면 사람은 안 눌린 줄 알고 다시
  /// 누른다. 실패해도 되돌리지 않는다: 사람은 이미 봤고, 되살아나는 배지가 더 이상하다.
  Future<void> markInboxRead(List<int> ids) async {
    if (ids.isEmpty) return;
    final api = _api;
    if (api == null) return;
    final tick = ++_inboxReadTick;
    for (final id in ids) {
      _inboxReadAt[id] = tick;
    }
    final now = DateTime.now().toUtc().toIso8601String();
    for (var i = 0; i < inbox.length; i += 1) {
      final e = inbox[i];
      if (!ids.contains(e.id) || !e.isUnread) continue;
      inbox[i] = e.withReadAt(now);
    }
    notifyListeners();
    try {
      await api.markInboxRead(ids);
    } on Object {
      ids.forEach(_inboxReadAt.remove);
      // 다음 `loadInbox` 가 서버의 사실로 덮는다.
    }
  }

  // ── AI 사용량 ─────────────────────────────────────────────────────────

  /// 내 모든 기기의 AI 사용량. 이름에 메일이 있을 수 있어 메모리에만 둔다.
  ProviderUsage? providerUsage;
  LoadState usageLoad = LoadState.loading;

  /// 이 서버에 기능이 있는가. 첫 답 전에는 null, 옛 서버(404)는 거짓이다.
  bool? usageSupported;

  /// 마지막 읽기가 실패했다. 앞서 받은 값은 그대로 둔다.
  LoadFailure? usageFailure;

  /// 안내 확인을 저장하는 중 / 저장하지 못한 까닭 / 이 화면에서 방금 확인했다.
  bool usageConfirming = false;
  LoadFailure? usageConfirmFailure;
  bool usageJustConfirmed = false;

  /// 새로고침을 보내는 중 / 누른 직후의 한 줄.
  bool usageRefreshing = false;
  UsagePressNote? get usageNote => _usageNote;
  UsagePressNote? _usageNote;
  Timer? _usageNoteEnds;

  /// 한 줄은 1분 뒤 걷는다 — 「방금 읽었다」가 10분 뒤까지 남으면 틀린 말이다. 시작하지 못했다는 말은 [다시 시도]가 있어 남긴다.
  void _noteUsage(UsagePressNote? note) {
    _usageNoteEnds?.cancel();
    _usageNote = note;
    if (note == null || note == UsagePressNote.startFailed) return;
    _usageNoteEnds = Timer(usageNoteFor, () {
      _usageNote = null;
      notifyListeners();
    });
  }

  /// 서버 시각 − 이 폰의 시각.
  Duration _usageSkew = Duration.zero;
  Timer? _usageEnds;

  int _usageWatchers = 0;
  Future<void>? _usageRead;
  bool _usageAgain = false;

  void _clearUsage() {
    providerUsage = null;
    usageLoad = LoadState.loading;
    usageSupported = null;
    usageFailure = null;
    usageConfirming = false;
    usageConfirmFailure = null;
    usageJustConfirmed = false;
    usageRefreshing = false;
    _noteUsage(null);
    _usageSkew = Duration.zero;
    _usageEnds?.cancel();
    // 앞 세션의 읽기가 아직 돌아도 새 세션은 기다리지 않는다 — 늦은 답은 세대·계정으로 버린다.
    _usageRead = null;
    _usageAgain = false;
    _keyUsage = null;
    _keyUsageSeq++;
    keyUsageReading = false;
  }

  /// 사용량을 보이는 화면이 열려 있는 동안만 「바뀜」을 따라간다.
  void watchUsage() {
    _usageWatchers++;
    unawaited(loadProviderUsage());
    unawaited(loadKeyUsage());
  }

  void unwatchUsage() {
    if (--_usageWatchers == 0) _usageEnds?.cancel();
  }

  /// 답이 없는 기기는 알림도 오지 않는다 — 기다림이 끝나는 때 한 번 다시 읽는다.
  void _awaitUsageEnds() {
    _usageEnds?.cancel();
    if (_usageWatchers == 0) return;
    DateTime? last;
    for (final d in providerUsage?.devices ?? const <UsageDevice>[]) {
      final at = d.isReading ? d.refresh?.endsAt : null;
      if (at != null && (last == null || at.isAfter(last))) last = at;
    }
    if (last == null) return;
    final left = last.difference(DateTime.now().add(_usageSkew)) + const Duration(milliseconds: 500);
    _usageEnds = Timer(left < const Duration(seconds: 1) ? const Duration(seconds: 1) : left, () => unawaited(loadProviderUsage()));
  }

  /// 내 기기들을 다시 재게 한다. [ids] 를 주면 그 기기만([다시 읽기]). 그럴 수 없는 서버면 서버의 값만 다시 읽는다.
  Future<void> refreshUsage([List<String>? ids]) async {
    final api = _api;
    final usage = providerUsage;
    if (api == null || usageRefreshing) return;
    _noteUsage(null);
    if (usage == null || !usage.canRefresh || usage.needsNotice) {
      notifyListeners();
      return loadProviderUsage();
    }
    final now = DateTime.now().add(_usageSkew);
    final tooSoon = ids != null &&
        usage.devices.any((d) =>
            ids.contains(d.id) && (d.refresh?.startedAt?.add(usageRereadGap).isAfter(now) ?? false));
    if (tooSoon) {
      _noteUsage(UsagePressNote.soon);
      notifyListeners();
      return;
    }
    final gen = _generation;
    final who = me?.id;
    usageRefreshing = true;
    notifyListeners();
    try {
      final out = await api.refreshProviderUsage(ids);
      if (gen != _generation || who != me?.id) return;
      _noteUsage(usagePressNote(out, {for (final d in usage.devices) if (d.nothingToRead) d.id}));
      await loadProviderUsage();
    } on Object catch (e) {
      if (gen != _generation || who != me?.id) return;
      // 안내를 아직 확인하지 않았거나 기능이 꺼졌다 — 다시 읽으면 화면이 그 모습이 된다.
      if (e is ApiError && e.status == 409) {
        await loadProviderUsage();
      } else {
        _noteUsage(UsagePressNote.startFailed);
      }
    }
    if (gen != _generation || who != me?.id) return;
    usageRefreshing = false;
    notifyListeners();
  }

  /// 다시 읽는다. 읽는 중에 또 부르면 끝난 뒤 한 번만 더 읽는다 — 기기 여러 대가 잇달아 올려도 겹치지 않는다.
  Future<void> loadProviderUsage() {
    if (_usageRead case final running?) {
      _usageAgain = true;
      return running;
    }
    late final Future<void> run;
    run = _readUsage().whenComplete(() {
      if (identical(_usageRead, run)) _usageRead = null;
    });
    return _usageRead = run;
  }

  /// 「다시 시도」 — 누른 것이 보이게 불러오는 중으로 되돌린 뒤 읽는다.
  void retryProviderUsage() {
    usageLoad = LoadState.loading;
    notifyListeners();
    unawaited(loadProviderUsage());
  }

  Future<void> _readUsage() async {
    final gen = _generation;
    final who = me?.id;
    do {
      _usageAgain = false;
      final api = _api;
      if (api == null) return;
      try {
        final usage = await api.providerUsage();
        if (gen != _generation || who != me?.id) return;
        providerUsage = usage;
        usageSupported = true;
        usageLoad = LoadState.loaded;
        usageFailure = null;
        _usageSkew = usage.now?.difference(DateTime.now()) ?? Duration.zero;
        _awaitUsageEnds();
      } on Object catch (e) {
        if (gen != _generation || who != me?.id) return;
        usageFailure = LoadFailure.of(e);
        if (usageFailure == LoadFailure.forbidden) {
          // 이 기능이 없는 서버다. 앞서 받은 값이 있어도 더는 맞지 않는다.
          usageSupported = false;
          providerUsage = null;
        }
        if (providerUsage == null) usageLoad = LoadState.failed;
      }
      notifyListeners();
    } while (_usageAgain);
  }

  /// 올리기 전 안내를 확인한다. 저장에 실패하면 안내가 그대로 남고 까닭이 선다.
  Future<void> confirmUsageNotice() async {
    final api = _api;
    if (api == null || usageConfirming) return;
    final gen = _generation;
    final who = me?.id;
    usageConfirming = true;
    usageConfirmFailure = null;
    notifyListeners();
    try {
      await api.confirmUsageNotice();
      if (gen != _generation || who != me?.id) return;
      usageJustConfirmed = true;
      providerUsage = ProviderUsage(devices: providerUsage?.devices ?? const []);
      usageConfirming = false;
      notifyListeners();
      await loadProviderUsage();
    } on Object catch (e) {
      if (gen != _generation || who != me?.id) return;
      usageConfirming = false;
      usageConfirmFailure = LoadFailure.of(e);
      notifyListeners();
      // 서버는 적었는데 답만 끊겼을 수 있다 — 한 번 다시 읽어, 적혔으면 실패라고 두지 않는다.
      await loadProviderUsage();
      if (gen != _generation || who != me?.id) return;
      if (usageConfirmFailure != null && providerUsage?.needsNotice == false) {
        usageConfirmFailure = null;
        usageJustConfirmed = true;
        notifyListeners();
      }
    }
  }

  /// 화면을 떠나면 「확인했다」 한 줄과 저장 실패 까닭, 새로고침을 누른 직후의 한 줄을 걷는다.
  void leaveUsage() {
    _noteUsage(null);
    usageJustConfirmed = false;
    usageConfirmFailure = null;
  }

  // ── API 키 사용량 ───────────────────────────────────────────────────

  /// 마지막으로 읽은 값. 키가 쓰인 주소와 모델이 들어 있어 메모리에만 둔다.
  KeyUsageHeld? _keyUsage;
  int _keyUsageSeq = 0;

  /// 지금 다시 읽는 중이다.
  bool keyUsageReading = false;

  /// 볼 기간. 이 기기에서 마지막에 고른 것이다.
  int keyUsagePeriod = keyUsageDefaultDays;
  bool _keyUsagePeriodRead = false;

  /// 누구의 값인가 — 커뮤니티와 계정. 같은 서버에 계정 둘로 들어올 수 있어 둘 다 쓴다.
  String get _usageScope => '${baseUrl ?? ''}|${me?.id ?? ''}';

  /// 지금 사람의 값만 준다. 커뮤니티나 계정이 바뀌는 사이에 앞사람의 값을 그리지 않는다.
  KeyUsageHeld get keyUsage {
    final scope = _usageScope;
    final held = _keyUsage;
    return held != null && held.scope == scope ? held : KeyUsageHeld(scope: scope);
  }

  /// 키 목록과 고른 기간의 사용량을 읽는다. 또 부르면 앞에 보낸 요청의 답은 버린다.
  Future<void> loadKeyUsage() async {
    final api = _api;
    if (api == null || me == null) return;
    final seq = ++_keyUsageSeq;
    keyUsageReading = true;
    try {
      await _readKeyUsage(api, seq);
    } finally {
      // 뒤에 보낸 읽기가 있으면 그쪽이 끝낸다.
      if (seq == _keyUsageSeq) {
        keyUsageReading = false;
        notifyListeners();
      }
    }
  }

  Future<void> _readKeyUsage(ApiClient api, int seq) async {
    final gen = _generation;
    final scope = _usageScope;
    bool stale() => seq != _keyUsageSeq || gen != _generation || scope != _usageScope;
    if (!_keyUsagePeriodRead) {
      final saved = await _usageDaysStore.load();
      if (stale()) return;
      _keyUsagePeriodRead = true;
      if (keyUsageDays.contains(saved)) keyUsagePeriod = saved!;
    }
    final (usage, keys) = await (_attempt(() => api.keyUsage(keyUsagePeriod)), _attempt(api.execKeys)).wait;
    if (stale()) return;
    final last = keyUsage;
    final List<ExecKey>? rows = switch (keys) {
      (final List<ExecKey> got, null) => got,
      // 키를 둘 수 없는 사람(손님)이거나 키를 한곳에서 다루지 않는 서버다. 보일 키가 없을 뿐 고장이 아니다.
      (_, ApiError(status: 403 || 404)) => const [],
      _ => null,
    };
    _keyUsage = switch (usage) {
      (null, null) || (_, ApiError(status: 404)) => KeyUsageHeld(scope: scope, on: false),
      (final KeyUsage got, _) => KeyUsageHeld(
          scope: scope,
          on: true,
          usage: got,
          keys: rows ?? last.keys,
          recentDeleted: got.deletedKeyUsedRecently,
          failed: rows == null,
        ),
      _ => KeyUsageHeld(
          scope: scope,
          on: last.on,
          usage: last.usage,
          keys: rows ?? last.keys,
          recentDeleted: last.recentDeleted,
          // 꺼진 서버라고 이미 답했으면 한 번 못 읽었다고 칸을 세우지 않는다.
          failed: last.on != false,
        ),
    };
  }

  static Future<(T?, Object?)> _attempt<T>(Future<T> Function() run) async {
    try {
      return (await run(), null);
    } on Object catch (e) {
      return (null, e);
    }
  }

  /// 기간을 바꾼다. 앞 기간의 수는 바로 걷는다 — 새 기간 아래에 두면 틀린 수다.
  Future<void> setKeyUsagePeriod(int days) {
    if (days == keyUsagePeriod) return Future.value();
    keyUsagePeriod = days;
    _keyUsagePeriodRead = true;
    unawaited(_usageDaysStore.save(days));
    _forgetKeyUsageNumbers(keepUsage: false);
    return loadKeyUsage();
  }

  /// 키 사용량만 다시 읽는다(↻). 서버가 센 값이라 기기에 묻지 않는다.
  Future<void> refreshKeyUsage() {
    final run = loadKeyUsage();
    notifyListeners();
    return run;
  }

  /// 「다시 시도」 — 누른 것이 보이게 실패 띠를 걷고 읽는다.
  Future<void> retryKeyUsage() {
    _forgetKeyUsageNumbers(keepUsage: true);
    return loadKeyUsage();
  }

  void _forgetKeyUsageNumbers({required bool keepUsage}) {
    final h = keyUsage;
    // 첫 답도 못 받은 채 띠를 걷으면 칸이 통째로 사라졌다 선다 — 그때는 띠를 둔다.
    _keyUsage = KeyUsageHeld(
      scope: h.scope,
      on: h.on,
      usage: keepUsage ? h.usage : null,
      keys: h.keys,
      recentDeleted: h.recentDeleted,
      failed: h.failed && h.on == null,
    );
    notifyListeners();
  }

  // ── 나중에 볼 메시지(#219) ─────────────────────────────────────────────

  /// 담아 둔 메시지 id(할 것·완료 둘 다). 시트의 「담기/빼기」와 줄 위 표식이 이것을 본다.
  final Set<String> savedIds = {};

  /// 할 것 개수 — 홈 카드 「저장 N」.
  int savedOpenCount = 0;

  /// 저장 화면의 두 칸. 화면을 열 때 읽는다(소켓 동기화는 다음 단계).
  final Map<SavedState, List<SavedEntry>> saved = {SavedState.open: [], SavedState.done: []};
  final Map<SavedState, LoadState> savedLoad = {SavedState.open: LoadState.loading, SavedState.done: LoadState.loading};

  bool isSaved(String messageId) => savedIds.contains(messageId);

  /// 요약을 다시 받는다. **실패는 조용히 넘긴다** — 표식과 숫자가 낡을 뿐 다른 화면은 멀쩡하고, 다음
  /// 담기·다시 붙기에서 다시 받는다. 들어갈 때 이것 때문에 막히면 안 된다.
  Future<void> loadSavedSummary() async {
    final api = _api;
    if (api == null) return;
    final gen = _generation;
    try {
      final summary = await api.savedSummary();
      if (gen != _generation) return;
      savedIds
        ..clear()
        ..addAll(summary.messageIds);
      savedOpenCount = summary.openCount;
      notifyListeners();
    } on Object {
      // 위 주석.
    }
  }

  /// 한 칸을 읽는다. 이미 보이는 목록은 다시 읽는 동안 그대로 둔다(인박스와 같은 판단).
  Future<void> loadSaved(SavedState state) async {
    final api = _api;
    if (api == null) return;
    // **첫 await 전에 알리지 않는다** — 화면이 그리는 중에 부를 수 있다. 처음 상태가 이미 loading 이라
    // 다시 시도(failed → loading)일 때만 알린다. 그때는 사람이 누른 뒤라 그리는 중이 아니다.
    if (savedLoad[state] == LoadState.failed) {
      savedLoad[state] = LoadState.loading;
      notifyListeners();
    }
    final gen = _generation;
    _savedReadsInFlight++;
    try {
      final entries = await api.savedMessages(state);
      if (gen != _generation) return;
      final list = saved[state]!
        ..clear()
        ..addAll(entries);
      // 답을 기다리는 옮기기를 겹친다 — 떠난 줄은 빼고, 들어온 줄은 없으면 끼운다.
      for (final moved in _savedMoving.values) {
        if (moved.state == state) {
          if (!list.any((e) => e.messageId == moved.messageId)) _insertSaved(list, moved);
        } else {
          list.removeWhere((e) => e.messageId == moved.messageId);
        }
      }
      savedLoad[state] = LoadState.loaded;
    } on Object catch (e) {
      if (gen != _generation) return;
      failures['saved-${state.name}'] = LoadFailure.of(e);
      if (savedLoad[state] != LoadState.loaded) savedLoad[state] = LoadState.failed;
    } finally {
      // 겹치기를 **마친 뒤에** 끝난 옮기기를 걷는다 — 먼저 걷으면 이 (옛) 목록이 옮긴 줄을 되살린다.
      if (gen == _generation && --_savedReadsInFlight == 0) {
        _savedSettled.forEach(_savedMoving.remove);
        _savedSettled.clear();
      }
    }
    notifyListeners();
  }

  /// 지금 읽어 둔 칸 중 그 메시지가 있는 칸. 모르면 `null`(칸을 아직 안 읽었거나 담기지 않았다).
  SavedState? savedStateOf(String messageId) {
    for (final state in SavedState.values) {
      if (saved[state]!.any((e) => e.messageId == messageId)) return state;
    }
    return null;
  }

  /// 담는다. 서버가 받은 **뒤에** 표식을 세운다 — 낙관적으로 세웠다 지우면 표식이 깜빡인다.
  ///
  /// [restore] 가 done 이면 담은 뒤 완료로 되돌린다 — 완료 칸에서 뺀 것을 「되돌리기」하면 원래 칸으로
  /// 가야 한다(서버는 새로 담은 행을 할 것으로 만든다, designer #1231 n1). PATCH 까지 끝낸 **뒤에** 목록을
  /// 다시 읽는다 — 그 사이에 읽으면 할 것 칸에 잠깐 섰다가 사라진다.
  ///
  /// 기다리는 사이 계정이 바뀌었으면 화면에 붓지 않는다(security #1231 n1) — 새 계정 화면에 옛 계정의
  /// 표식이 서면 안 된다.
  Future<void> saveMessage(String messageId, {SavedState restore = SavedState.open}) async {
    final gen = _generation;
    final api = _api!;
    await api.saveMessage(messageId);
    if (restore == SavedState.done) await api.setSavedState(messageId, SavedState.done);
    if (gen != _generation) return;
    savedIds.add(messageId);
    notifyListeners();
    // 숫자와 열어 둔 목록은 서버의 사실로 맞춘다 — 완료에 있던 것을 다시 담으면 할 것으로 돌아간다.
    unawaited(loadSavedSummary());
    for (final state in SavedState.values) {
      if (savedLoad[state] == LoadState.loaded) unawaited(loadSaved(state));
    }
  }

  /// 뺀다. 두 칸 어디에 있든 줄을 지운다.
  Future<void> unsaveMessage(String messageId) async {
    final gen = _generation;
    await _api!.unsaveMessage(messageId);
    if (gen != _generation) return;
    savedIds.remove(messageId);
    for (final list in saved.values) {
      list.removeWhere((e) => e.messageId == messageId);
    }
    notifyListeners();
    unawaited(loadSavedSummary());
  }

  /// 할 것 ↔ 완료 옮기기: id → 옮겨 간 칸의 모양(state 는 이미 새 칸). [loadSaved] 가 서버가 아직
  /// 반영하기 전의 목록을 받아도 옮긴 줄이 되살아나거나 사라지지 않게 겹친다. 답이 와도(성공) 그 전에
  /// 떠난 읽기가 남아 있으면 그 읽기가 옛 목록을 가져오므로, 날아가는 읽기가 없어질 때까지 둔다.
  final _savedMoving = <String, SavedEntry>{};
  final _savedSettled = <String>{};
  var _savedReadsInFlight = 0;

  /// 할 것 ↔ 완료. **줄을 먼저 옮기고**(낙관적) 요청은 뒤에서 보낸다 — 서버 답(~0.4초)을 기다리는 동안
  /// 줄이 제자리에 서 있었다(데스크톱 #1347 과 같은 동작). 줄마다 따로 돈다 — 연달아 눌러도 서로를
  /// 기다리지 않는다. 실패하면 **그 줄만** 원래 칸·원래 자리로 되돌리고 던진다(부르는 화면이 알린다).
  /// 옮긴 칸은 읽어 둔 때만 끼운다 — 안 읽었으면 열 때 서버에서 읽는다.
  Future<void> setSavedState(String messageId, SavedState next) async {
    final gen = _generation;
    final api = _api!;
    if (_savedMoving.containsKey(messageId)) return;
    final fromState = next == SavedState.open ? SavedState.done : SavedState.open;
    final from = saved[fromState]!;
    final at = from.indexWhere((e) => e.messageId == messageId);
    SavedEntry? original;
    if (at >= 0) {
      original = from.removeAt(at);
      final moved = original.withState(next);
      _savedMoving[messageId] = moved;
      if (savedLoad[next] == LoadState.loaded) _insertSaved(saved[next]!, moved);
    }
    final delta = next == SavedState.open ? 1 : -1;
    savedOpenCount = (savedOpenCount + delta).clamp(0, 1 << 30);
    notifyListeners();
    try {
      await api.setSavedState(messageId, next);
    } on Object {
      if (gen != _generation) rethrow;
      _savedMoving.remove(messageId);
      _savedSettled.remove(messageId);
      saved[next]!.removeWhere((e) => e.messageId == messageId);
      if (original != null && savedLoad[fromState] == LoadState.loaded) {
        final list = saved[fromState]!..removeWhere((e) => e.messageId == messageId);
        list.insert(at.clamp(0, list.length), original);
      }
      savedOpenCount = (savedOpenCount - delta).clamp(0, 1 << 30);
      notifyListeners();
      rethrow;
    }
    if (gen != _generation) return;
    if (_savedReadsInFlight == 0) {
      _savedMoving.remove(messageId);
    } else {
      _savedSettled.add(messageId);
    }
    unawaited(loadSavedSummary());
  }

  /// 서버 순서(담은 때 새것 먼저)대로 끼운다. 이미 있으면 바꿔 끼운다.
  void _insertSaved(List<SavedEntry> to, SavedEntry entry) {
    to.removeWhere((e) => e.messageId == entry.messageId);
    final pos = to.indexWhere((e) => e.createdAt.isBefore(entry.createdAt));
    to.insert(pos < 0 ? to.length : pos, entry);
  }

  /// DM 의 이름: 나를 뺀 상대들의 이름을 쉼표로. 나 혼자인 DM(메모)이면 내 이름.
  String dmTitle(ChannelRow dm, String myId) {
    String nameOf(String id) {
      final a = accounts[id];
      if (a == null) return id;
      return a.displayName.isNotEmpty ? a.displayName : a.handle;
    }

    final others = dm.memberIds.where((id) => id != myId).toList(growable: false);
    return (others.isEmpty ? [myId] : others).map(nameOf).join(', ');
  }

  // ── 채널 ──────────────────────────────────────────────────────────────

  /// 채널을 연다. 이미 읽어 둔 것이 있으면 **다시 읽지 않는다** — 소켓이 그 뒤를 잇는다.
  Future<void> openChannel(String channelId) async {
    openChannelId = channelId;
    // 자동 멘션은 소켓이 알려 주지 않으므로 열 때마다 새로 읽는다 — 아래의 "이미 읽은 채널" 조기
    // 반환보다 앞이어야 admin 이 바꾼 설정이 다시 열 때 잡힌다.
    unawaited(loadChannelAutoMentions(channelId));
    // 이미 읽어 둔 채널은 다시 읽지 않는다 — 소켓이 그 뒤를 잇는다. **못 읽었던 채널은
    // 다시 읽는다**: 전에는 한 번 실패하면 빈 목록이 남아 "메시지가 없다"로 굳었다.
    if (channelLoad[channelId] == LoadState.loaded ||
        channelLoad[channelId] == LoadState.loading) {
      notifyListeners();
      if (channelLoad[channelId] == LoadState.loaded) unawaited(markChannelInboxRead(channelId));
      return;
    }
    channelLoad[channelId] = LoadState.loading;
    olderFailed.remove(channelId);
    notifyListeners();
    final gen = _generation;
    try {
      final mark = _liveSeq;
      final page = await _firstPage(_api!, channelId);
      if (gen != _generation) return;
      final rows = _pageRows(page.messages, mark);
      final ids = {for (final m in page.messages) m.id};
      rows.addAll(_liveAfter(mark, ids, (m) => m.channelId == channelId));
      messages[channelId] = rows..sort((a, b) => a.seq.compareTo(b.seq));
      channelHasMore[channelId] = page.hasMore;
      channelLoad[channelId] = LoadState.loaded;
    } on Object catch (e) {
      if (gen != _generation) return;
      messages.remove(channelId);
      failures[channelId] = LoadFailure.of(e);
      channelLoad[channelId] = LoadState.failed;
      notifyListeners();
      return;
    }
    notifyListeners();
    // 본문 줄이 화면을 채울 만큼 안 되면 **더 받아 온다.** 첫 페이지는 본문 줄(`feed`) 기준이라 과거가 남았으면
    // 보통 이미 [feedPageSize] 줄이 서 있다 — 이 고리는 본문 줄 페이지가 실패해 섞인 행으로 물러났을 때나
    // 서버가 줄을 덜 줬을 때의 안전망이다(실기기 #task 에서 맨 아래 글 하나만 보였다).
    for (var i = 0; i < maxBackfillPages; i++) {
      final roots = (messages[channelId] ?? const <MessageRow>[]).where((m) => m.inChannelFeed).length;
      if (roots >= minVisibleRoots || channelHasMore[channelId] != true) break;
      if (!await loadOlder(channelId)) break;
    }
    if (gen != _generation) return;
    // 응답을 기다리는 사이 다른 채널로 갔으면 한 줄도 못 본 채널이다 — inbox 는 읽음으로 하지 않는다.
    if (openChannelId == channelId) unawaited(markChannelInboxRead(channelId));
    await markRead(channelId);
  }

  /// 다시 붙은 뒤 최신 쪽을 갈아 끼울 때([_resyncChannel]) 받는 섞인 행 수. 서버 상한(500)이다.
  static const channelPageSize = 500;

  /// 본문 줄(`feed`) 페이지 하나의 줄 수 — 첫 열기와 위로 밀 때([loadOlder])가 같이 쓴다. 서버 상한(100,
  /// `FEED_LIMIT_MAX`)이고 데스크톱 `FEED_PAGE_LIMIT` 과 같다. 피드 줄은 스레드 집계를 달고 오므로 비용이 줄 수에
  /// 비례한다 — 섞인 행 500 개를 받아 대부분 답글로 걸러 내던 것보다 적게 받고 화면에는 더 많이 선다.
  static const feedPageSize = 100;

  /// 첫 열기에서 본문 줄 페이지와 **같이** 받는 최신 섞인 행 수. 본문 줄만 받으면 그 뒤에 달린 최신 답글이
  /// 손에 없어 읽음 위치(가장 큰 seq)가 덜 올라간다 — 데스크톱 `requestFirstPage` 와 같은 모양이다.
  static const latestPageSize = 100;

  /// 본문 줄 **첫** 페이지를 물을 때의 `before` — 어떤 seq 보다도 크다(데스크톱 `FEED_HEAD_BEFORE`).
  /// 서버의 `feed` 는 `before` 와만 받는다.
  static const feedHeadBefore = 9007199254740991;

  /// 첫 페이지 = 본문 줄 최신 [feedPageSize] 줄(`feed`) + 최신 섞인 행 [latestPageSize] 개를 함께 물어 합친 것.
  ///
  /// - 본문 줄 페이지가 화면을 세운다 — 답글이 몰린 채널에서도 최상위가 비지 않는다.
  /// - 최신 행 페이지는 최신 끝(답글 포함)을 맞춘다. 본문 줄 [feedPageSize] 줄은 전체 최신 [latestPageSize] 행보다
  ///   아래에서 시작하므로 이 행들은 본문 줄 페이지가 말하는 구간 안에 든다.
  /// - `hasMore` 는 본문 줄 페이지의 것이다 — [loadOlder] 가 같은 기준으로 잇는다.
  /// - 한쪽이 실패하면 다른 쪽으로 물러난다. 둘 다 실패하면 본문 줄 쪽의 오류를 던진다.
  Future<MessagePage> _firstPage(ApiClient api, String channelId) async {
    final feedReq = api.messages(channelId, before: feedHeadBefore, limit: feedPageSize, feed: true);
    final latestReq = api.messages(channelId, limit: latestPageSize);
    MessagePage? feed;
    MessagePage? latest;
    Object? feedError;
    StackTrace? feedStack;
    try {
      feed = await feedReq;
    } on Object catch (e, st) {
      feedError = e;
      feedStack = st;
    }
    try {
      latest = await latestReq;
    } on Object {
      latest = null;
    }
    if (feed == null) {
      if (latest != null) return latest;
      Error.throwWithStackTrace(feedError!, feedStack!);
    }
    if (latest == null) return feed;
    final byId = <String, MessageRow>{for (final m in feed.messages) m.id: m};
    for (final m in latest.messages) {
      byId[m.id] = m;
    }
    return MessagePage(
      messages: byId.values.toList()..sort((a, b) => a.seq.compareTo(b.seq)),
      hasMore: feed.hasMore,
    );
  }

  /// 채널을 열었을 때 이만큼의 최상위 글은 보이게 한다. 모자라면 [maxBackfillPages] 까지 더 받는다.
  static const minVisibleRoots = 20;

  /// 채널을 열 때 더 받는 페이지 상한. 서버가 줄을 덜 주고 `hasMore` 만 말해도 끝없이 받지 않게 한다 —
  /// 그 뒤는 사람이 위로 밀 때 [loadOlder] 가 받는다.
  static const maxBackfillPages = 3;

  /// 이전 페이지(더 오래된 것)를 받는다. 받은 것이 있으면 `true`.
  ///
  /// **본문 줄(`feed`) 기준**이다 — 가장 오래된 본문 줄 앞의 본문 줄 [feedPageSize] 줄을 묻고, `hasMore` 도 본문 줄이
  /// 더 남았는가다. 섞인 행 500 개를 물으면 답글 많은 채널에서 화면에 늘어나는 줄이 몇 없어 위로 밀 때마다
  /// 또 불렀다(증상 4). 답글은 스레드를 열 때 따로 받고, 본문 줄은 답글 수를 집계로 달고 온다.
  ///
  /// 채널 화면이 목록 맨 위에 닿으면 부른다. 겹쳐 부르면 한 번만 간다. 실패해도 **던지지 않는다**
  /// — 이미 보이는 것을 지우지 않고 [olderFailed] 에 적는다. 그 뒤로는 [retryOlder] 만 다시 간다.
  Future<bool> loadOlder(String channelId) async {
    final list = messages[channelId];
    if (list == null || list.isEmpty) return false;
    if (channelHasMore[channelId] != true ||
        loadingOlder.contains(channelId) ||
        olderFailed.contains(channelId)) {
      return false;
    }
    loadingOlder.add(channelId);
    notifyListeners();
    final gen = _generation;
    try {
      final mark = _liveSeq;
      // 커서는 가장 오래된 **본문 줄**이다 — 손에 든 더 오래된 답글(실시간 등)을 커서로 쓰면 그 사이 본문 줄을 건너뛴다.
      final oldestFeed = list.where((m) => m.inChannelFeed).map((m) => m.seq).fold<int?>(
          null, (a, b) => a == null || b < a ? b : a);
      final page = await _api!.messages(
          channelId, before: oldestFeed ?? list.first.seq, limit: feedPageSize, feed: true);
      if (gen != _generation) return false;
      channelHasMore[channelId] = page.hasMore;
      final current = messages[channelId];
      if (current == null) return false;
      final seen = current.map((m) => m.seq).toSet();
      final older = _pageRows(page.messages.where((m) => !seen.contains(m.seq)), mark);
      if (older.isEmpty) return false;
      messages[channelId] = [...older, ...current]..sort((a, b) => a.seq.compareTo(b.seq));
      return true;
    } on Object {
      if (gen == _generation) olderFailed.add(channelId);
      return false;
    } finally {
      // 세대가 바뀌었으면 새 세션의 잠금이다 — 옛 요청이 풀지 않는다.
      if (gen == _generation) {
        loadingOlder.remove(channelId);
        notifyListeners();
      }
    }
  }

  /// "이전 메시지를 불러오지 못했다 · 다시 시도" 를 눌렀다. 못 받은 표시를 걷고 한 번 더 간다.
  Future<bool> retryOlder(String channelId) {
    olderFailed.remove(channelId);
    return loadOlder(channelId);
  }

  /// 이모지를 누르거나 뗀다.
  ///
  /// **화면을 먼저 고치지 않는다**(낙관적 갱신을 하지 않는다). 리액션은 서버가 델타를
  /// 되쏘아 주므로 그것으로 화면이 선다 — 미리 고치면 실패했을 때 되돌릴 자리가
  /// 생기고, 되돌리는 코드는 거의 시험되지 않는다.
  Future<void> toggleReaction(String channelId, String messageId, String emoji) async {
    final mine = me?.id;
    if (mine == null) return;
    final message = _findMessage(channelId, messageId);
    final pressed = message?.reactions
            .any((r) => r.emoji == emoji && r.accountIds.contains(mine)) ??
        false;
    if (pressed) {
      await _api!.removeReaction(channelId, messageId, emoji);
    } else {
      await _api!.addReaction(channelId, messageId, emoji);
    }
  }

  /// 내 글을 고친다. 응답(고쳐진 행)으로 바로 덮는다 — 소켓이 같은 행을 또 주면 같은 자리에 선다.
  Future<void> editMessage(String channelId, String messageId, String body) async {
    final updated = await _api!.editMessage(channelId, messageId, body);
    _upsertMessage(updated);
  }

  /// 지운다. 소켓을 기다리지 않고 응답으로 바로 고친다 — 끊긴 동안 지운 글이 남아 보이면 안 된다.
  ///
  /// 답글이 남은 스레드 머리는 서버가 자리표시자 행을 돌려준다 — 그때는 **빼지 않고 덮는다.**
  /// 빼면 소켓의 `message.updated` 가 응답보다 먼저 온 경우 살아 있는 답글로 들어갈 머리가 사라진다.
  Future<void> deleteMessage(String channelId, String messageId) async {
    final tombstone = await _api!.deleteMessage(channelId, messageId);
    if (tombstone != null) {
      _upsertMessage(tombstone);
    } else {
      _removeMessage(channelId, messageId);
    }
  }

  /// 스레드 답글을 채널에도 올리거나(`true`) 채널에서 거둔다(`false`).
  Future<void> setAlsoInChannel(String channelId, String messageId, bool on) async {
    final updated = on
        ? await _api!.postToChannel(channelId, messageId)
        : await _api!.recallFromChannel(channelId, messageId);
    _upsertMessage(updated);
  }

  /// 여기부터 안 읽음. 경계는 이 메시지 **앞**이다 — 데스크톱 `markChannelUnread` 와 같은 셈.
  /// 내 글은 안 읽은 수에 들지 않는다(서버도 빼고 센다).
  Future<void> markUnreadFrom(MessageRow message) async {
    final channelId = message.channelId;
    await _api!.markUnread(channelId, message.seq);
    final current = reads[channelId];
    final last = current?.lastReadSeq ?? message.seq - 1;
    final boundary = last < message.seq - 1 ? last : message.seq - 1;
    final mine = me?.id;
    final unread = (messages[channelId] ?? const <MessageRow>[])
        .where((m) => m.seq > boundary && m.authorId != mine)
        .length;
    reads[channelId] = ReadState(channelId: channelId, lastReadSeq: boundary, unread: unread);
    notifyListeners();
  }

  /// 채널 목록·열린 스레드·받아 둔 루트에서 한 메시지를 뺀다. 소켓 `message.deleted` 와 내 삭제가 같이 쓴다.
  void _removeMessage(String channelId, String messageId) {
    // 지운 줄도 차례를 올린다 — 지우기 전에 보낸 페이지가 늦게 와서 그 줄을 되살리지 않게.
    _touch(messageId);
    _liveRows[messageId] = null;
    messages[channelId]?.removeWhere((m) => m.id == messageId);
    for (final list in threads.values) {
      list.removeWhere((m) => m.id == messageId && m.channelId == channelId);
    }
    // 띠가 세어 둔 새 답글이 지워졌으면 수에서도 뺀다.
    for (final root in threadTailNew.keys.toList()) {
      final set = threadTailNew[root]!..remove(messageId);
      if (set.isEmpty) threadTailNew.remove(root);
    }
    notifyListeners();
  }

  /// 링크가 가리키는 메시지가 **어디에 있는가**(채널·스레드). 이미 읽어 둔 것이면 왕복하지 않는다.
  ///
  /// 실패는 **던진다** — 404(없다)·403(못 보는 대화)·연결 실패마다 사람에게 할 말이 다르고, 그것은
  /// 화면이 정한다(데스크톱 `openMessage` 와 같은 세 갈래). 그 사이 커뮤니티·계정이 바뀌었으면
  /// `null` — 옛 서버의 답으로 새 커뮤니티 안을 돌아다니면 안 된다.
  ///
  /// 찾은 것이 스레드 루트(최상위 글)면 [threadRoots] 에 넣어 둔다 — 링크를 따라 연 스레드 화면이
  /// 채널에 아직 안 실린 옛 글이라도 루트를 바로 그린다.
  Future<MessageRow?> locateMessage(String messageId) async {
    final cached = _findCachedMessage(messageId);
    if (cached != null) return cached;
    final gen = _generation;
    final found = await _api!.message(messageId);
    if (gen != _generation) return null;
    if (found.threadRootId == null) threadRoots.putIfAbsent(found.id, () => found);
    return found;
  }

  /// 찾기 결과 순서. 기본은 관련도(서버 기본과 같다), 마지막에 고른 것을 기기에 하나 기억한다.
  SearchSort searchSort = SearchSort.relevance;
  bool _searchSortLoaded = false;

  /// 기억해 둔 순서를 한 번 읽는다. 그 사이 사람이 이미 골랐으면 읽은 값으로 덮지 않는다.
  Future<void> loadSearchSort() async {
    if (_searchSortLoaded) return;
    _searchSortLoaded = true;
    final raw = await _recentStore.loadSort();
    final saved = SearchSort.values.where((s) => s.name == raw).firstOrNull;
    if (saved == null || saved == searchSort) return;
    searchSort = saved;
    notifyListeners();
  }

  Future<void> setSearchSort(SearchSort sort) async {
    _searchSortLoaded = true;
    if (sort == searchSort) return;
    searchSort = sort;
    notifyListeners();
    await _recentStore.saveSort(sort.name);
  }

  /// 찾기 화면을 열 때 부른다. 커뮤니티가 바뀌었으면 그 커뮤니티 것으로 갈아 낀다.
  Future<void> loadRecentSearches() async {
    final key = activeKey;
    if (key == null) return;
    final list = await _recentStore.load(key);
    if (key != activeKey) return;
    recentSearches = list;
    _recentFor = key;
    notifyListeners();
  }

  /// 찾은 말을 앞에 세운다(같은 말은 한 번만, 대소문자 무시).
  Future<void> rememberSearch(String query) async {
    final q = query.trim();
    final key = activeKey;
    if (q.isEmpty || key == null) return;
    final epoch = _recentEpoch[key] ?? 0;
    final base = _recentFor == key ? recentSearches : await _recentStore.load(key);
    final next = [q, ...base.where((s) => s.toLowerCase() != q.toLowerCase())].take(recentSearchMax).toList(growable: false);
    await _setRecent(key, next, epoch);
  }

  /// 하나 지우기(`query` 가 null 이면 전부).
  Future<void> forgetSearch(String? query) async {
    final key = activeKey;
    if (key == null) return;
    final epoch = _recentEpoch[key] ?? 0;
    final base = _recentFor == key ? recentSearches : await _recentStore.load(key);
    await _setRecent(key, query == null ? const [] : base.where((s) => s != query).toList(growable: false), epoch);
  }

  Future<void> _setRecent(String key, List<String> next, int epoch) async {
    // 그 사이 이 커뮤니티에서 로그아웃했으면 쓰지 않는다 — `rememberSearch` 가 보관본을 읽는 await
    // 사이에 로그아웃이 보관본을 지우면, 여기서 쓰는 순간 지운 최근 찾은 말이 되살아난다(security 찾기 F2 r1).
    // 로그아웃은 **첫 await 전에** 이 수를 올리므로, 시작할 때 쥔 수와 다르면 버린다.
    if ((_recentEpoch[key] ?? 0) != epoch) return;
    if (key == activeKey) {
      recentSearches = next;
      _recentFor = key;
      notifyListeners();
    }
    await _recentStore.save(key, next);
  }

  /// 메시지 찾기. 실패는 **던진다** — 할 말(연결·서버·권한)은 화면이 정한다([LoadFailure.of]).
  /// 그 사이 커뮤니티·계정이 바뀌었으면 `null` — 옛 서버의 결과를 새 커뮤니티 화면에 그리면 안 된다.
  Future<MessagePage?> searchMessages(String query,
      {String? channelId, String? threadRootId, int offset = 0, SearchSort? sort}) async {
    final gen = _generation;
    final page = await _api!.search(query, channelId: channelId, threadRootId: threadRootId, offset: offset, sort: sort);
    if (gen != _generation) return null;
    return page;
  }

  MessageRow? _findCachedMessage(String messageId) {
    for (final list in [...messages.values, ...threads.values]) {
      for (final m in list) {
        if (m.id == messageId) return m;
      }
    }
    return threadRoots[messageId];
  }

  MessageRow? _findMessage(String channelId, String messageId) {
    for (final list in [messages[channelId], ...threads.values]) {
      if (list == null) continue;
      for (final m in list) {
        if (m.id == messageId) return m;
      }
    }
    final root = threadRoots[messageId];
    return root != null && root.channelId == channelId ? root : null;
  }

  /// 여기까지 읽었다고 알린다. **화면이 그 채널을 보고 있을 때만** 부른다.
  ///
  /// 안 읽은 수를 화면에서 먼저 0 으로 만든다 — 서버 왕복을 기다리면 사람이 채널을
  /// 열었는데 배지가 남아 있고, 그건 "안 읽은 것이 또 있나" 로 읽힌다.
  Future<void> markRead(String channelId) async {
    final list = messages[channelId];
    if (list == null || list.isEmpty) return;
    final last = list.last.seq;
    final current = reads[channelId];
    if (current != null && current.lastReadSeq >= last) return;
    reads[channelId] = ReadState(channelId: channelId, lastReadSeq: last, unread: 0);
    notifyListeners();
    try {
      await _api!.markRead(channelId, last);
    } on Object {
      // 못 알렸으면 다음에 다시 알린다. 화면을 되돌리지는 않는다 — 사람은 이미 읽었고,
      // 배지가 다시 살아나는 것이 더 이상하다.
    }
  }

  void closeChannel() {
    openChannelId = null;
    notifyListeners();
  }

  /// 말한다. 멘션이 들어 있으면 **이것이 에이전트를 부르는 것**이다.
  ///
  /// [threadRootId] 를 주면 그 스레드의 답글이 된다. 붙여 둔 첨부가 있으면 함께 간다.
  ///
  /// 보낼 수 없으면(첨부가 아직 올라가는 중) `false` 다 — 그때 화면은 작성칸을 **비우지 않는다.**
  /// 보내다 실패한 것은 `true` 다: 그 말은 [failedSends] 에 남아 목록 안에서 다시 보낸다.
  ///
  /// [agentModels] 는 작성칸 모델 칩으로 고른 값(서버 079)이다. 두 축이 다 빈 값은 "그 스레드의
  /// 지정 해제" 이므로 **걸러 내지 않는다** — 무엇을 실을지는 화면(`picksForBody`)이 이미 정했다.
  Future<bool> send(
    String channelId,
    String body, {
    String? threadRootId,
    Map<String, ({String? model, String? effort})> agentModels = const {},
  }) async {
    final key = threadRootId ?? channelId;
    final ids = (pending[key] ?? const <PendingAttachment>[])
        .where((p) => p.attachment != null)
        .map((p) => p.attachment!.id)
        .toList(growable: false);
    // **올리는 중인 것이 남아 있으면 보내지 않는다.** 보내 버리면 그 파일은 메시지에
    // 안 붙고, 사람은 붙였다고 믿는다.
    // 화면이 보내기 버튼을 잠그므로(`isUploading`) 여기 닿는 것은 버그다 — 그래도 글을
    // 잃지 않게 `false` 를 돌려 작성칸이 비우지 않게 한다.
    if (isUploading(key)) return false;
    // 옛 답글 창에서 답을 보내면 **먼저 최신 묶음으로 옮긴다**(designer m3) — 그냥 보내면 내 글이 옛 창 끝에
    // 붙고 그 아래에 「최신 답글로 ↓」가 남아, 방금 쓴 글이 마지막이 아닌 것처럼 보인다. 옮기기에 실패해도
    // 글은 보낸다(글을 잃지 않는 쪽이 먼저다 — 띠는 「다시 시도」로 남는다).
    //
    // **기다리는 사이 세션이 바뀌면 보내지 않는다**(보내기 전 세션 확인). 세대가 다르면 `false` 로 돌려
    // 작성칸이 글을 비우지 않게 한다 — 첨부도 그래서 기다린 뒤에 뗀다.
    if (threadRootId != null && threadTailMissing.contains(threadRootId)) {
      final gen = _generation;
      await jumpToLatestReplies(channelId, threadRootId);
      if (gen != _generation) return false;
    }
    pending.remove(key);
    await _post(FailedSend(
      localId: 'local-${_localSeq++}',
      channelId: channelId,
      threadRootId: threadRootId,
      body: body,
      attachmentIds: ids,
      agentModels: [
        for (final e in agentModels.entries)
          {'agentId': e.key, 'model': e.value.model, 'effort': e.value.effort},
      ],
    ));
    return true;
  }

  /// 이 작성칸에 아직 올라가는 첨부가 있는가. 있으면 보내기 버튼이 잠긴다.
  bool isUploading(String key) =>
      (pending[key] ?? const <PendingAttachment>[]).any((p) => p.attachment == null);

  /// 보낸다. 실패하면 **던지지 않고** [failedSends] 에 남긴다 — 던지면 받을 사람이 없어
  /// 글이 조용히 사라졌다(지난 검토의 "조용한 실패").
  Future<void> _post(FailedSend item) async {
    final gen = _generation;
    try {
      final sent = await _api!.postMessage(
        item.channelId,
        item.body,
        threadRootId: item.threadRootId,
        attachmentIds: item.attachmentIds,
        agentModels: item.agentModels,
        idempotencyKey: item.idempotencyKey,
      );
      // 보내는 사이 세션이 바뀌었으면 이 답은 지금 화면의 것이 아니다 — 아무 데도 적지 않는다.
      if (gen != _generation) return;
      final root = item.threadRootId;
      if (root != null && threadTailMissing.contains(root)) {
        // 내 답글은 "새 답글 n개" 에 들지 않는다 — 소켓이 먼저 세어 뒀어도 뺀다.
        _ownTailSent.add(sent.id);
        threadTailNew[root]?.remove(sent.id);
        if (threadTailNew[root]?.isEmpty ?? false) threadTailNew.remove(root);
      }
      _removeFailed(item);
      _upsertMessage(sent);
    } on Object {
      if (gen != _generation) return;
      final key = item.threadRootId ?? item.channelId;
      final list = failedSends.putIfAbsent(key, () => []);
      item.retrying = false;
      if (!list.contains(item)) list.add(item);
      notifyListeners();
    }
  }

  /// 못 보낸 말을 다시 보낸다.
  Future<void> resend(FailedSend item) async {
    if (item.retrying) return;
    item.retrying = true;
    notifyListeners();
    await _post(item);
  }

  /// 못 보낸 말을 버린다.
  void discardFailed(FailedSend item) {
    _removeFailed(item);
    notifyListeners();
  }

  void _removeFailed(FailedSend item) {
    final key = item.threadRootId ?? item.channelId;
    final list = failedSends[key];
    if (list == null) return;
    list.remove(item);
    if (list.isEmpty) failedSends.remove(key);
  }

  // ── 붙여 둔 첨부 ──────────────────────────────────────────────────────

  /// 작성칸 키(채널 id 또는 스레드 루트 id) → 아직 안 보낸 첨부들.
  ///
  /// **채널과 스레드가 따로다.** 둘이 한 목록을 쓰면 채널에서 고른 사진이 스레드 답글에
  /// 딸려 간다 — 사람은 그것을 보내고 나서야 안다.
  final Map<String, List<PendingAttachment>> pending = {};

  /// 파일을 고르자마자 **먼저 올린다.**
  ///
  /// 보낼 때 몰아서 올리지 않는 이유: 그러면 보내기 버튼이 몇 초씩 멈추고, 그 동안
  /// 실패하면 사람은 **친 글까지 잃는다.** 미리 올려 두면 보내기는 id 만 싣는다.
  Future<void> attach(String key, PendingAttachment item, Uint8List bytes) async {
    final list = pending.putIfAbsent(key, () => []);
    item.byteSize ??= bytes.length;
    if (item.preview == null && isPreviewableName(item.filename)) item.preview = bytes;
    list.add(item);
    notifyListeners();
    try {
      final row = await _api!.upload(
        bytes,
        item.filename,
        contentType: item.contentType,
        onProgress: (f) {
          item.progress = f;
          notifyListeners();
        },
      );
      item.attachment = row;
    } on Object {
      // 실패한 것은 **목록에서 뺀다.** 남겨 두면 보내기가 영원히 막힌다(위 가드).
      list.remove(item);
      rethrow;
    } finally {
      notifyListeners();
    }
  }

  void detach(String key, PendingAttachment item) {
    pending[key]?.remove(item);
    if (pending[key]?.isEmpty ?? false) pending.remove(key);
    notifyListeners();
  }

  // ── 스레드 ────────────────────────────────────────────────────────────

  /// 스레드 루트 id → 그 답글들(오름차순).
  ///
  /// 채널 목록과 **따로 둔다**: 채널에는 루트만 실리고 답글은 스레드를 열 때 읽는다.
  /// 한 곳에 섞으면 채널 화면이 답글까지 그리게 되고, 그건 스레드를 만든 이유를 지운다.
  final Map<String, List<MessageRow>> threads = {};

  /// 스레드 루트 id → 스레드 응답에 함께 온 그 루트.
  ///
  /// **서버의 `?thread=` 응답은 루트를 맨 앞에 싣는다**(server `listMessages` 의 thread 갈래).
  /// 그것을 [threads] 에 그대로 두면 스레드 화면이 루트를 머리에 한 번, 답글 자리에 또
  /// 한 번 그린다(2026-10-02 실기기). 그래서 받는 자리에서 갈라 둔다.
  ///
  /// 버리지 않고 여기 두는 이유: 받은 것 탭에서 들어오면 루트가 채널의 최근 페이지보다
  /// 오래돼 [messages] 에 없을 수 있다. 그때 화면 머리는 이 값으로 선다.
  final Map<String, MessageRow> threadRoots = {};

  // ── 멘션 쓰임 ─────────────────────────────────────────────────────────

  /// 계정 id → 내가 그 상대를 부른 기록. 멘션 후보 칩이 자주 부른 순으로 선다
  /// (`lib/mention/usage.dart` 가 무엇을 세는지 적는다).
  ///
  /// 칩 줄은 **글자를 칠 때마다** 다시 그려지므로 매번 세지 않고 담아 둔다. 메시지가
  /// 바뀌는 자리는 모두 [notifyListeners] 를 부르므로 거기서 버린다 — 바뀌는 자리마다
  /// 따로 지우게 하면 하나를 빠뜨리는 순간 순서가 낡는다.
  Map<String, MentionUse> get mentionUse {
    final cached = _mentionUse;
    if (cached != null) return cached;
    final myId = me?.id;
    final counted = myId == null
        ? const <String, MentionUse>{}
        : countMentionUse(
            [
              for (final list in messages.values) ...list,
              for (final list in threads.values) ...list,
              ...threadRoots.values,
            ],
            myId,
          );
    return _mentionUse = counted;
  }

  Map<String, MentionUse>? _mentionUse;

  @override
  void notifyListeners() {
    _mentionUse = null;
    super.notifyListeners();
  }

  /// 스레드 응답 한 페이지를 루트([threadRoots])와 답글([threads])로 나눠 담는다. [asOf] 는 그 조회를
  /// 보내기 직전의 [_liveSeq] — 그 뒤에 실시간으로 바뀐 줄은 덮지 않는다([_fromPage]).
  void _storeThreadPage(String rootId, List<MessageRow> fetched, int asOf) {
    final page = _pageRows(fetched, asOf)
      ..addAll(_liveAfter(asOf, {for (final m in fetched) m.id}, (m) => m.threadRootId == rootId));
    // 최신 페이지를 통째로 받았다 — 꼬리가 비어 있던 사실은 여기서 끝난다.
    threadTailMissing.remove(rootId);
    latestJumpFailed.remove(rootId);
    threadTailNew.remove(rootId);
    _ownTailSent.removeWhere((id) => page.any((m) => m.id == id));
    final replies = <MessageRow>[];
    for (final m in page) {
      if (m.id == rootId) {
        threadRoots[rootId] = m;
        _syncRootPlan(m);
      } else {
        replies.add(m);
      }
    }
    threads[rootId] = replies..sort((a, b) => a.seq.compareTo(b.seq));
  }

  /// 스레드 응답 한 페이지를 이미 있는 답글에 **합친다**(id 로 겹침 제거, seq 순). 점프 창용이다.
  void _mergeThreadPage(String rootId, List<MessageRow> page, int asOf) {
    final byId = <String, MessageRow>{for (final m in threads[rootId] ?? const <MessageRow>[]) m.id: m};
    for (final m in _pageRows(page, asOf)) {
      if (m.id == rootId) {
        threadRoots[rootId] = m;
        _syncRootPlan(m);
      } else {
        byId[m.id] = m;
      }
    }
    threads[rootId] = byId.values.toList()..sort((a, b) => a.seq.compareTo(b.seq));
  }

  /// 스레드를 연다.
  ///
  /// **첫 `await` 전에 `notifyListeners()` 를 부르지 않는다.** 이 함수를 부르는 자리는
  /// 화면의 `didChangeDependencies` 이고 그때는 **빌드 중**이다 — 거기서 알리면
  /// *"setState() called during build"* 로 죽는다. 시험이 잡았고, 실기기였으면 스레드를
  /// 처음 여는 순간 빨간 화면이었다.
  ///
  /// 알리지 않아도 손해가 없다: 화면은 `threads[rootId] ?? []` 를 읽으므로 빈 목록이
  /// 그려지고, 답글이 도착하면 아래에서 알린다.
  ///
  /// [aroundSeq] 를 주면(링크·찾기 결과로 **그 줄에** 가야 할 때) 최신 페이지 대신 **그 seq 를 가운데
  /// 둔 창**을 받는다 — 긴 스레드의 옛 답글은 최신 페이지에 없어, 창 없이는 굴러갈 줄이 아예 없다
  /// (2026-10-06, 링크 이동이 대상으로 안 감). 이미 그 줄이 손에 있으면(또는 스레드를 처음부터 다
  /// 받았으면) 전처럼 최신 페이지를 받는다. 창은 **합친다**: 이미 받은 답글을 버리면 사람이 읽던 최신
  /// 쪽이 사라진다.
  Future<void> openThread(String channelId, String rootId, {int? aroundSeq}) async {
    threads.putIfAbsent(rootId, () => []);
    // 여기서 **알리지 않는다** — 화면이 `didChangeDependencies`(빌드 중)에서 부르므로 알리면
    // "빌드 중 setState" 가 된다. 아직 상태가 없으면 화면은 읽는 중으로 그린다.
    if (threadLoad[rootId] == LoadState.failed) threadLoad[rootId] = LoadState.loading;
    final gen = _generation;
    final have = threads[rootId] ?? const <MessageRow>[];
    final needsWindow = aroundSeq != null &&
        !have.any((m) => m.seq == aroundSeq) &&
        // 루트로 가는 길: 스레드를 처음부터 다 받았으면 루트는 이미 맨 위다.
        !(threadRoots[rootId]?.seq == aroundSeq && threadLoad[rootId] == LoadState.loaded && threadHasMore[rootId] == false);
    try {
      final mark = _liveSeq;
      final page = needsWindow
          ? await _api!.messages(channelId, thread: rootId, around: aroundSeq, limit: _threadPageLimit)
          : await _api!.messages(channelId, thread: rootId, limit: _threadPageLimit);
      if (gen != _generation) return;
      if (needsWindow) {
        // 창 **아래**가 비었는가. 서버는 `around` 아래쪽에 `ceil(limit/2)` 줄까지 준다(services/messages.ts) —
        // 꼭 그만큼 왔으면 그 뒤가 더 있을 수 있고, 모자라면 `around` 뒤를 다 준 것이라 최신까지 들어 있다.
        // 위쪽이 짧아 창 전체는 모자라도 아래쪽만 보면 된다. 손에 든 최신 쪽(이미 받은 답글 중 가장 오래된
        // 것)과 맞닿으면 빈 자리가 없다.
        final windowReplies = page.messages.where((m) => m.id != rootId);
        final after = windowReplies.where((m) => m.seq > aroundSeq).length;
        final windowMax = windowReplies.isEmpty ? null : windowReplies.map((m) => m.seq).reduce(max);
        final heldMin = have.isEmpty ? null : have.map((m) => m.seq).reduce(min);
        final tailCut = after >= (_threadPageLimit / 2).ceil();
        if (tailCut && windowMax != null && (heldMin == null || windowMax < heldMin)) {
          threadTailMissing.add(rootId);
        } else {
          threadTailMissing.remove(rootId);
        }
        _mergeThreadPage(rootId, page.messages, mark);
        // 창 응답의 `hasMore` 는 서버가 늘 `false` 로 준다(과거를 말할 자격이 없는 조회). 답글이 하나라도
        // 왔으면 "더 있을 수 있다"로 두고 위로 밀 때 `before` 로 확인한다 — 끝이면 그 답이 `false` 를 준다.
        threadHasMore[rootId] = page.messages.any((m) => m.id != rootId);
      } else {
        _storeThreadPage(rootId, page.messages, mark);
        threadHasMore[rootId] = page.hasMore;
      }
      olderThreadFailed.remove(rootId);
      threadLoad[rootId] = LoadState.loaded;
    } on Object catch (e) {
      if (gen != _generation) return;
      failures[rootId] = LoadFailure.of(e);
      if (threadLoad[rootId] != LoadState.loaded) threadLoad[rootId] = LoadState.failed;
    }
    notifyListeners();
    unawaited(loadThreadAgentModels(channelId, rootId));
  }

  /// 스레드의 옛 답글 한 페이지를 받는다(`?thread=&before=<가장 오래된 답글>`). 받은 것이 있으면 `true`.
  ///
  /// 채널의 [loadOlder] 와 같은 규칙이다: 겹쳐 부르면 한 번, 실패하면 [olderThreadFailed] 에 적고
  /// 던지지 않는다, 세대가 바뀌면 답을 버린다. 서버가 `hasMore` 를 주지 않으면(옛 서버) 아예 가지 않는다.
  Future<bool> loadOlderThread(String channelId, String rootId) async {
    final list = threads[rootId];
    if (list == null || list.isEmpty) return false;
    if (threadHasMore[rootId] != true ||
        loadingOlderThread.contains(rootId) ||
        olderThreadFailed.contains(rootId)) {
      return false;
    }
    loadingOlderThread.add(rootId);
    notifyListeners();
    final gen = _generation;
    try {
      final mark = _liveSeq;
      final page = await _api!.messages(channelId, thread: rootId, before: list.first.seq, limit: 100);
      if (gen != _generation) return false;
      threadHasMore[rootId] = page.hasMore;
      final current = threads[rootId] ?? const <MessageRow>[];
      final seen = current.map((m) => m.seq).toSet();
      // 루트는 옛 페이지에 실리지 않지만, 실려도 답글로 넣지 않는다.
      final older = _pageRows(page.messages.where((m) => m.id != rootId && !seen.contains(m.seq)), mark);
      if (older.isEmpty) return false;
      threads[rootId] = [...older, ...current]..sort((a, b) => a.seq.compareTo(b.seq));
      return true;
    } on Object {
      if (gen == _generation) olderThreadFailed.add(rootId);
      return false;
    } finally {
      if (gen == _generation) {
        loadingOlderThread.remove(rootId);
        notifyListeners();
      }
    }
  }

  /// 스레드의 "다시 시도". 못 받은 표시를 걷고 한 번 더 간다.
  Future<bool> retryOlderThread(String channelId, String rootId) {
    olderThreadFailed.remove(rootId);
    return loadOlderThread(channelId, rootId);
  }

  /// 스레드 한 페이지의 줄 수(첫 페이지·옛 페이지·점프 창 모두).
  static const int _threadPageLimit = 100;

  /// 「최신 답글로 ↓」 띠([threadTailMissing]) — 창을 버리고 **최신 페이지로 간다**(처음 여는 것과 같은 조회).
  /// 창과 최신 사이를 이어 받지 않는 이유: 사이가 몇 쪽인지 모르고, 사람이 누른 뜻은 "지금 대화로"다.
  /// 옛 답글은 다시 위로 밀면 `before` 로 받는다. 실패하면 [failures] 에 적고 띠는 남긴다(다시 누를 수 있다).
  /// 받는 동안은 [jumpingToLatest] 에, 실패하면 [latestJumpFailed] 에 적는다(designer m1·m2). 받았으면 `true`.
  Future<bool> jumpToLatestReplies(String channelId, String rootId) async {
    if (jumpingToLatest.contains(rootId)) return false;
    jumpingToLatest.add(rootId);
    notifyListeners();
    final gen = _generation;
    var ok = false;
    try {
      final mark = _liveSeq;
      final page = await _api!.messages(channelId, thread: rootId, limit: _threadPageLimit);
      if (gen != _generation) return false;
      _storeThreadPage(rootId, page.messages, mark);
      threadHasMore[rootId] = page.hasMore;
      olderThreadFailed.remove(rootId);
      threadLoad[rootId] = LoadState.loaded;
      ok = true;
    } on Object catch (e) {
      if (gen != _generation) return false;
      failures[rootId] = LoadFailure.of(e);
      latestJumpFailed.add(rootId);
    } finally {
      if (gen == _generation) {
        jumpingToLatest.remove(rootId);
        notifyListeners();
      }
    }
    return ok;
  }

  /// 스레드 루트 id → 에이전트 모델 지정(서버 079). 키가 없으면 아직 못 받았다.
  final Map<String, List<ThreadAgentModel>> threadAgentModels = {};

  /// 받아 둔 계획판(루트 id → 판). 없으면 아직 안 받았거나 계획이 없다.
  final Map<String, ThreadPlanView> threadPlans = {};

  /// 물어 보아 볼 수 없다고 답을 받은 스레드(단계 칩이 제목을 감춘다).
  final Set<String> threadPlanDenied = {};

  /// 물어 보아 답을 받은 스레드 — 판이 없으면 정말 계획이 없다.
  final Set<String> threadPlanChecked = {};

  /// 계획판을 못 받은 스레드 — 시트가 오류와 다시 시도를 보인다. 띠는 루트 행 값으로 그대로 선다.
  final Set<String> threadPlanFailed = {};

  /// 스레드별 마지막 요청 번호. 나중에 시작한 요청이 있으면 먼저 시작한 응답은 버린다.
  final Map<String, int> _threadPlanReq = {};

  /// 계획판을 받는다. 늦게 온 옛 응답은 버린다(데스크톱 R1·R3) — 더 앞선 요청이거나, 들고 있는 판보다 옛 시각이면 덮지 않는다.
  /// rev 는 지웠다 다시 세우면 1로 돌아가므로 시각으로 견준다.
  Future<void> loadThreadPlan(String rootId) async {
    final api = _api;
    if (api == null) return;
    final gen = _generation;
    final req = (_threadPlanReq[rootId] ?? 0) + 1;
    _threadPlanReq[rootId] = req;
    try {
      final plan = await api.threadPlan(rootId);
      if (gen != _generation || _threadPlanReq[rootId] != req) return;
      threadPlanFailed.remove(rootId);
      threadPlanDenied.remove(rootId);
      threadPlanChecked.add(rootId);
      final held = threadPlans[rootId];
      if (plan == null) {
        threadPlans.remove(rootId);
      } else if (held?.updatedAt == null || plan.updatedAt == null || !plan.updatedAt!.isBefore(held!.updatedAt!)) {
        threadPlans[rootId] = plan;
      }
    } on Object catch (e) {
      if (gen != _generation || _threadPlanReq[rootId] != req) return;
      threadPlanFailed.add(rootId);
      if (e is ApiError && (e.status == 403 || e.status == 404)) threadPlanDenied.add(rootId);
    }
    notifyListeners();
  }

  /// 계획판 「시작」 미리보기. 실패는 던진다 — 확인 시트가 사유를 보인다.
  Future<PlanStartPreview> previewPlanStart(String rootId, List<Map<String, String>> steps, String locale) =>
      _api!.planStartPreview(rootId, steps, locale);

  /// 계획판 「시작」. 받은 판을 바로 싣는다 — 이벤트를 기다리면 줄이 늦게 바뀐다. 실패는 던진다.
  Future<PlanStartDone> startPlan(String rootId, List<Map<String, String>> steps, int ifRev, String locale) async {
    final res = await _api!.planStart(rootId, steps, ifRev, locale);
    final plan = res.plan;
    if (plan != null) {
      threadPlans[rootId] = plan;
      notifyListeners();
    }
    return res;
  }

  /// 관리 에이전트를 바꾸거나 비운다. 실패는 던진다.
  Future<void> setPlanManager(String rootId, String? managerId) async {
    final plan = await _api!.setPlanManager(rootId, managerId);
    if (plan != null) {
      threadPlans[rootId] = plan;
      notifyListeners();
    }
  }

  /// 스레드의 모델 지정을 읽는다. 실패는 삼킨다 — 칩이 안 설 뿐 스레드는 열린다.
  Future<void> loadThreadAgentModels(String channelId, String rootId) async {
    try {
      threadAgentModels[rootId] = await _api!.threadAgentModels(channelId, rootId);
      notifyListeners();
    } on Object {
      // 옛 서버(404)·끊김. 키를 남기지 않아 "모른다" 로 둔다.
    }
  }

  /// 스레드 칩에서 정한다(다음 턴부터). 응답으로 바로 고친다 — 같은 사실이 이벤트로 다시 와도 같은 값이다.
  Future<void> setThreadAgentModel(
    String channelId, String rootId, String agentId, String? model, String? effort, {
    String? credentialId,
  }) async {
    final row = await _api!.setThreadAgentModel(channelId, rootId, agentId, model, effort, credentialId: credentialId);
    final rest = (threadAgentModels[rootId] ?? const <ThreadAgentModel>[])
        .where((r) => r.agentId != agentId)
        .toList();
    if (row != null) rest.add(row);
    threadAgentModels[rootId] = rest;
    notifyListeners();
  }

  /// 이 스레드가 먼저 쓰는 연결. 못 읽으면 [fallback](모델과 함께 정한 연결).
  Future<String?> threadFirstLine(String channelId, String rootId, String agentId, {String? fallback}) async {
    try {
      return await _api!.threadFirstLine(channelId, rootId, agentId);
    } on Object {
      return fallback;
    }
  }

  /// 이 스레드에서 모델을 고를 수 있는 연결들. 못 읽으면 빈 목록 — 고르개가 연결 칸을 그리지 않는다.
  Future<List<ThreadLineOption>> threadLineOptions(String channelId, String rootId, String agentId) async {
    try {
      return await _api!.threadLineOptions(channelId, rootId, agentId);
    } on Object {
      return const [];
    }
  }

  /// 칩 고르개의 재료.
  Future<AgentModelOptions> agentModelOptions(String agentId) => _api!.agentModelOptions(agentId);

  // ── 선택 요청 ─────────────────────────────────────────────────────────

  /// 선택지를 고른다. 돌아온 메시지로 **그 자리를 덮어쓴다** — 버튼이 사라지고 고른
  /// 것이 남는다. 누른 뒤에도 버튼이 있으면 사람은 자기가 누른 것을 의심한다.
  /// 권한 카드를 누가 정하나(P1 `decide-check`) — (에이전트, 채널)마다 한 번 받아 둔다. 같은 쌍의 카드는 답이 같다.
  /// 받기 전·실패면 null — 카드는 지금처럼 소유자만 꼴로 그린다. 실패하면 그 키를 지워 다음에 그릴 때 다시 묻는다(n2, 데스크톱과 같다).
  /// 열린 카드는 요청 번호를 붙여 카드마다 묻는다 — 누가 시킨 일인지에 따라 답이 갈린다. 카드가 바뀌거나 앱으로 돌아오면 다시 묻고, 그동안은 앞 답을 둔다.
  final Map<String, DecideCheck> decideChecks = {};
  final Map<String, DecideLoad> _decideLoads = {};
  final Map<String, int> _decideAsked = {};
  final Map<String, DateTime> _decideAt = {};

  /// 누름이 거절돼 앞 답이 틀린 것이 된 카드 — 새 답을 받을 때까지 앞 답을 믿지 않는다.
  final Set<String> _decideDoubt = {};

  static String _decideKey(String agentId, String channelId, String? requestId) =>
      requestId == null ? '$agentId:$channelId' : '$agentId:$channelId:$requestId';

  DecideCheck? decideCheckFor(String agentId, String channelId, {String? requestId}) {
    final key = _decideKey(agentId, channelId, requestId);
    final hit = decideChecks[key];
    if (hit != null) return hit;
    final load = _decideLoads[key];
    // 카드 하나를 두고 물은 것은 [다시 시도]로만 다시 묻는다 — 그릴 때마다 묻지 않는다.
    if (_api != null && (load == null || (requestId == null && load != DecideLoad.loading))) {
      unawaited(recheckDecide(agentId, channelId, requestId: requestId));
    }
    return null;
  }

  DecideLoad decideLoadFor(String agentId, String channelId, {String? requestId}) {
    final key = _decideKey(agentId, channelId, requestId);
    if (decideChecks.containsKey(key)) return DecideLoad.ready;
    return _decideLoads[key] ?? DecideLoad.none;
  }

  /// 답이 있고, 누름이 거절된 뒤라면 그 뒤에 새로 받은 것이다.
  bool decideFresh(String agentId, String channelId, {String? requestId}) {
    final key = _decideKey(agentId, channelId, requestId);
    return decideChecks.containsKey(key) && !_decideDoubt.contains(key);
  }

  /// 다시 묻고 그 답을 준다. 못 받으면 null. 늦게 온 옛 답은 버린다.
  /// 뒤에서 다시 묻다(앱으로 돌아옴·카드 바뀜) 실패하면 앞 답을 그대로 둔다 — 판정은 누를 때 서버가 한다. [doubt] 는 누름이 거절된 뒤다.
  Future<DecideCheck?> recheckDecide(String agentId, String channelId, {String? requestId, bool doubt = false}) async {
    final api = _api;
    if (api == null) return null;
    final key = _decideKey(agentId, channelId, requestId);
    final n = (_decideAsked[key] ?? 0) + 1;
    _decideAsked[key] = n;
    if (doubt) _decideDoubt.add(key);
    final again = _decideLoads[key] == DecideLoad.failed;
    if (!decideChecks.containsKey(key)) _decideLoads[key] = DecideLoad.loading;
    if (again && requestId != null) notifyListeners();
    DecideCheck? got;
    var load = DecideLoad.ready;
    try {
      got = await api.decideCheck(agentId, channelId, requestId: requestId);
    } on ApiError catch (e) {
      load = e.status == 404 ? DecideLoad.none : DecideLoad.failed;
    } catch (_) {
      load = DecideLoad.failed;
    }
    if (_decideAsked[key] != n || !identical(api, _api)) return got;
    _decideAt[key] = DateTime.now();
    if (load != DecideLoad.failed) _decideDoubt.remove(key);
    if (load == DecideLoad.failed && decideChecks.containsKey(key) && !_decideDoubt.contains(key)) return got;
    _decideLoads[key] = load;
    if (got == null) {
      decideChecks.remove(key);
    } else {
      decideChecks[key] = got;
    }
    // 끝난 카드는 실패해도 다시 그리지 않는다 — 그리면 또 묻는다.
    if (got != null || requestId != null) notifyListeners();
    return got;
  }

  /// 앱으로 돌아왔다 — 5초보다 지난 답만 다시 묻는다.
  void refreshDecide(String agentId, String channelId, String requestId) {
    final at = _decideAt[_decideKey(agentId, channelId, requestId)];
    if (at != null && DateTime.now().difference(at) > const Duration(seconds: 5)) {
      unawaited(recheckDecide(agentId, channelId, requestId: requestId));
    }
  }

  /// 보는 사람마다 다르고 일이 멈추면 바뀐다 — 받아 두지 않고 카드가 그때마다 묻는다.
  Future<CardWork> cardWork(String agentId, String requestId) => _api!.cardWork(agentId, requestId);

  Future<OwnerApprovalView> ownerApproval(String messageId) => _api!.ownerApproval(messageId);

  Future<SettingApprovalView> settingApproval(String messageId) => _api!.settingApproval(messageId);

  /// 설정 변경의 승인. 거절된 까닭은 그대로 던진다 — 카드가 한 줄로 적는다.
  Future<void> approveSettingApproval(String messageId, String digest) async {
    try {
      _upsertMessage(await _api!.approveSettingApproval(messageId, digest));
    } on ApiError catch (e) {
      if (!await _settleAsk(e, messageId)) rethrow;
    }
  }

  /// 소유자 확인 카드의 허락. 거절된 까닭은 그대로 던진다 — 카드가 한 줄로 적는다.
  Future<void> approveOwnerApproval(String messageId, String digest) async {
    try {
      _upsertMessage(await _api!.approveOwnerApproval(messageId, digest));
    } on ApiError catch (e) {
      if (!await _settleAsk(e, messageId)) rethrow;
    }
  }

  Future<void> answerAsk(String channelId, String messageId, String optionId) async {
    try {
      _upsertMessage(await _api!.answerAsk(channelId, messageId, optionId));
    } on ApiError catch (e) {
      if (!await _settleAsk(e, messageId)) rethrow;
    }
  }

  /// 선택지 대신 직접 쓴 답을 보낸다. 고르기와 같은 길이다.
  Future<void> answerAskText(String channelId, String messageId, String text) async {
    try {
      _upsertMessage(await _api!.answerAskText(channelId, messageId, text));
    } on ApiError catch (e) {
      if (!await _settleAsk(e, messageId)) rethrow;
    }
  }

  /// 답하지 않기로 한다 — 보류할 수 없는 카드(멈춤·특정 계정 앞 카드 등)에 남은 닫는 길이다.
  Future<void> closeAsk(String channelId, String messageId) async {
    try {
      _upsertMessage(await _api!.closeAsk(channelId, messageId));
    } on ApiError catch (e) {
      if (!await _settleAsk(e, messageId)) rethrow;
    }
  }

  /// 카드를 **보류**한다(「지금은 안 고름」, `reason: held`). 돌아온 행으로 그 자리를 덮는다 — 화면은 그 행의
  /// `ask.closedReason` 으로만 「보류함」을 그린다(200 이었다는 것만으로 그리지 않는다).
  ///
  /// 서버가 거절하면(409 — 보류할 수 없는 카드이거나 그 사이 답·닫힘) 그 한 줄을 다시 받아 맞추고 **오류는 그대로 던진다** —
  /// 카드가 까닭 한 줄을 적는다.
  Future<void> holdAsk(String channelId, String messageId) async {
    try {
      _upsertMessage(await _api!.closeAsk(channelId, messageId, reason: 'held'));
    } on ApiError catch (e) {
      await _settleAsk(e, messageId);
      rethrow;
    }
  }

  /// 카드가 409(이미 정해짐)를 받았으면 그 한 줄을 서버에서 다시 받아 맞춘다(2026-10-24). 화면이 열린 카드를
  /// 그리는데 눌러도 409 만 돌아오고 카드는 열린 채 남았다. 맞췄으면 `true` — 카드가 정해진 답을 보이므로
  /// 실패 토스트를 띄우지 않는다. 다른 오류·다시 받기 실패는 `false`(부르는 쪽이 전처럼 알린다).
  ///
  /// 다시 받은 카드가 **아직 열려 있으면** `false` 다(2026-12-04). 409 가 「이미 정해짐」만 뜻하지 않는다 — 위임장이 끝난
  /// 스레드의 머지 카드는 409 `mandate_unavailable` 를 받고도 열린 채다. 그때 조용히 넘기면 눌러도 아무 일이 없는 것처럼 보였다.
  Future<bool> _settleAsk(ApiError e, String messageId) async {
    if (e.status != 409) return false;
    final MessageRow row;
    try {
      row = await _api!.message(messageId);
    } on Object {
      return false;
    }
    _upsertMessage(row);
    final ask = AskMeta.read(row.meta);
    return ask == null || !ask.isOpen;
  }

  /// 묶음 카드의 줄 하나를 원본에서 새로 읽는다 — 캐시를 쓰지 않는다(원본이 다른 채널이면 이 기기에 새 판이 안 온다).
  Future<MessageRow> fetchMessage(String messageId) => _api!.message(messageId);

  /// `ask-bundle/answer` 가 권한 줄을 받기 시작한 서버 릴리스. 그 앞 서버에는 권한 줄을 지금처럼 링크로 그린다.
  static const bundleDecideSince = '0.4.386';
  bool? _bundleDecide;

  /// 이 서버가 묶음 줄의 권한 결정을 받는가. 버전을 못 읽으면 거짓이고 다음에 다시 묻는다.
  Future<bool> bundleDecideSupported() async {
    final known = _bundleDecide;
    if (known != null) return known;
    final version = await _api?.serverVersion().catchError((Object _) => null);
    if (version == null) return false;
    return _bundleDecide = versionAtLeast(version, bundleDecideSince);
  }

  /// 묶음 줄의 「답하지 않기」 — 보류할 수 없는 원본 카드에만 남는다. 원본 채널 목록에 낱개 행을 넣지 않는다(묶음은 이벤트로 다시 읽는다).
  Future<void> closeBundleRoot(String rootChannelId, String rootId) async {
    await _api!.closeAsk(rootChannelId, rootId);
  }

  /// 묶음 줄의 「보류」 — 원 카드의 보류 줄과 같은 문(`reason: held`). 원본 채널 목록에 낱개 행을 넣지 않는다(묶음은 이벤트로
  /// 다시 읽는다). 서버가 돌려준 원본 행을 그대로 낸다 — 줄은 그 행의 `ask.closedReason` 으로 그린다.
  Future<MessageRow> holdBundleRoot(String rootChannelId, String rootId) =>
      _api!.closeAsk(rootChannelId, rootId, reason: 'held');

  /// 묶음 카드의 한 줄에 답한다. 돌아온 묶음 행으로 덮으면 카드가 원본을 다시 읽는다.
  Future<void> answerBundleItem(String channelId, String bundleId, String rootId, String optionId) async {
    _upsertMessage(await _api!.answerBundleItem(channelId, bundleId, rootId, optionId));
  }

  /// 「남은 n개 추천대로」. 줄마다 결과를 돌려준다 — 빠진 줄의 까닭은 화면이 줄마다 보인다(security 3b ②).
  Future<List<BundleAcceptResult>> acceptRecommendedBundle(String channelId, String bundleId) async {
    final (row, results) = await _api!.acceptRecommendedBundle(channelId, bundleId);
    _upsertMessage(row);
    return results;
  }

  void clearNotice() {
    noticeKey = null;
    notifyListeners();
  }

  Future<void> _markExpired(String? key) async {
    if (key == null) return;
    communities = [
      for (final c in communities) c.key == key ? c.copyWith(token: '') : c,
    ];
    try {
      await _sessions.update(key, (c) => c.copyWith(token: ''));
    } on SessionSaveFailure {
      // 다음 기동에 같은 401 을 한 번 더 겪고 다시 표시한다.
    }
  }

  /// 지금 커뮤니티에서 로그아웃한다(다른 커뮤니티는 그대로). 남은 것이 있으면 그리로 옮긴다.
  Future<void> signOut() async {
    final key = activeKey;
    if (key == null) return signOutAll();
    return signOutCommunity(key);
  }

  /// 커뮤니티 하나에서 로그아웃한다 — 보관소에서 그 행을 뺀다.
  ///
  /// 지금 커뮤니티가 아니면 목록에서만 빠진다. 지금 커뮤니티면 다음 커뮤니티로 옮기고(산 것 먼저),
  /// 마지막 하나였으면 연결 화면으로 간다(designer ⑨).
  Future<void> signOutCommunity(String key) async {
    _bumpRecent(key);
    final gone = communities.where((c) => c.key == key).firstOrNull;
    final rest = communities.where((c) => c.key != key).toList(growable: false);
    if (key != activeKey) {
      communities = rest;
      _dropDrafts(key);
      otherWaiting.remove(key);
      notifyListeners();
      await _revoke(gone);
      await _directSetup?.forget(key);
      await _sessions.remove(key);
      await _recentStore.delete(key);
      await _dropPlanFolds(key);
      return;
    }
    _generation++;
    _dropSocket();
    await _revoke(gone);
    await _directSetup?.forget(key);
    await _sessions.remove(key);
    await _recentStore.delete(key);
    await _dropPlanFolds(key);
    // 위 두 await 사이에 화면이 부른 요청은 첫 줄에서 올린 세대를 쥐고 옛 토큰으로 간다.
    // 비우기 직전에 한 번 더 올려 그 답도 버린다.
    _generation++;
    _resetSession();
    communities = rest;
    _dropDrafts(key);
    final next = rest.where((c) => !c.isExpired).firstOrNull ?? rest.firstOrNull;
    activeKey = next?.key;
    baseUrl = next?.baseUrl;
    if (next == null) {
      _api = null;
      phase = AppPhase.needsServer;
      notifyListeners();
      return;
    }
    if (next.isExpired) {
      _api = _apiFactory(next.baseUrl, null);
      phase = AppPhase.needsLogin;
      notifyListeners();
      return;
    }
    _api = _activeClient(next.baseUrl, next.token);
    phase = AppPhase.booting;
    notifyListeners();
    try {
      await _sessions.setActive(next.key);
    } on SessionSaveFailure {
      /* 다음 기동에 첫 커뮤니티로 떨어질 뿐이다 */
    }
    await _enter();
  }

  /// 그 커뮤니티에서 쓰던 글을 지운다 — 다시 로그인해도 되살아나지 않는다.
  ///
  /// **목록에서 그 행을 뺀 뒤에** 부른다(security #1066). 먼저 지우면 `_revoke`(최대 2초)를 기다리는
  /// 동안 key 가 아직 목록에 있어서, 열린 작성칸의 `saveDraft` 가 지운 자리에 글을 다시 남긴다.
  void _dropDrafts(String key) => _drafts.remove(key);

  /// 이 기기의 모든 커뮤니티에서 로그아웃한다. 보관본을 지우고 연결 화면으로 간다.
  Future<void> signOutAll() async {
    for (final c in communities) {
      _bumpRecent(c.key);
    }
    _generation++;
    _dropSocket();
    otherWaiting.clear();
    _drafts.clear();
    homeTab = 0;
    await Future.wait([for (final c in communities) _revoke(c)]);
    await Future.wait([for (final c in communities) ?_directSetup?.forget(c.key)]);
    await _sessions.clear();
    await Future.wait([for (final c in communities) _recentStore.delete(c.key)]);
    await Future.wait([for (final c in communities) _dropPlanFolds(c.key)]);
    _generation++;
    _resetSession();
    communities = const [];
    // 위 await 동안 열린 작성칸이 적은 것도 지운다(목록이 비기 전까지는 `saveDraft` 가 받는다).
    _drafts.clear();
    activeKey = null;
    baseUrl = null;
    _api = null;
    phase = AppPhase.needsServer;
    notifyListeners();
  }

  /// 서버에 이 토큰의 세션을 끊으라고 한다(`POST /auth/logout`, security F2). 토큰만 지우면 서버 쪽
  /// 세션은 만료(14일)까지 살고, 지운 뒤에는 거둘 길이 없다.
  ///
  /// **짧게만 기다리고, 실패해도 로그아웃을 막지 않는다** — 서버가 죽었거나 망이 없을 때 로그아웃이
  /// 안 되면 사람은 기기에서 토큰을 지울 방법을 잃는다.
  Future<void> _revoke(StoredCommunity? c) async {
    if (c == null || c.isExpired) return;
    final api = _apiFactory(c.baseUrl, c.token);
    try {
      // 푸시 등록을 먼저 푼다(`DELETE /push/devices/current`). 로그아웃이 서버 세션을 지우면 함께
      // 풀리지만, 그 둘 중 하나라도 닿으면 이 기기에 더는 알림이 가지 않는다. 옛 서버(404)도 넘어간다.
      await api.unregisterPushDevice().timeout(const Duration(seconds: 2));
    } on Object {
      // 아래 로그아웃이 세션과 함께 지운다.
    }
    try {
      await api.logout().timeout(const Duration(seconds: 2));
    } on Object {
      // 끊긴 망·5xx·시한 — 서버 세션은 TTL 로 죽는다.
    }
  }

  /// 소켓을 닫되 **닫힘 인사를 기다리지 않는다.** `close()` 의 동기 부분이 재연결을 끊고 구독을
  /// 걷으므로 그 뒤로 이벤트는 안 온다. 기다리면 망이 나쁠 때 서버의 답을 기다리느라 전환·로그아웃이
  /// 멈춘다(위젯 시험이 잡았다 — 대역 소켓의 닫힘이 끝나지 않자 옮기기가 그대로 섰다).
  void _dropSocket() {
    _dropDirect();
    final ws = _ws;
    _ws = null;
    if (ws != null) unawaited(ws.close());
  }

  /// 한 커뮤니티 세션의 화면 상태를 비운다(로그아웃·전환이 함께 쓴다). 단계·주소는 부르는 쪽이 정한다.
  void _resetSession() {
    me = null;
    messagePreviews.clear();
    attachmentPreviews.clear();
    _previewsAccountId = null;
    inbox.clear();
    _inboxReadAt.clear();
    threadPlans.clear();
    threadPlanDenied.clear();
    threadPlanChecked.clear();
    threadPlanFailed.clear();
    _threadPlanReq.clear();
    agentActivity.clear();
    _activityKnown = false;
    _activityUnknown = false;
    agentWakes.clear();
    agentThreadRoots.clear();
    agentsLoad = LoadState.loading;
    agentWakesStale = false;
    _goneChannels.clear();
    reads.clear();
    channelPrefs.clear();
    sections = null;
    collapsedSections.clear();
    freshSections.clear();
    homeUnreadOnly = false;
    threads.clear();
    threadRoots.clear();
    _liveTouched.clear();
    _liveRows.clear();
    threadHasMore.clear();
    loadingOlderThread.clear();
    olderThreadFailed.clear();
    threadTailMissing.clear();
    jumpingToLatest.clear();
    latestJumpFailed.clear();
    threadTailNew.clear();
    _ownTailSent.clear();
    channels.clear();
    channelMembers.clear();
    accounts.clear();
    messages.clear();
    decideChecks.clear();
    _decideLoads.clear();
    _decideAsked.clear();
    _decideAt.clear();
    _decideDoubt.clear();
    // 커뮤니티마다 서버 판이 다르다 — 옛 서버로 옮겨 가서 버튼을 세우지 않게 다시 묻는다.
    _bundleDecide = null;
    channelLoad.clear();
    channelHasMore.clear();
    loadingOlder.clear();
    olderFailed.clear();
    threadLoad.clear();
    failures.clear();
    inboxLoad = LoadState.loading;
    _clearUsage();
    // 담아 둔 것도 그 계정의 것이다.
    savedIds.clear();
    savedOpenCount = 0;
    _savedMoving.clear();
    _savedSettled.clear();
    _savedReadsInFlight = 0;
    for (final state in SavedState.values) {
      saved[state]!.clear();
      savedLoad[state] = LoadState.loading;
    }
    // 못 보낸 말도 버린다 — 다른 계정으로 들어온 뒤에 남은 말이 그 계정 이름으로 가면 안 된다.
    failedSends.clear();
    pending.clear();
    // 누구와 이야기하던 자리인가도 그 계정의 것이다 — 다른 계정이 이어받으면 엉뚱한 상대를 부른다.
    stickyMentions.clear();
    // 최근 찾은 말도 그 커뮤니티의 것이다 — 새 커뮤니티 것을 읽기 전까지 앞 목록이 보이거나, 그 목록이
    // 새 커뮤니티 키에 저장되면 안 된다(security #1094 F2). 잠깐 비었다가 차는 것이 낫다.
    recentSearches = const [];
    _recentFor = null;
    channelAutoMentions.clear();
    autoSkipped.clear();
    openChannelId = null;
  }

  @override
  void dispose() {
    _usageEnds?.cancel();
    _usageNoteEnds?.cancel();
    _dropDirect();
    _ws?.close();
    _api?.close();
    _threadTurns.close();
    _threadProgress.close();
    super.dispose();
  }
}

/// `unawaited` 를 위해. `dart:async` 를 통째로 들이지 않는다.
void unawaited(Future<void> future) {
  future.catchError((Object _) {
    // 소켓 루프의 실패는 `onDown` 으로 이미 화면에 닿는다. 여기서 다시 던지면
    // 잡는 사람이 없어 앱이 죽는다.
  });
}


/// 아직 안 보낸 첨부 하나.
///
/// `attachment` 가 `null` 인 동안은 **올리는 중**이다. 그 상태로 메시지를 보내면 파일이
/// 안 붙으므로 [AppState.send] 가 막는다.
class PendingAttachment {
  PendingAttachment({required this.filename, this.contentType});

  final String filename;
  final String? contentType;

  /// 0~1. 총 길이를 모르면 올라가지 않는다 — **가짜 비율을 그리지 않는다.**
  double progress = 0;

  /// 올리기가 끝나면 채워진다.
  AttachmentRow? attachment;

  /// 고른 그림의 바이트 — 작성칸 타일과 전체 화면 보기가 **서버 왕복 없이** 그린다.
  /// 그릴 수 있는 그림([isPreviewableName])일 때만 채운다. 서버는 바뀌지 않는다.
  Uint8List? preview;

  /// 고른 파일의 바이트 수. 올리기 전에도 크기를 말할 수 있게.
  int? byteSize;
}

/// 작성칸에서 그림으로 그릴 이름인가. 보낸 뒤의 [AttachmentStrip.canPreview] 와 같은 선을
/// 지킨다 — **SVG 는 그림이 아니다**(스크립트를 품을 수 있다). 올리기 전에는 서버의
/// `contentType` 이 없으므로 확장자로 가른다. 못 그리면 타일이 파일 카드로 물러난다.
bool isPreviewableName(String filename) {
  final dot = filename.lastIndexOf('.');
  if (dot < 0) return false;
  const exts = {'png', 'jpg', 'jpeg', 'gif', 'webp', 'heic', 'heif', 'bmp'};
  return exts.contains(filename.substring(dot + 1).toLowerCase());
}

/// [jobs] 를 많아야 [limit] 개씩 동시에 돌린다. **하나가 실패해도 나머지는 끝까지 돈다** — 한 채널
/// 때문에 인박스가 낡은 채로 남으면 안 된다. 실패는 삼킨다(다음에 다시 붙을 때 또 읽는다).
@visibleForTesting
Future<void> runLimited(List<Future<void> Function()> jobs, int limit) async {
  var next = 0;
  Future<void> worker() async {
    while (next < jobs.length) {
      final job = jobs[next++];
      try {
        await job();
      } on Object {
        // 위와 같다.
      }
    }
  }

  await Future.wait([for (var i = 0; i < limit && i < jobs.length; i++) worker()]);
}

/// 재설정 코드가 들어간 서버 릴리스(#1409).
const passwordResetSince = '0.4.122';

/// 서버가 아직 재설정 코드를 모른다.
class ResetUnsupported implements Exception {
  const ResetUnsupported();
}

/// `X.Y.Z` 만 견준다. 모양이 다르면 「모른다」로 보고 막지 않는다(서버가 판정한다).
bool versionAtLeast(String version, String min) {
  final a = version.split('.').map(int.tryParse).toList();
  final b = min.split('.').map(int.tryParse).toList();
  if (a.length != 3 || a.contains(null)) return true;
  for (var i = 0; i < 3; i++) {
    if (a[i]! != b[i]!) return a[i]! > b[i]!;
  }
  return true;
}
