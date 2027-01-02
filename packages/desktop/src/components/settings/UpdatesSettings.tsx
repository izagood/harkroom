import { useId, type ReactNode } from 'react';
import { setUpdateChannel, useUpdateCheck } from '../../lib/useUpdateCheck';
import type { UpdateChannel } from '../../lib/updateChannel';
import { setIdleUpdateEnabled, useIdleUpdateEnabled } from '../../lib/idleUpdate';
import { desktopOs } from '../../lib/platform';
import { useLocale, useT } from '../../i18n/useT';
import type { Locale } from '../../i18n';
import { Button, SettingsPage } from './primitives';
import { Mark, SettingBox, SettingRow, SwitchRow } from './rows';

/**
 * 앱 내부 업데이트 화면.
 *
 * ## 이 화면의 규칙: **사유를 지어내지 않는다**
 *
 * 확인이 실패하면 "실패했다"고만 적는다. 네트워크가 끊겼는지, 릴리즈에 `latest.json` 이
 * 없는지, 서명이 안 맞는지는 **우리가 모른다** — 플러그인은 그 구분을 주지 않는다.
 * 모르는 것을 아는 척 적으면 사람이 엉뚱한 곳을 고치느라 시간을 쓴다. 그래서 원인 대신
 * 플러그인이 준 원문을 그대로 붙인다.
 *
 * 같은 이유로 "최신이다"와 "확인하지 못했다"를 **절대 합치지 않는다.** 확인 실패를
 * "최신입니다"로 보여 주는 것이 이 화면이 저지를 수 있는 가장 나쁜 거짓말이다 —
 * 사람은 업데이트가 필요 없다고 믿고 옛 버전에 머문다.
 */

/**
 * 화면이 사람에게 보여 줄 수 있는 상태. **문자열이 아니라 태그**로 둔다 — 문자열이면
 * "확인 실패"와 "최신"이 같은 자리에 섞여 들어가는 것을 타입이 못 막는다.
 */
/**
 * **사이드바와 같은 답을 읽는다**(UX ③ H4). 전에는 이 화면이 제 상태를 따로 뒀다 — 사이드바가
 * 이미 "0.3.63 이 있다" 고 말하는 순간에도 여기는 "이번 세션에 아직 확인하지 않았다" 였다.
 * 이제 `useUpdateCheck` 의 공용 답을 읽고, "아직 확인 안 함" 은 **정말 한 번도 답을 못 받았을
 * 때만** 쓴다. [지금 확인] 은 같은 물음에 합류한다(두 자리가 동시에 물어도 한 번만 묻는다).
 */
/** 채널 이름은 고유명이라 번역하지 않는다(시안 v1 구현 메모). */
const CHANNEL_NAME: Record<UpdateChannel, string> = { stable: 'Stable', ludicrous: 'Ludicrous' };

function checkedLabel(at: number, locale: Locale): string {
  // 앱 언어로 적는다 — `[]` 로 두면 OS 언어를 따라가 영어 화면에 「오후 09:07」 이 섞인다.
  return new Date(at).toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' });
}

