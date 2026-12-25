import { usePrefsStore } from '../../state/prefsStore';
import { useT } from '../../i18n/useT';
import { SettingsPage } from './primitives';
import { SettingBox, SwitchRow } from './rows';

/** Tauri v2 가 주입하는 표식. 브라우저 dev 모드에는 알림 플러그인 자체가 없다. */
const hasNotificationSurface = (): boolean => '__TAURI_INTERNALS__' in window;

export function NotificationSettings() {
  const t = useT();
  const n = usePrefsStore((s) => s.notifications);
  const set = usePrefsStore((s) => s.setNotifications);
  const off = !n.enabled;

  return (
    <SettingsPage section="notifications" description={t('settings.desc.notifications')} layout="narrow">
      {!hasNotificationSurface() && (
        <p data-testid="no-notification-surface"
          className="mb-6 rounded-card border border-warning-border bg-warning-surface px-3.5 py-3 text-warning">
          {t('notifications.noSurface')}
        </p>
      )}
      <SettingBox>
        <SwitchRow label={t('notifications.enabled')} note={t('notifications.enabledNote')}
          checked={n.enabled} onChange={(v) => set({ enabled: v })} />
      </SettingBox>
      <SettingBox title={t('notifications.group.about')} hint={t('notifications.perChannel')}>
        <SwitchRow label={t('notifications.mention')} note={t('notifications.mentionNote')}
          checked={n.mention} disabled={off} onChange={(v) => set({ mention: v })} />
        <SwitchRow label={t('notifications.threadReply')} note={t('notifications.threadReplyNote')}
          checked={n.threadReply} disabled={off} onChange={(v) => set({ threadReply: v })} />
        <SwitchRow label={t('notifications.dm')} note={t('notifications.dmNote')}
          checked={n.dm} disabled={off} onChange={(v) => set({ dm: v })} />
      </SettingBox>
      <SettingBox title={t('notifications.group.content')}>
        <SwitchRow label={t('notifications.preview')} note={t('notifications.previewNote')}
          checked={n.showPreview} disabled={off} onChange={(v) => set({ showPreview: v })} />
      </SettingBox>
    </SettingsPage>
  );
}
