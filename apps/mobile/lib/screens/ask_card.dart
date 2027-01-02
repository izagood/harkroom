import 'package:flutter/material.dart';

import '../api/api_error.dart';
import '../api/ask.dart';
import '../api/agent_meta.dart';
import '../api/merge_card_text.dart';
import '../api/models.dart';
import '../api/permission_card.dart';
import '../a2ui/stall_choice.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/ask_hold_row.dart';
import '../ui/states.dart';
import '../ui/tokens.dart';
import 'also_threads.dart';
import 'message_link.dart';
import 'stuck_thread_link.dart';
import 'card_decision.dart';
import 'permission_card_view.dart';

/// r5(designer F1): 권한 카드가 줄 상자를 그리면(`_permission` 의 [PermissionLineBox] 조건과 같다) 본문에서 서버가 쓴
/// 대상 줄(meta `bodyTargetLine`) **하나만** 뺀다 — 줄 상자가 같은 것을 말한다. 줄 상자를 안 그리면 본문 그대로.
String permissionCardBody(String body, Map<String, Object?> meta, {Strings? t}) {
  if (AskMeta.read(meta) == null) return body;
  final shown = _withoutBoxLines(body, meta);
  // 머지 카드의 서버 글은 앱 언어로 — 뺄 줄을 원문으로 찾은 **뒤에** 바꾼다.
  return t != null && isMergeCard(meta) ? mergeBodyText(shown, meta, t) : shown;
}

String _withoutBoxLines(String body, Map<String, Object?> meta) {
  final ask = AskMeta.read(meta);
  if (ask == null) return body;
  final perm = PermissionCardInfo.read(meta);
  // 중립 거울의 본문은 「원래 카드에서 확인」 안내와 링크뿐이다 — 카드 몸이 말하고, 볼 수 있는 사람에게는 원본 내용이 선다.
  if (perm != null && perm.neutral) return '';
  if (perm == null || perm.line == null) return body;
  if (perm.status == 'superseded' || ask.isSuperseded) return body;
  final lines = body.split('\n');
  // H4: 서버가 쓴 경고 줄(meta `bodyWarningLine`)도 하나만 뺀다 — 줄 상자 안에 문장으로 그린다.
  for (final raw in [perm.bodyTargetLine, perm.bodyWarningLine]) {
    if (raw == null || raw.isEmpty) continue;
    final i = lines.indexOf(raw);
    if (i >= 0) lines.removeAt(i);
  }
  return lines.join('\n');
}

/// 원본 권한 카드 본문에서 카드 몸이 말하지 않는 줄(이유·실패 체크 등) — 다른 자리에서 원본을 펼칠 때 쓴다. 평문이다.
String permissionContextText(MessageRow root, Strings t) {
  final lines = permissionCardBody(root.body, root.meta).split('\n').map((l) => l.trim()).where((l) => l.isNotEmpty).toList();
  if (lines.isNotEmpty && lines.first.startsWith('권한 요청 ·')) lines.removeAt(0);
  return (isMergeCard(root.meta) ? lines.map((l) => mergeBodyLine(l, root.meta, t)) : lines).join('\n');
}

/// 선택 요청을 **누를 수 있는 것**으로 그린다.
///
/// 이것이 P1 인 이유는 `api/ask.dart` 머리에 적혀 있다 — 답이 없으면 그 턴은 멈추고,
/// 답할 수 없는 클라이언트에서는 *"불렀는데 조용한"* 것이 정상이 된다.
///
/// ## 강조는 **내 차례일 때만**
///
/// 모든 물음에 강조를 주면 그 색은 곧 배경이 되고, 정작 내가 막고 있는 물음도 안 읽힌다.
/// 그래서 `to` 가 나이거나 *사람 아무나*일 때만 세운다.
class AskCard extends StatefulWidget {
  const AskCard({super.key, required this.message, required this.ask, this.embeddedAnswer, this.embeddedTrailing});

  final MessageRow message;
  final AskMeta ask;

  /// 묶음 줄 안에 끼울 때 — 답을 묶음 길(`ask-bundle/answer`)로 보낸다. 있으면 카드 테두리 없이 그린다.
  final Future<void> Function(String optionId)? embeddedAnswer;

  /// 묶음 줄의 버튼 끝에 둘 원 스레드 링크.
  final Widget? embeddedTrailing;

  @override
  State<AskCard> createState() => _AskCardState();
}

class _AskCardState extends State<AskCard> with CardDecisionState<AskCard> {
  bool _busy = false;

  /// 글로 답했거나 보류한 카드의 「그래도 고르기」를 펼쳤나.
  bool _pickAnyway = false;

  /// 보류(「지금은 안 고름」)를 보내는 중 — [_busy] 와 같이 선다.
  bool _holding = false;

  /// 보류가 거절됐거나(409) 못 보냈다 — 보류 줄 아래 한 줄.
  AskHoldNote? _holdNote;

  /// 직접 입력 칸. 보내지 못해도 글은 남는다.
  final TextEditingController _write = TextEditingController();

  /// 묶음 줄 안에서 실패하면 어느 줄인지 보이게 그 줄 안에 적는다.
  String? _inlineError;

  /// 거울이면 보는 사람 권한으로 읽은 원본(못 보면 null). 결정권 판정과 중립 거울의 내용에 쓴다.
  MessageRow? _mirrorRoot;
  String? _mirrorKey;

  /// 일에 더하는 원본 카드 — 어느 일인지. 카드 meta 가 바뀔 때마다 다시 묻는다(일이 멈추면 버튼도 사라져야 한다).
  /// 다시 묻는 동안은 앞 답을 둔다. 거울·묶음 줄에서는 묻지 않는다.
  CardWork? _work;
  CardWorkLoad _workLoad = CardWorkLoad.loading;
  String? _workFor;
  Map<String, Object?>? _workRev;
  int _workAsk = 0;

  void _readWork({bool again = false}) {
    final perm = PermissionCardInfo.read(widget.message.meta);
    final agent = perm?.agentId;
    final request = perm?.requestId;
    if (perm == null || perm.isMirror || widget.embeddedAnswer != null || agent == null || request == null) return;
    if (!widget.ask.options.any((o) => o.id == permOptApproveWork)) return;
    if (!again && identical(_workRev, widget.message.meta)) return;
    _workRev = widget.message.meta;
    final key = '${AppScope.read(context).me?.id}:$agent:$request';
    if (again || key != _workFor) {
      _work = null;
      _workLoad = CardWorkLoad.loading;
    }
    _workFor = key;
    final ask = ++_workAsk;
    AppScope.read(context).cardWork(agent, request).then((w) {
      if (mounted && ask == _workAsk) {
        setState(() {
          _work = w;
          _workLoad = CardWorkLoad.ready;
        });
      }
    }, onError: (Object _) {
      if (mounted && ask == _workAsk) {
        setState(() {
          _work = null;
          _workLoad = CardWorkLoad.failed;
        });
      }
    });
  }

