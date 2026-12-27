/// 「사용 허용」 — 누가 이 에이전트를 어느 단계까지 쓸 수 있나. 폰은 **보기와 거두기**만 한다.
///
/// 값의 모양은 `packages/shared/src/useGrants.ts`, 셈은 데스크톱 `lib/useGrants.ts` 와 같다. 무엇을 볼 수 있고 무엇을
/// 거둘 수 있는지는 서버가 정해 싣는다 — 여기서 다시 가르거나 받은 이름을 숨기지 않는다.
library;

import 'api_error.dart';

Map<String, Object?> _map(Object? v) => v is Map ? Map<String, Object?>.from(v) : const {};
List<Map<String, Object?>> _maps(Object? v) => v is List ? [for (final x in v) if (x is Map) Map<String, Object?>.from(x)] : const [];
List<String> _strs(Object? v) => v is List ? [for (final x in v) if (x is String) x] : const [];
String _str(Object? v) => v is String ? v : '';
DateTime? _date(Object? v) => v is String ? DateTime.tryParse(v) : null;

/// 이름표가 붙은 항목 하나.
class UseItemRef {
  const UseItemRef(this.id, this.name, {this.paused = false});
  final String id;
  final String name;

  /// 지금은 정지된 비밀.
  final bool paused;

  static UseItemRef fromJson(Map<String, Object?> j) => UseItemRef(_str(j['id']), _str(j['name']), paused: j['paused'] == true);
}

class UseItems {
  const UseItems({this.secrets = const [], this.apis = const [], this.memory = false, this.mcp = const []});
  final List<UseItemRef> secrets;
  final List<UseItemRef> apis;
  final bool memory;
  final List<String> mcp;

  static UseItems fromJson(Object? v) {
    final j = _map(v);
    return UseItems(
      secrets: [for (final x in _maps(j['secrets'])) UseItemRef.fromJson(x)],
      apis: [for (final x in _maps(j['apis'])) UseItemRef.fromJson(x)],
      memory: j['memory'] == true,
      mcp: _strs(j['mcp']),
    );
  }

  int get count => secrets.length + apis.length + mcp.length + (memory ? 1 : 0);
  bool get isEmpty => count == 0;

  /// 견주기 위한 낱개 — 열쇠마다 항목 하나.
  Map<String, UseItems> get _refs => {
        for (final x in secrets) 's:${x.id}': UseItems(secrets: [x]),
        for (final x in apis) 'a:${x.id}': UseItems(apis: [x]),
        if (memory) 'm': const UseItems(memory: true),
        for (final x in mcp) 'c:$x': UseItems(mcp: [x]),
      };

  static UseItems _join(Iterable<UseItems> list) => UseItems(
        secrets: [for (final x in list) ...x.secrets],
        apis: [for (final x in list) ...x.apis],
        memory: list.any((x) => x.memory),
        mcp: [for (final x in list) ...x.mcp],
      );
}

/// 허용이 통하는 자리. 못 보는 채널이면 [hidden] 이고 id 도 이름도 오지 않는다. 모르는 값도 [hidden] 으로 읽는다 —
/// 「모든 채널」로 넓혀 읽지 않는다.
class UsePlace {
  const UsePlace.all() : kind = 'all', channelId = null;
  const UsePlace.channel(String this.channelId) : kind = 'channel';
  const UsePlace.hidden() : kind = 'hidden', channelId = null;
  final String kind;
  final String? channelId;

  static UsePlace fromJson(Object? v) {
    final j = _map(v);
    if (j['kind'] == 'all') return const UsePlace.all();
    if (j['kind'] == 'channel' && j['channelId'] is String) return UsePlace.channel(j['channelId']! as String);
    return const UsePlace.hidden();
  }
}

/// 쓸 수 있는 만큼. null 이면 「허용 없음」이다.
class UseLevel {
  const UseLevel({required this.stage, this.items = const UseItems(), this.expiresAt, this.raw});
  final int stage;
  final UseItems items;
  final DateTime? expiresAt;

  /// 받은 그대로 — 거둘 때 본 것을 **고치지 않고** 돌려보낸다.
  final Object? raw;

