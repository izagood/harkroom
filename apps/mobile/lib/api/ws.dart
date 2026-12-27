/// 워크스페이스 이벤트 소켓.
///
/// 데스크탑 `packages/desktop/src/lib/ws.ts` 의 **상태 기계를 그대로 옮긴 것**이다.
/// 옮긴 것이 모양이 아니라 **판단**이라는 점이 중요하다:
///
/// ## 끊긴 **이유**를 가른다 — 기다리면 낫는 것과 그렇지 않은 것
///
/// 네트워크는 돌아오지만 **폐기된 세션은 돌아오지 않는다.** 구분하지 않으면 사람은 빨간
/// 점과 영원한 재연결만 보고 왜 안 되는지 알 방법이 없다(= 조용한 실패). 폰에서는 이것이
/// 데스크탑보다 더 아프다 — 지하철에서 끊기는 일이 기본값이라, 진짜 로그아웃이 그 소음에
/// 묻힌다.
///
/// ## 티켓은 **연결마다 새로** 받는다
///
/// `POST /ws-ticket` 이 주는 것은 단기 1회용이다. 재사용하면 서버가 거절한다. 그래서
/// 재연결은 "소켓을 다시 연다"가 아니라 **"티켓을 다시 받아 소켓을 연다"** 이고, 티켓
/// 발급이 401/403 이면 그것 자체가 자격증명이 죽었다는 신호다.
///
/// 소켓의 4401 은 그 신호가 **아니다.** 서버는 티켓이 낡았거나(30초) 이미 쓰였을 때도 폐기된 세션과 같은 4401 을 보낸다. 폰에서는
/// 티켓을 받은 직후 앱이 멈췄다가 한참 뒤에 이어지는 일이 흔하다. 그래서 4401 이면 새 티켓을 청하고, 그 답으로 가린다.
library;

import 'dart:async';
import 'dart:convert';

/// 왜 끊겼나. [network] 만 재시도로 낫는다.
enum WsDownReason {
  /// 기다리면 낫는다.
  network,

  /// 자격증명이 폐기됐다 — 티켓 발급이 거절됐다.
  credential,

  /// 서버의 허용 origin 목록에 없다(close 4403).
  origin,
}

/// 서버가 핸드셰이크를 거절하거나 소켓을 끊을 때 쓰는 코드. 4403 은 재시도로 안 낫는다. 4401 은 새 티켓으로 다시 확인한다.
const int wsCloseCredential = 4401;
const int wsCloseOrigin = 4403;

/// 연결 시도마다 새로 받아야 하는 티켓을 내놓는다.
typedef TicketProvider = Future<String> Function();

/// 소켓을 실제로 여는 자리. **시험이 여기를 바꿔 끼운다** — 진짜 서버 없이 백오프와
/// 포기 판정을 시험할 수 있어야 하고, 그것이 이 파일에서 가장 틀리기 쉬운 부분이다.
typedef WsConnector = Future<WsConnection> Function(Uri url);

/// 열린 소켓 하나. `web_socket_channel` 을 감싸는 얇은 인터페이스다 —
/// 이 파일이 특정 패키지에 묶이지 않게.
abstract class WsConnection {
  /// 서버가 보낸 텍스트 프레임.
  Stream<String> get messages;

  /// 닫힘 코드. 소켓이 닫힌 뒤에만 의미가 있다.
  int? get closeCode;

  void send(String payload);
  Future<void> close();
}

/// 백오프 한 단계. `ws.ts` 와 같은 값이다 — 1초에서 시작해 두 배씩, 15초에서 멈춘다.
Duration nextBackoff(Duration current) {
  const cap = Duration(seconds: 15);
  final doubled = current * 2;
  return doubled > cap ? cap : doubled;
}

const Duration initialBackoff = Duration(seconds: 1);

/// 앱 수준 hb 프레임의 `type`. 서버(`appHeartbeat.ts`)가 주기마다 보낸다.
const String wsHeartbeatType = 'hb';

/// 마지막 프레임 뒤 hb 주기의 이만큼 아무것도 못 받으면 좀비 연결로 본다(2주기 + 반 주기). `ws.ts` 와 같은 값.
const double wsHeartbeatStaleFactor = 2.5;

/// 프레임이 hb 면 주기를, 아니면 null 을 낸다. 서버가 준 값은 [floor]~5분으로 묶는다.
Duration? heartbeatInterval(Map<Object?, Object?> frame, {Duration floor = const Duration(seconds: 1)}) {
  if (frame['type'] != wsHeartbeatType) return null;
  final raw = frame['intervalMs'];
  final ms = raw is num && raw.isFinite ? raw.toInt() : 20000;
  final clamped = ms.clamp(floor.inMilliseconds, 5 * 60 * 1000);
  return Duration(milliseconds: clamped);
}