  /// 다시 눌러도 같은 거절의 까닭. 없으면 null — 일반 실패 문구를 쓴다.
  static String? _refusal(Strings t, ApiError e) => switch (e.code) {
        'not_requester' => t.permWorkNotMine,
        'work_closed' => t.permWorkClosed,
        'old_card' => t.permOldMergeRefused,
        'mandate_unavailable' => t.permErrMandateUnavailable,
        _ => e.status == 403 ? t.permErrForbidden : null,
      };

  void _readMirrorRoot() {
    final perm = PermissionCardInfo.read(widget.message.meta);
    final rootId = perm?.mirrorRootId;
    if (rootId == null) return;
    // 거울 행이 바뀌면(원본이 바뀌었다는 알림) 다시 읽는다.
    final key = '$rootId:${widget.ask.answeredWith}:${widget.ask.closedAt}';
    if (key == _mirrorKey) return;
    _mirrorKey = key;
    AppScope.read(context).fetchMessage(rootId).then((row) {
      if (mounted && key == _mirrorKey) setState(() => _mirrorRoot = row);
    }, onError: (Object _) {
      if (mounted && key == _mirrorKey) setState(() => _mirrorRoot = null);
    });
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _readMirrorRoot();
    _readWork();
  }

  @override
  void didUpdateWidget(AskCard old) {
    super.didUpdateWidget(old);
    if (!identical(old.message.meta, widget.message.meta)) cardChanged();
    _readMirrorRoot();
    _readWork();
  }

  Future<void> _answer(AppState app, String optionId) => widget.embeddedAnswer != null
      ? widget.embeddedAnswer!(optionId)
      : app.answerAsk(widget.message.channelId, widget.message.id, optionId);

  @override
  void dispose() {
    _write.dispose();
    super.dispose();
  }

