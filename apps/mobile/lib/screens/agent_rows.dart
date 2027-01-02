import 'dart:async';

import 'package:flutter/material.dart';

import '../api/agent_meta.dart';
import '../api/models.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../time.dart';
import '../ui/tokens.dart';
import '../mention/render.dart';
import 'agent_exchange.dart';
import 'device_wait.dart';
import 'lane_log.dart' show laneCountsText, lanePeriodText;
import 'message_feed.dart';

/// 살아 있는 줄의 상대 시각이 멈추지 않게 1분마다 다시 그린다. 끝난 줄은 값이 바뀌지 않으므로 쓰지 않는다.
class _MinuteTicker extends StatefulWidget {
  const _MinuteTicker({required this.builder});

  final WidgetBuilder builder;

  @override
  State<_MinuteTicker> createState() => _MinuteTickerState();
}

class _MinuteTickerState extends State<_MinuteTicker> {
  late final Timer _timer;

  @override
  void initState() {
    super.initState();
    _timer = Timer.periodic(const Duration(minutes: 1), (_) => setState(() {}));
  }

  @override
  void dispose() {
    _timer.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.builder(context);
}

/// 조용할 때 한 줄·「막힌 곳이 풀렸습니다」 — 본문만 그린다(데스크톱 `ServerLineRow`). 서버가 넘긴 에이전트 이름으로 세우지만 그 에이전트가
/// 일하는 중이라는 뜻이 아니라, 이름도 도는 표시도 붙이지 않는다. 뜻은 글과 맨 앞의 기호(⏱·✓)가 말하고 색은 쓰지 않는다.
/// 「40분째」는 줄이 선 때의 값이라, 나중에 열어도 지금 일로 읽히지 않게 선 시각을 기호 바로 뒤에 적는다.
class ServerLineRow extends StatelessWidget {
  const ServerLineRow({super.key, required this.message});

  final MessageRow message;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final line = displayBody(message, context.app.accounts, unknownMention: t.mentionUnknown, unknownAccount: t.mentionUnknown, t: t);
    final mark = RegExp('^[⏱✓] ').stringMatch(line) ?? '';
    return Padding(
      key: Key('server-line-${message.id}'),
      padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter + HarkroomSize.avatar + 10, 4, HarkroomSize.gutter, 6),
      child: Text(
        '$mark${stampLabel(message.createdAt, DateTime.now())} · ${line.substring(mark.length)}',
        style: TextStyle(fontSize: 12, height: 1.35, color: context.tokens.fgMuted),
        maxLines: 3,
        overflow: TextOverflow.ellipsis,
      ),
    );
  }
}

/// 진행 줄 — **말풍선이 아니라 상태 한 줄**이다.
///
/// 진행은 수십 개가 이어진다. 말풍선으로 흘리면 채널이 진행 로그로 덮이고, 정작 사람이
/// 읽어야 할 말이 그 사이에 묻힌다. 그래서 **이어진 것을 한 줄로 접고 마지막 것만**
/// 보여 준다 — 데스크탑 `ProgressRow` 와 같은 판단이다.
///
/// 끝난 묶음은 과거로 그린다: 회전 표시 대신 회색 점, 「작업 · 5분 걸림」. 길이를 모르면 「작업 · 끝남」.
class ProgressRow extends StatelessWidget {
  const ProgressRow({super.key, required this.item, this.inRun = false});

  final FeedProgressRun item;

  /// 펼친 묶음 안의 줄 — 이름은 묶음 머리에 있고 왼쪽 선 안에 선다.
  final bool inRun;

  @override
  Widget build(BuildContext context) {
    if (item.ended) return _line(context);
    return _MinuteTicker(builder: _line);
  }

