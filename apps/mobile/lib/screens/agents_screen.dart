import 'package:flutter/material.dart';

import '../api/models.dart';
import '../api/thread_title.dart';
import '../i18n/i18n.dart';
import '../mention/render.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../time.dart';
import '../ui/parts.dart';
import '../ui/states.dart';
import '../ui/tokens.dart';
import 'channel_list_screen.dart';
import 'message_list_screen.dart';
import 'requester_chips.dart';
import 'tab_nav.dart';
import 'thread_screen.dart';
import 'use_grants_screen.dart';

/// 표시 이름을 비워 둔 에이전트는 핸들로 적는다 — 빈 줄이 서면 누구의 일인지 모른다.
String _nameOf(AppState app, String id) {
  final name = app.displayNameOf(id);
  return name.isNotEmpty ? name : app.accounts[id]?.handle ?? id;
}

/// 한 스레드에서 도는 일들. 데스크톱 `groupTurnsByThread` 와 같은 규칙이다.
class ActivityGroup {
  ActivityGroup(this.channelId, this.threadRootId);

  final String channelId;

  /// 채널 맨 위의 일이면 null — 누르면 채널로 간다.
  final String? threadRootId;
  final List<AgentActivity> turns = [];
}

/// 스레드로 묶는다. 오래된 일이 있는 묶음이 먼저이고, 묶음 안은 시작한 순서다. 시작 시각을 모르는 일은 맨 뒤다.
List<ActivityGroup> groupActivityByThread(Iterable<AgentActivity> turns) {
  final unknown = DateTime.utc(9999);
  DateTime at(AgentActivity x) => x.startedAt ?? unknown;
  final groups = <(String, String?), ActivityGroup>{};
  for (final x in turns.toList()..sort((a, b) => at(a).compareTo(at(b)))) {
    groups.putIfAbsent((x.channelId, x.threadRootId), () => ActivityGroup(x.channelId, x.threadRootId)).turns.add(x);
  }
  return groups.values.toList(growable: false);
}

/// 에이전트 탭 — **읽기 전용**. 지금 도는 일(스레드별) · 스스로 걸어 둔 예약 · 에이전트 전체.
///
/// 보이는 범위는 서버가 정한다: **그 채널을 볼 수 있으면 본다**(`?scope=visible`). 줄을 누르면 그 스레드로 간다.
/// 터미널 붙기·그만두기 버튼은 두지 않는다 — 내가 시킨 일에는 「내가 시킴」만 붙이고, 멈추기는 그 스레드의
/// 작성칸 위(`RequestedTurns`)에 있다.
class AgentsScreen extends StatefulWidget {
  const AgentsScreen({super.key});

  /// 예약은 이만큼만 먼저 보인다.
  static const wakesShown = 5;

  @override
  State<AgentsScreen> createState() => _AgentsScreenState();
}

