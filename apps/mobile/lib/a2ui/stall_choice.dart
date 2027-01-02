import '../api/agent_meta.dart';
import '../i18n/i18n.dart';

/// 멈춤 카드(`meta.loopStall`) 선택지의 앱 문구 — 서버 글자는 한국어 고정이라 선택지 id 로 사전을 찾는다
/// (데스크톱 `stallChoiceText`). 막힘 카드(`meta.stuckCard`)와 기기 기다림 물음(`meta.deviceWaitCard`)도 여기서 찾는다. 모두 아니거나 모르는 id 면 `null` — 그때는 서버 글자 그대로 그린다.
({String label, String? hint})? stallChoiceText(Strings t, Map<String, Object?> meta, String id) {
  if (StuckCard.read(meta) != null) {
    return switch (id) {
      'wait' => (label: t.stuckWait, hint: t.stuckWaitHint),
      'detour' => (label: t.stuckDetour, hint: t.stuckDetourHint),
      'stop' => (label: t.stuckStop, hint: t.stuckStopHint),
      _ => null,
    };
  }
  if (meta['deviceWaitCard'] is Map) {
    return switch (id) {
      'keep' => (label: t.deviceCardKeep, hint: t.deviceCardKeepHint),
      'release' => (label: t.deviceCardRelease, hint: t.deviceCardReleaseHint),
      'stop' => (label: t.deviceCardStop, hint: t.deviceCardStopHint),
      _ => null,
    };
  }
  final stall = LoopStall.read(meta);
  if (stall == null) return null;
  return switch (id) {
    // 회차 상한 카드의 [계속]은 회차를 0 으로 돌린다 — 그 뜻을 이름에 적는다.
    'continue' => (label: stall.cap ? t.loopStallCapContinue : t.loopStallContinue, hint: null),
    'redirect' => (label: t.loopStallRedirect, hint: t.loopStallRedirectHint),
    'close' => (label: t.loopStallClose, hint: t.loopStallCloseHint),
    'wrap_up' => (label: t.loopStallWrapUp, hint: t.loopStallWrapUpHint),
    _ => null,
  };
}

/// 서버가 닫은 막힘 카드의 끝 — 「✓ 막힌 곳이 풀림」·「일이 끝나 닫힘」. 그런 카드가 아니면 `null`.
/// `ask.closedReason` 은 `expired` 라(옛 앱도 아는 값) 그대로 읽으면 다시 청해야 하는 만료로 보인다.
String? stuckEndedText(Strings t, Map<String, Object?> meta) => switch (StuckCard.read(meta)?.ended) {
      'resolved' => t.stuckEndedResolved,
      'over' => t.stuckEndedOver,
      _ => null,
    };
