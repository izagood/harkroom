import { createContext, useContext, type CSSProperties, type ReactNode } from 'react';
import { A2UI_IMAGE_SIZES, A2UI_ROW_MIN_WIDTHS, type A2uiImageVariant, type A2uiRowAlign, type A2uiRowJustify } from '@harkroom/shared/a2ui';

/**
 * A2UI v1.0 Row(v6, designer Row v1) — 데스크톱은 줄 나누기를 CSS flex-wrap 에 맡긴다. 규칙은 shared
 * `layoutA2uiRow`(cases.json `rowLayout`)와 같다: gap 8(가로·세로), 자식마다 칸 하나,
 * 무게 없는 칸 `flex: 0 1 auto; min-width: 종류 최소; max-width: 100%`, 무게 칸 `flex: w 1 <최소>px`,
 * Table·Checklist 는 줄 전체(`flex-basis: 100%`, 무게 무시). `justify: stretch` 는 무게 없는 칸을 무게 1 로 본다.
 * Row 자체는 틀·면·여백이 없다(배치만). 직계 자식은 자동 묶기(StatRow 등)를 하지 않는다.
 *
 * A2uiPicture(라이브러리 surface)와 CardUi(버튼이 섞인 그림)가 같은 상자를 쓴다 — 자식을 찾는 길(`lookup`)과
 * 그리는 길(`render`)만 넘겨받는다.
 */

/** Row 칸 안에 바로 놓인 컴포넌트인가. Stat 타일은 220 상한을 풀고 칸을 채운다. Column 은 false 로 되돌린다. */
export const InRowCell = createContext(false);
export function useInRowCell(): boolean {
  return useContext(InRowCell);
}

export type RowNodeLike = { component?: unknown; children?: unknown; weight?: unknown; [k: string]: unknown };
export type RowLookup = (id: string) => RowNodeLike | undefined;
/** 자식 하나의 칸 종류 — 줄 전체, 또는 최소 폭(button 은 라벨 폭, 줄지 않음). */
export type RowKind = { full: true } | { full: false; min: number; button: boolean };

const MIN = A2UI_ROW_MIN_WIDTHS.desktop;

const JUSTIFY_CLASS: Record<A2uiRowJustify, string> = {
  start: 'justify-start',
  center: 'justify-center',
  end: 'justify-end',
  spaceBetween: 'justify-between',
  spaceAround: 'justify-around',
  spaceEvenly: 'justify-evenly',
  stretch: 'justify-start',
};
const ALIGN_CLASS: Record<A2uiRowAlign, string> = {
  start: 'items-start',
  center: 'items-center',
  end: 'items-end',
  stretch: 'items-stretch',
};

/** Stat 의 metric/status 가르기는 A2uiPicture `shapeOf` 를 받아 쓴다(순환 import 를 피하려고 인자로). */
export type ShapeFn = (c: RowNodeLike) => string;

/** 자식 종류별 최소 폭(designer Row v1 2-3절). 중첩 Column/Row 는 자식 최소 중 가장 큰 것(줄 전체가 있으면 줄 전체). */
export function rowKindOf(node: RowNodeLike | undefined, lookup: RowLookup, shape: ShapeFn, depth = 0): RowKind {
  if (node === undefined) return { full: false, min: 0, button: false };
  switch (node.component) {
    case 'Table':
    case 'Checklist':
      return { full: true };
    case 'Button':
    case 'ChoicePicker':
      return { full: false, min: MIN.button, button: true };
    case 'Stat':
      return { full: false, min: shape(node) === 'metric' ? MIN.metric : MIN.status, button: false };
    case 'Image': {
      // v8 — 고정 폭 variant 는 그 폭, 폭을 채우는 variant 는 글 값 Stat 과 같은 최소 폭(모바일 `a2uiRowSpecOf` 와 같다).
      const v = typeof node.variant === 'string' && Object.hasOwn(A2UI_IMAGE_SIZES, node.variant) ? (node.variant as A2uiImageVariant) : 'mediumFeature';
      return { full: false, min: A2UI_IMAGE_SIZES[v].fluid ? MIN.status : A2UI_IMAGE_SIZES[v].width, button: false };
    }
    case 'Divider':
      // v7 구분선은 1px — 줄 나누기에서 자리를 거의 차지하지 않는다(모바일 `a2uiRowSpecOf` 와 같다).
      return { full: false, min: 1, button: false };
    case 'Column':
    case 'Row':
    case 'Card': {
      let min = 0;
      // 자식 id — `children`(Column·Row) 다음에 `child`(Card, v7).
      const kids = [...(Array.isArray(node.children) ? (node.children as unknown[]) : []), node.child];
      if (depth < 32) {
        for (const id of kids) {
          if (typeof id !== 'string') continue;
          const k = rowKindOf(lookup(id), lookup, shape, depth + 1);
          if (k.full) return k;
          min = Math.max(min, k.min);
        }
      }
      return { full: false, min, button: false };
    }
    default:
      return { full: false, min: MIN.text, button: false };
  }
}