  Widget _line(BuildContext context) {
    final t = context.t;
    final app = context.app;
    final k = context.tokens;
    final run = item.run;
    final last = run.last;
    final ended = item.ended;
    final endedAt = item.endedAt;
    final String status;
    if (!ended) {
      status = '${t.agentWorking} · ${runningLabel(DateTime.now().toUtc().difference(run.first.createdAt), t)}';
    } else if (item.silentEnd || endedAt == null) {
      // 알림 줄의 시각은 턴 길이가 아니라 다음 글까지 걸린 시간이다 — 뒤에 글이 있어도 길이를 말하지 않는다.
      status = '${t.agentWorked} · ${t.agentEnded}';
    } else {
      status = '${t.agentWorked} · ${tookLabel(endedAt.difference(run.first.createdAt), t)}';
    }
    final style = TextStyle(fontSize: 12, height: 1.35, color: ended ? k.fgSubtle : k.fgMuted);
    // 개정판 3.3: 본문 열(아바타 뒤)에 맞춘 회색 한 줄 「◌ designer 일하는 중 · 2분째 — 문구」.
    // 가장 최근 줄이면 목록이 아래부터 쌓이므로 작성칸 바로 위에 선다(따로 고정하지 않는다 —
    // 뒤에 말이 오면 그 말 위, 일이 일어난 순서 자리에 남는다).
    return Padding(
      key: Key('progress-${last.id}'),
      padding: inRun
          ? const EdgeInsets.fromLTRB(12, 3, HarkroomSize.gutter, 3)
          : const EdgeInsets.fromLTRB(HarkroomSize.gutter + HarkroomSize.avatar + 10, 4, HarkroomSize.gutter, 6),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (ended)
            Padding(
              key: Key('progress-dot-${last.id}'),
              padding: const EdgeInsets.fromLTRB(3, 5, 2, 0),
              child: Container(
                width: 6,
                height: 6,
                decoration: BoxDecoration(color: k.fgSubtle, shape: BoxShape.circle),
              ),
            )
          else
            const Padding(
              padding: EdgeInsets.only(top: 2),
              child: SizedBox(width: 11, height: 11, child: CircularProgressIndicator(strokeWidth: 1.6)),
            ),
          const SizedBox(width: 6),
          Expanded(
            child: Text.rich(
              TextSpan(children: [
                if (!inRun) ...[
                  TextSpan(
                    text: app.displayNameOf(last.authorId),
                    style: TextStyle(fontWeight: FontWeight.w600, color: k.fgAgent),
                  ),
                  const TextSpan(text: ' '),
                ],
                TextSpan(text: '$status — ${renderMentions(last.body, app.accounts, t.mentionUnknown)}'),
              ]),
              style: style,
              maxLines: 2,
              overflow: TextOverflow.ellipsis,
            ),
          ),
          // 접힌 진행이 여럿이면 몇 개인지(누르면 펼치는 것은 이 줄의 일이 아니다).
          if (run.length > 1) ...[
            const SizedBox(width: 6),
            Text('${run.length}', key: Key('progress-count-${last.id}'), style: style),
          ],
        ],
      ),
    );
  }
}

/// 대기 줄 — 에이전트가 **언제 다시 볼지** 걸어 둔 예약.
///
/// 이것이 없으면 기다리는 스레드는 그냥 조용한 스레드와 구별되지 않는다. 끝난 예약은 회색 한 줄로 낮춰,
/// 살아 있는 대기와 한눈에 갈린다. 초록·강조색은 쓰지 않는다 — 끝난 대기는 나를 막지 않는다.
class WakeRow extends StatelessWidget {
  const WakeRow({super.key, required this.message, required this.wake, this.inRun = false});

  final MessageRow message;
  final WakeMeta wake;

  /// 펼친 묶음 안의 줄 — 왼쪽 선 안에 서고 두 줄까지 보인다.
  final bool inRun;

  WakeState _state(DateTime now) => wake.stateAt(now, ownerChecked: ownerCheckedWake(message));

  @override
  Widget build(BuildContext context) {
    if (_state(DateTime.now().toUtc()).isPast) return _line(context);
    return _MinuteTicker(builder: _line);
  }

