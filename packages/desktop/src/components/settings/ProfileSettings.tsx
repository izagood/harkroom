import { useCallback, useId, useRef, useState } from 'react';
import { useActiveStore } from '../../state/communities';
import { getController } from '../../state/controller';
import { ApiError } from '../../lib/api';
import { AVATAR_ACCEPT, AVATAR_FORMATS } from '../../lib/avatar';
import { Identity } from '../Identity';
import { Button, SettingsPage } from './primitives';
import { SettingBox, SettingRow, Tag } from './rows';
import { useReturnFocus } from './useReturnFocus';
import { useT } from '../../i18n/useT';
import { AvatarAdjustTrigger, AvatarCropHost, AvatarStatus, useAvatarEdit, type AvatarEditInput } from './avatarEdit';

/**
 * 프로필 사진 행(#159). **이 화면에 처음 들어오는 쓰기 경로다** — 나머지 항목은 서버에
 * 변경 엔드포인트가 없어 읽기 전용이고, 그 줄의 설명이 그 사실을 말한다.
 *
 * 미리보기를 `Identity` 로 그린다. 여기서 `<img>` 를 따로 두면 아바타 표시가 두 곳이 되고,
 * 그게 바로 `Identity` 주석이 못박은 "하나의 사실이 두 곳에 유지된다"다.
 */
function AvatarRow() {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  const apply = useCallback(
    (save: AvatarEditInput | null, onProgress?: (f: number) => void) => {
      // 맞추기를 켠 훅이라 파일이 그대로 올 일은 없다. 오면 null(=지우기)로 바꾸지 말고 멈춘다.
      if (save instanceof File) throw new Error('avatar crop required');
      return getController().setAvatar(save, onProgress);
    },
    [],
  );
  const edit = useAvatarEdit(apply, { accountId: me?.id, avatarAttachmentId: me?.avatarAttachmentId });

  const hasPhoto = !!me?.avatarAttachmentId;
  return (
    <SettingRow
      label={t('profileAvatar.photo')}
      // 받아 주는 형식은 **오류가 나기 전에** 적는다 — 파일 창은 못 고르는 파일을 회색으로 죽일 뿐 이유를 말하지 않는다.
      note={hasPhoto ? AVATAR_FORMATS : t('profileAvatar.none')}
      lead={(
        <AvatarAdjustTrigger edit={edit} enabled={hasPhoto} testId="avatar-adjust-photo">
          <Identity account={me ?? undefined} className="h-10 w-10 text-base" variant="avatar" />
        </AvatarAdjustTrigger>
      )}
      below={(
        <>
          <AvatarStatus phase={edit.phase} />
          <AvatarCropHost edit={edit} name={me?.displayName || me?.handle || ''} settingsPx={40} />
        </>
      )}
    >
      <input
        ref={edit.pickRef}
        type="file"
        data-testid="avatar-file"
        accept={AVATAR_ACCEPT}
        className="hidden"
        onChange={edit.onPicked}
      />
      <span className="flex flex-wrap gap-2">
        <Button disabled={edit.busy} onClick={edit.openPicker}>{t('profileAvatar.upload')}</Button>
        {hasPhoto && <Button testId="avatar-adjust" disabled={edit.busy} onClick={edit.openAdjust}>{t('avatarCrop.adjust')}</Button>}
        {/* 지우기는 **두 걸음**이다. 한 걸음이던 동안은 스친 클릭 하나가 사진을 지웠다. */}
        {hasPhoto && (edit.confirmingRemove ? (
          <>
            <Button variant="danger" disabled={edit.busy} onClick={edit.confirmRemove}>{t('profileAvatar.removeConfirm')}</Button>
            <Button onClick={edit.cancelRemove}>{t('profileAvatar.removeCancel')}</Button>
          </>
        ) : (
          <Button variant="danger" disabled={edit.busy} onClick={edit.askRemove}>{t('profileAvatar.remove')}</Button>
        ))}
      </span>
    </SettingRow>
  );
}

