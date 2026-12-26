import { useState } from 'react';
import type { HandleGroupRow } from '@harkroom/shared';
import { HANDLE_PATTERN } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { useT } from '../../i18n/useT';
import { Menu } from '../Menu';
import { Button, Emphasis } from './primitives';
import { Chevron, ConfirmBand, RowNote, SettingBox } from './rows';

/**
 * 설정 › 커뮤니티 › 멤버와 그룹 › **그룹** 탭 — 사람 여럿을 한 이름으로 부른다(#230, #285).
 * 만들기·이름 바꾸기·구성원 추가/제거·지우기.
 *
 * **목록은 스토어에서 읽는다 — 여기서 따로 받지 않는다.** 두 가지 이유가 겹친다.
 *
 * ① `#230` 의 관리 라우트(`GET /handle-groups`)는 **admin 전용**이다. 그래서 비-admin
 *    에게 "읽기 전용 목록"을 보이려면 그 라우트로는 안 된다 — 403 이 돌아온다. 집합 목록은
 *    `GET /accounts` 가 계정과 함께 주고(모든 계정이 부를 수 있다) 컨트롤러가 기동 시
 *    스토어에 넣는다. 비-admin 이 목록을 보는 경로는 그것뿐이다.
 * ② 이 화면에서 바꾼 것이 **작성창 후보에 즉시 반영돼야 한다**(#285 결정 3). 화면이
 *    자기만의 사본을 들고 있으면 두 목록이 갈라진다 — 여기서는 새 이름, 후보에는 옛 이름.
 *
 * 구성원 **명단**은 집합을 고를 때 따로 받는다(`GET /handle-groups/:id`, admin 전용).
 * 명단까지 스토어에 넣지 않는 이유: 집합 수만큼 왕복이 늘고, 목록 화면이 필요한 것은
 * 수뿐이다(그 수는 서버가 행에 실어 준다 — `HandleGroupRow.memberCount`).
 *
 * 관리자가 아니면 펼치기도 ⋯ 도 그리지 않는다 — 목록과 구성원 수까지가 보이는 전부다.
 */
interface GroupWithMembers {
  group: HandleGroupRow;
  members: string[];
}

type ErrorAt = 'new' | 'open' | 'rename' | 'remove' | 'members';

