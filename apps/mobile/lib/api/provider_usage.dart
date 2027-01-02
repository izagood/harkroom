/// 내 모든 기기의 AI 구독 사용량(`GET /accounts/me/provider-usage`) — 응답 읽기와, 화면이 그릴 모양으로 합치는 규칙.
///
/// 기기가 보낸 값은 꾸밀 수 있다. 화면에 **글자로만** 그리고 다른 판단(계정 고르기·권한)에 쓰지 않는다. 이름에는 메일이 올 수
/// 있으므로 로그·파일에 남기지 않는다 — 앱 상태(메모리)에만 있고 세션이 바뀌면 비운다.
library;

/// 읽은 지 이보다 오래되면 「옛 값」이다.
const Duration usageStaleAfter = Duration(minutes: 30);

/// 기기는 이 안에 시도한 계정을 다시 재지 않는다 — 더 일찍 보내면 앞의 실패가 그대로 돌아온다.
const Duration usageRereadGap = Duration(seconds: 60);

/// 새로고침을 누른 직후의 한 줄을 보이는 동안.
const Duration usageNoteFor = Duration(seconds: 60);

/// 어느 한도든 이만큼 차면 「곧 참」이다.
const double usageNearPercent = 90;

String? _text(Object? v) => v is String && v.trim().isNotEmpty ? v.trim() : null;
DateTime? _time(Object? v) => v is String ? DateTime.tryParse(v) : null;
Map<String, Object?>? _map(Object? v) => v is Map ? Map<String, Object?>.from(v) : null;
Iterable<Map<String, Object?>> _maps(Object? v) => v is List ? v.map(_map).nonNulls : const [];

enum UsageLimitKind { session, weekly, model }

/// 한도 하나. [resetsAt] 이 비면 초기화 시각을 모르는 것이다 — %는 그대로 믿는다.
class UsageLimit {
  const UsageLimit({required this.kind, required this.percent, this.resetsAt, this.model});

  final UsageLimitKind kind;
  final double percent;
  final DateTime? resetsAt;

  /// 모델별 한도의 모델 이름([UsageLimitKind.model]).
  final String? model;

  /// 초기화 시각이 **지났을 때만** 참이다. 시각을 모르는 것은 지난 것이 아니다.
  bool isReset(DateTime now) => resetsAt != null && !resetsAt!.isAfter(now);

  static UsageLimit? _parse(Object? v, UsageLimitKind kind) {
    final o = _map(v);
    final pct = o?['usedPercent'];
    if (o == null || pct is! num || !pct.isFinite) return null;
    // 오퍼레이터가 `Fable weekly` 꼴로 보낸다. 「주간」은 화면의 문구가 붙인다.
    final model = _text(o['label'])?.replaceFirst(RegExp(r' weekly$'), '');
    if (kind == UsageLimitKind.model && model == null) return null;
    return UsageLimit(
      kind: kind,
      percent: pct.toDouble().clamp(0, 100),
      resetsAt: _time(o['resetsAt']),
      model: model,
    );
  }
}

class UsageAccount {
  const UsageAccount({required this.account, this.label, this.sameGroup, this.limits = const [], this.failure, this.readAt});

  /// 기기 안의 계정 자리 이름. 화면에는 쓰지 않는다.
  final String account;

  /// 팀 이름, 없으면 메일. 서버가 이름을 풀지 못하면 빈다.
  final String? label;

  /// 같은 구독이면 같은 번호. 이 응답 안에서만 뜻이 있다. 비면 같은지 모른다.
  final int? sameGroup;
  final List<UsageLimit> limits;

  /// 마지막 읽기가 실패한 까닭(서버가 정한 낱말).
  final String? failure;
  final DateTime? readAt;

  static UsageAccount? fromJson(Map<String, Object?> o) {
    final account = _text(o['account']);
    if (account == null) return null;
    final limits = _map(o['limits']);
    final group = o['sameGroup'];
    return UsageAccount(
      account: account,
      label: _text(o['label']),
      sameGroup: group is int ? group : null,
      limits: [
        ?UsageLimit._parse(limits?['session'], UsageLimitKind.session),
        ?UsageLimit._parse(limits?['weekly'], UsageLimitKind.weekly),
        for (final m in _maps(limits?['modelWeekly'])) ?UsageLimit._parse(m, UsageLimitKind.model),
      ],
      failure: _text(o['failure']),
      readAt: _time(o['readAt']),
    );
  }
}

