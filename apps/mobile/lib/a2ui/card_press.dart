/// 카드 그림 누름 길(R5 카드 통합 B, Q3 모바일). 누름은 (출처 도장, 컴포넌트) 쌍으로만 길을 찾는다 —
/// [a2uiPressRoute] 의 닫힌 표다. 표에 없는 쌍은 **아무 요청도 하지 않는다**(대체 길 없음).
///
/// 보내는 값은 트리가 아니라 **같은 글의 meta** 에서 꺼낸다(security Q0 ②·B2): ChoicePicker 의 트리 `value` 는 자리 표시일
/// 뿐이고, 서버에 가는 것은 `meta.ask.options[index].id` 다. 레코드 id·head 도 같은 글 meta 에서만 읽는다.
library;

import '../api/api_client.dart';
import '../api/ask.dart' show askTakesText, askTextMaxChars;
import '../api/models.dart';
import '../api/permission_card.dart' show permOptApproveOnce, permOptApproveTurn;
import 'a2ui_check.dart';

/// 카드가 놓인 자리. 계획 보드에서만 plan_start 가 요청이 된다 — 메시지 카드에서는 0 요청이다.
enum CardHost { message, planBoard }

/// 권한 카드 승인 선택지 id(shared `PERMISSION_CARD_OPTION`) — 주 승인부터. 카드 meta 에 있는 첫 것을 쓴다.
const _approveOptionIds = ['approve_mandate', 'approve_new_mandate', 'approve']; // 데스크톱 CardUi.permissionOptionFor 와 같은 순서.
const _denyOptionId = 'deny';

class CardPressRouter {
  CardPressRouter({
    required this.api,
    required this.message,
    required this.origin,
    this.host = CardHost.message,
    this.openSource,
    this.planStart,
    this.answerOption,
    this.answerAsk,
  });

  final ApiClient? api;
  final MessageRow message;

  /// 서버가 찍은 출처(`agent`·`server_choice`·`server_grant`). 메시지 `ui` 는 언제나 `agent` 로 부른다.
  final String origin;
  final CardHost host;

  /// 묶음 줄 → 원본 카드 열기(링크만, 볼 수 있는지는 여는 쪽이 서버에 다시 묻는다).
  final void Function(String rootId)? openSource;

  /// 계획 보드의 시작 — 계획 보드 호스트에서만 불린다.
  final Future<void> Function()? planStart;

  /// 묶음(askBundle) 결정 줄에 끼운 원본 카드 — 선택지 답을 원본 글이 아니라 묶음 길(`answerBundleItem`)로 보낸다.
  /// 옛 결정 줄 AskCard 의 `embeddedAnswer` 와 같은 길이다. 글 답(TextField)은 묶음 길이 없어 보내지 않는다.
  final Future<void> Function(String optionId)? answerOption;

  /// 선택지 답을 앱 상태 길로 보낸다(응답 글을 그 자리에서 반영 — 다른 화면에 갔다 오지 않아도 카드가 닫힌다).
  /// 없으면(시험 등) api 로 바로 보낸다.
  final Future<void> Function(String channelId, String messageId, String optionId)? answerAsk;

  Future<void> _answer(ApiClient a, String optionId) => answerOption != null
      ? answerOption!(optionId)
      : answerAsk != null
          ? answerAsk!(message.channelId, message.id, optionId)
          : a.answerAsk(message.channelId, message.id, optionId);

  Map<String, Object?> get _meta => message.meta;

  String? routeOf(String component) => a2uiPressRoute(origin, component);

  /// B2: GrantButton 낱말이 이 글 meta 의 종류와 맞는가. 틀리면 버튼을 그리지 않는다.
  bool grantMatches(Object? grant) {
    if (origin != 'server_grant') return false;
    final pr = _meta['permissionRequest'];
    switch (grant) {
      case 'approve':
        return pr is Map && _askOption(_approveOptionIds) != null;
      case 'reapprove':
        return pr is Map && _askOption(_approveOptionIds) != null;
      case 'decline':
        return pr is Map && _askOption(const [_denyOptionId]) != null;
      case 'grant_7d':
        return _mergeDenial() != null;
      case 'approve_once':
        return _onceRequest() != null;
      case 'approve_turn':
        // 같은 글의 선택지에 [이번 턴만]이 있을 때만 — 옛 권한 카드와 같은 조건.
        return pr is Map && _askOption(const [permOptApproveTurn]) != null;
      default:
        return false;
    }
  }

