import { useEffect, useMemo, useState } from 'react';
import type { AccountView } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { useT } from '../../i18n/useT';
import { errorText } from '../../lib/errorText';
import { hasCapability } from '../../lib/capabilities';
import { presenceView, PRESENCE_LABEL } from '../../lib/presenceView';
import { initialOf } from '../CommunitySwitcher';
import { StatusMark } from '../Identity';
import { canIssueResetCode, loginIdsSupported, ResetCodeButton, resetSupported } from '../PasswordReset';
import { SettingsPage } from './primitives';
import { Chevron, ChoiceSeg, LoadError, Mark, SettingBox, SettingRow, Skeleton, Tag } from './rows';
import { HandleGroupsPanel } from './HandleGroupsSettings';
import { InviteMailPanel, inviteMailSupported, TokenInvite, useInviteTodo } from './InviteMail';
import { MemberAccessPanel, ROLE_NAME } from './MemberAccessPanel';
import type { MembersTab } from './sections';

/**
 * 설정 › 커뮤니티 › **멤버와 그룹**(설정 10판). 사람 목록 · 초대 · 사람 묶음, 세 화면을 탭 세 개로 모았다.
 *
 * - 멤버 목록은 **모두가 본다.** `GET /accounts` 는 `requireAccount` 라 새로 드러나는 것이 없다. 에이전트는 여기 안
 *   그린다 — 「에이전트」가 그 자리다.
 * - 초대 탭은 누구에게나 있지만, `member.invite` 가 없으면 **왜 못 하는지 한 줄만** 선다. 보낸 초대 목록도 묻지
 *   않는다 — 받는 사람 주소가 거기 있다. 판정은 서버(`requireCap('member.invite')`)가 한다.
 * - 그룹 탭은 목록까지 모두가 보고, 명단과 고치기는 관리자만이다.
 *
 * 탭을 옮기면 앞 탭은 사라진다 — 초대 탭에서 만든 초대 코드도 그때 화면에서 없어진다.
 *
 * `SectionId` 는 `'invite'` 그대로 둔다. 바깥 배선과 저장된 위치가 그 값을 들고 있고, 사람이 읽는 것은 id 가
 * 아니라 `settings.nav.invite` 의 이름이다.
 */