class UsagePool {
  const UsagePool({required this.credentialId, required this.pool, this.harness, this.accountCount, this.accounts = const []});

  final String credentialId;
  final String pool;
  final String? harness;
  final int? accountCount;
  final List<UsageAccount> accounts;

  /// 기기는 아직 Claude 값만 올린다. 다른 연결은 값이 하나라도 오면 저절로 세진다.
  bool get reportable => harness == 'claude-code' || accounts.isNotEmpty;

  static UsagePool? fromJson(Map<String, Object?> o) {
    final id = _text(o['credentialId']);
    final name = _text(o['pool']);
    if (id == null || name == null) return null;
    final count = o['accountCount'];
    return UsagePool(
      credentialId: id,
      pool: name,
      harness: _text(o['harness']),
      accountCount: count is int ? count : null,
      accounts: _maps(o['accounts']).map(UsageAccount.fromJson).nonNulls.toList(growable: false),
    );
  }
}

/// 한 기기의 새로고침 상태. 이름은 서버의 낱말과 같다([noResponse] 만 `no_response`).
enum UsageRefreshState {
  reading,
  done,
  noResponse,
  failed,
  offline,
  unsupported,
  off;

  static UsageRefreshState? parse(Object? v) =>
      v == 'no_response' ? noResponse : values.where((s) => s != noResponse && s.name == v).firstOrNull;
}

class UsageRefresh {
  const UsageRefresh({required this.state, this.startedAt, this.endsAt});

  final UsageRefreshState state;

  /// 둘 다 서버 시계다. 기기 시계인 `readAt` 과 견주지 않는다.
  final DateTime? startedAt;
  final DateTime? endsAt;

  static UsageRefresh? _parse(Object? v) {
    final o = _map(v);
    final state = UsageRefreshState.parse(o?['state']);
    return state == null
        ? null
        : UsageRefresh(state: state, startedAt: _time(o!['startedAt']), endsAt: _time(o['endsAt']));
  }
}

class UsageDevice {
  const UsageDevice({
    required this.id,
    required this.name,
    this.online = false,
    this.upload = true,
    this.canReport,
    this.refresh,
    this.pools = const [],
  });

  final String id;
  final String name;
  final bool online;

  /// 「사용량 올리기」 스위치.
  final bool upload;

  /// 값을 보낼 수 있는 판인가. 끊겨 있으면 모른다(null).
  final bool? canReport;

  /// 마지막 새로고침. 비면 끝난 것으로 본다(누른 적이 없거나, 10분이 지났거나, 서버가 다시 떴다).
  final UsageRefresh? refresh;
  final List<UsagePool> pools;

  bool get isReading => upload && refresh?.state == UsageRefreshState.reading;

  /// 그 기기의 설정 파일에서 올리기를 껐다. 앱의 스위치([upload])는 켜져 있다.
  bool get fileOff => upload && refresh?.state == UsageRefreshState.off;

  /// 받을 값이 없는 기기 — 새로고침한 기기 수에 넣지 않는다.
  bool get nothingToRead => !pools.any((p) => p.reportable);

  static UsageDevice? fromJson(Map<String, Object?> o) {
    final id = _text(o['operatorId']);
    if (id == null) return null;
    final can = o['canReport'];
    return UsageDevice(
      id: id,
      name: _text(o['label']) ?? _text(o['name']) ?? id,
      online: o['online'] == true,
      upload: o['upload'] != false,
      canReport: can is bool ? can : null,
      refresh: UsageRefresh._parse(o['refresh']),
      pools: _maps(o['pools']).map(UsagePool.fromJson).nonNulls.toList(growable: false),
    );
  }
}

class ProviderUsage {
  const ProviderUsage({this.devices = const [], this.needsNotice = false, this.canRefresh = false, this.now});

  final List<UsageDevice> devices;

  /// 올리기 전 안내를 아직 확인하지 않았다. 옛 서버에는 이 칸이 없다 — 그때는 안내를 띄우지 않는다.
  final bool needsNotice;