  Widget _line(BuildContext context) {
    final t = context.t;
    final now = DateTime.now().toUtc();
    final state = _state(now);
    if (wake.loop case final loop?) return _loopLine(context, loop, state, now);
    if (wake.deviceWait != null) {
      return DeviceWaitRow(
        message: message,
        wake: wake,
        now: now,
        padding: inRun
            ? const EdgeInsets.fromLTRB(12, 3, HarkroomSize.gutter, 3)
            : const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter, vertical: 3),
      );
    }
    if (wake.deviceMove) {
      return DeviceLineLoader(
        messageId: message.id,
        builder: (context, read, _) => _plainLine(context, state, deviceMoveStatus(wake, read.line, t)),
      );
    }
    return _plainLine(context, state, _statusLabel(state, now, t));
  }

  Widget _plainLine(BuildContext context, WakeState state, String status) {
    final t = context.t;
    final k = context.tokens;
    final past = state.isPast;
    final raw = wake.notLinkedReason ?? wake.reason;
    final why = raw == null || raw.trim().isEmpty ? null : renderMentions(raw, context.app.accounts, t.mentionUnknown);
    final reason = wake.notLinkedReason == null ? why : [t.deviceNotLinked, ?why].join(' · ');
    final icon = switch (state) {
      WakeState.checked => Icons.check,
      WakeState.canceled => Icons.block,
      _ => Icons.schedule,
    };

    return Padding(
      key: Key('wake-${message.id}'),
      padding: inRun
          ? const EdgeInsets.fromLTRB(12, 3, HarkroomSize.gutter, 3)
          : const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter, vertical: 3),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: Icon(icon, key: Key('wake-icon-${state.name}'), size: 13, color: past ? k.fgSubtle : k.fg),
          ),
          const SizedBox(width: 7),
          Expanded(
            child: Text.rich(
              TextSpan(children: [
                TextSpan(
                  text: status,
                  style: past
                      ? TextStyle(color: k.fgMuted)
                      : TextStyle(color: k.fg, fontWeight: FontWeight.w500),
                ),
                if (reason != null) TextSpan(text: ' — $reason'),
              ]),
              style: TextStyle(fontSize: 12, height: 1.38, color: past ? k.fgSubtle : k.fgMuted),
              maxLines: past && !inRun ? 1 : wake.notLinkedReason == null ? 2 : 4,
              overflow: TextOverflow.ellipsis,
            ),
          ),
        ],
      ),
    );
  }

  /// 목적 확인 줄(`wake.loop`) — 서버가 목적을 다시 알리려고 세운 줄은 **회차와 시각만** 한 줄로 말한다.
  ///
  /// 서버 사유(「서버가 목적을 다시 알림(회차 3/20) — 목적: harkroom://message/… 「제목」 · … message.report 나 objective
  /// "done", …」)는 에이전트에게 하는 지시문이라 사람에게는 소음이다. 좁은 폰에서는 그 지시문이 두 줄을 다 차지해
  /// 상태(언제 다시 부르나)가 보이지 않았다(s211). 데스크톱 `WakeRow` 의 🔁 줄과 같은 말을 쓰고, 사유는 그리지 않는다.
  /// 시계 대신 🔁(autorenew) 를 쓰는 것은 에이전트가 건 예약과 서버가 다시 부르는 줄을 가르려는 것이다.
  Widget _loopLine(BuildContext context, WakeLoop loop, WakeState state, DateTime now) {
    final t = context.t;
    final k = context.tokens;
    final past = state.isPast;
    String at(String template, DateTime when) => template.replaceFirst('{when}', stampLabel(when, now));
    final checked = state == WakeState.checked;
    final phase = switch (state) {
      WakeState.checked => wake.checkedAt == null ? t.wakeStatusCheckedNoTime : at(t.wakeStatusChecked, wake.checkedAt!),
      WakeState.fired => at(t.wakeLoopFiredAt, wake.firedAt!),
      WakeState.canceled => t.wakeLoopCanceled,
      _ => at(t.wakeLoopAgainAt, wake.wakeAt),
    };
    final pending = !checked && state != WakeState.fired && state != WakeState.canceled;
    // 첫 회차는 견줄 지난 회차가 없다. ✅ 줄은 문구가 이미 「새로 없음」이다.
    final chips = [
      if (!checked && loop.round > 1) loop.changed ? t.wakeLoopChanged : t.wakeLoopQuiet,
      if (pending && loop.round >= loop.max) t.wakeLoopLast,
    ];
    final main = '${t.wakeLoopRound(loop.round, loop.max)} · $phase';

    return Padding(
      key: Key('wake-${message.id}'),
      padding: inRun
          ? const EdgeInsets.fromLTRB(12, 3, HarkroomSize.gutter, 3)
          : const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter, vertical: 3),
      child: Row(
        children: [
          Icon(
            checked ? Icons.check : Icons.autorenew,
            key: Key('wake-icon-loop-${state.name}'),
            size: 13,
            color: past ? k.fgSubtle : k.fg,
          ),
          const SizedBox(width: 7),
          Expanded(
            child: Text.rich(
              TextSpan(children: [
                TextSpan(
                  text: main,
                  style: past ? TextStyle(color: k.fgMuted) : TextStyle(color: k.fg, fontWeight: FontWeight.w500),
                ),
                if (chips.isNotEmpty) TextSpan(text: ' · ${chips.join(' · ')}'),
              ]),
              key: Key('wake-loop-${message.id}'),
              style: TextStyle(fontSize: 12, height: 1.38, color: past ? k.fgSubtle : k.fgMuted),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
          ),
        ],
      ),
    );
  }

  String _statusLabel(WakeState state, DateTime now, Strings t) {
    String at(String template, DateTime when) => template.replaceFirst('{when}', stampLabel(when, now));
    String again(String rest) => at(t.wakeStatusAgain, wake.wakeAt).replaceFirst('{rest}', rest);
    return switch (state) {
      WakeState.checked => wake.checkedAt == null ? t.wakeStatusCheckedNoTime : at(t.wakeStatusChecked, wake.checkedAt!),
      WakeState.canceled => at(t.wakeStatusCanceled, wake.wakeAt),
      WakeState.fired => at(t.wakeStatusFired, wake.firedAt!),
      WakeState.soon => again(t.timeSoon),
      WakeState.waiting => again(inLabel(wake.wakeAt, now, t)),
      WakeState.passed => at(t.wakeStatusPassed, wake.wakeAt),
    };
  }
}

