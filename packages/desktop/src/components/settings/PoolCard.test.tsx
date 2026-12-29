/**
 * 공용 풀 카드·기기 상태 칩(실행 자격 화면 개선 P2) — 상태 네 가지가 모양·글자로 갈리고, 「이 기기」 테가 화면이
 * 준 기기에만 서고, 하네스가 달라도 같은 구조로 그려지는지 본다.
 */
import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen, within } from '@testing-library/react';

import { DeviceChip, DeviceChipRow, deviceWhyKey, type PoolDevice } from './DeviceChip';
import { CredentialKindBadge, PoolCard, type PoolAccount } from './PoolCard';

afterEach(() => cleanup());

const NOW = Date.UTC(2026, 0, 1, 12, 0, 0);
const DEVICES: PoolDevice[] = [
  { operatorId: 'op-a', name: 'mac-a', state: 'present' },
  { operatorId: 'op-b', name: 'laptop-b', state: 'absent', reason: 'no_pool' },
  { operatorId: 'op-c', name: 'linux-c', state: 'loggedOut', reason: 'logged_out' },
  { operatorId: 'op-d', name: 'mac-d', state: 'error', reason: 'device_unusable' },
];
const usage = (account: string) => ({
  account,
  session: { usedPercent: 4, resetsAtMs: NOW + 3_600_000 },
  weekly: { usedPercent: 38, resetsAtMs: NOW + 86_400_000 * 3 },
  fetchedAtMs: NOW,
});
const ACCOUNTS: PoolAccount[] = [
  { name: 'team-a', plan: 'team', usage: usage('team-a') },
  { name: 'team-b', loggedOut: true, usage: null },
];

describe('DeviceChip — 네 상태', () => {
  it('상태마다 data-state·표지가 다르고, 로그아웃·오류만 상태 글자를 덧붙인다', () => {
    render(<div>{DEVICES.map((d) => <DeviceChip key={d.operatorId} device={d} />)}</div>);
    const chips = screen.getAllByTestId('device-chip');
    expect(chips.map((c) => c.dataset.state)).toEqual(['present', 'absent', 'loggedOut', 'error']);
    expect(chips[0]!.textContent).toBe('●mac-a');
    expect(chips[1]!.className).toContain('border-dashed');
    expect(chips[1]!.textContent).toBe('○laptop-b');
    expect(chips[2]!.textContent).toContain('Logged out');
    expect(chips[3]!.textContent).toContain('Unavailable');
    // 상태는 aria 로도 말한다 — 색·모양만으로 가르지 않는다.
    expect(chips[1]!.getAttribute('aria-label')).toBe('laptop-b — Not present');
  });

  it('「이 기기」 테는 isThisDevice 인 칩에만 선다', () => {
    render(<DeviceChipRow devices={DEVICES} thisDeviceId="op-b" />);
    const chips = screen.getAllByTestId('device-chip');
    const here = chips.filter((c) => c.dataset.thisDevice === 'true');
    expect(here).toHaveLength(1);
    expect(here[0]!.textContent).toContain('laptop-b');
    expect(here[0]!.textContent).toContain('This device');
    expect(here[0]!.className).toContain('ring-link');
    expect(chips.filter((c) => c.className.includes('ring-link'))).toHaveLength(1);
  });

  it('로그아웃·오류 기기의 까닭은 툴팁이 아니라 한 줄로 늘 보인다(있음·없음은 줄이 없다)', () => {
    render(<DeviceChipRow devices={DEVICES} />);
    const lines = screen.getAllByTestId('device-chip-why').map((l) => l.textContent);
    expect(lines).toEqual([
      'linux-c: ✕ The connection is there but no account is signed in',
      'mac-d: ✕ The device was revoked or cannot run this agent',
    ]);
  });

  it('까닭은 칩과 같은 순서이고, 모든 기기가 같은 까닭이면 이름을 되풀이하지 않는다', () => {
    const refused: PoolDevice = { operatorId: 'op-1', name: 'studio', state: 'present', runner: { state: 'refused', reason: 'local_consent_missing' } };
    const out = (operatorId: string, name: string): PoolDevice => ({ operatorId, name, state: 'loggedOut', reason: 'logged_out' });
    const { container, unmount } = render(<DeviceChipRow devices={[refused, out('op-2', 'lab')]} />);
    expect([...container.querySelectorAll('.text-warning[data-testid^="device-chip-"]')].map((x) => x.getAttribute('data-testid')))
      .toEqual(['device-chip-refused', 'device-chip-why']);
    unmount();
    render(<DeviceChipRow devices={[out('op-1', 'studio'), out('op-2', 'lab')]} />);
    expect(screen.getByTestId('device-chip-why').textContent).toBe('✕ The connection is there but no account is signed in');
  });

  it('「이 기기」에 연결이 없는 까닭은 에이전트 설정에서만 적는다', () => {
    const devices: PoolDevice[] = [{ operatorId: 'op-1', name: 'studio', state: 'present' }, { operatorId: 'op-2', name: 'lab', state: 'absent', reason: 'no_pool' }];
    const { rerender } = render(<DeviceChipRow devices={devices} thisDeviceId="op-2" />);
    expect(screen.queryByTestId('device-chip-why')).toBeNull();
    rerender(<DeviceChipRow devices={devices} thisDeviceId="op-2" explainThisDevice />);
    expect(screen.getByTestId('device-chip-why').textContent).toBe('lab: This device does not have this connection');
  });

  it('까닭 코드: 새 코드 둘을 알고, 모르는 코드는 코드 글자 대신 뭉뚱그린다', () => {
    expect(deviceWhyKey('no_pool')).toBe('deviceChip.why.noPool');
    expect(deviceWhyKey('logged_out')).toBe('deviceChip.why.loggedOut');
    expect(deviceWhyKey('future_code')).toBe('execCred.why.other');
  });

  it('기기가 하나도 없으면 빈 칸 대신 그렇다고 적는다', () => {
    render(<DeviceChipRow devices={[]} />);
    expect(screen.getByTestId('device-chip-none').textContent).toBe('No device has this connection');
  });
});

