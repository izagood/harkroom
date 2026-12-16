import '../api/agent_meta.dart';
import '../i18n/i18n.dart';

/// 멈춤 카드(`meta.loopStall`) 선택지의 앱 문구 — 서버 글자는 한국어 고정이라 선택지 id 로 사전을 찾는다
/// (데스크톱 `stallChoiceText`). 멈춤 카드가 아니거나 모르는 id 면 `null` — 그때는 서버 글자 그대로 그린다.
({String label, String? hint})? stallChoiceText(Strings t, LoopStall? stall, String id) {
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
