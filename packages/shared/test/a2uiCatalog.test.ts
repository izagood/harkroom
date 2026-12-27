import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { Ajv2020 } from 'ajv/dist/2020.js';
import {
  a2uiSurfaceBox,
  A2UI_SURFACE_WIDTH_MIN,
  A2UI_SURFACE_WIDTH_MAX,
  A2UI_SURFACE_HEIGHT_MIN,
  A2UI_SURFACE_HEIGHT_MAX,
  A2UI_AGENT_COMPONENTS,
  A2UI_DIVIDER_AXIS,
  A2UI_IMAGE_CONTENT_TYPES,
  A2UI_IMAGE_FIT,
  A2UI_IMAGE_SIZES,
  A2UI_IMAGE_VARIANT,
  a2uiChildIds,
  a2uiImageAttachmentIds,
  a2uiMediaAttachmentRefs,
  A2UI_GRANT_KINDS,
  A2UI_GRANT_ROUTES,
  A2UI_PRESS_ROUTES,
  A2UI_ROOT_ID,
  A2UI_ROW_ALIGN,
  A2UI_ROW_GAP,
  A2UI_ROW_JUSTIFY,
  A2UI_ROW_MIN_WIDTHS,
  layoutA2uiRow,
  type A2uiRowItem,
  type A2uiRowJustify,
  A2UI_TIERS,
  A2UI_TIER_NAMES,
  A2UI_UI_MAX_BYTES,
  A2UI_TEXT_FIELD_VARIANTS,
  A2UI_FUNCTION_NAMES,
  A2UI_INPUT_COMPONENTS,
  A2UI_BINDING_PATH_RE,
  a2uiDateTimeFormat,
  checkDataModel,
  formatStringSlotsOk,
  HARKROOM_A2UI_CATALOG_ID,
  HARKROOM_A2UI_COMPONENTS,
  checkUiSize,
  checkUiStructure,
  checkUiTier,
  pressRoute,
  type A2uiTier,
  type HarkroomUiPayload,
  parseA2uiHref,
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
// strictTuples off: v10 payload is 2 or 3 messages (the third, updateDataModel, is optional), which strict tuples forbid.
const ajv = new Ajv2020({ strict: true, strictTuples: false, allErrors: false });
ajv.addKeyword('x-harkroom-catalog');
ajv.addKeyword('x-harkroom-tiers');
const validateSchema = ajv.compile(schema);

interface TierCase extends UiCase {
  tier: A2uiTier;
}
const tierTable = JSON.parse(readFileSync(join(A2UI_DIR, 'tier-cases.json'), 'utf8')) as {
  catalogId: string;
  cases: TierCase[];
};
const pressTable = JSON.parse(readFileSync(join(A2UI_DIR, 'press-routes.json'), 'utf8')) as {
  origins: string[];
  routes: { origin: string; component: string; route: string }[];
  grantRoutes: { grant: string; route: string }[];
  cases: { origin: string; component: string; route: string | null }[];
};

/** 크기 → 층 → 스키마 → 구조. cases.json 은 언제나 에이전트 입구(agent 층)다. */
function judge(ui: unknown, tier: A2uiTier = 'agent'): { valid: true } | { valid: false; code: string } {
  const size = checkUiSize(ui);
  if (!size.ok) return { valid: false, code: size.code };
  const t = checkUiTier(ui, tier);
  if (!t.ok) return { valid: false, code: t.code };
  if (!validateSchema(ui)) return { valid: false, code: 'schema' };
  const r = checkUiStructure(ui as HarkroomUiPayload, tier);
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
        'unsupported',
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
        'bad_link',
        'bad_binding',
        'bad_function',
        'bad_data_model',
        'bad_input',
        'unbound_context',
        'too_many_inputs',
        'too_many_regex',
      ].sort(),
    );
  });

  it('agent-tier valid samples use exactly the agent components; server-tier samples cover the rest', () => {
    const used = (cs: UiCase[]) => {
      const out = new Set<string>();
      for (const c of cs.filter((x) => x.valid)) {
        const [, update] = c.ui as HarkroomUiPayload;
        for (const comp of update.updateComponents.components) out.add(comp.component);
      }
      return out;
    };
    expect([...used(table.cases)].sort()).toEqual([...A2UI_AGENT_COMPONENTS].sort());
    const all = new Set([...used(table.cases), ...used(tierTable.cases)]);
    expect([...all].sort()).toEqual([...HARKROOM_A2UI_COMPONENTS].sort());
  });
});

