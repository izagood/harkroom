import 'package:flutter/material.dart';

import '../api/key_usage.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../ui/tokens.dart';

/// 「오늘 14:02」 · 「12/30 09:12」. 한국 시간이다.
String keyUsedLabel(DateTime at, DateTime now, Strings t) {
  final a = seoulTime(at);
  return a.date == seoulTime(now).date ? t.keyUsageToday(a.clock) : '${a.date} ${a.clock}';
}

/// 기간 아래 한 줄. 첫 기록이 기간의 첫날보다 늦을 때만 그 날을 말한다.
String keyPeriodLine(KeyUsage u, Strings t) => switch (u.firstRecord) {
      final day? => t.keyUsageFirstRecord(dayLabel(day)),
      null when u.days == 1 => t.keyUsageSinceToday(dayLabel(u.from)),
      null => t.keyUsageRange(dayLabel(u.from)),
    };

/// 목록 안에서 서로 다른 키 이름. 회사 키는 회사 이름, 직접 정한 주소는 그 호스트이고 같은 제목이 둘 이상일 때만 이름표를 붙인다.
List<String> keyTitles(List<ExecKey> keys, Strings t) {
  String plain(ExecKey k) => switch (k.provider) {
        'anthropic' => t.keyUsageTitleProvider('Anthropic'),
        'openai' => t.keyUsageTitleProvider('OpenAI'),
        'xai' => t.keyUsageTitleProvider('xAI'),
        _ => k.host == null ? k.name : t.keyUsageTitleHost(k.host!),
      };
  final names = keys.map(plain).toList();
  return [
    for (final (i, k) in keys.indexed)
      names.where((n) => n == names[i]).length > 1 ? '${names[i]} · ${k.tag}' : names[i],
  ];
}

/// 지운 키의 이름 자리 — 서버에 이름이 없어 마지막으로 쓴 날로 부른다. 같은 날이 겹치는 줄에만 시각을 붙인다.
List<String> deletedKeyTitles(List<KeyUsageRow> rows, Strings t) {
  final at = [for (final k in rows) k.lastUsedAt == null ? null : seoulTime(k.lastUsedAt!)];
  return [
    for (final a in at)
      if (a == null)
        t.keyUsageDeleted
      else if (at.where((x) => x?.date == a.date).length > 1)
        t.keyUsageDeletedTitleTime(a.date, a.clock)
      else
        t.keyUsageDeletedTitle(a.date),
  ];
}

/// 「API 키 사용량」(시안 v2 ③) — 구독 목록이나 구독 안내 아래에 이어진다. 키 하나가 카드 하나, 펼치면 모델마다 한 줄이다.
///
/// 기능이 없거나 꺼진 서버, 키도 지운 키의 기록도 없는 사람에게는 아무것도 그리지 않는다. 못 읽은 수는 0 으로 적지 않고 비운다.
class KeyUsageSection extends StatefulWidget {
  const KeyUsageSection({super.key});

  @override
  State<KeyUsageSection> createState() => _KeyUsageSectionState();
}

class _KeyUsageSectionState extends State<KeyUsageSection> {
  bool _allDeleted = false;

