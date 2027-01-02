import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../api/api_error.dart';
import '../api/use_grants.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/parts.dart';
import '../ui/states.dart';
import '../ui/tokens.dart';
import 'use_revoke_sheet.dart';

Future<void> openUseGrants(BuildContext context, String agentId) =>
    Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => UseGrantsScreen(agentId: agentId)));

// ── 이름 ──────────────────────────────────────────────────────────────

String accountName(AppState app, String? id, Strings t) {
  final a = app.accounts[id];
  return a == null ? t.useSubjectSomeone : (a.displayName.isNotEmpty ? a.displayName : a.handle);
}

/// 대상의 이름. 계정·그룹을 모르면 id 를 대신 적지 않는다.
String useSubjectName(AppState app, UseGrant g, Strings t) => switch (g.subjectKind) {
      'person' => accountName(app, g.subjectId, t),
      'group' => useGroupName(app, g.subjectId, t),
      'channel_members' => t.useSubjectChannelMembers,
      'anyone' => t.useSubjectAnyone,
      _ => t.useSubjectSomeone,
    };

String useGroupName(AppState app, String? id, Strings t) => app.groups[id] == null ? t.useSubjectSomeGroup : '@${app.groups[id]}';

String usePlaceName(AppState app, UsePlace p, Strings t) {
  if (p.kind == 'all') return t.usePlaceAll;
  for (final c in app.channels) {
    if (c.id == p.channelId) return '#${c.name}';
  }
  return t.usePlaceHidden;
}

String useStageName(int? stage, Strings t) => switch (stage) { 1 => t.useStage1, 2 => t.useStage2, 3 => t.useStage3, _ => t.useNone };

String useDayOf(DateTime at, Strings t) {
  final d = at.toLocal();
  return t.useDay(d.month, d.day);
}

String useUntil(DateTime? at, Strings t) => at == null ? t.useNoExpiry : t.useUntil(useDayOf(at, t));

/// 남은 날. 하루가 안 남아도 1일이다.
String _daysLeft(DateTime at, Strings t) {
  final h = at.difference(DateTime.now()).inMinutes / (24 * 60);
  return t.useDaysLeft('${h.ceil().clamp(1, 99999)}');
}

List<String> useItemLabels(UseItems i, Strings t) => [
      for (final x in i.secrets) t.useItemSecret(x.name),
      for (final x in i.apis) t.useItemApi(x.name),
      if (i.memory) t.useItemMemory,
      for (final x in i.mcp) t.useItemMcp(x),
    ];

// ── 조각 ──────────────────────────────────────────────────────────────

/// 단계는 색만으로 가르지 않는다 — 숫자와 이름이 늘 같이 선다.
class UseStageChip extends StatelessWidget {
  const UseStageChip({super.key, required this.stage});

  final int? stage;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final (line, bg, fg) = switch (stage) {
      2 => (k.stateActive, k.stateActiveSurface, k.fg),
      3 => (k.warningBorder, k.warningSurface, k.warning),
      1 => (k.borderStrong, Colors.transparent, k.fg),
      _ => (k.borderStrong, Colors.transparent, k.fgMuted),
    };
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
      decoration: BoxDecoration(color: bg, border: Border.all(color: line), borderRadius: BorderRadius.circular(HarkroomRadius.sm)),
      child: Text(useStageName(stage, context.t), style: TextStyle(fontSize: HarkroomType.meta, fontWeight: FontWeight.w600, color: fg)),
    );
  }
}

enum UseTone { info, warn, done, unsure, wait }

/// 기호 + 글. 색만으로 뜻을 가르지 않는다.
class UseNote extends StatelessWidget {
  const UseNote({super.key, this.tone = UseTone.info, required this.text, this.detail});

  final UseTone tone;
  final String text;
  final String? detail;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final (sign, bg, line) = switch (tone) {
      UseTone.info => ('i', k.surfaceSunken, k.border),
      UseTone.warn => ('!', k.warningSurface, k.warningBorder),
      UseTone.done => ('✓', k.stateActiveSurface, k.stateActive),
      UseTone.unsure => ('?', k.surfaceSunken, k.borderStrong),
      UseTone.wait => ('…', k.surfaceSunken, k.border),
    };
    final strong = tone != UseTone.info;
    return Semantics(
      liveRegion: strong,
      child: Container(
        width: double.infinity,
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
        decoration: BoxDecoration(color: bg, border: Border.all(color: line), borderRadius: BorderRadius.circular(HarkroomRadius.row)),
        child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
          ExcludeSemantics(child: Text(sign, style: TextStyle(fontSize: 14, height: 1.4, fontWeight: FontWeight.w700, color: k.fg))),
          const SizedBox(width: 8),
          Expanded(
            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              Text(text, style: TextStyle(fontSize: 14, height: 1.4, fontWeight: strong ? FontWeight.w600 : FontWeight.w400, color: k.fg)),
              if (detail != null) Text(detail!, style: TextStyle(fontSize: 13, height: 1.4, color: k.fgMuted)),
            ]),
          ),
        ]),
      ),
    );
  }
}

