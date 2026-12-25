import { useEffect, useId, useState } from 'react';
import { useT } from '../../i18n/useT';
import { Button, Switch } from './primitives';
import { ChoiceSeg, Mark, SettingRow } from './rows';
import { getLoginItemSurface, setLoginItem, useLoginItem, type LoginItemView } from '../../lib/loginItem';
import { readCloseAction, trayAttach, writeCloseAction, type CloseAction } from '../../lib/tray';
import { desktopOs } from '../../lib/platform';
import { errorText } from '../../lib/errorText';
import { getFdaSurface, useFdaStatus, type FdaStatus } from '../../lib/fullDiskAccess';
import { FullDiskAccessDialog } from '../FullDiskAccessDialog';

/**
 * 설정 › 실행 기기 › **이 기기** 상자의 아래 세 줄. 등록과 상관없이 이 컴퓨터의 앱에만 걸리는 값이라
 * 기기 줄(`DevicesSettings`)과 갈라 둔다. 쓸 수 없는 OS 에서는 줄마다 스스로 숨는다.
 */
export function ThisDeviceRows() {
  return (
    <>
      <LoginItemRow />
      <CloseActionRow />
      <FullDiskAccessRow />
    </>
  );
}

/**
 * 컴퓨터를 켜면 자동으로 시작. macOS 13 미만·데스크톱 밖이면 숨긴다.
 *
 * 다섯 상태: 꺼짐·켜짐은 스위치만. 승인 대기는 스위치 켜진 채 표식 + [시스템 설정 열기]. 켜지 못함은 스위치를 꺼짐으로
 * 되돌리고(거짓으로 켜져 보이지 않게) 사유 + [다시 시도]. 시스템 설정에서 꺼짐은 설명만.
 */
function LoginItemRow() {
  const t = useT();
  const { view, failure } = useLoginItem();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const switchId = useId();
  const noteId = useId();
  if (view === 'hidden') return null;

  // 켜기 실패는 줄의 「켜지 못함」이 사유째 말한다 — 같은 사유를 두 번 쓰지 않는다. 끄기 실패만 아래 한 줄로.
  const toggle = (next: boolean) => {
    setError(null);
    setBusy(true);
    setLoginItem(next)
      .catch((e) => { if (!next) setError(t('loginItem.actionFailed', { reason: errorText(e, t) })); })
      .finally(() => setBusy(false));
  };
  const openSystem = () => {
    setError(null);
    getLoginItemSurface().openSettings().catch((e) => setError(t('loginItem.actionFailed', { reason: errorText(e, t) })));
  };

  const note: Record<Exclude<LoginItemView, 'hidden'>, string> = {
    off: t('loginItem.row.off'),
    on: t('loginItem.row.on'),
    approval: t('loginItem.row.approval'),
    failed: t('loginItem.row.failed', { reason: failure ?? '' }),
    // Linux 는 「시스템 설정의 로그인 항목」이 없다 — XDG autostart 를 밖에서 끄거나 지운 경우다.
    system: t(
      desktopOs() === 'linux' ? 'loginItem.row.systemLinux'
        : desktopOs() === 'windows' ? 'loginItem.row.systemWindows'
          : 'loginItem.row.system',
    ),
  };

  return (
    <div data-testid="login-item-row" data-state={view}>
      <SettingRow
        // 글을 눌러도 켜지게 `htmlFor` 로 잇는다. 줄 전체를 label 로 감싸면 안의 버튼이 대신 눌린다.
        label={<label htmlFor={switchId} className="cursor-pointer">{t('loginItem.label')}</label>}
        note={<label htmlFor={switchId} className="cursor-pointer">{note[view]}</label>}
        noteId={noteId}
        below={error ? <p role="alert" className="text-danger">{error}</p> : undefined}
      >
        {view === 'approval' && (
          <>
            <Mark kind="attention" testId="login-item-chip">{t('loginItem.chip.approval')}</Mark>
            <Button testId="login-item-open-system" onClick={openSystem}>{t('loginItem.openSystem')}</Button>
          </>
        )}
        {view === 'failed' && (
          <>
            <Mark kind="off" testId="login-item-chip">{t('loginItem.chip.failed')}</Mark>
            <Button testId="login-item-retry" disabled={busy} onClick={() => toggle(true)}>{t('loginItem.retry')}</Button>
          </>
        )}
        <Switch
          id={switchId}
          testId="login-item-switch"
          ariaLabel={t('loginItem.label')}
          ariaDescribedBy={noteId}
          checked={view === 'on' || view === 'approval'}
          disabled={busy}
          onChange={toggle}
        />
      </SettingRow>
    </div>
  );
}

