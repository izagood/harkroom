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
import { useCallback, useEffect, useState, type ReactNode } from 'react';

import { CLAUDE_POOL_NAME_PATTERN, resolveAssignThresholds, type ClaudePoolsConfig } from '@harkroom/shared/claudePools';
import { headroomPerHour } from '@harkroom/shared/claudeUsage';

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
  harnessAccountsApi,
  type AccountLoginEvent,
  type HarnessSpec,
} from '../../lib/harnessAccounts';
import { getExternalOpener } from '../../lib/openExternal';
import { ConfirmDialog } from '../ConfirmDialog';
import { Menu } from '../Menu';
import { Button, Field, SettingsGroup, SettingsPage, TextInput } from './primitives';
import { ProviderSection } from './ProviderSection';
import { PoolCard } from './PoolCard';
import { usePoolDevices } from './usePoolDevices';
import { AccountRowsSkeleton, ProviderUsageBars, ProviderUsageSkeleton, UsageRefreshControl } from './ProviderUsageBars';
import { ClaudeAssignThresholdsRow } from './ClaudeAssignThresholds';
import { refreshKey, usageFor, usageUpdatedAt, useProviderUsage } from '../../lib/providerUsage';
import { useLocale, useT } from '../../i18n/useT';
import type { MessageKey, Translate } from '../../i18n';
import { errorText } from '../../lib/errorText';
import { useLocalLanes } from '../../lib/localLanes';
import { useActiveStore } from '../../state/communities';

/** 제공업체 계정 화면 안의 Claude 칸. `SettingsPage` 와 같은 인자를 받아 `Shell` 로 갈아 끼운다. */
/** 하네스 칸 머리 — 등록부 저장 이름으로 아이콘·제목을 고른다. 모르는 하네스는 이름 그대로. */
const HARNESS_TITLE: Record<string, string> = { claude: 'Claude', codex: 'Codex' };
const HARNESS_ICON: Record<string, 'claude' | 'codex' | 'opencode'> = { claude: 'claude', codex: 'codex' };

function harnessSection(harness: string) {
  return function HarnessSection({ description, actions, children }: {
    title: string; description?: string; width?: 'default' | 'wide'; actions?: ReactNode; children: ReactNode;
  }) {
    return (
      <ProviderSection
        icon={HARNESS_ICON[harness] ?? 'opencode'}
        title={HARNESS_TITLE[harness] ?? harness}
        titleHidden
        description={description ?? ''}
        testId={`provider-${harness}`}
        actions={actions}
      >
        {children}
      </ProviderSection>
    );
  };
}
/** 렌더마다 새 컴포넌트가 서지 않게 하네스마다 한 번 만든다(`StandalonePage` 주석과 같은 까닭). */
const SECTION_SHELLS = new Map<string, ReturnType<typeof harnessSection>>();
function sectionShell(harness: string) {
  let shell = SECTION_SHELLS.get(harness);
  if (!shell) { shell = harnessSection(harness); SECTION_SHELLS.set(harness, shell); }
  return shell;
}

/**
 * 계정 줄의 열. **한 곳에 적어 머리줄과 본문 줄이 같은 값을 쓴다** — 두 벌로 두면 언젠가
 * 한쪽만 고쳐진다.
 */
const ACCOUNT_GRID = 'grid grid-cols-[9rem_minmax(9rem,1fr)_1.75rem] gap-x-3';

/** 되돌릴 수 없는 일 하나를 기다리는 상태. `null` 은 대기 중인 것이 없다. */
type Pending =
  | { kind: 'account'; pool: string; account: string; label: string }
  | { kind: 'pool'; pool: string }
  | null;

/**
 * 다시 로그인을 묻는 중인 계정. 삭제(`Pending`)와 따로 둔다 — 되돌릴 수 없는 일이 아니라서
 * 확인창의 색·버튼이 다르고, 확인하면 곧바로 아래 로그인 패널이 선다.
 */
interface ReauthAsk { pool: string; account: string; label: string }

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

/** 첫 칸 색 — 모름은 경고가 아니라 흐린 글자다. */
function teamTone(a: ClaudeAccountView): string {
  if (a.status.marker === 'unknown') return 'text-fg-muted';
  return a.status.loggedIn ? 'text-fg' : 'text-warning';
}

