import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../state/ref_preview_cache.dart';
import '../time.dart';
import '../ui/parts.dart';
import '../ui/states.dart';
import '../ui/tokens.dart';
import 'message_link.dart';
import 'message_ref_chip.dart' show refExcerptLine;

/// 본문 속 글 링크(`harkroom://message/<uuid>`) — 이름 붙은 링크도 센다.
final _messageLink = RegExp(r'harkroom://message/([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})');

/// 글 링크가 **정확히 한 글**을 가리키면 그 id(시안 규칙 6). 계획 단계·첨부는 세지 않는다 — 계획 링크는
/// `harkroom://plan/…`, 첨부는 맨 uuid 라 이 꼴에 걸리지 않는다. 같은 글을 두 번 적은 것은 하나로 본다.
String? singleMessageLinkId(String body) {
  final ids = {for (final m in _messageLink.allMatches(body)) m.group(1)!.toLowerCase()};
  return ids.length == 1 ? ids.first : null;
}

/// 시트·카드에 보일 본문 — 서버 발췌(앞 120자, 원문 그대로)에서 멘션 토큰은 이름으로, 마크다운·링크는 벗긴다.
/// 줄은 남긴다(시트는 5줄, 카드는 2줄까지).
String refExcerptText(String raw, String Function(String id) nameOf) {
  return raw
      .split('\n')
      .map((l) => l
          .replaceAllMapped(RegExp(r'<@([^>\s]+)>'), (m) => '@${nameOf(m.group(1)!)}')
          .replaceAllMapped(RegExp(r'\[([^\]\n]+)\]\([^)\s]+\)'), (m) => m.group(1)!)
          .replaceAll(RegExp(r'^\s*(#{1,6}|>|[-*+]|\d+\.)\s+'), '')
          .replaceAll(RegExp(r'[*_~`]'), '')
          .trim())
      .where((l) => l.isNotEmpty)
      .join('\n');
}

/// 「# 채널 › 스레드」. 채널을 모르면(내 목록에 없는 공개 채널) 채널 칸을 뺀다.
String _crumb(AppState app, RefPreview p, Strings t) {
  final channelId = p.str('channelId');
  final name = app.channels.where((c) => c.id == channelId).firstOrNull?.name;
  final parts = [if (name != null) '# $name', if (p.str('threadRootId') != null) t.msgRefThread];
  return parts.join(' › ');
}

Future<void> _copyLink(BuildContext context, String messageId) async {
  final t = context.t;
  final messenger = ScaffoldMessenger.of(context);
  try {
    await Clipboard.setData(ClipboardData(text: 'harkroom://message/$messageId'));
  } on Object {
    if (context.mounted) showFailureToast(context, t.messageCopyFailed);
    return;
  }
  HapticFeedback.lightImpact().ignore();
  messenger
    ..removeCurrentSnackBar()
    ..showSnackBar(SnackBar(
      key: const Key('message-copied'),
      content: Text(t.messageLinkCopied),
      behavior: SnackBarBehavior.floating,
      duration: const Duration(seconds: 2),
    ));
}

/// 글 링크 칩을 탭하면 뜨는 미리보기 시트(시안 ②). 보던 자리는 그대로 두고, 끌어내리거나 바깥을 누르면 닫힌다.
///
/// - `ok`: 작성자·사람/에이전트·시각 · 「# 채널 › 스레드」 · 본문 5줄 · 첨부 수 · [원문으로 이동][스레드 열기][링크 복사].
///   「스레드 열기」는 답글일 때만 — 최상위 글은 원문으로 가는 곳이 곧 그 스레드다.
/// - 🔒·🗑·⛓·불러오지 못함: **작성자·채널·내용 없이** 고정 문구 + [링크 복사] 만(시안 규칙 7). 서버도 그 칸을 안 보낸다.
Future<void> showMessageRefSheet(BuildContext context, {required String messageId, required VoidCallback onOpen}) {
  final app = AppScope.read(context);
  return showModalBottomSheet<void>(
    context: context,
    useRootNavigator: true,
    showDragHandle: true,
    isScrollControlled: true,
    builder: (sheet) => ListenableBuilder(
      listenable: app.messagePreviews,
      builder: (sheet, _) => SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 0, HarkroomSize.gutter, 16),
          child: _SheetBody(
            messageId: messageId,
            preview: app.messagePreviews[messageId],
            failed: app.messagePreviews.failed(messageId),
            open: () {
              Navigator.of(sheet).pop();
              onOpen();
            },
            openThread: (channelId, rootId) {
              Navigator.of(sheet).pop();
              openMessageThread(context, channelId, rootId);
            },
            copy: () {
              Navigator.of(sheet).pop();
              _copyLink(context, messageId);
            },
          ),
        ),
      ),
    ),
  );
}

