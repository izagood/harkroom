/**
 * 실행 줄 「API 키 한 칸 넣기」·「키 바꾸기」(재설계 AG6, 시안 부록 K v3 — K1·K3·K5).
 *
 * - 넣기는 서버 한 동작이다(`POST /exec/agents/{id}/keys`): 비밀 저장 → 이 에이전트에게 줌 → 실행 줄 → 목록 끝이 한 tx 라
 *   실패하면 아무것도 남지 않는다. 화면은 공급자와 키 값만 묻는다 — 「키 연결」「부여」라는 말은 나오지 않는다.
 * - 값: 칸은 `password` 라 붙여 넣는 순간 가려지고 보이기 단추가 없다. 끝 4자리는 이 화면만 안다(서버에 남기지 않는다).
 *   넣었거나 실패하면 칸을 비운다 — 값을 화면·상태에 오래 두지 않는다. 오류 문구에 값을 싣지 않는다.
 * - 공급자 표는 서버의 `PROVIDERS`(exec_key_enter.rs)와 같아야 한다 — 서버에 목록 길이 없어 여기에 옮겨 적었다.
 *   모르는 공급자를 보내면 서버가 400 으로 거절한다.
 * - 커스텀(직접 주소): 공식 공급자 옆에 「커스텀」을 둔다 — 주소(https)·모델·추가 설정 env(`이름=값` 한 줄씩). 지금은
 *   claude-code 만 턴에 모델·env 까지 붙인다(다른 하네스는 서버가 받기만 한다). env 이름 규칙은 서버·러너가 정본
 *   (`harkroom-proto::exec_key_env`)이고, 보내기 전에 같은 규칙(`lib/execKeyEnv`)으로 먼저 본다 — 보낸 뒤에는 키 칸이
 *   비어 있어, 다른 칸 탓에 거절되면 키부터 다시 붙여 넣어야 한다. 비밀은 env 칸이 아니라 키 칸으로.
 */
import { useEffect, useRef, useState, type FormEvent, type KeyboardEvent } from 'react';
import { harnessOpen, useExtraHarnesses } from '../../lib/extraHarnesses';
import { useKeyDevice } from '../../lib/useKeyDevice';
import { getController } from '../../state/controller';
import { ApiError } from '../../lib/api';
import { useT } from '../../i18n/useT';
import type { Translate } from '../../i18n';
import type { ExecKeyCustom } from '../../lib/api';
import { ChevronGlyph } from './rows';
import { ENV_ALLOWED, keyValueOk, modelOk, parseEnvLines, type EnvProblem } from '../../lib/execKeyEnv';

/** 커스텀 줄을 열 수 있는 하네스 — 턴에 모델·추가 env 를 실제로 붙이는 하네스만. */
export const CUSTOM_KEY_HARNESSES: readonly string[] = ['claude-code'];

/** 주소 꼴 — https 만, 사용자 정보·질의·조각 없음. 경로의 나머지 규칙은 서버가 본다. */
export function customUrlOk(raw: string): boolean {
  try {
    const u = new URL(raw.trim());
    return u.protocol === 'https:' && u.hostname !== '' && u.username === '' && u.password === '' && u.search === '' && u.hash === '';
  } catch {
    return false;
  }
}

export interface ExecKeyProvider { id: 'anthropic' | 'openai'; harnesses: readonly string[] }
export const EXEC_KEY_PROVIDERS: readonly ExecKeyProvider[] = [
  { id: 'anthropic', harnesses: ['claude-code', 'opencode', 'kilo'] },
  { id: 'openai', harnesses: ['codex', 'pi', 'omp'] },
];

/** 하네스 이름 — 칩에 그린다. 모르는 이름은 그대로(서버가 거른 글자다). */
export function harnessName(h: string): string {
  switch (h) {
    case 'claude-code': return 'Claude Code';
    case 'codex': return 'Codex';
    case 'opencode': return 'OpenCode';
    case 'kilo': return 'Kilo';
    case 'pi': return 'Pi';
    case 'omp': return 'OMP';
    default: return h;
  }
}

/** 이 하네스로 돌 수 있는 공급자. */
export function providersFor(harness: string): readonly ExecKeyProvider[] {
  return EXEC_KEY_PROVIDERS.filter((p) => p.harnesses.includes(harness));
}

/** 공급자 이름 — 상표라 두 말에서 같지만 사전을 지난다. */
export function providerLabel(id: ExecKeyProvider['id'], t: Translate): string {
  return id === 'anthropic' ? t('execKey.provider.anthropic') : t('execKey.provider.openai');
}

