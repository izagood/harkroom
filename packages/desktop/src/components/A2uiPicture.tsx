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

/** 시안 9: 글은 그대로, 그림 자리에 점선 상자 한 줄. 위험 색·원문 JSON·부분 렌더 없음. */
function RejectBox({ component }: { component?: string }) {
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
        {' · '}
        {component !== undefined ? (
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

export function A2uiPicture({ ui }: { ui: unknown[] | null | undefined }) {
  if (ui === null || ui === undefined) return null;
  const verdict = judgeUi(ui);
  if (!verdict.ok) return <RejectBox component={verdict.unknownComponent} />;
  return (
    <PictureBoundary fallback={<RejectBox />}>
      <div
        data-testid="a2ui-picture"
        className="mt-2 w-fit min-w-[min(320px,100%)] max-w-full rounded-row border border-border bg-surface-raised px-3.5 py-3"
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
      // 홀로 선 Stat 도 타일 한 줄로(시안 5).
      return (
        <div data-testid="a2ui-stat-row" className="flex flex-wrap gap-2">
          <A2uiStat node={c} />
        </div>
      );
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
    <div data-a2ui="Column" className="flex min-w-0 flex-col gap-2.5">
      {groups.map((g) =>
        Array.isArray(g) ? (
          <div key={`stats:${g[0]}`} data-testid="a2ui-stat-row" className="flex flex-wrap gap-2">
            {g.map((sid) => <A2uiStat key={sid} node={byId.get(sid)!} />)}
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

function A2uiTable({ node }: { node: A2uiComponent }) {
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
