/**
 * 에이전트 상세 「실행」 탭 › 쓸 자격(CR7, designer 시안 v1 A·B).
 *
 * - 옛 서버(`position` 없음)에서는 「기본」·「지금 씀」을 서버의 기본 표지(`isDefault`)로만 그린다 — 기본이 없는 목록의 첫 줄을
 *   기본이라 부르지 않는다. 순서 저장이 400 이면(다른 창에서 목록이 바뀜) 「목록이 바뀌었다」고 적고 다시 읽는다(s363 R6).
 * - 2안(s363 R5): 이 에이전트가 쓸 자격을 **순서 있는 목록 하나**로 그린다 — 1번이 기본이다(Default 라디오 없음).
 *   순서는 ↑·↓ 로 바꾸고(`PUT …/credentials/order`, 목록 답에 `position` 이 올 때만 = 새 서버), 아직 안 넣은 줄은
 *   아래 「더할 수 있는 자격」에서 더한다. 옛 서버 앞에서는 ↑·↓ 대신 「맨 위로」(= 기본 정하기)만 선다.
 * - 빈 상태는 둘이고 뜻이 반대다: 한 번도 설정 안 함(`configured: false`) = 로컬로 돈다(설명) ·
 *   설정했는데 비었음 = 막힘(빨강 + 「배정 기기 로컬로 돌리기」 한 버튼 = 로컬 체크 + 기본).
 * - 못 쓰는 줄은 목록에서 빼지 않는다 — 「쓸 수 없음」으로 남긴다. 이 에이전트의 하네스로 못 쓰는 줄은 흐리게 + 까닭.
 * - 쓰기는 누를 때마다 바로 서버에 간다(저장 바와 따로다). 고칠 수 있는 사람은 그 에이전트의 소유자뿐이다.
 * - 줄 상태(AG1, `GET …/lines`): 허용 줄마다 「기기: ✓ 쓸 수 있는 기기 ✕ 못 쓰는 기기」와 사람이 고정한 스레드 수를 그린다.
 *   판정은 서버가 한다 — 화면은 까닭 코드를 문구로 옮길 뿐이다. 답이 없으면(옛 서버·주인 아님·실패) 그 칸만 빠진다.
 * - 풀 줄 이름 바꾸기(N14e, 서버 s308 ①): 그 오퍼레이터의 **주인**에게만 연필이 선다. `poolName` 은 관리자에게도
 *   오므로 그것으로 가르지 않고 `GET /operators` 의 `ownerAccountId` 로 가른다(관리자는 서버가 403). 편집은 Operators
 *   이름 바꾸기와 같은 인라인 꼴이다 — Enter·칸 밖 = 저장, Esc = 취소, 비우면 그대로. 이름은 글자로만 그린다.
 * - 단계(X7, 서버 `GET …/credentials/tiers`): 단계 고르기가 켜진 서버만 답한다. 답이 오면 줄마다 「n단계」를 달고, 소유자에게는
 *   고르개를 세운다(바꾸면 줄 전부의 단계를 `PUT …/credentials/tiers` 로 보낸다 — 서버가 단계 순서로 목록 순서·기본을 다시 적는다).
 *   같은 단계에 여러 줄을 둘 수 있다. 답이 없으면(꺼짐 409·옛 서버 404·실패) 단계 칸은 그리지 않는다.
 * - 한도 표지(RT9, 서버 `limit`): 한도에 걸린 줄에 「구독 한도 — hh:mm까지」 알약을 단다. 표시뿐이다 — 「지금 씀」·순서·
 *   못 쓰는 까닭은 건드리지 않는다. 풀 줄은 그 기기 주인이 넣은 줄일 때만 그린다(`limitMark`).
 */
import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import type { OperatorView } from '@harkroom/shared';
import { ExtraDevicesSection } from './ExtraDevicesSection';
import { AddExecKeyForm, ReplaceExecKeyForm } from './ExecKeyForms';
import { clock } from './AgentPoolChain';
import { ConfirmDialog } from '../ConfirmDialog';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { ApiError, canRenamePool, poolMaybeOn, type ExecCredentialRow, type ExecLineStatus, type ExecLinesView } from '../../lib/api';
import { operatorNameOf } from '../../lib/operatorName';
import { useLocale, useT } from '../../i18n/useT';

/** 한도 표지로 그릴 것 — 까닭 갈래와 풀리는 때. */
export interface LimitMark { reason: 'quota' | 'keyCap' | 'other'; until: Date }

/**
 * 그 줄에 그릴 한도 표지. 없으면 null.
 * - 풀리는 때가 지났거나 읽을 수 없는 시각이면 그리지 않는다(화면이 열려 있는 사이 풀린 표지).
 * - 풀 줄은 **어느 기기에서든 쓸 수 있다고 판정된 줄만** 그린다. 풀 줄이 쓸 수 있으려면 그 기기 주인이 넣은 줄이어야 하므로
 *   (서버 `usable_on`), 남의 기기 풀을 주인 아닌 사람이 넣어 둔 줄의 한도 시각은 화면에 내지 않는다.
 */
export function limitMark(line: ExecLineStatus | undefined, now: number): LimitMark | null {
  const limit = line?.limit;
  if (!line || !limit) return null;
  const until = new Date(limit.until);
  if (Number.isNaN(until.getTime()) || until.getTime() <= now) return null;
  if (line.kind === 'pool' && !line.devices.some((d) => d.usable)) return null;
  return { reason: limit.reason === 'quota' ? 'quota' : limit.reason === 'key_cap' ? 'keyCap' : 'other', until };
}

/**
 * 풀리는 때 — 오늘이면 시각만, 날이 다르면 날짜도 붙인다(주간 한도는 며칠 뒤에 풀린다).
 * 구독 풀 칩과 같은 꼴(`clock`)이다 — 한 설정 화면에서 한도 시각이 두 꼴로 보이지 않게.
 */
export function limitUntilText(until: Date, now: number, locale: string): string {
  return clock(until.getTime(), locale, now);
}

const KINDS = ['key', 'pool', 'local'] as const;
type Kind = (typeof KINDS)[number];