String useFailureText(UseFailure f, String who, Strings t) => switch (f) {
      UseFailure.busy => t.useRevokeBusy(who),
      UseFailure.off => t.useFailOff,
      UseFailure.unsure => t.useRevokeUnsure,
      UseFailure.failed => t.useRevokeFailed(who),
    };

LoadFailure _causeOf(Object e) => e is FormatException ? LoadFailure.server : LoadFailure.of(e);

// ── 목록 ──────────────────────────────────────────────────────────────

/// 에이전트 하나의 「사용 허용」 — 보기와 거두기. 주기와 고치기는 데스크톱에서만 한다.
///
/// 무엇이 보이고 무엇을 누를 수 있는지는 서버가 준 값으로만 정한다. 목록을 못 읽은 것을 「나만」으로 그리지 않는다.
class UseGrantsScreen extends StatefulWidget {
  const UseGrantsScreen({super.key, required this.agentId});

  final String agentId;

  @override
  State<UseGrantsScreen> createState() => _UseGrantsScreenState();
}

class _UseGrantsScreenState extends State<UseGrantsScreen> {
  late final AppState _app = AppScope.read(context);
  late final int _generation = _app.sessionGeneration;
  final _list = ValueNotifier<UseGrantList?>(null);
  int _round = 0;
  Object? _error;
  List<ToolAllow> _tools = const [];
  UseRevoked? _done;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    _round++;
    _list.dispose();
    super.dispose();
  }

  /// 읽었으면 참. 커뮤니티가 바뀐 뒤에는 읽지 않는다 — 옛 id 를 새 서버로 보내지 않는다.
  Future<bool> _load() async {
    if (_app.sessionGeneration != _generation) return false;
    final mine = ++_round;
    try {
      final got = await _app.useGrants(widget.agentId);
      if (!mounted || mine != _round) return false;
      setState(() {
        _error = null;
        _list.value = got;
      });
    } on Object catch (e) {
      if (mounted && mine == _round) setState(() => _error = e);
      return false;
    }
    // 덤으로 보이는 줄이다 — 못 읽으면 들어가는 줄만 없다.
    try {
      final tools = await _app.toolAllows(widget.agentId);
      if (mounted && mine == _round) setState(() => _tools = tools);
    } on Object {
      // 위 주석.
    }
    return true;
  }

  Future<void> _open(UseGrant g) async {
    setState(() => _done = null);
    final done = await Navigator.of(context).push(MaterialPageRoute<UseRevoked>(
      builder: (_) => UseGrantScreen(agentId: widget.agentId, grantId: g.id, list: _list, generation: _generation, reload: _load),
    ));
    if (!mounted) return;
    if (done != null) setState(() => _done = done);
    await _load();
  }

  Future<void> _openTools() async {
    await Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => ToolAllowsScreen(agentId: widget.agentId)));
    if (mounted) await _load();
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final app = context.app;
    final agent = app.accounts[widget.agentId];
    final owner = app.accounts[agent?.ownerAccountId]?.handle ?? '?';
    final list = _list.value;

    Widget body;
    if (list == null && _error != null) {
      final off = _error is ApiError && (_error! as ApiError).status == 404;
      body = off
          ? EmptyState(title: t.useFailOff)
          : FailedState(title: t.useListFailed, detail: t.useListFailedHint, cause: _causeOf(_error!), onRetry: _load);
    } else if (list == null) {
      body = const LoadingSkeleton(rows: 4);
    } else {
      final done = _done;
      const gap = SizedBox(height: 10);
      Widget pad(Widget w) => Padding(padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter), child: w);
      body = RefreshIndicator(
        onRefresh: _load,
        child: ListView(
          key: const Key('use-list'),
          physics: const AlwaysScrollableScrollPhysics(),
          padding: const EdgeInsets.only(top: 12, bottom: 96),
          children: [
            pad(Text(list.owner ? t.useNoteMine : t.useNoteOwner(owner), style: TextStyle(fontSize: 13, height: 1.4, color: k.fgMuted))),
            gap,
            // 다시 읽기가 실패하면 옛 목록 위에 그렇다고 적는다.
            if (_error != null) ...[pad(UseNote(key: const Key('use-stale'), tone: UseTone.warn, text: t.useListFailed)), gap],
            if (done != null) ...[pad(UseNote(key: const Key('use-done'), tone: done.unreachable.isEmpty ? UseTone.done : UseTone.warn, text: done.text(t))), gap],
            if (list.grants.isEmpty)
              pad(Column(key: const Key('use-only-owner'), crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text(list.owner ? t.useOnlyMe : t.useOnlyOwner(owner), style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600, color: k.fg)),
                const SizedBox(height: 4),
                Text(t.useOnlyMeHint, style: TextStyle(fontSize: 13, height: 1.4, color: k.fgMuted)),
              ])),
            for (final g in list.grants) _UseRow(grant: g, onTap: () => _open(g)),
            gap,
            pad(UseNote(text: t.useDesktopOnly)),
            if (_tools.isNotEmpty)
              ListTile(
                key: const Key('use-tools'),
                title: Text(t.toolAllowHeading),
                trailing: Row(mainAxisSize: MainAxisSize.min, children: [
                  Text('${_tools.length}', style: TextStyle(fontSize: 13, color: k.fgMuted)),
                  Icon(Icons.chevron_right, color: k.fgSubtle),
                ]),
                onTap: _openTools,
              ),
          ],
        ),
      );
    }
    return Scaffold(
      appBar: AppBar(title: ScreenTitle(title: t.useTitle(accountName(app, widget.agentId, t)))),
      body: SafeArea(child: Column(children: [const ConnectionBand(), Expanded(child: body)])),
    );
  }
}

