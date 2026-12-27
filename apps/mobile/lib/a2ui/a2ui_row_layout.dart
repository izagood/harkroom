/// A2UI Row 줄 나누기(카탈로그 v6, designer Row v1 2-2절 = CSS flex-wrap) — `packages/shared/src/a2ui.ts` 의
/// `layoutA2uiRow` 를 그대로 옮긴 순수 함수. 두 렌더러는 `cases.json` 의 `rowLayout` 기대값으로 맞춘다.
library;

import 'dart:math' as math;

import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

/// Row 줄바꿈 간격(가로·세로).
const double a2uiRowGap = 8;

/// 모바일 자식 종류별 최소 폭(`cases.json` `rowLayout.minWidths.mobile`). Table·Checklist 는 줄 전체.
/// button 0 = 라벨 폭 그대로(줄이지 않는다 — 렌더러가 min 을 내용 폭으로 둔다).
const a2uiRowMinWidthsMobile = <String, double>{'text': 96, 'metric': 112, 'status': 160, 'button': 0};

/// Row `justify`(표준 값). 모르는 값은 start.
const a2uiRowJustifies = ['start', 'center', 'end', 'spaceBetween', 'spaceAround', 'spaceEvenly', 'stretch'];

/// 줄 나누기 입력 — 자식 하나. [content] 는 내용 한 줄 폭, [full] 이면 줄을 혼자 쓴다(weight 무시).
class A2uiRowItem {
  const A2uiRowItem({required this.min, required this.content, this.weight, this.full = false});
  final double min;
  final double content;
  final double? weight;
  final bool full;
}

class A2uiRowLine {
  const A2uiRowLine(this.items, this.widths, this.xs);

  /// 이 줄에 놓인 자식 index(원래 순서).
  final List<int> items;
  final List<double> widths;

  /// 줄 왼쪽 끝에서의 위치.
  final List<double> xs;
}

List<A2uiRowLine> layoutA2uiRow(
  List<A2uiRowItem> children,
  double line, {
  String justify = 'start',
  double gap = a2uiRowGap,
}) {
  final l = math.max(0.0, line);
  double weightOf(A2uiRowItem c) => c.full
      ? 0
      : c.weight != null && c.weight! > 0
          ? c.weight!
          : justify == 'stretch'
              ? 1
              : 0;
  double basisOf(A2uiRowItem c) => c.full
      ? l
      : weightOf(c) > 0
          ? math.min(c.min, l)
          : math.min(math.max(c.content, c.min), l);

  final lines = <List<int>>[];
  var cur = <int>[];
  var used = 0.0;
  for (var i = 0; i < children.length; i++) {
    final b = basisOf(children[i]);
    if (cur.isNotEmpty && used + gap + b > l) {
      lines.add(cur);
      cur = [];
      used = 0;
    }
    used += cur.isNotEmpty ? gap + b : b;
    cur.add(i);
  }
  if (cur.isNotEmpty) lines.add(cur);

  return [
    for (final items in lines)
      () {
        final n = items.length;
        final widths = [for (final i in items) basisOf(children[i])];
        final free = math.max(0.0, l - widths.fold(0.0, (a, b) => a + b) - gap * (n - 1));
        final ws = [for (final i in items) weightOf(children[i])];
        final sumW = ws.fold(0.0, (a, b) => a + b);
        var lead = 0.0;
        var extra = 0.0;
        if (sumW > 0) {
          for (var k = 0; k < n; k++) {
            widths[k] += free * ws[k] / sumW;
          }
        } else if (justify == 'center') {
          lead = free / 2;
        } else if (justify == 'end') {
          lead = free;
        } else if (justify == 'spaceBetween') {
          extra = n > 1 ? free / (n - 1) : 0;
        } else if (justify == 'spaceAround') {
          extra = free / n;
          lead = extra / 2;
        } else if (justify == 'spaceEvenly') {
          extra = free / (n + 1);
          lead = extra;
        }
        final xs = <double>[];
        var x = lead;
        for (final w in widths) {
          xs.add(x);
          x += w + gap + extra;
        }
        return A2uiRowLine(items, widths, xs);
      }(),
  ];
}