function HandleRow() {
  const t = useT();
  const me = useActiveStore((s) => s.me);
  const [editing, setEditing] = useState(false);
  const hintId = useId();
  const openerRef = useRef<HTMLSpanElement>(null);
  useReturnFocus(editing, openerRef);
  const [newHandle, setNewHandle] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const startEdit = () => {
    setNewHandle(me?.handle ?? '');
    setEditing(true);
    setError(null);
  };

  const cancelEdit = () => {
    setEditing(false);
    setNewHandle('');
    setError(null);
  };

  async function apply() {
    if (newHandle === me?.handle) {
      setError(t('profileName.empty'));
      return;
    }
    if (newHandle.length < 2 || newHandle.length > 32) {
      setError(t('profileName.length'));
      return;
    }
    // 서버와 **같은 문자 집합**이다(`accountRoutes.ts` 의 `^[a-z0-9_-]{2,32}$`). 여기서
    // 대문자를 통과시키면 서버가 400 을 주고, 사람은 "잘못된 이름입니다" 만 보게 된다 —
    // 무엇이 잘못됐는지는 화면 어디에도 없다. 판정을 넓게 두는 쪽이 더 나쁜 거짓말이다.
    if (!/^[a-z0-9_-]+$/.test(newHandle)) {
      setError(t('profileName.invalidChars'));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await getController().setHandle(newHandle);
      setEditing(false);
        setNewHandle('');
    } catch (e) {
      // 서버가 준 **코드**로 가른다. 문구를 문자열로 뒤지면(`msg.includes('409')`) 서버가
      // 문구를 다듬는 순간 조용히 "변경에 실패했습니다" 로 뭉개진다 — 실제로 400 가지는
      // 그 방식으로는 한 번도 맞지 않았다(오류 메시지에 상태 코드가 들어 있지 않다).
      if (e instanceof ApiError && e.code === 'handle_taken') {
        setError(t('profileName.taken'));
      } else if (e instanceof ApiError && e.status === 400) {
        setError(t('profileName.unusable'));
      } else {
        setError(t('profileName.failed'));
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <SettingRow
      label={t('profileName.heading')}
      note={t('profileName.note')}
      below={editing && (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <span aria-hidden="true" className="text-fg-muted">@</span>
            <input
              type="text"
              value={newHandle}
              onChange={(e) => setNewHandle(e.target.value)}
              onKeyDown={(e) => {
                // Enter 로는 적용하지 않는다 — 되돌릴 수 없는 일이라 [적용]을 눌러야 한다.
                if (e.key !== 'Escape' || e.nativeEvent.isComposing || busy) return;
                e.stopPropagation();
                cancelEdit();
              }}
              aria-label={t('profileName.input')}
              aria-describedby={hintId}
              autoFocus
              className="w-60 max-w-full rounded-row border border-border-strong bg-field px-2.5 py-1.5 text-fg"
              placeholder={t('profileName.input')}
            />
            <Button disabled={busy} onClick={cancelEdit}>{t('profileName.cancel')}</Button>
            <Button variant="solid" disabled={busy} ariaBusy={busy} onClick={() => void apply()}>{t('profileName.apply')}</Button>
          </div>
          {/* 쓸 수 있는 글자·지난 글에 미치는 범위·되돌릴 수 없다는 것이 [적용]을 누르기 **전에** 한자리에 선다. */}
          <p id={hintId} data-testid="handle-change-confirm" className="mt-2 text-meta text-fg-muted">
            {t('profileName.rule')} {t('profileName.effectPast')}{' '}
            <span className="font-semibold text-warning"><span aria-hidden="true">⚠ </span>{t('profileName.effectPermanent')}</span>
          </p>
          {error && <p role="alert" className="mt-1 text-meta text-danger">{error}</p>}
        </>
      )}
    >
      {!editing && (
        <>
          <span className="min-w-0 truncate text-fg-muted">@{me?.handle ?? '—'}</span>
          <span ref={openerRef} className="shrink-0"><Button onClick={startEdit}>{t('profileName.start')}</Button></span>
        </>
      )}
    </SettingRow>
  );
}

export function ProfileSettings({ onSignOut }: { onSignOut(): void }) {
  const me = useActiveStore((s) => s.me);
  const t = useT();

  return (
    <SettingsPage section="profile" description={t('settings.desc.profile')} layout="narrow">
      <SettingBox>
        <AvatarRow />
        <HandleRow />
        <SettingRow label={t('profile.displayName')} note={t('profile.displayNameNote')}>
          <span className="min-w-0 truncate text-fg-muted">{me?.displayName ?? '—'}</span>
        </SettingRow>
        <SettingRow label={t('profile.account')}>
          <span className="flex gap-1.5">
            <Tag>{me?.kind === 'agent' ? t('profile.kindAgent') : t('profile.kindPerson')}</Tag>
            {me?.isAdmin && <Tag tone="now">{t('profile.roleAdmin')}</Tag>}
          </span>
        </SettingRow>
      </SettingBox>
      <SettingBox>
        <SettingRow label={t('profile.signOut')} note={t('profile.signOutNote')}>
          <Button variant="danger" onClick={onSignOut}>{t('profile.signOut')}</Button>
        </SettingRow>
      </SettingBox>
    </SettingsPage>
  );
}
