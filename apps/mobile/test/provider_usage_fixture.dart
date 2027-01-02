/// 사용량 시험이 함께 쓰는 가짜 응답. 이름·기기는 모두 지어낸 것이다.
final usageNow = DateTime(2027, 3, 10, 14, 0);

String _at(int minutes) => usageNow.add(Duration(minutes: minutes)).toUtc().toIso8601String();

Map<String, Object?>? _limit(double? pct, int? resetIn) =>
    pct == null ? null : {'usedPercent': pct, 'resetsAt': resetIn == null ? null : _at(resetIn)};

/// 한도를 하나도 안 주면 읽은 적이 없는 계정이다.
Map<String, Object?> account(
  String ref, {
  String? label,
  int? group,
  double? session,
  double? weekly,
  double? model,
  int? weeklyResetIn = 4000,
  int readAgo = 3,
  String? failure,
}) =>
    {
      'account': ref,
      'label': label,
      'sameGroup': group,
      'limits': {
        'session': _limit(session, 150),
        'weekly': _limit(weekly, weeklyResetIn),
        'modelWeekly': [
          if (model != null) {..._limit(model, 4000)!, 'label': 'Fable weekly'},
        ],
      },
      'failure': failure,
      'readAt': session == null && weekly == null && model == null ? null : _at(-readAgo),
      'reportedAt': _at(-readAgo),
    };

Map<String, Object?> pool(String name, List<Object?> accounts, {int? count, String harness = 'claude-code'}) => {
      'credentialId': 'cred-$name',
      'harness': harness,
      'pool': name,
      'accountCount': count ?? accounts.length,
      'accounts': accounts,
    };

Map<String, Object?> device(
  String name, {
  bool online = true,
  bool upload = true,
  bool? canReport = true,
  List<Object?> pools = const [],
  Map<String, Object?>? refresh,
}) =>
    {
      'operatorId': name,
      'name': name,
      'label': null,
      'lastSeenAt': _at(online ? 0 : -700),
      'online': online,
      'upload': upload,
      'canReport': online ? canReport : null,
      'refresh': refresh,
      'pools': pools,
    };

/// 새로고침 상태. [ago] 는 시작한 지 몇 초인가 — 서버는 90초를 기다린다.
Map<String, Object?> refreshed(String state, {int ago = 70}) {
  final start = usageNow.subtract(Duration(seconds: ago));
  return {
    'state': state,
    'startedAt': start.toUtc().toIso8601String(),
    'endsAt': state == 'reading' ? start.add(const Duration(seconds: 90)).toUtc().toIso8601String() : null,
  };
}
