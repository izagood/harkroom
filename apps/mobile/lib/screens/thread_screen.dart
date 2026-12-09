import 'dart:async';

import 'package:flutter/material.dart';

import '../api/models.dart';
import '../api/thread_plan.dart';
import '../api/thread_title.dart';
import '../i18n/i18n.dart';
import '../mention/render.dart';
import '../mention/sticky.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/parts.dart';
import '../ui/states.dart';
import '../ui/status_bar_scroll.dart';
import '../ui/tokens.dart';
import 'agent_exchange.dart';
import 'agent_model.dart';
import 'thread_results_screen.dart';
import 'agent_rows.dart';
import 'composer_attachments.dart';
import 'feed_pin.dart';
import 'lane_log.dart';
import 'mention_button.dart';
import 'message_feed.dart';
import 'message_list_screen.dart';
import 'message_tile.dart';
import 'search_screen.dart';
import 'thread_plan_sheet.dart';
import 'thread_title_sheet.dart';
import 'attachments.dart';

/// 스레드 하나. 루트를 맨 위에 두고 그 아래 답글이 붙는다.
///
/// ## 왜 따로 읽나
///
/// 채널 목록에는 **루트만** 실린다. 답글까지 채널에 섞으면 스레드를 만든 이유가
/// 지워지고(긴 작업 하나가 채널을 덮는다), 목록 응답도 스레드 수만큼 부푼다.
/// 그래서 여기서 `?thread=` 로 따로 읽는다.
class ThreadScreen extends StatefulWidget {
  const ThreadScreen({
    super.key,
    required this.channelId,
    required this.rootId,
    this.highlightId,
    this.highlightSeq,
    this.focusComposer = false,
    this.askStepId,
  });

  final String channelId;
  final String rootId;

  /// 열자마자 그 줄로 굴려 2초 강조할 메시지(찾기 결과·링크). 루트여도 되고 답글이어도 된다.
  final String? highlightId;

  /// [highlightId] 의 seq. 주면 스레드를 **그 자리를 가운데 둔 창**으로 받는다(`AppState.openThread`) —
  /// 긴 스레드의 옛 답글은 최신 페이지에 없어 이것 없이는 굴러갈 줄이 없다.
  final int? highlightSeq;

  /// 열자마자 작성칸에 포커스(키보드)를 준다 — 메시지 시트의 「스레드에서 답글」.
  final bool focusComposer;

  /// 열자마자 이 계획 단계에 대해 묻는다(다른 스레드의 칩에서 온 💬).
  final String? askStepId;

  @override
  State<ThreadScreen> createState() => _ThreadScreenState();
}

class _ThreadScreenState extends State<ThreadScreen> {
  final _composer = TextEditingController();
  /// @ 버튼이 칸에 포커스를 주려고 쥔다.
  final _composerFocus = FocusNode();
  bool _sending = false;
  /// 작성칸 모델 칩으로 고른 값(서버 079). 서버의 스레드 지정이 되므로 보낸 뒤에도 칩은 그 값을 이어 보인다.
  Map<String, ModelPick> _picks = const {};

  bool _loaded = false;

  /// [ThreadScreen.highlightId] 줄을 찾아 굴리는 열쇠. 한 번 굴리면 끝이다 — 사람이 굴린 뒤에 새 답글이
  /// 와도 다시 끌고 가지 않는다.
  final _hitKey = GlobalKey();
  bool _hitDone = false;
  int _hitTries = 0;
  /// 찾기 사슬이 이미 다음 프레임에 걸려 있다. 빌드마다 새 사슬을 걸면 사슬끼리 [_hitTries] 를 나눠 써서
  /// 일찍 포기했다(2026-10-13 신고) — 사슬은 늘 하나다.
  bool _hitScheduled = false;
  /// 지난 시도 때의 끝 자리. 끝에 닿았는데 끝이 더 자라지 않았으면 그 줄은 목록에 없다.
  double? _hitLastExtent;

  /// 목록 맨 위(reverse 라 끝)에 닿으면 옛 답글을 받는다 — 채널 화면의 `_maybeLoadOlder` 와 같다.
  final _scroll = ScrollController();

