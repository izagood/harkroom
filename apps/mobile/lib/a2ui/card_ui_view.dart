/// B 틀(R5 카드 통합 B, Q3 모바일) — 에이전트 그림 버튼(①)·서버 선택 카드(②)·서버 권한 카드(③🔒)를 한 뼈대로 그린다.
///
/// - 메시지 `ui` 는 언제나 에이전트 층이다. 서버 전용 컴포넌트가 섞이면 트리 전체가 거절 상자다([A2uiView]).
/// - `cardUi` 는 tier = `uiOrigin` 으로 다시 본다. 없거나 틀리면 옛 카드(ask_card·ask_bundle_card·permission_card_view)다(B6).
///   에이전트 틀이나 `ui` 로 넘어가지 않는다.
/// - 봉인 머리·노란 띠·채운 버튼은 server_grant 에만 있다. 색은 기존 토큰만 쓴다.
/// - `agent-` 로 시작하는 id 는 에이전트가 쓴 글이다 — 평문 Text, 자동 링크 없음, 봉인 머리 밖(B9).
library;

import 'package:flutter/material.dart';

import '../api/agent_meta.dart' show LoopStall, StuckCard;
import '../api/api_client.dart';
import '../api/api_error.dart';
import '../api/ask.dart';
import '../api/merge_card_text.dart';
import '../api/models.dart';
import '../api/permission_card.dart'
    show PermissionCardInfo, permOptApproveMandate, permOptApproveNewMandate, permOptApproveOnce, permOptApproveTurn, permOptDeny;
import '../i18n/i18n.dart';
import '../screens/card_decision.dart';
import '../screens/message_link.dart' show openMessageLink;
import '../screens/stuck_thread_link.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart' show AppState;
import '../ui/ask_hold_row.dart';
import '../ui/tokens.dart';
import 'a2ui_check.dart';
import 'a2ui_row_layout.dart';
import 'a2ui_v10.dart';
import 'a2ui_v9.dart';
import 'a2ui_view.dart';
import 'card_press.dart';
import 'stall_choice.dart';

const _serverOrigins = ['server_choice', 'server_grant'];

/// 서버 그림에는 저장소·위치와 도구 카드에 7일이 없는 까닭을 적을 칸이 없다 — 그 값이 실린 카드는 앱의 카드가 그린다.
/// 허락 줄([AskBundleItem.link])이 든 묶음도 그렇다: 묶음 그림은 줄의 물음만 실어 무엇을 허락하는지·단추·까닭이 없다.
bool _needsAppCard(Map<String, Object?> meta) {
  if (AskBundleMeta.read(meta)?.items.any((i) => i.link) ?? false) return true;
  final perm = PermissionCardInfo.read(meta);
  return perm != null && (perm.place != null || perm.toolNoWeek != null);
}

/// 이 글을 B 틀의 서버 카드로 그리는가. 서버 출처가 아니거나 `cardUi` 가 그 층 검사를 못 지나면 false —
/// 부르는 쪽은 옛 카드를 그린다(B6).
bool showsServerCardUi(MessageRow m) =>
    m.kind != MessageKind.system &&
    _serverOrigins.contains(m.uiOrigin) &&
    m.cardUi != null &&
    !_needsAppCard(m.meta) &&
    checkUiForTier(m.cardUi, m.uiOrigin!).ok;

/// 글 목록·묶음 줄이 서버 카드를 그리는 자리 하나 — 언제나 새 입구 [A2uiTierView.server] 를 지난다(카드 통합 P4).
/// [showsServerCardUi] 를 스스로 확인하고, 아니면 null(부르는 쪽은 옛 카드, B6). 판정을 건너 부를 길은 없다(security n1).
Widget? serverCardEntry(MessageRow m, {Key? key, Future<void> Function(String optionId)? answerOption}) =>
    showsServerCardUi(m)
        ? A2uiTierView.server(key: key, tier: m.uiOrigin!, tree: m.cardUi!, message: m, answerOption: answerOption)
        : null;

/// A2UI 그림의 입구 하나(카드 통합 P1) — 글 목록은 그림을 이것으로만 그린다. 데스크톱 `A2uiView.tsx` 와 같은 모양이다.
///
/// 층(tier)은 **데이터가 온 자리**로 정한다(security B1):
/// - [A2uiTierView.agent] — 언제나 그 글의 `message.ui`. 트리를 인자로 받지 않는다.
/// - [A2uiTierView.server] — 서버가 읽을 때 meta 에서 지은 `cardUi`(저장 안 함)만, 부르는 곳이 층과 함께 넘긴다.
///
/// 서버 전용 5종은 두 겹으로 막는다: ① `checkUiForTier` 층 허용 목록(거절이면 점선 상자),
/// ② [CardUiView] 의 그리기 등록 — 5종은 server 층에서만 그린다([serverOnlyAllowed]).
class A2uiTierView extends StatelessWidget {
  const A2uiTierView.agent({super.key, required this.message, this.api})
      : tier = 'agent',
        tree = null,
        answerOption = null;
  const A2uiTierView.server({super.key, required this.tier, required List<Object?> this.tree, required this.message, this.api, this.answerOption})
      : assert(tier == 'server_choice' || tier == 'server_grant');

  final String tier;
  final List<Object?>? tree;
  final MessageRow message;
  final ApiClient? api;

  /// 묶음 결정 줄에 끼울 때만(server 층) — [CardUiView.answerOption] 으로 넘긴다.
  final Future<void> Function(String optionId)? answerOption;

  @override
  Widget build(BuildContext context) {
    if (tier != 'agent') {
      final t = tree!;
      if (!checkUiForTier(t, tier).ok) return const SizedBox.shrink();
      return CardUiView(message: message, origin: tier, tree: t, api: api, answerOption: answerOption);
    }
    final ui = message.ui;
    // 거절·누를 것 없는 그림은 예전 그림([A2uiView], 거절이면 그 점선 상자). 누르는 칸·입력·v10 바인딩이 있으면 B 틀 ①.
    if (!checkUi(ui).ok || !(_hasAction(ui!) || _usesV10(ui))) return A2uiView(ui: ui, message: message, api: api);
    // 계약은 받지만 이 앱이 아직 못 그리는 컴포넌트(카탈로그가 렌더러보다 먼저 늘 때, v9 List 등)는 B 틀이 빈 자리로
    // 그리지 않게 예전 그림으로 보낸다 — 라이브러리가 이름을 대는 점선 상자로 거절한다.
    // 거절 상자는 **그 모르는 이름**을 댄다 — 라이브러리에 맡기면 B 틀 전용 Button 을 먼저 만나 엉뚱한 이름을 댄다(#2793 n1).
    for (final c in _components(ui)) {
      final name = c['component'];
      if (!cardAgentDrawable.contains(name)) return A2uiRejected(component: name is String ? name : null);
    }
    return A2uiSurfaceSizeBox(
        ui: ui, builder: (h) => CardUiView(message: message, origin: 'agent', tree: ui, api: api, boxHeight: h));
  }

  static bool _hasAction(List<Object?> ui) => _components(ui).any((c) => const ['Button', 'ChoicePicker'].contains(c['component']));

  /// v10 — 입력·바인딩 Text·데이터 모델은 예전 그림([A2uiView])이 그리지 않는다. 언제나 B 틀로 간다.
  static bool _usesV10(List<Object?> ui) =>
      ui.length > 2 ||
      _components(ui).any((c) => a2uiInputComponents.contains(c['component']) || (c['component'] == 'Text' && c['text'] is Map));
}

/// 서버 전용 컴포넌트 — 층마다 그릴 수 있는 것(층 허용 목록 `x-harkroom-tiers` 와 같다). agent 층은 비어 있다.
const _serverOnlyByTier = <String, Set<String>>{
  'agent': {},
  'server_choice': {'TextField', 'BundleRow'},
  'server_grant': {'ScopeList', 'GrantButton', 'AccountSelect'},
};
/// 이 앱의 B 틀이 에이전트 그림에서 실제로 그리는 컴포넌트. 렌더러를 더하면 여기에도 더한다.
const cardAgentDrawable = {
  'Column', 'Row', 'Divider', 'Image', 'Card', 'Text', 'Table', 'Checklist', 'Stat', 'Button', 'ChoicePicker',
  'List', 'Tabs', 'Modal', 'Icon', 'Video', 'AudioPlayer',
  // v10 입력 — 값은 그림 안 데이터 모델([A2uiDataModel])에만 있다. TextField 는 `value` 바인딩이 있을 때만 agent 층 입력이다.
  'CheckBox', 'TextField', 'DateTimeInput', 'Slider',
};
const cardServerOnlyComponents = {'TextField', 'BundleRow', 'ScopeList', 'GrantButton', 'AccountSelect'};