/** 끝 4자리 — 넣기 전 확인용으로 이 화면에만 그린다. 짧은 값은 자리를 드러내지 않는다. */
export function keyTail(value: string): string {
  const v = value.trim();
  return v.length >= 12 ? v.slice(-4) : '';
}

/** 받지 않는 추가 설정 한 줄 → 어디가 왜, 어떻게. 값은 싣지 않는다. */
function envProblemText(p: EnvProblem, t: Translate): string {
  switch (p.kind) {
    case 'format': return t('execKey.custom.envBad', { n: String(p.line) });
    case 'address': return t('execKey.custom.envAddress', { n: String(p.line), name: p.name });
    case 'key': return t('execKey.custom.envKey', { n: String(p.line), name: p.name });
    case 'secret': return t('execKey.custom.envSecret', { n: String(p.line), name: p.name });
    case 'unknown': return t('execKey.custom.envUnknown', { n: String(p.line), name: p.name });
    case 'value': return t('execKey.custom.envValue', { n: String(p.line), name: p.name });
    case 'tooMany': return t('execKey.custom.envTooMany');
  }
}

/** 오류 줄 앞의 표시 — 색만으로 안내와 가르지 않는다. */
export const BadMark = () => <span aria-hidden="true">✗ </span>;

/** 한 번에 보일 문제 줄 수 — 셸 설정을 통째로 붙이면 칸 아래가 끝없이 길어진다. */
const ENV_PROBLEMS_SHOWN = 5;

/** 추가 설정 칸 아래 — 받지 않는 줄마다 까닭, 없으면 안내. 받는 이름 전부는 접어 둔다. */
export function EnvNote({ id, problems, hint, hintClass }: { id: string; problems: readonly EnvProblem[]; hint: string; hintClass: string }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const rest = problems.length - ENV_PROBLEMS_SHOWN;
  return (
    <div className="mt-1 text-meta">
      <div id={id} data-testid={id}>
        {problems.length === 0 ? <p className={hintClass}>{hint}</p> : (
          <ul className="space-y-0.5 text-danger [overflow-wrap:anywhere]">
            {problems.slice(0, ENV_PROBLEMS_SHOWN).map((p, i) => <li key={i}><BadMark />{envProblemText(p, t)}</li>)}
            {rest > 0 && <li>{t('execKey.custom.envMore', { count: rest })}</li>}
          </ul>
        )}
      </div>
      <details className="mt-1 text-fg-muted" onToggle={(e) => setOpen(e.currentTarget.open)}>
        <summary className="cursor-pointer list-none [&::-webkit-details-marker]:hidden"><ChevronGlyph open={open} />{' '}{t('execKey.custom.envAllowed', { count: ENV_ALLOWED.length })}</summary>
        <ul className="mt-1 select-text font-mono [overflow-wrap:anywhere]">{ENV_ALLOWED.map((n) => <li key={n}>{n}</li>)}</ul>
      </details>
    </div>
  );
}

/**
 * 400 → 서버가 짚은 칸의 까닭. 서버는 `<칸>: invalid` 로 칸 이름만 준다(`exec_combo_routes.rs` `fail`) — 그 글자를 그리지 않고
 * 아는 칸만 우리 말로 옮긴다. 모르는 칸을 키 탓으로 돌리지 않는다.
 */
function badFieldReason(message: string, t: Translate): string {
  switch (/^(\w+): invalid$/.exec(message)?.[1]) {
    case 'value': return t('execKey.fail.invalid');
    case 'baseUrl': return t('execKey.custom.fail.baseUrl');
    case 'model': return t('execKey.custom.fail.model');
    case 'env': return t('execKey.custom.fail.env');
    case 'agentIds': return t('execKey.fail.agents');
    default: return t('execKey.fail.refused');
  }
}

/** 거절 → 까닭 한 마디. 서버 문장·값은 싣지 않는다. */
export function keyFailReason(err: unknown, t: Translate): string {
  if (err instanceof ApiError) {
    if (err.code === 'too_many_keys') return t('execKey.fail.tooMany');
    if (err.code === 'device_gate_off') return t('execKey.fail.gateOff');
    if (err.status === 429) return t('execKey.fail.rate');
    if (err.status === 403) return t('execKey.fail.forbidden');
    if (err.status === 400) return badFieldReason(err.message, t);
    if (err.status === 404 || err.status === 405) return t('execKey.fail.oldServer');
  }
  return t('execKey.fail.network');
}

