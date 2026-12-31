/**
 * 구독 풀 카드와 자격 종류 배지(실행 자격 화면 개선 P2, 2026-12-10).
 *
 * **하네스가 달라도 같은 카드 하나다.** 머리줄(종류 배지 · 하네스 칩 · 풀 이름 · 계정 수) → 기기 칩 줄 → 계정 줄
 * (5시간·주간 사용량). Claude Code·Codex·Kilo 가 같은 컴포넌트를 지나므로 모양이 갈릴 자리가 없다 — 하네스마다
 * 다른 것은 데이터뿐이다(사용량 출처가 없는 하네스는 계정 줄에 「사용량 모름」을 같은 칸에 쓴다).
 *
 * 제목은 풀 이름이다 — 「<하네스> pool <해시 6자>」 같은 자동 이름은 편집 화면 몫이라 여기엔 없다.
 * Run 탭은 `collapsed` 로 계정 줄만 접는다(머리줄의 계정 수·로그아웃 수는 남는다).
 * 이 PR 은 컴포넌트만 둔다 — Run 탭·Provider accounts 에 끼우는 것은 뒤 PR 이다.
 */
import type { ReactNode } from 'react';

import { useT } from '../../i18n/useT';
import type { MessageKey } from '../../i18n/en';
import type { ProviderAccountUsage } from '../../lib/providerUsage';
import { DeviceChipRow, type PoolDevice } from './DeviceChip';
import { harnessName } from './ExecKeyForms';
import { ProviderUsageBars, ProviderUsageSkeleton } from './ProviderUsageBars';

export type CredentialKind = 'pool' | 'key' | 'local';

const KIND_KEY: Record<CredentialKind, MessageKey> = {
  pool: 'credKind.pool',
  key: 'credKind.key',
  local: 'credKind.local',
};

/** 종류 배지의 글자·면. 상태색(초록·경고·위험)과 강조색(주황)은 쓰지 않는다 — 종류는 상태가 아니다. */
const KIND_BADGE: Record<CredentialKind, string> = {
  pool: 'bg-saved-surface text-saved',
  key: 'bg-surface-lane text-fg-lane',
  local: 'bg-surface-agent text-fg-agent',
};

/** 카드·줄 왼쪽의 색 띠 — 배지와 같은 색이다. */
export const KIND_STRIPE: Record<CredentialKind, string> = {
  pool: 'border-l-saved',
  key: 'border-l-fg-lane',
  local: 'border-l-fg-agent',
};

const KIND_MARK: Record<CredentialKind, string> = { pool: '▦', key: '⚿', local: '▭' };

export function CredentialKindBadge({ kind }: { kind: CredentialKind }) {
  const t = useT();
  return (
    <span
      data-testid="cred-kind-badge"
      data-kind={kind}
      className={`inline-flex items-center gap-1 whitespace-nowrap rounded-row px-1.5 py-px text-meta font-semibold ${KIND_BADGE[kind]}`}
    >
      <span aria-hidden="true">{KIND_MARK[kind]}</span>
      {t(KIND_KEY[kind])}
    </span>
  );
}

export function HarnessChip({ harness, label }: { harness: string; label?: string }) {
  return (
    <span data-testid="harness-chip" className="whitespace-nowrap rounded-row border border-border px-1.5 text-meta text-fg">
      {label ?? harnessName(harness)}
    </span>
  );
}

/** 풀 안의 계정 하나. */
export interface PoolAccount {
  /** 계정 이름(사람이 붙인 이름). 메일은 화면이 넣지 않는다. */
  name: string;
  /** 요금제·팀 같은 부제(있으면). */
  plan?: string;
  /** 로그인이 풀렸는가 — 그러면 사용량 대신 로그아웃 칩을 그린다. */
  loggedOut?: boolean;
  /** 사용량 스냅숏. `null` = 아직 답이 없다(자리표시) — `usageKnown` 이 거짓이면 보지 않는다. */
  usage: ProviderAccountUsage | null;
}

