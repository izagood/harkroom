import 'dart:async';

import 'package:flutter/material.dart';

import '../a2ui/card_ui_view.dart';
import '../api/api_error.dart';
import '../api/ask.dart';
import '../api/models.dart';
import '../api/permission_card.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/states.dart';
import '../ui/tokens.dart';
import 'ask_card.dart';
import 'message_link.dart';

/// **묶음 카드**(선택 카드 P1, 스레드 596146cc) — 관리 에이전트가 여러 에이전트의 사람 앞 카드를 한 장에 줄로
/// 모은 것. 데스크톱 `AskBundleCard` 와 같은 판정이다.
///
/// ## 줄의 상태는 원본에서 읽는다
///
/// 묶음 meta 는 원본을 가리킬 뿐 상태를 싣지 않는다(정본은 하나). 줄마다 `GET /messages/:id` 로 원본을 읽고,
/// **묶음 행이 바뀔 때마다** 다시 읽는다 — 원본이 바뀌면 서버가 묶음에 `message.updated` 를 보낸다. 원본을 못
/// 보면(403) 그 줄은 「원본 카드를 볼 수 없다」로 선다.
///
/// ## 「추천대로」는 서버가 다시 거른다
///
/// 되돌릴 수 없는 줄·추천 없는 줄·링크 줄은 빠지고, 빠진 까닭을 줄마다 남긴다(security 3b ②).
/// 「추천대로」를 누른 뒤 실제로 보내기까지 기다리는 초(시안 9절).
const bundleAcceptDelaySeconds = 5;

/// 위에서부터 펼쳐 두는 권한 줄 수. 나머지는 한 줄로 두고 눌러야 펼친다 — 그 줄에는 결정 버튼이 없다(대상·경고·이유를 보기 전에
/// 누르지 않게). 하나를 정해 접히면 다음 줄이 펼쳐진다. 375pt 에서는 줄 하나가 약 330pt 라 하나만 펼친다(데스크톱은 3).
const bundleOpenDecideRows = 1;

class AskBundleCard extends StatefulWidget {
  const AskBundleCard({super.key, required this.message, required this.bundle});

  final MessageRow message;
  final AskBundleMeta bundle;

  @override
  State<AskBundleCard> createState() => _AskBundleCardState();
}

class _AskBundleCardState extends State<AskBundleCard> {
  /// 원본 `meta`. 못 본 줄은 [_unavailable] 에.
  final Map<String, Map<String, Object?>> _roots = {};
  final Set<String> _unavailable = {};
  List<BundleAcceptResult>? _results;
  final Map<String, MessageRow> _rootRows = {};
  final Map<String, String> _rowErrors = {};

  /// 보류가 서버에서 거절된 줄(409) — 회색 안내 한 줄. 빨간 [_rowErrors] 와 다르다(못 보낸 것이 아니다).
  final Map<String, String> _rowNotes = {};
  bool _decideHere = false;
  final Set<String> _expanded = {};

  /// 보류한 줄 중 「그래도 고르기」로 선택지를 다시 펼친 줄.
  final Set<String> _reopened = {};
  bool _busy = false;

