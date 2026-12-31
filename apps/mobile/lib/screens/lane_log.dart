import 'package:flutter/material.dart';

import '../api/models.dart';
import '../i18n/i18n.dart';
import '../i18n/system_text.dart';
import '../mention/render.dart';
import '../state/app_scope.dart';
import '../time.dart';
import '../ui/tokens.dart';
import 'agent_exchange.dart';
import 'message_feed.dart';
import 'message_tile.dart' show dayLabel, sameLocalDay;

/// 작업 로그 칸(CL-6b) 화면 조각 — 데스크톱 `LaneViewSwitch`·`LaneBoundary`·`LaneLogList` 의 포팅이다.
/// 판단의 이유는 원본 주석에 있다(두 벌로 적으면 한쪽이 낡는다).

/// 머리 「대화 / 전체」 두 칸 스위치. 켜진 칸은 글색 바탕·바탕색 글(데스크톱 `.seg`).
/// 화면 읽기는 두 칸을 각각 「보기: 대화(선택됨)」처럼 읽는다.
class LaneViewSwitch extends StatelessWidget {
  const LaneViewSwitch({super.key});

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    final k = context.tokens;
    final all = app.laneViewAll;
    // 보이는 칸은 28 높이로 묶는다 — `alignment` 만 준 Container 는 앱바의 남는 높이를 다 먹어 기둥이 됐다(designer 수1).
    // 손 닿는 면은 칸마다 위아래 8 을 더해 44(HIG)다: 누름 영역(GestureDetector)이 바깥 padding 까지 감싼다.
    const radius = Radius.circular(6);
    Widget seg(bool value, String label) {
      final on = all == value;
      final first = !value;
      final side = BorderSide(color: k.border);
      return Semantics(
        inMutuallyExclusiveGroup: true,
        selected: on,
        button: true,
        label: '${t.laneViewLabel}: $label',
        excludeSemantics: true,
        child: GestureDetector(
          key: Key(value ? 'lane-view-all' : 'lane-view-chat'),
          behavior: HitTestBehavior.opaque,
          onTap: on ? null : () => app.setLaneViewAll(value),
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 8),
            child: Container(
              key: Key(value ? 'lane-view-all-box' : 'lane-view-chat-box'),
              height: 28,
              constraints: const BoxConstraints(minWidth: 40),
              alignment: Alignment.center,
              padding: const EdgeInsets.symmetric(horizontal: 8),
              decoration: BoxDecoration(
                color: on ? k.fg : null,
                // 두 칸이 맞닿는 가운데 선은 한 번만(오른쪽 칸의 왼쪽 선).
                border: first ? Border(top: side, bottom: side, left: side) : Border.all(color: k.border),
                borderRadius: first
                    ? const BorderRadius.horizontal(left: radius)
                    : const BorderRadius.horizontal(right: radius),
              ),
              child: Text(
                label,
                style: TextStyle(
                  fontSize: 12,
                  fontWeight: on ? FontWeight.w600 : FontWeight.w400,
                  color: on ? k.surface : k.fgMuted,
                ),
              ),
            ),
          ),
        ),
      );
    }

    return Center(
      heightFactor: 1,
      child: Row(
        key: const Key('lane-view-switch'),
        mainAxisSize: MainAxisSize.min,
        children: [seg(false, t.laneViewChat), seg(true, t.laneViewAll)],
      ),
    );
  }
}

/// 옛/새 경계 줄 — 「여기부터 작업 로그를 따로 접는다 · 위는 표지 없는 옛 글」. 스레드에 한 번, 첫 표지 글 앞에만.
/// 선은 실선이다(점선은 「그 아래는 모른다」는 뜻이라 섞지 않는다).
class LaneBoundaryRow extends StatelessWidget {
  const LaneBoundaryRow({super.key});

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    Widget line() => Expanded(child: Container(height: 1, color: k.border));
    return Semantics(
      container: true,
      child: Padding(
        key: const Key('lane-boundary'),
        padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter, vertical: 8),
        child: Row(
          children: [
            line(),
            Flexible(
              flex: 4,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 8),
                child: Text(
                  context.t.laneBoundary,
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 11, height: 1.35, color: k.fgSubtle),
                ),
              ),
            ),
            line(),
          ],
        ),
      ),
    );
  }
}

/// 피드 줄의 대표 글 — 한 줄 목록의 한 줄이 된다(진행 묶음은 첫 글).
MessageRow laneLead(FeedItem it) => switch (it) {
      FeedMessage(:final message) => message,
      FeedProgressRun(:final run) => run.first,
      FeedPastRun(:final rows) => rows.first,
      FeedExchange(:final slot) => slot.rows.first,
    };

