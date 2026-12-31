/**
 * 기기 상태 칩(실행 자격 화면 개선 P2, 2026-12-10) — 구독 풀이 **그 기기에서 어떤 상태인가**를 네 가지로만 말한다.
 *
 * - `present` 있음: 그 기기가 풀을 보고했고 로그인된 계정이 있다(파랑 — 초록은 적록색약에서 경고 노랑과 같아 보인다).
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
import { refusalNote, type DeviceRunner } from '../../lib/deviceRunner';

export type DeviceState = 'present' | 'absent' | 'loggedOut' | 'error';

/** 서버 풀 줄의 기기 하나(줄 상태 읽기의 `devices[]`·풀 목록의 `presence[]` 를 화면이 이 꼴로 모은다). */
export interface PoolDevice {
  operatorId: string;
  /** 사람이 읽는 기기 이름. 모르면 빈 문자열 — 칩은 「알 수 없는 기기」로 적는다(까닭을 아는 화면은 그 문구를 여기에 넣는다). */
  name: string;
  state: DeviceState;
  /** 서버 까닭 코드(`no_pool`·`logged_out`·`device_unusable` …). 없으면 상태만 그린다. */
  reason?: string;
  /** 이 에이전트의 러너가 그 기기에서 어떤가. 없으면(옛 서버·풀 목록 화면) 풀 상태만 그린다. */
  runner?: DeviceRunner;
  /** 못 쓰는 까닭을 부르는 화면이 따로 적는다 — 칩 아래에 되풀이하지 않는다. */
  whyNoted?: boolean;
}

/** 이 연결이 그 기기의 것이 아니다 — 고장이 아니라서 경고로 그리지 않는다. 다른 기기에만 준 API 키도 여기 든다. */
export const notOnDevice = (d: PoolDevice): boolean => d.state === 'absent' || d.reason === 'grant_other_device';

/** 풀은 쓸 수 있는데 그 기기가 에이전트 시작을 거절했나 — 풀이 없거나 못 쓰는 기기는 그 까닭이 먼저다. */
const refusedOn = (d: PoolDevice) => d.state === 'present' && d.runner?.state === 'refused';

const STATE_KEY: Record<DeviceState, MessageKey> = {
  present: 'deviceChip.state.present',
  absent: 'deviceChip.state.absent',
  loggedOut: 'deviceChip.state.loggedOut',
  error: 'deviceChip.state.error',
};

const STATE_CLASS: Record<DeviceState, string> = {
  present: 'border-state-active bg-state-active-surface text-state-active',
  absent: 'border-dashed border-border-strong text-fg-subtle',
  // 막힌 기기는 점선 테다(시안 v1) — 색을 빼도 돌 수 있는 기기와 갈린다.
  loggedOut: 'border-dashed border-warning-border bg-warning-surface text-warning',
  error: 'border-dashed border-warning-border bg-warning-surface text-warning',
};

/** 풀이 있는 기기에서 러너가 어떤가 → 칩 글자·표지·색. 꺼짐·모름은 쓸 수 있는 기기처럼 보이면 안 된다. */
const RUN: Record<DeviceRunner['state'], { key: MessageKey; mark: string; cls: string }> = {
  running: { key: 'deviceChip.run.running', mark: '✓', cls: STATE_CLASS.present },
  ready: { key: 'deviceChip.run.ready', mark: '✓', cls: STATE_CLASS.present },
  refused: { key: 'deviceChip.run.refused', mark: '✕', cls: STATE_CLASS.loggedOut },
  offline: { key: 'deviceChip.run.offline', mark: '○', cls: 'border-border-strong text-fg-subtle' },
  unknown: { key: 'deviceChip.run.unknown', mark: '?', cls: 'border-dashed border-border-strong text-fg-subtle' },
};

/** 상태 표지 — 색만으로 가르지 않게 모양도 다르다(색약·흑백 캡처). */
const STATE_MARK: Record<DeviceState, string> = { present: '●', absent: '○', loggedOut: '✕', error: '✕' };

