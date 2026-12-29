import 'dart:async';

import 'package:flutter/material.dart';

import '../api/api_error.dart';
import '../api/models.dart';
import '../i18n/i18n.dart';
import '../mention/render.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../time.dart';
import '../ui/tokens.dart';
import '../ui/working_chip.dart';
import 'message_link.dart';

/// 작성칸 위의 「다른 스레드에서 하는 일」 — 이 스레드에서 시작해 다른 스레드에서 도는 일과 기다리는 것.
///
/// 도는 턴이 없어도 일이 멈춘 것이 아님을 말한다. 데스크톱 `components/ElsewhereLines.tsx` 와 같은 규칙과 말이다.
/// 상태는 모양과 낱말로 가른다: 움직이는 점(일하는 중) · 모래시계(기다림) · ✕ 와 「막힘」.
class ElsewhereWorkLines extends StatefulWidget {
  const ElsewhereWorkLines({super.key, required this.rootId});

  final String rootId;

  /// 바뀌었다는 신호가 없어 이 주기로 다시 읽는다.
  static const poll = Duration(seconds: 30);

  /// 좁은 화면이라 이만큼만 보이고 나머지는 접는다.
  static const shown = 2;

  @override
  State<ElsewhereWorkLines> createState() => _ElsewhereWorkLinesState();
}

class _ElsewhereWorkLinesState extends State<ElsewhereWorkLines> {
  late final AppState _app = AppScope.read(context);
  Timer? _poll;
  int _round = 0;
  ElsewhereWork? _work;
  bool _all = false;

  @override
  void initState() {
    super.initState();
    _poll = Timer.periodic(ElsewhereWorkLines.poll, (_) {
      if (!_app.isHidden) unawaited(_read());
    });
    unawaited(_read());
  }

  @override
  void dispose() {
    _poll?.cancel();
    super.dispose();
  }

  Future<void> _read() async {
    final mine = ++_round;
    ElsewhereWork? got;
    try {
      got = await _app.threadElsewhere(widget.rootId);
    } on ApiError catch (e) {
      // 꺼져 있거나 이 길이 없는 서버 — 다시 묻지 않는다.
      if (e.status == 404) _poll?.cancel();
    } on Object {
      // 못 읽었다. 낡은 진행을 세워 두지 않고 다음 주기에 다시 읽는다.
    }
    if (mounted && mine == _round) setState(() => _work = got);
  }

  @override
  Widget build(BuildContext context) {
    final work = _work;
    if (work == null || (work.lines.isEmpty && !work.hidden)) return const SizedBox.shrink();
    final t = context.t;
    final k = context.tokens;
    final rows = <Widget>[
      for (final line in work.lines) _Row(line: line),
      if (work.hidden) const _Row(line: null),
    ];
    final shown = _all || rows.length <= ElsewhereWorkLines.shown ? rows : rows.sublist(0, ElsewhereWorkLines.shown);
    return ConstrainedBox(
      // 다 펴도 대화를 밀어내지 않는다 — 넘치면 줄만 이 안에서 굴리고, 접는 단추는 늘 보인다.
      constraints: BoxConstraints(maxHeight: MediaQuery.sizeOf(context).height * 0.3),
      child: Column(
        key: const Key('elsewhere-work'),
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Flexible(
            child: SingleChildScrollView(
              child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: shown),
            ),
          ),
          if (rows.length > ElsewhereWorkLines.shown)
            TextButton(
              key: const Key('elsewhere-more'),
              onPressed: () => setState(() => _all = !_all),
              style: TextButton.styleFrom(minimumSize: const Size.fromHeight(HarkroomSize.row), foregroundColor: k.fgMuted),
              child: Text(_all ? t.elsewhereLess : t.elsewhereMore('${rows.length - shown.length}')),
            ),
        ],
      ),
    );
  }
}

String _said(ElsewhereLine l, Strings t) {
  if (l.kind == 'turn') return t.elsewhereWorking;
  if (l.blocked) {
    return switch (l.reason) {
      'silent' => t.elsewhereBlockSilent,
      'failed' => t.elsewhereBlockFailed,
      'quota' => t.elsewhereBlockQuota,
      'checks' => t.elsewhereBlockChecks,
      'conflict' => t.elsewhereBlockConflict,
      'queue' => t.elsewhereBlockQueue,
      'review' => t.elsewhereBlockReview,
      'merge' => t.elsewhereBlockMerge,
      _ => t.elsewhereBlockUnknown,
    };
  }
  return switch (l.kind) {
    'agent' => t.elsewhereWaitAgent,
    'checks' => l.checksFailed ? t.elsewhereWaitChecksFailed : t.elsewhereWaitChecks,
    'queue' => t.elsewhereWaitQueue,
    'merge' => t.elsewhereWaitMerge,
    'deploy' => l.known ? t.elsewhereWaitDeploy : t.elsewhereWaitDeployUnknown,
    _ => l.known ? t.elsewhereWaitRelease : t.elsewhereWaitReleaseUnknown,
  };
}

