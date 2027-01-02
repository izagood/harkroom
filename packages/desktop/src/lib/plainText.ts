/** 글자 방향을 바꾸거나 보이지 않는 문자를 지운다 — 남이 쓴 글이 옆 글자의 순서를 뒤집어 다른 뜻으로 보이지 않게. */
export function plainText(text: string): string {
  return text.replace(/[\u200b\u200e\u200f\u061c\u2028\u2029\u202a-\u202e\u2060\u2066-\u2069\ufeff]/g, '');
}

/** 보이는 글자 — 제어·서식·빈칸·결합 문자와, 글자로 분류되지만 아무것도 그리지 않는 것(한글 채움 문자·빈 점자) 말고. */
const VISIBLE = /[^\p{Cc}\p{Cf}\p{Z}\p{M}\p{Default_Ignorable_Code_Point}\u2800]/u;

/** `plainText` 에서 보이는 글자가 하나도 없는 줄을 뺀다 — 이름으로 쓸 글에. 이모지를 잇는 문자는 그대로 둔다. */
export function visibleLines(text: string): string {
  return plainText(text).split('\n').filter((l) => VISIBLE.test(l)).join('\n');
}
