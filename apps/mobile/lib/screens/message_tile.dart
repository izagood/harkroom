import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';

import '../api/agent_meta.dart';
import '../api/models.dart';
import '../api/owner_ask.dart';
import '../api/setting_ask.dart';
import '../api/thread_plan.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../time.dart';
import '../ui/parts.dart';
import '../ui/tokens.dart';
import '../ui/states.dart';
import '../mention/render.dart';
import '../markdown/markdown_view.dart';
import 'ask_card.dart' show permissionCardBody;
import '../a2ui/a2ui_view.dart';
import '../a2ui/card_ui_view.dart';
import '../api/ask.dart' show AskMeta;
import 'attachments.dart';
import 'device_wait.dart';
import 'message_link.dart';
import 'message_ref_chip.dart';
import 'message_ref_sheet.dart';
import 'saved_screen.dart';
import '../i18n/system_text.dart';
import 'system_line.dart';
import 'thread_plan_sheet.dart';
import 'channel_elsewhere.dart';

/// 말풍선 한 줄. **채널 화면과 스레드 화면이 같은 것을 쓴다.**
///
/// 두 벌로 두면 한쪽에만 리액션이 붙거나 한쪽만 작성자를 다르게 그리게 된다 — 같은
/// 메시지가 화면마다 달라 보이는 것이 사람이 앱을 못 믿게 되는 가장 빠른 길이다.
class MessageTile extends StatelessWidget {
  const MessageTile({
    super.key,
    required this.message,
    this.onOpenThread,
    this.onReplyInThread,
    this.continued = false,
    this.card,
  });

  final MessageRow message;

  /// 스레드로 들어가는 길. **스레드 화면 안에서는 `null`** 이다 — 이미 그 안이라
  /// 들어갈 곳이 없다.
  final void Function()? onOpenThread;

  /// 「스레드에서 답글」 — 스레드를 열면서 작성칸에 키보드까지 올린다. 채널 화면의 **최상위
  /// 글**에만 준다(답글·스레드 화면 안에서는 `null` 이고, 시트에 그 줄이 서지 않는다).
  final void Function()? onReplyInThread;

  /// 같은 사람이 이어 말한 줄이다 — 아바타·이름·시각을 빼고 본문만 아바타 뒤에 붙인다.
  final bool continued;

  /// 본문 **아래에 덧붙는** 카드(ask·보고·실패). 카드는 메시지를 대신하지 않는다 —
  /// 대신하면 무엇을 묻는지(본문)와 누가 물었는지(이름)가 화면에서 사라진다(designer #976).
  final Widget? card;

  /// 메시지 기능 바(designer 설계 2판 1단계). 길게 누르면 시트, 채널에서 탭하면 스레드.
  /// 채널 최상위와 스레드 답글이 이 한 줄을 같이 쓰므로 두 곳 다 된다. 본문 안 링크·칩·첨부·
  /// 코드는 각자의 제스처가 먼저 잡는다(안쪽 인식기가 이긴다).
  @override
  Widget build(BuildContext context) => _Pressable(
        message: message,
        // 시스템 글은 사람의 말이 아니라 스레드를 열 까닭이 없다 — 탭도 시트처럼 끈다(designer n2).
        onTap: message.kind == MessageKind.system ? null : onOpenThread,
        onReplyInThread: onReplyInThread,
        builder: (context, lit) => _row(context, lit),
      );

