/**
 * 기기 상태 칩(실행 자격 화면 개선 P2, 2026-12-10) — 구독 풀이 **그 기기에서 어떤 상태인가**를 네 가지로만 말한다.
 *
 * - `present` 있음: 그 기기가 풀을 보고했고 로그인된 계정이 있다(초록).
 * - `absent` 없음: 그 기기에는 이 풀이 없다 — 정상 상태라 경고색을 쓰지 않는다(점선·회색).
 * - `loggedOut` 로그아웃: 풀은 있는데 로그인된 계정이 없다(경고색).
 * - `error` 오류: 기기 회수·하네스 안 깔림처럼 쓸 수 없는 까닭이 있다(위험색).
 *
 * 옛 ✓/× 두 글자는 「없음(정상)」과 「못 씀(오류)」이 같은 회색 ×로 보였고 까닭은 툴팁에만 있었다 — 그래서
 * 로그아웃·오류의 까닭은 칩 아래 한 줄로 **늘 보인다**(`DeviceWhyLines`). 「이 기기」는 화면이 정한다
 * (Run 탭 = 에이전트가 도는 기기, Provider accounts = 이 앱이 도는 기기) — 칩은 `isThisDevice` 만 받는다.
 * 파란 테는 강조색(주황)이 아니라 링크색이다(`accentBudget.test.tsx` — 강조는 나를 막는 것에만).
 */
import { useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n/en';

export type DeviceState = 'present' | 'absent' | 'loggedOut' | 'error';

/** 서버 풀 줄의 기기 하나(줄 상태 읽기의 `devices[]`·풀 목록의 `presence[]` 를 화면이 이 꼴로 모은다). */
export interface PoolDevice {
  operatorId: string;
  /** 사람이 읽는 기기 이름. 모르면 빈 문자열 — 칩은 「알 수 없는 기기」로 적는다(까닭을 아는 화면은 그 문구를 여기에 넣는다). */
  name: string;
  state: DeviceState;
  /** 서버 까닭 코드(`no_pool`·`logged_out`·`device_unusable` …). 없으면 상태만 그린다. */
  reason?: string;
}

const STATE_KEY: Record<DeviceState, MessageKey> = {
  present: 'deviceChip.state.present',
  absent: 'deviceChip.state.absent',
  loggedOut: 'deviceChip.state.loggedOut',
  error: 'deviceChip.state.error',
};

const STATE_CLASS: Record<DeviceState, string> = {
  present: 'border-success bg-success-surface text-success',
  absent: 'border-dashed border-border-strong text-fg-subtle',
  loggedOut: 'border-warning-border bg-warning-surface text-warning',
  error: 'border-danger-border bg-danger-surface text-danger',
};

/** 상태 표지 — 색만으로 가르지 않게 모양도 다르다(색약·흑백 캡처). */
const STATE_MARK: Record<DeviceState, string> = { present: '●', absent: '○', loggedOut: '⏻', error: '!' };

/**
 * 서버 까닭 코드 → 문구 키. 모르는 코드(새 서버가 더한 것)는 뭉뚱그려 적는다 — 코드 글자를 그대로 보이지 않는다.
 * `AgentExecCredentials` 의 `whyText` 와 같은 표에 기기 칩의 새 코드 둘(`no_pool`·`logged_out`)을 더했다.
 */
export function deviceWhyKey(code: string | undefined): MessageKey {
  switch (code) {
    case 'no_pool': return 'deviceChip.why.noPool';
    case 'logged_out': return 'deviceChip.why.loggedOut';
    case 'device_unusable': return 'execCred.why.deviceUnusable';
    case 'harness_mismatch': return 'execCred.why.harnessMismatch';
    case 'harness_not_installed': return 'execCred.why.harnessNotInstalled';
    case 'other_device': return 'execCred.why.otherDevice';
    case 'not_owner_added': return 'execCred.why.notOwnerAdded';
    default: return 'execCred.why.other';
  }
}

export function DeviceChip({ device, isThisDevice = false }: { device: PoolDevice; isThisDevice?: boolean }) {
  const t = useT();
  const name = device.name || t('execCred.device.unknown');
  const stateLabel = t(STATE_KEY[device.state]);
  // 있음·없음은 칩 모양으로 충분하다 — 글자로는 로그아웃·오류만 덧붙인다(시안: 「linux-2 · 로그아웃」).
  const showState = device.state === 'loggedOut' || device.state === 'error';
  return (
    <span
      data-testid="device-chip"
      data-state={device.state}
      data-this-device={isThisDevice ? 'true' : undefined}
      aria-label={`${name} — ${stateLabel}${isThisDevice ? ` · ${t('deviceChip.thisDevice')}` : ''}`}
      className={`inline-flex items-center gap-1.5 whitespace-nowrap rounded-full border px-2 py-px text-meta ${STATE_CLASS[device.state]}${isThisDevice ? ' ring-2 ring-link ring-offset-1 ring-offset-surface' : ''}`}
    >
      <span aria-hidden="true" className="w-3 text-center font-semibold">{STATE_MARK[device.state]}</span>
      <span>{name}</span>
      {showState && <span aria-hidden="true">· {stateLabel}</span>}
      {isThisDevice && <span aria-hidden="true" className="font-semibold text-link">{t('deviceChip.thisDevice')}</span>}
    </span>
  );
}

/** 기기 칩 줄 — 「기기」 이름표 + 칩들 + 로그아웃·오류 기기의 까닭 한 줄씩(툴팁에 숨기지 않는다). */
export function DeviceChipRow({ devices, thisDeviceId }: { devices: readonly PoolDevice[]; thisDeviceId?: string | null }) {
  const t = useT();
  const why = devices.filter((d) => (d.state === 'loggedOut' || d.state === 'error'));
  return (
    <div data-testid="device-chip-row" className="space-y-1">
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="text-meta text-fg-subtle">{t('deviceChip.label')}</span>
        {devices.length === 0
          ? <span className="text-meta text-fg-subtle" data-testid="device-chip-none">{t('deviceChip.none')}</span>
          : devices.map((d) => <DeviceChip key={d.operatorId} device={d} isThisDevice={!!thisDeviceId && d.operatorId === thisDeviceId} />)}
      </div>
      {why.map((d) => (
        <div
          key={d.operatorId}
          data-testid="device-chip-why"
          className={`text-meta ${d.state === 'error' ? 'text-danger' : 'text-warning'}`}
        >
          {t('deviceChip.whyLine', {
            name: d.name || t('execCred.device.unknown'),
            why: t(d.reason ? deviceWhyKey(d.reason) : d.state === 'loggedOut' ? 'deviceChip.why.loggedOut' : 'execCred.why.other'),
          })}
        </div>
      ))}
    </div>
  );
}
