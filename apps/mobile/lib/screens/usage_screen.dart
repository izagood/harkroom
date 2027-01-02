import 'dart:async';

import 'package:flutter/material.dart';

import '../api/provider_usage.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../time.dart';
import '../ui/parts.dart';
import '../ui/states.dart';
import '../ui/tokens.dart';
import 'key_usage_section.dart';

/// 사용량 화면의 시각. 20시간 안의 앞날은 시각만, 넘으면 날짜까지. 지난 때는 오늘·어제·날짜로 가른다.
String usageTimeLabel(DateTime at, DateTime now, Strings t) {
  final local = at.toLocal();
  final today = now.toLocal();
  final clock = clockLabel(at);
  final dated = '${local.month}/${local.day} $clock';
  if (at.isAfter(now)) return at.difference(now) <= const Duration(hours: 20) ? clock : dated;
  final days = DateTime.utc(today.year, today.month, today.day)
      .difference(DateTime.utc(local.year, local.month, local.day))
      .inDays;
  return switch (days) { 0 => clock, 1 => t.usageYesterday(clock), _ => dated };
}

String _reason(String word, Strings t) => switch (word) {
      'signed_out' => t.usageFailSignedOut,
      'rate_limited' => t.usageFailRateLimited,
      'timeout' => t.usageFailTimeout,
      'network' => t.usageFailNetwork,
      'unsupported' => t.usageFailUnsupported,
      _ => t.usageFailOther,
    };

String _limitName(UsageLimit l, Strings t) => switch (l.kind) {
      UsageLimitKind.session => t.usageLimitSession,
      UsageLimitKind.weekly => t.usageLimitWeekly,
      UsageLimitKind.model => t.usageLimitModel(l.model!),
    };

String _rowName(UsageRow r, Strings t) => [r.label ?? t.usageUnnamed, if (r.ordinal != null) '${r.ordinal}'].join(' ');

/// 「나」 시트 맨 위 줄. 기능이 없는 서버(404)와 첫 답을 받기 전에는 두지 않는다.
class UsageEntryTile extends StatefulWidget {
  const UsageEntryTile({super.key});

  @override
  State<UsageEntryTile> createState() => _UsageEntryTileState();
}

class _UsageEntryTileState extends State<UsageEntryTile> {
  late final AppState _app = AppScope.read(context);

  @override
  void initState() {
    super.initState();
    _app.watchUsage();
  }

  @override
  void dispose() {
    _app.unwatchUsage();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    if (app.usageSupported == false || (app.usageSupported == null && app.usageLoad == LoadState.loading)) {
      return const SizedBox.shrink();
    }
    final usage = app.providerUsage;
    final String subtitle;
    if (usage == null) {
      subtitle = app.usageLoad == LoadState.failed ? t.usageLoadFailed : t.usageSubtitleLoading;
    } else if (!usage.hasPools) {
      final keys = app.keyUsage;
      subtitle = keys.visible ? t.keyUsageTitle : (keys.pending ? t.usageSubtitleLoading : t.usageEmpty);
    } else if (usage.needsNotice) {
      subtitle = t.usageSubtitleNotice;
    } else {
      final board = buildUsageBoard(usage, DateTime.now());
      subtitle = board.allUnknown ? t.usageNoReading : t.usageSubtitle(board.total, board.available);
    }
    return ListTile(
      key: const Key('me-usage'),
      leading: const SizedBox(width: 36, child: Icon(Icons.data_usage)),
      title: Text(t.usageTitle),
      subtitle: Text(subtitle, key: const Key('me-usage-subtitle')),
      trailing: const Icon(Icons.chevron_right),
      onTap: () => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => const UsageScreen())),
    );
  }
}

/// 내 모든 기기의 AI 사용량(designer 시안 v6 ⓪·③·④). ↻ 를 누르거나 당기면 내 기기들이 다시 잰다. 그럴 수 없는 서버면 서버의 값만 다시 읽는다.
class UsageScreen extends StatefulWidget {
  const UsageScreen({super.key, this.clock = DateTime.now});

  final DateTime Function() clock;

  @override
  State<UsageScreen> createState() => _UsageScreenState();
}

class _UsageScreenState extends State<UsageScreen> {
  late final AppState _app = AppScope.read(context);
  final _open = <String>{};

