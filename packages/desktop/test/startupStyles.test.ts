import { readdirSync, readFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * 새 창은 만들어질 때 메인 문서의 스타일을 **한 번만** 복제한다(`lib/appWindows::adoptStyles`). 그래서 늦게 받는
 * 스타일시트는 그 전에 뗀 창에 영영 없다 — `xterm.css` 를 터미널을 처음 열 때 받던 동안, 메인에서 터미널을 연 적
 * 없이 뗀 창의 터미널은 글자 캔버스가 칸 밖으로 밀려나 검은 칸으로 보였다.
 *
 * jsdom 은 배치도 CSS 청크도 모르므로 소스로 잰다: 스타일시트는 시작 파일(`main.tsx`)만 싣는다.
 */
const SRC = resolve(process.cwd(), 'src');
const ENTRY = 'main.tsx';

const sources = readdirSync(SRC, { recursive: true, encoding: 'utf8' })
  .filter((f) => /\.tsx?$/.test(f))
  .map((f) => ({ file: relative(SRC, join(SRC, f)), text: readFileSync(join(SRC, f), 'utf8') }));

const staticCss = (text: string): string[] =>
  [...text.matchAll(/^import\s+(?:[^'"\n]+\s+from\s+)?['"]([^'"]+\.css)(?:\?[^'"]*)?['"]/gm)].map((m) => m[1]!);
const dynamicCss = (text: string): string[] =>
  [...text.matchAll(/\bimport\(\s*['"`]([^'"`]+\.css)(?:\?[^'"`]*)?['"`]\s*\)/g)].map((m) => m[1]!);

describe('스타일시트는 앱 시작 때 모두 싣는다 — 새 창은 그때 있는 것만 받는다', () => {
  it('터미널 스타일(xterm·글꼴 400·700)을 시작 파일이 싣는다', () => {
    const entry = sources.find((s) => s.file === ENTRY)!;
    expect(staticCss(entry.text)).toEqual(expect.arrayContaining([
      '@xterm/xterm/css/xterm.css',
      '@fontsource/nanum-gothic-coding/korean-400.css',
      '@fontsource/nanum-gothic-coding/korean-700.css',
    ]));
  });

  it('시작 파일 밖에서는 스타일시트를 싣지 않는다 — 늦게 받는 조각이 되면 먼저 뗀 창에 빠진다', () => {
    const late = sources.flatMap(({ file, text }) => [
      ...dynamicCss(text).map((css) => `${file}: ${css}`),
      ...(file === ENTRY ? [] : staticCss(text).map((css) => `${file}: ${css}`)),
    ]);
    expect(late).toEqual([]);
  });
});
