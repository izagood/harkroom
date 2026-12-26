import 'package:flutter/material.dart';

import '../api/permission_card.dart';
import '../i18n/i18n.dart';
import '../ui/tokens.dart';

/// 🔑 위임장 칩. 이름이 비면(뿌리 채널을 이 채널 청중이 다 보지 못함) 「🔑 위임장 · @소유자 · MM-DD 시작」.
class MandateChip extends StatelessWidget {
  const MandateChip({super.key, required this.mandate, this.ownerHandle});

  final PermissionCardMandate mandate;
  final String? ownerHandle;

  static String? mmdd(String? iso) {
    final at = iso == null ? null : DateTime.tryParse(iso)?.toLocal();
    if (at == null) return null;
    return '${at.month.toString().padLeft(2, '0')}-${at.day.toString().padLeft(2, '0')}';
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final tok = context.tokens;
    final date = mmdd(mandate.startedAt);
    final parts = <String>[
      if (mandate.name.isNotEmpty) mandate.name else t.permMandateChip,
      if (mandate.name.isEmpty && ownerHandle != null) '@$ownerHandle',
      if (date != null) mandate.name.isEmpty ? t.permMandateStarted(date) : date,
    ];
    return Container(
      key: const Key('perm-mandate-chip'),
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
      decoration: BoxDecoration(
        color: tok.accentSurface,
        borderRadius: BorderRadius.circular(999),
        border: Border.all(color: tok.border),
      ),
      child: Text(
        '🔑 ${parts.join(' · ')}',
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
        style: Theme.of(context).textTheme.labelMedium?.copyWith(color: tok.accentText),
      ),
    );
  }
}

/// 일에 더하는 카드의 「어느 일」을 받은 상태.
enum CardWorkLoad { loading, failed, ready }

/// 어느 일에 더하나 — 볼 수 있는 사람에게만 이름과 링크를 주고, 볼 수 없으면 볼 수 없다는 말만 한다(데스크톱 `WorkBox` 와 같다).
class CardWorkBox extends StatelessWidget {
  const CardWorkBox({
    super.key,
    required this.load,
    required this.work,
    required this.ended,
    required this.mine,
    this.agentHandle,
    this.span,
    this.denyOnlyText,
    required this.onRetry,
    required this.onOpen,
  });

  final CardWorkLoad load;
  final CardWork? work;
  final bool ended;

  /// 「내가 시켰거나」로 적을 사람인가.
  final bool mine;
  final String? agentHandle;

  /// 더하기의 기한(「7일」). 모르면 줄을 그리지 않는다.
  final String? span;

  /// [거절]만 남았을 때의 까닭과 다음 길.
  final String? denyOnlyText;
  final VoidCallback onRetry;
  final void Function(String messageId) onOpen;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final tok = context.tokens;
    final theme = Theme.of(context);
    final body = theme.textTheme.bodySmall?.copyWith(color: tok.fg);
    final muted = theme.textTheme.bodySmall?.copyWith(color: tok.fgMuted);
    final w = work;
    final name = w?.name == null || w!.name!.isEmpty ? t.permWorkUnnamed : w.name!;
    final Widget what = switch (load) {
      CardWorkLoad.loading => Text(t.permWorkLoading, style: muted),
      CardWorkLoad.failed => Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(t.permWorkFailed, style: muted),
            TextButton(
              key: const Key('perm-work-retry'),
              style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44)),
              onPressed: onRetry,
              child: Text(t.commonRetry),
            ),
          ],
        ),
      CardWorkLoad.ready when !(w?.visible ?? false) => Text(ended ? t.permWorkHiddenEnded : t.permWorkHidden, style: muted),
      CardWorkLoad.ready when w!.messageId != null => InkWell(
          key: const Key('perm-work-link'),
          onTap: () => onOpen(w.messageId!),
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 44),
            child: Align(
              alignment: Alignment.centerLeft,
              heightFactor: 1,
              child: Text(name, style: body?.copyWith(color: tok.accentText, decoration: TextDecoration.underline)),
            ),
          ),
        ),
      CardWorkLoad.ready => Text(name, style: body),
    };
    // 더할 수 있는 사람과 더한 뒤에만 — 버튼 없는 사람에게는 [이번 한 번]의 범위로 읽힌다.
    final applies = ended || (w?.canAdd ?? false);
    final note = ended || w == null || !w.visible
        ? null
        : switch (w.why) {
            'closed' => t.permWorkClosed,
            'not_requester' => t.permWorkNotMine,
            'not_pending' => t.permWorkNotPending,
            'cannot_decide' => t.permErrForbidden,
            _ => null,
          };
    Widget row(String label, Widget value) => Padding(
          padding: const EdgeInsets.only(bottom: 6),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [Text(label, style: theme.textTheme.labelSmall?.copyWith(color: tok.fgMuted)), value],
          ),
        );
    return Container(
      key: const Key('perm-work'),
      width: double.infinity,
      padding: const EdgeInsets.fromLTRB(10, 10, 10, 4),
      decoration: BoxDecoration(
        color: tok.surfaceSunken,
        borderRadius: BorderRadius.circular(8),
        border: Border.all(color: tok.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          row(t.permWorkRow, what),
          if (applies)
            row(
              ended ? t.permWorkApplies : '${t.permWorkApplies} · ${t.permWorkAdd}',
              Column(
                key: const Key('perm-work-applies'),
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(mine ? t.permWorkAppliesMine : t.permWorkAppliesTheirs, style: body),
                  Text(agentHandle == null ? t.permWorkAgentUnnamed : t.permWorkAgent(agentHandle!), style: muted),
                ],
              ),
            ),
          if (applies && span != null)
            row(
              ended ? t.permWorkUntilRow : '${t.permWorkUntilRow} · ${t.permWorkAdd}',
              Text(t.permWorkUntil(span!), key: const Key('perm-work-until'), style: body),
            ),
          if (note != null) Padding(padding: const EdgeInsets.only(bottom: 6), child: Text(note, key: const Key('perm-work-note'), style: muted)),
          if (denyOnlyText != null)
            Padding(padding: const EdgeInsets.only(bottom: 6), child: Text(denyOnlyText!, key: const Key('perm-work-deny-only'), style: body)),
        ],
      ),
    );
  }
}