// ---------------------------------------------------------------------------------------------------------------
// 그리기: 자식을 재고(최소·한 줄 폭) → [layoutA2uiRow] → 놓는다
// ---------------------------------------------------------------------------------------------------------------

/// Row 자식 한 칸의 규칙. [min] 은 종류별 최소 폭, [button] 이면 min 을 내용 폭으로 둔다(줄이지 않는다),
/// [full] 이면 줄을 혼자 쓴다(재지 않는다 — 표는 LayoutBuilder 라 내용 폭을 물을 수 없다).
class A2uiRowSlot extends ParentDataWidget<A2uiRowParentData> {
  const A2uiRowSlot({
    super.key,
    required this.min,
    this.full = false,
    this.button = false,
    this.weight,
    required super.child,
  });
  final double min;
  final bool full;
  final bool button;
  final double? weight;

  @override
  void applyParentData(RenderObject renderObject) {
    final pd = renderObject.parentData! as A2uiRowParentData;
    if (pd.min == min && pd.full == full && pd.button == button && pd.weight == weight) return;
    pd
      ..min = min
      ..full = full
      ..button = button
      ..weight = weight;
    renderObject.parent?.markNeedsLayout();
  }

  @override
  Type get debugTypicalAncestorWidgetClass => A2uiRowBox;
}

class A2uiRowParentData extends ContainerBoxParentData<RenderBox> {
  double min = 0;
  bool full = false;
  bool button = false;
  double? weight;
}

/// Row 한 벌. 테두리·면·안쪽 여백 없음. 간격 [a2uiRowGap] 가로·세로. [align] stretch 면 한 줄의 자식 높이를 맞춘다.
class A2uiRowBox extends MultiChildRenderObjectWidget {
  const A2uiRowBox({super.key, this.justify = 'start', this.align = 'stretch', required super.children});
  final String justify;
  final String align;

  @override
  RenderA2uiRow createRenderObject(BuildContext context) => RenderA2uiRow(justify: justify, align: align);

  @override
  void updateRenderObject(BuildContext context, RenderA2uiRow renderObject) => renderObject
    ..justify = justify
    ..align = align;
}

