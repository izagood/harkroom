import { createContext, useContext, useId, useState, type ReactNode } from 'react';
import {
  A2UI_BINDING_PATH_RESERVED,
  A2UI_INPUT_COMPONENTS,
  A2UI_TEXT_FIELD_DEFAULT_MAX_LENGTH,
  a2uiRegexPatternSafe,
  isA2uiBinding,
  isA2uiFunctionCall,
  parseA2uiHref,
  type A2uiComponent,
  type A2uiDataModelValue,
  type A2uiFunctionCall,
  type A2uiHref,
  type A2uiPressValue,
  type A2uiPressValues,
} from '@harkroom/shared/a2ui';
import { useLocale, useT } from '../i18n/useT';

/**
 * 카탈로그 v10(R2d) — 입력 4종(CheckBox·TextField·DateTimeInput·Slider), `{path}` 바인딩, 함수 14개.
 *
 * - 데이터 모델은 **이 보는 사람의 그림 안에만** 산다(카드 하나의 React state). 처음 값은 선택적인 셋째 메시지
 *   `updateDataModel`(path "/")이다. 서버로 가는 길은 Button 누름의 `values` 하나뿐이다.
 * - 함수는 여기서 평가하고, 결과는 언제나 평문(React 텍스트 노드)이다 — HTML·마크다운 해석 없음.
 * - 정규식·길이 등 모양은 판정(`judgeTree` → `checkUiStructure`)이 먼저 봤다. 여기서는 던지지 않게만 감싼다.
 */

export type DataModel = { [key: string]: A2uiDataModelValue };

export interface A2uiDataCtx {
  data: DataModel;
  set(path: string, v: A2uiDataModelValue): void;
  byId: ReadonlyMap<string, A2uiComponent>;
}
export const A2uiData = createContext<A2uiDataCtx | null>(null);

const INPUT_NAMES: readonly string[] = A2UI_INPUT_COMPONENTS;
export function isA2uiInput(c: A2uiComponent | undefined): boolean {
  return !!c && INPUT_NAMES.includes(c.component);
}

/** 셋째 메시지의 처음 값. 없거나 모양이 다르면 빈 모델. */
export function initialDataModel(ui: unknown): DataModel {
  if (!Array.isArray(ui)) return {};
  const m = (ui[2] as { updateDataModel?: { path?: unknown; value?: unknown } } | undefined)?.updateDataModel;
  if (!m || m.path !== '/' || !m.value || typeof m.value !== 'object' || Array.isArray(m.value)) return {};
  return m.value as DataModel;
}

function segs(path: string): string[] {
  return path.split('/').slice(1);
}

export function getPath(data: DataModel, path: string): A2uiDataModelValue | undefined {
  let cur: A2uiDataModelValue | undefined = data;
  for (const k of segs(path)) {
    if (cur === null || typeof cur !== 'object' || !Object.hasOwn(cur, k)) return undefined;
    cur = (cur as DataModel)[k];
  }
  return cur;
}

/** 객체 원형을 건드리는 경로 예약어 — 계약도 거절하지만 렌더러도 이런 칸은 쓰지 않는다(security n3). */
const RESERVED_SEGS = new Set(A2UI_BINDING_PATH_RESERVED);

/** 불변 갱신 — 중간 칸이 없거나 객체가 아니면 새 객체로 만든다. 경로 예약어가 섞이면 바꾸지 않는다. */
export function setPath(data: DataModel, path: string, v: A2uiDataModelValue): DataModel {
  if (segs(path).some((k) => RESERVED_SEGS.has(k))) return data;
  const [head, ...rest] = segs(path);
  if (head === undefined) return data;
  const next: DataModel = { ...data };
  if (rest.length === 0) {
    next[head] = v;
  } else {
    const child = Object.hasOwn(data, head) ? data[head] : undefined;
    next[head] = setPath(child && typeof child === 'object' ? (child as DataModel) : {}, '/' + rest.join('/'), v);
  }
  return next;
}

/** 입력 칸이 데이터 모델에 값이 없을 때 보이는 값(체크 해제·빈 글·Slider 최솟값). */
function inputDefault(c: A2uiComponent): A2uiPressValue {
  switch (c.component) {
    case 'CheckBox':
      return false;
    case 'Slider':
      return typeof c.min === 'number' ? c.min : 0;
    default:
      return '';
  }
}

function inputAt(byId: ReadonlyMap<string, A2uiComponent>, path: string): A2uiComponent | undefined {
  for (const c of byId.values()) if (isA2uiInput(c) && isA2uiBinding(c.value) && c.value.path === path) return c;
  return undefined;
}