class _UseRow extends StatelessWidget {
  const _UseRow({required this.grant, required this.onTap});

  final UseGrant grant;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final app = context.app;
    final g = grant;
    final name = useSubjectName(app, g, t);
    final place = usePlaceName(app, g.place, t);
    final where = g.place.kind == 'all' ? place : t.usePlaceOnlyIn(place);
    final n = g.level.items.count;
    final growth = growthOf(g.after);
    final fromGroup = g.after.rows?.any((r) => r.after?.stage == growth.top && r.whyKind == 'group') ?? false;
    final back = growth.revives;
    final summary = !g.canRevoke
        ? '🔒 ${t.useOwnerOnlyHead}'
        : g.expired
            ? [t.useEnded, if (back != null) (fromGroup ? t.useEndedThenGroup : t.useEndedThen)(t.useStageShort('$back'))].join(' · ')
            : [
                // 넓은 대상은 항목을 켤 수 없다 — 「없음」을 적지 않는다. 자리가 좁은 줄은 남은 날이 먼저다.
                if (!g.isWide && g.level.expiresAt == null) n == 0 ? t.useItemCountNone : t.useItemCount('$n'),
                where,
                if (g.level.expiresAt case final at?) _daysLeft(at, t),
              ].join(' · ');
    final sign = switch (g.subjectKind) { 'group' => '#', 'person' => null, _ => '＊' };
    return ListTile(
      key: Key('use-row-${g.id}'),
      leading: sign == null
          ? HarkroomAvatar(id: g.subjectId ?? '', name: name, size: 28)
          : SizedBox(width: 28, child: Center(child: ExcludeSemantics(child: Text(sign, style: TextStyle(fontSize: 18, color: k.fgMuted))))),
      title: Text.rich(TextSpan(children: [
        TextSpan(text: name, style: const TextStyle(fontWeight: FontWeight.w600)),
        if (!g.isWide) TextSpan(text: '  ${g.isGroup ? t.useKindGroup : t.useKindPerson}', style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted)),
      ])),
      subtitle: Padding(
        padding: const EdgeInsets.only(top: 3),
        child: Wrap(spacing: 8, runSpacing: 3, crossAxisAlignment: WrapCrossAlignment.center, children: [
          UseStageChip(stage: g.expired ? null : g.level.stage),
          Text(summary, style: TextStyle(fontSize: 13, color: k.fgMuted)),
        ]),
      ),
      trailing: Icon(Icons.chevron_right, color: k.fgSubtle),
      onTap: onTap,
    );
  }
}