class _AgentsScreenState extends State<AgentsScreen> {
  bool _allWakes = false;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    return Scaffold(
      // 반투명 머리(④) — 목록이 그 밑으로 흐르고, 끊김 띠만 머리 밑에 고정한다.
      extendBodyBehindAppBar: true,
      appBar: GlassAppBar(bar: AppBar(title: Text(t.tabAgents), actions: const [OpenMeButton(), SizedBox(width: 8)])),
      body: SafeArea(
        top: false,
        child: GlassBody(
          header: const ConnectionBand(),
          builder: (context, inset) => ListenableBuilder(
            listenable: app.agentThreadRoots,
            builder: (context, _) => _body(context, app, inset),
          ),
        ),
      ),
    );
  }

  Future<void> _open(AppState app, String channelId, String? rootId) async {
    await app.openChannel(channelId);
    if (!mounted) return;
    await openChannelScreen(
      context,
      channelId,
      (_) => rootId == null
          ? MessageListScreen(channelId: channelId)
          : ThreadScreen(channelId: channelId, rootId: rootId),
    );
  }

  static String _channelName(AppState app, String id) {
    for (final c in app.channels) {
      if (c.id == id) return c.isDm ? c.name : '#${c.name}';
    }
    return '';
  }

  /// 제목과, 그것이 진짜 제목인가. [served] 는 예약 줄에 서버가 실어 준 제목 — 있으면 첫 글을 묻지 않는다.
  static (String, bool) _title(AppState app, String rootId, Strings t, {ThreadTitle? served}) {
    final given = effectiveThreadTitle(title: served).text;
    if (given != null) return (given, true);
    final roots = app.agentThreadRoots;
    // 탭은 뒤에서도 그려진다(IndexedStack) — 보고 있을 때만 묻는다.
    if (app.homeTab == AppState.agentsTab) roots.request(rootId);
    final row = roots[rootId];
    if (row == null) return (roots.missing(rootId) ? t.agentsTitleMissing : t.agentsTitleLoading, false);
    final text = effectiveThreadTitle(
      title: row.threadTitle,
      planGoal: app.threadPlans[rootId]?.goal,
      rootBody: displayBody(row, app.accounts,
          unknownMention: t.mentionUnknown, unknownAccount: t.systemAccountUnknown, t: t),
    ).text;
    return text == null ? (t.agentsTitleNone, false) : (text, true);
  }

  // [inset] = 반투명 머리 + 끊김 띠 높이 — 목록은 화면 맨 위부터 그리고 그만큼 비운다.
  Widget _body(BuildContext context, AppState app, double inset) {
    final t = context.t;
    final k = context.tokens;
    final now = DateTime.now();
    if (app.agentsLoad == LoadState.loading && app.agentActivity.isEmpty) {
      return Padding(padding: EdgeInsets.only(top: inset), child: const LoadingSkeleton(rows: 3));
    }
    final agents = app.accounts.values.where((a) => a.isAgent && !a.isDisabled).toList(growable: false)
      ..sort((a, b) => a.handle.toLowerCase().compareTo(b.handle.toLowerCase()));
    final running = {for (final x in app.agentActivity) x.agentAccountId};
    // 단추가 하나라도 서는 목록이면 모든 줄에서 점을 이름 뒤로 옮긴다 — 한 목록 안에서 점의 자리가 같다. 없으면 지금 그대로다.
    final anyUse = agents.any((a) => a.canOpenUseGrants);
    final groups = groupActivityByThread(app.agentActivity);
    final wakes = app.agentWakes;
    final shownWakes = _allWakes ? wakes : wakes.take(AgentsScreen.wakesShown);

    return RefreshIndicator(
      // 당기기 회전자는 머리 밑에서 나온다 — 0 이면 반투명 머리 뒤에 숨는다.
      edgeOffset: inset,
      onRefresh: app.loadAgents,
      child: ListView(
        key: const Key('agents-list'),
        physics: const AlwaysScrollableScrollPhysics(),
        padding: EdgeInsets.only(top: inset),
        children: [
          _Head(
            t.agentsRunning,
            key: const Key('agents-running'),
            detail: switch (app.workingTaskCount) {
              final int n when n > 0 => t.agentsRunningCount(app.workingAgentCount ?? 0, n, groups.length),
              _ => null,
            },
            // 줄이 없으면 아래 상자가 못 읽었다고 말한다.
            stale: groups.isNotEmpty && app.workingAgentsUnknown,
          ),
          if (groups.isNotEmpty)
            _Box(children: [
              for (final g in groups)
                _GroupRow(
                  key: Key('agent-group-${g.channelId}-${g.threadRootId ?? ''}'),
                  group: g,
                  title: g.threadRootId == null ? (t.agentsNoThread, false) : _title(app, g.threadRootId!, t),
                  channel: _channelName(app, g.channelId),
                  now: now,
                  onTap: () => _open(app, g.channelId, g.threadRootId),
                ),
            ])
          else if (app.workingAgentsUnknown)
            _FailedBox(key: const Key('agents-running-failed'), onRetry: app.loadAgents)
          else
            _Box(children: [
              Padding(
                padding: const EdgeInsets.all(16),
                child: Text(t.agentsNoneRunning, style: TextStyle(color: k.fgMuted)),
              ),
            ]),
          if (wakes.isNotEmpty) ...[
            _Head(t.agentsWaitingCount(wakes.length), key: const Key('agents-waiting'), stale: app.agentWakesStale),
            _Box(children: [
              for (final w in shownWakes)
                _WakeRow(
                  key: Key('agent-wake-${w.id}'),
                  wake: w,
                  title: _title(app, w.threadRootId, t, served: w.threadTitle),
                  channel: _channelName(app, w.channelId),
                  now: now,
                  onTap: () => _open(app, w.channelId, w.threadRootId),
                ),
              if (shownWakes.length < wakes.length)
                TextButton(
                  key: const Key('agents-waiting-more'),
                  onPressed: () => setState(() => _allWakes = true),
                  style: TextButton.styleFrom(
                    minimumSize: const Size.fromHeight(HarkroomSize.row),
                    foregroundColor: k.link,
                    shape: const RoundedRectangleBorder(),
                  ),
                  child: Text(t.elsewhereMore('${wakes.length - shownWakes.length}')),
                ),
            ]),
          ] else if (app.agentsLoad == LoadState.failed || app.agentWakesStale) ...[
            _Head(t.agentsWaiting, key: const Key('agents-waiting')),
            _FailedBox(key: const Key('agents-waiting-failed'), onRetry: app.loadAgents),
          ],
          _Head(t.agentsAll, key: const Key('agents-all')),
          for (final a in agents)
            _AgentRow(agent: a, running: running.contains(a.id), dotByName: anyUse),
          // 떠 있는 막대에 마지막 줄이 가리지 않도록.
          const SizedBox(height: 96),
        ],
      ),
    );
  }
}

