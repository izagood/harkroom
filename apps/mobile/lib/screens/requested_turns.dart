import 'dart:async';

import 'package:flutter/material.dart';

import '../api/api_error.dart';
import '../api/models.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/tokens.dart';

/// 줄 하나의 상태. 서버의 접수 답은 [stopping] 이고, 턴이 목록에서 사라져야 [stopped] 다.
enum StopPhase { stopping, late, stopped, ended, offline, outdated, denied, unsent }

/// 스레드 작성칸 위의 「내가 시킨 일」 줄 — 남의 에이전트에게 시킨 일을 그 자리에서 멈춘다(계획 s79 시안).
///
/// 누가 시켰는지와 지금 멈출 수 있는지는 서버가 준 칸(`requested`·`canStop`)으로만 안다. 데스크톱
/// `components/RequestedTurns.tsx` 와 같은 규칙이다. 터미널 버튼은 두지 않는다.
class RequestedTurns extends StatefulWidget {
  const RequestedTurns({super.key, required this.rootId});

  final String rootId;

  /// 신호가 빠졌을 때를 메우는 주기.
  static const poll = Duration(seconds: 30);

  /// 신호를 묶는 창.
  static const signal = Duration(seconds: 1);

  /// 접수된 뒤 이만큼 지나도 턴이 남아 있으면 「아직 멈추지 않았다」.
  static const late = Duration(seconds: 30);

  /// 「멈췄다」·「이미 끝났다」가 서 있는 시간.
  static const done = Duration(seconds: 5);

  /// 네 줄부터는 이만큼만 보인다.
  static const shown = 3;

  @override
  State<RequestedTurns> createState() => _RequestedTurnsState();
}

class _Turn {
  _Turn(this.agentId, this.startedAt);
  final String agentId;
  final DateTime? startedAt;
  final List<String> sessionIds = [];
  final List<DateTime?> marks = [];
}

class _RequestedTurnsState extends State<RequestedTurns> {
  late final AppState _app = AppScope.read(context);
  late final StreamSubscription<String> _sub;
  late final Timer _poll;
  Timer? _pending;
  int _round = 0;
  List<AgentActivity> _rows = const [];
  final Map<String, (_Turn, StopPhase)> _actions = {};
  final Map<String, Timer> _timers = {};
  bool _all = false;

  @override
  void initState() {
    super.initState();
    _sub = _app.threadTurnsChanged.listen((root) {
      if (root != widget.rootId || (_pending?.isActive ?? false)) return;
      _pending = Timer(RequestedTurns.signal, _read);
    });
    _poll = Timer.periodic(RequestedTurns.poll, (_) => _read());
    unawaited(_read());
  }

  @override
  void dispose() {
    _sub.cancel();
    _poll.cancel();
    _pending?.cancel();
    for (final t in _timers.values) {
      t.cancel();
    }
    super.dispose();
  }

  /// 못 읽으면 아무 말도 바꾸지 않는다 — 다음 신호·주기에 다시 읽는다.
  Future<void> _read() async {
    final mine = ++_round;
    final got = await _app.visibleTurns();
    if (got == null || !mounted || mine != _round) return;
    setState(() {
      _rows = got.where((r) => r.threadRootId == widget.rootId).toList(growable: false);
      for (final (turn, phase) in _actions.values.toList(growable: false)) {
        final gone = !_rows.any((r) => r.agentAccountId == turn.agentId && turn.marks.contains(r.startedAt));
        if (!gone || phase == StopPhase.stopped || phase == StopPhase.ended) continue;
        if (phase == StopPhase.stopping || phase == StopPhase.late) {
          _settle(turn, StopPhase.stopped);
        } else {
          _actions.remove(turn.agentId);
        }
      }
    });
  }

  /// [setState] 안에서 부른다.
  void _settle(_Turn turn, StopPhase phase) {
    _actions[turn.agentId] = (turn, phase);
    if (phase == StopPhase.stopped || phase == StopPhase.ended) {
      _after(turn.agentId, RequestedTurns.done, () => _actions.remove(turn.agentId));
    }
  }

  void _after(String agentId, Duration d, VoidCallback run) {
    _timers[agentId]?.cancel();
    _timers[agentId] = Timer(d, () {
      if (mounted) setState(run);
    });
  }

  Future<StopPhase> _stopOne(String sessionId) async {
    try {
      await _app.stopRequestedTurn(sessionId);
      return StopPhase.stopping;
    } on ApiError catch (e) {
      return switch ((e.status, e.code)) {
        (404, _) => StopPhase.ended,
        (403, _) => StopPhase.denied,
        (409, 'no_runner') => StopPhase.offline,
        (409, 'runner_outdated') => StopPhase.outdated,
        _ => StopPhase.unsent,
      };
    } on Object {
      return StopPhase.unsent;
    }
  }