class _SheetBody extends StatelessWidget {
  const _SheetBody({
    required this.messageId,
    required this.preview,
    required this.failed,
    required this.open,
    required this.openThread,
    required this.copy,
  });

  final String messageId;
  final RefPreview? preview;
  final bool failed;
  final VoidCallback open;
  final void Function(String channelId, String rootId) openThread;
  final VoidCallback copy;

  @override
  Widget build(BuildContext context) {
    final app = context.app;
    final t = context.t;
    final k = context.tokens;
    final p = preview;
    final copyButton = _Action(key: const Key('msg-ref-sheet-copy'), icon: '⧉', label: t.msgRefCopyLink, onTap: copy);
    if (p == null || !p.ok) {
      final (icon, title, sub) = switch (p?.state) {
        'locked' => ('🔒', t.msgRefLocked, t.msgRefLockedSub),
        'deleted' => ('🗑', t.msgRefDeleted, t.msgRefDeletedSub),
        'missing' => ('⛓', t.msgRefMissing, t.msgRefMissingSub),
        _ => ('💬', t.msgRefFailed, t.msgRefFailedSub),
      };
      return Column(
        key: Key('msg-ref-sheet-hidden-$messageId'),
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(children: [
            Container(
              width: 28,
              height: 28,
              alignment: Alignment.center,
              decoration: BoxDecoration(
                color: k.surfaceSunken,
                border: Border.all(color: k.borderStrong, width: 0.5),
                borderRadius: BorderRadius.circular(7),
              ),
              child: Text(icon, style: const TextStyle(fontSize: 13)),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text(title, style: TextStyle(color: k.fg, fontSize: 15, fontWeight: FontWeight.w700)),
                Text(sub, style: TextStyle(color: k.fgMuted, fontSize: 12)),
              ]),
            ),
          ]),
          if (p?.state == 'locked') ...[
            const SizedBox(height: 10),
            DecoratedBox(
              decoration: BoxDecoration(
                color: k.surfaceSunken,
                border: Border.all(color: k.borderStrong, width: 0.5),
                borderRadius: BorderRadius.circular(10),
              ),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
                child: Text(t.msgRefLockedBody, style: TextStyle(color: k.fgMuted, fontSize: 13)),
              ),
            ),
          ],
          const SizedBox(height: 14),
          copyButton,
        ],
      );
    }
    final authorId = p.str('authorId') ?? '';
    final author = app.displayNameOf(authorId);
    final isAgent = app.accounts[authorId]?.isAgent ?? false;
    final at = DateTime.tryParse(p.str('createdAt') ?? '');
    final crumb = _crumb(app, p, t);
    final excerpt = refExcerptText(p.str('excerpt') ?? '', app.displayNameOf);
    final attachments = p.integer('attachmentCount') ?? 0;
    final channelId = p.str('channelId');
    final rootId = p.str('threadRootId');
    return Column(
      key: Key('msg-ref-sheet-ok-$messageId'),
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(children: [
          HarkroomAvatar(id: authorId, name: author, size: 28),
          const SizedBox(width: 10),
          Expanded(
            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              Text(author, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(color: k.fg, fontSize: 15, fontWeight: FontWeight.w700)),
              Text(
                [isAgent ? t.msgRefAgent : t.msgRefPerson, if (at != null) stampLabel(at, DateTime.now())].join(' · '),
                style: TextStyle(color: k.fgMuted, fontSize: 12),
              ),
            ]),
          ),
        ]),
        if (crumb.isNotEmpty) ...[
          const SizedBox(height: 10),
          Text(crumb, key: const Key('msg-ref-sheet-crumb'), style: TextStyle(color: k.fgMuted, fontSize: 12)),
        ],
        if (excerpt.isNotEmpty) ...[
          const SizedBox(height: 8),
          Text(excerpt, maxLines: 5, overflow: TextOverflow.ellipsis, style: TextStyle(color: k.fg, fontSize: 14.5, height: 1.55)),
        ],
        if (attachments > 0) ...[
          const SizedBox(height: 10),
          _FileTag(text: t.msgRefAttachments.replaceAll('{n}', '$attachments')),
        ],
        const SizedBox(height: 14),
        Row(children: [
          Expanded(child: _Action(key: const Key('msg-ref-sheet-open'), icon: '↗', label: t.msgRefOpen, onTap: open, primary: true)),
          if (rootId != null && channelId != null) ...[
            const SizedBox(width: 8),
            Expanded(child: _Action(key: const Key('msg-ref-sheet-thread'), icon: '💬', label: t.msgRefOpenThread, onTap: () => openThread(channelId, rootId))),
          ],
          const SizedBox(width: 8),
          Expanded(child: copyButton),
        ]),
      ],
    );
  }
}