type Loaded = {
  all: ExecCredentialRow[]; allowed: ExecCredentialRow[]; configured: boolean; myOperators: ReadonlySet<string>;
  /** 줄 상태(AG1) — 줄 id → 기기별 판정. 옛 서버·읽을 수 없는 사람·읽기 실패면 null 이고 그 칸은 그리지 않는다. */
  lines: ReadonlyMap<string, ExecLineStatus> | null;
  opNames: ReadonlyMap<string, string>;
  /** 기기마다 새 스레드가 쓸 줄(AG1 답의 `devices`) — 답이 없으면 null. */
  deviceThreads: ReadonlyMap<string, ExecLinesView['devices'][number]['newThread']> | null;
  /**
   * 키 줄 id → 그 줄의 비밀(RT3). `entered` = 「API 키 넣기」로 만든 줄(빼면 키도 지워지고 값을 바꿀 수 있다) ·
   * false = 옛 키 연결 줄(빼도 비밀은 남는다). 표에 없는 키 줄은 모르는 것이다(키 연결·비밀 목록을 못 읽는 사람).
   */
  keyLines: ReadonlyMap<string, { entered: boolean; secretName: string | null }>;
  /** 단계(X7) — 줄 id → 단계. 단계 고르기가 꺼진 서버·옛 서버·읽기 실패면 null 이고 단계 칸은 그리지 않는다. */
  tiers: ReadonlyMap<string, number> | null;
};

/** 단계 고르개에 세울 값 — 1부터 줄 수(최소 3)까지, 지금 값이 그 밖이면(옛 판이 넣은 100 등) 그것도. */
export function tierChoices(rowCount: number, current: readonly number[]): number[] {
  const top = Math.max(3, rowCount);
  const out = new Set<number>(Array.from({ length: top }, (_, i) => i + 1));
  for (const c of current) out.add(c);
  return [...out].sort((a, b) => a - b);
}

/** 서버 `TIER_MAX`(238 check) — 단계를 모르는 옛 판이 넣은 줄의 기본값(맨 뒤). */
export const TIER_LAST = 100;

/** 키 줄 → 비밀 표지. 키 연결·비밀 목록은 곁들이는 읽기다 — 못 읽으면 빈 표(모름)로 두고 목록은 그대로 선다. */
async function readKeyLines(rows: readonly ExecCredentialRow[]): Promise<Loaded['keyLines']> {
  const out = new Map<string, { entered: boolean; secretName: string | null }>();
  if (!rows.some((r) => r.kind === 'key' && r.keyLinkId)) return out;
  try {
    const c = getController();
    const [links, secrets] = await Promise.all([c.api.execKeyLinks(), c.listSecrets()]);
    const secretOfLink = new Map(links.map((l) => [l.id, l.secretId ?? null]));
    const byId = new Map(secrets.secrets.map((s) => [s.id, s]));
    for (const r of rows) {
      if (r.kind !== 'key' || !r.keyLinkId || !secretOfLink.has(r.keyLinkId)) continue;
      const secret = byId.get(secretOfLink.get(r.keyLinkId) ?? '');
      // 연결은 보이는데 비밀이 내 목록에 없으면 남의 비밀이다 — 「넣기」 줄은 주인 = 비밀 주인이라 옛 줄로 본다.
      out.set(r.id, { entered: secret?.execEntered === true, secretName: secret?.name ?? null });
    }
  } catch { /* 모름으로 둔다 */ }
  return out;
}

/** 실행 줄 목록 안에 서는 「도는 기기」 칸(RT6)에 넘길 것 — 배정·오퍼레이터 목록은 부모가 이미 들고 있다. */
export interface ExecDevicesProps {
  assignedOperatorId: string | null;
  operators: OperatorView[] | 'error' | null;
  isAdmin: boolean;
  myId: string | undefined;
  disabled?: boolean;
}

/** 서버의 이름 규칙(`label(n, 64)`)과 같은 길이 — 앞뒤 공백은 서버도 깎는다. */
const CRED_NAME_MAX = 64;

/** 이 하네스로 쓸 수 있는 줄인가 — `harnesses` 가 비면(로컬) 어느 하네스든 된다. */
export function credentialFitsHarness(row: Pick<ExecCredentialRow, 'harnesses'>, harness: string): boolean {
  return row.harnesses.length === 0 || row.harnesses.includes(harness);
}

/**
 * 목록에서 지금 쓰이는 줄의 종류 — 1번(옛 서버는 기본 표지) 줄이 쓸 수 있고 이 하네스에 맞을 때만. 없으면 null.
 * 상세 머리의 「API 키」 알약과 stdio MCP 경고가 이것으로 「키 줄로 돈다」를 안다.
 */
export function execHeadKind(allowed: readonly ExecCredentialRow[], harness: string): ExecCredentialRow['kind'] | null {
  const head = headRow(allowed);
  return head && head.usable && credentialFitsHarness(head, harness) ? head.kind : null;
}

/** 1번 줄 — 새 서버는 `position` 이 가장 앞인 줄, 옛 서버는 기본 표지(`isDefault`)가 선 줄. 없으면 undefined. */
function headRow(allowed: readonly ExecCredentialRow[]): ExecCredentialRow | undefined {
  const canOrder = allowed.length > 0 && allowed.every((r) => typeof r.position === 'number');
  return canOrder
    ? [...allowed].sort((a, b) => (a.position as number) - (b.position as number))[0]
    : allowed.find((r) => r.isDefault === true);
}

/**
 * 이 에이전트가 「배정 기기 로컬」로 도는가(s363 R6c) — 목록을 한 번도 설정하지 않았거나 1번 줄이 로컬 줄일 때뿐이다.
 * 이 기기의 API 키 설정과 계정 풀 순서는 **그때만** 쓰인다. 1번이 키 줄·풀 줄이면 그 줄로 돌고, 설정했는데 목록이
 * 비었거나 1번이 못 쓰이면 턴이 막힌다 — 어느 쪽도 기기 설정으로 대신 돌지 않는다.
 */
export function execLocalRuns(configured: boolean, allowed: readonly ExecCredentialRow[]): boolean {
  return !configured || headRow(allowed)?.kind === 'local';
}

