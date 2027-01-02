import '../api/models.dart';
import '../i18n/system_text.dart';

/// 시스템 줄의 두 겹(시스템 줄 C안, designer 시안 2026-10-24 · jaebin 선택). 데스크톱 `lib/systemLine.ts` 와 같은 판정.
///
/// 시스템 줄(`kind: system`)의 `authorId` 는 그 줄을 **일으킨** 계정일 뿐 말한 사람이 아니다 — 화면은 누구의
/// 발화로도 그리지 않는다. [SystemLineShape.record] 는 아이콘 + 작은 한 줄(이름줄 없음), [SystemLineShape.response]
/// 는 「Harkroom · 시스템」 + 「↳ 누구의 무엇에 대해」 칩. 저장 모양은 그대로라 옛 데이터도 같이 고쳐진다.
enum SystemLineShape { record, response }

// runner: 러너 알림 줄(2026-11-02) — 누구의 요청에 대한 응답이 아니라 사람 멘션의 상태다.
// plan: 계획판 「이제 시작 가능」 줄 — 계획 상태의 기록이다.
// credFailover: 실행 자격 넘김 줄(R2b) — 그 턴이 다른 자격으로 돌았다는 기록이다.
// credRoute: 자격 길 줄(P2 s47) — 선호 빗나감·단계 넘어감이 바뀐 때의 기록이다.
// sharedInstructions: 공통 지시문 주인 알림 — 남이 내 에이전트에 실리는 글을 바꿨다는 기록이다(에이전트의 요청이 아니다).
// runDevice: 에이전트가 새 기기에서 돌 수 있게 된 줄 — 줄·풀·키가 바뀐 결과의 기록이다(에이전트의 요청이 아니다).
// operator.sandboxMixed: 샌드박스 안과 밖의 일이 섞이기 시작한 기기 — 기기 상태의 기록이고 할 일이 없다. 같은 operator 의 「최소 버전」 줄은 할 일이 있어 기록이 아니다.
final RegExp _recordKey = RegExp(r'^system\.(member|threadModel|credFailover|credRoute|runner|plan|uiCheck|sharedInstructions|runDevice)\.|^system\.operator\.sandboxMixed$');

String? _i18nKey(MessageRow m) {
  final tag = m.meta['i18n'];
  if (tag is! Map) return null;
  final key = tag['key'];
  return key is String && systemI18nArgs.containsKey(key) ? key : null;
}

SystemLineShape? systemLineShape(MessageRow m) {
  if (m.kind != MessageKind.system) return null;
  if (m.meta.containsKey('chatApproval') || m.meta.containsKey('blocked') || m.meta.containsKey('secretNotice') ||
      m.meta['skillSlug'] is String ||
      // 기다리던 일을 시작하지 않는다는 소식 — 사람이 다시 시킬지 볼 줄이라 기록 줄로 낮추지 않는다.
      m.meta['deviceWaitEnded'] is Map) {
    return SystemLineShape.response;
  }
  final key = _i18nKey(m);
  if (key == null) return SystemLineShape.record;
  return _recordKey.hasMatch(key) ? SystemLineShape.record : SystemLineShape.response;
}

/// 기록 줄 아이콘 — 들어옴 ＋ · 나감/내보냄 − · 모델 ⚙ · 대기(앞 턴·조종) ⏳ · 넘겨받음 ↪ · 그 밖 •.
String systemRecordIcon(MessageRow m) {
  // 에이전트 그림 누름 기록 — 카드 안 접힌 줄과 같은 ✓(선택지 A안 #6).
  if (m.meta['uiAction'] is Map) return '✓';
  final key = _i18nKey(m) ?? '';
  if (key.startsWith('system.member.added')) return '＋';
  if (key.startsWith('system.member.')) return '−';
  if (key.startsWith('system.threadModel.')) return '⚙';
  switch (credRouteOf(m)) {
    case 'pref_miss':
    case 'turn_miss':
    case 'kind_miss':
      return '↪';
    case 'pref_back':
      return '↩';
    case 'tier_down':
      return '⤵';
    case 'tier_up':
      return '⤴';
  }
  if (key == 'system.runner.fenced' || key.startsWith('system.credFailover.')) return '↪';
  if (key.startsWith('system.plan.')) return '▶';
  if (key.startsWith('system.uiCheck.')) return '☑';
  if (key.startsWith('system.runner.box')) return 'ⓘ';
  if (key.startsWith('system.runner.')) return '⏳';
  if (key.startsWith('system.sharedInstructions.')) return '📌';
  if (key.startsWith('system.runDevice.')) return '🖥️';
  if (key == 'system.operator.sandboxMixed') return 'ⓘ';
  return '•';
}

enum SystemRecordTone { tier }

/// 기록 줄의 색 — 경고색(warning)은 단계 넘어감(⤵)에만 [SystemRecordTone.tier]. 선호 빗나감·돌아옴(↪↩)·첫 단계로
/// 돌아옴(⤴)과 그 밖은 `null`(흐린 글자) — 아이콘 모양으로 가른다. accent 는 안 읽음·보내기·내 차례 전용이라 쓰지 않는다.
/// 데스크톱 `systemRecordTone` 과 같다.
SystemRecordTone? systemRecordTone(MessageRow m) => credRouteOf(m) == 'tier_down' ? SystemRecordTone.tier : null;

/// 응답 줄 칩의 대상 — 채팅 승인 결과는 그 글([messageId])에 대한 것, 그 밖은 author(카드를 일으킨 에이전트)의 요청.
({String accountId, bool post, String? messageId}) systemLineTarget(MessageRow m) {
  final chat = m.meta['chatApproval'];
  if (chat is Map) {
    final id = chat['messageId'];
    final ok = id is String && RegExp(r'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$').hasMatch(id);
    return (accountId: m.authorId, post: true, messageId: ok ? id : null);
  }
  return (accountId: m.authorId, post: false, messageId: null);
}
