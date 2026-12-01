import { Component, Fragment, useMemo, useState, type ReactNode } from 'react';
import { z } from 'zod';
import { Catalog, MessageProcessor, type SurfaceModel } from '@a2ui/web_core';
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
 */

const ajv = new Ajv2020({ strict: true, allErrors: false });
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
  const r = checkUiStructure(payload);
  if (!r.ok) return { ok: false, code: r.code };
  const byId = new Map<string, A2uiComponent>();
  for (const c of payload[1].updateComponents.components) byId.set(c.id, c);
  return { ok: true, byId };
}

const KNOWN = new Set(['Column', 'Text', 'Table', 'Stat']);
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
const ColumnApi = { name: 'Column', schema: z.object({ children: z.array(z.string()) }).strict() };
const TextApi = {
  name: 'Text',
  schema: z
    .object({ text: z.string().optional(), spans: z.array(span).optional(), variant: z.enum(['heading', 'body', 'caption']).optional() })
    .strict(),
};
const TableApi = {
  name: 'Table',
  schema: z
    .object({ columns: z.array(z.string()), rows: z.array(z.array(cell)), caption: z.string().optional() })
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
    })
    .strict(),
};

/** 라이브러리가 넘긴 props 를 우리 컴포넌트 꼴로 본다(같은 칸 이름). */
function asNode(type: string, props: unknown): A2uiComponent {
  return { id: '', component: type, ...(props as object) } as A2uiComponent;
}

/** 이어진 Stat 형제는 한 줄의 타일로 묶는다(설계 5). 종류는 surface 에서 id 로 찾는다. */
export function groupChildren(ids: string[], typeOf: (id: string) => string | undefined): (string | string[])[] {
  const out: (string | string[])[] = [];
  for (const id of ids) {
    const isStat = typeOf(id) === 'Stat';
    const last = out[out.length - 1];
    if (isStat && Array.isArray(last)) last.push(id);
    else out.push(isStat ? [id] : id);
  }
  return out;
}

function StatRow({ children }: { children: ReactNode }) {
  return (
    <div data-testid="a2ui-stat-row" className="flex flex-wrap gap-2">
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
  const groups = groupChildren(original, (id) => context.surfaceComponents.get(id)?.type);
  return (
    <div data-a2ui="Column" className="flex min-w-0 flex-col gap-2.5">
      {groups.map((g) =>
        Array.isArray(g) ? (
          <StatRow key={`stats:${g[0]}`}>{g.map((sid) => <Fragment key={sid}>{buildChild(keyOf.get(sid)!)}</Fragment>)}</StatRow>
        ) : (
          <Fragment key={g}>{buildChild(keyOf.get(g)!)}</Fragment>
        ),
      )}
    </div>
  );
});
const TextImpl = createComponentImplementation(TextApi, ({ props }) => <A2uiText node={asNode('Text', props)} />);
const TableImpl = createComponentImplementation(TableApi, ({ props }) => <A2uiTable node={asNode('Table', props)} />);
const StatImpl = createComponentImplementation(StatApi, ({ props }) => <A2uiStat node={asNode('Stat', props)} />);

const HARKROOM_COMPONENTS: ReactCatalogComponent[] = [ColumnImpl, TextImpl, TableImpl, StatImpl];
function harkroomCatalog() {
  return new Catalog<ReactCatalogComponent>(HARKROOM_A2UI_CATALOG_ID, '1.0', HARKROOM_COMPONENTS);
}

export type LibraryVerdict =
  | { ok: true; surface: SurfaceModel<ReactCatalogComponent>; rootType: string }
  | { ok: false; code: 'library' };

