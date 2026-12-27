/**
 * 앱 전역 조합키(⌘/Ctrl + 글자)를 **이 키 누름에서는 쓰지 말아야 하는가.**
 *
 * 예전 규칙은 "입력 요소(input·textarea·contentEditable)에 포커스가 있으면 가로채지 않는다"였다. 그런데 채널에
 * 있는 동안 포커스는 거의 늘 작성창(CodeMirror 의 contentEditable)에 있어서, 그 규칙 아래에서는 ⌘1~5(칸)·⌘,(설정)·
 * ⌘\(사이드바)·⌘⇧O(새 창)·⌘K(검색, 작성창 밖 입력칸) 가 **입력창에 커서가 있는 한 아무 일도 하지 않았다.**
 * ⌘ 를 누른 숫자·쉼표는 사람이 타이핑하는 글자가 아니므로 그 가드는 조합키에는 맞지 않는다 — ⌘F·⌘[·⌘]·확대처럼
 * 입력 중에도 먹게 한다.
 *
 * 그래도 양보하는 경우:
 * - `defaultPrevented` — 안쪽 처리기가 이미 그 키를 자기 일로 썼다(예: 작성창의 ⌘K 는 링크 만들기).
 * - `isComposing` — 입력기가 조합 중인 키는 입력기 것이다(조합을 깨지 않는다).
 * - 터미널(`.xterm`) 안 — Ctrl+\ 는 SIGQUIT 처럼 터미널의 제어 키다.
 * - 겹창(`[aria-modal="true"]`) 안의 입력칸 — 겹창 뒤의 화면을 바꾸지 않는다(뒤의 버튼을 누를 수 없는 것과 같다).
 */
export function appChordYields(e: KeyboardEvent): boolean {
  if (e.defaultPrevented || e.isComposing) return true;
  const target = e.target as Partial<HTMLElement> | null;
  if (!target || typeof target.closest !== 'function') return false;
  if (target.closest('.xterm')) return true;
  const editable = target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable === true
    || !!target.closest('[contenteditable="true"], [contenteditable=""]');
  return editable && !!target.closest('[aria-modal="true"]');
}
