import 'package:flutter/material.dart';

import '../api/thread_title.dart';
import '../i18n/i18n.dart';
import '../mention/render.dart';
import '../state/app_scope.dart';
import '../ui/tokens.dart';
import 'message_link.dart';

/// 버튼 바로 위 — 이 카드의 답이 어느 스레드까지 적용되나(데스크톱 `AlsoThreads` 와 같은 줄).
/// 거절은 기다리는 스레드 모두에 적용된다. 이름을 모르는 스레드는 수만 적고, 하나뿐이면 그 수에 링크를 건다.
class AlsoThreads extends StatelessWidget {
  const AlsoThreads({super.key, required this.ids, this.wide, this.narrow, this.deny});

  final List<String> ids;

  /// 버튼 이름 — 그 버튼이 카드에 없으면 null 이고 줄도 없다.
  final String? wide;
  final String? narrow;
  final String? deny;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final tok = context.tokens;
    final app = AppScope.of(context);
    final roots = app.agentThreadRoots;
    final style = Theme.of(context).textTheme.bodySmall?.copyWith(color: tok.fgMuted);
    Widget link(String id, String text) => InkWell(
          key: Key('perm-also-$id'),
          onTap: () => openMessageLink(context, id),
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 44),
            child: Align(
              alignment: Alignment.centerLeft,
              widthFactor: 1,
              heightFactor: 1,
              child: Text(text, style: style?.copyWith(color: tok.accentText, decoration: TextDecoration.underline)),
            ),
          ),
        );
    return ListenableBuilder(
      listenable: roots,
      builder: (context, _) {
        final named = <(String, String)>[];
        final unnamed = <String>[];
        for (final id in ids) {
          roots.request(id);
          final row = roots[id];
          final name = row == null
              ? null
              : effectiveThreadTitle(
                  title: row.threadTitle,
                  rootBody: displayBody(row, app.accounts, unknownMention: t.mentionUnknown, unknownAccount: t.systemAccountUnknown, t: t),
                ).text;
          name == null ? unnamed.add(id) : named.add((id, name));
        }
        final rest = named.isEmpty ? t.permAlsoPlaces(unnamed.length) : t.permAlsoUnnamed(unnamed.length);
        return Column(
          key: const Key('perm-also-threads'),
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (wide != null) Text(t.permReachAll(wide!, ids.length + 1), style: style),
            if (narrow != null) Text(t.permReachHere(narrow!, ids.length), style: style),
            if (deny != null) Text(t.permReachAll(deny!, ids.length + 1), key: const Key('perm-reach-deny'), style: style),
            Wrap(
              spacing: 8,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Text(t.permAlsoWaiting, style: style),
                for (final (id, name) in named) link(id, name),
                if (unnamed.length == 1) link(unnamed.single, rest) else if (unnamed.isNotEmpty) Text(rest, style: style),
              ],
            ),
          ],
        );
      },
    );
  }
}