  /// [승인]이 실제로 답할 선택지 id(`approve_mandate`→`approve_new_mandate`→`approve`). 없으면 null.
  String? get approveOptionId => _askOption(_approveOptionIds);

  /// 채운(주) 버튼인가 — 한 카드에 하나만(시안 v1 ②, 소유자 결정 W4 유지 2026-12-04). 서버가 추천한 standing 선택지
  /// ([이 위임장 동안]·[위임장 만들고 더하기])가 있으면 그것, 없으면(위임장이 끝난 스레드·CI 카드) [이번 한 번 머지].
  /// 데스크톱 `CardUi.grantIsPrimary` 와 같다.
  /// [mandateDown] = standing 답이 409 `mandate_unavailable` 로 거절된 뒤(카드의 화면 상태) — standing 버튼은 보조로 내리고
  /// [이번 한 번 머지]를 채운다.
  bool grantIsPrimary(Object? grant, {bool mandateDown = false}) => switch (grant) {
        'approve' || 'reapprove' => !mandateDown,
        'grant_7d' => true,
        'approve_once' => mandateDown || approveOptionId == null,
        _ => false,
      };

  /// 이 결정 버튼이 보내는 답이 이미 답해진 선택지(`ask.answeredWith`)인가 — 닫힌 카드에서 고른 버튼에 ✓ 를 단다.
  /// 데스크톱 `grantIsAnswered` 와 같다. grant_7d 는 ask 답이 아니니 늘 false.
  bool grantIsAnswered(Object? grant) {
    final ask = _meta['ask'];
    final chose = ask is Map ? ask['answeredWith'] : null;
    if (chose is! String) return false;
    return switch (grant) {
      'approve' || 'reapprove' => approveOptionId == chose,
      'decline' => _askOption(const [_denyOptionId]) == chose,
      'approve_once' => chose == permOptApproveOnce,
      'approve_turn' => chose == permOptApproveTurn,
      _ => false,
    };
  }

  /// 버튼 묶음 순서: 주 → 보조 → 거절(맨 끝). 데스크톱 `grantOrder` 와 같다. 409 뒤 주 버튼이 바뀌어도 순서·자리는
  /// meta 만으로 정한다 — 방금 누른 자리에 다른 버튼이 오지 않게.
  int grantOrder(Object? grant) => grant == 'decline' ? 2 : grantIsPrimary(grant) ? 0 : 1;

  /// 같은 글 meta 의 선택지 id 중 [ids] 에 처음 맞는 것.
  String? _askOption(List<String> ids) {
    final ask = _meta['ask'];
    final opts = ask is Map ? ask['options'] : null;
    if (opts is! List) return null;
    final have = [for (final o in opts) if (o is Map && o['id'] is String) o['id'] as String];
    for (final id in ids) {
      if (have.contains(id)) return id;
    }
    return null;
  }

  /// 같은 글 meta 의 `ask.options[index].id`. 범위 밖이면 null(요청 없음).
  String? askOptionIdAt(int index) {
    final ask = _meta['ask'];
    final opts = ask is Map ? ask['options'] : null;
    if (opts is! List || index < 0 || index >= opts.length) return null;
    final o = opts[index];
    return o is Map && o['id'] is String ? o['id'] as String : null;
  }

  (String agentId, String denialId)? _mergeDenial() {
    final d = _meta['mergeDenial'];
    if (d is! Map || d['agentId'] is! String || d['denialId'] is! String) return null;
    return (d['agentId'] as String, d['denialId'] as String);
  }

  /// 한 번 머지를 내미는 권한 요청(데스크톱 `PermissionOncePanel` 의 읽기와 같은 조건).
  ({String agentId, String requestId, int number, String headSha, bool ci, List<String> failedChecks})? _onceRequest() {
    final p = _meta['permissionRequest'];
    if (p is! Map || p['kind'] != 'merge' || p['requestId'] is! String || p['agentId'] is! String) return null;
    final o = p['once'];
    if (o is! Map || o['number'] is! int || o['headSha'] is! String) return null;
    final ci = o['reason'] == 'ci_not_green';
    final failed = o['failedChecks'];
    return (
      agentId: p['agentId'] as String,
      requestId: p['requestId'] as String,
      number: o['number'] as int,
      headSha: o['headSha'] as String,
      ci: ci,
      failedChecks: ci && failed is List ? failed.whereType<String>().toList() : const <String>[],
    );
  }