/// 이 층에서 서버 전용 [component] 를 그려도 되는가(B1 둘째 겹).
bool serverOnlyAllowed(String origin, String component) => _serverOnlyByTier[origin]?.contains(component) ?? false;

/// 내가 이 에이전트 그림을 누른 기록 — 같은 스레드의 누름 시스템 줄(`meta.uiAction.messageId` = 이 글, 일으킨 계정 = 나,
/// `uiRev` = 지금 그림 판). 서버는 (글, 컴포넌트, 누른 사람, 판)마다 한 번만 받는다(`ui_action.rs` already_clicked).
/// 남이 누른 기록은 보지 않는다 — 그 카드는 나에게 아직 열려 있다.
({String label, DateTime at})? myPressOf(Iterable<MessageRow> thread, MessageRow card, String? meId) {
  if (meId == null) return null;
  final rev = card.editedAt?.millisecondsSinceEpoch ?? 0;
  for (final m in thread) {
    if (m.kind != MessageKind.system || m.authorId != meId) continue;
    final a = m.meta['uiAction'];
    if (a is! Map || a['messageId'] != card.id) continue;
    final r = a['uiRev'];
    if (r is num && r.toInt() != rev) continue;
    final label = a['label'];
    if (label is String) return (label: label, at: m.createdAt);
  }
  return null;
}

/// 권한 요청 사본이 이미 끝났는가(`meta.permissionRequest.status` 가 pending 이 아님). 서버 칸으로만 읽는다.
bool permissionDecided(Map<String, Object?> meta) {
  final pr = meta['permissionRequest'];
  final st = pr is Map ? pr['status'] : null;
  return st is String && st != 'pending';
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
  /// 밖에서는 [A2uiTierView] 로만 그린다 — 층 판정을 건너 B 틀을 바로 세우는 길을 막는다(security n1).
  /// 시험만 바로 부른다. 다른 파일이 부르면 `flutter analyze` 가 invalid_use_of_visible_for_testing_member 로 막는다.
  @visibleForTesting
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
    this.boxHeight,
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

  /// v11 createSurface `height` 로 정해진 상자 높이([A2uiSurfaceSizeBox]). 있으면 틀(테두리·바탕·모서리)은 이 높이로 고정하고
  /// 안만 세로로 스크롤한다 — 머리줄도 같이 스크롤된다(데스크톱 CardFrame 과 같은 꼴, designer #2843).
  final double? boxHeight;

  @override
  State<CardUiView> createState() => _CardUiViewState();
}

class _CardUiViewState extends State<CardUiView> with CardDecisionState<CardUiView> {
  /// v10 데이터 모델 — 이 그림(surface)의 화면 상태. 세 번째 메시지 `updateDataModel` 로 시작하고, 그림이 바뀌면 다시 시작한다.
  late A2uiDataModel _dm = A2uiDataModel.fromTree(widget.tree);

  @override
  void didUpdateWidget(CardUiView old) {
    super.didUpdateWidget(old);
    if (!identical(old.tree, widget.tree) || old.message.editedAt != widget.message.editedAt) {
      _dm = A2uiDataModel.fromTree(widget.tree);
    }
    // 카드 meta 가 다시 오면 409 뒤 바꾼 주 버튼을 푼다.
    if (!identical(old.message.meta, widget.message.meta)) {
      _mandateDown = false;
      cardChanged();
    }
  }

  String? _account;
  List<String>? _accounts;
  bool _busy = false;

  /// 이 사람이 이 카드에서 누를 수 있는 것과 소유자 이름. [build] 가 매번 다시 정한다. 권한 카드가 아니면 비어 있다.
  CardDecisionView _decision = const CardDecisionView();
  String? _ownerHandle;

  /// 오래 가는 허락이 실린 카드인데 이 사람은 줄 수 없다.
  bool _noStanding = false;

  /// 답했거나 닫힌 물음 — 버튼을 모두 끈다(Q4 designer d). [build] 가 매번 다시 정한다.
  bool _closed = false;

  /// 글로 답해 닫혔거나(`replied`) 보류한(`held`) ② 선택 카드를 「그래도 고르기」로 다시 펼쳤다 — 옛 AskCard `_pickAnyway` 와 같다.
  /// 서버는 이 두 사유로 닫힌 카드의 늦은 답만 받는다(ask.rs `answer_ask_row`). 화면에만 있는 값이라 다시 그리면(새 글 등) 유지된다.
  bool _pickAnyway = false;

  /// 보류(「지금은 안 고름」)를 보내는 중 — 보류 줄이 「보류하는 중…」이 되고 선택지·Reply 도 꺼진다([_busy] 와 같이 선다).
  bool _holding = false;

  /// 보류가 거절됐거나(409) 못 보냈다 — 보류 줄 아래 한 줄. 다시 누르면 지운다.
  AskHoldNote? _holdNote;

  /// 이 글 meta 의 물음이 답해졌을 때 고른 선택지 id.
  String? _chose;

  /// ① 그림 버튼 누름이 성공한 뒤의 로컬 「✓ 라벨 시각」(designer Q4 B4). 누름 줄이 도착하면 그 기록이 대신한다.
  String? _doneLabel;
  DateTime? _doneAt;

  /// Modal trigger 칸 아래(자손 전부)의 컴포넌트 id — 여기 있는 Button·ChoicePicker 는 열기만 한다(누름 길·접힘·✓ 없음).
  /// [build] 가 매번 다시 정한다.
  Set<String> _inTrigger = const {};

  /// 보내는 중인 선택지 줄(그 줄 원 자리에 회전 표시, 나머지는 흐림 — 선택지 A안 #3).
  int? _pendingIndex;

  /// ① 그림 누름이 실패했다 — 꼬리에 danger 한 줄(A안 #3). 다시 누르면 지운다.
  bool _failed = false;

  /// ③ 결정 버튼 누름을 서버가 거절한 코드(409 `mandate_unavailable` 등) — 버튼 아래 ⓘ 까닭 한 줄(시안 v1 ③). 다시 누르면 지운다.
  String? _rejectCode;

  /// standing 답([이 위임장 동안]·[위임장 만들고 더하기]·[다시 승인])이 409 `mandate_unavailable` 로 거절됐다 —
  /// [이번 한 번 머지]가 채운 버튼이 되고 standing 은 outline 으로 내린다. meta 가 다시 오면 풀린다([didUpdateWidget]).
  bool _mandateDown = false;

  CardPressRouter _router(BuildContext context) => CardPressRouter(
        api: widget.api ?? context.getInheritedWidgetOfExactType<AppScope>()?.notifier?.api,
        message: widget.message,
        origin: widget.origin,
        host: widget.host,
        openSource: widget.openSource ?? (rootId) => openMessageLink(context, rootId),
        planStart: widget.planStart,
        answerOption: widget.answerOption,
        // 앱의 api 를 쓸 때만 앱 상태 길로(응답 글을 그 자리에서 반영). 시험이 api 를 넣으면 그 api 로 바로.
        answerAsk: widget.api == null ? context.getInheritedWidgetOfExactType<AppScope>()?.notifier?.answerAsk : null,
      );

  /// 결정 버튼 거절 코드 → 까닭 한 줄(designer 시안 v1 ③, 데스크톱 `grantRejectKey` 와 같다). null = 줄 없음 —
  /// 이미 정해진 카드(already_*·superseded)는 다시 받은 카드가 결과를 보여 준다. 모르는 코드는 코드를 그대로 적는다.
  String? _rejectText(Strings t) => switch (_rejectCode) {
        null || 'already_answered' || 'already_decided' || 'superseded' => null,
        'mandate_unavailable' => t.cardGrantErrMandateUnavailable,
        'mandate_line_failed' => t.cardGrantErrMandateLineFailed,
        'not_once' => t.cardGrantErrNotOnce,
        'forbidden' => t.permErrForbidden,
        final c => t.cardGrantErrOther(c),
      };

