/**
 * 에이전트 그림 Checklist(카탈로그 v5)의 체크 상태 — 메시지의 `uiState` 칸과 `message.ui_state` 이벤트.
 *
 * - `uiState` 가 **없으면**(옛 서버이거나 서버 스위치 `HARKROOM_UI_CHECKLIST` 가 꺼짐) 체크리스트는 읽기 전용이다.
 *   빈 객체 `{}` 라도 **있으면** 누를 수 있다 — 부재와 빈 값을 구분한다.
 * - 쓰기는 `POST /messages/{id}/ui-check`, 다른 사람의 체크는 `message.ui_state` 이벤트로 온다.
 * - 공유 타입(`MessageRow`·`WsServerEvent`)이 이 칸을 아직 모를 수 있어 여기서 모양을 직접 읽는다.
 */

export interface UiCheckEntry {
  checked: boolean;
  actorId: string;
  updatedAt: string;
}

/** componentId → itemId → 체크 기록. */
export type MessageUiState = Record<string, Record<string, UiCheckEntry>>;

/** `message.ui_state` 이벤트와 `ui-check` 200 응답(+ messageId)의 모양. */
export interface UiCheckEvent extends UiCheckEntry {
  messageId: string;
  componentId: string;
  itemId: string;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

/** 메시지의 `uiState`. 칸이 없거나 객체가 아니면 `undefined`(= 읽기 전용). */
export function readUiState(message: unknown): MessageUiState | undefined {
  if (!isRecord(message) || !Object.hasOwn(message, 'uiState')) return undefined;
  const s = message.uiState;
  return isRecord(s) ? (s as MessageUiState) : undefined;
}

/** 한 항목의 기록. 모양이 어긋나면 없는 것으로 본다. */
export function entryOf(state: MessageUiState | undefined, componentId: string, itemId: string): UiCheckEntry | undefined {
  if (!state || !Object.hasOwn(state, componentId)) return undefined;
  const c = state[componentId];
  if (!isRecord(c) || !Object.hasOwn(c, itemId)) return undefined;
  const e = c[itemId] as unknown;
  if (!isRecord(e) || typeof e.checked !== 'boolean') return undefined;
  return {
    checked: e.checked,
    actorId: typeof e.actorId === 'string' ? e.actorId : '',
    updatedAt: typeof e.updatedAt === 'string' ? e.updatedAt : '',
  };
}

/** 이벤트를 읽는다. 모양이 어긋나면 null — 상태 층은 모르는 것을 짐작해 넣지 않는다. */
export function readUiCheckEvent(e: unknown): UiCheckEvent | null {
  if (!isRecord(e)) return null;
  const { messageId, componentId, itemId, checked, actorId, updatedAt } = e;
  if (typeof messageId !== 'string' || typeof componentId !== 'string' || typeof itemId !== 'string') return null;
  if (typeof checked !== 'boolean') return null;
  return {
    messageId, componentId, itemId, checked,
    actorId: typeof actorId === 'string' ? actorId : '',
    updatedAt: typeof updatedAt === 'string' ? updatedAt : '',
  };
}

function timeOf(iso: string): number {
  const t = Date.parse(iso);
  return Number.isFinite(t) ? t : 0;
}

/**
 * 메시지에 체크 하나를 얹은 새 `uiState`. 이미 더 새로운 기록이 있으면 그대로 둔다(늦게 온 이벤트가 덮지 않게).
 * 메시지에 `uiState` 칸이 없던 것은 그대로 칸 없음으로 둔다 — 칸의 유무가 「서버가 이 기능을 켰는가」라서다.
 */
export function withUiCheck<T extends object>(message: T, ev: UiCheckEvent): T {
  const cur = readUiState(message);
  if (cur === undefined) return message;
  const prev = entryOf(cur, ev.componentId, ev.itemId);
  if (prev && timeOf(prev.updatedAt) > timeOf(ev.updatedAt)) return message;
  const comp = Object.hasOwn(cur, ev.componentId) && isRecord(cur[ev.componentId]) ? cur[ev.componentId]! : {};
  return {
    ...message,
    uiState: {
      ...cur,
      [ev.componentId]: { ...comp, [ev.itemId]: { checked: ev.checked, actorId: ev.actorId, updatedAt: ev.updatedAt } },
    },
  };
}

/**
 * 고친 글 이벤트(`message.updated`)에는 `uiState` 칸이 없다(s290 서버). 칸 없음을 「스위치 꺼짐 = 읽기 전용」으로
 * 읽지 않도록 앞 행의 상태를 옮겨 싣는다. 이벤트에 칸이 있으면 그것이 정본이다.
 */
export function keepUiState<T extends object>(prev: unknown, next: T): T {
  if (Object.hasOwn(next, 'uiState')) return next;
  const cur = readUiState(prev);
  return cur === undefined ? next : { ...next, uiState: cur };
}

/** 체크한 시각 — 오늘이면 `HH:mm`, 어제면 `yesterday(HH:mm)`, 그 전이면 `MM/DD`. 못 읽으면 빈 글. */
export function checkedAtLabel(iso: string, yesterday: (time: string) => string, now: Date = new Date()): string {
  const d = new Date(iso);
  if (!iso || Number.isNaN(d.getTime())) return '';
  const pad = (n: number) => String(n).padStart(2, '0');
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  const day = (x: Date) => `${x.getFullYear()}-${x.getMonth()}-${x.getDate()}`;
  if (day(d) === day(now)) return hm;
  if (day(d) === day(new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1))) return yesterday(hm);
  return `${pad(d.getMonth() + 1)}/${pad(d.getDate())}`;
}
