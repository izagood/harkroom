import { useCallback } from 'react';
import { communityLabel, useActiveStore, useCommunityRegistry } from '../../state/communities';
import { getController } from '../../state/controller';
import { AVATAR_ACCEPT, AVATAR_FORMATS } from '../../lib/avatar';
import { initialOf } from '../CommunitySwitcher';
import { Button, SettingsPage } from './primitives';
import { ConfirmBand, SettingBox, SettingRow } from './rows';
import { useT } from '../../i18n/useT';
import { WorkspaceMemoryCleanup } from './WorkspaceMemoryCleanup';
import { AvatarStatus, useAvatarEdit, type AvatarEditInput } from './avatarEdit';

/**
 * 설정 › 커뮤니티 › **일반**(설정 10판) — 커뮤니티 그림과 매일 기억 정리.
 *
 * 올리기·지우기의 단계와 문장은 프로필 사진(`ProfileSettings` 의 `AvatarRow`)과 같은
 * `useAvatarEdit` 한 벌을 쓴다 — 서버도 같은 판정(`detectAvatarType`)을 하므로 받아 주는
 * 형식과 거절 문장이 같다. 두 화면이 단계를 따로 세면 한쪽만 고쳐진다.
 *
 * 바꾸기는 소유자·관리자만이다(서버 `requireAdmin`). 멤버에게는 단추를 그리지 않고 상자 아래 한 줄이 그 사실을
 * 말한다 — 눌러서 403 을 받게 두면 아무 잘못도 없는 사람 화면에 오류가 뜬다.
 */
export function WorkspaceSettings() {
  const t = useT();
  const isAdmin = useActiveStore((s) => s.me?.isAdmin === true);
  const iconUrl = useActiveStore((s) => s.workspaceIconUrl);
  const entry = useCommunityRegistry((r) => r.entries.find((e) => e.id === r.activeId));
  const name = entry ? communityLabel(entry) : '';
  const apply = useCallback(
    // 맞추기 없이(`target` null) 쓰므로 들어오는 것은 늘 고른 파일이다 — 아이콘은 둥글게 자르지 않는다.
    (input: AvatarEditInput | null, onProgress?: (f: number) => void) =>
      getController().setWorkspaceIcon(input instanceof File ? input : null, onProgress),
    [],
  );
  const edit = useAvatarEdit(apply, null);

  return (
    <SettingsPage section="workspace" description={t('workspaceIcon.description')} layout="narrow">
      <SettingBox
        title={t('workspaceIcon.label')}
        hint={isAdmin
          ? `${AVATAR_FORMATS} · ${t('workspaceIcon.adminOnly')}`
          : <span data-testid="workspace-icon-admin-only">{t('workspaceIcon.adminOnly')}</span>}
      >
        <SettingRow
          label={name}
          note={t('workspaceIcon.note')}
          lead={(
            <span
              data-testid="workspace-icon-preview"
              className="flex size-12 shrink-0 items-center justify-center overflow-hidden rounded-compose bg-surface-hover text-name font-semibold text-fg"
            >
              {iconUrl ? <img src={iconUrl} alt="" className="h-full w-full object-cover" /> : initialOf(name)}
            </span>
          )}
          below={edit.confirmingRemove ? (
            <ConfirmBand
              testId="workspace-icon-confirm"
              label={t('workspaceIcon.removeTitle')}
              actions={(
                <>
                  <Button onClick={edit.cancelRemove}>{t('workspaceIcon.removeKeep')}</Button>
                  <Button variant="danger" disabled={edit.busy} onClick={edit.confirmRemove}>{t('profileAvatar.remove')}</Button>
                </>
              )}
            >
              <b>{t('workspaceIcon.removeTitle')}</b> {t('workspaceIcon.removeNote')}
            </ConfirmBand>
          ) : edit.phase.kind !== 'idle' ? <AvatarStatus phase={edit.phase} /> : undefined}
        >
          {isAdmin && (
            <>
              <input
                ref={edit.pickRef}
                type="file"
                data-testid="workspace-icon-file"
                accept={AVATAR_ACCEPT}
                className="hidden"
                onChange={edit.onPicked}
              />
              <Button disabled={edit.busy} onClick={edit.openPicker}>{t('workspaceIcon.upload')}</Button>
              {iconUrl && !edit.confirmingRemove && (
                <Button disabled={edit.busy} onClick={edit.askRemove}>{t('profileAvatar.remove')}</Button>
              )}
            </>
          )}
        </SettingRow>
      </SettingBox>
      <WorkspaceMemoryCleanup isAdmin={isAdmin} />
    </SettingsPage>
  );
}