export function HandleGroupsPanel() {
  const t = useT();
  // 스토어 구독이다 — `getState()` 스냅샷이면 만들기·이름 바꾸기 뒤에 목록이 그대로 남는다.
  const groups = useActiveStore((s) => s.groups);
  const isAdmin = useActiveStore((s) => s.me?.isAdmin === true);
  const accounts = useActiveStore((s) => s.accounts);

  const [selected, setSelected] = useState<GroupWithMembers | null>(null);
  // 실패는 **누른 자리**에 보인다 — 목록 머리에 하나로 두면 긴 목록에서는 화면 밖이다. `id` 는 그룹, 만들기는 null.
  const [error, setError] = useState<{ at: ErrorAt; id: string | null; text: string } | null>(null);
  const [saving, setSaving] = useState(false);

  const [creating, setCreating] = useState(false);
  const [newHandle, setNewHandle] = useState('');
  const [newDisplayName, setNewDisplayName] = useState('');
  const [editingName, setEditingName] = useState<string | null>(null);
  const [editDisplayName, setEditDisplayName] = useState('');
  // 지우기는 되돌릴 수 없으니 한 번 더 묻는다 — `window.confirm` 은 Tauri 웹뷰에서 막힐 수 있어 줄 아래 띠로 묻는다.
  const [confirming, setConfirming] = useState<string | null>(null);
  const [picked, setPicked] = useState('');

  /** 서버가 사유를 말해 주면 그것을 보인다 — 우리가 지어낸 한 줄로 덮으면 사유가 사라진다. */
  const reason = (e: unknown, fallback: string): string =>
    (e instanceof Error && e.message ? e.message : fallback);

  const loadGroupMembers = async (id: string) => {
    try {
      setSelected(await getController().getHandleGroup(id));
    } catch (e) {
      // 명단을 못 받은 것과 명단이 빈 것은 다른 사실이다 — 상세를 열지 않고 사유를 말한다.
      setSelected(null);
      setError({ at: 'open', id, text: reason(e, t('groups.edit.membersFailed')) });
    }
  };

  const createGroup = async () => {
    if (!newHandle.trim() || !newDisplayName.trim()) return;
    // 문법은 서버와 **같은 것**을 본다 — 여기 정규식을 리터럴로 적으면 계정·집합이 쓰는
    // 한 네임스페이스의 문법이 화면과 서버에서 갈린다(`handleGroupRoutes` 의 주석).
    if (!new RegExp(`^${HANDLE_PATTERN}$`).test(newHandle)) {
      setError({ at: 'new', id: null, text: t('groups.new.badHandle') });
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await getController().createHandleGroup({ handle: newHandle, displayName: newDisplayName });
      setNewHandle('');
      setNewDisplayName('');
      setCreating(false);
    } catch (e) {
      setError({ at: 'new', id: null, text: reason(e, t('groups.new.createFailed')) });
    } finally {
      setSaving(false);
    }
  };

  const updateGroupName = async (g: HandleGroupRow) => {
    if (!editDisplayName.trim()) return;
    setSaving(true);
    setError(null);
    try {
      const updated = await getController().updateHandleGroup(g.id, { displayName: editDisplayName });
      setEditingName(null);
      setEditDisplayName('');
      setSelected((cur) => (cur?.group.id === g.id ? { group: updated, members: cur.members } : cur));
    } catch (e) {
      setError({ at: 'rename', id: g.id, text: reason(e, t('groups.edit.renameFailed')) });
    } finally {
      setSaving(false);
    }
  };

  const deleteGroup = async (g: HandleGroupRow) => {
    setSaving(true);
    setError(null);
    try {
      await getController().deleteHandleGroup(g.id);
      setConfirming(null);
      setSelected((cur) => (cur?.group.id === g.id ? null : cur));
    } catch (e) {
      setError({ at: 'remove', id: g.id, text: reason(e, t('groups.remove.failed')) });
    } finally {
      setSaving(false);
    }
  };

  const changeMembers = async (accountIds: string[], op: 'add' | 'remove') => {
    if (!selected) return;
    setSaving(true);
    setError(null);
    try {
      const members = op === 'add'
        ? await getController().addHandleGroupMembers(selected.group.id, accountIds)
        : await getController().removeHandleGroupMembers(selected.group.id, accountIds);
      setSelected({ group: selected.group, members });
      setPicked('');
    } catch (e) {
      // 서버는 에이전트를 넣으려 하면 사유를 담아 400 을 준다(#230 결정 1). 그 문장이
      // 사람에게 도달해야 왜 안 들어갔는지 알 수 있다.
      setError({ at: 'members', id: selected.group.id, text: reason(e, op === 'add' ? t('groups.edit.addMemberFailed') : t('groups.edit.removeMemberFailed')) });
    } finally {
      setSaving(false);
    }
  };

  const toggle = (g: HandleGroupRow) => {
    setError(null);
    setPicked('');
    if (selected?.group.id === g.id) { setSelected(null); return; }
    setSelected(null);
    void loadGroupMembers(g.id);
  };

  const errorAt = (at: ErrorAt, id: string | null = null, className = 'basis-full') =>
    error?.at === at && error.id === id && <RowNote className={className}>{error.text}</RowNote>;

  const field = 'min-w-0 rounded-row border border-border-strong bg-field px-2.5 py-1.5 text-fg placeholder-fg-subtle';

  /**
   * 구성원 후보는 **사람 계정뿐**이다 — 에이전트는 집합에 들어가지 않는다(#230 결정 1,
   * `addHandleGroupMembers` 의 주석이 이유를 적는다). 후보에 에이전트를 두고 서버가
   * 400 으로 거절하게 만들면, 사람은 고른 뒤에야 안 된다는 것을 알게 된다.
   */
  const humanAccounts = Object.values(accounts).filter((a) => a.kind === 'human');

  const nameOf = (id: string) => accounts[id]?.displayName || (accounts[id] ? `@${accounts[id].handle}` : t('groups.edit.memberAccountId', { id }));

  return (
    <div data-testid="groups-panel">
      <div className="mb-3 flex flex-wrap items-start gap-3">
        <p className="min-w-0 flex-[1_1_320px] break-keep text-fg-muted">
          <Emphasis part="@design-team" text={t('groups.list.subtitle', { example: '@design-team' })} />
        </p>
        {isAdmin && <Button variant="solid" onClick={() => { setCreating((v) => !v); setError(null); }}>+ {t('groups.new.heading')}</Button>}
      </div>
      {isAdmin && creating && (
        <SettingBox>
          <form className="space-y-3 px-3.5 py-3" onSubmit={(e) => { e.preventDefault(); void createGroup(); }}>
            <label className="block">
              <span className="mb-1 block font-medium text-fg">{t('groups.new.handle')}</span>
              <span className="flex max-w-sm items-center gap-1"><span aria-hidden className="text-fg-muted">@</span>
                <input className={`${field} flex-1`} aria-label={t('groups.new.handle')} placeholder="research" value={newHandle}
                  onChange={(e) => setNewHandle(e.target.value.replace(/^@/, ''))} /></span>
              <span className="mt-1 block break-keep text-meta text-fg-muted">{t('groups.new.handleHint')}</span>
            </label>
            <label className="block">
              <span className="mb-1 block font-medium text-fg">{t('groups.new.displayName')}</span>
              <input className={`${field} w-full max-w-sm`} aria-label={t('groups.new.displayName')} value={newDisplayName} onChange={(e) => setNewDisplayName(e.target.value)} />
            </label>
            <div className="flex gap-2">
              <Button onClick={() => { setCreating(false); setError(null); }}>{t('groups.remove.cancel')}</Button>
              <Button type="submit" variant="solid" disabled={saving || !newHandle.trim() || !newDisplayName.trim()}>{t('groups.new.create')}</Button>
            </div>
            {errorAt('new')}
          </form>
        </SettingBox>
      )}
      {/* 목록은 스토어(기동 시 조회)에서 온다 — 조회가 실패했으면 컨트롤러가 연결 상태로 말한다. 여기서 말할 수 있는
          것은 "정말 하나도 없다" 뿐이다. */}
      {groups.length === 0 ? (
        <p className="mb-3 text-fg-muted">{t('groups.list.empty')}{isAdmin && ` ${t('groups.list.emptyAdmin')}`}</p>
      ) : (
        <ul className="mb-2 divide-y divide-border rounded-card border border-border bg-surface-raised">
          {groups.map((g) => {
            const open = selected?.group.id === g.id;
            const name = g.displayName || `@${g.handle}`;
            return (
              <li key={g.id} data-testid={`group-row-${g.handle}`}>
                <div className="flex items-start gap-2.5 px-3.5 py-3">
                  {isAdmin && <span className="mt-1.5 flex"><Chevron open={open} controls={`group-${g.id}`} testId={`group-toggle-${g.handle}`} label={t(open ? 'devices.collapse' : 'devices.expand', { name })} onToggle={() => toggle(g)} /></span>}
                  <div className="min-w-0 flex-1 break-keep [overflow-wrap:anywhere]">
                    <div className="font-medium text-fg">{name}</div>
                    <div className="text-meta text-fg-muted">@{g.handle} · {g.memberCount > 0 ? t('groups.member.count', { count: g.memberCount }) : t('groups.member.none')}</div>
                  </div>
                  {isAdmin && (
                    <div className="relative">
                      <Menu placement="bottom" className="right-0"
                        items={[
                          { label: t('groups.rename.start'), onSelect: () => { setError(null); setConfirming(null); setEditingName(g.id); setEditDisplayName(g.displayName); } },
                          { label: t('groups.remove.start'), tone: 'danger', separatorBefore: true, onSelect: () => { setError(null); setEditingName(null); setConfirming(g.id); } },
                        ]}
                        renderTrigger={(p) => (
                          <button {...p} type="button" data-testid={`group-more-${g.handle}`} aria-label={t('groups.more', { name })}
                            className="rounded-row border border-border px-2.5 py-1.5 font-medium text-fg hover:bg-surface-hover">⋯</button>
                        )} />
                    </div>
                  )}
                </div>
                {errorAt('open', g.id, 'px-3.5 pb-3')}
                {isAdmin && editingName === g.id && (
                  <form className="flex flex-wrap items-center gap-2 border-t border-border bg-surface-sunken px-3.5 py-3" onSubmit={(e) => { e.preventDefault(); void updateGroupName(g); }}>
                    <input autoFocus className={`${field} flex-1`} aria-label={t('groups.edit.newDisplayName')} value={editDisplayName} onChange={(e) => setEditDisplayName(e.target.value)} />
                    <Button onClick={() => { setError(null); setEditingName(null); setEditDisplayName(''); }}>{t('groups.remove.cancel')}</Button>
                    <Button type="submit" variant="solid" disabled={saving || !editDisplayName.trim()}>{t('groups.rename.save')}</Button>
                    {errorAt('rename', g.id)}
                  </form>
                )}
                {isAdmin && confirming === g.id && (
                  <div className="px-3.5 pb-3">
                    <ConfirmBand testId="group-delete-confirm" label={t('groups.remove.title', { name })}
                      actions={(
                        <>
                          <Button onClick={() => { setError(null); setConfirming(null); }}>{t('groups.remove.keep')}</Button>
                          <Button variant="danger" disabled={saving} onClick={() => void deleteGroup(g)}>{t('groups.remove.confirm')}</Button>
                        </>
                      )}>
                      <b>{t('groups.remove.title', { name })}</b> {g.memberCount > 0 ? t('groups.remove.note', { count: g.memberCount }) : t('groups.remove.noteEmpty')}
                    </ConfirmBand>
                    {errorAt('remove', g.id, 'mt-2')}
                  </div>
                )}
                {isAdmin && open && (
                  <div id={`group-${g.id}`} data-testid="group-members" className="border-t border-border bg-surface-sunken px-3.5 py-3 sm:pl-12">
                    <h4 className="mb-1.5 text-meta font-semibold text-fg-muted">{selected.members.length > 0 ? t('groups.member.count', { count: selected.members.length }) : t('groups.member.empty')}</h4>
                    <ul className="mb-2.5 flex flex-wrap gap-1.5">
                      {selected.members.map((id) => (
                        // 디렉터리에 없는 id 는 **"모른다"** 다 — 비워 두지 않고 id 를 그대로 보인다.
                        <li key={id} className="flex max-w-full items-center gap-1 rounded-full border border-border bg-surface-raised py-0.5 pl-3 pr-1.5 text-fg">
                          <span className="min-w-0 truncate" title={nameOf(id)}>{nameOf(id)}</span>
                          <button type="button" className="shrink-0 rounded-full px-1.5 text-fg-muted hover:bg-surface-hover disabled:opacity-50" disabled={saving}
                            aria-label={t('groups.edit.removeMember', { name: nameOf(id) })} onClick={() => void changeMembers([id], 'remove')}>✕</button>
                        </li>
                      ))}
                    </ul>
                    <div className="flex flex-wrap items-center gap-2">
                      <select className={field} aria-label={t('groups.edit.addMember')} value={picked} onChange={(e) => setPicked(e.target.value)}>
                        <option value="">{t('groups.member.pick')}</option>
                        {humanAccounts.filter((a) => !selected.members.includes(a.id)).map((a) => <option key={a.id} value={a.id}>{a.displayName} (@{a.handle})</option>)}
                      </select>
                      <Button disabled={saving || !picked} onClick={() => void changeMembers([picked], 'add')}>{t('groups.member.add')}</Button>
                      {errorAt('members', g.id)}
                    </div>
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
      <p className="break-keep text-meta text-fg-muted">{t(isAdmin ? 'groups.hint.admin' : 'groups.new.readOnly')}</p>
    </div>
  );
}