export function InviteSettings({ initialTab = 'people' }: { initialTab?: MembersTab } = {}) {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  const serverVersion = useActiveStore((s) => s.serverVersion?.version ?? null);
  const [tab, setTab] = useState<MembersTab>(initialTab);
  const canInvite = hasCapability(me, 'member.invite');
  // 초대 메일·보낸 초대 목록(서버 0.4.280~). 옛 서버는 코드 한 번 보이기만 — 하한을 올리지 않는다.
  const mailUi = inviteMailSupported(serverVersion);
  const [todo, setTodo] = useInviteTodo(canInvite && mailUi);

  // 둘로 가르면 "아직 안 왔다" 가 "아무도 없다" 로 보인다 — 그래서 세 갈래다.
  const [load, setLoad] = useState<{ kind: 'loading' } | { kind: 'ready' } | { kind: 'error'; message: string }>({ kind: 'loading' });
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let alive = true;
    setLoad({ kind: 'loading' });
    // force: 5초 스로틀에 걸린 호출은 묻지도 않고 resolve 된다.
    getController().refreshAccounts({ force: true }).then(
      () => { if (alive) setLoad({ kind: 'ready' }); },
      (err: unknown) => { if (alive) setLoad({ kind: 'error', message: errorText(err, t) }); },
    );
    return () => { alive = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [attempt]);

  const people = useMemo(
    () => Object.values(accounts).filter((a) => a.kind === 'human').sort((a, b) => a.handle.localeCompare(b.handle)),
    [accounts],
  );
  // 수는 **아는 때만** 단다 — 비어 있는데 아직 못 읽었으면 0 은 "아무도 없다" 로 읽힌다.
  const peopleLabel = people.length === 0 && load.kind !== 'ready' ? t('members.tab.people') : `${t('members.tab.people')} ${people.length}`;

  return (
    <SettingsPage section="invite" description={t('members.note')} layout="page">
      <div className="mb-5">
        <ChoiceSeg<MembersTab>
          label={t('settings.nav.invite')}
          value={tab}
          options={[
            { value: 'people', label: peopleLabel },
            { value: 'invites', label: todo > 0 ? `${t('members.tab.invites')} · ! ${t('members.tab.todo', { n: todo })}` : t('members.tab.invites') },
            { value: 'groups', label: `${t('members.tab.groups')} ${groups.length}` },
          ]}
          onChange={setTab}
        />
      </div>
      {tab === 'people' && (
        <>
          {/* 실패는 목록 위에 남긴다 — 실패를 빈 목록으로 삼키면 "아무도 없다" 로 읽힌다. */}
          {load.kind === 'error' && (
            <LoadError title={t('members.list.failed')} note={`${load.message} · ${t('members.list.failedNote')}`} onRetry={() => setAttempt((n) => n + 1)} />
          )}
          {people.length === 0
            ? load.kind === 'loading' ? <Skeleton label={t('common.loading')} /> : load.kind === 'ready' && <p className="text-fg-muted">{t('members.list.empty')}</p>
            : <PeoplePanel people={people} attempt={attempt} onInvite={canInvite ? () => setTab('invites') : undefined} />}
        </>
      )}
      {tab === 'invites' && (canInvite
        ? mailUi ? <InviteMailPanel onTodo={setTodo} /> : <div data-testid="members-invite"><p className="mb-3 break-keep text-fg-muted">{t('invite.note')}</p><TokenInvite primary /></div>
        : (
          <div data-testid="members-invite">
            {me?.role === 'guest'
              ? <SettingBox><SettingRow label={t('invite.guest')} note={t('invite.guestNote')} /></SettingBox>
              : <p className="break-keep text-fg-muted">{t('invite.notAdmin')}</p>}
          </div>
        ))}
      {tab === 'groups' && <HandleGroupsPanel />}
    </SettingsPage>
  );
}

function PeoplePanel({ people, attempt, onInvite }: { people: AccountView[]; attempt: number; onInvite?: () => void }) {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  const serverVersion = useActiveStore((s) => s.serverVersion?.version ?? null);
  /**
   * 사람들의 로그인 ID — 재설정 코드를 발급할 수 있는 관리자에게만(소유자 A안, 10-23). 부르는 이름과 다른 사람이
   * 있어 「이 사람 로그인 ID 가 뭐지」를 여기서 답한다. 서버가 권한으로 거르고, 화면은 그 권한이 있을 때만 부른다.
   * 못 받으면(옛 서버 404·실패) 그리지 않을 뿐이다.
   */
  const loginIdsOn = hasCapability(me, 'member.reset_password') && loginIdsSupported(serverVersion);
  const [loginIds, setLoginIds] = useState<Record<string, string>>({});
  const [openId, setOpenId] = useState<string | null>(null);
  // 사람이 늘거나 줄 때 함께 다시 읽는다 — 연 채로 새 사람이 가입하면 그 사람 것이 비어 있었다.
  const peopleKey = useMemo(() => people.map((a) => a.id).join(','), [people]);
  useEffect(() => {
    if (!loginIdsOn) { setLoginIds({}); return; }
    let alive = true;
    getController().loginIds().then((m) => { if (alive) setLoginIds(m); }, () => { if (alive) setLoginIds({}); });
    return () => { alive = false; };
  }, [loginIdsOn, attempt, me?.id, peopleKey]);

  const alone = people.length === 1 && people[0]!.id === me?.id;
  return (
    <SettingBox hint={alone
      ? <>{t('members.alone')} {onInvite && <button type="button" className="font-medium text-fg underline" onClick={onInvite}>{t('members.aloneInvite')}</button>}</>
      : t(me?.isAdmin ? 'members.hint.admin' : 'members.hint.member')}
    >
      <ul data-testid="members-list" className="divide-y divide-border">
        {people.map((a) => (
          <PersonRow key={a.id} person={a} me={me} loginId={loginIds[a.id]} canReset={resetSupported(serverVersion) && canIssueResetCode(me, a)}
            open={openId === a.id} onToggle={() => setOpenId((cur) => (cur === a.id ? null : a.id))} />
        ))}
      </ul>
    </SettingBox>
  );
}

