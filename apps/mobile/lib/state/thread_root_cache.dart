import 'dart:async';
import 'dart:collection';

import 'package:flutter/foundation.dart';

import '../api/api_error.dart';
import '../api/models.dart';
import '../api/thread_title.dart';

/// 에이전트 탭이 스레드 이름을 짓는 데 쓰는 **첫 글** 캐시. 데스크톱 `lib/agentTurns.ts` 의 `useThreadRoots` 와 같은 일을 한다.
///
/// - 한 스레드는 한 번만 묻는다. 목록이 다시 와도, 화면이 다시 그려져도 받아 둔 것을 쓴다.
/// - 볼 수 없거나 지워진 글(4xx)도 답으로 기억한다 — 목록이 올 때마다 다시 묻지 않는다.
/// - 망·서버 탓의 실패는 [retryFailed] 뒤에 다시 묻는다(탭을 열 때·당겨서 새로고침).
/// - 동시에 [concurrency] 개까지만 묻는다.
class ThreadRootCache extends ChangeNotifier {
  ThreadRootCache(this._fetch);

  static const concurrency = 4;

  final Future<MessageRow> Function(String id) _fetch;

  final _rows = <String, MessageRow?>{};
  final _failed = <String>{};
  final _stale = <String>{};
  final _queue = ListQueue<String>();

  /// 묻는 중인 id → 그 요청의 표. 답이 왔을 때 표가 다르면(그 사이 고침·삭제·세션 끝) 버린다.
  final _inFlight = <String, Object>{};

  MessageRow? operator [](String id) => _rows[id];

  /// 물었지만 못 받았거나 볼 수 없는 글인가. 거짓이고 [operator []] 도 null 이면 아직 답이 없는 것이다.
  bool missing(String id) => _failed.contains(id) || (_rows.containsKey(id) && _rows[id] == null);

  /// 없거나 낡았으면 묻는다. 그리는 중에 불러도 된다 — 알림은 답이 온 뒤에만 간다.
  void request(String id) {
    if (_inFlight.containsKey(id) || _queue.contains(id) || _failed.contains(id)) return;
    if (_rows.containsKey(id) && !_stale.contains(id)) return;
    _queue.add(id);
    _pump();
  }

  void _pump() {
    while (_inFlight.length < concurrency && _queue.isNotEmpty) {
      final id = _queue.removeFirst();
      final ticket = _inFlight[id] = Object();
      unawaited(_ask(id, ticket));
    }
  }

  Future<void> _ask(String id, Object ticket) async {
    MessageRow? row;
    var answered = true;
    try {
      row = await _fetch(id);
    } on ApiError catch (e) {
      answered = e.status < 500 && e.status != 429;
    } on Object {
      answered = false;
    }
    if (_inFlight[id] != ticket) return;
    _inFlight.remove(id);
    _stale.remove(id);
    if (answered) {
      _rows[id] = row;
    } else {
      // 앞 제목이 있으면 그대로 보이고, 다음 [retryFailed] 뒤에 다시 묻는다.
      _failed.add(id);
    }
    _pump();
    notifyListeners();
  }

  /// 고친 글 — 답이 올 때까지 앞 제목을 두고 다시 묻는다. 고침 이벤트에는 스레드 제목 칸이 없을 수 있어 그 행을 그대로 쓰지 않는다.
  void touch(String id) {
    if (!_known(id)) return;
    _inFlight.remove(id);
    _failed.remove(id);
    if (_rows.containsKey(id)) _stale.add(id);
    _pump();
    notifyListeners();
  }

  /// 지운 글.
  void remove(String id) {
    if (!_known(id)) return;
    _inFlight.remove(id);
    _failed.remove(id);
    _stale.remove(id);
    _rows[id] = null;
    _pump();
    notifyListeners();
  }

  /// 볼 수 없게 된 채널의 글을 잊는다. [ids] 는 그 채널의 것으로 아는 글 — 묻는 중이거나 못 받은 글은 채널을 몰라 부르는 쪽이 준다.
  /// [remove] 와 달리 답으로 남기지 않는다 — 다시 볼 수 있게 되면 새로 묻는다.
  void forgetChannel(String channelId, Iterable<String> ids) {
    final gone = {
      ...ids,
      for (final MapEntry(:key, :value) in _rows.entries)
        if (value?.channelId == channelId) key,
    };
    if (gone.isEmpty) return;
    for (final id in gone) {
      _rows.remove(id);
      _failed.remove(id);
      _stale.remove(id);
      _inFlight.remove(id);
      _queue.remove(id);
    }
    _pump();
    notifyListeners();
  }

  /// 제목이 바뀌었다(`thread.title.changed`). 묻는 중이던 답은 바뀌기 전 것일 수 있어 다시 묻는다.
  void retitle(String id, ThreadTitle? title) {
    final row = _rows[id];
    if (row != null) _rows[id] = row.withThreadTitle(title);
    if (_inFlight.containsKey(id)) return touch(id);
    if (row != null) notifyListeners();
  }

  bool _known(String id) => _rows.containsKey(id) || _failed.contains(id) || _inFlight.containsKey(id);

  /// 못 받은 것을 다음에 그릴 때 다시 묻는다.
  void retryFailed() {
    if (_failed.isEmpty) return;
    _stale.addAll(_failed.where(_rows.containsKey));
    _failed.clear();
    notifyListeners();
  }

  /// 끊긴 사이의 고침·삭제는 이벤트로 오지 않는다 — 다시 붙으면 보이는 것만 다시 묻는다.
  void refresh() {
    _stale.addAll(_rows.keys);
    _failed.clear();
    _inFlight.clear();
    _queue.clear();
    notifyListeners();
  }

  /// 세션이 바뀌었다. 떠난 요청의 답은 버린다.
  void clear() {
    _rows.clear();
    _failed.clear();
    _stale.clear();
    _inFlight.clear();
    _queue.clear();
    notifyListeners();
  }
}