/**
 * 이 기기의 API 키 설정·계정 풀 순서가 쓰이는 정도. `execLocalRuns` 는 **새 스레드**가 무엇으로 도는지만 말한다 —
 * 스레드는 처음 고른 줄을 계속 쓰므로, 로컬 줄이 목록에 남아 있으면 1번이 아니어도 그 줄로 도는 스레드가 있을 수 있다.
 * - `runs`: 새 스레드도 로컬로 돈다(미설정이거나 1번이 로컬 줄)
 * - `pinned`: 새 스레드는 1번 줄로 돌지만 로컬 줄이 목록에 있다 — 로컬 줄을 쓰던 스레드는 계속 기기 설정으로 돈다
 * - `blocked`: 설정했는데 목록이 비었다 — 턴이 막혀 있고 기기 설정으로 대신 돌지 않는다
 * - `idle`: 로컬 줄이 목록에 없다 — 어느 스레드도 기기 설정을 쓰지 않는다
 */
export type ExecLaneUse = 'runs' | 'pinned' | 'blocked' | 'idle';
export function execLaneUse(configured: boolean, allowed: readonly ExecCredentialRow[]): ExecLaneUse {
  if (execLocalRuns(configured, allowed)) return 'runs';
  if (allowed.length === 0) return 'blocked';
  return allowed.some((r) => r.kind === 'local') ? 'pinned' : 'idle';
}