  @override
  Widget build(BuildContext context) {
    final app = context.app;
    final held = app.keyUsage;
    if (!held.visible) return const SizedBox.shrink();
    final t = context.t;
    final k = context.tokens;
    final usage = held.usage;
    final muted = TextStyle(fontSize: HarkroomType.meta, height: 1.4, color: k.fgMuted);
    final titles = keyTitles(held.keys, t);
    final gone = usage?.deleted ?? const <KeyUsageRow>[];
    final goneTitles = deletedKeyTitles(gone, t);
    final rest = _allDeleted ? 0 : gone.length - keyUsageDeletedShown;
    // 첫 읽기가 실패해 띠가 선 채로 다시 읽을 때도 읽는 중이라고 말한다.
    final loading = usage == null && (!held.failed || app.keyUsageReading);

    return Padding(
      key: const Key('key-usage'),
      padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 22, HarkroomSize.gutter, 0),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // 묶음을 나누지 않으면 화면 낭독기가 맨 아래 줄과 카드의 글까지 제목과 한 덩어리로 먼저 읽는다.
          Semantics(
            container: true,
            header: true,
            child: Text(t.keyUsageTitle,
                style: TextStyle(fontSize: HarkroomType.name, fontWeight: FontWeight.w600, color: k.fg)),
          ),
          const SizedBox(height: 2),
          Semantics(
            container: true,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(t.keyUsageSeparate, style: TextStyle(fontSize: 13, height: 1.45, color: k.fg)),
                Text(t.keyUsageScope, style: muted),
              ],
            ),
          ),
          const SizedBox(height: 10),
          Semantics(
            container: true,
            label: t.keyUsagePeriod,
            child: SegmentedButton<int>(
              key: const Key('key-usage-period'),
              // 고른 기간은 색만이 아니라 ✓ 로도 보인다. 기본 아이콘은 자리를 넓게 써서 폭 320 의 영어에서 「7 days」가 두 줄로 꺾인다.
              showSelectedIcon: false,
              segments: [
                for (final d in keyUsageDays)
                  ButtonSegment(value: d, label: _periodLabel(d, app.keyUsagePeriod == d, t)),
              ],
              selected: {app.keyUsagePeriod},
              onSelectionChanged: (s) => app.setKeyUsagePeriod(s.first),
            ),
          ),
          const SizedBox(height: 4),
          // 읽는 중은 칸 전체에 하나 — 키마다 두면 화면 낭독기가 같은 말을 키 수만큼 읽는다.
          Semantics(
            container: true,
            liveRegion: loading,
            child: Text(
              usage != null ? keyPeriodLine(usage, t) : (loading ? t.keyUsageLoading : ''),
              key: const Key('key-usage-range'),
              style: muted,
            ),
          ),
          const SizedBox(height: 8),
          if (held.failed) _Failed(onRetry: app.keyUsageReading ? null : app.retryKeyUsage),
          for (final (i, key) in held.keys.indexed)
            _KeyCard(
              key: Key('key-usage-${key.id}'),
              title: titles[i],
              tag: t.keyUsageTag,
              row: usage?.rowOf(key.id),
              loading: loading,
              now: usage?.now,
              users: [for (final id in key.agentIds) app.displayNameOf(id)],
            ),
          for (final (i, row) in gone.take(rest > 0 ? keyUsageDeletedShown : gone.length).indexed)
            _KeyCard(
              key: Key('key-usage-deleted-${row.credentialId}'),
              title: goneTitles[i],
              tag: '– ${t.keyUsageDeleted}',
              sub: _topModel(row, t),
              row: row,
              loading: false,
              now: usage!.now,
              deleted: true,
            ),
          if (rest > 0)
            Align(
              alignment: AlignmentDirectional.centerStart,
              child: TextButton(
                key: const Key('key-usage-more-deleted'),
                onPressed: () => setState(() => _allDeleted = true),
                child: Text(t.keyUsageMoreDeleted(rest)),
              ),
            ),
          if (usage != null && held.keys.isEmpty && gone.isEmpty && !held.failed)
            Padding(
              padding: const EdgeInsets.only(bottom: 10),
              child: Semantics(
                container: true,
                child: Text(t.keyUsageNone, key: const Key('key-usage-empty'), style: muted),
              ),
            ),
          Semantics(
            container: true,
            child: Text(t.keyUsageRetention, key: const Key('key-usage-foot'), style: muted),
          ),
        ],
      ),
    );
  }

  static Widget _periodLabel(int days, bool selected, Strings t) {
    final name = switch (days) { 1 => t.keyUsageDaysToday, 7 => t.keyUsageDaysWeek, _ => t.keyUsageDaysMonth };
    return Text(selected ? '✓ $name' : name, semanticsLabel: name);
  }

  static String? _topModel(KeyUsageRow row, Strings t) {
    if (row.models.isEmpty) return null;
    final model = row.models.first.model ?? t.keyUsageUnknownModel;
    return row.models.length > 1 ? t.keyUsageTopModel(model, row.models.length - 1) : model;
  }
}

