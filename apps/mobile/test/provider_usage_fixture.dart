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
          if (model != null) {..._limit(model, 4000)!, 'label': 'Fable'},
        ],
      },
      'failure': failure,
      'readAt': session == null && weekly == null && model == null ? null : _at(-readAgo),
      'reportedAt': _at(-readAgo),
    };

Map<String, Object?> pool(String name, List<Object?> accounts, {int? count}) => {
      'credentialId': 'cred-$name',
      'harness': 'claude-code',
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
}) =>
    {
      'operatorId': name,
      'name': name,
      'label': null,
      'lastSeenAt': _at(online ? 0 : -700),
      'online': online,
      'upload': upload,
      'canReport': online ? canReport : null,
      'pools': pools,
    };