/// 이벤트 소켓을 열고 **살아 있게 유지한다.**
class WsClient {
  WsClient({
    required String baseUrl,
    required TicketProvider getTicket,
    required WsConnector connect,
    this.onEvent,
    this.onOpen,
    this.onDown,
    Future<void> Function(Duration)? sleep,
    Duration heartbeatFloor = const Duration(seconds: 1),
  })  : _wsBase = _toWsBase(baseUrl),
        _heartbeatFloor = heartbeatFloor,
        _getTicket = getTicket,
        _connect = connect,
        // 시험이 시간을 건너뛴다. 진짜 지연을 기다리면 백오프 시험 하나가 30초를 쓴다.
        _sleep = sleep ?? Future<void>.delayed;

  final String _wsBase;
  final TicketProvider _getTicket;
  final WsConnector _connect;
  final Future<void> Function(Duration) _sleep;

  /// 서버가 준 hb 주기의 하한. 시험만 낮춘다 — 진짜 주기(20초)를 기다리면 시험 하나가 1분을 쓴다.
  final Duration _heartbeatFloor;

  final void Function(Map<String, Object?> event)? onEvent;
  final void Function()? onOpen;
  final void Function(WsDownReason reason)? onDown;

  bool _closed = false;
  Duration _backoff = initialBackoff;
  WsConnection? _conn;
  bool _hop = false;

  /// 프레임 하나 받지 못하고 이어서 4401 로 닫힌 수. 첫 번은 바로 다시 붙고, 되풀이되면 백오프를 따른다.
  int _refused = 0;

  /// 소켓이 서 있나. 티켓을 받거나 붙거나 기다리는 중이면 거짓이다.
  bool get isOpen => _socketClosed?.isCompleted == false;
  StreamSubscription<String>? _sub;

  /// 지금 열린 소켓이 닫히기를 기다리는 자리.
  ///
  /// **[close] 가 이것을 완료시켜야 한다.** 구독을 취소하면 `onDone` 이 영영 안 오므로,
  /// 이걸 안 깨우면 `close()` 를 부른 쪽의 `start()` 퓨처가 **영원히 매달린다** —
  /// 화면을 떠났는데 소켓 루프가 살아 있는 상태다. 시험이 이걸 잡았다.
  Completer<void>? _socketClosed;

  /// `https://h` → `wss://h/ws`. 끝 슬래시는 떼고, 스킴은 그대로 뒤집는다
  /// (`https`→`wss`, `http`→`ws`).
  static String _toWsBase(String baseUrl) {
    final trimmed = baseUrl.replaceAll(RegExp(r'/+$'), '');
    return '${trimmed.replaceFirst(RegExp(r'^http'), 'ws')}/ws';
  }

  /// 재시도로 낫지 않는 사유. **더 시도하지 않고** 호출부에 넘긴다.
  void _giveUp(WsDownReason reason) {
    _closed = true;
    onDown?.call(reason);
  }

