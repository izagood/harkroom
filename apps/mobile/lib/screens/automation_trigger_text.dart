import '../i18n/i18n.dart';

/// 자동화 시작 조건의 한 줄 — 데스크톱 `describeTrigger`(`lib/automation.ts`)와 같은 문장이다. 시간대는 늘 적고, 지켜볼 채널은 이름으로 잇는다.
/// 모르는 종류나 모양이면 저장된 값을 `칸: 값` 으로 보인다 — 빈칸보다 낫다.
String describeTrigger(Strings t, Map<Object?, Object?> v, String Function(Object? id) channel) =>
    _known(t, v, channel) ?? v.entries.map((e) => '${e.key}: ${e.value is List ? (e.value as List).join(', ') : e.value}').join(' · ');

String? _known(Strings t, Map<Object?, Object?> v, String Function(Object? id) channel) {
  switch (v['kind']) {
    case 'webhook':
      return t.automationTriggerWebhook;
    case 'failure':
      final ids = v['channelIds'];
      if (ids is! List) return null;
      return '${t.automationTriggerFailure(ids.length)} · ${ids.map(channel).join(', ')}';
    case 'github':
      final (repo, event, branch, paths, change) = (v['repo'], v['event'], v['branch'], v['paths'], v['change']);
      if (repo is! String || event is! String) return null;
      final how = switch (change) {
        'added' => t.automationChangeAdded,
        'modified' => t.automationChangeModified,
        'removed' => t.automationChangeRemoved,
        null => null,
        _ => '$change',
      };
      final what = switch (event) {
        'push' => t.automationEventPush,
        'pull_request.merged' => t.automationEventPrMerged,
        'release.published' => t.automationEventRelease,
        'workflow_run.completed' => t.automationEventWorkflow,
        _ => event,
      };
      final line = [repo, what, if (branch is String && branch.isNotEmpty) branch, if (paths is List && paths.isNotEmpty) paths.join(', ')].join(' · ');
      return how == null ? line : '$line ($how)';
    case 'schedule':
      final (time, tz) = (v['time'], v['tz']);
      if (time is! String || tz is! String) return null;
      final at = '$time (${_zone(t, tz)})';
      switch (v['freq']) {
        case 'daily':
          return t.automationTriggerDaily(at);
        case 'weekly':
          final days = v['weekdays'];
          if (days is! List || days.isEmpty || days.any((d) => d is! int || d < 0 || d > 6)) return null;
          return t.automationTriggerWeekly(days.map((d) => t.automationWeekdays[d as int]).join(', '), at);
        case 'monthly':
          final day = v['monthDay'];
          return day is int ? t.automationTriggerMonthly(day, at) : null;
      }
  }
  return null;
}

/// `Asia/Seoul` → 「서울 시간」. 이름을 모르는 도시는 시간대 이름의 끝 조각을 쓴다(데스크톱 `timeZoneName`).
String _zone(Strings t, String tz) {
  if (tz == 'UTC') return tz;
  // 이름의 부호가 실제 차이와 반대다.
  final etc = RegExp(r'^Etc/GMT(?:([+-])(\d+))?').firstMatch(tz);
  if (etc != null) {
    final n = etc[2];
    return n == null || n == '0' ? 'GMT' : 'GMT${etc[1] == '-' ? '+' : '-'}$n';
  }
  return t.timeZoneOf(t.timeZoneCities[tz] ?? tz.substring(tz.lastIndexOf('/') + 1).replaceAll('_', ' '));
}
