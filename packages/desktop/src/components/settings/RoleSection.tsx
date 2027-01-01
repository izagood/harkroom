/**
 * 권한 탭의 「역할」 — 시키지 않아도 스스로 해도 되는 일의 범위. 지금은 **적어 두기만** 한다. 그 사실이 제목 옆에 늘 보인다.
 *
 * 고치고 거두는 버튼은 서버가 준 값(`canEdit`·`canRevoke`)으로만 선다. 못 읽은 것을 「역할이 없다」로 그리지 않는다.
 */
import { useEffect, useState, type ReactNode } from 'react';
import type { AgentView, RoleAnswer, RoleView } from '@harkroom/shared';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';
import { useLocale, useT } from '../../i18n/useT';
import { roleFailureOf, type RoleFailure, type RoleState } from '../../lib/agentRole';
import { ConfirmDialog } from '../ConfirmDialog';
import { ActionButton } from '../ui/ActionButton';
import { RoleForm, type RoleFormMode } from './RoleForm';
import { FAILURE_TEXT, START_NAME, STOPPED_TEXT, useAcceptText } from './RoleParts';
import { Note } from './UseGrantParts';

export function RoleSection({ agent, state, reload, onAnswer, onDirty, disabled = false }: {
  agent: AgentView;
  state: RoleState;
  reload: () => Promise<void>;
  /** 저장하거나 거둔 뒤 서버가 준 새 답. */
  onAnswer: (answer: RoleAnswer) => void;
  onDirty: (dirty: boolean) => void;
  disabled?: boolean;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const [form, setForm] = useState<RoleFormMode | null>(null);
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<RoleFailure | null>(null);
  // 폼을 연 채 다시 읽기가 실패해도 앞의 답으로 폼과 쓰던 글을 둔다. 저장이 어긋나는 것은 서버가 `seen` 으로 막는다.
  const [last, setLast] = useState<RoleAnswer | null>(null);
  useEffect(() => { if (state.kind === 'ready') setLast(state.answer); }, [state]);
  // 처음 읽는 동안은 그리지 않는다 — 길이 없는 서버인지 아직 모른다.
  if (state.kind === 'off' || state.kind === 'checking') return null;

  const who = (id: string | null) => (id && accounts[id] ? `@${accounts[id]!.handle}` : t('role.someone'));
  const day = (iso: string) => new Date(iso).toLocaleDateString(locale, { year: 'numeric', month: 'long', day: 'numeric' });
  const answer = state.kind === 'ready' ? state.answer : null;
  const role = answer?.role ?? null;
  const shown = answer ?? last;
  const open = (mode: RoleFormMode) => { setFailure(null); setForm(mode); };
  const revoke = async () => {
    setBusy(true); setFailure(null);
    try { onAnswer(await getController().revokeAgentRole(agent.id)); setAsking(false); } catch (err) { setFailure(roleFailureOf(err)); } finally { setBusy(false); }
  };

  return (
    <section data-testid="agent-role" className="break-keep rounded-row border border-border p-3">
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        <h3 className="text-body font-semibold text-fg">{t('role.heading')}</h3>
        {answer?.usedForDecisions !== true && <span data-testid="role-record-only" className="rounded-full border border-dashed border-border-strong px-2 text-meta text-fg-muted">{t('role.recordOnly')}</span>}
        {answer && !form && (
          <span className="ml-auto flex flex-wrap gap-1.5">
            {answer.canEdit && (
              <ActionButton size="sm" data-testid="role-open" disabled={disabled} onClick={() => open(!role ? 'new' : role.stopped ? 'again' : 'edit')}>
                {t(!role ? 'role.give' : role.stopped ? 'role.again' : 'role.edit')}
              </ActionButton>
            )}
            {role && answer.canRevoke && <ActionButton size="sm" variant="danger" data-testid="role-revoke" disabled={disabled} onClick={() => { setFailure(null); setAsking(true); }}>{t('role.revoke')}</ActionButton>}
          </span>
        )}
      </div>
      <p className="mt-1 text-meta text-fg-subtle">{t('role.note')}{answer?.usedForDecisions !== true && ` ${t('role.noteRecordOnly')}`}</p>

      {state.kind === 'error' && !form && (
        <div className="mt-2"><Note tone="warn" role="alert" testId="role-error">
          <b>{t('role.readFailed')}</b> {t('role.readFailedHint')}
          <div className="mt-1"><ActionButton size="sm" onClick={() => { void reload(); }}>{t('role.reload')}</ActionButton></div>
        </Note></div>
      )}
      {answer && !role && !form && (
        <div data-testid="role-none" className="mt-2">
          <p className="text-sub font-semibold text-fg">{t('role.none')}</p>
          <p className="text-meta text-fg-muted">{t('role.noneHint')}{!answer.canEdit && ` ${t('role.noneOwnerOnly')}`}</p>
          {answer.last && <p data-testid="role-last" className="mt-1 text-meta text-fg-muted">{t(answer.last.reason === 'owner_changed' ? 'role.last.owner' : 'role.last.revoked', { who: who(answer.last.closedBy), day: day(answer.last.closedAt) })}</p>}
        </div>
      )}
      {role && !form && (
        <div className="mt-2 flex flex-col gap-2">
          {role.stopped && <Note tone="warn" testId="role-stopped"><b>{t('role.stopped')}</b> {t(STOPPED_TEXT[role.stopped], { who: who(role.grantedBy) })}</Note>}
          {role.instructionsChanged && !role.stopped && <Note tone="warn" testId="role-instructions-changed"><b>{t('role.instructionsChanged')}</b> {t('role.instructionsChangedHint')}{answer!.canEdit && ` ${t('role.instructionsChangedClear')}`}</Note>}
          {role.stopped ? (
            <details><summary className="cursor-pointer text-meta text-fg-muted">{t('role.stopped.show')}</summary><div className="mt-2"><RoleRows role={role} connectors={answer!.connectors} /></div></details>
          ) : <RoleRows role={role} connectors={answer!.connectors} />}
          <p data-testid="role-by" className="text-meta text-fg-muted">{t('role.by', { who: who(role.grantedBy), day: day(role.grantedAt) })}</p>
        </div>
      )}
      {shown && form && (
        <RoleForm agent={agent} answer={shown} mode={form} onDirty={onDirty} onCancel={() => setForm(null)}
          onReload={() => { setForm(null); void reload(); }} onSaved={(a) => { setForm(null); onAnswer(a); }} />
      )}
      {asking && (
        <ConfirmDialog title={t('role.revoke.title', { agent: agent.handle })} detail={t('role.revoke.detail')} detailKind="note" confirmLabel={t('role.revoke')} cancelLabel={t('role.cancel')}
          danger busy={busy} error={failure ? t(FAILURE_TEXT[failure]) : null} onConfirm={() => { void revoke(); }} onCancel={() => setAsking(false)} />
      )}
    </section>
  );
}

function RoleRows({ role, connectors }: { role: RoleView; connectors: RoleAnswer['connectors'] }) {
  const t = useT();
  const groups = useActiveStore((s) => s.groups);
  const channels = useActiveStore((s) => s.channels);
  const acceptText = useAcceptText();
  const group = groups.find((g) => g.id === role.groupId);
  const none = <span className="text-fg-muted">✗ {t('role.nothing')}</span>;
  const places = [
    ...role.channelIds.map((id) => { const c = channels.find((x) => x.id === id); return c ? `#${c.name}` : t('role.channel.unknown'); }),
    ...(role.hiddenChannels > 0 ? [t('role.channel.hiddenRead', { n: role.hiddenChannels })] : []),
  ];
  const services = [
    ...role.connectorIds.map((id) => connectors.find((c) => c.id === id)?.name ?? t('role.connector.gone')),
    ...(role.hiddenConnectors > 0 ? [t('role.connectors.hiddenRead', { n: role.hiddenConnectors })] : []),
  ];
  const row = (label: string, body: ReactNode, id: string) => (
    <div key={id} data-testid={`role-row-${id}`} className="grid grid-cols-[6.5rem_minmax(0,1fr)] gap-2 border-t border-border px-2.5 py-1.5 first:border-t-0">
      <dt className="text-fg-muted">{label}</dt><dd className="min-w-0 text-fg [overflow-wrap:anywhere]">{body}</dd>
    </div>
  );
  return (
    <dl className="rounded-row border border-border text-sub">
      {row(t('role.duty'), <span className="whitespace-pre-wrap">{role.duty}</span>, 'duty')}
      {row(t('role.kind'), role.kind === 'personal' ? t('role.kind.personal')
        : `${t('role.kind.team')} · ${group ? t('role.group.of', { group: group.handle, n: group.memberCount }) : t('role.group.gone')}`, 'kind')}
      {row(t('role.channels'), places.length > 0 ? places.join(', ') : none, 'channels')}
      {row(t('role.repos'), role.repos.length > 0 ? role.repos.join(', ') : none, 'repos')}
      {row(t('role.connectors'), services.length > 0 ? services.join(', ') : none, 'connectors')}
      {row(t('role.starts'), (['schedule', 'automation'] as const).map((s) => (
        <span key={s} className={`mr-3 ${role.starts.includes(s) ? '' : 'text-fg-muted'}`}>{role.starts.includes(s) ? '✓' : '✗'} {t(START_NAME[s])}</span>
      )), 'starts')}
      {row(t('role.accept.short'), role.acceptFrom === null ? <><b className="text-warning">! {t('role.accept.unsetRead')}</b> · {t('role.accept.unsetSame')}</>
        : <>{role.acceptFrom === 'none' ? '✗' : '✓'} {acceptText(role)}</>, 'accept')}
    </dl>
  );
}
