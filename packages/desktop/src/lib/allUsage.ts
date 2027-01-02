/**
 * 내 모든 기기의 AI 구독 사용량(`GET /accounts/me/provider-usage`) — 응답 읽기와, 화면이 그릴 모양으로 합치는 규칙. 모바일
 * (`apps/mobile/lib/api/provider_usage.dart`)과 같은 규칙이다 — 한쪽을 고치면 다른 쪽도 고친다.
 *
 * 기기가 보낸 값은 꾸밀 수 있다. 화면에 **글자로만** 그리고 계정 고르기·권한 판단에 쓰지 않는다. 이름에는 메일이 올 수 있으므로
 * 로그·파일(`localStorage` 포함)에 남기지 않는다 — 화면이 떠 있는 동안 메모리에만 있다.
 */
import type { ProviderAccountUsage } from './providerUsage';

/** 읽은 지 이보다 오래되면 「옛 값」이다. */
export const USAGE_STALE_MS = 30 * 60_000;
/** 어느 한도든 이만큼 차면 「곧 참」이다. */
export const USAGE_NEAR = 90;
/** 기기는 이 안에 시도한 계정을 다시 재지 않는다 — 더 일찍 보내면 앞의 실패가 그대로 돌아온다. */
export const REREAD_GAP_MS = 60_000;

export interface UsageLimit {
  kind: 'session' | 'weekly' | 'model';
  percent: number;
  /** 비면 초기화 시각을 모르는 것이다 — %는 그대로 믿는다. */
  resetsAt: number | null;
  model?: string;
}
export interface UsageAccount {
  /** 기기 안의 계정 자리 이름. 화면에는 쓰지 않는다. */
  account: string;
  /** 팀 이름, 없으면 메일. 서버가 이름을 풀지 못하면 빈다. */
  label: string | null;
  /** 같은 구독이면 같은 번호. 이 응답 안에서만 뜻이 있다. */
  group: number | null;
  limits: UsageLimit[];
  failure: string | null;
  readAt: number | null;
}
export interface UsagePool { credentialId: string; harness: string | null; pool: string; accountCount: number | null; accounts: UsageAccount[] }
export type RefreshState = 'reading' | 'done' | 'no_response' | 'failed' | 'offline' | 'unsupported' | 'off';
export interface UsageRefresh { state: RefreshState; startedAt: number | null; endsAt: number | null }
export interface UsageDevice {
  id: string;
  name: string;
  online: boolean;
  /** 「사용량 올리기」 스위치. */
  upload: boolean;
  /** 값을 보낼 수 있는 판인가. 끊겨 있으면 모른다. */
  canReport: boolean | null;
  refresh: UsageRefresh | null;
  pools: UsagePool[];
}
export interface AllUsage {
  /** 이 서버에서 기능이 켜졌는가. `null` = 이 칸을 모르는 옛 서버라 알 수 없다. */
  enabled: boolean | null;
  devices: UsageDevice[];
  /** 올리기 전 안내를 아직 확인하지 않았다. 기능이 꺼진 서버는 언제나 거짓이다. */
  needsNotice: boolean;
  /** 다른 기기도 다시 재게 할 수 있는 서버인가. */
  canRefresh: boolean;
  /** 서버 시각. */
  now: number | null;
}

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj | null => (v && typeof v === 'object' && !Array.isArray(v) ? v as Obj : null);
const objs = (v: unknown): Obj[] => (Array.isArray(v) ? v.map(obj).filter((x) => x !== null) : []);
const text = (v: unknown): string | null => (typeof v === 'string' && v.trim() ? v.trim() : null);
const time = (v: unknown): number | null => { const n = typeof v === 'string' ? Date.parse(v) : NaN; return Number.isFinite(n) ? n : null; };
const int = (v: unknown): number | null => (typeof v === 'number' && Number.isInteger(v) ? v : null);

/** 모델별 한도의 이름은 오퍼레이터가 `Fable weekly` 꼴로 보낸다 — 직접 잰 값도, 서버를 거친 값도 같다. 「주간」은 화면의 문구가 붙인다. */
const modelName = (label: string): string => label.replace(/ weekly$/, '');

