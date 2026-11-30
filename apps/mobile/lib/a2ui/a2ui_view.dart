/// 메시지 `ui` 그림(harkroom A2UI 카탈로그 v1: Column·Text·Table·Stat)을 앱 위젯으로 그린다.
///
/// 그리기 전에 [checkUi] 로 다시 본다. 어느 단계에서든 틀리거나, 그리다가 예외가 나면 **그림 자리 하나가
/// 점선 상자 한 줄**이 된다 — 반쯤 그린 그림도, 원문 JSON 도, 빨간색도 없다. 본문은 그대로 남는다.
///
/// ## a2ui_flutter 와의 관계
///
/// `a2ui_flutter 0.5.0` 은 pubspec 에 정확히 고정돼 있다. 그 판의 표면(`A2uiSurface`)은 a2ui_core 0.9 의
/// `MessageProcessor`·`SurfaceModel`·`Catalog` 를 거치는데, 이 계약(v1.0 메시지·정적 그림·자체 검증기)과
/// 맞추는 일이 이번 판에 담기지 않았다. 그래서 지금은 [HarkroomA2uiCatalog] 라는 얇은 어댑터가
/// 컴포넌트 이름 → 위젯 빌더를 쥐고, 나중에 `ComponentImplementation` 으로 옮길 자리를 한 곳에 둔다.
library;

import 'package:flutter/material.dart';

import '../i18n/i18n.dart';
import '../ui/tokens.dart';
import 'a2ui_check.dart';

typedef A2uiBuild = Widget Function(BuildContext context, Map c, Widget Function(String id) child);

/// 카탈로그 v1 의 네 컴포넌트. 이 표에 없는 이름은 검증에서 이미 거절된다.
class HarkroomA2uiCatalog {
  static final Map<String, A2uiBuild> components = {
    'Column': (context, c, child) => _A2uiColumn(c: c, child: child),
    'Text': (context, c, child) => _A2uiText(c: c),
    'Table': (context, c, child) => A2uiTable(c: c),
    'Stat': (context, c, child) => _A2uiStat(c: c),
  };
}

class A2uiView extends StatelessWidget {
  const A2uiView({super.key, required this.ui});

  final Object? ui;

  @override
  Widget build(BuildContext context) {
    final check = checkUi(ui);
    if (!check.ok) return const A2uiRejected();
    final Widget picture;
    try {
      picture = _buildTree(context, ui! as List);
    } catch (_) {
      return const A2uiRejected();
    }
    final k = context.tokens;
    return Container(
      key: const Key('a2ui-card'),
      width: double.infinity,
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: k.surfaceRaised,
        border: Border.all(color: k.border),
        borderRadius: BorderRadius.circular(8),
      ),
      child: picture,
    );
  }

  Widget _buildTree(BuildContext context, List ui) {
    final comps = ((ui[1] as Map)['updateComponents'] as Map)['components'] as List;
    final byId = {for (final c in comps.cast<Map>()) c['id'] as String: c};
    Widget build(String id) {
      final c = byId[id]!;
      final f = HarkroomA2uiCatalog.components[c['component']]!;
      return Builder(builder: (ctx) => f(ctx, c, build));
    }

    return A2uiScope(components: byId, child: build(a2uiRootId));
  }
}

class A2uiRejected extends StatelessWidget {
  const A2uiRejected({super.key});

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return CustomPaint(
      key: const Key('a2ui-rejected'),
      painter: _DashedBorder(k.border),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
        child: Text(context.t.a2uiRejected,
            maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(color: k.fgMuted, fontSize: 13)),
      ),
    );
  }
}

class _DashedBorder extends CustomPainter {
  _DashedBorder(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final paint = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1;
    final path = Path()..addRRect(RRect.fromRectAndRadius(Offset.zero & size, const Radius.circular(8)));
    for (final m in path.computeMetrics()) {
      for (var d = 0.0; d < m.length; d += 7) {
        canvas.drawPath(m.extractPath(d, d + 4), paint);
      }
    }
  }

  @override
  bool shouldRepaint(_DashedBorder old) => old.color != color;
}

class _A2uiColumn extends StatelessWidget {
  const _A2uiColumn({required this.c, required this.child});
  final Map c;
  final Widget Function(String id) child;

  @override
  Widget build(BuildContext context) {
    final ids = (c['children'] as List).cast<String>();
    final comps = A2uiScope.byId(context);
    final out = <Widget>[];
    var i = 0;
    while (i < ids.length) {
      // 잇달아 선 Stat 형제는 두 칸 타일로 묶는다(디자인 5).
      if (comps[ids[i]]?['component'] == 'Stat') {
        final run = <String>[];
        while (i < ids.length && comps[ids[i]]?['component'] == 'Stat') {
          run.add(ids[i++]);
        }
        out.add(_StatGrid(children: [for (final id in run) child(id)]));
      } else {
        out.add(child(ids[i++]));
      }
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (var j = 0; j < out.length; j++) ...[if (j > 0) const SizedBox(height: 10), out[j]],
      ],
    );
  }
}

/// Column 이 형제의 종류를 보려고 쓰는 id 표. [A2uiView] 가 나무 위에 한 번 건다.
class A2uiScope extends InheritedWidget {
  const A2uiScope({super.key, required this.components, required super.child});
  final Map<String, Map> components;