  /// 연결마다의 줄 순서. 새로 읽는 동안에는 앞 순서를 지킨다 — 기기가 하나씩 답할 때마다 줄이 뛰면 읽을 수 없다.
  Map<String, int> _order = const {};

  /// 열어 둔 채로 시간이 지나면 「옛 값」·「초기화됨」이 되어야 한다 — 1분마다 다시 그린다.
  Timer? _tick;

  @override
  void initState() {
    super.initState();
    _app.watchUsage();
    _tick = Timer.periodic(const Duration(minutes: 1), (_) => setState(() {}));
  }

  @override
  void dispose() {
    _tick?.cancel();
    _app.unwatchUsage();
    _app.leaveUsage();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    return Scaffold(
      appBar: AppBar(title: Text(t.usageTitle), actions: [?_refreshButton(context)]),
      body: SafeArea(
        child: Column(children: [const ConnectionBand(), Expanded(child: _body(context))]),
      ),
    );
  }

  Widget? _refreshButton(BuildContext context) {
    final t = context.t;
    final app = context.app;
    final usage = app.providerUsage;
    if (usage == null) return null;
    // 구독 없이 키만 있으면 물을 기기가 없다 — 키 사용량만 다시 읽는다.
    final keysOnly = !usage.hasPools;
    if (keysOnly ? !app.keyUsage.visible : !usage.canRefresh || usage.needsNotice) return null;
    final busy = keysOnly
        ? app.keyUsageReading
        : app.usageRefreshing || buildUsageBoard(usage, widget.clock()).refresh.reading;
    return IconButton(
      key: const Key('usage-refresh'),
      tooltip: busy ? t.usageRefreshing : t.usageRefresh,
      onPressed: busy ? null : (keysOnly ? app.refreshKeyUsage : _refresh),
      icon: busy
          ? const SizedBox.square(dimension: 18, child: CircularProgressIndicator(strokeWidth: 2))
          : const Icon(Icons.refresh),
    );
  }

  /// API 키 사용량은 서버가 센 값이라 기기에 묻지 않고 함께 다시 읽는다.
  Future<void> _refresh() => Future.wait([_app.refreshUsage(), _app.loadKeyUsage()]);

  Widget _body(BuildContext context) {
    final t = context.t;
    final app = context.app;
    final usage = app.providerUsage;
    if (app.usageSupported == false) return EmptyState(title: t.usageUnsupported);
    if (usage == null) {
      return app.usageLoad == LoadState.failed
          ? FailedState(
              title: t.usageLoadFailed,
              cause: app.usageFailure ?? LoadFailure.network,
              onRetry: () {
                app.retryProviderUsage();
                app.loadKeyUsage();
              },
            )
          : const LoadingSkeleton(rows: 5);
    }
    final Widget child;
    final keys = app.keyUsage;
    if (!usage.hasPools && keys.visible) {
      // 구독 연결이 없으면 있는 칸만 보인다.
      child = ListView(
        key: const Key('usage-keys-only'),
        physics: const AlwaysScrollableScrollPhysics(),
        padding: const EdgeInsets.only(bottom: 24),
        children: const [KeyUsageSection()],
      );
    } else if (!usage.hasPools && keys.pending) {
      // 키가 있는지 아직 모른다 — 「AI 연결이 없다」가 먼저 섰다 바뀌지 않게 한다.
      child = const LoadingSkeleton(rows: 5);
    } else if (!usage.hasPools) {
      child = LayoutBuilder(
        builder: (_, box) => SingleChildScrollView(
          physics: const AlwaysScrollableScrollPhysics(),
          child: ConstrainedBox(
            constraints: BoxConstraints(minHeight: box.maxHeight),
            child: EmptyState(title: t.usageEmpty, hint: t.usageEmptyHint),
          ),
        ),
      );
    } else if (usage.needsNotice) {
      child = _Notice(usage: usage);
    } else {
      child = _list(context, usage);
    }
    return Column(
      children: [
        // 확인을 저장하지 못했으면 안내가 그 까닭을 이미 말한다 — 띠까지 서면 작은 폰에서 확인 단추가 화면 아래로 밀린다.
        if (app.usageFailure != null && !(child is _Notice && app.usageConfirmFailure != null))
          StatusBand(text: t.usageLoadFailed, actionLabel: t.commonRetry, onAction: () => app.loadProviderUsage()),
        Expanded(child: RefreshIndicator(onRefresh: _refresh, child: child)),
      ],
    );
  }