export function AgentExecCredentials({ agentId, harness, canEdit, laneActive = false, onHead, stdioServers = [], onOpenPermissions, localExtra, devices }: {
  agentId: string; harness: string; canEdit: boolean;
  /**
   * 목록을 읽거나 고칠 때마다 지금 쓰이는 줄의 종류(`execHeadKind`)와 기기 설정이 쓰이는 정도(`execLaneUse`)를 알린다.
   * 못 읽으면 둘 다 null — 부모는 모르는 것으로 다룬다.
   */
  onHead?: (kind: ExecCredentialRow['kind'] | null, laneUse: ExecLaneUse | null) => void;
  /** 이 에이전트에 붙은 외부 stdio MCP 이름 — 키 줄로 돌 때 그 자식 프로세스에도 키가 넘어가므로 경고에 띄운다. */
  stdioServers?: readonly string[];
  onOpenPermissions?: () => void;
  /**
   * 이 기기에 API 키 설정이 남아 있다. 그 설정은 로컬로 돌 때만 쓰인다(`execLocalRuns`) — 그때는 목록에 「지금 씀」을
   * 세우지 않는다(띠가 대신 단다). 1번이 키 줄·풀 줄이면 기기 설정은 쓰이지 않으니 목록이 평소대로 그린다.
   */
  laneActive?: boolean;
  /**
   * 「기기 로그인」 줄에 딸린 것(이 기기 계정 풀 순서, RT6) — 그 줄이 목록에 있으면 줄 안에, 없으면(미설정 등) 목록 아래에 선다.
   * 풀 순서는 그 줄로 돌 때만 쓰이므로 줄과 한 자리에서 읽힌다.
   */
  localExtra?: ReactNode;
  /** 주면 목록 아래에 「도는 기기」 칸이 선다(관리자 + 서버 문지기 켬일 때만 실제로 그려진다). */
  devices?: ExecDevicesProps;
}) {
  const t = useT();
  const locale = useLocale();
  const [data, setData] = useState<Loaded | 'error' | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<false | 'save' | 'stale'>(false);
  /**
   * 키 한 칸 넣기(K1)가 열렸나(0 = 닫힘, 열 때마다 1씩 는다 — 열린 채 또 누르면 칸이 다시 포커스·스크롤된다) ·
   * 방금 넣었나(완료 줄) · 방금 넣은 줄(강조) · 값을 바꾸는 줄 · 빼기 확인을 기다리는 줄.
   */
  const [addingKey, setAddingKey] = useState(0);
  const [freshId, setFreshId] = useState<string | null>(null);
  const freshRef = useRef<HTMLLIElement | null>(null);
  const [keyNote, setKeyNote] = useState<'added' | 'replaced' | null>(null);
  const [replacing, setReplacing] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);

  const myId = useActiveStore((s) => s.me?.id ?? null);
  const load = useCallback(async () => {
    try {
      const api = getController().api;
      // 오퍼레이터 목록은 연필을 세울지 정하는 데만 쓴다 — 못 읽으면 연필만 빠지고 자격 칸은 그대로 선다.
      // 줄 상태는 곁들이는 칸이다 — 못 읽어도(옛 서버·주인이 아님·실패) 자격 칸은 그대로 선다.
      const readLines = async () => { try { return await api.agentExecLines(agentId); } catch { return null; } };
      const readTiers = async () => { try { return await api.agentExecCredentialTiers(agentId); } catch { return null; } };
      const [all, mine, ops, status, tiers] = await Promise.all([
        api.execCredentials(),
        api.agentExecCredentials(agentId),
        api.operators().catch(() => []),
        readLines(),
        readTiers(),
      ]);
      const myOperators = new Set(myId ? ops.filter((o) => o.ownerAccountId === myId).map((o) => o.id) : []);
      const opNames = new Map<string, string>();
      for (const o of ops) { const n = operatorNameOf(o); if (n) opNames.set(o.id, n); }
      const lines = status ? new Map(status.lines.map((l) => [l.id, l])) : null;
      const deviceThreads = status ? new Map(status.devices.map((d) => [d.operatorId, d.newThread])) : null;
      const keyLines = await readKeyLines(mine.credentials);
      setData({ all, allowed: mine.credentials, configured: mine.configured, myOperators, lines, opNames, deviceThreads, keyLines, tiers });
    } catch {
      setData('error');
    }
  }, [agentId, myId]);
  useEffect(() => { setData(null); setAddingKey(0); setFreshId(null); setKeyNote(null); setReplacing(null); setRemoving(null); void load(); }, [load]);
  // 방금 넣은 줄은 목록 끝에 선다 — 목록이 길면 화면 밖이라 그 줄을 화면 안으로 들인다(강조는 줄의 테두리가 한다).
  const freshShown = freshId !== null && data !== null && data !== 'error' && data.allowed.some((r) => r.id === freshId);
  useEffect(() => {
    const el = freshRef.current;
    if (freshShown && el && typeof el.scrollIntoView === 'function') el.scrollIntoView({ block: 'nearest' });
  }, [freshShown, freshId]);
  useEffect(() => {
    if (data === null) return;
    if (data === 'error') onHead?.(null, null);
    else onHead?.(execHeadKind(data.allowed, harness), execLaneUse(data.configured, data.allowed));
    // onHead 는 부모가 매 렌더 새로 만들 수 있다 — 목록이 바뀔 때만 알린다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data, harness]);

  const run = async (fn: (api: ReturnType<typeof getController>['api']) => Promise<void>, staleOn400 = false) => {
    setBusy(true);
    setFailed(false);
    try { await fn(getController().api); } catch (e) { setFailed(staleOn400 && e instanceof ApiError && e.status === 400 ? 'stale' : 'save'); }
    await load();
    setBusy(false);
  };

  const kindLabel = (k: Kind) => (k === 'key' ? t('execCred.kind.key') : k === 'pool' ? t('execCred.kind.pool') : t('execCred.kind.local'));
  /** 서버의 까닭 코드 → 문구. 모르는 코드(새 서버가 더한 것)는 뭉뚱그려 적는다 — 코드를 그대로 보이지 않는다. */
  const whyText = (why: string | undefined): string => {
    switch (why) {
      case 'device_unusable': return t('execCred.why.deviceUnusable');
      case 'harness_mismatch': return t('execCred.why.harnessMismatch');
      case 'other_device': return t('execCred.why.otherDevice');
      case 'not_owner_added': return t('execCred.why.notOwnerAdded');
      case 'no_key': return t('execCred.why.noKey');
      case 'secret_expired': return t('execCred.why.secretExpired');
      case 'owner_inactive': return t('execCred.why.ownerInactive');
      case 'no_value': return t('execCred.why.noValue');
      case 'not_own_agent': return t('execCred.why.notOwnAgent');
      case 'not_granted': return t('execCred.why.notGranted');
      case 'grant_other_device': return t('execCred.why.grantOtherDevice');
      case 'grant_suspended': return t('execCred.why.grantSuspended');
      case 'device_not_allowed': return t('execCred.why.deviceNotAllowed');
      default: return t('execCred.why.other');
    }
  };
  const groupLabel = (k: Kind) => (k === 'key' ? t('execCred.group.key') : k === 'pool' ? t('execCred.group.pool') : t('execCred.group.local'));

  return (
    <section data-testid="exec-credentials" className="space-y-2">
      <div className="flex flex-wrap items-baseline gap-3">
        <h3 className="min-w-0 flex-1 text-body font-semibold text-fg-muted">{t('execCred.title')}</h3>
        {canEdit && data !== null && data !== 'error' && addingKey === 0 && (
          <button type="button" data-testid="exec-key-add-open" className="text-meta text-link hover:underline" onClick={() => { setKeyNote(null); setFreshId(null); setAddingKey((n) => n + 1); }}>
            {t('execKey.add.open')}
          </button>
        )}
      </div>
      <p className="text-meta text-fg-subtle">{t('execCred.desc')}</p>
      {!canEdit && <p className="text-meta text-fg-subtle">{t('execCred.readOnly')}</p>}
      {keyNote && <p role="status" data-testid="exec-key-note" className="text-meta text-success">{t(keyNote === 'added' ? 'execKey.add.done' : 'execKey.replace.done')}</p>}
      {data === null && <p className="text-meta text-fg-muted">{t('execCred.loading')}</p>}
      {data === 'error' && <p role="note" data-testid="exec-credentials-error" className="text-meta text-fg-muted">{t('execCred.loadFailed')}</p>}
      {/* 목록을 읽는 중·못 읽었을 때도 풀 순서 칸은 선다 — 감추면 「이 앱에 그런 기능이 없다」로 읽힌다. */}
      {(data === null || data === 'error') && localExtra}
      {failed && <p role="alert" data-testid={failed === 'stale' ? 'exec-credentials-stale' : 'exec-credentials-save-failed'} className="text-meta text-danger">{t(failed === 'stale' ? 'execCred.orderStale' : 'execCred.saveFailed')}</p>}
      {data !== null && data !== 'error' && (() => {
        const allowedById = new Map(data.allowed.map((r) => [r.id, r]));
        const addableKinds = KINDS.filter((kind) => data.all.some((r) => r.kind === kind && !allowedById.has(r.id)));
        const local = data.all.find((r) => r.kind === 'local');
        const blocked = data.configured && data.allowed.length === 0;
        // 순서 칸(`position`)은 새 서버만 싣는다 — 있을 때만 순서 바꾸기 길을 부른다. 없으면(옛 서버) 기본 줄을 맨 앞에 그린다.
        const canOrder = data.allowed.length > 0 && data.allowed.every((r) => typeof r.position === 'number');
        const ordered = [...data.allowed].sort((a, b) => (canOrder
          ? (a.position as number) - (b.position as number)
          : Number(b.isDefault === true) - Number(a.isDefault === true)));
        const ids = ordered.map((r) => r.id);
        const move = (from: number, to: number) => {
          const next = [...ids];
          const [id] = next.splice(from, 1);
          if (id === undefined) return;
          next.splice(to, 0, id);
          // 400 = 보낸 줄 묶음이 서버의 허용 목록과 다르다(다른 창에서 더하거나 뺌) — 권한 문제와 갈라 적는다.
          void run((api) => api.setAgentExecCredentialOrder(agentId, next), true);
        };
        // 단계(X7) — 서버가 단계를 답한 때만. 목록에 있는데 단계 답에 없는 줄(그 사이 더해짐)은 맨 뒤(100)로 본다.
        const tiers = data.tiers;
        const tierOf = (id: string) => tiers?.get(id) ?? TIER_LAST;
        const choices = tiers ? tierChoices(ordered.length, ordered.map((r) => tierOf(r.id))) : [];
        const tierText = (n: number) => (n === TIER_LAST ? t('execCred.tier.last') : t('execCred.tier.n', { n }));
        const setTier = (id: string, tier: number) => {
          const next = ordered.map((r) => ({ credentialId: r.id, tier: r.id === id ? tier : tierOf(r.id) }));
          // 400 = 보낸 줄 묶음이 서버의 허용 목록과 다르다 — 순서 바꾸기와 같은 문구로 다시 읽는다.
          void run((api) => api.setAgentExecCredentialTiers(agentId, next), true);
        };
        const rowName = (row: ExecCredentialRow) => (row.kind === 'local' ? t('execCred.localName') : row.name);
        const meta = (row: ExecCredentialRow) => (
          <>
            {row.kind === 'local' && <span>{t('execCred.localMeta', { harness })}</span>}
            {row.kind !== 'local' && row.harnesses.length > 0 && <span>{t('execCred.harnesses', { list: row.harnesses.join(' · ') })}</span>}
            {row.kind === 'pool' && (row.poolName
              ? <span>{t('execCred.poolMeta', { pool: row.poolName })}</span>
              : <span>{t('execCred.poolHidden')}</span>)}
            {row.kind === 'pool' && typeof row.presenceDevices === 'number' && (
              <span data-testid={`exec-credential-presence-${row.id}`}>{t('execCred.presenceDevices', { n: row.presenceDevices })}</span>
            )}
            {!row.usable && <span>{row.kind === 'key' ? t('execCred.unusable.key') : t('execCred.unusable.pool')}</span>}
          </>
        );
        // 기기 설정이 실제로 쓰이는 때만 띠가 답이다 — 남아 있기만 하고 안 쓰이면 목록이 평소대로 말한다.
        const laneWins = laneActive && execLocalRuns(data.configured, data.allowed);
        const tag = 'rounded-row border border-border px-1.5 text-meta font-normal text-fg-muted';
        // 1번(기본) 줄이 못 쓰이면 서버는 그 턴을 막는다 — 넘김은 한도와 「이 기기엔 없는 풀」만 건너뛴다.
        // 순서는 막지 않고(잠깐 못 쓰는 줄을 앞에 둔 순서도 뜻이 있다) 경고만 한다. 기기 설정으로 도는 동안은 띠가 답이다.
        const head = ordered.find((r, i) => (canOrder ? i === 0 : r.isDefault === true));
        const headDown = !laneWins && head !== undefined && (!head.usable || !credentialFitsHarness(head, harness));
        const hasLocalRow = ordered.some((r) => r.kind === 'local');
        // 기기를 더할 때 함께 넣을 수 있는 줄: 아직 목록에 없고, 쓸 수 있고, 이 하네스에 맞는 것. 풀 줄은 그 기기의 풀만.
        // 최종 판정은 서버다(`usable_on`) — 여기는 고를 거리를 좁힐 뿐이다.
        const lineChoices = (operatorId: string) => data.all
          .filter((r) => !allowedById.has(r.id) && r.usable && credentialFitsHarness(r, harness)
            && (r.kind !== 'pool' || poolMaybeOn(r, operatorId)))
          .map((r) => ({ id: r.id, name: `${rowName(r)} · ${kindLabel(r.kind)}`, kind: r.kind }));
        const newThread = (operatorId: string): string | false | null => {
          const nt = data.deviceThreads?.get(operatorId);
          if (!nt) return null;
          if (nt.blocked) return false;
          const idx = nt.credentialId ? ordered.findIndex((r) => r.id === nt.credentialId) : -1;
          const hit = idx >= 0 ? ordered[idx] : undefined;
          // 기기 칸의 로컬 줄은 「이 기기 로그인」이다 — 더한 기기에서 「배정 기기의…」라고 읽히면 틀린 말이 된다.
          if (hit) return `${idx + 1} ${hit.kind === 'local' ? t('agents.devices.localLine') : rowName(hit)}`;
          return nt.local ? t('agents.devices.localLine') : null;
        };
        // 아직 더하지 않은 기기에서 지금 목록의 줄을 하나라도 쓸 수 있나 — 로컬 줄은 어느 기기든, 풀 줄은 그 기기의 풀만.
        // 키 줄은 기기 주인에 달려 여기서 알 수 없다 → 키 줄이 있으면 「모름」(서버 거절이 줄 고르기를 연다).
        const lineless = (operatorId: string): boolean => ordered.length > 0
          && !ordered.some((r) => r.kind === 'key' || r.kind === 'local' || (r.kind === 'pool' && poolMaybeOn(r, operatorId)));
        const removingRow = removing ? ordered.find((r) => r.id === removing) : undefined;
        const removingIdx = removingRow ? ordered.indexOf(removingRow) : -1;
        const now = Date.now();
        const iconBtn = 'inline-flex min-h-7 min-w-7 items-center justify-center rounded-row px-1.5 py-0.5 text-meta text-fg-muted hover:bg-surface-sunken disabled:opacity-30';
        return (
          <>
            {!data.configured && (
              <div role="note" data-testid="exec-credentials-unset" className="rounded-row border border-border bg-surface-sunken px-3 py-2 text-meta text-fg-muted">
                <b>{t('execCred.note.unset.title')}</b>
                <br />
                {t('execCred.note.unset.body')}
              </div>
            )}
            {blocked && (
              <div role="alert" data-testid="exec-credentials-blocked" className="flex flex-wrap items-start gap-3 rounded-row border border-danger-border bg-danger-surface px-3 py-2 text-meta text-danger">
                <div className="min-w-0 flex-1">
                  <b>{t('execCred.note.blocked.title')}</b>
                  <br />
                  {t('execCred.note.blocked.body')}
                </div>
                {canEdit && local && (
                  <button
                    type="button"
                    disabled={busy}
                    data-testid="exec-credentials-run-local"
                    className="rounded-row bg-accent px-3 py-1 text-meta font-medium text-fg-on-strong hover:bg-accent-hover disabled:opacity-50"
                    onClick={() => void run(async (api) => {
                      await api.allowAgentExecCredential(agentId, local.id);
                      await api.setAgentExecCredentialDefault(agentId, local.id);
                    })}
                  >
                    {t('execCred.note.blocked.action')}
                  </button>
                )}
              </div>
            )}
            {headDown && head && (
              <div data-testid="exec-credentials-head-down" className="rounded-row bg-warning-surface px-3 py-2 text-meta text-warning [overflow-wrap:anywhere]">
                {t('execCred.note.headDown', { name: rowName(head) })}
              </div>
            )}
            {/* 두 경고는 탭을 열 때마다 그려지는 고정 안내다 — 띠의 같은 경고처럼 role 을 달지 않는다(designer n1). */}
            {/* 키 줄로 돌 때도 키는 턴 env 로 하네스에 간다 — 기기 설정 때 띠가 하던 경고를 목록이 잇는다(security f1). */}
            {!laneWins && stdioServers.length > 0 && execHeadKind(data.allowed, harness) === 'key' && (
              <div data-testid="exec-credentials-stdio-warn" className="rounded-row bg-warning-surface px-3 py-2 text-meta text-warning [overflow-wrap:anywhere]">
                {t('agents.lane.stdioWarn')}{' '}
                {t('agents.lane.stdioAttached', { n: stdioServers.length, names: stdioServers.join(', ') })}
                {onOpenPermissions && (
                  <>{' '}<button type="button" className="underline" onClick={onOpenPermissions}>{t('agents.lane.detachInPermissions')}</button></>
                )}
              </div>
            )}
            {addingKey > 0 && (
              <AddExecKeyForm agentId={agentId} harness={harness} lineNumber={ordered.length + 1} unset={!data.configured} again={addingKey}
                canCustomAddress={devices?.isAdmin ?? false}
                onDone={(made, id) => { setAddingKey(0); if (made) { setKeyNote('added'); setFreshId(id ?? null); void load(); } }} />
            )}
            {tiers && ordered.length > 0 && (
              <p data-testid="exec-credentials-tier-desc" className="text-meta text-fg-subtle">{t('execCred.tier.desc')}</p>
            )}
            {ordered.length > 0 && (
              <ol data-testid="exec-credentials-order" aria-label={t('execCred.title')} className="space-y-1.5">
                {ordered.map((row, i) => {
                  const fits = credentialFitsHarness(row, harness);
                  const name = rowName(row);
                  const first = i === 0;
                  // 옛 서버에는 순서가 없다 — 첫 줄이라고 기본이 아니다. 서버가 기본이라 한 줄만 기본이다.
                  const isDefault = canOrder ? first : row.isDefault === true;
                  const status = data.lines?.get(row.id);
                  // 서버가 「어느 기기에서도 못 쓴다」고 한 줄은 「지금 씀」이 아니다 — 같은 줄에서 두 말을 하지 않는다.
                  const allOff = !!status && status.devices.length > 0 && status.devices.every((d) => !d.usable);
                  const inUse = !laneWins && isDefault && row.usable && fits && !allOff;
                  // 대표 까닭: 「다른 기기의 풀」은 정상이라 다른 까닭이 있으면 그것을 적는다. 하네스 불일치는 위 줄이 이미 말한다.
                  const offWhy = allOff ? (status.devices.find((d) => d.why !== 'other_device') ?? status.devices[0])?.why : undefined;
                  const showWhy = allOff && !(offWhy === 'harness_mismatch' && !fits);
                  const keyLine = row.kind === 'key' ? data.keyLines.get(row.id) : undefined;
                  // 「넣기」 줄만 값을 바꿀 수 있다. 모르는 키 줄(연결을 못 읽는 주인)에도 단추는 선다 — 옛 줄이면 서버가 거절한다.
                  const canReplace = row.kind === 'key' && keyLine?.entered !== false;
                  const mark = limitMark(status, now);
                  const fresh = row.id === freshId;
                  return (
                    <li key={row.id} ref={fresh ? freshRef : undefined} data-testid={`exec-credential-${row.id}`} data-now={inUse ? 'true' : 'false'} data-fresh={fresh ? 'true' : undefined}
                      className={`flex flex-wrap items-start gap-x-3 gap-y-1 rounded-row border px-3 py-2 ${fresh ? 'ring-2 ring-accent ' : ''}${!row.usable || allOff ? 'border-danger-border bg-danger-surface' : 'border-border bg-surface-raised'}`}>
                      {/* 「지금 씀」은 알약 하나로만 말한다(designer s415 A) — 줄 바탕·번호를 주황으로 칠하지 않는다. */}
                      <span aria-hidden className="mt-0.5 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full border border-border text-meta font-semibold text-fg-muted">{i + 1}</span>
                      <div className="min-w-0 flex-1 basis-48">
                        <div className="flex flex-wrap items-baseline gap-1.5 text-body font-medium [overflow-wrap:anywhere]">
                          {canRenamePool(row, data.myOperators)
                            ? <PoolRowName row={row} onSaved={load} />
                            : name}
                          <span className={tag}>{kindLabel(row.kind)}</span>
                          {tiers && !canEdit && (
                            <span data-testid={`exec-credential-tier-${row.id}`} className={tag}>{tierText(tierOf(row.id))}</span>
                          )}
                          {inUse && <span className="rounded-row bg-accent px-1.5 text-meta font-semibold text-fg-on-strong">{t('execCred.inUse')}</span>}
                          {!row.usable && (
                            <span className="rounded-row border border-danger-border bg-danger-surface px-1.5 text-meta font-normal text-danger">{t('execCred.unusable')}</span>
                          )}
                          {mark && (
                            <span data-testid={`exec-credential-limit-${row.id}`} className="rounded-row border border-border bg-surface-sunken px-1.5 text-meta font-normal text-fg-muted">
                              {t(mark.reason === 'keyCap' ? 'execCred.limit.keyCap' : mark.reason === 'other' ? 'execCred.limit.other' : row.kind === 'key' ? 'execCred.limit.quotaKey' : 'execCred.limit.quota',
                                { until: limitUntilText(mark.until, now, locale) })}
                            </span>
                          )}
                        </div>
                        <div className="flex flex-wrap gap-x-2 text-meta text-fg-muted [overflow-wrap:anywhere]">{meta(row)}</div>
                        {!fits && (
                          <div data-testid={`exec-credential-reason-${row.id}`} className="text-meta text-fg-muted">
                            {t('execCred.harnessMismatch', { harness })}
                          </div>
                        )}
                        {/* 줄 상태(AG1) — 이 줄을 어느 기기에서 쓸 수 있나. 판정·까닭은 서버 답 그대로다. 기기 이름은 글자로만 그린다. */}
                        {status && status.devices.length > 0 && (
                          <div data-testid={`exec-credential-devices-${row.id}`} className="flex flex-wrap items-baseline gap-x-2 text-meta text-fg-muted [overflow-wrap:anywhere]">
                            <span>{t('execCred.devices')}</span>
                            {status.devices.map((d) => {
                              const device = data.opNames.get(d.operatorId) ?? t('execCred.device.unknown');
                              const say = d.usable ? t('execCred.device.ok', { name: device }) : t('execCred.device.no', { name: device, why: whyText(d.why) });
                              return (
                                <span key={d.operatorId} data-usable={d.usable ? 'true' : 'false'} title={say} className={d.usable ? 'text-fg' : 'text-fg-subtle'}>
                                  <span aria-hidden>{d.usable ? '✓' : '✕'} {device}</span>
                                  <span className="sr-only">{say}</span>
                                </span>
                              );
                            })}
                          </div>
                        )}
                        {/* 어느 기기에서도 못 쓰는 줄은 까닭을 줄로 적는다 — 칩의 title 만으로는 왜 막혔는지 읽히지 않는다. */}
                        {showWhy && (
                          <div data-testid={`exec-credential-why-${row.id}`} className="text-meta text-danger">
                            {whyText(offWhy)}
                          </div>
                        )}
                        {status && status.humanPins > 0 && (
                          <div data-testid={`exec-credential-pins-${row.id}`} className="text-meta text-fg-muted">
                            {t('execCred.humanPins', { n: status.humanPins })}
                          </div>
                        )}
                      </div>
                      {canEdit && (
                        <div className="flex shrink-0 items-center gap-0.5 whitespace-nowrap">
                          {tiers && (
                            <select data-testid={`exec-credential-tier-${row.id}`} disabled={busy} value={tierOf(row.id)}
                              aria-label={t('execCred.tier.aria', { name })} title={t('execCred.tier.aria', { name })}
                              className="min-h-7 rounded-row border border-border bg-surface-raised px-1 text-meta text-fg"
                              onChange={(e) => setTier(row.id, Number(e.target.value))}>
                              {choices.map((n) => <option key={n} value={n}>{tierText(n)}</option>)}
                            </select>
                          )}
                          {canOrder ? (
                            <>
                              <button type="button" className={iconBtn} disabled={busy || first} data-testid={`exec-credential-up-${row.id}`}
                                aria-label={t('execCred.move.up', { name })} title={t('execCred.move.up', { name })} onClick={() => move(i, i - 1)}>↑</button>
                              <button type="button" className={iconBtn} disabled={busy || i === ordered.length - 1} data-testid={`exec-credential-down-${row.id}`}
                                aria-label={t('execCred.move.down', { name })} title={t('execCred.move.down', { name })} onClick={() => move(i, i + 1)}>↓</button>
                            </>
                          ) : !isDefault && row.usable && fits && (
                            <button type="button" className="min-h-7 px-1.5 text-meta text-link hover:underline" disabled={busy} data-testid={`exec-credential-top-${row.id}`}
                              aria-label={t('execCred.defaultAria', { name })} onClick={() => void run((api) => api.setAgentExecCredentialDefault(agentId, row.id))}>{t('execCred.move.top')}</button>
                          )}
                          {canReplace && (
                            <button type="button" disabled={busy} className="min-h-7 px-1.5 text-meta text-link hover:underline" data-testid={`exec-key-replace-open-${row.id}`}
                              aria-label={t('execKey.replace.aria', { name })} onClick={() => { setKeyNote(null); setFreshId(null); setReplacing(replacing === row.id ? null : row.id); }}>
                              {t('execKey.replace.open')}
                            </button>
                          )}
                          {/* 키 줄은 빼기 전에 한 번 묻는다 — 「넣기」 줄이면 키도 함께 지워진다(K6). 풀·로컬 줄은 목록에서만 빠진다. */}
                          <button type="button" disabled={busy} className="min-h-7 px-1.5 text-meta text-link hover:underline" data-testid={`exec-credential-remove-${row.id}`}
                            aria-label={t('execCred.removeAria', { name })} onClick={() => (row.kind === 'key' && row.keyLinkId
                              ? setRemoving(row.id)
                              : void run((api) => api.disallowAgentExecCredential(agentId, row.id)))}>
                            {t('execCred.remove')}
                          </button>
                        </div>
                      )}
                      {row.kind === 'local' && localExtra && <div className="min-w-0 basis-full">{localExtra}</div>}
                      {replacing === row.id && (
                        <ReplaceExecKeyForm agentId={agentId} credentialId={row.id} lineNumber={i + 1}
                          onDone={(done) => { setReplacing(null); if (done) { setKeyNote('replaced'); void load(); } }} />
                      )}
                    </li>
                  );
                })}
              </ol>
            )}
            {!hasLocalRow && localExtra}
            {/* 빈 묶음은 그리지 않는다(designer s415 B) — 「0 · 모두 넣었다」·「키 줄이 없다」 같은 줄은 할 일이 없는 개발 낱말이다.
                묶음이 다 비면 제목째 숨긴다. */}
            {addableKinds.length > 0 && (<>
            <div className="pt-1 text-meta font-semibold text-fg-muted">{t('execCred.others')}</div>
            <div className="rounded-row border border-border bg-surface-raised">
              {addableKinds.map((kind) => {
                const rows = data.all.filter((r) => r.kind === kind && !allowedById.has(r.id));
                return (
                  <div key={kind} data-testid={`exec-credentials-group-${kind}`} className="border-t border-border first:border-t-0">
                    <div className="flex items-center gap-2 px-4 pb-1 pt-2 text-meta font-semibold text-fg-muted">
                      {groupLabel(kind)} <span className="font-normal text-fg-subtle">{rows.length}</span>
                    </div>
                    {rows.map((row) => {
                      const fits = credentialFitsHarness(row, harness);
                      const name = rowName(row);
                      const dim = !fits;
                      return (
                        <div key={row.id} data-testid={`exec-credential-${row.id}`} data-dim={dim ? 'true' : 'false'}
                          className="flex flex-wrap items-start gap-x-3 gap-y-1 border-t border-border px-4 py-2 first:border-t-0">
                          <div className={`min-w-0 flex-1 basis-48 ${dim ? 'opacity-50' : ''}`}>
                            <div className="flex flex-wrap items-baseline gap-1.5 text-body font-medium [overflow-wrap:anywhere]">
                              {canRenamePool(row, data.myOperators)
                                ? <PoolRowName row={row} onSaved={load} />
                                : name}
                              <span className={tag}>{kindLabel(row.kind)}</span>
                              {!row.usable && (
                                <span className="rounded-row border border-danger-border bg-danger-surface px-1.5 text-meta font-normal text-danger">{t('execCred.unusable')}</span>
                              )}
                              {row.kind === 'local' && !data.configured && (
                                <span className="rounded-row border border-dashed border-border px-1.5 text-meta font-normal text-fg-subtle">{t('execCred.runsNow')}</span>
                              )}
                            </div>
                            <div className="flex flex-wrap gap-x-2 text-meta text-fg-muted [overflow-wrap:anywhere]">{meta(row)}</div>
                          </div>
                          {canEdit && (
                            <button type="button" data-testid={`exec-credential-add-${row.id}`} disabled={busy || !fits || !row.usable}
                              aria-label={t('execCred.addAria', { name })} className="shrink-0 px-1.5 text-meta text-link hover:underline disabled:opacity-40 disabled:no-underline"
                              onClick={() => void run((api) => api.allowAgentExecCredential(agentId, row.id))}>
                              {t('execCred.add')}
                            </button>
                          )}
                          {!fits && (
                            <div data-testid={`exec-credential-reason-${row.id}`} className="basis-full text-meta text-fg-muted">
                              {t('execCred.harnessMismatch', { harness })}
                            </div>
                          )}
                        </div>
                      );
                    })}
                  </div>
                );
              })}
            </div>
            </>)}
            {/* 목록 → 더할 자격 → 도는 기기: 순서 정하기와 줄 더하기는 한 동선이라 기기 칸이 그 사이를 가르지 않는다(designer). */}
            {devices && (
              <ExtraDevicesSection
                agentId={agentId}
                assignedOperatorId={devices.assignedOperatorId}
                operators={devices.operators}
                isAdmin={devices.isAdmin}
                myId={devices.myId}
                disabled={devices.disabled || busy}
                lineChoices={lineChoices}
                newThread={newThread}
                lineless={lineless}
                onAddKey={canEdit ? () => { setKeyNote(null); setFreshId(null); setAddingKey((n) => n + 1); } : undefined}
                onChanged={() => void load()}
              />
            )}
            {removingRow && (() => {
              const kl = data.keyLines.get(removingRow.id);
              const pins = data.lines?.get(removingRow.id)?.humanPins ?? 0;
              const what = kl === undefined ? t('execKey.remove.unknown')
                : kl.entered ? t('execKey.remove.withKey')
                  : kl.secretName ? t('execKey.remove.legacy', { name: kl.secretName }) : t('execKey.remove.legacyNoName');
              return (
                <ConfirmDialog
                  title={t('execKey.remove.title', { n: String(removingIdx + 1), name: rowName(removingRow) })}
                  detailKind="note"
                  detail={<>{what}{pins > 0 && <><br />{t('execKey.remove.pins', { n: String(pins) })}</>}</>}
                  confirmLabel={kl?.entered ? t('execKey.remove.confirmWithKey') : t('execKey.remove.confirm')}
                  cancelLabel={t('execKey.cancel')}
                  danger
                  busy={busy}
                  onCancel={() => setRemoving(null)}
                  onConfirm={() => { const id = removingRow.id; void run((api) => api.disallowAgentExecCredential(agentId, id)).then(() => setRemoving(null)); }}
                />
              );
            })()}
          </>
        );
      })()}
    </section>
  );
}

/**
 * 풀 줄 이름 — 오퍼레이터 주인에게만 연필이 선다(Operators 이름 바꾸기와 같은 꼴). 저장하면 목록을 다시 읽는다.
 * 편집 칸은 줄 안에서 늘어나기만 한다(`flex-1`·`max-w-sm`) — `w-full` 이면 뒤의 「풀」 태그가 아랫줄로 밀린다.
 * 실패해도 친 글자는 그대로 둔다(테두리는 danger). 409 는 「같은 이름이 있다」, 그 밖(403·405·네트워크)은 한 줄로 알린다.
 */
function PoolRowName({ row, onSaved }: { row: ExecCredentialRow; onSaved: () => Promise<void> }) {
  const t = useT();
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const cancel = () => { setDraft(null); setError(null); };
  const save = async (raw: string) => {
    if (saving) return;
    const name = raw.trim();
    // 비었거나 바뀐 것이 없으면 요청 없이 닫는다 — 칸 밖을 누를 때마다 감사가 쌓이지 않게.
    if (name === '' || name === row.name) { cancel(); return; }
    setSaving(true);
    setError(null);
    try {
      await getController().api.renameExecCredential(row.id, name);
      await onSaved();
      setDraft(null);
    } catch (e) {
      setError(e instanceof ApiError && e.status === 409 ? t('execCred.rename.duplicate') : t('execCred.rename.failed'));
    } finally {
      setSaving(false);
    }
  };
  if (draft === null) {
    return (
      <span className="group inline-flex min-w-0 items-center gap-1">
        <span className="min-w-0 truncate">{row.name}</span>
        <button
          type="button"
          data-testid={`exec-credential-rename-${row.id}`}
          aria-label={t('execCred.rename.action', { name: row.name })}
          title={t('execCred.rename.action', { name: row.name })}
          className="shrink-0 rounded-row p-0.5 text-fg-subtle opacity-60 hover:bg-surface-sunken hover:opacity-100"
          onClick={() => { setError(null); setDraft(row.name); }}
        >
          <svg aria-hidden width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
            <path d="M11.5 2.5l2 2L6 12H4v-2z" />
          </svg>
        </button>
      </span>
    );
  }
  const hintId = `exec-credential-rename-hint-${row.id}`;
  return (
    <span className="flex min-w-0 max-w-sm flex-1 basis-48 flex-col font-normal">
      <input
        autoFocus
        data-testid={`exec-credential-rename-input-${row.id}`}
        aria-label={t('execCred.rename.label')}
        aria-describedby={hintId}
        aria-invalid={error ? true : undefined}
        className={`w-full rounded-row border bg-surface px-2 py-1 font-medium text-fg ${error ? 'border-danger' : 'border-accent'}`}
        maxLength={CRED_NAME_MAX}
        value={draft}
        disabled={saving}
        onFocus={(e) => e.currentTarget.select()}
        onChange={(e) => { setError(null); setDraft(e.target.value); }}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return; // 한글 조합 중 Enter 는 글자 확정이다
          if (e.key === 'Enter') { e.preventDefault(); void save(draft); }
          if (e.key === 'Escape') { e.preventDefault(); cancel(); }
        }}
        // 실패한 뒤의 blur 는 다시 저장하지 않는다 — 빨간 줄을 읽는 사이 같은 요청이 되풀이된다.
        onBlur={() => { if (!error) void save(draft); }}
      />
      <span id={hintId} className="mt-1 block text-meta text-fg-subtle">{t('execCred.rename.hint')}</span>
      {error && <span role="alert" data-testid={`exec-credential-rename-error-${row.id}`} className="mt-1 block text-meta text-danger">{error}</span>}
    </span>
  );
}
