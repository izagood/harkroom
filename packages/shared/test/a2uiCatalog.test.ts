import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { Ajv2020 } from 'ajv/dist/2020.js';
import {
  A2UI_ROOT_ID,
  A2UI_UI_MAX_BYTES,
  HARKROOM_A2UI_CATALOG_ID,
  HARKROOM_A2UI_COMPONENTS,
  checkUiSize,
  checkUiStructure,
  type HarkroomUiPayload,
} from '../src/a2ui.js';
import { FEATURE_CATALOG } from '../src/featureCatalog.js';

/**
 * 메시지 `ui` 칸의 계약(카탈로그 v1). 스키마·구조 규칙·견본 표가 서로 맞는지 본다.
 *
 * 표(`a2ui/cases.json`)는 서버(Rust) 검증과 두 렌더러(React·Flutter)가 **같은 파일**을 읽는다.
 * 여기가 원본이다 — 규칙을 일부러 바꿨으면 표를 같이 고치고, 그러면 다른 쪽 시험이 빨개져서
 * 포팅을 안 고친 것이 CI 에 먼저 보인다.
 */
const A2UI_DIR = join(import.meta.dirname, '../a2ui');
const schema = JSON.parse(readFileSync(join(A2UI_DIR, 'catalog.schema.json'), 'utf8'));

interface UiCase {
  name: string;
  note: string;
  valid: boolean;
  code?: string;
  ui: unknown;
}
const table = JSON.parse(readFileSync(join(A2UI_DIR, 'cases.json'), 'utf8')) as {
  catalogId: string;
  cases: UiCase[];
};

// strict: 스키마에 오타(모르는 키워드)가 있으면 컴파일에서 죽는다 — 조용히 무시되는 규칙을 막는다.
const ajv = new Ajv2020({ strict: true, allErrors: false });
ajv.addKeyword('x-harkroom-catalog');
const validateSchema = ajv.compile(schema);

function judge(ui: unknown): { valid: true } | { valid: false; code: string } {
  const size = checkUiSize(ui);
  if (!size.ok) return { valid: false, code: size.code };
  if (!validateSchema(ui)) return { valid: false, code: 'schema' };
  const r = checkUiStructure(ui as HarkroomUiPayload);
  return r.ok ? { valid: true } : { valid: false, code: r.code };
}

describe('a2ui catalog v1 — cases.json', () => {
  it.each(table.cases.map((c) => [c.name, c] as const))('%s', (_name, c) => {
    const got = judge(c.ui);
    if (c.valid) {
      expect(got, `${c.note}: ${JSON.stringify(validateSchema.errors)}`).toEqual({ valid: true });
    } else {
      expect(got).toEqual({ valid: false, code: c.code });
    }
  });

  it('case names are unique (other implementations key on them)', () => {
    const names = table.cases.map((c) => c.name);
    expect(new Set(names).size).toBe(names.length);
  });

  it('every rejection code in the table is one the checker can return, and each is exercised', () => {
    const codes = new Set(table.cases.filter((c) => !c.valid).map((c) => c.code));
    expect([...codes].sort()).toEqual(
      [
        'too_large',
        'schema',
        'surface_mismatch',
        'duplicate_id',
        'no_root',
        'unknown_child',
        'shared_child',
        'root_is_child',
        'unreachable',
        'too_deep',
        'table_row_width',
        'too_many_actions',
        'label_chars',
        'duplicate_option',
      ].sort(),
    );
  });

  it('every catalog component appears in at least one valid sample', () => {
    const used = new Set<string>();
    for (const c of table.cases.filter((x) => x.valid)) {
      const [, update] = c.ui as HarkroomUiPayload;
      for (const comp of update.updateComponents.components) used.add(comp.component);
    }
    expect([...used].sort()).toEqual([...HARKROOM_A2UI_COMPONENTS].sort());
  });
});

