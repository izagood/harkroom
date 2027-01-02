/**
 * 에이전트 상세 「실행」 탭 › 쓸 자격(CR7, designer 시안 v1 A·B · P4 단계 그룹 시안 v3).
 *
 * - **단계 그룹(P4, 서버 `GET …/credential-tiers`)**: 단계 고르기가 켜진 서버가 그룹을 답하면, 단계(Tier)를 위에서부터
 *   차례로 쌓인 그룹으로 그린다. 그룹 안에는 풀·API 키·로컬 줄을 섞어 담고, 그룹 안 순서는 없다(서버가 점수로 고른다, D1).
 *   단계 머리에는 이름·줄 수·↑↓·⋯ 만 둔다. 뒤 단계로 넘어갔거나 넘어갔는지 모르면 단계들 위에 알림이 선다(`lib/tierUse.ts`).
 *   빈 단계는 화면에서만 있다 — 저장하면 서버가 빼고 1..n 으로 다시 매긴다(D2). 줄 옮기기는 끌어다 놓기 또는 줄의 「옮기기」.
 *   쓰기는 그 에이전트의 소유자만(관리자도 못 함) — 그 밖의 사람에게는 같은 그룹을 읽기로만 그린다.
 * - 그룹 답이 없으면(꺼짐 409·옛 서버 404·소유자·관리자 아님 403·실패) 지금처럼 **순서 있는 목록 하나**로 그린다 —
 *   1번이 기본이고 ↑·↓ 로 순서를 바꾼다(`PUT …/credentials/order`, 목록 답에 `position` 이 올 때만). 옛 서버(`position`
 *   없음)는 「맨 위로」(= 기본 정하기)만 선다. 순서 저장이 400 이면(다른 창에서 목록이 바뀜) 「목록이 바뀌었다」고 적고 다시 읽는다.
 * - 「지금 씀」·기기 칸 「새 스레드」는 그리지 않는다(P4, 시안 v3) — 단계 고르기 결과를 다시 보여 주는 것이라 기기가 단계를
 *   정하는 것처럼 읽힌다. 대신 줄마다 **상태 배지**(쓸 수 있음 / 한도 · 풀리는 때 / 로그인 끊김 / 비밀 부여 없음 / 쓸 수 없음)를
 *   단다 — 「왜 다음 단계로 넘어가나」를 이 탭에서 볼 수 있는 자리다. 그 턴이 실제로 무엇으로 돌았는지는 스레드의 ⤵⤴ 줄이 말한다.
 * - 빈 상태는 둘이고 뜻이 반대다: 한 번도 설정 안 함(`configured: false`) = 로컬로 돈다(설명) ·
 *   설정했는데 비었음 = 막힘(빨강 + 「배정 기기 로컬로 돌리기」 한 버튼 = 로컬 체크 + 기본).
 * - 못 쓰는 줄은 목록에서 빼지 않는다 — 「쓸 수 없음」으로 남긴다. 이 에이전트의 하네스로 못 쓰는 줄은 흐리게 + 까닭.
 *   H7(H0 「에이전트 하나 · 하네스 여럿」): 서버가 줄 하네스로 고르면(`lineHarness`) 흐림·「이 하네스로 못 쓴다」를 그리지 않는다 —
 *   줄이 자기 하네스를 정한다. 줄마다 **하네스 칩**을 달고, 그 하네스가 깔린 기기가 없으면 상태 배지가 「깔린 기기 없음」이다.
 * - 로컬 줄은 둘이다: **옛 로컬**(기기·하네스 없음 = 배정 기기 로그인)과 **기기 로그인 줄**(C4 — 기기 하나·하네스 하나, 서버가
 *   `<하네스> login <6자>` 로 이름 짓는다). 기기 로그인 줄이 보이면 옛 줄에 「옛 로컬」 표지를 달아 둘이 겹쳐 읽히지 않게 한다.
 * - 쓰기는 누를 때마다 바로 서버에 간다(저장 바와 따로다). 고칠 수 있는 사람은 그 에이전트의 소유자뿐이다.
 * - 줄 상태(AG1, `GET …/lines`): 허용 줄마다 「기기: ✓ 쓸 수 있는 기기 ✕ 못 쓰는 기기」와 사람이 선호한 스레드 수를 그린다.
 *   판정은 서버가 한다 — 화면은 까닭 코드를 문구로 옮길 뿐이다. 답이 없으면(옛 서버·주인 아님·실패) 그 칸만 빠진다.
 * - 풀 줄 이름 바꾸기(N14e, 서버 s308 ①): 그 오퍼레이터의 **주인**에게만 연필이 선다. `poolName` 은 관리자에게도
 *   오므로 그것으로 가르지 않고 `GET /operators` 의 `ownerAccountId` 로 가른다(관리자는 서버가 403). 편집은 Operators
 *   이름 바꾸기와 같은 인라인 꼴이다 — Enter·칸 밖 = 저장, Esc = 취소, 비우면 그대로. 이름은 글자로만 그린다.
 * - 한도 표지(RT9, 서버 `limit`): 한도에 걸린 줄의 상태 배지는 「구독 한도 — hh:mm까지」다. 풀 줄은 그 기기 주인이 넣은
 *   줄일 때만 그린다(`limitMark`).
 * - 실행 자격 화면 개선 P3(2026-12-10): 맨 위 띠가 「이 에이전트는 <기기>에서 <하네스>로 돈다」를 말한다. 풀 줄은 기기 상태(`state`)를
 *   싣는 서버면 공용 `PoolCard`(접힘)로 그리고, 「이 기기」 파란 테 = **에이전트가 도는 기기**(배정 기기)다. 로그아웃·오류 기기의
 *   까닭은 칩 아래 한 줄로 늘 보인다. 「더할 수 있는 자격」은 종류별 탭(API 키·구독 풀·기기 로그인)이고 기기 로그인은 기기별로
 *   묶는다. 에이전트 하네스로 못 쓰는 줄은 기본으로 숨기고 「n개 숨김 — 보이기」로 연다.
 * - 거절 까닭(시안 2판): 실패는 **누른 줄 바로 아래**에 짧은 한 줄로 서고 긴 설명은 「자세히」다(`ReasonNote`). 실패하면 먼저 목록을
 *   다시 읽어, 하려던 것이 이미 돼 있으면 실패를 보이지 않는다. 풀이 다른 기기에만 있다고 **확실히 알 때만** [추가]를 미리 끈다
 *   (`lib/poolPlace.ts`). 기기 목록을 다시 읽지 못하면 전에 읽은 이름은 두고 켜짐 여부만 모르는 것으로 돌린다.
 */
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type DragEvent, type ReactNode } from 'react';
import type { AgentModelOptions, OperatorView } from '@harkroom/shared';
import { AgentDevicePick } from './AgentDevicePick';
import { ExtraDevicesSection, type AddDevicesMode } from './ExtraDevicesSection';
import { ReasonNote, type ReasonAction } from './ReasonNote';
import { EditExecKeyForm } from './EditExecKeyForm';
import { LineModelRow } from './LineModel';
import { PreferConnection } from './PreferConnection';
import { AddExecKeyForm, harnessName } from './ExecKeyForms';
import { boundElsewhere, KeyDevicesForm, KeyDevicesNote } from './KeyDevicesForm';
import { clock } from './AgentPoolChain';
import { ConfirmDialog } from '../ConfirmDialog';
import { CredentialKindBadge, KIND_STRIPE, PoolCard } from './PoolCard';
import { deviceWhyKey, hasRunnerNote, notOnDevice, type PoolDevice } from './DeviceChip';
import { Menu } from '../Menu';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { ApiError, canRenamePool, poolHolderCount, poolHolders, poolMaybeOn, type CredentialPreference, type CredentialPreferenceKind, type ExecCredentialRow, type ExecLinesView, type ExecLineStatus } from '../../lib/api';
import type { DeviceRunner } from '../../lib/deviceRunner';
import { operatorNameOf } from '../../lib/operatorName';
import { useLocale, useT } from '../../i18n/useT';
import { harnessOpen, useExtraHarnesses } from '../../lib/extraHarnesses';
import { poolPlace, saveFailure, type PoolPlace, type SaveFailure } from '../../lib/poolPlace';
import { deviceLive, rowUse, tierUse, type RowUse, type TierUse } from '../../lib/tierUse';
import { orderSteps, prefKindOf } from '../../lib/prefOrder';
import type { LocalUsage } from '../../lib/localUsage';
import { execLineNames } from '../../lib/execLineName';
import { serviceName } from './serviceName';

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

const KINDS = ['pool', 'local', 'key'] as const;
type Kind = (typeof KINDS)[number];

/** 옛 로컬 줄 — 기기·하네스가 없는 로컬 줄(배정 기기 로그인). C4 기기 로그인 줄은 하네스 하나를 갖는다. */
export function isLegacyLocal(row: Pick<ExecCredentialRow, 'kind' | 'harnesses'>): boolean {
  return row.kind === 'local' && row.harnesses.length === 0;
}

/**
 * 서버 그룹 답 → 지금 허용 목록의 줄만 남긴 그룹(빈 그룹은 뺀다). 답에 없는 허용 줄(그 사이 더해짐)은 맨 뒤 새 그룹으로 —
 * 서버도 단계를 모르는 줄을 맨 뒤로 본다.
 */
export function tierGroupsOf(groups: readonly (readonly string[])[], allowedIds: readonly string[]): string[][] {
  const allowed = new Set(allowedIds);
  const seen = new Set<string>();
  const out: string[][] = [];
  for (const g of groups) {
    const kept = g.filter((id) => allowed.has(id) && !seen.has(id));
    kept.forEach((id) => seen.add(id));
    if (kept.length > 0) out.push(kept);
  }
  const rest = allowedIds.filter((id) => !seen.has(id));
  if (rest.length > 0) out.push(rest);
  return out;
}

/** 줄 하나를 `to` 번째 단계로 옮긴다(0부터). `to` 가 그룹 수 이상이면 맨 뒤 새 단계. 비게 된 단계는 뺀다(D2). */
export function moveToTier(groups: readonly (readonly string[])[], id: string, to: number): string[][] {
  const next = groups.map((g) => g.filter((x) => x !== id));
  if (to >= next.length) next.push([id]);
  else next[to] = [...next[to]!, id];
  return next.filter((g) => g.length > 0);
}

/** 단계 `i` 와 `j` 의 자리를 바꾼다. */
export function swapTiers(groups: readonly (readonly string[])[], i: number, j: number): string[][] {
  const next = groups.map((g) => [...g]);
  if (i < 0 || j < 0 || i >= next.length || j >= next.length) return next;
  [next[i], next[j]] = [next[j]!, next[i]!];
  return next;
}

/** 단계 `i` 를 바로 위 단계에 합친다. */
export function mergeIntoAbove(groups: readonly (readonly string[])[], i: number): string[][] {
  if (i <= 0 || i >= groups.length) return groups.map((g) => [...g]);
  const next = groups.map((g) => [...g]);
  next[i - 1] = [...next[i - 1]!, ...next[i]!];
  next.splice(i, 1);
  return next;
}

/** 줄 상태 배지 갈래 — 한도·가진 기기 없음·비밀 부여 없음·쓸 수 없음·쓸 수 있음. */
export type RowState = 'ok' | 'limit' | 'noDevice' | 'noGrant' | 'notInstalled' | 'unusable';

/**
 * 줄 상태 배지. 판정은 서버가 한 것을 옮길 뿐이다.
 * - 한도 표지가 서 있으면 한도(풀리는 때까지 그 단계에서 빠진다).
 * - 풀이 지금 있는 기기가 없으면(`poolHolderCount`, 단계 고르기 서버만) 가진 기기 없음.
 * - 줄 자체가 못 쓰이거나 이 하네스에 안 맞거나 어느 기기에서도 못 쓰이면 쓸 수 없음 — 까닭이 「부여 없음」이면 그것을 적는다.
 */
export function rowState(row: ExecCredentialRow, status: ExecLineStatus | undefined, limited: boolean, fits: boolean): RowState {
  if (limited) return 'limit';
  if (row.kind === 'pool' && poolHolderCount(row) === 0) return 'noDevice';
  const allOff = !!status && status.devices.length > 0 && status.devices.every((d) => !d.usable);
  if (allOff && status.devices.some((d) => d.why === 'not_granted') && status.devices.every((d) => d.why === 'not_granted' || d.why === 'other_device')) return 'noGrant';
  // H7 — 줄 자체는 멀쩡한데 그 하네스가 깔린 기기가 없다(줄 하네스 서버만 이 까닭을 낸다). 기기에 하네스를 깔면 풀린다.
  if (allOff && row.usable && status.devices.some((d) => d.why === 'harness_not_installed')
    && status.devices.every((d) => d.why === 'harness_not_installed' || d.why === 'other_device')) return 'notInstalled';
  if (!row.usable || !fits || allOff) return 'unusable';
  return 'ok';
}