  /// 기기들을 다시 재게 할 수 있는 서버인가. 옛 서버에는 `refresh` 칸이 아예 없고, 기능을 끈 서버는 눌러도 받지 않는다.
  final bool canRefresh;

  /// 답을 지은 때의 서버 시각.
  final DateTime? now;

  factory ProviderUsage.fromJson(Map<String, Object?> o) => ProviderUsage(
        devices: _maps(o['devices']).map(UsageDevice.fromJson).nonNulls.toList(growable: false),
        needsNotice: o['needsNotice'] == true,
        canRefresh: o['enabled'] != false && _maps(o['devices']).any((d) => d.containsKey('refresh')),
        now: _time(o['now']),
      );

  /// 구독 연결이 하나라도 있는가.
  bool get hasPools => devices.any((d) => d.pools.isNotEmpty);
}

/// 새로고침을 누른 답.
class UsageRefreshStart {
  const UsageRefreshStart({required this.started, required this.states});

  /// 이번에 새로 보낸 기기 수.
  final int started;

  /// 기기 id → 상태. 모르는 상태는 빈다.
  final Map<String, UsageRefreshState?> states;

  factory UsageRefreshStart.fromJson(Map<String, Object?> o) {
    final n = o['started'];
    return UsageRefreshStart(
      started: n is int ? n : 0,
      states: {
        for (final d in _maps(o['devices']))
          ?_text(d['operatorId']): UsageRefreshState.parse(d['state']),
      },
    );
  }
}

// ── 화면 모양 ──────────────────────────────────────────────────────────────

/// 계정 하나의 상태. 겹치면 앞선 것 하나만 적는다: 로그인 풀림 → 다 씀 → 옛 값 → 곧 참 → 여유.
enum UsageStatus { available, near, full, stale, unknown, signedOut }

/// 한 기기가 그 계정을 읽은 기록.
class UsageSource {
  const UsageSource(this.device, this.account);
  final UsageDevice device;
  final UsageAccount account;
}

/// 화면의 계정 한 줄 — 같은 연결의 같은 구독은 기기가 여럿이어도 한 줄이다.
class UsageRow {
  const UsageRow({
    required this.key,
    required this.sources,
    required this.status,
    this.readers = const [],
    this.label,
    this.ordinal,
    this.limits = const [],
    this.readAt,
    this.until,
    this.onlyOn,
    this.sameAs,
    this.reading = false,
    this.notUpdated = false,
  });

  final String key;

  /// 새 값을 기다린다 — 보이는 값은 앞 값이다.
  final bool reading;

  /// 새로고침했는데 이 계정만 새 값을 못 읽었다.
  final bool notUpdated;

  /// 이 연결에서 이 계정을 가진 기기들. 비지 않는다.
  final List<UsageSource> sources;

  /// 이 구독을 읽은 기기들 — 값을 나눠 쓰는 다른 연결의 기기도 든다. 최근 순이고 기기마다 한 번, 읽은 적이 없으면 빠진다.
  final List<UsageSource> readers;
  final UsageStatus status;
  final String? label;

  /// 한 연결에 이름이 같은 다른 계정이 있을 때의 순번(1부터).
  final int? ordinal;

  /// 가장 최근에 읽은 값.
  final List<UsageLimit> limits;
  final DateTime? readAt;

  /// 곧 참·다 씀이 풀리는 때. 모르면 빈다.
  final DateTime? until;

  /// 연결은 여러 기기에 있는데 이 계정은 한 기기에만 있을 때 그 기기 이름.
  final String? onlyOn;

  /// 앞에 나온 다른 연결과 같은 구독이면 그 연결 이름.
  final String? sameAs;

  /// 접힌 줄에 보일 한도 — 초기화되지 않은 것 중 가장 많이 찬 것. 모두 초기화됐으면 첫 번째.
  UsageLimit? topLimit(DateTime now) {
    UsageLimit? top;
    for (final l in limits) {
      if (l.isReset(now)) continue;
      if (top == null || l.percent > top.percent) top = l;
    }
    return top ?? limits.firstOrNull;
  }

  /// 로그인이 풀린 기기 이름들.
  List<String> get signedOutOn => [
        for (final s in sources)
          if (s.account.failure == 'signed_out') s.device.name,
      ];
}

