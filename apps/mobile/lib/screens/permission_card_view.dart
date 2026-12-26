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

/// 더할 줄 — cap 알약 · 고정폭 scope · 한도 칩.
class PermissionLineBox extends StatelessWidget {
  const PermissionLineBox({super.key, required this.line, this.limits, this.once, this.warnings = const [], this.notes = const []});

  /// 줄 상자 맨 아래의 7일 줄들 — (경고인가, 굵은 머리, 까닭).
  final List<(bool, String?, String)> notes;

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
          if (notes.isNotEmpty) ...[
            // 위에 경고 목록이 있으면 한 목록으로 잇는다.
            if (warnings.isEmpty) ...[
              const SizedBox(height: 6),
              Divider(height: 1, thickness: 1, color: tok.border),
              const SizedBox(height: 4),
            ],
            for (final (warn, head, why) in notes)
              Padding(
                padding: const EdgeInsets.only(top: 2),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(warn ? '⚠ ' : '· ', style: theme.textTheme.labelSmall?.copyWith(color: warn ? tok.warning : tok.fgMuted)),
                    Expanded(
                      child: Text.rich(
                        TextSpan(children: [
                          if (head != null) TextSpan(text: '$head — ', style: TextStyle(fontWeight: FontWeight.w600, color: warn ? null : tok.fg)),
                          TextSpan(text: why),
                        ]),
                        style: theme.textTheme.labelSmall?.copyWith(color: warn ? tok.warning : tok.fgMuted),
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

/// 명령 카드의 7일 이야기(designer 시안 v2) — 경고 · 통하는 범위 · 단추가 없는 까닭. 정할 수 없는 사람에게는 못 읽은 명령의 경고만.
List<(bool, String?, String)> weekNotes(Strings t, CommandApproval? a, {required bool deciding, required bool askedByMe, String? askerName}) {
  if (a == null) return const [];
  return [
    if (a.noWeek == 'unread') (true, t.permUnreadHead, t.permUnreadWhy),
    if (deciding && a.week && a.runsFileCode) (true, t.permWeekHead, t.permWeekRunsFileCode),
    if (deciding && a.week && a.byPrincipal && !askedByMe && askerName != null) (false, null, t.permWeekScopeAsker(askerName)),
    if (deciding && a.week && !a.byPrincipal) (false, null, t.permWeekScopeAnyone),
    if (deciding && !a.week && a.noWeek != null) (false, t.permNoWeekHead, t.permNoWeekWhy(a.noWeek!)),
  ];
}

/// 「시킨 사람 · 이름 @핸들 [표지]」 — 색이 아니라 글자로 가른다.
class AskerRow extends StatelessWidget {
  const AskerRow({super.key, this.name, this.handle, required this.tag, required this.strong});
  final String? name;
  final String? handle;
  final String tag;
  final bool strong;

  @override
  Widget build(BuildContext context) {
    final tok = context.tokens;
    final style = Theme.of(context).textTheme.bodySmall;
    return Wrap(
      key: const Key('perm-asker'),
      spacing: 6,
      runSpacing: 2,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: [
        Text(context.t.ownerAskAskedBy, style: style?.copyWith(color: tok.fgMuted)),
        if (name != null) Text(name!, style: style?.copyWith(color: tok.fg)),
        if (handle != null) Text('@$handle', style: style?.copyWith(color: tok.fgMuted)),
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
          decoration: BoxDecoration(border: Border.all(color: strong ? tok.fg : tok.border, width: strong ? 1.5 : 1), borderRadius: BorderRadius.circular(4)),
          child: Text(tag, style: style?.copyWith(color: strong ? tok.fg : tok.fgMuted, fontWeight: strong ? FontWeight.w600 : null)),
        ),
      ],
    );
  }
}