  static UseLevel? fromJson(Object? v) {
    if (v is! Map) return null;
    final j = _map(v);
    final stage = j['stage'];
    // 모르는 단계를 낮춰 그리지 않는다 — 읽지 못한 것으로 던지면 화면이 「못 읽었다」로 간다.
    if (stage is! int || stage < 1 || stage > 3) throw const FormatException('use stage');
    if (j['expiresAt'] != null && _date(j['expiresAt']) == null) throw const FormatException('use expiry');
    return UseLevel(stage: stage, items: UseItems.fromJson(j['items']), expiresAt: _date(j['expiresAt']), raw: v);
  }
}

class UseGains {
  const UseGains({this.stage = false, this.items, this.expiry = false});
  final bool stage;
  final UseItems? items;
  final bool expiry;
}

/// 줄 하나를 거뒀을 때 한 자리에서 바뀌는 것.
class UseAfterRow {
  const UseAfterRow({required this.key, required this.place, this.before, this.after, this.whyKind = 'none', this.whyGroupId, this.gains});

  /// 서버가 고른 표지. 뜻을 읽지 않고 그대로 돌려보낸다.
  final String key;
  final UsePlace place;
  final UseLevel? before;
  final UseLevel? after;
  final String whyKind;
  final String? whyGroupId;

  /// before 보다 after 가 더 주는 것(서버 판정).
  final UseGains? gains;

  static UseAfterRow fromJson(Map<String, Object?> j) {
    final why = _map(j['why']);
    final g = j['gains'];
    return UseAfterRow(
      key: _str(j['key']),
      place: UsePlace.fromJson(j['place']),
      before: UseLevel.fromJson(j['before']),
      after: UseLevel.fromJson(j['after']),
      whyKind: _str(why['kind']),
      whyGroupId: why['groupId'] is String ? why['groupId']! as String : null,
      gains: g is Map
          ? UseGains(stage: g['stage'] == true, items: g['items'] is Map ? UseItems.fromJson(g['items']) : null, expiry: g['expiry'] == true)
          : null,
    );
  }
}

/// 거두기의 앞날. [rows] 가 null 이면 서버가 셈하지 못했다 — 「남는 것이 없다」가 아니다.
class UseAfter {
  const UseAfter(this.rows);
  const UseAfter.unknown() : rows = null;
  final List<UseAfterRow>? rows;
  bool get unknown => rows == null;

  static UseAfter fromJson(Object? v) {
    final j = _map(v);
    if (j['kind'] != 'known' || j['rows'] is! List) return const UseAfter.unknown();
    try {
      return UseAfter([for (final r in _maps(j['rows'])) UseAfterRow.fromJson(r)]);
    } on FormatException {
      return const UseAfter.unknown();
    }
  }

  /// 화면이 보여 준 앞날. 모르면 null(「모른 채 거두기」 — 책임자만 된다).
  Object? get seen => rows == null ? null : [for (final r in rows!) {'key': r.key, 'after': r.after?.raw}];
}

class UseGrant {
  const UseGrant({
    required this.id,
    required this.subjectKind,
    required this.subjectId,
    required this.place,
    required this.level,
    required this.expired,
    required this.grantedBy,
    required this.grantedAt,
    required this.belowGroupId,
    required this.after,
    required this.canRevoke,
  });

  final String id;

  /// `person` · `group` · `channel_members` · `anyone`.
  final String subjectKind;
  final String? subjectId;
  final UsePlace place;
  final UseLevel level;

  /// 만료 판정은 서버 시계로 한다.
  final bool expired;
  final String? grantedBy;
  final DateTime? grantedAt;
  final String? belowGroupId;
  final UseAfter after;

  /// 지금 보는 사람이 거둘 수 있나(서버 판정). `allowed` 라고 온 때만 참이다.
  final bool canRevoke;

  bool get isGroup => subjectKind == 'group';
  bool get isWide => subjectKind == 'channel_members' || subjectKind == 'anyone';

  static UseGrant fromJson(Map<String, Object?> j) {
    final s = _map(j['subject']);
    return UseGrant(
      id: _str(j['id']),
      subjectKind: _str(s['kind']),
      subjectId: s['id'] is String ? s['id']! as String : null,
      place: UsePlace.fromJson(j['place']),
      level: UseLevel.fromJson(j)!,
      expired: j['expired'] == true,
      grantedBy: j['grantedBy'] is String ? j['grantedBy']! as String : null,
      grantedAt: _date(j['grantedAt']),
      belowGroupId: j['belowGroupId'] is String ? j['belowGroupId']! as String : null,
      after: UseAfter.fromJson(j['after']),
      canRevoke: j['revoke'] == 'allowed',
    );
  }
}

