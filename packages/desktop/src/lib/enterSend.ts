type EnterKeyLike = Pick<KeyboardEvent, 'key' | 'shiftKey' | 'isComposing' | 'keyCode'>;

/**
 * 한 줄 답 칸(카드의 여러 줄 textarea)에서 이 keydown 이 「보내기」인가 — Enter = 보내기, Shift+Enter = 줄바꿈.
 *
 * 한글 조합을 끝내는 Enter 는 보내기가 아니다. 조합 중이면 `isComposing` 이 서고, WebKit 은 그 Enter 를
 * keyCode 229 로 준다 — 둘 중 하나라도 보이면 입력기의 것으로 두어 반쪽 글이 나가지 않게 한다.
 * 메인 입력창(CodeMirror, `ComposerEditor`)은 조합 확정 뒤 보내기까지 이어 주는 자체 규칙이 따로 있다.
 */
export function isSendEnter(e: EnterKeyLike): boolean {
  if (e.key !== 'Enter' || e.shiftKey) return false;
  if (e.isComposing || e.keyCode === 229) return false;
  return true;
}
