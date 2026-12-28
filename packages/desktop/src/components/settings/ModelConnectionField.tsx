/**
 * API 키 연결(이 기기 설정)의 공용 조각 — 주소 검사·상태 칸·만들기 화면의 [계정 풀 | API 키].
 *
 * - 상세 화면의 「모델 연결」 입력 칸은 s363 R6 에서 걷었다: API 키는 자격 목록의 키 줄로 쓰고, 이 기기에 남은 옛 설정은
 *   `ExecLaneMoveBand` 가 목록으로 옮긴다. 여기 남은 것은 만들기 화면의 고르개와 「적용 상태」 칸이다.
 * - 키 값은 이 화면에 없다. 비밀의 **이름**만 고른다.
 */
import { useNames } from './accountNames';
import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { harnessHasAccountPool, type AgentHarness } from '@harkroom/shared';
import { normalizeProviderBaseUrl, PROVIDER_SECRET_NAME, type ProviderLaneConfig } from '@harkroom/shared/providerLane';
import { useLocale, useT } from '../../i18n/useT';
import type { ProviderLaneState } from '../../lib/useProviderLane';
import { laneCodeText } from '../../lib/laneCodes';
import { Segmented } from './primitives';

/** API 키 연결을 쓸 수 있는 하네스(러너 `PROVIDER_LANE_ENV_KEYS` 와 같은 목록). */
export const LANE_HARNESSES: readonly string[] = ['claude-code', 'opencode', 'codex', 'omp', 'kilo', 'pi'];
/**
 * 계정 풀이 없어 API 키로만 도는 하네스(omp — 사람 홈에 로그인·제공자가 없으면 돌 모델이 없다, designer #1540 c1·4).
 * [계정 풀]을 누르면 빈자리 대신 그렇다고 한 줄을 쓰고, 저장된 연결이 없으면 처음부터 [API 키]로 연다.
 */
export const LANE_ONLY_HARNESSES: readonly string[] = ['omp'];

type LaneBaseUrlLabel = 'agents.lane.baseUrl' | 'agents.lane.baseUrl.responses' | 'agents.lane.baseUrl.chat';
/**
 * 주소 칸 이름 — 하네스가 gateway 를 부르는 꼴을 적는다(designer n4 A). claude-code·opencode 는 Anthropic 꼴(`/v1/messages`),
 * codex 는 OpenAI Responses 꼴(`/v1/responses`), omp·pi 는 OpenAI chat-completions 꼴이다. 표에 없으면(kilo 포함) Anthropic 이름이다.
 */
const LANE_BASE_URL_LABEL: Readonly<Record<string, LaneBaseUrlLabel>> = {
  codex: 'agents.lane.baseUrl.responses',
  omp: 'agents.lane.baseUrl.chat',
  pi: 'agents.lane.baseUrl.chat',
};
export function laneBaseUrlLabel(harness: string): LaneBaseUrlLabel {
  return LANE_BASE_URL_LABEL[harness] ?? 'agents.lane.baseUrl';
}

/**
 * 계정 풀이 있는 하네스인가(claude-code 만, `harnessHasAccountPool`). 없으면 왼쪽 탭은 「이 맥 로그인」이고, 끄기·적용 대기 문장도
 * 「계정 풀로」 대신 그 맥의 로그인으로 돈다고 쓴다(designer C 시안 3·D1) — 풀 칸이 비어 무엇으로 도는지 말이 없던 자리다.
 */
export function laneHasPool(harness: string): boolean {
  return harnessHasAccountPool(harness as AgentHarness);
}
/**
 * 예전에 opencode lane 모델 칸에 붙이던 머리(러너 `PROVIDER_LANE_OPENCODE_PROVIDER`). 이제 모델 칸에는 gateway 가 받는 이름을 그대로 적고,
 * 머리는 러너가 opencode 를 띄울 때만 안에서 붙인다(2026-10-24). 남은 옛 값은 이 함수로 원문으로 되돌린다.
 */
