import '../api/agent_meta.dart';
import '../api/models.dart';
import '../api/thread_plan.dart';
import 'strings.dart';

/// 서버 시스템 줄의 번역 표지(`meta.i18n = { key, args }`)를 앱 언어로 적는다(i18n P5 ③).
/// 원본은 데스크톱 `lib/systemText.ts` 이고, 키 표는 `packages/shared/src/systemI18n.ts` 의
/// `SYSTEM_I18N_ARGS` 다 — **아래 표는 그 사본**이다(Dart 가 TS 를 못 읽는다). 서버에 키가 더해지면
/// 여기와 en·ko 의 [Strings.systemTemplates] 에 함께 더한다. 모르는 키는 `null` 이라 본문으로 물러난다.
///
/// 지키는 것(security C2·C3·C4):
/// - C2 `kind == system` 일 때만.
/// - C3 키가 이 표에 있고, 인자 이름이 정확히 같고, 값은 문자열(200자 이하) 또는 유한한 수.
/// - C4 `...Id` 인자는 지금 handle(모르면 [Strings.systemAccountUnknown]). 문자열 인자의 제어·방향 바꿈
///   문자를 지운다. 화면은 이 결과를 **마크다운 없이 글로만** 그린다(`message_tile.dart`).
const Map<String, List<String>> systemI18nArgs = {
  'system.member.added': ['accountId'],
  'system.member.left': ['accountId'],
  'system.member.removed': ['accountId'],
  'system.member.addedBy': ['actorId', 'accountId'],
  'system.member.removedBy': ['actorId', 'accountId'],
  'system.threadModel.set': ['accountId', 'agentId', 'value'],
  'system.threadModel.setByAgent': ['accountId', 'agentId', 'value'],
  'system.threadModel.cleared': ['accountId', 'agentId'],
  'system.threadModel.clearedByAgent': ['accountId', 'agentId'],
  'system.threadCredential.set': ['accountId', 'agentId', 'value'],
  'system.threadCredential.changed': ['accountId', 'agentId', 'value'],
  'system.merge.approvalUsed': ['repo', 'number', 'head', 'ghUser'],
  'system.merge.approvalUsedRelaxed': ['repo', 'number', 'head', 'ghUser'],
  'system.merge.merged': ['repo', 'number', 'sha'],
  'system.plan.ready': ['n', 'ids'],
  'system.plan.autoOn': ['accountId', 'until'],
  'system.plan.autoOffHuman': ['accountId'],
  'system.plan.autoOffManager': [],
  'system.plan.autoOffDone': [],
  'system.plan.autoOffManagerChanged': [],
  'system.plan.closed': ['accountId'],
  'system.plan.reopened': [],
  'system.plan.autoOffSourceGone': [],
  'system.plan.autoOffByGone': [],
  'system.plan.autoOffMandate': [],
  'system.plan.autoOffFlagged': [],
  'system.plan.autoOffUntilGone': [],
  'system.plan.autoOffRangeChanged': [],
  'system.plan.autoOffUnreachable': [],
  'system.uiCheck.allDone': ['total'],
  'system.merge.mergedGranted': ['repo', 'number', 'sha', 'granterId'],
  'system.merge.queued': ['repo', 'number', 'head'],
  'system.merge.queuedGranted': ['repo', 'number', 'head', 'granterId'],
  'system.merge.approvalUsedCiOverride': ['repo', 'number', 'head', 'ghUser', 'approverId'],
  'system.merge.approvalUsedOperatorPick': ['repo', 'number', 'head'],
  'system.merge.approvalUsedRelaxedOperatorPick': ['repo', 'number', 'head'],
  'system.merge.approvalUsedCiOverrideOperatorPick': ['repo', 'number', 'head', 'approverId'],
  'system.merge.mergedIgnoring': ['repo', 'number', 'sha', 'granterId', 'checks'],
  'system.merge.mergedCiOverride': ['repo', 'number', 'sha', 'granterId', 'checks'],
  'system.merge.mergedCiOverrideGrew': ['repo', 'number', 'sha', 'granterId', 'checks'],
  'system.merge.queuedIgnoring': ['repo', 'number', 'head', 'granterId', 'checks'],
  'system.merge.queuedCiOverride': ['repo', 'number', 'head', 'granterId', 'checks'],
  'system.merge.queuedCiOverrideGrew': ['repo', 'number', 'head', 'granterId', 'checks'],
  'system.merge.failed': ['repo', 'number', 'head'],
  'system.merge.denied': ['repo', 'number', 'head', 'code'],
  'system.merge.deniedAutomation': ['repo', 'number', 'head', 'code'],
  'system.apiCall.done': ['connector', 'method', 'path', 'status'],
  'system.apiCall.doneGranted': ['connector', 'method', 'path', 'status', 'granterId'],
  'system.apiCall.unreachable': ['connector', 'method', 'path'],
  'system.apiCall.unreachableGranted': ['connector', 'method', 'path', 'granterId'],
  'system.apiCall.tokenFailed': ['connector', 'method', 'path'],
  'system.apiCall.tokenFailedGranted': ['connector', 'method', 'path', 'granterId'],
  'system.apiBlocked': ['agentId', 'connector', 'request', 'code'],
  'system.apiBlocked.noConnector': ['agentId', 'request', 'code'],
  'system.delegation.pending': ['fromId', 'toId', 'scope', 'rootId'],
  'system.delegation.done': ['fromId', 'toId', 'scope', 'rootId'],
  'system.secret.createdGenerated': ['agentId', 'name', 'type', 'ownerId'],
  'system.secret.createdImported': ['agentId', 'name', 'ownerId'],
  'system.secret.rotatedGenerated': ['agentId', 'name', 'version', 'type', 'ownerId'],
  'system.secret.rotatedImported': ['agentId', 'name', 'version', 'ownerId'],
  'system.permission.approvedByUser': ['actorId', 'agentId', 'kind', 'target', 'ownerId'],
  'system.operator.outdated': ['operatorName', 'version', 'min'],
  'system.operator.outdatedUnknown': ['operatorName', 'min'],
  'system.operator.sandboxMixed': ['operatorName'],
  'system.runDevice.added': ['agentId', 'operatorName'],
  'system.runDevice.addedSecrets': ['agentId', 'operatorName', 'secrets'],
  'system.runDevice.addedOthers': ['agentId', 'operatorName', 'others'],
  'system.runDevice.addedSecretsOthers': ['agentId', 'operatorName', 'secrets', 'others'],
  'system.sharedInstructions.saved': ['actorId', 'revision', 'agents', 'suspended'],
  'system.sharedInstructions.receiveOff': ['actorId', 'agents', 'suspended'],
  'system.credFailover.quota': ['agentId', 'from', 'to'],
  'system.credFailover.keyCap': ['agentId', 'from', 'to'],
  'system.credRoute.prefMiss': ['agentId'],
  'system.credRoute.prefBack': ['agentId'],
  'system.credRoute.tierDown': ['agentId'],
  'system.credRoute.tierUp': ['agentId'],
  'system.credRoute.turnMiss': ['agentId'],
  'system.credRoute.kindMiss': ['agentId'],
  'system.skill.proposed': ['slug'],
  'system.skill.proposedFlagged': ['slug', 'reason'],
  'system.chatApproval.negated': [],
  'system.chatApproval.question': [],
  'system.chatApproval.bypass': [],
  'system.chatApproval.conflict': [],
  'system.chatApproval.denyNeedsLink': [],
  'system.chatApproval.needsExplicit': [],
  'system.chatApproval.noWord': [],
  'system.chatApproval.notFinal': [],
  'system.chatApproval.denyNotFinal': [],
  'system.chatApproval.tooMany': [],
  'system.chatApproval.noCard': [],
  'system.chatApproval.askCard': [],
  'system.chatApproval.askMany': [],
  'system.chatApproval.askNoMatch': [],
  'system.chatApproval.askNoRecommended': [],
  'system.chatApproval.askIrreversible': [],
  'system.chatApproval.askAnswered': [],
  'system.chatApproval.hidden': [],
  'system.chatApproval.headChanged': [],
  'system.chatApproval.ciWord': [],
  'system.chatApproval.settled': [],
  'system.chatApproval.noRequest': [],
  'system.chatApproval.notBefore': [],
  'system.chatApproval.decided': [],
  'system.chatApproval.expired': [],
  'system.chatApproval.onceOnCard': [],
  'system.chatApproval.readOnly': [],
  'system.chatApproval.mergeNoMandate': [],
  'system.chatApproval.failed': [],
  'system.runner.blockedByTurn': ['agentId'],
  'system.runner.fenced': ['agentId'],
  'system.runner.controlled': ['agentId', 'handle', 'pending'],
  'system.runner.controlledByOwner': ['agentId', 'pending'],
  'system.setting.changed': ['agentId', 'n', 'names'],
  'system.setting.deleted': ['agentId', 'names'],
  'system.setting.automationDeleted': ['agentId', 'names'],
  'system.setting.skillDeleted': ['agentId', 'names'],
  'system.setting.reverted': ['actorId', 'names'],
};

