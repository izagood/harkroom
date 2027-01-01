/// 내 API 키별·모델별 토큰 사용량(`GET /accounts/me/key-usage`)과 내 키 목록(`GET /exec/keys`) — 응답 읽기와 화면이 쓸 규칙.
///
/// 「없다」와 「모른다」를 가른다: 기능이 꺼진 서버(`enabled: false`)는 null, 모양이 다른 답은 던진다. 수를 0 으로 채우지 않는다.
/// 날짜와 시각은 모두 한국 시간이다 — 서버가 한국 날짜로 센다. 모델 이름은 러너가 말한 값이라 글자로만 그린다.
library;

const List<int> keyUsageDays = [1, 7, 30];
const int keyUsageDefaultDays = 7;

/// 펼친 키에서 처음 보이는 모델 수.
const int keyUsageModelsShown = 8;

/// 처음 보이는 지운 키 수.
const int keyUsageDeletedShown = 3;

Never _bad(String what) => throw FormatException('key usage: $what');
Map<String, Object?> _obj(Object? v) => v is Map ? Map<String, Object?>.from(v) : _bad('expected an object');
List<Map<String, Object?>> _list(Object? v) => v is List ? v.map(_obj).toList() : _bad('expected a list');
int _count(Object? v) => v is num && v.isFinite && v >= 0 ? v.round() : _bad('expected a count');
String _id(Object? v) => v is String && v.isNotEmpty ? v : _bad('expected an id');
DateTime? _time(Object? v) => v is String ? DateTime.tryParse(v)?.toUtc() : null;
String? _text(Object? v) => v is String && v.trim().isNotEmpty ? v.trim() : null;
final _dayShape = RegExp(r'^\d{4}-\d{2}-\d{2}$');
String _day(Object? v) => v is String && _dayShape.hasMatch(v) ? v : _bad('expected a day');

class TokenCounts {
  const TokenCounts({this.input = 0, this.output = 0, this.cacheRead = 0, this.cacheWrite = 0});

  final int input;
  final int output;
  final int cacheRead;
  final int cacheWrite;

  TokenCounts operator +(TokenCounts o) => TokenCounts(
        input: input + o.input,
        output: output + o.output,
        cacheRead: cacheRead + o.cacheRead,
        cacheWrite: cacheWrite + o.cacheWrite,
      );
}

class ModelUsage {
  const ModelUsage({required this.model, required this.turns, required this.lastUsedAt, required this.tokens});

  /// 비면 이름을 모른다.
  final String? model;
  final int turns;
  final DateTime? lastUsedAt;
  final TokenCounts tokens;
}

class KeyUsageRow {
  const KeyUsageRow({
    required this.credentialId,
    required this.deleted,
    required this.lastUsedAt,
    required this.turnsWithoutTokens,
    required this.models,
  });

  final String credentialId;
  final bool deleted;

  /// 최근 90일 안의 마지막 사용. 비면 그 안에 쓴 기록이 없다 — 「쓴 적 없음」이 아니다.
  final DateTime? lastUsedAt;

  /// 토큰 기록이 없는 턴. 지운 키는 셀 수 없어 비어 있다.
  final int? turnsWithoutTokens;

  /// 입력 + 출력이 많은 순서. 이름을 모르는 모델은 맨 끝.
  final List<ModelUsage> models;

  TokenCounts get total => models.fold(const TokenCounts(), (sum, m) => sum + m.tokens);
}

class KeyUsage {
  const KeyUsage({
    required this.days,
    required this.from,
    required this.countedSince,
    required this.deletedKeyUsedRecently,
    required this.now,
    required this.keys,
  });

  final int days;

  /// 기간의 첫날(`2026-12-25`).
  final String from;

  /// 최근 90일 안에서 내 기록이 있는 가장 이른 날.
  final String? countedSince;

  /// 살아 있는 키가 없어도 칸을 보일 까닭 — 지난 30일 안에 쓴 지운 키가 있다.
  final bool deletedKeyUsedRecently;
  final DateTime now;
  final List<KeyUsageRow> keys;

  /// 첫 기록이 기간의 첫날보다 늦으면 그 날.
  String? get firstRecord => countedSince != null && countedSince!.compareTo(from) > 0 ? countedSince : null;

  KeyUsageRow? rowOf(String credentialId) =>
      keys.where((k) => !k.deleted && k.credentialId == credentialId).firstOrNull;

  /// 지운 키 — 최근에 쓴 것부터.
  List<KeyUsageRow> get deleted => keys.where((k) => k.deleted).toList()
    ..sort((a, b) => (b.lastUsedAt?.millisecondsSinceEpoch ?? 0).compareTo(a.lastUsedAt?.millisecondsSinceEpoch ?? 0));

  /// 기능이 꺼진 서버는 null. 모르는 모양이면 던진다 — 빈 값으로 그리면 「안 썼다」로 읽힌다.
  static KeyUsage? fromJson(Object? raw) {
    final o = _obj(raw);
    if (o['enabled'] == false) return null;
    final days = o['days'];
    if (o['enabled'] != true || !keyUsageDays.contains(days)) _bad('unexpected shape');
    return KeyUsage(
      days: days! as int,
      from: _day(o['from']),
      countedSince: o['countedSince'] == null ? null : _day(o['countedSince']),
      deletedKeyUsedRecently: o['deletedKeyUsedRecently'] == true,
      now: _time(o['now']) ?? DateTime.now().toUtc(),
      keys: [
        for (final k in _list(o['keys']))
          KeyUsageRow(
            credentialId: _id(k['credentialId']),
            deleted: k['deleted'] == true,
            lastUsedAt: _time(k['lastUsedAt']),
            turnsWithoutTokens: k['turnsWithoutTokens'] == null ? null : _count(k['turnsWithoutTokens']),
            models: _models(k['models']),
          ),
      ],
    );
  }