  static Map<String, Map> byId(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<A2uiScope>()?.components ?? const {};

  @override
  bool updateShouldNotify(A2uiScope old) => old.components != components;
}

class _StatGrid extends StatelessWidget {
  const _StatGrid({required this.children});
  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final rows = <Widget>[];
    for (var i = 0; i < children.length; i += 2) {
      rows.add(IntrinsicHeight(
        child: Row(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          Expanded(child: children[i]),
          const SizedBox(width: 8),
          Expanded(child: i + 1 < children.length ? children[i + 1] : const SizedBox.shrink()),
        ]),
      ));
    }
    return Column(
      key: const Key('a2ui-stat-grid'),
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (var j = 0; j < rows.length; j++) ...[if (j > 0) const SizedBox(height: 8), rows[j]],
      ],
    );
  }
}

class _A2uiText extends StatelessWidget {
  const _A2uiText({required this.c});
  final Map c;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final base = DefaultTextStyle.of(context).style;
    final size = base.fontSize ?? 15;
    final style = switch (c['variant']) {
      'heading' => TextStyle(fontSize: size * 1.05, fontWeight: const FontWeight(650), color: k.fg),
      'caption' => TextStyle(fontSize: size * 0.88, color: k.fgMuted),
      _ => TextStyle(color: k.fg),
    };
    // 글자 그대로 — 마크다운·링크를 지나지 않는다.
    return Text(c['text'] as String, style: style);
  }
}

class _A2uiStat extends StatelessWidget {
  const _A2uiStat({required this.c});
  final Map c;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final trend = switch (c['trend']) { 'up' => '▲ ', 'down' => '▼ ', 'flat' => '– ', _ => '' };
    final delta = c['delta'] as String?;
    final unit = c['unit'] as String?;
    return Container(
      key: Key('a2ui-stat-${c['id']}'),
      padding: const EdgeInsets.all(10),
      decoration: BoxDecoration(
        color: k.surface,
        border: Border.all(color: k.border),
        borderRadius: BorderRadius.circular(6),
      ),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Text(c['label'] as String, style: TextStyle(fontSize: 12, color: k.fgMuted)),
        const SizedBox(height: 2),
        Text.rich(TextSpan(children: [
          TextSpan(text: c['value'] as String, style: const TextStyle(fontSize: 20, fontWeight: FontWeight.w600)),
          if (unit != null && unit.isNotEmpty) TextSpan(text: ' $unit', style: TextStyle(fontSize: 13, color: k.fgMuted)),
        ]), style: TextStyle(color: k.fg, fontFeatures: const [FontFeature.tabularFigures()])),
        if (trend.isNotEmpty || (delta != null && delta.isNotEmpty))
          Text('$trend${delta ?? ''}', style: TextStyle(fontSize: 12, color: k.fgMuted)),
      ]),
    );
  }
}

/// 표. 20행 넘으면 접고 「나머지 N행 보기」, 0행이면 「행 없음」. 넓으면 카드 안에서 가로로 민다.
class A2uiTable extends StatefulWidget {
  const A2uiTable({super.key, required this.c});
  final Map c;
  static const fold = 20;

  @override
  State<A2uiTable> createState() => _A2uiTableState();
}

class _A2uiTableState extends State<A2uiTable> {
  bool _open = false;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final c = widget.c;
    final cols = (c['columns'] as List).cast<String>();
    final rows = (c['rows'] as List).cast<List>();
    final shown = _open || rows.length <= A2uiTable.fold ? rows : rows.sublist(0, A2uiTable.fold);
    final caption = c['caption'] as String?;
    Widget cell(Object? v, {bool head = false, required Key key}) {
      final isNum = v is num;
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
        child: Text(
          isNum ? _num(v) : v as String,
          key: key,
          textAlign: isNum ? TextAlign.right : TextAlign.left,
          style: TextStyle(
            color: head ? k.fgMuted : k.fg,
            fontWeight: head ? FontWeight.w600 : null,
            fontFeatures: isNum ? const [FontFeature.tabularFigures()] : null,
          ),
        ),
      );
    }

    final id = c['id'];
    final table = Table(
      defaultColumnWidth: const IntrinsicColumnWidth(),
      border: TableBorder(horizontalInside: BorderSide(color: k.border)),
      children: [
        TableRow(
          decoration: BoxDecoration(border: Border(bottom: BorderSide(color: k.border))),
          children: [for (var i = 0; i < cols.length; i++) cell(cols[i], head: true, key: Key('a2ui-th-$id-$i'))],
        ),
        for (var r = 0; r < shown.length; r++)
          TableRow(children: [
            for (var i = 0; i < cols.length; i++)
              Align(
                alignment: shown[r][i] is num ? Alignment.centerRight : Alignment.centerLeft,
                child: cell(shown[r][i], key: Key('a2ui-td-$id-$r-$i')),
              ),
          ]),
      ],
    );
    return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
      if (caption != null && caption.isNotEmpty)
        Padding(
          padding: const EdgeInsets.only(bottom: 4),
          child: Text(caption, style: TextStyle(fontSize: 13, color: k.fgMuted)),
        ),
      SingleChildScrollView(scrollDirection: Axis.horizontal, child: table),
      if (rows.isEmpty)
        Padding(
          padding: const EdgeInsets.all(8),
          child: Text(t.a2uiNoRows, key: const Key('a2ui-no-rows'), style: TextStyle(color: k.fgMuted)),
        ),
      if (!_open && rows.length > A2uiTable.fold)
        TextButton(
          key: const Key('a2ui-more-rows'),
          onPressed: () => setState(() => _open = true),
          child: Text(t.a2uiMoreRows(rows.length - A2uiTable.fold)),
        ),
    ]);
  }
}

String _num(num v) => v is int || v == v.roundToDouble() && v.abs() < 1e15 ? v.toInt().toString() : v.toString();