class UsagePoolView {
  const UsagePoolView({required this.id, required this.name, required this.devices, required this.rows, this.accountCount});

  final String id;
  final String name;
  final List<UsageDevice> devices;
  final List<UsageRow> rows;
  final int? accountCount;

  int get available => rows.where((r) => r.status == UsageStatus.available).length;

  /// 값을 아는 계정이 하나도 없다. 이때 「여유 0/n」이라 적으면 다 쓴 것처럼 읽힌다.
  bool get allUnknown => rows.every((r) => r.status == UsageStatus.unknown);

  /// 가진 기기가 모두 「사용량 올리기」를 껐다.
  bool get allOff => devices.every((d) => !d.upload);

  /// 올리는 기기가 모두 끊겨 있다.
  /// 새 값을 읽는 중인 기기. 받을 값이 없는 연결은 기다리는 것이 아니다.
  bool isReading(UsageDevice d) => d.isReading && d.pools.any((p) => p.credentialId == id && p.reportable);
  bool get reading => devices.any(isReading);

  bool get allOffline => !allOff && devices.where((d) => d.upload).every((d) => !d.online);

  /// 이 연결의 기기들이 읽은 가장 늦은 때.
  DateTime? get readAt => _latest([
        for (final r in rows)
          for (final s in r.sources) s.account.readAt,
      ]);
}

/// 끊긴 기기와 그 기기가 마지막으로 읽은 때.
typedef OfflineDevice = ({String id, String name, DateTime readAt});

class UsageBoard {
  const UsageBoard({
    required this.pools,
    required this.offline,
    required this.total,
    required this.available,
    this.refresh = const UsageRefreshView(),
    this.readAt,
  });

  final List<UsagePoolView> pools;
  final List<OfflineDevice> offline;
  final UsageRefreshView refresh;

  /// 계정 수와 그중 여유 있는 수. 여러 연결에 있는 같은 구독은 한 번만 센다.
  final int total;
  final int available;

  /// 값을 아는 계정이 하나도 없다(계정이 없는 것도 든다).
  bool get allUnknown => pools.every((p) => p.allUnknown);

  /// 받은 값이 하나라도 있는가.
  bool get hasValues => pools.any((p) => p.rows.any((r) => r.readAt != null));

  /// 화면 머리의 「{time}에 읽음」 — 연결된 기기 가운데 가장 오래된 것. 새로 읽지 못해 띠에 나온 기기와 계정은 뺀다: 이 시각보다 옛
  /// 값은 끊긴 기기와 띠에 적힌 것뿐이다. 띠에 나온 기기밖에 없으면 빈다.
  final DateTime? readAt;
}

/// 새로고침이 왜 덜 됐는가. 한 기기는 띠에 한 번만 나온다.
enum UsageBandKind {
  /// 일부 계정만 못 읽었다.
  accounts,

  /// 계정을 하나도 못 읽었다. 로그인이 풀린 계정은 치지 않는다.
  all,

  /// 서버가 값을 저장하지 못했다.
  failed,
  noResponse,
}

/// [readAt] 은 그 기기가 앞서 읽은 때다.
typedef UsageBand = ({UsageDevice device, UsageBandKind kind, int count, DateTime? readAt});

/// 새로고침의 진행과 결과.
class UsageRefreshView {
  const UsageRefreshView({
    this.total = 0,
    this.done = 0,
    this.reading = false,
    this.bands = const [],
    this.outdated = const [],
  });

  /// 새 값을 줄 수 있는 기기 수와 그중 읽은 수.
  final int total;
  final int done;
  final bool reading;
  final List<UsageBand> bands;

  /// 값은 올리지만 새로고침을 모르는 옛 판 기기.
  final List<UsageDevice> outdated;
}

/// 새로고침을 누른 직후의 한 줄.
enum UsagePressNote { noneOnline, noneReadable, justRead, soon, startFailed }