  /// 「추천대로」를 누른 뒤 보내기까지 남은 초. null 이면 기다리지 않는다(#1288 designer s2) — 답은 되돌릴 수 없어서
  /// 한 박자 둔다. 취소하면 아무것도 보내지 않는다(서버에는 답을 지우는 길이 없다).
  int? _countdown;
  Timer? _tick;
  int _loadGen = 0;
  bool _started = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_started) {
      _started = true;
      _load();
    }
  }

  @override
  void didUpdateWidget(AskBundleCard old) {
    super.didUpdateWidget(old);
    // 묶음 행이 새로 왔다 = 원본 어딘가가 바뀌었다는 알림. 다시 읽는다.
    if (!identical(old.message, widget.message)) _load();
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  /// 5초를 세고 0 이 되면 그때 보낸다.
  void _startAccept(AppState app) {
    _tick?.cancel();
    setState(() => _countdown = bundleAcceptDelaySeconds);
    _tick = Timer.periodic(const Duration(seconds: 1), (timer) {
      if (!mounted) return timer.cancel();
      final next = (_countdown ?? 0) - 1;
      if (next > 0) {
        setState(() => _countdown = next);
        return;
      }
      timer.cancel();
      setState(() => _countdown = null);
      _run(null, () async {
        final results = await app.acceptRecommendedBundle(widget.message.channelId, widget.message.id);
        if (mounted) setState(() => _results = results);
      });
    });
  }

  void _cancelAccept() {
    _tick?.cancel();
    setState(() => _countdown = null);
  }

  Future<void> _load() async {
    final gen = ++_loadGen;
    final app = AppScope.read(context);
    final decideHere = await app.bundleDecideSupported();
    final pairs = await Future.wait(widget.bundle.items.map((item) async {
      try {
        return (item.rootId, await app.fetchMessage(item.rootId));
      } on Object {
        return (item.rootId, null);
      }
    }));
    if (!mounted || gen != _loadGen) return;
    setState(() {
      _decideHere = decideHere;
      _roots.clear();
      _rootRows.clear();
      _unavailable.clear();
      for (final (id, row) in pairs) {
        if (row == null) {
          _unavailable.add(id);
        } else {
          _roots[id] = row.meta;
          _rootRows[id] = row;
        }
      }
    });
  }

  /// [rootId] 가 있으면 그 줄의 일이다. 없으면(일괄) 어느 줄이라고 할 수 없으니 전처럼 알림으로 띄운다.
  Future<void> _run(String? rootId, Future<void> Function() action) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      if (rootId != null) {
        _rowErrors.remove(rootId);
        _rowNotes.remove(rootId);
      }
    });
    try {
      await action();
    } on Object catch (e) {
      // 어느 줄이 실패했는지 보이게 그 줄 안에 적는다.
      if (!mounted) return;
      final text = e is ApiError && e.status == 403 ? context.t.bundleUnavailable : context.t.askFailed;
      if (rootId != null) {
        setState(() => _rowErrors[rootId] = text);
      } else {
        showFailureToast(context, text, retry: () => _run(null, action));
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// 줄의 「보류」 — 원본 카드에 `reason: held` 를 보낸다(원 카드의 보류 줄과 같은 문).
  ///
  /// **줄은 서버가 돌려준 원본 행으로 그린다** — 200 이어도 그 행이 보류가 아니면(그 사이 답 등) 그 행대로 선다.
  /// 서버가 거절하면(409) 회색 안내를 적고 원본을 다시 읽는다. 그 밖의 실패는 [_run] 이 빨간 줄로 적는다.
  Future<void> _hold(AppState app, String rootChannelId, String rootId) => _run(rootId, () async {
        final MessageRow row;
        try {
          row = await app.holdBundleRoot(rootChannelId, rootId);
        } on ApiError catch (e) {
          if (e.status != 409) rethrow;
          if (!mounted) return;
          final t = context.t;
          setState(() => _rowNotes[rootId] = e.code == 'hold_not_allowed' ? t.askHoldNotAllowed : t.askHoldRejected);
          unawaited(_load());
          return;
        }
        if (!mounted) return;
        setState(() {
          _roots[rootId] = row.meta;
          _rootRows[rootId] = row;
        });
      });

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    final theme = Theme.of(context);
    final items = widget.bundle.items;
    final rows = [
      for (final item in items)
        (item, bundleRowState(item, _roots[item.rootId], unavailable: _unavailable.contains(item.rootId), decideHere: _decideHere)),
    ];
    final firstDecideRows = {
      for (final r in rows.where((r) => r.$2 is BundleRowDecide).take(bundleOpenDecideRows)) r.$1.rootId,
    };
    final open = rows.where((r) => r.$2 is BundleRowOpen || r.$2 is BundleRowLink || r.$2 is BundleRowDecide).length;
    // 서버가 언제나 빼는 줄(되돌릴 수 없음·링크)은 n 에서 뺀다 — 다시 눌러도 같다(#1288 designer s1).
    final skipped = {
      for (final r in _results ?? const <BundleAcceptResult>[])
        if (r.outcome == 'skipped_irreversible' || r.outcome == 'skipped_link') r.rootId,
    };
    final recommendable = rows
        .where((r) =>
            r.$2 is BundleRowOpen &&
            !skipped.contains(r.$1.rootId) &&
            bundleRecommended((r.$2 as BundleRowOpen).ask.options) != null)
        .length;

    return Card(
      key: Key('ask-bundle-${widget.message.id}'),
      margin: EdgeInsets.zero,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(12, 10, 12, 8),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              open > 0 ? t.bundleRemaining(open, rows.length) : t.bundleAllDone(rows.length),
              key: Key('ask-bundle-head-${widget.message.id}'),
              style: theme.textTheme.labelMedium?.copyWith(
                fontWeight: FontWeight.w600,
                color: open > 0 ? theme.colorScheme.primary : null,
              ),
            ),
            for (final (i, (item, state)) in rows.indexed) ...[
              if (i > 0) Divider(height: 12, color: context.tokens.border),
              _BundleRow(
                item: item,
                state: state,
                app: app,
                t: t,
                busy: _busy || _countdown != null,
                result: _results?.where((r) => r.rootId == item.rootId).firstOrNull,
                root: _rootRows[item.rootId],
                collapsed: state is BundleRowDecide && !firstDecideRows.contains(item.rootId) && !_expanded.contains(item.rootId),
                onExpand: () => setState(() => _expanded.add(item.rootId)),
                error: _rowErrors[item.rootId],
                note: _rowNotes[item.rootId],
                reopened: _reopened.contains(item.rootId),
                onReopen: () => setState(() => _reopened.add(item.rootId)),
                onPick: (optionId) => _run(item.rootId, () => app.answerBundleItem(
                    widget.message.channelId, widget.message.id, item.rootId, optionId)),
                onHold: (rootChannelId) => _hold(app, rootChannelId, item.rootId),
                onDecline: (rootChannelId) => _run(item.rootId, () => app.closeBundleRoot(rootChannelId, item.rootId)),
                onDecide: (optionId) => app.answerBundleItem(
                    widget.message.channelId, widget.message.id, item.rootId, optionId),
              ),
            ],
            if (_countdown != null) ...[
              const SizedBox(height: 8),
              Row(
                key: Key('ask-bundle-pending-${widget.message.id}'),
                children: [
                  Expanded(child: Text(t.bundleAcceptPending(recommendable, _countdown!), style: theme.textTheme.bodyMedium)),
                  TextButton(
                    key: Key('ask-bundle-cancel-${widget.message.id}'),
                    onPressed: _cancelAccept,
                    child: Text(t.bundleAcceptCancel),
                  ),
                ],
              ),
            ] else if (recommendable > 0) ...[
              const SizedBox(height: 8),
              OutlinedButton(
                key: Key('ask-bundle-accept-${widget.message.id}'),
                onPressed: _busy ? null : () => _startAccept(app),
                child: Text(t.bundleAcceptRecommended(recommendable)),
              ),
              Text(t.bundleAcceptNote, style: theme.textTheme.bodySmall),
            ],
          ],
        ),
      ),
    );
  }
}