/// 지난 예약·확인 묶음의 머리 줄. 누르면 원래 순서로 펼친다.
class PastRunRow extends StatelessWidget {
  const PastRunRow({super.key, required this.run, required this.open, required this.onToggle});

  final FeedPastRun run;
  final bool open;
  final VoidCallback onToggle;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final rows = run.rows;
    final name = context.app.displayNameOf(rows.first.authorId);
    final count = '${run.items.length}';
    final from = stampLabel(rows.first.createdAt, DateTime.now().toUtc());
    final to = clockLabel(rows.last.createdAt);
    final range = from.endsWith(to) ? from : '$from–$to';
    final summary = t.pastRunSummary.replaceFirst('{n}', count).replaceFirst('{range}', range);
    final label = (open ? t.pastRunCollapse : t.pastRunExpand).replaceFirst('{name}', name).replaceFirst('{n}', count);
    return Semantics(
      button: true,
      expanded: open,
      label: label,
      excludeSemantics: true,
      child: InkWell(
        key: Key('past-run-${run.key}'),
        onTap: onToggle,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter, vertical: 8),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 2),
                child: Icon(Icons.schedule, size: 13, color: k.fgSubtle),
              ),
              const SizedBox(width: 7),
              Expanded(
                child: Text.rich(
                  TextSpan(children: [
                    TextSpan(text: name, style: TextStyle(fontWeight: FontWeight.w600, color: k.fgAgent)),
                    TextSpan(text: ' $summary'),
                  ]),
                  style: TextStyle(fontSize: 12, height: 1.38, color: k.fgSubtle),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              const SizedBox(width: 7),
              Icon(open ? Icons.expand_more : Icons.chevron_right, size: 15, color: k.fgSubtle),
            ],
          ),
        ),
      ),
    );
  }
}

/// 완료 보고.
///
/// **강조색을 쓰지 않는다.** 읽히는 말이지 막는 말이 아니다 — 보고에 강조를 주면
/// "내 차례"(`ask`)라는 신호가 그만큼 흐려진다.
class ReportCard extends StatelessWidget {
  const ReportCard({super.key, required this.message, required this.report});