  Widget _list(BuildContext context, ProviderUsage usage) {
    final t = context.t;
    final k = context.tokens;
    final now = widget.clock();
    final board = buildUsageBoard(usage, now);
    // 「올리는 대로 보인다」는 첫 값이 올 때까지만 맞는 말이다.
    final confirmed = context.app.usageJustConfirmed && !board.hasValues;
    final view = board.refresh;
    if (!view.reading) {
      _order = {for (final p in board.pools) for (final (i, r) in p.rows.indexed) r.key: i};
    }
    final String? result = view.reading || view.total == 0 || view.done == view.total
        ? null
        : view.done == 0
            ? t.usageNoneUpdated
            : t.usageSomeUpdated(view.done, view.total);
    final note = switch (context.app.usageNote) {
      null => null,
      UsagePressNote.noneOnline => t.usagePressNoneOnline,
      UsagePressNote.noneReadable => t.usagePressNoneReadable,
      UsagePressNote.justRead => t.usagePressJustRead,
      UsagePressNote.soon => t.usagePressSoon,
      UsagePressNote.startFailed => t.usagePressFailed,
    };
    final muted = TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted);
    return ListView(
      key: const Key('usage-list'),
      physics: const AlwaysScrollableScrollPhysics(),
      // 연결 머리는 화면 머리에 붙고, 그 위에 글이 설 때만 띄운다.
      padding: EdgeInsets.only(
        top: board.readAt != null || confirmed || view.reading || result != null || note != null ? 8 : 0,
        bottom: 24,
      ),
      children: [
        if (view.reading)
          Padding(
            padding: const EdgeInsets.only(bottom: 6),
            child: Semantics(
              liveRegion: true,
              child: Text('◌ ${t.usageProgress(view.done, view.total)}',
                  semanticsLabel: t.usageProgress(view.done, view.total),
                  key: const Key('usage-progress'),
                  textAlign: TextAlign.center,
                  style: muted.copyWith(color: k.link, fontWeight: FontWeight.w600)),
            ),
          )
        else if (board.readAt case final at?)
          Padding(
            padding: const EdgeInsets.only(bottom: 6),
            child: Text(t.usageReadAt(usageTimeLabel(at, now, t)),
                key: const Key('usage-read-at'), textAlign: TextAlign.center, style: muted),
          ),
        if (confirmed)
          _NoteBox(key: const Key('usage-confirmed'), icon: Icons.check, text: t.usageNoticeDone, live: true),
        if (note != null)
          _NoteBox(
            key: const Key('usage-note'),
            text: note,
            live: true,
            actionLabel: t.commonRetry,
            onAction: context.app.usageNote == UsagePressNote.startFailed ? context.app.refreshUsage : null,
          ),
        for (final d in view.outdated)
          Padding(
            key: Key('usage-outdated-${d.id}'),
            padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 0, HarkroomSize.gutter, 6),
            child: Text(t.usageOutdated(d.name), textAlign: TextAlign.center, style: muted),
          ),
        // 띠가 없는데 덜 읽었으면(누른 뒤 끊긴 기기) 결과만 적는다.
        if (result != null && view.bands.isEmpty)
          _NoteBox(key: const Key('usage-result'), text: result, live: true),
        for (final (i, b) in view.bands.indexed)
          _NoteBox(
            key: Key('usage-band-${b.device.id}'),
            icon: Icons.close,
            warn: true,
            live: true,
            text: switch (b.kind) {
              UsageBandKind.accounts => '${b.device.name} · ${t.usageBandAccounts(b.count)}',
              UsageBandKind.all => t.usageBandAll(b.device.name),
              UsageBandKind.failed => t.usageBandFailed(b.device.name),
              UsageBandKind.noResponse => t.usageBandNoResponse(b.device.name),
            },
            // 몇 대를 읽었는지는 첫 띠에 한 번만. 일부 계정만 못 읽었으면 앞 값의 시각은 그 계정 줄에 있다.
            detail: [
              if (i == 0) ?result,
              if (b.kind != UsageBandKind.accounts)
                if (b.readAt case final at?) t.usageBandFrom(b.device.name, usageTimeLabel(at, now, t)),
            ].join(' · '),
            actionLabel: t.usageReread,
            actionHint: '${b.device.name} — ${t.usageReread}',
            onAction: context.app.usageRefreshing ? null : () => context.app.refreshUsage([b.device.id]),
          ),
        for (final o in board.offline)
          _NoteBox(
            key: Key('usage-offline-${o.id}'),
            icon: Icons.radio_button_unchecked,
            text: t.usageOfflineBand(o.name, usageTimeLabel(o.readAt, now, t)),
          ),
        for (final p in board.pools) ...[
          _PoolHeader(pool: p, now: now, refresh: view),
          if (p.rows.isEmpty) _PoolWithoutRows(pool: p),
          for (final (i, r) in _inOrder(p.rows, view.reading).indexed)
            _AccountRow(
              key: Key('usage-row-${r.key}'),
              row: r,
              now: now,
              first: i == 0,
              open: _open.contains(r.key),
              onTap: () => setState(() => _open.remove(r.key) || _open.add(r.key)),
            ),
        ],
        const KeyUsageSection(),
      ],
    );
  }

  List<UsageRow> _inOrder(List<UsageRow> rows, bool hold) {
    if (!hold) return rows;
    final now = {for (final (i, r) in rows.indexed) r.key: i};
    int at(UsageRow r) => _order[r.key] ?? _order.length + now[r.key]!;
    return [...rows]..sort((a, b) => at(a).compareTo(at(b)));
  }
}