/** 우리 판정을 지난 payload 를 라이브러리 처리기에 넣는다. 오류가 하나라도 나면 거절이다(부분 렌더 없음). */
export function loadIntoLibrary(ui: HarkroomUiPayload): LibraryVerdict {
  try {
    const processor = new MessageProcessor<ReactCatalogComponent>([harkroomCatalog()]);
    const errors = processor.processMessagesWithErrors(ui);
    if (errors.length > 0) return { ok: false, code: 'library' };
    const surface = processor.getSurface(ui[0].createSurface.surfaceId);
    const root = surface?.componentsModel.get(A2UI_ROOT_ID);
    if (surface === undefined || root === undefined) return { ok: false, code: 'library' };
    return { ok: true, surface, rootType: root.type };
  } catch {
    return { ok: false, code: 'library' };
  }
}

export function A2uiPicture({ ui }: { ui: unknown[] | null | undefined }) {
  const verdict = useMemo(() => {
    if (ui === null || ui === undefined) return null;
    const ours = judgeUi(ui);
    if (!ours.ok) return ours;
    return loadIntoLibrary(ui as unknown as HarkroomUiPayload);
  }, [ui]);
  if (verdict === null) return null;
  if (!verdict.ok) return <RejectBox component={'unknownComponent' in verdict ? verdict.unknownComponent : undefined} />;
  const surface = <A2uiSurface surface={verdict.surface} />;
  return (
    <PictureBoundary fallback={<RejectBox />}>
      <div
        data-testid="a2ui-picture"
        className="mt-2 w-fit min-w-[min(320px,100%)] max-w-full rounded-row border border-border bg-surface-raised px-3.5 py-3"
      >
        {/* 홀로 선 Stat 도 타일 한 줄로(시안 5). */}
        {verdict.rootType === 'Stat' ? <StatRow>{surface}</StatRow> : surface}
      </div>
    </PictureBoundary>
  );
}

function str(v: unknown): string {
  return typeof v === 'string' ? v : '';
}

/**
 * 링크(카탈로그 v4)를 연다. 목적지는 그리기 직전에 `parseA2uiHref` 로 **다시** 본 것만 온다:
 * https → OS 브라우저, `harkroom://message` → 앱 안 그 메시지, `harkroom://plan` → 계획 단계(없으면 그 스레드의 계획판).
 * 실패는 숨기지 않는다(본문 링크 `followLink` 와 같은 알림).
 */
export async function openA2uiLink(h: A2uiHref, failText: (href: string) => string): Promise<void> {
  if (h.kind === 'message') {
    await getController().openMessage(h.messageId);
    return;
  }
  if (h.kind === 'plan') {
    if (h.stepId) {
      await openPlanStep({ rootId: h.threadRootId, stepId: h.stepId, title: null });
    } else {
      savePlanOpen(h.threadRootId, true);
      await getController().openMessage(h.threadRootId);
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
          void openA2uiLink(h, (href) => t('chat.openLinkFailed', { href }));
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
      className="min-w-[140px] max-w-[220px] flex-[1_1_140px] rounded-[6px] border border-border bg-surface px-2.5 py-2"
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

export function A2uiTable({ node }: { node: A2uiComponent }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const columns = node.columns ?? [];
  const rows = node.rows ?? [];
  const caption = str(node.caption);
  const shown = open ? rows : rows.slice(0, A2UI_TABLE_FOLD);
  const rest = rows.length - shown.length;
  const cell = 'border border-border px-2 py-1 align-top';
  return (
    <div data-a2ui="Table" className="min-w-0">
      {caption && <div className="mb-1 text-[0.88em] text-fg-muted">{caption}</div>}
      {/* 넓은 표는 카드 안에서만 가로로 민다(시안 3). */}
      <div data-testid="a2ui-table-scroll" className="overflow-x-auto">
        <table aria-label={caption || undefined} className="border-collapse text-[0.95em]">
          <thead>
            <tr>
              {columns.map((col, i) => (
                <th key={i} scope="col" className={`${cell} whitespace-nowrap bg-surface-sunken text-left font-semibold`}>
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
                        className={`${cell} min-w-[4em] ${num ? 'whitespace-nowrap text-right tabular-nums' : 'text-left'} ${i === 0 ? 'whitespace-nowrap' : ''}`}
                      >
                        {String(v)}
                      </td>
                    );
                  })}
                </tr>
              ))
            )}
          </tbody>
        </table>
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