  /// 한 번 머지 카드의 에이전트(AccountSelect 가 계정을 받아 올 때). 없으면 null.
  String? get onceAgentId => _onceRequest()?.agentId;

  /// AccountSelect 를 **눌렀을 때만** 부른다(B3). 서버가 고른 값을 다시 판정한다.
  Future<List<String>> fetchAccounts() async {
    final agentId = onceAgentId;
    if (api == null || agentId == null || origin != 'server_grant') return const [];
    return api!.mergeAccounts(agentId);
  }

  int get _uiRev => message.editedAt?.millisecondsSinceEpoch ?? 0;

  /// 누름 하나. 요청을 보냈으면 true, 표·meta 가 막아 아무것도 안 했으면 false.
  /// [index] — ChoicePicker 선택지 자리. [text] — TextField 글. [account] — AccountSelect 로 고른 계정.
  /// [values] — v10 Button `context` 의 입력 값(그림 안 데이터 모델에서 읽은 것).
  Future<bool> press(Map component, {int? index, String? text, String? account, Map<String, Object?>? values}) async {
    final name = component['component'];
    final id = component['id'];
    if (name is! String || id is! String) return false;
    final route = routeOf(name);
    final a = api;
    if (route == null || a == null) return false;
    switch (route) {
      case 'ui_action':
        if (name == 'Button') {
          await a.uiAction(message.id, componentId: id, values: values, uiRev: _uiRev);
          return true;
        }
        final opts = component['options'];
        if (index == null || opts is! List || index < 0 || index >= opts.length) return false;
        final v = (opts[index] as Map)['value'];
        if (v is! String) return false;
        await a.uiAction(message.id, componentId: id, value: v, uiRev: _uiRev);
        return true;
      case 'ask_answer':
        if (name == 'TextField') {
          if (answerOption != null) return false;
          final body = text?.trim() ?? '';
          if (body.isEmpty || a2uiCharCount(body) > askTextMaxChars || !askTakesText(_meta)) return false;
          await a.answerAskText(message.channelId, message.id, body);
          return true;
        }
        if (index == null) return false;
        final optionId = askOptionIdAt(index);
        if (optionId == null) return false;
        await _answer(a, optionId);
        return true;
      case 'plan_start':
        if (host != CardHost.planBoard || planStart == null) return false;
        await planStart!();
        return true;
      case 'open_bundle_source':
        final item = component['item'];
        final bundle = _meta['askBundle'];
        final items = bundle is Map ? bundle['items'] : null;
        if (item is! int || items is! List || item < 0 || item >= items.length) return false;
        final row = items[item];
        final rootId = row is Map ? row['rootId'] : null;
        if (rootId is! String || openSource == null) return false;
        openSource!(rootId);
        return true;
      case 'grant_decision':
        final grant = component['grant'];
        if (!grantMatches(grant)) return false;
        switch (grant) {
          case 'approve' || 'reapprove':
            await _answer(a, _askOption(_approveOptionIds)!);
            return true;
          case 'approve_turn':
            // 옛 권한 카드의 [이번 턴만]과 같은 길 — 선택지 id 로 답한다.
            await _answer(a, permOptApproveTurn);
            return true;
          case 'decline':
            await _answer(a, _denyOptionId);
            return true;
          case 'grant_7d':
            final (agentId, denialId) = _mergeDenial()!;
            await a.grantFromMergeDenial(agentId, denialId);
            return true;
          case 'approve_once':
            final o = _onceRequest()!;
            await a.approvePermissionOnce(
              o.agentId,
              o.requestId,
              ghUser: account,
              relaxChecks: o.ci,
              number: o.number,
              headSha: o.headSha,
              failedChecks: o.ci ? o.failedChecks : null,
            );
            return true;
        }
        return false;
    }
    return false;
  }
}


/// B3 — 서버가 권한 카드 `permissionRequest` 에 실은 안내 칸.
enum GrantHint { mandateEnded, threadClosed, chatOnce }

/// `standingNote`(mandate_ended·thread_closed) → `chatApproves`(approve_once) 순. 모르는 값·칸 없음은 빈 목록.
List<GrantHint> grantHints(Map<String, Object?>? meta) {
  final pr = meta?['permissionRequest'];
  if (pr is! Map) return const [];
  return [
    if (pr['standingNote'] == 'mandate_ended') GrantHint.mandateEnded
    else if (pr['standingNote'] == 'thread_closed') GrantHint.threadClosed,
    if (pr['chatApproves'] == 'approve_once') GrantHint.chatOnce,
  ];
}
