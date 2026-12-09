import { Component, Fragment, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { z } from 'zod';
import { Catalog, MessageProcessor, type SurfaceModel } from '@a2ui/web_core';
import { componentId } from '@a2ui/web_core/v1_0';
import {
  A2uiSurface,
  createComponentImplementation,
  type ReactCatalogComponent,
} from '@a2ui/react';
import { Ajv2020 } from 'ajv/dist/2020.js';
import catalogSchema from '@harkroom/shared/a2ui/catalog.schema.json';
import {
  A2UI_ROOT_ID,
  HARKROOM_A2UI_CATALOG_ID,
  checkUiSize,
  checkUiStructure,
  checkUiTier,
  parseA2uiHref,
  type A2uiComponent,
  type A2uiHref,
  type A2uiTier,
  type HarkroomUiPayload,
} from '@harkroom/shared/a2ui';
import { useT } from '../i18n/useT';
import { getExternalOpener } from '../lib/openExternal';
import { savePlanOpen } from '../lib/threadPlan';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { openPlanStep } from './PlanRefChip';
import { A2uiChecklist, ChecklistHost, type ChecklistDeps } from './A2uiChecklist';
import { A2uiRowBox, InRowCell, rowIsEmpty, useInRowCell, type RowNodeLike } from './A2uiRow';
import { A2uiImage } from './A2uiImage';
import { A2uiAudio, A2uiAuthor, A2uiIcon, A2uiListBox, A2uiModalBox, A2uiTabsBox, A2uiVideo } from './A2uiV9';
import { useWindowView, type WindowView } from '../state/windowView';

/**
 * 메시지 `ui`(A2UI v1.0, harkroom 카탈로그 v1: Column·Text·Table·Stat, v4 링크: Text spans·표 링크 칸)를 본문 아래에 그린다.
 *
 * 서버가 저장할 때 본 값이라도 **다시 본다**(크기 → 스키마 → 구조, `a2ui.ts` 와 같은 순서). 하나라도
 * 어긋나거나 그리다 던지면 그림 자리는 점선 한 줄(거절 상자)이 된다 — 일부만 그리지 않고, 원문 JSON 도,
 * 빨간색도 보이지 않는다. 글은 전부 React 텍스트 노드로만 넣는다(HTML·마크다운 해석 없음).
 * id 는 `Map` 으로만 찾는다 — `__proto__` 같은 id 가 객체 원형을 건드리지 않게.
 *
 * 그리는 것은 `@a2ui/react@0.16.1` 이다: harkroom 카탈로그(Column·Text·Table·Stat)를 `@a2ui/web_core` 의 `Catalog` 로
 * 등록하고 `MessageProcessor` 가 만든 surface 를 `A2uiSurface` 로 그린다. 판정은 두 겹이다 — 우리 판정(`judgeUi`,
 * 서버와 같은 cases.json 계약)이 먼저, 그다음 라이브러리 처리기의 오류·throw. 어느 쪽이 거절해도 같은 거절 상자다.
 * 이어진 Stat 묶기(시안 5)는 스키마 밖 렌더러 규칙이라 Column 이 surface 에서 자식 id 의 종류를 찾아 묶는다
 * (모바일 `a2ui_flutter` 렌더러도 같은 규칙).
 *
 * 보고 성격(P4, designer 성격별 시안 A안): 스키마는 그대로 두고 **값·앞글자로** 가른다(`shapeOf`). 숫자 지표 Stat 은
 * 타일, 글 값 Stat 은 목록 줄+배지, `☐ ` Text 는 「할 일」 상자, ✅/❌/⚠️ Text 는 결과 한 줄, 나머지는 글 그대로.
 * 이어진 같은 성격은 한 덩이, 덩이 사이 12px. 판정 표는 `cases.json` 의 `shapes`(모바일과 같은 표).
 */

// v10: 메시지 수 2~3 (prefixItems 3칸 + minItems 2) — strict 의 「튜플은 길이 고정」 규칙만 끈다(shared 시험과 같다).
const ajv = new Ajv2020({ strict: true, strictTuples: false, allErrors: false });
ajv.addKeyword('x-harkroom-catalog');
ajv.addKeyword('x-harkroom-tiers');
const validateSchema = ajv.compile(catalogSchema);

export const A2UI_TABLE_FOLD = 20;

export type UiVerdict =
  | { ok: true; byId: Map<string, A2uiComponent> }
  | { ok: false; code: string; unknownComponent?: string };

/** 그리기 전 판정. 카탈로그 밖 컴포넌트 이름은 거절 상자가 이름을 댈 수 있게 꺼내 둔다. */
export function judgeUi(ui: unknown): UiVerdict {
  const size = checkUiSize(ui);
  if (!size.ok) return { ok: false, code: size.code };
  // 메시지 `ui` 는 언제나 에이전트 층이다(security B1). 스키마는 서버 전용 컴포넌트(GrantButton 등)의 모양도 알기 때문에
  // 층 검사를 스키마 앞에 둔다 — 섞여 있으면 트리 전체가 이름을 대는 거절 상자다.
  const tier = checkUiTier(ui, 'agent');
  if (!tier.ok) return { ok: false, code: tier.code, unknownComponent: findUnknownComponent(ui) };
  if (!validateSchema(ui)) {
    return { ok: false, code: 'schema', unknownComponent: findUnknownComponent(ui) };
  }
  const payload = ui as HarkroomUiPayload;
  const r = checkUiStructure(payload);
  if (!r.ok) return { ok: false, code: r.code };
  // 계약(카탈로그 v2)은 받지만 이 앱이 아직 그리지 않는 컴포넌트(Button·ChoicePicker, R5 P4 전) — 이름을 대는 거절 상자.
  // 라이브러리는 모르는 타입을 오류 없이 넘겨 빈 자리로 그리므로(부분 그림) 여기서 먼저 막는다.
  const unsupported = findUnknownComponent(ui);
  if (unsupported !== undefined) return { ok: false, code: 'unsupported', unknownComponent: unsupported };
  const byId = new Map<string, A2uiComponent>();
  for (const c of payload[1].updateComponents.components) byId.set(c.id, c);
  return { ok: true, byId };
}

/**
 * 층을 정해 판정한다(카드 B, 플래그 뒤). 크기 → 층 → 스키마 → 구조 — `judgeUi` 와 같은 순서이고 마지막
 * 「라이브러리가 못 그리는 컴포넌트」 검사만 없다(카드 렌더러 `CardUi` 가 직접 그린다).
 */
export function judgeTree(ui: unknown, tier: A2uiTier): UiVerdict {
  if (ui === null || ui === undefined) return { ok: false, code: 'schema' };
  const size = checkUiSize(ui);
  if (!size.ok) return { ok: false, code: size.code };
  const tc = checkUiTier(ui, tier);
  if (!tc.ok) return { ok: false, code: tc.code, unknownComponent: findUnknownComponent(ui) };
  if (!validateSchema(ui)) return { ok: false, code: 'schema' };
  const payload = ui as HarkroomUiPayload;
  // v10: 입력 바인딩 규칙은 층마다 다르다(server_choice 의 답 칸 TextField 는 {path} 가 없다).
  const r = checkUiStructure(payload, tier);
  if (!r.ok) return { ok: false, code: r.code };
  const byId = new Map<string, A2uiComponent>();
  for (const c of payload[1].updateComponents.components) byId.set(c.id, c);
  return { ok: true, byId };
}

const KNOWN = new Set([
  'Column', 'Text', 'Table', 'Stat', 'Checklist', 'Row', 'Divider', 'Card', 'Image',
  // v9(R1d)
  'List', 'Tabs', 'Modal', 'Icon', 'Video', 'AudioPlayer',
]);
/**
 * 이 앱이 에이전트 그림에서 실제로 그리는 컴포넌트(누르는 Button·ChoicePicker 포함). 계약(카탈로그)이 렌더러보다 먼저
 * 늘어도(v9 List·Tabs 등) 빈 자리로 그리지 않고 이름을 대는 거절 상자로 막는 데 쓴다.
 */
export const A2UI_DESKTOP_DRAWABLE: ReadonlySet<string> = new Set([
  ...KNOWN, 'Button', 'ChoicePicker',
  // v10(R2d) 입력 4종 — CardUi 가 그린다(A2uiV10).
  'CheckBox', 'TextField', 'DateTimeInput', 'Slider',
]);
function findUnknownComponent(ui: unknown): string | undefined {
  try {
    const comps = (ui as HarkroomUiPayload)[1]?.updateComponents?.components;
    if (!Array.isArray(comps)) return undefined;
    for (const c of comps) {
      const name = (c as { component?: unknown })?.component;
      if (typeof name === 'string' && !KNOWN.has(name)) return name.slice(0, 40);
    }
  } catch {
    /* 이름을 못 찾으면 이름 없이 거절한다 */
  }
  return undefined;
}

/** 시안 9: 글은 그대로, 그림 자리에 점선 상자 한 줄. 위험 색·원문 JSON·부분 렌더 없음. */
export function RejectBox({ component, plain = false }: { component?: string; plain?: boolean }) {
  const t = useT();
  return (
    <div
      role="note"
      data-testid="a2ui-rejected"
      className="mt-2 flex w-fit max-w-[560px] items-start gap-2 rounded-row border border-dashed border-border-strong px-3 py-2 text-[0.92em] text-fg-muted"
    >
      <span aria-hidden="true" className="relative mt-0.5 h-4 w-4 flex-none rounded-[4px] border-[1.5px] border-fg-muted">
        <span className="absolute left-0.5 right-0.5 top-[6px] -rotate-45 border-t-[1.5px] border-fg-muted" />
      </span>
      <span>
        {t('message.a2ui.rejected')}
        {plain ? null : ' · '}
        {plain ? null : component !== undefined ? (
          <>
            <code className="rounded-sm bg-surface-sunken px-1 text-[0.95em] text-fg">{component}</code>
            {t('message.a2ui.unknownComponent')}
          </>
        ) : (
          t('message.a2ui.invalid')
        )}
      </span>
    </div>
  );
}

class PictureBoundary extends Component<{ children: ReactNode; fallback: ReactNode }, { failed: boolean }> {
  override state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  override componentDidCatch() {
    /* 거절 상자로 바꾼다 — 기록할 것은 없다 */
  }
  override render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}

/** zod 형태는 catalog.schema.json 의 각 컴포넌트와 같은 칸이다. 세밀한 제한(길이·개수·패턴)은 `judgeUi` 가 먼저 본다. */
const link = z.object({ text: z.string(), href: z.string() }).strict();
const span = z.object({ text: z.string(), href: z.string().optional() }).strict();
const cell = z.union([z.string(), z.number(), link]);
// v6: 표준 자식 쪽 칸 `weight` 는 에이전트 층 컴포넌트 모두가 받는다(Row 직계 자식일 때만 그림에 쓴다).
const weight = z.number().optional();
const ColumnApi = {
  name: 'Column',
  schema: z
    .object({ children: z.array(z.string()), justify: z.string().optional(), align: z.string().optional(), weight })
    .strict(),
};
// v7 표준 Divider·Card. Card 의 자식 하나(`child`)는 id 글자다.
const DividerApi = { name: 'Divider', schema: z.object({ axis: z.string().optional(), weight }).strict() };
const CardApi = { name: 'Card', schema: z.object({ child: z.string(), weight }).strict() };
// v8 Image — url 대신 첨부 id. 모양(uuid·대체 글 길이·표준 값)은 judgeUi 가 먼저 본다.
const ImageApi = {
  name: 'Image',
  schema: z
    .object({ attachmentId: z.string(), description: z.string(), fit: z.string().optional(), variant: z.string().optional(), weight })
    .strict(),
};
// v9 — 모양(개수·글자·uuid·표준 값)은 judgeUi 가 먼저 본다.
const ListApi = {
  name: 'List',
  schema: z.object({ children: z.array(z.string()), direction: z.string().optional(), align: z.string().optional(), weight }).strict(),
};
const TabsApi = {
  name: 'Tabs',
  schema: z.object({ tabs: z.array(z.object({ title: z.string(), child: componentId() }).strict()), weight }).strict(),
};
// trigger·content·tabs[].child 는 표준 자식 참조(ComponentId) 표시를 달아야 라이브러리가 자식 노드로 만든다.
const ModalApi = { name: 'Modal', schema: z.object({ trigger: componentId(), content: componentId(), weight }).strict() };
const IconApi = {
  name: 'Icon',
  schema: z.object({ name: z.union([z.string(), z.object({ svgPath: z.string() }).strict()]), weight }).strict(),
};
const VideoApi = {
  name: 'Video',
  schema: z
    .object({ attachmentId: z.string(), posterAttachmentId: z.string().optional(), description: z.string().optional(), weight })
    .strict(),
};
const AudioApi = {
  name: 'AudioPlayer',
  schema: z.object({ attachmentId: z.string(), description: z.string().optional(), weight }).strict(),
};
const RowApi = {
  name: 'Row',
  schema: z
    .object({ children: z.array(z.string()), justify: z.string().optional(), align: z.string().optional(), weight })
    .strict(),
};
const TextApi = {
  name: 'Text',
  schema: z
    .object({ text: z.string().optional(), spans: z.array(span).optional(), variant: z.enum(['heading', 'body', 'caption']).optional(), weight })
    .strict(),
};
const TableApi = {
  name: 'Table',
  schema: z
    .object({ columns: z.array(z.string()), rows: z.array(z.array(cell)), caption: z.string().optional(), weight })
    .strict(),
};
const StatApi = {
  name: 'Stat',
  schema: z
    .object({
      label: z.string(),
      value: z.string(),
      unit: z.string().optional(),
      delta: z.string().optional(),
      trend: z.enum(['up', 'down', 'flat']).optional(),
      weight,
    })
    .strict(),
};

const ChecklistApi = {
  name: 'Checklist',
  schema: z
    .object({
      title: z.string().optional(),
      items: z.array(z.object({ id: z.string(), label: z.string() }).strict()),
      // 누가 누를 수 있나·다 끝나면 깨우나는 서버가 판정한다 — 그리는 쪽은 모양만 넘긴다(세밀한 값은 judgeUi 가 본다).
      allowedClickers: z.unknown().optional(),
      notify: z.unknown().optional(),
      weight,
    })
    .strict(),
};

/** 라이브러리가 넘긴 props 를 우리 컴포넌트 꼴로 본다(같은 칸 이름). */
function asNode(type: string, props: unknown): A2uiComponent {
  return { id: '', component: type, ...(props as object) } as A2uiComponent;
}

/** 보고 그림의 성격(P4). 이름은 `cases.json` `shapes` 표의 shape 값과 같다. */
export type A2uiShape = 'metric' | 'status' | 'todo' | 'result' | 'text';

const METRIC_LEAD = new Set(['+', '-', '\u2212', '\u00b1', '~', '\u2248']);

/**
 * 컴포넌트 하나의 성격. 스키마는 그대로이고 렌더러가 값·앞글자로 가른다(모바일 `a2uiShapeOf` 와 같은 규칙).
 * metric: Stat 값(앞뒤 공백 뺌)이 12자 이하이고 앞의 +·-·−·±·~·≈ 를 지난 첫 글자가 ASCII 숫자 · status: 그 밖의 Stat ·
 * todo: `text`(spans 아님)가 앞 공백 뒤 `☐ ` 로 시작 · result: `text` 가 ✅·❌·⚠ 로 시작(U+FE0F 허용) · text: 그 밖.
 */
export function shapeOf(c: { component?: unknown; value?: unknown; text?: unknown; spans?: unknown }): A2uiShape {
  if (c.component === 'Stat') {
    if (typeof c.value !== 'string') return 'status';
    const chars = Array.from(c.value.trim());
    if (chars.length === 0 || chars.length > 12) return 'status';
    let i = 0;
    while (i < chars.length && METRIC_LEAD.has(chars[i]!)) i++;
    const ch = chars[i];
    return ch !== undefined && ch >= '0' && ch <= '9' && ch.length === 1 ? 'metric' : 'status';
  }
  if (c.component === 'Text') {
    if (typeof c.text !== 'string' || c.spans !== undefined) return 'text';
    const s = c.text.trimStart();
    if (s.startsWith('\u2610 ')) return 'todo';
    if (resultKind(s) !== null) return 'result';
  }
  return 'text';
}

type ResultKind = 'ok' | 'fail' | 'warn';
function resultKind(s: string): ResultKind | null {
  if (s.startsWith('\u2705')) return 'ok';
  if (s.startsWith('\u274c')) return 'fail';
  if (s.startsWith('\u26a0')) return 'warn';
  return null;
}

/** 이어진 같은 성격을 한 덩이로 묶는다(쓴 순서 유지). text 는 묶지 않는다(늘 하나). 결과는 자식 자리 묶음. */
export function groupShapes(shapes: A2uiShape[]): { shape: A2uiShape; indexes: number[] }[] {
  const out: { shape: A2uiShape; indexes: number[] }[] = [];
  shapes.forEach((s, i) => {
    const last = out[out.length - 1];
    if (s !== 'text' && last !== undefined && last.shape === s) last.indexes.push(i);
    else out.push({ shape: s, indexes: [i] });
  });
  return out;
}

function StatRow({ children }: { children: ReactNode }) {
  return (
    <div data-testid="a2ui-stat-row" className="flex flex-wrap gap-2">
      {children}
    </div>
  );
}

/** 상태 목록(P4 ②): 이어진 글 값 Stat 을 테두리 하나로, 줄 사이 1px. */
function StatusList({ children }: { children: ReactNode }) {
  return (
    <div
      data-testid="a2ui-status-list"
      className="max-w-[560px] divide-y divide-border overflow-hidden rounded-[6px] border border-border-strong bg-surface"
    >
      {children}
    </div>
  );
}

/**
 * Stat 하나를 성격대로(숫자 지표는 타일, 글 값은 상태 줄+배지) 그린 덩이 — 이어진 같은 성격 Stat 은 한 덩이로 묶는다.
 * B 틀(CardUi)도 이것을 그대로 쓴다 — 버튼·고르기가 섞인 그림도 같은 모양이어야 한다(12-02 mock2 T1·T2).
 */
export function StatBlock({ nodes }: { nodes: { id: string; node: A2uiComponent }[] }) {
  const inRow = useInRowCell();
  const first = nodes[0];
  if (first === undefined) return null;
  if (shapeOf(first.node) === 'metric') {
    // Row 칸 안에서는 묶지 않는다(Row 규칙이 배치한다) — 타일 하나만.
    if (inRow) return <>{nodes.map((n) => <A2uiStat key={n.id} node={n.node} />)}</>;
    return <StatRow>{nodes.map((n) => <A2uiStat key={n.id} node={n.node} />)}</StatRow>;
  }
  return <StatusList>{nodes.map((n) => <A2uiStatusRow key={n.id} node={n.node} />)}</StatusList>;
}

/** 「할 일」 상자(P4 ③): state-turn 왼선, accent-surface 면, 고정 머리, 줄마다 번호. */
function TodoBox({ children }: { children: ReactNode }) {
  const t = useT();
  return (
    <div
      data-testid="a2ui-todo"
      className="flex max-w-[560px] flex-col gap-1.5 rounded-[6px] border-l-[3px] border-state-turn bg-accent-surface px-3 pb-2 pt-1.5"
    >
      <div className="text-[0.8em] font-semibold text-state-turn">{t('message.a2ui.todo')}</div>
      {children}
    </div>
  );
}

/** 결과 줄 묶음(P4 ④): 이어진 결과 줄은 4px 간격. */
function ResultStack({ children }: { children: ReactNode }) {
  return (
    <div data-testid="a2ui-results" className="flex max-w-[560px] flex-col gap-1">
      {children}
    </div>
  );
}

const ColumnImpl = createComponentImplementation(ColumnApi, ({ props, buildChild, context }) => {
  // 라이브러리는 props.children 을 내부 노드 키로 바꿔 넘긴다. 종류는 원래 id(같은 순서)로 surface 에서 찾고,
  // 그리기는 넘겨받은 키로 buildChild 한다.
  const rawIds: unknown = context.componentModel.properties.children;
  const keys = props.children ?? [];
  const original = Array.isArray(rawIds) && rawIds.length === keys.length ? (rawIds as string[]) : keys;
  const keyOf = new Map(original.map((id, i) => [id, keys[i]!]));
  const propsOf = (id: string) => {
    const m = context.surfaceComponents.get(id);
    return m === undefined ? undefined : { component: m.type, ...(m.properties as object) };
  };
  const blocks = groupShapes(original.map((id) => {
    const p = propsOf(id);
    return p === undefined ? 'text' : shapeOf(p);
  }));
  const kid = (id: string) => <Fragment key={id}>{buildChild(keyOf.get(id)!)}</Fragment>;
  return (
    <InRowCell.Provider value={false}>
    <div data-a2ui="Column" className={`flex min-w-0 flex-col gap-3${columnLayoutClass(context.componentModel.properties)}`}>
      {blocks.map((b) => {
        const ids = b.indexes.map((i) => original[i]!);
        const key = `${b.shape}:${ids[0]}`;
        switch (b.shape) {
          case 'metric':
            return <StatRow key={key}>{ids.map(kid)}</StatRow>;
          case 'status':
            return <StatusList key={key}>{ids.map(kid)}</StatusList>;
          case 'result':
            return <ResultStack key={key}>{ids.map(kid)}</ResultStack>;
          case 'todo':
            // 번호가 필요해 Column 이 직접 그린다(같은 판정을 지난 값이다).
            return (
              <TodoBox key={key}>
                {ids.map((id, j) => <A2uiTodoRow key={id} node={asNode('Text', propsOf(id))} n={j + 1} />)}
              </TodoBox>
            );
          default:
            return kid(ids[0]!);
        }
      })}
    </div>
    </InRowCell.Provider>
  );
});
/**
 * v7 Column 표준 `justify`·`align` → flex 클래스. 기본(start·stretch)이면 빈 글자(v6 그림 그대로).
 * 카드에는 고정 높이가 없어 `justify` 는 늘어난 Row 칸 안에서만 차이가 난다. `stretch` justify 는 start 와 같다.
 */
export function columnLayoutClass(p: unknown): string {
  const o = (p ?? {}) as { justify?: unknown; align?: unknown };
  const j: Record<string, string> = {
    center: ' justify-center',
    end: ' justify-end',
    spaceBetween: ' justify-between',
    spaceAround: ' justify-around',
    spaceEvenly: ' justify-evenly',
  };
  const a: Record<string, string> = { start: ' items-start', center: ' items-center', end: ' items-end' };
  return `${typeof o.justify === 'string' ? j[o.justify] ?? '' : ''}${typeof o.align === 'string' ? a[o.align] ?? '' : ''}`;
}

/** v7 Divider: 테마 구분선 색 1px. 가로는 폭 전체, 세로는 줄 높이(늘이지 않으면 24). */
export function A2uiDivider({ vertical }: { vertical: boolean }) {
  return vertical ? (
    <div data-a2ui="Divider" data-axis="vertical" role="separator" aria-orientation="vertical" className="min-h-6 w-px self-stretch bg-border" />
  ) : (
    <div data-a2ui="Divider" data-axis="horizontal" role="separator" className="h-px w-full bg-border" />
  );
}

/**
 * v7 Card: 테두리와 안쪽 여백뿐인 상자 — 머리·표지·버튼 줄이 없어 권한·머지 카드처럼 보이지 않는다.
 * 안쪽은 Row 칸처럼 「홀로 선」 자리다(글 값 Stat·할 일·결과 줄이 제 상자를 쓴다).
 */
export function A2uiCardBox({ children }: { children: ReactNode }) {
  return (
    <InRowCell.Provider value={true}>
      <div data-a2ui="Card" className="min-w-0 rounded-[6px] border border-border bg-surface p-3">
        {children}
      </div>
    </InRowCell.Provider>
  );
}

const DividerImpl = createComponentImplementation(DividerApi, ({ props }) => <A2uiDivider vertical={props.axis === 'vertical'} />);
const ImageImpl = createComponentImplementation(ImageApi, ({ props, context }) => (
  <A2uiImage node={{ ...props, id: context.componentModel.id }} />
));
const CardImpl = createComponentImplementation(CardApi, ({ props, buildChild }) => (
  <A2uiCardBox>{buildChild(props.child)}</A2uiCardBox>
));

/**
 * v9 List·Tabs·Modal: 라이브러리는 자식 id 를 내부 키로 바꿔 넘긴다(Column 과 같다). 원래 id 는 componentModel 에서 찾는다.
 * Tabs 의 `tabs[].child`·Modal 의 `trigger`/`content` 는 라이브러리가 자식으로 모르는 칸이라 원래 id 그대로 온다 —
 * 그 id 로 buildChild 한다.
 */
const ListImpl = createComponentImplementation(ListApi, ({ props, buildChild, context }) => {
  const rawIds: unknown = context.componentModel.properties.children;
  const keys = props.children ?? [];
  const original = Array.isArray(rawIds) && rawIds.length === keys.length ? (rawIds as string[]) : keys;
  const keyOf = new Map(original.map((id, i) => [id, keys[i]!]));
  return <A2uiListBox ids={original} direction={props.direction} align={props.align} render={(id) => buildChild(keyOf.get(id)!)} />;
});
const TabsImpl = createComponentImplementation(TabsApi, ({ props, buildChild }) => (
  <A2uiTabsBox tabs={props.tabs} render={(id) => buildChild(id)} />
));
const ModalImpl = createComponentImplementation(ModalApi, ({ props, buildChild }) => (
  <A2uiModalBox trigger={buildChild(props.trigger)} content={buildChild(props.content)} />
));
const IconImpl = createComponentImplementation(IconApi, ({ props }) => <A2uiIcon name={props.name} />);
const VideoImpl = createComponentImplementation(VideoApi, ({ props, context }) => (
  <A2uiVideo node={{ ...props, id: context.componentModel.id }} />
));
const AudioImpl = createComponentImplementation(AudioApi, ({ props, context }) => (
  <A2uiAudio node={{ ...props, id: context.componentModel.id }} />
));

/** Row(v6): 자식을 묶지 않고 Row 규칙(A2uiRow)대로 칸에 놓는다. 종류·무게는 surface 에서 원래 id 로 찾는다. */
const RowImpl = createComponentImplementation(RowApi, ({ props, buildChild, context }) => {
  const rawIds: unknown = context.componentModel.properties.children;
  const keys = props.children ?? [];
  const original = Array.isArray(rawIds) && rawIds.length === keys.length ? (rawIds as string[]) : keys;
  const keyOf = new Map(original.map((id, i) => [id, keys[i]!]));
  const lookup = surfaceLookup(context.surfaceComponents);
  return (
    <A2uiRowBox
      node={{ component: 'Row', ...(context.componentModel.properties as object), children: original }}
      lookup={lookup}
      shape={shapeOf}
      render={(id) => buildChild(keyOf.get(id)!)}
    />
  );
});
function surfaceLookup(comps: { get(id: string): { type: string; properties: unknown } | undefined }) {
  return (id: string): RowNodeLike | undefined => {
    const m = comps.get(id);
    return m === undefined ? undefined : { component: m.type, ...(m.properties as object) };
  };
}
const TextImpl = createComponentImplementation(TextApi, ({ props, context }) => {
  const inRow = useInRowCell();
  const node = asNode('Text', props);
  const shape = shapeOf(node);
  // Row 칸 안의 결과·할 일 줄도 뿌리처럼 제 상자를 쓴다(묶기가 없으므로).
  const root = context.componentModel.id === A2UI_ROOT_ID || inRow;
  if (shape === 'result') {
    const row = <A2uiResultRow node={node} />;
    return root ? <ResultStack>{row}</ResultStack> : row;
  }
  if (shape === 'todo') {
    const row = <A2uiTodoRow node={node} n={1} />;
    return root ? <TodoBox>{row}</TodoBox> : row;
  }
  return <A2uiText node={node} />;
});
const TableImpl = createComponentImplementation(TableApi, ({ props }) => <A2uiTable node={asNode('Table', props)} />);
const StatImpl = createComponentImplementation(StatApi, ({ props, context }) => {
  const inRow = useInRowCell();
  const node = asNode('Stat', props);
  if (shapeOf(node) === 'metric') return <A2uiStat node={node} />;
  const row = <A2uiStatusRow node={node} />;
  return context.componentModel.id === A2UI_ROOT_ID || inRow ? <StatusList>{row}</StatusList> : row;
});

// Checklist(v5)는 체크 판정에 컴포넌트 id 가 필요하다 — 라이브러리 props 에는 없어 context 의 원래 id 를 쓴다.
const ChecklistImpl = createComponentImplementation(ChecklistApi, ({ props, context }) => (
  <A2uiChecklist node={{ ...asNode('Checklist', props), id: context.componentModel.id }} />
));

const HARKROOM_COMPONENTS: ReactCatalogComponent[] = [
  ColumnImpl,
  TextImpl,
  TableImpl,
  StatImpl,
  ChecklistImpl,
  RowImpl,
  DividerImpl,
  CardImpl,
  ImageImpl,
  ListImpl,
  TabsImpl,
  ModalImpl,
  IconImpl,
  VideoImpl,
  AudioImpl,
];
function harkroomCatalog() {
  return new Catalog<ReactCatalogComponent>(HARKROOM_A2UI_CATALOG_ID, '1.0', HARKROOM_COMPONENTS);
}

export type LibraryVerdict =
  | { ok: true; surface: SurfaceModel<ReactCatalogComponent>; rootType: string; rootShape: A2uiShape; rootEmpty: boolean }
  | { ok: false; code: 'library' };

/** 우리 판정을 지난 payload 를 라이브러리 처리기에 넣는다. 오류가 하나라도 나면 거절이다(부분 렌더 없음). */
export function loadIntoLibrary(ui: HarkroomUiPayload): LibraryVerdict {
  try {
    const processor = new MessageProcessor<ReactCatalogComponent>([harkroomCatalog()]);
    // v11 상자 크기는 harkroom 칸이다 — 라이브러리에는 표준 createSurface 만 넘긴다(크기는 A2uiPicture 가 그린다).
    const { width: _w, height: _h, ...createSurface } = ui[0].createSurface;
    const errors = processor.processMessagesWithErrors([{ ...ui[0], createSurface }, ...ui.slice(1)] as typeof ui);
    if (errors.length > 0) return { ok: false, code: 'library' };
    const surface = processor.getSurface(ui[0].createSurface.surfaceId);
    const root = surface?.componentsModel.get(A2UI_ROOT_ID);
    if (surface === undefined || root === undefined) return { ok: false, code: 'library' };
    const rootNode = { component: root.type, ...(root.properties as object) };
    // 빈 Row 뿌리는 아무것도 그리지 않는다(빈 상자 없음, designer Row v1).
    const rootEmpty = rowIsEmpty(rootNode, surfaceLookup(surface.componentsModel));
    return { ok: true, surface, rootType: root.type, rootShape: shapeOf(rootNode), rootEmpty };
  } catch {
    return { ok: false, code: 'library' };
  }
}

/** `message` 는 Checklist(v5)의 체크 상태(`uiState`)와 쓰기 대상 글이다. 없으면 Checklist 는 읽기 전용이다. */
export function A2uiPicture({ ui, message = null, checklistDeps }: { ui: unknown[] | null | undefined; message?: object | null; checklistDeps?: ChecklistDeps }) {
  const verdict = useMemo(() => {
    if (ui === null || ui === undefined) return null;
    const ours = judgeUi(ui);
    if (!ours.ok) return ours;
    return loadIntoLibrary(ui as unknown as HarkroomUiPayload);
  }, [ui]);
  if (verdict === null) return null;
  if (!verdict.ok) return <RejectBox component={'unknownComponent' in verdict ? verdict.unknownComponent : undefined} />;
  if (verdict.rootEmpty) return null;
  const surface = (
    <ChecklistHost.Provider value={{ message, deps: checklistDeps }}>
      <A2uiAuthor.Provider value={authorOf(message)}>
        <A2uiSurface surface={verdict.surface} />
      </A2uiAuthor.Provider>
    </ChecklistHost.Provider>
  );
  // v11 — 에이전트가 정한 상자 크기. 폭은 글 칸을 넘지 않고(max-w-full), 높이는 고정 상자라 넘치면 안에서 세로 스크롤.
  const { width, height } = (ui as unknown as HarkroomUiPayload)[0].createSurface;
  const sized = width !== undefined || height !== undefined;
  return (
    <PictureBoundary fallback={<RejectBox />}>
      <div
        data-testid="a2ui-picture"
        data-width={width}
        data-height={height}
        style={sized ? { width, height } : undefined}
        className={`mt-2 ${width === undefined ? 'w-fit min-w-[min(320px,100%)]' : ''} max-w-full ${height === undefined ? '' : 'overflow-y-auto overscroll-contain'} rounded-row border border-border-strong bg-surface-raised px-3.5 py-3`}
      >
        {/* 홀로 선 숫자 Stat 도 타일 한 줄로(시안 5). 글 값 Stat 은 StatImpl 이 목록으로 감싼다. */}
        {verdict.rootType === 'Stat' && verdict.rootShape === 'metric' ? <StatRow>{surface}</StatRow> : surface}
      </div>
    </PictureBoundary>
  );
}

function authorOf(message: object | null): string | null {
  const id = (message as { authorId?: unknown } | null)?.authorId;
  return typeof id === 'string' ? id : null;
}

function str(v: unknown): string {
  return typeof v === 'string' ? v : '';
}

/**
 * 링크(카탈로그 v4)를 연다. 목적지는 그리기 직전에 `parseA2uiHref` 로 **다시** 본 것만 온다:
 * https → OS 브라우저, `harkroom://message` → 앱 안 그 메시지, `harkroom://plan` → 계획 단계(없으면 그 스레드의 계획판).
 * 실패는 숨기지 않는다(본문 링크 `followLink` 와 같은 알림).
 */
export async function openA2uiLink(h: A2uiHref, failText: (href: string) => string, view: WindowView): Promise<void> {
  // 앱 안 목적지는 누른 창이 간다(`WindowView.openMessage`·`openPlanStep`) — 새 창의 링크가 메인을 옮기지 않는다.
  if (h.kind === 'message') {
    await view.openMessage(h.messageId);
    return;
  }
  if (h.kind === 'plan') {
    if (h.stepId) {
      await openPlanStep({ rootId: h.threadRootId, stepId: h.stepId, title: null }, view);
    } else {
      savePlanOpen(h.threadRootId, true);
      await view.openMessage(h.threadRootId);
    }
    return;
  }
  try {
    await getExternalOpener().open(h.href);
  } catch {
    useActiveStore.getState().pushNotice(failText(h.href));
  }
}

/** 링크 한 개 — 밑줄 글자(버튼 모양 아님). https 면 목적지 host 를 늘 보인다(본문은 같은 줄 「 (host)」,
 *  표 칸 `stacked` 는 다음 줄에 작게 — 모바일 `_A2uiLinkCell` 과 같다). 목적지가 다시 보기에 걸리면 글자만.
 *  host 는 `<bdi dir="ltr">` 로 감싼다 — 같은 문단의 방향 글자가 host 표시를 뒤집지 못하게(검사기 label_chars 의 겹 방어). */
function A2uiLink({ text, href, stacked = false }: { text: string; href: unknown; stacked?: boolean }) {
  const t = useT();
  const view = useWindowView();
  const h = parseA2uiHref(href);
  if (!h) return <span>{text}</span>;
  return (
    <>
      <a
        href={h.href}
        data-a2ui-link={h.kind}
        className="cursor-pointer rounded-[2px] text-link underline underline-offset-2 hover:decoration-2 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
        onClick={(e) => {
          e.preventDefault();
          void openA2uiLink(h, (href) => t('chat.openLinkFailed', { href }), view);
        }}
      >
        {text}
      </a>
      {h.kind === 'https' &&
        (stacked ? (
          <span data-testid="a2ui-link-host" className="block text-[0.85em] text-fg-muted">
            <bdi dir="ltr">{h.host}</bdi>
          </span>
        ) : (
          <span data-testid="a2ui-link-host" className="text-[0.88em] text-fg-muted">
            {' '}
            <bdi dir="ltr">({h.host})</bdi>
          </span>
        ))}
    </>
  );
}

export function A2uiText({ node }: { node: A2uiComponent }) {
  const variant = str(node.variant) || 'body';
  const cls =
    variant === 'heading'
      ? 'text-[1.05em] font-[650] text-fg'
      : variant === 'caption'
        ? 'text-[0.88em] text-fg-muted'
        : 'text-fg';
  return (
    <p data-a2ui="Text" data-variant={variant} className={`whitespace-pre-wrap break-words ${cls}`}>
      {Array.isArray(node.spans)
        ? node.spans.map((sp, i) =>
            sp.href === undefined ? <Fragment key={i}>{sp.text}</Fragment> : <A2uiLink key={i} text={sp.text} href={sp.href} />,
          )
        : str(node.text)}
    </p>
  );
}

const TREND_GLYPH: Record<string, string> = { up: '▲', down: '▼', flat: '–' };

export function A2uiStat({ node }: { node: A2uiComponent }) {
  const t = useT();
  // Row 칸 안에서는 220 상한을 풀고 칸을 채운다(칸의 flex 가 폭을 정한다).
  const inRow = useInRowCell();
  const trend = str(node.trend);
  const known = Object.hasOwn(TREND_GLYPH, trend);
  const glyph = known ? TREND_GLYPH[trend] : '';
  const delta = str(node.delta);
  const unit = str(node.unit);
  const label = str(node.label);
  const value = str(node.value);
  // 한 덩어리로 읽힌다: 「평균 CI 시간, 11.4분, 1.2분 감소」 — trend 는 말로.
  const spoken = [
    label,
    `${value}${unit}`,
    delta || known ? [delta, known ? t(`message.a2ui.trend.${trend as 'up' | 'down' | 'flat'}`) : ''].filter(Boolean).join(' ') : '',
  ]
    .filter(Boolean)
    .join(', ');
  return (
    <div
      role="group"
      aria-label={spoken}
      data-a2ui="Stat"
      data-in-row={inRow ? 'true' : undefined}
      className={`${inRow ? 'min-w-0' : 'min-w-[140px] max-w-[220px] flex-[1_1_140px]'} rounded-[6px] border border-border-strong bg-surface px-2.5 py-2`}
    >
      <div aria-hidden="true" className="truncate text-[0.88em] text-fg-muted">{label}</div>
      <div aria-hidden="true" className="text-[1.6em] font-[650] leading-tight tabular-nums text-fg">
        {value}
        {unit && <small className="ml-[3px] text-[0.55em] font-medium text-fg-muted">{unit}</small>}
      </div>
      {(delta || glyph) && (
        <div aria-hidden="true" data-testid="a2ui-stat-delta" className="text-[0.88em] tabular-nums text-fg-muted">
          {glyph && <span>{glyph} </span>}
          {delta}
        </div>
      )}
    </div>
  );
}

/** 상태 목록의 한 줄(P4 ②): 라벨(muted) + 오른쪽 작은 중립 배지(value) / 아래 delta 본문 글. trend 기호는 그리지 않는다. */
export function A2uiStatusRow({ node }: { node: A2uiComponent }) {
  const label = str(node.label);
  const unit = str(node.unit);
  const value = `${str(node.value)}${unit ? ` ${unit}` : ''}`.trim();
  const delta = str(node.delta);
  return (
    <div role="group" aria-label={[label, value, delta].filter(Boolean).join(', ')} data-a2ui="Stat" data-shape="status" className="px-2.5 py-2">
      <div aria-hidden="true" className="flex items-center justify-between gap-2">
        <span className="min-w-0 truncate text-[0.88em] text-fg-muted">{label}</span>
        {value && (
          <span data-testid="a2ui-status-badge" className="min-w-0 max-w-[50%] truncate rounded-full border border-border px-2 text-[0.8em] leading-[18px] text-fg-muted">
            {value}
          </span>
        )}
      </div>
      {delta && (
        <div aria-hidden="true" data-testid="a2ui-status-delta" className="mt-0.5 break-words text-fg">
          {delta}
        </div>
      )}
    </div>
  );
}

/** 할 일 한 줄(P4 ③): `☐ 동작 — 이유` → 번호 원 + 동작(굵게) / 이유(muted). 「 — 」가 없으면 전부 동작. */
export function A2uiTodoRow({ node, n }: { node: A2uiComponent; n: number }) {
  const t = useT();
  const body = str(node.text).trimStart().slice(2).trimStart();
  const cut = body.indexOf(' \u2014 ');
  const act = cut < 0 ? body : body.slice(0, cut);
  const why = cut < 0 ? '' : body.slice(cut + 3).trim();
  return (
    <div role="group" aria-label={[t('message.a2ui.todo'), act, why].filter(Boolean).join(', ')} data-a2ui="Text" data-shape="todo" className="flex items-start gap-2">
      <span aria-hidden="true" className="mt-0.5 grid h-[18px] w-[18px] flex-none place-items-center rounded-full border-[1.5px] border-state-turn text-[0.72em] font-bold leading-none text-state-turn">
        {n}
      </span>
      <div aria-hidden="true" className="min-w-0">
        <div className="break-words font-semibold text-fg">{act}</div>
        {why && <div className="break-words text-[0.92em] text-fg-muted">{why}</div>}
      </div>
    </div>
  );
}

const RESULT_STYLE: Record<ResultKind, { glyph: string; face: string; ink: string }> = {
  ok: { glyph: '\u2713', face: 'bg-success-surface', ink: 'text-success' },
  fail: { glyph: '\u2715', face: 'bg-danger-surface', ink: 'text-danger' },
  warn: { glyph: '!', face: 'bg-warning-surface', ink: 'text-warning' },
};

/** 결과 한 줄(P4 ④): ✅→✓ success · ❌→✕ danger · ⚠️→! warning 면. 마지막 「 · 」 뒤는 오른쪽 muted. */
export function A2uiResultRow({ node }: { node: A2uiComponent }) {
  const t = useT();
  const raw = str(node.text).trimStart();
  const kind = resultKind(raw) ?? 'warn';
  let rest = raw.slice(1);
  if (rest.startsWith('\ufe0f')) rest = rest.slice(1);
  rest = rest.trim();
  const cut = rest.lastIndexOf(' \u00b7 ');
  const main = cut < 0 ? rest : rest.slice(0, cut);
  const tail = cut < 0 ? '' : rest.slice(cut + 3).trim();
  const st = RESULT_STYLE[kind];
  return (
    <div
      role="group"
      aria-label={[t(`message.a2ui.result.${kind}`), main, tail].filter(Boolean).join(', ')}
      data-a2ui="Text"
      data-shape="result"
      data-result={kind}
      className={`flex items-baseline gap-2 rounded-[6px] px-2.5 py-1.5 ${st.face}`}
    >
      <span aria-hidden="true" data-testid="a2ui-result-glyph" className={`w-[18px] flex-none text-center font-bold ${st.ink}`}>
        {st.glyph}
      </span>
      <span aria-hidden="true" className="min-w-0 break-words font-semibold text-fg">{main}</span>
      {tail && (
        <span aria-hidden="true" className="ml-auto flex-none whitespace-nowrap text-[0.88em] text-fg-muted">
          {tail}
        </span>
      )}
    </div>
  );
}

export function A2uiTable({ node }: { node: A2uiComponent }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const columns = node.columns ?? [];
  const rows = node.rows ?? [];
  const caption = str(node.caption);
  const shown = open ? rows : rows.slice(0, A2UI_TABLE_FOLD);
  const rest = rows.length - shown.length;
  const cell = 'border border-border-strong px-2 py-1 align-top';
  // 숫자만 든 열은 줄바꿈하지 않고 머리 칸도 오른쪽에 붙인다(머리만 왼쪽이면 숫자 끝과 어긋난다 — 모바일과 같음).
  // 머리가 줄바꿈되지 않으므로 숫자 열에 따로 최소 폭은 두지 않는다. 글 열은 칸 폭에 상한을 두어 긴 칸이 줄바꿈된다(12-02 mock2 T3).
  const numericCol = columns.map((_, i) => rows.length > 0 && rows.every((r) => typeof r[i] === 'number'));
  const scrollRef = useRef<HTMLDivElement | null>(null);
  // 카드 폭을 넘쳐 가로로 밀 수 있을 때만 오른쪽 끝에 넘침 표시(끝까지 밀면 사라진다).
  const [more, setMore] = useState(false);
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const sync = () => setMore(el.scrollLeft + el.clientWidth < el.scrollWidth - 1);
    sync();
    el.addEventListener('scroll', sync, { passive: true });
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(sync);
    ro?.observe(el);
    return () => {
      el.removeEventListener('scroll', sync);
      ro?.disconnect();
    };
  }, [open, rows.length, columns.length]);
  return (
    <div data-a2ui="Table" className="min-w-0">
      {caption && <div className="mb-1 text-[0.88em] text-fg-muted">{caption}</div>}
      {/* 넓은 표는 카드 안에서만 가로로 민다(시안 3). */}
      <div className="relative">
      <div ref={scrollRef} data-testid="a2ui-table-scroll" data-overflow={more ? 'true' : undefined} className="overflow-x-auto">
        <table aria-label={caption || undefined} className="border-collapse text-[0.95em]">
          <thead>
            <tr>
              {columns.map((col, i) => (
                <th
                  key={i}
                  scope="col"
                  data-numeric={numericCol[i] ? 'true' : undefined}
                  className={`${cell} ${numericCol[i] ? 'whitespace-nowrap text-right' : 'text-left'} bg-surface-sunken font-semibold`}
                >
                  {col}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 ? (
              <tr>
                <td data-testid="a2ui-table-empty" colSpan={Math.max(columns.length, 1)} className={`${cell} text-center text-fg-muted`}>
                  {t('message.a2ui.noRows')}
                </td>
              </tr>
            ) : (
              shown.map((row, r) => (
                <tr key={r}>
                  {row.map((v, i) => {
                    if (v !== null && typeof v === 'object') {
                      return (
                        <td key={i} data-link="true" className={`${cell} min-w-[4em] text-left`}>
                          <A2uiLink text={v.text} href={v.href} stacked />
                        </td>
                      );
                    }
                    const num = typeof v === 'number';
                    return (
                      <td
                        key={i}
                        data-numeric={num ? 'true' : undefined}
                        className={`${cell} min-w-[4em] ${num ? 'whitespace-nowrap text-right tabular-nums' : 'text-left'}`}
                      >
                        {num ? String(v) : <div data-testid="a2ui-table-text" className="min-w-[7em] max-w-[24em] break-words">{String(v)}</div>}
                      </td>
                    );
                  })}
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>
      {more && (
        <div
          aria-hidden="true"
          data-testid="a2ui-table-overflow"
          className="pointer-events-none absolute inset-y-0 right-0 w-5 bg-gradient-to-l from-fg/15 to-transparent"
        />
      )}
      </div>
      {rest > 0 && (
        <button
          type="button"
          data-testid="a2ui-table-more"
          className="mt-1.5 cursor-pointer border-0 bg-transparent p-0 text-[0.9em] text-link hover:underline"
          onClick={() => setOpen(true)}
        >
          {t('message.a2ui.moreRows', { n: rest })}
        </button>
      )}
    </div>
  );
}