  Future<void> start() async {
    while (!_closed) {
      String ticket;
      try {
        ticket = await _getTicket();
      } on Object catch (err) {
        // 버린 시도의 뒤늦은 실패다. 알리면 새로 붙은 소켓이 끊긴 것처럼 보인다.
        if (_closed) return;
        // 401/403 은 자격증명이 죽었다는 뜻이다 — 백오프를 아무리 해도 살아나지 않는다.
        // `ApiError` 를 import 하지 않고 덕타이핑으로 본다: 이 파일이 HTTP 계층을 알
        // 필요가 없다(`ws.ts` 가 `api.ts` 를 모르는 것과 같은 선).
        final status = _statusOf(err);
        if (status == 401 || status == 403) return _giveUp(WsDownReason.credential);
        onDown?.call(WsDownReason.network);
        await _sleep(_backoff);
        _backoff = nextBackoff(_backoff);
        continue;
      }
      // 발급을 기다리는 사이 명시 종료가 들어왔을 수 있다. 여기서 안 막으면 **닫은 뒤에
      // 소켓이 열린다.**
      if (_closed) return;

      final url = Uri.parse('$_wsBase?ticket=${Uri.encodeQueryComponent(ticket)}');
      try {
        _hop = false;
        final conn = await _connect(url);
        if (_closed || _hop) {
          unawaited(conn.close().catchError((Object _) {}));
          continue;
        }
        _conn = conn;
        if (_refused == 0) _backoff = initialBackoff;
        onOpen?.call();

        final done = Completer<void>();
        _socketClosed = done;
        // 수신 감시(좀비 연결) — `ws.ts` 와 같은 판단이다. 서버가 끊었는데 앞단이 이쪽 다리를 열어 둔 채 두면
        // onDone 이 오지 않아, 이벤트 없이 「붙어 있음」으로 남는다. 받은 프레임의 시각을 재고 hb 주기의
        // 2.5배 동안 아무것도 없으면 이 소켓을 버리고 다시 붙는다. **첫 hb 전에는 켜지 않는다**(옛 서버).
        final rx = Stopwatch()..start();
        Timer? watchdog;
        Duration? watched;
        void watch(Duration interval) {
          if (watchdog != null && watched == interval) return;
          watchdog?.cancel();
          watched = interval;
          final stale = interval * wsHeartbeatStaleFactor;
          var tick = interval ~/ 4;
          if (tick < const Duration(milliseconds: 10)) tick = const Duration(milliseconds: 10);
          watchdog = Timer.periodic(tick, (t) {
            if (rx.elapsed > stale) {
              t.cancel();
              if (!done.isCompleted) done.complete();
              // 죽은 연결이라 닫기가 끝나지 않을 수 있다 — 기다리지 않는다.
              unawaited(conn.close().catchError((Object _) {}));
            }
          });
        }

        _sub = conn.messages.listen(
          (raw) {
            rx.reset();
            if (_refused > 0) {
              _refused = 0;
              _backoff = initialBackoff;
            }
            // 비정형 프레임은 **무시한다.** 하나가 깨졌다고 소켓을 끊으면, 서버가 새
            // 이벤트를 하나 더하는 날 옛 앱이 전부 연결을 잃는다.
            try {
              final decoded = jsonDecode(raw);
              if (decoded is Map) {
                final hb = heartbeatInterval(decoded, floor: _heartbeatFloor);
                if (hb != null) {
                  watch(hb); // hb 는 소켓 층의 신호다 — 상태 층으로 올리지 않는다.
                } else {
                  onEvent?.call(Map<String, Object?>.from(decoded));
                }
              }
            } on FormatException {
              /* 무시 */
            }
          },
          onError: (_) {
            if (!done.isCompleted) done.complete();
          },
          onDone: () {
            if (!done.isCompleted) done.complete();
          },
          cancelOnError: false,
        );
        await done.future;
        watchdog?.cancel();
        _socketClosed = null;
        await _sub?.cancel();
        _sub = null;

        if (_closed) return;
        if (_hop) {
          unawaited(conn.close().catchError((Object _) {}));
          continue;
        }
        final code = conn.closeCode;
        if (code == wsCloseCredential && _refused++ == 0) {
          onDown?.call(WsDownReason.network);
          continue;
        }
        if (code == wsCloseOrigin) return _giveUp(WsDownReason.origin);
      } on Object {
        // 연결 자체가 실패했다. 사유를 알 수 없으면 네트워크로 본다.
      }

      if (_closed) return;
      onDown?.call(WsDownReason.network);
      await _sleep(_backoff);
      _backoff = nextBackoff(_backoff);
    }
  }

  /// 클라이언트 → 서버. 지금 쓰는 것은 '입력 중' 하나다.
  ///
  /// 소켓이 아직 안 열렸으면 **조용히 버린다.** 큐에 쌓아 두면 재연결 뒤에 오래된
  /// '입력 중'이 도착해서 이미 멈춘 사람이 입력 중으로 보인다 — 수명이 몇 초인 신호는
  /// 버리는 것이 맞다.
  void send(Map<String, Object?> payload) {
    final conn = _conn;
    if (conn == null) return;
    conn.send(jsonEncode(payload));
  }

  /// 지금 소켓을 버리고 기다림 없이 새로 연다 — 쓸 길이 바뀌었을 때. 끊김으로 알리지 않는다. 그 사이의 이벤트는 다시 붙은 뒤([onOpen])
  /// 부르는 쪽이 읽는다. 붙는 중이면 그 소켓을 쓰지 않고 다시 연다.
  void hop() {
    _hop = true;
    if (_socketClosed?.isCompleted == false) _socketClosed!.complete();
  }

  Future<void> close() async {
    _closed = true;
    // 매달린 `start()` 를 먼저 깨운다 — 구독을 취소한 뒤에는 `onDone` 이 오지 않는다.
    if (_socketClosed?.isCompleted == false) _socketClosed!.complete();
    _socketClosed = null;
    await _sub?.cancel();
    _sub = null;
    await _conn?.close();
    _conn = null;
  }

  static int? _statusOf(Object err) {
    try {
      final dynamic e = err;
      final Object? s = e.status;
      return s is int ? s : null;
    } on NoSuchMethodError {
      return null;
    }
  }
}
