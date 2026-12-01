/// B 틀(R5 카드 통합 B, Q3 모바일) — 에이전트 그림 버튼(①)·서버 선택 카드(②)·서버 권한 카드(③🔒)를 한 뼈대로 그린다.
///
/// - 메시지 `ui` 는 언제나 에이전트 층이다. 서버 전용 컴포넌트가 섞이면 트리 전체가 거절 상자다([A2uiView]).
/// - `cardUi` 는 tier = `uiOrigin` 으로 다시 본다. 없거나 틀리면 옛 카드(ask_card·ask_bundle_card·permission_card_view)다(B6).
///   에이전트 틀이나 `ui` 로 넘어가지 않는다.
/// - 봉인 머리·노란 띠·채운 버튼은 server_grant 에만 있다. 색은 기존 토큰만 쓴다.
/// - `agent-` 로 시작하는 id 는 에이전트가 쓴 글이다 — 평문 Text, 자동 링크 없음, 봉인 머리 밖(B9).
library;

import 'package:flutter/material.dart';

import '../api/api_client.dart';
import '../api/ask.dart';
import '../api/models.dart';
import '../api/permission_card.dart' show permOptApproveTurn;
import '../i18n/i18n.dart';
import '../screens/message_link.dart' show openMessageLink;
import '../state/app_scope.dart';
import '../ui/tokens.dart';
import 'a2ui_check.dart';
import 'a2ui_view.dart';
import 'card_flags.dart';
import 'card_press.dart';

const _serverOrigins = ['server_choice', 'server_grant'];

/// 이 글을 B 틀의 서버 카드로 그리는가. 깃발이 꺼졌거나, 서버 출처가 아니거나, `cardUi` 가 그 층 검사를 못 지나면 false —
/// 부르는 쪽은 옛 카드를 그린다(B6).
bool showsServerCardUi(MessageRow m) =>
    CardUiFlags.cardUiB.value &&
    m.kind != MessageKind.system &&
    _serverOrigins.contains(m.uiOrigin) &&
    m.cardUi != null &&
    checkUiForTier(m.cardUi, m.uiOrigin!).ok;

/// 깃발이 켜졌을 때 메시지 `ui`(에이전트 층)를 그린다. 누르는 컴포넌트가 있고 검사를 지나면 B 틀 ①, 아니면 예전 그림
/// ([A2uiView], 거절이면 그 점선 상자).
class AgentUiView extends StatelessWidget {
  const AgentUiView({super.key, required this.message, this.api});
  final MessageRow message;
  final ApiClient? api;

  @override
  Widget build(BuildContext context) {
    final ui = message.ui;
    if (!CardUiFlags.cardUiB.value || !checkUi(ui).ok || !_hasAction(ui!)) return A2uiView(ui: ui);
    return CardUiView(message: message, origin: 'agent', tree: ui, api: api);
  }

  static bool _hasAction(List<Object?> ui) => _components(ui).any((c) => const ['Button', 'ChoicePicker'].contains(c['component']));
}

/// 그 카드 권한의 소유자 계정 id — 같은 글 meta 에서만 읽는다(C1 캡션).
String? cardOwnerIdOf(Map<String, Object?> meta) {
  for (final k in const ['mergeDenial', 'permissionOnce', 'permissionRequest']) {
    final v = meta[k];
    if (v is Map && v['ownerAccountId'] is String) return v['ownerAccountId'] as String;
  }
  return null;
}

/// 묶음 카드 n번째 줄의 원본 질문(같은 글 meta). 없거나 비면 null.
String? bundlePromptOf(Map<String, Object?> meta, int item) {
  final b = meta['askBundle'];
  final items = b is Map ? b['items'] : null;
  if (items is! List || item < 0 || item >= items.length) return null;
  final it = items[item];
  final p = it is Map ? it['prompt'] : null;
  return p is String && p.trim().isNotEmpty ? p : null;
}

List<Map> _components(List<Object?> ui) {
  try {
    return (((ui[1] as Map)['updateComponents'] as Map)['components'] as List).cast<Map>();
  } catch (_) {
    return const [];
  }
}

/// 검사를 지난 트리 하나를 B 틀로 그린다. [origin] 은 서버가 찍은 도장(메시지 `ui` 는 `agent`).
class CardUiView extends StatefulWidget {
  const CardUiView({
    super.key,
    required this.message,
    required this.origin,
    required this.tree,
    this.host = CardHost.message,
    this.api,
    this.openSource,
    this.planStart,
    this.answerOption,
  });