// ── 한 줄 자세히 ───────────────────────────────────────────────────────

class UseGrantScreen extends StatefulWidget {
  const UseGrantScreen({super.key, required this.agentId, required this.grantId, required this.list, required this.generation, required this.reload});

  final String agentId;
  final String grantId;
  final ValueNotifier<UseGrantList?> list;
  final int generation;
  final Future<bool> Function() reload;

  @override
  State<UseGrantScreen> createState() => _UseGrantScreenState();
}

class _UseGrantScreenState extends State<UseGrantScreen> {
  UseFailure? _failure;
  bool _busy = false;

  /// 목록에서 사라진 뒤에도 화면이 비지 않게 마지막 값을 든다.
  UseGrant? _last;

  UseGrant? get _grant {
    for (final g in widget.list.value?.grants ?? const <UseGrant>[]) {
      if (g.id == widget.grantId) return g;
    }
    return null;
  }

  void _gone(String who) => Navigator.of(context).pop(UseRevoked(who, gone: true));

  Future<void> _revoke(UseGrant g, String who) async {
    setState(() => _failure = null);
    final got = await showUseRevokeSheet(
      context,
      agentId: widget.agentId,
      grant: g,
      owner: widget.list.value?.owner ?? false,
      generation: widget.generation,
      recheck: () async => await widget.reload() ? (grant: _grant, read: true) : (grant: null, read: false),
    );
    if (!mounted) return;
    switch (got) {
      case UseRevoked():
        Navigator.of(context).pop(got);
      case UseRevokeFailed(:final failure):
        setState(() => _failure = failure);
      case null:
        // 창에서 새 앞날을 받았을 수 있다.
        await _reload(who);
    }
  }

  Future<void> _reload(String who) async {
    setState(() => _busy = true);
    final ok = await widget.reload();
    if (!mounted) return;
    setState(() {
      _busy = false;
      if (ok) _failure = null;
    });
    if (ok && _grant == null) _gone(who);
  }

  @override
  Widget build(BuildContext context) => ValueListenableBuilder(valueListenable: widget.list, builder: (context, list, _) => _body(context, list));