  /// 「↓ 최신 답글」 알약과 보던 줄 고정이 보는 자리. 본 자리(`seenSeq`)는 띠가 선 동안
  /// ([AppState.threadTailMissing])은 상태층의 수([AppState.threadTailNew])를 쓰므로 비워 둔다.
  late final _pin = FeedPin(_scroll, rebuild: setState);

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_maybeLoadOlder);
    // 쓰던 글(D8)을 되살리고, 칠 때마다 적어 둔다. 커뮤니티 key 는 **지금** 쥔다 — 옮긴 뒤 이 화면이
    // 닫혀도 글은 이 커뮤니티 자리에 남는다.
    final app = AppScope.read(context);
    _community = app.activeKey;
    _composer.text = app.draftFor(widget.rootId);
    _composer.addListener(_keepDraft);
    // 「대화 / 전체」 기억(CL-6b)을 한 번 읽는다 — 못 읽으면 「대화」로 그린다.
    unawaited(app.loadLaneView());
    if (widget.askStepId != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _startAsk(widget.askStepId!);
      });
    }
    if (widget.focusComposer) {
      // 첫 프레임 뒤에 준다 — 작성칸이 아직 나무에 없으면 포커스가 갈 곳이 없다.
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _composerFocus.requestFocus();
      });
    }
  }

  String? _community;

  void _keepDraft() {
    final c = _community;
    if (c != null) AppScope.read(context).saveDraft(c, widget.rootId, _composer.text);
  }

  void _maybeLoadOlder() {
    if (!_scroll.hasClients) return;
    final pos = _scroll.position;
    if (pos.pixels < pos.maxScrollExtent - 400) return;
    // 듣는 자리는 빌드 밖이라 `context.app`(구독)을 부르지 않는다.
    AppScope.read(context).loadOlderThread(widget.channelId, widget.rootId);
  }

  /// **`initState` 가 아니라 여기서 읽는다.**
  ///
  /// `context.app` 은 `InheritedWidget` 을 구독하는 일이고, Flutter 는 그것을
  /// `initState` 안에서 금지한다(*"dependOnInheritedWidgetOfExactType was called before
  /// initState() completed"*). 시험이 이걸 잡았다 — 실기기였으면 스레드를 처음 여는
  /// 순간 빨간 화면이었다.
  ///
  /// `didChangeDependencies` 는 의존이 바뀔 때마다 다시 불리므로 한 번만 읽도록 막는다.
  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_loaded) return;
    _loaded = true;
    // 루트는 채널에서 이미 왔지만 답글은 여기서 처음 온다. 갈 줄이 정해져 있으면 그 자리의 창을 받는다.
    context.app.openThread(widget.channelId, widget.rootId, aroundSeq: widget.highlightSeq);
  }

  @override
  void dispose() {
    _scroll.removeListener(_maybeLoadOlder);
    _pin.dispose();
    _scroll.dispose();
    _composer.removeListener(_keepDraft);
    _composer.dispose();
    _composerFocus.dispose();
    super.dispose();
  }

  /// 이 단계에 대해 묻는 중이다(시안 v6 Z3). 띠에 칩 하나만 둔다 — 다시 누르면 바꾼다.
  String? _askStepId;

  /// 묻기가 작성칸 맨 앞에 채운 멘션 글자(`@x `). 사람이 지웠으면 건드리지 않는다.
  String _askMention = '';

  /// 받는 이의 까닭 글자. 사람이 ▾로 고르면 비운다.
  String? _askReason;

  void _startAsk(String stepId) {
    final app = AppScope.read(context);
    final t = context.t;
    final plan = app.threadPlans[widget.rootId];
    PlanStep? step;
    for (final s in plan?.steps ?? const <PlanStep>[]) {
      if (s.id == stepId) step = s;
    }
    if (plan == null || step == null) return;
    final who = planAskRecipient(
      managerId: plan.managerId,
      assigneeId: stepAssignee(plan, step),
      isAgent: (id) => app.accounts[id]?.isAgent ?? false,
    );
    setState(() {
      _askStepId = stepId;
      _askReason = switch (who.reason) {
        'manager' => t.planAskReasonManager,
        'assignee' => t.planAskReasonAssignee,
        'human_assignee' => t.planAskReasonHuman,
        _ => t.planAskReasonNone,
      };
    });
    _setAskMention(who.to);
    _composerFocus.requestFocus();
  }

  void _setAskMention(String? accountId) {
    final handle = accountId == null ? null : AppScope.read(context).accounts[accountId]?.handle;
    final next = handle == null ? '' : '@$handle ';
    var text = _composer.text;
    if (_askMention.isNotEmpty && text.startsWith(_askMention)) text = text.substring(_askMention.length);
    _askMention = next;
    _composer.text = '$next$text';
    _composer.selection = TextSelection.collapsed(offset: _composer.text.length);
    setState(() {});
  }

  void _endAsk() {
    final text = _composer.text;
    if (_askMention.isNotEmpty && text.startsWith(_askMention)) _composer.text = text.substring(_askMention.length);
    setState(() {
      _askStepId = null;
      _askMention = '';
      _askReason = null;
    });
  }

  /// 보낼 글. 단계 링크는 맨 앞 멘션 바로 뒤에 넣는다 — 맨 앞 멘션이 받는 이를 정한다.
  String _withAskLink(String text) {
    final id = _askStepId;
    final plan = id == null ? null : AppScope.read(context).threadPlans[widget.rootId];
    if (id == null || plan == null) return text;
    var title = '';
    for (final s in plan.steps) {
      if (s.id == id) title = s.title;
    }
    final link = planRefText(widget.rootId, id, title);
    final m = RegExp(r'^@\S+\s*').firstMatch(text);
    if (m == null) return '$link $text';
    final rest = text.substring(m.end);
    return '${text.substring(0, m.end).trimRight()} $link${rest.isEmpty ? '' : ' $rest'}';
  }

  Future<void> _pickAskRecipient() async {
    final app = AppScope.read(context);
    final t = context.t;
    final agents = app.accounts.values.where((a) => a.isAgent && !a.isDisabled).toList(growable: false);
    final picked = await showModalBottomSheet<String>(
      context: context,
      useRootNavigator: true,
      useSafeArea: true,
      builder: (ctx) => ListView(key: const Key('plan-ask-to-list'), shrinkWrap: true, children: [
        ListTile(key: const Key('plan-ask-to-none'), title: Text(t.planAskToNone), onTap: () => Navigator.of(ctx).pop('')),
        for (final a in agents) ListTile(key: Key('plan-ask-to-${a.id}'), title: Text('@${a.handle}'), onTap: () => Navigator.of(ctx).pop(a.id)),
      ]),
    );
    if (picked == null || !mounted) return;
    setState(() => _askReason = null);
    _setAskMention(picked.isEmpty ? null : picked);
  }

  Future<void> _send() async {
    final text = _composer.text.trim();
    if (text.isEmpty || _sending) return;
    final app = context.app;
    // 첨부가 올라가는 중이면 비우지 않고 멈춘다(채널 화면과 같은 이유).
    if (app.isUploading(widget.rootId)) return;
    setState(() => _sending = true);
    // 먼저 비운다 — 남아 있으면 사람은 안 갔다고 생각하고 다시 누른다. 못 보낸 말은 목록에 남는다.
    _composer.clear();
    _pin.revealOwnSend();
    final picks = _picks;
    setState(() => _picks = const {});
    // 자동·고정 멘션을 붙인 것이 **서버로 가는 본문**이다(채널 화면과 같다). 모델 지정도 이 본문으로
    // 센다 — 친 글로 세면 고정으로 부른 에이전트에게 고른 모델이 빠진다.
    final body = withStickyMentions(_withAskLink(text), app.composerPrefix(widget.channelId, widget.rootId));
    // 옛 답글 창에서 보내면 `send` 가 먼저 최신 묶음으로 옮긴다(m3). 목록이 통째로 바뀌어도 스크롤 위치는
    // 그대로라 방금 보낸 글이 화면 밖일 수 있다 — 옮겨졌으면 맨 아래로 굴린다(designer nit).
    final wasTailMissing = app.threadTailMissing.contains(widget.rootId);
    try {
      final went = await app.send(
        widget.channelId,
        body,
        threadRootId: widget.rootId,
        agentModels: picksForBody(
          picks, body, app.accounts.values,
          threadRows: app.threadAgentModels[widget.rootId] ?? const [],
        ),
      );
      // 이번에 부른 상대는 다음 줄부터 고정이다.
      if (went) {
        app.keepStickyMentions(widget.rootId, text);
        if (_askStepId != null && mounted) {
          setState(() {
            _askStepId = null;
            _askMention = '';
            _askReason = null;
          });
        }
        // 이번만 뺀 자동 멘션은 이 글로 끝이다 — 다음 글에는 다시 붙는다.
        app.clearAutoSkips(widget.rootId);
        if (wasTailMissing && !app.threadTailMissing.contains(widget.rootId) && mounted && _scroll.hasClients) {
          _scroll.animateTo(0, duration: HarkroomMotion.base, curve: HarkroomMotion.ease);
        }
      }
      if (!went && mounted) {
        if (_composer.text.isEmpty) _composer.text = text;
        setState(() => _picks = picks);
      }
    } finally {
      if (mounted) setState(() => _sending = false);
    }
  }

  /// 「최신 답글로 ↓」 — 최신 페이지를 받고 맨 아래(reverse 목록이라 0)로 간다. 받기 전에 굴리면 창 끝에 서고,
  /// 받은 뒤 목록이 통째로 바뀌므로 그 뒤에 굴린다.
  Future<void> _jumpToLatest() async {
    final app = AppScope.read(context);
    await app.jumpToLatestReplies(widget.channelId, widget.rootId);
    if (!mounted || !_scroll.hasClients) return;
    if (app.threadTailMissing.contains(widget.rootId)) return;
    _scrollToBottom();
  }

  void _scrollToBottom() => scrollFeedToBottom(_scroll);

  /// 알약을 눌렀다. 띠가 섰으면(최신 답글이 안 실렸다) 띠와 같은 길([_jumpToLatest])로 최신 페이지를 받는다.
  /// 아니면 맨 아래로 굴린다 — 세 화면보다 멀면 한 화면 거리로 먼저 건너뛰고 굴린다(긴 애니메이션은 지연 빌드로
  /// 버벅이고 오래 걸린다).
  void _onJumpPill() {
    final app = AppScope.read(context);
    if (app.threadTailMissing.contains(widget.rootId)) {
      _jumpToLatest();
      return;
    }
    jumpFeedToBottom(_scroll);
  }

  /// 위로 굴린 동안 온 남의 답글 수. 진행 줄·깨우기는 답글로 안 센다(상태층의 [AppState.threadTailNew] 와 같은 기준).
  int _newSince(AppState app, List<MessageRow> rows) => countNewSince(rows, _pin.seenSeq, app.me?.id);

  /// 찾은 줄이면 강조로 감싼다.
  /// 이 화면에서 펼친 주고받기(구간 첫 행 id). 화면을 떠나면 다시 접힌다 — 데스크톱도 펼침을 기억하지 않는다.
  final Set<String> _openExchanges = {};

  /// 지난 빌드의 「전체」 — 「전체」→「대화」로 바뀐 그 빌드에서만 손으로 편 띠를 접는다.
  bool _lastViewAll = false;

  /// 이 화면에서 펼친 지난 줄 묶음(첫 행 id). 찾은 줄이 그 안에 있으면 펼친 채로 연다.
  final Set<String> _openPastRuns = {};

  Widget _replyRow(BuildContext context, FeedItem item) {
    if (item is FeedPastRun) {
      final hit = widget.highlightId != null && item.rows.any((m) => m.id == widget.highlightId);
      return buildPastRun(
        context,
        item,
        open: hit || _openPastRuns.contains(item.key),
        onToggle: hit
            ? () {}
            : () => setState(() {
                  if (!_openPastRuns.remove(item.key)) _openPastRuns.add(item.key);
                }),
        mark: _mark,
      );
    }
    return buildFeedItem(context, item, mark: item is FeedMessage ? (row) => _mark(item.message.id, row) : null);
  }

  /// 접힌 주고받기. 찾기·링크로 온 줄([ThreadScreen.highlightId])이 그 안에 있으면 **펼쳐서** 연다 —
  /// 접힌 줄 뒤에 숨은 것을 가리키면 사람은 엉뚱한 자리에 떨어진다.
  ///
  /// 머리 「전체」([AppState.laneViewAll])면 모든 띠가 펼쳐 선다. 작업 로그 칸 띠(`lane`)는 펼치면 **한 줄 목록**
  /// ([LaneLogList])이고, 줄을 누르면 그 자리에서 본문이 열린다. 옛 주고받기는 지금처럼 글이 통째로 선다.
  List<Widget> _exchangeRows(BuildContext context, FeedExchange item, {required bool viewAll}) {
    final hit = widget.highlightId != null && item.slot.rows.any((m) => m.id == widget.highlightId);
    final open = viewAll || hit || _openExchanges.contains(item.key);
    void toggle() => setState(() {
          if (!_openExchanges.remove(item.key)) _openExchanges.add(item.key);
        });
    final header = KeyedSubtree(
      key: feedItemKey(item),
      child: ExchangeRow(exchange: item.slot, open: open, onToggle: hit ? () {} : toggle, viewAll: viewAll),
    );
    if (!open) return [header];
    if (item.slot.lane) {
      return [
        header,
        LaneLogList(
          key: ValueKey('${feedItemKey(item).value}:lane'),
          items: item.items,
          viewAll: viewAll,
          highlightId: widget.highlightId,
          buildItem: (it) => _replyRow(context, it),
        ),
      ];
    }
    final k = context.tokens;
    return [
      header,
      Container(
        key: ValueKey('${feedItemKey(item).value}:open'),
        decoration: BoxDecoration(border: Border(left: BorderSide(color: k.borderAgent, width: 2))),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [for (final it in item.items) _replyRow(context, it)],
        ),
      ),
    ];
  }

  Widget _mark(String? id, Widget child) {
    final footer = id == null ? null : _resultFooter(id);
    final body = footer == null
        ? child
        : Column(crossAxisAlignment: CrossAxisAlignment.stretch, mainAxisSize: MainAxisSize.min, children: [child, footer]);
    return id != null && id == widget.highlightId ? HitFlash(key: _hitKey, child: body) : body;
  }

  /// s127 ④⑤ — 이번 빌드의 미리보기 버전 표지와 사람이 답한 미리보기(고른 라벨).
  Map<String, VersionTag> _versionTags = const {};
  Map<String, ({String? label})> _answered = const {};

  /// 결과 아래 작은 줄 — 「v3 · 버전 3개」 · 「✓답함 · 고른 선택지」. 둘 다 없으면 `null`.
  Widget? _resultFooter(String id) {
    final tag = _versionTags[id];
    final answer = _answered[id];
    if (tag == null && answer == null) return null;
    return Padding(
      key: Key('result-footer-$id'),
      padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter + HarkroomSize.avatar + 10, 0, HarkroomSize.gutter, 4),
      // 한 줄 말줄임(n4) · 버전 표지는 흐린 색, 답한 부분만 강조색(n5).
      child: ResultFooterText(tag: tag, answer: answer),
    );
  }

  /// s132 E — 결과물 화면을 연다. 「자리로」로 돌아오면 그 글로 굴려 강조한 스레드로 바꿔 선다
  /// (링크 점프와 같은 길: [ThreadScreen.highlightId]·[ThreadScreen.highlightSeq] — 접힌 띠도 펼친다).
  Future<void> _openResults() async {
    final navigator = Navigator.of(context);
    final row = await navigator.push<MessageRow>(MaterialPageRoute(
      builder: (_) => ThreadResultsScreen(channelId: widget.channelId, rootId: widget.rootId),
    ));
    if (row == null || !mounted) return;
    unawaited(navigator.pushReplacement(MaterialPageRoute<void>(
      builder: (_) => ThreadScreen(
        channelId: widget.channelId,
        rootId: widget.rootId,
        highlightId: row.id,
        highlightSeq: row.seq,
      ),
    )));
  }

  /// 찾은 줄로 굴린다. 목록은 화면 밖 줄을 짓지 않으므로(지연 빌드) 아직 없으면 위로(reverse 라 끝 쪽으로)
  /// 한 화면씩 밀며 찾는다 — 찾거나 끝에 닿으면 멈춘다.
  ///
  /// **시도 횟수가 아니라 끝으로 멈춘다**(2026-10-13). 전에는 30번(약 24화면)에서 끊었다 — 표가 든 긴 보고가
  /// 59개 달린 스레드에서 루트 링크를 누르면 루트에 닿기 전에 포기해 스레드 한가운데에 섰다. 끝은 지연 빌드라
  /// 미는 동안 자라므로, 끝에 닿았고 끝이 지난 시도보다 자라지 않았을 때만 "없다"로 본다. 옛 답글을 받는 중이면
  /// 그 답을 기다린다. [_hitTries] 는 무한 루프를 막는 안전띠다(한 프레임에 한 화면이면 600화면).
  void _scheduleHit() {
    if (_hitScheduled || _hitDone) return;
    _hitScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _hitScheduled = false;
      _scrollToHit();
    });
  }

  void _scrollToHit() {
    if (_hitDone || widget.highlightId == null || !mounted) return;
    final ctx = _hitKey.currentContext;
    if (ctx != null) {
      _hitDone = true;
      Scrollable.ensureVisible(ctx, alignment: 0.5, duration: HarkroomMotion.base, curve: HarkroomMotion.ease);
      return;
    }
    if (!_scroll.hasClients || ++_hitTries > 600) return;
    final pos = _scroll.position;
    if (pos.pixels >= pos.maxScrollExtent) {
      final grew = _hitLastExtent == null || pos.maxScrollExtent > _hitLastExtent!;
      _hitLastExtent = pos.maxScrollExtent;
      // 끝에 닿았다. 옛 답글이 오는 중이거나 끝이 방금 자랐으면 한 번 더 본다 — 아니면 그 줄은 목록에 없다.
      if (grew || AppScope.read(context).loadingOlderThread.contains(widget.rootId)) _scheduleHit();
      return;
    }
    _hitLastExtent = pos.maxScrollExtent;
    _scroll.jumpTo((pos.pixels + pos.viewportDimension * 0.8).clamp(0, pos.maxScrollExtent));
    _scheduleHit();
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    if (!_hitDone && widget.highlightId != null && app.threadLoad[widget.rootId] == LoadState.loaded) {
      _scheduleHit();
    }

    // 루트는 채널 목록의 것을 먼저 쓰고(채널 화면과 같은 줄), 없으면 스레드 응답에 함께 온
    // 것을 쓴다 — 받은 것 탭에서 들어오면 루트가 채널의 최근 페이지 밖일 수 있다.
    // 답글 목록(`threads`)에는 루트가 없다(`AppState.threadRoots` 주석).
    MessageRow? root = app.threadRoots[widget.rootId];
    for (final m in app.messages[widget.channelId] ?? const <MessageRow>[]) {
      if (m.id == widget.rootId) {
        root = m;
        break;
      }
    }
    // 채널 화면에서 들어온 답글은 **말풍선이 되는 것만** 그린다(`progress`·`wake` 제외) —
    // 채널에서와 같은 기준이어야 같은 스레드가 두 화면에서 달라 보이지 않는다.
    // 원글은 상태층이 `threadRoots` 로 갈라 둔다 — `threads` 에는 답글만 있다.
    final receivedRows = app.threads[widget.rootId] ?? const <MessageRow>[];
    // s127 — 작업 로그 칸(`lane == 'work'`) 글도 채팅 제자리에 흘려 회색 띠로 접는다(시트로 빼지 않는다).
    final allThreadRows = receivedRows;
    // 내가 누른 에이전트 그림의 누름 줄은 그 카드가 이 스레드에 보이면 감춘다(카드 안 ✓ 가 대신한다, 선택지 A안 #6).
    final threadRows = hideMyPressLinesUnderCards(
      allThreadRows,
      visibleIds: {?root?.id, for (final m in allThreadRows) m.id},
      meId: app.me?.id,
    );
    final built = buildFeed(threadRows);
    // 에이전트끼리의 주고받기를 **데스크톱과 같은 판정으로** 접는다(`agent_exchange.dart`). 판정은 원글까지
    // 넣어 돌린다 — 데스크톱 스레드 패널이 원글을 목록 첫 줄로 넣고 루트 id 를 주는 것과 같은 입력이어야
    // 같은 글이 접힌다. 원글 자체는 루트라 접히지 않고, 화면은 따로 그린다.
    // 결과물(미리보기·사람에게 온 카드·머지 줄·실패)은 판정이 띠를 앞뒤로 쪼갠다(s127).
    // 같은 미리보기의 옛 버전은 띠로 옮기고 최신 카드에 버전 표지를 단다(s127 ④).
    final versionFold = collapseArtifactVersions(groupAgentExchanges(
      groupProgress([?root, ...threadRows]),
      (id) => app.accounts[id]?.isAgent ?? false,
      rootId: widget.rootId,
    ));
    final folds = versionFold.slots;
    _versionTags = versionFold.tags;
    _answered = answeredResults([?root, ...threadRows], (id) {
      final a = app.accounts[id];
      return a != null && !a.isAgent;
    });
    // **첫 답글 위에는 날짜 줄을 세우지 않는다** — 바로 위 「답글 n개」 줄과 구분선이 둘 연달아 서면
    // 위계가 흐려진다(designer #1040). 원글과 날짜가 다르면 그 날짜를 구분 줄 글자에 붙인다.
    final first = built.isEmpty ? null : built.first;
    final unfolded = first is FeedMessage && first.dayBreak
        ? [FeedMessage(first.message, continued: first.continued), ...built.skip(1)]
        : built;
    final allReplies = foldPastRuns(foldExchanges(unfolded, folds), DateTime.now().toUtc());
    // 「대화」로 돌아오면 손으로 펼친 띠도 접는다 — 「대화」는 접힌 모습이라는 약속이다(데스크톱과 같다).
    final viewAll = app.laneViewAll;
    if (_lastViewAll && !viewAll) _openExchanges.clear();
    _lastViewAll = viewAll;
    // 옛/새 경계 줄(CL-6b): 표지 없는 옛 글 뒤 첫 칸 표지 글 앞에 한 번.
    final boundaryId = laneBoundaryId([?root, ...threadRows]);
    final hasFold = allReplies.any((it) => it is FeedExchange);
    final firstReplyAt = first is FeedMessage ? first.message.createdAt : null;
    final failed = app.failedSends[widget.rootId] ?? const <FailedSend>[];
    final load = app.threadLoad[widget.rootId];
    // 「↓ 최신 답글」 알약. 띠가 서 있으면 상태층의 수를, 아니면 맨 아래에서 본 뒤 온 답글 수를 쓴다.
    final tailMissing = app.threadTailMissing.contains(widget.rootId);
    if (tailMissing) {
      _pin.seenSeq = null;
      _pin.boundarySeq = null;
    } else if (load == LoadState.loaded) {
      // 빌드 중에 적어도 되는 값이다(그리기에만 쓴다).
      _pin.markSeen(threadRows.map((m) => m.seq));
    }
    final jumpNew = tailMissing ? (app.threadTailNew[widget.rootId]?.length ?? 0) : _newSince(app, threadRows);
    // 맨 아래가 보이면 숨긴다. 띠가 섰으면 띠가 보일 만한 자리(맨 아래에서 한 화면 안)에서도 숨긴다 — 같은 일을 하는
    // 둘이 한 화면에 겹치지 않게.
    // 여기(Scaffold 바깥)에서 읽는다 — 안쪽 MediaQuery 의 viewInsets 는 Scaffold 가 0 으로 지운다.
    final keyboardOpen = MediaQuery.viewInsetsOf(context).bottom > 0;
    // 본 뒤에 온 답글은 기준 아래로 — 보던 줄이 밀리지 않는다([FeedPin]). 그때는 못 보낸 말도 아래 끝으로 간다.
    final firstNew = load == LoadState.loaded ? _pin.firstNew(allReplies) : allReplies.length;
    final replies = allReplies.sublist(0, firstNew);
    final newReplies = allReplies.sublist(firstNew);
    final showJump = load == LoadState.loaded && !_pin.atBottom && (tailMissing ? _pin.far : _pin.far || jumpNew > 0);
    // 머리 모델 줄에 세울 에이전트: 스레드 글의 작성자 중 에이전트 + 본문이 부른 에이전트.
    final threadAgents = <String>[];
    for (final m in [?root, ...?app.threads[widget.rootId]]) {
      if (app.accounts[m.authorId]?.isAgent ?? false) {
        if (!threadAgents.contains(m.authorId)) threadAgents.add(m.authorId);
      }
      for (final id in calledAgentIds(m.body, app.accounts.values)) {
        if (!threadAgents.contains(id)) threadAgents.add(id);
      }
    }

    ChannelRow? channel;
    for (final c in app.channels) {
      if (c.id == widget.channelId) {
        channel = c;
        break;
      }
    }
    // 답글 수는 서버가 센 원글의 `replyCount` 를 믿는다. 아직 없으면 받은 말풍선 수(진행 줄 묶음은 빼고).
    final replyCount = root?.replyCount ?? unfolded.whereType<FeedMessage>().length;
    final countLabel = repliesCountLabel(t, replyCount);
    final dividerLabel = threadDividerLabel(t, replyCount, rootAt: root?.createdAt, firstReplyAt: firstReplyAt);
    final where = channelLabel(channel);
    // 보이는 제목(시안 B): 사람 > 계획판 목표(받아 둔 판이 있을 때만) > 에이전트 > 첫 글 규칙 제목. 없으면 채널 이름.
    final picked = root == null
        ? null
        : effectiveThreadTitle(
            title: root.threadTitle,
            planGoal: app.threadPlans[widget.rootId]?.goal,
            // 서버 본문은 `<@계정id>` 토큰이다 — 사람이 읽는 본문(@이름)으로 바꿔야 앞 이름 걷기가 먹는다.
            rootBody: displayBody(root, app.accounts,
                unknownMention: t.mentionUnknown, unknownAccount: t.systemAccountUnknown, t: t),
          );
    final pickedText = picked?.text;

    // 위에서 아래로 놓을 줄들. 화면에는 **뒤집어서**(아래부터) 쌓는다 — 열면 최신 답글이 작성칸
    // 바로 위에 오고, 새 답글이 와도 맨 아래에 붙은 채로 따라간다(개정판 3.5). 짧은 스레드는
    // 아래로 붙는다(사양 목업과 같다).
    final rows = <Widget>[
      if (root != null)
        buildFeedItem(context, FeedMessage(root), mark: (row) => _mark(root!.id, row))
      // 원글을 끝내 못 찾았다(지워졌거나 둘 다에 없다) — 답글만 덩그러니 남지 않게 그 자리를 말한다.
      else if (load == LoadState.loaded)
        ThreadRootMissing(text: t.threadRootMissing),
      if (root != null || load == LoadState.loaded) ThreadRepliesDivider(label: dividerLabel),
      // 옛 답글을 받는 중·못 받음 — 채널 맨 위와 같은 44 줄. 「처음」 줄은 세우지 않는다: 바로 위의
      // 원글이 스레드의 처음이다. 옛 서버(hasMore 를 안 줌)에서는 둘 다 서지 않아 지금과 같다.
      if (app.loadingOlderThread.contains(widget.rootId))
        FeedTopRow(top: FeedTop.loading, channelName: '', onRetry: () {})
      else if (app.olderThreadFailed.contains(widget.rootId))
        FeedTopRow(
          top: FeedTop.failed,
          channelName: '',
          onRetry: () => app.retryOlderThread(widget.channelId, widget.rootId),
        ),
      // 원글은 채널에서 이미 왔으니 늘 보인다. **답글 자리만** 상태 셋으로 나눈다.
      if (load == null || load == LoadState.loading)
        const SizedBox(height: 200, child: LoadingSkeleton(rows: 2))
      else if (load == LoadState.failed)
        SizedBox(
          height: 220,
          child: FailedState(
            title: t.threadLoadFailed,
            cause: app.failures[widget.rootId] ?? LoadFailure.network,
            onRetry: () => app.openThread(widget.channelId, widget.rootId),
          ),
        )
      else
        for (final item in replies) ...[
          if (boundaryId != null && laneLead(item).id == boundaryId) const LaneBoundaryRow(),
          if (item is FeedExchange)
            ..._exchangeRows(context, item, viewAll: viewAll)
          else
            _replyRow(context, item),
        ],
      // 링크·찾기로 받은 창 **아래**가 비었다(최신 답글이 안 실렸다) — 스레드가 여기서 끝난 것처럼 보이지 않게
      // 띠를 세운다. 누르면 최신 페이지로 간다(designer n1, #1191 후속 d1).
      if (load == LoadState.loaded && app.threadTailMissing.contains(widget.rootId))
        ThreadLatestBand(
          state: app.jumpingToLatest.contains(widget.rootId)
              ? ThreadLatestBandState.loading
              : app.latestJumpFailed.contains(widget.rootId)
                  ? ThreadLatestBandState.failed
                  : ThreadLatestBandState.idle,
          // 띠가 선 동안 소켓으로 온 새 답글이 있으면 수를 앞세운 문구로 — 옛 창에 붙이지 않았으니 여기서 알려야 한다.
          label: latestBandLabel(t, app.threadTailNew[widget.rootId]?.length ?? 0),
          highlight: (app.threadTailNew[widget.rootId]?.length ?? 0) > 0,
          failedLabel: t.threadLatestLoadFailed,
          retryLabel: t.commonRetry,
          onTap: _jumpToLatest,
        ),
      if (newReplies.isEmpty) ...failed.map((item) => FailedSendRow(item: item)),
    ];
    final belowRows = <Widget>[
      for (final item in newReplies) ...[
        if (boundaryId != null && laneLead(item).id == boundaryId) const LaneBoundaryRow(),
        if (item is FeedExchange)
          ..._exchangeRows(context, item, viewAll: viewAll)
        else
          _replyRow(context, item),
      ],
      if (newReplies.isNotEmpty) ...failed.map((item) => FailedSendRow(item: item)),
    ];

    return StatusBarScroll(controller: _scroll, child: PlanAskScope(rootId: widget.rootId, onAsk: _startAsk, child: GallerySource(
      // 크게 보기에서 넘겨 볼 그림의 범위(그림 넘겨 보기 사양 1·5).
      messages: () => [?root, ...?app.threads[widget.rootId]],
      child: Scaffold(
      // 반투명 머리(D3) — 피드가 그 밑으로 흐른다.
      extendBodyBehindAppBar: true,
      // 개정판 3.5: 「스레드」 + 부제 「# task · 답글 n개」.
      appBar: GlassAppBar(bar: AppBar(
        title: pickedText != null
            ? ThreadTitleHeader(
                title: pickedText,
                subtitle: where.isEmpty ? countLabel : '$where · $countLabel',
                auto: picked!.isAuto,
                onTap: () => openThreadTitleSheet(
                  context,
                  channelId: widget.channelId,
                  rootId: widget.rootId,
                  current: root?.threadTitle,
                  shown: pickedText,
                ),
              )
            : ThreadTitleHeader(
                title: where.isEmpty ? t.threadTitle : where,
                subtitle: countLabel,
                auto: false,
                onTap: root == null
                    ? null
                    : () => openThreadTitleSheet(
                          context,
                          channelId: widget.channelId,
                          rootId: widget.rootId,
                          current: root?.threadTitle,
                          shown: '',
                        ),
              ),
        // 머리 돋보기 → **이 스레드** 범위로 연다(데스크톱 ⌘F 와 같은 물음).
        actions: [
          // 「대화 / 전체」(CL-6b) — 접힌 띠가 있는 스레드에서만 선다(없으면 바꿀 것이 없다).
          if (hasFold || viewAll) const LaneViewSwitch(),
          // 「결과물」(s132 E) — 시안·보고·PR·카드만 모아 보는 화면.
          IconButton(
            key: const Key('thread-results'),
            tooltip: t.resultsOpen,
            icon: const Icon(Icons.inventory_2_outlined),
            onPressed: _openResults,
          ),
          SearchButton(
            key: const Key('thread-search'),
            scope: SearchScope.thread,
            channelId: widget.channelId,
            threadRootId: widget.rootId,
          ),
          const SizedBox(width: 4),
        ],
      )),
      // 토스트를 작성칸 위로 올린다(states.dart ComposerScope).
      // 위는 [GlassBody] 가 맡는다 — SafeArea 가 위를 먹으면 피드가 머리 밑으로 흐르지 못한다.
      body: ComposerScope(child: SafeArea(
        top: false,
        child: Column(
          children: [
            // `onOpenThread` 를 주지 않는다 — **이미 스레드 안이라 들어갈 곳이 없다.**
            Expanded(
              child: Stack(
              fit: StackFit.expand,
              children: [
              GlassBody(
                // 모델 바·끊김 띠는 머리 바로 밑에 겹쳐 선다 — 피드는 그 밑까지 흐르고 위 여백으로 비킨다.
                header: Column(mainAxisSize: MainAxisSize.min, children: [
                  ThreadModelBar(channelId: widget.channelId, rootId: widget.rootId, agentIds: threadAgents),
                  const ConnectionBand(),
                ]),
                builder: (context, inset) => FeedKeyboardDismiss(
                child: NotificationListener<Notification>(
                  onNotification: _pin.onNotification,
                  child: feedScrollView(
                  key: const Key('thread-feed'),
                  controller: _scroll,
                  // 버튼이 떠 있으면 그만큼 비운다 — 맨 아래 글이 버튼 밑에 깔리면 끝까지 읽을 수 없다.
                  padding: EdgeInsets.only(
                    top: 8 + inset,
                    bottom: planButtonVisible(root?.planProgress, keyboardOpen: keyboardOpen) ? 12 + planButtonHeight + 8 : 8,
                  ),
                  dividerLabel: t.threadNewDivider,
                  older: SliverList.list(children: rows.reversed.toList(growable: false)),
                  below: belowRows.isEmpty ? null : SliverList.list(children: belowRows),
                ),
              ))),
              // 작성칸 위 오른쪽에 뜬다 — 목록 위에만 겹치고 작성칸은 가리지 않는다.
              // 계획판 버튼(W5·W9) — 작성칸 위 오른쪽. 「최신 답글」 알약은 그 위로 쌓인다.
              Positioned(
                right: 16,
                bottom: 12,
                child: ThreadPlanButton(rootId: widget.rootId, progress: root?.planProgress, keyboardOpen: keyboardOpen),
              ),
              if (showJump)
                Positioned(
                  right: 16,
                  bottom: planButtonVisible(root?.planProgress, keyboardOpen: keyboardOpen) ? 12 + planButtonHeight + 8 : 12,
                  child: FeedJumpPill(
                    newCount: jumpNew,
                    loading: app.jumpingToLatest.contains(widget.rootId),
                    onTap: _onJumpPill,
                  ),
                ),
              ],
              ),
            ),
            // **스레드의 작성칸은 자기 키를 쓴다** — 채널에서 고른 사진이 답글에
            // 딸려 가지 않게.
            // 스레드 화면에도 `@` 후보 줄을 둔다 — 없던 동안 스레드 안에서는 모델을 고를 길이 없었다.
            MentionModelBar(
              controller: _composer,
              picks: _picks,
              channelId: widget.channelId,
              composerKey: widget.rootId,
              threadRootId: widget.rootId,
              onPicksChanged: (next) => setState(() => _picks = next),
            ),
            if (_askStepId != null) _PlanAskBar(
              planRef: PlanRef(rootId: widget.rootId, stepId: _askStepId!),
              mention: _askMention,
              reason: _askReason,
              onPick: () => unawaited(_pickAskRecipient()),
              onClose: _endAsk,
            ),
            ComposerAttachments(composerKey: widget.rootId),
            // 떠 있는 알약(D5). 구분선 대신 그림자가 피드와 가른다.
            ComposerPill(
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  AttachButton(composerKey: widget.rootId),
                  MentionButton(
                    controller: _composer,
                    focusNode: _composerFocus,
                    onInserted: () => setState(() {}),
                  ),
                  Expanded(
                    // 채널 작성칸과 같은 자라는 칸이다([composerField]).
                    child: composerField(
                      key: const Key('thread-composer'),
                      context: context,
                      controller: _composer,
                      focusNode: _composerFocus,
                      onChanged: (_) => setState(() {}),
                      decoration: composerDecoration(context, _askStepId != null ? t.planAskHint : t.threadReplyHint),
                    ),
                  ),
                  SendButton(
                    key: const Key('thread-send'),
                    composerKey: widget.rootId,
                    busy: _sending,
                    empty: SendButton.nothingToSend(_composer.text),
                    onPressed: _send,
                  ),
                ],
              ),
            ),
          ],
        ),
      )),
    ))));
  }

}

