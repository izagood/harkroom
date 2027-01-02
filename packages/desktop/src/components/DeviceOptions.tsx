import type { ReactNode } from 'react';
import type { PickDevice } from '../lib/api';
import { deviceWhy, usable } from '../lib/deviceWait';
import { useT } from '../i18n/useT';

/** 켜짐·꺼짐 — 색이 아니라 기호와 글자로 가른다. */
export function DeviceState({ live }: { live: boolean }) {
  const t = useT();
  return live
    ? <span className="shrink-0 whitespace-nowrap text-meta font-medium text-state-active"><span aria-hidden="true">● </span>{t('devicePick.on')}</span>
    : <span className="shrink-0 whitespace-nowrap text-meta text-fg-muted"><span aria-hidden="true">○ </span>{t('devicePick.off')}</span>;
}

/** 기기 고르기의 한 줄. 고를 수 없는 기기도 숨기지 않고 까닭을 적는다. */
export function DeviceOption({ name, checked, disabled, onPick, title, note, state, aside, below }: {
  /** 라디오 묶음 이름. */
  name: string;
  checked: boolean; disabled?: boolean; onPick: () => void;
  title: string; note?: ReactNode; state?: ReactNode; aside?: ReactNode; below?: ReactNode;
}) {
  return (
    <li data-testid="device-option" data-checked={checked} className={`rounded-row border px-2.5 py-1.5 ${checked ? 'border-state-active bg-state-active-surface' : 'border-border bg-surface-raised'}`}>
      <div className="flex items-start gap-2">
        <label className={`flex min-w-0 flex-1 items-start gap-2 ${disabled ? 'cursor-default' : 'cursor-pointer'}`}>
          <input type="radio" name={name} className="app-radio mt-0.5 shrink-0" checked={checked} disabled={disabled} onChange={onPick} />
          <span className="min-w-0 flex-1">
            <span className="flex flex-wrap items-baseline gap-x-2">
              <span className={`min-w-0 text-body font-medium [overflow-wrap:anywhere] ${disabled ? 'text-fg-muted' : 'text-fg'}`}>{title}</span>
              {state}
            </span>
            {note && <span className="block text-meta text-fg-muted">{note}</span>}
          </span>
        </label>
        {aside}
      </div>
      {below}
    </li>
  );
}

/** 기기 하나를 고르기 한 줄로. `needLive` 면 꺼진 기기도 고를 수 없다(지금 시작할 곳을 고를 때). */
export function DeviceChoice({ device, name, checked, disabled, needLive, onPick, chip, aside, below }: {
  device: PickDevice; name: string; checked: boolean; disabled?: boolean; needLive?: boolean; onPick: () => void;
  chip?: ReactNode; aside?: ReactNode; below?: ReactNode;
}) {
  const ok = usable(device);
  const t = useT();
  return (
    <DeviceOption name={name} title={device.name} checked={checked} disabled={disabled || !ok || (needLive === true && !device.live)} onPick={onPick}
      state={<><DeviceState live={device.live} />{chip}</>}
      note={ok ? undefined : <span><span aria-hidden="true">✕ </span>{deviceWhy(device, t)}</span>}
      aside={aside} below={below} />
  );
}