/** 둘째 칸의 글자. 팀은 첫 칸이 이미 말했으니 여기서 되풀이하지 않는다. */
function signedInAs(status: AnyAuthStatus): string {
  return [status.email, status.subscriptionType ?? status.plan].filter(Boolean).join(' · ');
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

/** 확인 문구·메뉴에 쓰는 한 줄 이름. */
function accountLabel(a: ClaudeAccountView, t: Translate): string {
  return a.status.loggedIn ? statusLine(a.status, t, a.name) : t('claudeAccounts.accountNotSignedIn', { name: a.name });
}

/**
 * 떼어 낸 화면(테스트·옛 진입점)에서 쓰는 껍데기. 제목은 목차 줄에서 나온다(UX ④,
 * `SettingsPage section`) — 이 화면은 `Provider accounts` 줄의 한 부분이라 그 줄 이름을 쓴다.
 * 모듈 수준에 두는 이유: 렌더 안에서 만들면 매번 새 컴포넌트라 본문이 통째로 다시 선다.
 */
function StandalonePage({ description, width, actions, children }: {
  title: string; description?: string; width?: 'default' | 'wide'; actions?: ReactNode; children: ReactNode;
}) {
  return (
    <SettingsPage section="claude-accounts" description={description} width={width}>
      {actions && <div className="mb-4 flex justify-end">{actions}</div>}
      {children}
    </SettingsPage>
  );
}

/**
 * `embedded` = 제공업체 계정 화면(`ProviderAccountsSettings`)의 한 칸으로 그린다. 그때는 화면
 * 껍데기(`SettingsPage`) 대신 하네스 칸(`ProviderSection`)을 쓴다 — 껍데기가 둘이면 제목이 둘이다.
 */
/** claude 칸 하나만 그리는 옛 진입점(떼어 낸 화면·시험). */
export function ClaudeAccountsSettings(props: {
  embedded?: boolean;
  onOpenAgent?: (agentId: string) => void;
} = {}) {
  return <HarnessAccountsSection spec={FALLBACK_HARNESSES[0]!} {...props} />;
}

export function HarnessAccountsSection({ spec, embedded = false, onOpenAgent }: {
  /** 데몬 하네스 등록부 줄 하나. 화면은 이 꽂음 칸으로만 갈린다. */
  spec: HarnessSpec;
  embedded?: boolean;
  /** 「계정 풀을 쓰지 않는 에이전트」 줄을 누르면 그 에이전트의 설정으로 간다. 없으면 줄은 글이다. */
  onOpenAgent?: (agentId: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const api = harnessAccountsApi(spec);
  const poolDevices = usePoolDevices();
  /** 시험 id 머리 — claude 칸은 옛 id 그대로(`claude-…`). */
  const tid = spec.harness;
  const Shell = embedded ? sectionShell(spec.harness) : StandalonePage;
  // 한도 사용률: 등록부의 사용량 꽂음이 정한다. `unknown` 이면 막대가 없다(K4 — 한도는 한도 표지로 안다).
  const usageKind = spec.usage === 'claudeOauth' ? 'claude' : spec.usage === 'codexRateLimit' ? 'codex' : null;
  const available = hasClaudeAccountsSurface();
  const {
    snap: providerSnap, loading: usageLoading, refreshing: usageRefreshing, refreshError: usageRefreshError,
    refresh: refreshUsage,
  } = useProviderUsage(usageKind ?? 'claude', available && usageKind !== null);
  /** 배정 기준(사용률 문턱)은 claude 사용량 계측 위에서만 뜻이 있다. */
  const hasThresholds = spec.usage === 'claudeOauth';
  const [snap, setSnap] = useState<ClaudeAccountsSnapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<Pending>(null);
  // 확인한 삭제가 도는 중인가 · 실패한 까닭. 둘 다 확인창 안에서만 뜻이 있다.
  const [pendingBusy, setPendingBusy] = useState(false);
  const [pendingError, setPendingError] = useState<string | null>(null);
  const [login, setLogin] = useState<LoginState | null>(null);
  const [reauthAsk, setReauthAsk] = useState<ReauthAsk | null>(null);
  const [newPool, setNewPool] = useState<string | null>(null);
  const [moveNote, setMoveNote] = useState<string | null>(null);
  /**
   * 사람이 [터미널 열기]로 연 계정(`pool/account`, 2026-10-01). 그 창에서 고르고 돌아오면 데몬이
   * 표식을 지웠을 것이라, **이 화면으로 포커스가 돌아올 때만** 목록을 다시 읽는다 — 목록 조회는
   * 계정마다 `claude auth status` 를 띄우므로 평소에 포커스마다 돌리지 않는다.
   */
  const [terminalOpened, setTerminalOpened] = useState<string | null>(null);
  /** 터미널에서 돌아와 표식이 사라진 계정(`pool/account`). 한 번 알리고 다음 조회 때 내린다. */
  const [terminalBack, setTerminalBack] = useState<string | null>(null);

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
    if (!snap || !api.reauth) return;
    const req = takeClaudeReauthRequest();
    if (!req) return;
    const acct = snap.pools.find((p) => p.name === req.pool)?.accounts.find((a) => a.name === req.account);
    if (acct) setReauthAsk({ pool: req.pool, account: req.account, label: accountLabel(acct, t) });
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
      setError(errorText(err, t));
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
          ...(e.done ? { done: true } : {}),
          ...(e.error !== undefined ? { error: e.error } : {}),
        };
      });
      // 끝났으면 목록을 다시 읽어 상태가 갱신되게 한다.
      if (e.done) void refresh();
    }).then((fn) => { if (dead) fn(); else off = fn; });
    return () => { dead = true; off?.(); };
  }, [available, refresh, spec.harness]);

  if (!available) {
    return (
      <Shell
        title={t('claudeAccounts.title')}
        description={t('claudeAccounts.descUnavailable')}
      >
        <SettingsGroup>
          <div className="px-4 py-4 text-fg-subtle">{t('claudeAccounts.unavailable')}</div>
        </SettingsGroup>
      </Shell>
    );
  }

  const nameOk = (v: string): boolean => CLAUDE_POOL_NAME_PATTERN.test(v);
  const NAME_HINT = t('claudeAccounts.nameHint');

  const writeConfig = async (over: Partial<{
    defaultPool: string | null;
    order: Record<string, string[]>;
    agents: Record<string, string[]>;
    assign: NonNullable<ClaudePoolsConfig['assign']>;
  }>): Promise<void> => {
    if (!snap) return;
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
    } catch (err) {
      setError(errorText(err, t));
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
    try {
      await api.loginStart(pool, account);
      setTerminalOpened(`${pool}/${account}`);
      setTerminalBack(null);
      setError(null);
      void refresh();
    } catch (err) {
      setError(errorText(err, t));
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
      setError(errorText(err, t));
    }
  };

  /**
   * 있는 계정에 다시 로그인한다. 이름을 새로 짓지 않는 것 말고는 추가와 같은 길이다 — 상태를
   * 먼저 세우는 이유도 같다(위 `beginLogin`). 데몬은 그 계정이 없으면 거절한다(`reauth`).
   */
  const beginReauth = async ({ pool, account, label }: ReauthAsk): Promise<void> => {
    setLogin({ pool, account, reauth: { label }, loginId: null, url: null, error: null, done: false });
    try {
      const { loginId } = await api.loginStart(pool, account, { reauth: true });
      setLogin((cur) => (cur && cur.account === account ? { ...cur, loginId } : cur));
    } catch (err) {
      setLogin(null);
      setError(errorText(err, t));
    }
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

  return (
    <Shell
      title={t('claudeAccounts.title')}
      description={spec.harness === 'claude' ? t('claudeAccounts.desc') : t('harnessAccounts.desc')}
      width="wide"
      actions={usageKind && (
        <UsageRefreshControl
          testId={`${tid}-usage-refresh`}
          // 전체 새로고침이 돌거나 계정 하나라도 도는 중이면 잠근다 — 둘이 겹쳐도 데몬은 CLI 하나에 붙지만,
          // 버튼이 "돌고 있다"를 말하지 않으면 사람은 또 누른다.
          refreshing={usageRefreshing.size > 0}
          updatedAtMs={usageUpdatedAt(providerSnap)}
          error={usageRefreshError}
          onRefresh={() => { void refreshUsage(); }}
        />
      )}
    >
      {error && (
        <SettingsGroup>
          <div className="px-4 py-3 text-danger">{error}</div>
        </SettingsGroup>
      )}

      {/* 언제부터 반영되는가 — 이 파일 머리말 2. */}
      <div className="mb-6 text-meta text-fg-muted">{t('claudeAccounts.applyNote')}</div>

      {/* 평평한 계정 이전 안내 — 풀 모드에서 목록에서 사라진 계정들이다. */}
      {snap && snap.strays.length > 0 && (
        <SettingsGroup title={t('claudeAccounts.strays.title')}>
          <div className="px-4 py-3 text-meta text-fg-subtle">{t('claudeAccounts.strays.note')}</div>
          {snap.strays.map((name) => (
            <div key={name} className="flex items-center justify-between px-4 py-3">
              <span className="font-mono text-fg">{name}</span>
              <Button onClick={async () => {
                const target = snap.defaultPool ?? snap.pools[0]?.name;
                if (!target) { setError(t('claudeAccounts.strays.createPoolFirst')); return; }
                try {
                  const res = await api.move(name, target);
                  setMoveNote(res.loggedIn
                    ? t('claudeAccounts.strays.moved', { name, pool: target })
                    : t('claudeAccounts.strays.movedSignedOut', { name, pool: target }));
                  await refresh();
                } catch (err) {
                  setError(errorText(err, t));
                }
              }}>
                {t('claudeAccounts.strays.move')}
              </Button>
            </div>
          ))}
          {moveNote && <div className="px-4 py-3 text-meta text-fg">{moveNote}</div>}
        </SettingsGroup>
      )}

      {/* 첫 목록을 기다리는 동안 — 비워 두면 "계정이 없다"로 읽힌다. 실패면 위 오류가 대신 선다. */}
      {!snap && !error && (
        <SettingsGroup>
          <AccountRowsSkeleton />
        </SettingsGroup>
      )}

      {snap?.pools.map((pool) => {
        // 하네스와 상관없이 같은 풀 카드(P2 `PoolCard`)에 담는다 — 제목은 풀 이름, 기기 칩은 서버 `presence[]`, 「이 기기」는
        // 이 앱이 도는 기기(실행 자격 화면 개선 P4). 계정 줄은 이 화면의 것(메뉴·다시 로그인·관문 줄)을 카드 본문으로 둔다.
        const poolName = pool.name || t('claudeAccounts.pool.ungrouped');
        return (
        <PoolCard
          key={pool.name || '(default)'}
          harness={spec.runnerHarness}
          name={poolName}
          isDefault={!!pool.name && snap.defaultPool === pool.name}
          devices={pool.name ? poolDevices.devicesOf(spec.runnerHarness, pool.name) : null}
          thisDeviceId={poolDevices.thisDeviceId}
          // 머리줄의 로그아웃 수는 러너 표식이 있는 계정만 센다 — 사용량 401 만으로는 「풀렸을 수 있다」일 뿐이다(designer q1).
          accounts={pool.accounts.map((a) => ({ name: a.name, loggedOut: !!a.authFailure, usage: null }))}
          usageKnown={usageKind !== null}
          nowMs={providerSnap?.measuredAtMs ?? 0}
          actions={(
            <div className="flex items-center gap-3">
              {pool.name && snap.defaultPool !== pool.name && (
                <Button onClick={() => void writeConfig({ defaultPool: pool.name })}>
                  {t('claudeAccounts.pool.makeDefault')}
                </Button>
              )}
              {pool.name && (
                <Button
                  ariaLabel={t('claudeAccounts.pool.addAccountTo', { pool: pool.name })}
                  onClick={() => void beginLogin(pool.name, pool.accounts.map((a) => a.name))}
                >
                  {t('claudeAccounts.pool.addAccount')}
                </Button>
              )}
              {/*
                풀을 지우는 일은 `⋯` 뒤로 내렸다. **안전은 색이 아니라 확인 단계가 진다**
                (아래 `Pending`) — 앞판은 풀마다 · 계정마다 빨간 버튼을 세워서, 거의 누르지
                않는 일이 화면에서 가장 시끄러운 것이 됐다. 게다가 그 빨강(`#dc2626`)은
                카드 면 위에서 사용량 글자와 대비가 같다(3.08:1): 눈을 끄는 것은 색상뿐이고
                읽기 쉬운 것도 아니다.
              */}
              {pool.name && (
                <span className="relative flex">
                  <Menu
                    placement="bottom"
                    items={[{
                      label: t('claudeAccounts.pool.remove', { pool: pool.name }),
                      onSelect: () => askPending({ kind: 'pool', pool: pool.name }),
                    }]}
                    renderTrigger={(triggerProps) => (
                      <button
                        {...triggerProps}
                        type="button"
                        aria-label={t('claudeAccounts.pool.actionsAria', { pool: pool.name })}
                        className="rounded-row px-2 py-1 text-fg-subtle hover:bg-surface-hover hover:text-fg"
                      >
                        ⋯
                      </button>
                    )}
                  />
                </span>
              )}
            </div>
          )}
        >
          {/* 순서의 뜻(C ③): 러너는 점수 순으로 나누고 설정 순서는 동점일 때의 순서다 — 카드 머리줄이 계정 수를 세므로 이 말만 남긴다. */}
          {(pool.accounts.length > 1 || (!!pool.name && snap.defaultPool === pool.name)) && (
            <div className="px-4 py-2 text-meta text-fg-subtle">
              {[
                !!pool.name && snap.defaultPool === pool.name ? t('claudeAccounts.pool.defaultNote') : null,
                pool.accounts.length > 1 ? t('claudeAccounts.pool.orderNote') : null,
              ].filter(Boolean).join(' · ')}
            </div>
          )}
          {/* 기준은 `pools.json` 에만 산다 — 평평한 구조(이름 없는 풀)에는 적을 자리가 없다. */}
          {hasThresholds && pool.name && pool.accounts.length > 1 && (
            <ClaudeAssignThresholdsRow
              pool={pool.name}
              assign={snap.assign ?? {}}
              onSave={(next) => {
                const assign = { ...(snap.assign ?? {}) };
                if (Object.keys(next).length) assign[pool.name] = next;
                else delete assign[pool.name];
                return writeConfig({ assign });
              }}
            />
          )}

          {pool.accounts.length > 0 && (
            <div className={`${ACCOUNT_GRID} px-4 py-2 text-meta uppercase tracking-wide text-fg-subtle`}>
              <span>{t('claudeAccounts.col.team')}</span>
              <span>{t('claudeAccounts.col.signedInAs')}</span>
              <span />
            </div>
          )}

          {pool.accounts.map((a) => {
            // codex 사용량은 풀 없이 계정 이름으로 잰다(`usageFor` 주석) — 풀을 주면 어긋난다.
            const pu = providerSnap ? usageFor(providerSnap, a.name, hasThresholds ? pool.name : undefined) : null;
            // 같은 로그인이 둘이면 페일오버가 같은 한도로 옮겨 탈 뿐이다 — 사람이 알아야 한다.
            const dup = sameSignInAs(pool.accounts, a.name);
            const signedOut = isSignedOut(a, pu?.error);
            return (
              // 줄과 막대를 **한 자식**으로 묶는다 — `SettingsGroup` 이 자식 사이에 선을 긋는데,
              // 막대가 따로 서면 계정과 그 계정의 한도 사이에 선이 생긴다.
              <div key={a.name}>
              <div
                className={`${ACCOUNT_GRID} items-center px-4 py-2.5`}
                data-testid={`${tid}-account-${pool.name}-${a.name}`}
              >
                <span
                  className={`truncate ${teamTone(a)}`}
                  title={teamLabel(a, t)}
                  data-testid={`${tid}-account-label-${pool.name}-${a.name}`}
                >
                  {teamLabel(a, t)}
                </span>
                {/*
                  정체는 이 화면이 반드시 말해야 하는 것 중 하나다(파일 머리말). 열로
                  옮기면서 색을 `fg-subtle`(3.08:1) 에서 `fg-muted`(5.81:1) 로 올렸다 —
                  후자가 팔레트에서 "시각·타임스탬프·설명" 용으로 정의된 값이다.
                  좁아질 수 있는 열이라 잘리는 대신 `title` 로 전문을 남긴다.
                */}
                <span className="flex min-w-0 items-baseline gap-2 text-meta" title={statusLine(a.status, t, a.name)}>
                  {/*
                    풀린 계정은 「로그인됨」으로 보이면 안 된다(designer 시안 ③). 메일은 지우지 않고 흐리게 둔다 —
                    어느 로그인으로 다시 들어가야 하는지가 그 메일이다. 칩이 글자로 같은 말을 한다(색만으로 말하지 않는다).
                  */}
                  {a.status.loggedIn && (
                    <span className={`truncate ${signedOut ? 'text-fg-subtle' : 'text-fg-muted'}`}>{signedInAs(a.status)}</span>
                  )}
                  {signedOut && (
                    <span
                      className="shrink-0 rounded-row border border-warning px-1 text-warning"
                      data-testid={`${tid}-account-signed-out-chip`}
                    >
                      {/* 401 만이면 단정하지 않는다 — 이유 줄의 「풀렸을 수 있습니다」와 같은 말(designer q1). */}
                      {a.authFailure ? t('claudeAccounts.signedOut.chip') : t('claudeAccounts.signedOut.chipCheck')}
                    </span>
                  )}
                  {/* 디렉터리 이름은 id 로만 선다 — `HARKROOM_CLAUDE_ACCOUNTS`·로그가 이것을 쓴다. */}
                  <span className="shrink-0 font-mono text-fg-subtle">{a.name}</span>
                  {/* 로그인 안 된 터미널 로그인 계정은 메뉴를 열지 않아도 다시 할 길이 보인다(designer #3122 ②). */}
                  {spec.login === 'terminal' && !a.status.loggedIn && (
                    <button
                      type="button"
                      className="shrink-0 text-accent underline hover:text-fg"
                      aria-label={t('harnessAccounts.terminalLogin.signInTo', { account: a.name })}
                      data-testid={`${tid}-account-terminal-login`}
                      onClick={() => { void openLoginTerminal(pool.name, a.name); }}
                    >
                      {t('harnessAccounts.terminalLogin.signIn')}
                    </button>
                  )}
                  {dup && (
                    <span className="shrink-0 text-warning" data-testid={`${tid}-account-duplicate`}>
                      {t('claudeAccounts.account.duplicate', { name: dup.name })}
                    </span>
                  )}
                  {/* 경고를 본 자리에서 고친다 — 프로필을 지우지 않고 로그인만 바꾸는 길이 이것이다. */}
                  {dup && api.reauth && (
                    <button
                      type="button"
                      className="shrink-0 text-accent underline hover:text-fg"
                      aria-label={t('claudeAccounts.account.signInAgainTo', { account: a.name })}
                      data-testid={`${tid}-account-duplicate-reauth`}
                      onClick={() => setReauthAsk({ pool: pool.name, account: a.name, label: accountLabel(a, t) })}
                    >
                      {t('claudeAccounts.account.signInAgain')}
                    </button>
                  )}
                </span>

                <span className="relative flex justify-end">
                  <Menu
                    placement="bottom"
                    // 그 하네스에 없는 꽂음(사용량·다시 로그인·터미널)은 메뉴에 세우지 않는다.
                    items={[...(usageKind ? [{
                      label: t('providerUsage.refreshAccount', { account: a.name }),
                      onSelect: () => { void refreshUsage({ pool: pool.name, account: a.name }); },
                    }] : []), ...(api.reauth ? [{
                      label: t('claudeAccounts.account.signInAgainTo', { account: a.name }),
                      onSelect: () => setReauthAsk({ pool: pool.name, account: a.name, label: accountLabel(a, t) }),
                    }] : []), ...(spec.login === 'terminal' ? [{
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
                      label: t('claudeAccounts.attention.openAria', { account: a.name }),
                      onSelect: () => { void openTerminal(pool.name, a.name); },
                    }] : []), {
                      label: t('claudeAccounts.account.remove', { account: a.name }),
                      onSelect: () => askPending({
                        kind: 'account', pool: pool.name, account: a.name, label: accountLabel(a, t),
                      }),
                    }]}
                    renderTrigger={(triggerProps) => (
                      <button
                        {...triggerProps}
                        type="button"
                        aria-label={t('claudeAccounts.account.actionsAria', { account: a.name })}
                        className="rounded-row px-1.5 py-1 text-fg-subtle hover:bg-surface-hover hover:text-fg"
                      >
                        ⋯
                      </button>
                    )}
                  />
                </span>
              </div>
              {/*
                러너가 이 계정을 **사람의 선택을 기다리는 화면** 때문에 건너뛰었다(조직 관리 설정 승인·첫 실행
                등 — 판정은 문구가 아니라 상태다, `agent/src/pty.ts::waitingQuietMs`). 러너는 그 화면을 대신
                누르지 않는다 — 여기서 그 계정의 터미널을 열어 사람이 고른다. 이유를 툴팁이 아니라 줄로
                보인다(designer D1): 무슨 일이 생기는지가 늘 보여야 하고, 메일 칸을 밀어내지 않는다.
              */}
              {a.attention && (
                <div
                  className="flex flex-wrap items-baseline gap-x-2 px-4 pb-2.5 text-meta"
                  data-testid={`${tid}-account-attention`}
                >
                  <span className="text-warning">
                    {/* 안 2(2026-10-02): 막힌 계정은 빼지 않고 **맨 뒤로** 간다 — #1007 의 "건너뛴다"가 아니다. */}
                    ⚠ {t('claudeAccounts.attention.notice')}
                  </span>
                  {api.openTerminal && <button
                    type="button"
                    className="shrink-0 text-accent underline hover:text-fg"
                    aria-label={t('claudeAccounts.attention.openAria', { account: a.name })}
                    data-testid={`${tid}-account-attention-open`}
                    onClick={() => { void openTerminal(pool.name, a.name); }}
                  >
                    {t('gate.terminal.open')}
                  </button>}
                </div>
              )}
              {/*
                로그인이 풀렸으면 사용량 막대 자리를 **이유 줄**로 바꾼다(designer 시안 ③) — 회색 「재인증하세요」
                글자 위에 ⚠ 가 따로 서지 않게 한 줄로. 관문 ⚠ 줄(`claude-account-attention`)과 같은 모양이고,
                [다시 로그인] 은 기존 확인창을 연다. 표식에는 시한이 없어 「다시 로그인하면 풀린다」를 같이 적는다(security n4).
              */}
              {signedOut ? (
                <div
                  className="flex flex-wrap items-baseline gap-x-2 px-4 pb-2.5 text-meta"
                  data-testid={`${tid}-account-signed-out`}
                >
                  <span className="text-warning">
                    {/* 러너 표식이 있을 때만 「에이전트가 건너뛴다」가 사실이다 — 배정기(`readAccountBlocked`)는 사용량
                        401 만으로는 건너뛰지 않는다(security n1). 401 만이면 사용량 쪽 사실만 말한다. */}
                    ⚠ {a.authFailure ? t('claudeAccounts.signedOut.notice') : t('claudeAccounts.signedOut.usageNotice')}
                    {a.authFailure && formatAtTime(locale, a.authFailure.atMs)}
                  </span>
                  {api.reauth && <button
                    type="button"
                    className="shrink-0 text-accent underline hover:text-fg"
                    aria-label={t('claudeAccounts.account.signInAgainTo', { account: a.name })}
                    data-testid={`${tid}-account-signed-out-reauth`}
                    onClick={() => setReauthAsk({ pool: pool.name, account: a.name, label: accountLabel(a, t) })}
                  >
                    {t('claudeAccounts.account.signInAgain')}
                  </button>}
                  <span className="text-fg-muted">{t('claudeAccounts.signedOut.hint')}</span>
                </div>
              ) : pu ? (
                <div
                  // 이 계정(또는 전부)을 새로 재는 중이면 막대를 흐리게 — 지금 보이는 % 가 곧 바뀐다는 뜻이다.
                  className={`px-4 pb-2.5 transition-opacity ${
                    usageRefreshing.has('*') || usageRefreshing.has(refreshKey({ pool: pool.name, account: a.name }))
                      ? 'opacity-50' : ''
                  }`}
                  aria-busy={usageRefreshing.has('*') || usageRefreshing.has(refreshKey({ pool: pool.name, account: a.name }))}
                  data-testid={`${tid}-provider-usage-${pool.name}-${a.name}`}
                >
                  <ProviderUsageBars usage={pu} nowMs={providerSnap!.measuredAtMs} />
                  <AssignScore
                    usage={pu}
                    nowMs={providerSnap!.measuredAtMs}
                    limits={resolveAssignThresholds(
                      { defaultPool: null, order: {}, agents: {}, assign: snap.assign ?? {} }, pool.name || null,
                    )}
                    show={hasThresholds && pool.accounts.length > 1}
                  />
                </div>
              ) : usageLoading ? (
                <div className="px-4 pb-2.5"><ProviderUsageSkeleton /></div>
              ) : usageKind === null ? (
                // 사용량 출처가 없는 하네스(Kilo 등) — 막대 자리에 빈칸 대신 「사용량 모름」(P2 카드와 같은 말).
                <div className="px-4 pb-2.5 text-meta text-fg-subtle" data-testid={`${tid}-usage-unknown-${pool.name}-${a.name}`}>
                  {t('poolCard.usageUnknown')}
                </div>
              ) : null}
              </div>
            );
          })}
          {terminalOpened && pool.accounts.some((a) => `${pool.name}/${a.name}` === terminalOpened) && (
            <div className="flex flex-wrap items-baseline gap-x-2 px-4 py-3 text-meta text-fg" data-testid={`${tid}-account-terminal-note`}>
              <span>{t(terminalNoteKey(spec, pool.accounts.find((a) => `${pool.name}/${a.name}` === terminalOpened)), { account: terminalOpened })}</span>
              {/* 흔적 「모름」은 목록이 바뀌지 않는다 — 사람이 마쳤다고 닫는다(designer #3122 ①). */}
              {spec.login === 'terminal' && pool.accounts.find((a) => `${pool.name}/${a.name}` === terminalOpened)?.status.marker === 'unknown' && (
                <button
                  type="button"
                  className="shrink-0 text-accent underline hover:text-fg"
                  data-testid={`${tid}-account-terminal-close`}
                  onClick={() => setTerminalOpened(null)}
                >
                  {t('harnessAccounts.terminalLogin.close')}
                </button>
              )}
            </div>
          )}
          {terminalBack && pool.accounts.some((a) => `${pool.name}/${a.name}` === terminalBack) && (
            <div className="px-4 py-3 text-meta text-fg" data-testid={`${tid}-account-terminal-back`}>
              {t(spec.login === 'terminal' ? 'harnessAccounts.terminalLogin.back' : 'claudeAccounts.terminal.back', { account: terminalBack })}
            </div>
          )}
        </PoolCard>
        );
      })}

      {/* 새 풀 — 설정에 이름이 나타나면 데몬이 디렉터리를 만든다. 그것이 생성 경로다. */}
      <SettingsGroup title={t('claudeAccounts.newPool')}>
        {newPool === null ? (
          <div className="px-4 py-3">
            <Button onClick={() => setNewPool('')}>{t('claudeAccounts.newPool')}</Button>
          </div>
        ) : (
          <div className="px-4 py-3">
            <Field label={t('claudeAccounts.poolName')} hint={nameOk(newPool) ? undefined : NAME_HINT} tone="warning">
              <TextInput value={newPool} onChange={setNewPool} placeholder="work" />
            </Field>
            <div className="mt-3 flex gap-2">
              <Button
                variant="primary"
                disabled={!nameOk(newPool)}
                onClick={async () => {
                  const order: Record<string, string[]> = {};
                  for (const p of snap?.pools ?? []) if (p.name) order[p.name] = p.accounts.map((a) => a.name);
                  order[newPool] = [];
                  await writeConfig({ order });
                  setNewPool(null);
                }}
              >
                {t('claudeAccounts.create')}
              </Button>
              <Button onClick={() => setNewPool(null)}>{t('claudeAccounts.cancel')}</Button>
            </div>
          </div>
        )}
      </SettingsGroup>

      <LaneAgentsGroup onOpenAgent={onOpenAgent} />

      {/* 계정 추가 — URL 을 링크로 보여 주고 코드를 받는다. */}
      {login && (
        <SettingsGroup title={login.reauth ? t('claudeAccounts.login.reauthTitle', { label: login.reauth.label }) : t('claudeAccounts.pool.addAccountTo', { pool: login.pool })}>
          {login.loginId === null ? (
            <div className="px-4 py-3">
              {/*
                취소를 여기 두지 않는다: 아직 `loginId` 가 없어 데몬의 로그인 프로세스를 거둘 수
                없다. 이 틈은 데몬이 자식을 띄우는 동안뿐이고, URL 이 오면 아래에 취소가 선다.
              */}
              <div className="text-meta text-fg-subtle">{t('claudeAccounts.login.starting')}</div>
            </div>
          ) : (
            <div className="px-4 py-3">
              {login.url ? (
                <>
                  <div className="text-meta text-fg-subtle">{t('claudeAccounts.login.openLink')}</div>
                  <a
                    className="mt-2 block break-all text-accent underline"
                    href={login.url}
                    onClick={(e) => { e.preventDefault(); void getExternalOpener().open(login.url!); }}
                  >
                    {login.url}
                  </a>
                  <div className="mt-2 text-meta text-warning">
                    {login.reauth
                      ? t('claudeAccounts.login.privateReauth')
                      : t('claudeAccounts.login.privateAdd')}
                  </div>
                  {api.loginSubmit ? <div className="mt-3">
                    <LoginCodeForm
                      onSubmit={async (code) => {
                        try {
                          await api.loginSubmit!(login.loginId!, code);
                        } catch (err) {
                          setError(errorText(err, t));
                        }
                      }}
                    />
                  </div> : (
                    // 브라우저가 이 기기(localhost)로 돌아오는 로그인 — 끝나면 데몬 통지로 목록이 다시 선다.
                    <div className="mt-3 text-meta text-fg-subtle" data-testid={`${tid}-login-waiting`}>
                      {t('harnessAccounts.login.waitingBrowser')}
                    </div>
                  )}
                </>
              ) : (
                <div className="text-fg-subtle">{t('claudeAccounts.login.starting')}</div>
              )}
              {login.error && <div className="mt-3 text-danger">{login.error}</div>}
              <div className="mt-3">
                <Button onClick={async () => {
                  if (login.loginId) await api.loginCancel(login.loginId).catch(() => undefined);
                  setLogin(null);
                }}>
                  {t('claudeAccounts.cancel')}
                </Button>
              </div>
            </div>
          )}
        </SettingsGroup>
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
          title={t('claudeAccounts.reauth.title', { account: reauthAsk.account })}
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
            ? t('claudeAccounts.removeDialog.accountTitle', { account: pending.account })
            : t('claudeAccounts.removeDialog.poolTitle', { pool: pending.pool })}
          detail={pending.kind === 'account'
            ? (pending.pool
              ? t('claudeAccounts.removeDialog.accountDetailInPool', { label: pending.label, pool: pending.pool })
              : t('claudeAccounts.removeDialog.accountDetail', { label: pending.label }))
            : t('claudeAccounts.removeDialog.poolDetail')}
          confirmLabel={pending.kind === 'account' ? t('claudeAccounts.removeDialog.remove') : t('claudeAccounts.removeDialog.removePool')}
          cancelLabel={t('claudeAccounts.removeDialog.keep')}
          busy={pendingBusy}
          error={pendingError}
          onConfirm={() => void confirmPending()}
          onCancel={() => setPending(null)}
        />
      )}
    </Shell>
  );
}

