/**
 * 에이전트 상세의 **「머지·API·명령 권한」** 절(명령 허용 줄 — 소유자 결정 2026-10-30 8, `ToolAllowGrants`)(옛 이름 「할 수 있는 일」 — 이름만 봐서는 무엇을 주는지 몰랐다, 스레드 febe9ff8 P1.
 * #1144 가 API 호출 권한을 같은 절에 소제목으로 더해 「PR 머지」 하나로는 이름이 좁아졌다) — 에이전트 머지 권한(스레드 3deac356, designer 안 L2).
 *
 * 비밀 보관소 부여와 같은 문법이다: 에이전트 × 저장소, 준 사람·날짜, 만료, [거두기]. 판정은 전부 서버가 한다
 * (`grantRoutes.ts` — F1 scope 는 `repo:<owner>/<name>` 만, F2 주는 사람은 그 에이전트의 소유자인 사람, 거두기는
 * 소유자나 admin). 이 화면은 입력을 그대로 보내고 서버의 거절을 사람 말로 옮길 뿐이다 — 판정을 여기 복사하면 한쪽만
 * 고쳐지는 날 조용히 열리는 쪽으로 어긋난다(`AgentScopeSection` 머리 주석과 같은 이유).
 *
 * 카드는 없다. **부여 자체가 승인**이다(소유자: "내가 권한을 준 에이전트만"). 결과는 서버가 그 스레드에 시스템 줄로
 * 남긴다. 거절 카드의 [권한 주기] 버튼(designer 안)은 1판에서 뺐다 — 서버의 거절 기록·별도 REST 가 먼저다.
 */
import { useCallback, useEffect, useState } from 'react';
import type { AgentView, ApiConnectorView, GrantRow } from '@harkroom/shared';
import { ApiGrantForm } from './ApiGrantForm';
import { isOrgRepoScope, repoGrantScope } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { ApiError } from '../../lib/api';
import { useT } from '../../i18n/useT';
import { useLocale } from '../../i18n/useT';
import { ConfirmDialog } from '../ConfirmDialog';
import { hasOperatorLocalSurface } from '../../lib/operatorLocal';
import { ImmediateBadge } from './pendingEdits';
import { MergeAccountCell, MergeDeviceNote, useLocalMerge } from './MergeGhUserRow';
import { Segmented } from '../Segmented';
import { buildForest, decidableBy, descendantCount, pendingForRoot, type ForestNode } from '../../lib/delegationForest';
import { DelegationChildren, PendingDelegations, type DelegationActions } from './DelegationTree';
import { errorText } from '../../lib/errorText';
import { TOOL_CAP, ToolAllowForm, ToolAllowRows, ToolRevokeDetail, clearExpiredToolAllows, renewToolAllow, revokeToolAllow } from './ToolAllowGrants';

const CAP = 'repo.merge' as const;
/** 읽기 전용 저장소 grant(`pr.status`) — scope 규칙은 머지와 같다. 머지 grant 는 읽기를 품는다(서버 판정 read OR merge). */
const READ_CAP = 'repo.read' as const;
type RepoKind = 'read' | 'merge';
const SECRET_CAP = 'secret.create' as const;
type Expiry = 'none' | '7d' | '30d';

/** `repo:<owner>/<name>` → `owner/name`. 서버가 소문자로 정규화해 돌려준다. */
const repoOf = (scope: string): string => scope.replace(/^repo:/, '');
/** `repo:<owner>/*` 의 owner — 조직 전체 grant 가 아니면 null(소유자 10-09). */
const orgOf = (scope: string): string | null => isOrgRepoScope(scope) ? scope.slice('repo:'.length, -2) : null;

/** 살아 있는 `repo.merge` grant 수 — 목록 카드의 「머지 N」(P1)과 이 절이 같은 셈을 쓴다. */
export function liveMergeGrantCount(rows: readonly GrantRow[], now = Date.now()): number {
  const c = liveMergeCount(rows, now);
  return c.repos + c.orgs;
}

/** 목록 카드 「머지」 칸의 셈 — 정확한 저장소 grant 와 조직 전체 grant(`owner/*`)를 따로 센다(#1255 designer n3: 「저장소 1개」로 읽히지 않게). */
export interface MergeCount { repos: number; orgs: number }
export function liveMergeCount(rows: readonly GrantRow[], now = Date.now()): MergeCount {
  // 카드의 숫자는 쓰기 권한 경고다 — `repo.read` 는 세지 않는다(시안 v1 ① 6).
  const live = rows.filter((g) => g.capability === CAP && (g.expiresAt === null || Date.parse(g.expiresAt) > now));
  const orgs = live.filter((g) => isOrgRepoScope(g.scope)).length;
  return { repos: live.length - orgs, orgs };
}

const isLive = (g: GrantRow, now = Date.now()): boolean => g.expiresAt === null || Date.parse(g.expiresAt) > now;
/**
 * 그 저장소(`repo:<owner>/<name>` 또는 `repo:<owner>/*`)를 덮는 살아 있는 머지 grant — 같은 scope 이거나 조직 전체 `owner/*`.
 * 판정이 「read 또는 merge」라 덮인 읽기 줄은 지워도 읽기가 그대로다(시안 v1 ① 4).
 */
export function coveringMerge(scope: string, merges: readonly GrantRow[], now = Date.now()): GrantRow | undefined {
  const repo = repoOf(scope);
  return merges.find((m) => m.capability === CAP && isLive(m, now)
    && (m.scope === scope || (orgOf(m.scope) !== null && repo.startsWith(`${orgOf(m.scope)}/`))));
}

