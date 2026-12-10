import 'dart:async';

import 'package:flutter/foundation.dart';

import '../api/api_error.dart';

/// 한 번에 물을 수 있는 id 수(shared `REF_PREVIEW_MAX_IDS`).
const refPreviewMaxIds = 50;

/// 미리보기 한 줄(shared `refPreview.ts` 의 `MessagePreview`·`AttachmentMeta`). `ok` 가 아니면 [fields] 는 비었다.
class RefPreview {
  const RefPreview(this.id, this.state, [this.fields = const {}]);
  final String id;

  /// `ok`·`locked`·`deleted`·`missing`.
  final String state;
  final Map<String, Object?> fields;

  bool get ok => state == 'ok';
  String? str(String k) => fields[k] is String ? fields[k]! as String : null;
  int? integer(String k) => fields[k] is num ? (fields[k]! as num).toInt() : null;

  static RefPreview fromJson(Map<String, Object?> j) {
    final id = j['id'] is String ? j['id']! as String : '';
    final state = j['state'] is String ? j['state']! as String : 'missing';
    return RefPreview(id, state, state == 'ok' ? j : const {});
  }
}

/// 한 종류(글 또는 첨부)의 미리보기 캐시.
///
/// - 같은 틱에 물은 id 는 **한 요청으로** 모은다(50개씩 나눈다). 이미 묻는 중인 id 는 다시 묻지 않는다.
/// - 서버가 이 길을 모르면(404) [unsupported] 가 서고 더는 묻지 않는다 — 앱은 지금처럼 맨 링크를 그린다.
/// - 그 밖의 실패는 그 id 들을 [failed] 로 둔다(칩이 「불러오지 못함」).
/// - [evict] 는 그 id 를 잊는다(고친 글·지운 글 이벤트). [clear] 는 전부 잊는다(로그아웃·서버 전환) — 그 전에
///   떠난 요청의 답은 세대가 바뀌었으므로 버린다.
/// - 답이 [timeout](시안 규칙 8 — 3초) 안에 안 오면 그 id 들도 [failed] 다. 막대가 오래 남지 않게 한다.
///   [retryFailed] 는 실패한 id 를 잊어 다음에 그릴 때 다시 묻게 한다(다시 연결·따라잡기).
class RefPreviewCache extends ChangeNotifier {
  RefPreviewCache(this._fetch, {this.timeout = const Duration(seconds: 3)});

  /// 이만큼 지나도 답이 없으면 실패로 본다.
  final Duration timeout;

  /// id 들을 묻는다. 부르는 쪽(AppState)이 지금 세션의 api 로 묶는다.
  final Future<List<Map<String, Object?>>> Function(List<String> ids) _fetch;

  final _rows = <String, RefPreview>{};
  final _failed = <String>{};
  final _inFlight = <String>{};
  final _queued = <String>{};
  var _scheduled = false;
  var _gen = 0;
  bool _unsupported = false;

  bool get unsupported => _unsupported;
  RefPreview? operator [](String id) => _rows[id];
  bool failed(String id) => _failed.contains(id);

  /// 아직 없으면 묻는다(다음 마이크로태스크에 모아서). 이미 있거나 묻는 중이면 아무것도 안 한다.
  void request(String id) {
    if (_unsupported || _rows.containsKey(id) || _failed.contains(id) || _inFlight.contains(id)) return;
    _queued.add(id);
    if (_scheduled) return;
    _scheduled = true;
    scheduleMicrotask(_flush);
  }

  void _flush() {
    _scheduled = false;
    if (_queued.isEmpty) return;
    final ids = _queued.toList();
    _queued.clear();
    _inFlight.addAll(ids);
    for (var i = 0; i < ids.length; i += refPreviewMaxIds) {
      final end = i + refPreviewMaxIds < ids.length ? i + refPreviewMaxIds : ids.length;
      unawaited(_send(ids.sublist(i, end), _gen));
    }
  }

  Future<void> _send(List<String> ids, int gen) async {
    try {
      final rows = await _fetch(ids).timeout(timeout);
      if (gen != _gen) return;
      final seen = <String>{};
      for (final j in rows) {
        final r = RefPreview.fromJson(j);
        if (!ids.contains(r.id)) continue;
        _rows[r.id] = r;
        seen.add(r.id);
      }
      // 답에 빠진 id 는 없는 것으로 본다.
      for (final id in ids) {
        if (!seen.contains(id)) _rows[id] = RefPreview(id, 'missing');
      }
    } on ApiError catch (e) {
      if (gen != _gen) return;
      if (e.status == 404) {
        _unsupported = true;
      } else {
        _failed.addAll(ids);
      }
    } on Object {
      if (gen != _gen) return;
      _failed.addAll(ids);
    } finally {
      if (gen == _gen) _inFlight.removeAll(ids);
    }
    notifyListeners();
  }

  /// 그 id 를 잊는다 — 다음에 그릴 때 다시 묻는다.
  void evict(String id) {
    final had = (_rows.remove(id) != null) | _failed.remove(id);
    if (had) notifyListeners();
  }

  /// 실패한 id 를 잊는다 — 칩이 다시 그려지면 다시 묻는다(다시 연결·따라잡기 뒤).
  void retryFailed() {
    if (_failed.isEmpty) return;
    _failed.clear();
    notifyListeners();
  }

  /// 전부 잊는다(로그아웃·서버 전환). 새 서버는 이 길을 알 수도 있으니 [unsupported] 도 내린다.
  void clear() {
    _gen++;
    _rows.clear();
    _failed.clear();
    _inFlight.clear();
    _queued.clear();
    _unsupported = false;
    notifyListeners();
  }
}