function limit(v: unknown, kind: UsageLimit['kind']): UsageLimit[] {
  const o = obj(v);
  const pct = o?.usedPercent;
  if (!o || typeof pct !== 'number' || !Number.isFinite(pct)) return [];
  const model = text(o.label) ? modelName(text(o.label)!) : undefined;
  if (kind === 'model' && !model) return [];
  return [{ kind, percent: Math.min(100, Math.max(0, pct)), resetsAt: time(o.resetsAt), ...(model ? { model } : {}) }];
}

const STATES: readonly string[] = ['reading', 'done', 'no_response', 'failed', 'offline', 'unsupported', 'off'];
function refreshOf(v: unknown): UsageRefresh | null {
  const o = obj(v);
  return o && typeof o.state === 'string' && STATES.includes(o.state)
    ? { state: o.state as RefreshState, startedAt: time(o.startedAt), endsAt: time(o.endsAt) } : null;
}

/** 응답 → 값. 안내 확인을 모르는 옛 서버(`needsNotice` 없음)는 `null` 이다 — 그 서버에서는 화면을 앞처럼 둔다. */
export function parseAllUsage(raw: unknown): AllUsage | null {
  const o = obj(raw);
  if (!o || !Array.isArray(o.devices) || typeof o.needsNotice !== 'boolean') return null;
  const rows = objs(o.devices);
  const enabled = typeof o.enabled === 'boolean' ? o.enabled : null;
  return {
    enabled,
    needsNotice: o.needsNotice,
    canRefresh: enabled !== false && rows.some((d) => 'refresh' in d),
    now: time(o.now),
    devices: rows.flatMap((d) => {
      const id = text(d.operatorId);
      if (!id) return [];
      return [{
        id, name: text(d.label) ?? text(d.name) ?? '', online: d.online === true, upload: d.upload !== false,
        canReport: typeof d.canReport === 'boolean' ? d.canReport : null, refresh: enabled === false ? null : refreshOf(d.refresh),
        pools: objs(d.pools).flatMap((p) => {
          const credentialId = text(p.credentialId);
          const pool = text(p.pool);
          if (!credentialId || !pool) return [];
          return [{
            credentialId, pool, harness: text(p.harness), accountCount: int(p.accountCount),
            accounts: objs(p.accounts).flatMap((a) => {
              const account = text(a.account);
              const l = obj(a.limits);
              return account ? [{
                account, label: text(a.label), group: int(a.sameGroup), failure: text(a.failure), readAt: time(a.readAt),
                limits: [...limit(l?.session, 'session'), ...limit(l?.weekly, 'weekly'), ...objs(l?.modelWeekly).flatMap((m) => limit(m, 'model'))],
              }] : [];
            }),
          }];
        }),
      }];
    }),
  };
}

// ── 상태 ──────────────────────────────────────────────────────────────────

/** 겹치면 앞선 것 하나만 적는다: 로그인 풀림 → 다 씀 → 옛 값 → 곧 참 → 여유. */
export type UsageStatus = 'available' | 'near' | 'full' | 'stale' | 'unknown' | 'signedOut';
/** 화면에 적는 상태. 「확인 필요」는 이 기기에서 사용량 조회만 거절된 계정이다 — 로그인이 풀렸다고 단정하지 않는다. */
export type ShownStatus = UsageStatus | 'check' | 'needsLogin';
export interface Verdict { status: UsageStatus; /** 곧 참·다 씀이 풀리는 때. 하나라도 모르면 null. */ until: number | null }

/** 초기화 시각이 **지났을 때만** 참이다. 시각을 모르는 것은 지난 것이 아니다. */
export const isReset = (l: UsageLimit, now: number): boolean => l.resetsAt !== null && l.resetsAt <= now;