describe('a2ui tiers — security B1 (agent entrance is an allowlist)', () => {
  const serverOnly = HARKROOM_A2UI_COMPONENTS.filter((n) => !(A2UI_AGENT_COMPONENTS as readonly string[]).includes(n));

  it('the agent tier is the six v2 components plus v5 Checklist, v6 Row, v7 Divider·Card, v8 Image the v9 basic-catalog six and the v10 inputs, pinned (growing it is a security decision)', () => {
    expect([...A2UI_AGENT_COMPONENTS]).toEqual([
      'Column',
      'Text',
      'Table',
      'Stat',
      'Button',
      'ChoicePicker',
      'Checklist',
      'Row',
      'Divider',
      'Card',
      'Image',
      'List',
      'Tabs',
      'Modal',
      'Icon',
      'Video',
      'AudioPlayer',
      'CheckBox',
      'TextField',
      'DateTimeInput',
      'Slider',
    ]);
    expect(serverOnly).toEqual(['BundleRow', 'ScopeList', 'GrantButton', 'AccountSelect']);
  });

  it('tiers in the code and in the schema are the same allowlists, and every tier name is known', () => {
    const t = schema['x-harkroom-tiers'];
    expect(Object.keys(t).filter((k) => k !== 'description').sort()).toEqual([...A2UI_TIER_NAMES].sort());
    for (const name of A2UI_TIER_NAMES) {
      expect(t[name], name).toEqual([...A2UI_TIERS[name]]);
      for (const comp of A2UI_TIERS[name]) expect(HARKROOM_A2UI_COMPONENTS, `${name}.${comp}`).toContain(comp);
    }
  });

  it.each(serverOnly.map((n) => [n] as const))('agent entrance × %s → unsupported (cases.json)', (name) => {
    const c = table.cases.find((x) => x.name === `agent-refuses-${name.toLowerCase()}`);
    expect(c, name).toBeDefined();
    expect(c?.code).toBe('unsupported');
    // 스키마만으로는 통과한다 — 층 검사가 빠지면 이 시험이 빨개진다.
    expect(validateSchema(c?.ui), name).toBe(true);
    expect(judge(c?.ui)).toEqual({ valid: false, code: 'unsupported' });
  });

  it('tier is checked before the schema: a malformed GrantButton at the agent entrance is unsupported', () => {
    const c = table.cases.find((x) => x.name === 'agent-refuses-grantbutton-before-schema');
    expect(validateSchema(c?.ui)).toBe(false);
    expect(judge(c?.ui)).toEqual({ valid: false, code: 'unsupported' });
  });

  it('checkUiTier never throws on shapes the schema would refuse', () => {
    for (const v of [null, 1, 'x', [], [{}], [{}, null], [{}, { updateComponents: { components: [null, 1, { component: 7 }] } }]]) {
      expect(checkUiTier(v, 'agent')).toEqual({ ok: true });
    }
  });
});

describe('a2ui tiers — tier-cases.json (server-built trees)', () => {
  it('catalog id matches', () => {
    expect(tierTable.catalogId).toBe(HARKROOM_A2UI_CATALOG_ID);
  });

  it.each(tierTable.cases.map((c) => [`${c.tier} ${c.name}`, c] as const))('%s', (_n, c) => {
    const got = judge(c.ui, c.tier);
    if (c.valid) expect(got, `${c.note}: ${JSON.stringify(validateSchema.errors)}`).toEqual({ valid: true });
    else expect(got).toEqual({ valid: false, code: c.code });
  });

  it('every valid server tree is refused at the agent entrance (it can never be posted by an agent)', () => {
    for (const c of tierTable.cases.filter((x) => x.valid && x.name !== 'choice-plan-start')) {
      // v10: TextField is in the agent tier, so a tree whose only server-form piece is the ask TextField (no value
      // binding) is refused by the structure check instead (bad_binding).
      const comps = (c.ui as HarkroomUiPayload)[1].updateComponents.components;
      const outside = comps.some((x) => !(A2UI_AGENT_COMPONENTS as readonly string[]).includes(x.component));
      // An option label over the agent cap (40) is refused by the agent-tier schema rule before the structure check.
      const longOption = c.name === 'choice-option-label-200';
      expect(judge(c.ui, 'agent'), c.name).toEqual({
        valid: false,
        code: outside ? 'unsupported' : longOption ? 'schema' : 'bad_binding',
      });
    }
  });

  it('`grant` is a literal enum only: id, URL, path, template and object values are refused (B2)', () => {
    expect(schema.$defs.grantKind.enum).toEqual([...A2UI_GRANT_KINDS]);
    expect(Object.keys(schema.$defs.GrantButton.properties).sort()).toEqual(['component', 'grant', 'id']);
    for (const n of ['record-id', 'uuid', 'url', 'path', 'template', 'mustache', 'object', 'record-ref', 'action']) {
      const c = tierTable.cases.find((x) => x.name === `grant-refuses-${n}`);
      expect(c, n).toBeDefined();
      expect(judge(c?.ui, 'server_grant'), n).toEqual({ valid: false, code: 'schema' });
    }
  });

  it('case names are unique', () => {
    const names = tierTable.cases.map((c) => c.name);
    expect(new Set(names).size).toBe(names.length);
  });
});

