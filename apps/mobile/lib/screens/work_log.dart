import 'package:flutter/material.dart';

import '../api/models.dart';
import '../i18n/i18n.dart';
import '../mention/render.dart';
import '../state/app_scope.dart';
import '../time.dart';
import '../ui/tokens.dart';
import 'agent_exchange.dart';
import 'lane_log.dart';
import 'message_feed.dart';
import 'message_list_screen.dart';

/// CL-9 N7 — 모바일 작업 로그 칸(일에 붙임). 데스크톱 `lib/workLog.ts`·`ThreadWorkLog.tsx`(N6)와 같은 규칙이다.
///
/// - 채팅 창은 작업 로그 칸(`lane == 'work'`) 글을 뺀다. 칸이 없는 글(`null`·옛 서버)은 서버 규칙 4 「못 정하면
///   채팅」처럼 채팅에 둔다(숨기지 않는 쪽). 원글은 늘 남긴다.
/// - 작업 로그는 서버의 작업 로그 피드(`?thread=&lane=work`, N4)가 글마다 싣는 `work` 로 **일마다** 묶는다:
///   계획 단계(`planStepId`) > 위임(`delegationId`) > 작업 행(`id`) > 「어느 일인지 모르는 글」(버리지 않고 맨 끝).
/// - 묶음 차례는 마지막 글이 늦은 것이 위, 묶음 안은 seq 오름차순.

/// 작업 로그 피드 한 번에 받는 글 수 — 서버 상한(200) 안. 넘으면 「최근 n개만」 한 줄로 말한다.
const int workLogLimit = 200;

List<MessageRow> chatFeed(List<MessageRow> rows, {String? rootId}) =>
    [for (final m in rows) if (m.id == rootId || m.lane != 'work') m];

enum WorkLogKind { step, delegation, work, none }

typedef WorkLogKey = ({WorkLogKind kind, String? id});

class WorkLogGroup {
  WorkLogGroup(this.key, this.rows);
  final WorkLogKey key;
  final List<MessageRow> rows;
  DateTime get lastAt => rows.last.createdAt;
  String get keyString => key.kind == WorkLogKind.none ? 'none' : '${key.kind.name}:${key.id}';
}

String? _str(Object? v) => v is String && v.isNotEmpty ? v : null;

WorkLogKey workLogKey(MessageRow m) {
  final w = m.work;
  if (w != null) {
    final step = _str(w['planStepId']);
    if (step != null) return (kind: WorkLogKind.step, id: step);
    final del = _str(w['delegationId']);
    if (del != null) return (kind: WorkLogKind.delegation, id: del);
    final id = _str(w['id']);
    if (id != null) return (kind: WorkLogKind.work, id: id);
  }
  return (kind: WorkLogKind.none, id: null);
}

List<WorkLogGroup> groupWorkLog(List<MessageRow> rows, {String? rootId}) {
  final sorted = [for (final m in rows) if (m.id != rootId && m.lane == 'work') m]..sort((a, b) => a.seq.compareTo(b.seq));
  final by = <WorkLogKey, WorkLogGroup>{};
  for (final m in sorted) {
    final k = workLogKey(m);
    (by[k] ??= WorkLogGroup(k, [])).rows.add(m);
  }
  final out = by.values.toList();
  out.sort((a, b) {
    if (a.key.kind == WorkLogKind.none) return 1;
    if (b.key.kind == WorkLogKind.none) return -1;
    return b.lastAt.compareTo(a.lastAt);
  });
  return out;
}

/// 묶음 머리 이름의 주인 — 계정 id 또는(위임 글이 handle 만 줄 때) handle. 데스크톱 `GroupWho` 와 같다.
typedef WorkLogWho = ({String? accountId, String? handle});