export const LEGACY_LANE_MODEL_PREFIX = 'harkroom-lane/';

/** 모델 칸 값에 옛 머리가 붙어 있으면 뗀 원문 — 붙어 있지 않으면 null(고칠 것 없음). */
export function laneModelRaw(model: string | null): string | null {
  const m = model?.trim() ?? '';
  return m.startsWith(LEGACY_LANE_MODEL_PREFIX) && m.length > LEGACY_LANE_MODEL_PREFIX.length ? m.slice(LEGACY_LANE_MODEL_PREFIX.length) : null;
}

type UrlProblem = 'badScheme' | 'badParts' | null;
/** 화면이 말할 까닭을 가른다. 판정 자체는 shared `normalizeProviderBaseUrl` 이 한다(오퍼레이터가 다시 잰다). */
/** 하네스 이름 목록 — ko 는 「·」, 그 밖은 그 언어의 「A, B and C」(designer #1541 n3). */
export function harnessList(names: readonly string[], locale: string): string {
  if (locale === 'ko') return names.join('·');
  return new Intl.ListFormat(locale, { type: 'conjunction' }).format(names);
}

export function urlProblem(raw: string): UrlProblem {
  if (!raw.trim() || normalizeProviderBaseUrl(raw)) return null;
  try {
    const u = new URL(raw.trim());
    if (u.username || u.password || u.search || u.hash) return 'badParts';
  } catch { /* 아래 */ }
  return 'badScheme';
}

/** 대기가 이만큼 길면 「러너가 다시 뜨지 않았다」로 바꾼다(designer n14). 보통은 10초 안에 다시 뜬다(실물 3차). */
export const LANE_PENDING_STUCK_MS = 3 * 60_000;

/**
 * 실행 탭 곁 칸 — 이 API 키 연결의 상태. 맨 위 한 칸을 「적용 대기」와 「마지막 턴」이 **번갈아** 쓴다 — 대기 상자가 사라질 때
 * 아래 줄들이 위로 튀지 않게(designer n18).
 */