/// 「에이전트 전체」의 한 줄. 누르면 DM, 서버가 열 수 있다고 한 에이전트에만 [사용 허용] 단추가 선다.
class _AgentRow extends StatelessWidget {
  const _AgentRow({required this.agent, required this.running, required this.dotByName});

  final AccountView agent;
  final bool running;
  final bool dotByName;

  /// 이만큼 키운 글자부터는 단추를 이름 아래로 내린다 — 폭 375 에서 이름이 몇 글자밖에 안 남는다.
  static const stackFrom = 1.5;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final a = agent;
    final name = a.displayName.isNotEmpty ? a.displayName : a.handle;
    // 도는 중이면 작은 점 — 위 묶음과 같은 사실을 전체 목록에서도 한눈에.
    final dot = running ? Icon(Icons.circle, size: 8, color: k.accent, semanticLabel: t.agentsRunning) : null;
    final handle = a.displayName.isNotEmpty && a.displayName != a.handle ? Text('@${a.handle}') : null;
    final stacked = MediaQuery.textScalerOf(context).scale(10) >= stackFrom * 10;
    final button = !a.canOpenUseGrants
        ? null
        : Semantics(
            button: true,
            label: t.useOpenAria(name),
            excludeSemantics: true,
            onTap: () => openUseGrants(context, a.id),
            child: OutlinedButton(
              key: Key('agent-use-${a.id}'),
              // 줄을 누르면 DM 이다 — 살짝 빗나가지 않게 44 를 지킨다.
              style: OutlinedButton.styleFrom(
                foregroundColor: k.fg,
                side: BorderSide(color: k.borderStrong),
                minimumSize: const Size(0, HarkroomSize.row),
                tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                padding: const EdgeInsets.symmetric(horizontal: 12),
              ),
              onPressed: () => openUseGrants(context, a.id),
              child: Text(t.useHeading),
            ),
          );
    return ListTile(
      key: Key('agent-${a.id}'),
      dense: true,
      leading: HarkroomAvatar(id: a.id, name: a.handle, size: 28),
      title: dotByName
          ? Row(children: [
              Flexible(child: Text(name, maxLines: 1, overflow: TextOverflow.ellipsis)),
              if (dot != null) Padding(padding: const EdgeInsets.only(left: 6), child: dot),
            ])
          : Text(name),
      subtitle: button != null && stacked
          ? Column(crossAxisAlignment: CrossAxisAlignment.start, children: [?handle, const SizedBox(height: 4), button])
          : handle,
      trailing: dotByName ? (stacked ? null : button) : dot,
      // 누르면 그 에이전트와의 DM — 탭에서 바로 일을 시킨다(designer ①).
      onTap: () => openDmScreen(context, a.id),
    );
  }
}

class _Head extends StatelessWidget {
  const _Head(this.text, {super.key, this.detail, this.stale = false});