/// 묶음 머리에 쓸 **담당**(데스크톱 `groupAssignee`). 첫 글 작성자는 위임한 쪽일 수 있어 「A에게 위임」이 거꾸로 읽힌다.
/// 차례: ① 피드 `work.assigneeId` ② 묶음 안 위임 글의 받는 이(`delegation.to`) ③ 위임 글이 아닌 첫 글의 작성자. 모르면 null.
WorkLogWho? workLogAssignee(List<MessageRow> rows) {
  for (final m in rows) {
    final id = _str(m.work?['assigneeId']);
    if (id != null) return (accountId: id, handle: null);
  }
  for (final m in rows) {
    final to = laneDelegationTo(m).where((h) => h.isNotEmpty).toList();
    if (to.isNotEmpty) return (accountId: null, handle: to.join(', '));
  }
  for (final m in rows) {
    if (laneDelegationTo(m).isEmpty && m.authorId.isNotEmpty) return (accountId: m.authorId, handle: null);
  }
  return null;
}

/// 글의 첫 줄(빈 줄 건너뜀)을 [max] 자에서 자른다. 받는 글은 화면 글(`displayBody`)이어야 한다 — 원문은 멘션 토큰 꼴이다.
String workLogFirstLine(String text, {int max = 60}) {
  final line = text.split('\n').map((l) => l.trim()).firstWhere((l) => l.isNotEmpty, orElse: () => '');
  return line.length > max ? '${line.substring(0, max)}…' : line;
}

/// 묶음 머리 — 사람이 읽는 이름을 쓴다(데스크톱 `GroupTitle` 과 같다). 단계는 `s7 · 단계 제목`(제목을 모르면 「계획 단계 s7」),
/// 위임·작업은 담당 이름과 첫 글의 첫 줄. 담당을 모르면 앞말만(「위임」「작업」). id 는 제목에 넣지 않는다.
String workLogGroupTitle(Strings t, WorkLogKey k, {String? stepTitle, String who = '', String firstLine = ''}) {
  switch (k.kind) {
    case WorkLogKind.step:
      final title = stepTitle?.trim() ?? '';
      return title.isNotEmpty ? '${k.id} · $title' : t.workLogStep.replaceFirst('{step}', k.id!);
    case WorkLogKind.none:
      return t.workLogNone;
    case WorkLogKind.delegation:
    case WorkLogKind.work:
      final isDel = k.kind == WorkLogKind.delegation;
      final lead = who.isNotEmpty
          ? (isDel ? t.workLogDelegation : t.workLogWork).replaceFirst('{who}', who)
          : (isDel ? t.workLogDelegationNoName : t.workLogWorkNoName);
      return [lead, firstLine].where((x) => x.isNotEmpty).join(' · ');
  }
}

/// 스레드 머리의 「작업 로그」 단추가 여는 아래 시트. 열 때 피드를 한 번 읽는다(실시간 글에는 `work` 가 없어
/// 일마다 묶으려면 피드를 받아야 한다).
Future<void> showWorkLogSheet(BuildContext context, {required String channelId, required String rootId}) {
  return showModalBottomSheet<void>(
    context: context,
    useRootNavigator: true,
    useSafeArea: true,
    isScrollControlled: true,
    builder: (ctx) => DraggableScrollableSheet(
      expand: false,
      initialChildSize: 0.7,
      minChildSize: 0.4,
      maxChildSize: 0.95,
      builder: (ctx, scroll) => WorkLogSheet(channelId: channelId, rootId: rootId, scroll: scroll),
    ),
  );
}

sealed class WorkLogRead {
  const WorkLogRead();
}

class WorkLogLoading extends WorkLogRead {
  const WorkLogLoading();
}

class WorkLogOk extends WorkLogRead {
  const WorkLogOk(this.rows, this.hasMore);
  final List<MessageRow> rows;
  final bool hasMore;
}

class WorkLogUnknown extends WorkLogRead {
  const WorkLogUnknown();
}

class WorkLogSheet extends StatefulWidget {
  const WorkLogSheet({super.key, required this.channelId, required this.rootId, this.scroll});

  final String channelId;
  final String rootId;
  final ScrollController? scroll;

  @override
  State<WorkLogSheet> createState() => _WorkLogSheetState();
}