  /// 누름 하나를 돌린다. 요청이 나갔으면 true — 실패·막힘·이미 도는 중이면 false.
  Future<bool> _run(Future<bool> Function() f, {String? doneLabel, int? index, bool standing = false}) async {
    if (_busy) return false;
    setState(() {
      refused = null;
      _busy = true;
      _pendingIndex = index;
      _failed = false;
      _rejectCode = null;
      _holdNote = null;
    });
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
    } catch (e) {
      if (widget.origin == 'server_grant' && e is ApiError && e.code == 'forbidden' && await onForbidden()) return false;
      if (mounted) {
        // ① 그림은 꼬리에 한 줄로 말한다(A안 #3). ②·③ 은 머리가 있는 카드라 전처럼 토스트.
        if (widget.origin == 'agent') {
          setState(() => _failed = true);
        } else if (widget.origin == 'server_grant' && e is ApiError) {
          // ③ 결정 버튼 거절은 토스트 대신 버튼 아래 까닭 한 줄(데스크톱 PressError 와 같다).
          setState(() {
            _rejectCode = e.code;
            if (standing && e.code == 'mandate_unavailable') _mandateDown = true;
          });
        } else {
          ScaffoldMessenger.maybeOf(context)?.showSnackBar(SnackBar(
                content: Text(e is ApiError ? context.t.cardPressRejected(e.code) : context.t.cardPressFailed),
              ));
        }
      }
      return false;
    } finally {
      if (mounted) {
        setState(() {
          _busy = false;
          _pendingIndex = null;
        });
      }
    }
  }

  /// 보류 줄 누름 — `ask-close` 에 `reason: held`. 확인 창은 없다.
  ///
  /// **「보류함」은 여기서 그리지 않는다.** 앱 상태가 서버가 돌려준 글로 그 자리를 덮고, [build] 가 그 글의
  /// `ask.closedReason` 으로 그린다 — 200 이어도 그 글이 보류가 아니면(그 사이 답 등) 그 글대로 선다.
  Future<void> _hold() async {
    if (_busy) return;
    final app = context.getInheritedWidgetOfExactType<AppScope>()?.notifier;
    final m = widget.message;
    setState(() {
      _busy = true;
      _holding = true;
      _holdNote = null;
      _failed = false;
      _rejectCode = null;
    });
    try {
      // 앱의 api 를 쓸 때만 앱 상태 길로(응답 글을 그 자리에서 반영). 시험이 api 를 넣으면 그 api 로 바로.
      if (widget.api == null && app != null) {
        await app.holdAsk(m.channelId, m.id);
      } else {
        await widget.api!.closeAsk(m.channelId, m.id, reason: 'held');
      }
    } catch (e) {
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

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final grant = widget.origin == 'server_grant';
    final byId = {for (final c in _components(widget.tree)) c['id'] as String: c};
    final router = _router(context);
    final root = byId[a2uiRootId];
    _inTrigger = modalTriggerIds(byId);
    // 서버로 갈 누름이 trigger 밖에 하나라도 있는가 — 없으면 「고르면 바로 …에게 보냄」 캡션을 달지 않는다(security #2794).
    final sendsOutside = byId.values
        .any((c) => const ['Button', 'ChoicePicker'].contains(c['component']) &&
            !_inTrigger.contains(c['id']) &&
            !(c['component'] == 'Button' && a2uiButtonLink(c).link));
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
      _ => switch (_readGrantDecision(app, ownerId)) {
          'once' => t.cardCaptionGrantOnce,
          'week' => t.cardCaptionGrantWeek,
          _ => t.cardCaptionGrant(ownerId == null ? '?' : nameOf(ownerId)),
        },
    };
    // Q4 — 물음의 상태는 같은 글의 meta 에서만 읽는다(새 서버 요청 없음).
    final ask = AskMeta.read(widget.message.meta);
    final meId = app?.me?.id;
    final agent = widget.origin == 'agent';
    // ① 그림 — 내가 누른 기록(같은 스레드의 누름 줄)이 있으면 접는다(선택지 A안 #5). 기록이 오기 전에는 방금 누른 로컬 값.
    final press = agent && app != null
        ? myPressOf(app.threads[widget.message.threadRootId ?? widget.message.id] ?? const [], widget.message, meId)
        : null;
    final pressLabel = press?.label ?? (agent ? _doneLabel : null);
    final pressAt = press?.at ?? _doneAt;
    // ② 선택 카드가 나를 기다리면 주황(accent) 「내 차례」 — 노랑(warning)은 ③ 봉인만 갖는다(designer Q4 B1).
    // 「사람 아무나」도 사람인 나에게는 내 차례다(옛 ask_card·데스크톱 askIsForMe 와 같다, designer Q4 B2).
    final to = ask?.to;
    final forMe = meId != null && (to is AskAnyHuman || (to is AskAccount && to.accountId == meId));
    // 글로 답해 닫혔거나 보류한 ② 카드만 다시 열 수 있다 — 답한 카드·대체·만료·답하지 않기는 그대로 잠근다(서버도 받지 않는다).
    final canReopen = widget.origin == 'server_choice' && ask != null && ask.takesLateAnswer && forMe;
    final reopened = canReopen && _pickAnyway;
    // 보류 줄 — 열린 ② 카드에서 내가 답할 사람이고 서버가 보류를 받는 카드일 때만(권한·머지 거절·멈춤·특정 계정 앞 카드는 아니다).
    // 묶음 결정 줄에 끼운 카드에도 없다. 다시 펼친 보류 카드는 열린 카드가 아니라 줄이 다시 서지 않는다.
    final canHold = widget.origin == 'server_choice' &&
        ask != null &&
        ask.isOpen &&
        forMe &&
        widget.answerOption == null &&
        askHoldable(widget.message.meta);
    // ③ 권한 카드 — 선택지 답 없이 다른 길(글 승인·이번 한 번 머지 등)로 결정된 요청도 닫힌 카드다.
    // 서버는 그 요청에 다시 답을 받지 않는다 — 버튼을 열어 두면 누를 때마다 거절 토스트만 남는다.
    _closed = (ask != null && !ask.isOpen && !reopened) || pressLabel != null || permissionDecided(widget.message.meta);
    _chose = ask?.answeredWith;
    final myTurn = widget.origin == 'server_choice' &&
        ask != null &&
        ask.isOpen &&
        meId != null &&
        (to is AskAnyHuman || (to is AskAccount && to.accountId == meId));
    // 막힘 카드는 받는 사람만 답한다 — 다른 사람에게는 물음·선택지·답 칸 대신 누가 고르는지 적는다.
    final pickerId = widget.origin == 'server_choice' &&
            ask != null &&
            ask.isOpen &&
            !forMe &&
            to is AskAccount &&
            StuckCard.read(widget.message.meta) != null
        ? to.accountId
        : null;
    String? status;
    if (ask != null && ask.answeredWith != null) {
      final chose = ask.answeredWith!;
      final label = chose == askTextOptionId
          ? (ask.answeredText ?? chose)
          : chose == permOptApproveTurn
              ? t.cardGrantApproveTurn
              // 멈춤 카드는 고른 선택지 이름도 앱 사전에서 찾는다(선택지 목록과 같은 글자).
              : stallChoiceText(t, widget.message.meta, chose)?.label ??
                  (isMergeCard(widget.message.meta) ? mergeOptionLabel(chose, t) : null) ??
                  ask.options.where((o) => o.id == chose).map((o) => o.label).firstOrNull ??
                  chose;
      final time = _hm(_answeredAt(widget.message));
      final by = ask.answeredBy;
      // 글 「승인」은 이번 한 번(`approve_once`)으로 닫힌다 — ask 선택지에 없으니 무엇을 허락했는지·누가·글로를 적는다(시안 v1 ⑤).
      final onceByChat = chose == permOptApproveOnce && !ask.options.any((o) => o.id == chose);
      // 누구도 시각도 없으면 꼬리(「 · 글로」)를 붙이지 않는다.
      final tail = by != null || time.isNotEmpty;
      status = onceByChat
          ? [
              '✓ ${t.cardGrantedOnce}',
              if (by != null) nameOf(by),
              if (tail && _answeredVia(widget.message) == 'chat') t.cardViaChat(time).trim() else if (time.isNotEmpty) time,
            ].join(' · ')
          : (by != null && by != meId ? t.cardAnsweredBy(label, time, nameOf(by)) : t.cardAnswered(label, time)).replaceAll('  ', ' ').trim();
    } else if (ask != null && ask.isHeld && pressLabel == null) {
      // 보류한 카드 — 서버가 적은 `closedReason: held` 로만 선다. 답할 사람에게는 늦게 고를 수 있다고, 남에게는 누가 보류했는지.
      final at = ask.closedAt == null ? null : DateTime.tryParse(ask.closedAt!);
      final head = t.askHeld(_hm(at)).trim();
      final by = ask.closedBy;
      status = forMe ? '$head · ${t.askHeldWhy}' : (by == null ? head : '$head · ${t.askHeldBy(nameOf(by))}');
    } else if (ask != null && !ask.isOpen && pressLabel == null) {
      // 서버가 닫은 막힘 카드는 까닭(풀림·끝남)을 말한다.
      final ended = stuckEndedText(t, widget.message.meta);
      status = ended == null ? t.askClosed : '$ended ${_hm(ask.closedAt == null ? null : DateTime.tryParse(ask.closedAt!))}'.trim();
    } else if (pressLabel == null && permissionDecided(widget.message.meta)) {
      // 다른 길로 결정된 권한 요청 — 버튼만 꺼 두면 고장으로 읽힌다(designer #2801). 있는 상태 문구를 쓴다.
      final pr = widget.message.meta['permissionRequest'];
      status = switch (pr is Map ? pr['status'] : null) {
        'approved_once' => t.permStateOnce,
        'granted' => t.permStateAdded,
        'denied' => t.permStateDenied,
        'expired' => t.permStateExpired,
        'superseded' => t.permStateSuperseded,
        _ => t.askClosed,
      };
    }
    final card = Container(
      key: Key('card-ui-${widget.message.id}'),
      height: widget.boxHeight,
      decoration: BoxDecoration(
        color: k.surfaceRaised,
        border: Border.all(color: grant ? k.warningBorder : myTurn ? k.accent : k.border),
        borderRadius: BorderRadius.circular(HarkroomRadius.row),
      ),
      clipBehavior: Clip.antiAlias,
      child: _boxScroll(Column(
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
                if (!agent) ...[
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
                    // 더 고를 것이 없는 선택 카드에는 「고르면 답이 간다」를 남기지 않는다.
                    if (widget.origin != 'server_choice' || !_closed)
                      Text(pickerId == null ? caption : t.askPickedBy(nameOf(pickerId)), key: const Key('card-caption'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
                    if (myTurn)
                      Text(t.cardMyTurn, key: const Key('card-my-turn'), style: TextStyle(fontSize: 12, color: k.accentText, fontWeight: FontWeight.w600)),
                  ],
                ),
                const SizedBox(height: 8),
                ],
                // 그림 속 글자는 길게 눌러 고르고 복사한다(s283). 버튼·선택지·입력 칸은 [_node] 가 고르기에서 뺀다.
                if (widget.origin == 'server_choice') StuckThreadLink(meta: widget.message.meta),
                // 서버가 닫은 막힘 카드에 남는 것은 물음뿐이다 — 더 물을 것이 없으니 까닭 한 줄만 둔다.
                if (root != null && pickerId == null && (ask == null || ask.isOpen || stuckEndedText(t, widget.message.meta) == null)) A2uiSelectable(child: _safeNode(context, router, byId, root)),
                // ① 그림의 꼬리 한 줄 — 머리의 배지·캡션·힌트 세 줄을 대신한다(선택지 A안 #4, C1 고정 문구는 그대로 뜻을 지킨다).
                if (agent && pressLabel == null && sendsOutside)
                  Padding(
                    padding: const EdgeInsets.only(top: 2),
                    child: Text(caption, key: const Key('card-caption'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
                  ),
                if (agent && _failed && pressLabel == null)
                  Padding(
                    padding: const EdgeInsets.only(top: 4),
                    child: Text(t.cardPressFailed, key: const Key('card-press-failed'), style: TextStyle(fontSize: 12, color: k.danger)),
                  ),
                // 접힌 ① 그림 — 「✓ 라벨 · 누른 사람 시각」(A안 #5).
                if (pressLabel != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 2),
                    child: Text.rich(
                      key: const Key('card-status'),
                      TextSpan(children: [
                        TextSpan(text: '✓ ', style: TextStyle(color: k.success, fontWeight: FontWeight.w600)),
                        TextSpan(text: pressLabel, style: TextStyle(color: k.fg, fontWeight: FontWeight.w500)),
                        TextSpan(text: ' · ${meId == null ? '' : nameOf(meId)} ${_hm(pressAt)}'.trimRight()),
                      ]),
                      style: TextStyle(fontSize: 13, color: k.fgMuted),
                    ),
                  ),
                if (grant && _rejectText(t) != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 4),
                    child: Text('ⓘ ${_rejectText(t)}', key: const Key('card-press-rejected'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
                  ),
                if (status != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 6),
                    child: Text(status, key: const Key('card-status'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
                  ),
                if (canReopen && !_pickAnyway)
                  TextButton(
                    key: Key('card-pick-anyway-${widget.message.id}'),
                    style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44)),
                    onPressed: () => setState(() => _pickAnyway = true),
                    // 제목처럼 보이지 않게 — 데스크톱처럼 흐린 글색 + 점선 밑줄(누르는 것임을 알린다).
                    child: Text(
                      t.askPickAnyway(ask.options.length),
                      style: TextStyle(
                        color: k.fgMuted,
                        decoration: TextDecoration.underline,
                        decorationStyle: TextDecorationStyle.dotted,
                        decorationColor: k.fgMuted,
                      ),
                    ),
                  ),
              ],
            ),
          ),
          // 카드 맨 끝 — 폭 전체 점선 아래 보류 줄(시안 B). 거절·실패 한 줄은 카드가 그 사이 닫혔어도 남는다.
          if (canHold || _holdNote != null)
            AskHoldRow(
              id: widget.message.id,
              showRow: canHold,
              holding: _holding,
              onTap: _busy ? null : _hold,
              note: _holdNote,
              accent: myTurn,
            ),
        ],
      )),
    );
    return card;
  }

  /// 높이가 정해진 상자면 틀 안쪽만 스크롤([A2uiBoxScroll]). 아니면 내용 그대로.
  Widget _boxScroll(Widget body) =>
      widget.boxHeight == null ? body : A2uiBoxScroll(key: const Key('a2ui-card-box-scroll'), child: body);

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

  /// 물음(`agent-prompt`)까지 서버가 쓴 카드(멈춤·막힘) — 한국어 고정이라 앱 언어로 바꾼다.
  bool get _serverPrompt =>
      widget.origin == 'server_choice' &&
      (LoopStall.read(widget.message.meta) != null || StuckCard.read(widget.message.meta) != null || _deviceCard);

  bool get _deviceCard => widget.message.meta['deviceWaitCard'] is Map;

  /// 답했거나 닫힌 물음에서 접는 컴포넌트 — 선택지와 Reply 칸. 답은 아래 「✓ 라벨 시각」 상태 줄이 말한다
  /// (옛 AskCard 의 `showOptions = ask.isOpen` 과 같다, 12-01 실기기: 끈 채 남아 있어 안 접힌 것으로 보였다).
  bool _folded(Map c) =>
      _closed &&
      // Modal trigger 칸 아래는 접지 않는다 — 다른 누름으로 카드가 접혀도 창을 다시 열 수 있게.
      !_inTrigger.contains(c['id']) &&
      (c['component'] == 'ChoicePicker' ||
          a2uiInputComponents.contains(c['component']) ||
          // 접힌 ① 그림은 버튼도 거둔다 — 남은 것은 물음과 ✓ 줄뿐이다(선택지 A안 #5).
          (widget.origin == 'agent' && c['component'] == 'Button'));

  Widget _node(BuildContext context, CardPressRouter router, Map<String, Map> byId, Map c, int depth) {
    if (_folded(c)) return const SizedBox.shrink();
    final w = _nodeInner(context, router, byId, c, depth);
    // 누르는 것은 고르기에서 뺀다 — 길게 누른 버튼 글자가 골라지면 누름과 헷갈린다(s283).
    return _pressable.contains(c['component']) ? A2uiUnselectable(child: w) : w;
  }

  /// 열린 권한 카드에서 이 사람이 정할 수 있는 범위를 읽어 둔다. 무엇이든 허락할 수 있으면 그 범위(`once`·`week`)를 준다.
  String? _readGrantDecision(AppState? app, String? ownerId) {
    _decision = const CardDecisionView();
    _noStanding = false;
    _ownerHandle = ownerId == null ? null : app?.accounts[ownerId]?.handle;
    final ask = AskMeta.read(widget.message.meta);
    final perm = PermissionCardInfo.read(widget.message.meta);
    if (widget.origin != 'server_grant' || app == null || ask == null || !ask.isOpen || perm?.agentId == null || perm?.requestId == null) return null;
    // 답이 오면 다시 그려야 한다 — 이 카드만 앱 상태를 구독한다.
    context.dependOnInheritedWidgetOfExactType<AppScope>();
    final approvals = [for (final o in ask.options) if (o.id != permOptDeny) o.id, if (perm!.once != null) permOptApproveOnce];
    _decision = readDecision(app,
        agentId: perm.agentId,
        channelId: perm.requestChannelId ?? widget.message.channelId,
        requestId: perm.requestId,
        isOwner: ownerId != null && ownerId == app.me?.id,
        owner: _ownerHandle,
        approvals: approvals);
    final standing = _router(context).approveOptionId;
    _noStanding = _decision.card != null && standing != null && !_decision.may(standing);
    return approvals.any(_decision.may) ? _decision.card?.upTo : null;
  }

  /// 이 결정 버튼을 이 사람이 눌러도 되나. 카드의 선택지로 답하지 않는 `grant_7d` 는 가리지 않는다.
  bool _mayGrant(CardPressRouter router, Object? grant) {
    final id = switch (grant) {
      'approve' || 'reapprove' => router.approveOptionId,
      'decline' => permOptDeny,
      'approve_once' => permOptApproveOnce,
      'approve_turn' => permOptApproveTurn,
      _ => null,
    };
    return _closed || id == null || _decision.may(id);
  }

  /// 결정 버튼 묶음 — 주 버튼(한 장)은 한 줄 전체, 나머지는 서버 순서대로 둘씩 반반, 거절은 맨 끝.
  Widget _grantBlock(BuildContext context, CardPressRouter router, Map<String, Map> byId, List<Map> all, int depth) {
    final run = [for (final c in all) if (_mayGrant(router, c['grant'])) c];
    final card = _closed ? null : _decision.card;
    final canAllow = run.any((c) => c['grant'] != 'decline');
    final waiting = _closed || run.isNotEmpty ? null : decideWaiting(_decision, _ownerHandle);
    final sorted = [for (var i = 0; i < run.length; i++) (i, run[i])]
      ..sort((a, b) {
        final d = router.grantOrder(a.$2['grant']) - router.grantOrder(b.$2['grant']);
        return d != 0 ? d : a.$1 - b.$1;
      });
    final primary = [for (final e in sorted) if (router.grantIsPrimary(e.$2['grant'], mandateDown: _noStanding)) e.$2];
    final rest = [for (final e in sorted) if (!router.grantIsPrimary(e.$2['grant'], mandateDown: _noStanding)) e.$2];
    Widget one(Map c) => _node(context, router, byId, c, depth + 1);
    return Column(
      key: const Key('card-grant-block'),
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final c in primary) Padding(padding: const EdgeInsets.only(bottom: 6), child: one(c)),
        for (var i = 0; i < rest.length; i += 2)
          Padding(
            padding: const EdgeInsets.only(bottom: 6),
            child: i + 1 < rest.length
                ? Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [Expanded(child: one(rest[i])), const SizedBox(width: 8), Expanded(child: one(rest[i + 1]))],
                  )
                : one(rest[i]),
          ),
        ?waiting,
        if (card != null && run.isNotEmpty && _noStanding)
          if (noWeekParts(card, _ownerHandle, canAllow, context.t) case (final head, final why))
            Padding(
              padding: const EdgeInsets.only(bottom: 4),
              child: Text.rich(
                TextSpan(children: [
                  const TextSpan(text: '· '),
                  TextSpan(text: head, style: TextStyle(fontWeight: FontWeight.w600, color: context.tokens.fg)),
                  TextSpan(text: ' — $why'),
                ]),
                key: const Key('card-no-week'),
                style: TextStyle(fontSize: 12, color: context.tokens.fgMuted),
              ),
            ),
        if (!_closed) ?refusedLine(_decision),
        // B3 — 서버가 실은 안내 칸(글 「승인」 = 이번 한 번 · 위임장 끝남 · 만들 수 없음). 열린 카드에만.
        if (!_closed && waiting == null && (card == null || canAllow))
          for (final h in grantHints(widget.message.meta))
            Padding(
              padding: const EdgeInsets.only(bottom: 4),
              child: Text(
                switch (h) {
                  GrantHint.mandateEnded => context.t.cardHintMandateEnded,
                  GrantHint.threadClosed => context.t.cardHintThreadClosed,
                  GrantHint.chatOnce => context.t.cardHintChatOnce,
                },
                key: Key('card-grant-hint-${h.name}'),
                style: TextStyle(fontSize: 12, color: context.tokens.fgMuted),
              ),
            ),
      ],
    );
  }

  static bool _emptyRow(Map c) => c['component'] == 'Row' && ((c['children'] as List?)?.isEmpty ?? true);

  static const _pressable = {
    'Button', 'ChoicePicker', 'TextField', 'BundleRow', 'GrantButton', 'AccountSelect', 'Checklist', 'CheckBox', 'DateTimeInput',
    'Slider',
  };

  Widget _nodeInner(BuildContext context, CardPressRouter router, Map<String, Map> byId, Map c, int depth) {
    final t = context.t;
    final k = context.tokens;
    final id = c['id'] as String;
    final grant = widget.origin == 'server_grant';
    // 모바일은 세로로 쌓고 꽉 찬 폭·높이 44(designer Q3-2). 채운 버튼은 server_grant 의 결정 버튼뿐, 거절은 outline(Q3-1).
    const tall = Size.fromHeight(44);
    // 카드 안 outline 테두리는 fgSubtle(라디오 원과 같은 색, 바탕 대비 3:1 이상), 비활성은 border — 데스크톱 OUTLINE_BTN·
    // `disabled:border-border` 와 같다. 앱 전체 outlinedButtonTheme 은 건드리지 않는다(다른 화면 버튼에 번지지 않게).
    final outlineSide = WidgetStateProperty.resolveWith<BorderSide>(
        (s) => BorderSide(color: s.contains(WidgetState.disabled) ? k.border : k.fgSubtle));
    // 가로 List 칸 안에서는 제 폭 — 무한 폭 줄에서 꽉 찬 폭은 깨진다(designer #2796 막힘 2). 범위는 버튼이 놓인 자리에서
    // 읽어야 해서(여기 context 는 카드 뿌리) Builder 로 한 번 감싼다.
    // n6 — 닫힌 카드에서 고른 버튼(`chosen`)은 꺼져 있어도 흐리게 그리지 않는다(데스크톱 `disabled:opacity-100` 과 같다).
    // 채운 버튼은 제 색을, 테두리 버튼은 글자 fg·테두리 success(✓ 와 같은 색)를 그대로 둔다.
    final chosenSide = WidgetStatePropertyAll(BorderSide(color: k.success, width: 1.5));
    Widget button(String label, VoidCallback? onPressed, {Key? key, bool outline = false, bool chosen = false}) => Builder(
        builder: (context) {
          // tall 은 Size.fromHeight(44) = 폭 무한 최소 크기라 가로 줄에서는 높이만 남긴다.
          final row = A2uiHorizontalScope.of(context);
          final min = row ? const Size(64, 44) : tall;
          final cs = Theme.of(context).colorScheme;
          return SizedBox(
          width: row ? null : double.infinity,
          child: grant && !outline
              ? FilledButton(
                  key: key,
                  style: chosen
                      ? FilledButton.styleFrom(minimumSize: min, disabledBackgroundColor: cs.primary, disabledForegroundColor: cs.onPrimary)
                      : FilledButton.styleFrom(minimumSize: min),
                  onPressed: _busy || decideLocked || _closed ? null : onPressed,
                  child: Text(label))
              : OutlinedButton(
                  key: key,
                  style: chosen
                      ? OutlinedButton.styleFrom(minimumSize: min, disabledForegroundColor: k.fg).copyWith(side: chosenSide)
                      : OutlinedButton.styleFrom(minimumSize: min).copyWith(side: outlineSide),
                  onPressed: _busy || decideLocked || _closed ? null : onPressed,
                  child: Text(label)),
          );
        });

    // B1 둘째 겹 — 서버 전용 5종은 그 층에 등록된 것만 그린다. 판정(①)에 구멍이 나도 agent 층에서는 칸이 없다.
    final name = c['component'];
    // v10 — agent 층 TextField 는 `value` 바인딩 입력이다(서버로 보내지 않는다, 값은 [_dm] 에만).
    final boundInput = widget.origin == 'agent' && a2uiInputComponents.contains(name) && a2uiBindingPath(c['value']) != null;
    if (boundInput) {
      return A2uiInput(key: ValueKey('a2ui-input-$id'), c: c, dm: _dm, enabled: !_busy && !_closed, onChanged: () => setState(() {}));
    }
    if (name is String && cardServerOnlyComponents.contains(name) && !serverOnlyAllowed(widget.origin, name)) {
      return const SizedBox.shrink();
    }
    switch (c['component']) {
      case 'Column':
        if (depth >= a2uiMaxDepth) return const SizedBox.shrink();
        final kids = [
          for (final ch in (c['children'] as List).cast<String>())
            if (byId[ch] != null && !_folded(byId[ch]!) && !_emptyRow(byId[ch]!)) byId[ch]!,
        ];
        // ③ 결정 버튼 묶음(시안 v1 ②·⑦) — 이어진 GrantButton 을 주 → 보조 → 거절 순으로, 주 버튼은 가로 한 줄 전체,
        // 보조는 아래 반반(360pt 에서 17자 이름도 잘리지 않게). 권한 트리에는 Stat 이 없으니 이 길에서는 하나씩 쌓는다.
        if (grant && kids.any((k) => k['component'] == 'GrantButton')) {
          final out = <Widget>[];
          for (var i = 0; i < kids.length;) {
            if (kids[i]['component'] != 'GrantButton') {
              out.add(Padding(padding: const EdgeInsets.only(bottom: 6), child: _node(context, router, byId, kids[i], depth + 1)));
              i++;
              continue;
            }
            final run = <Map>[];
            while (i < kids.length && kids[i]['component'] == 'GrantButton') {
              if (router.grantMatches(kids[i]['grant'])) run.add(kids[i]);
              i++;
            }
            if (run.isNotEmpty) out.add(_grantBlock(context, router, byId, run, depth));
          }
          return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: out);
        }
        // 이어진 같은 성격 Stat 은 예전 그림(A2uiView Column)처럼 한 덩이 — 숫자는 타일 격자, 글 값은 상태 목록(12-02 mock2
        // T1·T2). Stat 밖은 하나씩 그대로 그린다.
        final shapes = [for (final k in kids) k['component'] == 'Stat' ? a2uiShapeOf(k) : A2uiShape.text];
        // v7 표준 justify·align — 기본(start·stretch)이면 예전 그림 그대로.
        return Column(
          mainAxisAlignment: a2uiColumnJustify(c['justify']),
          crossAxisAlignment: a2uiColumnAlign(c['align']),
          children: [
            for (final b in groupA2uiShapes(shapes))
              Padding(
                padding: const EdgeInsets.only(bottom: 6),
                child: b.shape == A2uiShape.text
                    ? _node(context, router, byId, kids[b.indexes.single], depth + 1)
                    : a2uiStatBlock(b.shape, [for (final i in b.indexes) a2uiStatOf(kids[i])]),
              ),
          ],
        );
      case 'Row':
        // v6 표준 Row — 예전 그림(A2uiView)과 같은 줄 나누기([A2uiRowBox]). 직계 자식은 묶지 않는다(Stat 은 제 덩이 한 칸).
        if (depth >= a2uiMaxDepth) return const SizedBox.shrink();
        final kids = [
          for (final ch in (c['children'] as List).cast<String>())
            if (byId[ch] != null && !_folded(byId[ch]!) && !_emptyRow(byId[ch]!)) byId[ch]!,
        ];
        if (kids.isEmpty) return const SizedBox.shrink();
        final justify = c['justify'];
        final align = c['align'];
        return A2uiRowBox(
          key: Key('card-row-$id'),
          justify: justify is String && a2uiRowJustifies.contains(justify) ? justify : 'start',
          align: align is String ? align : 'stretch',
          children: [
            for (final kc in kids)
              () {
                final spec = a2uiRowSpecOf(kc, (cid) => byId[cid]);
                final w = kc['weight'];
                return A2uiRowSlot(
                  key: ValueKey(kc['id']),
                  min: spec.min,
                  full: spec.full,
                  button: spec.button,
                  weight: w is num && w > 0 ? w.toDouble() : null,
                  child: _node(context, router, byId, kc, depth + 1),
                );
              }(),
          ],
        );
      case 'Divider':
        return A2uiDivider(key: Key('card-divider-$id'), vertical: c['axis'] == 'vertical');
      case 'Image':
        // v8 — 첨부 id 로 기존 첨부 받기 길에서만 그린다(외부 URL 칸 없음). 예전 그림과 같은 [A2uiImage].
        return KeyedSubtree(key: Key('card-image-$id'), child: A2uiImage(c: Map<String, Object?>.from(c)));
      case 'Card':
        // v7 표준 Card — 테두리 상자뿐(권한 카드 머리·버튼 줄 흉내 없음). 자식 Stat 은 아래 Stat 길대로 제 덩이 한 칸.
        if (depth >= a2uiMaxDepth) return const SizedBox.shrink();
        final ch = byId[c['child']];
        if (ch == null || _folded(ch)) return const SizedBox.shrink();
        return A2uiCardBox(
          key: Key('card-cardbox-$id'),
          child: _node(context, router, byId, ch, depth + 1),
        );
      case 'Text':
        // v4 `spans`(링크 조각)는 예전 그림과 같은 [A2uiText] 로 — `text` 가 없으니 아래 평문 길로 가면 예외다.
        if (c['spans'] is List) return KeyedSubtree(key: Key('card-text-$id'), child: A2uiText(c: c));
        // 평문 — 마크다운·자동 링크를 지나지 않는다(B9). agent- 글도 서버 글도 같은 Text 다.
        final variant = c['variant'];
        final text = a2uiTextOf(c['text'] as Object, _dm);
        return Text(
          // v10 — `{path}`·표시 함수는 이 그림의 데이터 모델로 푼 평문(링크·마크다운 없음).
          // 글자가 없는 Text(검사를 건너 들어온 틀린 트리)는 예외 — [_safeNode] 가 점선 상자로 바꾼다.
          // 머지 카드의 이유 글(서버 층)은 서버가 쓴 틀만 앱 언어로 바꾼다.
          grant && isMergeCard(widget.message.meta)
              ? mergeReasonText(text, widget.message.meta, t)
              : id == 'agent-prompt' && _serverPrompt
                  ? (_deviceCard ? t.deviceCardPrompt : t.loopStallPrompt)
                  : text,
          key: Key('card-text-$id'),
          style: TextStyle(
            color: variant == 'caption' ? k.fgMuted : k.fg,
            fontWeight: variant == 'heading' ? FontWeight.w600 : null,
          ),
        );
      case 'Table':
        // 늘 예전 그림과 같은 격자(A2uiTable) — 칸을 「 · 」로 이은 글은 열이 안 맞아 읽기 어렵고, 링크 칸만 격자로
        // 그리면 같은 표가 내용에 따라 모양이 바뀐다(f2).
        return A2uiTable(key: Key('card-table-$id'), c: c);
      // v9 — 예전 그림과 같은 위젯([a2ui_v9.dart]). 자식은 이 트리의 [_node] 로 푼다(서버 전용 겹·접기 그대로).
      case 'List':
        if (depth >= a2uiMaxDepth) return const SizedBox.shrink();
        return A2uiList(
          key: Key('card-list-$id'),
          direction: c['direction'],
          align: c['align'],
          children: [
            for (final ch in (c['children'] as List).cast<String>())
              if (byId[ch] != null && !_folded(byId[ch]!)) _node(context, router, byId, byId[ch]!, depth + 1),
          ],
        );
      case 'Tabs':
        if (depth >= a2uiMaxDepth) return const SizedBox.shrink();
        final tabs = (c['tabs'] as List).cast<Map>();
        return A2uiTabs(
          key: Key('card-tabs-$id'),
          titles: [for (final tab in tabs) tab['title'] as String],
          buildTab: (i) {
            final ch = byId[tabs[i]['child']];
            return ch == null || _folded(ch) ? const SizedBox.shrink() : _node(context, router, byId, ch, depth + 1);
          },
        );
      case 'Modal':
        if (depth >= a2uiMaxDepth) return const SizedBox.shrink();
        final trig = byId[c['trigger']];
        final body = byId[c['content']];
        if (trig == null || body == null) return const SizedBox.shrink();
        final app = context.getInheritedWidgetOfExactType<AppScope>()?.notifier;
        final author = widget.message.authorId;
        return A2uiModal(
          key: Key('card-modal-$id'),
          from: app != null && app.accounts.containsKey(author) ? app.displayNameOf(author) : null,
          // trigger 아래 어디든 Button·ChoicePicker 가 있으면 그 열기 자리가 이미 ⧉ 를 단다 — 칸 뒤 표지를 겹치지 않는다(designer n8).
          buttonLike: modalTriggerSubtree(byId, c['trigger'] as String)
              .any((tid) => const ['Button', 'ChoicePicker'].contains(byId[tid]?['component'])),
          trigger: _node(context, router, byId, trig, depth + 1),
          buildContent: (ctx) => _node(ctx, router, byId, body, depth + 1),
        );
      case 'Icon':
        return A2uiIcon(key: Key('card-icon-$id'), name: c['name']);
      case 'Video':
        return A2uiMessageScope(
          message: widget.message,
          api: widget.api,
          child: A2uiVideo(key: Key('card-video-$id'), c: Map<String, Object?>.from(c)),
        );
      case 'AudioPlayer':
        return A2uiMessageScope(
          message: widget.message,
          api: widget.api,
          child: A2uiAudio(key: Key('card-audio-$id'), c: Map<String, Object?>.from(c)),
        );
      case 'Checklist':
        // 예전 그림과 같은 체크리스트 — 글(✓ 상태·id)은 범위로 건넨다.
        return A2uiMessageScope(
          message: widget.message,
          api: widget.api,
          child: A2uiChecklist(key: Key('card-checklist-$id'), c: Map<String, Object?>.from(c)),
        );
      case 'Stat':
        // 예전 그림과 같은 판정·위젯 — 홀로 선 Stat 도 덩이 한 칸(A2uiView 의 Stat 과 같다).
        return a2uiStatBlock(a2uiShapeOf(c), [a2uiStatOf(c)]);
      case 'Button' when _inTrigger.contains(id):
        return A2uiModalOpenLabel(key: Key('card-modal-open-$id'), label: c['label'] as String);
      case 'ChoicePicker' when _inTrigger.contains(id):
        final pl = c['label'];
        return A2uiModalOpenLabel(key: Key('card-modal-open-$id'), label: pl is String && pl.isNotEmpty ? pl : t.a2uiModalOpenFallback);
      case 'Button' when a2uiButtonLink(c).link:
        // v10 링크 버튼 — 기기에서 열기만 한다(서버 누름 없음). 목적지는 Text 링크와 같은 다시 보기·여는 길, https 면 host 를 보인다.
        final href = a2uiButtonLink(c).href;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Builder(builder: (context) {
              final row = A2uiHorizontalScope.of(context);
              return SizedBox(
                width: row ? null : double.infinity,
                child: OutlinedButton.icon(
                  key: Key('card-link-$id'),
                  style: OutlinedButton.styleFrom(minimumSize: row ? const Size(64, 44) : tall).copyWith(side: outlineSide),
                  onPressed: href == null ? null : () => a2uiOpenLink(context, href),
                  icon: const Icon(Icons.open_in_new, size: 16),
                  label: Text(c['label'] as String),
                ),
              );
            }),
            if (href is A2uiHttpsHref)
              Text('\u2066${href.host}\u2069', key: Key('card-link-host-$id'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
          ],
        );
      case 'Button':
        final route = router.routeOf('Button');
        // plan_start 는 계획 보드에서만 요청이 된다 — 메시지 카드에서는 누를 수 없다(0 요청).
        final live = route != null && (route != 'plan_start' || widget.host == CardHost.planBoard);
        final label = c['label'] as String;
        // v10 — 검사(`checks`)가 하나라도 실패하면 끈다(서버도 values 를 다시 본다). `context` 는 누를 때의 입력 값.
        final fail = a2uiFailingCheck(c['checks'], _dm);
        final blocked = fail != null;
        final hasValues = c['context'] is Map;
        final b = button(
          label,
          live && !blocked
              ? () => _run(() => router.press(c, values: a2uiContextValues(c, _dm, byId.values)), doneLabel: label)
              : null,
          key: Key('card-button-$id'),
        );
        // 꺼진 까닭은 처음부터 버튼 바로 밑에 보인다(입력 칸과 달리 「건드림」을 기다리지 않는다 — 데스크톱과 같다).
        final why = fail != null && fail.isNotEmpty;
        if (!hasValues && !why) return b;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            b,
            if (why)
              Padding(
                padding: const EdgeInsets.only(top: 2),
                child: Text('ⓘ $fail', key: Key('card-button-check-$id'), style: TextStyle(fontSize: 12, color: k.danger)),
              ),
            if (hasValues) A2uiValuesHint(key: Key('card-values-hint-$id')),
          ],
        );
      case 'ChoicePicker':
        final opts = (c['options'] as List).cast<Map>();
        // 선택지 A안(#1·#2·#3) — 테두리 하나로 묶은 목록, 줄 사이 1px 선, 왼쪽 정렬, 줄 높이 44, 그린 원 18.
        // 고른 것은 같은 글 meta 의 답으로 안다. ② 선택 카드는 힌트 한 줄을 그대로 둔다(① 그림은 꼬리가 대신한다).
        final pickLabel = c['label'];
        // 선택지 설명 — 서버 트리의 선택지는 이름과 위치뿐이라, ② 선택 카드는 같은 글 meta 의 같은 위치 선택지에서 읽는다
        // (데스크톱 `choiceTexts`). 수가 어긋나면 서버 트리 그대로 그린다. 멈춤 카드는 이름·설명 모두 선택지 id 로 앱 사전에서 찾는다.
        final metaOpts = widget.origin == 'server_choice' ? AskMeta.read(widget.message.meta)?.options : null;
        final aligned = metaOpts != null && metaOpts.length == opts.length ? metaOpts : null;
        String labelAt(int i) =>
            (aligned == null ? null : stallChoiceText(t, widget.message.meta, aligned[i].id)?.label) ?? opts[i]['label'] as String;
        String? hintAt(int i) {
          if (aligned == null) return null;
          final h = stallChoiceText(t, widget.message.meta, aligned[i].id)?.hint ?? aligned[i].hint;
          return h == null || h.trim().isEmpty ? null : h;
        }
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // 고르기 제목 — 데스크톱 CardChoice 와 같이 목록 위 muted 한 줄(12-02 mock2 T6).
            if (pickLabel is String && pickLabel.isNotEmpty)
              Padding(
                padding: const EdgeInsets.only(bottom: 4),
                child: Text(pickLabel, key: Key('card-choice-label-$id'), style: TextStyle(fontSize: 13, color: k.fgMuted)),
              ),
            if (!_closed && widget.origin != 'agent')
              Padding(
                padding: const EdgeInsets.only(bottom: 6),
                child: Text(t.cardChoiceHint, key: Key('card-choice-hint-$id'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
              ),
            Container(
              key: Key('card-choice-list-$id'),
              decoration: BoxDecoration(
                border: Border.all(color: _busy || _closed ? k.border : k.fgSubtle),
                borderRadius: BorderRadius.circular(HarkroomRadius.row),
              ),
              clipBehavior: Clip.antiAlias,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  for (var i = 0; i < opts.length; i++)
                    _ChoiceRow(
                      key: Key('card-choice-$id-$i'),
                      label: labelAt(i),
                      hint: hintAt(i),
                      hintKey: Key('card-choice-option-hint-$id-$i'),
                      first: i == 0,
                      on: (_chose != null && router.askOptionIdAt(i) == _chose) || _pendingIndex == i,
                      pending: _busy && _pendingIndex == i,
                      muted: _busy && _pendingIndex != i,
                      onTap: _busy || _closed
                          ? null
                          : () => _run(() => router.press(c, index: i), doneLabel: labelAt(i), index: i),
                    ),
                ],
              ),
            ),
          ],
        );
      case 'TextField':
        return _CardTextField(
          key: Key('card-textfield-$id'),
          // ② 선택 카드의 답 칸 — 서버 글자는 영어 고정이다.
          label: widget.origin == 'server_choice' ? t.cardReply : c['label'] as String,
          placeholder: c['placeholder'] as String?,
          send: _closed || _busy ? null : (text) => _run(() => router.press(c, text: text)),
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
              Text('${t.cardScopeField(r['field'] as String)}: ${r['field'] == 'expires' && isMergeCard(widget.message.meta) ? mergeExpiryText('${r['value']}', t) : r['value']}', style: TextStyle(color: k.fg)),
          ],
        );
      case 'GrantButton':
        final g = c['grant'];
        // B2 — 낱말이 같은 글 meta 와 맞지 않으면 버튼이 없다.
        if (!router.grantMatches(g)) return const SizedBox.shrink();
        // [승인]은 실제로 답할 선택지 이름(시안 v1 ①, 옛 줄 카드와 같은 문구).
        // [다시 승인]도 같은 standing 선택지를 답한다 — 서버는 만료 카드에만 싣고 [승인]과 같이 오지 않는다(card_ui.rs).
        final label = switch (g) {
          'approve' || 'reapprove' when router.approveOptionId == permOptApproveMandate => t.permApproveMandate,
          'approve' || 'reapprove' when router.approveOptionId == permOptApproveNewMandate => t.permApproveNewMandate,
          'approve' => switch (router.approveOptionId) {
              permOptApproveMandate => t.permApproveMandate,
              permOptApproveNewMandate => t.permApproveNewMandate,
              _ => t.cardGrantApprove,
            },
          'decline' => t.cardGrantDecline,
          'reapprove' => t.cardGrantReapprove,
          'grant_7d' => t.cardGrantSevenDays,
          'approve_turn' => t.cardGrantApproveTurn,
          _ => t.cardGrantApproveOnce,
        };
        // 닫힌 카드: 고른 버튼에 ✓(상태 줄만이 아니라 버튼에서도 무엇을 골랐는지 보이게).
        final chosen = _closed && router.grantIsAnswered(g);
        return button(chosen ? '✓ $label' : label,
            () => _run(() => router.press(c, account: _account), standing: g == 'approve' || g == 'reapprove'),
            key: Key('card-grant-$g'), outline: !router.grantIsPrimary(g, mandateDown: _mandateDown || _noStanding), chosen: chosen);
      case 'AccountSelect':
        if (router.onceAgentId == null || !_mayGrant(router, 'approve_once')) return const SizedBox.shrink();
        // 계정은 책임자만 고른다 — 서버가 목록을 책임자에게만 준다. 다른 사람에게는 줄 카드처럼 누가 고르는지만 적는다.
        final app = context.getInheritedWidgetOfExactType<AppScope>()?.notifier;
        final ownerId = cardOwnerIdOf(widget.message.meta);
        if (!(_decision.check?.asOwner ?? (app == null || (ownerId != null && ownerId == app.me?.id)))) {
          return _closed
              ? const SizedBox.shrink()
              : Text(t.permOnceOperatorPicks, key: Key('card-account-operator-$id'), style: TextStyle(color: k.fgMuted));
        }
        final accounts = _accounts;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            OutlinedButton(
              key: Key('card-account-$id'),
              style: ButtonStyle(side: outlineSide),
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

/// 선택지 한 줄(A안). 누르면 바탕이 hover, 보내는 중이면 원 자리에 회전 표시.
class _ChoiceRow extends StatelessWidget {
  const _ChoiceRow({
    super.key,
    required this.label,
    this.hint,
    this.hintKey,
    required this.first,
    required this.on,
    required this.pending,
    required this.muted,
    required this.onTap,
  });

  final String label;

  /// 고르기 전에 읽는 한 줄 — 누르면 바로 보내지므로 이름 아래에 늘 보인다. 없으면 그리지 않는다.
  final String? hint;
  final Key? hintKey;
  final bool first;
  final bool on;
  final bool pending;
  final bool muted;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final mark = pending
        ? SizedBox(
            width: 18,
            height: 18,
            child: Padding(
              padding: const EdgeInsets.all(1),
              child: CircularProgressIndicator(strokeWidth: 2, color: k.accent, backgroundColor: k.border),
            ),
          )
        : Container(
            width: 18,
            height: 18,
            alignment: Alignment.center,
            decoration: BoxDecoration(
              shape: BoxShape.circle,
              border: Border.all(color: on ? k.accent : k.fgSubtle.withValues(alpha: muted ? 0.5 : 1), width: 1.5),
            ),
            child: on ? Container(width: 8, height: 8, decoration: BoxDecoration(shape: BoxShape.circle, color: k.accent)) : null,
          );
    return Semantics(
      button: true,
      selected: on,
      enabled: onTap != null,
      child: Material(
        color: pending ? k.surfaceHover : Colors.transparent,
        child: InkWell(
          onTap: onTap,
          highlightColor: k.surfaceHover,
          splashColor: Colors.transparent,
          child: Container(
            constraints: const BoxConstraints(minHeight: 44),
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
            decoration: first ? null : BoxDecoration(border: Border(top: BorderSide(color: k.border))),
            child: Row(
              children: [
                mark,
                const SizedBox(width: 10),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(
                        label,
                        style: TextStyle(color: muted ? k.fgMuted : k.fg, fontWeight: on ? FontWeight.w500 : null),
                      ),
                      if (hint != null)
                        Padding(
                          padding: const EdgeInsets.only(top: 2),
                          child: Text(hint!, key: hintKey, style: TextStyle(fontSize: 12, color: k.fgMuted)),
                        ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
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

/// 어떤 길로 답했는가(`chat` = 글 승인) — 같은 글 meta 의 `ask.answeredVia`.
String? _answeredVia(MessageRow m) {
  final ask = m.meta['ask'];
  final v = ask is Map ? ask['answeredVia'] : null;
  return v is String ? v : null;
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

/// Modal trigger 칸 아래 컴포넌트 id 전부(trigger 자신 포함, 자손까지). 데스크톱 `InModalTrigger` 컨텍스트와 같은 범위 —
/// 여기 있는 Button·ChoicePicker 는 열기 자리로만 그린다(catalog.schema.json Modal 설명).
@visibleForTesting
Set<String> modalTriggerIds(Map<String, Map> byId) {
  final out = <String>{};
  for (final c in byId.values) {
    if (c['component'] == 'Modal' && c['trigger'] is String) out.addAll(modalTriggerSubtree(byId, c['trigger'] as String));
  }
  return out;
}

/// trigger 한 칸 아래 id(자신 포함). 안쪽 Modal 을 만나면 그 `trigger` 만 따라가고 `content` 는 세지 않는다 —
/// content 는 겹창 안에서 원래 누름 길로 그려지기 때문이다(security n1, 렌더와 캡션 계산을 맞춘다).
@visibleForTesting
Set<String> modalTriggerSubtree(Map<String, Map> byId, String root) {
  final out = <String>{};
  void walk(String? id, int depth) {
    if (id == null || depth > a2uiMaxDepth || !out.add(id)) return;
    final c = byId[id];
    if (c == null) return;
    if (c['component'] == 'Modal') {
      walk(c['trigger'] is String ? c['trigger'] as String : null, depth + 1);
      return;
    }
    final kids = c['children'];
    if (kids is List) {
      for (final ch in kids) {
        walk(ch is String ? ch : null, depth + 1);
      }
    }
    final child = c['child'];
    if (child is String) walk(child, depth + 1);
    final tabs = c['tabs'];
    if (tabs is List) {
      for (final t in tabs) {
        walk(t is Map && t['child'] is String ? t['child'] as String : null, depth + 1);
      }
    }
  }

  walk(root, 0);
  return out;
}