export interface PoolCardProps {
  /** 줄의 종류 — 배지와 왼쪽 띠. 에이전트 설정의 연결 줄은 API 키·기기 로그인도 같은 카드로 그린다. */
  kind?: CredentialKind;
  /** `null` = 하네스 하나로 정할 수 없는 줄(여럿을 덮는 API 키) — 칩을 그리지 않는다. */
  harness: string | null;
  /** 칩의 글자. 없으면 하네스 이름이다(에이전트 설정은 「Claude」 같은 서비스 이름을 준다). */
  service?: string;
  /** 풀 이름 — 카드 제목. */
  name: string;
  /** 기본 풀인가(이름 옆 「기본 풀」). */
  isDefault?: boolean;
  /** 기기 칩. `null` = 모름(옛 서버·주인 아님·읽는 중) — 기기 줄을 그리지 않는다. 빈 배열 = 보고한 기기가 없다. */
  devices: readonly PoolDevice[] | null;
  /** 파란 테로 짚을 「이 기기」. 화면이 정한다 — Run 탭은 에이전트가 도는 기기, Provider accounts 는 이 앱이 도는 기기. */
  thisDeviceId?: string | null;
  /** 앞 줄이 러너 이야기를 이미 적은 기기(`DeviceChipRow`). */
  notedAbove?: ReadonlySet<string>;
  accounts: readonly PoolAccount[];
  /** 이 하네스가 사용량 창을 주는가. 거짓이면(예: Kilo) 계정 줄의 막대 자리에 「사용량 모름」. */
  usageKnown: boolean;
  /** 사용량 첫 답을 기다리는 중인가 — 막대 자리에 자리표시. */
  usageLoading?: boolean;
  /** 계정 줄을 접는다(Run 탭). */
  collapsed?: boolean;
  /** 사용량 막대의 복귀 시각 계산 기준. */
  nowMs: number;
  /** 풀 이름 바로 뒤에 붙일 표(「지금 쓰는 연결」). */
  nameExtra?: ReactNode;
  /** 머리줄 오른쪽 동작(편집·더하기·이동 등) — 화면마다 다르다. */
  actions?: ReactNode;
  /** 기기 줄 바로 아래의 글(에이전트 설정의 못 쓰는 까닭 등). */
  notes?: ReactNode;
  /** 「이 기기」에 이 연결이 없으면 그 까닭도 적는다 — 에이전트 설정만. 연결 목록 화면에서는 없는 것이 정상이다. */
  explainThisDevice?: boolean;
  /** 기기 줄을 그리지 않는다 — 쓸 기기를 하나도 안 고른 키 줄(그 말은 `notes` 가 한다). */
  hideDevices?: boolean;
  /** 기기 줄 뒤에 붙일 것(쓰는 에이전트 수 등). */
  deviceExtra?: ReactNode;
  /** 계정 줄 대신 그릴 본문(P4 제공업체 계정 — 계정마다 메뉴·다시 로그인·관문 줄이 있는 화면). 주면 `accounts` 는 머리줄 셈에만 쓴다. */
  children?: ReactNode;
  /** 계정 목록을 아는가 — 거짓이면(Run 탭은 계정을 읽지 않는다) 머리줄의 계정 수를 그리지 않는다. 「계정 0개」로 읽히면 안 된다. */
  accountsKnown?: boolean;
}

export function PoolCard({
  kind = 'pool', harness, service, name, isDefault = false, devices, thisDeviceId, notedAbove, accounts, usageKnown, usageLoading = false,
  collapsed = false, nowMs, nameExtra, actions, notes, explainThisDevice, hideDevices = false, deviceExtra, children, accountsKnown = true,
}: PoolCardProps) {
  const t = useT();
  const loggedOut = accounts.filter((a) => a.loggedOut).length;
  return (
    <section
      data-testid="pool-card"
      data-harness={harness ?? undefined}
      data-kind={kind}
      data-collapsed={collapsed ? 'true' : undefined}
      aria-label={name}
      className={`overflow-hidden rounded-row border border-l-4 border-border bg-surface-raised ${KIND_STRIPE[kind]}`}
    >
      <div data-testid="pool-card-head" className="flex flex-wrap items-center gap-2 px-3 pt-2.5 pb-2">
        <CredentialKindBadge kind={kind} />
        {harness !== null && <HarnessChip harness={harness} label={service} />}
        <span data-testid="pool-card-name" className="min-w-0 text-body font-semibold text-fg [overflow-wrap:anywhere]">{name}</span>
        {nameExtra}
        {isDefault && <span className="text-meta text-fg-subtle">{t('poolCard.default')}</span>}
        {accountsKnown && (
          <span data-testid="pool-card-summary" className="text-meta text-fg-subtle">
            {t('poolCard.accounts', { count: accounts.length })}
            {loggedOut > 0 && <span className="text-warning"> · {t('poolCard.loggedOutCount', { count: loggedOut })}</span>}
          </span>
        )}
        <span className="flex-1" />
        {actions}
      </div>
      {(devices !== null || notes || deviceExtra) && (
        <div className="flex flex-wrap items-start gap-2 px-3 pb-2.5">
          <div className="min-w-0 flex-1 space-y-1">
            {devices !== null && !hideDevices && <DeviceChipRow devices={devices} thisDeviceId={thisDeviceId} notedAbove={notedAbove} explainThisDevice={explainThisDevice} />}
            {notes}
          </div>
          {deviceExtra}
        </div>
      )}
      {!collapsed && children !== undefined && (
        <div data-testid="pool-card-body" className="divide-y divide-border border-t border-border">{children}</div>
      )}
      {!collapsed && children === undefined && accounts.length > 0 && (
        <ul data-testid="pool-card-accounts" className="divide-y divide-border border-t border-border">
          {accounts.map((a) => (
            <li key={a.name} data-testid="pool-card-account" className="flex flex-wrap items-center gap-x-4 gap-y-1 px-3 py-2">
              <div className="w-40 min-w-0 shrink-0">
                <div className="truncate text-body font-medium text-fg">{a.name}</div>
                {a.plan && <div className="truncate text-meta text-fg-subtle">{a.plan}</div>}
              </div>
              <div className="min-w-[12rem] flex-1">
                {a.loggedOut
                  ? (
                    <span data-testid="pool-card-logged-out" className="inline-flex items-center gap-1 rounded-full border border-warning-border bg-warning-surface px-2 py-px text-meta text-warning">
                      <span aria-hidden="true">⏻</span>{t('deviceChip.state.loggedOut')}
                    </span>
                  )
                  : !usageKnown
                    ? <span data-testid="pool-card-usage-unknown" className="text-meta text-fg-subtle">{t('poolCard.usageUnknown')}</span>
                    : a.usage
                      ? <ProviderUsageBars usage={a.usage} nowMs={nowMs} />
                      : usageLoading ? <ProviderUsageSkeleton /> : <span className="text-meta text-fg-subtle">{t('poolCard.usageNone')}</span>}
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
