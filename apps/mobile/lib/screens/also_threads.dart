import 'package:flutter/material.dart';

import '../api/thread_title.dart';
import '../i18n/i18n.dart';
import '../mention/render.dart';
import '../state/app_scope.dart';
import '../ui/plain_text.dart';
import '../ui/tokens.dart';
import 'message_link.dart';

/// 버튼 바로 위 — 이 카드의 답이 어느 스레드까지 적용되나(데스크톱 `AlsoThreads` 와 같은 줄).
/// 거절은 기다리는 스레드 모두에 적용된다. 이름을 모르는 스레드는 수만 적고, 하나뿐이면 그 수에 링크를 건다.
class AlsoThreads extends StatelessWidget {
  const AlsoThreads({super.key, required this.ids, required this.allows, this.canDeny = true});

  final List<String> ids;

  /// 허락 버튼의 이름과, 이 스레드에만 적용되는지. 카드의 버튼 순서대로 준다.
  final List<(String name, bool hereOnly)> allows;

  final bool canDeny;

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
              ? ''
              // 보이는 글자가 없는 이름은 없는 이름이다 — 글자 없는 링크가 서지 않게 고르기 전에 뺀다.
              : visibleLines(effectiveThreadTitle(
                  title: ThreadTitle(manual: visibleLines(row.threadTitle?.manual ?? ''), agent: visibleLines(row.threadTitle?.agent ?? '')),
                  rootBody: visibleLines(displayBody(row, app.accounts, unknownMention: t.mentionUnknown, unknownAccount: t.systemAccountUnknown, t: t)),
                ).text ?? '').trim();
          name.isEmpty ? unnamed.add(id) : named.add((id, name));
        }
        final rest = named.isEmpty ? t.permAlsoPlaces(unnamed.length) : t.permAlsoUnnamed(unnamed.length);
        return Column(
          key: const Key('perm-also-threads'),
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            for (final (name, hereOnly) in allows)
              Text(hereOnly ? t.permReachHere(name, ids.length) : t.permReachAll(name, ids.length + 1), style: style),
            if (canDeny) DenyReach(others: ids.length),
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

/// [거절]이 적용되는 스레드 수.
class DenyReach extends StatelessWidget {
  const DenyReach({super.key, required this.others});

  /// 이 카드의 스레드 말고 같이 기다리는 스레드 수.
  final int others;

  @override
  Widget build(BuildContext context) => Text(
        context.t.permReachAll(context.t.permDeny, others + 1),
        key: const Key('perm-reach-deny'),
        style: Theme.of(context).textTheme.bodySmall?.copyWith(color: context.tokens.fgMuted),
      );
}

/// 묶음 카드의 줄 — 스레드 모두에 적용되는 답만 적는다. 좁은 허락의 「이 스레드」는 거기서 묶음이 선 스레드로 읽힌다.
class BundleReach extends StatelessWidget {
  const BundleReach({super.key, required this.others, required this.wide, required this.canDeny});

  final int others;

  /// 스레드 모두에 적용되는 허락 버튼의 이름. 카드의 버튼 순서대로 준다.
  final List<String> wide;

  final bool canDeny;

  @override
  Widget build(BuildContext context) => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          for (final name in wide)
            Text(
              context.t.permReachAll(name, others + 1),
              key: const Key('perm-reach-wide'),
              style: Theme.of(context).textTheme.bodySmall?.copyWith(color: context.tokens.fgMuted),
            ),
          if (canDeny) DenyReach(others: others),
        ],
      );
}