  Future<void> _send(_Turn turn) async {
    setState(() => _settle(turn, StopPhase.stopping));
    _after(turn.agentId, RequestedTurns.late, () {
      if (_actions[turn.agentId]?.$2 == StopPhase.stopping) _actions[turn.agentId] = (turn, StopPhase.late);
    });
    final got = await Future.wait(turn.sessionIds.map(_stopOne));
    if (!mounted) return;
    // 실패가 하나라도 있으면 실패를 말하고, 전부 이미 끝났을 때만 「이미 끝났다」다.
    final failed = got.where((p) => p != StopPhase.stopping && p != StopPhase.ended);
    if (failed.isNotEmpty) {
      setState(() => _settle(turn, failed.first));
    } else if (got.every((p) => p == StopPhase.ended)) {
      setState(() => _settle(turn, StopPhase.ended));
    }
  }

  Future<void> _ask(_Turn turn) async {
    final name = _app.accounts[turn.agentId]?.handle ?? '?';
    final ok = await showModalBottomSheet<bool>(
      context: context,
      useRootNavigator: true,
      useSafeArea: true,
      isScrollControlled: true,
      builder: (ctx) => _ConfirmSheet(name: name),
    );
    if (ok == true && mounted) await _send(turn);
  }

  List<_Turn> _live() {
    final by = <String, _Turn>{};
    final mine = _rows.where((r) => r.requested && !r.owned).toList()
      ..sort((a, b) => (a.startedAt ?? DateTime(0)).compareTo(b.startedAt ?? DateTime(0)));
    for (final r in mine) {
      final turn = by.putIfAbsent(r.agentAccountId, () => _Turn(r.agentAccountId, r.startedAt));
      turn.marks.add(r.startedAt);
      final id = r.sessionId;
      if (r.canStop && id != null) turn.sessionIds.add(id);
    }
    return by.values.toList(growable: false);
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final lines = <(_Turn, StopPhase?)>[
      ..._actions.values,
      for (final turn in _live())
        if (!_actions.containsKey(turn.agentId)) (turn, null),
    ]..sort((a, b) => (a.$1.startedAt ?? DateTime(0)).compareTo(b.$1.startedAt ?? DateTime(0)));
    if (lines.isEmpty) return const SizedBox.shrink();
    final shown = _all || lines.length <= RequestedTurns.shown ? lines : lines.sublist(0, RequestedTurns.shown);
    return Column(
      key: const Key('requested-turns'),
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final (turn, phase) in shown)
          _Line(
            key: Key('requested-turn-${turn.agentId}'),
            turn: turn,
            phase: phase,
            name: _app.accounts[turn.agentId]?.handle ?? '?',
            onStop: () => unawaited(_ask(turn)),
            onAgain: () => unawaited(_send(turn)),
          ),
        if (shown.length < lines.length)
          TextButton(
            key: const Key('requested-turns-more'),
            onPressed: () => setState(() => _all = true),
            style: TextButton.styleFrom(minimumSize: const Size.fromHeight(HarkroomSize.row), foregroundColor: k.fgMuted),
            child: Text(t.requestedMore('${lines.length - shown.length}')),
          ),
      ],
    );
  }
}

class _Line extends StatelessWidget {
  const _Line({super.key, required this.turn, required this.phase, required this.name, required this.onStop, required this.onAgain});