/**
 * 코드 입력만 따로 둔 이유: 부모의 `login` 상태에 코드를 넣으면 이벤트가 올 때마다
 * (`setLogin` 이 새 객체를 만든다) 입력 중인 값이 흔들릴 여지가 생긴다. 코드는 이 화면에서
 * 밖으로 나가지 않는 값이므로 부모가 들 이유가 없다.
 */
/**
 * 러너가 이 계정에 매기는 점수와, 새 배정에서 빠지는지(C ③). 식은 러너와 **같은 함수**다
 * (`headroomPerHour`) — 다르면 화면이 러너의 판단과 다른 말을 한다. 모델별 주간 창은 에이전트
 * 모델에 따라 갈리므로 여기서는 전체 주간 창만 본다.
 */
function AssignScore({ usage, nowMs, limits, show }: {
  usage: { session: { usedPercent: number } | null; weekly: { usedPercent: number; resetsAtMs: number | null } | null; error?: string };
  nowMs: number;
  limits: { newSessionPct: number; newWeeklyPct: number };
  show: boolean;
}) {
  const t = useT();
  if (!show || !usage.weekly || usage.error) return null;
  const score = headroomPerHour(usage.weekly, nowMs);
  const skip = (usage.session && usage.session.usedPercent >= limits.newSessionPct)
    || usage.weekly.usedPercent >= limits.newWeeklyPct;
  return (
    <div className="mt-1 text-meta text-fg-subtle" data-testid="claude-assign-score">
      {t('claudeAccounts.score', { score: score.toFixed(2) })}
      {skip && <span className="text-warning"> · {t('claudeAccounts.scoreSkipped')}</span>}
    </div>
  );
}

