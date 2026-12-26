import { useCallback, useEffect, useState } from 'react';
import type { AccountView, Capability, GrantRow, Role } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n';
import { errorText } from '../../lib/errorText';
import { Button, Switch } from './primitives';
import { ChoiceSeg, ConfirmBand } from './rows';

/**
 * 멤버와 그룹 › **한 사람의 역할·권한**. 사람 줄을 펼치면 그 아래에 선다(설정 10판).
 *
 * 화면은 서버 규칙을 **비추기만** 한다 — 판정은 서버(`grantRoutes.ts`)가 한다:
 *
 * | 보는 사람 | 역할 | 권한 스위치 |
 * |---|---|---|
 * | owner | owner 를 뺀 모든 사람의 admin/member/guest | member 의 넷 |
 * | admin | member↔guest 만(admin 줄은 잠금 — 「admin 임명·해제는 owner 만」) | member 의 넷 |
 * | member·guest | 읽기 전용 | 읽기 전용(남의 grant 는 서버가 안 보여 준다 — 자기 것만) |
 *
 * 권한은 **전역 grant 로 뜻이 있는 넷**만 그린다. `operator.register` 는 member 기본이라 잠긴 줄로 보인다.
 * `repo.merge`·`api.call`·`secret.create`·`tool.allow` 는 에이전트에게 주는 것이고, `member.reset_password` 는
 * 역할로만 갖는다 — 사람 칸에 그리지 않는다.
 */
export const MEMBER_CAPS: readonly { cap: Capability; label: MessageKey; hint?: MessageKey }[] = [
  { cap: 'agent.create', label: 'members.cap.agentCreate', hint: 'members.cap.agentCreateHint' },
  { cap: 'channel.create', label: 'members.cap.channelCreate', hint: 'members.cap.channelCreateHint' },
  { cap: 'team.create', label: 'members.cap.teamCreate', hint: 'members.cap.teamCreateHint' },
  { cap: 'member.invite', label: 'members.cap.invite', hint: 'members.cap.inviteHint' },
];

export const ROLE_NAME: Record<Role, MessageKey> = {
  owner: 'members.role.owner', admin: 'members.role.admin', member: 'members.role.member', guest: 'members.role.guest',
};
const ROLE_ORDER: readonly Exclude<Role, 'owner'>[] = ['guest', 'member', 'admin'];

/** 이 사람이 이 사람의 역할을 무엇으로 바꿀 수 있나 — 서버 `PUT /accounts/:id/role` 의 규칙을 그대로. */
export function roleChoices(viewer: AccountView | null, target: AccountView): Set<Exclude<Role, 'owner'>> {
  const none = new Set<Exclude<Role, 'owner'>>();
  if (!viewer || target.role === 'owner' || viewer.id === target.id && viewer.role !== 'owner') return none;
  if (viewer.role === 'owner') return new Set(['admin', 'member', 'guest']);
  if (viewer.role === 'admin' && target.role !== 'admin') return new Set(['member', 'guest']);
  return none;
}

/** 전역 grant 를 줄 수 있나 — 서버는 admin 만 준다. 대상이 member 일 때만 뜻이 있다(admin 은 다 있고, guest 는 안 받는다). */
export function canEditCaps(viewer: AccountView | null, target: AccountView): boolean {
  return viewer?.isAdmin === true && target.role === 'member';
}

type GrantState = { kind: 'loading' } | { kind: 'ready'; caps: Set<Capability> } | { kind: 'hidden' } | { kind: 'error' };