/// 테두리만 있는 한 줄 알림(끊긴 기기·확인 직후·누른 직후). [warn] 이면 새로 읽지 못한 기기의 주황 띠다.
class _NoteBox extends StatelessWidget {
  const _NoteBox({
    super.key,
    required this.text,
    this.icon,
    this.detail = '',
    this.live = false,
    this.warn = false,
    this.actionLabel,
    this.actionHint,
    this.onAction,
  });

  final IconData? icon;
  final String text;
  final String detail;
  final bool live;
  final bool warn;
  final String? actionLabel;

  /// 단추를 읽어 주는 이름. 띠가 여럿이면 같은 단추도 여럿이다.
  final String? actionHint;
  final VoidCallback? onAction;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return Semantics(
      liveRegion: live,
      container: true,
      child: Container(
        margin: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 2, HarkroomSize.gutter, 8),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
        decoration: BoxDecoration(
          color: warn ? k.warningSurface : null,
          border: Border.all(color: warn ? k.warningBorder : k.borderStrong),
          borderRadius: BorderRadius.circular(HarkroomRadius.row),
        ),
        child: Row(
          children: [
            if (icon != null) ...[
              Icon(icon, size: 14, color: warn ? k.warning : k.fgMuted),
              const SizedBox(width: 6),
            ],
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(text,
                      style: TextStyle(
                          fontSize: 13, fontWeight: warn ? FontWeight.w600 : null, color: warn ? k.warning : k.fg)),
                  if (detail.isNotEmpty) Text(detail, style: TextStyle(fontSize: HarkroomType.meta, color: k.fg)),
                ],
              ),
            ),
            if (actionLabel != null && (onAction != null || warn))
              TextButton(
                onPressed: onAction,
                style: TextButton.styleFrom(foregroundColor: warn ? k.warning : k.link),
                child: Text(actionLabel!, semanticsLabel: actionHint),
              ),
          ],
        ),
      ),
    );
  }
}

/// 연결 머리: 이름 · 기기 · 여유 수(기기가 모두 끊겼으면 마지막으로 읽은 때).
class _PoolHeader extends StatelessWidget {
  const _PoolHeader({required this.pool, required this.now, required this.refresh});

  final UsagePoolView pool;
  final DateTime now;
  final UsageRefreshView refresh;