  final MessageRow message;
  final ReportMeta report;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final theme = Theme.of(context);

    return Card(
      key: Key('report-${message.id}'),
      // 메시지 줄 **안에** 덧붙는다(본문·이름은 줄이 그린다) — 바깥 여백이 없다.
      margin: EdgeInsets.zero,
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Icon(Icons.check_circle_outline, size: 16, color: theme.colorScheme.outline),
                const SizedBox(width: 6),
                Text(t.reportTitle, style: theme.textTheme.labelMedium),
                const Spacer(),
                if (report.duration != null)
                  Text(tookLabel(report.duration!, t), style: theme.textTheme.labelSmall),
              ],
            ),
            _Section(title: t.reportChecks, items: report.checks),
            _Section(title: t.reportFiles, items: report.files),
            // 남은 것은 **숨기지 않는다** — 숨기면 끝난 것처럼 보인다.
            _Section(title: t.reportRemaining, items: report.remaining),
            if (report.next.isNotEmpty) ...[
              const SizedBox(height: 8),
              Text(t.reportNext, style: theme.textTheme.labelSmall),
              const SizedBox(height: 4),
              Wrap(
                spacing: 6,
                children: [
                  for (final n in report.next)
                    ActionChip(
                      key: Key('report-next-${message.id}-${n.id}'),
                      label: Text(n.label),
                      // 누르면 **새 부탁을 그대로 올린다.** 사람이 다시 타이핑하지 않는
                      // 것이 이 어휘의 존재 이유다.
                      onPressed: () => context.app.send(message.channelId, n.label,
                          threadRootId: message.threadRootId ?? message.id),
                    ),
                ],
              ),
            ],
          ],
        ),
      ),
    );
  }
}

/// 실패. **`retryable` 이 사람이 할 일을 가른다.**
class FailureCard extends StatelessWidget {
  const FailureCard({super.key, required this.message, required this.failure});

  final MessageRow message;
  final FailureMeta failure;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final theme = Theme.of(context);

    // 사람이 멈춘 것은 고장이 아니다 — 회색 카드에 「멈춤」 한 줄. 까닭은 바로 위 본문이 말한다(데스크톱과 같다).
    if (failure.stopped) {
      return Card(
        key: Key('failure-${message.id}'),
        margin: EdgeInsets.zero,
        color: theme.colorScheme.surfaceContainerHighest,
        child: Padding(
          padding: const EdgeInsets.all(12),
          child: Row(
            children: [
              Icon(Icons.stop_circle_outlined, size: 16, color: theme.colorScheme.onSurfaceVariant),
              const SizedBox(width: 6),
              Text(t.threadStatusStopped, style: theme.textTheme.labelMedium),
            ],
          ),
        ),
      );
    }

    return Card(
      key: Key('failure-${message.id}'),
      margin: EdgeInsets.zero,
      color: theme.colorScheme.errorContainer,
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Icon(Icons.error_outline, size: 16, color: theme.colorScheme.error),
                const SizedBox(width: 6),
                Text(t.failureTitle, style: theme.textTheme.labelMedium),
                const Spacer(),
                Text(
                  failure.retryable ? t.failureRetryable : t.failureNeedsHand,
                  style: theme.textTheme.labelSmall,
                ),
              ],
            ),
            // 본문은 줄이 위에 그린다. `what` 이 본문과 같으면 **두 번 그리지 않는다.**
            if (failure.what != null && failure.what!.trim() != message.body.trim()) ...[
              const SizedBox(height: 8),
              Text(failure.what!),
            ],
            if (failure.reason != null) ...[
              const SizedBox(height: 4),
              Text(failure.reason!, style: theme.textTheme.bodySmall),
            ],
          ],
        ),
      ),
    );
  }
}

class _Section extends StatelessWidget {
  const _Section({required this.title, required this.items});

  final String title;
  final List<String> items;