  final MessageRow message;
  final String origin;
  final List<Object?> tree;
  final CardHost host;

  /// 시험이 넣는다. 없으면 [AppScope] 의 api.
  final ApiClient? api;
  final void Function(String rootId)? openSource;
  final Future<void> Function()? planStart;

  /// 묶음 결정 줄에 끼울 때 — 선택지 답을 묶음 길로 보낸다([CardPressRouter.answerOption]).
  final Future<void> Function(String optionId)? answerOption;

  @override
  State<CardUiView> createState() => _CardUiViewState();
}

class _CardUiViewState extends State<CardUiView> {
  String? _account;
  List<String>? _accounts;
  bool _busy = false;

  /// 답했거나 닫힌 물음 — 버튼을 모두 끈다(Q4 designer d). [build] 가 매번 다시 정한다.
  bool _closed = false;

  /// 이 글 meta 의 물음이 답해졌을 때 고른 선택지 id.
  String? _chose;

  /// ① 그림 버튼 누름이 성공한 뒤의 로컬 「✓ 라벨 시각」(designer Q4 B4, 서버 값 없음).
  String? _doneLabel;
  DateTime? _doneAt;

  CardPressRouter _router(BuildContext context) => CardPressRouter(
        api: widget.api ?? context.getInheritedWidgetOfExactType<AppScope>()?.notifier?.api,
        message: widget.message,
        origin: widget.origin,
        host: widget.host,
        openSource: widget.openSource ?? (rootId) => openMessageLink(context, rootId),
        planStart: widget.planStart,
        answerOption: widget.answerOption,
      );

