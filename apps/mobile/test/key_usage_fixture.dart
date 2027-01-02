// `GET /accounts/me/key-usage`·`GET /exec/keys` 의 가짜 답. 이름·수치는 모두 지어낸 것이다. 지금은 한국 시간 2026-12-31 14:30.

/// 한국 시간 `12-30 09:12` → ISO.
String kst(String at) => DateTime.parse('2026-${at.replaceFirst(' ', 'T')}:00+09:00').toUtc().toIso8601String();

Map<String, Object?> modelUse(String? name, int input, int output,
        {int cacheRead = 0, int cacheWrite = 0, int turns = 3, String last = '12-31 13:35'}) =>
    {
      'model': name,
      'input': input,
      'output': output,
      'cacheRead': cacheRead,
      'cacheWrite': cacheWrite,
      'turns': turns,
      'lastUsedAt': kst(last),
    };

Map<String, Object?> usageKey(String id, List<Object?> models, {String? last = '12-31 14:02', int missed = 0}) => {
      'credentialId': id,
      'name': 'x',
      'deleted': false,
      'lastUsedAt': last == null ? null : kst(last),
      'turns': 5,
      'turnsWithoutTokens': missed,
      'models': models,
    };

/// 지운 키에는 이름이 없고, 토큰 기록이 없는 턴은 셀 수 없다.
Map<String, Object?> goneKey(String id, String last, List<Object?> models) =>
    {...usageKey(id, models, last: last), 'name': null, 'deleted': true, 'turnsWithoutTokens': null};

Map<String, Object?> keyUsageBody(int days, [List<Object?> keys = const []]) => {
      'enabled': true,
      'days': days,
      'from': const {1: '2026-12-31', 7: '2026-12-25', 30: '2026-12-02'}[days],
      'to': '2026-12-31',
      'timeZone': 'Asia/Seoul',
      'countedSince': '2026-11-20',
      'deletedKeyUsedRecently': false,
      'keys': keys,
      'now': '2026-12-31T05:30:00Z',
    };

Map<String, Object?> execKey(String id,
        {String provider = 'anthropic', String baseUrl = 'https://api.example.com', String name = 'x', List<String> agents = const []}) =>
    {
      'id': id,
      'name': name,
      'provider': provider,
      'baseUrl': baseUrl,
      'harnesses': const ['claude-code'],
      'kept': true,
      'secretId': 's-$id',
      'agentIds': agents,
    };