class RenderA2uiRow extends RenderBox
    with
        ContainerRenderObjectMixin<RenderBox, A2uiRowParentData>,
        RenderBoxContainerDefaultsMixin<RenderBox, A2uiRowParentData> {
  RenderA2uiRow({required String justify, required String align})
      : _justify = justify,
        _align = align;

  String _justify;
  set justify(String v) {
    if (v == _justify) return;
    _justify = v;
    markNeedsLayout();
  }

  String _align;
  set align(String v) {
    if (v == _align) return;
    _align = v;
    markNeedsLayout();
  }

  @override
  void setupParentData(RenderBox child) {
    if (child.parentData is! A2uiRowParentData) child.parentData = A2uiRowParentData();
  }

  List<RenderBox> get _kids {
    final out = <RenderBox>[];
    var c = firstChild;
    while (c != null) {
      out.add(c);
      c = childAfter(c);
    }
    return out;
  }

  static A2uiRowParentData _pd(RenderBox c) => c.parentData! as A2uiRowParentData;

  /// 자식 하나의 줄 나누기 입력. 내용 폭은 한 줄 폭(max intrinsic)을 [min, line] 으로 자른 값.
  A2uiRowItem _item(RenderBox c, double line) {
    final pd = _pd(c);
    if (pd.full) return A2uiRowItem(min: line, content: line, full: true);
    final natural = c.getMaxIntrinsicWidth(double.infinity);
    final min = pd.button ? natural : pd.min;
    return A2uiRowItem(min: min, content: math.max(natural, min), weight: pd.weight);
  }

  List<A2uiRowLine> _lines(List<RenderBox> kids, double line) =>
      layoutA2uiRow([for (final c in kids) _item(c, line)], line, justify: _justify);

  @override
  double computeMinIntrinsicWidth(double height) {
    var w = 0.0;
    for (final c in _kids) {
      final pd = _pd(c);
      if (pd.full) continue;
      w = math.max(w, pd.button ? c.getMaxIntrinsicWidth(double.infinity) : pd.min);
    }
    return w;
  }

  @override
  double computeMaxIntrinsicWidth(double height) {
    var w = 0.0;
    var n = 0;
    for (final c in _kids) {
      final pd = _pd(c);
      if (pd.full) continue;
      w += math.max(c.getMaxIntrinsicWidth(double.infinity), pd.min);
      n++;
    }
    return n == 0 ? 0 : w + a2uiRowGap * (n - 1);
  }

  double _intrinsicHeight(double width, double Function(RenderBox c, double w) h) {
    final kids = _kids;
    if (kids.isEmpty || !width.isFinite) return 0;
    var total = 0.0;
    final lines = _lines(kids, width);
    for (var j = 0; j < lines.length; j++) {
      var lh = 0.0;
      for (var k = 0; k < lines[j].items.length; k++) {
        lh = math.max(lh, h(kids[lines[j].items[k]], lines[j].widths[k]));
      }
      total += lh + (j > 0 ? a2uiRowGap : 0);
    }
    return total;
  }

  @override
  double computeMinIntrinsicHeight(double width) => _intrinsicHeight(width, (c, w) => c.getMinIntrinsicHeight(w));

  @override
  double computeMaxIntrinsicHeight(double width) => _intrinsicHeight(width, (c, w) => c.getMaxIntrinsicHeight(w));

  @override
  Size computeDryLayout(covariant BoxConstraints constraints) {
    final kids = _kids;
    if (kids.isEmpty) return constraints.smallest;
    final line = constraints.maxWidth.isFinite ? constraints.maxWidth : computeMaxIntrinsicWidth(double.infinity);
    var total = 0.0;
    final lines = _lines(kids, line);
    for (var j = 0; j < lines.length; j++) {
      var lh = 0.0;
      for (var k = 0; k < lines[j].items.length; k++) {
        final w = lines[j].widths[k];
        lh = math.max(lh, kids[lines[j].items[k]].getDryLayout(BoxConstraints.tightFor(width: w)).height);
      }
      total += lh + (j > 0 ? a2uiRowGap : 0);
    }
    return constraints.constrain(Size(line, total));
  }

  @override
  void performLayout() {
    final kids = _kids;
    if (kids.isEmpty) {
      size = constraints.smallest;
      return;
    }
    final line = constraints.maxWidth.isFinite ? constraints.maxWidth : computeMaxIntrinsicWidth(double.infinity);
    final lines = _lines(kids, line);
    var y = 0.0;
    for (var j = 0; j < lines.length; j++) {
      if (j > 0) y += a2uiRowGap;
      final l = lines[j];
      var lh = 0.0;
      for (var k = 0; k < l.items.length; k++) {
        final c = kids[l.items[k]];
        c.layout(BoxConstraints.tightFor(width: l.widths[k]), parentUsesSize: true);
        lh = math.max(lh, c.size.height);
      }
      for (var k = 0; k < l.items.length; k++) {
        final c = kids[l.items[k]];
        var dy = 0.0;
        switch (_align) {
          case 'start':
            break;
          case 'center':
            dy = (lh - c.size.height) / 2;
          case 'end':
            dy = lh - c.size.height;
          default:
            // stretch: 한 줄의 자식 높이를 맞춘다.
            if (c.size.height < lh) {
              c.layout(BoxConstraints.tightFor(width: l.widths[k], height: lh), parentUsesSize: true);
            }
        }
        _pd(c).offset = Offset(l.xs[k], y + dy);
      }
      y += lh;
    }
    size = constraints.constrain(Size(line, y));
  }

  @override
  void paint(PaintingContext context, Offset offset) => defaultPaint(context, offset);

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) =>
      defaultHitTestChildren(result, position: position);
}