/** 경로의 지금 값 — 모델에 없으면 그 경로에 묶인 입력 칸이 보이는 기본값. */
export function readBound(ctx: A2uiDataCtx, path: string): A2uiDataModelValue | undefined {
  const v = getPath(ctx.data, path);
  if (v !== undefined) return v;
  const input = inputAt(ctx.byId, path);
  return input ? inputDefault(input) : undefined;
}

/** Button `context` → 누름 `values`. 값이 객체(모델 가지)면 null. */
export function pressValues(ctx: A2uiDataCtx, context: unknown): A2uiPressValues | undefined {
  if (!context || typeof context !== 'object') return undefined;
  const out: A2uiPressValues = {};
  for (const [k, b] of Object.entries(context as Record<string, unknown>)) {
    if (!isA2uiBinding(b)) continue;
    const v = readBound(ctx, b.path);
    out[k] = v === undefined || (v !== null && typeof v === 'object') ? null : v;
  }
  return Object.keys(out).length > 0 ? out : undefined;
}

// ---------------------------------------------------------------- 함수

type Val = A2uiDataModelValue | undefined;

function operand(ctx: A2uiDataCtx, v: unknown): Val {
  if (isA2uiBinding(v)) return readBound(ctx, v.path);
  if (isA2uiFunctionCall(v)) return evalCall(ctx, v, 'en', 0);
  return v as Val;
}

function asText(v: Val): string {
  if (v === undefined || v === null) return '';
  if (typeof v === 'object') return '';
  return String(v);
}

function asNumber(v: Val): number | null {
  if (typeof v === 'number') return Number.isFinite(v) ? v : null;
  if (typeof v === 'string' && v.trim() !== '') {
    const n = Number(v);
    return Number.isFinite(n) ? n : null;
  }
  return null;
}

const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

function parseDate(v: Val): Date | null {
  if (typeof v === 'number') return new Date(v);
  if (typeof v !== 'string' || v === '') return null;
  // 시각만(HH:MM)은 1970-01-01 에 붙인다(시각만 쓰므로 날짜는 상관없다).
  const s = /^\d{2}:\d{2}$/.test(v) ? `1970-01-01T${v}` : v;
  const d = new Date(s);
  return Number.isNaN(d.getTime()) ? null : d;
}

/** regex 결과 메모 — 그릴 때마다 같은 (패턴, 값)을 다시 돌리지 않는다. 값이 바뀐 칸만 새로 평가된다. */
const REGEX_MEMO = new Map<string, boolean>();
const REGEX_MEMO_MAX = 256;
export function regexTest(pattern: string, v: string): boolean {
  const key = `${pattern}\u0000${v}`;
  const hit = REGEX_MEMO.get(key);
  if (hit !== undefined) return hit;
  const r = new RegExp(pattern, 'u').test(v);
  if (REGEX_MEMO.size >= REGEX_MEMO_MAX) {
    const oldest = REGEX_MEMO.keys().next().value;
    if (oldest !== undefined) REGEX_MEMO.delete(oldest);
  }
  REGEX_MEMO.set(key, r);
  return r;
}

/** 함수 하나를 평가한다. 모르는 이름·깊이 초과·예외는 undefined(그리지 않음 / 검사는 실패). */
export function evalCall(ctx: A2uiDataCtx, c: A2uiFunctionCall, locale: string, depth: number): Val {
  if (depth > 4) return undefined;
  const a = c.args ?? {};
  try {
    switch (c.call) {
      case 'required': {
        const v = operand(ctx, a.value);
        if (v === undefined || v === null || v === false) return false;
        return typeof v === 'string' ? v.trim() !== '' : true;
      }
      case 'regex': {
        // 계약의 안전한 부분집합만 평가한다(옛 서버가 저장한 패턴이 와도). 아니면·예외면 검사 실패.
        const pattern = String(a.pattern);
        if (!a2uiRegexPatternSafe(pattern)) return false;
        return regexTest(pattern, asText(operand(ctx, a.value)));
      }
      case 'length': {
        const n = [...asText(operand(ctx, a.value))].length;
        if (typeof a.min === 'number' && n < a.min) return false;
        if (typeof a.max === 'number' && n > a.max) return false;
        return true;
      }
      case 'numeric': {
        const n = asNumber(operand(ctx, a.value));
        if (n === null) return false;
        if (typeof a.min === 'number' && n < a.min) return false;
        if (typeof a.max === 'number' && n > a.max) return false;
        return true;
      }
      case 'email':
        return EMAIL_RE.test(asText(operand(ctx, a.value)));
      case 'and':
      case 'or': {
        const xs = Array.isArray(a.values) ? a.values : [];
        const rs = xs.map((x) => (isA2uiFunctionCall(x) ? evalCall(ctx, x, locale, depth + 1) === true : false));
        return c.call === 'and' ? rs.every(Boolean) : rs.some(Boolean);
      }
      case 'not':
        return isA2uiFunctionCall(a.value) ? evalCall(ctx, a.value, locale, depth + 1) !== true : false;
      case 'formatString':
        return String(a.value ?? '').replace(/\$\{(\/[^}]*)\}/g, (_m, p: string) => asText(readBound(ctx, p)));
      case 'formatNumber': {
        const n = asNumber(operand(ctx, a.value));
        if (n === null) return '';
        const d = typeof a.decimals === 'number' ? a.decimals : undefined;
        return new Intl.NumberFormat(locale, {
          minimumFractionDigits: d,
          maximumFractionDigits: d ?? 3,
          useGrouping: a.grouping !== false,
        }).format(n);
      }
      case 'formatCurrency': {
        const n = asNumber(operand(ctx, a.value));
        if (n === null) return '';
        return new Intl.NumberFormat(locale, { style: 'currency', currency: String(a.currency) }).format(n);
      }
      case 'formatDate': {
        const d = parseDate(operand(ctx, a.value));
        if (!d) return '';
        const f = typeof a.format === 'string' ? a.format : 'medium';
        const opts: Intl.DateTimeFormatOptions =
          f === 'time' ? { timeStyle: 'short' }
            : f === 'datetime' ? { dateStyle: 'medium', timeStyle: 'short' }
              : { dateStyle: f === 'short' || f === 'long' ? f : 'medium' };
        return new Intl.DateTimeFormat(locale, opts).format(d);
      }
      case 'pluralize': {
        const n = asNumber(operand(ctx, a.value)) ?? 0;
        if (n === 0 && typeof a.zero === 'string') return a.zero;
        const cat = new Intl.PluralRules(locale).select(n);
        return String(cat === 'one' ? a.one : a.other ?? '');
      }
      default:
        return undefined;
    }
  } catch {
    return undefined;
  }
}

