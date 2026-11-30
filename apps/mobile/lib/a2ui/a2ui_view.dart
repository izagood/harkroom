/// 메시지 `ui` 그림(harkroom A2UI 카탈로그 v1: Column·Text·Table·Stat)을 앱 위젯으로 그린다.
///
/// 그리기 전에 [checkUi] 로 다시 본다. 어느 단계에서든 틀리거나, 위젯 나무를 짜다가 예외가 나면 **그림 자리
/// 하나가 점선 상자 한 줄**이 된다 — 반쯤 그린 그림도, 원문 JSON 도, 빨간색도 없다. 본문은 그대로 남는다.
///
/// 모양은 designer 시안(카탈로그 v1 채팅 그림, 모바일 375pt)을 따른다: 카드 raised·1px·8px, 이어진 Stat 형제는
/// 두 칸 타일, trend 는 색 없이 ▲▼–, 표는 JSON 숫자만 오른쪽, 20행 접기, 0행은 「행 없음」. 새 색 토큰은 없다.
/// 데스크톱(R2)과 같은 규칙이다 — 특히 Stat 묶기는 스키마에 없는 렌더러 규칙이라 둘이 같게 한다.
library;

import 'package:flutter/material.dart';

import '../i18n/i18n.dart';
import '../ui/tokens.dart';
import 'a2ui_check.dart';

typedef A2uiBuild = Widget Function(Map c, Map<String, Map> byId, Widget Function(String id) child);

/// 카탈로그 v1 의 네 컴포넌트. 이 표에 없는 이름은 검증에서 이미 거절된다.
class HarkroomA2uiCatalog {
  static final Map<String, A2uiBuild> components = {
    'Column': (c, byId, child) => _buildColumn(c, byId, child),
    'Text': (c, byId, child) => _A2uiText(c: c),
    'Table': (c, byId, child) => A2uiTable(c: c),
    'Stat': (c, byId, child) => _A2uiStat(c: c),
  };
}

/// 카탈로그 밖 컴포넌트 이름(거절 상자가 이름을 댄다). 못 찾으면 null.
String? unknownA2uiComponent(Object? ui) {
  try {
    final comps = ((ui as List)[1] as Map)['updateComponents']['components'] as List;
    for (final c in comps) {
      final name = c is Map ? c['component'] : null;
      if (name is String && !harkroomA2uiComponents.contains(name)) {
        return name.length > 40 ? name.substring(0, 40) : name;
      }
    }
  } catch (_) {
    // 이름을 못 찾으면 이름 없이 거절한다.
  }
  return null;
}

class A2uiView extends StatelessWidget {
  const A2uiView({super.key, required this.ui});

  final Object? ui;

  @override
  Widget build(BuildContext context) {
    final check = checkUi(ui);
    if (!check.ok) return A2uiRejected(component: unknownA2uiComponent(ui));
    final Widget picture;
    try {
      // 나무는 여기서 한 번에 짠다 — 빌더가 던지면 이 try 가 받아 거절 상자로 바꾼다.
      picture = _buildTree(ui! as List);
    } catch (_) {
      return const A2uiRejected();
    }
    final k = context.tokens;
    return Container(
      key: const Key('a2ui-card'),
      width: double.infinity,
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(
        color: k.surfaceRaised,
        border: Border.all(color: k.border),
        borderRadius: BorderRadius.circular(8),
      ),
      child: picture,
    );
  }

  Widget _buildTree(List ui) {
    final comps = ((ui[1] as Map)['updateComponents'] as Map)['components'] as List;
    final byId = <String, Map>{for (final c in comps.cast<Map>()) c['id'] as String: c};
    Widget build(String id) {
      final c = byId[id]!;
      return HarkroomA2uiCatalog.components[c['component']]!(c, byId, build);
    }

    final root = byId[a2uiRootId]!;
    // 뿌리가 Stat 하나여도 타일 묶음 한 칸으로 그린다(Column 안의 외톨이 Stat 과 같은 모양).
    if (root['component'] == 'Stat') return _StatGrid(children: [build(a2uiRootId)]);
    return build(a2uiRootId);
  }
}

/// 그릴 수 없을 때의 점선 상자 한 줄(시안 9). 모르는 컴포넌트면 그 이름을, 아니면 「데이터가 올바르지 않다」.
class A2uiRejected extends StatelessWidget {
  const A2uiRejected({super.key, this.component});

