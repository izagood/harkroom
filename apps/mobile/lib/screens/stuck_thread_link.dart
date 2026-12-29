import 'package:flutter/material.dart';

import '../api/agent_meta.dart';
import '../i18n/i18n.dart';
import '../ui/tokens.dart';
import 'message_link.dart';

/// 막힘 카드(`meta.stuckCard`)의 작업 스레드 링크 — 옛 카드와 새 틀이 같은 줄을 그린다(데스크톱 `StuckCardThread`).
/// 서버가 싣지 않았으면(작업 채널을 못 보는 사람이 있을 수 있는 채널) 그리지 않는다.
class StuckThreadLink extends StatelessWidget {
  const StuckThreadLink({super.key, required this.meta});

  final Map<String, Object?> meta;

  @override
  Widget build(BuildContext context) {
    final id = StuckCard.read(meta)?.threadId;
    if (id == null) return const SizedBox.shrink();
    final color = context.tokens.fgMuted;
    return TextButton(
      key: const Key('ask-stuck-thread'),
      style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44)),
      onPressed: () => openMessageLink(context, id),
      child: Text(
        context.t.stuckThread,
        style: TextStyle(color: color, decoration: TextDecoration.underline, decorationStyle: TextDecorationStyle.dotted, decorationColor: color),
      ),
    );
  }
}