type Loaded = {
  all: ExecCredentialRow[]; allowed: ExecCredentialRow[]; configured: boolean; myOperators: ReadonlySet<string>;
  /** 줄 상태(AG1) — 줄 id → 기기별 판정. 옛 서버·읽을 수 없는 사람·읽기 실패면 null 이고 그 칸은 그리지 않는다. */
  lines: ReadonlyMap<string, ExecLineStatus> | null;
  opNames: ReadonlyMap<string, string>;
  /** 기기 목록 — 꺼진 기기를 가른다. 다시 읽지 못했으면 전에 읽은 것이다(`opsState`). */
  ops: ReadonlyMap<string, OperatorView>;
  /** `failed` = 한 번도 못 읽음(이름도 모름) · `stale` = 이름은 `opsAt` 에 읽은 것이고 지금 켜져 있는지는 모름. */
  opsState: 'ok' | 'failed' | 'stale';
  opsAt: number;
  /** 풀을 넣을 때 서버가 견주는 기기 — 옛 서버·못 읽음이면 null(모름). */
  poolDevices: readonly string[] | null;
  /** 서버가 한도 표지를 읽었나(`limits: true`). 거짓이면 「한도 없음」이 아니라 「모름」이다. */
  limitsKnown: boolean;
  /** 기기마다 쓸 줄이 하나도 없나(AG1 답의 `devices[].newThread.blocked`) — 답이 없으면 null. */
  deviceBlocked: ReadonlyMap<string, boolean> | null;
  /** 기기마다 이 에이전트의 러너 상태(`devices[].runner`). 싣지 않는 옛 서버면 빈 표, 답이 없으면 null. */
  deviceRunners: ReadonlyMap<string, DeviceRunner> | null;
  /**
   * 키 줄 id → 그 줄의 비밀(RT3). `entered` = 「API 키 넣기」로 만든 줄(빼면 키도 지워지고 값을 바꿀 수 있다) ·
   * false = 옛 키 연결 줄(빼도 비밀은 남는다). 표에 없는 키 줄은 모르는 것이다(키 연결·비밀 목록을 못 읽는 사람).
   */
  keyLines: ReadonlyMap<string, { entered: boolean; secretName: string | null }>;
  /** 단계 그룹(P3·P4) — 단계 순서대로 줄 id 묶음. 단계 고르기가 꺼진 서버·옛 서버·소유자·관리자 아님·실패면 null 이고 한 목록으로 그린다. */
  groups: string[][] | null;
  /** 선호 연결 — 그 기능이 꺼진 서버·옛 서버·읽을 수 없는 사람이면 null 이고 칸을 그리지 않는다. */
  pref: CredentialPreference | null;
  /** H7 — 서버가 줄마다 그 줄의 하네스로 고른다(`lineHarness`). 참이면 줄이 기본 하네스와 달라도 흐리지 않는다. */
  lineHarness: boolean;
  /** 연결마다 모델을 고르는 서버인가. 거짓이면 모델 칸을 그리지 않는다. */
  lineModels: boolean;
};

type OpsPart = Pick<Loaded, 'ops' | 'opNames' | 'myOperators' | 'opsState' | 'opsAt'>;

/** 기기 목록을 읽은 결과를 얹는다. 못 읽었으면(null) 전에 읽은 이름을 남긴다. */
function opsPart(read: readonly OperatorView[] | null, prev: OpsPart | null, myId: string | null): OpsPart {
  if (read === null) {
    if (prev && prev.opsState !== 'failed') return { ops: prev.ops, opNames: prev.opNames, myOperators: prev.myOperators, opsAt: prev.opsAt, opsState: 'stale' };
    return { ops: new Map(), opNames: new Map(), myOperators: new Set(), opsAt: 0, opsState: 'failed' };
  }
  const opNames = new Map<string, string>();
  for (const o of read) { const n = operatorNameOf(o); if (n) opNames.set(o.id, n); }
  return {
    ops: new Map(read.map((o) => [o.id, o])), opNames, opsAt: Date.now(), opsState: 'ok',
    myOperators: new Set(myId ? read.filter((o) => o.ownerAccountId === myId).map((o) => o.id) : []),
  };
}

/** 저장하려던 것 — 실패를 어디에 어떻게 적고, 다시 읽은 목록에서 이미 됐는지를 어떻게 보나. */
interface Saving {
  /** `add` = 더하기 · `change` = 빼기·순서·단계. */
  op: 'add' | 'change';
  /** 누른 줄. 줄이 없는 동작(단계 옮기기 등)이면 null 이고 목록 위에 적는다. */
  id: string | null;
  done: (d: Pick<Loaded, 'allowed' | 'groups' | 'pref'>) => boolean;
  /** 선호 연결을 고른 것 — 실패를 그 칸 아래에 적는다. */
  pref?: true;
  /** 400 이 「그 사이 목록이 바뀜」을 뜻하는 동작인가. */
  staleOn400?: boolean;
}
type Failed = Saving & { why: SaveFailure | 'stale'; retry: () => void };

/** 「다른 기기에만 있음」으로 거절된 풀이 새로 읽은 값에서는 일하는 기기에 있나 — 그러면 그 실패는 풀렸다. */
function deviceSolved(f: Failed, all: readonly ExecCredentialRow[], poolDevices: readonly string[] | undefined): boolean {
  if (f.why !== 'otherDevice') return false;
  const row = all.find((r) => r.id === f.id);
  return row !== undefined && poolPlace(row, poolDevices ?? null)?.kind === 'on';
}

const orderedIds = (rows: readonly ExecCredentialRow[]) => [...rows].sort((a, b) => (a.position ?? 0) - (b.position ?? 0)).map((r) => r.id);
/** 단계끼리의 차례는 견주고, 한 단계 안의 차례는 뜻이 없으니 견주지 않는다. */
const sameGroups = (a: readonly (readonly string[])[] | null, b: readonly (readonly string[])[]) => !!a
  && JSON.stringify(a.map((g) => [...g].sort())) === JSON.stringify(b.map((g) => [...g].sort()));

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

/**
 * 카드에 칩으로 세울 기기 — 이 연결이 있는 기기만(시안 v1). 연결이 없거나 키를 다른 기기에만 준 곳은 뺀다.
 * 하나도 안 남으면 그대로 둔다: 빈 칸으로 두면 왜 못 쓰는지 읽을 수 없다. 에이전트가 도는 기기는 연결이 없어도 남긴다 —
 * 빼면 다른 기기의 칩만 보여 여기서는 못 쓴다는 것을 알 수 없다. `keep` = 연결이 없어도 남길 기기(키를 쓰려고 골랐는데 못 쓰는 기기).
 */
export function connectedDevices(devices: PoolDevice[] | null, runsOn: string | null = null, keep: readonly string[] = []): PoolDevice[] | null {
  if (!devices) return null;
  const on = devices.filter((d) => !notOnDevice(d));
  return on.length > 0 ? devices.filter((d) => on.includes(d) || d.operatorId === runsOn || keep.includes(d.operatorId)) : devices;
}

/** 실행 줄 목록 안에 서는 「도는 기기」 칸(RT6)에 넘길 것 — 배정·오퍼레이터 목록은 부모가 이미 들고 있다. */
export interface ExecDevicesProps {
  assignedOperatorId: string | null;
  operators: OperatorView[] | 'error' | null;
  isAdmin: boolean;
  myId: string | undefined;
  disabled?: boolean;
  /** 「도는 기기」 목록이 기본 기기까지 보이고 있나 — 그동안 부모는 「돌릴 기기」 고르개를 접는다. */
  onListed?: (listed: boolean) => void;
  /** 「도는 기기」 한 줄이 섰나 — 그동안 부모는 「돌릴 기기」 고르개를 접는다. */
  onPicked?: (picked: boolean) => void;
  /** 도는 기기를 연결이 정하는 서버인가. */
  onRunDevice?: (on: boolean) => void;
  onMakeBase?: (operatorId: string) => Promise<string | null>;
  agentName?: string;
  /** 기본 기기 말고 러너가 최근에 돈 기기의 이름. */
  others?: string[];
  onUnassign?: () => Promise<string | null>;
  flash?: boolean;
}

/** 서버의 이름 규칙(`label(n, 64)`)과 같은 길이 — 앞뒤 공백은 서버도 깎는다. */
const CRED_NAME_MAX = 64;

/** 끌어다 놓기에 싣는 자료 종류 — 이 탭의 줄만 받는다(다른 곳에서 끌어온 글자는 무시). */
const DRAG_TYPE = 'application/x-harkroom-exec-credential';

/**
 * H7 — 줄의 칩에 그릴 하네스. 허용 줄은 서버가 실은 줄 하네스(`harness`), 아직 안 넣은 줄은 그 줄이 돌 하네스가 하나뿐일 때 그것
 * (풀·기기 로그인 줄). 키 줄처럼 여럿을 덮거나 옛 로컬처럼 비면 null — 칩을 그리지 않는다.
 */
export function rowHarness(row: Pick<ExecCredentialRow, 'harness' | 'harnesses'>): string | null {
  if (row.harness) return row.harness;
  return row.harnesses.length === 1 ? row.harnesses[0]! : null;
}

/** 화면이 열려 있는 동안 줄 상태를 다시 읽는 간격 — 「지금은 2단계를 쓴다」가 풀린 뒤에도 남지 않게. */
export const LINE_STATUS_POLL_MS = 60_000;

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

const blockedOf = (status: ExecLinesView | null) => (status ? new Map(status.devices.map((d) => [d.operatorId, !!d.newThread.blocked])) : null);
const runnersOf = (status: ExecLinesView | null) => (status ? new Map(status.devices.flatMap((d) => (d.runner ? [[d.operatorId, d.runner] as const] : []))) : null);

/**
 * 줄 상태 답의 기기 판정 → 기기 칩. 서버가 `state` 를 실은 때만(presence 기준 판정 서버) 쓴다 — 옛 서버의 ✓/✕ 로 상태 네 가지를
 * 지어내지 않는다. 기기 이름을 모르면 `noName`(왜 모르는지는 부르는 화면이 안다).
 */
export function poolDevicesOf(status: ExecLineStatus | undefined, opNames: ReadonlyMap<string, string>, noName = '', runners: ReadonlyMap<string, DeviceRunner> | null = null): PoolDevice[] | null {
  if (!status || status.devices.length === 0 || !status.devices.every((d) => d.state !== undefined)) return null;
  return status.devices.map((d) => ({ operatorId: d.operatorId, name: opNames.get(d.operatorId) ?? noName, state: d.state!, reason: d.why, runner: runners?.get(d.operatorId) }));
}

/** 줄 상태의 모양 — 색만으로 가르지 않게 기호가 다르다. */
const LOOK = {
  good: { glyph: '✓', text: 'text-link', mark: 'text-link' },
  rest: { glyph: '–', text: 'text-fg-muted', mark: 'rounded-sm bg-border-strong text-fg' },
  unknown: { glyph: '?', text: 'text-fg-muted', mark: 'rounded-full border border-dashed border-fg-muted text-fg-muted' },
  warn: { glyph: '!', text: 'text-warning', mark: 'rounded-full border border-warning-border text-warning' },
  bad: { glyph: '✕', text: 'text-warning', mark: 'text-warning' },
  over: { glyph: '↓', text: 'text-link', mark: 'rounded-full bg-link text-fg-on-strong' },
} as const;

function Mark({ look }: { look: keyof typeof LOOK }) {
  return (
    <span aria-hidden className={`inline-flex h-4 w-4 shrink-0 items-center justify-center text-meta font-bold leading-none ${LOOK[look].mark}`}>
      {LOOK[look].glyph}
    </span>
  );
}

function RowStateMark({ id, state, look, text }: { id: string; state: string; look: keyof typeof LOOK; text: string }) {
  return (
    <span className={`inline-flex items-center gap-1 text-meta font-normal ${LOOK[look].text}`}>
      <Mark look={look} />
      <span data-testid={`exec-credential-state-${id}`} data-state={state}>{text}</span>
    </span>
  );
}

/** 한도를 다 쓴 줄의 문구. 서버의 때는 24시간에서 잘릴 수 있어 「풀림」이 아니라 「다시 써 봄」이다. 이 기기에서 잰 것이 있으면 종류와 풀리는 때를 적는다. */
function limitText(t: ReturnType<typeof useT>, mark: LimitMark, spent: { by: 'session' | 'weekly'; until: number } | null, now: number, locale: string): string {
  if (mark.reason === 'keyCap') return t('execCred.limit.keyCap', { time: limitUntilText(mark.until, now, locale) });
  if (spent) return t(spent.by === 'weekly' ? 'execCred.limit.weekly' : 'execCred.limit.session', { time: clock(spent.until, locale, now) });
  return t('execCred.limit.reached', { time: limitUntilText(mark.until, now, locale) });
}

/** 넘어감 알림(에이전트 설정 8판) — 뒤 단계를 쓰는 중 · 쓸 수 있는 연결이 없음 · 모름. 넘어가지 않은 것이 확실하면 부르지 않는다. */
function TierUseNotice({ use, name, now, byOrder }: {
  use: TierUse; name: string | null; now: number;
  /** 선호 연결이 순서를 바꿨다 — 단계가 아니라 「실제로 쓰는 순서」의 번호로 말한다. */
  byOrder: boolean;
}) {
  const t = useT();
  const locale = useLocale();
  const retryVars = 'retry' in use && use.retry ? { time: clock(use.retry.at, locale, now), m: use.retry.tier + 1 } : null;
  let title: string;
  let lines: string[];
  if (use.kind === 'over') {
    const n = use.tier + 1;
    const front = use.tier === 1 ? t(byOrder ? 'preferConn.using.frontOne' : 'execCred.using.frontOne') : t(byOrder ? 'preferConn.using.frontMany' : 'execCred.using.frontMany', { last: use.tier });
    title = name !== null ? t(byOrder ? 'preferConn.using.titleOne' : 'execCred.using.titleOne', { n, name }) : t(byOrder ? 'preferConn.using.titleMany' : 'execCred.using.titleMany', { n });
    lines = [
      ...(name === null ? [t(byOrder ? 'preferConn.using.picks' : 'execCred.using.picks', { n, count: use.count })] : []),
      t(use.allLimited ? 'execCred.using.whyLimit' : 'execCred.using.whyOther', { front }),
      retryVars ? t(byOrder ? 'preferConn.using.nextRetry' : 'execCred.using.nextRetry', { ...retryVars, n }) : t(byOrder ? 'preferConn.using.nextBack' : 'execCred.using.nextBack', { front }),
    ];
  } else if (use.kind === 'none') {
    title = t('execCred.using.noneTitle');
    lines = [retryVars ? t(byOrder ? 'preferConn.using.noneRetry' : 'execCred.using.noneRetry', retryVars) : t('execCred.using.noneCheck')];
  } else {
    title = t(byOrder ? 'preferConn.using.unknownTitle' : 'execCred.using.unknownTitle');
    lines = [t(byOrder ? 'preferConn.using.unknownBody' : 'execCred.using.unknownBody')];
  }
  return (
    <div role="status" data-testid="exec-tier-notice" data-kind={use.kind}
      className="flex items-start gap-2.5 rounded-row border border-border bg-surface-sunken px-3 py-2">
      <span className="mt-0.5 inline-flex"><Mark look={use.kind === 'over' ? 'over' : use.kind === 'none' ? 'warn' : 'unknown'} /></span>
      <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
        <p className="text-body font-semibold text-fg">{title}</p>
        <p className="text-meta text-fg-muted">{lines.join(' ')}</p>
      </div>
    </div>
  );
}