  final String? component;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final base = DefaultTextStyle.of(context).style.fontSize ?? 15;
    final style = TextStyle(color: k.fgMuted, fontSize: base * 0.92);
    final name = component;
    final label = name != null
        ? '${t.a2uiRejected} · $name${t.a2uiUnknownComponentTail}'
        : '${t.a2uiRejected} · ${t.a2uiRejectedInvalid}';
    return Semantics(
      container: true,
      label: label,
      excludeSemantics: true,
      child: CustomPaint(
        key: const Key('a2ui-rejected'),
        // 모바일 토큰에는 border-strong 이 없다 — 한 단계 짙은 fgSubtle 로 점선을 긋는다(새 색 아님).
        painter: _DashedBorder(k.fgSubtle),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
          child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Padding(
              padding: const EdgeInsets.only(top: 2, right: 8),
              child: Icon(Icons.hide_image_outlined, size: 16, color: k.fgMuted),
            ),
            Expanded(
              child: Text.rich(
                key: const Key('a2ui-rejected-text'),
                TextSpan(style: style, children: [
                  TextSpan(text: '${t.a2uiRejected} · '),
                  if (name != null) ...[
                    TextSpan(
                      text: name,
                      style: TextStyle(
                          color: k.fg, backgroundColor: k.surfaceSunken, fontFamily: 'monospace', fontSize: base * 0.88),
                    ),
                    TextSpan(text: t.a2uiUnknownComponentTail),
                  ] else
                    TextSpan(text: t.a2uiRejectedInvalid),
                ]),
              ),
            ),
          ]),
        ),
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

/// 이어진 Stat 형제를 묶는다(시안 5). 결과는 id 하나 또는 Stat id 묶음.
List<Object> groupA2uiChildren(List<String> ids, Map<String, Map> byId) {
  final out = <Object>[];
  for (final id in ids) {
    final isStat = byId[id]?['component'] == 'Stat';
    if (isStat && out.isNotEmpty && out.last is List<String>) {
      (out.last as List<String>).add(id);
    } else {
      out.add(isStat ? <String>[id] : id);
    }
  }
  return out;
}

Widget _buildColumn(Map c, Map<String, Map> byId, Widget Function(String id) child) {
  final groups = groupA2uiChildren((c['children'] as List).cast<String>(), byId);
  final out = <Widget>[
    for (final g in groups)
      if (g is List<String>) _StatGrid(children: [for (final id in g) child(id)]) else child(g as String),
  ];
  return Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      for (var j = 0; j < out.length; j++) ...[if (j > 0) const SizedBox(height: 10), out[j]],
    ],
  );
}

/// 모바일은 두 칸 타일(간격 8).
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

double _baseSize(BuildContext context) => DefaultTextStyle.of(context).style.fontSize ?? 15;

class _A2uiText extends StatelessWidget {
  const _A2uiText({required this.c});
  final Map c;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final size = _baseSize(context);
    final style = switch (c['variant']) {
      'heading' => TextStyle(fontSize: size * 1.05, fontWeight: const FontWeight(650), color: k.fg),
      'caption' => TextStyle(fontSize: size * 0.88, color: k.fgMuted),
      _ => TextStyle(color: k.fg),
    };
    // 글자 그대로 — 마크다운·링크를 지나지 않는다.
    return Text(c['text'] as String, style: style);
  }
}

const _trendGlyph = {'up': '▲', 'down': '▼', 'flat': '–'};

