import 'dart:convert';

import 'package:flutter/foundation.dart';

import 'api/models.dart';

/// **뒤채움 계측**(S0, 기본 꺼짐) — 고치기 전후를 같은 자로 재려는 진단 도구다.
///
/// 켜는 법: `flutter run --dart-define=HARKROOM_PERF_TRACE=true`. 켜져 있으면 [AppState.loadOlder] 가
/// 한 페이지를 받을 때마다 `debugPrint` 한 줄(JSON, `[harkroom.perf] ` 접두)을 남긴다:
///
/// - `n` — 이 채널에서 지금까지 받은 뒤채움 회수(앱이 떠 있는 동안).
/// - `bytes` — 그 응답 본문 길이(바이트). `rows` — 받은 행 수(답글 포함).
/// - `feedAdded` — 그 페이지로 본문(채널 목록)에 새로 선 줄 수. `rows` 와의 차가 화면에 안 서는 답글이다.
/// - `totalBytes`·`totalRows`·`totalFeedAdded` — 이 채널의 누계.
///
/// 꺼져 있을 때의 비용: 세는 자리마다 `bool` 비교 한 번.
class PerfTrace {
  PerfTrace._();

  /// 테스트가 켜고 끈다. 빌드에서는 dart-define 으로만 켜진다.
  static bool enabled = const bool.fromEnvironment('HARKROOM_PERF_TRACE');

  /// 찍는 곳. 테스트가 바꿔 끼운다.
  static void Function(String line) sink = _print;
  static void _print(String line) => debugPrint(line);

  /// 경로(쿼리 뺀 것)별 마지막 응답 본문 길이. 켜져 있을 때만 채운다.
  static final Map<String, int> _lastBytes = {};
  static final Map<String, Map<String, int>> _totals = {};

  /// api 응답 하나. [ApiClient] 가 본문을 받은 자리에서 부른다.
  static void noteResponse(String path, int bytes) {
    if (!enabled) return;
    final q = path.indexOf('?');
    _lastBytes[q < 0 ? path : path.substring(0, q)] = bytes;
  }

  /// 채널 뒤채움 한 페이지를 받았다. [added] 는 이미 있던 줄을 뺀 새 행들이다.
  static void older(String channelId, int rows, Iterable<MessageRow> added) {
    if (!enabled) return;
    final bytes = _lastBytes.remove('/channels/$channelId/messages') ?? 0;
    final feedAdded = added.where((m) => m.inChannelFeed).length;
    final t = _totals.putIfAbsent(channelId, () => {'n': 0, 'bytes': 0, 'rows': 0, 'feedAdded': 0});
    t['n'] = t['n']! + 1;
    t['bytes'] = t['bytes']! + bytes;
    t['rows'] = t['rows']! + rows;
    t['feedAdded'] = t['feedAdded']! + feedAdded;
    sink('[harkroom.perf] ${jsonEncode({
      'kind': 'loadOlder',
      'channelId': channelId,
      'n': t['n'],
      'bytes': bytes,
      'rows': rows,
      'feedAdded': feedAdded,
      'totalBytes': t['bytes'],
      'totalRows': t['rows'],
      'totalFeedAdded': t['feedAdded'],
    })}');
  }

  /// 이 채널의 누계(테스트·디버거용). 기록이 없으면 `null`.
  static Map<String, int>? totals(String channelId) {
    final t = _totals[channelId];
    return t == null ? null : Map.unmodifiable(t);
  }

  @visibleForTesting
  static void reset() {
    _lastBytes.clear();
    _totals.clear();
  }
}
