// 화면 개편 2차 견주기의 권고 — 답글 수·굵은 글씨·지운 에이전트.
import { describe, expect, it } from 'vitest';
import { countsInReplyTotal, splitCode } from '@harkroom/shared';
import { parseBlocks, type Inline } from '../src/lib/markdown';

const spans = (body: string): Inline[] => parseBlocks(splitCode(body)).flatMap((b) => ('spans' in b ? b.spans : []));
const strong = (body: string): string => spans(body).map((s) => (s.kind === 'code' ? (s.strong ? s.code : '') : s.strong ? s.text : '')).join('');
const shown = (body: string): string => spans(body).map((s) => (s.kind === 'code' ? s.code : s.text)).join('');

describe('답글 수 — 서버와 같은 기준', () => {
  it('작업 로그 칸과 진행·깨움 줄은 세지 않고, 칸을 모르는 글은 센다', () => {
    expect(countsInReplyTotal({ kind: 'user', lane: 'human' })).toBe(true);
    expect(countsInReplyTotal({ kind: 'user', lane: null })).toBe(true);
    expect(countsInReplyTotal({ kind: 'user' })).toBe(true);
    expect(countsInReplyTotal({ kind: 'user', lane: 'work' })).toBe(false);
    expect(countsInReplyTotal({ kind: 'system', lane: 'work' })).toBe(false);
    expect(countsInReplyTotal({ kind: 'progress', lane: 'human' })).toBe(false);
  });
});

describe('굵은 글씨', () => {
  it('코드 글씨가 섞여도 굵다', () => {
    expect(strong('앞 **머지 `abc` 했어** 뒤')).toBe('머지 abc 했어');
    expect(shown('앞 **머지 `abc` 했어** 뒤')).toBe('앞 머지 abc 했어 뒤');
    expect(strong('**`abc`**')).toBe('abc');
    expect(strong('- **항목 `x`:** 뒤')).toBe('');
    expect(JSON.stringify(parseBlocks(splitCode('- **항목 `x`:** 뒤')))).toContain('"code":"x","strong":true');
  });

  it('줄이 바뀌어도 굵다 — 빈 줄은 넘지 않는다', () => {
    expect(strong('**첫 줄\n둘째 줄** 끝')).toBe('첫 줄둘째 줄');
    expect(shown('**첫 줄\n둘째 줄** 끝')).toBe('첫 줄\n둘째 줄 끝');
    expect(strong('**첫 줄\n\n둘째 줄** 끝')).toBe('');
  });

  it('짝 없는 `**` 가 다음 줄의 굵은 글씨를 삼키지 않는다', () => {
    expect(strong('2**3 은 8\n**중요** 하다')).toBe('중요');
    expect(strong('2**3 은 8\n그리고 **중요** 하다')).toBe('중요');
  });

  it('코드 안의 기호는 강조가 아니고, `*`·`_` 는 줄을 넘지 않는다', () => {
    expect(shown('`a**b` 와 `c**d`')).toBe('a**b 와 c**d');
    expect(shown('2 *3\n4* 5')).toBe('2 *3\n4* 5');
    expect(shown('\ue000 `x` \ue000')).toBe('\ue000 x \ue000');
  });

  it('코드에도 취소선·기울임이 남는다', () => {
    expect(spans('~~`rm a`~~')).toEqual([{ kind: 'code', code: 'rm a', strike: true }]);
    expect(spans('*`a`* **~~`b`~~**').filter((s) => s.kind === 'code')).toEqual([
      { kind: 'code', code: 'a', em: true }, { kind: 'code', code: 'b', strong: true, strike: true },
    ]);
  });

  it('줄마다 적은 경로의 `**` 는 서로 짝이 아니다', () => {
    for (const body of ['packages/**/a.ts\ncrates/**/b.rs', '**/a.ts\n**/b.ts', 'src/**\ntest/**']) expect(shown(body)).toBe(body);
    expect(strong('**첫 줄\nsrc/**/x 둘째** 끝')).toBe('첫 줄src/**/x 둘째');
  });
});
