/**
 * 하네스 계정 풀 설정 — `HarnessAccountsSection`(H11b, 2026-12-09). 등록된 하네스(claude·codex …)마다 이 같은 풀 UI 가
 * 한 칸씩 선다. 하네스마다 다른 것은 등록부의 꽂음 칸(로그인 방식·사용량)뿐이고, 요청은 `harnessAccountsApi` 가 고른다.
 * 아래 머리말은 claude 칸에서 시작한 규율이고 모든 하네스에 그대로 걸린다.
 *
 * ## 이 화면이 하는 일과 하지 않는 일
 *
 * **하지 않는 것**: 디렉터리를 읽거나 프로그램을 띄우는 일. 웹뷰에는 그 표면이 **의도적으로**
 * 없다(`capabilities/default.json` 에 `shell:allow-execute` 가 0개, `#513` 이 지웠다). 전부
 * 데몬에 이름 붙은 연산으로 부탁한다 — 이 화면이 넘기는 것은 이름·코드·id 뿐이다.
 *
 * **하는 것**: 무엇이 있는지 보여 주고, 무엇이 바뀔지 말하고, 되돌릴 수 없는 일에 확인을 둔다.
 *
 * ## 세 가지를 반드시 말한다
 *
 * 1. **계정의 정체**(이메일·조직·구독). 이름만 보여 주면 그건 사용자가 붙인 별명일 뿐이고,
 *    "회사 계정이 어느 것인가"를 여기서 알 수 없다. 그래서 줄의 첫 칸이 **팀**이고 계정 이름은
 *    옆에 작은 id 로만 선다 — 추가할 때 이름을 묻지도 않는다(`newClaudeAccountId`). 사람이 붙인
 *    `lime` 이 재인증 뒤 Lychee 팀을 가리키는 일이 실제로 있었다(2026-09-29).
 * 2. **언제부터 반영되는가.** 러너는 멘션 턴마다 풀을 다시 읽는다(2026-09-30,
 *    `agent/src/claudeAccounts.ts::createLiveAccountLane`) — 재시작은 필요 없지만, 이미 계정에
 *    고정된 스레드는 그대로이고 **새 스레드부터** 따른다는 것을 말해 둔다.
 * 3. **두 번째 계정부터 시크릿 창**이 필요하다는 사실. 그러지 않으면 기존 쿠키로 같은 계정에
 *    다시 로그인되고, 사용자는 "두 번 등록했는데 하나뿐"을 보게 된다. 브라우저를 자동으로
 *    열지 않고 **링크를 보여 주는** 이유의 절반이 이것이다.
 *
 * ## 사용량은 공급자가 말한 % 뿐이다 (2026-09-29)
 *
 * 계정 줄 아래의 막대 두 개(5시간·주간)가 전부다 — CLI(`claude -p /usage`) 먼저, 실패하면 같은
 * API(`operator/src/usageChain.ts`). 앞판은 여기에 트랜스크립트 토큰 합계·응답 수·한도 사건으로
 * 짐작한 상태 알약을 표로 그렸는데(#702), 분모가 없어 "몇 % 남았나"에 답하지 못했고 공급자 %가
 * 생긴 뒤로는 같은 질문에 두 답을 주는 셈이라 걷어 냈다.
 *
 * 파괴적 조작은 `⋯` 뒤에 둔다 — 안전은 색이 아니라 확인 단계가 진다.
 *
 * UI 문자열은 **영어**다 — 저장소 관례이고 한 번 어겨 되돌린 적이 있다. 주석은 한국어다.
 */
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ComponentProps, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

import { CLAUDE_POOL_NAME_PATTERN, resolveAssignThresholds, type ClaudePoolsConfig } from '@harkroom/shared/claudePools';

import {
  hasClaudeAccountsSurface,
  newClaudeAccountId,
  sameSignInAs,
  takeClaudeReauthRequest,
  type ClaudeAccountsSnapshot,
  type ClaudeAccountView,
  type ClaudeAuthStatus,
} from '../../lib/claudeAccounts';
import {
  FALLBACK_HARNESSES,
  harnessAccountsApi, loginTerminalFailed, oneAccountHarness,
  type AccountLoginEvent,
  type HarnessSpec,
} from '../../lib/harnessAccounts';
import { getExternalOpener } from '../../lib/openExternal';
import { ConfirmDialog } from '../ConfirmDialog';
import { Menu } from '../Menu';
import { Button, Field, SettingsGroup, SettingsPage, TextInput } from './primitives';
import { GrokCliRow, GrokNoLoginNote, grokLoginNote, grokNeedsCli, grokNoLogin, useGrokCli } from './GrokCli';
import { LoadError, Mark, RowActions, RowNote, SettingBox, SettingRow, Tag } from './rows';
import { serviceName } from './serviceName';
import { deviceNames, usePoolDevices, type PoolDeviceIndex } from './usePoolDevices';
import { AccountRowsSkeleton, ProviderUsageBars, ProviderUsageSkeleton, UsageRefreshControl } from './ProviderUsageBars';
import { ClaudeAssignThresholdsRow } from './ClaudeAssignThresholds';
import { localFailure, localLimits, type ShownStatus, type UsageRow } from '../../lib/allUsage';
import { countedOf, findPool, findTwins, modelsOf, newest, RemoteRows, serverAccount, sharedPools, sideOf, type CountedAccount, type RowMark, type UsageBoard } from './usageBoard';
import { DeviceChips, PoolAvailable, UsageLine } from './UsageRows';
import { refreshKey, usageFor, usageKindOf, usageUpdatedAt, useProviderUsage } from '../../lib/providerUsage';
import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey, Translate } from '../../i18n';
import { errorText } from '../../lib/errorText';

/**
 * 「AI 연결」 화면이 서비스 묶음마다 건네는 것. 로그인 진행 칸은 화면 맨 위 한 자리(`loginSlot`)에 서고, 사용량 새로고침과 수는
 * 화면 머리·거르기가 쓴다. 없으면 이 묶음 혼자 선다(떼어 낸 화면·시험).
 */
export interface AccountsPage {
  loginSlot: HTMLElement | null;
  /** [+ 연결 추가] 가 시킨 로그인. `n` 이 바뀔 때 한 번 한다. */
  request: { harness: string; pool: string; create: boolean; n: number } | null;
  hidden: boolean;
  devices: PoolDeviceIndex;
  onSummary(harness: string, next: AccountsSummary): void;
  /** 연결 이름 옆의 회사·개인 표시. 낼 것이 없으면 비운다. */
  poolTag?(runnerHarness: string, pool: string): ReactNode;
  /** 내 모든 기기의 사용량. 없으면(옛 서버) 이 기기의 값만 앞 모습으로 그린다. */
  board?: UsageBoard | null;
}
export interface AccountsSummary {
  /** 목록을 읽었으면 연결 이름들, 아직이면 null. */
  pools: string[] | null;
  failed: boolean;
  usage: { refreshing: boolean; updatedAtMs: number | null; error: string | null; refresh(): void } | null;
  /** 사용량 판이 있을 때, 이 묶음에 선 계정들의 상태(다른 기기에만 있는 계정도 든다). */
  counted?: CountedAccount[];
}

/** 되돌릴 수 없는 일 하나를 기다리는 상태. `null` 은 대기 중인 것이 없다. */
type Pending =
  | { kind: 'account'; pool: string; account: string; who: string; label: string }
  | { kind: 'pool'; pool: string }
  | null;

/**
 * 다시 로그인을 묻는 중인 계정. 삭제(`Pending`)와 따로 둔다 — 되돌릴 수 없는 일이 아니라서
 * 확인창의 색·버튼이 다르고, 확인하면 곧바로 아래 로그인 패널이 선다.
 */
interface ReauthAsk { pool: string; account: string; who: string; label: string }

/** 진행 중인 로그인 하나. 화면에 둘을 동시에 두지 않는다 — 코드 입력란이 둘이면 헷갈린다. */
interface LoginState {
  pool: string;
  account: string;
  /**
   * 있는 계정에 **다시** 로그인하는가(이름·풀·순서·세션은 그대로, 인증만 바뀐다). 아니면 추가다.
   * `label` 은 패널 제목에 쓰는 그 계정의 지금 정체다.
   */
  reauth?: { label: string };
  loginId: string | null;
  url: string | null;
  error: string | null;
  /** 실패로 끝났을 때의 종료 코드. 없으면(옛 오퍼레이터) `error` 를 그대로 보인다. */
  exitCode?: number | null;
  done: boolean;
}