// 칸은 라벨(`text-fg-muted`) 안에 있어 글자색을 물려받는다 — 넣은 값은 본문 색(`text-fg`), 안내(placeholder)만 흐리게.
const field = 'w-full min-w-0 rounded-row border border-border-strong bg-field px-2.5 py-1.5 text-body text-fg placeholder:text-fg-subtle aria-invalid:border-danger';
const primary = 'rounded-row bg-fg px-3 py-1 text-meta font-medium text-surface hover:opacity-90 disabled:opacity-50';
const secondary = 'rounded-row border border-border-strong px-3 py-1 text-meta';
/** 고르기 단추(눌린 것·안 눌린 것) — 실행 단추(primary)와 모양을 가른다. 설정의 다른 고르기(MessageSettings)와 같은 꼴이다. */
const choiceOn = 'rounded-row border border-state-active bg-state-active-surface px-3 py-1 text-meta font-semibold text-fg disabled:opacity-50';
const choiceOff = 'rounded-row border border-border px-3 py-1 text-meta text-fg hover:bg-surface disabled:opacity-50';

/**
 * 칸이 열리면 첫 입력(공급자 고르개가 있으면 그것, 없으면 키 칸)에 포커스를 주고 칸을 화면 안으로 들인다.
 * 여는 단추가 목록 아래(기기 더하기의 「+ API 키 더하기」)에 있어도 칸은 목록 위에 열린다 — 화면 밖에서 열리면
 * 눌러도 아무 일이 없는 것처럼 보인다. `again` 이 바뀌면 다시 한다 — 칸이 이미 열린 채 여는 단추를 또 눌렀을 때다.
 */
function useOpenFocus(again = 0) {
  const ref = useRef<HTMLFormElement>(null);
  useEffect(() => {
    const form = ref.current;
    if (!form) return;
    form.querySelector<HTMLElement>('select, input')?.focus({ preventScroll: true });
    if (typeof form.scrollIntoView === 'function') form.scrollIntoView({ block: 'nearest' });
  }, [again]);
  return ref;
}

/** Esc = 취소. 보내는 중에는 닫지 않는다 — 결과(넣음·실패)를 놓친다. */
function escCancels(busy: boolean, cancel: () => void) {
  return (e: KeyboardEvent<HTMLFormElement>) => {
    if (e.key !== 'Escape' || busy) return;
    e.preventDefault();
    e.stopPropagation();
    cancel();
  };
}

/** 키 칸 — 붙여 넣는 순간 가려진다. 브라우저·비밀번호 관리자가 채우거나 기억하지 않게 한다. */
export function KeyInput({ id, value, onChange, disabled, describedBy, invalid = false }: {
  invalid?: boolean; id: string; value: string; onChange: (v: string) => void; disabled: boolean; describedBy: string;
}) {
  const t = useT();
  return (
    <input
      id={id}
      type="password"
      className={`mt-1 ${field}`}
      value={value}
      disabled={disabled}
      placeholder={t('execKey.placeholder')}
      autoComplete="off"
      autoCorrect="off"
      autoCapitalize="off"
      spellCheck={false}
      data-1p-ignore
      data-lpignore="true"
      aria-invalid={invalid}
      aria-describedby={describedBy}
      onChange={(e) => onChange(e.target.value)}
    />
  );
}

/**
 * 키 넣기(K1). `lineNumber` = 넣으면 설 줄 번호(목록 끝). `unset` 이면 서버가 「기기 로그인」을 1번에 같이 넣는다(K1b).
 * `onDone(true, id)` = 넣음(부모가 목록을 다시 읽고 완료 줄을 세운다, `id` = 새 줄). `again` 은 `useOpenFocus` 에 넘긴다.
 */