String _two(int n) => n.toString().padLeft(2, '0');

String _hourKey(DateTime at) {
  final l = at.toLocal();
  return '${l.year}-${_two(l.month)}-${_two(l.day)}T${_two(l.hour)}';
}

/// 이어진 같은 시간의 줄을 한 덩어리로(원본 `hourBlocks`).
List<({String key, int start, int end})> laneHourBlocks(List<MessageRow> rows) {
  final out = <({String key, int start, int end})>[];
  for (var i = 0; i < rows.length; i++) {
    final key = _hourKey(rows[i].createdAt);
    if (out.isNotEmpty && out.last.key == key) {
      final last = out.removeLast();
      out.add((key: key, start: last.start, end: i + 1));
    } else {
      out.add((key: key, start: i, end: i + 1));
    }
  }
  return out;
}

String laneKindLabel(Strings t, LaneRowKind k) => switch (k) {
      LaneRowKind.delegation => t.laneKindDelegation,
      LaneRowKind.report => t.laneKindReport,
      LaneRowKind.progress => t.laneKindProgress,
      LaneRowKind.wake => t.laneKindWake,
      LaneRowKind.merge => t.laneKindMerge,
      LaneRowKind.system => t.laneKindSystem,
      LaneRowKind.post => t.laneKindPost,
    };

/// 「 · 위임 3 · 보고 2 · 머지 1」 — 띠와 묶음 머리가 같은 셈을 쓴다.
String laneCountsText(Strings t, Iterable<MessageRow> rows) =>
    laneKindCounts(rows).map((c) => ' · ${laneKindLabel(t, c.$1)} ${c.$2}').join();

/// 긴 구간(≥ [laneHourGroupMin] 줄)의 기간 「00:10–07:40 (7시간 30분)」. 분까지만 센다.
String lanePeriodText(Strings t, DateTime from, DateTime to) {
  final now = DateTime.now();
  final ms = to.difference(from).inMilliseconds;
  final minutes = ms <= 0 ? 0 : ms ~/ 60000;
  return t.lanePeriod
      .replaceFirst('{from}', stampLabel(from, now))
      .replaceFirst('{to}', sameLocalDay(from, to) ? clockLabel(to) : stampLabel(to, now))
      .replaceFirst('{duration}', noBreak(durationLabel(Duration(minutes: minutes), t)));
}

/// 한 덩어리로 꺾이지 않게 — 한글은 음절마다 줄이 꺾일 수 있어(「1시 / 간 23분」, designer n1) 공백은 줄바꿈 없는
/// 공백으로, 글자 사이에는 word joiner(U+2060)를 끼운다. 보이는 글자는 그대로다.
String noBreak(String s) => s.replaceAll(' ', '\u00A0').split('').join('\u2060');

/// 작업 로그 구간을 펼친 모양 — **시간순 한 줄 목록**(시각 · 종류 · 누가 → 누구 · 첫 줄). 줄을 누르면 그 자리에서
/// 본문이 열린다(두 번째 펼침). 50줄 이상이면 1시간 묶음으로 한 번 더 접고, 40줄 넘는 묶음은 앞 20줄 + 「N줄 더」.
/// 「전체」 보기([viewAll])면 묶음이 모두 열리고 「N줄 더」도 걷힌다.
class LaneLogList extends StatefulWidget {
  const LaneLogList({
    super.key,
    required this.items,
    required this.buildItem,
    this.viewAll = false,
    this.highlightId,
  });

  final List<FeedItem> items;

  /// 줄을 눌러 열었을 때 그 자리의 본문(평소의 말·진행 줄).
  final Widget Function(FeedItem item) buildItem;
  final bool viewAll;

  /// 찾기·링크로 온 글 — 그 줄(과 그 줄의 시간 묶음)을 열어 둔다.
  final String? highlightId;

  @override
  State<LaneLogList> createState() => _LaneLogListState();
}

class _LaneLogListState extends State<LaneLogList> {
  final Set<String> _open = {};
  final Set<String> _openHours = {};
  final Set<String> _fullHours = {};

  /// 긴 띠(21–49줄)의 가운데를 연 적이 있는가(s127 ⑥) — 한 번 열면 전부 보인다.
  bool _showAllLines = false;