class _FileTag extends StatelessWidget {
  const _FileTag({required this.text});
  final String text;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return DecoratedBox(
      decoration: BoxDecoration(color: k.surfaceSunken, border: Border.all(color: k.border), borderRadius: BorderRadius.circular(6)),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
        child: Text(text, style: TextStyle(color: k.fg, fontSize: 12)),
      ),
    );
  }
}

class _Action extends StatelessWidget {
  const _Action({super.key, required this.icon, required this.label, required this.onTap, this.primary = false});
  final String icon;
  final String label;
  final VoidCallback onTap;
  final bool primary;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final fg = primary ? k.surface : k.fg;
    return Material(
      color: primary ? k.fg : k.surface,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10), side: BorderSide(color: primary ? k.fg : k.border)),
      child: InkWell(
        borderRadius: BorderRadius.circular(10),
        onTap: onTap,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 8),
          child: Column(mainAxisSize: MainAxisSize.min, children: [
            Text(icon, style: TextStyle(color: fg, fontSize: 16)),
            const SizedBox(height: 2),
            // 본문 14.5 옆에서 작아 보이지 않게 13(designer n2).
            Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(color: fg, fontSize: 13)),
          ]),
        ),
      ),
    );
  }
}

/// 글 아래 카드(B, 시안 규칙 6) — 본문의 글 링크가 정확히 한 글일 때 [singleMessageLinkId] 로 고른 그 글.
/// 미리보기가 `ok` 일 때만 그린다(🔒·🗑·⛓·묻는 중·옛 서버면 아무것도 안 그린다). 누르면 시트.
class MessageRefCard extends StatelessWidget {
  const MessageRefCard({super.key, required this.messageId, required this.onOpen});

  final String messageId;
  final VoidCallback onOpen;

  @override
  Widget build(BuildContext context) {
    final app = context.app;
    final cache = app.messagePreviews;
    return ListenableBuilder(
      listenable: cache,
      builder: (context, _) {
        final p = cache[messageId];
        if (cache.unsupported || p == null || !p.ok) return const SizedBox.shrink();
        final t = context.t;
        final k = context.tokens;
        final authorId = p.str('authorId') ?? '';
        final author = app.displayNameOf(authorId);
        final at = DateTime.tryParse(p.str('createdAt') ?? '');
        final crumb = _crumb(app, p, t);
        final excerpt = refExcerptText(p.str('excerpt') ?? '', app.displayNameOf);
        final attachments = p.integer('attachmentCount') ?? 0;
        final head = [if (crumb.isNotEmpty) crumb, if (at != null) stampLabel(at, DateTime.now())].join(' · ');
        return Padding(
          padding: const EdgeInsets.only(top: 8),
          child: Semantics(
            button: true,
            label: t.msgRefSemantics.replaceAll('{author}', author).replaceAll('{excerpt}', refExcerptLine(p.str('excerpt') ?? '')),
            hint: t.msgRefHint,
            excludeSemantics: true,
            child: Material(
              color: k.surfaceRaised,
              shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(8), side: BorderSide(color: k.border)),
              clipBehavior: Clip.antiAlias,
              child: InkWell(
                key: Key('msg-ref-card-$messageId'),
                onTap: () => showMessageRefSheet(context, messageId: messageId, onOpen: onOpen),
                onLongPress: () {
                  HapticFeedback.mediumImpact().ignore();
                  onOpen();
                },
                child: DecoratedBox(
                  decoration: BoxDecoration(border: Border(left: BorderSide(color: k.borderStrong, width: 3))),
                  child: Padding(
                    padding: const EdgeInsets.fromLTRB(10, 8, 10, 8),
                    child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                      Row(children: [
                        HarkroomAvatar(id: authorId, name: author, size: 16),
                        const SizedBox(width: 6),
                        Flexible(
                          child: Text.rich(
                            TextSpan(children: [
                              TextSpan(text: author, style: TextStyle(color: k.fg, fontWeight: FontWeight.w600)),
                              if (head.isNotEmpty) TextSpan(text: ' · $head'),
                            ]),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(color: k.fgMuted, fontSize: 12),
                          ),
                        ),
                      ]),
                      if (excerpt.isNotEmpty) ...[
                        const SizedBox(height: 3),
                        Text(excerpt, maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(color: k.fg, fontSize: 13, height: 1.45)),
                      ],
                      if (attachments > 0) ...[
                        const SizedBox(height: 6),
                        _FileTag(text: t.msgRefAttachments.replaceAll('{n}', '$attachments')),
                      ],
                    ]),
                  ),
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}