describe('a2ui catalog v1 — the three pieces agree', () => {
  it('catalog id is the same in the code, the schema and the table', () => {
    expect(schema['x-harkroom-catalog'].catalogId).toBe(HARKROOM_A2UI_CATALOG_ID);
    expect(schema.$defs.createSurfaceMessage.properties.createSurface.properties.catalogId.const).toBe(
      HARKROOM_A2UI_CATALOG_ID,
    );
    expect(table.catalogId).toBe(HARKROOM_A2UI_CATALOG_ID);
  });

  it('component list is the same in the code and the schema', () => {
    const list = [...HARKROOM_A2UI_COMPONENTS].sort();
    expect([...schema['x-harkroom-catalog'].components].sort()).toEqual(list);
    expect([...schema.$defs.component.properties.component.enum].sort()).toEqual(list);
    for (const name of list) expect(schema.$defs[name], name).toBeDefined();
  });

  it('pressable components carry no action, functionCall, child or binding keys (R5 security 4·7)', () => {
    for (const name of ['Button', 'ChoicePicker']) {
      const keys = Object.keys(schema.$defs[name].properties).sort();
      expect(schema.$defs[name].additionalProperties, name).toBe(false);
      for (const banned of ['action', 'functionCall', 'child', 'checks', 'variant', 'userMessage']) {
        expect(keys, `${name}.${banned}`).not.toContain(banned);
      }
    }
    expect(schema.$defs.actionLabel).toMatchObject({ type: 'string', minLength: 1, maxLength: 40 });
    expect(schema.$defs.actionValue.pattern).toBe('^[a-z0-9_-]{1,32}$');
    expect(schema.$defs.allowedClickers.enum).toEqual(['thread_viewers', 'requester']);
  });

  it('only Column can hold children (structure check relies on it)', () => {
    for (const name of HARKROOM_A2UI_COMPONENTS) {
      const hasChildren = 'children' in schema.$defs[name].properties;
      expect(hasChildren, name).toBe(name === 'Column');
    }
  });

  it('too-large is rejected only by the byte cap (schema and structure alone would accept it)', () => {
    const c = table.cases.find((x) => x.name === 'too-large');
    expect(c?.code).toBe('too_large');
    expect(validateSchema(c?.ui)).toBe(true);
    expect(checkUiStructure(c?.ui as HarkroomUiPayload)).toEqual({ ok: true });
    expect(new TextEncoder().encode(JSON.stringify(c?.ui)).length).toBeGreaterThan(A2UI_UI_MAX_BYTES);
  });

  it('root id is the A2UI default', () => {
    expect(A2UI_ROOT_ID).toBe('root');
  });
});

/**
 * 러너 지시문(「쓸 수 있는 기능」의 `ui` 항목)에 실린 예시가 계약을 지난다 — 에이전트는 그 예시를 그대로 본떠 쓴다.
 * 지시문 정본은 Rust 러너(`prompt_system.rs`)와 그 골든이다. 이 파일의 표(featureCatalog.ts)·골든·예시가 같은지 같이 본다.
 */
describe('runner instruction ui example', () => {
  const entry = FEATURE_CATALOG.find((e) => e.id === 'ui');
  const golden = JSON.parse(
    readFileSync(
      join(import.meta.dirname, '../../../crates/harkroom-runner/tests/prompt_system_features_golden.json'),
      'utf8',
    ),
  ) as { catalog: { id: string; lines: string[] }[] };

  it('the ui entry exists and matches the runner golden', () => {
    expect(entry).toBeDefined();
    expect(golden.catalog.find((e) => e.id === 'ui')?.lines).toEqual(entry?.lines);
  });

  it('the example payload passes size, schema and structure', () => {
    const line = entry?.lines.find((l) => l.includes('예: `')) ?? '';
    const example = JSON.parse(line.slice(line.indexOf('예: `') + 4, line.lastIndexOf('`')));
    expect(judge(example)).toEqual({ valid: true });
    expect(example[0].createSurface.catalogId).toBe(HARKROOM_A2UI_CATALOG_ID);
  });
});
