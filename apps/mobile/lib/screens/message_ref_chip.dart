import 'package:flutter/material.dart';

import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../ui/parts.dart';
import '../ui/tokens.dart';

/// 칩에 보일 본문 첫 줄 — 마크다운·멘션 토큰·링크를 걷고 [max] 자에서 「…」.
String refExcerptLine(String raw, {int max = 24}) {
  var s = raw.split('\n').map((l) => l.trim()).firstWhere((l) => l.isNotEmpty, orElse: () => '');
  s = s
      .replaceAllMapped(RegExp(r'\[([^\]\n]+)\]\([^)\s]+\)'), (m) => m.group(1)!)
      .replaceAll(RegExp(r'(https?|harkroom)://\S+'), '')
      .replaceAll(RegExp(r'<@[^>\s]+>'), '')
      .replaceAll(RegExp(r'(^|\s)@[A-Za-z0-9_-]{2,32}'), r' ')
      .replaceAll(RegExp(r'^\s*(#{1,6}|>|[-*+]|\d+\.)\s+'), '')
      .replaceAll(RegExp(r'[*_~`]'), '')
      .replaceAll(RegExp(r'\s+'), ' ')
      .trim();
  final runes = s.runes.toList();
  if (runes.length <= max) return s;
  return '${String.fromCharCodes(runes.take(max))}…';
}

/// 본문 속 `harkroom://message/<id>` 를 칩으로 그린다(계획 단계 칩과 같은 모양 — 가라앉은 면·1px 선·둥근 8).
///
/// 미리보기는 [AppState.messagePreviews] 에서 묻는다. 서버가 그 길을 모르면(404) **지금처럼 맨 링크**를
/// 그린다. 볼 수 없는 글(`locked`)은 작성자·채널·시각을 **싣지 않는다**(서버도 안 보낸다).
/// 누르면 지금처럼 그 글로 간다([onTap]).
class MessageRefChip extends StatelessWidget {
  const MessageRefChip({super.key, required this.messageId, required this.text, this.onTap, this.currentRootId});

  final String messageId;

  /// 본문에 적힌 링크 글자(맨 링크로 돌아갈 때 쓴다).
  final String text;
  final VoidCallback? onTap;

  /// 지금 보는 스레드의 뿌리 id. 같은 스레드의 글이면 꼬리에 「↑ 위 글」.
  final String? currentRootId;