export function MemberAccessPanel({ person, me }: { person: AccountView; me: AccountView | null }) {
  const t = useT();
  const [grants, setGrants] = useState<GrantState>({ kind: 'loading' });
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmAdmin, setConfirmAdmin] = useState(false);
  // 남의 grant 는 admin 만 읽는다(서버 403) — 묻지도 않는다. 자기 것은 누구나 읽는다.
  const canRead = me?.isAdmin === true || me?.id === person.id;
  const needCaps = person.role === 'member';

  const reload = useCallback(async () => {
    if (!needCaps) return;
    if (!canRead) { setGrants({ kind: 'hidden' }); return; }
    try {
      const rows: GrantRow[] = await getController().listGrants(person.id);
      // 서버 판정(`hasGrant`)과 같은 줄만 켜진 것으로 본다 — 전역이고, 멈추지 않았고, 만료가 안 지난 것(security n2).
      const now = Date.now();
      setGrants({ kind: 'ready', caps: new Set(rows
        .filter((r) => r.scope === '' && !r.suspendedAt && (r.expiresAt == null || Date.parse(r.expiresAt) > now))
        .map((r) => r.capability)) });
    } catch { setGrants({ kind: 'error' }); }
  }, [person.id, needCaps, canRead]);

  useEffect(() => { setGrants({ kind: 'loading' }); setError(null); setConfirmAdmin(false); void reload(); }, [reload]);

  const choices = roleChoices(me, person);
  const capsEditable = canEditCaps(me, person);

  const changeRole = async (role: Exclude<Role, 'owner'>) => {
    setBusy('role');
    setError(null);
    try {
      await getController().setRole(person.id, role);
      // 디렉터리의 `role` 은 `grant.changed` 로도 다시 읽히지만, 소켓을 기다리지 않고 바로 맞춘다.
      await getController().refreshAccounts({ force: true }).catch(() => undefined);
      setConfirmAdmin(false);
    } catch (e) {
      setError(t('members.save.failed', { reason: errorText(e, t) }));
    } finally { setBusy(null); }
  };

  const toggleCap = async (cap: Capability, on: boolean) => {
    if (grants.kind !== 'ready') return;
    const prev = grants.caps;
    // 바로 그린다 — 실패하면 원래 값으로 돌리고 위에 알린다(시안 「저장 실패」).
    const next = new Set(prev);
    if (on) next.add(cap); else next.delete(cap);
    setGrants({ kind: 'ready', caps: next });
    setBusy(cap);
    setError(null);
    try {
      if (on) await getController().putGrant(person.id, { capability: cap, scope: '', expiresAt: null });
      else await getController().deleteGrant(person.id, cap, '');
    } catch (e) {
      setGrants({ kind: 'ready', caps: prev });
      setError(t('members.save.failed', { reason: errorText(e, t) }));
    } finally { setBusy(null); }
  };

  const name = person.displayName || person.handle;
  /**
   * 고를 수 있는 역할만 칸으로 낸다 — 못 고르는 칸을 잠가 두지 않고, 왜 없는지를 옆에 적는다. 하나도 못 바꾸면
   * 지금 역할을 글로만 적는다.
   */
  const options = ROLE_ORDER.filter((r) => r === person.role || choices.has(r)).map((r) => ({ value: r, label: t(ROLE_NAME[r]) }));
  const roleNote = person.role === 'owner' ? t('members.role.ownerFixed')
    : me?.role === 'admin' && person.role === 'admin' ? t('members.role.ownerOnlyAdmin')
      : me?.role === 'admin' ? t('members.role.ownerOnlyPromote')
        : !me?.isAdmin ? t('members.role.readOnly') : null;
  const heading = 'mb-1 text-meta font-semibold text-fg-muted';

  return (
    <div data-testid="member-access" className="space-y-4">
      {error && <p role="alert" className="text-meta text-danger">{error}</p>}
      <div>
        <h4 className={heading}>{t('members.role.title')}</h4>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5" aria-busy={busy === 'role' || undefined}>
          {choices.size > 0 && person.role !== 'owner' ? (
            <ChoiceSeg<Exclude<Role, 'owner'>>
              label={t('members.role.of', { name })}
              value={person.role}
              options={options}
              onChange={(role) => {
                if (busy !== null) return;
                // 관리자는 전역 권한을 전부 받는다 — 올리기만 한 번 더 묻는다. 내리기·멤버↔손님은 되돌리기 쉽다.
                if (role === 'admin' && person.role !== 'admin') { setConfirmAdmin(true); return; }
                setConfirmAdmin(false);
                if (role !== person.role) void changeRole(role);
              }}
            />
          ) : person.role && <span className="font-medium text-fg">{t(ROLE_NAME[person.role])}</span>}
          {roleNote && <span className="break-keep text-meta text-fg-muted">{roleNote}</span>}
        </div>
        {confirmAdmin && (
          <div className="mt-2 rounded-card border border-border-strong">
            <ConfirmBand
              testId="member-promote"
              label={t('members.promote.title', { name })}
              actions={(
                <>
                  <Button disabled={busy === 'role'} onClick={() => { setConfirmAdmin(false); setError(null); }}>{t('members.promote.cancel')}</Button>
                  <Button variant="solid" disabled={busy === 'role'} onClick={() => void changeRole('admin')}>{t('members.promote.confirm')}</Button>
                </>
              )}
            >
              <b>{t('members.promote.title', { name })}</b> {t('members.promote.body')} {t('members.promote.memberInstead')}
            </ConfirmBand>
          </div>
        )}
      </div>
      <div data-testid="member-access-caps">
        <h4 className={heading}>{t(me?.id === person.id ? 'members.cap.mine' : 'members.cap.title')}</h4>
        {person.role === 'owner' || person.role === 'admin' ? (
          <p className="text-fg">{canRead ? t('members.cap.allByRole', { role: t(ROLE_NAME[person.role]) }) : t('members.cap.adminOnly')}</p>
        ) : person.role === 'guest' ? (
          <p className="break-keep text-fg-muted">{t(me?.isAdmin ? 'members.cap.guestNone' : me?.id === person.id ? 'members.cap.guestMe' : 'members.cap.adminOnly')}</p>
        ) : grants.kind === 'hidden' ? (
          <p className="text-fg-muted">{t('members.cap.adminOnly')}</p>
        ) : grants.kind === 'error' ? (
          <p role="alert" className="text-danger">{t('members.cap.loadFailed')}</p>
        ) : grants.kind === 'loading' ? (
          <p className="text-fg-muted">{t('common.loading')}</p>
        ) : !capsEditable ? (
          // 못 바꾸는 사람에게는 스위치를 잠가 두지 않고 있고 없음을 글로 적는다.
          <>
            <ul className="flex flex-wrap gap-x-4 gap-y-1">
              {MEMBER_CAPS.map(({ cap, label }) => (
                <li key={cap} data-testid={`member-has-${cap}`} data-on={grants.caps.has(cap)} className={grants.caps.has(cap) ? 'text-fg' : 'text-fg-muted'}>
                  <span aria-hidden>{grants.caps.has(cap) ? '✓ ' : '– '}</span>{t(label)}{!grants.caps.has(cap) && ` · ${t('members.cap.none')}`}
                </li>
              ))}
              <li className="text-fg"><span aria-hidden>✓ </span>{t('members.cap.operatorRegister')} · {t('members.cap.memberDefault')}</li>
            </ul>
            <p className="mt-1 text-meta text-fg-muted">{t('members.cap.askAdmin')}</p>
          </>
        ) : (
          <ul className="divide-y divide-border">
            {MEMBER_CAPS.map(({ cap, label, hint }) => (
              <li key={cap} className="flex items-center gap-3 py-2">
                <span className="min-w-0 flex-1 break-keep">
                  <span className="block font-medium text-fg">{t(label)}</span>
                  {hint && <span className="block text-meta text-fg-muted">{t(hint)}</span>}
                </span>
                <Switch
                  testId={`member-access-cap-${cap}`}
                  ariaLabel={t(label)}
                  checked={grants.caps.has(cap)}
                  disabled={busy !== null}
                  onChange={(on) => void toggleCap(cap, on)}
                />
              </li>
            ))}
            <li className="flex flex-wrap items-center gap-3 py-2">
              <span className="min-w-0 flex-1 break-keep">
                <span className="block font-medium text-fg">{t('members.cap.operatorRegister')}</span>
                <span className="block text-meta text-fg-muted">{t('members.cap.operatorRegisterHint')}</span>
              </span>
              <span className="text-meta font-medium text-fg-muted"><span aria-hidden>✓ </span>{t('members.cap.memberDefault')}</span>
            </li>
          </ul>
        )}
      </div>
    </div>
  );
}
