/**
 * 메시지 `ui` 칸 — A2UI v1.0 선언형 그림 답의 **harkroom 카탈로그 v1**.
 *
 * 에이전트는 글 대신(정확히는 글과 함께) 컴포넌트 JSON 을 보내고, 데스크톱(React)·모바일(Flutter)이
 * 각자의 네이티브 컴포넌트로 그린다. 스크립트도 외부 fetch 도 없다 — 그릴 수 있는 것은 이 카탈로그에
 * 적힌 컴포넌트뿐이다.
 *
 * ## 계약은 세 조각이다
 *
 * 1. `a2ui/catalog.schema.json` — JSON Schema(2020-12). 모양·허용 컴포넌트·길이 상한. 서버(Rust)는
 *    이 파일을 그대로 읽어 검증한다(R1b).
 * 2. 이 파일의 `checkUiStructure` — 스키마로는 못 적는 규칙(id 중복·없는 자식·root·나무 모양·
 *    표 칸 수·한 surface).
 * 3. `a2ui/cases.json` — 받아야 할 것·거절해야 할 것과 그 **코드**. TS 시험이 이 표가 1·2 와 맞는지
 *    보고, 서버·렌더러 시험이 같은 표를 읽는다(`mentionCases.json` 과 같은 방식).
 *
 * 2 는 서버에서 한 번 더 구현된다. 갈라지면 데스크톱은 그리는데 서버는 거절하거나(그건 괜찮다)
 * 서버가 받았는데 렌더러가 죽는다(그건 안 된다). 그래서 거절 코드까지 표에 못 박는다.
 *
 * ## v1 에서 일부러 뺀 것
 *
 * - 데이터 바인딩(`{path}`)·`updateDataModel`·`deleteSurface` — 채팅 글은 한 번 쓰고 끝나는 정적 그림이다.
 * - 다른 카탈로그 섞기(`@catalogId`) — "카탈로그 밖 컴포넌트는 거절"을 한 줄로 지키려고.
 * - 색·간격·글꼴 — A2UI v1.0 도 theme 을 뺐다. 모양은 앱 테마가 정한다.
 * - 버튼·입력(action) — 사람에게 고르게 하는 길은 아직 `message.ask` 하나다.
 */

/** createSurface 의 catalogId. 식별자일 뿐이라 이 URL 을 내려받지 않는다. */
export const HARKROOM_A2UI_CATALOG_ID =
  'https://github.com/izagood/harkroom/blob/main/packages/shared/a2ui/catalog.schema.json';

export const HARKROOM_A2UI_COMPONENTS = ['Column', 'Text', 'Table', 'Stat'] as const;
export type HarkroomA2uiComponentName = (typeof HARKROOM_A2UI_COMPONENTS)[number];

/** 그림의 시작점. A2UI 는 id 가 `root` 인 컴포넌트부터 그린다. */
export const A2UI_ROOT_ID = 'root';

/** Column 을 몇 겹까지 겹칠 수 있나. 채팅 안 그림이 그 이상 깊을 이유가 없다. */
export const A2UI_MAX_DEPTH = 8;

/**
 * `ui` 한 벌의 바이트 상한 — 간격 없는 JSON(`JSON.stringify`)의 UTF-8 길이. 스키마의 칸별 상한을 다 채우면
 * 수십 MB 가 스키마를 통과하므로, 서버는 스키마로 검증하기 **전에** 이것부터 본다. 표 하나·수치 몇 개짜리
 * 채팅 그림은 수 KB 다.
 */
export const A2UI_UI_MAX_BYTES = 65_536;

export interface A2uiComponent {
  id: string;
  component: HarkroomA2uiComponentName;
  children?: string[];
  columns?: string[];
  rows?: (string | number)[][];
  [key: string]: unknown;
}

export type HarkroomUiPayload = [
  { version: '1.0'; createSurface: { surfaceId: string; catalogId: string } },
  { version: '1.0'; updateComponents: { surfaceId: string; components: A2uiComponent[] } },
];