const int _maxArgLength = 200;
final RegExp _placeholder = RegExp(r'\{(\w+)\}');
final RegExp _unsafe = RegExp('[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u2028\u2029\u202a-\u202e\u2066-\u2069\ufeff]');

String? systemText(MessageRow message, Map<String, AccountView> accounts, Strings t) {
  if (message.kind != MessageKind.system) return null;
  final tag = message.meta['i18n'];
  if (tag is! Map) return null;
  final key = tag['key'];
  final args = tag['args'];
  if (key is! String || args is! Map) return null;
  final names = systemI18nArgs[key];
  final template = t.systemTemplates[key];
  if (names == null || template == null) return null;
  if (args.length != names.length) return null;
  final out = <String, String>{};
  for (final name in names) {
    if (!args.containsKey(name)) return null;
    final v = args[name];
    if (v is String) {
      if (v.length > _maxArgLength) return null;
      // 막힘 사유는 사전에 있는 것만 옮기고, 모르는 code 는 글자 그대로(designer n5, security n2).
      if (name == 'code' && t.blockedWhy.containsKey(v)) {
        out[name] = t.blockedWhy[v]!;
        continue;
      }
      out[name] = name.endsWith('Id')
          ? (accounts[v]?.handle ?? t.systemAccountUnknown).replaceAll(_unsafe, ' ')
          : v.replaceAll(_unsafe, ' ');
    } else if (v is num && v.isFinite) {
      out[name] = v is int || v == v.roundToDouble() ? v.toInt().toString() : v.toString();
    } else {
      return null;
    }
  }
  if (key.startsWith('system.credRoute.')) {
    // 자격 길 줄(P2) — 서버는 agentId 만 인자로 싣는다. 나머지는 meta.credRoute 에서 검사해 끼우고, 틀리면 본문으로 물러난다.
    final extra = credRouteArgs(message, t);
    if (extra == null) return null;
    out.addAll(extra);
  }
  if (key.startsWith('system.threadModel.set')) {
    final value = _threadModelValue(message, t);
    if (value != null) out['value'] = value;
  }
  // **한 번에** 바꾼다(security F1). 인자를 하나씩 차례로 바꾸면 앞에서 끼운 값 안의 `{뒤 인자}` 가
  // 뒤 차례에서 또 풀린다 — 에이전트가 보고한 path 에 `{granterId}` 를 넣어 남의 이름을 줄 중간에 지어낼 수 있다.
  return template.replaceAllMapped(_placeholder, (m) => out[m[1]] ?? m[0]!);
}