/// 작성칸 위 참조 띠(시안 v6 Z3·Z4): 「💬 이 단계에 대해 묻는다 [칩] ✕」 + 받는 이와 그 까닭.
class _PlanAskBar extends StatelessWidget {
  const _PlanAskBar({required this.planRef, required this.mention, required this.reason, required this.onPick, required this.onClose});

  final PlanRef planRef;
  final String mention;
  final String? reason;
  final VoidCallback onPick;
  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final meta = TextStyle(color: k.fgMuted, fontSize: HarkroomType.meta);
    return Container(
      key: const Key('plan-ask-bar'),
      margin: const EdgeInsets.symmetric(horizontal: 12),
      padding: const EdgeInsets.fromLTRB(10, 2, 2, 4),
      decoration: BoxDecoration(
        color: k.surfaceSunken,
        border: Border.all(color: k.border),
        borderRadius: const BorderRadius.vertical(top: Radius.circular(12)),
      ),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
        Row(children: [
          const Text('💬 '),
          Expanded(child: Align(alignment: Alignment.centerLeft, child: PlanRefChip(planRef: planRef, interactive: false))),
          IconButton(
            key: const Key('plan-ask-close'),
            tooltip: t.planAskClose,
            onPressed: onClose,
            icon: Icon(Icons.close, size: 16, color: k.fgMuted),
          ),
        ]),
        Row(children: [
          Text('${t.planAskTo} ', style: meta),
          InkWell(
            key: const Key('plan-ask-to'),
            onTap: onPick,
            child: ConstrainedBox(
              constraints: const BoxConstraints(minHeight: HarkroomSize.row),
              child: Align(
                widthFactor: 1,
                heightFactor: 1,
                child: Text('${mention.isEmpty ? t.planAskToNone : mention.trim()} ▾', style: TextStyle(color: k.fg, fontSize: HarkroomType.meta)),
              ),
            ),
          ),
          if (reason != null) ...[
            const SizedBox(width: 6),
            Expanded(child: Text(reason!, key: const Key('plan-ask-reason'), maxLines: 2, overflow: TextOverflow.ellipsis, style: meta)),
          ],
        ]),
      ]),
    );
  }
}

