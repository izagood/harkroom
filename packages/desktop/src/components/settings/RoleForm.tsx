/**
 * 역할 맡기기 · 고치기 · 다시 맡기기.
 *
 * - 접속할 곳, 스스로 시작하는 때, 넘긴 일은 고르지 않은 채 연다. 넘긴 일의 추천은 글자로만 보이고 골라 두지 않는다.
 * - 고르지 않은 채 맡길 수 있다 — 아무에게서도 받지 않는 것으로 적힌다. 직접 고른 「받지 않는다」와는 다른 값이다.
 * - 멈춘 역할을 다시 맡길 때 접속할 곳과 넘긴 일은 옛 값을 참고로만 보이고 새로 고르게 한다.
 * - 이 폼의 버튼으로만 저장한다. 화면 아래 저장 바에는 들어가지 않는다.
 */
import { useEffect, useRef, useState, type ReactNode } from 'react';
import type { AgentView, RoleAccept, RoleAnswer, RoleKind, RoleStart } from '@harkroom/shared';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';
import { useT } from '../../i18n/useT';
import { isRepoName, roleFailureOf, type RoleFailure } from '../../lib/agentRole';
import { Segmented } from '../Segmented';
import { ActionButton } from '../ui/ActionButton';
import { ACCEPT_NAME, FAILURE_TEXT, START_NAME, useAcceptText } from './RoleParts';
import { Note } from './UseGrantParts';

export type RoleFormMode = 'new' | 'edit' | 'again';
const STARTS: readonly RoleStart[] = ['schedule', 'automation'];
const ACCEPTS: readonly RoleAccept[] = ['none', 'same_owner', 'team_members', 'listed'];
const DUTY_MAX = 4000;
const flip = <T extends string>(list: T[], x: T): T[] => (list.includes(x) ? list.filter((y) => y !== x) : [...list, x]);

const box = 'app-select max-w-full rounded-row border border-border bg-surface px-2 py-1 text-meta text-fg';
const input = 'min-w-0 max-w-full rounded-row border border-border bg-surface px-2 py-1 text-sub text-fg';
const hint = 'text-meta text-fg-muted';

function Part({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div role="group" aria-label={title} className="flex flex-col gap-3 border-t border-border pt-3 first:border-t-0 first:pt-0">
      <h5 className="text-sub font-semibold text-fg">{title}</h5>
      {children}
    </div>
  );
}

function Line({ label, from, children }: { label: string; from?: string | undefined; children: ReactNode }) {
  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <span className="text-meta font-medium text-fg">{label}{from && <span className="ml-1.5 font-normal text-fg-muted">{from}</span>}</span>
      {children}
    </div>
  );
}

/** 고른 것을 칩으로 두고, 더 고를 것을 목록에서 더한다. */
function Chosen({ ids, nameOf, options, add, label, busy, onChange }: {
  ids: string[]; nameOf: (id: string) => string; options: { id: string; name: string }[]; add: string; label: string; busy: boolean; onChange: (ids: string[]) => void;
}) {
  const t = useT();
  const left = options.filter((o) => !ids.includes(o.id));
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-1.5">
      {ids.map((id) => (
        <span key={id} className="inline-flex max-w-full items-center gap-1 rounded-row border border-border px-2 py-0.5 text-meta text-fg [overflow-wrap:anywhere]">
          {nameOf(id)}
          <button type="button" disabled={busy} aria-label={t('role.remove', { name: nameOf(id) })} onClick={() => onChange(ids.filter((x) => x !== id))} className="shrink-0 px-0.5 text-fg-muted hover:text-fg">×</button>
        </span>
      ))}
      {left.length > 0 && (
        <select className={box} aria-label={label} value="" disabled={busy} onChange={(e) => { if (e.target.value) onChange([...ids, e.target.value]); }}>
          <option value="">{add}</option>
          {left.map((o) => <option key={o.id} value={o.id}>{o.name}</option>)}
        </select>
      )}
    </div>
  );
}