/// 진행이 보이면 말하지 않는다. 받을 값이 없는 기기([idle])는 세지 않는다.
UsagePressNote? usagePressNote(UsageRefreshStart out, Set<String> idle) {
  const skip = {null, UsageRefreshState.offline, UsageRefreshState.unsupported, UsageRefreshState.off};
  final counted = [
    for (final MapEntry(:key, :value) in out.states.entries)
      if (!skip.contains(value) && !idle.contains(key)) value,
  ];
  if (counted.contains(UsageRefreshState.reading)) return null;
  if (counted.isEmpty) {
    return out.states.isNotEmpty && out.states.values.every((s) => s == UsageRefreshState.offline)
        ? UsagePressNote.noneOnline
        : UsagePressNote.noneReadable;
  }
  if (out.started > 0) return null;
  return counted.every((s) => s == UsageRefreshState.done) ? UsagePressNote.justRead : UsagePressNote.soon;
}

DateTime? _latest(Iterable<DateTime?> all) {
  DateTime? out;
  for (final t in all) {
    if (t != null && (out == null || t.isAfter(out))) out = t;
  }
  return out;
}

UsageAccount? _freshest(Iterable<UsageAccount> all) {
  UsageAccount? out;
  for (final a in all) {
    if (a.readAt != null && (out == null || a.readAt!.isAfter(out.readAt!))) out = a;
  }
  return out;
}

/// 읽은 기록을 기기마다 가장 최근 것 하나로 줄여 최근 순으로 세운다.
List<UsageSource> _readers(Iterable<UsageSource> all) {
  final latest = <String, UsageSource>{};
  for (final s in all) {
    final at = s.account.readAt;
    if (at == null) continue;
    final had = latest[s.device.id]?.account.readAt;
    if (had == null || at.isAfter(had)) latest[s.device.id] = s;
  }
  return latest.values.toList()..sort((a, b) => b.account.readAt!.compareTo(a.account.readAt!));
}

(UsageStatus, DateTime?) _judge(List<UsageAccount> own, UsageAccount? best, DateTime now) {
  if (own.every((a) => a.failure == 'signed_out')) return (UsageStatus.signedOut, null);
  if (best == null || best.limits.isEmpty) return (UsageStatus.unknown, null);
  final old = now.difference(best.readAt!) > usageStaleAfter;
  final live = best.limits.where((l) => !l.isReset(now)).toList();
  // 풀리는 때는 찬 한도가 모두 풀리는 때다. 하나라도 모르면 적지 않는다.
  DateTime? until(Iterable<UsageLimit> filled) =>
      filled.any((l) => l.resetsAt == null) ? null : _latest(filled.map((l) => l.resetsAt));
  // 다 쓴 한도는 초기화 전에는 줄지 않으므로 값이 오래돼도 맞다. 초기화 시각을 모르면 그렇게 말할 수 없다.
  final full = live.where((l) => l.percent >= 100 && (!old || l.resetsAt != null)).toList();
  if (full.isNotEmpty) return (UsageStatus.full, until(full));
  if (old || live.length < best.limits.length) return (UsageStatus.stale, null);
  final near = live.where((l) => l.percent >= usageNearPercent).toList();
  if (near.isNotEmpty) return (UsageStatus.near, until(near));
  return (UsageStatus.available, null);
}

/// 새로고침에서 이 기기가 새 값을 못 읽은 계정. 로그인 풀림은 다시 읽어도 풀리지 않고, 같은 구독을 다른 기기가 새로 읽었으면 실패가 아니다.
/// [shared] 는 같은 구독을 읽은 기록 모두다.
bool _readFailed(UsageSource s, List<UsageSource> shared) {
  final failure = s.account.failure;
  if (s.device.refresh?.state != UsageRefreshState.done || failure == null || failure == 'signed_out') return false;
  return !shared.any((x) => x.device.id != s.device.id && _readFresh(x));
}

bool _readFresh(UsageSource s) => s.account.failure == null && s.device.refresh?.state == UsageRefreshState.done;