class UseGrantList {
  const UseGrantList({required this.owner, required this.grants});

  /// 보는 사람이 책임자인가. 아니면 관리자다.
  final bool owner;
  final List<UseGrant> grants;

  static UseGrantList fromJson(Object? v) {
    final j = _map(v);
    if (j['grants'] is! List) throw const FormatException('use grants');
    return UseGrantList(owner: j['viewer'] == 'owner', grants: [for (final g in _maps(j['grants'])) UseGrant.fromJson(g)]);
  }
}

/// 거두기의 답. 모르는 답은 [unsure] — 거뒀다고도 안 거뒀다고도 말하지 않는다.
enum UseOutcome { revoked, moreRemains, ownerOnly, unknown, gone, unsure }

class UseRevokeResult {
  const UseRevokeResult(this.outcome, {this.after = const UseAfter.unknown(), this.stopping = 0, this.unreachable = const []});
  final UseOutcome outcome;
  final UseAfter after;
  final int stopping;

  /// 하던 일이 멈췄는지 모르는 기기.
  final List<String> unreachable;

  static UseRevokeResult fromJson(Object? v) {
    final j = _map(v);
    final s = _map(j['stopping']);
    return UseRevokeResult(
      switch (j['outcome']) {
        'revoked' => UseOutcome.revoked,
        'more_remains' => UseOutcome.moreRemains,
        'owner_only' => UseOutcome.ownerOnly,
        'unknown' => UseOutcome.unknown,
        'gone' => UseOutcome.gone,
        _ => UseOutcome.unsure,
      },
      after: UseAfter.fromJson(j['after']),
      stopping: s['count'] is int ? s['count']! as int : 0,
      unreachable: _strs(s['unreachable']),
    );
  }
}

/// 거두기가 안 됐을 때 — 「안 바뀌었다」와 「모른다」를 가른다.
enum UseFailure {
  busy,
  off,
  unsure,
  failed;

  static UseFailure of(Object e) {
    if (e is! ApiError) return unsure;
    if (e.status == 503 && e.code == 'busy') return busy;
    if (e.status == 404) return off;
    // 서버 앞의 문이 끊은 답은 서버가 썼는지 말해 주지 않는다.
    return e.status >= 500 ? unsure : failed;
  }
}

/// 미리 허락한 명령 하나(`tool.allow`). 못 보는 채널의 줄([hidden])은 id 와 기한만 온다.
class ToolAllow {
  const ToolAllow({required this.id, required this.scope, required this.hidden, required this.expiresAt, this.grantedBy, this.grantedAt, this.hasPrincipal = false, this.principalId});
  final String? id;
  final String scope;
  final bool hidden;
  final DateTime? expiresAt;
  final String? grantedBy;
  final DateTime? grantedAt;

  /// 누구의 일에만 통하는지 서버가 실었나. 실었는데 [principalId] 가 null 이면 모른다.
  final bool hasPrincipal;
  final String? principalId;

  static final _scope = RegExp(r'^tool:([0-9a-f-]{36}):(.+)$', dotAll: true);
  String? get channelId => _scope.firstMatch(scope)?.group(1);
  String get rule => _scope.firstMatch(scope)?.group(2) ?? scope;

  static ToolAllow fromJson(Map<String, Object?> j) => ToolAllow(
        id: j['id'] is String ? j['id']! as String : null,
        scope: _str(j['scope']),
        hidden: j['hidden'] == true,
        expiresAt: _date(j['expiresAt']),
        grantedBy: j['grantedBy'] is String ? j['grantedBy']! as String : null,
        grantedAt: _date(j['grantedAt']),
        hasPrincipal: j['principal'] is Map,
        principalId: _map(j['principal'])['accountId'] is String ? _map(j['principal'])['accountId']! as String : null,
      );
}

// ── 앞뒤 견주기(데스크톱 `lib/useGrants.ts` 의 levelChange·growthOf·grownRows) ─────────────────

enum UseMark { up, same, down }

/// 한 자리의 단계·항목·기한이 저마다 어떻게 되나.
class LevelChange {
  const LevelChange(this.stage, this.items, this.itemsOff, this.gained, this.kept, this.expiry, this.expiryNew);
  final UseMark stage;
  final UseMark items;
  final bool itemsOff;
  final UseItems gained;
  final UseItems kept;
  final UseMark expiry;