  Widget _body(BuildContext context, UseGrantList? list) {
    final t = context.t;
    final k = context.tokens;
    final app = context.app;
    final g = _last = _grant ?? _last;
    if (g == null || list == null) return const Scaffold(body: SizedBox.shrink());
    final who = useSubjectName(app, g, t);
    final place = usePlaceName(app, g.place, t);
    final agent = accountName(app, widget.agentId, t);
    final owner = app.accounts[app.accounts[widget.agentId]?.ownerAccountId]?.handle ?? '?';
    final items = g.level.items;
    final muted = TextStyle(fontSize: 13, height: 1.4, color: k.fgMuted);
    final failure = _failure;

    Widget line(String label, List<String> values) => Padding(
          padding: const EdgeInsets.symmetric(vertical: 6),
          child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
            SizedBox(width: math.max(84, MediaQuery.textScalerOf(context).scale(68)), child: Text(label, style: muted)),
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                for (final v in values) Text(v, style: TextStyle(fontSize: 14, height: 1.4, color: k.fg)),
              ]),
            ),
          ]),
        );
    return Scaffold(
      appBar: AppBar(title: ScreenTitle(title: who)),
      body: SafeArea(
        child: Column(children: [
          const ConnectionBand(),
          Expanded(
            child: ListView(
              key: const Key('use-detail'),
              padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 12, HarkroomSize.gutter, 96),
              children: [
                Align(alignment: Alignment.centerLeft, child: UseStageChip(stage: g.expired ? null : g.level.stage)),
                const SizedBox(height: 8),
                if (failure != null) ...[
                  UseNote(
                    key: const Key('use-failed'),
                    tone: switch (failure) { UseFailure.busy => UseTone.wait, UseFailure.unsure => UseTone.unsure, _ => UseTone.warn },
                    text: useFailureText(failure, who, t),
                  ),
                  const SizedBox(height: 8),
                  // 거뒀는지 모르면 다시 거두기 전에 먼저 확인한다.
                  if (failure == UseFailure.unsure)
                    OutlinedButton(key: const Key('use-check'), onPressed: _busy ? null : () => _reload(who), child: Text(t.useRevokeRecheck))
                  else if (failure != UseFailure.off)
                    OutlinedButton(
                      key: const Key('use-again'),
                      style: OutlinedButton.styleFrom(foregroundColor: k.danger),
                      onPressed: _busy ? null : () => _revoke(g, who),
                      child: Text(t.useRevokeAgain),
                    ),
                  const SizedBox(height: 8),
                ],
                line(t.useLabelItems, g.isWide ? [t.useItemWideNone] : items.isEmpty ? [t.useItemNone] : [
                  for (final x in items.secrets) x.paused ? t.useChangePaused(t.useItemSecret(x.name)) : t.useItemSecret(x.name),
                  ...useItemLabels(UseItems(apis: items.apis, memory: items.memory, mcp: items.mcp), t),
                ]),
                line(t.useLabelWhere, [g.place.kind == 'all' ? place : t.usePlaceOnlyIn(place)]),
                line(t.useLabelUntil, [
                  if (g.expired && g.level.expiresAt != null) t.useEndedOn(useDayOf(g.level.expiresAt!, t)) else useUntil(g.level.expiresAt, t),
                ]),
                line(t.useLabelBy, [
                  [g.grantedBy == null ? '—' : accountName(app, g.grantedBy, t), if (g.grantedAt != null) useDayOf(g.grantedAt!, t)].join(' · '),
                ]),
                if (g.belowGroupId != null) Text(t.useBelowGroup(useGroupName(app, g.belowGroupId, t)), style: muted),
                const SizedBox(height: 16),
                if (g.canRevoke) ...[
                  if (failure == null)
                    OutlinedButton(
                      key: const Key('use-revoke'),
                      style: OutlinedButton.styleFrom(foregroundColor: k.danger, minimumSize: const Size.fromHeight(HarkroomSize.row)),
                      onPressed: _busy ? null : () => _revoke(g, who),
                      child: Text(t.useRevokeThis),
                    ),
                  const SizedBox(height: 8),
                  Text(t.useEditDesktop, style: muted),
                ] else ...[
                  UseNote(
                    key: const Key('use-locked'),
                    text: '🔒 ${t.useOwnerOnlyHead}',
                    detail: g.after.unknown ? t.useRevokeUnknownHead : t.useLockedGrows,
                  ),
                  const SizedBox(height: 10),
                  UseAfterCards(grant: g, after: g.after),
                  Text(t.useOwnerOnlyHow(owner, who, agent), style: muted),
                ],
              ],
            ),
          ),
        ]),
      ),
    );
  }
}

// ── 미리 허락한 명령 ────────────────────────────────────────────────────

/// 7일 허가 목록 — 보기와 거두기. 못 보는 채널의 줄은 기한과 거두기뿐이다(서버가 그것만 싣는다).
class ToolAllowsScreen extends StatefulWidget {
  const ToolAllowsScreen({super.key, required this.agentId});

  final String agentId;

  @override
  State<ToolAllowsScreen> createState() => _ToolAllowsScreenState();
}