UsageRefreshView _refreshView(ProviderUsage usage, Map<int, List<UsageSource>> byGroup) {
  var (total, done, reading) = (0, 0, false);
  final bands = <UsageBand>[];
  final outdated = <UsageDevice>[];
  for (final d in usage.devices) {
    final state = d.upload ? d.refresh?.state : null;
    final accounts = [for (final p in d.pools) ...p.accounts];
    final readAt = _latest(accounts.map((a) => a.readAt));
    if (state == UsageRefreshState.unsupported && d.online && readAt != null) outdated.add(d);
    final kind = switch (state) {
      null || UsageRefreshState.offline || UsageRefreshState.unsupported || UsageRefreshState.off => null,
      _ when d.nothingToRead => null,
      final s => s,
    };
    if (kind == null) continue;
    total++;
    if (kind == UsageRefreshState.reading) {
      reading = true;
      continue;
    }
    // 로그인이 풀린 계정은 다시 읽어도 새 값이 없다 — 나머지가 모두 실패했으면 이 기기에서 읽은 것이 없다.
    final readable = accounts.where((a) => a.failure != 'signed_out');
    final count = accounts.where((a) => _readFailed(UsageSource(d, a), byGroup[a.sameGroup] ?? const [])).length;
    final band = switch (kind) {
      UsageRefreshState.failed => UsageBandKind.failed,
      UsageRefreshState.noResponse => UsageBandKind.noResponse,
      _ when count == 0 => null,
      _ => count == readable.length ? UsageBandKind.all : UsageBandKind.accounts,
    };
    if (band == null || band == UsageBandKind.accounts) done++;
    // 끊긴 기기는 「끊김」 띠와 연결 머리가 이미 말한다.
    if (band != null && d.online) {
      final at = band == UsageBandKind.all ? _latest(readable.map((a) => a.readAt)) : readAt;
      bands.add((device: d, kind: band, count: count, readAt: at));
    }
  }
  return UsageRefreshView(total: total, done: done, reading: reading, bands: bands, outdated: outdated);
}

const _statusOrder = [
  UsageStatus.available,
  UsageStatus.near,
  UsageStatus.full,
  UsageStatus.stale,
  UsageStatus.unknown,
  UsageStatus.signedOut,
];