describe('CredentialKindBadge', () => {
  it('종류 셋이 서로 다른 글자·색으로 갈린다', () => {
    render(<div>{(['pool', 'key', 'local'] as const).map((k) => <CredentialKindBadge key={k} kind={k} />)}</div>);
    const badges = screen.getAllByTestId('cred-kind-badge');
    expect(badges.map((b) => b.textContent)).toEqual(['▦Subscription', '⚿API key', '▭Device login']);
    expect(new Set(badges.map((b) => b.className)).size).toBe(3);
  });
});

describe('PoolCard', () => {
  it('머리줄(종류·하네스·풀 이름·계정 수) → 기기 칩 → 계정 줄 순서로 그린다', () => {
    render(<PoolCard harness="claude-code" name="main" isDefault devices={DEVICES} thisDeviceId="op-a" accounts={ACCOUNTS} usageKnown nowMs={NOW} />);
    const card = screen.getByTestId('pool-card');
    const head = within(card).getByTestId('pool-card-head');
    expect(within(head).getByTestId('cred-kind-badge').dataset.kind).toBe('pool');
    expect(within(head).getByTestId('harness-chip').textContent).toBe('Claude Code');
    expect(within(head).getByTestId('pool-card-name').textContent).toBe('main');
    expect(within(head).getByText('Default connection')).toBeTruthy();
    expect(within(head).getByTestId('pool-card-summary').textContent).toBe('2 accounts · 1 logged out');
    const rows = within(card).getAllByTestId('pool-card-account');
    expect(rows).toHaveLength(2);
    expect(within(rows[0]!).getByTestId('provider-usage')).toBeTruthy();
    expect(within(rows[1]!).getByTestId('pool-card-logged-out')).toBeTruthy();
  });

  it('기기를 모르면(devices=null) 기기 줄을 그리지 않는다 — 「보고한 기기가 없다」고 단정하지 않는다(designer 1)', () => {
    render(<PoolCard harness="claude-code" name="main" devices={null} accounts={ACCOUNTS} usageKnown nowMs={NOW} />);
    expect(screen.queryByTestId('device-chip-row')).toBeNull();
    expect(screen.queryByTestId('device-chip-none')).toBeNull();
  });

  it('collapsed 면 계정 줄만 접고 머리줄의 계정 수·기기 칩은 남는다', () => {
    render(<PoolCard harness="claude-code" name="main" devices={DEVICES} accounts={ACCOUNTS} usageKnown collapsed nowMs={NOW} />);
    expect(screen.queryByTestId('pool-card-accounts')).toBeNull();
    expect(screen.getByTestId('pool-card-summary').textContent).toContain('2 accounts');
    expect(screen.getAllByTestId('device-chip')).toHaveLength(4);
  });

  it('사용량 출처가 없는 하네스(Kilo)는 막대 자리에 「사용량 모름」을 쓴다', () => {
    render(<PoolCard harness="kilo" name="home" devices={DEVICES} accounts={[{ name: 'solo', usage: null }]} usageKnown={false} nowMs={NOW} />);
    expect(screen.getByTestId('pool-card-usage-unknown').textContent).toBe('Usage unknown');
    expect(screen.queryByTestId('provider-usage')).toBeNull();
    expect(screen.queryByTestId('provider-usage-skeleton')).toBeNull();
  });

  it('하네스가 달라도 같은 구조다 — Claude Code·Codex·Kilo 카드의 testid 뼈대가 같다', () => {
    const skeleton = (el: Element): string[] =>
      Array.from(el.querySelectorAll('[data-testid]')).map((n) => n.getAttribute('data-testid')!);
    const shapes = (['claude-code', 'codex', 'kilo'] as const).map((h) => {
      const { container, unmount } = render(
        <PoolCard harness={h} name="p" devices={DEVICES} accounts={[{ name: 'a', usage: null }]} usageKnown={false} nowMs={NOW} />,
      );
      const s = skeleton(container);
      unmount();
      return s;
    });
    expect(shapes[1]).toEqual(shapes[0]);
    expect(shapes[2]).toEqual(shapes[0]);
  });

  it('제목은 풀 이름이다 — 하네스 이름·해시를 제목에 섞지 않는다', () => {
    render(<PoolCard harness="codex" name="home" devices={[]} accounts={[]} usageKnown nowMs={NOW} />);
    expect(screen.getByTestId('pool-card-name').textContent).toBe('home');
    expect(screen.getByTestId('pool-card').getAttribute('aria-label')).toBe('home');
  });
});