/** 칸 하나의 flex 값. `weight` 는 실제로 쓰는 무게(stretch 면 무게 없는 칸도 1). */
export function rowCellStyle(kind: RowKind, weight: number): CSSProperties {
  if (kind.full) return { flexGrow: 0, flexShrink: 0, flexBasis: '100%', minWidth: 0, maxWidth: '100%' };
  const minWidth = kind.button ? 'auto' : `${kind.min}px`;
  if (weight > 0) return { flexGrow: weight, flexShrink: 1, flexBasis: `${kind.min}px`, minWidth, maxWidth: '100%' };
  if (kind.button) return { flexGrow: 0, flexShrink: 0, flexBasis: 'auto', minWidth, maxWidth: '100%' };
  return { flexGrow: 0, flexShrink: 1, flexBasis: 'auto', minWidth, maxWidth: '100%' };
}

function oneOf<T extends string>(v: unknown, map: Record<T, string>, dflt: T): T {
  return typeof v === 'string' && Object.hasOwn(map, v) ? (v as T) : dflt;
}

/** 그릴 것이 없는 자식(빈 Row)은 칸도 두지 않는다 — gap 도 생기지 않는다. */
function isEmptyRow(n: RowNodeLike | undefined): boolean {
  return n?.component === 'Row' && (!Array.isArray(n.children) || n.children.length === 0);
}

/** Row 가 아무것도 그리지 않는가(빈 children). 뿌리가 빈 Row 면 그림 상자도 두지 않는다. */
export function rowIsEmpty(n: RowNodeLike | undefined, lookup: RowLookup): boolean {
  if (n?.component !== 'Row') return false;
  const ids = Array.isArray(n.children) ? (n.children as unknown[]) : [];
  return ids.every((id) => typeof id !== 'string' || lookup(id) === undefined || isEmptyRow(lookup(id)));
}

export function A2uiRowBox({ node, lookup, shape, render }: {
  node: RowNodeLike;
  lookup: RowLookup;
  shape: ShapeFn;
  render: (id: string) => ReactNode;
}) {
  const ids = (Array.isArray(node.children) ? (node.children as unknown[]) : []).filter(
    (id): id is string => typeof id === 'string' && lookup(id) !== undefined && !isEmptyRow(lookup(id)),
  );
  if (ids.length === 0) return null;
  const justify = oneOf<A2uiRowJustify>(node.justify, JUSTIFY_CLASS, 'start');
  const align = oneOf<A2uiRowAlign>(node.align, ALIGN_CLASS, 'stretch');
  return (
    <div
      data-a2ui="Row"
      data-justify={justify}
      data-align={align}
      className={`flex min-w-0 flex-wrap gap-2 ${JUSTIFY_CLASS[justify]} ${ALIGN_CLASS[align]}`}
    >
      {ids.map((id) => {
        const child = lookup(id);
        const kind = rowKindOf(child, lookup, shape);
        const w = typeof child?.weight === 'number' && child.weight > 0 ? child.weight : 0;
        const weight = kind.full ? 0 : w > 0 ? w : justify === 'stretch' ? 1 : 0;
        return (
          <div
            key={id}
            data-testid="a2ui-row-cell"
            data-row-kind={kind.full ? 'full' : kind.button ? 'button' : String(kind.min)}
            data-weight={weight > 0 ? String(weight) : undefined}
            // 한 칸짜리 grid — 줄 높이로 늘어난 칸(align stretch)을 자식이 끝까지 채운다(같은 줄 타일 높이 같음).
            className="grid grid-cols-[minmax(0,1fr)]"
            style={rowCellStyle(kind, weight)}
          >
            <InRowCell.Provider value={true}>{render(id)}</InRowCell.Provider>
          </div>
        );
      })}
    </div>
  );
}