export function AgentExecCredentials({ agentId, harness, canEdit, laneActive = false, onHead, stdioServers = [], onOpenPermissions, localExtra, devices, runsOnOperatorId = null, localUsage, defaultModel, agentDefault = null, onLineModels }: {
  agentId: string; harness: string; canEdit: boolean;
  /** 이 에이전트가 도는 기기(배정 기기) — 맨 위 띠와 풀 카드의 「이 기기」 테가 이것이다. 없으면 띠는 「배정된 기기가 없다」. */
  runsOnOperatorId?: string | null;
  /** 이 기기에서 잰 사용률 — 줄 상태에 한도 종류·풀리는 때·남은 비율을 덧붙이는 데만 쓴다. */
  localUsage?: LocalUsage;
  /**
   * 목록을 읽거나 고칠 때마다 지금 쓰이는 줄의 종류(`execHeadKind`)와 기기 설정이 쓰이는 정도(`execLaneUse`)를 알린다.
   * 못 읽으면 둘 다 null — 부모는 모르는 것으로 다룬다.
   */
  onHead?: (kind: ExecCredentialRow['kind'] | null, laneUse: ExecLaneUse | null) => void;
  /** 이 에이전트에 붙은 외부 stdio MCP 이름 — 키 줄로 돌 때 그 자식 프로세스에도 키가 넘어가므로 경고에 띄운다. */
  stdioServers?: readonly string[];
  onOpenPermissions?: () => void;
  /**
   * 이 기기에 API 키 설정이 남아 있다. 그 설정은 로컬로 돌 때만 쓰인다(`execLocalRuns`) — 그때는 1번 줄이 못 쓰인다는
   * 경고를 세우지 않는다(띠가 대신 말한다). 1번이 키 줄·풀 줄이면 기기 설정은 쓰이지 않으니 목록이 평소대로 그린다.
   */
  laneActive?: boolean;
  /**
   * 옛 로컬 줄에 딸린 것(이 기기 계정 풀 순서, RT6) — 그 줄이 목록에 있으면 줄 안에, 없으면(미설정 등) 목록 아래에 선다.
   * 풀 순서는 그 줄로 돌 때만 쓰이므로 줄과 한 자리에서 읽힌다.
   */
  localExtra?: ReactNode;
  /** 모델을 비운 연결이 쓸 에이전트 기본 모델 칸 — 연결마다 모델을 고르는 서버에서만 목록 아래에 접혀 선다. */
  defaultModel?: ReactNode;
  /** 저장된 에이전트 기본 모델. 정하지 않았으면 null. */
  agentDefault?: string | null;
  /** 연결마다 모델을 고르는 서버인가 — 부모가 맨 위 모델 칸을 내릴지 정한다. */
  onLineModels?: (on: boolean) => void;
  /** 주면 목록 아래에 「도는 기기」 칸이 선다(관리자 + 서버 문지기 켬일 때만 실제로 그려진다). */
  devices?: ExecDevicesProps;
}) {
  const t = useT();
  const extraOn = useExtraHarnesses();
  const locale = useLocale();
  const [data, setData] = useState<Loaded | 'error' | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<Failed | null>(null);
  /**
   * 키 한 칸 넣기(K1)가 열렸나(0 = 닫힘, 열 때마다 1씩 는다 — 열린 채 또 누르면 칸이 다시 포커스·스크롤된다) ·
   * 방금 넣었나(완료 줄) · 방금 넣은 줄(강조) · 값을 바꾸는 줄 · 빼기 확인을 기다리는 줄.
   */
  const [addingKey, setAddingKey] = useState(0);
  const [freshId, setFreshId] = useState<string | null>(null);
  const freshRef = useRef<HTMLLIElement | null>(null);
  const [keyNote, setKeyNote] = useState<'added' | 'replaced' | 'modelMissed' | null>(null);
  /** 열린 키 줄 폼(「설정 고치기」·「기기 고르기」) — 목록 전체에서 하나다. */
  const [keyForm, setKeyForm] = useState<{ kind: 'edit' | 'devices'; id: string } | null>(null);
  /** 그 폼에 저장하지 않은 내용이 있나 · 그래서 다른 폼을 열지 못한 줄. */
  const [keyFormDirty, setKeyFormDirty] = useState(false);
  const [keyFormHeld, setKeyFormHeld] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  /** 방금 쓸 기기를 저장한 키 줄. */
  const [devicesSaved, setDevicesSaved] = useState<string | null>(null);
  /** 화면에만 있는 빈 단계 수(D2) — 맨 뒤에 붙는다. 다시 읽으면 0 이다(저장하면 서버가 빈 단계를 뺀다). */
  const [emptyTiers, setEmptyTiers] = useState(0);
  /** ⋯ 메뉴가 열린 단계(0부터) · 끌어다 놓기가 지나는 단계. */
  const [dropOn, setDropOn] = useState<number | null>(null);
  /** 「더할 수 있는 자격」의 열린 종류 탭(null = 첫 종류) · 하네스가 다른 줄을 보이나. */
  const [addTab, setAddTab] = useState<Kind | null>(null);
  const [showHidden, setShowHidden] = useState(false);

  /** 마우스가 올라온 꺼진 [추가] 의 줄 — 그 줄의 설명을 띄운다. */
  const [peekAdd, setPeekAdd] = useState<string | null>(null);
  /** 「도는 기기」 칸이 기기를 더할 수 있다고 하나 · 그 칸을 열어 달라는 부탁. */
  /** 기기 고르기가 켜진 서버에서 「도는 기기」 한 줄이 서 있나 — 그동안 옛 기기 목록은 접는다. */
  const [devicePicked, setPicked] = useState(false);
  const onPicked = devices?.onPicked;
  const setDevicePicked = useCallback((on: boolean) => { setPicked(on); onPicked?.(on); }, [onPicked]);
  const [addDevices, setAddDevices] = useState<AddDevicesMode>('unknown');
  const [deviceRequest, setDeviceRequest] = useState<{ operatorId: string; seq: number } | null>(null);
  const reasonId = useId();
  /** 폼을 열거나(열려 있으면) 닫는다. 적던 내용이 있으면 버리지 않고, 저장하거나 취소하라고 누른 줄에 적는다. */
  const toggleKeyForm = (kind: 'edit' | 'devices', id: string) => {
    if (keyForm && keyFormDirty) { setKeyFormHeld(id); return; }
    setKeyFormHeld(null);
    if (kind === 'edit') { setKeyNote(null); setFreshId(null); } else setDevicesSaved(null);
    setKeyForm(keyForm?.kind === kind && keyForm.id === id ? null : { kind, id });
  };
  const closeKeyForm = () => { setKeyFormHeld(null); setKeyForm(null); };

  const myId = useActiveStore((s) => s.me?.id ?? null);
  const loadSeq = useRef(0);
  /** 목록을 다시 읽는다. `keep` = 못 읽어도 그리던 목록을 둔다(실패를 적은 줄이 사라지지 않게). 읽은 것을 돌려주고, 못 읽었으면 null. */
  const load = useCallback(async (keep = false): Promise<Pick<Loaded, 'allowed' | 'groups' | 'pref'> | null> => {
    loadSeq.current += 1;
    try {
      const api = getController().api;
      // 오퍼레이터 목록은 연필을 세울지 정하는 데만 쓴다 — 못 읽으면 연필만 빠지고 자격 칸은 그대로 선다.
      // 줄 상태·단계 그룹은 곁들이는 칸이다 — 못 읽어도(옛 서버·주인이 아님·실패) 자격 칸은 그대로 선다.
      const readLines = async () => { try { return await api.agentExecLines(agentId); } catch { return null; } };
      const readGroups = async () => { try { return await api.agentExecCredentialTierGroups(agentId); } catch { return null; } };
      // 못 읽은 것(undefined)은 꺼진 것(null)과 가른다 — 잠깐의 실패로 칸이 사라지지 않게.
      const readPref = async () => { try { return await api.agentCredentialPreference(agentId); } catch { return undefined; } };
      const [all, mine, ops, status, groups, pref] = await Promise.all([
        api.execCredentials(),
        api.agentExecCredentials(agentId),
        api.operators().catch(() => null),
        readLines(),
        readGroups(),
        readPref(),
      ]);
      const lines = status ? new Map(status.lines.map((l) => [l.id, l])) : null;
      const keyLines = await readKeyLines(mine.credentials);
      setData((d) => ({ ...opsPart(ops, d === 'error' ? null : d, myId), all, allowed: mine.credentials, configured: mine.configured, lines, poolDevices: status?.poolDevices ?? null, limitsKnown: status?.limits === true, deviceBlocked: blockedOf(status), deviceRunners: runnersOf(status), keyLines, groups, pref: pref === undefined ? (d === null || d === 'error' ? null : d.pref) : pref, lineHarness: mine.lineHarness === true, lineModels: mine.lineModels === true }));
      setEmptyTiers(0);
      // 됐는지 몰랐던 저장을 새 목록으로 다시 본다 — 됐으면 지우고, 서버 오류였으면 이제 「안 됐다」가 확실하다.
      const now = { allowed: mine.credentials, groups, pref: pref ?? null };
      setFailed((f) => (f === null || f.done(now) || deviceSolved(f, all, status?.poolDevices) ? null : f.why === 'unknownServer' ? { ...f, why: 'server' } : f));
      return now;
    } catch {
      setData((d) => (keep && d !== null ? d : 'error'));
      if (!keep) setEmptyTiers(0);
      return null;
    }
  }, [agentId, myId]);
  useEffect(() => { setData(null); setFailed(null); setAddingKey(0); setFreshId(null); setKeyNote(null); setKeyForm(null); setRemoving(null); setKeyFormHeld(null); setDevicesSaved(null); void load(); }, [load]);
  // 줄 상태·기기 상태만 조용히 다시 읽는다. 목록·단계·고치던 것은 건드리지 않는다. 그 사이 목록을 새로 읽었으면 버린다.
  const unsure = failed !== null && (failed.why === 'unknown' || failed.why === 'unknownServer');
  const operatorsRevision = useActiveStore((s) => s.operatorsRevision);
  const pollRef = useRef<(() => void) | null>(null);
  const pollSeq = useRef(0);
  /** 저장을 시작한 뒤 다시 읽으라는 신호(다시 연결됨 등)가 왔나 — 저장이 「확인 못 함」으로 끝나면 목록을 한 번 더 읽는다. */
  const signaledRef = useRef(false);
  // 「확인 못 함」이 그려지는 바로 그때 처리기를 바꾼다(layout) — 그린 뒤에 바꾸면 그 틈에 온 신호를 옛 처리기가 받아 목록을 안 읽는다.
  useLayoutEffect(() => {
    const poll = async () => {
      signaledRef.current = true;
      // 됐는지 모르는 저장이 있으면 목록째 다시 읽어 답을 낸다.
      if (unsure) { await load(true); return; }
      const seq = loadSeq.current;
      // 끊김과 다시 붙음이 잇달아 오면 앞 읽기가 늦게 닿을 수 있다 — 마지막에 시작한 읽기만 쓴다.
      pollSeq.current += 1;
      const turn = pollSeq.current;
      const api = getController().api;
      const [all, mine, ops, status] = await Promise.all([
        api.execCredentials().catch(() => null),
        api.agentExecCredentials(agentId).catch(() => null),
        api.operators().catch(() => null),
        api.agentExecLines(agentId).catch(() => null),
      ]);
      if (seq !== loadSeq.current || turn !== pollSeq.current) return;
      if (all && status) setFailed((f) => (f !== null && deviceSolved(f, all, status.poolDevices) ? null : f));
      setData((d) => {
        if (d === null || d === 'error') return d;
        const fresh = new Map((mine?.credentials ?? []).map((r) => [r.id, r]));
        const freshAll = new Map((all ?? []).map((r) => [r.id, r]));
        return {
          ...d,
          ...opsPart(ops, d, myId),
          // 풀이 있는 기기도 바뀐다 — [추가]를 옛 자리로 끄지 않게 줄 내용만 새로 고친다(줄을 더하거나 빼지는 않는다).
          all: d.all.map((r) => freshAll.get(r.id) ?? r),
          poolDevices: status ? status.poolDevices ?? null : d.poolDevices,
          allowed: d.allowed.map((r) => fresh.get(r.id) ?? r),
          // 못 읽었으면 기기 칩은 두고 한도만 모르는 것으로 돌린다 — 옛 표지로 「지금」을 말하지 않는다.
          lines: status ? new Map(status.lines.map((l) => [l.id, l])) : d.lines,
          limitsKnown: status?.limits === true,
          deviceBlocked: status ? blockedOf(status) : d.deviceBlocked,
          deviceRunners: status ? runnersOf(status) : d.deviceRunners,
        };
      });
    };
    pollRef.current = () => { void poll(); };
    const id = setInterval(() => { if (!document.hidden) void poll(); }, LINE_STATUS_POLL_MS);
    const onVisible = () => { if (!document.hidden) void poll(); };
    const onOnline = () => { void poll(); };
    document.addEventListener('visibilitychange', onVisible);
    window.addEventListener('online', onOnline);
    return () => { clearInterval(id); document.removeEventListener('visibilitychange', onVisible); window.removeEventListener('online', onOnline); };
  }, [agentId, myId, unsure, load]);
  useLayoutEffect(() => {
    if (!unsure || !signaledRef.current) return;
    signaledRef.current = false;
    void load(true);
  }, [failed, unsure, load]);
  // 기기가 붙거나 끊기면 다음 주기를 기다리지 않고 한 번 읽는다 — 위쪽 「돌릴 기기」와 「도는 기기」가 다르게 말하지 않게.
  const readForRevision = useRef(operatorsRevision);
  useEffect(() => {
    if (readForRevision.current === operatorsRevision) return;
    readForRevision.current = operatorsRevision;
    pollRef.current?.();
  }, [operatorsRevision]);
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

  const lineModels = data !== null && data !== 'error' && data.lineModels;
  useEffect(() => {
    if (data !== null) onLineModels?.(lineModels);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data === null, lineModels]);
  const [modelOptions, setModelOptions] = useState<AgentModelOptions | null | 'unknown'>(null);
  useEffect(() => {
    if (!lineModels || !canEdit) return;
    let live = true;
    Promise.resolve().then(() => getController().agentModelOptions(agentId)).then(
      (o) => { if (live) setModelOptions(o); }, () => { if (live) setModelOptions('unknown'); });
    return () => { live = false; };
  }, [agentId, lineModels, canEdit]);

  const run = async (saving: Saving, fn: (api: ReturnType<typeof getController>['api']) => Promise<void>) => {
    setBusy(true);
    setFailed(null);
    signaledRef.current = false;
    let error: unknown;
    let threw = false;
    try { await fn(getController().api); } catch (e) { threw = true; error = e; }
    const fresh = await load(threw);
    if (threw && !(fresh && saving.done(fresh))) {
      const why = saving.staleOn400 && error instanceof ApiError && error.status === 400 ? 'stale' : saveFailure(error, fresh !== null);
      setFailed({ ...saving, why, retry: () => void run(saving, fn) });
    }
    setBusy(false);
  };
  const has = (id: string): Saving['done'] => (d) => d.allowed.some((r) => r.id === id);
  const lacks = (id: string): Saving['done'] => (d) => !d.allowed.some((r) => r.id === id);
  const addCredential = (id: string) => run({ op: 'add', id, done: has(id) }, (api) => api.allowAgentExecCredential(agentId, id));
  const removeCredential = (id: string) => run({ op: 'change', id, done: lacks(id) }, (api) => api.disallowAgentExecCredential(agentId, id));

  const loaded = data !== null && data !== 'error' ? data : null;
  /** 이름을 못 찾은 기기 자리의 글 — 못 읽었나, 읽었는데 목록에 없나. */
  const noName = loaded?.opsState === 'ok' ? t('agents.assignment.unknownOperator') : t('execCred.dev.name');
  /** 맨 위 띠의 기기가 켜져 있나(다시 읽지 못했으면 마지막에 읽은 것). 파랑 ✓ 는 켜져 있을 때만 단다. */
  const runLive = runsOnOperatorId && loaded ? deviceLive(loaded.ops.get(runsOnOperatorId), Date.now()) : null;
  const reloadAction: ReasonAction = { label: t('execCred.retry'), disabled: busy, onClick: () => { setBusy(true); void load(true).finally(() => setBusy(false)); } };

  const kindLabel = (k: Kind) => (k === 'key' ? t('execCred.kind.key') : k === 'pool' ? t('execCred.kind.pool') : t('execCred.kind.local'));
  /** 서버의 까닭 코드 → 문구. 모르는 코드(새 서버가 더한 것)는 뭉뚱그려 적는다 — 코드를 그대로 보이지 않는다. */
  const whyText = (why: string | undefined): string => t(deviceWhyKey(why));

  const openAddKey = () => { setKeyNote(null); setFreshId(null); setAddingKey((n) => n + 1); };
  const prefRows = loaded ? new Map(loaded.allowed.map((r) => [r.id, r])) : null;
  /** 선호를 정했고 그 종류의 연결이 있다 — 이때만 단계 순서와 실제 순서가 다르다. */
  const prefKind = loaded?.pref?.kind && loaded.groups && loaded.allowed.some((r) => prefKindOf(r) === loaded.pref!.kind) ? loaded.pref.kind : null;
  const prefSteps = loaded?.pref && loaded.groups && prefRows ? orderSteps(tierGroupsOf(loaded.groups, orderedIds(loaded.allowed)), prefRows, loaded.pref.kind) : null;
  const pickPref = (kind: CredentialPreferenceKind | null) => run({ op: 'change', id: null, pref: true, done: (d) => d.pref !== null && d.pref.kind === kind },
    (api) => api.setAgentCredentialPreference(agentId, kind));
  const prefFailure = () => {
    if (!failed?.pref || failed.why === 'stale') return null;
    const retry: ReasonAction = { label: t('execCred.retry'), disabled: busy, onClick: failed.retry };
    const note = (mark: 'no' | 'unknown', short: string, detail: string[], action?: ReasonAction) => (
      <ReasonNote key={failed.why} tone="fail" testId="prefer-connection-failed" mark={mark} short={short} detail={detail} action={action} />
    );
    switch (failed.why) {
      case 'forbidden': return note('no', t('execCred.fail.change.refused'), [t('execCred.fail.why.changeOwner')]);
      case 'server': return note('no', t('execCred.fail.change.server'), [t('execCred.fail.why.server')], retry);
      case 'unknownServer': return note('unknown', t('execCred.fail.change.unknownServer'), [t('execCred.fail.why.changeServerMaybe'), t('execCred.fail.why.later')], retry);
      case 'unknown': return note('unknown', t('execCred.fail.change.unknown'), [t('execCred.fail.why.changeMaybe'), t('execCred.fail.why.changeReload')], retry);
      default: return note('no', t('execCred.fail.change.refused'), []);
    }
  };
  const names = (d: Pick<Loaded, 'all' | 'allowed' | 'opNames'>) => execLineNames([...d.all, ...d.allowed.filter((r) => !d.all.some((x) => x.id === r.id))], d.opNames, {
    login: (device) => t('execCred.loginName', { device }), hiddenPool: t('execCred.poolHiddenName'),
  });
  const nameIn = (of: ReturnType<typeof names>, row: ExecCredentialRow) => (isLegacyLocal(row) ? t('execCred.localName') : [of.get(row.id)?.base ?? row.name, of.get(row.id)?.tag].filter(Boolean).join(' · '));
  const prefNames = loaded && prefSteps ? names(loaded) : null;

  return (
    <section data-testid="exec-credentials" className="space-y-2">
      {loaded?.pref && prefSteps && prefRows && prefNames && (
        <PreferConnection value={loaded.pref.kind} steps={prefSteps} nameOf={(id) => nameIn(prefNames, prefRows.get(id)!)}
          canEdit={canEdit} busy={busy} failure={prefFailure()} onPick={(k) => void pickPref(k)} onAddKey={openAddKey} />
      )}
      <div className="flex flex-wrap items-baseline gap-3">
        <h3 className="min-w-0 flex-1 text-body font-semibold text-fg-muted">{t('execCred.title')}</h3>
        {canEdit && data !== null && data !== 'error' && addingKey === 0 && (
          <button type="button" data-testid="exec-key-add-open" className="text-meta text-link hover:underline" onClick={openAddKey}>
            {t('execKey.add.open')}
          </button>
        )}
      </div>
      {/* 맨 위 띠(P3) — 「어느 기기에서 무엇으로 도나」를 목록보다 먼저 말한다. 「이 기기」 테가 가리키는 기기가 이것이다. */}
      {loaded?.opsState === 'failed' ? (
        <ReasonNote mark="unknown" tone="info" testId="exec-devices-failed" short={t('execCred.dev.failed')}
          detail={[t('execCred.dev.failed.detail'), t('execCred.dev.poll')]} action={reloadAction} />
      ) : data !== 'error' && <div data-testid="exec-run-band" className={`rounded-row border px-3 py-2 text-body text-fg [overflow-wrap:anywhere] ${runLive ? 'border-state-active bg-state-active-surface' : 'border-border bg-surface-sunken'}`}>
        {runLive && <span aria-hidden="true" className="mr-1.5 font-semibold text-state-active">✓</span>}
        {runsOnOperatorId
          ? data === null ? t('execCred.dev.loading') : t(runLive === false ? 'execCred.runBand.off' : 'execCred.runBand', { device: loaded?.opNames.get(runsOnOperatorId) ?? noName })
          : t('execCred.runBand.noDevice')}
        {data !== null && (devices?.others?.length ?? 0) > 0 && <span className="block text-meta text-fg-muted">{t('agents.assignment.alsoOn', { devices: devices!.others!.join(' · ') })}</span>}
      </div>}
      {loaded?.opsState === 'stale' && (
        <ReasonNote mark="unknown" tone="info" testId="exec-devices-stale" short={t('execCred.dev.stale')}
          detail={[t('execCred.dev.stale.detail', { time: clock(loaded.opsAt, locale) }), t('execCred.dev.poll')]} action={reloadAction} />
      )}
      {prefKind && <p data-testid="prefer-connection-tiers" className="text-meta text-fg"><span aria-hidden className="font-semibold text-state-active">★ </span>{t(prefKind === 'api_key' ? 'preferConn.tiers.api_key' : 'preferConn.tiers.subscription')}</p>}
      <p className="text-meta text-fg-subtle">{t(data !== null && data !== 'error' && data.groups ? 'execCred.tier.desc' : 'execCred.desc')}</p>
      {!canEdit && <p className="text-meta text-fg-subtle">{t('execCred.readOnly')}</p>}
      {keyNote === 'modelMissed' && <p role="status" data-testid="exec-key-note" className="text-meta text-warning"><span aria-hidden>! </span>{t('lineModel.addedNoModel')}</p>}
      {keyNote && keyNote !== 'modelMissed' && <p role="status" data-testid="exec-key-note" className="text-meta text-state-active"><span aria-hidden>✓ </span>{t(keyNote === 'added' ? 'execKey.add.done' : 'execKey.replace.done')}</p>}
      {/* 기기 id 가 없는 곳(브라우저·폰)에서 넣은 줄 — 기기를 고르면 사라진다. */}
      {(keyNote === 'added' || keyNote === 'modelMissed') && freshId !== null && loaded?.lines?.get(freshId)?.keyDevices?.length === 0 && (
        <p role="status" data-testid="exec-key-no-device" className="text-meta text-warning"><span aria-hidden>! </span>{t('execKey.add.noDevice')}</p>
      )}
      {data === null && <p className="text-meta text-fg-muted">{t('execCred.loading')}</p>}
      {data === 'error' && <p role="note" data-testid="exec-credentials-error" className="text-meta text-fg-muted">{t('execCred.loadFailed')}</p>}
      {/* 목록을 읽는 중·못 읽었을 때도 풀 순서 칸은 선다 — 감추면 「이 앱에 그런 기능이 없다」로 읽힌다. */}
      {(data === null || data === 'error') && localExtra}
      {failed?.why === 'stale' && <p role="alert" data-testid="exec-credentials-stale" className="text-meta text-danger">{t('execCred.orderStale')}</p>}
      {data !== null && data !== 'error' && (() => {
        const allowedById = new Map(data.allowed.map((r) => [r.id, r]));
        // 더할 수 있는 줄 — 서버에서 꺼 둔 하네스로만 도는 줄은 싣지 않는다(이미 넣은 줄은 위 목록에 그대로 남는다). 이 에이전트가 그 하네스면 남긴다.
        const addable = data.all.filter((r) => !allowedById.has(r.id)
          && (r.harnesses.length === 0 || r.harnesses.some((h) => harnessOpen(h, extraOn) || h === harness)));
        const addableKinds = KINDS.filter((kind) => addable.some((r) => r.kind === kind));
        const local = data.all.find((r) => isLegacyLocal(r));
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
          void run({ op: 'change', id, done: (d) => orderedIds(d.allowed).join() === next.join(), staleOn400: true }, (api) => api.setAgentExecCredentialOrder(agentId, next));
        };
        // 단계 그룹(P4) — 서버가 그룹을 답한 때만. 목록에 있는데 그룹 답에 없는 줄(그 사이 더해짐)은 맨 뒤 새 단계로 본다.
        const groups = data.groups ? tierGroupsOf(data.groups, ids) : null;
        const tierCount = groups ? groups.length + emptyTiers : 0;
        const tierName = (i: number) => t('execCred.tier.n', { n: i + 1 });
        const saveGroups = (next: string[][], id: string | null = null) => {
          const kept = next.filter((g) => g.length > 0);
          if (kept.length === 0) return;
          // 400 = 보낸 줄 묶음이 서버의 허용 목록과 다르다 — 순서 바꾸기와 같은 문구로 다시 읽는다.
          void run({ op: 'change', id, done: (d) => sameGroups(d.groups, kept), staleOn400: true }, (api) => api.setAgentExecCredentialTierGroups(agentId, kept));
        };
        // 빈 단계(화면에만 있음)로 옮기면 그 앞의 빈 단계는 저장에서 빠진다 — 서버가 1..n 으로 다시 매긴다(D2).
        const moveRow = (id: string, to: number) => { if (groups) saveGroups(moveToTier(groups, id, Math.min(to, groups.length)), id); };
        const hasDeviceLogins = data.all.some((r) => r.kind === 'local' && !isLegacyLocal(r));
        // H7 — 줄 하네스 서버면 모든 줄이 자기 하네스로 산다(흐림 없음). 옛 서버·꺼짐이면 에이전트 하네스와 견준다(지금 그대로).
        const fitsRow = (row: ExecCredentialRow) => data.lineHarness || credentialFitsHarness(row, harness);
        const lineNames = names(data);
        const rowName = (row: ExecCredentialRow) => nameIn(lineNames, row);
        /** 화면이 지어 부르는 이름인가 — 그러면 고치기 칸은 비워 연다. */
        const autoName = (row: ExecCredentialRow) => lineNames.has(row.id) && lineNames.get(row.id)!.base !== row.name;
        /** 이름 뒤의 서비스 꼬리표. 여러 하네스로 도는 줄(대개 API 키)은 하나로 정할 수 없어 달지 않는다. */
        const rowService = (row: ExecCredentialRow): string | undefined => (row.harnesses.length === 1 ? serviceName(row.harnesses[0]!) : undefined);
        const meta = (row: ExecCredentialRow) => (
          <>
            {isLegacyLocal(row) && <span>{t('execCred.localMeta', { harness: serviceName(harness) })}</span>}
            {row.kind === 'local' && !isLegacyLocal(row) && (
              <span data-testid={`exec-credential-device-login-${row.id}`}>
                {t('execCred.deviceLogin', { harness: row.harnesses.map(serviceName).join(' · ') })}
                {row.operatorId && data.opNames.get(row.operatorId) ? ` · ${data.opNames.get(row.operatorId)}` : ''}
              </span>
            )}
            {row.kind !== 'local' && row.harnesses.length > 0 && !(data.lineHarness && rowHarness(row)) && <span>{t('execCred.harnesses', { list: row.harnesses.map(harnessName).join(' · ') })}</span>}
            {row.kind === 'pool' && (row.poolName
              // 제목이 이미 풀 이름이면 되풀이하지 않는다.
              ? lineNames.get(row.id)?.base !== row.poolName && <span>{t('execCred.poolMeta', { pool: row.poolName })}</span>
              : <span>{t('execCred.poolHidden')}</span>)}
            {row.kind === 'pool' && poolHolderCount(row) !== null && (
              <span data-testid={`exec-credential-presence-${row.id}`}>{t('execCred.presenceDevices', { count: poolHolderCount(row)! })}</span>
            )}
            {!row.usable && <span>{row.kind === 'key' ? t('execCred.unusable.key') : t('execCred.unusable.pool')}</span>}
          </>
        );
        const tag = 'rounded-row border border-border px-1.5 text-meta font-normal text-fg-muted';
        // 기기 설정이 실제로 쓰이는 때만 띠가 답이다 — 남아 있기만 하고 안 쓰이면 목록이 평소대로 말한다.
        const laneWins = laneActive && execLocalRuns(data.configured, data.allowed);
        // 1번(기본) 줄이 못 쓰이면 서버는 그 턴을 막는다 — 단계 없는 목록에서만 맞는 말이다(단계 그룹은 1단계 안 다른 줄을 고른다).
        // 순서는 막지 않고(잠깐 못 쓰는 줄을 앞에 둔 순서도 뜻이 있다) 경고만 한다. 기기 설정으로 도는 동안은 띠가 답이다.
        const head = ordered.find((r, i) => (canOrder ? i === 0 : r.isDefault === true));
        const headDown = !groups && !laneWins && head !== undefined && (!head.usable || !fitsRow(head));
        const hasLocalRow = ordered.some((r) => isLegacyLocal(r));
        // 기기를 더할 때 함께 넣을 수 있는 줄: 아직 목록에 없고, 쓸 수 있고, 이 하네스에 맞는 것. 풀 줄은 그 기기의 풀만.
        // 최종 판정은 서버다(`usable_on`) — 여기는 고를 거리를 좁힐 뿐이다.
        // 그 기기에서 못 쓰는 것이 확실한 줄만 뺀다: 다른 기기의 로그인, 켜져 있는 그 기기에 지금 없는 풀.
        // `presence` 에는 살아 있는 기기만 있다 — 끊긴 기기나 켜졌는지 모르는 기기면 풀을 거르지 않고 서버 판정에 맡긴다.
        const presenceOn = (r: ExecCredentialRow, operatorId: string) => (r.kind === 'pool' && data.opsState === 'ok' && data.ops.get(operatorId)?.online === true ? poolHolders(r) : null);
        const maybeOn = (r: ExecCredentialRow, operatorId: string): boolean => {
          if (r.kind === 'local') return isLegacyLocal(r) || r.operatorId === operatorId;
          if (r.kind !== 'pool') return true;
          const on = presenceOn(r, operatorId);
          return on ? on.some((p) => p.operatorId === operatorId) : poolMaybeOn(r, operatorId);
        };
        const lineChoices = (operatorId: string) => addable
          .filter((r) => r.usable && fitsRow(r) && maybeOn(r, operatorId))
          .map((r) => ({
            id: r.id, kind: r.kind, service: rowService(r), tag: lineNames.get(r.id)?.tag,
            name: isLegacyLocal(r) ? rowName(r) : lineNames.get(r.id)?.base ?? r.name,
            needsLogin: presenceOn(r, operatorId)?.some((p) => p.operatorId === operatorId && p.usable === 0) === true,
          }));
        // 그 기기에서 쓸 줄이 하나도 없다(서버 판정) — 그 기기가 일을 못 잡는 설정 실수라 기기 칸에 남긴다(시안 v3 ③-4).
        const noLine = (operatorId: string): boolean => data.deviceBlocked?.get(operatorId) === true;
        // 아직 더하지 않은 기기에서 지금 목록의 줄을 하나라도 쓸 수 있나 — 로컬 줄은 어느 기기든, 풀 줄은 그 기기의 풀만.
        // 키 줄은 기기 주인에 달려 여기서 알 수 없다 → 키 줄이 있으면 「모름」(서버 거절이 줄 고르기를 연다).
        const lineless = (operatorId: string): boolean => ordered.length > 0
          && !ordered.some((r) => maybeOn(r, operatorId));
        const removingRow = removing ? ordered.find((r) => r.id === removing) : undefined;
        const removingIdx = removingRow ? ordered.indexOf(removingRow) : -1;
        const now = Date.now();
        // 다시 읽지 못했으면 옛 켜짐 여부로 「지금」을 말하지 않는다.
        const live = (id: string) => (data.opsState === 'ok' ? deviceLive(data.ops.get(id), now) : null);
        const known = (list: readonly string[]) => list.flatMap((id) => data.opNames.get(id) ?? []);
        const placeOf = (row: ExecCredentialRow): PoolPlace | null => {
          // `mine` 이 없는 서버면 줄의 기기 주인으로 가른다 — 남의 풀에는 기기 이야기를 하지 않는다.
          // 기기 목록을 한 번도 못 읽었으면 누구 것인지도 모른다.
          const place = poolPlace(row, data.poolDevices);
          if (place === null || row.mine !== undefined || row.operatorId === null || data.myOperators.has(row.operatorId)) return place;
          return data.opsState === 'failed' ? { kind: 'unknown' } : null;
        };
        /** 자리 설명에 적을 기기 — 판정(`poolPlace`)은 서버처럼 사라진 기기도 세지만, 적는 것은 지금 있는 기기만이다. */
        const nowOn = (row: ExecCredentialRow, ids: readonly string[]): readonly string[] => {
          const holders = poolHolders(row);
          return holders ? ids.filter((id) => holders.some((p) => p.operatorId === id)) : ids;
        };
        /** 「다른 기기에만 있음」의 설명과 버튼 — 꺼진 [추가] 와 그 거절이 같은 말을 한다. */
        const elsewhere = (where: readonly string[], refused: boolean): { detail: string[]; action?: ReasonAction } => {
          const names = known(where);
          const runs = known(data.poolDevices ?? []).join(' · ');
          const runsLine = runs ? [t('execCred.place.runsOn', { runs })] : [];
          if (names.length === 0) {
            return { detail: [t('execCred.place.onlyElsewhere'), ...(data.opsState === 'failed' ? [t('execCred.place.nameNotLoaded')] : []), ...runsLine] };
          }
          const target = where.find((id) => data.opNames.has(id))!;
          const list = { devices: names.join(' · ') };
          const device = data.opNames.get(target)!;
          if (!devices?.isAdmin) return { detail: [t('execCred.place.onlyOn', list), t('execCred.place.askAdmin', { device })] };
          if (addDevices === 'off') {
            return { detail: [t('execCred.place.onlyOnNoFeature', list),
              ...(runs ? [t('execCred.place.changeDefault', { runs, device }), t('execCred.place.changeDefaultLoses', { runs })] : [])] };
          }
          const first = t(refused ? 'execCred.place.isOn' : 'execCred.place.onlyOn', list);
          if (addDevices === 'unknown') return { detail: [first, ...runsLine] };
          return {
            detail: [first, ...runsLine, t('execCred.place.addDevice', { device })],
            action: { label: t('agents.devices.add'), disabled: busy, onClick: () => setDeviceRequest((r) => ({ operatorId: target, seq: (r?.seq ?? 0) + 1 })) },
          };
        };
        /** 실패 한 줄. 자리는 누른 줄 아래이고, 그 줄이 없으면 목록 위다. */
        const failNote = (f: Failed) => {
          if (f.why === 'stale') return null;
          const add = f.op === 'add';
          const retry: ReasonAction = { label: t('execCred.retry'), disabled: busy, onClick: f.retry };
          const permissions = onOpenPermissions ? { label: t('execCred.openPermissions'), onClick: onOpenPermissions } : undefined;
          const note = (short: string, detail: string[], more: { action?: ReasonAction; inner?: ReasonAction } = {}) => (
            <ReasonNote key={f.why} tone="fail" testId="exec-credentials-save-failed" mark={f.why === 'unknown' || f.why === 'unknownServer' ? 'unknown' : 'no'} short={short} detail={detail} {...more} />
          );
          switch (f.why) {
            case 'otherDevice': {
              const row = data.all.find((r) => r.id === f.id);
              const place = row ? placeOf(row) : null;
              if (row && place && poolHolderCount(row) === 0) return note(t('execCred.fail.add.refused'), [t('aiConn.remoteNone')]);
              const e = elsewhere(row && place?.kind === 'elsewhere' ? nowOn(row, place.devices) : [], true);
              return note(t('execCred.fail.add.otherDevice'), e.detail, { action: e.action });
            }
            case 'forbidden': return note(t(add ? 'execCred.fail.add.refused' : 'execCred.fail.change.refused'),
              add ? [t('execCred.fail.why.addOwner'), t('execCred.fail.why.addDevice')] : [t('execCred.fail.why.changeOwner')], { inner: permissions });
            case 'refused': return note(t(add ? 'execCred.fail.add.refused' : 'execCred.fail.change.refused'), []);
            case 'server': return note(t(add ? 'execCred.fail.add.server' : 'execCred.fail.change.server'), [t('execCred.fail.why.server')], { action: retry });
            case 'unknownServer': return note(t(add ? 'execCred.fail.add.unknownServer' : 'execCred.fail.change.unknownServer'),
              [t(add ? 'execCred.fail.why.addServerMaybe' : 'execCred.fail.why.changeServerMaybe'), t('execCred.fail.why.later')], { action: retry });
            default: return note(t(add ? 'execCred.fail.add.unknown' : 'execCred.fail.change.unknown'),
              [t(add ? 'execCred.fail.why.addMaybe' : 'execCred.fail.why.changeMaybe'), t(add ? 'execCred.fail.why.addReload' : 'execCred.fail.why.changeReload')], { action: retry });
          }
        };
        const failedAt = (id: string) => (failed?.id === id ? failNote(failed) : null);
        const failedRowShown = failed !== null && failed.id !== null && (allowedById.has(failed.id) || addable.some((r) => r.id === failed.id));
        const factOf = (row: ExecCredentialRow): { mark: LimitMark | null; state: RowState; use: RowUse } => {
          const status = data.lines?.get(row.id);
          const mark = data.limitsKnown ? limitMark(status, now) : null;
          const state = rowState(row, status, false, fitsRow(row));
          return { mark, state, use: rowUse({ row, status, broken: state !== 'ok', markUntil: mark?.until.getTime() ?? null, limitsKnown: data.limitsKnown, live }) };
        };
        const facts = new Map(ordered.map((r) => [r.id, factOf(r)]));
        // 일할 기기가 없으면 「지금 쓰는」 단계도 없다 — 맨 위 띠가 그 사실을 말한다.
        const noDevices = data.lines !== null && [...data.lines.values()].every((l) => l.devices.length === 0);
        const using = groups && !noDevices
          ? tierUse((prefKind && prefSteps ? prefSteps.map((s) => s.ids) : groups).map((g) => g.map((id) => ({ id, use: facts.get(id)!.use })))) : null;
        const inUse = 'inline-flex items-center whitespace-nowrap rounded-row bg-state-active-surface px-1.5 text-meta font-semibold text-link';
        const iconBtn = 'inline-flex min-h-7 min-w-7 items-center justify-center rounded-row px-1.5 py-0.5 text-meta text-fg-muted hover:bg-surface-sunken disabled:opacity-30';
        const linkBtn = 'min-h-7 px-1.5 text-meta text-link hover:underline';
        const canDrag = canEdit && !!groups && !busy;

        const cardDevicesOf = (row: ExecCredentialRow) => connectedDevices(poolDevicesOf(data.lines?.get(row.id), data.opNames, noName, data.deviceRunners), runsOnOperatorId, boundElsewhere(data.lines?.get(row.id)))
          ?.map((d) => {
            // 「허락이 다른 기기에 묶임」은 줄 아래 글이 푸는 방법까지 적는다.
            if (boundElsewhere(data.lines?.get(row.id)).includes(d.operatorId)) return { ...d, whyNoted: true };
            const state = d.runner?.state;
            // 러너 상태는 끊기기 전에 받은 것일 수 있다 — 꺼진 기기의 칩이 「도는 중」이라고 하지 않게 한다.
            if ((state === 'running' || state === 'ready') && live(d.operatorId) === false) return { ...d, runner: { ...d.runner, state: 'offline' as const } };
            // 방금 끊긴 기기는 맨 위 띠와 연결 줄이 아직 켜진 것으로 본다 — 칩도 「연결 끊김」이라고 앞서 말하지 않는다.
            if (state === 'offline' && live(d.operatorId) === true) return { ...d, runner: undefined };
            return d;
          }) ?? null;
        // 거절 까닭·빠진 MCP 는 그 기기가 처음 나오는 줄에만 적는다(시안 v1).
        const notedAbove = new Map<string, ReadonlySet<string>>();
        const noted = new Set<string>();
        for (const r of ordered) {
          notedAbove.set(r.id, new Set(noted));
          for (const d of cardDevicesOf(r) ?? []) if (hasRunnerNote(d)) noted.add(d.operatorId);
        }

        /** 줄 하나. `n` = 단계 없는 목록의 번호(1부터), 단계 그룹이면 null(그룹 안 순서는 뜻이 없다). */
        const rowItem = (row: ExecCredentialRow, n: number | null, tierIdx: number | null) => {
          const i = n === null ? -1 : n - 1;
          const fits = fitsRow(row);
          const name = rowName(row);
          const first = i === 0;
          // 옛 서버에는 순서가 없다 — 첫 줄이라고 기본이 아니다. 서버가 기본이라 한 줄만 기본이다.
          const isDefault = canOrder ? first : row.isDefault === true;
          const status = data.lines?.get(row.id);
          const allOff = !!status && status.devices.length > 0 && status.devices.every((d) => !d.usable);
          // 대표 까닭: 「다른 기기의 풀」은 정상이라 다른 까닭이 있으면 그것을 적는다. 하네스 불일치는 위 줄이 이미 말한다.
          const offWhy = allOff ? (status.devices.find((d) => d.why !== 'other_device') ?? status.devices[0])?.why : undefined;
          const showWhy = allOff && !(offWhy === 'harness_mismatch' && !fits);
          const keyLine = row.kind === 'key' ? data.keyLines.get(row.id) : undefined;
          // 「넣기」 줄만 값을 바꿀 수 있다. 모르는 키 줄(연결을 못 읽는 주인)에도 단추는 선다 — 옛 줄이면 서버가 거절한다.
          const canReplace = row.kind === 'key' && keyLine?.entered !== false;
          const { mark, state: base, use } = facts.get(row.id)!;
          const fresh = row.id === freshId;
          const state = use.limitedUntil !== null ? 'limit' : base !== 'ok' ? base
            : use.someDeviceLimited ? 'deviceLimit' : use.deviceOff ? 'deviceOff' : use.deviceUnknown ? 'deviceUnknown' : 'ok';
          // 이 기기에서만 쓰는 줄일 때만 이 기기의 사용률이 그 줄의 사용률이다.
          const usage = use.soleDevice !== null && use.soleDevice === localUsage?.operatorId
            ? localUsage.of(row, rowHarness(row) ?? harness) : null;
          // 0% 는 적지 않는다 — 「쓸 수 있음」과 앞뒤가 안 맞게 읽힌다(막혔는지는 서버 표지가 정한다).
          const pct = usage?.leftPct || null;
          const stateBadge = <RowStateMark id={row.id} {...(
            state === 'limit' && mark ? { state, look: 'rest' as const, text: limitText(t, mark, usage?.spent ?? null, now, locale) }
              : state === 'deviceLimit' ? { state, look: 'rest' as const, text: t('execCred.limit.someDevice') }
                : state === 'deviceOff' ? { state, look: 'rest' as const, text: t('execCred.state.deviceOff') }
                  : state === 'deviceUnknown' ? { state, look: 'unknown' as const, text: t('execCred.state.deviceUnknown') }
                  : state === 'ok' ? (pct !== null
                    ? { state, look: 'good' as const, text: t('execCred.state.okLeft', { pct }) }
                    : data.limitsKnown ? { state, look: 'good' as const, text: t('execCred.state.ok') }
                      : { state: 'limitUnknown', look: 'unknown' as const, text: t('execCred.state.limitUnknown') })
                    : state === 'noDevice' ? { state, look: 'warn' as const, text: t('execCred.state.noDevice') }
                      : state === 'notInstalled' ? { state, look: 'warn' as const, text: t('execCred.state.notInstalled') }
                        : { state, look: 'bad' as const, text: t(state === 'noGrant' ? 'execCred.state.noGrant' : 'execCred.unusable') }
          )} />;
          const inUseTag = using?.kind === 'over' && using.only === row.id
            ? <span data-testid={`exec-credential-in-use-${row.id}`} className={inUse}>{t('execCred.using.row')}</span> : null;
          // 기기 상태를 싣는 서버면 세 종류의 줄을 모두 같은 카드·기기 칩으로 그린다(시안 v1). 「이 기기」 = 에이전트가 도는 기기.
          const cardDevices = cardDevicesOf(row);
          // 고른 기기가 없는 키 줄은 칩 대신 「정한 기기가 없다」·「기기를 골라 주세요」 한 줄이다 — 모든 기기를 못 쓰는 칩으로 늘어놓지 않는다.
          const noKeyDevice = row.kind === 'key' && status?.keyDevicesEnforced === true
            && (status.keyDevices?.length === 0 || (status.keyDevices === null && status.keyDevicesRun !== undefined));
          // 못 쓰는 까닭을 기기 칩 아래 줄이 이미 말하면 되풀이하지 않는다.
          const chipSaysWhy = !!cardDevices?.some((d) => (!notOnDevice(d) && d.state !== 'present') || (notOnDevice(d) && (d.state !== 'absent' || d.operatorId === runsOnOperatorId)));
          const legacyTag = isLegacyLocal(row) && hasDeviceLogins
            ? <span data-testid={`exec-credential-legacy-${row.id}`} title={t('execCred.legacyLocal.hint')} className={tag}>{t('execCred.legacyLocal')}</span> : null;
          const prefTag = prefKind !== null && prefKindOf(row) === prefKind
            ? <span data-testid={`exec-credential-preferred-${row.id}`} className={inUse}>★ {t('preferConn.first')}</span> : null;
          /** 줄 아래 늘 보이는 줄들 — 하네스 불일치·못 쓰는 까닭·고정 스레드 수. 풀 카드로 그려도 접힘과 상관없이 남는다. */
          const extraLines = (
            <>
              {cardDevices && (isLegacyLocal(row) || !row.usable || (row.kind === 'key' && !rowHarness(row))) && (
                <div data-testid={`exec-credential-meta-${row.id}`} className="flex flex-wrap gap-x-2 text-meta text-fg-muted [overflow-wrap:anywhere]">{meta(row)}</div>
              )}
              {!fits && (
                <div data-testid={`exec-credential-reason-${row.id}`} className="text-meta text-fg-muted">
                  {t('execCred.harnessMismatch', { harness: harnessName(harness) })}
                </div>
              )}
              {/* 어느 기기에서도 못 쓰는 줄은 까닭을 줄로 적는다 — 칩의 title 만으로는 왜 막혔는지 읽히지 않는다. */}
              {row.kind === 'key' && <KeyDevicesNote rowId={row.id} status={status} nameOf={(id) => data.opNames.get(id) ?? noName} />}
              {showWhy && !chipSaysWhy && !noKeyDevice && !(offWhy === 'grant_other_device' && boundElsewhere(status).length > 0) && (
                <div data-testid={`exec-credential-why-${row.id}`} className={`text-meta ${cardDevices || state === 'notInstalled' ? 'text-warning' : 'text-danger'}`}>
                  {whyText(offWhy)}
                </div>
              )}
              {status && status.humanPins > 0 && (
                <div data-testid={`exec-credential-pins-${row.id}`} className="text-meta text-fg-muted">
                  {t('execCred.humanPins', { count: status.humanPins })}
                </div>
              )}
            </>
          );
          /** 모델 칸 — 카드로 그리는 줄이면 카드 안에 둔다. 어느 연결의 모델인지 보이게. */
          const modelRow = data.lineModels && row.model !== undefined && (
            <LineModelRow agentId={agentId} row={row} name={name} harness={rowHarness(row) ?? harness} options={modelOptions}
              agentDefault={agentDefault} canEdit={canEdit} inCard={!!cardDevices} onSaved={() => load(true)} />
          );
          /** 줄 동작(단계 옮기기·↑↓·맨 위로·키 바꾸기·빼기). 풀 카드 줄은 카드 머리줄 안에 넣어 다른 줄과 폭·열을 맞춘다. */
          const rowActions = canEdit && (
                <div className="flex max-w-full shrink-0 flex-wrap items-center gap-0.5 whitespace-nowrap">
                  {tierIdx !== null && (
                    // 끌어다 놓기를 못 쓰는 사람(키보드·화면 읽기)도 같은 일을 한다 — 고르면 바로 저장된다.
                    <select data-testid={`exec-credential-move-${row.id}`} disabled={busy} value=""
                      aria-label={t('execCred.tier.moveAria', { name })} title={t('execCred.tier.moveAria', { name })}
                      className="min-h-7 rounded-row border border-border bg-surface-raised px-1 text-meta text-fg"
                      onChange={(e) => { const to = Number(e.target.value); if (Number.isInteger(to) && to !== tierIdx) moveRow(row.id, to); }}>
                      <option value="" disabled>{t('execCred.tier.move')}</option>
                      {Array.from({ length: tierCount }, (_, k) => (
                        <option key={k} value={k} disabled={k === tierIdx}>{tierName(k)}</option>
                      ))}
                      <option value={tierCount}>{t('execCred.tier.moveNew')}</option>
                    </select>
                  )}
                  {n !== null && (canOrder ? (
                    <>
                      <button type="button" className={iconBtn} disabled={busy || first} data-testid={`exec-credential-up-${row.id}`}
                        aria-label={t('execCred.move.up', { name })} title={t('execCred.move.up', { name })} onClick={() => move(i, i - 1)}>↑</button>
                      <button type="button" className={iconBtn} disabled={busy || i === ordered.length - 1} data-testid={`exec-credential-down-${row.id}`}
                        aria-label={t('execCred.move.down', { name })} title={t('execCred.move.down', { name })} onClick={() => move(i, i + 1)}>↓</button>
                    </>
                  ) : !isDefault && row.usable && fits && (
                    <button type="button" className={linkBtn} disabled={busy} data-testid={`exec-credential-top-${row.id}`}
                      aria-label={t('execCred.defaultAria', { name })} onClick={() => void run({ op: 'change', id: row.id, done: (d) => d.allowed.some((r) => r.id === row.id && r.isDefault === true) }, (api) => api.setAgentExecCredentialDefault(agentId, row.id))}>{t('execCred.move.top')}</button>
                  ))}
                  {canReplace && (
                    <button type="button" disabled={busy} className={linkBtn} data-testid={`exec-key-replace-open-${row.id}`}
                      aria-expanded={keyForm?.kind === 'edit' && keyForm.id === row.id}
                      aria-label={t('execKey.edit.title', { name })} onClick={() => toggleKeyForm('edit', row.id)}>
                      {t('execKey.edit.open')}
                    </button>
                  )}
                  {row.kind === 'key' && status?.keyDevices !== undefined && (
                    <button type="button" disabled={busy} className={linkBtn} data-testid={`exec-key-devices-open-${row.id}`} aria-expanded={keyForm?.kind === 'devices' && keyForm.id === row.id}
                      aria-label={t('execKey.devices.aria', { name })} onClick={() => toggleKeyForm('devices', row.id)}>
                      {t('execKey.devices.open')}
                    </button>
                  )}
                  {/* 키 줄은 빼기 전에 한 번 묻는다 — 「넣기」 줄이면 키도 함께 지워진다(K6). 풀·로컬 줄은 목록에서만 빠진다. */}
                  <button type="button" disabled={busy} className={linkBtn} data-testid={`exec-credential-remove-${row.id}`}
                    aria-label={t('execCred.removeAria', { name })} onClick={() => (row.kind === 'key' && row.keyLinkId
                      ? setRemoving(row.id)
                      : void removeCredential(row.id))}>
                    {t('execCred.remove')}
                  </button>
                </div>
          );
          const onDragStart = (e: DragEvent<HTMLLIElement>) => {
            e.dataTransfer.setData(DRAG_TYPE, row.id);
            e.dataTransfer.effectAllowed = 'move';
          };
          return (
            <li key={row.id} ref={fresh ? freshRef : undefined} data-testid={`exec-credential-${row.id}`} data-fresh={fresh ? 'true' : undefined}
              draggable={canDrag || undefined} onDragStart={canDrag ? onDragStart : undefined}
              className={cardDevices
                ? `flex flex-wrap items-start gap-x-3 gap-y-1 rounded-row ${fresh ? 'ring-2 ring-accent' : ''}`
                : `flex flex-wrap items-start gap-x-3 gap-y-1 rounded-row border px-3 py-2 ${fresh ? 'ring-2 ring-accent ' : ''}${state === 'unusable' && (!row.usable || allOff) ? 'border-danger-border bg-danger-surface' : 'border-border bg-surface-raised'}`}>
              {n !== null
                ? <span aria-hidden className="mt-0.5 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full border border-border text-meta font-semibold text-fg-muted">{n}</span>
                // 저장하는 동안(busy)에도 손잡이 자리는 둔다 — 지우면 줄 글자가 왼쪽으로 밀린다. 흐리게만 한다.
                : canEdit && !!groups && <span aria-hidden className={`mt-0.5 shrink-0 select-none text-meta text-fg-subtle ${canDrag ? 'cursor-grab' : 'opacity-30'}`}>⋮⋮</span>}
              {cardDevices ? (
                <div className="min-w-0 flex-1 basis-64 space-y-1">
                  <PoolCard kind={row.kind} harness={rowHarness(row) ?? (row.kind === 'key' ? null : harness)} service={serviceName(rowHarness(row) ?? harness)} name={name} devices={cardDevices} thisDeviceId={runsOnOperatorId} notedAbove={notedAbove.get(row.id)}
                    hideDevices={noKeyDevice} accounts={[]} accountsKnown={false} usageKnown={false} collapsed nowMs={now} explainThisDevice notes={<>{extraLines}{modelRow}</>}
                    nameExtra={<>{legacyTag}{prefTag}{inUseTag}</>}
                    // 상태와 버튼은 한 묶음이다 — 이름이 길면 갈라지지 않고 함께 아랫줄로 내려간다.
                    actions={<div data-testid={`exec-credential-actions-${row.id}`} className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">{canRenamePool(row, data.myOperators) && <PoolRowName row={row} shown={name} auto={autoName(row)} onSaved={load} pencilOnly />}{stateBadge}{rowActions}</div>} />
                </div>
              ) : (
              <div className="min-w-0 flex-1 basis-48">
                <div className="flex flex-wrap items-baseline gap-1.5 text-body font-medium [overflow-wrap:anywhere]">
                  {canRenamePool(row, data.myOperators)
                    ? <PoolRowName row={row} shown={name} auto={autoName(row)} onSaved={load} />
                    : name}
                  <span className={tag}>{kindLabel(row.kind)}</span>
                  {rowService(row) && <span data-testid={`exec-credential-service-${row.id}`} className={tag}>{rowService(row)}</span>}
                  {legacyTag}
                  {prefTag}
                  {inUseTag}
                  {stateBadge}
                </div>
                <div className="flex flex-wrap gap-x-2 text-meta text-fg-muted [overflow-wrap:anywhere]">{meta(row)}</div>
                {/* 줄 상태(AG1) — 이 줄을 어느 기기에서 쓸 수 있나. 판정·까닭은 서버 답 그대로다. 기기 이름은 글자로만 그린다. */}
                {status && status.devices.length > 0 && (
                  <div data-testid={`exec-credential-devices-${row.id}`} className="flex flex-wrap items-baseline gap-x-2 text-meta text-fg-muted [overflow-wrap:anywhere]">
                    <span>{t('execCred.devices')}</span>
                    {status.devices.map((d) => {
                      const device = data.opNames.get(d.operatorId) ?? noName;
                      // 쓸 수 있는 기기인데 이름을 모르면 ✓ 없이 글자만 흐리게 — 못 읽은 것이 잘된 일로 읽히지 않게.
                      if (d.usable && !data.opNames.has(d.operatorId)) return <span key={d.operatorId} data-usable="true" className="text-fg-subtle">{device}</span>;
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
                {extraLines}
              </div>
              )}
              {!cardDevices && rowActions}
              {!cardDevices && modelRow}
              {isLegacyLocal(row) && localExtra && <div className="min-w-0 basis-full">{localExtra}</div>}
              {keyFormHeld === row.id && keyFormDirty && keyForm && (
                <p role="alert" data-testid="exec-key-form-held" className="basis-full text-meta text-warning"><span aria-hidden>! </span>{t('execKey.formHeld', { name: allowedById.has(keyForm.id) ? rowName(allowedById.get(keyForm.id)!) : noName })}</p>
              )}
              {keyForm?.kind === 'edit' && keyForm.id === row.id && (
                <EditExecKeyForm credentialId={row.id} title={name} replaceOnly={(v) => getController().api.replaceAgentExecKey(agentId, row.id, v)}
                  onDirty={setKeyFormDirty} onClose={closeKeyForm} onSaved={() => { closeKeyForm(); setKeyNote('replaced'); void load(); }} />
              )}
              {canEdit && keyForm?.kind === 'devices' && keyForm.id === row.id && status?.keyDevices !== undefined && (
                <KeyDevicesForm agentId={agentId} credentialId={row.id} name={name} status={status}
                  choices={data.opsState === 'failed' ? null : [...data.ops.values()].filter((o) => data.myOperators.has(o.id) && o.revokedAt == null).map((o) => ({
                    id: o.id, name: data.opNames.get(o.id) ?? noName, live: live(o.id), current: o.id === runsOnOperatorId,
                    runsAgent: status.keyDevicesRun === true || status.devices.some((d) => d.operatorId === o.id),
                  }))}
                  onDirty={setKeyFormDirty}
                  onStale={() => void load(true)}
                  onDone={(saved) => { closeKeyForm(); if (saved) { setDevicesSaved(row.id); void load(true); } }} />
              )}
              {devicesSaved === row.id && <p role="status" data-testid="exec-key-devices-saved" className="basis-full text-meta text-link"><span aria-hidden>✓ </span>{t('execKey.devices.done')}</p>}
              {failedAt(row.id)}
            </li>
          );
        };

        /** 단계 그룹 하나. `ids` 가 비면 화면에만 있는 빈 단계다(D2). */
        const tierBox = (tierIds: readonly string[], k: number) => {
          const rows = tierIds.map((id) => allowedById.get(id)).filter((r): r is ExecCredentialRow => r !== undefined);
          const name = tierName(k);
          const draft = rows.length === 0;
          const lastReal = (groups?.length ?? 0) - 1;
          const onDrop = (e: DragEvent<HTMLDivElement>) => {
            const id = e.dataTransfer.getData(DRAG_TYPE);
            setDropOn(null);
            if (!id || !allowedById.has(id) || tierIds.includes(id)) return;
            e.preventDefault();
            moveRow(id, k);
          };
          const onDragOver = (e: DragEvent<HTMLDivElement>) => {
            if (!canDrag || !Array.from(e.dataTransfer.types).includes(DRAG_TYPE)) return;
            e.preventDefault();
            e.dataTransfer.dropEffect = 'move';
            if (dropOn !== k) setDropOn(k);
          };
          return (
            <div key={draft ? `empty-${k}` : tierIds[0]} data-testid={`exec-tier-${k + 1}`} data-empty={draft ? 'true' : undefined}
              role="group" aria-label={name}
              onDragOver={canDrag ? onDragOver : undefined} onDragLeave={canDrag ? () => setDropOn(null) : undefined} onDrop={canDrag ? onDrop : undefined}
              className={`rounded-row border ${dropOn === k ? 'border-accent' : 'border-border'}`}>
              {/* 단계 머리는 이름·줄 수·↑↓·⋯ 다. 「지금 쓰는 단계」는 뒤 단계로 넘어갔을 때만 붙는다(에이전트 설정 8판). */}
              <div className="flex flex-wrap items-center gap-2 border-b border-border bg-surface-sunken px-3 py-1.5">
                <span className="text-body font-semibold text-fg">{name}</span>
                <span data-testid={`exec-tier-count-${k + 1}`} className="text-meta text-fg-subtle">
                  {draft ? t('execCred.tier.empty') : t('execCred.tier.rows', { count: rows.length })}
                </span>
                {using?.kind === 'over' && prefKind === null && using.only === null && using.tier === k && (
                  <span data-testid={`exec-tier-in-use-${k + 1}`} className={inUse}>{t('execCred.using.tier')}</span>
                )}
                <span className="flex-1" />
                {canEdit && (
                  <span className="relative flex items-center gap-0.5">
                    <button type="button" className={iconBtn} disabled={busy || draft || k === 0} data-testid={`exec-tier-up-${k + 1}`}
                      aria-label={t('execCred.tier.up', { tier: name })} title={t('execCred.tier.up', { tier: name })}
                      onClick={() => groups && saveGroups(swapTiers(groups, k, k - 1))}>↑</button>
                    <button type="button" className={iconBtn} disabled={busy || draft || k >= lastReal} data-testid={`exec-tier-down-${k + 1}`}
                      aria-label={t('execCred.tier.down', { tier: name })} title={t('execCred.tier.down', { tier: name })}
                      onClick={() => groups && saveGroups(swapTiers(groups, k, k + 1))}>↓</button>
                    {/* ⋯ 메뉴는 공용 Menu 프리미티브다 — 밖 누름·Esc(⋯에 포커스가 있어도)·↑↓ 이동·포커스 되돌림을 거기서 받는다. */}
                    <Menu
                      placement="bottom"
                      className="right-0"
                      items={draft
                        ? [{ label: t('execCred.tier.removeEmpty'), onSelect: () => setEmptyTiers((m) => Math.max(0, m - 1)) }]
                        : [{ label: t('execCred.tier.mergeUp'), disabled: k === 0, onSelect: () => { if (groups) saveGroups(mergeIntoAbove(groups, k)); } }]}
                      renderTrigger={(props) => (
                        <button type="button" {...props} className={iconBtn} disabled={busy} data-testid={`exec-tier-menu-${k + 1}`}
                          aria-label={t('execCred.tier.menu', { tier: name })} title={t('execCred.tier.menu', { tier: name })}>⋯</button>
                      )}
                    />
                  </span>
                )}
              </div>
              {draft ? (
                <p className="px-3 py-2 text-meta italic text-fg-subtle">{t('execCred.tier.emptyHint')}</p>
              ) : (
                <ul className="space-y-1.5 p-2">
                  {rows.map((r) => rowItem(r, null, k))}
                </ul>
              )}
            </div>
          );
        };

        return (
          <>
            {failed && !failed.pref && !failedRowShown && failNote(failed)}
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
                    className="rounded-row bg-fg px-3 py-1 text-meta font-medium text-surface hover:opacity-90 disabled:opacity-50"
                    onClick={() => void run({ op: 'add', id: null, done: (d) => d.allowed.some((r) => r.id === local.id && r.isDefault === true) }, async (api) => {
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
                {t('agents.lane.stdioAttached', { count: stdioServers.length, names: stdioServers.join(', ') })}
                {onOpenPermissions && (
                  <>{' '}<button type="button" className="underline" onClick={onOpenPermissions}>{t('agents.lane.detachInPermissions')}</button></>
                )}
              </div>
            )}
            {addingKey > 0 && (
              <AddExecKeyForm agentId={agentId} harness={harness} lineModels={data.lineModels} anyHarness={data.lineHarness} lineNumber={ordered.length + 1} unset={!data.configured} again={addingKey}
                canCustomAddress={devices?.isAdmin ?? false}
                onDone={(made, id, missed) => { setAddingKey(0); if (made) { setKeyNote(missed ? 'modelMissed' : 'added'); setFreshId(id ?? null); void load(); } }} />
            )}
            {groups && ordered.length > 0 && (
              <div data-testid="exec-credentials-tiers" className="space-y-2">
                {using && (
                  <TierUseNotice use={using} now={now} byOrder={prefKind !== null}
                    name={using.kind === 'over' && using.only !== null ? rowName(allowedById.get(using.only)!) : null} />
                )}
                {groups.flatMap((g, k) => [
                  ...(data.lineModels && k > 0 ? [<p key={`next-${k}`} className="text-center text-meta text-fg-muted">{prefKind === null && <span aria-hidden>↓ </span>}{t(prefKind === null ? 'lineModel.nextTier' : 'preferConn.nextModel')}</p>] : []),
                  tierBox(g, k),
                ])}
                {Array.from({ length: emptyTiers }, (_, m) => tierBox([], groups.length + m))}
                {canEdit && (
                  <button type="button" data-testid="exec-tier-new" disabled={busy}
                    className="w-full rounded-row border border-dashed border-border px-3 py-1.5 text-meta text-link hover:bg-surface-sunken disabled:opacity-50"
                    onClick={() => setEmptyTiers((m) => m + 1)}>
                    {t('execCred.tier.new')}
                  </button>
                )}
              </div>
            )}
            {!groups && ordered.length > 0 && (
              <ol data-testid="exec-credentials-order" aria-label={t('execCred.title')} className="space-y-1.5">
                {ordered.map((row, i) => rowItem(row, i + 1, null))}
              </ol>
            )}
            {data.lineModels && ordered.length > 0 && (
              <p data-testid="line-model-cost" className="text-meta text-fg-muted">{t(prefKind === null ? 'lineModel.costNote' : 'preferConn.costNote')}</p>
            )}
            {data.lineModels && defaultModel && (
              <details data-testid="line-model-default" className="rounded-row border border-border px-3 py-2">
                <summary className="cursor-pointer text-meta text-fg">{t('lineModel.defaultFold', { model: agentDefault ?? t('threadModel.picker.harnessDefault') })}</summary>
                <div className="mt-2 space-y-3">{defaultModel}</div>
              </details>
            )}
            {!hasLocalRow && localExtra}
            {/* 빈 묶음은 그리지 않는다(designer s415 B) — 「0 · 모두 넣었다」·「키 줄이 없다」 같은 줄은 할 일이 없는 개발 낱말이다.
                묶음이 다 비면 제목째 숨긴다. */}
            {addableKinds.length > 0 && (() => {
              const openTab: Kind = addTab && addableKinds.includes(addTab) ? addTab : addableKinds[0]!;
              // 에이전트 하네스로 못 쓰는 줄은 기본으로 숨긴다(P3) — 줄 하네스 서버에서도 그 줄은 다른 하네스로 돌 뿐 더할 수는 있다.
              const hiddenRow = (row: ExecCredentialRow) => !credentialFitsHarness(row, harness);
              const addRow = (row: ExecCredentialRow) => {
                const fits = fitsRow(row);
                const name = rowName(row);
                const dim = !fits;
                const hide = hiddenRow(row) && !showHidden;
                // 다른 까닭으로 이미 못 더하는 줄에는 기기 이야기를 겹쳐 적지 않는다. 실패가 서면 그것이 대신한다.
                const place = canEdit && fits && row.usable ? placeOf(row) : null;
                const off = place?.kind === 'elsewhere';
                const failure = failedAt(row.id);
                const shortId = `${reasonId}-${row.id}`;
                const placeNote = () => {
                  if (!place) return null;
                  const common = { testId: `exec-credential-place-${row.id}`, shortId };
                  if (poolHolderCount(row) === 0) return <ReasonNote {...common} mark="warn" short={t('execCred.state.noDevice')} />;
                  if (place.kind === 'unknown') return <ReasonNote {...common} mark="unknown" short={t('execCred.place.unknown')} detail={[t('execCred.place.unknown.detail')]} />;
                  if (place.kind === 'elsewhere') return <ReasonNote {...common} mark="no" short={t('execCred.place.off')} peek={peekAdd === row.id} {...elsewhere(nowOn(row, place.devices), false)} />;
                  const here = nowOn(row, place.devices);
                  // 일하는 기기에서는 사라졌고 다른 기기에만 남았다. 서버가 받아 주므로 [추가]는 켜 두고, 못 더한다는 설명도 붙이지 않는다.
                  if (here.length === 0) return <ReasonNote {...common} mark="warn" short={t('execCred.place.off')} />;
                  const names = known(here);
                  if (names.length === 0) return <ReasonNote {...common} mark="ok" short={t('execCred.place.onNoName')} />;
                  return names.length === 1
                    ? <ReasonNote {...common} mark="ok" short={t('execCred.place.on', { devices: names[0]! })} />
                    : <ReasonNote {...common} mark="ok" short={t('execCred.place.onMany', { n: names.length })} detail={[names.join(' · ')]} />;
                };
                return (
                  <div key={row.id} data-testid={`exec-credential-${row.id}`} data-dim={dim ? 'true' : 'false'} data-hidden={hiddenRow(row) ? 'true' : undefined}
                    hidden={hide || undefined}
                    className={`flex flex-wrap items-start gap-x-3 gap-y-1 border-l-4 border-t border-border px-4 py-2 first:border-t-0 ${KIND_STRIPE[row.kind]}`}>
                    <div className={`min-w-0 flex-1 basis-48 ${dim ? 'opacity-50' : ''}`}>
                      <div className="flex flex-wrap items-baseline gap-1.5 text-body font-medium [overflow-wrap:anywhere]">
                        {canRenamePool(row, data.myOperators)
                          ? <PoolRowName row={row} shown={name} auto={autoName(row)} onSaved={load} />
                          : name}
                        {rowService(row) && <span data-testid={`exec-credential-service-${row.id}`} className={tag}>{rowService(row)}</span>}
                        {isLegacyLocal(row) && hasDeviceLogins && (
                          <span data-testid={`exec-credential-legacy-${row.id}`} title={t('execCred.legacyLocal.hint')} className={tag}>{t('execCred.legacyLocal')}</span>
                        )}
                        {!row.usable && (
                          <span className="rounded-row border border-danger-border bg-danger-surface px-1.5 text-meta font-normal text-danger">{t('execCred.unusable')}</span>
                        )}
                        {isLegacyLocal(row) && !data.configured && (
                          <span className="rounded-row border border-dashed border-border px-1.5 text-meta font-normal text-fg-subtle">{t('execCred.runsNow')}</span>
                        )}
                      </div>
                      <div className="flex flex-wrap gap-x-2 text-meta text-fg-muted [overflow-wrap:anywhere]">{meta(row)}</div>
                    </div>
                    {canEdit && (
                      // 다른 기기의 풀이면 `disabled` 대신 `aria-disabled` 다 — 마우스·포커스가 닿아야 까닭을 읽는다.
                      <button type="button" data-testid={`exec-credential-add-${row.id}`} disabled={busy || !fits || !row.usable}
                        aria-disabled={off || undefined} aria-describedby={off && !failure ? shortId : undefined}
                        aria-label={t('execCred.addAria', { name })}
                        className={`shrink-0 px-1.5 text-meta disabled:opacity-40 disabled:no-underline ${off ? 'cursor-default rounded-row border border-dashed border-border-strong text-fg-subtle' : 'text-link hover:underline'}`}
                        onMouseEnter={off ? () => setPeekAdd(row.id) : undefined} onMouseLeave={() => setPeekAdd(null)}
                        onClick={() => { if (!off) void addCredential(row.id); }}>
                        {t('execCred.add')}
                      </button>
                    )}
                    {!fits && (
                      <div data-testid={`exec-credential-reason-${row.id}`} className="basis-full text-meta text-fg-muted">
                        {t('execCred.harnessMismatch', { harness: harnessName(harness) })}
                      </div>
                    )}
                    {failure ?? placeNote()}
                  </div>
                );
              };
              return (<>
                <div className="pt-1 text-meta font-semibold text-fg-muted">{t('execCred.others')}</div>
                {/* 종류별 탭(P3) — 풀·API 키·기기 로그인이 한 목록에 섞여 읽히지 않게. 닫힌 탭의 줄도 DOM 에는 남는다(hidden). */}
                <div role="tablist" aria-label={t('execCred.addTabs')} data-testid="exec-credentials-add-tabs" className="flex flex-wrap gap-1 border-b border-border">
                  {addableKinds.map((kind) => {
                    const n = addable.filter((r) => r.kind === kind && (showHidden || !hiddenRow(r))).length;
                    const on = kind === openTab;
                    return (
                      <button key={kind} type="button" role="tab" id={`exec-add-tab-${kind}`} aria-selected={on} aria-controls={`exec-add-panel-${kind}`}
                        data-testid={`exec-credentials-tab-${kind}`}
                        className={`-mb-px inline-flex min-h-7 items-center gap-1.5 border-b-2 px-2 py-1 text-meta ${on ? 'border-fg font-semibold text-fg' : 'border-transparent text-fg-muted hover:text-fg'}`}
                        onClick={() => setAddTab(kind)}>
                        <CredentialKindBadge kind={kind} />
                        <span className="text-fg-subtle">{n}</span>
                      </button>
                    );
                  })}
                </div>
                {addableKinds.map((kind) => {
                  const rows = addable.filter((r) => r.kind === kind);
                  const hiddenN = rows.filter(hiddenRow).length;
                  // 기기 로그인은 기기별로 묶는다 — 옛 로컬(배정 기기 로그인)은 「배정 기기」 묶음이다.
                  const buckets: { key: string; label: string | null; rows: ExecCredentialRow[] }[] = [];
                  if (kind === 'local') {
                    for (const r of rows) {
                      const key = isLegacyLocal(r) ? '' : (r.operatorId ?? '?');
                      let b = buckets.find((x) => x.key === key);
                      if (!b) {
                        b = { key, label: key === '' ? t('execCred.deviceGroup.assigned') : (r.operatorId && data.opNames.get(r.operatorId)) || noName, rows: [] };
                        buckets.push(b);
                      }
                      b.rows.push(r);
                    }
                  } else buckets.push({ key: kind, label: null, rows });
                  return (
                    <div key={kind} role="tabpanel" id={`exec-add-panel-${kind}`} aria-labelledby={`exec-add-tab-${kind}`} hidden={kind !== openTab || undefined}
                      data-testid={`exec-credentials-group-${kind}`} className="space-y-1">
                      {hiddenN > 0 && (
                        <div className="flex flex-wrap items-baseline gap-2 text-meta text-fg-subtle">
                          <span>{t('execCred.hidden.hint')}</span>
                          <button type="button" data-testid={`exec-credentials-hidden-${kind}`} aria-expanded={showHidden}
                            className="min-h-7 px-1 text-link hover:underline" onClick={() => setShowHidden((v) => !v)}>
                            {t(showHidden ? 'execCred.hidden.hide' : 'execCred.hidden.show', { n: hiddenN })}
                          </button>
                        </div>
                      )}
                      {/* 숨김이 켜져 있으면 보이는 줄이 0인 묶음은 머리·테째 숨긴다(designer 3, 탭 숫자와 같은 기준). 줄처럼 DOM 에는 남는다(hidden). */}
                      {buckets.map((b) => (
                        <div key={b.key} data-testid={b.label !== null ? `exec-credentials-device-group-${b.key || 'assigned'}` : undefined}
                          hidden={(!showHidden && b.rows.every(hiddenRow)) || undefined}
                          className="overflow-hidden rounded-row border border-border bg-surface-raised">
                          {b.label !== null && (
                            <div className="border-b border-border bg-surface-sunken px-4 py-1 text-meta font-semibold text-fg-muted">{b.label}</div>
                          )}
                          {b.rows.map(addRow)}
                        </div>
                      ))}
                    </div>
                  );
                })}
              </>);
            })()}
            {/* 목록 → 더할 자격 → 도는 기기: 순서 정하기와 줄 더하기는 한 동선이라 기기 칸이 그 사이를 가르지 않는다(designer). */}
            {devices && canEdit && (
              <AgentDevicePick agentId={agentId} agentName={devices.agentName ?? ''} disabled={devices.disabled || busy}
                runnerOf={(id) => data.deviceRunners?.get(id)} onReady={setDevicePicked} flash={devices.flash} />
            )}
            {devices && !devicePicked && (
              <ExtraDevicesSection
                onRunDevice={devices.onRunDevice}
                agentId={agentId}
                assignedOperatorId={devices.assignedOperatorId}
                operators={data.opsState === 'failed' ? devices.operators : [...data.ops.values()]}
                statusUnknown={data.opsState !== 'ok'}
                onAddMode={setAddDevices}
                addRequest={deviceRequest}
                agentName={devices.agentName}
                onListed={devices.onListed}
                onMakeBase={devices.onMakeBase}
                onUnassign={devices.onUnassign}
                flash={devices.flash}
                isAdmin={devices.isAdmin}
                myId={devices.myId}
                disabled={devices.disabled || busy}
                lineChoices={lineChoices}
                lineOf={(id) => { const r = allowedById.get(id); return r && { name: rowName(r), isKey: r.kind === 'key' }; }}
                canEditLines={canEdit}
                noLine={noLine}
                runnerOf={(id) => data.deviceRunners?.get(id)}
                whyShownAbove={(id) => data.allowed.some((r) => r.kind === 'pool'
                  && poolDevicesOf(data.lines?.get(r.id), data.opNames)?.some((d) => d.operatorId === id && d.state === 'present'))}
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
              // 따로 만든 비밀은 줄을 빼도 남고, 이 줄에서 고른 기기 제한만 없어진다.
              const ls = data.lines?.get(removingRow.id);
              const unlimits = !kl?.entered && ls?.keyDevicesEnforced === true && !!ls.keyDevices;
              return (
                <ConfirmDialog
                  title={t('execKey.remove.title', { n: String(removingIdx + 1), name: rowName(removingRow) })}
                  detailKind="note"
                  detail={<>{what}{unlimits && <><br />{t('execKey.remove.devices')}</>}{pins > 0 && <><br />{t('execKey.remove.pins', { n: String(pins) })}</>}</>}
                  confirmLabel={kl?.entered ? t('execKey.remove.confirmWithKey') : t('execKey.remove.confirm')}
                  cancelLabel={t('execKey.cancel')}
                  danger
                  busy={busy}
                  onCancel={() => setRemoving(null)}
                  onConfirm={() => { const id = removingRow.id; void removeCredential(id).then(() => setRemoving(null)); }}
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
/**
 * `shown` = 화면이 부르는 이름. `auto` = 그 이름을 화면이 지었나 — 그러면 빈칸으로 열고 지은 이름은 흐린 예시로만 둔다.
 * 채워 두면 가려지던 풀 이름과 구분용 임의 글자가 모두에게 보이는 이름에 섞여 저장된다.
 */
function PoolRowName({ row, shown, auto, onSaved, pencilOnly = false }: { row: ExecCredentialRow; shown: string; auto: boolean; onSaved: () => Promise<unknown>; pencilOnly?: boolean }) {
  const t = useT();
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const cancel = () => { setDraft(null); setError(null); };
  const save = async (raw: string) => {
    if (saving) return;
    const name = raw.trim();
    // 비었거나 바뀐 것이 없으면 요청 없이 닫는다 — 칸 밖을 누를 때마다 감사가 쌓이지 않게.
    if (name === '' || name === row.name || name === shown) { cancel(); return; }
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
        {!pencilOnly && <span className="min-w-0 [overflow-wrap:anywhere]">{shown}</span>}
        <button
          type="button"
          data-testid={`exec-credential-rename-${row.id}`}
          aria-label={t('execCred.rename.action', { name: shown })}
          title={t('execCred.rename.action', { name: shown })}
          className="shrink-0 rounded-row p-0.5 text-fg-subtle opacity-60 hover:bg-surface-sunken hover:opacity-100"
          onClick={() => { setError(null); setDraft(auto ? '' : shown); }}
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
        placeholder={auto ? shown : undefined}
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