/// 더할 줄 — cap 알약 · 고정폭 scope · 한도 칩.
class PermissionLineBox extends StatelessWidget {
  const PermissionLineBox({super.key, required this.line, this.limits, this.once, this.warnings = const []});

  final PermissionCardLine line;
  final PermissionCardLimits? limits;
  final PermissionCardOnce? once;

  /// H4: 그릴 경고 코드(이미 순서대로). 한도 칩 아래 줄을 갈라 「⚠ 머리 — 까닭」 문장으로 그린다.
  final List<String> warnings;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final tok = context.tokens;
    final theme = Theme.of(context);
    final l = limits;
    final chips = <String>[
      if (once != null) 'PR #${once!.number}',
      if (once != null) 'head ${once!.headSha.length > 7 ? once!.headSha.substring(0, 7) : once!.headSha}',
      if (once == null && l?.pr != null) 'PR #${l!.pr}',
      if (once == null && l?.head != null) 'head ${l!.head!.length > 7 ? l.head!.substring(0, 7) : l.head!}',
      if (l?.turn == true) t.permLimitTurn,
      if (l?.untilMs != null)
        l!.untilMs! >= 86400000 ? t.permLimitDays((l.untilMs! / 86400000).round()) : t.permLimitHours((l.untilMs! / 3600000).ceil()),
      if (l?.uses != null) t.permLimitUses(l!.uses!),
      if (l?.ciOverride == true || (once?.ci ?? false)) t.permLimitCi,
    ];
    return Container(
      key: const Key('perm-line'),
      width: double.infinity,
      padding: const EdgeInsets.all(10),
      decoration: BoxDecoration(
        color: tok.surfaceSunken,
        borderRadius: BorderRadius.circular(8),
        border: Border.all(color: tok.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Wrap(
            spacing: 6,
            runSpacing: 4,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Container(
                key: const Key('perm-cap'),
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
                decoration: BoxDecoration(color: tok.surfaceInverse, borderRadius: BorderRadius.circular(4)),
                child: Text(line.cap, style: theme.textTheme.labelSmall?.copyWith(color: tok.fgOnInverse, fontWeight: FontWeight.w700)),
              ),
              Text(line.scope, key: const Key('perm-scope'), style: theme.textTheme.bodySmall?.copyWith(fontFamily: 'Menlo', fontFamilyFallback: const ['Courier'], color: tok.fg)),
            ],
          ),
          if (chips.isNotEmpty) ...[
            const SizedBox(height: 6),
            Wrap(
              spacing: 6,
              runSpacing: 4,
              children: [
                for (final c in chips)
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
                    decoration: BoxDecoration(border: Border.all(color: tok.border), borderRadius: BorderRadius.circular(999), color: tok.surface),
                    child: Text(c, style: theme.textTheme.labelSmall?.copyWith(color: tok.fgMuted)),
                  ),
              ],
            ),
          ],
          if (warnings.isNotEmpty) ...[
            const SizedBox(height: 6),
            Divider(height: 1, thickness: 1, color: tok.border),
            const SizedBox(height: 4),
            for (final w in warnings)
              Padding(
                key: Key('perm-warning-$w'),
                padding: const EdgeInsets.only(top: 2),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('⚠ ', style: theme.textTheme.labelSmall?.copyWith(color: tok.warning)),
                    Expanded(
                      child: Text.rich(
                        TextSpan(children: [
                          TextSpan(text: t.permWarnHead(w), style: const TextStyle(fontWeight: FontWeight.w600)),
                          TextSpan(text: ' — ${t.permWarnWhy(w)}'),
                        ]),
                        style: theme.textTheme.labelSmall?.copyWith(color: tok.warning),
                      ),
                    ),
                  ],
                ),
              ),
          ],
        ],
      ),
    );
  }
}