/// 하는 일은 진행 글의 첫 줄 원문이다 — 멘션은 이름으로 바꾸고 마크다운과 앱 안 링크를 걷는다. 남는 말이 없으면 null.
/// 데스크톱 `lib/threadTitle.ts` 의 `ruleTitleFromText` 와 같은 규칙이다(밑줄은 이름의 일부라 남긴다).
String? _doing(String raw, AppState app, Strings t) {
  // 서버가 자른 끝에 걸린 토큰 조각은 버린다.
  final named = renderMentions(raw.replaceFirst(RegExp(r'<@[^>\s]*$'), ''), app.accounts, t.mentionUnknown);
  final text = named
      .replaceFirst(RegExp(r'^(?:[>\-*\s]|#+(?=\s))+'), '')
      .replaceAllMapped(RegExp(r'\[([^\[\]\n]*)\]\(harkroom://[^)\s]*\)'), (m) => m.group(1)!)
      .replaceAll(RegExp(r'harkroom://\S+'), ' ')
      .replaceAll(RegExp(r'\*\*|`'), '')
      .replaceFirst(RegExp(r'^(?:\s*@[A-Za-z0-9_-]+[\s,:]*)+'), '')
      .replaceAll(RegExp(r'\s+'), ' ')
      .replaceFirst(RegExp(r'^[\s,:·—-]+'), '')
      .trim();
  return text.isEmpty ? null : text;
}

class _Row extends StatelessWidget {
  const _Row({required this.line});

  /// null 이면 못 보는 채널의 일이다 — 있다는 것만 말하고 누를 수 없다.
  final ElsewhereLine? line;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final l = line;
    final turn = l?.kind == 'turn';
    final blocked = l?.blocked ?? false;
    final name = l == null
        ? null
        : l.agentAccountId != null
            ? AppScope.of(context).accounts[l.agentAccountId]?.handle ?? '?'
            : '${l.repo?.split('/').last ?? 'PR'} #${l.number ?? '?'}';
    final what = turn && l?.what != null ? _doing(l!.what!, AppScope.of(context), t) : l?.what;
    final at = l?.at;
    final passed = at == null ? null : DateTime.now().difference(at);
    final said = l == null
        ? t.elsewhereHidden
        : [_said(l, t), if (passed != null && !passed.isNegative) runningLabel(passed, t)].join(' · ');
    final row = Container(
      constraints: const BoxConstraints(minHeight: HarkroomSize.row),
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 4),
      decoration: BoxDecoration(color: k.surfaceSunken, border: Border(top: BorderSide(color: k.border))),
      child: Row(children: [
        SizedBox(
          width: 18,
          child: Center(
            child: turn
                ? WorkingDots(color: k.stateActive)
                : Icon(blocked ? Icons.close : Icons.hourglass_empty, size: 16, color: blocked ? k.danger : k.fgMuted),
          ),
        ),
        const SizedBox(width: 8),
        Expanded(
          child: Text.rich(
            TextSpan(children: [
              if (name != null) TextSpan(text: '$name ', style: TextStyle(fontWeight: FontWeight.w600, color: k.fg)),
              if (blocked) TextSpan(text: '${t.elsewhereBlocked} ', style: TextStyle(fontWeight: FontWeight.w600, color: k.danger)),
              TextSpan(text: said),
              if (what != null) TextSpan(text: ' — $what'),
            ]),
            maxLines: 2,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(fontSize: 13, color: k.fgMuted),
          ),
        ),
        if (l != null) Icon(Icons.chevron_right, size: 18, color: k.fgSubtle),
      ]),
    );
    if (l == null) return row;
    return Semantics(
      button: true,
      hint: t.elsewhereOpenAria(name!),
      child: InkWell(onTap: () => unawaited(openMessageLink(context, l.threadRootId)), child: row),
    );
  }
}