/// 위로 굴린 동안 온 남의 말 수. 진행 줄·깨우기는 세지 않는다. [seen] 이 없으면(아직 본 자리가 없다) 0.
int countNewSince(Iterable<MessageRow> rows, int? seen, String? me) {
  if (seen == null) return 0;
  var n = 0;
  for (final m in rows) {
    if (m.seq > seen && m.authorId != me && m.kind != MessageKind.progress && m.kind != MessageKind.wake) n++;
  }
  return n;
}

/// 「↓ 최신 답글」 알약의 문구. 새 답글이 있으면 「새 답글 n」, 99 를 넘으면 「99+」. [channel] 이면 「메시지」 문구다.
String jumpPillLabel(Strings t, int newCount, {bool channel = false}) => newCount <= 0
    ? (channel ? t.channelJumpLatest : t.threadJumpLatest)
    : (channel ? t.channelJumpNew : t.threadJumpNew).replaceFirst('{n}', newCount > 99 ? '99+' : '$newCount');

/// 위로 굴린 목록에 떠서 맨 아래(최신)로 데려가는 알약 — 스레드와 채널([channel])이 같은 것을 쓴다. 높이 36 이지만
/// 누르는 자리는 44 다. 새 말이 있으면 강조 면(사건), 없으면 들뜬 면 + 떠 있는 그림자(작성칸·탭 막대와 같은 한 종류).
/// 받는 중([loading])이면 화살표 대신 스피너이고 눌리지 않는다.
class FeedJumpPill extends StatelessWidget {
  const FeedJumpPill({super.key, required this.onTap, this.newCount = 0, this.loading = false, this.channel = false});

