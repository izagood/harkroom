/**
 * 「설정 고치기」 칸의 claude 명령 부분 — 지금(또는 저장하면) 실행될 명령, 권한 모드, 추가 인자, 기본값으로 되돌리기.
 *
 * - 서버가 `commandRules` 를 준 키에만 선다. 무엇을 받는지는 그 목록이 정한다.
 * - 명령 줄의 조각은 표식으로 갈린다: 자물쇠 = harkroom 이 정함, `+` = 기본값에서 바꾼 것, `✗` = 저장을 막는 것. 색만으로 말하지 않는다.
 * - 환경변수 값은 여기서 늘 가린다.
 * - 되돌리기는 바로 저장된다. 저장하지 않은 내용이 있으면 단추가 서지 않는다.
 */
import { useState, type ReactNode } from 'react';

import type { Translate } from '../../i18n';
import { useT } from '../../i18n/useT';
import type { ExecKeyCommand, ExecKeyCommandRules } from '../../lib/api';
import type { CommandProblem, EnvConflict } from '../../lib/execKeyCommand';
import { LockGlyph } from '../ui/glyphs';
import { BadMark, field } from './ExecKeyForms';
import { Button } from './primitives';
import { ChoiceSeg } from './rows';

const MASK = '••••••';
const MODE_DEFAULT = '--permission-mode dontAsk';
const MODE_AUTO = '--permission-mode auto';
const PROBLEMS_SHOWN = 5;

/** 명령 줄의 한 조각. */
function Chip({ kind, children }: { kind: 'locked' | 'plain' | 'changed' | 'bad' | 'gone'; children: ReactNode }) {
  const look = {
    locked: 'border-border bg-surface-sunken text-fg-muted',
    plain: 'border-transparent text-fg',
    changed: 'border-state-active bg-state-active-surface font-semibold text-fg',
    bad: 'border-dashed border-accent bg-accent-surface font-semibold text-fg',
    gone: 'border-transparent text-fg-muted line-through',
  }[kind];
  return (
    <span data-chip={kind} className={`inline-block max-w-full rounded-sm border px-1.5 [overflow-wrap:anywhere] ${look}`}>
      {kind === 'locked' && <span aria-hidden="true" className="mr-1 inline-block align-[-1px]"><LockGlyph size={11} /></span>}
      {kind === 'changed' && <b aria-hidden="true" className="text-state-active">+ </b>}
      {kind === 'bad' && <b aria-hidden="true" className="text-accent">✗ </b>}
      {children}
    </span>
  );
}

function argProblemText(p: CommandProblem, t: Translate): string {
  const at = { line: p.line, name: p.name };
  switch (p.kind) {
    case 'bypass': return t('execKey.command.bad.bypass', at);
    case 'locked': return t('execKey.command.bad.locked', at);
    case 'twice': return t('execKey.command.bad.twice', at);
    case 'value': return t('execKey.command.bad.value', at);
    case 'unknown': return p.name === '' ? t('execKey.command.bad.noName', at) : t('execKey.command.bad.unknown', at);
  }
}

export function envConflictText(c: EnvConflict, t: Translate): string {
  switch (c.kind) {
    case 'refused': return t('execKey.command.env.refused', { name: c.name });
    case 'isolation': return t('execKey.command.env.isolation', { name: c.name });
    case 'server': return t('execKey.command.env.server', { name: c.name });
    case 'model': return t('execKey.command.env.model', { name: c.name });
  }
}

/** 서버가 댄 까닭 코드 → 우리 말. 모르는 코드는 `null`. */
export function commandCodeText(code: string | undefined, t: Translate): string | null {
  switch (code) {
    case 'command_invalid': return t('execKey.command.code.invalid');
    case 'command_mode_unsupported': return t('execKey.command.code.mode');
    case 'command_bypass_refused': return t('execKey.command.code.bypass');
    case 'command_arg_locked': return t('execKey.command.code.locked');
    case 'command_arg_unknown': return t('execKey.command.code.unknown');
    case 'command_arg_value': return t('execKey.command.code.value');
    case 'command_auto_isolation': return t('execKey.command.code.isolation');
    case 'command_auto_server': return t('execKey.command.code.server');
    case 'command_auto_model': return t('execKey.command.code.model');
    default: return null;
  }
}