class _Failed extends StatelessWidget {
  const _Failed({required this.onRetry});

  /// 비면 읽는 중이라 단추를 끈다.
  final VoidCallback? onRetry;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    return Semantics(
      liveRegion: true,
      container: true,
      child: Container(
        key: const Key('key-usage-failed'),
        margin: const EdgeInsets.only(bottom: 10),
        padding: const EdgeInsets.fromLTRB(10, 4, 4, 4),
        decoration: BoxDecoration(
          color: k.warningSurface,
          border: Border.all(color: k.warningBorder),
          borderRadius: BorderRadius.circular(HarkroomRadius.row),
        ),
        child: Row(
          children: [
            Icon(Icons.close, size: 14, color: k.warning),
            const SizedBox(width: 6),
            Expanded(
              child: Text(t.keyUsageLoadFailed,
                  style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: k.warning)),
            ),
            TextButton(
              key: const Key('key-usage-retry'),
              onPressed: onRetry,
              style: TextButton.styleFrom(foregroundColor: k.warning),
              child: Text(t.commonRetry, semanticsLabel: '${t.keyUsageTitle} — ${t.commonRetry}'),
            ),
          ],
        ),
      ),
    );
  }
}

/// 키 하나. [row] 가 없으면(아직 못 읽었거나 목록에 막 들어온 키) 수 자리를 비운다.
class _KeyCard extends StatefulWidget {
  const _KeyCard({
    super.key,
    required this.title,
    required this.tag,
    required this.row,
    required this.loading,
    required this.now,
    this.users = const [],
    this.sub,
    this.deleted = false,
  });

  final String title;
  final String tag;

  /// 접었을 때만 이름 아래에 서는 흐린 한 줄.
  final String? sub;
  final KeyUsageRow? row;
  final bool loading;
  final DateTime? now;
  final List<String> users;
  final bool deleted;

  @override
  State<_KeyCard> createState() => _KeyCardState();
}

class _KeyCardState extends State<_KeyCard> {
  bool _open = false;
  bool _all = false;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final row = widget.row;
    final models = row?.models ?? const <ModelUsage>[];
    final missed = row?.turnsWithoutTokens ?? 0;
    final onlyMissed = models.isEmpty && missed > 0;
    // 펼쳐도 나올 것이 없는 줄에는 화살표를 두지 않는다. 쓰는 에이전트는 수를 못 읽었어도 안다.
    final canOpen = models.isNotEmpty || widget.users.isNotEmpty;
    final open = _open && canOpen;
    final muted = TextStyle(fontSize: HarkroomType.meta, height: 1.4, color: k.fgMuted);
    final rest = _all ? 0 : models.length - keyUsageModelsShown;