  final String text;
  final String? detail;

  /// 아래 줄이 앞에 읽은 것인가 — 색 말고 세모와 글자로도 말한다.
  final bool stale;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final style = TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: k.fgMuted);
    return Padding(
      padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 14, HarkroomSize.gutter, 6),
      child: Wrap(spacing: 8, runSpacing: 2, children: [
        Text(text, style: style),
        if (detail != null) Text(detail!, style: style.copyWith(fontWeight: FontWeight.w400)),
        if (stale)
          Row(mainAxisSize: MainAxisSize.min, children: [
            Icon(Icons.warning_amber, size: 14, color: k.warning),
            const SizedBox(width: 4),
            Flexible(child: Text(context.t.agentsStale, style: style.copyWith(fontWeight: FontWeight.w400))),
          ]),
      ]),
    );
  }
}

/// 줄 사이에 선을 긋는 둥근 상자.
class _Box extends StatelessWidget {
  const _Box({required this.children});

  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter),
      child: Material(
        color: k.surfaceRaised,
        clipBehavior: Clip.antiAlias,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(HarkroomRadius.card),
          side: BorderSide(color: k.border),
        ),
        child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          for (final (i, child) in children.indexed) ...[
            if (i > 0) Divider(height: 1, thickness: 1, color: k.border),
            child,
          ],
        ]),
      ),
    );
  }
}

/// 못 읽음 — 색 말고 세모와 글자로도 말한다.
class _FailedBox extends StatelessWidget {
  const _FailedBox({super.key, required this.onRetry});

  final VoidCallback onRetry;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    return _Box(children: [
      Padding(
        padding: const EdgeInsets.fromLTRB(16, 6, 6, 6),
        child: Row(children: [
          Icon(Icons.warning_amber, size: 18, color: k.warning),
          const SizedBox(width: 8),
          Expanded(child: Text(t.agentsLoadFailed, style: TextStyle(color: k.fgMuted))),
          TextButton(
            onPressed: onRetry,
            style: TextButton.styleFrom(
              minimumSize: const Size(HarkroomSize.row, HarkroomSize.row),
              foregroundColor: k.link,
            ),
            child: Text(t.commonRetry),
          ),
        ]),
      ),
    ]);
  }
}

/// 누르는 줄 하나. 화면 읽기에는 단추 하나로 읽힌다.
class _TapRow extends StatelessWidget {
  const _TapRow({required this.onTap, required this.child});

  final VoidCallback onTap;
  final Widget child;

  @override
  Widget build(BuildContext context) => MergeSemantics(
        child: Semantics(
          button: true,
          child: InkWell(
            onTap: onTap,
            child: ConstrainedBox(
              constraints: const BoxConstraints(minHeight: HarkroomSize.row),
              child: Padding(padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10), child: child),
            ),
          ),
        ),
      );
}

/// 큰 글자에서는 이름 옆의 것(시각·「내가 시킴」)을 아래 줄로 내린다 — 한 줄에 두면 이름이 남지 않는다.
bool _largeText(BuildContext context) => MediaQuery.textScalerOf(context).scale(1) > 1.5;

/// 채널 이름 — 제 폭만 쓰되 화면 폭의 [share] 를 넘으면 줄여 제목·이름의 자리를 남긴다.
class _Channel extends StatelessWidget {
  const _Channel(this.name, {this.share = 0.28});

  final String name;
  final double share;

  @override
  Widget build(BuildContext context) => ConstrainedBox(
        constraints: BoxConstraints(maxWidth: MediaQuery.sizeOf(context).width * share),
        child: Text(name,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(fontSize: 13, color: context.tokens.fgMuted)),
      );
}

class _GroupRow extends StatelessWidget {
  const _GroupRow({
    super.key,
    required this.group,
    required this.title,
    required this.channel,
    required this.now,
    required this.onTap,
  });

