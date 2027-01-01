/// 글자 방향을 바꾸거나 보이지 않는 문자를 지운다 — 데스크톱 `lib/plainText.ts` 와 같은 문자다.
final RegExp _hidden = RegExp('[\u200b\u200e\u200f\u061c\u2028\u2029\u202a-\u202e\u2060\u2066-\u2069\ufeff]');

String plainText(String text) => text.replaceAll(_hidden, '');