/**
 * 스키마 뒤에 보는 규칙의 거절 코드. 서버가 사람·에이전트에게 돌려주는 코드와 같은 낱말을 쓴다.
 * `schema` 는 스키마 단계의 거절이다(어느 자리가 틀렸는지는 검증기마다 말이 달라 표에 싣지 않는다).
 */
export type UiRejectCode =
  | 'too_large'
  | 'schema'
  | 'surface_mismatch'
  | 'duplicate_id'
  | 'no_root'
  | 'unknown_child'
  | 'shared_child'
  | 'root_is_child'
  | 'unreachable'
  | 'too_deep'
  | 'table_row_width';

export type UiCheck = { ok: true } | { ok: false; code: UiRejectCode; id?: string };

/**
 * 바이트 상한. 검증 순서는 크기 → 스키마 → `checkUiStructure` 다(cases.json 의 `too_large` 코드).
 * 서버는 같은 값을 `serde_json::to_vec` 길이로 잰다 — 둘 다 간격 없이 쓰고 한글 등은 이스케이프하지 않는다.
 */
export function checkUiSize(ui: unknown): UiCheck {
  const bytes = new TextEncoder().encode(JSON.stringify(ui) ?? '').length;
  return bytes > A2UI_UI_MAX_BYTES ? { ok: false, code: 'too_large' } : { ok: true };
}

/**
 * 스키마를 **통과한** payload 의 구조 규칙을 본다. 스키마를 안 거친 값에 부르면 결과는 뜻이 없다.
 *
 * 순서가 곧 우선순위다 — 표(cases.json)의 코드가 하나로 정해지게 첫 위반에서 멈춘다.
 * 서버 구현도 같은 순서로 본다.
 */
export function checkUiStructure(payload: HarkroomUiPayload): UiCheck {
  const [create, update] = payload;
  if (create.createSurface.surfaceId !== update.updateComponents.surfaceId) {
    return { ok: false, code: 'surface_mismatch' };
  }

  const components = update.updateComponents.components;
  const byId = new Map<string, A2uiComponent>();
  for (const c of components) {
    if (byId.has(c.id)) return { ok: false, code: 'duplicate_id', id: c.id };
    byId.set(c.id, c);
  }
  if (!byId.has(A2UI_ROOT_ID)) return { ok: false, code: 'no_root' };

  // 부모는 하나뿐이어야 한다(나무). 그래야 한 컴포넌트가 두 자리에 그려지지 않고 고리도 생기지 않는다.
  const parentOf = new Map<string, string>();
  for (const c of components) {
    for (const child of c.children ?? []) {
      if (!byId.has(child)) return { ok: false, code: 'unknown_child', id: child };
      if (child === A2UI_ROOT_ID) return { ok: false, code: 'root_is_child', id: c.id };
      if (parentOf.has(child)) return { ok: false, code: 'shared_child', id: child };
      parentOf.set(child, c.id);
    }
  }

  // root 에서 닿지 않는 컴포넌트는 그려지지 않는다 — 조용히 버리지 말고 거절한다.
  // 부모가 하나뿐이고 root 는 자식이 아니므로, root 에서 닿지 않는 것은 고리 안에 있거나 고아다.
  const depthOf = new Map<string, number>([[A2UI_ROOT_ID, 1]]);
  const queue = [A2UI_ROOT_ID];
  while (queue.length > 0) {
    const id = queue.shift() as string;
    const depth = depthOf.get(id) as number;
    if (depth > A2UI_MAX_DEPTH) return { ok: false, code: 'too_deep', id };
    for (const child of byId.get(id)?.children ?? []) {
      depthOf.set(child, depth + 1);
      queue.push(child);
    }
  }
  for (const c of components) {
    if (!depthOf.has(c.id)) return { ok: false, code: 'unreachable', id: c.id };
  }

  for (const c of components) {
    if (c.component !== 'Table') continue;
    const width = c.columns?.length ?? 0;
    if ((c.rows ?? []).some((row) => row.length !== width)) {
      return { ok: false, code: 'table_row_width', id: c.id };
    }
  }

  return { ok: true };
}