  @override
  Widget build(BuildContext context) {
    if (items.isEmpty) return const SizedBox.shrink();
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.only(top: 8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(title, style: theme.textTheme.labelSmall),
          const SizedBox(height: 2),
          for (final item in items)
            Padding(
              padding: const EdgeInsets.only(left: 4, top: 1),
              child: Text('· $item', style: theme.textTheme.bodySmall),
            ),
        ],
      ),
    );
  }
}

/// 접힌 에이전트 주고받기 한 줄 — 「forge ↔ codex · 끝냈다 테스트 통과 · 3번 주고받음」.
///
/// 데스크톱 `AgentExchange` 의 접힌 줄과 같은 말을 같은 순서로 싣는다: 참여자 → 결론(없으면
/// 마지막 말 한 줄) → 횟수. **줄 전체가 손잡이다**(데스크톱과 같다 — 「펼치기」 글자를 두지 않는다).
/// 펼친 상태에서는 머리 줄 「forge ↔ codex · 접기」가 되고, 펼친 줄들은 부르는 쪽이 아래에 세운다.
class ExchangeRow extends StatelessWidget {
  const ExchangeRow({
    super.key,
    required this.exchange,
    required this.open,
    required this.onToggle,
    this.viewAll = false,
  });

  final FoldExchange exchange;
  final bool open;
  final VoidCallback onToggle;

  /// 머리 「전체」 보기(CL-6b) — 펼친 채로 서고, 접기는 머리 스위치 몫이라 이 줄은 누를 수 없는 머리말이다.
  final bool viewAll;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    final k = context.tokens;
    final messages = exchange.messages;
    final lane = exchange.lane;
    // 칸 접힘(CL-6)은 데스크톱 띠와 같다: 「작업 로그 N줄 · 참여자(말 많은 순, 쉼표)」, 횟수는 싣지 않는다.
    final names = lane
        ? laneParticipants(messages).map(app.displayNameOf).join(', ')
        : exchangeParticipants(messages).map(app.displayNameOf).join(' ↔ ');
    final speech = messages.where(isExchangeSpeech).length;
    final lines = exchange.items.length;
    final leads = [
      for (final it in exchange.items)
        switch (it) {
          FoldMessage(:final message) => message,
          FoldProgress(messages: final ms) => ms.first,
          FoldExchange(:final rows) => rows.first,
        },
    ];
    // 긴 작업 로그 구간(≥ 50줄)은 참여자·마지막 말 대신 기간과 종류별 수(designer n2, 데스크톱 D2).
    // 접혔을 때도 펼쳤을 때도 같은 글이다 — 펼쳐 훑는 동안 전체 규모가 머리에 남게.
    final longSummary = lane && lines >= laneHourGroupMin && leads.isNotEmpty
        ? '${lanePeriodText(t, leads.first.createdAt, messages.isEmpty ? leads.last.createdAt : messages.last.createdAt)}'
            '${laneCountsText(t, leads)}'
        : null;
    // 시각은 **마지막 말**의 것이다(뒤에 붙은 예약 줄이 「마지막」을 끌고 가지 않게, 데스크톱과 같다).
    final lastSpeech = messages.lastWhere(isExchangeSpeech, orElse: () => messages.last);

    final List<InlineSpan> rest;
    if (open) {
      rest = [
        if (longSummary != null) TextSpan(text: ' · $longSummary', style: TextStyle(color: k.fgMuted)),
        if (!viewAll) TextSpan(text: ' · ${t.exchangeCollapse}', style: TextStyle(color: k.fgSubtle)),
      ];
    } else if (longSummary != null) {
      rest = [TextSpan(text: ' · $longSummary', style: TextStyle(color: k.fgMuted))];
    } else {
      final conclusion = exchangeConclusion(messages);
      final last = conclusion == null
          ? exchangeLastLine(messages, (m) => renderMentions(m.body, app.accounts, t.mentionUnknown))
          : null;
      rest = [
        if (conclusion != null) ...[
          TextSpan(
            text: ' · ${conclusion.source == ExchangeConclusionSource.ask ? t.exchangeDecided : t.exchangeFinished} ',
            style: TextStyle(color: k.fgSubtle),
          ),
          TextSpan(text: conclusion.text, style: TextStyle(color: k.fgMuted)),
        ] else if (last != null) ...[
          TextSpan(text: ' · ${app.displayNameOf(last.authorId)}: ', style: TextStyle(color: k.fgSubtle)),
          TextSpan(
            text: last.text ?? t.exchangeAttachments(last.attachments ?? 0),
            style: TextStyle(color: k.fgMuted),
          ),
        ],
      ];
    }
    final base = TextStyle(fontSize: 12, height: 1.35, color: k.fgAgent);

