import { describe, it, expect } from 'vitest';
import { readdirSync } from 'node:fs';
import { join, relative, sep } from 'node:path';

const DOCS = join(import.meta.dirname, '../../../docs');

/**
 * 공개 `docs/` 에 두는 파일 전부. 설치·운영·기여에 필요하고 지금 동작을 적은 글만 둔다.
 * 새 문서는 아래 실패 문구의 것을 확인한 뒤 여기 한 줄을 더해야 들어온다 — 그래서 리뷰에 그대로 드러난다.
 */
const ALLOWED = [
  'README.md',
  'agent-api.md',
  'agent-merge.md',
  'design.md',
  'memory-cleanup.md',
  'migrations.md',
  'operations.md',
  'work-model.md',
];

const HOW_TO_ADD = [
  'docs/ 의 파일이 허용 목록과 다르다.',
  '새 문서를 넣으려면 먼저 확인한다:',
  '1. 설치·운영·기여에 필요하고, 계획이 아니라 지금 동작을 적은 글인가. 계획서·설계 초안·조사 기록은 여기 두지 않는다.',
  '2. 실제 이메일·사람 이름·기기 경로·내부 주소·토큰·사고 경위가 없는가.',
  '3. 아직 고치지 않은 보안 문제를 드러내지 않는가(SECURITY.md 의 절차를 따른다).',
  '모두 맞으면 docsAllowlist.test.ts 의 ALLOWED 와 docs/README.md 의 목차에 한 줄씩 더한다.',
  '문서를 지웠으면 두 곳에서 그 줄을 뺀다.',
].join('\n');

/** 폴더 안의 파일을 하위 폴더까지 모은다. `.DS_Store` 같은 점 파일도 커밋되면 걸려야 하지만, 기기가 만드는 그 이름 하나는 뺀다. */
function filesIn(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const full = join(dir, e.name);
    if (e.isDirectory()) return filesIn(full);
    return e.name === '.DS_Store' ? [] : [relative(DOCS, full).split(sep).join('/')];
  });
}

describe('공개 docs/ 허용 목록', () => {
  it('허용한 파일만 있고, 허용한 파일은 모두 있다', () => {
    expect(filesIn(DOCS).sort(), HOW_TO_ADD).toEqual([...ALLOWED].sort());
  });
});