/// 스레드 모델 줄의 값 — 모델을 비우면 서버가 `value` 에 한국어 이름을 넣는다. 그때만 `meta.threadAgentModel` 로 앱 언어의
/// 값을 다시 짓는다. 모델이 있거나 표지가 없거나 모양이 틀리면 `null`(서버 값 그대로). 원본은 데스크톱 `threadModelValue`.
String? _threadModelValue(MessageRow message, Strings t) {
  final m = message.meta['threadAgentModel'];
  if (m is! Map || !m.containsKey('model') || (m['model'] != null && m['model'] != '')) return null;
  bool given(Object? v) => v != null && v != '';
  final harness = _routeText(m['harness']);
  final effort = _routeText(m['effort']);
  if ((given(m['harness']) && harness == null) || (given(m['effort']) && effort == null)) return null;
  return [
    ?harness,
    harness != null ? t.threadModelHarnessDefault : t.threadModelSettingsModel,
    ?effort,
  ].join(' · ');
}

final RegExp _stallStepId = RegExp(r'^s[1-9][0-9]{0,3}$');

/// 서버가 싣는 상한(`loops/plan_progress.rs` 의 `WAKE_LIST_MAX`·`STALL_TITLE_MAX`). 제목은 서버가 글자 240개로 자르고
/// 여기서는 UTF-16 단위로 센다 — 두 배까지 받는다.
const int _stallStepsMax = 8;
const int _stallTitleMax = 480;