    final head = Padding(
      padding: const EdgeInsets.fromLTRB(12, 10, 12, 10),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(
                width: 22,
                height: 22,
                child: canOpen
                    ? Align(alignment: Alignment.centerLeft, child: Icon(open ? Icons.expand_more : Icons.chevron_right, size: 18, color: k.fgMuted))
                    : null,
              ),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Wrap(
                      spacing: 6,
                      runSpacing: 2,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        Text(widget.title,
                            style: TextStyle(fontSize: HarkroomType.body, fontWeight: FontWeight.w600, color: k.fg)),
                        DecoratedBox(
                          decoration: BoxDecoration(
                            color: k.surfaceSunken,
                            borderRadius: BorderRadius.circular(HarkroomRadius.sm),
                          ),
                          child: Padding(
                            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
                            child: Text(widget.tag, style: muted.copyWith(fontWeight: FontWeight.w600)),
                          ),
                        ),
                      ],
                    ),
                    if (widget.sub != null && !open)
                      Text(widget.sub!, key: const Key('key-usage-top-model'), style: muted),
                  ],
                ),
              ),
            ],
          ),
          const SizedBox(height: 6),
          if (row == null)
            SizedBox(
              height: 18,
              child: widget.loading
                  ? Center(
                      child: Container(
                        height: 10,
                        decoration: BoxDecoration(color: k.border, borderRadius: BorderRadius.circular(6)),
                      ),
                    )
                  : null,
            )
          else ...[
            if (models.isNotEmpty)
              _Numbers(tokens: row.total, strong: true)
            else if (onlyMissed) ...[
              Text('? ${t.keyUsageOnlyMissed(missed)}',
                  semanticsLabel: t.keyUsageOnlyMissed(missed),
                  key: const Key('key-usage-missed'),
                  style: muted.copyWith(color: k.fg)),
              Text(t.keyUsageOnlyMissedNote, style: muted),
            ] else
              Text(t.keyUsageNone, key: const Key('key-usage-none'), style: muted),
            _LastUsed(at: row.lastUsedAt, now: widget.now!),
            if (missed > 0 && !onlyMissed && !open)
              Padding(
                padding: const EdgeInsets.only(top: 4),
                child: Text('? ${t.keyUsageMissed(missed)}',
                    semanticsLabel: t.keyUsageMissed(missed),
                    key: const Key('key-usage-missed'),
                    style: muted.copyWith(color: k.fg)),
              ),
          ],
        ],
      ),
    );

    Widget foot(List<Widget> children, {Key? key}) => Semantics(
          key: key,
          container: true,
          child: Container(
            decoration: BoxDecoration(border: Border(top: BorderSide(color: k.border))),
            padding: const EdgeInsets.fromLTRB(34, 8, 12, 8),
            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: children),
          ),
        );

    return Padding(
      padding: const EdgeInsets.only(bottom: 10),
      child: CustomPaint(
        foregroundPainter: _CardBorder(color: widget.deleted ? k.fgSubtle : k.border, dashed: widget.deleted),
        child: Material(
          color: k.surfaceRaised,
          borderRadius: BorderRadius.circular(HarkroomRadius.card),
          clipBehavior: Clip.antiAlias,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (canOpen)
                Semantics(
                  container: true,
                  button: true,
                  expanded: open,
                  onTapHint: open ? t.usageCollapse(widget.title) : t.usageExpand(widget.title),
                  child: InkWell(onTap: () => setState(() => _open = !_open), child: head),
                )
              else
                MergeSemantics(child: head),
              if (open) ...[
                for (final m in models.take(rest > 0 ? keyUsageModelsShown : models.length))
                  _ModelLine(usage: m, now: widget.now!),
                if (rest > 0)
                  foot([
                    TextButton(
                      key: const Key('key-usage-more-models'),
                      onPressed: () => setState(() => _all = true),
                      child: Text(t.keyUsageMoreModels(rest)),
                    ),
                  ]),
                if (missed > 0 && !onlyMissed)
                  foot([
                    Text('? ${t.keyUsageMissed(missed)}',
                        semanticsLabel: t.keyUsageMissed(missed),
                        style: muted.copyWith(color: k.fg, fontWeight: FontWeight.w600)),
                    Text(t.keyUsageMissedNote, style: muted),
                  ], key: const Key('key-usage-missed')),
                if (widget.users.isNotEmpty) foot([Text(t.keyUsageUsedBy(widget.users.join(', ')), style: muted)]),
                if (widget.deleted) foot([Text(t.keyUsageDeletedNote, style: muted)]),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

class _ModelLine extends StatelessWidget {
  const _ModelLine({required this.usage, required this.now});

  final ModelUsage usage;
  final DateTime now;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final muted = TextStyle(fontSize: HarkroomType.meta, height: 1.4, color: k.fgMuted);
    return Container(
      key: Key('key-usage-model-${usage.model ?? '?'}'),
      decoration: BoxDecoration(color: k.surfaceSunken, border: Border(top: BorderSide(color: k.border))),
      padding: const EdgeInsets.fromLTRB(18, 8, 12, 8),
      child: MergeSemantics(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // 긴 이름은 자르지 않고 줄을 바꾼다 — 끝부분만 다른 모델이 많다.
            Text.rich(TextSpan(children: [
              TextSpan(
                text: usage.model ?? t.keyUsageUnknownModel,
                style: TextStyle(
                  fontSize: 13,
                  color: usage.model == null ? k.fgMuted : k.fg,
                  fontFamily: usage.model == null ? null : 'Menlo',
                  fontFamilyFallback: usage.model == null ? null : const ['Courier'],
                ),
              ),
              TextSpan(text: '  ${t.keyUsageTurns(usage.turns)}', style: muted),
            ])),
            const SizedBox(height: 4),
            _Numbers(tokens: usage.tokens, strong: false),
            _LastUsed(at: usage.lastUsedAt, now: now),
          ],
        ),
      ),
    );
  }
}

/// 네 칸 — 이름표가 수 위에 붙는다. 더한 「총 토큰」은 두지 않는다: 거의 캐시 읽기만 남는다. 줄이지 않은 수는 길게 누르면 나온다.
class _Numbers extends StatelessWidget {
  const _Numbers({required this.tokens, required this.strong});

  final TokenCounts tokens;
  final bool strong;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final korean = t.localeCode == 'ko';
    Widget cell(String label, int n, {bool cache = false, String? hint}) {
      final full = t.keyUsageTokens(groupedCount(n));
      return Tooltip(
        message: hint == null ? full : '$full\n$hint',
        excludeFromSemantics: true,
        child: Semantics(
          label: '$label $full',
          excludeSemantics: true,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(label, style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted)),
              Text(
                shortCount(n, korean: korean),
                style: TextStyle(
                  fontSize: strong ? 15 : 14,
                  fontWeight: cache ? FontWeight.w400 : (strong ? FontWeight.w600 : FontWeight.w500),
                  color: cache ? k.fgMuted : k.fg,
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            ],
          ),
        ),
      );
    }

    final cells = [
      cell(t.keyUsageInput, tokens.input, hint: t.keyUsageInputHint),
      cell(t.keyUsageOutput, tokens.output),
      cell(t.keyUsageCacheRead, tokens.cacheRead, cache: true),
      cell(t.keyUsageCacheWrite, tokens.cacheWrite, cache: true),
    ];
    return LayoutBuilder(builder: (context, box) {
      // 좁거나 글자를 키웠으면 두 칸씩 두 줄로 나눈다.
      final columns = box.maxWidth / MediaQuery.textScalerOf(context).scale(1) < 322 ? 2 : 4;
      const gap = 8.0;
      return Wrap(
        spacing: gap,
        runSpacing: 4,
        children: [
          for (final c in cells) SizedBox(width: (box.maxWidth - gap * (columns - 1)) / columns - 0.01, child: c),
        ],
      );
    });
  }
}

