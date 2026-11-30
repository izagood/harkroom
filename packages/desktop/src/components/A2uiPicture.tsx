import { Component, useState, type ReactNode } from 'react';
import { Ajv2020 } from 'ajv/dist/2020.js';
import catalogSchema from '@harkroom/shared/a2ui/catalog.schema.json';
import {
  A2UI_ROOT_ID,
  checkUiSize,
  checkUiStructure,
  type A2uiComponent,
  type HarkroomUiPayload,
} from '@harkroom/shared/a2ui';
import { useT } from '../i18n/useT';

/**
 * 메시지 `ui`(A2UI v1.0, harkroom 카탈로그 v1: Column·Text·Table·Stat)를 본문 아래에 그린다.
 *
 * 서버가 저장할 때 본 값이라도 **다시 본다**(크기 → 스키마 → 구조, `a2ui.ts` 와 같은 순서). 하나라도
 * 어긋나거나 그리다 던지면 그림 자리는 점선 한 줄(거절 상자)이 된다 — 일부만 그리지 않고, 원문 JSON 도,
 * 빨간색도 보이지 않는다. 글은 전부 React 텍스트 노드로만 넣는다(HTML·마크다운 해석 없음).
 * id 는 `Map` 으로만 찾는다 — `__proto__` 같은 id 가 객체 원형을 건드리지 않게.
 *
 * `@a2ui/react@0.16.1` 은 의존성으로 고정해 두었지만 아직 이 경로에 카탈로그를 등록하지 않았다: 등록에는
 * `@a2ui/web_core` 의 `Catalog`·`MessageProcessor` 와 zod 를 직접 의존성으로 들여야 하고, 그 처리기는 자체 검증
 * (식별자 규칙·Dynamic* 바인더)을 따로 돌려 cases.json 판정과 갈라질 수 있으며, Column 의 `view` 는 자식 id 만
 * 받아 이어진 Stat 묶기(형제의 종류를 봐야 함)를 할 수 없다. 그래서 `judgeUi` + `A2uiNode` 가 얇은 어댑터다.
 */

const ajv = new Ajv2020({ strict: true, allErrors: false });
ajv.addKeyword('x-harkroom-catalog');
const validateSchema = ajv.compile(catalogSchema);

export const A2UI_TABLE_FOLD = 20;

export type UiVerdict =
  | { ok: true; byId: Map<string, A2uiComponent> }
  | { ok: false; code: string; unknownComponent?: string };

