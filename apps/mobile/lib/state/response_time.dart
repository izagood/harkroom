/// 커뮤니티 상세의 「응답 시간」 — 앱이 지금 쓰는 길로 `/healthz` 를 불러 답이 돌아온 시간을 잰다.
///
/// 규칙은 데스크톱 `packages/desktop/src/lib/responseTime.ts` 와 같다. 어느 길로 이어졌는지는 말하지 않는다.
library;

import 'dart:async';

import '../api/api_error.dart';

/// 처음 잴 때 버리는 한 번 뒤에 모으는 수이자, 중앙값을 내는 최근 값의 수.
const int _samples = 3;

/// 화면이 열려 있는 동안 다시 재는 간격.
const Duration responseTimeEvery = Duration(seconds: 30);

/// 붙어 있는데 재기에 실패했을 때 한 번 더 재기까지 기다리는 시간.
const Duration responseTimeRetry = Duration(seconds: 3);

enum ResponseTimeState {
  measuring,
  measured,

  /// 서버와 이어져 있거나 서버가 실패로 답했는데 재지는 못했다.
  failed,

  /// 이어져 있지 않고 서버가 답하지도 않았다.
  unreachable,
}

class ResponseTime {
  const ResponseTime(this.state, [this.ms = 0]);

  final ResponseTimeState state;

  /// [ResponseTimeState.measured] 일 때만 뜻이 있다.
  final int ms;
}

/// 재기 시작한다. [stop] 할 때까지 돈다.
///
/// 처음에는 네 번 이어서 재고 첫 값을 버린다 — 첫 요청에는 새 연결을 맺는 시간이 섞인다. 그 뒤로는
/// [responseTimeEvery] 마다 한 번 재어 최근 세 값의 중앙값을 낸다. 한 번이라도 실패하면 앞 값을 버리고
/// 처음부터 다시 잰다. [connected] 면 [responseTimeRetry] 뒤에 한 번 더 재고, 그래도 안 될 때만 알린다.
class ResponseTimeWatch {
  ResponseTimeWatch({
    required Future<int> Function() probe,
    required this.connected,
    required void Function(ResponseTime next) onChange,
  })  : _probe = probe,
        _onChange = onChange {
    _onChange(const ResponseTime(ResponseTimeState.measuring));
    unawaited(_measure(const [], retried: false));
  }

  /// 한 번 재어 ms 를 낸다. 답을 못 받으면 던진다 — 서버가 실패로 답한 것은 [ApiError] 다.
  final Future<int> Function() _probe;
  final bool connected;
  final void Function(ResponseTime next) _onChange;
  Timer? _timer;
  bool _stopped = false;

  void stop() {
    _stopped = true;
    _timer?.cancel();
  }

  Future<void> _measure(List<int> before, {required bool retried}) async {
    var got = before;
    var answered = false;
    try {
      if (got.isEmpty) await _probe();
      do {
        if (_stopped) return;
        got = [...got, await _probe()];
        if (got.length > _samples) got = got.sublist(got.length - _samples);
      } while (got.length < _samples);
    } on Object catch (e) {
      answered = e is ApiError;
      got = const [];
    }
    if (_stopped) return;
    if (got.isEmpty && connected && !retried) {
      _timer = Timer(responseTimeRetry, () => unawaited(_measure(const [], retried: true)));
      return;
    }
    if (got.isNotEmpty) {
      _onChange(ResponseTime(ResponseTimeState.measured, _median(got)));
    } else {
      _onChange(ResponseTime(connected || answered ? ResponseTimeState.failed : ResponseTimeState.unreachable));
    }
    _timer = Timer(responseTimeEvery, () => unawaited(_measure(got, retried: false)));
  }

  /// 0ms 는 못 잰 값처럼 읽힌다 — 1ms 로 적는다.
  static int _median(List<int> v) {
    final m = ([...v]..sort())[v.length ~/ 2];
    return m < 1 ? 1 : m;
  }
}