  final VoidCallback onTap;
  final int newCount;
  final bool loading;
  final bool channel;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final b = Theme.of(context).brightness;
    final hot = newCount > 0;
    final fg = hot ? k.fgOnStrong : k.fg;
    final n = newCount > 99 ? '99+' : '$newCount';
    return Semantics(
      key: Key(channel ? 'channel-jump-pill' : 'thread-jump-pill'),
      button: true,
      // 수가 바뀌면 읽기 도구가 알린다.
      liveRegion: hot,
      label: hot
          ? (channel ? t.channelJumpA11yNew : t.threadJumpA11yNew).replaceFirst('{n}', n)
          : (channel ? t.channelJumpA11y : t.threadJumpA11y),
      excludeSemantics: true,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: loading ? null : onTap,
        child: SizedBox(
          height: HarkroomSize.row,
          child: Center(
            child: DecoratedBox(
              decoration: ShapeDecoration(
                color: hot ? k.accent : k.surfaceRaised,
                shape: StadiumBorder(side: hot ? BorderSide.none : HarkroomShadow.floatBorder(b)),
                shadows: HarkroomShadow.float(b),
              ),
              child: SizedBox(
                height: 36,
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 14),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      if (loading)
                        SizedBox(width: 16, height: 16, child: CircularProgressIndicator(strokeWidth: 2, color: fg))
                      else
                        Icon(Icons.arrow_downward, size: 16, color: fg),
                      const SizedBox(width: 6),
                      Text(
                        jumpPillLabel(t, newCount, channel: channel),
                        style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: fg),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// 원글과 답글 사이의 구분 줄 「답글 n개」(개정판 3.5).
class ThreadRepliesDivider extends StatelessWidget {
  const ThreadRepliesDivider({super.key, required this.label});

  final String label;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return Padding(
      key: const Key('thread-replies-divider'),
      padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 8, HarkroomSize.gutter, 4),
      child: Row(
        children: [
          Text(label, style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: k.fgMuted)),
          const SizedBox(width: 8),
          Expanded(child: Divider(height: 1, color: k.border)),
        ],
      ),
    );
  }
}

/// 띠의 대기 문구. 새 답글이 없으면 「최신 답글로 ↓」, 있으면 수를 앞세운 한 문구(「새 답글 n개 · 최신으로 ↓」).
/// 99 를 넘으면 「99+」 — 수가 커지면 자리를 밀어내고, 그쯤이면 정확한 수는 뜻이 없다.
String latestBandLabel(Strings t, int newCount) => newCount <= 0
    ? t.threadLatestReplies
    : t.threadLatestNewReplies.replaceFirst('{n}', newCount > 99 ? '99+' : '$newCount');

/// 「최신 답글로 ↓」 띠의 세 상태(designer m1·m2). 셋이 **같은 44 상자**에 서서 바뀌어도 목록이 움직이지 않는다
/// ([FeedTopRow] 와 같은 규율).
enum ThreadLatestBandState { idle, loading, failed }

/// 창 아래의 「최신 답글로 ↓」 띠(#1191 후속 d1). [FeedTopRow] 와 같은 44 높이의 한 줄로, 눌러서 최신 페이지로 간다.
/// 가운데 글자 하나만 — 사이에 몇 개가 빠졌는지는 모르므로 수는 말하지 않는다. 받는 동안은 스피너(탭 없음),
/// 못 받았으면 「못 불러왔다 · 다시 시도」.
class ThreadLatestBand extends StatelessWidget {
  const ThreadLatestBand({
    super.key,
    required this.label,
    required this.onTap,
    this.state = ThreadLatestBandState.idle,
    this.failedLabel = '',
    this.retryLabel = '',
    this.highlight = false,
  });

  final String label;
  final String failedLabel;
  final String retryLabel;
  final ThreadLatestBandState state;
  final VoidCallback onTap;

  /// 새 답글이 있어 사건이 된 띠 — 대기 글자를 `accentText` 로. 크기·높이·모양은 그대로다(designer).
  final bool highlight;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final muted = TextStyle(fontSize: 12, color: k.fgMuted);
    final buttonStyle = TextButton.styleFrom(
      padding: const EdgeInsets.symmetric(horizontal: 12),
      minimumSize: const Size(0, HarkroomSize.row),
      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
      foregroundColor: k.fgMuted,
    );
    final Widget child = switch (state) {
      ThreadLatestBandState.loading => const SizedBox(
          key: Key('thread-latest-loading'),
          width: 18,
          height: 18,
          child: CircularProgressIndicator(strokeWidth: 2),
        ),
      ThreadLatestBandState.failed => Row(
          key: const Key('thread-latest-failed'),
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            Flexible(child: Text(failedLabel, style: muted)),
            const SizedBox(width: 6),
            Text('·', style: muted),
            const SizedBox(width: 6),
            // 옛 답글 다시 시도 줄(`FeedTopRow.older-retry`)과 같은 모양 — 안쪽 여백 0 이라 가운뎃점 양옆이 같고,
            // 색을 지정하지 않아 기본 강조색으로 "누를 수 있는 것"으로 읽힌다(designer).
            TextButton(
              key: const Key('thread-latest-retry'),
              onPressed: onTap,
              style: TextButton.styleFrom(
                padding: EdgeInsets.zero,
                minimumSize: const Size(0, HarkroomSize.row),
                tapTargetSize: MaterialTapTargetSize.shrinkWrap,
              ),
              child: Text(retryLabel),
            ),
          ],
        ),
      ThreadLatestBandState.idle => TextButton(
          key: const Key('thread-latest-go'),
          onPressed: onTap,
          style: highlight ? buttonStyle.copyWith(foregroundColor: WidgetStatePropertyAll(k.accentText)) : buttonStyle,
          child: Text(label, style: const TextStyle(fontSize: 12, fontWeight: FontWeight.w600)),
        ),
    };
    return SizedBox(
      key: const Key('thread-latest-band'),
      height: HarkroomSize.row,
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter),
        child: Center(child: child),
      ),
    );
  }
}