/** 그리기 전 판정. 카탈로그 밖 컴포넌트 이름은 거절 상자가 이름을 댈 수 있게 꺼내 둔다. */
export function judgeUi(ui: unknown): UiVerdict {
  const size = checkUiSize(ui);
  if (!size.ok) return { ok: false, code: size.code };
  if (!validateSchema(ui)) {
    return { ok: false, code: 'schema', unknownComponent: findUnknownComponent(ui) };
  }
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

function RejectBox({ component }: { component?: string }) {
  const t = useT();
  return (
    <div
      data-testid="a2ui-rejected"
      className="mt-1.5 w-fit max-w-full rounded-row border border-dashed border-border px-3 py-1.5 text-meta text-fg-muted"
    >
      {component !== undefined
        ? t('message.a2ui.rejectedComponent', { name: component })
        : t('message.a2ui.rejected')}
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

export function A2uiPicture({ ui }: { ui: unknown[] | null | undefined }) {
  if (ui === null || ui === undefined) return null;
  const verdict = judgeUi(ui);
  if (!verdict.ok) return <RejectBox component={verdict.unknownComponent} />;
  return (
    <PictureBoundary fallback={<RejectBox />}>
      <div
        data-testid="a2ui-picture"
        className="mt-1.5 w-fit min-w-[320px] max-w-full overflow-x-auto rounded-row border border-border bg-surface-raised px-3 py-2.5"
      >
        <A2uiNode id={A2UI_ROOT_ID} byId={verdict.byId} />
      </div>
    </PictureBoundary>
  );
}

function A2uiNode({ id, byId }: { id: string; byId: Map<string, A2uiComponent> }): ReactNode {
  const c = byId.get(id);
  if (c === undefined) throw new Error('a2ui: missing component');
  switch (c.component) {
    case 'Column':
      return <A2uiColumn node={c} byId={byId} />;
    case 'Text':
      return <A2uiText node={c} />;
    case 'Table':
      return <A2uiTable node={c} />;
    case 'Stat':
      return <A2uiStat node={c} />;
    default:
      throw new Error('a2ui: unknown component');
  }
}

/** 이어진 Stat 형제는 한 줄의 타일로 묶는다(설계 5). */
export function groupChildren(ids: string[], byId: Map<string, A2uiComponent>): (string | string[])[] {
  const out: (string | string[])[] = [];
  for (const id of ids) {
    const isStat = byId.get(id)?.component === 'Stat';
    const last = out[out.length - 1];
    if (isStat && Array.isArray(last)) last.push(id);
    else out.push(isStat ? [id] : id);
  }
  return out;
}

function A2uiColumn({ node, byId }: { node: A2uiComponent; byId: Map<string, A2uiComponent> }) {
  const groups = groupChildren(node.children ?? [], byId);
  return (
    <div data-a2ui="Column" className="flex flex-col gap-2">
      {groups.map((g) =>
        Array.isArray(g) ? (
          <div key={`stats:${g[0]}`} data-testid="a2ui-stat-row" className="flex flex-wrap gap-2">
            {g.map((sid) => <A2uiNode key={sid} id={sid} byId={byId} />)}
          </div>
        ) : (
          <A2uiNode key={g} id={g} byId={byId} />
        ),
      )}
    </div>
  );
}

function str(v: unknown): string {
  return typeof v === 'string' ? v : '';
}

function A2uiText({ node }: { node: A2uiComponent }) {
  const variant = str(node.variant) || 'body';
  const cls =
    variant === 'heading'
      ? 'text-[1.05em] font-[650] text-fg'
      : variant === 'caption'
        ? 'text-[0.88em] text-fg-muted'
        : 'text-fg';
  return (
    <p data-a2ui="Text" data-variant={variant} className={`whitespace-pre-wrap break-words ${cls}`}>
      {str(node.text)}
    </p>
  );
}

const TREND_GLYPH: Record<string, string> = { up: '▲', down: '▼', flat: '–' };

function A2uiStat({ node }: { node: A2uiComponent }) {
  const trend = str(node.trend);
  const glyph = TREND_GLYPH[trend] !== undefined && Object.hasOwn(TREND_GLYPH, trend) ? TREND_GLYPH[trend] : '';
  const delta = str(node.delta);
  const unit = str(node.unit);
  return (
    <div
      data-a2ui="Stat"
      className="min-w-[140px] max-w-[220px] flex-1 rounded-row border border-border bg-surface-sunken px-3 py-2"
    >
      <div className="text-meta text-fg-muted">{str(node.label)}</div>
      <div className="text-title font-semibold tabular-nums text-fg">
        {str(node.value)}
        {unit && <span className="ml-0.5 text-meta font-normal text-fg-muted">{unit}</span>}
      </div>
      {(delta || glyph) && (
        <div data-testid="a2ui-stat-delta" className="text-meta tabular-nums text-fg-muted">
          {glyph && <span aria-hidden="true">{glyph} </span>}
          {delta}
        </div>
      )}
    </div>
  );
}

function A2uiTable({ node }: { node: A2uiComponent }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const columns = node.columns ?? [];
  const rows = node.rows ?? [];
  const caption = str(node.caption);
  const shown = open ? rows : rows.slice(0, A2UI_TABLE_FOLD);
  const rest = rows.length - shown.length;
  return (
    <div data-a2ui="Table">
      <table className="border-collapse text-body">
        {caption && <caption className="pb-1 text-left text-meta text-fg-muted">{caption}</caption>}
        <thead>
          <tr>
            {columns.map((col, i) => (
              <th key={i} className="border-b border-border px-2 py-1 text-left font-semibold text-fg-muted">
                {col}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {shown.map((row, r) => (
            <tr key={r}>
              {row.map((cell, i) => {
                const num = typeof cell === 'number';
                return (
                  <td
                    key={i}
                    data-numeric={num ? 'true' : undefined}
                    className={`border-b border-border px-2 py-1 ${num ? 'text-right tabular-nums' : 'text-left'}`}
                  >
                    {String(cell)}
                  </td>
                );
              })}
            </tr>
          ))}
        </tbody>
      </table>
      {rows.length === 0 && (
        <p data-testid="a2ui-table-empty" className="px-2 py-1 text-meta text-fg-muted">
          {t('message.a2ui.noRows')}
        </p>
      )}
      {rest > 0 && (
        <button
          type="button"
          data-testid="a2ui-table-more"
          className="mt-1 rounded-row border border-border px-2 py-0.5 text-meta text-fg-muted hover:bg-surface-hover"
          onClick={() => setOpen(true)}
        >
          {t('message.a2ui.moreRows', { n: rest })}
        </button>
      )}
    </div>
  );
}