  /// 누름 하나를 돌린다. 요청이 나갔으면 true — 실패·막힘·이미 도는 중이면 false.
  Future<bool> _run(Future<bool> Function() f, {String? doneLabel}) async {
    if (_busy) return false;
    setState(() => _busy = true);
    try {
      final ok = await f();
      // ① 에이전트 그림만 — ②·③ 은 같은 글 meta 의 답으로 상태 줄이 선다.
      if (ok && mounted && doneLabel != null && widget.origin == 'agent') {
        setState(() {
          _doneLabel = doneLabel;
          _doneAt = DateTime.now();
        });
      }
      return ok;
    } catch (_) {
      if (mounted) {
        ScaffoldMessenger.maybeOf(context)?.showSnackBar(SnackBar(content: Text(context.t.cardPressFailed)));
      }
      return false;
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final grant = widget.origin == 'server_grant';
    final byId = {for (final c in _components(widget.tree)) c['id'] as String: c};
    final router = _router(context);
    final root = byId[a2uiRootId];
    final badge = switch (widget.origin) {
      'agent' => t.cardGradeAgent,
      'server_choice' => t.cardGradeChoice,
      _ => t.cardGradeGrant,
    };
    // C1 — 배지 옆 고정 캡션. {agent} 는 글쓴이, {owner} 는 같은 글 meta 의 소유자.
    final app = context.getInheritedWidgetOfExactType<AppScope>()?.notifier;
    // 계정 목록에 없으면 id 앞 8자(데스크톱과 같다).
    String nameOf(String id) =>
        app != null && app.accounts.containsKey(id) ? app.displayNameOf(id) : (id.length > 8 ? id.substring(0, 8) : id);
    final ownerId = cardOwnerIdOf(widget.message.meta);
    final caption = switch (widget.origin) {
      'agent' => t.cardCaptionAgent(nameOf(widget.message.authorId)),
      'server_choice' => t.cardCaptionChoice,
      _ => t.cardCaptionGrant(ownerId == null ? '?' : nameOf(ownerId)),
    };
    // Q4 — 물음의 상태는 같은 글의 meta 에서만 읽는다(새 서버 요청 없음).
    final ask = AskMeta.read(widget.message.meta);
    final meId = app?.me?.id;
    _closed = ask != null && !ask.isOpen;
    _chose = ask?.answeredWith;
    // ② 선택 카드가 나를 기다리면 주황(accent) 「내 차례」 — 노랑(warning)은 ③ 봉인만 갖는다(designer Q4 B1).
    // 「사람 아무나」도 사람인 나에게는 내 차례다(옛 ask_card·데스크톱 askIsForMe 와 같다, designer Q4 B2).
    final to = ask?.to;
    final myTurn = widget.origin == 'server_choice' &&
        ask != null &&
        ask.isOpen &&
        meId != null &&
        (to is AskAnyHuman || (to is AskAccount && to.accountId == meId));
    String? status;
    if (ask != null && ask.answeredWith != null) {
      final chose = ask.answeredWith!;
      final label = chose == askTextOptionId
          ? (ask.answeredText ?? chose)
          : chose == permOptApproveTurn
              ? t.cardGrantApproveTurn
              : ask.options.where((o) => o.id == chose).map((o) => o.label).firstOrNull ?? chose;
      final time = _hm(_answeredAt(widget.message));
      final by = ask.answeredBy;
      status = (by != null && by != meId ? t.cardAnsweredBy(label, time, nameOf(by)) : t.cardAnswered(label, time)).replaceAll('  ', ' ').trim();
    } else if (_closed) {
      status = t.askClosed;
    } else if (ask == null && _doneLabel != null) {
      status = t.cardAnswered(_doneLabel!, _hm(_doneAt));
    }
    final dimmed = ask == null && _doneLabel != null;
    final card = Container(
      key: Key('card-ui-${widget.message.id}'),
      decoration: BoxDecoration(
        color: k.surfaceRaised,
        border: Border.all(color: grant ? k.warningBorder : myTurn ? k.accent : k.border),
        borderRadius: BorderRadius.circular(HarkroomRadius.row),
      ),
      clipBehavior: Clip.antiAlias,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (grant)
            // 봉인 머리 + 노란 띠 — server_grant 에만. 에이전트 글은 이 안에 들어가지 않는다(B9).
            Container(
              key: const Key('card-seal-header'),
              color: k.warningSurface,
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
              child: Text(t.cardSealHeader, style: TextStyle(color: k.warning, fontWeight: FontWeight.w600)),
            ),
          Padding(
            padding: const EdgeInsets.all(10),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Wrap(
                  spacing: 6,
                  runSpacing: 2,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    Container(
                      key: const Key('card-grade-badge'),
                      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                      decoration: BoxDecoration(
                        color: k.surfaceSunken,
                        borderRadius: BorderRadius.circular(HarkroomRadius.sm),
                      ),
                      child: Text(badge, style: TextStyle(fontSize: 12, color: k.fgMuted)),
                    ),
                    Text(caption, key: const Key('card-caption'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
                    if (myTurn)
                      Text(t.cardMyTurn, key: const Key('card-my-turn'), style: TextStyle(fontSize: 12, color: k.accentText, fontWeight: FontWeight.w600)),
                  ],
                ),
                const SizedBox(height: 8),
                if (root != null) _safeNode(context, router, byId, root),
                if (status != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 6),
                    child: Text(status, key: const Key('card-status'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
                  ),
              ],
            ),
          ),
        ],
      ),
    );
    return dimmed ? Opacity(key: const Key('card-dimmed'), opacity: 0.7, child: card) : card;
  }

  /// 트리를 그리다 예외가 나면 점선 상자 한 줄로 — **릴리스 빌드의 ErrorWidget 은 연회색 상자이고, 높이가 정해지지 않은
  /// 피드 안에서는 100,000 논리 픽셀까지 커져 화면을 덮는다**(12-01 실기기, `spans` 만 있는 Text).
  Widget _safeNode(BuildContext context, CardPressRouter router, Map<String, Map> byId, Map root) {
    try {
      return _node(context, router, byId, root, 0);
    } catch (e, st) {
      FlutterError.reportError(FlutterErrorDetails(exception: e, stack: st, library: 'card_ui_view'));
      return const A2uiRejected();
    }
  }

  /// 답했거나 닫힌 물음에서 접는 컴포넌트 — 선택지와 Reply 칸. 답은 아래 「✓ 라벨 시각」 상태 줄이 말한다
  /// (옛 AskCard 의 `showOptions = ask.isOpen` 과 같다, 12-01 실기기: 끈 채 남아 있어 안 접힌 것으로 보였다).
  bool _folded(Map c) => _closed && (c['component'] == 'ChoicePicker' || c['component'] == 'TextField');

  Widget _node(BuildContext context, CardPressRouter router, Map<String, Map> byId, Map c, int depth) {
    if (_folded(c)) return const SizedBox.shrink();
    final t = context.t;
    final k = context.tokens;
    final id = c['id'] as String;
    final grant = widget.origin == 'server_grant';
    // 모바일은 세로로 쌓고 꽉 찬 폭·높이 44(designer Q3-2). 채운 버튼은 server_grant 의 결정 버튼뿐, 거절은 outline(Q3-1).
    const tall = Size.fromHeight(44);
    Widget button(String label, VoidCallback? onPressed, {Key? key, bool outline = false}) => SizedBox(
          width: double.infinity,
          child: grant && !outline
              ? FilledButton(key: key, style: FilledButton.styleFrom(minimumSize: tall), onPressed: _busy || _closed ? null : onPressed, child: Text(label))
              : OutlinedButton(key: key, style: OutlinedButton.styleFrom(minimumSize: tall), onPressed: _busy || _closed ? null : onPressed, child: Text(label)),
        );

    switch (c['component']) {
      case 'Column':
        if (depth >= a2uiMaxDepth) return const SizedBox.shrink();
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            for (final ch in (c['children'] as List).cast<String>())
              if (byId[ch] != null && !_folded(byId[ch]!))
                Padding(padding: const EdgeInsets.only(bottom: 6), child: _node(context, router, byId, byId[ch]!, depth + 1)),
          ],
        );
      case 'Text':
        // v4 `spans`(링크 조각)는 예전 그림과 같은 [A2uiText] 로 — `text` 가 없으니 아래 평문 길로 가면 예외다.
        if (c['spans'] is List) return KeyedSubtree(key: Key('card-text-$id'), child: A2uiText(c: c));
        // 평문 — 마크다운·자동 링크를 지나지 않는다(B9). agent- 글도 서버 글도 같은 Text 다.
        final variant = c['variant'];
        return Text(
          c['text'] as String,
          key: Key('card-text-$id'),
          style: TextStyle(
            color: variant == 'caption' ? k.fgMuted : k.fg,
            fontWeight: variant == 'heading' ? FontWeight.w600 : null,
          ),
        );
      case 'Table':
        final cols = (c['columns'] as List).cast<String>();
        final rows = (c['rows'] as List).cast<List>();
        // v4 링크 칸(`{text, href}`)이 있으면 예전 그림의 표로 — 한 줄 글자로 이으면 Map 이 그대로 찍히고 링크도 죽는다.
        if (rows.any((r) => r.any((v) => v is Map))) return A2uiTable(key: Key('card-table-$id'), c: c);
        return Text(
          [cols.join(' · '), for (final r in rows) r.join(' · ')].join('\n'),
          style: TextStyle(color: k.fg),
        );
      case 'Stat':
        return Text(
          [c['label'], c['value'], c['unit']].whereType<String>().where((s) => s.isNotEmpty).join(' '),
          style: TextStyle(color: k.fg),
        );
      case 'Button':
        final route = router.routeOf('Button');
        // plan_start 는 계획 보드에서만 요청이 된다 — 메시지 카드에서는 누를 수 없다(0 요청).
        final live = route != null && (route != 'plan_start' || widget.host == CardHost.planBoard);
        final label = c['label'] as String;
        return button(label, live ? () => _run(() => router.press(c), doneLabel: label) : null, key: Key('card-button-$id'));
      case 'ChoicePicker':
        final opts = (c['options'] as List).cast<Map>();
        // ○/◉ 표시 + 「하나를 고르면 바로 보냅니다」(designer b). 고른 것은 같은 글 meta 의 답으로 안다.
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (!_closed)
              Padding(
                padding: const EdgeInsets.only(bottom: 6),
                child: Text(t.cardChoiceHint, key: Key('card-choice-hint-$id'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
              ),
            for (var i = 0; i < opts.length; i++)
              Padding(
                padding: EdgeInsets.only(bottom: i == opts.length - 1 ? 0 : 6),
                child: button(
                  '${_chose != null && router.askOptionIdAt(i) == _chose ? '◉' : '○'} ${opts[i]['label'] as String}',
                  () => _run(() => router.press(c, index: i), doneLabel: opts[i]['label'] as String),
                  key: Key('card-choice-$id-$i'),
                ),
              ),
          ],
        );
      case 'TextField':
        return _CardTextField(
          key: Key('card-textfield-$id'),
          label: c['label'] as String,
          placeholder: c['placeholder'] as String?,
          send: _closed ? null : (text) => _run(() => router.press(c, text: text)),
        );
      case 'BundleRow':
        final item = c['item'] as int;
        return InkWell(
          key: Key('card-bundle-$id'),
          onTap: () => _run(() => router.press(c)),
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 4),
            // 데스크톱처럼 원본 질문을 보이고, 없을 때만 번호(designer Q3-4).
            child: Text(bundlePromptOf(widget.message.meta, item) ?? t.cardBundleRow(item + 1), style: TextStyle(color: k.link)),
          ),
        );
      case 'ScopeList':
        return Column(
          key: Key('card-scope-$id'),
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            for (final r in (c['rows'] as List).cast<Map>())
              Text('${t.cardScopeField(r['field'] as String)}: ${r['value']}', style: TextStyle(color: k.fg)),
          ],
        );
      case 'GrantButton':
        final g = c['grant'];
        // B2 — 낱말이 같은 글 meta 와 맞지 않으면 버튼이 없다.
        if (!router.grantMatches(g)) return const SizedBox.shrink();
        final label = switch (g) {
          'approve' => t.cardGrantApprove,
          'decline' => t.cardGrantDecline,
          'reapprove' => t.cardGrantReapprove,
          'grant_7d' => t.cardGrantSevenDays,
          'approve_turn' => t.cardGrantApproveTurn,
          _ => t.cardGrantApproveOnce,
        };
        return button(label, () => _run(() => router.press(c, account: _account)), key: Key('card-grant-$g'), outline: g == 'decline');
      case 'AccountSelect':
        if (router.onceAgentId == null) return const SizedBox.shrink();
        final accounts = _accounts;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            OutlinedButton(
              key: Key('card-account-$id'),
              onPressed: _busy || _closed
                  ? null
                  : () => _run(() async {
                        // B3 — 계정 목록은 누를 때 받아 온다.
                        final list = await router.fetchAccounts();
                        if (mounted) setState(() => _accounts = list);
                        return true;
                      }),
              child: Text(_account ?? t.cardAccountPick),
            ),
            if (accounts != null && accounts.isEmpty) Text(t.cardAccountNone, style: TextStyle(color: k.fgMuted)),
            if (accounts != null)
              for (final a in accounts)
                TextButton(key: Key('card-account-opt-$a'), onPressed: () => setState(() => _account = a), child: Text(a)),
          ],
        );
    }
    return const SizedBox.shrink();
  }
}