/**
 * 서버 까닭 코드 → 문구 키. 모르는 코드(새 서버가 더한 것)는 뭉뚱그려 적는다 — 코드 글자를 그대로 보이지 않는다.
 * 풀·API 키·기기 로그인 줄이 모두 이 표를 쓴다.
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
    case 'no_key': return 'execCred.why.noKey';
    case 'secret_expired': return 'execCred.why.secretExpired';
    case 'owner_inactive': return 'execCred.why.ownerInactive';
    case 'no_value': return 'execCred.why.noValue';
    case 'not_own_agent': return 'execCred.why.notOwnAgent';
    case 'not_granted': return 'execCred.why.notGranted';
    case 'grant_other_device': return 'execCred.why.grantOtherDevice';
    case 'grant_suspended': return 'execCred.why.grantSuspended';
    case 'key_device_off': return 'execCred.why.keyDeviceOff';
    case 'device_not_allowed': return 'execCred.why.deviceNotAllowed';
    default: return 'execCred.why.other';
  }
}

export function DeviceChip({ device, isThisDevice = false }: { device: PoolDevice; isThisDevice?: boolean }) {
  const t = useT();
  const name = device.name || t('execCred.device.unknown');
  const state = notOnDevice(device) ? 'absent' : device.state;
  const stateLabel = t(STATE_KEY[state]);
  // 있음·없음은 칩 모양으로 충분하다 — 글자로는 로그아웃·오류만 덧붙인다(시안: 「linux-2 · 로그아웃」).
  const showState = state === 'loggedOut' || state === 'error';
  // 모르는 상태 글자(새 서버가 더한 것)는 undefined 라 풀 상태만 그린다.
  const look = device.state === 'present' && device.runner ? RUN[device.runner.state] : undefined;
  const run = look ? t(look.key) : null;
  return (
    <span
      data-testid="device-chip"
      data-state={state}
      data-runner={device.runner?.state}
      data-this-device={isThisDevice ? 'true' : undefined}
      aria-label={`${name} — ${stateLabel}${run ? ` · ${run}` : ''}${isThisDevice ? ` · ${t('deviceChip.thisDevice')}` : ''}`}
      className={`inline-flex max-w-full items-center gap-1.5 whitespace-nowrap rounded-full border px-2 py-px text-meta ${look?.cls ?? STATE_CLASS[state]}${isThisDevice ? ' ring-2 ring-link ring-offset-1 ring-offset-surface' : ''}`}
    >
      <span aria-hidden="true" className="w-3 text-center font-semibold">{look?.mark ?? STATE_MARK[state]}</span>
      <span className="min-w-0 truncate" title={name}>{name}</span>
      {showState && <span aria-hidden="true">· {stateLabel}</span>}
      {run && <span aria-hidden="true">· {run}</span>}
      {isThisDevice && <span aria-hidden="true" className="font-semibold text-link">{t('deviceChip.thisDevice')}</span>}
    </span>
  );
}

/**
 * 기기 칩 줄 — 「기기」 이름표 + 칩들 + 까닭 줄(툴팁에 숨기지 않는다). 까닭은 칩과 같은 순서로 선다.
 */