/** 하네스마다 상태 칸이 조금 다르다 — claude 는 팀·구독, codex 는 플랜. 화면은 있는 칸만 잇는다. */
type AnyAuthStatus = ClaudeAuthStatus & { plan?: string };

/**
 * 로그인된 줄의 한 줄 이름. 메일·조직·플랜이 없는 하네스(opencode·kilo·pi)는 빈 글자가 되므로 계정 id(`name`)로
 * 채운다 — 삭제 확인 문구·`title` 이 비지 않게(designer #3122 n2).
 */
function statusLine(status: AnyAuthStatus, t: Translate, name: string): string {
  if (!status.loggedIn) return t('claudeAccounts.notSignedIn');
  return [status.email, status.orgName, status.subscriptionType ?? status.plan].filter(Boolean).join(' · ') || name;
}

/** 줄 첫 칸. 계정을 가리키는 것은 **로그인한 팀**이다 — 디렉터리 이름은 id 일 뿐이다. */
function teamLabel(a: ClaudeAccountView, t: Translate): string {
  // 흔적을 파일로 못 보는 하네스(omp) — 폴더만 있어도 loggedIn 이라 「로그인됨」이라 말하지 않는다(designer #3122 ①).
  if (a.status.marker === 'unknown') return t('harnessAccounts.loginUnknown');
  if (!a.status.loggedIn) return t('claudeAccounts.notSignedIn');
  // 메일·조직이 없는 하네스(opencode 등)는 id 를 되풀이하지 않는다 — id 는 둘째 칸에만 선다(designer #3122 n1).
  return a.status.orgName ?? a.status.email ?? t('harnessAccounts.signedIn');
}

/** 터미널 로그인은 계정 폴더가 먼저 생긴다 — 로그인한 적이 없을 수 있어 「로그인 풀림」이라고 하지 않는다. */
const neverIn = (spec: HarnessSpec, a: ClaudeAccountView): boolean => spec.login === 'terminal' && !a.status.loggedIn && !a.authFailure;

/** 첫 칸 색 — 모름은 경고가 아니라 흐린 글자다. */
function teamTone(a: ClaudeAccountView): string {
  if (a.status.marker === 'unknown') return 'text-fg-muted';
  return a.status.loggedIn ? 'text-fg' : 'text-warning';
}

/** 둘째 칸의 글자. 팀은 첫 칸이 이미 말했으니 여기서 되풀이하지 않는다. */
function signedInAs(status: AnyAuthStatus): string {
  // 조직이 없으면 첫 칸이 이미 메일이다.
  return [status.orgName ? status.email : null, status.subscriptionType ?? status.plan].filter(Boolean).join(' · ');
}

/**
 * 이 계정의 로그인이 **풀렸다**(2026-10-15, 로그인 끊김 경고 ③-2). 둘 중 하나면 그렇다: 러너가 이 계정의 턴을
 * 하네스 로그인 실패로 넘겼다(`authFailure`, operator #1386), 또는 사용량 조회가 401 을 받았다. `status.loggedIn` 은
 * Keychain 항목의 존재만 봐서 만료 계정도 참이다 — 그것만 믿으면 풀린 계정이 「로그인됨」으로 보인다.
 */
/**
 * 표식 시각을 ` · 14:02` 로. 깨진 값(유한하지만 Date 범위 밖)이면 **시각을 뺀다** — `Intl.DateTimeFormat.format`
 * 이 RangeError 를 던져 설정 화면이 통째로 깨지지 않게(security n2).
 */
function formatAtTime(locale: string, atMs: number): string {
  const d = new Date(atMs);
  if (Number.isNaN(d.getTime())) return '';
  return ` · ${new Intl.DateTimeFormat(locale, { hour: 'numeric', minute: '2-digit' }).format(d)}`;
}

function isSignedOut(a: ClaudeAccountView, usageError: string | undefined): boolean {
  return !!a.authFailure || usageError === 'unauthorized';
}

/** 「터미널을 열었다」 안내 문구 — pi 는 로그인 명령이 없어 `/login` 을 말해 주고, 흔적 「모름」은 닫기를 말한다. */
function terminalNoteKey(spec: HarnessSpec, acct: ClaudeAccountView | undefined): MessageKey {
  if (spec.login !== 'terminal') return 'claudeAccounts.terminal.opened';
  if (spec.harness === 'pi') return 'harnessAccounts.terminalLogin.openedPi';
  if (acct?.status.marker === 'unknown') return 'harnessAccounts.terminalLogin.openedUnknown';
  return 'harnessAccounts.terminalLogin.opened';
}

/** 메뉴·확인창에서 이 계정을 부르는 말. 줄에 보이는 것과 같아야 한다 — 메일이고, 메일이 없거나 겹치면 이름표다. */
function accountWho(a: ClaudeAccountView, all: ClaudeAccountView[]): string {
  return a.status.loggedIn && a.status.email && !sameSignInAs(all, a.name) ? a.status.email : a.name;
}

/** `풀/계정` 으로 들고 있는 계정을 부르는 말. */
function nameOfOpened(all: ClaudeAccountView[], opened: string): string {
  const a = all.find((x) => x.name === opened.split('/')[1]);
  return a ? accountWho(a, all) : opened;
}

/** 확인 문구·메뉴에 쓰는 한 줄 이름. */
function accountLabel(a: ClaudeAccountView, t: Translate): string {
  return a.status.loggedIn ? statusLine(a.status, t, a.name) : t('claudeAccounts.accountNotSignedIn', { name: a.name });
}

/** claude 칸 하나만 그리는 옛 진입점(떼어 낸 화면·시험). */
export function ClaudeAccountsSettings(props: {
  page?: AccountsPage;
} = {}) {
  return <HarnessAccountsSection spec={FALLBACK_HARNESSES[0]!} {...props} />;
}

