import 'package:flutter/material.dart';

import '../api/api_error.dart';
import '../i18n/i18n.dart';
import 'tokens.dart';

/// 보류를 보낸 뒤 줄 아래에 남는 한 줄.
enum AskHoldNote {
  /// 409 — 그 사이 답이 왔거나 카드가 닫혔다(회색 안내).
  rejected,

  /// 409 `hold_not_allowed` — 보류할 수 없는 카드(회색 안내).
  notAllowed,

  /// 서버에 닿지 못했거나 그 밖의 실패(빨간 「보내지 못했다」).
  failed,
}

/// 보류 요청의 오류 → 줄 아래 한 줄. 서버의 거절(409)만 회색 안내이고 나머지는 보내지 못한 것이다.
AskHoldNote askHoldNoteOf(Object error) => error is ApiError && error.status == 409
    ? (error.code == 'hold_not_allowed' ? AskHoldNote.notAllowed : AskHoldNote.rejected)
    : AskHoldNote.failed;

/// 선택 카드 맨 끝의 **보류 줄**(시안 B) — 카드 폭 전체의 점선 아래 「지금은 안 고름(보류)」 한 줄(44pt)과 덧말.
/// 확인 창은 없다. 옛 AskCard 와 B 틀(②)이 같이 쓴다.
///
/// 「보류함」은 이 줄이 그리지 않는다 — 카드가 서버가 돌려준 글의 `ask.closedReason` 으로 그린다.
class AskHoldRow extends StatelessWidget {
  const AskHoldRow({
    super.key,
    required this.id,
    required this.showRow,
    required this.holding,
    required this.onTap,
    this.note,
    this.accent = false,
    this.inset = 10,
  });

  /// 글 id — 키에 쓴다.
  final String id;

  /// 보류 줄을 그리는가. 아니면(그 사이 카드가 닫혔다) [note] 한 줄만 남는다.
  final bool showRow;

  /// 보류를 보내는 중 — 「보류하는 중…」, 누를 수 없다.
  final bool holding;

  /// null 이면 누를 수 없다(다른 누름을 보내는 중).
  final VoidCallback? onTap;
  final AskHoldNote? note;

  /// 「내 차례」 카드 — 점선을 강조색 쪽으로 섞는다.
  final bool accent;

  /// 카드 안쪽 여백 — 글자는 카드 본문과 같은 자리에서 시작한다. 점선은 여백 없이 카드 폭 전체다.
  final double inset;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final noteLine = switch (note) {
      null => null,
      AskHoldNote.rejected => Text('ⓘ ${t.askHoldRejected}', key: Key('ask-hold-note-$id'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
      AskHoldNote.notAllowed => Text('ⓘ ${t.askHoldNotAllowed}', key: Key('ask-hold-note-$id'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
      AskHoldNote.failed => Text(t.cardPressFailed, key: Key('ask-hold-failed-$id'), style: TextStyle(fontSize: 12, color: k.danger)),
    };
    if (!showRow) {
      if (noteLine == null) return const SizedBox.shrink();
      return Padding(padding: EdgeInsets.fromLTRB(inset, 0, inset, inset), child: noteLine);
    }
    final line = accent ? Color.lerp(k.borderStrong, k.accent, 0.45)! : k.borderStrong;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        SizedBox(
          key: Key('ask-hold-divider-$id'),
          width: double.infinity,
          height: 1,
          child: CustomPaint(painter: _DashPainter(line)),
        ),
        Semantics(
          button: true,
          enabled: !holding && onTap != null,
          child: Material(
            type: MaterialType.transparency,
            child: InkWell(
            key: Key('ask-hold-$id'),
            onTap: holding ? null : onTap,
            child: ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 44),
              child: Padding(
                padding: EdgeInsets.symmetric(horizontal: inset, vertical: 6),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisAlignment: MainAxisAlignment.center,
                  mainAxisSize: MainAxisSize.min,
                  children: holding
                      ? [Text(t.askHoldBusy, key: Key('ask-hold-busy-$id'), style: TextStyle(fontSize: 13, color: k.fgSubtle))]
                      : [
                          Text(
                            t.askHold,
                            style: TextStyle(
                              fontSize: 13,
                              color: k.fgMuted,
                              decoration: TextDecoration.underline,
                              decorationStyle: TextDecorationStyle.dotted,
                              decorationColor: k.fgMuted,
                            ),
                          ),
                          Text(t.askHoldWhy, style: TextStyle(fontSize: 12, color: k.fgSubtle)),
                        ],
                ),
              ),
            ),
          ),
          ),
        ),
        if (noteLine != null) Padding(padding: EdgeInsets.fromLTRB(inset, 0, inset, 8), child: noteLine),
      ],
    );
  }
}

/// 가로 점선 한 줄(4 긋고 3 띈다).
class _DashPainter extends CustomPainter {
  const _DashPainter(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final paint = Paint()
      ..color = color
      ..strokeWidth = 1;
    final y = size.height / 2;
    for (double x = 0; x < size.width; x += 7) {
      canvas.drawLine(Offset(x, y), Offset(x + 4 > size.width ? size.width : x + 4, y), paint);
    }
  }

  @override
  bool shouldRepaint(_DashPainter old) => old.color != color;
}