class _CardTextField extends StatefulWidget {
  const _CardTextField({super.key, required this.label, required this.placeholder, required this.send});
  final String label;
  final String? placeholder;
  /// 보냈으면 true — 그때만 입력칸을 비운다(실패하면 쓴 글을 남겨 다시 보내게).
  final Future<bool> Function(String text)? send;

  @override
  State<_CardTextField> createState() => _CardTextFieldState();
}

class _CardTextFieldState extends State<_CardTextField> {
  final _c = TextEditingController();

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  Future<void> _send() async {
    final text = _c.text;
    final ok = await widget.send!(text);
    // 보내는 사이 더 쓴 글은 지우지 않는다.
    if (ok && mounted && _c.text == text) _c.clear();
  }

  @override
  Widget build(BuildContext context) => Row(
        children: [
          Expanded(
            child: TextField(
              controller: _c,
              decoration: InputDecoration(labelText: widget.label, hintText: widget.placeholder),
            ),
          ),
          TextButton(onPressed: widget.send == null ? null : _send, child: Text(context.t.cardTextSend)),
        ],
      );
}

/// 답한 시각 — 같은 글 meta 의 `ask.answeredAt` 이 있으면 그것, 없으면 글이 고쳐진 시각(답이 글을 고친다).
DateTime? _answeredAt(MessageRow m) {
  final ask = m.meta['ask'];
  final at = ask is Map && ask['answeredAt'] is String ? DateTime.tryParse(ask['answeredAt'] as String) : null;
  return at ?? m.editedAt;
}

String _hm(DateTime? at) {
  if (at == null) return '';
  final l = at.toLocal();
  return '${l.hour.toString().padLeft(2, '0')}:${l.minute.toString().padLeft(2, '0')}';
}