  /// 찾은 글이 든 줄의 대표 id(진행 묶음은 안의 어느 글이든 그 줄).
  String? get _hitRow {
    final h = widget.highlightId;
    if (h == null) return null;
    for (final it in widget.items) {
      final ids = switch (it) {
        FeedMessage(:final message) => [message.id],
        FeedProgressRun(:final run) => run.map((m) => m.id),
        FeedPastRun(:final rows) => rows.map((m) => m.id),
        FeedExchange(:final slot) => slot.rows.map((m) => m.id),
      };
      if (ids.contains(h)) return laneLead(it).id;
    }
    return null;
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final rows = [for (final it in widget.items) laneLead(it)];
    final hit = _hitRow;

    Widget dayLine(DateTime at) => Padding(
          key: Key('lane-log-day-${at.toIso8601String()}'),
          padding: const EdgeInsets.fromLTRB(8, 6, 8, 2),
          child: Text(dayLabel(t, at), style: TextStyle(fontSize: 11, color: k.fgSubtle)),
        );

    List<Widget> row(int i, int first) => [
          if (i > first && !sameLocalDay(rows[i].createdAt, rows[i - 1].createdAt)) dayLine(rows[i].createdAt),
          _LaneLogRow(
            message: rows[i],
            open: _open.contains(rows[i].id) || hit == rows[i].id,
            highlighted: hit == rows[i].id,
            onTap: () => setState(() {
              if (!_open.remove(rows[i].id)) _open.add(rows[i].id);
            }),
          ),
          if (_open.contains(rows[i].id) || hit == rows[i].id)
            KeyedSubtree(key: Key('lane-log-open-${rows[i].id}'), child: widget.buildItem(widget.items[i])),
        ];

    final children = <Widget>[];
    if (rows.length < laneHourGroupMin) {
      // s127 ⑥ — 21줄 이상이면 앞 3 · 뒤 3(+ 찾은 줄 ±3)만, 가운데는 「N줄 더 보기」 하나로 한 번에 연다.
      final hitIndex = hit == null ? null : rows.indexWhere((m) => m.id == hit);
      final windows = widget.viewAll || _showAllLines ? [(0, rows.length)] : bandWindow(rows.length, hitIndex);
      for (var w = 0; w < windows.length; w++) {
        final (start, end) = windows[w];
        if (w > 0) {
          final gap = start - windows[w - 1].$2;
          children.add(Align(
            alignment: Alignment.centerLeft,
            child: TextButton(
              key: Key('band-more-${rows[start].id}'),
              style: TextButton.styleFrom(
                foregroundColor: k.fgAgent,
                padding: const EdgeInsets.symmetric(horizontal: 8),
                textStyle: const TextStyle(fontSize: 12),
              ),
              onPressed: () => setState(() => _showAllLines = true),
              child: Text(t.bandMore(gap)),
            ),
          ));
        }
        for (var i = start; i < end; i++) {
          children.addAll(row(i, start));
        }
      }
    } else {
      final hours = laneHourBlocks(rows);
      for (var hi = 0; hi < hours.length; hi++) {
        final h = hours[hi];
        final slice = rows.sublist(h.start, h.end);
        final holdsHit = hit != null && slice.any((m) => m.id == hit);
        final open = widget.viewAll || holdsHit || _openHours.contains(h.key);
        final len = h.end - h.start;
        final paged = !widget.viewAll && !holdsHit && len > laneHourPageMin && !_fullHours.contains(h.key);
        final shownEnd = paged ? h.start + laneHourPage : h.end;
        if (hi > 0 && !sameLocalDay(rows[h.start].createdAt, rows[hours[hi - 1].start].createdAt)) {
          children.add(dayLine(rows[h.start].createdAt));
        }
        children.add(Semantics(
          button: !widget.viewAll,
          expanded: open,
          child: InkWell(
            key: Key('lane-log-hour-${h.key}'),
            // 「전체」에서는 묶음이 다 열린 채로 서고 머리는 누를 수 없다(원본과 같다).
            onTap: widget.viewAll
                ? null
                : () => setState(() {
                      if (!_openHours.remove(h.key)) _openHours.add(h.key);
                    }),
            child: Container(
              decoration: BoxDecoration(border: Border(top: BorderSide(color: k.border))),
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
              child: Text.rich(
                TextSpan(
                  style: TextStyle(fontSize: 12, height: 1.35, color: k.fgSubtle),
                  children: [
                    // 글자 삼각형(▸▾)은 글꼴에 따라 □ 로 빠진다 — 아이콘으로 그린다.
                    WidgetSpan(
                      alignment: PlaceholderAlignment.middle,
                      child: Icon(open ? Icons.arrow_drop_down : Icons.arrow_right, size: 16, color: k.fgSubtle),
                    ),
                    TextSpan(
                      text: t.laneHour.replaceFirst('{hour}', _two(rows[h.start].createdAt.toLocal().hour)),
                      style: TextStyle(fontWeight: FontWeight.w600, color: k.fg),
                    ),
                    TextSpan(text: ' · ${t.laneLines(len)}${laneCountsText(t, slice)}'),
                  ],
                ),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
            ),
          ),
        ));
        if (!open) continue;
        for (var i = h.start; i < shownEnd; i++) {
          children.addAll(row(i, h.start));
        }
        if (paged) {
          children.add(Align(
            alignment: Alignment.centerLeft,
            child: TextButton(
              key: Key('lane-log-more-${h.key}'),
              style: TextButton.styleFrom(
                foregroundColor: k.fgAgent,
                padding: const EdgeInsets.symmetric(horizontal: 8),
                textStyle: const TextStyle(fontSize: 12),
              ),
              onPressed: () => setState(() => _fullHours.add(h.key)),
              child: Text(t.laneMore(h.end - shownEnd)),
            ),
          ));
        }
      }
    }

    return Container(
      key: const Key('lane-log-list'),
      margin: const EdgeInsets.only(left: HarkroomSize.gutter + HarkroomSize.avatar + 10, right: HarkroomSize.gutter),
      decoration: BoxDecoration(border: Border(left: BorderSide(color: k.borderAgent, width: 2))),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: children),
    );
  }
}