  /// 한 기기의 이름과 표시. 기호마다 글이 함께 있거나 위의 띠가 까닭을 적는다.
  String _device(UsageDevice d, Strings t) {
    if (!d.upload) return pool.allOff ? d.name : '○ ${t.usageDeviceOff(d.name)}';
    if (!d.online) return '○ ${t.usageDeviceOffline(d.name)}';
    if (d.fileOff) return '○ ${t.usageDeviceOff(d.name)}';
    if (pool.isReading(d)) return '◌ ${t.usageDeviceReading(d.name)}';
    if (refresh.bands.any((b) => b.device.id == d.id && b.kind != UsageBandKind.accounts)) return '✕ ${d.name}';
    return refresh.reading && !d.nothingToRead && d.refresh?.state == UsageRefreshState.done ? '✓ ${d.name}' : d.name;
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final muted = TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted);
    final devices = [for (final d in pool.devices) _device(d, t)].join(' · ');
    final String? trailing;
    if (pool.rows.isEmpty || pool.reading) {
      trailing = null;
    } else if (pool.allOffline && pool.readAt != null) {
      trailing = usageTimeLabel(pool.readAt!, now, t);
    } else if (pool.allUnknown) {
      trailing = null;
    } else {
      trailing = t.usagePoolAvailable(pool.available, pool.rows.length);
    }
    return Container(
      key: Key('usage-pool-${pool.id}'),
      color: k.surfaceSunken,
      padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter, vertical: 6),
      child: Semantics(
        header: true,
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.baseline,
          textBaseline: TextBaseline.alphabetic,
          children: [
            Expanded(
              child: Text.rich(TextSpan(children: [
                TextSpan(text: pool.name, style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600, color: k.fg)),
                TextSpan(text: '  $devices', style: muted),
              ])),
            ),
            if (trailing != null) ...[
              const SizedBox(width: 8),
              Text(trailing, style: muted.copyWith(color: k.fg)),
            ],
          ],
        ),
      ),
    );
  }
}

/// 계정 값을 하나도 받지 못한 연결 — 고장이 아니라 까닭이 있는 빈칸이므로 막대 없이 까닭을 적는다.
class _PoolWithoutRows extends StatelessWidget {
  const _PoolWithoutRows({required this.pool});

  final UsagePoolView pool;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final on = pool.devices.where((d) => d.upload).toList();
    final old = on.where((d) => d.canReport == false).firstOrNull;
    final away = on.where((d) => !d.online).firstOrNull;
    final fileOff = on.where((d) => d.fileOff).firstOrNull;
    final String why;
    if (pool.allOff) {
      why = t.usageTurnOnHint;
    } else if (old != null) {
      why = t.usageUpdateDevice(old.name);
    } else if (fileOff != null) {
      why = '○ ${t.usageFileOff(fileOff.name)}';
    } else if (pool.allOffline) {
      why = t.usageUploadsOnReconnect(away!.name);
    } else {
      why = t.usageNoReading;
    }
    return Padding(
      padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 8, HarkroomSize.gutter, 10),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (pool.accountCount != null || pool.allOff)
            Row(
              children: [
                Expanded(
                  child: Text(pool.accountCount == null ? '' : t.usageAccountCount(pool.accountCount!),
                      style: TextStyle(fontSize: HarkroomType.body, color: k.fg)),
                ),
                if (pool.allOff)
                  _Verdict(icon: Icons.remove, text: t.usageUploadOff, color: k.fgMuted),
              ],
            ),
          Text(why, style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted)),
        ],
      ),
    );
  }
}

/// 줄 끝 상태 — 색만으로 가르지 않게 언제나 기호와 글자를 함께 쓴다.
class _Verdict extends StatelessWidget {
  const _Verdict({required this.icon, required this.text, required this.color, this.note});

  final IconData icon;
  final String text;
  final Color color;
  final String? note;

  @override
  Widget build(BuildContext context) {
    return Text.rich(
      TextSpan(children: [
        WidgetSpan(alignment: PlaceholderAlignment.middle, child: Icon(icon, size: 15, color: color)),
        TextSpan(text: ' $text', style: TextStyle(fontWeight: FontWeight.w600, color: color)),
        if (note != null) TextSpan(text: '  $note', style: TextStyle(color: context.tokens.fgMuted)),
      ]),
      textAlign: TextAlign.end,
      style: const TextStyle(fontSize: 13),
    );
  }
}

class _AccountRow extends StatelessWidget {
  const _AccountRow({
    super.key,
    required this.row,
    required this.now,
    required this.first,
    required this.open,
    required this.onTap,
  });