/// 계획판 「멈춤?」 깨움 줄(`meta.planStall`)을 앱 언어로 적는다 — 사유 → 단계 목록(담당, 언제부터) → 할 일.
/// 원본은 데스크톱 `lib/systemText.ts` 의 `planStallText` 다. 시각은 기기 시간대로 적는다(본문은 서버가 UTC 로 적는다).
/// 단계 목록이 없거나(옛 줄) 모양이 하나라도 틀리면 `null` — 반쯤 그리지 않고 본문으로 물러난다.
/// 제목은 남이 쓴 글이라 화면은 이 결과를 **마크다운 없이 글로만** 그린다(`message_tile.dart`).
String? planStallText(MessageRow message, Map<String, AccountView> accounts, Strings t, {DateTime? now}) {
  if (message.kind != MessageKind.system) return null;
  final tag = message.meta['planStall'];
  if (tag is! Map) return null;
  final afterSec = tag['afterSec'];
  final managerId = tag['managerId'];
  final steps = tag['steps'];
  final more = tag['more'];
  if (afterSec is! num || !afterSec.isFinite || afterSec < 3600) return null;
  if (managerId is! String) return null;
  if (steps is! List || steps.isEmpty || steps.length > _stallStepsMax) return null;
  if (more is! int || more < 0 || more > 1000) return null;
  String name(String id) => (accounts[id]?.handle ?? t.systemAccountUnknown).replaceAll(_unsafe, ' ');
  final at = now ?? DateTime.now();
  final lines = [t.planStallWakeHead(name(managerId), afterSec ~/ 3600)];
  for (final step in steps) {
    if (step is! Map) return null;
    final id = step['id'];
    final title = step['title'];
    final assigneeId = step['assigneeId'];
    final since = step['since'];
    if (id is! String || !_stallStepId.hasMatch(id)) return null;
    if (title is! String || title.length > _stallTitleMax) return null;
    if (assigneeId != null && assigneeId is! String) return null;
    final sinceAt = since is String ? DateTime.tryParse(since) : null;
    if (sinceAt == null) return null;
    lines.add(t.planStallWakeStep(
      id, planStallTitleShort(title.replaceAll(_unsafe, ' ')), assigneeId is String ? name(assigneeId) : null, planStallClock(sinceAt, at),
    ));
  }
  if (more > 0) lines.add(t.planStallWakeMore(more));
  lines.add(t.planStallWakeTail);
  return lines.join('\n');
}

/// 앱 줄에 보이는 단계 제목의 글자 수 상한(데스크톱 `STALL_TITLE_SHOW`와 같다) — 8줄이 화면 반을 덮지 않게.
const int planStallTitleShow = 60;

/// 제목을 [planStallTitleShow] 글자(코드 포인트) 안으로 줄이고 넘치면 「…」를 붙인다 — 서로게이트 쌍을 가르지 않는다.
String planStallTitleShort(String title) {
  final runes = title.runes;
  if (runes.length <= planStallTitleShow) return title;
  return '${String.fromCharCodes(runes.take(planStallTitleShow - 1)).trimRight()}…';
}