/** Text `text` — 글자 그대로, `{path}`, 표시 함수. 결과는 평문 글자. */
export function resolveText(ctx: A2uiDataCtx | null, text: unknown, locale: string): string | undefined {
  if (typeof text === 'string') return text;
  if (!ctx) return undefined;
  if (isA2uiBinding(text)) return asText(readBound(ctx, text.path));
  if (isA2uiFunctionCall(text)) return asText(evalCall(ctx, text, locale, 0));
  return undefined;
}

/** 첫 번째로 실패한 검사의 메시지(없으면 null). */
export function failingCheck(ctx: A2uiDataCtx, checks: unknown, locale: string): string | null {
  if (!Array.isArray(checks)) return null;
  for (const ch of checks) {
    const cond = (ch as { condition?: unknown })?.condition;
    if (!isA2uiFunctionCall(cond)) continue;
    if (evalCall(ctx, cond, locale, 0) !== true) return String((ch as { message?: unknown }).message ?? '');
  }
  return null;
}

/** 링크 버튼(`action.functionCall` openUrl)의 목적지 — v4 링크 규칙으로 다시 본다. https·harkroom:// 만. */
export function linkButtonHref(node: A2uiComponent): A2uiHref | null {
  const fc = (node.action as { functionCall?: unknown } | undefined)?.functionCall;
  if (!isA2uiFunctionCall(fc) || fc.call !== 'openUrl') return null;
  return parseA2uiHref(fc.args?.url);
}

/** 트리의 Button 이 입력 값을 싣는가(context 가 있다). */
export function carriesValues(node: A2uiComponent): boolean {
  return !!node.context && typeof node.context === 'object' && Object.keys(node.context).length > 0;
}

// ---------------------------------------------------------------- 입력 칸

export function useA2uiData(): A2uiDataCtx {
  const c = useContext(A2uiData);
  if (!c) throw new Error('a2ui data ctx');
  return c;
}

const FIELD = 'rounded-row border border-fg-subtle bg-surface px-2 py-1 text-body text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-60';

function CheckMessage({ id, msg }: { id: string; msg: string | null }) {
  if (msg === null) return null;
  return <p id={id} data-testid="a2ui-check-message" className="text-meta text-danger">ⓘ {msg}</p>;
}

/** Slider 값 표시 — step 이 없으면 소수 2자리까지만 보인다(값 자체는 그대로). */
function sliderText(n: number): string {
  return String(Math.round(n * 100) / 100);
}

function InputShell({ node, label, children, errId, err }: {
  node: A2uiComponent; label: ReactNode; children: ReactNode; errId: string; err: string | null;
}) {
  return (
    <div data-a2ui={node.component} className="flex min-w-0 flex-col gap-1">
      {label}
      {children}
      <CheckMessage id={errId} msg={err} />
    </div>
  );
}

function bindPath(node: A2uiComponent): string | null {
  return isA2uiBinding(node.value) ? node.value.path : null;
}

