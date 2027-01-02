import 'dart:async';
import 'dart:math';

import 'package:flutter/widgets.dart';

import '../api/api_error.dart';
import '../api/models.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';

/// 다른 스레드의 일을 신호가 오면, 주기마다, 그리고 앱이 앞으로 돌아올 때 읽는다.
///
/// 신호(`thread.progress.changed`)가 없는 서버와 신호가 오지 않는 변화(PR·막힘·보고)는 주기가 맞춘다.
/// 잠깐 못 읽으면 앞의 답을 [ChannelElsewhere.hold] 까지 그대로 둔다 — 도는 일을 「끝남」이라 하지 않는다. 그보다 오래면
/// 버린다. 데스크톱 `lib/elsewhereRead.ts` 와 같은 규칙이다.
mixin _ElsewhereRead<T, W extends StatefulWidget> on State<W> {
  late final AppState _app = AppScope.read(context);
  late final AppLifecycleListener _life;
  late final StreamSubscription<Object?> _progress;
  StreamSubscription<Object?>? _turns;
  Timer? _poll;
  Timer? _pending;
  Timer? _expire;
  int _round = 0;

  bool _busy = false;

  /// 읽는 중에 신호가 왔다 — 그 답에 안 담겼을 수 있어 끝난 뒤 한 번 더 읽는다.
  bool _again = false;
  DateTime? _startedAt;
  DateTime? _gotAt;

  /// 꺼져 있거나 이 길이 없는 서버(404) — 다시 묻지 않는다.
  bool _off = false;

  /// 마지막으로 읽은 것. 아직 못 읽었거나 너무 오래됐으면 null.
  T? _got;

  Future<T?> _ask();

  /// 이 신호가 내가 읽는 것의 것인가.
  bool _isMine(({String channelId, String rootId}) changed);

  /// 여기서 턴이 시작하거나 끝나도 다시 읽을 스레드. 목록은 null.
  String? get _ownRoot => null;

  /// 신호가 이어져도 앞 읽기를 시작한 뒤 이만큼은 쉰다.
  Duration get _gap;

  @override
  void initState() {
    super.initState();
    _life = AppLifecycleListener(onShow: () {
      if (_off) return;
      // 뒤에 있는 동안에는 타이머가 멈출 수 있다 — 시각으로 가린다.
      if (_isOld) setState(_drop);
      _start();
    });
    _progress = _app.threadProgressChanged.listen((c) {
      if (_isMine(c)) _signal();
    });
    if (_ownRoot != null) {
      _turns = _app.threadTurnsChanged.listen((root) {
        if (root == _ownRoot) _signal();
      });
    }
    _start();
  }

  @override
  void dispose() {
    _life.dispose();
    _progress.cancel();
    _turns?.cancel();
    _poll?.cancel();
    _pending?.cancel();
    _expire?.cancel();
    super.dispose();
  }

  /// 읽을 곳이 바뀌었다 — 앞의 것을 버리고 처음부터 읽는다.
  void _restart() {
    _off = false;
    _drop();
    _pending?.cancel();
    _busy = false;
    _again = false;
    _start();
  }

  bool get _isOld => _gotAt != null && DateTime.now().difference(_gotAt!) >= ChannelElsewhere.hold;

  void _drop() {
    _expire?.cancel();
    _got = null;
    _gotAt = null;
  }

  void _signal() {
    // 뒤에 있으면 묻지 않는다 — 돌아올 때 읽는다.
    if (_off || _app.isHidden || (_pending?.isActive ?? false)) return;
    if (_busy) {
      _again = true;
      return;
    }
    // 여러 앱이 같은 신호에 한꺼번에 묻지 않게 흩는다.
    final spread = ChannelElsewhere.signalMin +
        (ChannelElsewhere.signalMax - ChannelElsewhere.signalMin) * Random().nextDouble();
    final rest = _startedAt == null ? Duration.zero : _gap - DateTime.now().difference(_startedAt!);
    _pending = Timer(rest > spread ? rest : spread, () {
      if (!_app.isHidden) unawaited(_read());
    });
  }

  void _start() {
    _poll?.cancel();
    _poll = Timer.periodic(ChannelElsewhere.poll, (_) {
      if (!_app.isHidden) unawaited(_read());
    });
    unawaited(_read());
  }

  Future<void> _read() async {
    final mine = ++_round;
    _busy = true;
    _startedAt = DateTime.now();
    T? got;
    var missing = false;
    var passing = false;
    try {
      got = await _ask();
    } on ApiError catch (e) {
      missing = e.status == 404;
      // 그 밖의 거절(권한이 사라짐·길이 없음)에는 앞의 답을 남기지 않는다.
      passing = e.status >= 500 || e.status == 408 || e.status == 429;
    } on Object {
      passing = true;
    }
    if (!mounted || mine != _round) return;
    _busy = false;
    if (missing) {
      _off = true;
      _poll?.cancel();
    }
    if (got != null) {
      _expire?.cancel();
      _expire = Timer(ChannelElsewhere.hold, () => setState(_drop));
      _gotAt = DateTime.now();
      setState(() => _got = got);
    } else if (!passing || _isOld) {
      setState(_drop);
    }
    if (_again) {
      _again = false;
      _signal();
    }
  }
}