class _ToolAllowsScreenState extends State<ToolAllowsScreen> {
  late final AppState _app = AppScope.read(context);
  late final int _generation = _app.sessionGeneration;
  List<ToolAllow>? _rows;
  Object? _error;
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    if (_app.sessionGeneration != _generation) return;
    try {
      final got = await _app.toolAllows(widget.agentId);
      if (!mounted) return;
      setState(() {
        _error = null;
        _rows = got;
      });
    } on Object catch (e) {
      if (mounted) setState(() => _error = e);
    }
  }

  Future<void> _revoke(ToolAllow g) async {
    final t = context.t;
    final k = context.tokens;
    final ok = await showDialog<bool>(
      context: context,
      builder: (d) => AlertDialog(
        title: Text(g.hidden ? t.toolAllowRevokeHiddenTitle : t.toolAllowRevokeTitle(g.rule)),
        content: Text(t.toolAllowRevokeDetail(_app.accounts[widget.agentId]?.handle ?? '?')),
        actions: [
          TextButton(onPressed: () => Navigator.of(d).pop(false), child: Text(t.useKeep)),
          TextButton(
            key: const Key('tool-allow-revoke-ok'),
            style: TextButton.styleFrom(foregroundColor: k.danger),
            onPressed: () => Navigator.of(d).pop(true),
            child: Text(t.useRevokeDo),
          ),
        ],
      ),
    );
    if (ok != true || !mounted || _app.sessionGeneration != _generation) return;
    final messenger = ScaffoldMessenger.of(context);
    setState(() => _busy = true);
    String say;
    try {
      await _app.revokeToolAllow(widget.agentId, g);
      say = t.toolAllowRevoked;
    } on Object catch (e) {
      say = UseFailure.of(e) == UseFailure.unsure ? t.toolAllowRevokeUnsure : t.toolAllowRevokeFailed;
    }
    await _load();
    if (!mounted) return;
    setState(() => _busy = false);
    messenger.showSnackBar(SnackBar(content: Text(say), behavior: SnackBarBehavior.floating));
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final app = context.app;
    final rows = _rows;
    final now = DateTime.now();
    // 가려진 줄은 묶지 않고 맨 아래에 한 줄씩, 기한이 가까운 것부터.
    int byUntil(ToolAllow a, ToolAllow b) {
      final (x, y) = (a.expiresAt, b.expiresAt);
      return x == null ? (y == null ? 0 : 1) : (y == null ? -1 : x.compareTo(y));
    }

    final listed = rows == null ? const <ToolAllow>[] : [...rows.where((g) => !g.hidden), ...rows.where((g) => g.hidden).toList()..sort(byUntil)];
    final muted = TextStyle(fontSize: 13, height: 1.4, color: k.fgMuted);

    Widget card(int i, ToolAllow g) {
      final at = g.expiresAt;
      final ended = at != null && !at.isAfter(now);
      String channel() {
        for (final c in app.channels) {
          if (c.id == g.channelId) return '#${c.name}';
        }
        return t.toolAllowUnknownChannel;
      }

      return Container(
        key: Key('tool-allow-${g.id ?? i}'),
        margin: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 0, HarkroomSize.gutter, 10),
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(border: Border.all(color: k.border), borderRadius: BorderRadius.circular(HarkroomRadius.row)),
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          if (g.hidden)
            Text(t.toolAllowForHidden, style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600, color: k.fg))
          else ...[
            Text(g.rule, style: TextStyle(fontSize: 13, height: 1.4, fontFamily: 'monospace', color: k.fg)),
            if (g.hasPrincipal)
              Text(
                g.principalId == null ? t.toolAllowForUnknown : g.principalId == app.me?.id ? t.toolAllowForMine : t.toolAllowForOther(accountName(app, g.principalId, t)),
                style: TextStyle(fontSize: 13, height: 1.5, color: k.fg),
              ),
            Text(channel(), style: muted),
            if (g.grantedBy != null && g.grantedAt != null) Text(t.toolAllowPhoneBy(accountName(app, g.grantedBy, t), useDayOf(g.grantedAt!, t)), style: muted),
          ],
          Text(ended ? t.useEndedOn(useDayOf(at, t)) : [useUntil(at, t), if (at != null) _daysLeft(at, t)].join(' · '), style: muted),
          const SizedBox(height: 8),
          // 사람마다 줄이 따로인데 id 가 없으면 이 줄만 거둘 길이 없다.
          if (g.id != null || !(g.hidden || g.hasPrincipal))
            OutlinedButton(
              key: Key('tool-allow-revoke-${g.id ?? i}'),
              style: OutlinedButton.styleFrom(foregroundColor: k.danger, minimumSize: const Size(0, HarkroomSize.row)),
              onPressed: _busy ? null : () => _revoke(g),
              child: Text(t.useRevokeDo),
            ),
        ]),
      );
    }

    return Scaffold(
      appBar: AppBar(title: ScreenTitle(title: t.toolAllowPhoneTitle(accountName(app, widget.agentId, t)))),
      body: SafeArea(
        child: Column(children: [
          const ConnectionBand(),
          Expanded(
            child: rows == null
                ? (_error == null ? const LoadingSkeleton(rows: 3) : FailedState(title: t.toolAllowLoadFailed, cause: _causeOf(_error!), onRetry: _load))
                : RefreshIndicator(
                    onRefresh: _load,
                    child: ListView(
                      key: const Key('tool-allows'),
                      physics: const AlwaysScrollableScrollPhysics(),
                      padding: const EdgeInsets.only(top: 12, bottom: 96),
                      children: [
                        if (_error != null) Padding(padding: const EdgeInsets.fromLTRB(16, 0, 16, 10), child: UseNote(tone: UseTone.warn, text: t.toolAllowLoadFailed)),
                        if (listed.isEmpty) EmptyState(title: t.toolAllowEmpty),
                        for (final (i, g) in listed.indexed) card(i, g),
                      ],
                    ),
                  ),
          ),
        ]),
      ),
    );
  }
}