function PersonRow({ person: a, me, loginId, canReset, open, onToggle }: {
  person: AccountView; me: AccountView | null; loginId?: string; canReset: boolean; open: boolean; onToggle(): void;
}) {
  const t = useT();
  const online = useActiveStore((s) => s.online);
  // 소켓이 끊기면 `online` 은 낡는다 — `connected` 로 「모른다」를 가른다(#443).
  const connected = useActiveStore((s) => s.connected);
  const presence = presenceView(a.id, online, connected);
  const name = a.displayName || a.handle;
  const panelId = `member-panel-${a.id}`;
  return (
    <li data-testid={`directory-row-${a.id}`} className={a.disabled ? 'opacity-60' : ''}>
      <div className="flex items-start gap-x-2.5 px-3.5 py-3">
        <span className="mt-1.5 flex"><Chevron testId={`member-toggle-${a.id}`} open={open} controls={panelId} label={t(open ? 'devices.collapse' : 'devices.expand', { name })} onToggle={onToggle} /></span>
        <span aria-hidden="true" className="flex size-9 shrink-0 items-center justify-center rounded-card bg-surface-hover font-semibold text-fg">{initialOf(name)}</span>
        <div className="flex min-h-9 min-w-0 flex-1 flex-wrap items-center gap-x-2.5 gap-y-1.5">
          <div className="min-w-0 flex-[1_1_200px] break-keep [overflow-wrap:anywhere]">
            <div className="flex flex-wrap items-center gap-x-2 font-medium text-fg">
              <span>{name}</span>
              {a.id === me?.id && <Tag tone="now">{t('members.me')}</Tag>}
              <StatusMark account={a} />
              {a.disabled && <Tag>{t('common.disabled')}</Tag>}
            </div>
            <div className="text-meta text-fg-muted">@{a.handle}{a.statusText && ` · ${a.statusText}`}</div>
          </div>
          {/* 옛 서버는 역할을 안 준다 — 지어내지 않는다. 역할과 접속은 좁아져도 한 덩이로 내려간다. */}
          <span className="flex items-center gap-2.5">
          {a.role && <span data-testid="role-chip" data-role={a.role}><Tag>{t(ROLE_NAME[a.role])}</Tag></span>}
          <span data-testid={`directory-presence-${a.id}`} data-online={presence} className="min-w-20 text-right">
            {presence === 'online' ? <Mark kind="ok">{t('members.online')}</Mark>
              : <span className="text-meta text-fg-muted"><span aria-hidden>– </span>{presence === 'offline' ? t('members.offline') : t(PRESENCE_LABEL.unknown)}</span>}
          </span>
          </span>
        </div>
      </div>
      {open && (
        <div id={panelId} className="border-t border-border bg-surface-sunken px-3.5 py-3 sm:pl-12">
          <MemberAccessPanel person={a} me={me} />
          {(canReset || loginId) && (
            <div className="mt-4">
              <h4 className="mb-1 text-meta font-semibold text-fg-muted">{t('members.login')}</h4>
              <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
                {loginId && (
                  <span data-testid={`member-login-id-${a.id}`} className="min-w-0 text-fg [overflow-wrap:anywhere]">
                    {t('members.loginId')} <b data-testid={`member-login-id-value-${a.id}`}>{loginId}</b>
                  </span>
                )}
                {canReset && <ResetCodeButton account={a} />}
              </div>
            </div>
          )}
        </div>
      )}
    </li>
  );
}