export function DeviceChipRow({ devices, thisDeviceId, notedAbove, explainThisDevice = false }: {
  devices: readonly PoolDevice[]; thisDeviceId?: string | null;
  /** 시작 거절·빠진 MCP 를 앞 줄이 이미 적은 기기 — 여기서는 칩만 세운다(시안 v1). */
  notedAbove?: ReadonlySet<string>;
  /** 「이 기기」에 연결이 없는 것도 까닭을 적는다(에이전트 설정 — 에이전트가 도는 기기라서). */
  explainThisDevice?: boolean;
}) {
  const t = useT();
  // 까닭이 같은 기기는 한 줄로 묶고, 그 줄은 처음 나온 기기의 자리에 둔다.
  const notes: { key: string; why?: MessageKey; names: string[]; quiet?: boolean; device?: PoolDevice }[] = [];
  for (const d of devices) {
    const why = whyOf(d, explainThisDevice && !!thisDeviceId && d.operatorId === thisDeviceId);
    if (why) {
      const same = notes.find((n) => n.why === why);
      const name = d.name || t('execCred.device.unknown');
      if (same) { same.names.push(name); same.quiet = same.quiet && notOnDevice(d); }
      else notes.push({ key: why, why, names: [name], quiet: notOnDevice(d) });
    } else if (hasRunnerNote(d) && !notedAbove?.has(d.operatorId)) notes.push({ key: d.operatorId, names: [], device: d });
  }
  return (
    <div data-testid="device-chip-row" className="space-y-1">
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="text-meta text-fg-subtle">{t('deviceChip.label')}</span>
        {devices.length === 0
          ? <span className="text-meta text-fg-subtle" data-testid="device-chip-none">{t('deviceChip.none')}</span>
          : devices.map((d) => <DeviceChip key={d.operatorId} device={d} isThisDevice={!!thisDeviceId && d.operatorId === thisDeviceId} />)}
      </div>
      {notes.map(({ key, why, names, quiet, device }) => (why ? (
        <div key={key} data-testid="device-chip-why" className={`text-meta ${quiet ? 'text-fg-muted' : 'text-warning'} [overflow-wrap:anywhere]`}>
          {/* 모든 기기가 같은 까닭이면 칩에 있는 이름을 되풀이하지 않는다. */}
          {devices.length > 1 && names.length === devices.length
            ? t(quiet ? 'deviceChip.whyAllQuiet' : 'deviceChip.whyAll', { why: t(why) })
            : t(quiet ? 'deviceChip.whyLineQuiet' : 'deviceChip.whyLine', { name: names.join(', '), why: t(why) })}
        </div>
      ) : device && <DeviceRunnerNote key={key} device={device} />))}
    </div>
  );
}

/** 이 연결을 그 기기에서 못 쓰는 까닭. 없는 것(정상)은 `explainAbsent` 일 때만 적는다. */
function whyOf(d: PoolDevice, explainAbsent: boolean): MessageKey | null {
  if (d.whyNoted || d.state === 'present' || (d.state === 'absent' && !explainAbsent)) return null;
  if (d.reason) return deviceWhyKey(d.reason);
  return d.state === 'loggedOut' ? 'deviceChip.why.loggedOut' : d.state === 'absent' ? 'deviceChip.why.noPool' : 'execCred.why.other';
}

/** 이 줄에 러너 이야기(시작 거절·빠진 MCP)가 적히는 기기인가. */
export const hasRunnerNote = (d: PoolDevice): boolean => refusedOn(d) || (d.state === 'present' && (d.runner?.missingMcp?.length ?? 0) > 0);

/** 시작을 거절한 기기의 까닭, 또는 MCP 를 빼고 도는 기기의 빠진 이름 — 늘 보이는 줄. 원문 코드는 title 에만 둔다. */
function DeviceRunnerNote({ device: d }: { device: PoolDevice }) {
  const t = useT();
  const name = d.name || t('execCred.device.unknown');
  if (refusedOn(d)) {
    return (
      <div data-testid="device-chip-refused" title={d.runner?.reason} className="text-meta text-warning [overflow-wrap:anywhere]">
        {t('deviceChip.whyLine', { name, why: refusalNote(d.runner?.reason ?? '', t) })}
      </div>
    );
  }
  return (
    <div data-testid="device-chip-missing-mcp" className="text-meta text-warning [overflow-wrap:anywhere]">
      {t('deviceChip.missingMcp', { name, names: (d.runner?.missingMcp ?? []).join(', ') })}
    </div>
  );
}
