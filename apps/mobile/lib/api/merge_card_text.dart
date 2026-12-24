import '../i18n/i18n.dart';
import 'permission_card.dart';

/// 머지 권한 카드에 서버가 한국어로 적어 보내는 글을 **보는 사람의 앱 언어**로 다시 그린다.
///
/// 카드 글은 모두에게 같은 한 벌로 저장된다 — 서버는 누가 어느 언어로 보는지 모르므로 화면이 바꾼다. 서버가 쓴 틀만 알아보고,
/// 에이전트가 쓴 말과 모르는 꼴은 원문 그대로 둔다. 글자만 바꾸는 층이다 — 버튼이 보내는 값과 판정은 meta 의 id 로 정해진다.
/// 데스크톱 짝: `packages/desktop/src/lib/mergeCardText.ts`. 틀을 고치면 두 곳을 함께 고친다.
bool isMergeCard(Map<String, Object?> meta) {
  final card = meta['permissionRequest'] ?? meta['permissionMirror'];
  return card is Map && card['kind'] == 'merge';
}

/// 서버의 막힌 까닭 문구 → 거절 코드. 서버가 이유 글에서 `#`·`_` 를 지우므로 있든 없든 받는다.
final _why = <(RegExp, String)>[
  (RegExp(r'^사람이 띄운 턴이 아니라서\(cause_?not_?human\)$'), 'cause_not_human'),
  (RegExp(r'^CI 가 초록이 아니라서\(ci_?not_?green\)$'), 'ci_not_green'),
  (RegExp(r'^위임장에 맞는 머지 줄이 없어서\(no_?mandate_?line\)$'), 'no_mandate_line'),
  (RegExp(r'^권한 없음\(not_?granted\)으로$'), 'not_granted'),
];
final _reason = RegExp(r'^PR #?(\d+) 머지가 (.+?) 막혔다 —(?: ([\s\S]*))?$');

/// 「PR 12 머지가 … 막혔다 — {에이전트가 쓴 말}」. 에이전트가 머지 권한을 직접 청한 카드는 이유 전체를 에이전트가 쓰므로, 문장의 PR 번호와
/// 까닭이 서버 기록(`once` — 머지 거절에서 온 카드와 그 거울에만 있다)과 **맞을 때만** 서버 문장으로 본다. 아니면 원문 그대로.
String mergeReasonText(String reason, Map<String, Object?> meta, Strings t) {
  final m = _reason.firstMatch(reason);
  if (m == null) return reason;
  final code = _why.where((w) => w.$1.hasMatch(m[2]!)).map((w) => w.$2).firstOrNull;
  if (code == null) return reason;
  final card = meta['permissionRequest'] ?? meta['permissionMirror'];
  final once = card is Map ? card['once'] : null;
  if (once is! Map || once['reason'] is! String || '${once['number']}' != m[1]) return reason;
  // 서버는 모르는 까닭을 「권한 없음(not_granted)」으로 적는다(`merge_denial_reason`).
  final recorded = _why.any((w) => w.$2 == once['reason']) ? once['reason'] : 'not_granted';
  if (code != recorded) return reason;
  final head = t.mergeCardBlocked(code, m[1]!);
  final note = m[3];
  return note == null || note.isEmpty ? head : '$head — $note';
}

/// 카드 본문의 서버 줄. 첫 줄이 「권한 요청 · …」이 아니면 서버 틀이 아니다.
String mergeBodyText(String body, Map<String, Object?> meta, Strings t) {
  final lines = body.split('\n');
  final head = RegExp(r'^권한 요청 · (.+)$').firstMatch(lines.first);
  if (head == null) return body;
  return [t.mergeCardRequest(head[1]!), for (final l in lines.skip(1)) mergeBodyLine(l, meta, t)].join('\n');
}

/// 머리 줄이 아닌 본문 한 줄.
String mergeBodyLine(String line, Map<String, Object?> meta, Strings t) {
  var m = RegExp(r'^이유: (.*)$').firstMatch(line);
  if (m != null) return t.mergeCardReason(mergeReasonText(m[1]!, meta, t));
  m = RegExp(r'^실패한 체크: (.+)$').firstMatch(line);
  if (m != null) return t.mergeCardFailedChecks(m[1]!);
  m = RegExp(r'^CI 실패 무시하고 이번 한 번 머지 (`[^`]+`) PR #(\d+) · head (\S*)$').firstMatch(line);
  if (m != null) return t.mergeCardCiTarget(m[1]!, m[2]!, m[3]!);
  m = RegExp(r'^머지 (`[^`]+`)$').firstMatch(line);
  if (m != null) return t.mergeCardTarget(m[1]!);
  return line;
}

final _iso = RegExp(r'^\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])T([01]\d|2[0-3]):[0-5]\d(:[0-5]\d(\.\d+)?)?(Z|[+-]\d{2}:\d{2})$');

/// 만료 시각(서버의 ISO 글) — 보는 사람의 시간대와 앱 언어로. 읽을 수 없는 값은 온 그대로. [toLocal] 은 시험용이다.
String mergeExpiryText(String value, Strings t, {DateTime Function(DateTime)? toLocal}) {
  final at = _iso.hasMatch(value) ? DateTime.tryParse(value) : null;
  if (at == null) return value;
  return t.mergeCardExpiry(toLocal == null ? at.toLocal() : toLocal(at));
}

/// 카드 물음(`ask.prompt`).
String mergePromptText(String prompt, Strings t) => switch (prompt) {
      'CI 실패를 무시하고 이번 한 번 머지할까?' => t.mergeCardPromptCi,
      '권한을 줄까?' => t.mergeCardPrompt,
      _ => prompt,
    };

/// 답한 뒤 상태 줄에 적을 선택지 이름 — 누를 때 본 버튼 이름과 같은 문구. 모르는 id 는 null(서버 이름 그대로).
String? mergeOptionLabel(String id, Strings t) => switch (id) {
      permOptApproveMandate => t.permApproveMandate,
      permOptApproveNewMandate => t.permApproveNewMandate,
      permOptDeny => t.cardGrantDecline,
      _ => null,
    };