  /// [lit] — 누르는 중이거나 그 줄의 시트가 떠 있다. 칠하는 것은 **말 부분**(이름·본문)뿐이다:
  /// 줄 전체를 사각으로 덮으면 아바타·그림·리액션·답글 줄까지 회색 판 하나로 뭉개져, 어느
  /// 말을 집었는지가 오히려 흐려진다(소유자, TestFlight IMG_4971). 본문 없는 글(첨부만)은
  /// 첨부가 곧 말이라 첨부까지 감싼다(카드가 없을 때만 — 순서는 언제나 카드 → 첨부).
  Widget _row(BuildContext context, bool lit) {
    final app = context.app;
    final t = context.t;
    final k = context.tokens;
    final author = app.accounts[message.authorId];
    // 소유자 확인 카드는 카드가 다 말한다 — 서버가 옛 앱과 알림에 쓴 본문은 카드를 못 그릴 때만 보인다.
    final body = card != null && (OwnerAsk.read(message.meta) != null || SettingAsk.read(message.meta) != null) ? '' : permissionCardBody(displayBody(message, app.accounts, unknownMention: t.mentionUnknown, unknownAccount: t.systemAccountUnknown, t: t), message.meta, t: t).trim();
    final denied = _deniedHandles(message.meta);
    // 본문 없는 글은 첨부가 곧 말이라 강조 안에 넣는다. 카드가 있으면 넣지 않는다 — 넣으면
    // 카드 → 첨부 순서가 뒤집힌다(security n2).
    final attachmentsInGlow = body.isEmpty && card == null;

    // 담아 둔 글은 줄 전체에 **왼쪽 띠 + 옅은 면**(데스크톱과 같은 B안, 2026-10-14). 띠가 늘 같은 x
    // 에 서니 훑을 때 잡히고, 이어 말한 줄(머리 없음)에도 같은 규칙이 선다. 띠는 DecoratedBox 의
    // 선이라 자식을 밀지 않는다(데스크톱의 안쪽 그림자와 같다) — 담고 풀 때 아바타·본문이 그대로다.
    final saved = app.isSaved(message.id);
    // 「꼭 이 연결로」 때문에 시작하지 않은 턴 — 실패 카드 대신 기록 줄 한 줄(경고색 ✕)로 그린다.
    final pickStop = turnPickStopText(message, app.accounts, t);
    final shape = pickStop != null ? SystemLineShape.record : systemLineShape(message);
    // 기록 줄(시스템 줄 C안) — 이름줄·얼굴 없이 아이콘 + 작은 한 줄. 화면 읽기에는 「시스템 알림」 이 먼저 간다(c2).
    if (shape == SystemLineShape.record) {
      // 에이전트 그림 누름 줄은 누른 사람을 앞에 — 「✓ 누른 사람 · 「라벨」 · 방금」(선택지 A안 #6). 일으킨 계정이 곧 누른 사람이다.
      // 자격 길 줄 중 단계 넘어감(⤵)만 아이콘과 글자에 경고색을 입힌다. ↪↩⤴ 는 흐린 글자(아이콘으로 가른다).
      final recordColor = switch (pickStop != null ? SystemRecordTone.tier : systemRecordTone(message)) {
        SystemRecordTone.tier => k.warning,
        null => k.fgMuted,
      };
      final recordBody = pickStop ?? (message.meta['uiAction'] is Map
          ? '${app.accounts.containsKey(message.authorId) ? app.displayNameOf(message.authorId) : t.systemAccountUnknown} · $body'
          : body);
      return Padding(
        key: Key('message-${message.id}'),
        padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 6, HarkroomSize.gutter, 6),
        child: Semantics(
          label: '${t.systemNotice}: $recordBody',
          excludeSemantics: true,
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(
                width: HarkroomSize.avatar,
                child: Text(pickStop != null ? '✕' : systemRecordIcon(message), key: Key('system-icon-${message.id}'),
                    textAlign: TextAlign.center, style: TextStyle(fontSize: HarkroomType.meta, color: recordColor)),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Text.rich(
                  key: Key('system-record-${message.id}'),
                  TextSpan(children: [
                    TextSpan(text: recordBody),
                    TextSpan(text: '${message.meta['uiAction'] is Map ? ' · ' : '  '}${agoLabel(message.createdAt, DateTime.now().toUtc(), t)}',
                        style: TextStyle(color: k.fgMuted.withValues(alpha: 0.8))),
                  ]),
                  style: TextStyle(fontSize: HarkroomType.meta, color: recordColor),
                ),
              ),
            ],
          ),
        ),
      );
    }
    final endedLine = deviceEndedLine(message, app.displayNameOf, t);
    final row = Padding(
      key: Key('message-${message.id}'),
      padding: EdgeInsets.fromLTRB(
          HarkroomSize.gutter, continued ? 1 : 8, HarkroomSize.gutter, 2),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // 이어 말한 줄도 **같은 폭을 비워 둔다** — 본문이 아바타 뒤로 줄을 맞춰야 한 사람의
          // 말로 읽힌다.
          if (continued)
            const SizedBox(width: HarkroomSize.avatar)
          else
            // 응답 줄의 얼굴은 누구의 것도 아니다 — 점선 ⚙ 타일(C안).
            shape == SystemLineShape.response
                ? const _SystemFace()
                : HarkroomAvatar(id: message.authorId, name: author?.handle ?? app.displayNameOf(message.authorId)),
          const SizedBox(width: 10),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                PressGlow(
                  key: Key('message-glow-${message.id}'),
                  lit: lit,
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      // 담아 둔 글의 「저장됨」은 이름줄 끝에 선다(_Header) — 위에 줄을 따로 세우면 그 줄의
                      // 세로 위치가 앞 글 길이를 따라 흔들린다. 이어 말한 줄은 머리가 없으니 띠만 말한다.
                      if (shape == SystemLineShape.response) ...[
                        _SystemHeader(message: message),
                        if (endedLine == null) _SystemChip(message: message),
                      ] else if (!continued)
                        _Header(message: message, isAgent: author?.isAgent == true, saved: saved),
                      // 작은 마크다운(코드·목록·인용·굵게·링크). 모르는 것은 글자 그대로 둔다.
                      // 번역된 시스템 줄은 **글로만** 그린다 — 인자에 바깥 글자(경로·저장소 이름)가 들어가므로
                      // 마크다운·링크를 지나지 않는다(security C4, i18n P5 ③).
                      if (endedLine != null)
                        DeviceEndedBody(text: endedLine.text, callId: endedLine.callId)
                      else if (body.isNotEmpty && (systemText(message, app.accounts, t) != null || LoopStall.read(message.meta) != null || stuckCardText(message, t) != null))
                        Text(body, key: Key('system-i18n-${message.id}'))
                      else if (body.isNotEmpty && automationName(message.meta) != null)
                        // 자동화 글(시안 v2) — 「⚡ 이름 ›」 알약 한 줄로 접는다. 누르면 같은 본문이 그 자리에 펼쳐진다.
                        AutomationPill(
                          key: Key('automation-pill-${message.id}'),
                          name: automationName(message.meta)!,
                          child: messageMarkdownBody(context, body, message, inThread: onOpenThread == null),
                        )
                      else if (body.isNotEmpty)
                        messageMarkdownBody(context, body, message, inThread: onOpenThread == null),
                      if (denied.isNotEmpty) _MentionDenied(handles: denied),
                      if (attachmentsInGlow) AttachmentStrip(attachments: message.attachments, message: message),
                    ],
                  ),
                ),
                if (card != null) Padding(padding: const EdgeInsets.only(top: 6), child: card),
                if (message.meta['deviceWaitCard'] case {'lineId': final String line} when AskMeta.read(message.meta)?.isOpen == true)
                  DeviceCardOwner(lineId: line),
                // 그림(`ui`)은 본문 다음, 첨부·반응 앞(디자인 1). 그릴 수 없으면 점선 한 줄이 된다.
                // 시스템 줄에는 그리지 않는다(데스크톱 `!isSystem` 과 같다 — R5 security 조건 10).
                if (showsMessageUi(message))
                  Padding(padding: const EdgeInsets.only(top: 6), child: A2uiTierView.agent(message: message)),
                if (!attachmentsInGlow) AttachmentStrip(attachments: message.attachments, message: message),
                if (message.reactions.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(top: 6),
                    child: _Reactions(message: message),
                  ),
                if (onOpenThread != null && _replyLabel(t, message) != null)
                  // 스레드 요약 줄(개정판 3.3): 참여자 아바타 몇 개 · 「답글 n개」 · 마지막 답글 시각.
                  InkWell(
                    key: Key('thread-open-${message.id}'),
                    onTap: onOpenThread,
                    borderRadius: BorderRadius.circular(HarkroomRadius.row),
                    child: ConstrainedBox(
                      constraints: const BoxConstraints(minHeight: 32),
                      child: planTone(message.planProgress) == PlanTone.empty
                          ? _summaryRow(context, app, t, k, message.participantIds.length, null, null)
                          // 칩이 서면 좁은 폭에서 무엇을 줄일지 잰다(시안 v3). 칩이 없는 줄은 예전 그대로다.
                          : LayoutBuilder(
                              builder: (context, box) {
                                final layout = PlanSummaryLayout.of(
                                  context,
                                  box.maxWidth,
                                  _replyLabel(t, message)!,
                                  _replyStyle(k),
                                  message.planProgress!,
                                  math.min(3, message.participantIds.length),
                                  undisposed: message.planProgress!.undisposed ?? 0,
                                );
                                return _summaryRow(context, app, t, k, layout.avatars, layout.replyMax, layout.chipMax);
                              },
                            ),
                    ),
                  ),
              ],
            ),
          ),
        ],
      ),
    );
    if (!saved) return row;
    return DecoratedBox(
      key: Key('saved-band-${message.id}'),
      decoration: BoxDecoration(
        color: k.savedSurface,
        border: Border(left: BorderSide(color: k.saved, width: _savedBand)),
      ),
      child: row,
    );
  }

  /// 서버가 붙인 "부르지 않은 이름들". 형식이 깨졌으면 없는 것으로 본다.
  static List<String> _deniedHandles(Map<String, Object?> meta) {
    final raw = meta['mentionDenied'];
    if (raw is! List) return const [];
    return raw.whereType<String>().where((h) => h.isNotEmpty).toList(growable: false);
  }

  TextStyle _replyStyle(HarkroomTokens k) => TextStyle(color: k.link, fontWeight: FontWeight.w600, fontSize: 13);

  /// 스레드 요약 줄: 참여자 아바타 몇 개 · 「답글 n개」 · 계획 칩 · 마지막 답글 시각.
  /// [replyMax]·[chipMax] 는 칩이 설 때만 준다([PlanSummaryLayout]).
  Widget _summaryRow(BuildContext context, AppState app, Strings t, HarkroomTokens k, int avatars, double? replyMax, double? chipMax) {
    final reply = Text(
      _replyLabel(t, message)!,
      maxLines: replyMax == null ? null : 1,
      softWrap: replyMax == null ? null : false,
      overflow: replyMax == null ? null : TextOverflow.ellipsis,
      style: _replyStyle(k),
    );
    final shown = message.participantIds.take(math.min(3, avatars));
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        for (final id in shown)
          Padding(
            key: Key('thread-participant-${message.id}-$id'),
            padding: const EdgeInsets.only(right: 3),
            child: HarkroomAvatar(
              id: id,
              name: app.accounts[id]?.handle ?? app.displayNameOf(id),
              size: 18,
            ),
          ),
        if (shown.isNotEmpty) const SizedBox(width: 3),
        if (replyMax == null) reply else ConstrainedBox(constraints: BoxConstraints(maxWidth: replyMax), child: reply),
        if (chipMax != null)
          Padding(
            padding: const EdgeInsets.only(left: PlanSummaryLayout.chipGap),
            child: ConstrainedBox(
              constraints: BoxConstraints(maxWidth: chipMax),
              child: PlanChip(
                key: Key('plan-chip-${message.id}'),
                progress: message.planProgress!,
                undisposed: message.planProgress!.undisposed ?? 0,
              ),
            ),
          ),
        // 좁으면 시각부터 줄이고 지운다 — 칩과 「답글 n개」는 남는다.
        if (message.lastReplyAt != null && (message.replyCount ?? 0) > 0)
          Flexible(
            child: Text(
              ' · ${agoLabel(message.lastReplyAt!, DateTime.now().toUtc(), t)}',
              maxLines: 1,
              softWrap: false,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(color: k.fgMuted, fontSize: 12),
            ),
          ),
      ],
    );
  }

  /// 답글 수 줄의 문구. **`replyCount` 가 `null` 이면 아무것도 그리지 않는다** —
  /// 그건 "답글이 0개"가 아니라 "이 질문의 대상이 아니다"(답글 자신)이다.
  ///
  /// 서버는 답글 없는 최상위 글에도 0 이 아니라 `null` 을 준다 — 그래서 「답글 달기」 줄은
  /// 실제로는 서지 않는다. 답글 없는 글의 스레드는 **줄을 탭하거나** 시트의 「스레드에서 답글」로
  /// 연다(designer 기능 바 설계 2판). 모든 글 밑에 「답글 달기」를 세우면 피드가 시끄러워진다.
  ///
  /// 0 일 때는 *"답글 달기"* 로 문을 열어 둔다. 스레드는 사람이 시작해야 생긴다.
  static String? _replyLabel(Strings t, MessageRow m) {
    final count = m.replyCount;
    if (count == null) return null;
    if (count == 0) return t.threadRepliesZero;
    if (count == 1) return t.threadRepliesOne;
    return t.threadRepliesMany.replaceFirst('{n}', '$count');
  }
}

