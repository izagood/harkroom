import 'package:flutter/material.dart';

import '../api/models.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../ui/parts.dart';
import '../ui/tokens.dart';

/// 「누구의 일」 — 이 일을 누가 시켰는지. 데스크톱 `RequesterChip.tsx` 와 같은 말이다.
///
/// 누구를 보여도 되는지는 서버가 정한다. 여기서는 받은 것만 그린다. 모르는 몫은 점선 대신 `?` 와 경고 선으로 따로 세운다 —
/// 「내가 시킨 일」로 치지 않는다.
class RequesterChips extends StatelessWidget {
  const RequesterChips({super.key, required this.by});

  final AgentTurnRequester by;

  static const _nameMax = 16;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final app = context.app;
    final me = app.me?.id;
    final ids = {...by.accountIds};
    final mine = me != null && ids.contains(me);
    final others = [for (final id in ids) if (id != me) id];
    String full(String id) {
      final a = app.accounts[id];
      return a == null ? t.agentTurnsBySomeone : (a.displayName.isNotEmpty ? a.displayName : a.handle);
    }

    // 긴 이름은 이름만 줄인다 — 통째로 자르면 「시킨 일」이 사라져 무슨 표시인지 모른다.
    String short(String id) {
      final c = full(id).characters;
      return app.accounts[id] != null && c.length > _nameMax ? '${c.take(_nameMax - 1)}…' : c.string;
    }

    String? say(String Function(String) name) {
      if (others.isEmpty) return mine ? t.requestedMine : null;
      if (mine) return others.length == 1 ? t.agentTurnsByMeAnd(name(others[0])) : t.agentTurnsByMeAndMany('${others.length}');
      return switch (others.length) {
        1 => t.agentTurnsByName(name(others[0])),
        2 => t.agentTurnsByTwo(name(others[0]), name(others[1])),
        _ => t.agentTurnsByMany(name(others[0]), '${others.length - 1}'),
      };
    }

    final label = say(short);
    final onlyMe = mine && others.isEmpty;
    Widget chip(Key key, Color line, Color fg, List<Widget> lead, String text, String aria) => Semantics(
          label: aria,
          excludeSemantics: true,
          child: Container(
            key: key,
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
            decoration: BoxDecoration(border: Border.all(color: line), borderRadius: BorderRadius.circular(12)),
            child: Row(mainAxisSize: MainAxisSize.min, children: [
              ...lead,
              const SizedBox(width: 4),
              Flexible(child: Text(text, style: TextStyle(fontSize: HarkroomType.meta, fontWeight: FontWeight.w500, color: fg))),
            ]),
          ),
        );
    return Padding(
      padding: const EdgeInsets.only(top: 4),
      child: Wrap(spacing: 6, runSpacing: 4, children: [
        if (label != null)
          chip(
            const Key('requested-by'),
            onlyMe ? k.link : k.borderStrong,
            onlyMe ? k.link : k.fg,
            onlyMe
                ? [Text('■', style: TextStyle(fontSize: HarkroomType.meta, color: k.link))]
                : [for (final id in [if (mine) me, ...others].take(2)) HarkroomAvatar(id: id, name: full(id), size: 16)],
            label,
            say(full)!,
          ),
        if (by.unknown)
          chip(const Key('requested-by-unknown'), k.warningBorder, k.warning,
              [Text('?', style: TextStyle(fontSize: HarkroomType.meta, fontWeight: FontWeight.w700, color: k.warning))], t.agentTurnsByUnknown, t.agentTurnsByUnknown),
      ]),
    );
  }
}