  final UsageRow row;
  final DateTime now;
  final bool first;
  final bool open;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final name = _rowName(row, t);
    final muted = TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted);
    final side = [
      if (row.sameAs != null) t.usageSameAs(row.sameAs!) else if (row.onlyOn != null) t.usageOnlyOn(row.onlyOn!),
      // 「옛 값」이면 줄 끝이 같은 시각을 이미 적는다.
      if (row.notUpdated && row.readAt != null)
        t.usageNotUpdated(row.status == UsageStatus.stale ? null : usageTimeLabel(row.readAt!, now, t)),
    ].join(' · ');
    final (icon, word, color) = switch (row.status) {
      UsageStatus.available => (Icons.check, t.usageStatusAvailable, k.link),
      UsageStatus.near => (Icons.priority_high, t.usageStatusNear, k.warning),
      UsageStatus.full => (Icons.close, t.usageStatusFull, k.warning),
      UsageStatus.stale => (Icons.schedule, t.usageStatusStale, k.fgMuted),
      UsageStatus.unknown => (Icons.question_mark, t.usageStatusUnknown, k.fgMuted),
      UsageStatus.signedOut => (Icons.power_settings_new, t.usageStatusSignedOut, k.warning),
    };
    final note = switch (row.status) {
      UsageStatus.near || UsageStatus.full when row.until != null => t.usageUntil(usageTimeLabel(row.until!, now, t)),
      UsageStatus.stale when row.readAt != null => usageTimeLabel(row.readAt!, now, t),
      _ => null,
    };
    // 막대가 없는 상태는 까닭 한 줄로 끝난다 — 펼칠 것이 없다.
    final String? why = switch (row.status) {
      UsageStatus.signedOut => t.usageSignInAgain(row.signedOutOn.toSet().join(' · ')),
      UsageStatus.unknown => _unknownWhy(t),
      _ => null,
    };
    final expanded = open && why == null;
    final top = row.topLimit(now);
    final stale = row.status == UsageStatus.stale;

    final body = Padding(
      padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 7, HarkroomSize.gutter, 9),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // 상태는 제 글자만큼만 차지하고 오른쪽 끝에 붙는다. 이름이 나머지를 쓴다.
          LayoutBuilder(
            builder: (_, box) => Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(
                  child: Text.rich(TextSpan(children: [
                    TextSpan(text: name, style: TextStyle(fontSize: HarkroomType.body, color: k.fg)),
                    if (side.isNotEmpty) TextSpan(text: '  $side', style: muted),
                  ])),
                ),
                const SizedBox(width: 8),
                ConstrainedBox(
                  constraints: BoxConstraints(maxWidth: box.maxWidth * 0.6),
                  // 새로 읽는 동안의 판정은 앞 값의 것이다. 자리는 남겨 줄이 움직이지 않게 한다.
                  child: Visibility.maintain(
                    visible: !row.reading,
                    child: ExcludeSemantics(
                      excluding: row.reading,
                      child: _Verdict(icon: icon, text: word, color: color, note: note),
                    ),
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(height: 3),
          if (why != null)
            Text(why, style: muted)
          else if (!expanded && top != null)
            _LimitBar(limit: top, now: now, stale: stale)
          else ...[
            for (final l in row.limits) ...[
              _LimitBar(limit: l, now: now, stale: stale, wide: true),
              Padding(
                padding: const EdgeInsets.only(left: _LimitBar.wideName + 8, bottom: 4),
                child: Text(
                  switch (l.resetsAt) {
                    null => t.usageResetUnknown,
                    _ when l.isReset(now) => t.usageResetWaiting,
                    final at => t.usageResetsAt(usageTimeLabel(at, now, t)),
                  },
                  style: muted,
                ),
              ),
            ],
            if (row.readers.isNotEmpty)
              Text(
                t.usageReadBy([
                  for (final s in row.readers) '${s.device.name} ${usageTimeLabel(s.account.readAt!, now, t)}',
                ].join(' · ')),
                key: Key('usage-read-by-${row.key}'),
                style: muted,
              ),
            for (final s in row.sources)
              if (s.account.failure case final f?)
                Text('${s.device.name}: ${t.usageLastReadFailed(_reason(f, t))}', style: muted),
          ],
        ],
      ),
    );
    final content = row.reading ? Opacity(opacity: 0.5, child: body) : body;
    return DecoratedBox(
      decoration: BoxDecoration(
        color: expanded ? k.surfaceRaised : null,
        border: first ? null : Border(top: BorderSide(color: k.border)),
      ),
      child: why != null
          ? MergeSemantics(child: content)
          : Semantics(
              button: true,
              expanded: expanded,
              onTapHint: expanded ? t.usageCollapse(name) : t.usageExpand(name),
              child: Material(type: MaterialType.transparency, child: InkWell(onTap: onTap, child: content)),
            ),
    );
  }

  String _unknownWhy(Strings t) {
    final old = row.sources.where((s) => s.device.canReport == false).firstOrNull;
    if (old != null) return t.usageUpdateDevice(old.device.name);
    final failed = row.sources.map((s) => s.account.failure).nonNulls.firstOrNull;
    return failed == null ? t.usageNoReading : t.usageReadFailed(_reason(failed, t));
  }
}