/// 이모지 칸들. 누른 것은 강조된다 — 내가 눌렀는지를 화면이 알아야 한다.
class _Reactions extends StatelessWidget {
  const _Reactions({required this.message});

  final MessageRow message;

  @override
  Widget build(BuildContext context) {
    final app = context.app;
    final mine = app.me?.id;
    final theme = Theme.of(context);
    // 다른 스레드에 일이 남았으면 서버가 단 ✅ 대신 그 상태의 칸을 그린다 — 이모지와 문장이 서로 다른 말을 하지 않게.
    final own = message.threadRootId == null ? message.status : null;
    final over = own?.withElsewhere(ChannelElsewhere.of(context, message.id));
    final status = over ?? message.status;
    final reactions = over == null ? message.reactions : over.replacing(own!, message.reactions);

    return Wrap(
      spacing: 6,
      runSpacing: 4,
      children: [
        for (final r in reactions)
          ActionChip(
            key: Key('reaction-${message.id}-${r.emoji}'),
            visualDensity: VisualDensity.compact,
            backgroundColor:
                mine != null && r.accountIds.contains(mine) ? theme.colorScheme.primaryContainer : null,
            label: Text('${r.emoji} ${r.accountIds.length}'),
            // 서버가 단 스레드 상태 칸(👀💬⏳🙋🚨✅)이면 길게 눌러 "상태 · 누구 · 이유"를 본다(데스크톱과 같은 문장).
            // 누르기는 보통 칸과 같다 — 내 리액션은 따로 저장되고 상태 행은 서버가 지킨다(status_kept, designer B1).
            tooltip: status?.marks(r) == true
                ? threadStatusSentence(status!, context.t, (id) {
                    final a = app.accounts[id];
                    return a == null ? null : (a.displayName.isNotEmpty ? a.displayName : a.handle);
                  })
                : null,
            onPressed: () async {
              Future<void> go() => app.toggleReaction(message.channelId, message.id, r.emoji);
              try {
                await go();
              } on Object {
                // 조용히 지나가면 사람은 눌렀는데 안 바뀐 이유를 모른다.
                if (context.mounted) {
                  showFailureToast(context, context.t.reactionFailed, retry: () => go().ignore());
                }
              }
            },
          ),
        // 이모지 더하기(개정판 3.3 「☺＋」). 이미 있는 칸을 누르는 것 말고는 새 이모지를 달 길이 없었다.
        ActionChip(
          key: Key('reaction-add-${message.id}'),
          visualDensity: VisualDensity.compact,
          tooltip: context.t.reactionAdd,
          label: const Icon(Icons.add_reaction_outlined, size: 16),
          onPressed: () => pickReaction(context, message),
        ),
      ],
    );
  }
}

/// 메시지 링크. 데스크톱 `messagePermalink`(shared)와 같은 모양이어야 한다 — 어느 쪽에서
/// 복사했든 붙여넣은 곳에서 그 메시지로 이동된다.
/// 메시지 본문의 마크다운 — 글 링크·첨부 id·계획 단계를 칩으로 그린다.
///
/// 글 링크가 정확히 한 글을 가리키면 본문 아래에 카드(B)를 하나 붙인다([MessageRefCard] — `ok` 일 때만 보인다).
/// [inThread] 는 스레드 화면 안인지 — 「↑ 위 글」은 거기서만 붙는다(designer n4).
Widget messageMarkdownBody(BuildContext context, String body, MessageRow message, {bool inThread = false}) {
  final app = AppScope.read(context);
  final cardId = singleMessageLinkId(body);
  final md = ListenableBuilder(
    listenable: app.attachmentPreviews,
    builder: (context, _) => MarkdownBody(
      body,
      openMessage: (id) => openMessageLink(context, id),
      planRefChip: (ref) => PlanRefChip(planRef: ref),
      messageRefChip: (id, text, onTap) => app.messagePreviews.unsupported
          ? null
          : MessageRefChip(
              messageId: id,
              text: text,
              onOpen: onTap,
              currentRootId: inThread ? message.threadRootId ?? message.id : null,
              before: inThread ? message.createdAt : null,
            ),
      attachmentRefChip: (id, text) {
        final cache = app.attachmentPreviews;
        if (cache.unsupported) return null;
        final p = cache[id];
        // 묻는 중·실패도 칩 자리를 잡는다 — 맨 uuid 가 두 줄로 섰다가 칩 한 줄로 줄며 줄이 출렁이던 것(designer n1).
        // 답이 ok 가 아니면(없음 등) 첨부가 아닌 uuid 일 수 있으니 글자 그대로 둔다.
        if (p == null || p.ok) return AttachmentRefChip(attachmentId: id, text: text);
        return null;
      },
    ),
  );
  if (cardId == null || cardId == message.id) return md;
  return Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
    md,
    MessageRefCard(messageId: cardId, onOpen: () => unawaited(openMessageLink(context, cardId))),
  ]);
}

String messagePermalink(String messageId) => 'harkroom://message/$messageId';