export function judge(limits: readonly UsageLimit[], readAt: number | null, signedOut: boolean, now: number): Verdict {
  if (signedOut) return { status: 'signedOut', until: null };
  if (limits.length === 0 || readAt === null) return { status: 'unknown', until: null };
  const old = now - readAt > USAGE_STALE_MS;
  const live = limits.filter((l) => !isReset(l, now));
  const until = (filled: UsageLimit[]) => (filled.some((l) => l.resetsAt === null) ? null : Math.max(...filled.map((l) => l.resetsAt!)));
  // 다 쓴 한도는 초기화 전에는 줄지 않으므로 값이 오래돼도 맞다. 초기화 시각을 모르면 그렇게 말할 수 없다.
  const full = live.filter((l) => l.percent >= 100 && (!old || l.resetsAt !== null));
  if (full.length > 0) return { status: 'full', until: until(full) };
  if (old || live.length < limits.length) return { status: 'stale', until: null };
  const near = live.filter((l) => l.percent >= USAGE_NEAR);
  if (near.length > 0) return { status: 'near', until: until(near) };
  return { status: 'available', until: null };
}

/** 이 기기의 실패 낱말 → 서버의 낱말. 오퍼레이터가 올릴 때 바꾸는 규칙(`usage_upload.rs` 의 `failure_word`)과 같다. */
export function localFailure(raw: string | null | undefined): string | null {
  if (!raw) return null;
  if (raw === 'unauthorized' || raw === 'no-credentials') return 'signed_out';
  if (raw === 'http-429') return 'rate_limited';
  return raw === 'timeout' || raw === 'network' ? raw : 'other';
}

/** 이 기기가 직접 잰 값 → 같은 모양. */
export function localLimits(u: ProviderAccountUsage | null): UsageLimit[] {
  if (!u || u.error) return [];
  const one = (w: { usedPercent: number; resetsAtMs: number | null } | null | undefined, kind: UsageLimit['kind'], model?: string): UsageLimit[] =>
    (w ? [{ kind, percent: w.usedPercent, resetsAt: w.resetsAtMs, ...(model ? { model } : {}) }] : []);
  return [...one(u.session, 'session'), ...one(u.weekly, 'weekly'), ...(u.extra ?? []).flatMap((x) => one(x.window, 'model', modelName(x.label)))];
}

// ── 합치기 ─────────────────────────────────────────────────────────────────

export interface UsageSource { device: UsageDevice; account: UsageAccount }
/** 화면의 계정 한 줄 — 같은 연결의 같은 구독은 기기가 여럿이어도 한 줄이다. */
export interface UsageRow extends Verdict {
  key: string;
  group: number | null;
  /** 이 연결에서 이 계정을 가진 기기들. */
  sources: UsageSource[];
  /** 이 구독을 읽은 기기들 — 값을 나눠 쓰는 다른 연결의 기기도 든다. 최근 순이고 기기마다 한 번. */
  readers: UsageSource[];
  label: string | null;
  /** 한 연결에 이름이 같은 다른 계정이 있을 때의 순번(1부터). */
  ordinal: number | null;
  limits: UsageLimit[];
  readAt: number | null;
  /** 연결은 여러 기기에 있는데 이 계정은 한 기기에만 있을 때 그 기기. */
  onlyOn: UsageDevice | null;
  /** 새로고침했는데 이 계정만 새 값을 못 읽었다. */
  notUpdated: boolean;
}
export interface UsagePoolView { id: string; name: string; harness: string | null; accountCount: number | null; devices: UsageDevice[]; rows: UsageRow[] }

/** 끈 기기의 값은 서버가 지운다. 응답에 남아 있어도 그리지 않는다. */
const accountsOf = (d: UsageDevice, p: UsagePool): UsageAccount[] => (d.upload ? p.accounts : []);
const later = (a: UsageSource, b: UsageSource) => (b.account.readAt ?? 0) - (a.account.readAt ?? 0);
const ORDER: UsageStatus[] = ['available', 'near', 'full', 'stale', 'unknown', 'signedOut'];

export function usageGroups(u: AllUsage): Map<number, UsageSource[]> {
  const out = new Map<number, UsageSource[]>();
  for (const device of u.devices) for (const p of device.pools) for (const account of accountsOf(device, p)) {
    if (account.group !== null) out.set(account.group, [...(out.get(account.group) ?? []), { device, account }]);
  }
  return out;
}

/** 읽은 기록을 기기마다 가장 최근 것 하나로 줄여 최근 순으로 세운다. */
export function readersOf(all: readonly UsageSource[]): UsageSource[] {
  const seen = new Set<string>();
  return all.filter((s) => s.account.readAt !== null).sort(later).filter((s) => !seen.has(s.device.id) && !!seen.add(s.device.id));
}