/// 한도 막대 한 줄: 이름 · 막대 · %. 초기화 시각이 지났으면 %와 막대를 그리지 않는다.
class _LimitBar extends StatelessWidget {
  const _LimitBar({required this.limit, required this.now, required this.stale, this.wide = false});

  static const double wideName = 84;

  final UsageLimit limit;
  final DateTime now;
  final bool stale;
  final bool wide;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final reset = limit.isReset(now);
    final full = limit.percent >= 100;
    final near = limit.percent >= usageNearPercent;
    final loud = near && !stale && !reset;
    // 99.6 을 100 으로 적으면 「다 씀」으로 읽힌다 — 내려 적는다.
    final pct = '${limit.percent.floor()}%';
    return Row(
      children: [
        ConstrainedBox(
          constraints: BoxConstraints(minWidth: wide ? wideName : 44, maxWidth: 120),
          child: Text(_limitName(limit, t), style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted)),
        ),
        const SizedBox(width: 8),
        Expanded(
          child: ExcludeSemantics(
            child: SizedBox(
              height: 6,
              child: CustomPaint(
                painter: _BarPainter(
                  share: reset ? 0 : limit.percent / 100,
                  track: k.border,
                  fill: loud ? k.warning : (stale || reset ? k.fgSubtle : k.link),
                  gap: k.surface,
                  pattern: reset
                      ? _BarPattern.outline
                      : loud
                          ? (full ? _BarPattern.dense : _BarPattern.sparse)
                          : (stale ? _BarPattern.ticks : _BarPattern.solid),
                ),
              ),
            ),
          ),
        ),
        const SizedBox(width: 8),
        ConstrainedBox(
          constraints: const BoxConstraints(minWidth: 40),
          child: Text.rich(
            TextSpan(children: [
              if (loud)
                WidgetSpan(
                  alignment: PlaceholderAlignment.middle,
                  child: Icon(full ? Icons.close : Icons.priority_high, size: 12, color: k.warning),
                ),
              TextSpan(text: reset ? t.usageReset : pct),
            ]),
            textAlign: TextAlign.end,
            style: TextStyle(
              fontSize: HarkroomType.meta,
              fontWeight: loud ? FontWeight.w600 : FontWeight.w400,
              color: loud ? k.warning : (stale || reset ? k.fgMuted : k.fg),
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
        ),
      ],
    );
  }
}

enum _BarPattern { solid, sparse, dense, ticks, outline }

/// 색을 가리지 못해도 읽히게 상태마다 무늬가 다르다: 찬 막대 · 빗금(곧 참) · 촘촘한 빗금(다 씀) · 세로줄(옛 값) · 빈 테두리.
class _BarPainter extends CustomPainter {
  const _BarPainter({
    required this.share,
    required this.track,
    required this.fill,
    required this.gap,
    required this.pattern,
  });

  final double share;
  final Color track;
  final Color fill;
  final Color gap;
  final _BarPattern pattern;

  @override
  void paint(Canvas canvas, Size size) {
    final whole = RRect.fromRectAndRadius(Offset.zero & size, Radius.circular(size.height / 2));
    if (pattern == _BarPattern.outline) {
      canvas.drawRRect(
        whole.deflate(0.5),
        Paint()
          ..style = PaintingStyle.stroke
          ..color = fill,
      );
      return;
    }
    canvas.drawRRect(whole, Paint()..color = track);
    final w = size.width * share.clamp(0, 1);
    if (w <= 0) return;
    canvas.save();
    canvas.clipRRect(whole);
    canvas.clipRect(Rect.fromLTWH(0, 0, w, size.height));
    canvas.drawRect(Offset.zero & size, Paint()..color = fill);
    final line = Paint()
      ..color = gap
      ..strokeWidth = pattern == _BarPattern.sparse ? 1.5 : 2;
    switch (pattern) {
      case _BarPattern.sparse || _BarPattern.dense:
        final step = pattern == _BarPattern.sparse ? 8.0 : 5.5;
        for (var x = -size.height; x < w + size.height; x += step) {
          canvas.drawLine(Offset(x, size.height), Offset(x + size.height, 0), line);
        }
      case _BarPattern.ticks:
        for (var x = 4.0; x < w; x += 5) {
          canvas.drawLine(Offset(x, 0), Offset(x, size.height), line);
        }
      case _BarPattern.solid || _BarPattern.outline:
        break;
    }
    canvas.restore();
  }