export function AgentGrantsSection({ agent, canGrant, canRevoke, disabled, localOperatorId, assignedOperatorName, deviceAgentIds, onCountChange, openToolAllow, onToolAllowOpened }: {
  agent: AgentView;
  /** 배정된 오퍼레이터(기기)의 이름 — 「다른 기기에서 돈다」 안내에 넣는다(#1140 designer n4). 모르면 null. */
  assignedOperatorName?: string | null;
  /** 목록을 다시 읽을 때마다 살아 있는 grant 수를 알린다 — 목록 카드 「머지 N」 이 따라오게. */
  onCountChange?: (count: MergeCount) => void;
  /**
   * 이 기기 오퍼레이터의 id(`operator.json` 이 적어 둔 값). 에이전트가 **이 기기에 배정돼 있을 때만** 머지 gh 계정 줄을
   * 그린다 — 머지는 그 에이전트를 돌리는 오퍼레이터의 gh 로 되므로 남의 기기 값을 여기서 고칠 수는 없다.
   */
  localOperatorId?: string | null;
  /**
   * 이 기기에 배정된 내 에이전트 id 들(이 에이전트 포함해도 된다). 머지 gh 계정은 기기 전체 값이라(#1265 security n1) 옛 값
   * 옮기기·같은 owner 이어받기를 이 에이전트들의 머지 줄 전부에 한다. 모르면 이 에이전트 줄만.
   */
  deviceAgentIds?: readonly string[];
  /** 그 에이전트의 소유자인 사람만 — 서버 F2 와 같다. */
  canGrant: boolean;
  /** 소유자 또는 admin. */
  canRevoke: boolean;
  disabled?: boolean;
  /** 만든 직후 안내 띠의 [명령 허용 주기](시안 v1 결정 7) — 명령 허용 폼을 연 채로 이 절까지 내려간다. 연 뒤 `onToolAllowOpened`. */
  openToolAllow?: boolean;
  onToolAllowOpened?: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const myId = useActiveStore((s) => s.me?.id);
  const [grants, setGrants] = useState<GrantRow[] | 'loading' | 'error'>('loading');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [reposText, setReposText] = useState('');
  const [expiry, setExpiry] = useState<Expiry>('none');
  // 저장소 칸의 종류(시안 v1 d1) — 폼을 열 때마다 읽기로 돌아온다(최소 권한).
  const [repoKind, setRepoKind] = useState<RepoKind>('read');
  const [revoking, setRevoking] = useState<GrantRow | null>(null);
  // 읽기 → 머지로 올리기(시안 v1 d4) 확인창. 만료 기본값은 그 읽기 줄의 만료 그대로('keep').
  const [upgrading, setUpgrading] = useState<GrantRow | null>(null);
  const [upgradeExpiry, setUpgradeExpiry] = useState<Expiry | 'keep'>('keep');
  // API 호출(P4b): 같은 절에 소제목으로 나눈다(designer v3 ③). 연결 이름은 내 연결 목록에서 찾는다 — 없으면 id 앞부분.
  const [apiGrants, setApiGrants] = useState<GrantRow[]>([]);
  const [connectors, setConnectors] = useState<ApiConnectorView[]>([]);
  const [addKind, setAddKind] = useState<'merge' | 'api' | 'secret' | 'tool'>('api');
  useEffect(() => { if (adding && addKind === 'merge') setRepoKind('read'); }, [adding, addKind]);
  // 명령 허용(`tool.allow`) 줄 — 카드 승인 7일 줄도 같은 목록에 선다(시안 v1 결정 6).
  const [toolGrants, setToolGrants] = useState<GrantRow[]>([]);
  const [keptExpired, setKeptExpired] = useState(0);
  // 안내 띠에서 왔으면 명령 허용 폼을 연다. 내려가기는 폼이 그려진 뒤라 따로 한 번(`scrollToTool`).
  const [scrollToTool, setScrollToTool] = useState(false);
  useEffect(() => {
    if (!openToolAllow || !canGrant) return;
    setAdding(true);
    setAddKind('tool');
    setScrollToTool(true);
    onToolAllowOpened?.();
  }, [openToolAllow, canGrant, onToolAllowOpened]);
  useEffect(() => {
    if (!scrollToTool || !adding || addKind !== 'tool') return;
    setScrollToTool(false);
    document.querySelector<HTMLElement>('[data-testid="agent-tool-allow-add"]')?.scrollIntoView?.({ block: 'center', behavior: 'smooth' });
  }, [scrollToTool, adding, addKind]);
  // 비밀 만들기(서버 102, 스레드 1a08d0cf): scope '' 하나, 소유자만 준다. 기본은 꺼짐이다.
  const [secretGrant, setSecretGrant] = useState<GrantRow | null>(null);
  // 위임 나무(P5 desktop): 나무는 에이전트를 건너가므로 **내 에이전트 전부**의 api.call 줄을 모아 엮는다(서버는 parentGrantId 만 준다).
  const [forest, setForest] = useState<Map<string, ForestNode>>(new Map());
  // API 행 [바꾸기](#1144 designer b): 같은 폼을 지금 grant 로 연다 — 거두고 다시 주지 않아도 된다.
  const [changing, setChanging] = useState<string | null>(null);
  const [revokingNode, setRevokingNode] = useState<{ node: ForestNode; below: boolean } | null>(null);
  // 같은 기기의 내 다른 에이전트들의 머지 줄(소문자 owner/name·owner/*). 읽기 전엔 null — 그동안 옮기기를 미룬다(첫 에이전트로만 옮기지 않게).
  const [deviceScopes, setDeviceScopes] = useState<string[] | null>(null);
  const deviceKey = (deviceAgentIds ?? []).filter((id) => id !== agent.id).join(',');

  const load = useCallback(async () => {
    try {
      const all = await getController().listGrants(agent.id);
      // 표 하나에 두 종류를 섞되 머지(쓰기) 줄을 위로 — 같은 종류 안에서는 서버 순서 그대로(시안 v1 ① 1).
      const mergeRows = all.filter((g) => g.capability === CAP);
      setGrants([...mergeRows, ...all.filter((g) => g.capability === READ_CAP)]);
      setApiGrants(all.filter((g) => g.capability === 'api.call'));
      setToolGrants(all.filter((g) => g.capability === TOOL_CAP));
      setSecretGrant(all.find((g) => g.capability === SECRET_CAP && g.scope === '') ?? null);
      // 소유자가 볼 때만 나무를 엮는다 — 남의 에이전트 grant 목록은 서버가 admin·소유자에게만 준다.
      if (canGrant) {
        const st = useActiveStore.getState();
        const mine = Object.values(st.accounts)
          .filter((a) => a.kind === 'agent' && a.id !== agent.id && a.ownerAccountId != null && a.ownerAccountId === st.me?.id)
          .map((a) => a.id);
        const others = await Promise.all(mine.map((id) => getController().listGrants(id).catch(() => [] as GrantRow[])));
        setForest(buildForest([...all, ...others.flat()]));
        const onDevice = new Set(deviceKey ? deviceKey.split(',') : []);
        setDeviceScopes([...new Set(mine.flatMap((id, i) => (onDevice.has(id) ? others[i]! : [])
          .filter((g) => g.capability === CAP || g.capability === READ_CAP).map((g) => repoOf(g.scope).toLowerCase())))]);
      } else {
        setForest(buildForest(all));
        setDeviceScopes([]);
      }
      // 소유자가 볼 때만 알린다(#1146 security n2) — admin 이 남의 에이전트를 열어도 목록 카드에 그 숫자가 끼지 않게.
      if (canGrant) onCountChange?.(liveMergeCount(mergeRows));
    } catch { setGrants('error'); }
    try { setConnectors(await getController().listConnectors()); } catch { setConnectors([]); }
    // `onCountChange` 는 부모가 매 렌더 새로 만든다 — 의존에 넣으면 렌더마다 다시 읽는다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agent.id, canGrant, deviceKey]);
  useEffect(() => { setGrants('loading'); setKeptExpired(0); void load(); }, [load]);

  const explain = (err: unknown): string => {
    if (err instanceof ApiError) {
      if (err.code === 'tool_rule_needs_expiry') return t('toolAllow.errNeedsExpiry');
      if (err.code === 'tool_rule_expiry_too_long') return t('toolAllow.errTooLong');
      if (err.code === 'bad_scope') return t('agents.grants.errScope');
      if (err.status === 403) return t('agents.grants.errForbidden');
      if (err.status === 400) return t('agents.grants.errScope');
    }
    return t('agents.grants.errFailed', { reason: errorText(err, t) });
  };
  const run = async (fn: () => Promise<void>) => {
    setBusy(true); setError(null);
    try { await fn(); await load(); } catch (e) { setError(explain(e)); } finally { setBusy(false); }
  };

  // 저장소 이름은 **정확한 이름 여러 개**(designer 안) — 쉼표·공백·줄바꿈으로 나눈다. 와일드카드는 조직 전체 `owner/*` 하나뿐이다
  // (소유자 10-09) — `*`·owner 자리의 `*`·`owner/ab*` 는 서버가 거절한다(F1). 모양 판정은 서버와 같은 `repoGrantScope` 다.
  const repos = [...new Set(reposText.split(/[\s,]+/).map((x) => x.trim()).filter(Boolean))];
  const badRepos = repos.filter((r) => repoGrantScope(r) === null);
  const orgRepos = repos.map((r) => repoGrantScope(r)).filter((s): s is string => !!s && isOrgRepoScope(s)).map((s) => orgOf(s)!);
  /** 사람에게 보일 저장소 이름 — 조직 전체면 「owner 조직 전체」. */
  const repoLabel = (scope: string): string => {
    const org = orgOf(scope);
    return org ? t('agents.grants.orgWide', { owner: org }) : repoOf(scope);
  };
  const expiresAt = (): string | null => {
    if (expiry === 'none') return null;
    const days = expiry === '7d' ? 7 : 30;
    return new Date(Date.now() + days * 86_400_000).toISOString();
  };
  const allRepoRows = Array.isArray(grants) ? grants : [];
  const mergeRows = allRepoRows.filter((g) => g.capability === CAP);
  // 이미 머지가 있는 저장소에 읽기를 넣으면 건너뛴다(시안 v1 ② 4) — 쓸데없는 겹친 줄을 만들지 않는다.
  const coveredRepos = repoKind === 'read'
    ? repos.filter((r) => { const sc = repoGrantScope(r); return !!sc && !!coveringMerge(sc, mergeRows); })
    : [];
  const toSend = repos.filter((r) => !coveredRepos.includes(r));
  const submit = () => run(async () => {
    const at = expiresAt();
    for (const r of toSend) {
      const scope = repoGrantScope(r) as string;
      // 읽기에는 `allowAgentCause` 를 싣지 않는다 — 서버도 400 이다(security).
      await getController().putGrant(agent.id, repoKind === 'read'
        ? { capability: READ_CAP, scope, expiresAt: at }
        : { capability: CAP, scope, expiresAt: at });
    }
    setReposText(''); setExpiry('none'); setAdding(false);
  });

  /** 만료된 줄을 그 저장소 그대로 7일 다시 준다(P1). 서버 판정은 [권한 주기] 와 같다(F1·F2) — 같은 PUT 이다. 종류는 그 줄 그대로. */
  const renew = (g: GrantRow) => run(async () => {
    const at = new Date(Date.now() + 7 * 86_400_000).toISOString();
    await getController().putGrant(agent.id, g.capability === READ_CAP
      ? { capability: READ_CAP, scope: g.scope, expiresAt: at }
      : { capability: CAP, scope: g.scope, expiresAt: at, ...(g.allowAgentCause ? { allowAgentCause: true } : {}) });
  });

  /**
   * 읽기 → 머지(시안 v1 d4): **머지 PUT 먼저, 읽기 DELETE 다음**. 거꾸로 하면 중간 실패 때 읽기마저 잃는다. 둘째가 실패하면
   * 겹친 읽기 줄만 남는다(「머지 권한에 들어 있다」 줄로 보인다) — 목록을 다시 읽고 실패를 말한다.
   */
  const upgrade = (g: GrantRow, choice: Expiry | 'keep') => run(async () => {
    const at = choice === 'keep' ? g.expiresAt
      : choice === 'none' ? null
      : new Date(Date.now() + (choice === '7d' ? 7 : 30) * 86_400_000).toISOString();
    await getController().putGrant(agent.id, { capability: CAP, scope: g.scope, expiresAt: at });
    try { await getController().deleteGrant(agent.id, READ_CAP, g.scope); } catch (e) { await load(); throw e; }
  });

  const off = busy || disabled;
  const delegation: DelegationActions = {
    off: !!off,
    canRevoke,
    canDecide: (n) => !!myId && decidableBy(n, myId),
    revoke: (node) => setRevokingNode({ node, below: false }),
    decide: (node, approve) => void run(() => approve ? getController().approveDelegation(node.grant.id) : getController().declineDelegation(node.grant.id)),
  };
  const pending = canGrant && myId ? pendingForRoot(forest, myId) : [];
  const rows = allRepoRows;
  // 비어 있으면 한 줄로 접는다(P1) — 설명 문단·빈 문장 없이 「PR 머지 · 머지 권한 없음 · [+ 권한 주기]」. 읽는 동안도
  // 같은 모양으로 그린다(#1146 designer b) — 권한 없는 에이전트를 열 때마다 절이 펼쳤다 줄어드는 흔들림을 없앤다.
  // API 호출 권한(#1144)이 하나라도 있으면 접지 않는다 — 그 줄들이 이 절에 산다.
  const compact = (grants === 'loading' || (Array.isArray(grants) && rows.length === 0 && apiGrants.length === 0 && toolGrants.length === 0 && !secretGrant)) && !adding;
  const otherDevice = assignedOperatorName
    ? t('agents.grants.ghUser.otherDevice', { host: assignedOperatorName })
    : t('agents.grants.ghUser.otherDeviceNoName');
  // 머지 gh 계정은 줄마다다(스레드 e085b6a7). 이 기기에 배정된 내 에이전트이고 머지 권한 줄이 있을 때만 오퍼레이터를 묻는다 —
  // 다른 기기면 그 기기의 gh 목록을 여기서 볼 수 없으므로 안내만 둔다(시안 §3 F).
  const assigned = canGrant && hasOperatorLocalSurface() && !!agent.assignment?.operatorId;
  const onThisDevice = assigned && !!localOperatorId && agent.assignment!.operatorId === localOperatorId;
  const { state: localMerge, reach: mergeReach, setScope } = useLocalMerge(
    onThisDevice && rows.length > 0 && deviceScopes !== null ? [...new Set(rows.map((g) => repoOf(g.scope).toLowerCase()))] : null,
    deviceScopes ?? [],
  );
  const ghRow = assigned ? (
    onThisDevice
      // 같은 기기 다른 에이전트 줄을 모으는 동안에도 자리를 먼저 잡는다(#1279 designer n1) — 머리 줄이 늦게 튀어나오지 않게.
      ? <MergeDeviceNote state={rows.length > 0 && deviceScopes === null ? 'loading' : localMerge} />
      : <p className="mt-2 text-meta text-fg-subtle" data-testid="merge-gh-user-other">{otherDevice}</p>
  ) : null;

  // 제목은 이웃 FieldGroup(「실행」·「권한」)과 같은 단이다 — 테두리 상자 없이 h3(#1146 designer 수정 1). 작은 회색
  // 제목이면 이름을 고치고 자리를 올려도 다시 놓친다(f1).
  const heading = <h3 className="text-body font-semibold text-fg">{t('agents.grants.heading')}<ImmediateBadge label={t('agents.detail.immediate')} /></h3>;

  if (compact) {
    // 접힌 동안은 gh 계정 줄을 그리지 않는다(#1146 designer c) — [정하기]와 [+ 권한 주기]가 오른쪽 끝에 겹쳐 서지
    // 않게. 첫 권한을 주면 펼쳐지며 그 줄이 처음 보인다. 막는 힘은 래퍼(`no_gh_user`)에 있다.
    return (
      <section data-testid="agent-grants">
        <div className="flex flex-wrap items-baseline gap-2">
          {heading}
          {grants === 'loading'
            ? <span className="text-meta text-fg-subtle" data-testid="agent-grants-loading">{t('agents.grants.loading')}</span>
            : <span className="text-meta text-fg-subtle" data-testid="agent-grants-none">{t('agents.grants.noneShort')}</span>}
          {canGrant && (
            <button
              className="ml-auto rounded-row border border-border px-2 py-0.5 text-meta font-medium text-fg hover:bg-surface-sunken disabled:opacity-50"
              disabled={off || grants === 'loading'}
              onClick={() => setAdding(true)}
            >
              {t('agents.grants.add')}
            </button>
          )}
        </div>
        {!canGrant && canRevoke && <p className="mt-1 text-meta text-fg-subtle">{t('agents.grants.ownerOnly')}</p>}
        {error && <p role="alert" className="mt-2 text-meta text-danger" data-testid="agent-grants-error">{error}</p>}
      </section>
    );
  }

  return (
    <section data-testid="agent-grants">
      {heading}
      <p className="text-meta text-fg-subtle">{t('agents.grants.note')}</p>
      <PendingDelegations pending={pending} accounts={accounts} connectors={connectors} a={delegation} />

      {/* 순서는 시안 v7: 비밀 만들기 → API → 저장소 → 명령. */}
      {secretGrant && (
        <>
          <div className="mt-2 text-meta font-medium text-fg-muted">{t('agents.grants.secretCreateHeading')}</div>
          <ul className="mt-1 space-y-1">
            {/* 소제목이 이미 「비밀 만들기」다 — 줄 첫 칸은 상태를 말한다(designer n1). 모서리는 바로 아래 API 줄과 같은 rounded. */}
            <li className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded border border-border px-2 py-1 text-meta text-fg" data-testid="agent-secret-create-grant">
              <span className="text-fg-muted">{t('agents.grants.secretCreateOn')}</span>
              <span className="text-fg-subtle">
                {t('agents.grants.by', { handle: accounts[secretGrant.grantedBy]?.handle ?? secretGrant.grantedBy, when: new Date(secretGrant.grantedAt).toLocaleDateString(locale) })}
                {' · '}{t('agents.grants.noExpiry')}
              </span>
              {canRevoke && (
                <button className="ml-auto rounded-row border border-border px-2 py-0.5 text-meta text-fg hover:text-danger disabled:opacity-50" disabled={off}
                  onClick={() => setRevoking(secretGrant)}>{t('agents.grants.revoke')}</button>
              )}
            </li>
          </ul>
        </>
      )}
      {apiGrants.length > 0 && (
        <>
          <div className="mt-2 text-meta font-medium text-fg-muted">{t('apiGrant.heading')}</div>
          <ul className="mt-1 space-y-1" data-testid="agent-api-grants">
            {apiGrants.map((g) => {
              const id = g.scope.replace(/^connector:/, '');
              const c = connectors.find((x) => x.id === id);
              const expired = g.expiresAt !== null && Date.parse(g.expiresAt) <= Date.now();
              const noKey = !!c && c.authKind !== 'none' && !c.secretId;
              const dim = expired || !!g.suspendedAt || noKey;
              const write = (g.limits?.methods ?? []).some((m) => m !== 'GET');
              const node = g.id ? forest.get(g.id) : undefined;
              const below = node ? descendantCount(node) : 0;
              return (
                <li key={g.scope} className="space-y-0">
                <div className={`flex flex-wrap items-center gap-x-3 gap-y-1 rounded border border-border px-2 py-1 text-meta ${dim ? 'text-fg-subtle' : 'text-fg'}`} data-testid={`agent-api-grant-${c?.name ?? id.slice(0, 8)}`}>
                  <span className="rounded bg-accent-surface px-1 text-accent-text">API</span>
                  <span className="font-mono font-medium">{c?.name ?? id.slice(0, 8)}</span>
                  <span>{write ? t('apiGrant.rowWrite') : t('apiGrant.rowRead')}</span>
                  {g.limits?.pathPrefix && <span className="font-mono text-fg-subtle">{g.limits.pathPrefix}</span>}
                  {write && g.writeNeedsHumanCause && <span className="text-fg-subtle">{t('apiGrant.rowHumanOnly')}</span>}
                  <span className="text-fg-subtle">
                    {t('agents.grants.by', { handle: accounts[g.grantedBy]?.handle ?? g.grantedBy, when: new Date(g.grantedAt).toLocaleDateString(locale) })}
                    {!(write && g.expiresAt === null) && ' · '}
                    {g.expiresAt === null ? (write ? '' : t('agents.grants.noExpiry')) : expired ? t('agents.grants.expired') : t('agents.grants.expiresOn', { when: new Date(g.expiresAt).toLocaleDateString(locale) })}
                  </span>
                  {/* 무기한 쓰기 — 끝의 회색 「만료 없음」 자리를 경고 면 배지로 바꾼다(소유자가 거둘 대상을 한눈에, designer n1). */}
                  {write && g.expiresAt === null && <span className="rounded bg-warning-surface px-1 text-warning" data-testid="api-grant-write-no-expiry">{t('agents.grants.noExpiry')}</span>}
                  {g.suspendedAt && <span className="rounded bg-warning-surface px-1 text-warning">{t('apiGrant.rowSuspended')}</span>}
                  {noKey && <span className="rounded bg-danger-surface px-1 text-danger">{t('apiGrant.rowNoKey')}</span>}
                  {canGrant && c && c.ownerAccountId === myId && (
                    <button className="ml-auto rounded border border-border px-2 py-0.5 text-meta text-fg hover:bg-surface-sunken disabled:opacity-50" disabled={off}
                      data-testid={`api-grant-change-${c.name}`} aria-expanded={changing === g.scope}
                      onClick={() => setChanging(changing === g.scope ? null : g.scope)}>{t('apiGrant.edit')}</button>
                  )}
                  {canRevoke && (
                    <button className={`${canGrant && c && c.ownerAccountId === myId ? '' : 'ml-auto '}rounded border border-border px-2 py-0.5 text-meta text-fg hover:text-danger disabled:opacity-50`} disabled={off}
                      aria-label={t('apiGrant.revokeAria', { name: c?.name ?? id.slice(0, 8) })}
                      onClick={() => setRevoking(g)}>{t('agents.grants.revoke')}</button>
                  )}
                  {node?.parent && <span className="basis-full text-fg-subtle" data-testid={`delegation-from-${g.id}`}>{t('apiGrant.from', { handle: accounts[node.parent.agentId]?.handle ?? node.parent.agentId.slice(0, 8) })}</span>}
                  {(g.delegateDepth ?? 0) > 0 && <span className="text-fg-subtle">{t('apiGrant.depthLeft', { n: String(g.delegateDepth) })}</span>}
                  {canRevoke && node && below > 0 && (
                    <button className="rounded border border-border px-2 py-0.5 text-meta text-fg hover:text-danger disabled:opacity-50" disabled={off}
                      data-testid={`delegation-revoke-below-${g.id}`}
                      onClick={() => setRevokingNode({ node, below: true })}>{t('apiGrant.revokeBelow')}</button>
                  )}
                </div>
                {changing === g.scope && c && (
                  <ApiGrantForm allowWriteNoExpiry editMode delegatedCount={below} agentId={agent.id} connectors={[c]} existing={g} onCancel={() => setChanging(null)} onDone={async () => { setChanging(null); await load(); }} />
                )}
                {node && <DelegationChildren node={node} accounts={accounts} a={delegation} />}
                </li>
              );
            })}
          </ul>
        </>
      )}
      {/* 「저장소」 소제목은 다른 묶음이 함께 설 때만 단다 — 하나뿐이면 절 제목이 이미 그 말이다. */}
      {(secretGrant || apiGrants.length > 0 || toolGrants.length > 0) && <div className="mt-2 text-meta font-medium text-fg-muted">{t('apiGrant.mergeHeading')}</div>}
      {/* 머지 gh 계정(P2) — 소유자인 사람에게만, 이 기기에서 도는 에이전트에만. */}
      {ghRow}

      {grants === 'loading' && <p className="mt-2 text-meta text-fg-muted">{t('agents.grants.loading')}</p>}
      {grants === 'error' && <p role="alert" className="mt-2 text-meta text-danger">{t('agents.grants.listFailed')}</p>}
      {Array.isArray(grants) && rows.length === 0 && <p className="mt-2 text-meta text-fg-subtle" data-testid="agent-grants-none">{t('agents.grants.none')}</p>}

      {rows.length > 0 && (
        // 머지 grant 는 **표**다(설정 폭 시안 v1, designer #1263) — 저장소·준 사람·만료가 줄마다 같은 자리에 서야
        // 여러 줄을 훑어 비교할 수 있다. 칸이 좁으면 표가 가로로 넘치지 않게 겉을 스크롤 상자로 싼다.
        <div className="mt-2 overflow-x-auto rounded-row border border-border">
        <table className="w-full text-left text-meta" data-testid="agent-grants-list">
          <thead className="bg-surface-sunken text-fg-muted">
            <tr>
              <th scope="col" className="px-2 py-1 font-medium">{t('agents.grants.col.repo')}</th>
              <th scope="col" className="px-2 py-1 font-medium">{t('agents.grants.col.by')}</th>
              <th scope="col" className="px-2 py-1 font-medium">{t('agents.grants.col.expiry')}</th>
              <th scope="col" className="px-2 py-1"><span className="sr-only">{t('agents.grants.col.actions')}</span></th>
            </tr>
          </thead>
          <tbody className="divide-y divide-border">
          {rows.map((g) => {
            const repo = repoOf(g.scope);
            const read = g.capability === READ_CAP;
            const expired = g.expiresAt !== null && Date.parse(g.expiresAt) <= Date.now();
            // 읽기 줄이 살아 있는 머지(같은 저장소·조직 전체)에 덮이면 그 사실을 적는다(시안 v1 ① 4).
            const covered = read ? coveringMerge(g.scope, mergeRows) : undefined;
            // #1255 security n2: 서버는 정확한 이름과 조직 grant 가 겹치면 **넓게 허락하는 쪽**(allow_agent_cause)을 쓴다. 이 줄은 꺼져
            // 있어도 살아 있는 조직 grant 가 켜져 있으면 실제로는 에이전트가 띄운 턴에서도 머지된다 — 그 사실을 이 줄에 적는다.
            const coveringOrg = !read && !g.allowAgentCause && !orgOf(g.scope)
              ? mergeRows.find((o) => orgOf(o.scope) !== null && o.allowAgentCause && repo.startsWith(`${orgOf(o.scope)}/`)
                && (o.expiresAt === null || Date.parse(o.expiresAt) > Date.now()))
              : undefined;
            return (
              // 만료된 줄은 통째로 한 단 낮춘다(지난 nit n4) — 살아 있는 줄과 같은 무게로 보이지 않게. [거두기]는 정리용으로 둔다.
              <tr key={`${g.capability} ${g.scope}`} className={`align-top ${expired ? 'text-fg-subtle' : 'text-fg'}`} data-testid={read ? `agent-grant-read-${repo}` : `agent-grant-${repo}`} data-kind={read ? 'read' : 'merge'} data-expired={expired || undefined}>
                <td className="px-2 py-1">
                  {/* 종류 칩(시안 v1 d3) — 머지는 쓰기 권한이라 경고색 칩, 읽기는 테두리만 있는 회색 칩. 만료 줄의 칩은 한 단 흐리게. */}
                  {read
                    ? <span className={`mr-2 inline-flex whitespace-nowrap rounded-row border border-border px-1 text-fg-muted ${expired ? 'opacity-70' : ''}`} data-testid={`agent-grant-chip-read-${repo}`}>{t('agents.grants.read')}</span>
                    : <span className={`mr-2 inline-flex whitespace-nowrap rounded-row border border-warning-border bg-warning-surface px-1 font-semibold text-warning ${expired ? 'opacity-70' : ''}`} data-testid={`agent-grant-chip-merge-${repo}`}>{t('agents.grants.merge')}</span>}
                  <span className="font-mono">{repo}</span>
                  {orgOf(g.scope) && (
                    <span className="ml-2 rounded-row border border-warning-border bg-warning-surface px-1 text-warning" data-testid={`agent-grant-org-${orgOf(g.scope)}`}>
                      {t('agents.grants.orgWideBadge')}
                    </span>
                  )}
                  {/* 계정 칸은 읽기 줄에도 — 읽기도 그 기기의 같은 계정 줄을 쓴다(시안 v1 ① 5). 덮인 읽기 줄은 머지 줄의 칸을 따른다. */}
                  {localMerge !== null && typeof localMerge === 'object' && !covered && (
                    <span className="ml-2 inline-flex flex-wrap items-center gap-x-2">
                      <MergeAccountCell scope={repo.toLowerCase()} repoLabel={repoLabel(g.scope)} state={localMerge} reach={mergeReach[repo.toLowerCase()]} setScope={setScope} disabled={off} />
                    </span>
                  )}
                  {covered && <div className="text-fg-subtle" data-testid={`agent-grant-read-covered-${repo}`}>{t('agents.grants.readCoveredByMerge')}</div>}
                </td>
                <td className="px-2 py-1 text-fg-subtle">
                  {t('agents.grants.by', { handle: accounts[g.grantedBy]?.handle ?? g.grantedBy, when: new Date(g.grantedAt).toLocaleDateString(locale) })}
                </td>
                <td className="px-2 py-1 text-fg-subtle">
                  {g.expiresAt === null
                    ? t('agents.grants.noExpiry')
                    : expired ? t('agents.grants.expired') : t('agents.grants.expiresOn', { when: new Date(g.expiresAt).toLocaleDateString(locale) })}
                  {/* 「에이전트가 띄운 턴에서도」는 머지 조건이다 — 읽기 줄에는 절대 그리지 않는다(시안 v1 ① 2). */}
                  {!read && g.allowAgentCause ? ` · ${t('agents.grants.agentCause')}` : ''}
                  {coveringOrg && <span data-testid={`agent-grant-cause-via-org-${repo}`}>{` · ${t('agents.grants.agentCauseViaOrg', { owner: orgOf(coveringOrg.scope)! })}`}</span>}
                </td>
                <td className="px-2 py-1">
                  <span className="flex justify-end gap-2">
                {expired && canGrant && (
                  <button
                    className="rounded-row border border-border px-2 py-0.5 text-meta text-fg hover:bg-surface-sunken disabled:opacity-50"
                    disabled={off}
                    aria-label={read ? t('agents.grants.renewReadAria', { repo: repoLabel(g.scope) }) : t('agents.grants.renewAria', { repo: repoLabel(g.scope) })}
                    onClick={() => void renew(g)}
                  >
                    {t('agents.grants.renew7d')}
                  </button>
                )}
                {/* [머지로 올리기]는 살아 있고 머지에 덮이지 않은 읽기 줄에만 — 만료 줄에서 곧장 권한을 키우는 길을 두지 않는다(시안 v1 ③ 4). */}
                {read && !expired && !covered && canGrant && (
                  <button
                    className="whitespace-nowrap rounded-row border border-border px-2 py-0.5 text-meta text-fg hover:bg-surface-sunken disabled:opacity-50"
                    disabled={off}
                    aria-label={t('agents.grants.upgradeAria', { repo: repoLabel(g.scope) })}
                    data-testid={`agent-grant-upgrade-${repo}`}
                    onClick={() => { setUpgradeExpiry(g.expiresAt === null ? 'none' : 'keep'); setUpgrading(g); }}
                  >
                    {t('agents.grants.upgrade')}
                  </button>
                )}
                {canRevoke && (
                  <button
                    className="rounded-row border border-border px-2 py-0.5 text-meta text-fg hover:text-danger disabled:opacity-50"
                    disabled={off}
                    aria-label={read ? t('agents.grants.revokeReadAria', { repo: repoLabel(g.scope) }) : t('agents.grants.revokeAria', { repo: repoLabel(g.scope) })}
                    onClick={() => setRevoking(g)}
                  >
                    {t('agents.grants.revoke')}
                  </button>
                )}
                  </span>
                </td>
              </tr>
            );
          })}
          </tbody>
        </table>
        </div>
      )}

      {toolGrants.length > 0 && (
        <>
          <div className="mt-2 text-meta font-medium text-fg-muted">{t('toolAllow.heading')}</div>
          <ToolAllowRows rows={toolGrants} canGrant={canGrant} canRevoke={canRevoke} off={!!off}
            onRenew={(g) => void run(async () => { await renewToolAllow(agent.id, g); setKeptExpired(0); })} onRevoke={setRevoking}
            kept={keptExpired}
            onClear={() => void run(async () => { setKeptExpired(0); setKeptExpired(await clearExpiredToolAllows(agent.id)); })} />
        </>
      )}

      {canGrant && !adding && (
        <button
          className="mt-2 rounded-row border border-border px-2 py-1 text-meta font-medium text-fg hover:bg-surface-sunken disabled:opacity-50"
          disabled={off || grants === 'loading'}
          onClick={() => setAdding(true)}
        >
          {t('agents.grants.add')}
        </button>
      )}
      {!canGrant && canRevoke && <p className="mt-2 text-meta text-fg-subtle">{t('agents.grants.ownerOnly')}</p>}

      {canGrant && adding && (
        <Segmented label={t('apiGrant.kind')} showLabel={false} className="mt-2" value={addKind} onChange={setAddKind}
          options={[
            { value: 'api' as const, label: t('apiGrant.kindApi') },
            { value: 'merge' as const, label: t('apiGrant.kindMerge') },
            // 비밀 만들기는 이미 주었으면 고를 칸에서 뺀다(한 줄뿐이다).
            ...(secretGrant ? [] : [{ value: 'secret' as const, label: t('apiGrant.kindSecret') }]),
            { value: 'tool' as const, label: t('apiGrant.kindTool') },
          ]} />
      )}
      {canGrant && adding && addKind === 'tool' && (
        <ToolAllowForm agent={agent} off={!!off} run={run} onCancel={() => setAdding(false)} />
      )}
      {canGrant && adding && addKind === 'api' && (
        (() => {
          const mine = connectors.filter((c) => c.ownerAccountId === myId);
          const free = mine.filter((c) => !apiGrants.some((g) => g.scope === `connector:${c.id}`));
          // 내 연결이 모두 이미 권한을 가졌으면 「연결이 없다」가 아니라 그 사실을 말한다(designer a).
          return mine.length > 0 && free.length === 0
            ? <p className="mt-2 text-meta text-fg-subtle" data-testid="api-grant-all-granted">{t('apiGrant.allGranted')}</p>
            : <ApiGrantForm allowWriteNoExpiry agentId={agent.id} connectors={free} onCancel={() => setAdding(false)} onDone={async () => { setAdding(false); await load(); }} />;
        })()
      )}
      {canGrant && adding && addKind === 'secret' && !secretGrant && (
        <div className="mt-2 rounded-row border border-border bg-surface-sunken p-2" data-testid="agent-secret-create-add">
          <p className="text-meta text-fg">{t('agents.grants.secretCreateNote')}</p>
          <div className="mt-2 flex gap-2">
            <button
              className="rounded-row border border-border bg-fg px-2 py-1 text-meta font-medium text-surface disabled:opacity-50"
              disabled={off}
              onClick={() => void run(async () => {
                await getController().putGrant(agent.id, { capability: SECRET_CAP, scope: '', expiresAt: null });
                setAdding(false);
              })}
            >
              {t('agents.grants.secretCreateConfirm')}
            </button>
            <button className="rounded-row border border-border px-2 py-1 text-meta text-fg hover:bg-surface disabled:opacity-50" disabled={off} onClick={() => setAdding(false)}>
              {t('agents.grants.cancel')}
            </button>
          </div>
        </div>
      )}
      {canGrant && adding && addKind === 'merge' && (
        <div className="mt-2 rounded-row border border-border bg-surface-sunken p-2" data-testid="agent-grants-add" data-repo-kind={repoKind}>
          {/* 무엇을 허락할까(시안 v1 d1) — 기본 읽기. 머지를 고르면 쓰기 권한이라는 한 줄을 경고색으로. */}
          <fieldset className="text-meta text-fg" disabled={off}>
            <legend className="font-medium text-fg-muted">{t('agents.grants.kind.label')}</legend>
            {(['read', 'merge'] as const).map((k) => {
              const on = repoKind === k;
              const box = on
                ? (k === 'merge' ? 'border-warning-border bg-warning-surface' : 'border-state-active bg-surface')
                : 'border-border bg-surface';
              return (
                <label key={k} className={`mt-1.5 flex items-start gap-2 rounded-row border px-2 py-1.5 ${box}`} data-testid={`agent-grants-kind-${k}`}>
                  <input type="radio" name={`repo-kind-${agent.id}`} className="app-radio mt-0.5"
                    checked={on} onChange={() => setRepoKind(k)} aria-label={k === 'read' ? t('agents.grants.kind.read') : t('agents.grants.kind.merge')} />
                  <span>
                    <span className="font-semibold">{k === 'read' ? t('agents.grants.kind.read') : t('agents.grants.kind.merge')}</span>
                    {' '}<span className="text-fg-subtle">{k === 'read' ? t('agents.grants.kind.readDesc') : t('agents.grants.kind.mergeDesc')}</span>
                    {k === 'read' && <span className="block text-fg-subtle">{t('agents.grants.kind.readNot')}</span>}
                    {k === 'merge' && on && <span className="block text-warning" data-testid="agent-grants-kind-merge-warn">{t('agents.grants.kind.mergeWarn')}</span>}
                  </span>
                </label>
              );
            })}
          </fieldset>
          <label className="mt-2 flex flex-col gap-1 text-meta text-fg">
            {t('agents.grants.repos')}
            <textarea
              aria-label={t('agents.grants.repos')}
              className="min-h-[3rem] rounded-row border border-border bg-surface px-2 py-1 font-mono text-meta text-fg"
              placeholder={t('agents.grants.reposPlaceholder')}
              disabled={off}
              value={reposText}
              onChange={(e) => setReposText(e.target.value)}
            />
          </label>
          {badRepos.length > 0 && <p className="mt-1 text-meta text-danger">{t('agents.grants.errScope')}: {badRepos.join(', ')}</p>}
          {orgRepos.length > 0 && (
            <p className="mt-1 text-meta text-warning" data-testid="agent-grants-org-warning">
              {repoKind === 'read'
                ? t('agents.grants.orgWideWarningRead', { owners: orgRepos.join(', ') })
                : t('agents.grants.orgWideWarning', { owners: orgRepos.join(', ') })}
            </p>
          )}
          {coveredRepos.map((r) => (
            <p key={r} className="mt-1 text-meta text-fg-subtle" data-testid="agent-grants-read-covered">
              {t('agents.grants.readAlreadyMerge', { repo: repoOf(repoGrantScope(r) as string) })}
            </p>
          ))}
          <label className="mt-2 flex items-center gap-2 text-meta text-fg">
            {t('agents.grants.expiry')}
            <select
              aria-label={t('agents.grants.expiry')}
              className="app-select rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg"
              disabled={off}
              value={expiry}
              onChange={(e) => setExpiry(e.target.value as Expiry)}
            >
              <option value="none">{t('agents.grants.expiryNone')}</option>
              <option value="7d">{t('agents.grants.expiry7d')}</option>
              <option value="30d">{t('agents.grants.expiry30d')}</option>
            </select>
          </label>
          <div className="mt-2 flex gap-2">
            <button
              className="rounded-row border border-border bg-fg px-2 py-1 text-meta font-medium text-surface disabled:opacity-50"
              disabled={off || toSend.length === 0 || badRepos.length > 0}
              onClick={() => void submit()}
            >
              {repoKind === 'read' ? t('agents.grants.confirmAddRead') : t('agents.grants.confirmAddMerge')}
            </button>
            <button
              className="rounded-row border border-border px-2 py-1 text-meta text-fg hover:bg-surface disabled:opacity-50"
              disabled={off}
              onClick={() => { setAdding(false); setReposText(''); }}
            >
              {t('agents.grants.cancel')}
            </button>
          </div>
        </div>
      )}

      {error && <p role="alert" className="mt-2 text-meta text-danger" data-testid="agent-grants-error">{error}</p>}

      {revokingNode && (() => {
        const { node, below } = revokingNode;
        const n = descendantCount(node);
        const handle = accounts[node.agentId]?.handle ?? node.agentId.slice(0, 8);
        return (
          <ConfirmDialog
            title={below ? t('apiGrant.revokeBelowTitle', { n: String(n) }) : t('apiGrant.revokeChildTitle', { handle })}
            detail={below ? t('apiGrant.revokeBelowDetail', { handle }) : t('apiGrant.revokeChildDetail', { handle, n: String(n) })}
            confirmLabel={t('agents.grants.revoke')}
            cancelLabel={t('agents.grants.cancel')}
            danger
            busy={busy}
            onCancel={() => setRevokingNode(null)}
            onConfirm={() => {
              setRevokingNode(null);
              // 아래 줄은 FK cascade 로 함께 지워진다 — [이 아래 전부]는 바로 아래 줄들만 지우면 된다. 이 줄 자신은 남긴다.
              const targets = below ? node.children : [node];
              void run(async () => { for (const c of targets) await getController().deleteGrant(c.agentId, 'api.call', c.grant.scope); });
            }}
          />
        );
      })()}
      {revoking && (
        <ConfirmDialog
          title={revoking.capability === SECRET_CAP
            ? t('agents.grants.secretCreateRevokeTitle', { handle: agent.handle })
            : revoking.capability === TOOL_CAP
            ? revoking.hidden ? t('toolAllow.revokeHiddenTitle') : t('toolAllow.revokeTitle', { rule: revoking.scope.replace(/^tool:[^:]+:/, '') })
            : revoking.capability === 'api.call'
            ? t('apiGrant.revokeTitle', { name: connectors.find((c) => `connector:${c.id}` === revoking.scope)?.name ?? '' })
            : revoking.capability === READ_CAP
            ? t('agents.grants.revokeReadTitle', { repo: repoLabel(revoking.scope) })
            : t('agents.grants.revokeTitle', { repo: repoLabel(revoking.scope) })}
          detailKind={revoking.repoPath ? 'note' : 'preview'}
          detail={revoking.capability === SECRET_CAP
            ? t('agents.grants.secretCreateRevokeDetail')
            : revoking.capability === TOOL_CAP
            ? <ToolRevokeDetail g={revoking} rows={toolGrants} handle={agent.handle} />
            : revoking.capability === 'api.call'
            ? t('apiGrant.revokeDetail', { handle: agent.handle })
            : revoking.capability === READ_CAP
            ? t('agents.grants.revokeReadDetail', { handle: agent.handle })
            // 머지에 읽기가 딸려 있었다 — 감시까지 끊긴다는 것을 모르고 거두지 않게 꼬리를 단다(시안 v1 ③ 3).
            : `${orgOf(revoking.scope)
              // #1255 designer n1: 조직 grant 를 거둬도 같은 조직에 정확한 이름으로 따로 준 권한은 남는다 — 「조직 전체 머지가 막힌다」고 하지 않는다.
              ? t('agents.grants.revokeDetailOrg', { handle: agent.handle, owner: orgOf(revoking.scope)! })
              : t('agents.grants.revokeDetail', { handle: agent.handle, repo: repoLabel(revoking.scope) })} ${t('agents.grants.revokeMergeReadTail')}`}
          confirmLabel={t('agents.grants.revoke')}
          cancelLabel={t('agents.grants.cancel')}
          danger
          busy={busy}
          onCancel={() => setRevoking(null)}
          onConfirm={() => {
            const g = revoking;
            setRevoking(null);
            void run(async () => {
              if (g.capability === TOOL_CAP) await revokeToolAllow(agent.id, g, toolGrants);
              else if (g.id && (g.hidden || g.principal)) await getController().deleteGrantById(agent.id, g.id);
              else await getController().deleteGrant(agent.id, g.capability, g.scope);
              // 만료된 줄이 바뀌었으니 「N개는 남겼다」의 수는 이제 틀리다(다시 주기도 같다).
              if (g.capability === TOOL_CAP) setKeptExpired(0);
            });
          }}
        />
      )}
      {upgrading && (
        <ConfirmDialog
          title={t('agents.grants.upgradeTitle', { repo: repoLabel(upgrading.scope) })}
          detailKind="note"
          detail={(
            <span className="flex flex-col gap-2">
              <span>{t('agents.grants.upgradeDetail', { handle: agent.handle })}</span>
              <label className="flex items-center gap-2 text-fg">
                {t('agents.grants.expiry')}
                <select
                  aria-label={t('agents.grants.expiry')}
                  data-testid="agent-grant-upgrade-expiry"
                  className="app-select rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg"
                  value={upgradeExpiry}
                  onChange={(e) => setUpgradeExpiry(e.target.value as Expiry | 'keep')}
                >
                  {/* 읽기 7일을 올렸는데 머지가 무기한이 되면 안 된다 — 기본은 그 읽기 줄의 만료 그대로(시안 v1 ③ 2). */}
                  {upgrading.expiresAt !== null && (
                    <option value="keep">{t('agents.grants.upgradeKeepExpiry', { when: new Date(upgrading.expiresAt).toLocaleDateString(locale) })}</option>
                  )}
                  <option value="none">{t('agents.grants.expiryNone')}</option>
                  <option value="7d">{t('agents.grants.expiry7d')}</option>
                  <option value="30d">{t('agents.grants.expiry30d')}</option>
                </select>
              </label>
            </span>
          )}
          confirmLabel={t('agents.grants.confirmAddMerge')}
          cancelLabel={t('agents.grants.cancel')}
          busy={busy}
          onCancel={() => setUpgrading(null)}
          onConfirm={() => {
            const g = upgrading;
            setUpgrading(null);
            void upgrade(g, upgradeExpiry);
          }}
        />
      )}
    </section>
  );
}