/// 채널의 스레드마다, **다른 스레드**에 남은 일의 상태를 아래 줄들에 건넨다(`GET /channels/{channelId}/progress`).
///
/// 데스크톱 `lib/elsewhereStates.ts` 와 같은 자리다. 없으면(꺼진 서버·옛 서버·못 읽음) 줄은 서버가 단 상태를 그대로 그린다.
class ChannelElsewhere extends StatefulWidget {
  const ChannelElsewhere({super.key, required this.channelId, required this.child});

  final String channelId;
  final Widget child;

  /// 신호를 놓쳤거나 신호가 없는 변화를 맞추는 주기.
  static const poll = Duration(seconds: 30);

  /// 못 읽는 동안 앞의 답을 두는 시간. 마지막으로 읽은 때부터 센다 — 주기 두 번을 놓치는 것까지 견딘다.
  static const hold = Duration(seconds: 90);

  /// 신호를 받고 읽기까지 기다리는 시간의 아래·위.
  static const signalMin = Duration(milliseconds: 300);
  static const signalMax = Duration(milliseconds: 1300);

  /// 신호로 읽는 사이의 최소 간격. 목록은 채널 전체를 세는 무거운 조회라 더 길다.
  static const channelGap = Duration(seconds: 5);
  static const threadGap = Duration(seconds: 2);

  /// 이 스레드에서 시작해 다른 스레드에 남은 일의 상태. 없으면 null. 스레드 화면에서는 [ThreadElsewhere] 가 건넨다.
  static ElsewhereState? of(BuildContext context, String rootId) =>
      context.dependOnInheritedWidgetOfExactType<_States>()?.states[rootId];

  @override
  State<ChannelElsewhere> createState() => _ChannelElsewhereState();
}

class _ChannelElsewhereState extends State<ChannelElsewhere>
    with _ElsewhereRead<Map<String, ElsewhereState>, ChannelElsewhere> {
  @override
  Future<Map<String, ElsewhereState>?> _ask() => _app.channelElsewhere(widget.channelId);

  @override
  bool _isMine(({String channelId, String rootId}) changed) => changed.channelId == widget.channelId;

  @override
  Duration get _gap => ChannelElsewhere.channelGap;

  @override
  void didUpdateWidget(ChannelElsewhere old) {
    super.didUpdateWidget(old);
    if (old.channelId != widget.channelId) _restart();
  }

  @override
  Widget build(BuildContext context) => _States(states: _got ?? const {}, child: widget.child);
}

/// 스레드 하나의, **다른 스레드**에 남은 일을 아래에 건넨다(`GET /threads/{rootId}/progress`).
///
/// 첫 글의 상태 칸과 작성칸 위의 줄이 한 번 읽은 것을 함께 쓴다 — 한 화면에서 서로 다른 말을 하지 않게(데스크톱 `ThreadPanel` 과 같다).
class ThreadElsewhere extends StatefulWidget {
  const ThreadElsewhere({super.key, required this.rootId, required this.child});

  final String rootId;
  final Widget child;

  static ElsewhereWork? of(BuildContext context) => context.dependOnInheritedWidgetOfExactType<_Work>()?.work;

  @override
  State<ThreadElsewhere> createState() => _ThreadElsewhereState();
}

class _ThreadElsewhereState extends State<ThreadElsewhere> with _ElsewhereRead<ElsewhereWork, ThreadElsewhere> {
  @override
  Future<ElsewhereWork?> _ask() => _app.threadElsewhere(widget.rootId);

  @override
  bool _isMine(({String channelId, String rootId}) changed) => changed.rootId == widget.rootId;

  @override
  String? get _ownRoot => widget.rootId;

  @override
  Duration get _gap => ChannelElsewhere.threadGap;

  @override
  void didUpdateWidget(ThreadElsewhere old) {
    super.didUpdateWidget(old);
    if (old.rootId != widget.rootId) _restart();
  }

  @override
  Widget build(BuildContext context) =>
      _Work(work: _got, child: _States(states: {widget.rootId: ?_got?.state}, child: widget.child));
}

class _Work extends InheritedWidget {
  const _Work({required this.work, required super.child});

  final ElsewhereWork? work;

  @override
  bool updateShouldNotify(_Work old) => work != old.work;
}

class _States extends InheritedWidget {
  const _States({required this.states, required super.child});

  final Map<String, ElsewhereState> states;

  @override
  bool updateShouldNotify(_States old) =>
      states.length != old.states.length || states.entries.any((e) => old.states[e.key] != e.value);
}