/// 목적 확인 멈춤 카드(`meta.loopStall`)의 본문을 앱 언어로 적는다 — 서버 본문은 에이전트도 읽는 한국어 고정 문장이고
/// 목적 글 주소(`harkroom://message/…`)와 제목까지 한 줄로 싣는다. 담당은 카드를 세운 계정이다(서버가 담당 이름으로 세운다).
/// 원본은 데스크톱 `lib/systemText.ts` 의 `loopStallText` 다. 표지 모양이 틀리면 `null`(본문으로 물러난다). 글로만 그린다.
String? loopStallText(MessageRow message, Map<String, AccountView> accounts, Strings t) {
  final s = LoopStall.read(message.meta);
  if (s == null) return null;
  final handle = (accounts[message.authorId]?.handle ?? t.systemAccountUnknown).replaceAll(_unsafe, ' ');
  // 회차 상한 카드는 진전과 상관없이 멈춘다 — 「바뀐 것이 없어」로 적으면 틀린다(FX2c n5).
  if (s.cap) return '${t.loopStallCapHead}\n${t.loopStallCapBody(handle, LoopStall.roundMax)}';
  return '${t.loopStallHead}\n${t.loopStallBody(handle, s.idle, s.round, LoopStall.roundMax)}';
}

/// 자격 길 줄 문장이 meta.credRoute 에서 더 받는 자리표시자(키 표의 agentId 밖). 데스크톱 `CRED_ROUTE_META_ARGS` 와 같다.
const Map<String, List<String>> credRouteMetaArgs = {
  'system.credRoute.prefMiss': ['pref', 'to', 'why'],
  'system.credRoute.prefBack': ['to'],
  'system.credRoute.tierDown': ['fromTier', 'toTier', 'to', 'why'],
  'system.credRoute.tierUp': ['toTier', 'to'],
  'system.credRoute.turnMiss': ['from', 'to', 'why'],
  'system.credRoute.kindMiss': ['kind', 'to', 'why'],
};

const Map<String, String> _credRouteKey = {
  'pref_miss': 'system.credRoute.prefMiss',
  'pref_back': 'system.credRoute.prefBack',
  'tier_down': 'system.credRoute.tierDown',
  'tier_up': 'system.credRoute.tierUp',
  'turn_miss': 'system.credRoute.turnMiss',
  'kind_miss': 'system.credRoute.kindMiss',
};

/// 자격 길 줄의 갈래(`pref_miss`·`pref_back`·`tier_down`·`tier_up`) — 키와 갈래가 같고 서버가 만든 `kind: system` 줄일 때만.
/// 아이콘·색(`system_line.dart`)과 문장이 같은 판정을 쓴다. 원본은 데스크톱 `credRouteOf`.
String? credRouteOf(MessageRow m) {
  if (m.kind != MessageKind.system) return null;
  final r = m.meta['credRoute'];
  final tag = m.meta['i18n'];
  if (r is! Map || r['kind'] != 'cred.route' || tag is! Map) return null;
  final route = r['route'];
  if (route is! String || !_credRouteKey.containsKey(route)) return null;
  return tag['key'] == _credRouteKey[route] ? route : null;
}

String? _routeText(Object? v) {
  if (v is! String) return null;
  final s = v.replaceAll(_unsafe, ' ').trim();
  return s.isNotEmpty && s.length <= _maxArgLength ? s : null;
}

String? _routeTier(Object? v) => v is int && v >= 0 && v <= 32767 ? '$v' : null;

/// 서버 본문으로 물러난 자격 길 줄의 앞 화살표를 뗀다 — 화살표는 줄 왼쪽 아이콘이 이미 그린다. 데스크톱 `credRouteBody` 와 같다.
String credRouteBody(MessageRow m, String body) =>
    credRouteOf(m) == null ? body : body.replaceFirst(RegExp(r'^[↪↩⤵⤴]\s*'), '');

