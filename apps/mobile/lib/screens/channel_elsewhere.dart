import 'dart:async';

import 'package:flutter/widgets.dart';

import '../api/api_error.dart';
import '../api/models.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';

/// 다른 스레드의 일을 주기마다, 그리고 앱이 앞으로 돌아올 때 바로 읽는다 — 바뀌었다는 신호가 없다.
mixin _ElsewhereRead<T, W extends StatefulWidget> on State<W> {
  late final AppState _app = AppScope.read(context);
  late final AppLifecycleListener _life;
  Timer? _poll;
  int _round = 0;

  /// 꺼져 있거나 이 길이 없는 서버(404) — 다시 묻지 않는다.
  bool _off = false;

  /// 마지막으로 읽은 것. 못 읽었으면 null.
  T? _got;

  Future<T?> _ask();

  @override
  void initState() {
    super.initState();
    _life = AppLifecycleListener(onShow: () {
      if (!_off) _start();
    });
    _start();
  }

  @override
  void dispose() {
    _life.dispose();
    _poll?.cancel();
    super.dispose();
  }

  /// 읽을 곳이 바뀌었다 — 앞의 것을 버리고 처음부터 읽는다.
  void _restart() {
    _off = false;
    _got = null;
    _start();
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
    T? got;
    var missing = false;
    try {
      got = await _ask();
    } on ApiError catch (e) {
      missing = e.status == 404;
    } on Object {
      // 못 읽었다. 낡은 상태를 세워 두지 않고 다음 주기에 다시 읽는다.
    }
    if (!mounted || mine != _round) return;
    if (missing) {
      _off = true;
      _poll?.cancel();
    }
    setState(() => _got = got);
  }
}

/// 채널의 스레드마다, **다른 스레드**에 남은 일의 상태를 아래 줄들에 건넨다(`GET /channels/{channelId}/progress`).
///
/// 데스크톱 `lib/elsewhereStates.ts` 와 같은 자리다. 없으면(꺼진 서버·옛 서버·못 읽음) 줄은 서버가 단 상태를 그대로 그린다.
class ChannelElsewhere extends StatefulWidget {
  const ChannelElsewhere({super.key, required this.channelId, required this.child});

  final String channelId;
  final Widget child;

  /// 바뀌었다는 신호가 없어 이 주기로 다시 읽는다.
  static const poll = Duration(seconds: 30);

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