/// 줄을 누르는 자리. 누르는 중과 시트가 떠 있는 동안 그 줄의 말 부분을 옅게 칠한다 — 시트가
/// 줄을 덮으면 어느 메시지의 메뉴인지 잊는다. 칠하는 범위는 [builder] 가 정한다([PressGlow]).
/// 머티리얼 물결·사각 하이라이트는 끈다 — 줄 전체를 덮는 것이 바로 그 사각이었다.
/// VoiceOver 에는 같은 일을 사용자 지정 동작으로 건넨다(길게 누르기는 화면 읽기에서 찾기 어렵다).
class _Pressable extends StatefulWidget {
  const _Pressable({required this.message, required this.builder, this.onTap, this.onReplyInThread});

  final MessageRow message;
  final Widget Function(BuildContext context, bool lit) builder;
  final VoidCallback? onTap;
  final VoidCallback? onReplyInThread;

  @override
  State<_Pressable> createState() => _PressableState();
}

class _PressableState extends State<_Pressable> {
  bool _open = false;
  bool _down = false;

  Future<void> _sheet() async {
    setState(() => _open = true);
    try {
      await showMessageActions(context, widget.message, onReplyInThread: widget.onReplyInThread);
    } finally {
      if (mounted) setState(() => _open = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final m = widget.message;
    final reply = widget.onReplyInThread;
    final hasBody = m.body.trim().isNotEmpty;
    final can = MessageActionsFor.of(context.app, m);
    void act(MessageAction a) => runMessageAction(context, m, a).ignore();
    return Semantics(
      customSemanticsActions: {
        CustomSemanticsAction(label: t.messageReplyInThread): ?reply,
        CustomSemanticsAction(label: t.messageCopyLink): () => copyMessage(context, m, MessageCopy.link),
        if (hasBody) CustomSemanticsAction(label: t.messageCopyBody): () => copyMessage(context, m, MessageCopy.body),
        if (can.save) CustomSemanticsAction(label: t.messageSave): () => toggleSaved(context, m.id, save: true).ignore(),
        if (can.unsave) CustomSemanticsAction(label: t.messageUnsave): () => toggleSaved(context, m.id, save: false).ignore(),
        if (can.markUnread) CustomSemanticsAction(label: t.messageMarkUnread): () => act(MessageAction.markUnread),
        if (can.edit) CustomSemanticsAction(label: t.messageEdit): () => act(MessageAction.edit),
        if (can.postToChannel) CustomSemanticsAction(label: t.messagePostToChannel): () => act(MessageAction.postToChannel),
        if (can.recall) CustomSemanticsAction(label: t.messageRecallFromChannel): () => act(MessageAction.recall),
        if (can.delete) CustomSemanticsAction(label: t.messageDelete): () => act(MessageAction.delete),
      },
      child: Material(
        type: MaterialType.transparency,
        child: InkWell(
          key: Key('message-press-${m.id}'),
          onTap: widget.onTap,
          onLongPress: _sheet,
          onHighlightChanged: (down) => setState(() => _down = down),
          splashFactory: NoSplash.splashFactory,
          overlayColor: const WidgetStatePropertyAll(Colors.transparent),
          child: widget.builder(context, _open || _down),
        ),
      ),
    );
  }
}

/// 눌린 메시지의 말 부분을 감싸는 둥근 면. **자리를 차지하지 않는다** — 면은 자식 둘레로
/// [bleed] 만큼 넘쳐 그려지고 글자는 제자리에 있다(칠할 때마다 본문이 밀리면 누른 줄이 흔들린다).
/// 색은 `surfaceHover`(밝은·다크 판이 각자 가진 「누르는 중」 면)이고 짧게 번진다.
class PressGlow extends StatelessWidget {
  const PressGlow({super.key, required this.lit, required this.child});

  final bool lit;
  final Widget child;

  // 가로 6: 아바타와 면 사이 4pt 를 남긴다(10 - 6, designer nit 1).
  static const bleed = EdgeInsets.symmetric(horizontal: 6, vertical: 4);

  @override
  Widget build(BuildContext context) {
    final color = context.tokens.surfaceHover;
    return TweenAnimationBuilder<double>(
      tween: Tween(end: lit ? 1 : 0),
      duration: const Duration(milliseconds: 120),
      builder: (context, v, child) => CustomPaint(
        painter: v == 0 ? null : _GlowPainter(Color.lerp(color.withAlpha(0), color, v)!),
        child: child,
      ),
      child: child,
    );
  }
}

class _GlowPainter extends CustomPainter {
  const _GlowPainter(this.color);

  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final rect = PressGlow.bleed.inflateRect(Offset.zero & size);
    canvas.drawRRect(
      RRect.fromRectAndRadius(rect, const Radius.circular(HarkroomRadius.card)),
      Paint()..color = color,
    );
  }

  @override
  bool shouldRepaint(_GlowPainter old) => old.color != color;
}

/// 메시지 길게 누르기 시트: 리액션 줄 · 스레드에서 답글 · 링크 복사 · 본문 복사 · 여기부터 안 읽음 ·
/// 수정 · 채널에도 올리기/거두기 · (구분선) 삭제. 누구 글에 무엇이 서는지는 [MessageActionsFor].
///
/// 본문 복사는 **마크다운 원문**이다 — 그려진 글자가 아니라 다시 붙여넣을 수 있는 글이다.
/// 멘션만 `@handle` 로 되돌린다([bodyAsHandles]). 첨부·리액션은 본문이 아니라 싣지 않는다.
/// 본문이 비었으면(첨부만 있는 메시지) 본문 복사 줄을 세우지 않는다 — 눌러도 담을 것이 없다.
/// 시스템 글은 리액션과 복사만 둔다 — 사람의 말이 아니라 스레드를 열 까닭이 없다.
Future<void> showMessageActions(BuildContext context, MessageRow message, {VoidCallback? onReplyInThread}) async {
  final t = context.t;
  final app = context.app;
  final mine = app.me?.id;
  HapticFeedback.selectionClick().ignore();
  final hasBody = message.body.trim().isNotEmpty;
  final reply = message.kind == MessageKind.system ? null : onReplyInThread;
  final can = MessageActionsFor.of(app, message);
  final k = context.tokens;
  ListTile item(BuildContext sheet, MessageAction a, IconData icon, String label, {String? key, Color? color}) => ListTile(
        key: Key(key ?? 'message-action-${a.name}'),
        leading: Icon(icon, color: color),
        title: Text(label, style: color == null ? null : TextStyle(color: color)),
        onTap: () => Navigator.of(sheet).pop(_SheetPick.act(a)),
      );
  final choice = await showModalBottomSheet<_SheetPick>(
    context: context,
    useRootNavigator: true,
    // 다른 시트(첨부·모델·푸시·링크)와 같이 손잡이를 단다(designer n1).
    showDragHandle: true,
    isScrollControlled: true,
    builder: (sheet) => SafeArea(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          // 리액션 줄(맨 위). 이미 단 것은 칠해 보인다 — 누르면 뗀다.
          Padding(
            padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 12, HarkroomSize.gutter, 4),
            child: Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [
                for (final e in quickReactions)
                  _SheetEmoji(
                    key: Key('message-action-react-$e'),
                    emoji: e,
                    on: mine != null &&
                        message.reactions.any((r) => r.emoji == e && r.accountIds.contains(mine)),
                    onTap: () => Navigator.of(sheet).pop(_SheetPick.react(e)),
                  ),
              ],
            ),
          ),
          const Divider(height: 1),
          if (reply != null)
            ListTile(
              key: const Key('message-action-reply'),
              leading: const Icon(Icons.chat_bubble_outline),
              title: Text(t.messageReplyInThread),
              onTap: () => Navigator.of(sheet).pop(const _SheetPick.reply()),
            ),
          ListTile(
            key: const Key('message-action-copy-link'),
            leading: const Icon(Icons.link),
            title: Text(t.messageCopyLink),
            onTap: () => Navigator.of(sheet).pop(const _SheetPick.copy(MessageCopy.link)),
          ),
          if (hasBody)
            ListTile(
              key: const Key('message-action-copy-body'),
              leading: const Icon(Icons.content_copy),
              title: Text(t.messageCopyBody),
              onTap: () => Navigator.of(sheet).pop(const _SheetPick.copy(MessageCopy.body)),
            ),
          // 저장은 나만의 일이라 작성자 동작(수정·채널에 올리기)보다 위, 복사 바로 아래다(designer 시안 ①).
          if (can.save) item(sheet, MessageAction.save, Icons.bookmark_border, t.messageSave),
          if (can.unsave) item(sheet, MessageAction.unsave, Icons.bookmark, t.messageUnsave),
          if (can.markUnread) item(sheet, MessageAction.markUnread, Icons.mark_chat_unread_outlined, t.messageMarkUnread),
          if (can.edit) item(sheet, MessageAction.edit, Icons.edit_outlined, t.messageEdit),
          if (can.postToChannel) item(sheet, MessageAction.postToChannel, Icons.forum_outlined, t.messagePostToChannel),
          if (can.recall) item(sheet, MessageAction.recall, Icons.undo, t.messageRecallFromChannel),
          // 되돌릴 수 없는 것은 구분선 아래, 빨강으로 맨 끝에 둔다 — 엄지가 지나가다 닿지 않게.
          if (can.delete) ...[
            const Divider(height: 1),
            item(sheet, MessageAction.delete, Icons.delete_outline, t.messageDelete, color: k.danger),
          ],
        ],
      ),
    ),
  );
  if (choice == null || !context.mounted) return;
  switch (choice) {
    case _SheetPick(:final emoji?):
      Future<void> go() => app.toggleReaction(message.channelId, message.id, emoji);
      try {
        await go();
      } on Object {
        if (context.mounted) showFailureToast(context, t.reactionFailed, retry: () => go().ignore());
      }
    case _SheetPick(:final copy?):
      await copyMessage(context, message, copy);
    case _SheetPick(:final act?):
      await runMessageAction(context, message, act);
    default:
      reply?.call();
  }
}