/// 까닭 한 마디([tier] 는 단계 넘어감의 앞 단계). 까닭이 `model` 인데 모델 칸이 없으면 그 연결의 모델을 아직 고르지 않은 것이다.
/// 칸은 있는데 못 쓸 값이면 `null`.
String? _routeWhy(String kind, Object? tag, Object? rawModel, Strings t, [String tier = '']) {
  if (tag is! String) return null;
  final unset = tag == 'model' && rawModel == null;
  final why = t.credRouteWhy[unset ? '$kind.modelUnset' : '$kind.$tag']?.replaceFirst('{fromTier}', tier);
  if (tag != 'model' || unset) return why;
  final model = _routeText(rawModel);
  return model == null ? null : why?.replaceFirst('{model}', model);
}

const _pickMiss = {'not_listed', 'no_harness', 'limited', 'not_here', 'busy', 'model'};

/// 턴에 지정한 연결·선호 종류를 못 쓴 까닭 한 마디. 모르는 꼬리표면 `null`.
String? _pickWhy(Object? tag, Object? rawModel, Strings t) {
  if (tag is! String || !_pickMiss.contains(tag)) return null;
  if (tag != 'model') return t.credRouteWhy['pick.$tag'];
  if (rawModel == null) return t.credRouteWhy['pick.modelUnset'];
  final model = _routeText(rawModel);
  return model == null ? null : t.credRouteWhy['pick.model']?.replaceFirst('{model}', model);
}

/// 지정한 연결 때문에 시작하지 않은 턴(`meta.failure.turnPick`)의 한 줄. `required: false` 면 「꼭」 이라고 적지 않는다. 그 실패가 아니거나 재료가 틀리면 `null` —
/// 부르는 쪽이 실패 카드로 그린다. 데스크톱 `turnPickStopText` 와 같다. 글로만 그린다.
String? turnPickStopText(MessageRow m, Map<String, AccountView> accounts, Strings t) {
  final failure = m.meta['failure'];
  if (m.meta['kind'] != 'failure' || failure is! Map || failure['retryable'] is! bool) return null;
  final pick = failure['turnPick'];
  if (pick is! Map) return null;
  final name = _routeText(pick['name']);
  if (pick['name'] != null && name == null) return null;
  final required = pick['required'];
  if (pick.containsKey('required') && required is! bool) return null;
  final miss = pick['miss'];
  // 여기에는 모델 이름이 오지 않는다.
  final why = miss == null
      ? t.credRouteWhy['pick.notReceived']
      : miss == 'model'
          ? t.credRouteWhy['pick.modelAny']
          : _pickWhy(miss, null, t);
  if (why == null) return null;
  final agent = (accounts[m.authorId]?.handle ?? t.systemAccountUnknown).replaceAll(_unsafe, ' ');
  return required == false ? t.credRouteStopPicked(agent, name, why) : t.credRouteStop(agent, name, why);
}

/// 구독과 API 키 사이를 넘었으면 까닭 뒤에 붙일 말(데스크톱 `crossedText` 와 같다). 넘지 않았거나 모르면(칸 없음) 빈 글자,
/// 재료가 틀리면 `null`.
String? _crossedText(Map route, Strings t) {
  if (!route.containsKey('crossed')) return '';
  final c = route['crossed'];
  if (c is! Map) return null;
  return switch ((c['from'], c['to'])) {
    ('subscription', 'api_key') => t.credRouteCrossedToApiKey,
    ('api_key', 'subscription') => t.credRouteCrossedToSubscription,
    _ => null,
  };
}