export function HarnessAccountsSection({ spec, page }: {
  /** 데몬 하네스 등록부 줄 하나. 화면은 이 꽂음 칸으로만 갈린다. */
  spec: HarnessSpec;
  page?: AccountsPage;
}) {
  const t = useT();
  const locale = useLocale();
  const api = harnessAccountsApi(spec);
  const ownDevices = usePoolDevices(!page);
  const poolDevices = page?.devices ?? ownDevices;
  /** 시험 id 머리 — claude 칸은 옛 id 그대로(`claude-…`). */
  const tid = spec.harness;
  // 한도 사용률: 등록부의 사용량 꽂음이 정한다. `unknown` 이면 막대가 없다(K4 — 한도는 한도 표지로 안다).
  const usageKind = usageKindOf(spec.usage);
  const available = hasClaudeAccountsSurface();
  const {
    snap: providerSnap, loading: usageLoading, refreshing: usageRefreshing, refreshError: usageRefreshError,
    refresh: refreshUsage,
  } = useProviderUsage(usageKind ?? 'claude', available && usageKind !== null);
  /** 배정 기준(사용률 문턱)은 claude 사용량 계측 위에서만 뜻이 있다. */
  const hasThresholds = spec.usage === 'claudeOauth';
  const [snap, setSnap] = useState<ClaudeAccountsSnapshot | null>(null);
  const [error, setErrorText] = useState<string | null>(null);
  /** 오류가 난 연결의 이름 — 누른 연결 안에 글을 세운다. null 이면 묶음 맨 위. */
  const [errorAt, setErrorAt] = useState<string | null>(null);
  const setError = (text: string | null, at: string | null = null): void => { setErrorText(text); setErrorAt(at); };
  const [usageOf, setUsageOf] = useState<string | null>(null);
  const [pending, setPending] = useState<Pending>(null);
  // 확인한 삭제가 도는 중인가 · 실패한 까닭. 둘 다 확인창 안에서만 뜻이 있다.
  const [pendingBusy, setPendingBusy] = useState(false);
  const [pendingError, setPendingError] = useState<string | null>(null);
  const [login, setLogin] = useState<LoginState | null>(null);
  const [reauthAsk, setReauthAsk] = useState<ReauthAsk | null>(null);
  const [newPool, setNewPool] = useState<string | null>(null);
  const [limitsOf, setLimitsOf] = useState<string | null>(null);
  const [moveNote, setMoveNote] = useState<string | null>(null);
  /**
   * 사람이 [터미널 열기]로 연 계정(`pool/account`, 2026-10-01). 그 창에서 고르고 돌아오면 데몬이
   * 표식을 지웠을 것이라, **이 화면으로 포커스가 돌아올 때만** 목록을 다시 읽는다 — 목록 조회는
   * 계정마다 `claude auth status` 를 띄우므로 평소에 포커스마다 돌리지 않는다.
   */
  const [terminalOpened, setTerminalOpened] = useState<string | null>(null);
  /** 터미널에서 돌아와 표식이 사라진 계정(`pool/account`). 한 번 알리고 다음 조회 때 내린다. */
  const [terminalBack, setTerminalBack] = useState<string | null>(null);
  /** 로그인 터미널을 여는 중인 연결. */
  const openingLogin = useRef(new Set<string>());

  const refresh = useCallback(async () => {
    if (!available) return;
    try {
      setSnap(await api.list());
      setError(null);
    } catch (err) {
      // **조회 실패와 빈 풀을 구분한다.** 실패를 빈 목록으로 그리면 사용자는 자기 계정이
      // 사라진 줄 안다.
      setError(errorText(err, t));
    }
  }, [available, spec.harness]);

  useEffect(() => { void refresh(); }, [refresh]);

  // 전역 경고 카드의 [다시 로그인] 으로 왔다 — 목록을 읽은 뒤 그 계정의 다시 로그인 확인창을 바로 연다.
  useEffect(() => {
    // 부탁은 Claude 계정의 것이다 — 다른 서비스 묶음이 먼저 꺼내 버리면 확인창이 안 열린다.
    if (!snap || spec.harness !== 'claude') return;
    const req = takeClaudeReauthRequest();
    if (!req) return;
    const acct = snap.pools.find((p) => p.name === req.pool)?.accounts.find((a) => a.name === req.account);
    if (acct) setReauthAsk({ pool: req.pool, account: req.account, who: accountWho(acct, snap.pools.find((p) => p.name === req.pool)!.accounts), label: accountLabel(acct, t) });
  }, [snap]);

  // 다시 읽은 목록에서 그 계정의 표식이 사라졌으면 끝이다 — 안내를 "돌아왔다"로 바꾸고 포커스마다
  // 다시 읽기도 멈춘다(designer D3). 아직 남아 있으면(사람이 고르지 않고 나왔다) 그대로 둔다.
  useEffect(() => {
    if (!terminalOpened || !snap) return;
    const [poolName, accountName] = terminalOpened.split('/');
    const acct = snap.pools.find((p) => p.name === poolName)?.accounts.find((a) => a.name === accountName);
    // 터미널 로그인 하네스(H11c)는 표식이 아니라 로그인 흔적이 생기면 끝이다.
    // 흔적 「모름」(omp)은 저절로 끝내지 않는다 — 폴더는 터미널을 열기 전에 생겨서 곧바로 「로그인됨」이 된다. 사람이 [닫기].
    const done = spec.login === 'terminal'
      ? acct?.status.loggedIn === true && acct.status.marker !== 'unknown'
      : acct !== undefined && !acct.attention;
    if (done) {
      setTerminalOpened(null);
      setTerminalBack(terminalOpened);
    }
  }, [snap, terminalOpened, spec.login]);

  useEffect(() => {
    if (!terminalOpened) return;
    const onFocus = (): void => { void refresh(); };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [terminalOpened, refresh]);

  const openTerminal = useCallback(async (pool: string, account: string) => {
    try {
      await api.openTerminal?.(pool, account);
      setTerminalOpened(`${pool}/${account}`);
      setTerminalBack(null);
      setError(null);
    } catch (err) {
      setError(errorText(err, t), pool);
    }
  }, []);

  // 로그인 진행을 듣는다. 화면이 살아 있는 동안만 — 떠날 때 떼지 않으면 다음 마운트가
  // 두 번 듣는다.
  useEffect(() => {
    if (!available) return;
    let off: (() => void) | null = null;
    let dead = false;
    void api.listenLogin((e: AccountLoginEvent) => {
      setLogin((cur) => {
        // **다른 로그인의 통지는 버린다.** 사용자가 취소하고 다시 시작하면 옛 프로세스의
        // 통지가 뒤늦게 올 수 있고, 그것으로 새 화면을 덮으면 엉뚱한 URL 이 보인다.
        if (!cur || (cur.loginId !== null && cur.loginId !== e.loginId)) return cur;
        return {
          ...cur,
          ...(e.url !== undefined ? { url: e.url } : {}),
          ...(e.error !== undefined ? { error: e.error } : {}),
          // 실패도 `done` 과 `error` 로 온다. 끝났는데 `error` 가 없으면 성공이라 앞서 남은 코드 오류를 지운다.
          ...(e.done ? { done: true, error: e.error ?? null, exitCode: e.exitCode } : {}),
        };
      });
      // 끝났으면 목록을 다시 읽어 상태가 갱신되게 한다.
      if (e.done) void refresh();
    }).then((fn) => { if (dead) fn(); else off = fn; });
    return () => { dead = true; off?.(); };
  }, [available, refresh, spec.harness]);

  // 화면 머리와 거르기가 쓸 수·새로고침을 올린다. 함수는 늘 새 것이라 값이 바뀔 때만 올린다.
  const summaryRef = useRef(page?.onSummary);
  summaryRef.current = page?.onSummary;
  const refreshRef = useRef(refreshUsage);
  refreshRef.current = refreshUsage;
  const poolKey = snap ? JSON.stringify(snap.pools.map((p) => p.name)) : null;
  // 연결마다 그릴 계정 — 이 기기의 계정은 직접 잰 값과 서버 값 가운데 나중 것이고, 그 뒤에 다른 기기에만 있는 계정이 선다.
  const board = page?.board ?? null;
  // 이 기기의 계정끼리는 메일과 팀 이름이 모두 같으면 같은 구독이다 — 두 연결에 넣어도 맨 위에서 한 번만 센다.
  const sameHere = (a: ClaudeAccountView): string | null => (a.status.loggedIn && a.status.email ? `m${JSON.stringify([spec.harness, a.status.email, a.status.orgName ?? ''])}` : null);
  const read = board && snap ? snap.pools.map((pool) => {
    const found = pool.name ? findPool(board, null, spec.runnerHarness, pool.name) : null;
    const mine = pool.accounts.map((a) => {
      const pu = providerSnap ? usageFor(providerSnap, a.name, pool.name) : null;
      const at = serverAccount(board, found?.id ?? null, a.name);
      const v = newest({ limits: localLimits(pu), readAt: pu && !pu.error ? pu.fetchedAtMs || null : null }, at?.row ?? null, isSignedOut(a, pu?.error) || !a.status.loggedIn, board.now);
      // 줄에 적는 상태 그대로 센다 — 러너의 표식 없이 조회만 거절됐으면 「확인 필요」다.
      const status: ShownStatus = isSignedOut(a, pu?.error) && !a.authFailure ? 'check' : neverIn(spec, a) ? 'needsLogin' : v.status;
      // 서버에 이 기기의 줄이 없는 계정만 이름으로 견준다.
      const unmatched = !at && a.status.loggedIn ? a.status.orgName ?? a.status.email : null;
      return { v, status, key: sameHere(a), row: at?.row ?? null, group: at?.account.group ?? null, unmatched };
    });
    const others = found?.rows.filter((x) => !x.sources.some((o) => o.device.id === board.here)) ?? [];
    return { pool: found, mine, others };
  }) : null;
  // 한 연결에만 서버 번호가 있으면 다른 연결의 같은 계정도 그 번호로 센다.
  const groupHere = new Map((read ?? []).flatMap((b) => b.mine.flatMap((m): [string, number][] => (m.key && m.group !== null ? [[m.key, m.group]] : []))));
  const groupOf = (m: { key: string | null; group: number | null }) => m.group ?? (m.key ? groupHere.get(m.key) ?? null : null);
  const known = new Set(read?.flatMap((b) => b.mine.flatMap((m) => m.group ?? [])));
  // 줄·연결 머리·맨 위가 같은 규칙으로 견준다: 번호를 아는 것은 번호로, 모르는 것만 이름으로.
  const boxes = read?.map((b) => {
    const byName = findTwins(b.mine.map((m) => (groupOf(m) === null ? m.unmatched : null)), b.others.filter((o) => o.group === null || !known.has(o.group)));
    const groups = new Set(b.mine.flatMap((m) => groupOf(m) ?? []));
    const same = b.others.filter((o) => o.group !== null && groups.has(o.group));
    // 이 기기에 계정이 있는 상자에서는 다른 기기의 줄에 늘 기기 이름을 적는다. 「에만」은 그 줄과 이 기기 계정의 번호를 모두 알 때만이다.
    const sure = b.mine.every((m) => groupOf(m) !== null);
    const mixed = board!.here !== null && b.mine.length > 0;
    const marks = new Map(b.others.flatMap((o): [UsageRow, RowMark][] => {
      const mark = same.includes(o) ? 'same' : byName.marked.has(o) ? 'maybe' : !mixed ? null : sure && o.group !== null ? 'only' : 'device';
      return mark ? [[o, mark]] : [];
    }));
    return { ...b, byName, marks, sure, counts: b.others.filter((o) => !byName.skipped.has(o) && !same.includes(o)) };
  }) ?? null;
  // 번호가 같은 줄은 열쇠가 같아 맨 위에서 저절로 한 번만 센다 — 이름으로 뺀 줄만 표시한다.
  const counted = boxes && JSON.stringify(boxes.flatMap((b, i) => [
    ...b.mine.map((m, j): CountedAccount => { const g = groupOf(m); return { key: g !== null ? `g${g}` : m.key ?? `l${spec.harness}/${i}/${j}`, status: m.status, models: modelsOf(m.v.limits) }; }),
    ...b.others.map((o) => ({ ...countedOf(o), twin: b.byName.skipped.has(o) })),
  ]));
  const usageAt = usageUpdatedAt(providerSnap);
  const usageBusy = usageRefreshing.size > 0;
  const listFailed = snap === null && error !== null;
  // 칠하기 전에 올린다 — useEffect 면 줄이 먼저 보이고 화면 머리의 요약·칸 이름이 뒤따라 끼어들어 줄이 밀린다.
  useLayoutEffect(() => {
    summaryRef.current?.(spec.harness, {
      pools: poolKey === null ? null : JSON.parse(poolKey) as string[],
      failed: listFailed,
      usage: usageKind === null ? null
        : { refreshing: usageBusy, updatedAtMs: usageAt, error: usageOf ? null : usageRefreshError, refresh: () => { setUsageOf(null); void refreshRef.current(); } },
      ...(counted ? { counted: JSON.parse(counted) as CountedAccount[] } : {}),
    });
  }, [spec.harness, poolKey, listFailed, usageKind, usageBusy, usageAt, usageRefreshError, usageOf, counted]);

  const cli = useGrokCli(spec.harness === 'grok' && !!snap?.pools.some((p) => p.name));

  // [+ 연결 추가] 가 시킨 로그인 — 새 연결이면 먼저 만들고 이어서 로그인한다.
  const startRef = useRef<(pool: string, create: boolean) => Promise<void>>(async () => undefined);
  const request = page?.request?.harness === spec.harness ? page.request : null;
  const did = useRef(0);
  useEffect(() => {
    if (!request || !snap || did.current === request.n) return;
    did.current = request.n;
    void startRef.current(request.pool, request.create);
  }, [request, snap]);

  if (!available) {
    if (page) return null;
    return (
      <SettingsPage section="claude-accounts" description={t('claudeAccounts.descUnavailable')}>
        <SettingsGroup>
          <div className="px-4 py-4 text-fg-subtle">{t('claudeAccounts.unavailable')}</div>
        </SettingsGroup>
      </SettingsPage>
    );
  }


  const writeConfig = async (over: Partial<{
    defaultPool: string | null;
    order: Record<string, string[]>;
    agents: Record<string, string[]>;
    assign: NonNullable<ClaudePoolsConfig['assign']>;
  }>, at: string | null = null): Promise<boolean> => {
    if (!snap) return false;
    // 세 값을 **한 번에** 쓴다. 부분 갱신이면 배정이 가리키는 풀이 사라진 상태가 중간에 생긴다.
    const order: Record<string, string[]> = {};
    for (const p of snap.pools) if (p.name) order[p.name] = p.accounts.map((a) => a.name);
    try {
      await api.configure({
        // 배정 기준은 옛 데몬이 싣지 않는다(`snap.assign` 부재). 그때는 칸을 보내지 않아 데몬이
        // 디스크의 값을 그대로 두게 한다 — 빈 객체를 보내면 지운다.
        defaultPool: snap.defaultPool, order, agents: snap.agents,
        ...(snap.assign ? { assign: snap.assign } : {}), ...over,
      });
      await refresh();
      return true;
    } catch (err) {
      setError(errorText(err, t), at);
      return false;
    }
  };

  /**
   * 추가는 곧바로 로그인이다 — 이름을 묻지 않는다(파일 머리말). 상태를 **먼저** 세우고 부르는
   * 이유는 URL 통지가 `loginStart` 응답보다 먼저 올 수 있어서다: 그때 `loginId` 가 아직 `null`
   * 이면 리스너가 통지를 받아 준다(위 `listenClaudeLogin`).
   */
  /**
   * 터미널 로그인 하네스(H11c) — 로그인은 데몬이 연 터미널에서 사람이 끝낸다. 따라갈 진행 통지가 없으니
   * 「터미널을 열었다」 안내로 둔다. 있는 계정에도 같은 길이다(데몬은 있는 폴더도 받는다, designer #3122 ②).
   */
  const openLoginTerminal = async (pool: string, account: string): Promise<void> => {
    // 목록을 다시 읽기 전에 또 누르면 「계정 없음」으로 알고 새 이름을 지어 둘째 계정을 만든다.
    if (openingLogin.current.has(pool)) return;
    openingLogin.current.add(pool);
    try {
      await api.loginStart(pool, account);
      setTerminalOpened(`${pool}/${account}`);
      setTerminalBack(null);
      await refresh();
    } catch (err) {
      // 실패했어도 계정 폴더가 남았을 수 있다 — 다시 읽어 다음 누름이 그 계정을 쓰게 한다. 까닭은 그 뒤에 세운다(읽기가 지운다).
      await refresh();
      setError(loginTerminalFailed(err) ? t('harnessAccounts.terminalLogin.openFailed') : errorText(err, t), pool);
    } finally {
      openingLogin.current.delete(pool);
    }
  };

  const beginLogin = async (pool: string, taken: string[]): Promise<void> => {
    const account = newClaudeAccountId(taken);
    if (spec.login === 'terminal') {
      await openLoginTerminal(pool, account);
      return;
    }
    setLogin({ pool, account, loginId: null, url: null, error: null, done: false });
    try {
      const { loginId } = await api.loginStart(pool, account);
      setLogin((cur) => (cur && cur.account === account ? { ...cur, loginId } : cur));
    } catch (err) {
      setLogin(null);
      setError(errorText(err, t), pool);
    }
  };

  /**
   * 있는 계정에 다시 로그인한다. 이름을 새로 짓지 않는 것 말고는 추가와 같은 길이다 — 상태를
   * 먼저 세우는 이유도 같다(위 `beginLogin`). 데몬은 그 계정이 없으면 거절한다(`reauth`).
   */
  const beginReauth = async ({ pool, account, label }: Omit<ReauthAsk, 'who'>): Promise<void> => {
    setLogin({ pool, account, reauth: { label }, loginId: null, url: null, error: null, done: false });
    try {
      const { loginId } = await api.loginStart(pool, account, { reauth: true });
      setLogin((cur) => (cur && cur.account === account ? { ...cur, loginId } : cur));
    } catch (err) {
      setLogin(null);
      setError(errorText(err, t), pool);
    }
  };

  /** 새 연결은 설정에 이름이 나타나면 오퍼레이터가 폴더를 만든다 — 그것이 생성 경로다. */
  const createPool = (name: string): Promise<boolean> => {
    const order: Record<string, string[]> = {};
    for (const p of snap?.pools ?? []) if (p.name) order[p.name] = p.accounts.map((a) => a.name);
    order[name] = order[name] ?? [];
    return writeConfig({ order });
  };
  startRef.current = async (pool, create) => {
    if (create && !(await createPool(pool))) return;
    await beginLogin(pool, snap?.pools.find((p) => p.name === pool)?.accounts.map((a) => a.name) ?? []);
  };

  const askPending = (p: NonNullable<Pending>): void => {
    setPendingError(null);
    setPending(p);
  };

  /**
   * 확인한 삭제를 한 번만 보낸다. **실패하면 창을 닫지 않는다** — 앞판은 실패를 화면 맨 위
   * 오류 칸에 띄우고 확인 카드를 닫아서, 사람은 무엇이 실패했는지를 다시 찾아야 했다.
   */
  const confirmPending = async (): Promise<void> => {
    if (!pending || pendingBusy) return;
    setPendingBusy(true);
    setPendingError(null);
    try {
      if (pending.kind === 'account') await api.remove(pending.pool, pending.account);
      else await api.removePool(pending.pool);
    } catch (err) {
      setPendingError(errorText(err, t));
      setPendingBusy(false);
      return;
    }
    setPendingBusy(false);
    setPending(null);
    await refresh();
  };

  const service = serviceName(spec.runnerHarness);
  const loginPanel = login && (
    <LoginPanel login={login} waitsForBrowser={!api.loginSubmit} testId={tid}
      onSubmit={async (code) => {
        try { await api.loginSubmit!(login.loginId!, code); } catch (err) { setLogin((cur) => (cur ? { ...cur, error: errorText(err, t) } : cur)); }
      }}
      onClose={async () => {
        if (login.loginId && !login.done) await api.loginCancel(login.loginId).catch(() => undefined);
        setLogin(null);
      }}
      onRetry={() => (login.reauth
        ? beginReauth({ pool: login.pool, account: login.account, label: login.reauth.label })
        : beginLogin(login.pool, snap?.pools.find((p) => p.name === login.pool)?.accounts.map((a) => a.name) ?? []))} />
  );

  const body = (
    <div data-testid={`provider-${spec.harness}`} hidden={page?.hidden}>
      {page?.loginSlot ? createPortal(loginPanel, page.loginSlot) : loginPanel}
      {listFailed && <LoadError testId={`${tid}-list-failed`} title={t('aiConn.loadFailed', { service })} note={`${t('aiConn.loadFailedNote')} ${error ?? ''}`} onRetry={() => void refresh()} />}
      {!listFailed && error && !(errorAt !== null && (errorAt.startsWith('stray:') || snap?.pools.some((p) => p.name === errorAt))) && <RowNote className="mb-4" testId={`${tid}-error`}>{error}</RowNote>}

      {/* 첫 목록을 기다리는 동안 — 비워 두면 "계정이 없다"로 읽힌다. 실패면 위 오류가 대신 선다. */}
      {!snap && !error && <div className="mb-4 rounded-card border border-border bg-surface-raised"><AccountRowsSkeleton /></div>}

      {snap?.pools.map((pool, poolAt) => {
        const box = boxes?.[poolAt] ?? null;
        // 연결 상자는 서비스와 상관없이 같은 모양이다. 기기는 서버가 아는 것, 「이 기기」는 이 앱이 도는 기기다.
        const poolName = pool.name || t('claudeAccounts.pool.ungrouped');
        const isDefault = !!pool.name && snap.defaultPool === pool.name;
        const devices = pool.name ? poolDevices.devicesOf(spec.runnerHarness, pool.name) : null;
        const statuses = box && [...box.mine.map((m) => m.status), ...box.counts.map((o) => o.status)];
        const out = statuses ? statuses.filter((s) => s === 'signedOut').length : pool.accounts.filter((a) => !!a.authFailure).length;
        const check = statuses?.filter((s) => s === 'check').length ?? 0;
        // 연결 하나에 계정 하나인 서비스 — 계정 줄의 이름·메뉴를 연결 머리로 합친다. 밖에서 둘을 넣어 두었으면 줄마다 다룬다.
        const one = oneAccountHarness(spec);
        const single = one && pool.accounts.length <= 1;
        const only = single ? pool.accounts[0] : undefined;
        const limits = resolveAssignThresholds({ defaultPool: null, order: {}, agents: {}, assign: snap.assign ?? {} }, pool.name || null);
        return (
        <section
          key={pool.name || '(default)'}
          data-testid="connection-box"
          data-harness={spec.runnerHarness}
          aria-label={`${poolName} · ${service}`}
          className="mb-4 divide-y divide-border rounded-card border border-border bg-surface-raised"
        >
          <SettingRow
            label={(
              <span className="flex flex-wrap items-center gap-1.5">
                <span data-testid="connection-name">{poolName}</span>
                {page?.poolTag?.(spec.runnerHarness, pool.name)}
                <Tag>{t('aiConn.subscription', { service })}</Tag>
                {isDefault && <Tag tone="now">{t('aiConn.default')}</Tag>}
                {board && box?.pool && <DeviceChips devices={box.pool.devices} here={board.here} now={board.now} failed={board.failed} uploads={board.usage.enabled !== false} />}
              </span>
            )}
            note={(
              <span data-testid="connection-summary">
                {!single ? t('aiConn.accounts', { count: pool.accounts.length + (box?.counts.length ?? 0) }) : t(only ? 'grok.noSwitch' : 'grok.noLogin')}
                {!single && out > 0 && ` · ${t('aiConn.signedOutCount', { count: out })}`}
                {!single && check > 0 && ` · ${t('aiConn.checkCount', { count: check })}`}
                {!box?.pool && devices && devices.length > 0 && ` · ${t('aiConn.devices', { names: deviceNames(devices, poolDevices.thisDeviceId, t) })}`}
                {isDefault && ` · ${t('aiConn.defaultNote')}`}
              </span>
            )}
            below={errorAt === pool.name && error ? <RowNote testId={`${tid}-error-${pool.name}`}>{error}</RowNote> : undefined}
          >
            <RowActions>
              {!single && statuses && statuses.length > 0 && <PoolAvailable statuses={statuses} />}
              {pool.name && !isDefault && (
                <Button ariaLabel={t('aiConn.makeDefaultAria', { name: pool.name })} onClick={() => void writeConfig({ defaultPool: pool.name }, pool.name)}>
                  {t('claudeAccounts.pool.makeDefault')}
                </Button>
              )}
              {pool.name && one && !pool.accounts.length && !grokNoLogin(cli) && (
                <Button variant="solid" disabled={grokNeedsCli(cli)} testId={`${tid}-pool-login-${pool.name}`} ariaLabel={t('harnessAccounts.terminalLogin.signInTo', { account: pool.name })} onClick={() => void beginLogin(pool.name, [])}>
                  {t('harnessAccounts.terminalLogin.signIn')}
                </Button>
              )}
              {pool.name && !one && (
                <Button
                  ariaLabel={t('claudeAccounts.pool.addAccountTo', { pool: pool.name })}
                  onClick={() => void beginLogin(pool.name, pool.accounts.map((a) => a.name))}
                >
                  {t('claudeAccounts.pool.addAccount')}
                </Button>
              )}
              {/* 지우기는 `⋯` 뒤에 둔다 — 안전은 색이 아니라 확인 단계가 진다. */}
              {pool.name && (
                <MoreMenu label={t('claudeAccounts.pool.actionsAria', { pool: pool.name })} items={[
                  ...(hasThresholds && pool.accounts.length > 1 ? [{ label: t('aiConn.limits'), onSelect: () => setLimitsOf(pool.name) }] : []),
                  ...(only?.status.loggedIn && !grokNoLogin(cli) ? [{ label: t('harnessAccounts.terminalLogin.signInAgainTo', { account: pool.name }), onSelect: () => { void openLoginTerminal(pool.name, only.name); } }] : []),
                  { label: t('claudeAccounts.pool.remove', { pool: pool.name }), tone: 'danger' as const, onSelect: () => askPending({ kind: 'pool', pool: pool.name }) },
                ]} />
              )}
            </RowActions>
          </SettingRow>
          {/* 판이 안 맞으면 연결을 새로 만들지 않고 여기서 맞춘다. */}
          {pool.name && one && grokNeedsCli(cli) && <GrokCliRow cli={cli} />}
          {pool.name && one && grokLoginNote(cli) && !pool.accounts.some((a) => a.status.loggedIn) && <GrokNoLoginNote />}
          {/* 기준은 `pools.json` 에만 산다 — 평평한 구조(이름 없는 풀)에는 적을 자리가 없다. */}
          {hasThresholds && pool.name && pool.accounts.length > 1 && (
            <ClaudeAssignThresholdsRow
              pool={pool.name}
              assign={snap.assign ?? {}}
              editing={limitsOf === pool.name}
              onEditing={(on) => setLimitsOf(on ? pool.name : null)}
              onSave={(next) => {
                const assign = { ...(snap.assign ?? {}) };
                if (Object.keys(next).length) assign[pool.name] = next;
                else delete assign[pool.name];
                return writeConfig({ assign }, pool.name);
              }}
            />
          )}

          {pool.accounts.map((a, accountAt) => {
            // 풀까지 맞춘다 — 이름이 같은 계정이 다른 풀에도 있을 수 있다.
            const pu = providerSnap ? usageFor(providerSnap, a.name, pool.name) : null;
            // 같은 로그인이 둘이면 페일오버가 같은 한도로 옮겨 탈 뿐이다 — 사람이 알아야 한다.
            const dup = sameSignInAs(pool.accounts, a.name);
            const who = single ? pool.name : accountWho(a, pool.accounts);
            const signedOut = isSignedOut(a, pu?.error);
            // 사용량 판에서는 상태 칸과 막대 자리가 로그인 풀림을 말하므로 표지와 되풀이하는 줄을 뺀다.
            const onBoard = !!board && !!box;
            const marks = (
              <>
                {pu && !signedOut && hasThresholds && pool.accounts.length > 1 && <SkippedTag usage={pu} limits={limits} />}
                {signedOut && !onBoard && (
                  <Mark kind="attention" testId={`${tid}-account-signed-out-chip`}>
                    {/* 401 만이면 단정하지 않는다 — 이유 줄의 「풀렸을 수 있습니다」와 같은 말(designer q1). */}
                    {a.authFailure ? t('claudeAccounts.signedOut.chip') : t('claudeAccounts.signedOut.chipCheck')}
                  </Mark>
                )}
                {dup && <Mark kind="attention" testId={`${tid}-account-duplicate`}>{t('claudeAccounts.account.duplicate', { name: dup.name })}</Mark>}
                {/* 로그인 안 된 터미널 로그인 계정은 메뉴를 열지 않아도 다시 할 길이 보인다(designer #3122 ②). */}
                {spec.login === 'terminal' && !a.status.loggedIn && !grokNoLogin(cli) && (
                  <Button variant="solid" disabled={grokNeedsCli(cli)} ariaLabel={t('harnessAccounts.terminalLogin.signInTo', { account: who })} testId={`${tid}-account-terminal-login`}
                    onClick={() => { void openLoginTerminal(pool.name, a.name); }}>
                    {t('harnessAccounts.terminalLogin.signIn')}
                  </Button>
                )}
                {/* 경고를 본 자리에서 고친다 — 계정을 지우지 않고 로그인만 바꾼다. */}
                {(dup || signedOut || !a.status.loggedIn) && api.reauth && (
                  <Button variant={signedOut || !a.status.loggedIn ? 'solid' : 'secondary'} ariaLabel={t('claudeAccounts.account.signInAgainTo', { account: who })}
                    testId={signedOut ? `${tid}-account-signed-out-reauth` : dup ? `${tid}-account-duplicate-reauth` : `${tid}-account-reauth`}
                    onClick={() => setReauthAsk({ pool: pool.name, account: a.name, who, label: accountLabel(a, t) })}>
                    {t('claudeAccounts.account.signInAgain')}
                  </Button>
                )}
              </>
            );
            const menu = single ? null : (
              <MoreMenu label={t('claudeAccounts.account.actionsAria', { account: who })}
                  // 그 서비스에 없는 꽂음(사용량·다시 로그인·터미널)은 메뉴에 세우지 않는다.
                  items={[...(usageKind ? [{
                    label: t('providerUsage.refreshAccount', { account: who }),
                    onSelect: () => { setUsageOf(`${pool.name}/${a.name}`); void refreshUsage({ pool: pool.name, account: a.name }); },
                  }] : []), ...(api.reauth ? [{
                    label: t('claudeAccounts.account.signInAgainTo', { account: who }),
                    onSelect: () => setReauthAsk({ pool: pool.name, account: a.name, who, label: accountLabel(a, t) }),
                  }] : []), ...(spec.login === 'terminal' && !grokNoLogin(cli) ? [{
                    // 로그인이 보이는 줄은 claude 처럼 「다시 로그인」 결이다(designer #3122 n3). 흔적 「모름」(omp)은
                    // 로그인됐는지 모르니 「로그인」으로 둔다.
                    label: t(
                      a.status.loggedIn && a.status.marker !== 'unknown'
                        ? 'harnessAccounts.terminalLogin.signInAgainTo'
                        : 'harnessAccounts.terminalLogin.signInTo',
                      { account: a.name },
                    ),
                    onSelect: () => { void openLoginTerminal(pool.name, a.name); },
                  }] : []), ...(api.openTerminal ? [{
                    label: t('claudeAccounts.attention.openAria', { account: who }),
                    onSelect: () => { void openTerminal(pool.name, a.name); },
                  }] : []), {
                    label: t('claudeAccounts.account.remove', { account: who }), tone: 'danger' as const, separatorBefore: true,
                    onSelect: () => askPending({ kind: 'account', pool: pool.name, account: a.name, who, label: accountLabel(a, t) }),
                  }]} />
            );
            const attention = (
              <>
              {/*
                러너가 이 계정을 **사람의 선택을 기다리는 화면** 때문에 건너뛰었다(조직 관리 설정 승인·첫 실행
                등 — 판정은 문구가 아니라 상태다, `agent/src/pty.ts::waitingQuietMs`). 러너는 그 화면을 대신
                누르지 않는다 — 여기서 그 계정의 터미널을 열어 사람이 고른다. 이유를 툴팁이 아니라 줄로
                보인다(designer D1): 무슨 일이 생기는지가 늘 보여야 하고, 메일 칸을 밀어내지 않는다.
              */}
              {a.attention && (
                <div
                  className="flex flex-wrap items-baseline gap-x-2 px-3.5 pb-3 text-meta"
                  data-testid={`${tid}-account-attention`}
                >
                  <span className="text-fg">
                    {/* 안 2(2026-10-02): 막힌 계정은 빼지 않고 **맨 뒤로** 간다 — #1007 의 "건너뛴다"가 아니다. */}
                    {t('claudeAccounts.attention.notice')}
                  </span>
                  {api.openTerminal && <button
                    type="button"
                    className="shrink-0 rounded-row text-link hover:underline"
                    aria-label={t('claudeAccounts.attention.openAria', { account: who })}
                    data-testid={`${tid}-account-attention-open`}
                    onClick={() => { void openTerminal(pool.name, a.name); }}
                  >
                    {t('gate.terminal.open')}
                  </button>}
                </div>
              )}
              </>
            );
            const signedOutWhy = (
              <span className="text-fg">
                {/* 러너 표식이 있을 때만 「에이전트가 건너뛴다」가 사실이다 — 배정기(`readAccountBlocked`)는 사용량
                    401 만으로는 건너뛰지 않는다(security n1). 401 만이면 사용량 쪽 사실만 말한다. */}
                {a.authFailure ? t('claudeAccounts.signedOut.notice') : t('claudeAccounts.signedOut.usageNotice')}
                {a.authFailure && formatAtTime(locale, a.authFailure.atMs)}
              </span>
            );
            const signedOutNote = (
                <div
                  className="flex flex-wrap items-baseline gap-x-2 px-3.5 pb-3 text-meta"
                  data-testid={`${tid}-account-signed-out`}
                >
                  {signedOutWhy}
                  <span className="text-fg-muted">{t('claudeAccounts.signedOut.hint')}</span>
                </div>
            );
            const failedNote = (
              <>
              {/* 이 계정만 새로 읽다 실패했다 — 누른 줄에서 말한다. */}
              {usageOf === `${pool.name}/${a.name}` && usageRefreshError && (
                <div className="px-3.5 pb-3"><RowNote>{t('providerUsage.refreshFailed', { reason: usageRefreshError })}</RowNote></div>
              )}
              </>
            );
            if (board && box) {
              const { v, status, row, group } = box.mine[accountAt]!;
              const poolId = box.pool?.id ?? '';
              const busy = usageRefreshing.has('*') || usageRefreshing.has(refreshKey({ pool: pool.name, account: a.name }));
              const out = signedOut || !a.status.loggedIn;
              // 이 기기가 직접 잰 때로 바꿔 적는다 — 서버의 값은 올린 때의 것이라 더 옛것일 수 있다.
              const readers = row?.readers.map((x) => (x.device.id === board.here && pu && !pu.error && pu.fetchedAtMs ? { ...x, account: { ...x.account, readAt: pu.fetchedAtMs } } : x));
              const label = teamLabel(a, t);
              return (
                <UsageLine key={a.name} testId={`${tid}-account-${pool.name}-${a.name}`} {...v} status={status} now={board.now} here={board.here} busy={busy}
                  title={label} name={<span data-testid={`${tid}-account-label-${pool.name}-${a.name}`} className={teamTone(a)}>{label}</span>}
                  side={[!single && (dup || !a.status.loggedIn || !a.status.email) ? t('aiConn.accountTag', { name: a.name }) : null, sideOf(board, row, poolId, t, undefined, box?.sure)].filter(Boolean).join(' · ') || null}
                  email={a.status.loggedIn ? signedInAs(a.status) || null : null} localRead readers={readers} sharedWith={sharedPools(board, group, poolId)}
                  failure={localFailure(pu?.error)}
                  why={signedOut ? <span data-testid={`${tid}-account-signed-out`}>{signedOutWhy}</span> : status === 'needsLogin' ? null : out ? t('allUsage.signInHere') : v.limits.length > 0 ? null : usageKind === null ? t('poolCard.usageUnknown') : usageLoading ? <ProviderUsageSkeleton />
                    : pu?.error ? <ProviderUsageBars usage={pu} nowMs={board.now} kind={usageKind} /> : t('allUsage.noReading')}
                  menu={menu}
                  extra={(
                    <>
                      <div className="flex flex-wrap items-center gap-2 px-3.5 pb-2.5 empty:hidden">{marks}</div>
                      {attention}
                      {failedNote}
                    </>
                  )} />
              );
            }
            return (
              // 줄과 막대를 **한 자식**으로 묶는다 — 상자가 자식 사이에 선을 긋는데, 막대가 따로 서면 계정과 그 한도 사이에 선이 생긴다.
              <div key={a.name}>
              <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1.5 px-3.5 pb-1.5 pt-3" data-testid={`${tid}-account-${pool.name}-${a.name}`}>
                <div className="flex min-w-0 flex-[1_1_220px] flex-wrap items-baseline gap-x-2 [overflow-wrap:anywhere]" title={statusLine(a.status, t, a.name)}>
                  <span className={`font-medium ${teamTone(a)}`} data-testid={`${tid}-account-label-${pool.name}-${a.name}`}>{teamLabel(a, t)}</span>
                  {/* 어느 로그인인지는 메일이 말한다. 풀린 계정도 메일을 지우지 않는다 — 다시 들어갈 로그인이 그것이다. */}
                  {a.status.loggedIn && signedInAs(a.status) && <span className="text-meta text-fg-muted">{signedInAs(a.status)}</span>}
                  {/* 메일이 없으면 계정을 가를 것이 이름표뿐이다. */}
                  {!single && (!a.status.loggedIn || !a.status.email || dup) && <span className="text-meta text-fg-muted">{t('aiConn.accountTag', { name: a.name })}</span>}
                </div>
                {marks}
                {menu}
              </div>
              {attention}
              {/*
                로그인이 풀렸으면 사용량 막대 자리를 **이유 줄**로 바꾼다(designer 시안 ③) — 회색 「재인증하세요」
                글자 위에 ⚠ 가 따로 서지 않게 한 줄로. 관문 ⚠ 줄(`claude-account-attention`)과 같은 모양이고,
                [다시 로그인] 은 기존 확인창을 연다. 표식에는 시한이 없어 「다시 로그인하면 풀린다」를 같이 적는다(security n4).
              */}
              {signedOut ? (
                signedOutNote
              ) : pu ? (
                <div
                  // 이 계정(또는 전부)을 새로 재는 중이면 막대를 흐리게 — 지금 보이는 % 가 곧 바뀐다는 뜻이다.
                  className={`px-3.5 pb-3 transition-opacity ${
                    usageRefreshing.has('*') || usageRefreshing.has(refreshKey({ pool: pool.name, account: a.name }))
                      ? 'opacity-50' : ''
                  }`}
                  aria-busy={usageRefreshing.has('*') || usageRefreshing.has(refreshKey({ pool: pool.name, account: a.name }))}
                  data-testid={`${tid}-provider-usage-${pool.name}-${a.name}`}
                >
                  <ProviderUsageBars usage={pu} nowMs={providerSnap!.measuredAtMs} kind={usageKind} />
                </div>
              ) : usageLoading ? (
                <div className="px-3.5 pb-3"><ProviderUsageSkeleton /></div>
              ) : usageKind === null ? (
                // 사용량 출처가 없는 하네스(Kilo 등) — 막대 자리에 빈칸 대신 「사용량 모름」(P2 카드와 같은 말).
                <div className="px-3.5 pb-3 text-meta text-fg-subtle" data-testid={`${tid}-usage-unknown-${pool.name}-${a.name}`}>
                  {t('poolCard.usageUnknown')}
                </div>
              ) : null}
              {failedNote}
              </div>
            );
          })}
          {board && box?.pool && <RemoteRows board={board} pool={box.pool} rows={box.others} marks={box.marks} />}
          {terminalOpened && pool.accounts.some((a) => `${pool.name}/${a.name}` === terminalOpened) && (
            <div className="flex flex-wrap items-baseline gap-x-2 px-3.5 py-3 text-meta text-fg" data-testid={`${tid}-account-terminal-note`}>
              <span>{t(terminalNoteKey(spec, pool.accounts.find((a) => `${pool.name}/${a.name}` === terminalOpened)), { account: single ? pool.name : nameOfOpened(pool.accounts, terminalOpened) })}</span>
              {/* 흔적 「모름」은 목록이 바뀌지 않는다 — 사람이 마쳤다고 닫는다(designer #3122 ①). */}
              {spec.login === 'terminal' && pool.accounts.find((a) => `${pool.name}/${a.name}` === terminalOpened)?.status.marker === 'unknown' && (
                <button
                  type="button"
                  className="shrink-0 rounded-row text-link hover:underline"
                  data-testid={`${tid}-account-terminal-close`}
                  onClick={() => setTerminalOpened(null)}
                >
                  {t('harnessAccounts.terminalLogin.close')}
                </button>
              )}
            </div>
          )}
          {terminalBack && pool.accounts.some((a) => `${pool.name}/${a.name}` === terminalBack) && (
            <div className="px-3.5 py-3 text-meta text-fg" data-testid={`${tid}-account-terminal-back`}>
              {t(spec.login === 'terminal' ? 'harnessAccounts.terminalLogin.back' : 'claudeAccounts.terminal.back', { account: single ? pool.name : nameOfOpened(pool.accounts, terminalBack) })}
            </div>
          )}
        </section>
        );
      })}

      {snap && snap.strays.length > 0 && (
        <SettingBox title={t('claudeAccounts.strays.title')} hint={moveNote ?? undefined}>
          {snap.strays.map((name) => (
            <SettingRow key={name} label={name} note={t('claudeAccounts.strays.note')}
              below={errorAt === `stray:${name}` && error ? <RowNote>{error}</RowNote> : undefined}>
              <Button ariaLabel={`${name} — ${t('claudeAccounts.strays.move')}`} onClick={async () => {
                const target = snap.defaultPool ?? snap.pools[0]?.name;
                if (!target) { setError(t('claudeAccounts.strays.createPoolFirst'), `stray:${name}`); return; }
                try {
                  const res = await api.move(name, target);
                  setMoveNote(res.loggedIn
                    ? t('claudeAccounts.strays.moved', { name, pool: target })
                    : t('claudeAccounts.strays.movedSignedOut', { name, pool: target }));
                  await refresh();
                } catch (err) {
                  setError(errorText(err, t), `stray:${name}`);
                }
              }}>
                {t('claudeAccounts.strays.move')}
              </Button>
            </SettingRow>
          ))}
        </SettingBox>
      )}

      {/*
        확인 단계 — 자격증명이 사라지는 일이라 한 번 더 묻는다. **겹창이다.** 앞판은 페이지 맨
        아래 "Confirm" 카드로 붙였는데, 누른 `⋯` 에서 멀고 스크롤해야 보일 때도 있어서 오류
        배너로 읽혔다(2026-09-29 소유자). 버튼 이름은 "Confirm" 이 아니라 **하는 일**이다.
      */}
      {/*
        다시 로그인 확인(2026-10-01 소유자: 막지 않고 알린다). 세 가지를 말한다 — 무엇이 남는가,
        왜 시크릿 창인가(그러지 않으면 같은 로그인으로 돌아와 `same sign-in` 이 그대로다), 돌던
        턴은 어떻게 되는가. 턴을 막지 않는 이유: 데몬은 어느 턴이 어느 계정을 쓰는지 모르고,
        다시 로그인하려는 때는 대개 그 계정이 이미 실패하는 중이다. claude 2.1.286 은 토큰을
        갱신하기 전에 저장소를 다시 읽고 값이 바뀌었으면 그것을 따른다(`refresh_race_resolved`)
        — 돌던 턴이 Keychain 을 옛 로그인으로 되덮지 않는다.
      */}
      {reauthAsk && (
        <ConfirmDialog
          title={t('claudeAccounts.reauth.title', { account: reauthAsk.who })}
          detail={
            // 겹창의 미리보기 칸은 높이가 정해져 있다(`max-h-24`) — 세 줄을 짧게 둔다.
            <div className="flex flex-col gap-1">
              <span>{t('claudeAccounts.reauth.keeps')}</span>
              <span>{t('claudeAccounts.reauth.private')}</span>
              <span>{t('claudeAccounts.reauth.running')}</span>
            </div>
          }
          confirmLabel={t('claudeAccounts.account.signInAgain')}
          onConfirm={() => { const ask = reauthAsk; setReauthAsk(null); void beginReauth(ask); }}
          onCancel={() => setReauthAsk(null)}
        />
      )}

      {pending && (
        <ConfirmDialog
          danger
          title={pending.kind === 'account'
            ? t('claudeAccounts.removeDialog.accountTitle', { account: pending.who })
            : t('claudeAccounts.removeDialog.poolTitle', { pool: pending.pool })}
          detail={pending.kind === 'account'
            ? (pending.pool
              ? t('claudeAccounts.removeDialog.accountDetailInPool', { label: pending.label, pool: pending.pool })
              : t('claudeAccounts.removeDialog.accountDetail', { label: pending.label }))
            : t('claudeAccounts.removeDialog.poolDetail')}
          detailKind={pending.kind === 'account' ? 'preview' : 'note'}
          confirmLabel={pending.kind === 'account' ? t('claudeAccounts.removeDialog.remove') : t('claudeAccounts.removeDialog.removePool')}
          cancelLabel={t('claudeAccounts.removeDialog.keep')}
          busy={pendingBusy}
          error={pendingError}
          onConfirm={() => void confirmPending()}
          onCancel={() => setPending(null)}
        />
      )}
    </div>
  );
  if (page) return body;
  return (
    <SettingsPage section="claude-accounts" description={t('aiConn.subtitle')}>
      <div className="mb-4 flex justify-end">
        {usageKind && (
          <UsageRefreshControl testId={`${tid}-usage-refresh`} refreshing={usageBusy} updatedAtMs={usageAt} error={usageRefreshError} onRefresh={() => { void refreshUsage(); }} />
        )}
      </div>
      {body}
      {newPool !== null ? (
        <NewPoolForm value={newPool} onChange={setNewPool} onCancel={() => setNewPool(null)} onCreate={async () => { if (await createPool(newPool)) setNewPool(null); }} />
      ) : <Button onClick={() => setNewPool('')}>{t('claudeAccounts.newPool')}</Button>}
    </SettingsPage>
  );
}

/** 줄 끝의 ⋯ 메뉴. */
function MoreMenu({ label, items }: { label: string; items: ComponentProps<typeof Menu>['items'] }) {
  return (
    <div className="relative">
      <Menu
        placement="bottom"
        className="right-0"
        items={items}
        renderTrigger={(p) => (
          <button {...p} type="button" aria-label={label} className="rounded-row border border-border px-2.5 py-1.5 font-medium text-fg hover:bg-surface-hover">⋯</button>
        )}
      />
    </div>
  );
}

/** 새 일을 나눌 때 이 계정을 건너뛰는가 — 러너와 같은 기준이다. 모델별 주간 창은 에이전트마다 달라 여기서는 전체 창만 본다. */
function SkippedTag({ usage, limits }: {
  usage: { session: { usedPercent: number } | null; weekly: { usedPercent: number } | null; error?: string };
  limits: { newSessionPct: number; newWeeklyPct: number };
}) {
  const t = useT();
  if (usage.error || !usage.weekly) return null;
  const skip = (usage.session !== null && usage.session.usedPercent >= limits.newSessionPct) || usage.weekly.usedPercent >= limits.newWeeklyPct;
  return skip ? <Tag>{t('claudeAccounts.scoreSkipped')}</Tag> : null;
}

/** 로그인 진행 칸 — 링크를 보여 주고(브라우저를 저절로 열지 않는다) 코드를 받는다. */
function LoginPanel({ login, waitsForBrowser, testId, onSubmit, onClose, onRetry }: {
  login: LoginState; waitsForBrowser: boolean; testId: string; onSubmit(code: string): Promise<void>; onClose(): Promise<void>; onRetry(): Promise<void>;
}) {
  const t = useT();
  const root = useRef<HTMLElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  // 누른 단추는 아래쪽 연결에 있고 이 칸은 화면 위에 선다 — 보이게 옮긴다.
  useEffect(() => { root.current?.scrollIntoView?.({ block: 'nearest' }); }, []);
  const failed = login.done && login.error !== null;
  const reason = !failed || login.exitCode === undefined ? login.error
    // 0 은 「성공」이라는 뜻이라 까닭으로 적으면 헷갈린다 — 코드 없는 말을 쓴다.
    : !login.exitCode ? t('aiConn.loginUnfinished') : t('aiConn.loginUnfinishedCode', { code: login.exitCode });
  const title = login.reauth ? t('claudeAccounts.login.reauthTitle', { label: login.reauth.label }) : t('claudeAccounts.pool.addAccountTo', { pool: login.pool });
  return (
    <section ref={root} aria-label={title} data-testid={`${testId}-login`} className="mb-6 break-keep rounded-card border border-border bg-surface-raised px-3.5 py-3">
      <h3 ref={heading} tabIndex={-1} className="mb-2 font-semibold text-fg outline-none">{title}</h3>
      {failed ? <p role="alert"><Mark kind="attention">{t('aiConn.loginFailed')}</Mark></p>
        : login.done ? <p role="status"><Mark kind="ok">{t('aiConn.loginDone')}</Mark></p>
        : login.url ? (
          <>
            <p className="text-meta text-fg-muted">{t(waitsForBrowser ? 'aiConn.openLinkOnly' : 'claudeAccounts.login.openLink')}</p>
            <a
              className="mt-2 block break-all text-link underline"
              href={login.url}
              onClick={(e) => { e.preventDefault(); void getExternalOpener().open(login.url!); }}
            >
              {login.url}
            </a>
            <p className="mt-2 text-meta text-fg">{t(login.reauth ? 'claudeAccounts.login.privateReauth' : 'claudeAccounts.login.privateAdd')}</p>
            <div className="mt-3">
              {waitsForBrowser
                // 브라우저가 이 기기(localhost)로 돌아오는 로그인 — 끝나면 오퍼레이터 통지로 목록이 다시 선다.
                ? <p className="text-meta text-fg-muted" data-testid={`${testId}-login-waiting`}>{t('harnessAccounts.login.waitingBrowser')}</p>
                : <LoginCodeForm onSubmit={onSubmit} />}
            </div>
          </>
        ) : !login.error && <p role="status" className="text-meta text-fg-muted">{t('claudeAccounts.login.starting')}</p>}
      {reason && <RowNote className="mt-3">{reason}</RowNote>}
      {/* `loginId` 가 오기 전에는 거둘 프로세스를 모르니 취소를 두지 않는다. */}
      {login.loginId !== null && (
        <div className="mt-3 flex justify-end gap-2">
          <Button onClick={() => void onClose()}>{t(login.done ? 'devices.close' : 'claudeAccounts.cancel')}</Button>
          {failed && <Button variant="solid" onClick={() => {
            // 누른 단추가 곧 사라진다 — 포커스를 잃지 않게 이 칸의 제목으로 옮긴다.
            heading.current?.focus();
            void onRetry();
          }}>{t('common.retry')}</Button>}
        </div>
      )}
    </section>
  );
}

/** 코드는 부모의 `login` 상태에 두지 않는다 — 통지가 올 때마다 그 상태가 새로 서고, 코드는 이 칸 밖으로 나갈 까닭이 없다. */
function LoginCodeForm({ onSubmit }: { onSubmit(code: string): Promise<void> }) {
  const t = useT();
  const [code, setCode] = useState('');
  return (
    <>
      <Field label={t('claudeAccounts.login.codeLabel')}>
        <TextInput value={code} onChange={setCode} placeholder={t('claudeAccounts.login.codePlaceholder')} />
      </Field>
      <div className="mt-3">
        <Button variant="solid" disabled={code.trim() === ''} onClick={() => void onSubmit(code.trim())}>
          {t('claudeAccounts.login.submit')}
        </Button>
      </div>
    </>
  );
}

function NewPoolForm({ value, onChange, onCreate, onCancel }: { value: string; onChange(v: string): void; onCreate(): Promise<void>; onCancel(): void }) {
  const t = useT();
  const ok = CLAUDE_POOL_NAME_PATTERN.test(value);
  return (
    <div className="rounded-card border border-border bg-surface-raised px-3.5 py-3">
      <Field label={t('claudeAccounts.poolName')} hint={ok ? undefined : t('claudeAccounts.nameHint')}>
        <TextInput value={value} onChange={onChange} placeholder="work" />
      </Field>
      <div className="mt-3 flex gap-2">
        <Button variant="solid" disabled={!ok} onClick={() => void onCreate()}>{t('claudeAccounts.create')}</Button>
        <Button onClick={onCancel}>{t('claudeAccounts.cancel')}</Button>
      </div>
    </div>
  );
}