  /// 없던 허용이 새로 생겨 기한도 새로 생긴다.
  final bool expiryNew;

  bool get still => stage == UseMark.same && items == UseMark.same && expiry == UseMark.same;
}

int _later(DateTime? a, DateTime? b) => a == null ? (b == null ? 0 : 1) : (b == null ? -1 : a.compareTo(b));

/// [gains] 는 서버 판정이다 — 견준 값과 다르면 늘어나는 쪽으로 적는다. [ended] 는 앞 수준이 끝난 허용이었다는 뜻이다.
LevelChange levelChange(UseLevel? was, UseLevel now, {UseGains? gains, bool ended = false}) {
  final before = was?.items._refs ?? const <String, UseItems>{};
  final after = now.items._refs;
  final more = {...?gains?.items?._refs, for (final e in after.entries) if (!before.containsKey(e.key)) e.key: e.value};
  final lost = before.keys.any((k) => !after.containsKey(k));
  final until = was == null ? 1 : _later(now.expiresAt, was.expiresAt);
  return LevelChange(
    was == null || (gains?.stage ?? false) || now.stage > was.stage ? UseMark.up : (now.stage == was.stage ? UseMark.same : UseMark.down),
    more.isNotEmpty ? UseMark.up : (lost ? UseMark.down : UseMark.same),
    more.isEmpty && lost && after.isEmpty,
    UseItems._join(more.values),
    UseItems._join([for (final e in after.entries) if (!more.containsKey(e.key)) e.value]),
    (gains?.expiry ?? false) || until > 0 ? UseMark.up : (until == 0 ? UseMark.same : UseMark.down),
    was == null && !ended,
  );
}

/// 앞뒤를 견준 요약 — 줄의 까닭, 창의 머리, 단추가 같은 값을 읽는다.
class UseGrowth {
  const UseGrowth({this.revives, this.rises, this.items = const UseItems(), this.expiryLater = false, this.expiryNone = false, this.top, this.stays = false});

  /// 허용이 없던 자리가 다시 열린다.
  final int? revives;
  final int? rises;
  final UseItems items;
  final bool expiryLater;

  /// 늘어나는 기한이 「만료 없음」이다.
  final bool expiryNone;

  /// 가장 높게 남는 단계.
  final int? top;

  /// 단계가 그대로 남는 자리가 있다.
  final bool stays;

  int? get up => revives ?? rises;
}

int? _high(Iterable<int> stages) => stages.isEmpty ? null : stages.reduce((a, b) => a > b ? a : b);

/// [seen] 을 주면 거둘 때가 아니라 창을 열 때와 견준다.
UseGrowth growthOf(UseAfter now, {UseAfter? seen}) {
  final old = seen?.rows == null ? null : {for (final r in seen!.rows!) r.key: r.after};
  final list = <(UseLevel, UseLevel?, LevelChange)>[
    for (final r in now.rows ?? const <UseAfterRow>[])
      if (r.after case final after?)
        if (old == null ? r.before : old[r.key] case final UseLevel? was) (after, was, levelChange(was, after, gains: old == null ? r.gains : null)),
  ];
  final later = [for (final x in list) if (x.$3.expiry == UseMark.up && !x.$3.expiryNew) x.$1];
  return UseGrowth(
    revives: _high([for (final x in list) if (x.$2 == null) x.$1.stage]),
    rises: _high([for (final x in list) if (x.$2 != null && x.$3.stage == UseMark.up) x.$1.stage]),
    items: UseItems._join({for (final x in list) ...x.$3.gained._refs}.values),
    expiryLater: later.isNotEmpty,
    expiryNone: later.any((l) => l.expiresAt == null),
    top: _high([for (final x in list) x.$1.stage]),
    stays: list.any((x) => x.$3.stage == UseMark.same),
  );
}

/// 창을 열 때 본 것보다 늘어난 자리만.
List<(UseAfterRow, UseLevel?)> grownRows(UseAfter seen, UseAfter now) {
  final old = {for (final r in seen.rows ?? const <UseAfterRow>[]) r.key: r.after};
  return [
    for (final r in now.rows ?? const <UseAfterRow>[])
      if (r.after case final after?)
        if (levelChange(old[r.key], after) case final c when c.stage == UseMark.up || c.items == UseMark.up || c.expiry == UseMark.up) (r, old[r.key]),
  ];
}