/// 비어 있으면 줄을 두지 않는다 — 90일보다 전에 썼을 수 있어 「쓴 적 없음」이라고 할 수 없다.
class _LastUsed extends StatelessWidget {
  const _LastUsed({required this.at, required this.now});

  final DateTime? at;
  final DateTime now;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    if (at == null) return const SizedBox.shrink();
    return Padding(
      padding: const EdgeInsets.only(top: 3),
      child: Text('${t.keyUsageLastUsed} ${keyUsedLabel(at!, now, t)}',
          key: const Key('key-usage-last'),
          style: TextStyle(fontSize: HarkroomType.meta, color: context.tokens.fgMuted)),
    );
  }
}

/// 지운 키의 카드는 점선이다 — 색을 가리지 못해도 쓰는 키와 갈린다.
class _CardBorder extends CustomPainter {
  const _CardBorder({required this.color, required this.dashed});

  final Color color;
  final bool dashed;

  @override
  void paint(Canvas canvas, Size size) {
    final shape = RRect.fromRectAndRadius(Offset.zero & size, const Radius.circular(HarkroomRadius.card)).deflate(0.5);
    final line = Paint()
      ..style = PaintingStyle.stroke
      ..color = color;
    if (!dashed) return canvas.drawRRect(shape, line);
    for (final metric in (Path()..addRRect(shape)).computeMetrics()) {
      for (var at = 0.0; at < metric.length; at += 7) {
        canvas.drawPath(metric.extractPath(at, at + 4), line);
      }
    }
  }

  @override
  bool shouldRepaint(_CardBorder old) => old.color != color || old.dashed != dashed;
}
