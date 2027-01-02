/**
 * 내 API 키별·모델별 토큰 사용량(`GET /accounts/me/key-usage`) — 응답 읽기와 화면이 그릴 모양으로 고르는 규칙.
 *
 * 「없다」와 「모른다」를 가른다: 기능이 꺼진 서버(`enabled: false`)는 `null`, 모양이 다른 답은 던진다. 수를 0 으로 채우지 않는다.
 * 날짜와 시각은 모두 한국 시간이다 — 서버가 한국 날짜로 센다. 모델 이름은 러너가 말한 값이라 글자로만 그린다.
 */
import type { Translate } from '../i18n';

export const KEY_USAGE_DAYS = [1, 7, 30] as const;
export type KeyUsageDays = (typeof KEY_USAGE_DAYS)[number];
/** 펼친 키에서 처음 보이는 모델 수. */
export const MODELS_SHOWN = 8;
/** 처음 보이는 지운 키 수. */
export const DELETED_SHOWN = 3;

export interface Tokens { input: number; output: number; cacheRead: number; cacheWrite: number }
export interface ModelUsage extends Tokens { /** 비면 이름을 모른다. */ model: string | null; turns: number; lastUsedAt: number | null }
export interface KeyUsageRow {
  credentialId: string;
  deleted: boolean;
  /** 최근 90일 안의 마지막 사용. 비면 그 안에 쓴 기록이 없다 — 「쓴 적 없음」이 아니다. */
  lastUsedAt: number | null;
  /** 토큰 기록이 없는 턴. 지운 키는 셀 수 없어 비어 있다. */
  turnsWithoutTokens: number | null;
  models: ModelUsage[];
}
export interface KeyUsage {
  days: KeyUsageDays;
  /** 기간의 첫날(`2026-12-25`). */
  from: string;
  /** 최근 90일 안에서 내 기록이 있는 가장 이른 날. */
  countedSince: string | null;
  /** 살아 있는 키가 없어도 칸을 보일 까닭 — 지난 30일 안에 쓴 지운 키가 있다. */
  deletedKeyUsedRecently: boolean;
  now: number;
  keys: KeyUsageRow[];
}

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => { if (!v || typeof v !== 'object' || Array.isArray(v)) throw new Error('key usage: unexpected shape'); return v as Obj; };
const list = (v: unknown): Obj[] => { if (!Array.isArray(v)) throw new Error('key usage: expected a list'); return v.map(obj); };
const count = (v: unknown): number => { if (typeof v !== 'number' || !Number.isFinite(v) || v < 0) throw new Error('key usage: expected a count'); return v; };
const day = (v: unknown): string => { if (typeof v !== 'string' || !/^\d{4}-\d{2}-\d{2}$/.test(v)) throw new Error('key usage: expected a day'); return v; };
const time = (v: unknown): number | null => { const n = typeof v === 'string' ? Date.parse(v) : NaN; return Number.isFinite(n) ? n : null; };
const text = (v: unknown): string | null => (typeof v === 'string' && v.trim() ? v.trim() : null);

/** 응답 → 값. 기능이 꺼진 서버는 `null`. 모르는 모양이면 던진다 — 빈 값으로 그리면 「안 썼다」로 읽힌다. */
export function parseKeyUsage(raw: unknown): KeyUsage | null {
  const o = obj(raw);
  if (o.enabled === false) return null;
  const days = KEY_USAGE_DAYS.find((d) => d === o.days);
  if (o.enabled !== true || days === undefined) throw new Error('key usage: unexpected shape');
  return {
    days, from: day(o.from), countedSince: o.countedSince == null ? null : day(o.countedSince),
    deletedKeyUsedRecently: o.deletedKeyUsedRecently === true, now: time(o.now) ?? Date.now(),
    keys: list(o.keys).map((k) => ({
      credentialId: String(k.credentialId), deleted: k.deleted === true, lastUsedAt: time(k.lastUsedAt),
      turnsWithoutTokens: k.turnsWithoutTokens == null ? null : count(k.turnsWithoutTokens),
      models: sortModels(list(k.models).map((m) => ({
        model: text(m.model), turns: count(m.turns), lastUsedAt: time(m.lastUsedAt),
        input: count(m.input), output: count(m.output), cacheRead: count(m.cacheRead), cacheWrite: count(m.cacheWrite),
      }))),
    })),
  };
}

/** 입력 + 출력이 많은 순서. 캐시까지 더하면 캐시를 많이 읽은 모델이 늘 맨 위에 온다. 이름을 모르는 것은 맨 끝. */
const sortModels = (rows: ModelUsage[]) => rows.sort((a, b) => Number(a.model === null) - Number(b.model === null) || (b.input + b.output) - (a.input + a.output));

export const sumTokens = (rows: readonly Tokens[]): Tokens => rows.reduce<Tokens>((s, r) => ({
  input: s.input + r.input, output: s.output + r.output, cacheRead: s.cacheRead + r.cacheRead, cacheWrite: s.cacheWrite + r.cacheWrite,
}), { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 });

/** 지운 키 — 최근에 쓴 것부터. */
export const deletedKeys = (u: KeyUsage): KeyUsageRow[] => u.keys.filter((k) => k.deleted).sort((a, b) => (b.lastUsedAt ?? 0) - (a.lastUsedAt ?? 0));

// ── 한국 시간 ───────────────────────────────────────────────────────────────

const KST = new Intl.DateTimeFormat('en-US', { timeZone: 'Asia/Seoul', month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
/** `{ date: '12/30', clock: '09:12' }` */
export function seoul(ms: number): { date: string; clock: string } {
  const p = Object.fromEntries(KST.formatToParts(ms).map((x) => [x.type, x.value]));
  return { date: `${p.month}/${p.day}`, clock: `${p.hour}:${p.minute}` };
}
const dayLabel = (d: string) => `${Number(d.slice(5, 7))}/${Number(d.slice(8, 10))}`;

/** 「오늘 14:02」 · 「12/30 09:12」. */
export function usedTime(at: number, now: number, t: Translate): string {
  const [a, b] = [seoul(at), seoul(now)];
  return a.date === b.date ? t('keyUsage.today', { time: a.clock }) : `${a.date} ${a.clock}`;
}

/** 기간 아래 한 줄. 첫 기록이 기간의 첫날보다 늦을 때만 그 날을 말한다. */
export function periodLine(u: KeyUsage, t: Translate): string {
  if (u.countedSince !== null && u.countedSince > u.from) return t('keyUsage.firstRecord', { date: dayLabel(u.countedSince) });
  return t(u.days === 1 ? 'keyUsage.sinceToday' : 'keyUsage.range', { date: dayLabel(u.from) });
}

/** 지운 키의 이름 자리 — 서버에 이름이 없어 마지막으로 쓴 날로 부른다. 같은 날이 겹치는 줄에만 시각을 붙인다. */
export function deletedTitles(rows: readonly KeyUsageRow[], t: Translate): string[] {
  const at = rows.map((k) => (k.lastUsedAt === null ? null : seoul(k.lastUsedAt)));
  return at.map((a) => {
    if (a === null) return t('keyUsage.deleted');
    return at.filter((x) => x?.date === a.date).length > 1
      ? t('keyUsage.deletedTitleTime', { date: a.date, time: a.clock }) : t('keyUsage.deletedTitle', { date: a.date });
  });
}