/** 입력 칸 하나. `disabled` 는 눌러서 접힌 카드 등. */
export function A2uiInput({ node, disabled = false }: { node: A2uiComponent; disabled?: boolean }) {
  const ctx = useA2uiData();
  const locale = useLocale();
  const id = useId();
  const [touched, setTouched] = useState(false);
  const errId = `${id}-err`;
  const path = bindPath(node);
  if (!path) return null;
  const label = String(node.label ?? '');
  const cur = readBound(ctx, path);
  // 검사 실패 문구·aria-invalid 는 한 번 건드린 뒤(change/blur)에만 보인다 — 첫 화면이 오류로 가득하지 않게(designer #2).
  const err = touched ? failingCheck(ctx, node.checks, locale) : null;
  const described = err !== null ? errId : undefined;
  const touch = () => setTouched(true);
  const labelEl = <label htmlFor={id} className="text-meta text-fg-muted">{label}</label>;
  switch (node.component) {
    case 'CheckBox':
      return (
        <div data-a2ui="CheckBox" className="flex min-w-0 flex-col gap-1">
          <label className="flex items-center gap-2 text-fg">
            <input id={id} type="checkbox" data-testid="a2ui-checkbox" checked={cur === true} disabled={disabled}
              aria-invalid={err !== null} aria-describedby={described}
              className="size-4 accent-accent"
              onBlur={touch} onChange={(e) => { touch(); ctx.set(path, e.target.checked); }} />
            <span>{label}</span>
          </label>
          <CheckMessage id={errId} msg={err} />
        </div>
      );
    case 'TextField': {
      const variant: string = typeof node.variant === 'string' ? node.variant : 'shortText';
      const maxLength = typeof node.maxLength === 'number' ? node.maxLength : A2UI_TEXT_FIELD_DEFAULT_MAX_LENGTH;
      const common = {
        id,
        'data-testid': 'a2ui-textfield',
        value: typeof cur === 'string' ? cur : cur == null ? '' : String(cur),
        placeholder: typeof node.placeholder === 'string' ? node.placeholder : undefined,
        maxLength,
        disabled,
        'aria-invalid': err !== null,
        'aria-describedby': described,
        className: FIELD,
        onBlur: touch,
        onChange: (e: { target: { value: string } }) => { touch(); ctx.set(path, [...e.target.value].slice(0, maxLength).join('')); },
      };
      return (
        <InputShell node={node} label={labelEl} errId={errId} err={err}>
          {variant === 'longText'
            ? <textarea {...common} className={`${FIELD} min-h-[3em]`} />
            : <input {...common} type="text" inputMode={variant === 'number' ? 'decimal' : undefined} />}
        </InputShell>
      );
    }
    case 'DateTimeInput': {
      const date = node.enableDate !== false;
      const time = node.enableTime === true;
      const type = date && time ? 'datetime-local' : time ? 'time' : 'date';
      return (
        <InputShell node={node} label={labelEl} errId={errId} err={err}>
          <input id={id} type={type} data-testid="a2ui-datetime" value={typeof cur === 'string' ? cur : ''} disabled={disabled}
            min={typeof node.min === 'string' ? node.min : undefined} max={typeof node.max === 'string' ? node.max : undefined}
            aria-invalid={err !== null} aria-describedby={described} className={`${FIELD} w-fit dark:[color-scheme:dark]`}
            onBlur={touch} onChange={(e) => { touch(); ctx.set(path, e.target.value); }} />
        </InputShell>
      );
    }
    case 'Slider': {
      const min = typeof node.min === 'number' ? node.min : 0;
      const max = typeof node.max === 'number' ? node.max : 100;
      const n = typeof cur === 'number' ? cur : min;
      return (
        <InputShell node={node} label={<div className="flex items-baseline justify-between gap-2">{labelEl}<output htmlFor={id} data-testid="a2ui-slider-value" className="text-meta tabular-nums text-fg">{typeof node.step === 'number' ? n : sliderText(n)}</output></div>} errId={errId} err={err}>
          <input id={id} type="range" data-testid="a2ui-slider" min={min} max={max} step={typeof node.step === 'number' ? node.step : 'any'}
            value={n} disabled={disabled} aria-invalid={err !== null} aria-describedby={described}
            className="w-full accent-accent"
            onBlur={touch} onChange={(e) => { touch(); const v = Number(e.target.value); if (Number.isFinite(v)) ctx.set(path, v); }} />
        </InputShell>
      );
    }
    default:
      return null;
  }
}

/** 입력 값을 싣는 버튼 옆의 고정 한 줄 — 입력한 값은 누름 줄로 이 채널 사람과 에이전트에게 보인다(security c1). */
export function ValuesHint() {
  const t = useT();
  return <p data-testid="a2ui-values-hint" className="mt-1 text-meta text-fg-muted">{t('cardUi.valuesVisible')}</p>;
}