export function RoleForm({ agent, answer, mode, onSaved, onReload, onCancel, onDirty }: {
  agent: AgentView;
  answer: RoleAnswer;
  mode: RoleFormMode;
  onSaved: (answer: RoleAnswer) => void;
  onReload: () => void;
  onCancel: () => void;
  onDirty: (dirty: boolean) => void;
}) {
  const t = useT();
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  const channels = useActiveStore((s) => s.channels);
  // 폼은 열 때의 답으로 시작한다 — 그 뒤 다시 읽어도 쓰던 것을 바꾸지 않는다. 그사이 바뀐 역할은 서버가 `seen` 으로 막는다.
  const [{ role, draft, connectors }] = useState(answer);
  const hiddenConnectors = answer.hiddenConnectors;
  const emptyText = t(mode === 'edit' ? 'role.emptyEdit' : 'role.empty');
  const agents = Object.values(accounts).filter((a) => a.kind === 'agent' && !a.deleted && a.id !== agent.id)
    .sort((a, b) => a.handle.localeCompare(b.handle)).map((a) => ({ id: a.id, name: `@${a.handle}` }));
  const keep = mode === 'edit' ? role : null;

  const [duty, setDuty] = useState(role?.duty ?? draft?.duty ?? '');
  const [kind, setKind] = useState<RoleKind | null>(role?.kind ?? null);
  const [groupId, setGroupId] = useState(role?.groupId && groups.some((g) => g.id === role.groupId) ? role.groupId : '');
  const [channelIds, setChannelIds] = useState(role?.channelIds ?? draft?.channelIds ?? []);
  const [repos, setRepos] = useState(role?.repos ?? draft?.repos ?? []);
  const [repo, setRepo] = useState('');
  const [connectorIds, setConnectorIds] = useState(keep ? keep.connectorIds.filter((id) => connectors.some((c) => c.id === id)) : []);
  const [starts, setStarts] = useState<RoleStart[]>(role?.starts ?? []);
  const [accept, setAccept] = useState<RoleAccept | null>(keep?.acceptFrom ?? null);
  const [acceptAgentIds, setAcceptAgentIds] = useState(keep ? keep.acceptAgentIds.filter((id) => agents.some((a) => a.id === id)) : []);
  // 저장된 것 가운데 이 폼이 보낼 수 없는 것 — 말없이 빼지 않고 수를 적는다. 열 때의 답으로 센다(고치기에서만).
  const droppedConnectors = keep ? keep.hiddenConnectors + keep.connectorIds.filter((id) => !connectors.some((c) => c.id === id)).length : 0;
  const [droppedAgents] = useState(keep ? keep.acceptAgentIds.filter((id) => !agents.some((a) => a.id === id)).length : 0);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<RoleFailure | null>(null);

  const now = JSON.stringify([duty, kind, groupId, channelIds, repos, repo, connectorIds, starts, accept, acceptAgentIds]);
  const [first] = useState(now);
  const dirty = now !== first;
  useEffect(() => { onDirty(dirty); }, [dirty, onDirty]);
  useEffect(() => () => { onDirty(false); }, [onDirty]);

  const headRef = useRef<HTMLHeadingElement>(null);
  useEffect(() => { headRef.current?.focus({ preventScroll: true }); headRef.current?.scrollIntoView?.({ block: 'nearest' }); }, []);

  const acceptText = useAcceptText();
  const group = groups.find((g) => g.id === groupId);
  const channelName = (id: string) => { const c = channels.find((x) => x.id === id); return c ? `#${c.name}` : t('role.channel.unknown'); };
  const wanted: RoleAccept | null = kind === 'team' ? 'team_members' : kind === 'personal' ? 'same_owner' : null;
  const typed = repo.trim();
  const missing = !duty.trim() ? 'role.need.duty' : duty.trim().length > DUTY_MAX ? 'role.need.shorter' : kind === null ? 'role.need.kind'
    : kind === 'team' && !groupId ? 'role.need.group' : typed ? 'role.need.repo' : accept === 'listed' && acceptAgentIds.length === 0 ? 'role.need.agents' : null;
  const hidden = role ? role.hiddenChannels : draft?.hiddenChannels ?? 0;

  const pickKind = (k: RoleKind) => {
    setKind(k);
    if (k === 'personal' && accept === 'team_members') setAccept(null);
  };
  const addRepo = () => {
    if (!isRepoName(typed)) return;
    setRepos((r) => (r.includes(typed) ? r : [...r, typed]));
    setRepo('');
  };
  const submit = async () => {
    if (missing || kind === null) return;
    setBusy(true); setFailure(null);
    try {
      onSaved(await getController().putAgentRole(agent.id, {
        seen: role?.version ?? null, duty: duty.trim(), kind, groupId: kind === 'team' ? groupId : null, channelIds, repos, connectorIds, starts,
        acceptFrom: accept, acceptAgentIds: accept === 'listed' ? acceptAgentIds : [],
      }));
    } catch (err) { setFailure(roleFailureOf(err)); setBusy(false); }
  };

  const check = (label: string, on: boolean, toggle: () => void, key: string) => (
    <button key={key} type="button" role="checkbox" aria-checked={on} disabled={busy} onClick={toggle}
      className={`max-w-full rounded-row border px-2 py-0.5 text-left text-meta text-fg [overflow-wrap:anywhere] ${on ? 'border-state-active bg-state-active-surface font-semibold' : 'border-border hover:bg-surface-hover'}`}>
      <span aria-hidden="true">{on ? '✓ ' : '□ '}</span>{label}
    </button>
  );

  return (
    <div data-testid="role-form" className="mt-3 flex flex-col gap-3 break-keep rounded-card border border-border-strong bg-surface p-3">
      <h4 ref={headRef} tabIndex={-1} className="text-body font-semibold text-fg outline-none">{t(mode === 'new' ? 'role.give' : mode === 'edit' ? 'role.form.edit' : 'role.again')}</h4>

      <Part title={t('role.part.what')}>
        <Line label={t('role.duty')} from={!role && draft?.duty ? t('role.from.instructions') : undefined}>
          <textarea aria-label={t('role.duty')} rows={4} value={duty} disabled={busy} onChange={(e) => setDuty(e.target.value)} className={`${input} w-full resize-y`} />
          <p className={hint}>{t('role.duty.hint')}</p>
        </Line>
        <Line label={t('role.kind')}>
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <Segmented<RoleKind> label={t('role.kind')} showLabel={false} value={kind} disabled={busy} onChange={pickKind}
              options={[{ value: 'personal', label: t('role.kind.personal') }, { value: 'team', label: t('role.kind.team') }]} />
            {kind === 'team' && groups.length > 0 && (
              <select className={box} aria-label={t('role.group.pick')} value={groupId} disabled={busy} onChange={(e) => setGroupId(e.target.value)}>
                <option value="">{t('role.group.pick')}</option>
                {groups.map((g) => <option key={g.id} value={g.id}>{t('role.group.of', { group: g.handle, n: g.memberCount })}</option>)}
              </select>
            )}
          </div>
          {kind === 'team' && <p className={hint}>{t(groups.length > 0 ? 'role.group.hint' : 'role.group.none')}</p>}
        </Line>
      </Part>

      <Part title={t('role.part.where')}>
        <Line label={t('role.channels')} from={!role && draft && draft.channelIds.length > 0 ? t('role.from.recent') : undefined}>
          <Chosen ids={channelIds} nameOf={channelName} busy={busy} add={t('role.channel.add')} label={t('role.channel.add')} onChange={setChannelIds}
            options={channels.filter((c) => c.kind === 'standard' && !c.archivedAt).map((c) => ({ id: c.id, name: `#${c.name}` }))} />
          {hidden > 0 && <p data-testid="role-hidden" className={hint}>{t(role ? 'role.channel.hiddenEdit' : 'role.channel.hiddenDraft', { n: hidden })}</p>}
          {channelIds.length === 0 && <p className={hint}>{emptyText}</p>}
        </Line>
        <Line label={t('role.repos')} from={!role && draft && draft.repos.length > 0 ? t('role.from.recent') : undefined}>
          <Chosen ids={repos} nameOf={(r) => r} busy={busy} add="" label="" options={[]} onChange={setRepos} />
          <div className="flex min-w-0 flex-wrap items-center gap-1.5">
            <input aria-label={t('role.repos')} placeholder="owner/name" value={repo} disabled={busy} className={input} onChange={(e) => setRepo(e.target.value)}
              onKeyDown={(e) => { if (e.key === 'Enter' && !e.nativeEvent.isComposing) { e.preventDefault(); addRepo(); } }} />
            <ActionButton size="sm" disabled={busy || !isRepoName(typed)} onClick={addRepo}>{t('role.repo.add')}</ActionButton>
          </div>
          {repos.length === 0 && <p className={hint}>{emptyText}</p>}
        </Line>
        <Line label={t('role.connectors')} from={connectors.length > 0 ? t('role.from.you') : undefined}>
          {connectors.length === 0 ? hiddenConnectors === 0 && <p className={hint}>{t('role.connectors.none')}</p> : (
            <>
              <div className="flex min-w-0 flex-wrap gap-1.5">
                {connectors.map((c) => check(c.name, connectorIds.includes(c.id), () => setConnectorIds(flip(connectorIds, c.id)), c.id))}
              </div>
              {connectorIds.length === 0 && <p className={hint}>{emptyText}</p>}
            </>
          )}
          {hiddenConnectors > 0 && <p data-testid="role-hidden-connectors" className={hint}>{t('role.connectors.hidden', { n: hiddenConnectors })}</p>}
          {droppedConnectors > 0 && <p data-testid="role-dropped-connectors" className={hint}>{t('role.connectors.dropped', { n: droppedConnectors })}</p>}
          {mode === 'again' && role && role.connectorIds.length + role.hiddenConnectors > 0 && (
            <p data-testid="role-old-connectors" className={hint}>{t('role.before', { what: [
              ...role.connectorIds.map((id) => connectors.find((c) => c.id === id)?.name ?? t('role.connector.gone')),
              ...(role.hiddenConnectors > 0 ? [t('role.connectors.hiddenRead', { n: role.hiddenConnectors })] : []),
            ].join(', ') })}</p>
          )}
        </Line>
      </Part>

      <Part title={t('role.part.when')}>
        <div className="flex min-w-0 flex-wrap gap-1.5">
          {STARTS.map((s) => check(t(START_NAME[s]), starts.includes(s), () => setStarts(flip(starts, s)), s))}
        </div>
        <Line label={t('role.accept')} from={t('role.from.you')}>
          <p className={hint}>{t('role.accept.hint')}</p>
          <div role="radiogroup" aria-label={t('role.accept')} className="flex min-w-0 flex-col gap-1.5">
            {ACCEPTS.filter((a) => a !== 'team_members' || kind === 'team').map((a) => (
              <button key={a} type="button" role="radio" aria-checked={accept === a} disabled={busy} data-testid={`role-accept-${a}`} onClick={() => setAccept(a)}
                className={`flex min-w-0 items-start gap-2 rounded-row border px-2.5 py-1.5 text-left text-sub text-fg ${accept === a ? 'border-state-active bg-state-active-surface font-semibold' : 'border-border hover:bg-surface-hover'}`}>
                <span aria-hidden="true">{accept === a ? '●' : '○'}</span>
                <span className="min-w-0 [overflow-wrap:anywhere]">
                  {t(ACCEPT_NAME[a])}
                  {a === wanted && <span className="ml-1.5 whitespace-nowrap rounded border border-state-active px-1 text-meta font-semibold text-state-active">{t('role.recommended')}</span>}
                  {a === 'team_members' && group && <span className="block text-meta font-normal text-fg-muted">{t('role.accept.teamHint', { group: group.handle })}</span>}
                </span>
              </button>
            ))}
          </div>
          {accept === 'listed' && (
            <Chosen ids={acceptAgentIds} nameOf={(id) => agents.find((a) => a.id === id)?.name ?? t('role.agent.gone')} options={agents} busy={busy}
              add={t('role.agent.add')} label={t('role.agent.add')} onChange={setAcceptAgentIds} />
          )}
          {accept === 'listed' && droppedAgents > 0 && <p data-testid="role-dropped-agents" className={hint}>{t('role.agent.dropped', { n: droppedAgents })}</p>}
          {mode === 'again' && role && <p data-testid="role-old-accept" className={hint}>{t('role.before', { what: acceptText(role) })}</p>}
        </Line>
      </Part>

      {failure && (
        <Note tone={failure === 'unsure' ? 'unsure' : failure === 'busy' ? 'wait' : 'warn'} role="alert" testId="role-form-failed">
          {t(FAILURE_TEXT[failure])}
          {(failure === 'changed' || failure === 'unsure' || failure === 'gone') && <div className="mt-1"><ActionButton size="sm" onClick={onReload}>{t('role.reload')}</ActionButton></div>}
        </Note>
      )}
      <div className="flex min-w-0 flex-wrap items-center gap-2 border-t border-border pt-3">
        <p data-testid="role-form-sum" className="min-w-0 flex-1 basis-52 text-meta text-fg-muted">
          {missing ? t(missing) : accept === null && <><b className="text-warning">! {t('role.accept.unset')}</b> {t(mode === 'edit' ? 'role.accept.unsetSaveEdit' : 'role.accept.unsetSave')}</>}
        </p>
        <ActionButton disabled={busy} onClick={onCancel}>{t('role.cancel')}</ActionButton>
        <ActionButton variant="primary" data-testid="role-form-save" busy={busy} disabled={missing !== null} onClick={() => { void submit(); }}>
          {t(mode === 'new' ? 'role.give' : mode === 'edit' ? 'role.form.save' : 'role.again')}
        </ActionButton>
      </div>
    </div>
  );
}
