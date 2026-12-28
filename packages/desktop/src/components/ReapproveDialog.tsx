import { useEffect, useState } from 'react';
import type { OperatorView } from '@harkroom/shared';
import { getController } from '../state/controller';
import type { PausedChange, SecretGrantView } from '../lib/api';
import { useLocale, useT } from '../i18n/useT';
import { ConfirmDialog } from './ConfirmDialog';
import { Mark } from './settings/rows';

/** 확인 창이 읽는 칸 — 설정의 허락 줄과 정지 카드의 줄이 같은 창을 쓴다. */
export type ReapproveGrant = Pick<SecretGrantView, 'agentId' | 'channelId' | 'operatorId' | 'suspendReason' | 'changedFields' | 'lastChangedAt'>;

/** 한국어 주격 조사 — 받침이 있으면 「이」, 없으면 「가」(「지시문이」·「작업 디렉터리가」). 한글이 아니면 「가」. */
function josa(word: string): string {
  const c = word.charCodeAt(word.length - 1);
  return c >= 0xac00 && c <= 0xd7a3 && (c - 0xac00) % 28 !== 0 ? '이' : '가';
}

/** 바뀐 칸 이름을 사람 말로. 모르는 칸은 이름 그대로 둔다. */
export function fieldLabel(t: ReturnType<typeof useT>, f: string): string {
  const key = `secrets.field.${f}`;
  const v = t(key as Parameters<typeof t>[0]);
  return v === key ? f : v;
}

/**
 * 정지 사유를 사람 말로(designer 시안 v1 ②). 바뀐 칸은 둘까지 잇고 셋부터는 「지시문 외 2개」. 바뀐 칸 기록이 없는 줄
 * (#1499 앞에 멈춘 줄)은 「에이전트 설정이 바뀜」. 모르는 사유는 원문 그대로.
 */
export function pausedReason(t: ReturnType<typeof useT>, locale: string, g: Pick<SecretGrantView, 'suspendReason' | 'changedFields'>): string {
  switch (g.suspendReason) {
    case 'definition_changed': {
      const fields = (g.changedFields ?? []).map((f) => fieldLabel(t, f));
      if (fields.length === 0) return t('secrets.pausedDefinition');
      // 둘은 한국어는 「·」, 그 밖은 「 and 」로 잇는다(designer n1).
      const text = fields.length <= 2 ? fields.join(locale === 'ko' ? '·' : ' and ') : t('secrets.pausedFieldsMore', { first: fields[0]!, n: String(fields.length - 1) });
      // 조사는 한국어만 붙인다 — 다른 사전도 같은 자리표시자를 써야 해서(i18n 시험) 빈 값으로 넘긴다.
      return t('secrets.pausedFields', { fields: text, josa: locale === 'ko' ? josa(text) : '' });
    }
    case 'assignment_changed': return t('secrets.pausedAssignment');
    case 'agent_disabled': return t('secrets.pausedDisabled');
    default: return g.suspendReason ?? '';
  }
}

/** 바뀐 칸 이름표. */
export function FieldChip({ field }: { field: string }) {
  const t = useT();
  return <span className="rounded-sm bg-surface-sunken px-1.5 font-semibold text-fg">{fieldLabel(t, field)}</span>;
}

/**
 * [다시 허락] 확인창(designer 시안 v1 ③). 「바뀐 에이전트를 다시 믿는다」는 판단이라 한 번 멈춰 보여 준다 — 위험 조작이
 * 아니라 주 버튼. 멈춘 뒤 바뀐 칸(이름만 — 지시문 본문 같은 값은 서버도 주지 않는다), 범위 그대로 한 줄, 기기에 묶인 줄이면
 * **어느 머신에 묶이는지 이름**(배정이 바뀌었으면 옛 머신은 취소선). 머신 이름은 `GET /operators` 와 에이전트 배정에서 찾는다.
 * 머신은 `lastChangedAt` 이 바뀔 때마다 다시 읽고, 이름을 보이지 못하면(읽는 중·읽지 못함·목록에 없음) [다시 허락]을 잠근다.
 * 배정이 없을 때만 「지금 배정된 머신」으로 쓰고 열어 둔다 — 누르면 서버가 `not_assigned` 로 까닭을 준다.
 */