  static List<ModelUsage> _models(Object? raw) {
    int work(ModelUsage m) => m.tokens.input + m.tokens.output;
    return [
      for (final m in _list(raw))
        ModelUsage(
          model: _text(m['model']),
          turns: _count(m['turns']),
          lastUsedAt: _time(m['lastUsedAt']),
          tokens: TokenCounts(
            input: _count(m['input']),
            output: _count(m['output']),
            cacheRead: _count(m['cacheRead']),
            cacheWrite: _count(m['cacheWrite']),
          ),
        ),
    ]..sort((a, b) {
        if ((a.model == null) != (b.model == null)) return a.model == null ? 1 : -1;
        return work(b).compareTo(work(a));
      });
  }
}

/// 내가 넣은 키 하나. 값은 서버가 주지 않는다.
class ExecKey {
  const ExecKey({
    required this.id,
    required this.name,
    required this.provider,
    required this.baseUrl,
    required this.agentIds,
  });

  final String id;
  final String name;
  final String provider;
  final String baseUrl;
  final List<String> agentIds;

  /// 직접 정한 주소의 호스트. 못 읽으면 null.
  String? get host {
    final u = Uri.tryParse(baseUrl);
    if (u == null || u.host.isEmpty) return null;
    return u.hasPort ? '${u.host}:${u.port}' : u.host;
  }

  /// 서버가 지은 이름(`API key · … · 1a2b3c4d`)의 끝 글자 — 비밀 id 에서 온 것이라 키 값과 무관하다.
  String get tag =>
      RegExp(r' · ([0-9a-f]{8})$').firstMatch(name)?.group(1) ?? (id.length > 8 ? id.substring(0, 8) : id);

  static List<ExecKey> listFrom(Object? raw) => [
        for (final k in _list(_obj(raw)['keys']))
          ExecKey(
            id: _id(k['id']),
            name: _text(k['name']) ?? '',
            provider: _text(k['provider']) ?? '',
            baseUrl: _text(k['baseUrl']) ?? '',
            agentIds: [if (k['agentIds'] case final List<Object?> ids) ...ids.whereType<String>()],
          ),
      ];
}

/// 화면이 그릴 것. [scope] 는 누구의 값인가(커뮤니티·계정) — 지금 사람과 다르면 그리지 않는다.
class KeyUsageHeld {
  const KeyUsageHeld({
    required this.scope,
    this.on,
    this.usage,
    this.keys = const [],
    this.recentDeleted = false,
    this.failed = false,
  });

  final String scope;

  /// 이 서버에서 기능이 켜졌는가. 첫 답 전에는 null, 옛 서버(404)와 꺼진 서버는 거짓이다. 첫 읽기가 실패하면 null 인 채 [failed] 다.
  final bool? on;

  /// 고른 기간의 값. 비면 읽는 중이거나 못 읽었다.
  final KeyUsage? usage;
  final List<ExecKey> keys;

  /// 지난 30일 안에 쓴 지운 키가 있다. 다른 기간을 읽는 동안에도 둔다 — 칸이 사라졌다 다시 서지 않게.
  final bool recentDeleted;

  /// 마지막 읽기가 실패했다. 같은 기간의 앞선 값은 그대로 둔다.
  final bool failed;

  /// 칸을 둘 까닭이 있는가. 키도 지운 키의 기록도 없으면 두지 않는다. 못 읽은 것은 없는 것이 아니다.
  bool get visible => on != false && (failed || (on == true && (keys.isNotEmpty || recentDeleted)));

  /// 아직 아무 답도 못 받았다.
  bool get pending => on == null && !failed;
}

/// 한국 시간의 날짜(`12/30`)와 시각(`09:12`).
({String date, String clock}) seoulTime(DateTime at) {
  final k = at.toUtc().add(const Duration(hours: 9));
  String two(int n) => '$n'.padLeft(2, '0');
  return (date: '${k.month}/${k.day}', clock: '${two(k.hour)}:${two(k.minute)}');
}

/// `2026-12-05` → `12/5`.
String dayLabel(String day) => '${int.parse(day.substring(5, 7))}/${int.parse(day.substring(8, 10))}';

/// 세 자리마다 쉼표.
String groupedCount(int n) => '$n'.replaceAllMapped(RegExp(r'(?<=\d)(?=(\d{3})+$)'), (_) => ',');

/// 토큰 수를 짧게 적는다(`1,256만` · `12.6M`). 소수 한 자리까지 — 데스크톱의 `Intl` compact 표기와 같다.
String shortCount(int n, {required bool korean}) {
  final units = korean
      ? const [(1000, '천'), (10000, '만'), (100000000, '억'), (1000000000000, '조')]
      : const [(1000, 'K'), (1000000, 'M'), (1000000000, 'B'), (1000000000000, 'T')];
  var i = units.lastIndexWhere((u) => n >= u.$1);
  if (i < 0) return '$n';
  int tenths(int unit) => (n * 10 + unit ~/ 2) ~/ unit;
  // 999,950 은 「1,000K」 가 아니라 「1M」 이다.
  if (i + 1 < units.length && tenths(units[i].$1) * units[i].$1 >= units[i + 1].$1 * 10) i++;
  final v = tenths(units[i].$1);
  return '${groupedCount(v ~/ 10)}${v % 10 == 0 ? '' : '.${v % 10}'}${units[i].$2}';
}