function LoginCodeForm({ onSubmit }: { onSubmit(code: string): Promise<void> }) {
  const t = useT();
  const [code, setCode] = useState('');
  return (
    <>
      <Field label={t('claudeAccounts.login.codeLabel')}>
        <TextInput value={code} onChange={setCode} placeholder={t('claudeAccounts.login.codePlaceholder')} />
      </Field>
      <div className="mt-3">
        <Button variant="primary" disabled={code.trim() === ''} onClick={() => void onSubmit(code.trim())}>
          {t('claudeAccounts.login.submit')}
        </Button>
      </div>
    </>
  );
}

/**
 * 계정 풀을 쓰지 않는 에이전트(이 맥에서 API 키로 도는 것, designer v3 ③). 이 화면은 풀·계정만 보여 주므로 그 에이전트가
 * 「사라진」 것이 아니라 「여기서 빠진」 것임을 한 줄로 남긴다. 사용량 막대·로그인 경고는 그리지 않는다. 없으면 묶음도 없다.
 */
function LaneAgentsGroup({ onOpenAgent }: { onOpenAgent?: (agentId: string) => void }) {
  const t = useT();
  const lanes = useLocalLanes();
  const accounts = useActiveStore((s) => s.accounts);
  const rows = [...lanes.keys()]
    .map((id) => ({ id, handle: accounts[id]?.handle ?? id }))
    .sort((a, b) => a.handle.localeCompare(b.handle));
  if (!rows.length) return null;
  return (
    <SettingsGroup title={`${t('claudeAccounts.lane.heading')} · ${rows.length}`}>
      {rows.map((r) => {
        const name = (
          <span className="flex items-center gap-1.5">
            <span className="font-medium text-fg">@{r.handle}</span>
            <span className="rounded-full bg-surface-lane px-1.5 text-meta font-semibold text-fg-lane">{t('agents.lane.chip')}</span>
          </span>
        );
        return (
          <div key={r.id} data-testid={`lane-agent-row-${r.handle}`} className="flex items-center justify-between gap-3 px-4 py-2.5">
            {onOpenAgent ? (
              <button type="button" className="rounded-row hover:underline" onClick={() => onOpenAgent(`${r.id}#run`)}>{name}</button>
            ) : name}
            <span className="text-meta text-fg-subtle">{t('claudeAccounts.lane.row')}</span>
          </div>
        );
      })}
    </SettingsGroup>
  );
}