String _nameOf(AppState app, String? id, Strings t) {
  final a = id == null ? null : app.accounts[id];
  if (a == null) return t.bundleSomeone;
  return a.displayName.isNotEmpty ? a.displayName : a.handle;
}

/// [linkOnly] — 줄에 단추 없이 원 스레드 링크만 있다.
String? _skipText(Strings t, String outcome, {required bool linkOnly}) => switch (outcome) {
      'skipped_irreversible' => t.bundleSkipIrreversible,
      'skipped_no_recommendation' => t.bundleSkipNoRecommendation,
      'skipped_link' => linkOnly ? t.bundleSkipInThread : t.bundleSkipLink,
      'failed' => t.bundleSkipFailed,
      _ => null,
    };

class _BundleRow extends StatelessWidget {
  const _BundleRow({
    required this.item,
    required this.state,
    required this.app,
    required this.t,
    required this.busy,
    required this.onPick,
    required this.onHold,
    required this.onDecline,
    required this.onDecide,
    required this.collapsed,
    required this.onExpand,
    required this.reopened,
    required this.onReopen,
    this.root,
    this.error,
    this.note,
    this.result,
  });

  final AskBundleItem item;
  final BundleRowState state;
  final AppState app;
  final Strings t;
  final bool busy;
  final void Function(String optionId) onPick;
  final void Function(String rootChannelId) onHold;