/// 자격 길 줄의 문장 재료(데스크톱 `credRouteArgs` 와 같은 검사). 하나라도 틀리면 `null` — 본문으로 물러난다.
Map<String, String>? credRouteArgs(MessageRow m, Strings t) {
  final route = credRouteOf(m);
  if (route == null) return null;
  final r = m.meta['credRoute'] as Map;
  final to = r['to'] is Map ? r['to'] as Map : null;
  final toName = _routeText(to?['name']);
  if (toName == null) return null;
  switch (route) {
    case 'pref_miss':
      final pref = r['pref'];
      final why = _routeWhy('miss', r['miss'], r['model'], t);
      if (pref is! Map || why == null) return null;
      // 하네스 이름(`claude-code`)은 화면에 적지 않는다. 연결 없이 하네스만 있으면 모델을 고를 때 함께 저장된 것이다.
      final prefHarness = _routeText(pref['harness']);
      final prefName = pref['name'] != null
          ? _routeText(pref['name'])
          : (prefHarness == null ? null : t.credRoutePrefUnnamed);
      if (prefName == null) return null;
      // 연결은 그대로고 하네스만 바뀌었으면 「A 대신 A」가 된다 — 이때도 고른 모델로 부른다.
      return {'pref': prefHarness != null && prefName == toName ? t.credRoutePrefUnnamed : prefName, 'to': toName, 'why': why};
    case 'pref_back':
      return {'to': toName};
    case 'tier_down':
      final fromTier = _routeTier(r['fromTier']);
      final toTier = _routeTier(r['toTier']);
      if (fromTier == null || toTier == null) return null;
      final why = _routeWhy('reason', r['reason'], r['model'], t, fromTier);
      if (why == null) return null;
      return {'fromTier': fromTier, 'toTier': toTier, 'to': toName, 'why': why};
    case 'tier_up':
      final toTier = _routeTier(r['toTier']);
      return toTier == null ? null : {'toTier': toTier, 'to': toName};
    case 'turn_miss':
      final from = r['from'];
      final why = _pickWhy(r['miss'], r['model'], t);
      final crossed = _crossedText(r, t);
      if (from is! Map || why == null || crossed == null) return null;
      // 지정한 뒤 지워진 연결은 이름이 없다.
      final name = _routeText(from['name']);
      if (from['name'] != null && name == null) return null;
      return {'from': name == null ? t.credRoutePickUnnamed : t.credRoutePickNamed(name), 'to': toName, 'why': why + crossed};
    case 'kind_miss':
      final kind = switch (r['prefKind']) {
        'api_key' => t.prefKindApiKey,
        'subscription' => t.prefKindSubscription,
        _ => null,
      };
      if (kind == null) return null;
      final why = r['miss'] == 'not_listed'
          ? t.credRouteWhy['pick.kindNotListed']?.replaceFirst('{kind}', kind)
          : _pickWhy(r['miss'], r['model'], t);
      final crossed = _crossedText(r, t);
      return why == null || crossed == null ? null : {'kind': kind, 'to': toName, 'why': why + crossed};
  }
  return null;
}

/// 조용할 때 한 줄(`meta.quietLine`)을 앱 언어로 적는다. 원본은 데스크톱 `lib/systemText.ts` 의 `quietLineText` 다. 담당은 지금 이름으로 찾고,
/// 진행 글의 멘션은 [plain] 이 이름으로 바꾼다. 담당이 실려 왔는데 모르는 계정이거나 표지 모양이 틀리면 `null`(서버 본문). 글로만 그린다.
String? quietLineText(MessageRow message, Map<String, AccountView> accounts, Strings t, String Function(String) plain) {
  final q = message.meta['quietLine'];
  bool positive(Object? v) => v is int && v >= 1;
  if (q is! Map || !positive(q['minutes'])) return null;
  final hidden = q['hidden'] == true;
  // 가린 줄의 나머지 칸은 실려 와도 읽지 않는다.
  final id = hidden ? null : q['agentId'];
  final who = id is String ? accounts[id]?.handle : null;
  if (id is String && who == null) return null;
  final last = q['last'];
  return [
    t.quietWorking(who?.replaceAll(_unsafe, ' '), t.stuckSpan(q['minutes'] as int)),
    if (hidden)
      t.quietHidden
    else if (q['why'] == 'ci')
      t.quietCi
    else if (last is Map && last['text'] is String && positive(last['minutes']))
      t.quietLast(t.stuckSpan(last['minutes'] as int), plain(last['text'] as String).replaceAll(_unsafe, ' ')),
  ].join(' · ');
}