/// 응답 → 화면. 순수 함수다.
UsageBoard buildUsageBoard(ProviderUsage usage, DateTime now) {
  // 끈 기기의 값은 서버가 지운다. 응답에 남아 있어도 그리지 않는다.
  List<UsageAccount> accountsOf(UsageDevice d, UsagePool p) => d.upload ? p.accounts : const [];

  // 같은 구독은 어느 연결·기기에서 읽었든 가장 최근 값을 쓴다.
  final byGroup = <int, List<UsageSource>>{};
  final holders = <String, List<(UsageDevice, UsagePool)>>{};
  for (final d in usage.devices) {
    for (final p in d.pools) {
      holders.putIfAbsent(p.credentialId, () => []).add((d, p));
      for (final a in accountsOf(d, p)) {
        if (a.sameGroup case final g?) byGroup.putIfAbsent(g, () => []).add(UsageSource(d, a));
      }
    }
  }

  final firstPool = <int, String>{};
  final pools = <UsagePoolView>[];
  for (final MapEntry(key: id, value: held) in holders.entries) {
    final name = held.first.$2.pool;
    final merged = <String, List<UsageSource>>{};
    for (final (d, p) in held) {
      for (final a in accountsOf(d, p)) {
        // 비교할 값이 없으면 같은 계정인지 알 수 없다 — 합치지 않는다.
        final key = a.sameGroup != null ? 'g${a.sameGroup}' : 'd${d.id}/${a.account}';
        merged.putIfAbsent(key, () => []).add(UsageSource(d, a));
      }
    }

    String? labelOf(List<UsageSource> s) {
      final group = s.first.account.sameGroup;
      final all = [for (final x in [...s, ...?byGroup[group]]) x.account];
      return _freshest(all.where((a) => a.label != null))?.label ?? all.map((a) => a.label).nonNulls.firstOrNull;
    }

    // 순번은 값이 바뀌어도 그대로여야 한다 — 상태가 아니라 묶음 번호와 자리 이름 순서로 매긴다.
    int stable(MapEntry<String, List<UsageSource>> a, MapEntry<String, List<UsageSource>> b) {
      final (x, y) = (a.value.first.account.sameGroup, b.value.first.account.sameGroup);
      if (x != null && y != null) return x.compareTo(y);
      if (x != null || y != null) return x != null ? -1 : 1;
      return a.key.compareTo(b.key);
    }

    final entries = merged.entries.toList()..sort(stable);
    final sameName = <String?, int>{};
    for (final e in entries) {
      sameName.update(labelOf(e.value), (n) => n + 1, ifAbsent: () => 1);
    }
    final numbered = <String?, int>{};
    final reporting = {for (final (d, p) in held) if (accountsOf(d, p).isNotEmpty) d.id};

    final rows = <UsageRow>[];
    for (final MapEntry(:key, value: sources) in entries) {
      final own = [for (final s in sources) s.account];
      final group = own.first.sameGroup;
      final shared = group == null ? sources : byGroup[group]!;
      final best = _freshest(shared.map((s) => s.account));
      final (status, until) = _judge(own, best, now);
      final label = labelOf(sources);
      final earlier = group == null ? null : firstPool[group];
      rows.add(UsageRow(
        key: '$id/$key',
        sources: sources,
        readers: _readers(shared),
        status: status,
        label: label,
        ordinal: sameName[label]! > 1 ? numbered.update(label, (n) => n + 1, ifAbsent: () => 1) : null,
        limits: best?.limits ?? const [],
        readAt: best?.readAt,
        until: until,
        onlyOn: group != null && reporting.length > 1 && {for (final s in sources) s.device.id}.length == 1
            ? sources.first.device.name
            : null,
        sameAs: earlier,
        reading: sources.any((s) => s.device.isReading) && !shared.any(_readFresh),
        notUpdated: sources.every((s) => _readFailed(s, shared)),
      ));
    }
    for (final r in rows) {
      if (r.sources.first.account.sameGroup case final g?) firstPool.putIfAbsent(g, () => name);
    }

    // 여유가 많은 계정이 위로 온다.
    double fill(UsageRow r) => r.topLimit(now)?.percent ?? 0;
    final at = {for (final (i, r) in rows.indexed) r.key: i};
    rows.sort((a, b) {
      var c = _statusOrder.indexOf(a.status).compareTo(_statusOrder.indexOf(b.status));
      if (c == 0 && a.until != null && b.until != null) c = a.until!.compareTo(b.until!);
      if (c == 0) c = fill(a).compareTo(fill(b));
      return c != 0 ? c : at[a.key]!.compareTo(at[b.key]!);
    });

    pools.add(UsagePoolView(
      id: id,
      name: name,
      devices: [for (final (d, _) in held) d],
      rows: rows,
      accountCount: held.map((h) => h.$2.accountCount).nonNulls.fold<int?>(null, (m, n) => m == null || n > m ? n : m),
    ));
  }
  // 끈 기기만 가진 연결은 볼 값이 없다 — 맨 아래로.
  final ordered = [...pools.where((p) => !p.allOff), ...pools.where((p) => p.allOff)];

  DateTime? lastRead(UsageDevice d) =>
      _latest([for (final p in d.pools) for (final a in accountsOf(d, p)) a.readAt]);
  final refresh = _refreshView(usage, byGroup);
  final banded = {for (final b in refresh.bands) b.device.id: b.kind};
  DateTime? oldest;
  for (final d in usage.devices.where((d) => d.online)) {
    final t = switch (banded[d.id]) {
      null => lastRead(d),
      UsageBandKind.accounts =>
        _latest([for (final p in d.pools) for (final a in p.accounts) if (a.failure == null) a.readAt]),
      _ => null,
    };
    if (t != null && (oldest == null || t.isBefore(oldest))) oldest = t;
  }

  final counted = <String>{};
  var available = 0;
  for (final p in ordered) {
    for (final r in p.rows) {
      final group = r.sources.first.account.sameGroup;
      if (!counted.add(group == null ? r.key : 'g$group')) continue;
      // 한 연결에서 로그인이 풀렸어도 다른 연결에서 쓸 수 있으면 여유다.
      final ok = group == null
          ? r.status == UsageStatus.available
          : ordered.any((q) => q.rows.any(
              (x) => x.sources.first.account.sameGroup == group && x.status == UsageStatus.available));
      if (ok) available++;
    }
  }

  return UsageBoard(
    pools: ordered,
    offline: [
      for (final d in usage.devices)
        if (!d.online)
          if (lastRead(d) case final t?) (id: d.id, name: d.name, readAt: t),
    ],
    total: counted.length,
    available: available,
    refresh: refresh,
    readAt: oldest ?? (banded.isEmpty ? _latest(usage.devices.map(lastRead)) : null),
  );
}
