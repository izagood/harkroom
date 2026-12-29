import 'package:flutter/material.dart';

import 'status_bar_scroll.dart';
import 'tokens.dart';

/// 일하는 에이전트 수 — 움직이는 점 셋 + 숫자. 데스크톱 왼쪽 메뉴의 칩과 같은 표시다.
///
/// 0 과 「모름」을 가른다: 0 은 빈 점과 「0」, 못 읽었거나 끊기면 점선 「?」, 첫 답 전에는 자리만 비운다.
/// 높이는 늘 같다.
class WorkingChip extends StatelessWidget {
  const WorkingChip({super.key = const Key('working-chip'), required this.count, required this.unknown});

  /// 모르면 null.
  final int? count;
  final bool unknown;

  static const double _height = 16;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final n = count;
    Text number(String s, Color color, FontWeight weight) => Text(
          s,
          maxLines: 1,
          softWrap: false,
          style: TextStyle(
            fontSize: 11,
            height: 1,
            fontWeight: weight,
            color: color,
            fontFeatures: const [FontFeature.tabularFigures()],
          ),
        );
    if (n == null) {
      if (!unknown) return const SizedBox(height: _height, width: 30);
      return CustomPaint(
        painter: _DashedPill(k.fgMuted),
        child: Container(
          height: _height,
          padding: const EdgeInsets.symmetric(horizontal: 8),
          alignment: Alignment.center,
          child: number('?', k.fgMuted, FontWeight.w700),
        ),
      );
    }
    final color = n == 0 ? k.fgMuted : k.stateActive;
    return Container(
      height: _height,
      padding: const EdgeInsets.symmetric(horizontal: 4),
      decoration: n == 0 ? null : ShapeDecoration(color: k.stateActiveSurface, shape: const StadiumBorder()),
      child: Row(mainAxisSize: MainAxisSize.min, children: [
        WorkingDots(color: color, idle: n == 0),
        const SizedBox(width: 3),
        number(n > 99 ? '99+' : '$n', color, n == 0 ? FontWeight.w500 : FontWeight.w700),
      ]),
    );
  }
}

/// 점 셋. [idle] 이면 속이 비고 멈춰 있다. 「동작 줄이기」면 채운 점이 멈춘다.
class WorkingDots extends StatefulWidget {
  const WorkingDots({super.key, required this.color, this.idle = false});

  final Color color;
  final bool idle;

  @override
  State<WorkingDots> createState() => _WorkingDotsState();
}

class _WorkingDotsState extends State<WorkingDots> with SingleTickerProviderStateMixin, WidgetsBindingObserver {
  late final _turn = AnimationController(vsync: this, duration: const Duration(milliseconds: 1200));

  bool _still = false;

  void _pace() {
    _still = MediaQuery.disableAnimationsOf(context) || motionReduced;
    final move = !widget.idle && !_still;
    if (move == _turn.isAnimating) return;
    move ? _turn.repeat() : _turn.stop();
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  /// iOS 「동작 줄이기」는 MediaQuery 를 바꾸지 않아 따로 듣는다.
  @override
  void didChangeAccessibilityFeatures() => setState(_pace);

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _pace();
  }

  @override
  void didUpdateWidget(WorkingDots old) {
    super.didUpdateWidget(old);
    _pace();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _turn.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => RepaintBoundary(
        child: CustomPaint(
          size: const Size(13, 3),
          painter: _Dots(widget.color, widget.idle, _still ? null : _turn),
        ),
      );
}

class _Dots extends CustomPainter {
  _Dots(this.color, this.idle, this.turn) : super(repaint: turn);

  final Color color;
  final bool idle;

  /// null 이면 멈춘 점이다.
  final Animation<double>? turn;

  @override
  void paint(Canvas canvas, Size size) {
    for (var i = 0; i < 3; i++) {
      final at = Offset(1.5 + i * 5, size.height / 2);
      if (idle) {
        canvas.drawCircle(
            at,
            1.1,
            Paint()
              ..color = color
              ..style = PaintingStyle.stroke
              ..strokeWidth = 0.8);
        continue;
      }
      canvas.drawCircle(at, 1.5, Paint()..color = color.withValues(alpha: _alpha(i)));
    }
  }

  /// 데스크톱의 점과 같은 박자 — 0.2초씩 늦게 40% 에서 가장 진하다.
  double _alpha(int i) {
    final t = turn;
    if (t == null) return 1;
    final p = (t.value - i / 6) % 1.0;
    final up = p < 0.4 ? p / 0.4 : (p < 0.8 ? (0.8 - p) / 0.4 : 0.0);
    return 0.25 + 0.75 * up;
  }

  @override
  bool shouldRepaint(_Dots old) => old.color != color || old.idle != idle || old.turn != turn;
}

/// 점선 알약 — 「모름」.
class _DashedPill extends CustomPainter {
  const _DashedPill(this.color);

  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final pill = RRect.fromRectAndRadius((Offset.zero & size).deflate(0.5), Radius.circular(size.height / 2));
    final pen = Paint()
      ..color = color
      ..style = PaintingStyle.stroke;
    for (final m in (Path()..addRRect(pill)).computeMetrics()) {
      for (var d = 0.0; d < m.length; d += 4.5) {
        canvas.drawPath(m.extractPath(d, d + 2.5), pen);
      }
    }
  }

  @override
  bool shouldRepaint(_DashedPill old) => old.color != color;
}