/// 시트 아래쪽 동작들. 리액션·복사·스레드에서 답글은 따로 간다.
enum MessageAction { save, unsave, markUnread, edit, postToChannel, recall, delete }

/// 이 글에 어떤 동작이 서는가. 데스크톱 `MessageItem` 의 조건과 같다 — 화면이 서버보다 너그러우면
/// 눌러도 403 이고, 더 엄하면 서버가 열어 둔 길(admin 삭제·거두기)이 닿지 않는다.
class MessageActionsFor {
  const MessageActionsFor._({
    required this.save,
    required this.unsave,
    required this.markUnread,
    required this.edit,
    required this.delete,
    required this.postToChannel,
    required this.recall,
  });

  factory MessageActionsFor.of(AppState app, MessageRow m) {
    final me = app.me;
    final mine = me != null && me.id == m.authorId;
    final admin = me?.isAdmin == true;
    final system = m.kind == MessageKind.system;
    final reply = m.threadRootId != null;
    final delete = (mine || admin) && !system;
    final saved = app.isSaved(m.id);
    return MessageActionsFor._(
      // 시스템 글은 담지 않는다(답글과 같은 조건). 서버는 막지 않으니 화면에서 막는다.
      save: me != null && !system && !saved,
      unsave: me != null && !system && saved,
      // 내 글은 안 읽은 수에 들지 않는다 — 눌러도 숫자가 그대로인 항목은 거짓 신호다.
      markUnread: me != null && !mine && !system,
      // 수정은 admin 에게도 열지 않는다: 남의 발언을 고칠 수 있으면 기록이 증거가 못 된다.
      edit: mine && !system,
      delete: delete,
      // 둘은 alsoInChannel 로 배타적이다 — 지금 상태가 어느 쪽인지 항목 하나가 말한다.
      postToChannel: mine && !system && reply && !m.alsoInChannel,
      recall: delete && reply && m.alsoInChannel,
    );
  }

  final bool save;
  final bool unsave;
  final bool markUnread;
  final bool edit;
  final bool delete;
  final bool postToChannel;
  final bool recall;
}

/// 시트와 VoiceOver 동작이 같은 길로 들어온다. 실패는 토스트로 말한다.
Future<void> runMessageAction(BuildContext context, MessageRow message, MessageAction act) async {
  final t = context.t;
  final app = AppScope.read(context);
  final messenger = ScaffoldMessenger.of(context);
  final margin = toastMargin(context);
  Future<void> Function()? go;
  String? done;
  switch (act) {
    // 담기·빼기는 토스트에 버튼(목록 보기·되돌리기)이 붙어 따로 간다.
    case MessageAction.save:
    case MessageAction.unsave:
      await toggleSaved(context, message.id, save: act == MessageAction.save);
      return;
    case MessageAction.markUnread:
      go = () => app.markUnreadFrom(message);
      done = t.messageMarkedUnread;
    case MessageAction.postToChannel:
      go = () => app.setAlsoInChannel(message.channelId, message.id, true);
      // 모바일 줄에는 「채널에도 올림」 표시가 없다 — 알리지 않으면 스레드 화면에서는 아무것도 안 바뀐다.
      done = t.messagePostedToChannel;
    case MessageAction.recall:
      go = () => app.setAlsoInChannel(message.channelId, message.id, false);
      done = t.messageRecalledFromChannel;
    case MessageAction.edit:
      final body = await _askEdit(context, bodyAsHandles(message.body, app.accounts));
      if (body == null || body == bodyAsHandles(message.body, app.accounts)) return;
      go = () => app.editMessage(message.channelId, message.id, body);
    case MessageAction.delete:
      if (!await _confirmDelete(context)) return;
      go = () => app.deleteMessage(message.channelId, message.id);
  }
  final run = go;
  try {
    await run();
  } on Object {
    if (context.mounted) showFailureToast(context, t.messageActionFailed, retry: () => run().ignore());
    return;
  }
  if (done == null) return;
  messenger
    ..removeCurrentSnackBar()
    ..showSnackBar(SnackBar(
      key: const Key('message-action-done'),
      content: Text(done),
      behavior: SnackBarBehavior.floating,
      margin: margin,
      duration: const Duration(seconds: 2),
    ));
}

/// 수정창. 저장된 정본은 `<@id>` 라 사람이 고칠 수 있게 `@handle` 로 채운다 — 서버가 다시 정규화한다.
/// 비운 채로는 저장할 수 없다(서버도 빈 본문을 받지 않는다 — 지우려면 삭제다).
Future<String?> _askEdit(BuildContext context, String initial) =>
    showDialog<String>(context: context, builder: (_) => _EditDialog(initial: initial, t: context.t));

/// 수정창 몸통. 입력칸 컨트롤러는 **창이 쥔다** — 부른 쪽이 `whenComplete` 로 버리면 닫히는
/// 애니메이션 동안 입력칸이 버린 컨트롤러를 다시 읽는다.
class _EditDialog extends StatefulWidget {
  const _EditDialog({required this.initial, required this.t});

