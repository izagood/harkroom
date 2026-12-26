/** 글자 방향을 바꾸거나 보이지 않는 문자를 지운다 — 남이 쓴 글이 옆 글자의 순서를 뒤집어 다른 뜻으로 보이지 않게. */
export function plainText(text: string): string {
  return text.replace(/[\u200b\u200e\u200f\u061c\u2028\u2029\u202a-\u202e\u2060\u2066-\u2069\ufeff]/g, '');
}