describe('a2ui press routes — security B5① (closed table keyed by origin × component)', () => {
  it('the code table is the shared file, row for row', () => {
    expect(A2UI_PRESS_ROUTES).toEqual(pressTable.routes);
    expect(pressTable.origins).toEqual([...A2UI_TIER_NAMES]);
    expect(Object.entries(A2UI_GRANT_ROUTES).map(([grant, route]) => ({ grant, route }))).toEqual(pressTable.grantRoutes);
    expect(pressTable.grantRoutes.map((g) => g.grant)).toEqual([...A2UI_GRANT_KINDS]);
  });

  it.each(pressTable.cases.map((c) => [`${c.origin}×${c.component}`, c] as const))('%s', (_n, c) => {
    expect(pressRoute(c.origin, c.component)).toBe(c.route);
  });

  it('cases cover every listed route and at least one unknown pair per origin', () => {
    for (const r of pressTable.routes) {
      expect(pressTable.cases).toContainEqual(r);
    }
    for (const o of pressTable.origins) {
      expect(pressTable.cases.some((c) => c.origin === o && c.route === null), o).toBe(true);
    }
  });

  it('each pair is unique and every routed component is allowed in its origin tier', () => {
    const keys = A2UI_PRESS_ROUTES.map((r) => `${r.origin}|${r.component}`);
    expect(new Set(keys).size).toBe(keys.length);
    for (const r of A2UI_PRESS_ROUTES) expect(A2UI_TIERS[r.origin], `${r.origin}.${r.component}`).toContain(r.component);
  });

  it('ChoicePicker has two meanings, so the component name alone never decides the route', () => {
    expect(pressRoute('agent', 'ChoicePicker')).toBe('ui_action');
    expect(pressRoute('server_choice', 'ChoicePicker')).toBe('ask_answer');
  });

  it('server-only components never route from an agent origin; ui_action is reachable only from agent', () => {
    for (const n of ['TextField', 'BundleRow', 'ScopeList', 'GrantButton', 'AccountSelect']) {
      expect(pressRoute('agent', n), n).toBeNull();
    }
    expect(A2UI_PRESS_ROUTES.filter((r) => r.route === 'ui_action').every((r) => r.origin === 'agent')).toBe(true);
    expect(A2UI_PRESS_ROUTES.filter((r) => r.route === 'grant_decision').every((r) => r.origin === 'server_grant')).toBe(true);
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
    for (const name of ['Button', 'ChoicePicker', 'TextField', 'BundleRow', 'ScopeList', 'GrantButton', 'AccountSelect', 'Checklist']) {
      const keys = Object.keys(schema.$defs[name].properties).sort();
      expect(schema.$defs[name].additionalProperties, name).toBe(false);
      // v10 opens exactly these: Button `action` (openUrl link form) and `checks`, TextField `variant` and `checks`.
      const opened: Record<string, string[]> = { Button: ['action', 'checks'], TextField: ['variant', 'checks'] };
      for (const banned of ['action', 'functionCall', 'child', 'checks', 'variant', 'userMessage', 'recordRef', 'url', 'href', 'path']) {
        if (opened[name]?.includes(banned)) continue;
        expect(keys, `${name}.${banned}`).not.toContain(banned);
      }
    }
    expect(Object.keys(schema.$defs.Button.properties.action.properties)).toEqual(['functionCall']);
    expect(schema.$defs.TextField.properties.variant.enum).toEqual([...A2UI_TEXT_FIELD_VARIANTS]);
    expect(schema.$defs.actionLabel).toMatchObject({ type: 'string', minLength: 1, maxLength: 40 });
    expect(schema.$defs.actionValue.pattern).toBe('^[a-z0-9_-]{1,32}$');
    expect(schema.$defs.allowedClickers.enum).toEqual(['thread_viewers', 'requester']);
  });

  it('only Column, Row and List hold children; child references are exactly the ones a2uiChildIds walks (structure check relies on it)', () => {
    for (const name of HARKROOM_A2UI_COMPONENTS) {
      const props = schema.$defs[name].properties;
      expect('children' in props, name).toBe(name === 'Column' || name === 'Row' || name === 'List');
      expect('child' in props, name).toBe(name === 'Card');
      expect('tabs' in props, name).toBe(name === 'Tabs');
      expect('trigger' in props && 'content' in props, name).toBe(name === 'Modal');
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

describe('a2ui v4 links — parseA2uiHref', () => {
  const M = 'harkroom://message/026e8958-fdb5-4650-b80a-ba82ef9546fc';
  it('reads the three allowed targets', () => {
    expect(parseA2uiHref(M)).toEqual({ kind: 'message', href: M, messageId: '026e8958-fdb5-4650-b80a-ba82ef9546fc' });
    expect(parseA2uiHref('harkroom://plan/48ae8cda-5bd4-45a0-ad0b-22dc536f0c95/s7')).toMatchObject({ kind: 'plan', stepId: 's7' });
    expect(parseA2uiHref('https://Docs.Example.com:8443/a?b#c')).toMatchObject({ kind: 'https', host: 'docs.example.com' });
  });
  it.each([
    'javascript:alert(1)',
    'JaVaScRiPt:alert(1)',
    'data:text/html,x',
    'file:///etc/passwd',
    'http://example.com',
    'https://good.example.com@evil.example.net/',
    'https://exa mple.com',
    'https://example.com/\u202e',
    'harkroom://settings',
    'harkroom://message/not-a-uuid',
    ' https://example.com',
    '//example.com',
    42,
  ])('rejects %s', (href) => {
    expect(parseA2uiHref(href)).toBeNull();
  });
});

describe('a2ui v5 Checklist', () => {
  it('shape is pinned: closed objects, 1..20 items, item id pattern, notify enum', () => {
    const d = schema.$defs.Checklist;
    expect(d.additionalProperties).toBe(false);
    expect(Object.keys(d.properties).sort()).toEqual(['allowedClickers', 'component', 'id', 'items', 'notify', 'title', 'weight']);
    expect(d.required).toEqual(['id', 'component', 'items']);
    expect(d.properties.title).toEqual({ $ref: '#/$defs/shortText' });
    expect(d.properties.items).toMatchObject({ minItems: 1, maxItems: 20 });
    expect(d.properties.items.items.additionalProperties).toBe(false);
    expect(d.properties.items.items.properties.id.pattern).toBe('^[a-z0-9_-]{1,32}$');
    expect(d.properties.items.items.properties.label).toMatchObject({ minLength: 1, maxLength: 200 });
    expect(d.properties.notify.enum).toEqual(['none', 'all_done']);
  });

  it('is agent tier only, not an action, and has no press route', () => {
    expect(A2UI_TIERS.agent).toContain('Checklist');
    expect(A2UI_TIERS.server_choice).not.toContain('Checklist');
    expect(A2UI_TIERS.server_grant).not.toContain('Checklist');
    expect(A2UI_PRESS_ROUTES.some((r) => r.component === 'Checklist')).toBe(false);
  });
});

describe('a2ui v6 Row (A2UI v1.0 basic catalog, standard fields only)', () => {
  it('shape is the standard Row: children · justify · align (+ child-side weight), nothing else', () => {
    const d = schema.$defs.Row;
    expect(d.additionalProperties).toBe(false);
    expect(Object.keys(d.properties).sort()).toEqual(['align', 'children', 'component', 'id', 'justify', 'weight']);
    expect(d.required).toEqual(['id', 'component', 'children']);
    expect(d.properties.justify.enum).toEqual([...A2UI_ROW_JUSTIFY]);
    expect(d.properties.justify.default).toBe('start');
    expect(d.properties.align.enum).toEqual([...A2UI_ROW_ALIGN]);
    expect(d.properties.align.default).toBe('stretch');
    expect(d.properties.children).toMatchObject({ type: 'array', maxItems: 50 });
    expect(schema.$defs.weight).toMatchObject({ type: 'number', exclusiveMinimum: 0, maximum: 100 });
  });

  it('every agent-tier component takes weight; server-only components do not', () => {
    for (const name of HARKROOM_A2UI_COMPONENTS) {
      const has = schema.$defs[name].properties.weight !== undefined;
      expect(has, name).toBe((A2UI_TIERS.agent as readonly string[]).includes(name));
    }
  });

  it('is agent tier only and has no press route', () => {
    expect(A2UI_TIERS.server_choice).not.toContain('Row');
    expect(A2UI_TIERS.server_grant).not.toContain('Row');
    expect(A2UI_PRESS_ROUTES.some((r) => r.component === 'Row')).toBe(false);
  });

  const rowLayout = JSON.parse(readFileSync(join(A2UI_DIR, 'cases.json'), 'utf8')).rowLayout as {
    gap: number;
    minWidths: typeof A2UI_ROW_MIN_WIDTHS;
    items: { name: string; line: number; justify: A2uiRowJustify; children: A2uiRowItem[]; lines: number[][]; widths: number[][]; xs: number[][] }[];
  };

  it('rowLayout constants match cases.json', () => {
    expect(rowLayout.gap).toBe(A2UI_ROW_GAP);
    expect(rowLayout.minWidths).toEqual(A2UI_ROW_MIN_WIDTHS);
  });

  it.each(rowLayout.items.map((c) => [c.name, c] as const))('rowLayout %s', (_n, c) => {
    const got = layoutA2uiRow(c.children, c.line, c.justify);
    expect(got.map((l) => l.items)).toEqual(c.lines);
    got.forEach((l, i) => {
      l.widths.forEach((w, k) => expect(w).toBeCloseTo(c.widths[i]?.[k] as number, 2));
      l.xs.forEach((x, k) => expect(x).toBeCloseTo(c.xs[i]?.[k] as number, 2));
      expect(l.widths.length).toBe(c.widths[i]?.length);
    });
  });
});

describe('a2ui v7 Column justify·align, Divider, Card (A2UI v1.0 basic catalog, standard fields only)', () => {
  const schema = JSON.parse(readFileSync(join(A2UI_DIR, 'catalog.schema.json'), 'utf8'));

  it('Column takes the same justify/align values and defaults as Row', () => {
    const col = schema.$defs.Column;
    expect(col.properties.justify).toEqual(schema.$defs.Row.properties.justify);
    expect(col.properties.align).toEqual(schema.$defs.Row.properties.align);
  });

  it('Divider has only the standard axis (plus weight)', () => {
    const d = schema.$defs.Divider;
    expect(Object.keys(d.properties).sort()).toEqual(['axis', 'component', 'id', 'weight']);
    expect(d.properties.axis.enum).toEqual([...A2UI_DIVIDER_AXIS]);
    expect(d.properties.axis.default).toBe('horizontal');
  });

  it('Card has exactly one child id and no title/header fields', () => {
    const d = schema.$defs.Card;
    expect(Object.keys(d.properties).sort()).toEqual(['child', 'component', 'id', 'weight']);
    expect(d.required).toEqual(['id', 'component', 'child']);
  });

  it('a2uiChildIds walks children then child', () => {
    expect(a2uiChildIds({ children: ['a', 'b'] })).toEqual(['a', 'b']);
    expect(a2uiChildIds({ child: 'c' })).toEqual(['c']);
    expect(a2uiChildIds(undefined)).toEqual([]);
  });

  it('Divider and Card are agent tier only and have no press route', () => {
    for (const n of ['Divider', 'Card']) {
      expect(A2UI_TIERS.server_choice).not.toContain(n);
      expect(A2UI_TIERS.server_grant).not.toContain(n);
      expect(A2UI_PRESS_ROUTES.some((r) => r.component === n)).toBe(false);
    }
  });
});

describe('a2ui v8 Image (A2UI v1.0 basic catalog Image, attachment id instead of url)', () => {
  const schema = JSON.parse(readFileSync(join(A2UI_DIR, 'catalog.schema.json'), 'utf8'));
  const sizes = JSON.parse(readFileSync(join(A2UI_DIR, 'cases.json'), 'utf8')).imageSizes as Record<string, unknown>;

  it('has the standard fields with attachmentId in place of url, and description required', () => {
    const d = schema.$defs.Image;
    expect(Object.keys(d.properties).sort()).toEqual(['attachmentId', 'component', 'description', 'fit', 'id', 'variant', 'weight']);
    expect(d.additionalProperties).toBe(false);
    expect(d.required).toEqual(['id', 'component', 'attachmentId', 'description']);
    expect(d.properties.fit.enum).toEqual([...A2UI_IMAGE_FIT]);
    expect(d.properties.fit.default).toBe('fill');
    expect(d.properties.variant.enum).toEqual([...A2UI_IMAGE_VARIANT]);
    expect(d.properties.variant.default).toBe('mediumFeature');
  });

  it('no field can carry a URL: attachmentId is a lowercase uuid only', () => {
    const re = new RegExp(schema.$defs.Image.properties.attachmentId.pattern);
    expect(re.test('3f2a9c1e-5b7d-4e8f-a1b2-c3d4e5f60718')).toBe(true);
    for (const bad of ['https://example.com/a.png', 'data:image/png;base64,AAAA', '//example.com/a.png', '3F2A9C1E-5B7D-4E8F-A1B2-C3D4E5F60718', '']) {
      expect(re.test(bad), bad).toBe(false);
    }
  });

  it('box sizes are the shared table, every variant has a fixed height', () => {
    const { _comment: _c, ...rest } = sizes;
    expect(rest).toEqual(JSON.parse(JSON.stringify(A2UI_IMAGE_SIZES)));
    expect(Object.keys(A2UI_IMAGE_SIZES)).toEqual([...A2UI_IMAGE_VARIANT]);
    for (const v of A2UI_IMAGE_VARIANT) expect(A2UI_IMAGE_SIZES[v].height).toBeGreaterThan(0);
  });

  it('svg is not an accepted image type', () => {
    expect([...A2UI_IMAGE_CONTENT_TYPES]).toEqual(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);
  });

  it('a2uiImageAttachmentIds lists every Image reference in order', () => {
    expect(
      a2uiImageAttachmentIds([
        { id: 'root', component: 'Column', children: ['a', 'b'] },
        { id: 'a', component: 'Image', attachmentId: 'x', description: 'a' },
        { id: 'b', component: 'Image', attachmentId: 'y', description: 'b' },
      ]),
    ).toEqual(['x', 'y']);
  });

  it('v9 a2uiMediaAttachmentRefs splits video, audio and poster references', () => {
    expect(
      a2uiMediaAttachmentRefs([
        { id: 'root', component: 'Column', children: ['v', 'a'] },
        { id: 'v', component: 'Video', attachmentId: 'v1', posterAttachmentId: 'p1' },
        { id: 'a', component: 'AudioPlayer', attachmentId: 'a1' },
      ]),
    ).toEqual({ video: ['v1'], audio: ['a1'], poster: ['p1'] });
  });

  it('v9 a2uiChildIds walks List children, Tabs tab children and Modal trigger/content', () => {
    expect(a2uiChildIds({ children: ['a', 'b'] })).toEqual(['a', 'b']);
    expect(a2uiChildIds({ tabs: [{ title: 'A', child: 'x' }, { title: 'B', child: 'y' }] })).toEqual(['x', 'y']);
    expect(a2uiChildIds({ trigger: 't', content: 'c' })).toEqual(['t', 'c']);
  });

  it('v9 components are agent tier only and have no press route', () => {
    for (const name of ['List', 'Tabs', 'Modal', 'Icon', 'Video', 'AudioPlayer'] as const) {
      expect(A2UI_TIERS.server_choice).not.toContain(name);
      expect(A2UI_TIERS.server_grant).not.toContain(name);
      expect(A2UI_PRESS_ROUTES.some((r) => r.component === name)).toBe(false);
    }
  });

  it('Image is agent tier only and has no press route', () => {
    expect(A2UI_TIERS.server_choice).not.toContain('Image');
    expect(A2UI_TIERS.server_grant).not.toContain('Image');
    expect(A2UI_PRESS_ROUTES.some((r) => r.component === 'Image')).toBe(false);
  });
});

describe('a2ui catalog v10 — inputs, bindings, functions', () => {
  it('14 functions, 4 inputs, all inputs in the agent tier', () => {
    expect(A2UI_FUNCTION_NAMES).toHaveLength(14);
    for (const n of A2UI_INPUT_COMPONENTS) expect(A2UI_AGENT_COMPONENTS as readonly string[]).toContain(n);
  });

  it('binding path rule', () => {
    for (const ok of ['/a', '/form/note', '/a/b/c/d', '/A_b-9']) expect(A2UI_BINDING_PATH_RE.test(ok), ok).toBe(true);
    for (const bad of ['', '/', 'a', '/a/', '/a/b/c/d/e', '/a~1b', '/a b', `/${'x'.repeat(33)}`]) expect(A2UI_BINDING_PATH_RE.test(bad), bad).toBe(false);
  });

  it('formatString slots are ${/path} only', () => {
    expect(formatStringSlotsOk('n = ${/form/n}, m = ${/m}')).toBe(true);
    expect(formatStringSlotsOk('no slots')).toBe(true);
    expect(formatStringSlotsOk('${1+1}')).toBe(false);
    expect(formatStringSlotsOk('${/a')).toBe(false);
  });

  it('DateTimeInput formats follow the enable flags', () => {
    expect(a2uiDateTimeFormat(true, false)?.test('2026-02-28')).toBe(true);
    expect(a2uiDateTimeFormat(false, true)?.test('23:59')).toBe(true);
    expect(a2uiDateTimeFormat(false, true)?.test('24:00')).toBe(false);
    expect(a2uiDateTimeFormat(true, true)?.test('2026-02-28T09:30')).toBe(true);
    expect(a2uiDateTimeFormat(false, false)).toBeNull();
  });

  it('data model: objects only, depth 4, finite numbers', () => {
    expect(checkDataModel({ a: { b: { c: { d: 1 } } } })).toBe(true);
    expect(checkDataModel({ a: { b: { c: { d: { e: 1 } } } } })).toBe(false);
    expect(checkDataModel({ a: Number.POSITIVE_INFINITY })).toBe(false);
    expect(checkDataModel([])).toBe(false);
  });
});

describe('a2ui v11 picture box size (createSurface width/height)', () => {
  const schema = JSON.parse(readFileSync(join(A2UI_DIR, 'catalog.schema.json'), 'utf8'));
  const table = JSON.parse(readFileSync(join(A2UI_DIR, 'cases.json'), 'utf8')).surfaceSize as {
    rows: Array<{
      width: number | null;
      height: number | null;
      column: number;
      screen: number;
      desktop: { width: number | null; height: number | null };
      phone: { width: number; height: number | null };
    }>;
  };

  it('schema ranges are the shared constants', () => {
    const p = schema.$defs.createSurfaceMessage.properties.createSurface.properties;
    expect(Object.keys(p).sort()).toEqual(['catalogId', 'height', 'surfaceId', 'width']);
    expect([p.width.type, p.width.minimum, p.width.maximum]).toEqual(['integer', A2UI_SURFACE_WIDTH_MIN, A2UI_SURFACE_WIDTH_MAX]);
    expect([p.height.type, p.height.minimum, p.height.maximum]).toEqual(['integer', A2UI_SURFACE_HEIGHT_MIN, A2UI_SURFACE_HEIGHT_MAX]);
  });

  it.each(table.rows.map((r, i) => [i, r] as const))('surfaceSize row %i', (_i, r) => {
    const hint = { width: r.width, height: r.height };
    expect(a2uiSurfaceBox(hint, r.column)).toEqual(r.desktop);
    const phone = a2uiSurfaceBox(hint, r.column, r.screen);
    // 폰의 기본 폭은 칸 폭이다.
    expect(phone.width ?? r.column).toBe(r.phone.width);
    if (r.phone.height === null) expect(phone.height).toBeNull();
    else expect(phone.height).toBeCloseTo(r.phone.height, 6);
  });
});