  final String initial;

  /// 부른 쪽의 문구. 대화창은 다른 경로(route)라 앱이 I18n 을 어디에 두었는지에 기대지 않는다(시트와 같다).
  final Strings t;

  @override
  State<_EditDialog> createState() => _EditDialogState();
}

class _EditDialogState extends State<_EditDialog> {
  late final _controller = TextEditingController(text: widget.initial);

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    return AlertDialog(
      key: const Key('message-edit-dialog'),
      title: Text(t.messageEdit),
      content: TextField(
        key: const Key('message-edit-field'),
        controller: _controller,
        autofocus: true,
        minLines: 1,
        maxLines: 8,
        onChanged: (_) => setState(() {}),
      ),
      actions: [
        TextButton(
          key: const Key('message-edit-cancel'),
          onPressed: () => Navigator.of(context).pop(),
          child: Text(t.messageEditCancel),
        ),
        TextButton(
          key: const Key('message-edit-save'),
          onPressed: _controller.text.trim().isEmpty ? null : () => Navigator.of(context).pop(_controller.text),
          child: Text(t.messageEditSave),
        ),
      ],
    );
  }
}

/// 삭제 확인창. 되돌릴 수 없는 일이라 한 번 더 묻는다.
Future<bool> _confirmDelete(BuildContext context) async {
  final t = context.t;
  final k = context.tokens;
  final ok = await showDialog<bool>(
    context: context,
    builder: (dialog) => AlertDialog(
      key: const Key('message-delete-dialog'),
      title: Text(t.messageDeleteConfirmTitle),
      content: Text(t.messageDeleteConfirmBody),
      actions: [
        TextButton(
          key: const Key('message-delete-cancel'),
          onPressed: () => Navigator.of(dialog).pop(false),
          child: Text(t.messageEditCancel),
        ),
        TextButton(
          key: const Key('message-delete-confirm'),
          onPressed: () => Navigator.of(dialog).pop(true),
          child: Text(t.messageDeleteConfirm, style: TextStyle(color: k.danger)),
        ),
      ],
    ),
  );
  return ok == true;
}

/// 시트에서 고른 것. 하나만 찬다(다 비면 「스레드에서 답글」).
class _SheetPick {
  const _SheetPick.react(String this.emoji)
      : copy = null,
        act = null;
  const _SheetPick.copy(MessageCopy this.copy)
      : emoji = null,
        act = null;
  const _SheetPick.act(MessageAction this.act)
      : emoji = null,
        copy = null;
  const _SheetPick.reply()
      : emoji = null,
        copy = null,
        act = null;

  final String? emoji;
  final MessageCopy? copy;
  final MessageAction? act;
}

/// 시트 맨 위 리액션 칸 하나. 엄지가 닿게 44pt 를 넘긴다.
class _SheetEmoji extends StatelessWidget {
  const _SheetEmoji({super.key, required this.emoji, required this.on, required this.onTap});

  final String emoji;
  final bool on;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Material(
        color: on ? Theme.of(context).colorScheme.primaryContainer : context.tokens.surfaceSunken,
        shape: const CircleBorder(),
        child: InkWell(
          customBorder: const CircleBorder(),
          onTap: onTap,
          child: SizedBox(
            width: 48,
            height: 48,
            child: Center(child: Text(emoji, style: const TextStyle(fontSize: 24))),
          ),
        ),
      );
}

/// 복사할 것.
enum MessageCopy { link, body }

/// 링크나 본문을 클립보드에 담고 짧게 알린다. 시트와 VoiceOver 동작이 같은 길을 쓴다.
Future<void> copyMessage(BuildContext context, MessageRow message, MessageCopy what) async {
  final t = context.t;
  final (text, done) = switch (what) {
    MessageCopy.link => (messagePermalink(message.id), t.messageLinkCopied),
    MessageCopy.body => (bodyAsHandles(message.body, AppScope.read(context).accounts), t.messageBodyCopied),
  };
  final messenger = ScaffoldMessenger.of(context);
  final margin = toastMargin(context);
  try {
    await Clipboard.setData(ClipboardData(text: text));
  } on Object {
    if (context.mounted) showFailureToast(context, t.messageCopyFailed);
    return;
  }
  // 손끝 확인. 코드 블록 [복사] 와 같은 세기다(`CodeBlock`).
  HapticFeedback.lightImpact().ignore();
  // 짧은 확인. 앞의 토스트를 밀어내고 선다 — 연달아 복사하면 마지막 것이 보여야 한다.
  messenger
    ..removeCurrentSnackBar()
    ..showSnackBar(SnackBar(
      key: const Key('message-copied'),
      content: Text(done),
      behavior: SnackBarBehavior.floating,
      margin: margin,
      duration: const Duration(seconds: 2),
    ));
}

/// 자주 쓰는 이모지에서 하나를 고른다. 고르면 그 칸을 누른 것과 같다(이미 눌렀으면 뗀다).
const quickReactions = ['👍', '✅', '👀', '🎉', '❤️', '😂'];

Future<void> pickReaction(BuildContext context, MessageRow message) async {
  final app = context.app;
  final emoji = await showModalBottomSheet<String>(
    context: context,
    useRootNavigator: true,
    builder: (sheet) => SafeArea(
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter, vertical: 12),
        child: Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            for (final e in quickReactions)
              InkWell(
                key: Key('reaction-pick-$e'),
                borderRadius: BorderRadius.circular(HarkroomRadius.card),
                onTap: () => Navigator.of(sheet).pop(e),
                child: SizedBox(
                  width: 48,
                  height: 48,
                  child: Center(child: Text(e, style: const TextStyle(fontSize: 26))),
                ),
              ),
          ],
        ),
      ),
    ),
  );
  if (emoji == null) return;
  Future<void> go() => app.toggleReaction(message.channelId, message.id, emoji);
  try {
    await go();
  } on Object {
    if (context.mounted) {
      showFailureToast(context, context.t.reactionFailed, retry: () => go().ignore());
    }
  }
}

/// 담아 둔 글 줄의 왼쪽 띠 폭(데스크톱 `inset 3px`).
const double _savedBand = 3;

/// 이름줄 끝의 「저장됨」 — 책갈피 + 짧은 글자, `saved` 색(데스크톱 savedMark 와 같은 말·자리).
/// 눈에 띄는 일은 줄의 띠가 하고, 이것은 그 띠가 무슨 뜻인지 말한다. 스크린리더에는 긴 말로 읽힌다.
class _SavedMark extends StatelessWidget {
  const _SavedMark({super.key});

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    return Semantics(
      label: t.messageSavedMarkLong,
      excludeSemantics: true,
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Icon(Icons.bookmark, size: 12, color: k.saved),
          const SizedBox(width: 2),
          Text(t.messageSavedMark,
              style: TextStyle(fontSize: HarkroomType.meta, fontWeight: FontWeight.w600, color: k.saved)),
        ],
      ),
    );
  }
}

/// 이름 · (에이전트 표지) · 시각 한 줄.
class _Header extends StatelessWidget {
  const _Header({required this.message, required this.isAgent, this.saved = false});

  final MessageRow message;
  final bool isAgent;
  final bool saved;