  @override
  bool shouldRepaint(_BarPainter old) =>
      old.share != share || old.track != track || old.fill != fill || old.gap != gap || old.pattern != pattern;
}

/// 올리기 전 안내(시안 v6 ⓪-6). 목록 자리에 선다. 뒤로 나가는 것은 확인이 아니다 — 다시 들어오면 또 나온다.
/// 단추를 화면 아래에 고정하지 않는다: 끝까지 본 뒤 누르게 한다.
class _Notice extends StatelessWidget {
  const _Notice({required this.usage});

  final ProviderUsage usage;

  @override
  Widget build(BuildContext context) {
    return SingleChildScrollView(
      key: const Key('usage-notice'),
      physics: const AlwaysScrollableScrollPhysics(),
      padding: const EdgeInsets.only(top: 8, bottom: 32),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter),
            child: _NoticeBody(usage: usage),
          ),
          // 구독 안내를 확인하지 않아도 키 사용량은 센다 — 안내 바로 아래에 이어 그 사실을 함께 읽게 한다.
          const KeyUsageSection(),
        ],
      ),
    );
  }
}

class _NoticeBody extends StatelessWidget {
  const _NoticeBody({required this.usage});

  final ProviderUsage usage;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final app = context.app;
    final muted = TextStyle(fontSize: 13, height: 1.45, color: k.fgMuted);
    final body = TextStyle(fontSize: 14, height: 1.45, color: k.fg);
    final on = [for (final d in usage.devices) if (d.upload) d.name];
    final off = [for (final d in usage.devices) if (!d.upload) d.name];

    Widget part(String head, String text, [List<String> more = const []]) => Padding(
          padding: const EdgeInsets.only(top: 14),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(head, style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: k.fg)),
              const SizedBox(height: 2),
              Text(text, style: body),
              for (final m in more) Text(m, style: muted),
            ],
          ),
        );

    return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(t.usageNoticeTitle,
              style: TextStyle(fontSize: HarkroomType.name, fontWeight: FontWeight.w600, color: k.fg)),
          const SizedBox(height: 6),
          Text(t.usageNoticeLead, style: body),
          part(t.usageNoticeWhat, t.usageNoticeWhatBody),
          part(t.usageNoticeWho, t.usageNoticeWhoBody),
          part(t.usageNoticeDevices, t.usageNoticeDevicesBody, [
            if (on.isNotEmpty) t.usageNoticeDevicesOn(on.join(', ')),
            if (off.isNotEmpty) '○ ${t.usageNoticeDevicesOff(off.join(', '))}',
          ]),
          part(t.usageNoticeOff, t.usageNoticeOffBody, [t.usageNoticeOffWhere]),
          const SizedBox(height: 20),
          if (app.usageConfirmFailure case final f?)
            Padding(
              padding: const EdgeInsets.only(bottom: 10),
              child: Semantics(
                liveRegion: true,
                child: Text.rich(
                  TextSpan(children: [
                    WidgetSpan(
                      alignment: PlaceholderAlignment.middle,
                      child: Icon(Icons.close, size: 15, color: k.warning),
                    ),
                    TextSpan(
                      text: ' ${t.usageNoticeFailed(
                        f == LoadFailure.network ? t.usageNoticeFailNetwork : t.usageNoticeFailServer,
                      )}',
                    ),
                  ]),
                  key: const Key('usage-notice-failed'),
                  style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: k.warning),
                ),
              ),
            ),
          FilledButton(
            key: const Key('usage-notice-confirm'),
            onPressed: app.usageConfirming ? null : app.confirmUsageNotice,
            child: Text(app.usageConfirming ? t.usageNoticeSaving : t.usageNoticeConfirm),
          ),
        ],
    );
  }
}