class _A2uiStat extends StatelessWidget {
  const _A2uiStat({required this.c});
  final Map c;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final size = _baseSize(context);
    final glyph = _trendGlyph[c['trend']];
    final delta = (c['delta'] as String?) ?? '';
    final unit = (c['unit'] as String?) ?? '';
    final label = c['label'] as String;
    final value = c['value'] as String;
    final trendWord = switch (c['trend']) {
      'up' => t.a2uiTrendUp,
      'down' => t.a2uiTrendDown,
      'flat' => t.a2uiTrendFlat,
      _ => '',
    };
    // 한 덩어리로 읽는다: 「평균 CI 시간, 11.4분, 1.2분 감소」 — trend 는 화살표가 아니라 말로.
    final spoken = [
      label,
      '$value$unit',
      if (delta.isNotEmpty || trendWord.isNotEmpty) [delta, trendWord].where((s) => s.isNotEmpty).join(' '),
    ].join(', ');
    const tabular = [FontFeature.tabularFigures()];
    final muted = TextStyle(fontSize: size * 0.88, color: k.fgMuted, fontFeatures: tabular);
    final valueSize = size * 1.6;
    return Semantics(
      container: true,
      label: spoken,
      excludeSemantics: true,
      child: Container(
        key: Key('a2ui-stat-${c['id']}'),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
        decoration: BoxDecoration(
          color: k.surface,
          border: Border.all(color: k.border),
          borderRadius: BorderRadius.circular(6),
        ),
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: muted),
          Text.rich(
            TextSpan(children: [
              TextSpan(text: value),
              if (unit.isNotEmpty)
                TextSpan(
                  text: ' $unit',
                  style: TextStyle(fontSize: valueSize * 0.55, fontWeight: FontWeight.w500, color: k.fgMuted),
                ),
            ]),
            key: Key('a2ui-stat-value-${c['id']}'),
            style: TextStyle(
                fontSize: valueSize, fontWeight: const FontWeight(650), height: 1.25, color: k.fg, fontFeatures: tabular),
          ),
          if (glyph != null || delta.isNotEmpty)
            Text([?glyph, if (delta.isNotEmpty) delta].join(' '),
                key: Key('a2ui-stat-delta-${c['id']}'), style: muted),
        ]),
      ),
    );
  }
}

/// 표. 20행 넘으면 접고 「나머지 N행 보기」, 0행이면 표 안 한 칸 「행 없음」. 넓으면 카드 안에서 가로로 민다.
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
    final size = _baseSize(context);
    final c = widget.c;
    final cols = (c['columns'] as List).cast<String>();
    final rows = (c['rows'] as List).cast<List>();
    final shown = _open || rows.length <= A2uiTable.fold ? rows : rows.sublist(0, A2uiTable.fold);
    final caption = c['caption'] as String?;
    final cellSize = size * 0.95;
    Widget cell(Object? v, {bool head = false, required Key key}) {
      final isNum = v is num;
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
        child: Text(
          isNum ? _num(v) : v as String,
          key: key,
          textAlign: isNum ? TextAlign.right : TextAlign.left,
          softWrap: !(head || isNum),
          style: TextStyle(
            fontSize: cellSize,
            color: k.fg,
            fontWeight: head ? FontWeight.w600 : null,
            fontFeatures: isNum ? const [FontFeature.tabularFigures()] : null,
          ),
        ),
      );
    }

    final id = c['id'];
    final line = BorderSide(color: k.border);
    final table = Table(
      defaultColumnWidth: const IntrinsicColumnWidth(),
      border: TableBorder.all(color: k.border),
      children: [
        TableRow(
          decoration: BoxDecoration(color: k.surfaceSunken),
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
    // 0행이면 머리줄 아래에 표 폭 그대로 한 칸 — Table 에 colspan 이 없어 같은 폭 상자를 잇는다.
    final body = rows.isEmpty
        ? IntrinsicWidth(
            child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
              table,
              Container(
                decoration: BoxDecoration(border: Border(left: line, right: line, bottom: line)),
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
                child: Text(t.a2uiNoRows,
                    key: const Key('a2ui-no-rows'),
                    textAlign: TextAlign.center,
                    style: TextStyle(fontSize: cellSize, color: k.fgMuted)),
              ),
            ]),
          )
        : table;
    return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
      if (caption != null && caption.isNotEmpty)
        Padding(
          padding: const EdgeInsets.only(bottom: 4),
          child: Text(caption, key: Key('a2ui-caption-$id'), style: TextStyle(fontSize: size * 0.88, color: k.fgMuted)),
        ),
      SingleChildScrollView(scrollDirection: Axis.horizontal, child: body),
      if (!_open && rows.length > A2uiTable.fold)
        Padding(
          padding: const EdgeInsets.only(top: 6),
          child: GestureDetector(
            key: const Key('a2ui-more-rows'),
            behavior: HitTestBehavior.opaque,
            onTap: () => setState(() => _open = true),
            child: Semantics(
              button: true,
              child: Text(t.a2uiMoreRows(rows.length - A2uiTable.fold),
                  style: TextStyle(fontSize: size * 0.9, color: k.link)),
            ),
          ),
        ),
    ]);
  }
}

String _num(num v) => v is int || v == v.roundToDouble() && v.abs() < 1e15 ? v.toInt().toString() : v.toString();