/// 막힘 카드(`meta.stuckCard`)와 풀림 줄(`meta.stuckResolved`)의 본문을 앱 언어로 적는다. 서버 본문에는 깨어난 에이전트에게 하는 말이 들어 있다.
/// 원본은 데스크톱 `lib/systemText.ts` 의 `stuckCardText` 다. 표지 모양이 틀리면 `null`(본문으로 물러난다). 글로만 그린다.
String? stuckCardText(MessageRow message, Strings t, {DateTime? now}) {
  if (message.meta.containsKey('stuckResolved')) return t.stuckResolvedLine;
  final s = StuckCard.read(message.meta);
  if (s == null) return null;
  final span = t.stuckSpan(s.minutes);
  final where = t.stuckStage(s.stage, s.why);
  final until = s.quotaUntil;
  return [
    s.ended != null ? t.stuckHeadEnded(span) : s.again ? t.stuckHeadAgain(span) : t.stuckHead(span),
    t.stuckWhere(s.repo == null ? where : '$where · ${s.repo!.replaceAll(_unsafe, ' ')}#${s.number}'),
    if (s.hidden) t.stuckHidden,
    // 서버가 닫은 카드에는 고를 것이 없다.
    if (s.quota && s.ended == null) until == null ? t.stuckQuota : t.stuckQuotaUntil(planStallClock(until, now ?? DateTime.now())),
  ].join('\n');
}

/// 7일 뒤 물음의 본문 — 서버 글은 한국어라 앱 언어로 적는다. 그런 카드가 아니면 `null`.
String? deviceCardText(MessageRow m, Strings t) {
  final c = m.meta['deviceWaitCard'];
  if (c is! Map || c['days'] is! int) return null;
  final call = c['callId'];
  return [
    t.deviceCardBody.replaceFirst('{n}', '${c['days']}'),
    if (call is String && call.isNotEmpty) 'harkroom://message/$call',
  ].join('\n');
}

/// 외부 봇을 부른 줄(`meta.externalCall`)의 글 — 데스크톱 `lib/externalCall.ts` 와 같은 판정. 표지가 없거나 모르는 상태면 `null`.
String? externalCallText(MessageRow message, Map<String, AccountView> accounts, Strings t) {
  final c = message.meta['externalCall'];
  if (message.kind != MessageKind.system || c is! Map) return null;
  final account = accounts[c['agentId']];
  final line = switch (c['state']) {
    'waiting' => t.externalCallWaiting,
    'answered' => t.externalCallAnswered,
    'noAnswer' => t.externalCallNoAnswer,
    'failed' => t.externalCallFailed,
    'canceled' => t.externalCallCanceled,
    _ => null,
  };
  if (account == null || line == null) return null;
  final reason = c['reason'] is String ? c['reason'] as String : '';
  final why = switch (reason) {
    'too_old' => t.externalWhyTooOld,
    'message_deleted' => t.externalWhyMessageDeleted,
    'mention_removed' => t.externalWhyMentionRemoved,
    'channel_not_allowed' => t.externalWhyChannelNotAllowed,
    'bot_off' => t.externalWhyBotOff,
    'bot_disabled' => t.externalWhyBotDisabled,
    'caller_not_allowed' => t.externalWhyCallerNotAllowed,
    'switch_off' => t.externalWhySwitchOff,
    'key_rejected' => t.externalWhyKeyRejected,
    'key_unreadable' => t.externalWhyKeyUnreadable,
    'blocked_address' => t.externalWhyBlockedAddress,
    'bad_url' => t.externalWhyBadUrl,
    'bad_key' => t.externalWhyBadKey,
    'http_error' => t.externalWhyHttpError,
    'unreachable' => t.externalWhyUnreachable,
    _ => reason,
  };
  final seconds = c['seconds'] is num ? (c['seconds'] as num).round() : 0;
  // 이름을 마지막에 넣는다 — 이름에 든 자리표시자 글자를 다시 바꾸지 않는다.
  return line
      .replaceFirst('{why}', why)
      .replaceFirst('{seconds}', '${seconds < 0 ? 0 : seconds}')
      .replaceFirst('{name}', account.displayName.isNotEmpty ? account.displayName : account.handle);
}