  /// 보류할 수 없는 원본(멈춤·특정 계정 앞 카드 등)에 남는 옛 「답하지 않기」.
  final void Function(String rootChannelId) onDecline;

  /// 보류한 줄을 「그래도 고르기」로 다시 펼쳤나 — 선택지는 다시 서지만 「보류」 링크는 다시 서지 않는다.
  final bool reopened;
  final VoidCallback onReopen;

  /// 보류 거절(409)의 회색 안내 한 줄.
  final String? note;
  final Future<void> Function(String optionId) onDecide;
  final MessageRow? root;
  final bool collapsed;
  final VoidCallback onExpand;
  final String? error;
  final BundleAcceptResult? result;

  /// 끝난 권한 줄 — 결과 낱말 뒤에 대상 앞부분을 남긴다. 어느 스레드의 위임장인지 쓴다. 권한 줄이 아니면 null.
  String? _permResult(BundleRowAnswered s, String who) {
    final perm = root == null ? null : PermissionCardInfo.read(root!.meta);
    final line = perm?.line;
    if (perm == null || line == null) return null;
    final head = switch (s.chose) {
      // 위임장 줄 없이 7일 허락으로 끝났으면 위임장에 더했다고 말하지 않는다(원 카드와 같은 판정).
      permOptApproveNewMandate || permOptApproveMandate || 'approve' when perm.grantedWithoutLine => '✓ ${standingResultText(t, who, perm.grantExpiresAt)}',
      permOptDeny => t.permResultDenied(who),
      permOptApproveTurn => '✓ ${perm.byRun ? t.permResultThisRun(who) : t.permResultTurn(who)}',
      permOptApproveWeek => '✓ ${weekResultText(t, who, perm.grantExpiresAt)}',
      permOptApproveNewMandate => '✓ ${t.permResultNewAddedElsewhere(who)}',
      permOptApproveMandate || 'approve' => '✓ ${t.permResultAddedElsewhere(who)}',
      permOptApproveOnce || 'approve_hour' => '✓ ${t.permResultOnce(who)}',
      _ => null,
    };
    if (head == null) return null;
    final gh = perm.ghUserUsed == null ? '' : ' · gh ${perm.ghUserUsed}';
    return '$head$gh  ${line.cap} ${line.scope}';
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final muted = theme.textTheme.bodySmall?.copyWith(color: context.tokens.fgSubtle);
    final settled = state is! BundleRowOpen &&
        state is! BundleRowLink &&
        state is! BundleRowLoading &&
        state is! BundleRowDecide &&
        !(state is BundleRowHeld && reopened);
    void goOriginal() => openMessageLink(context, item.rootId);
    final linkStyle = TextButton.styleFrom(padding: const EdgeInsets.symmetric(horizontal: 8), minimumSize: const Size(0, 44));
    List<Widget> optionChips(AskMeta ask) => [
          for (final o in ask.options)
            ActionChip(
              key: Key('ask-bundle-option-${item.rootId}-${o.id}'),
              tooltip: o.hint,
              onPressed: busy ? null : () => onPick(o.id),
              label: Text(o.recommended ? '${o.label} · ${t.bundleRecommended}' : o.label),
            ),
        ];
    Widget replyInThread() => TextButton(
          key: Key('ask-bundle-reply-${item.rootId}'),
          style: linkStyle,
          onPressed: goOriginal,
          child: Text(t.bundleReplyInThread),
        );
    final skip = result != null && result!.skipped ? _skipText(t, result!.outcome, linkOnly: state is BundleRowLink) : null;

    return Column(
      key: Key('ask-bundle-row-${item.rootId}'),
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(_nameOf(app, item.askerId, t), style: muted),
        Text(
          item.prompt,
          maxLines: settled ? 1 : 2,
          overflow: TextOverflow.ellipsis,
          style: theme.textTheme.bodyMedium?.copyWith(color: settled ? context.tokens.fgMuted : null),
        ),
        const SizedBox(height: 4),
        switch (state) {
          BundleRowOpen(:final ask) => Wrap(
              spacing: 6,
              runSpacing: 6,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                ...optionChips(ask),
                // 「보류」 — 옛 「답하지 않기」 자리. 서버가 보류를 받는 카드에만(멈춤·특정 계정 앞 카드는 아니다).
                if (root == null || askHoldable(root!.meta))
                  TextButton(
                    key: Key('ask-bundle-hold-${item.rootId}'),
                    style: linkStyle,
                    onPressed: busy || root == null ? null : () => onHold(root!.channelId),
                    child: Text(t.bundleHold),
                  )
                else if (askClosable(root!.meta))
                  // 보류할 수 없는 원본 — 옛 「답하지 않기」가 남는다(빼면 이 줄을 닫을 길이 없다).
                  TextButton(
                    key: Key('ask-bundle-decline-${item.rootId}'),
                    style: linkStyle,
                    onPressed: busy ? null : () => onDecline(root!.channelId),
                    child: Text(t.askDecline),
                  ),
                replyInThread(),
              ],
            ),
          // 보류한 줄 — 서버가 적은 `closedReason: held` 로만 선다. 다시 펼치면 선택지가 서고 「보류」는 다시 서지 않는다.
          BundleRowHeld(:final ask) => Wrap(
              spacing: 6,
              runSpacing: 6,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Text(
                  () {
                    final at = ask.closedAt == null ? null : DateTime.tryParse(ask.closedAt!)?.toLocal();
                    final head = t.askHeld('').trim();
                    if (at == null) return head;
                    return '$head · ${at.hour.toString().padLeft(2, '0')}:${at.minute.toString().padLeft(2, '0')}';
                  }(),
                  key: Key('ask-bundle-held-${item.rootId}'),
                  style: muted,
                ),
                if (!reopened)
                  TextButton(
                    key: Key('ask-bundle-pick-anyway-${item.rootId}'),
                    style: linkStyle,
                    onPressed: onReopen,
                    child: Text(t.askPickAnyway(ask.options.length)),
                  )
                else ...[
                  ...optionChips(ask),
                  replyInThread(),
                ],
              ],
            ),
          BundleRowDecide() when root != null && collapsed => Row(
              children: [
                Expanded(
                  child: Text(
                    () {
                      final line = PermissionCardInfo.read(root!.meta)?.line;
                      return line == null ? '' : '${line.cap} ${line.scope}';
                    }(),
                    key: Key('ask-bundle-target-${item.rootId}'),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: theme.textTheme.bodySmall?.copyWith(color: context.tokens.fgMuted, fontFamily: 'monospace'),
                  ),
                ),
                TextButton(
                  key: Key('ask-bundle-expand-${item.rootId}'),
                  style: TextButton.styleFrom(padding: const EdgeInsets.symmetric(horizontal: 8), minimumSize: const Size(0, 44)),
                  onPressed: onExpand,
                  child: Text(t.bundleExpandToDecide),
                ),
              ],
            ),
          // 원본 글의 cardUi 가 층 검사를 지나면 B 틀, 아니면 옛 카드(B6). 원본은 앱이 기존 API 로 읽은 글이다(B8).
          BundleRowDecide() when root != null && showsServerCardUi(root!) => Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                serverCardEntry(root!, key: Key('ask-bundle-cardui-${item.rootId}'), answerOption: onDecide)!,
                Align(
                  alignment: Alignment.centerRight,
                  child: TextButton(
                    key: Key('ask-bundle-original-${item.rootId}'),
                    style: TextButton.styleFrom(padding: const EdgeInsets.symmetric(horizontal: 8), minimumSize: const Size(0, 44)),
                    onPressed: goOriginal,
                    child: Text(t.bundleOriginalThread),
                  ),
                ),
              ],
            ),
          BundleRowDecide() when root != null => AskCard(
              message: root!,
              ask: AskMeta.read(root!.meta)!,
              embeddedAnswer: onDecide,
              embeddedTrailing: TextButton(
                key: Key('ask-bundle-original-${item.rootId}'),
                style: TextButton.styleFrom(padding: const EdgeInsets.symmetric(horizontal: 8), minimumSize: const Size(0, 44)),
                onPressed: goOriginal,
                child: Text(t.bundleOriginalThread),
              ),
            ),
          BundleRowDecide() => Text(t.bundleLoading, style: muted),
          BundleRowLink() => TextButton(
              key: Key('ask-bundle-link-${item.rootId}'),
              style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 32)),
              onPressed: goOriginal,
              child: Text(t.bundleDecideInThread),
            ),
          BundleRowLoading() => Text(t.bundleLoading, style: muted),
          BundleRowUnavailable() => Text(t.bundleUnavailable, style: muted),
          final BundleRowAnswered s => Text(
              _permResult(s, _nameOf(app, s.by, t)) ?? t.bundleAnswered(s.label ?? '—', _nameOf(app, s.by, t)),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: muted,
            ),
          BundleRowReplied(:final by, :final note, :final noteBy) => Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(t.bundleReplied(_nameOf(app, by, t)), style: muted),
                if (note != null && note.isNotEmpty)
                  Container(
                    key: Key('ask-bundle-note-${item.rootId}'),
                    margin: const EdgeInsets.only(top: 2),
                    padding: const EdgeInsets.only(left: 8),
                    decoration: BoxDecoration(border: Border(left: BorderSide(color: theme.dividerColor, width: 2))),
                    // 요지는 관리 에이전트가 옮긴 말이다 — 사람의 말로 읽히지 않게 누가 요약했는지 밝힌다(security n1).
                    child: Text('${t.bundleNoteBy(_nameOf(app, noteBy, t))} $note',
                        maxLines: 2, overflow: TextOverflow.ellipsis, style: theme.textTheme.bodySmall),
                  ),
              ],
            ),
          BundleRowSuperseded() => Text(t.askSuperseded, style: muted),
          BundleRowExpired() => Text('${t.askExpired} · ${t.askExpiredHint}', style: muted),
          BundleRowDeclined() => Text(t.askClosed, style: muted),
        },
        if (note != null)
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: Text('ⓘ $note',
                key: Key('ask-bundle-note-hold-${item.rootId}'),
                style: theme.textTheme.bodySmall?.copyWith(color: context.tokens.fgMuted)),
          ),
        if (error != null)
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: Text(error!, key: Key('ask-bundle-error-${item.rootId}'), style: theme.textTheme.bodySmall?.copyWith(color: context.tokens.danger)),
          ),
        if (skip != null)
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: Text(skip,
                key: Key('ask-bundle-skip-${item.rootId}'),
                style: theme.textTheme.bodySmall?.copyWith(color: context.tokens.fgMuted)),
          ),
      ],
    );
  }
}