  final ActivityGroup group;
  final (String, bool) title;
  final String channel;
  final DateTime now;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final app = context.app;
    final meta = TextStyle(fontSize: 13, color: k.fgMuted);
    final large = _largeText(context);
    final (text, real) = title;
    // 「누구의 일」 칩이 서면 같은 말을 두 번 하지 않는다.
    bool mine(AgentActivity x) => x.requested && x.requestedBy == null;
    return _TapRow(
      onTap: onTap,
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        Row(crossAxisAlignment: CrossAxisAlignment.baseline, textBaseline: TextBaseline.alphabetic, children: [
          Expanded(
            child: Text(text,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                    fontSize: 15, height: 1.35, fontWeight: FontWeight.w600, color: real ? k.fg : k.fgMuted)),
          ),
          if (channel.isNotEmpty) ...[const SizedBox(width: 8), _Channel(channel)],
        ]),
        for (final x in group.turns)
          Padding(
            padding: const EdgeInsets.only(top: 6),
            child: Row(children: [
              HarkroomAvatar(id: x.agentAccountId, name: _nameOf(app, x.agentAccountId), size: 22),
              const SizedBox(width: 8),
              Expanded(
                child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                  Row(crossAxisAlignment: CrossAxisAlignment.baseline, textBaseline: TextBaseline.alphabetic, children: [
                    Flexible(
                      child: Text(_nameOf(app, x.agentAccountId),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(fontSize: 15, color: k.fg)),
                    ),
                    // 이름과 따로 둔다 — 이름이 길면 이름만 줄고 표시는 남는다.
                    if (mine(x) && !large) Text(' · ${t.requestedTag}', style: meta),
                  ]),
                  if (mine(x) && large) Text(t.requestedTag, style: meta),
                  if (x.requestedBy case final by?) RequesterChips(by: by),
                ]),
              ),
              if (x.startedAt case final DateTime at) ...[
                const SizedBox(width: 8),
                Text(
                  now.difference(at) < const Duration(minutes: 1) ? t.agentsUnderMinute : durationLabel(now.difference(at), t),
                  style: meta.copyWith(fontFeatures: const [FontFeature.tabularFigures()]),
                ),
              ],
            ]),
          ),
      ]),
    );
  }
}

class _WakeRow extends StatelessWidget {
  const _WakeRow({
    super.key,
    required this.wake,
    required this.title,
    required this.channel,
    required this.now,
    required this.onTap,
  });

  final AgentWake wake;
  final (String, bool) title;
  final String channel;
  final DateTime now;
  final VoidCallback onTap;

  /// 한 시간 안이면 남은 시간, 그 뒤면 시각(오늘이 아니면 날짜까지).
  static String when(DateTime at, DateTime now, Strings t) {
    final left = at.difference(now);
    if (left < const Duration(minutes: 1)) return t.agentsWakeSoon;
    return left < const Duration(hours: 1) ? inLabel(at, now, t) : stampLabel(at, now);
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final name = _nameOf(context.app, wake.agentAccountId);
    final (text, real) = title;
    final at = wake.wakeAt;
    // 꺼진 기기를 기다리는 줄의 시각은 시작하는 때가 아니다 — 글로 적는다.
    final time = at == null && !wake.deviceWait
        ? null
        : Text(wake.deviceWait ? t.deviceWaitShort : when(at!, now, t),
            style: TextStyle(fontSize: 13, color: k.fgMuted, fontFeatures: const [FontFeature.tabularFigures()]));
    final large = _largeText(context) || wake.deviceWait;
    return _TapRow(
      onTap: onTap,
      child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
        HarkroomAvatar(id: wake.agentAccountId, name: name, size: 28),
        const SizedBox(width: 10),
        Expanded(
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            Row(crossAxisAlignment: CrossAxisAlignment.baseline, textBaseline: TextBaseline.alphabetic, children: [
              Expanded(
                child: Row(crossAxisAlignment: CrossAxisAlignment.baseline, textBaseline: TextBaseline.alphabetic, children: [
                  Flexible(
                    child: Text(name,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600, color: k.fg)),
                  ),
                  if (channel.isNotEmpty) ...[const SizedBox(width: 8), _Channel(channel, share: 0.22)],
                ]),
              ),
              if (time != null && !large) ...[const SizedBox(width: 8), time],
            ]),
            if (time != null && large) time,
            const SizedBox(height: 2),
            Text(text,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(fontSize: 14, height: 1.35, color: real ? k.fg : k.fgMuted)),
          ]),
        ),
      ]),
    );
  }
}