  @override
  Widget build(BuildContext context) {
    final app = context.app;
    final t = context.t;
    final k = context.tokens;
    return Padding(
      padding: const EdgeInsets.only(bottom: 2),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.baseline,
        textBaseline: TextBaseline.alphabetic,
        children: [
          Flexible(
            child: Text(
              app.displayNameOf(message.authorId),
              overflow: TextOverflow.ellipsis,
              style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600, color: k.fg),
            ),
          ),
          // 사람과 에이전트를 **갈라 보여 준다** — 누구를 부르는지, 누가 답했는지가 이 앱의
          // 주제다. 모양(아바타)이 아니라 글자로 가른다.
          if (isAgent) ...[
            const SizedBox(width: 5),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 1),
              decoration: BoxDecoration(
                border: Border.all(color: k.accent.withValues(alpha: 0.45)),
                borderRadius: BorderRadius.circular(HarkroomRadius.sm),
              ),
              child: Text(t.agentBadge,
                  style: TextStyle(fontSize: 10, fontWeight: FontWeight.w600, color: k.accent)),
            ),
          ],
          // 외부 봇 — 부르면 글이 바깥으로 나가므로 글자로 밝힌다.
          if (app.accounts[message.authorId]?.isExternal == true) ...[
            const SizedBox(width: 5),
            Container(
              key: Key('external-badge-${message.id}'),
              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 1),
              decoration: BoxDecoration(
                border: Border.all(color: k.fgMuted),
                borderRadius: BorderRadius.circular(HarkroomRadius.sm),
              ),
              child: Text(t.externalBadge, style: TextStyle(fontSize: 10, fontWeight: FontWeight.w600, color: k.fgMuted)),
            ),
          ],
          // 자동화가 올린 글 — 작성자는 만든 사람이고, 자동이라는 사실은 이 칩이 말한다(데스크톱 `automation-chip`).
          if (automationName(message.meta) != null) ...[
            const SizedBox(width: 5),
            Container(
              key: Key('automation-chip-${message.id}'),
              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 1),
              decoration: BoxDecoration(
                border: Border.all(color: k.border),
                borderRadius: BorderRadius.circular(HarkroomRadius.sm),
              ),
              child: Text('⚡ ${t.automationChip}', style: TextStyle(fontSize: 10, fontWeight: FontWeight.w600, color: k.fgSubtle)),
            ),
          ],
          const SizedBox(width: 6),
          // **상대 시각**이다. 서버는 ISO 시각만 주고, 글자는 여기서 폰 시간대로 짓는다.
          Text(
            agoLabel(message.createdAt, DateTime.now().toUtc(), t),
            key: Key('time-${message.id}'),
            style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted),
          ),
          if (saved) ...[
            const SizedBox(width: 6),
            _SavedMark(key: Key('saved-mark-${message.id}')),
          ],
        ],
      ),
    );
  }
}

/// 멘션 거절 줄(재설계 §3.3, MH1). **노란 줄로 메시지 바로 아래에** 선다 — 이게 없으면 사람은
/// 불렀다고 믿고 조용히 기다린다(서버는 `meta.mentionDenied` 로 이미 알려 주고 있었다).
class _MentionDenied extends StatelessWidget {
  const _MentionDenied({required this.handles});

  final List<String> handles;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final names = handles.map((h) => '@$h').join(', ');
    return Container(
      key: const Key('mention-denied'),
      margin: const EdgeInsets.only(top: 4),
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
      decoration: BoxDecoration(color: k.warningSurface, borderRadius: BorderRadius.circular(HarkroomRadius.card)),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(Icons.warning_amber_rounded, size: 14, color: k.warning),
          const SizedBox(width: 5),
          Expanded(
            child: Text(t.mentionDeniedLine.replaceFirst('{handles}', names),
                style: TextStyle(fontSize: HarkroomType.meta, height: 1.35, color: k.warning)),
          ),
        ],
      ),
    );
  }
}

/// 날짜 줄의 글자: 오늘 · 어제 · 9월 28일. 스레드의 「답글 n개 · 오늘」도 같은 말을 쓴다.
///
/// [now] 는 시험이 고정 시각을 넣는 자리다(없으면 지금) — 자정 근처에 돌아도 「오늘」 이 흔들리지 않게.
String dayLabel(Strings t, DateTime at, {DateTime? now}) {
  final local = at.toLocal();
  now ??= DateTime.now();
  final today = DateTime(now.year, now.month, now.day);
  final day = DateTime(local.year, local.month, local.day);
  return day == today
      ? t.dayToday
      : day == today.subtract(const Duration(days: 1))
          ? t.dayYesterday
          : t.dayDate.replaceFirst('{m}', '${local.month}').replaceFirst('{d}', '${local.day}');
}

/// 같은 현지 날짜인가.
bool sameLocalDay(DateTime a, DateTime b) {
  final x = a.toLocal();
  final y = b.toLocal();
  return x.year == y.year && x.month == y.month && x.day == y.day;
}

/// 날짜 줄. 날짜가 바뀌는 자리에 **가운데 한 줄**로 선다.
class DayDivider extends StatelessWidget {
  const DayDivider({super.key, required this.at});

  final DateTime at;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final label = dayLabel(context.t, at);
    Widget line() => Expanded(child: Container(height: 1, color: k.border));
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter, vertical: 8),
      child: Row(
        children: [
          line(),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8),
            child: Text(label,
                style: TextStyle(fontSize: 11, fontWeight: FontWeight.w600, color: k.fgMuted)),
          ),
          line(),
        ],
      ),
    );
  }
}

/// 상태 칸 길게 누르기 문장 — **상태 · 누구 · 이유**(데스크톱 `statusSentence` 와 같은 순서). 이유는 80자에서
/// 자른다. ⏳ 의 이유는 기다리는 상대의 id 나 깨움 시각(ISO)이라 이름·시각으로 바꾸고, 못 바꾸면 뺀다.
String threadStatusSentence(ThreadStatusMark s, Strings t, String? Function(String id) nameOf) {
  final label = switch (s.status) {
    'done' when s.stopped => t.threadStatusStopped,
    'received' => t.threadStatusReceived,
    'running' => t.threadStatusRunning,
    'waiting' => t.threadStatusWaiting,
    'my-turn' => t.threadStatusMyTurn,
    'stuck' => t.threadStatusStuck,
    'done' => t.threadStatusDone,
    _ => s.emoji,
  };
  if (s.elsewhere case final e?) {
    return [
      label,
      switch (e) {
        ElsewhereState.stuck => t.elsewhereStuck,
        ElsewhereState.working => t.elsewhereWorking,
        ElsewhereState.waiting => t.elsewhereWaiting,
      },
    ].join(' · ');
  }
  final who = (s.accountId == null ? null : nameOf(s.accountId!)) ?? t.threadStatusSomeone;
  final parts = [label, who];
  final reason = s.reason;
  if (reason != null && reason.isNotEmpty) {
    if (s.status == 'waiting' && reason == 'device_wait') {
      parts.add(t.deviceWaitShort);
    } else if (s.status == 'waiting') {
      final other = nameOf(reason);
      final at = DateTime.tryParse(reason);
      if (other != null) {
        parts.add(other);
      } else if (at != null) {
        final l = at.toLocal();
        parts.add('${l.hour.toString().padLeft(2, '0')}:${l.minute.toString().padLeft(2, '0')}');
      }
    } else if (s.status == 'my-turn' || s.status == 'stuck') {
      parts.add(reason.length > 80 ? '${reason.substring(0, 80)}…' : reason);
    }
  }
  return parts.join(' · ');
}