/// 「답글 n개」. 0 도 숫자로 쓴다 — 스레드 안에서 "답글 달기" 는 할 일이 아니라 이미 하는 중이다.
String repliesCountLabel(Strings t, int count) =>
    count == 1 ? t.threadRepliesOne : t.threadRepliesMany.replaceFirst('{n}', '$count');

/// 원글을 못 찾았을 때 그 자리의 회색 한 줄(designer #1040).
class ThreadRootMissing extends StatelessWidget {
  const ThreadRootMissing({super.key, required this.text});

  final String text;

  @override
  Widget build(BuildContext context) {
    return Padding(
      key: const Key('thread-root-missing'),
      padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 12, HarkroomSize.gutter, 4),
      child: Text(text, style: TextStyle(fontSize: 12, color: context.tokens.fgMuted)),
    );
  }
}

/// 「답글 n개」 구분 줄의 글자. 첫 답글이 원글과 다른 날이면(또는 원글을 모르면) 그 날짜를 붙인다 —
/// 「답글 2개 · 오늘」. 첫 답글 위에는 날짜 줄을 따로 세우지 않으므로 날짜는 여기서만 말한다.
String threadDividerLabel(Strings t, int count, {DateTime? rootAt, DateTime? firstReplyAt, DateTime? now}) {
  final label = repliesCountLabel(t, count);
  if (firstReplyAt == null) return label;
  if (rootAt != null && sameLocalDay(rootAt, firstReplyAt)) return label;
  return '$label · ${dayLabel(t, firstReplyAt, now: now)}';
}

/// 찾은 줄 강조: 옅은 강조 바탕 + 왼쪽 띠로 섰다가 2초 뒤 걷힌다(designer 찾기 안 ⑤).
class HitFlash extends StatefulWidget {
  const HitFlash({super.key, required this.child});

  final Widget child;

  /// 강조가 서 있는 시간.
  static const Duration hold = Duration(seconds: 2);

  @override
  State<HitFlash> createState() => HitFlashState();
}

class HitFlashState extends State<HitFlash> {
  bool on = true;
  Timer? _off;

  @override
  void initState() {
    super.initState();
    _off = Timer(HitFlash.hold, () {
      if (mounted) setState(() => on = false);
    });
  }

  @override
  void dispose() {
    _off?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return AnimatedContainer(
      duration: HarkroomMotion.base,
      curve: HarkroomMotion.ease,
      decoration: BoxDecoration(
        color: on ? k.accentSurface : Colors.transparent,
        border: Border(left: BorderSide(color: on ? k.accent : Colors.transparent, width: 3)),
      ),
      child: widget.child,
    );
  }
}