/** 새로고침에서 이 기기가 새 값을 못 읽은 계정. 로그인 풀림은 다시 읽어도 풀리지 않고, 같은 구독을 다른 기기가 새로 읽었으면 실패가 아니다. */
function readFailed(s: UsageSource, groups: ReadonlyMap<number, UsageSource[]>): boolean {
  if (s.device.refresh?.state !== 'done' || !s.account.failure || s.account.failure === 'signed_out') return false;
  const same = s.account.group === null ? [] : groups.get(s.account.group) ?? [];
  return !same.some((x) => x.device.id !== s.device.id && !x.account.failure && x.device.refresh?.state === 'done');
}

export function buildPools(u: AllUsage, now: number): UsagePoolView[] {
  const groups = usageGroups(u);
  const holders = new Map<string, { device: UsageDevice; pool: UsagePool }[]>();
  for (const device of u.devices) for (const pool of device.pools) holders.set(pool.credentialId, [...(holders.get(pool.credentialId) ?? []), { device, pool }]);

  return [...holders].map(([id, held]) => {
    const merged = new Map<string, UsageSource[]>();
    for (const { device, pool } of held) for (const account of accountsOf(device, pool)) {
      // 비교할 값이 없으면 같은 계정인지 알 수 없다 — 합치지 않는다.
      const key = account.group !== null ? `g${account.group}` : `d${device.id}/${account.account}`;
      merged.set(key, [...(merged.get(key) ?? []), { device, account }]);
    }
    const reporting = new Set(held.filter((h) => accountsOf(h.device, h.pool).length > 0).map((h) => h.device.id));
    // 순번은 값이 바뀌어도 그대로여야 한다 — 상태가 아니라 묶음 번호와 자리 이름 순서로 매긴다.
    const rows = [...merged].sort(([ka, [a]], [kb, [b]]) => {
      const [x, y] = [a!.account.group, b!.account.group];
      return x !== null && y !== null ? x - y : x !== null ? -1 : y !== null ? 1 : ka < kb ? -1 : 1;
    }).map(([key, sources]): UsageRow => {
      const group = sources[0]!.account.group;
      const shared = group === null ? sources : groups.get(group)!;
      const readers = readersOf(shared);
      const best = readers[0]?.account;
      const limits = best?.limits ?? [];
      return {
        key: `${id}/${key}`, group, sources, readers, limits, readAt: best?.readAt ?? null, ordinal: null,
        label: [...sources, ...shared].sort(later).find((s) => s.account.label)?.account.label ?? null,
        ...judge(limits, best?.readAt ?? null, sources.every((s) => s.account.failure === 'signed_out'), now),
        onlyOn: group !== null && reporting.size > 1 && new Set(sources.map((s) => s.device.id)).size === 1 ? sources[0]!.device : null,
        notUpdated: sources.every((s) => readFailed(s, groups)),
      };
    });
    const count = new Map<string | null, number>();
    for (const r of rows) count.set(r.label, (count.get(r.label) ?? 0) + 1);
    const nth = new Map<string | null, number>();
    for (const r of rows) if (count.get(r.label)! > 1) { r.ordinal = (nth.get(r.label) ?? 0) + 1; nth.set(r.label, r.ordinal); }
    const fill = (r: UsageRow) => Math.max(0, ...r.limits.filter((l) => !isReset(l, now)).map((l) => l.percent));
    rows.sort((a, b) => ORDER.indexOf(a.status) - ORDER.indexOf(b.status) || (a.until !== null && b.until !== null ? a.until - b.until : 0) || fill(a) - fill(b));
    const counts = held.map((h) => h.pool.accountCount).filter((n) => n !== null);
    return { id, name: held[0]!.pool.pool, harness: held[0]!.pool.harness, accountCount: counts.length ? Math.max(...counts) : null, devices: held.map((h) => h.device), rows };
  });
}

// ── 새로고침 ───────────────────────────────────────────────────────────────

/** 이 기기는 앱이 직접 잰다 — 서버의 상태 대신 그 결과로 센다. */
export interface LocalRead { id: string | null; reading: boolean; failed: boolean; /** 이 기기에 잴 계정이 있는가. */ has: boolean; /** 사람이 이 화면에서 새로고침을 눌렀는가. */ asked: boolean }
export interface RefreshBand { device: UsageDevice; kind: 'accounts' | 'all' | 'failed' | 'no_response'; count: number }
export interface RefreshView { total: number; done: number; reading: boolean; bands: RefreshBand[]; outdated: UsageDevice[] }