class _WorkLogSheetState extends State<WorkLogSheet> {
  WorkLogRead _read = const WorkLogLoading();
  final Map<String, bool> _open = {};

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) => _load());
  }

  Future<void> _load() async {
    final api = AppScope.read(context).api;
    if (api == null) {
      if (mounted) setState(() => _read = const WorkLogUnknown());
      return;
    }
    try {
      final page = await api.messages(widget.channelId, thread: widget.rootId, lane: 'work', limit: workLogLimit);
      if (mounted) setState(() => _read = WorkLogOk(page.messages, page.hasMore));
    } catch (_) {
      if (mounted) setState(() => _read = const WorkLogUnknown());
    }
  }

  String _title(BuildContext context, WorkLogGroup g) {
    final t = context.t;
    final app = AppScope.read(context);
    final k = g.key;
    if (k.kind == WorkLogKind.step) {
      final steps = app.threadPlans[widget.rootId]?.steps ?? const [];
      final step = steps.where((s) => s.id == k.id).firstOrNull;
      return workLogGroupTitle(t, k, stepTitle: step?.title);
    }
    if (k.kind == WorkLogKind.none) return workLogGroupTitle(t, k);
    final who = workLogAssignee(g.rows);
    final name = who == null ? '' : who.handle ?? app.accounts[who.accountId]?.handle ?? '';
    final first = g.rows.first;
    final line = workLogFirstLine(
        displayBody(first, app.accounts, unknownMention: t.mentionUnknown, unknownAccount: t.systemAccountUnknown, t: t));
    return workLogGroupTitle(t, k, who: name, firstLine: line);
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final read = _read;
    final groups = read is WorkLogOk ? groupWorkLog(read.rows, rootId: widget.rootId) : const <WorkLogGroup>[];
    final now = DateTime.now();
    Widget note(String key, String text, {bool dashed = false}) => Padding(
          key: Key(key),
          padding: const EdgeInsets.fromLTRB(16, 4, 16, 8),
          child: Text(text, style: TextStyle(fontSize: 13, color: dashed ? k.fgMuted : k.fgSubtle)),
        );
    return ListView(
      key: const Key('work-log-sheet'),
      controller: widget.scroll,
      padding: const EdgeInsets.only(bottom: 16),
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 12, 16, 8),
          child: Row(children: [
            Text(t.workLogTitle, style: TextStyle(fontSize: 16, fontWeight: FontWeight.w600, color: k.fg)),
            if (read is WorkLogOk) ...[
              const SizedBox(width: 8),
              Text(t.workLogCount(read.rows.length), style: TextStyle(fontSize: 13, color: k.fgSubtle)),
            ],
          ]),
        ),
        if (read is WorkLogLoading)
          const Padding(padding: EdgeInsets.all(24), child: Center(child: CircularProgressIndicator.adaptive())),
        if (read is WorkLogUnknown) note('work-log-unreadable', t.workLogUnreadable, dashed: true),
        if (read is WorkLogOk && groups.isEmpty) note('work-log-empty', t.workLogEmpty),
        if (read is WorkLogOk && read.hasMore) note('work-log-more', t.workLogMore(workLogLimit)),
        for (final (i, g) in groups.indexed) ...() {
          final expanded = _open[g.keyString] ?? i == 0;
          return [
            if (i > 0) Divider(height: 1, color: k.border),
            InkWell(
              key: Key('work-log-group-${g.keyString}'),
              onTap: () => setState(() => _open[g.keyString] = !expanded),
              child: ConstrainedBox(
                constraints: const BoxConstraints(minHeight: 44),
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
                  child: Row(children: [
                    Icon(expanded ? Icons.expand_more : Icons.chevron_right, size: 18, color: k.fgSubtle),
                    const SizedBox(width: 6),
                    Expanded(
                      child: Text(_title(context, g),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(fontSize: 14, fontWeight: FontWeight.w500, color: k.fg)),
                    ),
                    const SizedBox(width: 8),
                    Text('${t.workLogCount(g.rows.length)} · ${stampLabel(g.lastAt, now)}',
                        style: TextStyle(fontSize: 12, color: k.fgSubtle)),
                  ]),
                ),
              ),
            ),
            if (expanded)
              LaneLogList(
                key: Key('work-log-list-${g.keyString}'),
                items: buildFeed(g.rows),
                buildItem: (it) => buildFeedItem(context, it),
              ),
          ];
        }(),
      ],
    );
  }
}