    return Semantics(
      button: true,
      expanded: open,
      child: InkWell(
        key: Key('exchange-${exchange.rows.first.id}'),
        onTap: viewAll ? null : onToggle,
        child: Padding(
          // 본문 열(아바타 뒤)에 맞춘다 — 진행 줄(`ProgressRow`)과 같은 들여쓰기.
          padding: const EdgeInsets.fromLTRB(
              HarkroomSize.gutter + HarkroomSize.avatar + 10, 8, HarkroomSize.gutter, 8),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 5),
                child: Container(
                  width: 6,
                  height: 6,
                  decoration: BoxDecoration(color: k.borderAgent, borderRadius: BorderRadius.circular(1.5)),
                ),
              ),
              const SizedBox(width: 6),
              Expanded(
                child: Text.rich(
                  TextSpan(
                    style: base,
                    children: [
                      // 구분점은 **뒤가 아니라 앞에** 붙인다(designer B 2) — 긴 띠(요약이 ` · ` 로 시작)에서
                      // 칩 뒤 구분점과 겹쳐 두 번 찍히거나 라벨과 칩이 붙지 않게.
                      if (lane)
                        TextSpan(text: t.laneWorkLog(lines), style: const TextStyle(fontWeight: FontWeight.w600)),
                      if (lane && !open)
                        for (final chip in _bandChipTexts(t, exchange.rows))
                          TextSpan(text: ' · $chip', style: TextStyle(color: k.fgMuted)),
                      if (longSummary == null)
                        TextSpan(text: '${lane ? ' · ' : ''}$names', style: TextStyle(fontWeight: lane ? null : FontWeight.w600)),
                      ...rest,
                    ],
                  ),
                  key: Key('exchange-line-${exchange.rows.first.id}'),
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              // 횟수는 **말줄임 밖** 줄 끝에 따로 선다(designer d1) — 미리보기와 한 글에 두면 마지막 말이 길 때
              // 말줄임이 횟수까지 잘랐다. 데스크톱 접힌 줄의 `truncate` + `shrink-0` 과 같은 꼴이다.
              if (!open && !lane)
                Text(
                  ' · ${t.exchangeCount(speech)}',
                  key: Key('exchange-count-${exchange.rows.first.id}'),
                  style: base.copyWith(color: k.fgSubtle),
                  maxLines: 1,
                  softWrap: false,
                ),
              // 칸 띠는 횟수 대신 **마지막 시각**을 줄 끝에 흐리게(designer n1) — 「지금 도는지 오래된 건지」.
              // 긴 구간은 기간이 이미 끝 시각을 말하므로 싣지 않는다(데스크톱과 같다).
              if (!open && lane && longSummary == null)
                Text(
                  ' · ${t.exchangeLast.replaceFirst('{time}', dayOrClockLabel(lastSpeech.createdAt, DateTime.now()))}',
                  key: Key('exchange-last-${exchange.rows.first.id}'),
                  style: base.copyWith(color: k.fgSubtle),
                  maxLines: 1,
                  softWrap: false,
                ),
              if (!viewAll) Icon(open ? Icons.expand_less : Icons.expand_more, size: 16, color: k.fgSubtle),
            ],
          ),
        ),
      ),
    );
  }
}

/// s127 — 접힌 작업 로그 띠의 칩 글(0인 것은 뺀다).
List<String> _bandChipTexts(Strings t, Iterable<MessageRow> rows) {
  final c = bandChips(rows);
  return [
    if (c.previews > 0) t.bandChipPreviews(c.previews),
    if (c.merges > 0) t.bandChipMerges(c.merges),
    if (c.cards > 0) t.bandChipCards(c.cards),
  ];
}