describe('DeviceChipRow — 그 기기의 러너 상태', () => {
  const on = (runner?: PoolDevice['runner'], state: PoolDevice['state'] = 'present'): PoolDevice[] => [{ operatorId: 'op-a', name: 'mac-a', state, runner }];

  it('거절한 기기는 ✕와 글자로 갈리고 까닭을 사람 말로 보인다 — 원문 코드는 title 에만', () => {
    render(<DeviceChipRow devices={on({ state: 'refused', reason: 'local_consent_missing', at: '2026-01-01T00:00:00Z' })} />);
    expect(screen.getByTestId('device-chip').textContent).toBe('✕mac-a· Refused to start');
    const why = screen.getByTestId('device-chip-refused');
    expect(why.textContent).toContain('mac-a: ✕ This agent is not in this device’s Harkroom settings');
    expect(why.textContent).not.toContain('local_consent_missing');
    expect(why.getAttribute('title')).toBe('local_consent_missing');
  });

  it('도는 기기는 ✓, 빠진 MCP 는 이름을 한 줄로 보인다', () => {
    render(<DeviceChipRow devices={on({ state: 'running', missingMcp: ['jira', 'slack'] })} />);
    expect(screen.getByTestId('device-chip').textContent).toBe('✓mac-a· Agent running');
    expect(screen.getByTestId('device-chip-missing-mcp').textContent).toContain('jira, slack');
    expect(screen.queryByTestId('device-chip-refused')).toBeNull();
  });

  it('꺼진 기기·상태를 모르는 기기는 쓸 수 있는 기기처럼 보이지 않는다', () => {
    render(<DeviceChipRow devices={[...on({ state: 'offline' }), { operatorId: 'op-b', name: 'mac-b', state: 'present', runner: { state: 'unknown' } }]} />);
    const [off, unknown] = screen.getAllByTestId('device-chip');
    expect(off!.textContent).toBe('○mac-a· Disconnected');
    expect(unknown!.textContent).toBe('?mac-b· Status unknown');
    expect(unknown!.className).toContain('border-dashed');
    expect(off!.className).not.toContain('border-dashed');
    for (const c of [off!, unknown!]) expect(c.className).not.toContain('text-state-active');
    expect(off!.getAttribute('aria-label')).toContain('Disconnected');
  });

  it('옛 서버(칸 없음)·풀이 없는 기기는 전과 같다', () => {
    const html = (d: PoolDevice[]) => {
      const { container, unmount } = render(<DeviceChipRow devices={d} />);
      const text = container.textContent;
      unmount();
      return text;
    };
    const plain = html(on());
    expect(plain).toContain('●mac-a');
    expect(html(on({ state: 'refused', reason: 'x' }, 'absent'))).toBe(html(on(undefined, 'absent')));
  });
});