  @override
  Widget build(BuildContext context) {
    final app = context.app;
    final cache = app.messagePreviews;
    return ListenableBuilder(
      listenable: cache,
      builder: (context, _) {
        final t = context.t;
        final k = context.tokens;
        if (cache.unsupported) {
          return GestureDetector(
            onTap: onTap,
            child: Text(text, key: Key('msg-ref-plain-$messageId'), style: TextStyle(color: k.link, decoration: TextDecoration.underline)),
          );
        }
        final p = cache[messageId];
        final failed = cache.failed(messageId);
        if (p == null && !failed) cache.request(messageId);
        const size = 12.5;
        final subtle = TextStyle(color: k.fgSubtle, fontSize: size);
        var dashed = false;
        String? semantics;
        Widget body;
        if (failed) {
          body = Text('💬 ${t.msgRefFailed}', key: Key('msg-ref-failed-$messageId'), style: subtle, maxLines: 1, overflow: TextOverflow.ellipsis);
        } else if (p == null) {
          body = Container(
            key: Key('msg-ref-loading-$messageId'),
            width: 96,
            height: 8,
            decoration: BoxDecoration(color: k.border, borderRadius: BorderRadius.circular(4)),
          );
        } else if (p.state == 'locked') {
          dashed = true;
          body = Text('🔒 ${t.msgRefLocked}', key: Key('msg-ref-locked-$messageId'), style: subtle, maxLines: 1);
        } else if (p.state == 'deleted') {
          dashed = true;
          body = Text('🗑 ${t.msgRefDeleted}',
              key: Key('msg-ref-deleted-$messageId'),
              style: subtle.copyWith(decoration: TextDecoration.lineThrough, decorationThickness: 1.5),
              maxLines: 1);
        } else if (!p.ok) {
          dashed = true;
          body = Text('⛓ ${t.msgRefMissing}', key: Key('msg-ref-missing-$messageId'), style: subtle, maxLines: 1);
        } else {
          final authorId = p.str('authorId') ?? '';
          final author = app.displayNameOf(authorId);
          final excerpt = refExcerptLine(p.str('excerpt') ?? '');
          final root = p.str('threadRootId') ?? p.id;
          final same = currentRootId != null && root == currentRootId;
          semantics = t.msgRefSemantics.replaceAll('{author}', author).replaceAll('{excerpt}', excerpt);
          body = Row(mainAxisSize: MainAxisSize.min, children: [
            HarkroomAvatar(id: authorId, name: author, size: 16),
            const SizedBox(width: 5),
            Flexible(
              child: Text.rich(
                TextSpan(children: [
                  TextSpan(text: author, style: TextStyle(color: k.fg, fontSize: size, fontWeight: FontWeight.w600)),
                  if (excerpt.isNotEmpty) TextSpan(text: ' · $excerpt', style: TextStyle(color: k.fgMuted, fontSize: size)),
                  if (same) TextSpan(text: ' · ${t.msgRefAbove}', style: subtle),
                ]),
                key: Key('msg-ref-ok-$messageId'),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
            ),
          ]);
        }
        Widget chip = LayoutBuilder(builder: (context, c) {
          final maxW = c.maxWidth.isFinite ? c.maxWidth : MediaQuery.sizeOf(context).width * 0.72;
          return ConstrainedBox(
            constraints: BoxConstraints(maxWidth: maxW, minHeight: 22),
            child: DecoratedBox(
              key: Key('msg-ref-chip-$messageId'),
              decoration: BoxDecoration(
                color: dashed ? Colors.transparent : k.surfaceSunken,
                border: Border.all(color: k.border, strokeAlign: BorderSide.strokeAlignInside, width: dashed ? 0.5 : 1),
                borderRadius: BorderRadius.circular(8),
              ),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
                child: Row(mainAxisSize: MainAxisSize.min, children: [Flexible(child: body)]),
              ),
            ),
          );
        });
        if (onTap != null) {
          chip = InkWell(borderRadius: BorderRadius.circular(8), onTap: onTap, child: chip);
        }
        return Semantics(
          label: semantics,
          button: onTap != null,
          excludeSemantics: semantics != null,
          child: chip,
        );
      },
    );
  }
}

/// 본문 속 첨부 id 를 `📎 파일명 · 42KB` 칩으로. 요약이 `ok` 일 때만 칩이고, 그 밖(묻는 중·없음·옛 서버)은
/// **글자 그대로** 둔다.
class AttachmentRefChip extends StatelessWidget {
  const AttachmentRefChip({super.key, required this.attachmentId, required this.text});

  final String attachmentId;
  final String text;

  @override
  Widget build(BuildContext context) {
    final cache = context.app.attachmentPreviews;
    return ListenableBuilder(
      listenable: cache,
      builder: (context, _) {
        final k = context.tokens;
        final p = cache[attachmentId];
        if (p == null && !cache.unsupported) cache.request(attachmentId);
        if (p == null || !p.ok) return Text(text, key: Key('att-ref-plain-$attachmentId'));
        final name = p.str('filename') ?? '';
        final size = formatRefBytes(p.integer('sizeBytes') ?? 0);
        return DecoratedBox(
          key: Key('att-ref-chip-$attachmentId'),
          decoration: BoxDecoration(
            color: k.surfaceSunken,
            border: Border.all(color: k.border, strokeAlign: BorderSide.strokeAlignInside),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
            child: Text('📎 $name · $size',
                maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(color: k.fg, fontSize: 12.5)),
          ),
        );
      },
    );
  }
}

/// `42KB`·`1.2MB` 꼴.
String formatRefBytes(int n) {
  if (n < 1024) return '${n}B';
  if (n < 1024 * 1024) return '${(n / 1024).round()}KB';
  return '${(n / (1024 * 1024)).toStringAsFixed(1)}MB';
}