export function UpdatesSettings() {
  const t = useT();
  const locale = useLocale();
  const idle = useIdleUpdateEnabled();
  const { status, checkedAt, checking, recheckFailure, channel, answeredChannel, installedChannel, check, install } = useUpdateCheck();
  const busy = checking || status.kind === 'installing';
  const ludicrous = channel === 'ludicrous';
  /**
   * Ludicrous 에서 받은 판을 쓰다가 끈 사람에게만 선다(시안 v1 #5). 업데이터는 낮은 판으로 내려가지
   * 않으므로 Stable 이 이 판을 넘을 때까지 "새 판 없음" 이 이어진다 — 그 이유를 그 자리에서 말한다.
   * Stable 에서 한 번 설치하면 `installedChannel` 이 stable 이 되어 사라진다.
   */
  const aheadOfStable = !ludicrous && installedChannel === 'ludicrous';
  const warnId = useId();
  const aheadId = useId();

  let newVersion: ReactNode;
  /**
   * 실패 원문은 **아랫줄**에 둔다(designer, #1173). 한 줄에 이어 붙이면 말줄임으로 잘려 원문을
   * 보여 주려던 목적이 사라진다. 길면 3줄에서 자르고 전문은 `title` 에 남긴다.
   */
  let failureLine: string | null = null;
  if (status.kind === 'available') {
    newVersion = t('settings.updates.availableChecked', { version: status.version, time: checkedLabel(checkedAt ?? Date.now(), locale) });
    // 새 버전을 안 뒤의 확인이 실패했으면 그것도 적는다 — "checked" 시각이 왜 멈췄는지 사람이 안다.
    if (recheckFailure) failureLine = t('settings.updates.recheckFailed', { time: checkedLabel(recheckFailure.at, locale), message: recheckFailure.message });
  }
  else if (status.kind === 'installing') newVersion = t('settings.updates.installingVersion', { version: status.version });
  // Stable 보다 앞선 판을 쓰는 동안은 「최신」이라고 하지 않는다 — 그 채널에 더 새 판이 없다고만 말한다(시안 v1 #5).
  else if (status.kind === 'uptodate') {
    const time = checkedLabel(checkedAt ?? Date.now(), locale);
    newVersion = aheadOfStable
      ? t('settings.updates.upToDate', { channel: CHANNEL_NAME[answeredChannel ?? channel], time })
      : <><Mark kind="ok">{t('settings.updates.latest')}</Mark>{` · ${t('settings.updates.checkedAt', { time })}`}</>;
  }
  // 실패는 실패라고 적는다. 원문을 붙여 사람이 원인을 직접 볼 수 있게 한다.
  // 다시 시작되지 않은 것은 설치 **뒤**의 일이라 「설치하지 못했다」를 붙이지 않는다.
  else if (status.kind === 'failed') {
    const restart = status.reason === 'notRestarted';
    newVersion = <Mark kind="off">{t(restart ? 'update.notRestarted' : status.during === 'install' ? 'settings.updates.installFailed' : 'settings.updates.checkFailed')}</Mark>;
    if (!restart) failureLine = status.message;
  }
  else newVersion = checking ? t('settings.updates.checking') : t('settings.updates.notChecked');

  return (
    <SettingsPage section="updates" description={t('settings.desc.updates')} layout="narrow">
      <SettingBox>
        <SettingRow label={t('settings.updates.current')}><span className="text-fg-muted">{__APP_VERSION__}</span></SettingRow>
        <SettingRow
          label={t('settings.updates.new')}
          note={(
            <span role="status" data-testid="updates-new-version" className="block">
              <span className="block">{newVersion}</span>
              {failureLine && (
                <span data-testid="updates-failure" title={failureLine} className="mt-0.5 line-clamp-3 break-words text-warning">
                  {failureLine}
                </span>
              )}
            </span>
          )}
        >
          {/* [지금 확인]은 새 버전을 안 뒤에도 남긴다 — 받아 둔 사이 더 새 판이 나왔을 수 있다. 다시 물어 더 새 판이
              있으면 표시와 설치 버튼이 그 판을 가리킨다(`appUpdater` 가 설치할 핸들을 바꾼다). */}
          <span className="flex flex-wrap gap-2">
            <Button disabled={busy} onClick={() => void check()}>
              {checking ? t('settings.updates.checking') : t('settings.updates.checkNow')}
            </Button>
            {(status.kind === 'available' || status.kind === 'installing') && (
              <Button variant="solid" disabled={busy} onClick={() => void install(status.version)}>
                {status.kind === 'installing' ? t('update.installing') : t('update.install')}
              </Button>
            )}
          </span>
        </SettingRow>
        {/* 바꿀 수 있는 것은 맥의 `.app` 뿐이다(`idle_update.rs`). */}
        {desktopOs() === 'mac' && (
          <SwitchRow
            testId="updates-idle"
            label={t('settings.updates.idle')}
            note={t('settings.updates.idleNote')}
            checked={idle}
            onChange={setIdleUpdateEnabled}
          />
        )}
      </SettingBox>
      {/*
        재시작이 무엇을 건드리는지(아래 안내 줄). **에이전트 문장**이 참인 까닭: 러너는 앱이 아니라 오퍼레이터가
        소유하고 오퍼레이터는 앱과 다른 프로세스 그룹이라, 앱이 꺼져도 돌고 다시 뜬 앱이 거기에 붙는다.
        **쓰던 글**은 기기에 저장되고 기동 때 다시 읽는다(#184) — 지워지는 때는 로그아웃이다. 열린 스레드는
        화면 위치라 저장하지 않는다(`state/appStore.ts`).
      */}
      <SettingBox title={t('settings.updates.channelGroup')} hint={t('settings.updates.restartNote')}>
        {/* 설치하는 중에는 잠근다 — 받는 중인 판의 채널이 바뀌면 `installedChannel` 이 거짓이 된다. */}
        <SwitchRow
          label={t('settings.updates.ludicrous')}
          suffix="(Ludicrous)"
          note={t('settings.updates.ludicrousNote')}
          // 켜져 있는 동안의 경고·끈 뒤의 안내도 스위치에서 읽히게 잇는다 — 둘은 동시에 서지 않는다.
          describedBy={ludicrous ? [warnId] : aheadOfStable ? [aheadId] : undefined}
          checked={ludicrous}
          disabled={status.kind === 'installing'}
          onChange={(on) => { setUpdateChannel(on ? 'ludicrous' : 'stable'); }}
        />
        {/* 되돌릴 수 없는 순간은 설치다(위 스위치가 켜져 있으면 쓰지 않을 때 저절로 설치된다). 모달 없이 켜져 있는 동안 한 줄(#3). */}
        {ludicrous && (
          <p id={warnId} data-testid="updates-ludicrous-warn" className="break-keep rounded-b-card bg-warning-surface px-3.5 py-2.5 text-meta text-warning">
            {/* 표지는 눈으로만 본다 — 스크린리더가 「경고 표지」부터 읽지 않게(designer n1). */}
            <span aria-hidden="true">⚠</span> {t('settings.updates.ludicrousWarn')}
          </p>
        )}
        {aheadOfStable && (
          <p id={aheadId} data-testid="updates-ahead-note" className="break-keep rounded-b-card bg-state-active-surface px-3.5 py-2.5 text-meta text-fg">
            {t('settings.updates.aheadNote', { version: __APP_VERSION__ })}
          </p>
        )}
      </SettingBox>
    </SettingsPage>
  );
}