  final _Turn turn;
  final StopPhase? phase;
  final String name;
  final VoidCallback onStop;
  final VoidCallback onAgain;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final p = phase;
    final mixed = p == null && turn.sessionIds.isEmpty;
    final bad = switch (p) {
      StopPhase.late || StopPhase.offline || StopPhase.outdated || StopPhase.denied || StopPhase.unsent => true,
      _ => false,
    };
    final minutes = turn.startedAt == null ? 0 : DateTime.now().difference(turn.startedAt!).inMinutes;
    final text = switch (p) {
      null when mixed => '${t.requestedMine} · ${t.requestedMixed}',
      null => [t.requestedMine, t.requestedWorking, if (minutes >= 1) t.requestedMinutes('$minutes')].join(' · '),
      StopPhase.stopping => t.requestedStopping,
      StopPhase.late => t.requestedLate,
      StopPhase.stopped => t.requestedStopped,
      StopPhase.ended => t.requestedEnded,
      StopPhase.offline => t.requestedOffline,
      StopPhase.outdated => t.requestedOutdated,
      StopPhase.denied => t.requestedDenied,
      StopPhase.unsent => t.requestedUnsent,
    };
    final again = switch (p) {
      StopPhase.late => t.requestedStopAgain,
      StopPhase.offline || StopPhase.unsent => t.requestedRetry,
      _ => null,
    };
    ButtonStyle button(Color fg) => OutlinedButton.styleFrom(
          foregroundColor: fg,
          backgroundColor: k.surfaceRaised,
          side: BorderSide(color: fg == k.danger ? k.danger : k.borderStrong),
          minimumSize: const Size(0, HarkroomSize.row),
          padding: const EdgeInsets.symmetric(horizontal: 14),
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(8)),
        );
    return Container(
      constraints: const BoxConstraints(minHeight: 52),
      padding: const EdgeInsets.fromLTRB(14, 4, 8, 4),
      decoration: BoxDecoration(
        color: bad ? k.warningSurface : k.surfaceSunken,
        border: Border(top: BorderSide(color: k.border)),
      ),
      child: Row(children: [
        _Mark(phase: p, mixed: mixed, bad: bad),
        const SizedBox(width: 8),
        Expanded(
          child: Semantics(
            liveRegion: p != null,
            child: Text.rich(
              TextSpan(children: [
                TextSpan(text: '@$name ', style: TextStyle(fontWeight: FontWeight.w600, color: k.fgAgent)),
                TextSpan(text: text, style: TextStyle(color: bad ? k.fg : k.fgMuted)),
              ]),
              style: const TextStyle(fontSize: 13),
            ),
          ),
        ),
        if (p == null && !mixed) ...[
          const SizedBox(width: 8),
          OutlinedButton.icon(
            key: Key('requested-turn-stop-${turn.agentId}'),
            onPressed: onStop,
            style: button(k.danger),
            icon: const Icon(Icons.stop, size: 16),
            label: Text(t.requestedStop),
          ),
        ],
        if (again != null) ...[
          const SizedBox(width: 8),
          OutlinedButton(
            key: Key('requested-turn-again-${turn.agentId}'),
            onPressed: onAgain,
            style: button(p == StopPhase.late ? k.danger : k.fg),
            child: Text(again),
          ),
        ],
      ]),
    );
  }
}

/// 상태마다 모양이 다르다 — 색을 몰라도 가려진다.
class _Mark extends StatelessWidget {
  const _Mark({required this.phase, required this.mixed, required this.bad});

  final StopPhase? phase;
  final bool mixed;
  final bool bad;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    if (!mixed && (phase == null || phase == StopPhase.stopping)) {
      return SizedBox(
        width: 18,
        height: 18,
        child: CircularProgressIndicator(
          strokeWidth: 2,
          color: k.fg,
          backgroundColor: k.borderStrong,
          // 「동작 줄이기」면 돌지 않는다.
          value: MediaQuery.disableAnimationsOf(context) ? 0.25 : null,
        ),
      );
    }
    return Icon(
      bad
          ? Icons.warning_amber
          : phase == StopPhase.stopped
              ? Icons.check_circle_outline
              : phase == StopPhase.ended
                  ? Icons.remove_circle_outline
                  : Icons.info_outline,
      size: 18,
      color: bad ? k.warning : k.fgMuted,
    );
  }
}

class _ConfirmSheet extends StatelessWidget {
  const _ConfirmSheet({required this.name});

  final String name;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final note = TextStyle(fontSize: 15, color: k.fgMuted);
    const tall = Size.fromHeight(48);
    return SingleChildScrollView(
      key: const Key('requested-confirm'),
      padding: const EdgeInsets.fromLTRB(18, 20, 18, 22),
      child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        Text(t.requestedConfirmTitle(name), style: TextStyle(fontSize: 18, fontWeight: FontWeight.w600, color: k.fg)),
        const SizedBox(height: 9),
        Text(t.requestedConfirmMine, style: note),
        const SizedBox(height: 9),
        Text(t.requestedConfirmOthers, style: note),
        const SizedBox(height: 18),
        OutlinedButton.icon(
          key: const Key('requested-confirm-stop'),
          onPressed: () => Navigator.of(context).pop(true),
          style: OutlinedButton.styleFrom(
            minimumSize: tall,
            foregroundColor: k.danger,
            backgroundColor: k.dangerSurface,
            side: BorderSide(color: k.danger),
          ),
          icon: const Icon(Icons.stop, size: 18),
          label: Text(t.requestedStop),
        ),
        const SizedBox(height: 10),
        OutlinedButton(
          key: const Key('requested-confirm-keep'),
          onPressed: () => Navigator.of(context).pop(false),
          style: OutlinedButton.styleFrom(minimumSize: tall, foregroundColor: k.fg, side: BorderSide(color: k.borderStrong)),
          child: Text(t.requestedKeep),
        ),
      ]),
    );
  }
}
