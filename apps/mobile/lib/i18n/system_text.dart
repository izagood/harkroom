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
  'system.credFailover.quota': ['agentId', 'from', 'to'],
  'system.credFailover.keyCap': ['agentId', 'from', 'to'],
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
  'system.chatApproval.mergeNoMandate': [],
  'system.chatApproval.failed': [],
  'system.runner.blockedByTurn': ['agentId'],
  'system.runner.fenced': ['agentId'],
  'system.runner.controlled': ['agentId', 'handle', 'pending'],
  'system.runner.controlledByOwner': ['agentId', 'pending'],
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
  // **한 번에** 바꾼다(security F1). 인자를 하나씩 차례로 바꾸면 앞에서 끼운 값 안의 `{뒤 인자}` 가
  // 뒤 차례에서 또 풀린다 — 에이전트가 보고한 path 에 `{granterId}` 를 넣어 남의 이름을 줄 중간에 지어낼 수 있다.
  return template.replaceAllMapped(_placeholder, (m) => out[m[1]] ?? m[0]!);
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