/// 한 줄: `21:55 [위임] task_manager → harkroom · 첫 줄`. 줄 전체가 손잡이다.
class _LaneLogRow extends StatelessWidget {
  const _LaneLogRow({required this.message, required this.open, required this.highlighted, required this.onTap});

  final MessageRow message;
  final bool open;
  final bool highlighted;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    final k = context.tokens;
    final m = message;
    final kind = laneRowKind(m);
    final to = laneDelegationTo(m);
    // 시스템 줄(머지 포함)의 작성자는 말한 사람이 아니라 그 줄을 일으킨 계정이다 — 이름 대신 「시스템」.
    final who = kind == LaneRowKind.system || kind == LaneRowKind.merge
        ? t.laneSystemAuthor
        : '${app.displayNameOf(m.authorId)}${to.isEmpty ? '' : ' → ${to.join('·')}'}';
    final body = kind == LaneRowKind.system || kind == LaneRowKind.merge
        ? (systemText(m, app.accounts, t) ?? credRouteBody(m, m.body))
        : renderMentions(m.body, app.accounts, t.mentionUnknown);
    final (Color bg, Color fg) = switch (kind) {
      // 데스크톱의 위임 보라(lane 토큰)는 모바일 토큰에 없다 — 에이전트 청록 면으로 가른다.
      LaneRowKind.delegation => (k.surfaceAgent, k.fgAgent),
      LaneRowKind.report || LaneRowKind.merge => (k.successSurface, k.success),
      LaneRowKind.progress => (k.stateActiveSurface, k.stateActive),
      _ => (k.surfaceSunken, k.fgMuted),
    };
    final gray = bg == k.surfaceSunken;
    return Semantics(
      button: true,
      expanded: open,
      child: InkWell(
        key: Key('lane-log-row-${m.id}'),
        onTap: onTap,
        child: Container(
          color: open || highlighted ? k.surfaceSunken : null,
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
          child: Row(
            children: [
              Text(clockLabel(m.createdAt),
                  style: TextStyle(fontSize: 12, color: k.fgSubtle, fontFeatures: const [FontFeature.tabularFigures()])),
              const SizedBox(width: 6),
              Container(
                key: Key('lane-log-kind-${m.id}'),
                padding: const EdgeInsets.symmetric(horizontal: 4),
                decoration: BoxDecoration(
                  color: bg,
                  borderRadius: BorderRadius.circular(3),
                  // 회색 칩은 면이 바탕과 가까워(특히 다크) 안쪽 테두리 한 줄로 칩 모양을 세운다(designer #2953 nit).
                  border: gray ? Border.all(color: k.border) : null,
                ),
                child: Text(laneKindLabel(t, kind), style: TextStyle(fontSize: 11, color: fg)),
              ),
              const SizedBox(width: 6),
              ConstrainedBox(
                // 375pt 에서 「누가 → 누구」가 첫 줄 자리를 다 먹지 않게 상한을 둔다.
                constraints: const BoxConstraints(maxWidth: 120),
                child: Text(who,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(fontSize: 12, color: k.fgMuted)),
              ),
              const SizedBox(width: 6),
              Expanded(
                child: Text(firstLine(body),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(fontSize: 12, color: k.fgSubtle)),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