export function ModelConnectionStatus({ lane, harness, now, onRestart }: {
  lane: ProviderLaneState;
  /** 이 에이전트의 하네스 — 판 문장에 그 하네스의 판만 싣는다(designer n1). 모르면 모두. */
  harness?: string;
  /** 시험이 시각을 고정한다. */
  now?: number;
  /** [재시작] — 대기가 오래가면 보인다(n14). 없으면 버튼을 그리지 않는다. */
  onRestart?: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const status = lane.status;
  const time = useMemo(() => (status ? new Date(status.at).toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit', hour12: false }) : ''), [status, locale]);
  // 3분이 되는 순간 스스로 다시 그린다(designer n20) — 다른 렌더(5초 다시 읽기)에 기대면 그 읽기가 같은 참조를 돌려줄 때
  // [재시작]이 끝내 안 뜬다. 시험은 `now` 로 시각을 고정한다.
  const [, setTick] = useState(0);
  useEffect(() => {
    if (!lane.pending || lane.pendingSince === null || now !== undefined) return;
    const left = lane.pendingSince + LANE_PENDING_STUCK_MS - Date.now();
    if (left <= 0) return;
    const id = window.setTimeout(() => setTick((n) => n + 1), left + 50);
    return () => window.clearTimeout(id);
  }, [lane.pending, lane.pendingSince, now]);
  if (!lane.lane && !lane.pending) return null;
  const nowMs = now ?? Date.now();
  const stuck = lane.pending && lane.pendingSince !== null && nowMs - lane.pendingSince >= LANE_PENDING_STUCK_MS;
  const slot = (() => {
    if (lane.pending) {
      return (
        <div className="rounded-row bg-warning-surface px-3 py-2 text-meta text-warning" data-testid="lane-pending" role="status">
          {/* 끈 직후면 방향(계정 풀로 돌아감)을 밝힌다(designer s2). 오래가면 다시 뜨지 않은 것이다(n14). */}
          {stuck ? t('agents.lane.pendingStuck') : t(lane.lane ? 'agents.lane.pending' : harness && !laneHasPool(harness) && !LANE_ONLY_HARNESSES.includes(harness) ? 'agents.lane.pendingOffLocal' : 'agents.lane.pendingOff')}
          {stuck && onRestart && <>{' '}<button type="button" className="underline" data-testid="lane-pending-restart" onClick={onRestart}>{t('agents.lane.restart')}</button></>}
        </div>
      );
    }
    // 다른 상태와 같은 면(designer s2) — 면 없이 여백만 주면 이 줄만 들여 쓴 것처럼 보인다. n16 회색 줄과 같은 「아직 되지 않음」 무게다.
    if (status === null) return <div className="rounded-row bg-surface-sunken px-3 py-2 text-meta text-fg-subtle" data-testid="lane-status-none">{t('agents.lane.lastNone')}</div>;
    if (!status.ok) {
      return (
        <div className="rounded-row bg-danger-surface px-3 py-2 text-meta text-danger" data-testid="lane-status-fail">
          ✕ {t('agents.lane.lastFail', { time, reason: laneCodeText(t, status.code, harness) })} <span className="font-mono">{status.code ?? 'unknown'}</span>
        </div>
      );
    }
    // 키는 받았는데 그 턴은 API 오류로 끝났다 — 초록으로 그리면 「됐다」로 읽힌다(n16).
    if (status.apiFailed) {
      return <div className="rounded-row bg-surface-sunken px-3 py-2 text-meta text-fg-muted" data-testid="lane-status-apifail">{t('agents.lane.lastApiFailed', { time })}</div>;
    }
    return <div className="rounded-row bg-success-surface px-3 py-2 text-meta text-success" data-testid="lane-status-ok">✓ {t('agents.lane.lastOk', { time })}</div>;
  })();
  return (
    <section className="flex flex-col gap-2" data-testid="lane-status">
      {/* 끈 직후에는 「이 API 키 연결」이 아니다 — 「적용 상태」(n15). */}
      <h3 className="text-meta font-medium text-fg-muted">{t(lane.lane ? 'agents.lane.statusTitle' : 'agents.lane.statusTitleOff')}</h3>
      {slot}
      {lane.lane && <>
        <span className="text-meta text-fg-subtle">{t('agents.lane.statusScope')}</span>
        {/* 풀이 처음부터 없는 하네스엔 군말이다(designer C n1). 하네스를 모르면 지금처럼 쓴다. */}
        {(!harness || laneHasPool(harness)) && <span className="text-meta text-fg-subtle">{t('agents.lane.noPool')}</span>}
        <span className="text-meta text-fg-subtle">{t('agents.lane.terminalBlocked')}</span>
        <span className="text-meta text-fg-subtle">{t('agents.lane.moveNote')}</span>
      </>}
    </section>
  );
}

/** 만들기 화면의 API 키 연결 초안(n19). 비밀은 **내 비밀** 하나를 id 로 고른다 — 만들기가 그 비밀을 새 에이전트에게 준다. */
export interface CreateLaneDraft { mode: 'pool' | 'apiKey'; url: string; secretId: string }
/** 만들기 고르개의 한 줄 — 이름만 싣는다(값·reveal 은 부르지 않는다, security G2). */
export interface CreateLaneSecret {
  id: string; name: string; expired: boolean;
  /** 지금 값을 정한 에이전트(계정 id) — 그 에이전트가 값을 알고 있으니 주기 전에 말한다(비밀 화면의 `widenWarn` 과 같은 경고). */
  valueSetByAgentId?: string | null;
}

/** 만들 때 쓸 lane — 다 차지 않았으면 null. 만료된 비밀·목록에 없는 비밀은 받지 않는다. */
export function createLaneSelection(d: CreateLaneDraft, secrets: readonly CreateLaneSecret[] | null | undefined): { config: ProviderLaneConfig; secretId: string } | null {
  if (d.mode !== 'apiKey') return null;
  const baseUrl = normalizeProviderBaseUrl(d.url);
  const secret = (secrets ?? []).find((s) => s.id === d.secretId && !s.expired);
  if (!baseUrl || !secret || !PROVIDER_SECRET_NAME.test(secret.name)) return null;
  return { config: { baseUrl, secretName: secret.name }, secretId: secret.id };
}

/**
 * **만들기 화면의 「모델 연결」**(n19, designer 시안 v1). 상세의 [계정 풀 | API 키]와 같은 고르기를 만들 때 한다.
 * [Save]·[Revert]·재시작 안내는 없다 — 하단 [Create agent] 하나가 만들기·설정 저장·띄우기·비밀 주기를 한다(`controller.createAgent`).
 * - 「이 맥에서 돌리기」가 꺼져 있으면 [API key] 를 잠그고 까닭을 쓴다(설정이 이 맥에 산다).
 * - API 키를 못 쓰는 하네스는 숨기지 않고 상세처럼 잠근다(소유자 승인 카드 57c97470).
 * - 비밀은 내 것만 보인다. 고르면 무엇을 누구에게 주는지 상자로 미리 보인다(security G4).
 */
export function CreateModelConnectionField({ harness, runHere, value, onChange, pool, label, secrets, handle }: {
  harness: string;
  /** 「이 맥에서 돌리기」가 켜져 있고 이 맥 오퍼레이터가 있다. */
  runHere: boolean;
  value: CreateLaneDraft;
  onChange(next: CreateLaneDraft): void;
  pool: ReactNode;
  label: string;
  /** 내 비밀(null = 못 읽음, undefined = 읽는 중). */
  secrets: readonly CreateLaneSecret[] | null | undefined;
  /** 이름 칸의 handle(비었으면 「새 에이전트」). */
  handle: string;
}) {
  const t = useT();
  const locale = useLocale();
  const nameOf = useNames();
  const harnessOk = LANE_HARNESSES.includes(harness);
  const laneOnly = LANE_ONLY_HARNESSES.includes(harness);
  const blocked = !harnessOk ? t('agents.lane.harnessOnly', { harnesses: harnessList(LANE_HARNESSES, locale) })
    : !runHere ? t('agents.lane.createNeedsRunHere') : null;
  const mode: 'pool' | 'apiKey' = blocked ? (laneOnly ? 'apiKey' : 'pool') : laneOnly ? 'apiKey' : value.mode;
  const problem = urlProblem(value.url);
  const picked = (secrets ?? []).find((s) => s.id === value.secretId && !s.expired) ?? null;
  const who = handle.trim() ? `@${handle.trim()}` : t('agents.lane.createGiveNewAgent');
  return (
    <div className={label} data-testid="create-model-connection">
      <span>{t('agents.run.modelConnection')} <span className="text-fg-subtle">· {t('agents.run.modelConnection.thisDevice')}</span></span>
      <div className="mt-1">
        <Segmented
          label={t('agents.run.modelConnection')}
          value={mode}
          onChange={(v) => { if (!blocked && !laneOnly) onChange({ ...value, mode: v as 'pool' | 'apiKey' }); }}
          options={[
            { value: 'pool', label: t('agents.run.loginPool') },
            { value: 'apiKey', label: t('agents.run.loginApiKey') },
          ]}
        />
      </div>
      {blocked && <span className="mt-1 block text-meta text-fg-subtle" data-testid="create-lane-blocked">{blocked}</span>}
      {mode === 'pool' && <div className="mt-2">{pool}</div>}
      {mode === 'apiKey' && laneOnly && !blocked && <span className="mt-1 block text-meta text-fg-subtle">{t('agents.lane.noPoolHarness', { harness })}</span>}
      {mode === 'apiKey' && !blocked && (
        <div className="mt-2 flex flex-col gap-3" data-testid="create-lane-form">
          <label className="block">
            {t(laneBaseUrlLabel(harness))}
            <input
              className={`mt-1 block w-full rounded-row border bg-surface px-2 py-1.5 font-mono text-meta text-fg ${problem ? 'border-danger' : 'border-border'}`}
              value={value.url} onChange={(e) => onChange({ ...value, url: e.target.value })} placeholder="https://gateway.example" spellCheck={false}
              aria-invalid={problem !== null} data-testid="create-lane-url"
            />
            <span className={`mt-1 block text-meta ${problem ? 'text-danger' : 'text-fg-subtle'}`}>
              {problem === 'badParts' ? t('agents.lane.badParts') : problem === 'badScheme' ? t('agents.lane.badScheme') : t('agents.lane.baseUrlHint')}
            </span>
          </label>
          <div>
            {t('agents.lane.secret')}
            {secrets === undefined ? (
              <span className="mt-1 block text-meta text-fg-subtle">{t('agents.lane.secretsLoading')}</span>
            ) : secrets === null ? (
              <span className="mt-1 block text-meta text-danger" role="alert">{t('agents.lane.createSecretsFailed')}</span>
            ) : secrets.length === 0 ? (
              <div className="mt-1 rounded-row border border-dashed border-border px-2 py-2 text-meta text-fg-subtle" data-testid="create-lane-no-secrets">
                {/* 링크가 아니라 글이다 — 설정의 다른 칸으로 가면 이 만들기 초안이 사라진다(designer 미확인 a, 확인함). */}
                {t('agents.lane.createNoSecrets')} · {t('agents.lane.createNoSecretsWhere')}
              </div>
            ) : (
              <div className="mt-1 overflow-hidden rounded-row border border-border" role="radiogroup" aria-label={t('agents.lane.secret')} data-testid="create-lane-secrets">
                {/* 상세 `SecretPicker` 와 같은 모양(●/○ 와 고른 줄 테두리, designer n1). */}
                {secrets.map((s) => {
                  const on = value.secretId === s.id;
                  return (
                    <button key={s.id} type="button" role="radio" aria-checked={on} disabled={s.expired}
                      className={`flex w-full items-center justify-between gap-2 border-b border-border px-2 py-1.5 text-left last:border-b-0 disabled:opacity-60 ${on ? 'ring-1 ring-inset ring-border-strong' : 'hover:bg-surface-hover'}`}
                      onClick={() => onChange({ ...value, secretId: s.id })}>
                      <span className="flex min-w-0 items-center gap-2">
                        <span aria-hidden className={on ? 'text-state-active' : 'text-fg-subtle'}>{on ? '●' : '○'}</span>
                        <span className="min-w-0 truncate font-mono text-body">{s.name}</span>
                      </span>
                      <span className={`shrink-0 rounded-full px-2 text-meta ${s.expired ? 'bg-surface-sunken text-fg-muted' : 'bg-info-surface text-info'}`}>
                        {s.expired ? t('agents.lane.createSecretExpired') : t('agents.lane.createSecretYours')}
                      </span>
                    </button>
                  );
                })}
                <div className="px-2 py-1.5 text-meta text-fg-subtle">
                  {t('agents.lane.createOnlyYours')}
                </div>
              </div>
            )}
            {picked && (
              <div className="mt-2 flex gap-2 rounded-row bg-info-surface px-3 py-2 text-meta text-info" data-testid="create-lane-give">
                <span aria-hidden>🔑</span><span>{t('agents.lane.createGive', { who })}</span>
              </div>
            )}
            {picked?.valueSetByAgentId && (
              <p role="alert" className="mt-1 break-keep text-meta text-warning [overflow-wrap:anywhere]" data-testid="create-lane-value-by-agent">{t('agents.lane.createValueByAgent', { name: nameOf(picked.valueSetByAgentId) })}</p>
            )}
            <span className="mt-1 block text-meta text-fg-subtle">{t('agents.lane.secretNote')}</span>
          </div>
          <div className="flex gap-2 rounded-row bg-surface-sunken px-3 py-2 text-meta text-fg-subtle">
            <span aria-hidden>🔒</span><span>{t('agents.lane.desktopOnly')}</span>
          </div>
          <span className="text-meta text-fg-subtle">{t('agents.lane.stdioHint')}</span>
        </div>
      )}
    </div>
  );
}

/** 만들기의 API 키 연결 단계 중 하나라도 실패했나(n19). */
export function createLaneFailed(r: { saved: string; given: string; running: string }): boolean {
  return r.saved === 'fail' || r.given === 'fail' || r.running === 'fail';
}

/**
 * 만들기 중간 실패 상자(n19 ③). 만든 에이전트는 남는다. 어느 단계까지 됐는지 ✓/✕/– 로 보이고, 비밀을 이미 줬으면 거두는 곳을 쓴다(security G5).
 */
export function CreateLaneFailure({ handle, secretName, result, onOpenSecrets, onOpenAgent }: {
  handle: string;
  secretName: string;
  result: { saved: 'ok' | 'fail' | 'skip'; given: 'ok' | 'fail' | 'skip'; running: 'ok' | 'fail' | 'skip'; reason: string | null };
  onOpenSecrets?: () => void;
  onOpenAgent?: () => void;
}) {
  const t = useT();
  const mark = (s: 'ok' | 'fail' | 'skip') => (s === 'ok' ? '✓' : s === 'fail' ? '✕' : '–');
  const tone = (s: 'ok' | 'fail' | 'skip') => (s === 'ok' ? 'text-success' : s === 'fail' ? 'text-danger' : 'text-fg-subtle');
  const reason = result.reason ?? '';
  const rows: { state: 'ok' | 'fail' | 'skip'; text: string }[] = [
    { state: 'ok', text: t('agents.lane.createStepCreated') },
    { state: result.saved, text: result.saved === 'fail' ? t('agents.lane.createStepSavedFail', { reason }) : result.saved === 'ok' ? t('agents.lane.createStepSaved') : t('agents.lane.createStepSavedSkip') },
    // 실제 순서·단계 줄(`createSteps`)과 같은 순서다: 만듦 → 저장 → 띄우기 → 주기(designer 1).
    { state: result.running, text: result.running === 'fail' ? t('agents.lane.createStepRunningFail', { reason }) : result.running === 'ok' ? t('agents.lane.createStepRunning') : result.given === 'fail' ? t('agents.lane.createStepRunningUndone') : t('agents.lane.createStepRunningSkip') },
    { state: result.given, text: result.given === 'fail' ? t('agents.lane.createStepGivenFail', { secret: secretName, reason }) : result.given === 'ok' ? t('agents.lane.createStepGiven', { secret: secretName }) : t('agents.lane.createStepGivenSkip') },
  ];
  return (
    <div role="alert" className="mb-2 rounded-row bg-danger-surface px-3 py-2 text-meta text-danger" data-testid="create-lane-failure">
      <b>{result.running === 'ok' ? t('agents.lane.createFailHeadRunning', { handle }) : t('agents.lane.createFailHead', { handle })}</b>
      <ol className="my-1.5">
        {rows.map((r, i) => (
          <li key={i} className="flex gap-1.5"><span className={tone(r.state)} aria-hidden>{mark(r.state)}</span><span>{r.text}</span></li>
        ))}
      </ol>
      {result.given === 'ok' && <span className="block" data-testid="create-lane-given-note">{t('agents.lane.createGivenNote')}</span>}
      {/* 주기는 실패했는데 배정 되돌리기도 실패했다 — 붙은 채 허락 없이 멈춘다(designer n3). */}
      {result.given === 'fail' && result.running === 'ok' && <span className="block" data-testid="create-lane-stuck-note">{t('agents.lane.createStuckNote')}</span>}
      <div className="mt-1 flex flex-wrap gap-3">
        {onOpenSecrets && <button type="button" className="underline" onClick={onOpenSecrets}>{t('agents.lane.createOpenSecrets')}</button>}
        {onOpenAgent && <button type="button" className="underline" onClick={onOpenAgent}>{t('agents.lane.createOpenAgent', { handle })}</button>}
      </div>
    </div>
  );
}