export function ReapproveDialog({ secretName, grant, changes, newSince = null, locked = false, again, error, busy, nameOf, channelLabel, onOpenAgent, onCancel, onConfirm }: {
  secretName: string; grant: ReapproveGrant; again: boolean;
  /** 멈춘 뒤의 기록 — 고친 사람과 시각. 없으면(옛 서버) 칸 이름만 보인다. 새것이 앞이다. */
  changes?: PausedChange[];
  /** 이 시각 뒤의 기록에 「새로 바뀜」을 붙인다 — 창을 연 사이 또 바뀐 것. */
  newSince?: string | null;
  /** 최신 상태를 읽는 중 — [다시 허락]을 잠근다. */
  locked?: boolean; error: string | null; busy: boolean;
  nameOf(id: string): string; channelLabel(id: string): string; onOpenAgent?: (agentId: string) => void;
  onCancel(): void; onConfirm(): void;
}) {
  const t = useT();
  const locale = useLocale();
  // 어느 상태에서 읽은 머신인지 함께 둔다 — 상태가 바뀐 그 렌더부터 앞서 읽은 이름을 쓰지 않는다.
  const machineKey = `${grant.agentId}|${grant.operatorId ?? ''}|${grant.lastChangedAt ?? ''}`;
  const [got, setGot] = useState<{ key: string; failed: boolean; nowId: string | null; now: OperatorView | null; before: OperatorView | null } | null>(null);
  const machine = got?.key === machineKey ? got : null;
  /** 배정은 있는데 내 목록에 없는 머신. */
  const hidden = !!machine?.nowId && !machine.now;
  const machineLocked = !!grant.operatorId && (machine === null || machine.failed || hidden);
  useEffect(() => {
    if (!grant.operatorId) return;
    let live = true;
    void Promise.all([getController().operators(), getController().listAgents()]).then(([ops, agents]) => {
      if (!live) return;
      const agent = agents.find((a) => a.id === grant.agentId);
      // 에이전트가 목록에 없으면 배정이 없는 것인지 알 수 없다 — 읽지 못한 것으로 친다.
      if (!agent) throw new Error('agent not listed');
      const nowId = agent.assignment?.operatorId ?? null;
      setGot({ key: machineKey, failed: false, nowId, now: ops.find((o) => o.id === nowId) ?? null, before: ops.find((o) => o.id === grant.operatorId) ?? null });
    // 읽기가 실패하면 「…」에 멈추지 말고(security n3) 읽지 못했다고 말한 채 잠가 둔다.
    }).catch(() => { if (live) setGot({ key: machineKey, failed: true, nowId: null, now: null, before: null }); });
    return () => { live = false; };
  }, [grant.agentId, grant.operatorId, machineKey]);
  const fields = grant.changedFields ?? [];
  const channels = grant.channelId ? channelLabel(grant.channelId) : t('secrets.allChannels');
  // 읽는 동안은 「…」 — 다른 말이 먼저 보였다가 이름으로 바뀌지 않게(designer n2).
  const nowName = machine === null ? '…' : machine.now?.name
    ?? t(machine.failed ? 'secrets.reapproveMachineFailed' : hidden ? 'secrets.reapproveMachineHidden' : 'secrets.reapproveMachineUnknown');
  const moved = !!machine?.nowId && machine.nowId !== grant.operatorId;
  const [pre, post] = (grant.operatorId
    ? t(moved ? 'secrets.reapproveMove' : 'secrets.reapproveBind', { channels, machine: '\u0001' })
    : t('secrets.reapproveAny', { channels })).split('\u0001');
  // 기록은 멈춰 있는 동안 계속 쌓인다 — 길면 이 목록만 줄어들어 스크롤되고, 나머지는 늘 보인다.
  const long = !locked && (changes?.length ?? 0) > 3;
  const detail = (
    <div className="flex min-h-0 flex-col gap-2.5 text-meta" data-testid="secret-reapprove-detail">
      {again && <div role="alert" data-testid="secret-reapprove-again"><Mark kind="attention">{t('secrets.reapproveChangedAgain')}</Mark></div>}
      <div className={long ? 'flex min-h-[7.5rem] flex-col' : 'shrink-0'}>
        <div className="mb-1 text-fg-subtle">
          {grant.lastChangedAt && !changes?.length ? t('secrets.reapproveChangedAt', { when: new Date(grant.lastChangedAt).toLocaleString(locale) }) : t('secrets.reapproveChanged')}
        </div>
        {locked ? <p className="text-fg-muted">…</p> : changes && changes.length > 0 ? (
          <ul className={`flex flex-col gap-1.5 ${long ? 'min-h-0 overflow-y-auto' : ''}`} data-testid="secret-reapprove-changes"
            tabIndex={long ? 0 : undefined} aria-label={long ? t('secrets.reapproveChanged') : undefined}>
            {changes.map((c, i) => (
              <li key={`${c.at}:${i}`} className="flex shrink-0 flex-wrap items-center gap-1.5">
                <span className="font-medium text-fg">{c.actorId ? nameOf(c.actorId) : c.actorHandle ?? '?'}</span>
                {c.fields.map((f) => <FieldChip key={f} field={f} />)}
                <span className="text-fg-muted">{new Date(c.at).toLocaleString(locale, { dateStyle: 'medium', timeStyle: 'short' })}</span>
                {newSince !== null && c.at > newSince && <Mark kind="attention">{t('pause.newChange')}</Mark>}
              </li>
            ))}
          </ul>
        ) : fields.length > 0 ? (
          <div className="flex flex-wrap gap-1.5" data-testid="secret-reapprove-fields">
            {fields.map((f) => <FieldChip key={f} field={f} />)}
          </div>
        ) : (
          <p className="text-fg-muted" data-testid="secret-reapprove-norecord">
            {grant.suspendReason === 'definition_changed' ? t('secrets.reapproveNoRecord') : pausedReason(t, locale, grant)}
          </p>
        )}
      </div>
      <div>
        <div className="mb-1 text-fg-subtle">{t('secrets.reapproveScope')}</div>
        <p className="text-fg" data-testid="secret-reapprove-scope">
          {pre}
          {post !== undefined && (
            <>
              {moved && machine?.before && <><s className="font-mono text-fg-subtle">{machine.before.name}</s> </>}
              <span className={machine?.now ? 'font-mono font-medium' : 'font-medium'}>{nowName}</span>
              {post}
            </>
          )}
        </p>
      </div>
      <p className="rounded-row bg-surface-sunken px-2.5 py-2 text-fg-muted">{t('secrets.reapproveNote')}</p>
      {onOpenAgent && (
        <button type="button" className="self-start text-link hover:underline" data-testid="secret-reapprove-open-agent"
          onClick={() => { onCancel(); onOpenAgent(grant.agentId); }}>{t('secrets.openAgentSettings')} ↗</button>
      )}
    </div>
  );
  return (
    <ConfirmDialog
      title={t('secrets.reapproveTitle', { agent: nameOf(grant.agentId), name: secretName })}
      detail={detail}
      detailKind="fit"
      confirmLabel={t('secrets.reapprove')}
      cancelLabel={t('secrets.cancel')}
      solid
      busy={busy}
      confirmDisabled={locked || machineLocked}
      error={error ?? (!grant.operatorId ? null : machine?.failed ? t('pause.loadFailed') : hidden ? t('pause.machineHidden') : null)}
      onCancel={onCancel}
      onConfirm={onConfirm}
    />
  );
}