/// 응답 줄의 얼굴(시스템 줄 C안) — 점선 테두리 ⚙. 누구의 아바타도 아니다.
class _SystemFace extends StatelessWidget {
  const _SystemFace();

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return ExcludeSemantics(
      child: Container(
        key: const Key('system-face'),
        width: HarkroomSize.avatar,
        height: HarkroomSize.avatar,
        alignment: Alignment.center,
        decoration: BoxDecoration(
          color: k.surfaceSunken,
          border: Border.all(color: k.border),
          borderRadius: BorderRadius.circular(9),
        ),
        child: Text('⚙', style: TextStyle(fontSize: 15, color: k.fgMuted)),
      ),
    );
  }
}

/// 응답 줄의 이름줄 — 「Harkroom」 + 「시스템」 배지 + 시각. 눌러도 아무 데도 가지 않는다(c5).
class _SystemHeader extends StatelessWidget {
  const _SystemHeader({required this.message});

  final MessageRow message;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    return Padding(
      padding: const EdgeInsets.only(bottom: 2),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.baseline,
        textBaseline: TextBaseline.alphabetic,
        children: [
          Text(t.systemAuthor, key: Key('system-author-${message.id}'),
              style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600, color: k.fgMuted)),
          const SizedBox(width: 5),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 1),
            decoration: BoxDecoration(
              border: Border.all(color: k.border),
              borderRadius: BorderRadius.circular(HarkroomRadius.sm),
            ),
            child: Text(t.systemBadge, style: TextStyle(fontSize: 10, fontWeight: FontWeight.w700, color: k.fgMuted)),
          ),
          const SizedBox(width: 6),
          Text(
            agoLabel(message.createdAt, DateTime.now().toUtc(), t),
            key: Key('time-${message.id}'),
            style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted),
          ),
        ],
      ),
    );
  }
}

/// 응답 줄의 대상 칩 — 「↳ jaebin 의 글에 대해」. 그 사람은 말한 사람이 아니라 **대상**이다.
/// 채팅 승인 결과는 탭하면 원 글로 간다. 이름은 지금 handle, 모르면 「알 수 없음」.
class _SystemChip extends StatelessWidget {
  const _SystemChip({required this.message});

  final MessageRow message;

  @override
  Widget build(BuildContext context) {
    final app = context.app;
    final t = context.t;
    final k = context.tokens;
    final target = systemLineTarget(message);
    final name = app.accounts[target.accountId]?.handle ?? t.systemAccountUnknown;
    final label = (target.post ? t.systemAboutPost : t.systemAboutRequest).replaceFirst('{name}', name);
    final chip = Container(
      margin: const EdgeInsets.only(bottom: 4),
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 1),
      decoration: BoxDecoration(
        color: k.surfaceSunken,
        border: Border.all(color: k.border),
        borderRadius: BorderRadius.circular(99),
      ),
      // 「↳」는 보이는 글자에만 — 화면 읽기에는 「아래쪽 화살표」로 읽히므로 접근 이름에서 뺀다.
      child: Text('↳ $label', maxLines: 1, overflow: TextOverflow.ellipsis,
          style: TextStyle(fontSize: 11, color: k.fgMuted)),
    );
    final id = target.messageId;
    return Align(
      alignment: Alignment.centerLeft,
      child: id == null
          ? Semantics(
              key: Key('system-chip-${message.id}'),
              container: true,
              label: label,
              excludeSemantics: true,
              child: chip,
            )
          : Semantics(
              key: Key('system-chip-${message.id}'),
              // 줄 전체(길게 눌러 메뉴)에 섞이지 않고 혼자 눌리는 단추로 선다.
              container: true,
              button: true,
              label: '$label, ${t.systemOpenOriginal}',
              onTap: () => openMessageLink(context, id),
              excludeSemantics: true,
              child: InkWell(
                borderRadius: BorderRadius.circular(99),
                onTap: () => openMessageLink(context, id),
                child: chip,
              ),
            ),
    );
  }
}

/// 자동화(064)가 쓴 글이면 `meta.automation.name`, 아니면 null. 모양이 어긋나면 null —
/// 사람이 친 글에 ⚡ 가 붙으면 그 표시가 거짓말이 된다(데스크톱 `readAutomationMeta` 와 같은 판정).
String? automationName(Map<String, Object?> meta) {
  final a = meta['automation'];
  if (a is! Map) return null;
  final id = a['id'];
  final name = a['name'];
  return id is String && name is String ? name : null;
}

/// 자동화 글 알약(시안 v2). 기본은 접힌 「⚡ 이름 ›」 한 줄이고, 누르면 본문(child)이 그 자리에 펼쳐진다.
/// 상태(완료·실행 중·실패)는 싣지 않는다 — 완료는 담당의 ✅ 반응이, 진행은 답글 줄이 말한다.
class AutomationPill extends StatefulWidget {
  const AutomationPill({super.key, required this.name, required this.child});

  final String name;
  final Widget child;

  @override
  State<AutomationPill> createState() => _AutomationPillState();
}

class _AutomationPillState extends State<AutomationPill> {
  bool _open = false;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final side = BorderSide(color: k.border);
    final head = Semantics(
      button: true,
      expanded: _open,
      label: _open
          ? t.automationPillCollapse(widget.name)
          : t.automationPillExpand(widget.name),
      excludeSemantics: true,
      child: Material(
        color: k.surfaceRaised,
        shape: _open
            ? RoundedRectangleBorder(
                side: side,
                borderRadius: const BorderRadius.vertical(
                  top: Radius.circular(14),
                ),
              )
            : StadiumBorder(side: side),
        clipBehavior: Clip.antiAlias,
        child: InkWell(
          key: const Key('automation-pill-toggle'),
          onTap: () => setState(() => _open = !_open),
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 34),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
              child: Row(
                mainAxisSize: _open ? MainAxisSize.max : MainAxisSize.min,
                children: [
                  const Text('⚡', style: TextStyle(fontSize: 13)),
                  const SizedBox(width: 7),
                  Flexible(
                    fit: _open ? FlexFit.tight : FlexFit.loose,
                    child: Text(
                      widget.name,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        fontSize: 14,
                        fontWeight: FontWeight.w600,
                        color: k.fg,
                      ),
                    ),
                  ),
                  const SizedBox(width: 7),
                  Text(
                    _open ? '⌄' : '›',
                    style: TextStyle(
                      fontSize: 14,
                      fontWeight: FontWeight.w700,
                      color: k.fgSubtle,
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
    return Padding(
      padding: const EdgeInsets.only(top: 3),
      child: Column(
        crossAxisAlignment: _open
            ? CrossAxisAlignment.stretch
            : CrossAxisAlignment.start,
        children: [
          head,
          if (_open)
            // 머리와 한 상자로 읽히도록 1px 겹친다(테두리 색을 고르게 둬야 둥근 모서리를 그린다).
            Transform.translate(
              offset: const Offset(0, -1),
              child: Container(
                key: const Key('automation-pill-body'),
                padding: const EdgeInsets.fromLTRB(12, 8, 12, 10),
                decoration: BoxDecoration(
                  color: k.surfaceRaised,
                  border: Border.fromBorderSide(side),
                  borderRadius: const BorderRadius.vertical(
                    bottom: Radius.circular(14),
                  ),
                ),
                child: widget.child,
              ),
            ),
        ],
      ),
    );
  }
}