/** 받을 값이 없는 기기 — 아직 Claude 값만 올린다. 값이 하나라도 오면 저절로 세진다. */
export const nothingToRead = (d: UsageDevice) => d.pools.every((p) => p.harness !== 'claude-code' && p.accounts.length === 0);
const hasValue = (d: UsageDevice) => d.pools.some((p) => p.accounts.some((a) => a.readAt !== null));

export function refreshView(u: AllUsage, local: LocalRead): RefreshView {
  const groups = usageGroups(u);
  const out: RefreshView = { total: 0, done: 0, reading: false, bands: [], outdated: [] };
  if (local.has && local.asked) {
    out.total += 1;
    if (local.reading) out.reading = true; else if (!local.failed) out.done += 1;
  }
  for (const d of u.devices) {
    const state = d.upload && !(d.id === local.id && local.has) ? d.refresh?.state : undefined;
    if (!state) continue;
    if (state === 'unsupported') { if (d.online && hasValue(d)) out.outdated.push(d); continue; }
    if (state === 'offline' || state === 'off' || nothingToRead(d)) continue;
    out.total += 1;
    if (state === 'reading') { out.reading = true; continue; }
    const all = d.pools.flatMap((p) => p.accounts);
    const count = all.filter((account) => readFailed({ device: d, account }, groups)).length;
    // 로그인 풀린 계정은 다시 읽어도 새 값이 없다 — 그것을 뺀 나머지가 모두 실패면 이 기기에서 새로 읽은 것이 없다.
    const readable = all.filter((a) => a.failure !== 'signed_out').length;
    const kind = state === 'done' ? (count === 0 ? null : count === readable ? 'all' : 'accounts') : state;
    if (kind === null || kind === 'accounts') out.done += 1;
    // 끊긴 기기는 연결 머리가 「끊김」이라고 이미 적는다.
    if (kind && d.online) out.bands.push({ device: d, kind, count });
  }
  return out;
}

/** 누른 직후의 한 줄. 진행이 보이면 말하지 않는다. */
export type PressNote = 'noneOnline' | 'noneReadable' | 'justRead' | 'soon';
export interface PressedDevice { state: RefreshState | null; /** 받을 값이 없는 기기 — 진행 수처럼 여기서도 세지 않는다. */ nothing: boolean }
export function pressNote(started: number, pressed: readonly PressedDevice[], localRead: boolean): PressNote | null {
  const states = pressed.filter((d) => !d.nothing).map((d) => d.state);
  if (states.some((s) => s === 'reading')) return null;
  const counted = states.filter((s) => s !== null && s !== 'offline' && s !== 'unsupported' && s !== 'off');
  if (counted.length === 0) return localRead ? null : pressed.length > 0 && pressed.every((d) => d.state === 'offline') ? 'noneOnline' : 'noneReadable';
  if (started > 0) return null;
  return counted.every((s) => s === 'done') ? 'justRead' : 'soon';
}

/** 화면 머리의 「{time}에 읽음」 — 연결된 기기 가운데 가장 오래된 것. 띠에 나온 기기와 못 읽은 계정은 뺀다. */
export function boardReadAt(u: AllUsage, local: { id: string | null; readAt: number | null }, bands: readonly RefreshBand[]): number | null {
  const skip = new Set(bands.filter((b) => b.kind !== 'accounts').map((b) => b.device.id));
  const failed = new Set(bands.map((b) => b.device.id));
  const at = u.devices.filter((d) => d.online && d.upload && !skip.has(d.id) && !(d.id === local.id && local.readAt !== null)).flatMap((d) => {
    const t = d.pools.flatMap((p) => p.accounts).filter((a) => !(failed.has(d.id) && a.failure)).map((a) => a.readAt).filter((x) => x !== null);
    return t.length ? [Math.max(...t)] : [];
  });
  if (local.readAt !== null) at.push(local.readAt);
  return at.length ? Math.min(...at) : null;
}