export function AddExecKeyForm({ agentId, harness, anyHarness = false, lineNumber, unset, again = 0, canCustomAddress = false, onDone }: {
  agentId: string; harness: string; lineNumber: number; unset: boolean; again?: number;
  /**
   * H7(s54 C3 흡수) — 서버가 줄마다 하네스로 고른다. 참이면 공급자를 모두 보이고, 공식 키 줄은 「돌 하네스」를 고른다
   * (기본은 에이전트 하네스, 그 공급자가 못 덮으면 그 공급자의 첫 하네스). 거짓이면 지금처럼 기본 하네스의 공급자만.
   */
  anyHarness?: boolean;
  /** 직접 주소를 넣을 수 있는가(지금은 관리자) — 아니면 [커스텀]을 막고 까닭을 미리 보인다. 다 채운 뒤 403 으로 막히지 않게. */
  canCustomAddress?: boolean;
  onDone: (made: boolean, id?: string) => void;
}) {
  const t = useT();
  const providers = anyHarness ? EXEC_KEY_PROVIDERS : providersFor(harness);
  const formRef = useOpenFocus(again);
  const device = useKeyDevice();
  const [provider, setProvider] = useState<string>(providers[0]?.id ?? '');
  const extraOn = useExtraHarnesses();
  // 꺼진 하네스는 고르지 못한다 — 이 에이전트가 이미 그 하네스면 남긴다.
  const runChoices = anyHarness
    ? (EXEC_KEY_PROVIDERS.find((p) => p.id === provider)?.harnesses ?? []).filter((h) => harnessOpen(h, extraOn) || h === harness)
    : [];
  const [runPicked, setRunPicked] = useState<string | null>(null);
  // 고른 하네스가 지금 공급자에 없으면(공급자를 바꿈) 에이전트 하네스, 그것도 없으면 그 공급자의 첫 하네스로 돌아간다.
  const runHarness = anyHarness
    ? (runPicked && runChoices.includes(runPicked) ? runPicked : runChoices.includes(harness) ? harness : runChoices[0] ?? harness)
    : harness;
  const canCustom = CUSTOM_KEY_HARNESSES.includes(harness);
  const [custom, setCustom] = useState(false);
  const [baseUrl, setBaseUrl] = useState('');
  const [model, setModel] = useState('');
  const [envText, setEnvText] = useState('');
  const [value, setValue] = useState('');
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const tail = keyTail(value);
  const { env, problems: envProblems } = parseEnvLines(custom ? envText : '');
  const envBad = envProblems.length > 0;
  const modelBad = custom && !modelOk(model);
  const keyBad = !keyValueOk(value);
  const urlBad = custom && baseUrl.trim() !== '' && !customUrlOk(baseUrl);
  const ready = (custom ? customUrlOk(baseUrl) && !modelBad && !envBad : provider !== '') && value.trim() !== '' && !keyBad && !busy;
  // 가려진 칸이라 앞에 적은 키가 남은 줄 모른다 — 보낼 곳이 바뀌면 비운다.
  const pickCustom = (next: boolean) => { if (next !== custom) { setCustom(next); setValue(''); } };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    const sent = value.trim();
    const target: string | ExecKeyCustom = custom
      ? { baseUrl: baseUrl.trim(), model: model.trim() || undefined, env }
      : provider;
    setBusy(true);
    setFailed(null);
    // 보내는 순간 칸을 비운다 — 성공이든 실패든 값이 화면에 남지 않는다.
    setValue('');
    void (async () => {
      try {
        // 커스텀 줄은 지금처럼 에이전트 하네스로 돈다 — 돌 하네스는 공식 키 줄만 고른다.
        const api = getController().api;
        const runs = anyHarness && typeof target === 'string' && runHarness !== harness ? runHarness : undefined;
        const made = await api.enterAgentExecKey(agentId, target, sent, runs, device);
        onDone(true, typeof made?.id === 'string' ? made.id : undefined);
      } catch (err) {
        // 커스텀 줄의 403 은 관리자 제한이다.
        setFailed(custom && err instanceof ApiError && err.status === 403 ? t('execKey.custom.fail.forbidden') : keyFailReason(err, t));
        setBusy(false);
      }
    })();
  };
  return (
    <form ref={formRef} data-testid="exec-key-add" className="space-y-3 rounded-row border border-border bg-surface-raised px-4 py-3" onSubmit={submit} onKeyDown={escCancels(busy, () => onDone(false))}>
      <div className="text-body font-semibold">{t('execKey.add.title')}</div>
      {providers.length === 0 ? (
        <p data-testid="exec-key-no-provider" className="text-meta text-fg-muted">{t('execKey.noProvider', { harness })}</p>
      ) : (
        <>
          {canCustom && (
            <div>
              <div className="flex gap-2" role="group" aria-label={t('execKey.custom.mode')}>
                <button type="button" data-testid="exec-key-mode-official" aria-pressed={!custom} disabled={busy}
                  className={!custom ? choiceOn : choiceOff} onClick={() => pickCustom(false)}>{t('execKey.custom.official')}</button>
                <button type="button" data-testid="exec-key-mode-custom" aria-pressed={custom} disabled={busy || !canCustomAddress}
                  aria-describedby={canCustomAddress ? undefined : 'exec-key-custom-locked'}
                  className={custom ? choiceOn : choiceOff} onClick={() => pickCustom(true)}>{t('execKey.custom.custom')}</button>
              </div>
              {!canCustomAddress && (
                <p id="exec-key-custom-locked" data-testid="exec-key-custom-locked" className="mt-1 text-meta text-fg-subtle">{t('execKey.custom.fail.forbidden')}</p>
              )}
            </div>
          )}
          {custom ? (
            <div data-testid="exec-key-custom" className="space-y-3">
              <div className="text-meta text-fg-muted">
                <label htmlFor="exec-key-base-url">{t('execKey.custom.baseUrl')}</label>
                <input id="exec-key-base-url" type="url" className={`mt-1 ${field}`} value={baseUrl} disabled={busy}
                  placeholder="https://gateway.example.com" autoComplete="off" spellCheck={false}
                  aria-invalid={urlBad} onChange={(e) => setBaseUrl(e.target.value)} />
                <span className={`mt-1 block ${urlBad ? 'text-danger' : 'text-fg-subtle'}`}>
                  {urlBad && <BadMark />}{urlBad ? t('execKey.custom.baseUrlBad') : t('execKey.custom.baseUrlHint')}
                </span>
              </div>
              <div className="text-meta text-fg-muted">
                <label htmlFor="exec-key-model">{t('execKey.custom.model')}</label>
                <input id="exec-key-model" className={`mt-1 ${field}`} value={model} disabled={busy}
                  placeholder="vendor/model-name" autoComplete="off" spellCheck={false}
                  aria-invalid={modelBad} aria-describedby="exec-key-model-note" onChange={(e) => setModel(e.target.value)} />
                <span id="exec-key-model-note" className={`mt-1 block ${modelBad ? 'text-danger' : 'text-fg-subtle'}`}>{modelBad && <BadMark />}{t(modelBad ? 'execKey.custom.modelBad' : 'execKey.custom.modelHint')}</span>
              </div>
              <div className="text-meta text-fg-muted">
                <label htmlFor="exec-key-env">{t('execKey.custom.env')}</label>
                <textarea id="exec-key-env" rows={4} className={`mt-1 font-mono ${field}`} value={envText} disabled={busy}
                  placeholder={t('execKey.custom.envPlaceholder')} spellCheck={false}
                  aria-invalid={envBad} aria-describedby="exec-key-env-hint" onChange={(e) => setEnvText(e.target.value)} />
                <EnvNote id="exec-key-env-hint" problems={envProblems} hint={t('execKey.custom.envHint')} hintClass="text-fg-subtle" />
              </div>
            </div>
          ) : (
          <div className="text-meta text-fg-muted">
            {/* 공급자가 하나면 고를 것이 없다 — label 이 입력 아닌 글자를 가리키면 스크린리더가 빈 연결을 읽는다. */}
            {providers.length === 1
              ? <span>{t('execKey.provider')}</span>
              : <label htmlFor="exec-key-provider">{t('execKey.provider')}</label>}
            {providers.length === 1
              ? <div data-testid="exec-key-provider-only" className="mt-1 text-body text-fg">{providerLabel(providers[0]!.id, t)}</div>
              : (
                <select id="exec-key-provider" className={`mt-1 ${field}`} value={provider} disabled={busy} onChange={(e) => setProvider(e.target.value)}>
                  {providers.map((p) => <option key={p.id} value={p.id}>{providerLabel(p.id, t)}</option>)}
                </select>
              )}
            <span className="mt-1 block text-fg-subtle">{anyHarness ? t('execKey.providerHintAll') : t('execKey.providerHint', { harness })}</span>
            {canCustom && <span data-testid="exec-key-official-hint" className="mt-1 block text-fg-subtle">{t('execKey.custom.officialHint')}</span>}
            {anyHarness && runChoices.length > 0 && (
              <div className="mt-3">
                <label htmlFor="exec-key-run-harness">{t('execKey.runHarness')}</label>
                <select id="exec-key-run-harness" data-testid="exec-key-run-harness" className={`mt-1 ${field}`} value={runHarness} disabled={busy}
                  aria-describedby="exec-key-run-harness-hint" onChange={(e) => setRunPicked(e.target.value)}>
                  {/* 꺼진 하네스는 이 에이전트가 이미 그 하네스일 때만 남는다 — 다른 두 고르기와 같은 표지를 단다(designer #3218 n1). */}
                  {runChoices.map((h) => (
                    <option key={h} value={h}>{harnessOpen(h, extraOn) ? harnessName(h) : t('agents.run.harnessOff', { harness: harnessName(h) })}</option>
                  ))}
                </select>
                <span id="exec-key-run-harness-hint" className="mt-1 block text-fg-subtle">
                  {t('execKey.runHarnessHint')}
                  {/* 에이전트 하네스와 다를 때만 — 상시 회색 글이면 정작 중요한 경고가 묻힌다(designer #3050 n4). */}
                  {runHarness !== harness && (
                    <span data-testid="exec-key-run-harness-new" className="block text-warning">{t('execKey.runHarnessNew')}</span>
                  )}
                </span>
              </div>
            )}
          </div>
          )}
          <div className="text-meta text-fg-muted">
            <label htmlFor="exec-key-value">{t('execKey.key')}</label>
            <KeyInput id="exec-key-value" value={value} onChange={setValue} disabled={busy} invalid={keyBad} describedBy="exec-key-masked" />
            <span id="exec-key-masked" data-testid="exec-key-masked" className={`mt-1 block ${keyBad ? 'text-danger' : 'text-fg-subtle'}`}>
              {keyBad && <BadMark />}{keyBad ? t('execKey.keyBad') : tail ? t('execKey.masked', { tail }) : t('execKey.maskedHint')}
            </span>
          </div>
          <p data-testid="exec-key-preview" className="rounded-row bg-surface-sunken px-3 py-2 text-meta text-fg-muted [overflow-wrap:anywhere]">
            {unset ? t('execKey.add.previewUnset') : t('execKey.add.preview', { n: String(lineNumber) })}
          </p>
        </>
      )}
      {failed && <p role="alert" data-testid="exec-key-failed" className="text-meta text-danger">{t('execKey.add.failed', { reason: failed })}</p>}
      <div className="flex justify-end gap-2">
        <button type="button" className={secondary} disabled={busy} onClick={() => onDone(false)}>{t('execKey.cancel')}</button>
        {providers.length > 0 && <button type="submit" disabled={!ready} className={primary}>{t('execKey.add.submit')}</button>}
      </div>
    </form>
  );
}

