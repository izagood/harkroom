/**
 * 본문을 끌어서 복사할 때 칩(`data-copy` 가 달린 요소) 자리에 칩 글자 대신 원래 링크를 넣는다(시안 규칙 11).
 * 칩이 선택에 없으면 `null` — 브라우저 기본 복사를 그대로 둔다.
 */
export function selectionTextWithChipHrefs(sel: Selection | null, doc: Document): string | null {
  if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return null;
  // 선택이 칩 하나 안에서 시작하고 끝나면 그 칩의 링크.
  const anchor = sel.getRangeAt(0).commonAncestorContainer;
  const inside = (anchor instanceof Element ? anchor : anchor.parentElement)?.closest('[data-copy]');
  if (inside && sel.rangeCount === 1) return inside.getAttribute('data-copy') ?? '';

  const host = doc.createElement('div');
  for (let i = 0; i < sel.rangeCount; i += 1) host.appendChild(sel.getRangeAt(i).cloneContents());
  const chips = host.querySelectorAll('[data-copy]');
  if (chips.length === 0) return null;
  chips.forEach((el) => el.replaceWith(doc.createTextNode(el.getAttribute('data-copy') ?? '')));
  // 문단·줄바꿈을 살리려고 화면 밖에 그려 innerText 로 읽는다(그리지 않으면 innerText 가 textContent 와 같다).
  host.style.cssText = 'position:fixed;left:-99999px;top:0;white-space:pre-wrap;';
  doc.body.appendChild(host);
  try {
    const text = host.innerText;
    return typeof text === 'string' && text.length > 0 ? text : host.textContent ?? '';
  } finally {
    host.remove();
  }
}

/** `onCopy` 에 건다. 칩이 선택에 있을 때만 클립보드 글을 바꾼다. */
export function copyWithChipHrefs(e: { clipboardData: DataTransfer | null; preventDefault: () => void; currentTarget: { ownerDocument: Document } }): void {
  const doc = e.currentTarget.ownerDocument;
  const text = selectionTextWithChipHrefs(doc.getSelection(), doc);
  if (text === null || !e.clipboardData) return;
  e.clipboardData.setData('text/plain', text);
  e.preventDefault();
}

/**
 * 메시지 목록 바깥 틀(채널·스레드 스크롤 상자)에 건다(n7) — 선택이 본문 밖(작성자 이름·앞 글)에서 시작해도 칩 자리를 링크로 바꾼다.
 * 본문(`MessageBody`)이 이미 처리했으면(`defaultPrevented`) 다시 하지 않는다.
 */
export function copyWithChipHrefsInList(e: { clipboardData: DataTransfer | null; preventDefault: () => void; defaultPrevented: boolean; currentTarget: { ownerDocument: Document } }): void {
  if (e.defaultPrevented) return;
  copyWithChipHrefs(e);
}