/** 창을 닫으면 — 맥이 아닌 OS 에만 보인다(맥은 닫아도 앱이 남는다). 트레이를 못 띄우면 경고 한 줄(닫기 = 최소화). */
function CloseActionRow() {
  const t = useT();
  const [value, setValue] = useState<CloseAction>(() => readCloseAction());
  const [trayOk, setTrayOk] = useState<boolean | null>(null);
  const noteId = useId();
  useEffect(() => { if (desktopOs() !== 'mac') void trayAttach().then(setTrayOk); }, []);
  if (desktopOs() === 'mac' || trayOk === null) return null;
  const pick = (v: CloseAction) => {
    setValue(v);
    writeCloseAction(v);
    // 트레이 문구를 다시 밀 때 이 값도 실린다 — 지금 바로 Rust 에 알리려고 러너 상태 갱신을 기다리지 않는다.
    window.dispatchEvent(new Event('harkroom:close-action'));
  };
  return (
    <SettingRow
      testId="close-action-row"
      label={t('tray.closeAction.label')}
      note={t('tray.closeAction.hint')}
      noteId={noteId}
      below={trayOk === false ? <p role="alert" className="text-meta text-accent">! {t('tray.closeAction.noTray')}</p> : undefined}
    >
      <ChoiceSeg<CloseAction>
        label={t('tray.closeAction.label')}
        describedBy={noteId}
        value={value}
        options={[{ value: 'tray', label: t('tray.closeAction.tray') }, { value: 'quit', label: t('tray.closeAction.quit') }]}
        onChange={pick}
      />
    </SettingRow>
  );
}

/**
 * 전체 디스크 접근(macOS 권한). 안내 창을 거절한 뒤 **다시 여는 길은 여기 하나**다. 창에 포커스가 돌아올 때마다
 * 다시 확인한다. macOS 14 미만·데스크톱 밖이면 숨긴다.
 */
function FullDiskAccessRow() {
  const t = useT();
  const { status } = useFdaStatus();
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (status === null || status === 'unsupported') return null;

  const view: Record<Exclude<FdaStatus, 'unsupported'>, { label: string; note: string }> = {
    on: { label: t('fda.chip.on'), note: t('fda.row.on') },
    off: { label: t('fda.chip.off'), note: t('fda.row.off') },
    restart: { label: t('fda.chip.restart'), note: t('fda.row.restart') },
    unknown: { label: t('fda.chip.unknown'), note: t('fda.row.unknown') },
  };
  const act = (fn: () => Promise<void>) => {
    setError(null);
    fn().catch((e) => setError(t('fda.actionFailed', { reason: errorText(e, t) })));
  };

  return (
    <div data-testid="fda-row" data-state={status}>
      <SettingRow
        label={<>{t('fda.rowLabel')} <span className="font-normal text-fg-muted">({t('fda.group')})</span></>}
        note={view[status].note}
        below={error ? <p role="alert" className="text-danger">{error}</p> : undefined}
      >
        {status === 'on' || status === 'restart'
          ? <Mark kind={status === 'on' ? 'ok' : 'attention'} testId="fda-chip">{view[status].label}</Mark>
          // 꺼짐·모름은 고장이 아니다 — 켜지 않아도 앱은 그대로 돈다. 경고 표식을 달지 않는다.
          : <span data-testid="fda-chip" className="text-meta text-fg-muted">{view[status].label}</span>}
        {status === 'on' && <Button testId="fda-turn-off" onClick={() => act(() => getFdaSurface().openSettings())}>{t('fda.turnOffInSettings')}</Button>}
        {status === 'off' && <Button testId="fda-how-to" onClick={() => setOpen(true)}>{t('fda.howTo')}</Button>}
        {status === 'restart' && <Button testId="fda-row-restart" onClick={() => act(() => getFdaSurface().relaunch())}>{t('fda.restart')}</Button>}
      </SettingRow>
      {open && <FullDiskAccessDialog status={status} onClose={() => setOpen(false)} />}
    </div>
  );
}