/** 키 바꾸기(K5) — 같은 키의 값만 새 판으로. 줄·순서·범위는 그대로라 확인을 묻지 않는다. */
export function ReplaceExecKeyForm({ agentId, credentialId, lineNumber, onDone }: {
  agentId: string; credentialId: string; lineNumber: number; onDone: (replaced: boolean) => void;
}) {
  const t = useT();
  const formRef = useOpenFocus();
  const [value, setValue] = useState('');
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const tail = keyTail(value);
  const ready = value.trim() !== '' && !busy;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    const sent = value.trim();
    setBusy(true);
    setFailed(null);
    setValue('');
    void (async () => {
      try {
        await getController().api.replaceAgentExecKey(agentId, credentialId, sent);
        onDone(true);
      } catch (err) {
        setFailed(keyFailReason(err, t));
        setBusy(false);
      }
    })();
  };
  return (
    <form ref={formRef} data-testid={`exec-key-replace-${credentialId}`} className="basis-full space-y-2 rounded-row border border-border bg-surface px-3 py-2" onSubmit={submit} onKeyDown={escCancels(busy, () => onDone(false))}>
      <div className="text-meta font-semibold text-fg">{t('execKey.replace.title', { n: String(lineNumber) })}</div>
      <div className="text-meta text-fg-muted">
        <label htmlFor={`exec-key-new-${credentialId}`}>{t('execKey.replace.label')}</label>
        <KeyInput id={`exec-key-new-${credentialId}`} value={value} onChange={setValue} disabled={busy} describedBy={`exec-key-new-hint-${credentialId}`} />
        <span id={`exec-key-new-hint-${credentialId}`} className="mt-1 block text-fg-subtle">
          {tail ? t('execKey.masked', { tail }) : t('execKey.maskedHint')}
        </span>
      </div>
      <p className="text-meta text-fg-muted [overflow-wrap:anywhere]">{t('execKey.replace.preview')}</p>
      {failed && <p role="alert" data-testid="exec-key-replace-failed" className="text-meta text-danger">{t('execKey.replace.failed', { reason: failed })}</p>}
      <div className="flex justify-end gap-2">
        <button type="button" className={secondary} disabled={busy} onClick={() => onDone(false)}>{t('execKey.cancel')}</button>
        <button type="submit" disabled={!ready} className={primary}>{t('execKey.replace.submit')}</button>
      </div>
    </form>
  );
}