  Future<void> _run(Future<void> Function() action) async {
    if (_busy) return;
    setState(() {
      refused = null;
      _busy = true;
      _inlineError = null;
      _holdNote = null;
    });
    try {
      await action();
    } on ApiError catch (e) {
      // 정할 수 있는 범위가 바뀐 것이면 까닭을 카드 안에 남긴다 — 사라지는 알림으로는 단추가 왜 없어졌는지 모른다.
      if (e.code == 'forbidden' && await onForbidden()) return;
      if (widget.embeddedAnswer != null) {
        if (mounted) {
          final t = context.t;
          setState(() => _inlineError = _refusal(t, e) ?? t.askFailed);
        }
        return;
      }
      // 정할 수 없거나(403) 위임장을 세울 수 없으면(409 mandate_unavailable) 그 이유를 쓴다 — 다시 눌러도 같으니 「다시 시도」는 달지 않는다.
      if (mounted) {
        final t = context.t;
        final why = _refusal(t, e);
        if (why != null) {
          showFailureToast(context, why);
        } else {
          showFailureToast(context, t.askFailed, retry: () => _run(action));
        }
      }
    } on Object {
      // **조용히 지나가지 않는다.** 버튼이 그대로 서 있으면 사람은 눌린 줄 모르고, 그 턴은
      // 답을 못 받은 채 멈춰 있다. 같은 동작을 "다시 시도"로 단다.
      if (mounted) showFailureToast(context, context.t.askFailed, retry: () => _run(action));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// 보류 줄 누름 — `ask-close` 에 `reason: held`. 확인 창은 없다. 「보류함」은 여기서 그리지 않는다 — 앱 상태가 서버가
  /// 돌려준 글로 덮고, 카드는 그 글의 `ask.closedReason` 으로 그린다.
  Future<void> _hold(AppState app) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _holding = true;
      _holdNote = null;
    });
    try {
      await app.holdAsk(widget.message.channelId, widget.message.id);
    } on Object catch (e) {
      if (mounted) setState(() => _holdNote = askHoldNoteOf(e));
    } finally {
      if (mounted) {
        setState(() {
          _busy = false;
          _holding = false;
        });
      }
    }
  }

  static String _hm(String? iso) {
    final at = iso == null ? null : DateTime.tryParse(iso)?.toLocal();
    if (at == null) return '';
    return '${at.hour.toString().padLeft(2, '0')}:${at.minute.toString().padLeft(2, '0')}';
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    final ask = widget.ask;
    final theme = Theme.of(context);
    var perm = PermissionCardInfo.read(widget.message.meta);
    final root = _mirrorRoot == null ? null : PermissionCardInfo.read(_mirrorRoot!.meta);
    final contextText = perm != null && perm.neutral && root != null && root.line != null ? permissionContextText(_mirrorRoot!, context.t) : null;
    if (perm != null && perm.neutral && root != null && root.line != null) perm = root.revealedFromRoot(perm.mirrorRootId!);
    // 묶음 줄은 메시지 본문이 따로 서지 않는다 — 이유·실패 체크를 줄 안에 함께 보인다.
    if (perm != null) return _permission(context, app, ask, perm, root, widget.embeddedAnswer != null ? permissionContextText(widget.message, context.t) : contextText);

    final mine = switch (ask.to) {
      AskAnyHuman() => true,
      AskAccount(accountId: final id) => id == app.me?.id,
    };
    final highlight = ask.isOpen && mine;
    // 글로 답한 카드(A′)·보류한 카드는 펼친 뒤에만 다시 고른다. 강조는 주지 않는다 — 차례는 이미 넘어갔다.
    final canPickLate = ask.takesLateAnswer && mine && _pickAnyway;
    // 막힘 카드는 받는 사람만 답한다 — 다른 사람에게는 선택지 대신 누가 고르는지 적는다.
    final stuck = StuckCard.read(widget.message.meta) != null;
    final pickerId = switch (ask.to) {
      AskAccount(accountId: final id) when stuck && ask.isOpen && !mine => id,
      _ => null,
    };
    final showOptions = (ask.isOpen && pickerId == null) || canPickLate;
    final stuckEnded = ask.isExpired ? stuckEndedText(t, widget.message.meta) : null;
    // 보류 줄 — 열린 카드에서 내가 답할 사람이고 서버가 보류를 받는 카드일 때만(멈춤·사슬·특정 계정 앞 카드는 아니다).
    // 다시 펼친 보류 카드에는 다시 서지 않는다(열린 카드가 아니다).
    final canHold = ask.isOpen && mine && widget.embeddedAnswer == null && askHoldable(widget.message.meta);
    final heldHead = t.askHeld(_hm(ask.closedAt)).trim();
    final closedBy = ask.closedBy == null ? null : app.accounts[ask.closedBy!];
    final closedByName = closedBy == null
        ? null
        : (closedBy.displayName.isNotEmpty ? closedBy.displayName : closedBy.handle);
    final answeredBy = ask.answeredBy == null ? null : app.accounts[ask.answeredBy!];
    final answeredByName = answeredBy == null
        ? null
        : (answeredBy.displayName.isNotEmpty ? answeredBy.displayName : answeredBy.handle);
    final canWrite = ((ask.isOpen && mine) || canPickLate) && askTakesText(widget.message.meta);
    final quote = ask.isReplied ? _replyQuote(app, widget.message, ask.replyMessageId) : null;
    // 목적 확인 멈춤 카드(`meta.loopStall`) — 서버 물음·선택지는 한국어 고정이라 선택지 id 로 사전을 찾는다.
    // 모르는 id 면 서버 글자 그대로다(데스크톱 AskCard 와 같다).
    final loopStall = stuck || LoopStall.read(widget.message.meta) != null;

    return Card(
      key: Key('ask-${widget.message.id}'),
      // 메시지 줄 안에 덧붙는다 — 무엇을 묻는지(본문)와 누가 묻는지(이름)는 줄이 그린다.
      margin: EdgeInsets.zero,
      // 보류 줄의 점선이 카드 폭 전체라 둥근 모서리에 맞춰 자른다.
      clipBehavior: Clip.antiAlias,
      color: highlight ? theme.colorScheme.primaryContainer : null,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
      Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              switch ((ask.isOpen, ask.to)) {
                (false, _) when ask.answeredWith == askTextOptionId =>
                  answeredByName == null ? t.askWrittenAnon : t.askWrittenBy(answeredByName),
                (false, _) when ask.answeredWith != null => t.askAnswered,
                (false, _) when ask.isReplied =>
                  closedByName == null ? t.askReplied : '${t.askReplied} · $closedByName',
                (false, _) when ask.isHeld => mine
                    ? '$heldHead · ${t.askHeldWhy}'
                    : (closedByName == null ? heldHead : '$heldHead · ${t.askHeldBy(closedByName)}'),
                (false, _) when ask.isSuperseded => t.askSuperseded,
                (false, _) when stuckEnded != null => '$stuckEnded ${_hm(ask.closedAt)}'.trim(),
                (false, _) when ask.isExpired => '${t.askExpired} · ${t.askExpiredHint}',
                (false, _) => t.askClosed,
                (true, AskAccount()) => pickerId == null ? t.askToYou : t.askPickedBy(_agentName(app, pickerId, t)),
                (true, AskAnyHuman()) => t.askToAnyone,
              },
              key: Key('ask-head-${widget.message.id}'),
              style: theme.textTheme.labelSmall,
            ),
            // 본문에 이미 물음이 적혀 있으면 `prompt` 가 없다 — **같은 말을 두 번 그리지
            // 않는다.** 대신된 카드는 한 줄로 접힌다 — 물음은 새 카드에 있다.
            if (ask.prompt != null && !ask.isSuperseded && pickerId == null && stuckEnded == null) ...[
              const SizedBox(height: 6),
              Text(widget.message.meta['deviceWaitCard'] is Map ? t.deviceCardPrompt : loopStall ? t.loopStallPrompt : ask.prompt!, style: theme.textTheme.bodyMedium),
            ],
            StuckThreadLink(meta: widget.message.meta),
            if (quote != null && quote.isNotEmpty) ...[
              const SizedBox(height: 6),
              Container(
                key: Key('ask-reply-quote-${widget.message.id}'),
                padding: const EdgeInsets.only(left: 8),
                decoration: BoxDecoration(
                  border: Border(left: BorderSide(color: theme.dividerColor, width: 2)),
                ),
                child: Text(quote, maxLines: 1, overflow: TextOverflow.ellipsis, style: theme.textTheme.bodySmall),
              ),
            ],
            if (!ask.isSuperseded && pickerId == null && stuckEnded == null) const SizedBox(height: 10),
            if (ask.takesLateAnswer && mine && !_pickAnyway)
              TextButton(
                key: Key('ask-pick-anyway-${widget.message.id}'),
                style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44)),
                onPressed: () => setState(() => _pickAnyway = true),
                child: Text(t.askPickAnyway(ask.options.length)),
              ),
            if (showOptions)
              ...ask.options.map(
                (o) => Padding(
                  padding: const EdgeInsets.only(bottom: 6),
                  child: SizedBox(
                    width: double.infinity,
                    child: OutlinedButton(
                      key: Key('ask-option-${widget.message.id}-${o.id}'),
                      // 옅은 주황 면 위에서 테두리만 있는 버튼은 묻힌다 — 바탕색으로 채워 띄운다.
                      // 설명이 두 줄로 접혀도 글자가 테두리에 닿지 않게 위아래를 띄운다.
                      style: OutlinedButton.styleFrom(
                        backgroundColor: context.tokens.surface,
                        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
                      ),
                      onPressed: _busy
                          ? null
                          : () => _run(() =>
                              app.answerAsk(widget.message.channelId, widget.message.id, o.id)),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Align(alignment: Alignment.centerLeft, child: Text(_optionLabel(t, o))),
                          if (_optionHint(t, o) case final hint?)
                            Align(
                              alignment: Alignment.centerLeft,
                              child: Text(hint, style: theme.textTheme.bodySmall),
                            ),
                        ],
                      ),
                    ),
                  ),
                ),
              )
            else if (ask.answeredText != null)
              // 쓴 글 그대로 남긴다 — 고른 선택지처럼 굵게 칠하지 않는다, 읽을 글이다.
              SelectableText(
                ask.answeredText!,
                key: Key('ask-written-${widget.message.id}'),
                style: theme.textTheme.bodyMedium,
              )
            else if (ask.answeredWith == askTextOptionId && ask.mirrorOf != null)
              // 거울에는 글이 없다 — 원본 카드에서, 그 채널을 볼 수 있는 사람만 읽는다.
              TextButton(
                key: Key('ask-written-source-${widget.message.id}'),
                style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44)),
                onPressed: () => openMessageLink(context, ask.mirrorOf!),
                child: Text('↪ ${t.askWrittenSource}'),
              )
            else if (ask.answeredWith != null || !(pickerId != null || ask.takesLateAnswer || ask.isSuperseded || ask.isExpired))
              // **고른 것을 남긴다.** 버튼이 사라지고 결과가 그 자리에 선다 — 누른 뒤에도
              // 버튼이 있으면 사람은 자기가 누른 것을 의심한다.
              Text(
                _chosenLabel(ask) ?? '—',
                key: Key('ask-chosen-${widget.message.id}'),
                style: theme.textTheme.bodyMedium?.copyWith(fontWeight: FontWeight.w600),
              ),
            if (canWrite) _writeBox(context, app),
            // 보류할 수 없는 카드(멈춤·사슬·특정 계정 앞 카드 등)에는 옛 「답하지 않기」가 남는다 — 서버가 그 카드의 보류를
            // 거절하므로(`hold_not_allowed`), 이 줄까지 빼면 닫을 길이 없어진다.
            if (ask.isOpen && mine && !canHold && askClosable(widget.message.meta))
              Align(
                alignment: Alignment.centerRight,
                child: TextButton(
                  key: Key('ask-decline-${widget.message.id}'),
                  onPressed: _busy
                      ? null
                      : () => _run(
                          () => app.closeAsk(widget.message.channelId, widget.message.id)),
                  child: Text(t.askDecline),
                ),
              ),
          ],
        ),
      ),
          // 카드 맨 끝 — 폭 전체 점선 아래 보류 줄(시안 B, 옛 「답하지 않기」 자리). 거절·실패 한 줄은 카드가 그 사이
          // 닫혔어도 남는다.
          if (canHold || _holdNote != null)
            AskHoldRow(
              id: widget.message.id,
              showRow: canHold,
              holding: _holding,
              onTap: _busy ? null : () => _hold(app),
              note: _holdNote,
              accent: highlight,
              inset: 12,
            ),
        ],
      ),
    );
  }

  /// **선택지에 없는 답을 이 카드에 직접 쓴다.** 스레드 글과 달리 이 카드 하나의 답이라 같은 스레드의 다른 카드를 닫지 않는다.
  Widget _writeBox(BuildContext context, AppState app) {
    final t = context.t;
    final id = widget.message.id;
    return ValueListenableBuilder<TextEditingValue>(
      valueListenable: _write,
      builder: (context, value, _) {
        final text = value.text.trim();
        final over = text.length > askTextMaxChars;
        return Row(
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            Expanded(
              child: TextField(
                key: Key('ask-write-$id'),
                controller: _write,
                minLines: 1,
                maxLines: 5,
                textInputAction: TextInputAction.newline,
                decoration: InputDecoration(
                  hintText: t.askWritePlaceholder,
                  isDense: true,
                  // 옆 「보내기」(44pt)와 한 줄일 때 높이를 맞춘다.
                  constraints: const BoxConstraints(minHeight: 44),
                  contentPadding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
                  filled: true,
                  fillColor: context.tokens.surface,
                  border: const OutlineInputBorder(),
                  counterText: text.length > askTextMaxChars - 200 ? '${text.length} / $askTextMaxChars' : null,
                ),
              ),
            ),
            const SizedBox(width: 6),
            SizedBox(
              height: 44,
              child: FilledButton(
                key: Key('ask-write-send-$id'),
                onPressed: _busy || text.isEmpty || over
                    ? null
                    : () => _run(() => app.answerAskText(widget.message.channelId, id, text)),
                child: Text(t.askWriteSend),
              ),
            ),
          ],
        );
      },
    );
  }

  static String _agentName(AppState app, String? id, Strings t) {
    final a = id == null ? null : app.accounts[id];
    if (a == null) return t.bundleSomeone;
    return a.displayName.isNotEmpty ? a.displayName : a.handle;
  }

  /// 권한 카드(W4 위임장, 시안 §5 모바일 375pt) — 칩 · 줄 상자 · 세로로 쌓은 44pt 버튼 · 끝난 상태.
  /// 원본과 진짜 거울은 같은 카드다. 중립 거울은 중립 한 줄과 원본 링크만 그린다.
  Widget _permission(BuildContext context, AppState app, AskMeta ask, PermissionCardInfo perm, PermissionCardInfo? mirrorRoot, String? revealedContext) {
    final t = context.t;
    final tok = context.tokens;
    final theme = Theme.of(context);
    final id = widget.message.id;

    if (perm.neutral) {
      // 끝난 거울은 기다리는 카드로 읽히지 않게 상태를 적는다. 무엇으로 정해졌는지는 원본에서만 본다.
      final ended = ask.isOpen
          ? null
          : ask.answeredWith != null
              ? t.askAnswered
              : ask.isExpired
                  ? t.permStateExpired
                  : ask.isSuperseded
                      ? t.permStateSuperseded
                      : ask.isReplied
                          ? t.askReplied
                          : t.askClosed;
      return Card(
        key: Key('ask-$id'),
        margin: EdgeInsets.zero,
        child: Padding(
          padding: const EdgeInsets.all(12),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              // 원본을 읽을 수 있는 사람에게만 원래 카드로 가는 길을 준다 — 못 보는 사람에게는 눌러도 열리지 않는다.
              if (mirrorRoot == null) ...[
                Text(t.permMirrorNeutral, key: Key('perm-neutral-$id'), style: theme.textTheme.bodyMedium),
                if (ended != null) Text(ended, key: Key('perm-neutral-ended-$id'), style: theme.textTheme.bodyMedium),
              ] else ...[
                Text(t.permMirrorTitle(_agentName(app, mirrorRoot.agentId, t)), style: theme.textTheme.titleSmall),
                if (ended != null)
                  Text(ended, key: Key('perm-neutral-ended-$id'), style: theme.textTheme.bodyMedium)
                else
                  Text(t.permMirrorDecide, key: Key('perm-neutral-decide-$id'), style: theme.textTheme.bodyMedium),
                TextButton(
                  key: Key('perm-open-original-$id'),
                  style: TextButton.styleFrom(minimumSize: const Size(0, 44), padding: EdgeInsets.zero),
                  onPressed: () => openMessageLink(context, perm.mirrorRootId!),
                  child: Text(t.permOpenOriginalCard),
                ),
              ],
            ],
          ),
        ),
      );
    }

    final meId = app.me?.id;
    // 누가 정하나(P1) — 원본 카드는 서버 `decide-check` 의 값으로 그린다(화면이 다시 판정하지 않는다).
    // 받기 전·실패·거울이면 지금처럼: 소유자나 나를 모르면 **소유자가 아니라고 본다** — 버튼 없이 읽기 전용 줄만.
    // 결정권은 언제나 **요청 채널**로 묻는다 — 거울·묶음 채널로 물으면 범위가 channel 인 에이전트에서 버튼과 서버 판정이 어긋난다. 거울은 원본을 읽었을 때만 안다.
    final elsewhere = perm.isMirror || widget.embeddedAnswer != null;
    final asker = perm.isMirror ? mirrorRoot : perm;
    final viewerIsOwner = perm.ownerId != null && meId != null && perm.ownerId == meId;
    final ended = perm.mandate?.ended ?? false;
    final open = ask.isOpen && (perm.status == null || perm.status == 'pending') && !ended;
    // 선택지 — 서버가 실은 순서대로. 머지 거절 카드의 [이번 한 번]은 서버가 선택지에 싣지 않는다(once 칸으로 그린다).
    final ids = [for (final o in ask.options) o.id];
    final decision = readDecision(app,
        agentId: asker?.agentId,
        channelId: asker?.requestChannelId ?? widget.message.channelId,
        requestId: open ? asker?.requestId : null,
        isOwner: viewerIsOwner,
        owner: app.accounts[perm.ownerId]?.handle,
        approvals: [for (final o in ids) if (o != permOptDeny) o, if (perm.once != null) permOptApproveOnce]);
    final check = decision.check;
    final card = decision.card;
    final hasMandateOpt = ids.contains(permOptApproveMandate) || ids.contains(permOptApproveNewMandate);
    // 켜기 전에 선, 표지 없는 머지 카드 — 오래 가는 허락은 서버가 거절하므로 버튼도 두지 않는다.
    final oldMerge = open && hasMandateOpt && (check?.mergeByWork ?? false) && perm.line?.cap == 'merge' && !perm.work;
    // 일에 더하는 카드 — 원본에서만 묻고 더한다. 어느 일인지 모르는 동안에는 더하기를 잠근 채 첫 자리에 둔다: 답이 온 순간
    // [이번 한 번]이 있던 자리에 오래 가는 허락이 서면 잘못 누른다. [이번 한 번]은 받기 전에만 잠근다.
    final forWork = ids.contains(permOptApproveWork);
    final workHere = forWork && !elsewhere;
    final work = workHere ? _work : null;
    final workReady = _workLoad == CardWorkLoad.ready;
    final offerWork = workHere && (!workReady || (work?.canAdd ?? false));
    // 단추가 셋인 명령 카드는 좁은 것부터 — [이번 한 번]이 주 단추다(designer 시안 v2).
    final byLine = perm.approval != null;
    // 위치가 적힌 도구 카드도 좁은 것부터고, 7일은 위임장이 아니라 이 명령·이 위치의 허락이다. 거울은 원본을 읽었으면 원본의 값을 쓴다.
    final place = perm.place ?? mirrorRoot?.place;
    final placedTool = perm.kind == 'tool' && place != null;
    final toolNoWeek = perm.toolNoWeek ?? mirrorRoot?.toolNoWeek;
    final offered = byLine ? <String>[
      for (final o in const [permOptApproveOnce, permOptApproveTurn, permOptApproveWeek])
        if (ids.contains(o)) o,
    ] : <String>[
      if (offerWork) permOptApproveWork,
      if (placedTool && ids.contains(permOptApproveTurn)) permOptApproveTurn,
      if (!oldMerge && ids.contains(permOptApproveMandate)) permOptApproveMandate,
      if (!oldMerge && ids.contains(permOptApproveNewMandate)) permOptApproveNewMandate,
      // t1(designer A안): 서버가 실을 때만 보조 버튼 [이번 턴만].
      if (!placedTool && ids.contains(permOptApproveTurn)) permOptApproveTurn,
      if (ids.contains(permOptApproveOnce) || perm.once != null) permOptApproveOnce,
    ];
    final order = open ? [for (final o in offered) if (decision.may(o)) o] : offered;
    final canDeny = !open || decision.may(permOptDeny);
    final owner = card != null
        ? order.isNotEmpty || canDeny
        : decision.hold == null && (check?.viewerCanDecide ?? viewerIsOwner);
    final canPickLate = ask.isReplied && owner && _pickAnyway && !ended;
    final showOptions = (open || canPickLate) && owner;
    // 오래 가는 허락이 실린 카드인데 이 사람은 줄 수 없다 — 단추 대신 까닭을 적는다.
    final noWeek = open && owner && card != null && offered.any((o) => !order.contains(o) && o != permOptApproveOnce && o != permOptApproveTurn);
    bool lockedOption(String o) => workHere && (o == permOptApproveWork ? !workReady : _workLoad == CardWorkLoad.loading);
    final denyOnly = open && !noWeek && card?.upTo != 'none' && decision.hold == null && workHere && workReady && work != null && !work.canAdd && !order.contains(permOptApproveOnce)
        && work.why != 'not_pending' && work.why != 'cannot_decide';
    final workMs = perm.line?.limits[permOptApproveWork]?.untilMs;
    final workSpan = workMs == null
        ? null
        : workMs >= 86400000 ? t.permLimitDays((workMs / 86400000).round()) : t.permLimitHours((workMs / 3600000).ceil());
    // 「이번 실행만」으로 부르는 카드 — 단추와 결과가 같은 말을 쓴다.
    final byRunTool = perm.byRunTool || (mirrorRoot?.byRunTool ?? false);
    final byRun = perm.byRun || byRunTool;
    String label(String o) => switch (o) {
          permOptApproveWork => workSpan == null ? t.permWorkAdd : t.permWorkAddUpTo(workSpan),
          permOptApproveMandate || permOptApproveNewMandate when placedTool => t.permApproveWeek,
          permOptApproveMandate => elsewhere ? t.permApproveMandateElsewhere : t.permApproveMandate,
          permOptApproveNewMandate => elsewhere ? t.permApproveNewMandateElsewhere : t.permApproveNewMandate,
          permOptApproveTurn => byRun ? t.permApproveThisRun : t.permApproveTurn,
          permOptApproveWeek => t.permApproveWeek,
          permOptApproveOnce => perm.once == null
              ? t.permApproveOnce
              : '${perm.once!.ci ? t.mergeOnceCiButton : t.permApproveOnce} (PR #${perm.once!.number})',
          _ => o,
        };
    // 줄 상자의 한도는 한 선택지의 것만 — 열린 카드는 주 버튼, 끝난 카드는 고른 선택지(데스크톱과 같다).
    // PR·head 는 [이번 한 번]의 한도라 그 선택지일 때만 보인다 — 늘 보이면 [이 위임장 동안]이 PR 하나에 묶인 것처럼 읽힌다.
    final primary = order.isEmpty ? null : order.first;
    final shown = open ? (byLine || placedTool ? null : primary) : (ask.answeredWith ?? (perm.status == 'approved_once' ? permOptApproveOnce : null));
    // 더하기의 기한은 「어느 일」 칸이 조건까지 적는다 — 줄 상자의 「7일」 칩은 보장된 7일로 읽힌다.
    final shownLimits = shown == null || shown == permOptApproveWork || byRunTool ? null : perm.line?.limits[shown];
    final shownOnce = shown == permOptApproveOnce ? perm.once : null;

    // r3: 머리는 i18n 키뿐 — 서버의 `ask.prompt`(한국어 고정 「권한을 줄까?」)는 줄 카드에 다시 그리지 않는다(데스크톱과 같은 말).
    final newMandate = hasMandateOpt && !ids.contains(permOptApproveMandate);
    final ownerId = perm.ownerId ?? check?.ownerAccountId;
    final ownerHandle = ownerId == null ? null : app.accounts[ownerId]?.handle;
    // r5(designer nit): 새 위임장 머리도 소유자를 알면 「· {owner} 차례」 꼬리를 단다.
    // 시안 v2 ②: 값을 받았으면 정할 수 있는 사람에게만 「· 네가 정할 수 있다」, 아니면 꼬리 없음.
    final turnTail = check != null || decision.hold != null
        ? ((card != null ? order.isNotEmpty : decision.hold == null && check!.viewerCanDecide) ? ' · ${t.permYouCanDecide}' : '')
        : ownerHandle != null
            ? ' · ${t.permAskOwnerTurn(ownerHandle)}'
            : owner
                ? ' · ${t.askToYou}'
                : '';
    // 시안 v2 ③: 정할 수 없는 사람에게 범위에 맞춰 누가 정하는지 한 줄. 받기 전·실패면 소유자만 꼴.
    // n1(designer): 소유자 이름을 모르면 범위를 아는 만큼만 말한다 — 「부를 수 있는 사람」은 owner·switchOff 범위면 사실이 아니다.
    final waitLine = ownerHandle == null
        ? switch (check?.decideScope) {
            'owner' => t.permDecideByOwnerUnnamed,
            'switchOff' => t.permDecideBySwitchOffUnnamed,
            'list' => t.permDecideByListUnnamed,
            'channel' => t.permDecideByChannelUnnamed,
            'community' => t.permDecideByCommunityUnnamed,
            _ => t.permDecideByUnknown,
          }
        : switch (check?.decideScope) {
            'list' => t.permDecideByList(ownerHandle),
            'channel' => t.permDecideByChannel(ownerHandle),
            'community' => t.permDecideByCommunity(ownerHandle),
            'switchOff' => t.permDecideBySwitchOff(ownerHandle),
            _ => t.permDecideByOwner(ownerHandle),
          };
    // 여기서 허락할 길이 하나도 없으면 누구 차례라고도, 네가 정할 수 있다고도 하지 않는다.
    final noWay = open && (forWork || oldMerge) && !order.any((o) => !(o == permOptApproveWork && !workReady));
    final head = open
        ? '${forWork || oldMerge || perm.work ? t.permWorkHead : byRun ? t.permAskCommand : newMandate ? t.permAskNewMandate : t.permAskAddLine}${noWay ? '' : turnTail}'
        : null;

    String? endedText;
    final s = perm.status;
    final chose = ask.answeredWith;
    final choseWeek = chose == permOptApproveWeek || (placedTool && (chose == permOptApproveMandate || chose == permOptApproveNewMandate || (chose == null && s == 'granted' && perm.grantExpiresAt != null)));
    if (ended && (s == null || s == 'pending')) {
      endedText = t.permStateMandateEnded;
    } else if (s == 'denied' || chose == permOptDeny) {
      endedText = t.permStateDenied;
    } else if (chose == permOptApproveWork) {
      endedText = perm.lineRevoked ? t.permStateWorkRevoked : t.permStateAddedWork;
    } else if (chose == permOptApproveTurn) {
      endedText = byRun ? t.permStateThisRun : t.permStateTurn;
    } else if (choseWeek) {
      // 누가 답했는지 몰라도 기한이 지났으면 끝났다고 말한다.
      final until = DateTime.tryParse(perm.grantExpiresAt ?? mirrorRoot?.grantExpiresAt ?? '');
      endedText = until != null && !until.isAfter(DateTime.now()) ? t.permStateWeekEnded : t.permStateWeek;
    } else if (s == 'approved_once' || chose == permOptApproveOnce || (s == 'granted' && perm.kind == 'command')) {
      endedText = perm.ghUserUsed != null ? t.permStateOnceGh(perm.ghUserUsed!) : t.permStateOnce;
    } else if (s == 'granted' || chose != null) {
      endedText = elsewhere ? t.permStateAddedElsewhere : t.permStateAdded;
    } else if (s == 'superseded' || ask.isSuperseded) {
      endedText = t.permStateSuperseded;
    } else if (s == 'expired' || ask.isExpired) {
      endedText = t.permStateExpired;
    } else if (ask.isReplied) {
      endedText = t.askReplied;
    } else if (!open) {
      endedText = t.askClosed;
    }
    // r5: 답한 카드의 머리는 결과를 쓴다(「alice가 거절함」) — 상태 낱말만으로는 누가 했는지가 빠진다. 계정(gh)은 덧말로 남긴다.
    final who = ask.answeredBy == null ? null : app.accounts[ask.answeredBy!]?.handle;
    if (who != null && !(ended && (s == null || s == 'pending'))) {
      final result = switch (chose) {
        permOptDeny => t.permResultDenied(who),
        permOptApproveTurn => byRun ? t.permResultThisRun(who) : t.permResultTurn(who),
        // 거울(원본을 펼친 중립 거울 포함)에는 기한이 없다 — 원본의 기한을 쓰고, 못 읽었으면 끝났다고 말하지 않는다.
        _ when choseWeek => weekResultText(t, who, perm.grantExpiresAt ?? mirrorRoot?.grantExpiresAt),
        permOptApproveWork => perm.lineRevoked ? t.permStateWorkRevoked : t.permResultAddedWork(who),
        permOptApproveNewMandate || permOptApproveMandate || 'approve' when perm.grantedWithoutLine => standingResultText(t, who, perm.grantExpiresAt),
        // 거울에는 grant 기한이 없다 — 원본을 읽었으면 원본으로 같은 판정을 한다.
        permOptApproveNewMandate || permOptApproveMandate || 'approve' when mirrorRoot?.grantedWithoutLine ?? false => standingResultText(t, who, mirrorRoot!.grantExpiresAt),
        permOptApproveNewMandate => elsewhere ? t.permResultNewAddedElsewhere(who) : t.permResultNewAdded(who),
        permOptApproveMandate || 'approve' => elsewhere ? t.permResultAddedElsewhere(who) : t.permResultAdded(who),
        permOptApproveOnce || 'approve_hour' => t.permResultOnce(who),
        _ => null,
      };
      if (result != null) {
        endedText = chose == permOptApproveOnce && perm.ghUserUsed != null ? '$result · gh ${perm.ghUserUsed}' : result;
      }
    }
    if (endedText != null && perm.decidedViaChat) endedText = '$endedText · ${t.permViaChat}';
    final added = workHere && !open && !ended && chose == permOptApproveWork && !perm.lineRevoked;
    final removeHint = !added
        ? null
        : (work?.canRevoke ?? false)
            ? t.permWorkRemoveOnDesktop
            : meId != null && perm.decidedBy == meId && perm.ownerId != null && perm.ownerId != meId
                ? t.permWorkOwnerRemoves
                : null;
    final askedBy = perm.askerId == null ? null : app.accounts[perm.askerId!];
    final askerName = perm.askerId == null ? null : askedBy == null ? t.permAskerUnseen : (askedBy.displayName.isNotEmpty ? askedBy.displayName : askedBy.handle);
    // 7일 이야기는 아직 고를 수 있거나 7일을 고른 카드에만.
    final weekTalk = owner && !noWeek && (showOptions || choseWeek);
    // 기한을 모르면(거울의 원본을 못 읽음) 지났다고 보지 않는다.
    final weekUntil = DateTime.tryParse(perm.grantExpiresAt ?? mirrorRoot?.grantExpiresAt ?? '');
    final weekOver = choseWeek && weekUntil != null && !weekUntil.isAfter(DateTime.now());
    final toolWeek = order.contains(permOptApproveMandate) || order.contains(permOptApproveNewMandate);
    final ownerAcc = perm.mandate?.ownerId == null ? null : app.accounts[perm.mandate!.ownerId!];

    final body = Padding(
        padding: widget.embeddedAnswer != null ? const EdgeInsets.only(top: 4) : const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (perm.isMirror) ...[
              Row(children: [
                Flexible(child: Text('↪ ${t.permMirrorOf}', style: theme.textTheme.labelSmall?.copyWith(color: tok.fgMuted))),
                TextButton(
                  key: Key('perm-open-original-$id'),
                  style: TextButton.styleFrom(minimumSize: const Size(0, 32), padding: const EdgeInsets.symmetric(horizontal: 6)),
                  onPressed: () => openMessageLink(context, perm.mirrorRootId!),
                  child: Text(t.permOpenOriginal),
                ),
              ]),
            ],
            Text(
              head ?? endedText ?? '',
              key: Key('ask-head-$id'),
              style: theme.textTheme.labelSmall?.copyWith(fontWeight: head == null ? FontWeight.w600 : null),
            ),
            // 칩은 원 스레드가 아닌 자리에서 소유자에게만 — 다른 채널의 위임장 이름이 드러나지 않게.
            // 위치가 적힌 도구 카드의 7일은 위임장에 적히지 않는다 — 칩을 두면 거기 더하는 것으로 읽힌다.
            if (perm.mandate != null && !placedTool && (!elsewhere || viewerIsOwner)) ...[
              const SizedBox(height: 6),
              MandateChip(mandate: perm.mandate!, ownerHandle: ownerAcc?.handle),
            ],
            // 거울에서는 정할 수 있는 사람에게만(designer 시안 v2).
            if (perm.hasAsker && (!perm.isMirror || owner)) ...[
              const SizedBox(height: 6),
              AskerRow(
                name: askerName,
                handle: askedBy?.handle,
                strong: perm.askerId == null || (perm.askerId != app.me?.id && perm.askerId != ownerId),
                tag: perm.askerId == null
                    ? t.permAskerUnknown
                    : perm.askerId == app.me?.id
                        ? t.permAskerYou
                        : perm.askerId == ownerId
                            ? t.permAskerOwner
                            : t.permAskerOther,
              ),
            ],
            if (workHere && (open || (chose == permOptApproveWork && !perm.lineRevoked))) ...[
              const SizedBox(height: 8),
              CardWorkBox(
                load: _workLoad,
                work: work,
                ended: !open,
                mine: open ? !noWeek && (work?.canAdd ?? false) : meId != null && perm.decidedBy == meId,
                everyone: open ? !noWeek && (work?.everyone ?? false) : perm.workEveryone,
                agentHandle: perm.agentId == null ? null : app.accounts[perm.agentId!]?.handle,
                span: workSpan,
                denyOnlyText: !denyOnly
                    ? null
                    : work.why == 'closed' ? t.permWorkDenyOnlyClosed : owner ? t.permWorkDenyOnly : t.permWorkDenyOnlyRequester,
                onRetry: () => setState(() => _readWork(again: true)),
                onOpen: (m) => openMessageLink(context, m),
              ),
            ],
            if (open && (oldMerge || perm.workClosed || (forWork && !workHere))) ...[
              const SizedBox(height: 6),
              Text(
                oldMerge
                    ? (order.isEmpty ? t.permOldMergeDenyOnly : t.permOldMerge)
                    : perm.workClosed ? t.permWorkNone : t.permWorkElsewhere,
                key: Key('perm-merge-note-$id'),
                style: theme.textTheme.bodySmall?.copyWith(color: tok.fgMuted),
              ),
            ],
            if (perm.line != null && s != 'superseded' && !ask.isSuperseded) ...[
              const SizedBox(height: 8),
              PermissionLineBox(
                line: perm.line!,
                place: weekTalk && (choseWeek || order.contains(permOptApproveWeek) || (placedTool && toolWeek)) ? place : null,
                untils: [
                  if (open && byRunTool)
                    for (final o in order)
                      if (o == permOptApproveTurn) (order.length > 1 ? label(o) : null, t.permUntilThisRun)
                      else if (placedTool && o != permOptApproveOnce) (order.length > 1 ? label(o) : null, t.permUntilWeek),
                ],
                limits: shownLimits,
                once: shownOnce,
                warnings: perm.shownWarnings,
                // 7일 이야기는 아직 고를 수 있거나 7일을 고른 카드에만 — 데스크톱과 같다.
                notes: [...weekNotes(t, perm.approval, place: place, deciding: weekTalk, over: weekOver, askedByMe: perm.askerId != null && perm.askerId == app.me?.id, askerName: askerName),
                  if (weekTalk && !weekOver && placedTool && (choseWeek || toolWeek)) ...[
                    (true, t.permWeekHead, t.permWeekRunsFileCode),
                    placeNote(t, place),
                  ],
                  if (weekTalk && !choseWeek && toolNoWeek != null && !toolWeek) (false, t.permNoWeekHead, t.permNoWeekWhy(toolNoWeek)),
                  if (noWeek)
                    if (noWeekParts(card, ownerHandle, order.isNotEmpty, t) case (final head, final why)) (false, head, why),
                ],
              ),
            ],
            // 더한 뒤 — 빼는 길. 버튼은 데스크톱에만 있고, 주인이 아니면 더한 사람도 스스로 거둘 수 없다.
            if (removeHint != null) ...[
              const SizedBox(height: 8),
              Text(removeHint, key: Key('perm-work-remove-$id'), style: theme.textTheme.bodySmall?.copyWith(color: tok.fgMuted)),
            ],
            if (revealedContext != null && revealedContext.isNotEmpty) ...[
              const SizedBox(height: 6),
              Text(revealedContext, key: Key('perm-context-$id'), style: theme.textTheme.bodySmall?.copyWith(color: tok.fgMuted)),
            ],
            if (ask.prompt != null && open && widget.embeddedAnswer == null && (perm.line == null || (perm.once?.ci ?? false))) ...[
              const SizedBox(height: 6),
              Text(isMergeCard(widget.message.meta) ? mergePromptText(ask.prompt!, t) : ask.prompt!, style: theme.textTheme.bodyMedium),
            ],
            const SizedBox(height: 10),
            if (open && !owner && !denyOnly)
              decideWaiting(decision, ownerHandle) ?? Text(waitLine, key: Key('perm-readonly-$id'), style: theme.textTheme.bodySmall?.copyWith(color: tok.fgMuted)),
            if (ask.isReplied && owner && !_pickAnyway && !ended && (s == null || s == 'pending'))
              TextButton(
                key: Key('ask-pick-anyway-$id'),
                style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44)),
                onPressed: () => setState(() => _pickAnyway = true),
                child: Text(t.askPickAnyway(order.length + 1)),
              ),
            if (open && !owner && (card != null || decision.hold != null) && widget.embeddedTrailing != null)
              Align(alignment: Alignment.centerRight, child: widget.embeddedTrailing),
            if (showOptions) ...[
              if (open && !perm.isMirror && perm.kind == 'tool' && perm.alsoThreads.isNotEmpty)
                if (widget.embeddedAnswer == null)
                  AlsoThreads(
                    ids: perm.alsoThreads,
                    allows: [
                      for (final o in order)
                        if (o == permOptApproveTurn) (label(o), true) else if (o != permOptApproveOnce) (label(o), false),
                    ],
                    canDeny: canDeny,
                  )
                else
                  Padding(
                    padding: const EdgeInsets.only(bottom: 6),
                    child: BundleReach(
                      others: perm.alsoThreads.length,
                      wide: [
                        for (final o in order)
                          if (o != permOptApproveTurn && o != permOptApproveOnce) label(o),
                      ],
                      canDeny: canDeny,
                    ),
                  ),
              for (final o in order)
                Padding(
                  padding: const EdgeInsets.only(bottom: 6),
                  // 높이를 못 박지 않는다 — 긴 문구는 두 줄로 감싼다. 말줄임으로 자르면 무엇을 허락하는지가 잘린다.
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(minWidth: double.infinity, minHeight: 44),
                    child: o == primary
                        ? FilledButton(
                            key: Key('ask-option-$id-$o'),
                            onPressed: _busy || decideLocked || lockedOption(o) ? null : () => _run(() => _answer(app, o)),
                            child: Text(label(o), textAlign: TextAlign.center),
                          )
                        : OutlinedButton(
                            key: Key('ask-option-$id-$o'),
                            style: OutlinedButton.styleFrom(backgroundColor: tok.surface),
                            onPressed: _busy || decideLocked || lockedOption(o) ? null : () => _run(() => _answer(app, o)),
                            child: Text(label(o), textAlign: TextAlign.center),
                          ),
                  ),
                ),
              if (perm.once != null && order.contains(permOptApproveOnce))
                Padding(
                  padding: const EdgeInsets.only(bottom: 4),
                  child: Text(t.permOnceOperatorPicks, style: theme.textTheme.bodySmall?.copyWith(color: tok.fgMuted)),
                ),
              // 묶음 줄은 [거절] 왼쪽·「원 스레드 ↗」 오른쪽 끝 한 줄이다 — 링크가 혼자 44pt 줄을 차지하지 않게.
              if (widget.embeddedTrailing != null)
                Row(
                  children: [
                    if (canDeny) TextButton(
                      key: Key('ask-option-$id-$permOptDeny'),
                      style: TextButton.styleFrom(foregroundColor: tok.danger, minimumSize: const Size(0, 44), padding: const EdgeInsets.symmetric(horizontal: 8)),
                      onPressed: _busy || decideLocked ? null : () => _run(() => _answer(app, permOptDeny)),
                      child: Text(t.permDeny),
                    ),
                    const Spacer(),
                    widget.embeddedTrailing!,
                  ],
                )
              else if (canDeny)
                SizedBox(
                  width: double.infinity,
                  height: 44,
                  child: TextButton(
                    key: Key('ask-option-$id-$permOptDeny'),
                    style: TextButton.styleFrom(foregroundColor: tok.danger),
                    onPressed: _busy || decideLocked ? null : () => _run(() => _answer(app, permOptDeny)),
                    child: Text(t.permDeny),
                  ),
                ),
              if (_inlineError != null)
                Text(_inlineError!, key: Key('ask-inline-error-$id'), style: theme.textTheme.bodySmall?.copyWith(color: tok.danger)),
            ] else if (!open) ...[
              if ((s == 'superseded' || ask.isSuperseded) && perm.supersededByMessageId != null)
                TextButton(
                  key: Key('perm-open-new-$id'),
                  style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44)),
                  onPressed: () => openMessageLink(context, perm.supersededByMessageId!),
                  child: Text('→ ${t.permOpenNewCard}'),
                ),
            ],
            if (open) ?refusedLine(decision),
          ],
        ),
      );
    if (widget.embeddedAnswer != null) return KeyedSubtree(key: Key('ask-$id'), child: body);
    return Card(
      key: Key('ask-$id'),
      margin: EdgeInsets.zero,
      color: open && owner ? theme.colorScheme.primaryContainer : null,
      child: body,
    );
  }


  /// 카드를 닫은 사람 글의 첫 줄(80자까지, 데스크톱 `quoteLine` 과 같다). 읽어 둔 목록에
  /// 없거나 **다른 스레드의 글**이면 `null` — 인용 줄만 빠진다. 지운 글은 목록에서 빠지므로
  /// 따로 거를 것이 없다(`message.deleted`).
  static String? _replyQuote(AppState app, MessageRow message, String? replyId) {
    if (replyId == null) return null;
    final root = message.threadRootId ?? message.id;
    final pool = [...?app.threads[root], ...?app.messages[message.channelId]];
    MessageRow? hit;
    for (final m in pool) {
      if (m.id == replyId && (m.threadRootId ?? m.id) == root) {
        hit = m;
        break;
      }
    }
    if (hit == null) return null;
    final lines = hit.body
        .replaceAll(RegExp(r'<@[0-9a-f-]{36}>\s*'), '')
        .split('\n')
        .map((l) => l.trim())
        .where((l) => l.isNotEmpty);
    if (lines.isEmpty) return null;
    final line = lines.first;
    return line.length > 80 ? '${line.substring(0, 79)}…' : line;
  }

  /// 고른 선택지의 이름. 서버가 모르는 id 를 주면 `null` — 지어내지 않는다.
  String? _chosenLabel(AskMeta ask) {
    for (final o in ask.options) {
      if (o.id == ask.answeredWith) return _optionLabel(context.t, o);
    }
    return null;
  }

  String _optionLabel(Strings t, AskOption o) => stallChoiceText(t, widget.message.meta, o.id)?.label ?? o.label;

  String? _optionHint(Strings t, AskOption o) => stallChoiceText(t, widget.message.meta, o.id)?.hint ?? o.hint;
}

/// [이 명령만 7일 허락]으로 끝난 카드의 머리. 기한을 모르면 「7일 허락함」까지만 말한다.
String weekResultText(Strings t, String who, String? expiresAt) =>
    expiresAt == null || DateTime.tryParse(expiresAt) == null ? t.permResultWeek(who) : standingResultText(t, who, expiresAt);

/// #1713 designer nit 1: 「7일」을 박지 않고 기한을 쓴다 — 살아 있으면 「{MM/DD}까지 허락함」, 지났으면 「7일 허락 끝남」. 데스크톱과 같은 꼴.
String standingResultText(Strings t, String who, String? expiresAt) {
  final d = expiresAt == null ? null : DateTime.tryParse(expiresAt)?.toLocal();
  if (d == null || !d.isAfter(DateTime.now())) return t.permResultStandingEnded(who);
  final date = '${d.month.toString().padLeft(2, '0')}/${d.day.toString().padLeft(2, '0')}';
  return t.permResultStandingUntil(who, date);
}
