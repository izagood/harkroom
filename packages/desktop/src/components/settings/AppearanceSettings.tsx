import { useId, useState } from 'react';
import { usePrefsStore } from '../../state/prefsStore';
import { SettingsPage } from './primitives';
import { ChoiceSeg, SettingBox, SettingRow } from './rows';
import { undoSendStorage, type ColorMode } from '../../lib/prefs';
import { DEFAULT_ZOOM, ZOOM_STEPS } from '../../lib/zoom';
import { LOCALES, LOCALE_NAMES, type MessageKey } from '../../i18n';
import { useT } from '../../i18n/useT';

/** 색 모드 셋. 값은 저장용이라 옮기지 않고, 보이는 이름만 사전을 지난다. */
const COLOR_MODES: ColorMode[] = ['system', 'light', 'dark'];
const MODE_NAME: Record<ColorMode, MessageKey> = { system: 'appearance.modeSystem', light: 'appearance.modeLight', dark: 'appearance.modeDark' };

/** 고를 수 있는 붙잡아 두는 시간(ms). 0 은 끈다 — 자유 입력이면 그것을 알아차릴 자리가 없다. */
const UNDO_CHOICES = [0, 5_000, 10_000, 30_000];

/**
 * 화면과 메시지(설정 10판). 따로 있던 「메시지」 화면의 한 줄(보내기 취소, #223)이 여기로 왔다 — 둘 다
 * 이 기기에만 저장된다.
 */
export function AppearanceSettings() {
  const t = useT();
  const colorMode = usePrefsStore((s) => s.colorMode);
  const setColorMode = usePrefsStore((s) => s.setColorMode);
  const locale = usePrefsStore((s) => s.locale);
  const setLocale = usePrefsStore((s) => s.setLocale);
  const zoom = usePrefsStore((s) => s.zoom);
  const setZoom = usePrefsStore((s) => s.setZoom);
  // 이 값을 읽는 컴포저는 보낼 때마다 저장소를 다시 읽는다 — 전역 스토어를 늘릴 이유가 없다.
  const [undoMs, setUndoMs] = useState(() => undoSendStorage.loadWindowMs());
  const zoomNote = useId();
  const undoNote = useId();

  return (
    <SettingsPage section="appearance" description={t('appearance.description')} layout="narrow">
      <SettingBox title={t('appearance.group.screen')}>
        <SettingRow label={t('appearance.colorMode')}>
          <ChoiceSeg label={t('appearance.colorMode')} value={colorMode} onChange={setColorMode}
            options={COLOR_MODES.map((mode) => ({ value: mode, label: t(MODE_NAME[mode]), ariaLabel: t('appearance.mode', { mode: t(MODE_NAME[mode]) }) }))} />
        </SettingRow>
        {/* 언어 이름은 **사전을 안 지난다** — 영어 화면에서 `Korean` 이 되면 한국어를 찾는 사람이 자기 언어를
            못 찾는다. 「시스템」만 지금 언어로 말한다: 그것은 언어가 아니라 고르지 않겠다는 결정이다. */}
        <SettingRow label={t('appearance.language')}>
          <ChoiceSeg label={t('appearance.language')} value={locale} onChange={setLocale}
            options={[
              { value: 'system' as typeof locale, label: t('appearance.languageSystem') },
              ...LOCALES.map((code) => ({ value: code as typeof locale, label: LOCALE_NAMES[code], ariaLabel: t('appearance.languageOption', { name: LOCALE_NAMES[code] }) })),
            ]} />
        </SettingRow>
        {/* 글자만이 아니라 화면 전체의 배율이다(`lib/zoom.ts`). 칸은 좁으면 다음 줄로 넘어간다 —
            배율을 되돌리러 온 자리가 배율 때문에 깨져 있으면 빠져나올 길이 없다. */}
        <SettingRow label={t('appearance.zoom')} note={t('appearance.zoomHint')} noteId={zoomNote}
          below={(
            <ChoiceSeg dense label={t('appearance.zoom')} describedBy={zoomNote} value={zoom} onChange={setZoom}
              options={ZOOM_STEPS.map((step) => ({
                value: step,
                label: step === DEFAULT_ZOOM ? `${step}% ${t('appearance.zoomDefault')}` : `${step}%`,
                ariaLabel: t('appearance.zoomOption', { percent: String(step) }),
              }))} />
          )} />
      </SettingBox>
      <SettingBox title={t('appearance.group.message')}
        hint={undoMs === 0 ? <span data-testid="undo-send-off">{t('messages.undo.offNote')}</span> : undefined}>
        <SettingRow label={t('messages.undo.label')} note={t('messages.undo.note')} noteId={undoNote}>
          <ChoiceSeg label={t('messages.undo.label')} describedBy={undoNote} value={undoMs}
            onChange={(ms) => { undoSendStorage.saveWindowMs(ms); setUndoMs(ms); }}
            options={UNDO_CHOICES.map((ms) => ({ value: ms, label: ms === 0 ? t('messages.undo.off') : t('messages.undo.seconds', { n: ms / 1000 }) }))} />
        </SettingRow>
      </SettingBox>
    </SettingsPage>
  );
}
