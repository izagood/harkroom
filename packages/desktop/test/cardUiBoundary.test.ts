import { describe, expect, it } from 'vitest';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import ts from 'typescript';

/**
 * **A2UI 카드 틀(`CardUi`)은 `A2uiView` 입구로만 그린다** — 카드 통합 P4(security n1)의 회귀선.
 *
 * `CardUi` 는 `origin` 을 인자로 받는다. 화면이 이것을 바로 부르면 층(tier)을 데이터가 온 자리가 아닌
 * 곳에서 정하는 길이 다시 열린다. 입구 `A2uiView` 는 agent 층에 트리를 받지 않고, 서버 층은
 * `serverCardUi()` 가 판정한 값만 받는다. TS 에는 모듈 밖 비공개가 없어서(시험은 이 틀을 바로 그려야 한다)
 * `src/` 안의 가져오기를 구문 트리로 센다. 시험(`test/`)은 대상이 아니다.
 */
const SRC = resolve(__dirname, '../src');
const ALLOWED = new Set(['components/A2uiView.tsx', 'components/CardUi.tsx']);

function walk(dir: string): string[] {
  return readdirSync(dir).flatMap((n) => {
    const p = join(dir, n);
    return statSync(p).isDirectory() ? walk(p) : /\.(ts|tsx)$/.test(n) ? [p] : [];
  });
}

/** 이 파일이 CardUi 모듈에서 `CardUi` 값을 가져오는가(타입·다른 이름은 빼고). */
function importsCardUi(file: string): boolean {
  const src = ts.createSourceFile(file, readFileSync(file, 'utf8'), ts.ScriptTarget.Latest, true);
  let hit = false;
  src.forEachChild((n) => {
    if (!ts.isImportDeclaration(n) && !ts.isExportDeclaration(n)) return;
    const spec = n.moduleSpecifier;
    if (!spec || !ts.isStringLiteral(spec) || !/(^|\/)CardUi$/.test(spec.text)) return;
    const clause = ts.isImportDeclaration(n) ? n.importClause?.namedBindings : n.exportClause;
    if (!clause) { hit = true; return; } // import * / export *
    if (ts.isNamespaceImport(clause) || ts.isNamespaceExport(clause)) { hit = true; return; }
    for (const el of clause.elements) {
      if ((el.propertyName ?? el.name).text === 'CardUi') hit = true;
    }
  });
  return hit;
}

describe('CardUi 경계', () => {
  it('src/ 에서 CardUi 를 가져오는 곳은 A2uiView.tsx 하나뿐', () => {
    const users = walk(SRC)
      .filter(importsCardUi)
      .map((f) => relative(SRC, f).split('\\').join('/'))
      .filter((f) => !ALLOWED.has(f));
    expect(users).toEqual([]);
  });

  it('입구는 실제로 CardUi 를 가져온다(이 시험이 빈 검사가 아님)', () => {
    expect(importsCardUi(join(SRC, 'components/A2uiView.tsx'))).toBe(true);
  });
});