export function KeyCommandPart({ id, rules, saved, broken, stopped, editing, disabled, agentCount, baseUrl, model, envNames, conflicts, isolated, auto, onAuto, argText, onArgText, args, problems, envCount, onReset }: {
  id(part: string): string;
  rules: ExecKeyCommandRules;
  /** 저장된 명령. `null` = 기본값. */
  saved: ExecKeyCommand | null;
  /** 저장된 명령을 읽지 못한다 — 되돌릴 수 있어야 한다. */
  broken: boolean;
  /** 저장된 설정 때문에 이 키의 턴이 뜨지 않는다. */
  stopped: boolean;
  /** 저장하지 않은 내용이 있나. */
  editing: boolean;
  disabled: boolean;
  /** 이 키를 쓰는 에이전트 수. 모르거나 0 이면 수를 말하지 않는다. */
  agentCount?: number;
  baseUrl: string;
  /** 키에 적힌 모델. `null` = 연결마다 고른다. */
  model: string | null;
  envNames: readonly string[]; conflicts: readonly EnvConflict[]; isolated: boolean;
  auto: boolean; onAuto(next: boolean): void;
  argText: string; onArgText(next: string): void;
  args: readonly string[]; problems: readonly CommandProblem[];
  /** 저장된 환경변수 수. */
  envCount: number;
  /** 되돌린다. 됐으면 `true`. */
  onReset(wipeEnv: boolean): Promise<boolean>;
}) {
  const t = useT();
  const [asking, setAsking] = useState(false);
  const [wipe, setWipe] = useState(false);
  const savedAuto = saved?.permissionMode === 'auto';
  const savedArgs = saved?.args.length ?? 0;
  const places = (savedAuto ? 1 : 0) + (savedArgs > 0 ? 1 : 0);
  const canReset = !editing && (places > 0 || broken);
  const blocked = problems.length > 0 || conflicts.length > 0;
  const modelText = model ?? t('execKey.command.lineModel');
  const conflicted = new Set(conflicts.map((c) => c.name));
  // 고치는 중에는 저장하면 실행될 명령을 말하므로, 지금 멈춰 있다는 말은 머리 글만 한다.
  const halted = stopped && !editing;
  const confirming = asking && canReset;

  const reset = async () => {
    if (await onReset(wipe)) { setAsking(false); setWipe(false); }
  };
  const gone = [
    savedAuto && t('execKey.command.reset.mode'),
    savedArgs > 0 && t('execKey.command.reset.args', { count: savedArgs }),
    broken && t('execKey.command.reset.broken'),
    wipe && t('execKey.command.reset.env', { count: envCount }),
  ].filter(Boolean).join(', ');
  const kept = [t('execKey.command.reset.keep'), !wipe && envCount > 0 && t('execKey.command.reset.env', { count: envCount })].filter(Boolean).join(', ');

  return (
    <section aria-labelledby={id('command')} data-testid="key-command" className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span id={id('command')} className="text-body font-semibold text-fg">{t('execKey.command.title')}
          {!editing && places > 0 && <span className="text-meta font-semibold text-state-active"> {t('execKey.command.changed', { count: places })}</span>}
        </span>
        {editing ? <span className="text-meta font-medium text-fg-muted">{t('execKey.command.editing')}</span>
          : canReset ? <Button testId="key-command-reset" disabled={disabled || confirming} onClick={() => setAsking(true)}>{t('execKey.command.reset')}</Button>
          : !halted && <span className="text-meta font-medium text-fg-muted"><span aria-hidden="true">✓ </span>{t('execKey.command.default')}</span>}
      </div>

      {confirming ? (
        <div role="group" aria-label={t('execKey.command.reset.title')} data-testid="key-command-confirm" className="rounded-row border-2 border-state-active bg-surface-raised px-3 py-2.5 text-fg">
          <div className="font-semibold">{t('execKey.command.reset.title')}</div>
          <div className="mt-2 grid grid-cols-[auto_1fr] gap-1 break-keep">
            <b className="pr-2 text-accent-text"><span aria-hidden="true">✗ </span>{t('execKey.command.reset.gone')}</b><span>{gone}</span>
            <b className="pr-2 text-state-active"><span aria-hidden="true">✓ </span>{t('execKey.command.reset.kept')}</b><span>{kept}</span>
          </div>
          {envCount > 0 && (
            <label className="mt-2 flex items-start gap-2 break-keep">
              <input type="checkbox" className="mt-0.5 shrink-0" checked={wipe} disabled={disabled} onChange={(e) => setWipe(e.target.checked)} />
              <span>{t('execKey.command.reset.wipe')} <span className="text-meta text-fg-muted">{t('execKey.command.reset.wipeNote')}</span></span>
            </label>
          )}
          <p className="mt-2 break-keep text-meta text-fg-muted">{t('execKey.command.reset.note')}</p>
          <div className="mt-2.5 flex justify-end gap-2">
            <Button disabled={disabled} onClick={() => { setAsking(false); setWipe(false); }}>{t('execKey.cancel')}</Button>
            <Button variant="solid" testId="key-command-reset-go" ariaBusy={disabled} disabled={disabled} onClick={() => void reset()}>{t('execKey.command.reset.go')}</Button>
          </div>
        </div>
      ) : (
        <>
          <div data-testid="key-command-preview" className="rounded-row border border-border bg-surface-raised px-2.5 py-2">
            <div className="mb-1.5 flex flex-wrap justify-between gap-x-3 text-meta font-semibold">
              <span className="text-fg">{t(editing ? 'execKey.command.next' : halted ? 'execKey.command.stored' : 'execKey.command.now')}</span>
              {halted ? <span className="text-accent-text"><BadMark />{t('execKey.command.noTurn')}</span>
                : blocked ? <span className="text-accent-text"><BadMark />{t('execKey.command.cannotSave')}</span>
                : auto ? <span className="text-state-active">{editing && !savedAuto && <span aria-hidden="true">+ </span>}{t(editing ? 'execKey.command.nextAuto' : 'execKey.command.nowAuto')}</span>
                : <span className="text-fg-muted">{t(editing ? 'execKey.command.nextManual' : 'execKey.command.nowManual')}</span>}
            </div>
            <div className="flex flex-wrap gap-1 font-mono text-meta leading-relaxed">
              <Chip kind="locked">ANTHROPIC_AUTH_TOKEN={MASK}</Chip>
              <Chip kind="locked">ANTHROPIC_BASE_URL={baseUrl}</Chip>
              {envNames.map((n) => <Chip key={n} kind={conflicted.has(n) ? 'bad' : 'plain'}>{n}={MASK}</Chip>)}
              {!conflicts.some((c) => c.kind === 'isolation') && <Chip kind={auto ? 'changed' : 'plain'}>{t(isolated ? 'execKey.command.isolationOn' : 'execKey.command.isolationOff')}</Chip>}
              {auto && !envNames.includes('CLAUDE_CODE_AUTO_MODE_MODEL') && <Chip kind="changed">{t('execKey.command.judge', { model: modelText })}</Chip>}
              {auto && <Chip kind="changed">{t('execKey.command.noIntro')}</Chip>}
              <span className="basis-full" />
              <b className="px-1.5 text-fg">claude</b>
              <Chip kind="locked">{t('execKey.command.lock.session')}</Chip>
              <Chip kind="locked">{t('execKey.command.lock.mcp')}</Chip>
              <Chip kind="locked">{t('execKey.command.lock.deny')}</Chip>
              <Chip kind="locked">{t('execKey.command.lock.prompt')}</Chip>
              <Chip kind={auto ? 'gone' : 'plain'}>{MODE_DEFAULT}</Chip>
              {auto && <Chip kind="changed">{MODE_AUTO}</Chip>}
              <Chip kind="plain">--model {modelText}</Chip>
              {args.map((a) => <Chip key={a} kind="changed">{a}</Chip>)}
              {problems.map((p) => <Chip key={p.line} kind="bad">{p.name || t('execKey.command.line', { line: p.line })}</Chip>)}
            </div>
          </div>

          <div className="flex gap-2 rounded-row border border-border bg-surface-raised px-2.5 py-1.5 text-fg">
            <b aria-hidden="true" className="text-state-active">i</b>
            <span className="break-keep"><b className="font-semibold">{t('execKey.command.scope')}</b>{' '}
              {!agentCount ? t('execKey.command.scopeAgents') : t('execKey.command.scopeCount', { count: agentCount })}
              {(auto || args.length > 0) && <> {t('execKey.command.oldDevices')}</>}
            </span>
          </div>

          <div>
            <div className="font-medium text-fg">{t('execKey.command.mode')}</div>
            <div className="mt-1">
              <ChoiceSeg<'default' | 'auto'> label={t('execKey.command.mode')} describedBy={id('mode-note')} value={auto ? 'auto' : 'default'} disabled={disabled}
                options={[{ value: 'default', label: t('execKey.command.mode.default') }, ...(rules.permissionModes.includes('auto') ? [{ value: 'auto' as const, label: 'auto' }] : [])]}
                onChange={(next) => onAuto(next === 'auto')} />
            </div>
            {auto ? (
              <div id={id('mode-note')} data-testid="key-command-auto-note" className="mt-1.5 break-keep rounded-row border-2 border-accent bg-accent-surface px-2.5 py-1.5 text-fg">
                <b className="font-semibold"><span aria-hidden="true" className="text-accent">! </span>{t('execKey.command.autoRisk')}</b>
                <p className="text-meta">{t('execKey.command.autoWho')} {t('execKey.command.autoTools')}</p>
                <p className="text-meta">{t('execKey.command.autoLimits')}</p>
              </div>
            ) : <p id={id('mode-note')} className="mt-1 break-keep text-meta text-fg-muted">{t(isolated ? 'execKey.command.isolatedNote' : 'execKey.command.openNote')}</p>}
          </div>

          <div>
            <label htmlFor={id('args')} className="font-medium text-fg">{t('execKey.command.args')}</label>
            <textarea id={id('args')} rows={Math.min(8, Math.max(2, argText.split('\n').length))} className={`mt-1 font-mono ${field}`} value={argText} disabled={disabled}
              placeholder={t('execKey.command.argsPlaceholder')} spellCheck={false} aria-invalid={problems.length > 0} aria-describedby={id('args-note')} onChange={(e) => onArgText(e.target.value)} />
            <div id={id('args-note')} className="mt-1 text-meta [overflow-wrap:anywhere]">
              {problems.length > 0 ? (
                <ul className="space-y-0.5 break-keep text-danger">
                  {problems.slice(0, PROBLEMS_SHOWN).map((p) => <li key={p.line}><BadMark />{argProblemText(p, t)}</li>)}
                  {problems.length > PROBLEMS_SHOWN && <li>{t('execKey.custom.envMore', { count: problems.length - PROBLEMS_SHOWN })}</li>}
                </ul>
              ) : <p className="break-keep text-fg-muted">{t('execKey.command.argsNote', { names: rules.args.map((a) => a.name).join(', ') })}</p>}
            </div>
          </div>
        </>
      )}
    </section>
  );
}
