import 'dart:async';

import 'package:flutter/widgets.dart';

import '../api/api_error.dart';
import '../api/models.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';

/// 채널의 스레드마다, **다른 스레드**에 남은 일의 상태를 아래 줄들에 건넨다(`GET /channels/{channelId}/progress`).
///
/// 데스크톱 `lib/elsewhereStates.ts` 와 같은 자리다. 없으면(꺼진 서버·옛 서버·못 읽음) 줄은 서버가 단 상태를 그대로 그린다.
class ChannelElsewhere extends StatefulWidget {
  const ChannelElsewhere({super.key, required this.channelId, required this.child});

  final String channelId;
  final Widget child;

  /// 바뀌었다는 신호가 없어 이 주기로 다시 읽는다.
  static const poll = Duration(seconds: 30);

  /// 이 스레드에서 시작해 다른 스레드에 남은 일의 상태. 없으면 null.
  static ElsewhereState? of(BuildContext context, String rootId) =>
      context.dependOnInheritedWidgetOfExactType<_States>()?.states[rootId];

  @override
  State<ChannelElsewhere> createState() => _ChannelElsewhereState();
}

class _ChannelElsewhereState extends State<ChannelElsewhere> {
  late final AppState _app = AppScope.read(context);
  Timer? _poll;
  int _round = 0;
  Map<String, ElsewhereState> _states = const {};

  @override
  void initState() {
    super.initState();
    _start();
  }

  @override
  void didUpdateWidget(ChannelElsewhere old) {
    super.didUpdateWidget(old);
    if (old.channelId == widget.channelId) return;
    _states = const {};
    _start();
  }

  @override
  void dispose() {
    _poll?.cancel();
    super.dispose();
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
    Map<String, ElsewhereState>? got;
    var missing = false;
    try {
      got = await _app.channelElsewhere(widget.channelId);
    } on ApiError catch (e) {
      missing = e.status == 404;
    } on Object {
      // 못 읽었다. 낡은 상태를 세워 두지 않고 다음 주기에 다시 읽는다.
    }
    if (!mounted || mine != _round) return;
    // 꺼져 있거나 이 길이 없는 서버 — 다시 묻지 않는다.
    if (missing) _poll?.cancel();
    setState(() => _states = got ?? const {});
  }

  @override
  Widget build(BuildContext context) => _States(states: _states, child: widget.child);
}

class _States extends InheritedWidget {
  const _States({required this.states, required super.child});

  final Map<String, ElsewhereState> states;

  @override
  bool updateShouldNotify(_States old) =>
      states.length != old.states.length || states.entries.any((e) => old.states[e.key] != e.value);
}
