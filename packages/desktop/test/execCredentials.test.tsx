// CR7 「쓸 자격」 — 에이전트 실행 탭의 자격 칸, 스레드 자격 칩, 시스템 줄.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import type { MessageRow } from '@harkroom/shared';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { AgentExecCredentials, limitMark, limitUntilText, tierChoices } from '../src/components/settings/AgentExecCredentials';
import { ThreadCredentialChips, useThreadCredentialRows } from '../src/components/ThreadCredentialChips';

/** 패널처럼 훅으로 한 번 읽어 칩 줄에 넘긴다. */
function Chips({ agents }: { agents: { id: string; handle: string }[] }) {
  const { rows, reload } = useThreadCredentialRows('c1', 'r1', 0);
  return <ThreadCredentialChips channelId="c1" rootId="r1" agents={agents} rows={rows} onChanged={reload} />;
}
import type { OperatorView } from '@harkroom/shared';
import type { ExecCredentialRow, ExecLinesView } from '../src/lib/api';
import { systemText } from '../src/lib/systemText';
import { systemLineShape } from '../src/lib/systemLine';
import { translator } from '../src/i18n';
import { fakeApi } from './helpers/fakeApi';
import { useActiveStore } from '../src/state/communities';
import { ApiError } from '../src/lib/api';

const cred = (id: string, kind: ExecCredentialRow['kind'], over: Partial<ExecCredentialRow> = {}): ExecCredentialRow => ({
  id, name: id, kind, harnesses: kind === 'local' ? [] : ['claude-code'], keyLinkId: null, operatorId: null, poolName: null, usable: true, ...over,
});
const LOCAL = cred('local-1', 'local', { name: 'local' });

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => {
  usePrefsStore.getState().setLocale('system');
  cleanup();
  setController(null as unknown as Controller);
});

describe('AgentExecCredentials', () => {
  it('한 번도 설정 안 했으면 로컬로 돈다고 설명하고, 풀이 없으면 지어내지 않고 빈 줄을 쓴다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [cred('team key', 'key'), cred('router key', 'key', { harnesses: ['opencode'] }), LOCAL]),
      agentExecCredentials: vi.fn(async () => ({ configured: false, credentials: [] })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    await screen.findByTestId('exec-credentials-unset');
    expect(screen.queryByTestId('exec-credentials-blocked')).toBeNull();
    // 빈 묶음(구독 풀 0)은 그리지 않는다(designer s415 B).
    expect(screen.queryByTestId('exec-credentials-group-pool')).toBeNull();
    expect(screen.getByText('배정 기기 로컬')).toBeTruthy();
    // 하네스가 안 맞는 줄은 흐리게 + 까닭, 더하지 못한다.
    expect(screen.getByTestId('exec-credential-router key').getAttribute('data-dim')).toBe('true');
    expect(screen.getByTestId('exec-credential-reason-router key').textContent).toContain('claude-code');
    expect((screen.getByTestId('exec-credential-add-router key') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByTestId('exec-credential-add-team key'));
    await waitFor(() => expect(api.allowAgentExecCredential).toHaveBeenCalledWith('a1', 'team key'));
  });

  it('줄 상태 답이 오면 줄마다 기기 칩·못 쓰는 까닭·고정 스레드 수를 그린다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [cred('team key', 'key'), cred('pool a', 'pool', { operatorId: 'op-1' }), LOCAL]),
      agentExecCredentials: vi.fn(async () => ({
        configured: true,
        credentials: [cred('team key', 'key', { position: 0 }), cred('pool a', 'pool', { operatorId: 'op-1', position: 1 })],
      })),
      operators: vi.fn(async () => [
        { id: 'op-1', name: 'mac-a', label: null, ownerAccountId: 'u1', online: true },
        { id: 'op-2', name: 'linux-b', label: null, ownerAccountId: 'u2', online: true },
      ] as unknown as OperatorView[]),
      agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({
        configured: true, harness: 'claude-code', deviceGate: true,
        lines: [
          { id: 'team key', kind: 'key', position: 0, isDefault: true, humanPins: 2, grant: { scope: 'none', suspendReason: null },
            devices: [{ operatorId: 'op-1', usable: false, why: 'not_granted' }, { operatorId: 'op-2', usable: false, why: 'not_granted' }] },
          { id: 'pool a', kind: 'pool', position: 1, isDefault: false, humanPins: 0,
            devices: [{ operatorId: 'op-1', usable: true }, { operatorId: 'op-2', usable: false, why: 'other_device' }] },
        ],
        devices: [],
      })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    const pool = await screen.findByTestId('exec-credential-devices-pool a');
    expect(api.agentExecLines).toHaveBeenCalledWith('a1');
    const chips = [...pool.querySelectorAll('[data-usable]')];
    expect(chips.map((c) => c.getAttribute('data-usable'))).toEqual(['true', 'false']);
    expect(chips[0]!.textContent).toContain('mac-a');
    // 못 쓰는 기기의 까닭은 코드가 아니라 문구다.
    expect(chips[1]!.getAttribute('title')).toBe('linux-b에서 못 쓴다 — 다른 기기의 구독 풀이다');
    // 한 기기에서라도 쓸 수 있으면 까닭 줄은 서지 않는다.
    expect(screen.queryByTestId('exec-credential-why-pool a')).toBeNull();
    expect(screen.queryByTestId('exec-credential-pins-pool a')).toBeNull();
    // 어느 기기에서도 못 쓰는 줄은 까닭을 줄로 적는다.
    expect(screen.getByTestId('exec-credential-why-team key').textContent).toBe('키가 이 에이전트에게 주어지지 않았다');
    expect(screen.getByTestId('exec-credential-pins-team key').textContent).toBe('스레드 2곳에서 선호');
    // 모든 기기에서 못 쓰는 줄은 기본이어도 「지금 씀」이 아니다.
    expect(screen.getByTestId('exec-credential-team key').getAttribute('data-now')).toBe('false');
  });

  it('한도 표지(RT9): 한도에 걸린 줄에 「구독 한도 — hh:mm까지」를 달고, 남의 기기 풀 줄·지난 표지는 그리지 않는다', async () => {
    const soon = new Date(Date.now() + 60 * 60 * 1000);
    const until = soon.toISOString();
    const api = fakeApi({
      execCredentials: vi.fn(async () => [cred('pool mine', 'pool', { operatorId: 'op-1' }), cred('pool theirs', 'pool', { operatorId: 'op-2' }), cred('team key', 'key'), LOCAL]),
      agentExecCredentials: vi.fn(async () => ({
        configured: true,
        credentials: [
          cred('pool mine', 'pool', { operatorId: 'op-1', position: 0 }), cred('pool theirs', 'pool', { operatorId: 'op-2', position: 1 }),
          cred('team key', 'key', { position: 2 }), { ...LOCAL, position: 3 },
        ],
      })),
      operators: vi.fn(async () => [
        { id: 'op-1', name: 'mac-a', label: null, ownerAccountId: 'u1', online: true },
        { id: 'op-2', name: 'linux-b', label: null, ownerAccountId: 'u2', online: true },
      ] as unknown as OperatorView[]),
      agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({
        configured: true, harness: 'claude-code', deviceGate: true, limits: true,
        lines: [
          { id: 'pool mine', kind: 'pool', position: 0, isDefault: true, humanPins: 0, limit: { reason: 'quota', until },
            devices: [{ operatorId: 'op-1', usable: true }, { operatorId: 'op-2', usable: false, why: 'other_device' }] },
          // 그 기기 주인이 넣지 않은 풀 줄 — 서버는 표지를 싣지만 화면은 한도 시각을 내지 않는다.
          { id: 'pool theirs', kind: 'pool', position: 1, isDefault: false, humanPins: 0, limit: { reason: 'quota', until },
            devices: [{ operatorId: 'op-1', usable: false, why: 'other_device' }, { operatorId: 'op-2', usable: false, why: 'not_owner_added' }] },
          { id: 'team key', kind: 'key', position: 2, isDefault: false, humanPins: 0, limit: { reason: 'key_cap', until },
            devices: [{ operatorId: 'op-1', usable: true }, { operatorId: 'op-2', usable: true }] },
          // 이미 풀린 표지(화면이 열려 있는 사이 지남).
          { id: 'local-1', kind: 'local', position: 3, isDefault: false, humanPins: 0, limit: { reason: 'quota', until: '2020-01-01T00:00:00.000Z' },
            devices: [{ operatorId: 'op-1', usable: true }, { operatorId: 'op-2', usable: true }] },
        ],
        devices: [],
      })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    const mark = await screen.findByTestId('exec-credential-limit-pool mine');
    const hhmm = soon.toLocaleTimeString('ko', { hour: '2-digit', minute: '2-digit', hour12: false });
    const text = limitUntilText(soon, Date.now(), 'ko');
    expect(mark.textContent).toBe(`구독 한도 — ${text}까지`);
    expect(text).toContain(hhmm);
    expect(screen.getByTestId('exec-credential-limit-team key').textContent).toBe(`키 하루 상한 — ${text}까지`);
    expect(screen.queryByTestId('exec-credential-limit-pool theirs')).toBeNull();
    expect(screen.queryByTestId('exec-credential-limit-local-1')).toBeNull();
    // 표시뿐이다 — 한도에 걸려도 「지금 씀」·못 쓰는 까닭은 서버 판정 그대로다.
    expect(screen.getByTestId('exec-credential-pool mine').getAttribute('data-now')).toBe('true');
  });

  it('limitMark·limitUntilText: 모르는 까닭은 뭉뚱그리고, 날이 다르면 날짜를 붙인다', () => {
    const now = new Date(2026, 11, 6, 18, 0).getTime();
    const line = (over: Partial<ExecLinesView['lines'][number]>): ExecLinesView['lines'][number] => ({
      id: 'x', kind: 'local', position: 0, isDefault: true, humanPins: 0, devices: [], ...over,
    });
    const until = new Date(2026, 11, 6, 23, 0).toISOString();
    expect(limitMark(line({}), now)).toBeNull();
    expect(limitMark(undefined, now)).toBeNull();
    expect(limitMark(line({ limit: { reason: 'quota', until } }), now)?.reason).toBe('quota');
    expect(limitMark(line({ limit: { reason: 'something_new', until } }), now)?.reason).toBe('other');
    expect(limitMark(line({ limit: { reason: 'quota', until: 'not a time' } }), now)).toBeNull();
    // 풀 줄은 어느 기기에서든 쓸 수 있을 때만(= 그 기기 주인이 넣은 줄).
    expect(limitMark(line({ kind: 'pool', limit: { reason: 'quota', until }, devices: [{ operatorId: 'o', usable: false, why: 'device_unusable' }] }), now)).toBeNull();
    expect(limitMark(line({ kind: 'pool', limit: { reason: 'quota', until }, devices: [{ operatorId: 'o', usable: true }] }), now)).not.toBeNull();
    expect(limitUntilText(new Date(2026, 11, 6, 23, 0), now, 'en')).toBe('23:00');
    const later = limitUntilText(new Date(2026, 11, 9, 9, 5), now, 'en');
    expect(later).toBe('12/9 09:05');
    // 구독 풀 칩(`clock`)과 같은 꼴이다 — ko 에서도 「12. 09.」가 아니라 「12/9」.
    expect(limitUntilText(new Date(2026, 11, 7, 0, 5), now, 'ko')).toBe('12/7 00:05');
  });

  it('대표 까닭은 「다른 기기의 풀」이 아닌 첫 까닭이고, 하네스 불일치는 두 번 적지 않는다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [cred('pool a', 'pool', { operatorId: 'op-1' }), cred('codex key', 'key', { harnesses: ['codex'] }), LOCAL]),
      agentExecCredentials: vi.fn(async () => ({
        configured: true,
        credentials: [cred('pool a', 'pool', { operatorId: 'op-1', position: 0 }), cred('codex key', 'key', { harnesses: ['codex'], position: 1 })],
      })),
      agentExecLines: vi.fn(async (): Promise<ExecLinesView> => ({
        configured: true, harness: 'claude-code', deviceGate: true,
        lines: [
          { id: 'pool a', kind: 'pool', position: 0, isDefault: true, humanPins: 0,
            devices: [{ operatorId: 'op-2', usable: false, why: 'other_device' }, { operatorId: 'op-1', usable: false, why: 'device_not_allowed' }] },
          { id: 'codex key', kind: 'key', position: 1, isDefault: false, humanPins: 0,
            devices: [{ operatorId: 'op-1', usable: false, why: 'harness_mismatch' }] },
        ],
        devices: [],
      })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
    const why = await screen.findByTestId('exec-credential-why-pool a');
    expect(why.textContent).toBe(translator('ko')('execCred.why.deviceNotAllowed'));
    expect(screen.getByTestId('exec-credential-devices-codex key')).toBeTruthy();
    expect(screen.queryByTestId('exec-credential-why-codex key')).toBeNull();
  });

  it('줄 상태를 못 읽으면(옛 서버·실패) 기기 칸만 빠지고 목록은 그대로 선다', async () => {
    for (const lines of [vi.fn(async () => null), vi.fn(async () => { throw new ApiError(403, 'forbidden', 'HTTP 403'); })]) {
      const api = fakeApi({
        execCredentials: vi.fn(async () => [cred('team key', 'key'), LOCAL]),
        agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [cred('team key', 'key', { position: 0 })] })),
        agentExecLines: lines,
      });
      setController(new Controller(api));
      render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit />);
      await screen.findByTestId('exec-credentials-order');
      expect(lines).toHaveBeenCalled();
      expect(screen.queryByTestId('exec-credentials-error')).toBeNull();
      expect(screen.queryByTestId('exec-credential-devices-team key')).toBeNull();
      cleanup();
    }
  });

  it('설정했는데 비었으면 막힘이고, 한 버튼이 로컬을 체크하고 기본으로 둔다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [LOCAL]),
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [] })),
    });
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="codex" canEdit />);
    await screen.findByTestId('exec-credentials-blocked');
    fireEvent.click(screen.getByTestId('exec-credentials-run-local'));
    await waitFor(() => expect(api.setAgentExecCredentialDefault).toHaveBeenCalledWith('a1', 'local-1'));
    expect(api.allowAgentExecCredential).toHaveBeenCalledWith('a1', 'local-1');
  });

  it('옛 서버(길 없음)면 못 불렀다고만 적는다', async () => {
    setController(new Controller(fakeApi()));
    render(<AgentExecCredentials agentId="a1" harness="codex" canEdit />);
    await screen.findByTestId('exec-credentials-error');
  });

  describe('2안 — 순서 있는 한 목록(s363 R5)', () => {
    const K1 = cred('k1', 'key', { name: 'team key' });
    const P1 = cred('p1', 'pool', { name: 'work' });
    const DEAD = cred('k2', 'key', { name: 'old key', usable: false });
    const setup = (allowed: ExecCredentialRow[], over: Record<string, unknown> = {}, laneActive = false) => {
      const api = fakeApi({
        execCredentials: vi.fn(async () => [K1, DEAD, P1, LOCAL]),
        agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: allowed })),
        setAgentExecCredentialOrder: vi.fn(async () => undefined),
        ...over,
      } as never);
      setController(new Controller(api));
      render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit laneActive={laneActive} />);
      return api;
    };
    const order = () => Array.from(screen.getByTestId('exec-credentials-order').children).map((el) => el.getAttribute('data-testid'));

    it('기기 API 키 설정이 남아 있고 1번이 로컬 줄이면 1번은 기본만이고 지금 씀·강조는 세우지 않는다(띠가 단다)', async () => {
      setup([{ ...K1, position: 1, isDefault: false }, { ...LOCAL, position: 0, isDefault: true }], {}, true);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.getByTestId(`exec-credential-${LOCAL.id}`).getAttribute('data-now')).toBe('false');
      expect(screen.queryByTestId('exec-credential-default-badge')).toBeNull();
      expect(screen.queryByText('지금 씀')).toBeNull();
    });

    it('기기 API 키 설정이 남아 있어도 1번이 풀 줄·키 줄이면 그 줄이 지금 씀이다 — 기기 설정은 안 쓰인다(s363 R6c)', async () => {
      setup([{ ...K1, position: 1, isDefault: false }, { ...P1, position: 0, isDefault: true }], {}, true);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.getByTestId('exec-credential-p1').getAttribute('data-now')).toBe('true');
      expect(screen.getAllByText('지금 씀')).toHaveLength(1);
    });

    it('1번 줄이 못 쓰이면 목록 위에 경고 한 줄 — 쓸 수 있는 1번에는 없고, 기기 설정이 남아 있어도 선다(대신 돌지 않는다)', async () => {
      setup([{ ...DEAD, position: 0, isDefault: true }, { ...P1, position: 1 }]);
      expect((await screen.findByTestId('exec-credentials-head-down')).textContent).toContain('old key');
      cleanup();
      setup([{ ...P1, position: 0, isDefault: true }, { ...DEAD, position: 1 }]);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByTestId('exec-credentials-head-down')).toBeNull();
      cleanup();
      setup([{ ...DEAD, position: 0, isDefault: true }, { ...P1, position: 1 }], {}, true);
      const warn = await screen.findByTestId('exec-credentials-head-down');
      // 탭을 열 때마다 그려지는 고정 안내다 — 스크린리더가 끼어들지 않게 role 을 달지 않는다(designer n1).
      expect(warn.getAttribute('role')).toBeNull();
    });

    it('지금 쓰이는 줄의 종류를 알린다 — 키 줄이 1번이고 stdio MCP 가 붙어 있으면 목록에 경고', async () => {
      const mount = (allowed: ExecCredentialRow[], laneActive = false) => {
        const onHead = vi.fn();
        setController(new Controller(fakeApi({
          execCredentials: vi.fn(async () => [K1, DEAD, P1, LOCAL]),
          agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: allowed })),
        } as never)));
        render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit laneActive={laneActive} onHead={onHead} stdioServers={['files']} />);
        return onHead;
      };
      const keyFirst = mount([{ ...K1, position: 0, isDefault: true }, { ...P1, position: 1 }]);
      expect((await screen.findByTestId('exec-credentials-stdio-warn')).textContent).toContain('files');
      await waitFor(() => expect(keyFirst).toHaveBeenLastCalledWith('key', 'idle'));
      expect(screen.getByTestId('exec-credentials-stdio-warn').getAttribute('role')).toBeNull();
      cleanup();
      // 풀 줄이 1번이면 키는 안 쓰인다 — 경고 없음.
      const poolFirst = mount([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }]);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByTestId('exec-credentials-stdio-warn')).toBeNull();
      await waitFor(() => expect(poolFirst).toHaveBeenLastCalledWith('pool', 'idle'));
      cleanup();
      // 못 쓰는 키 줄이 1번이면 쓰이는 줄이 없다.
      const dead = mount([{ ...DEAD, position: 0, isDefault: true }, { ...P1, position: 1 }]);
      await screen.findByTestId('exec-credentials-order');
      await waitFor(() => expect(dead).toHaveBeenLastCalledWith(null, 'idle'));
      cleanup();
      // 기기 설정이 남아 있어도 1번이 키 줄이면 그 키 줄로 돈다 — 목록이 경고한다(띠는 안 쓰이는 설정이라 경고하지 않는다).
      mount([{ ...K1, position: 0, isDefault: true }], true);
      expect(await screen.findByTestId('exec-credentials-stdio-warn')).toBeTruthy();
      cleanup();
      // 1번이 로컬 줄이면 로컬로 돈다고 알린다 — 기기 설정이 있으면 띠가 경고하고 목록에는 안 선다.
      const localFirst = mount([{ ...LOCAL, position: 0, isDefault: true }, { ...K1, position: 1 }], true);
      await screen.findByTestId('exec-credentials-order');
      await waitFor(() => expect(localFirst).toHaveBeenLastCalledWith('local', 'runs'));
      cleanup();
      // 로컬 줄이 2번 이하여도 목록에 있으면 그 줄을 쓰던 스레드가 남는다 — `pinned` 로 알린다(띠가 경고를 잇는다).
      const localLater = mount([{ ...P1, position: 0, isDefault: true }, { ...LOCAL, position: 1 }], true);
      await screen.findByTestId('exec-credentials-order');
      await waitFor(() => expect(localLater).toHaveBeenLastCalledWith('pool', 'pinned'));
      expect(screen.queryByTestId('exec-credentials-stdio-warn')).toBeNull();
    });

    it('position 순서로 그리고 1번만 기본·지금 씀이다, Default 라디오는 없다', async () => {
      setup([{ ...K1, position: 1, isDefault: false }, { ...P1, position: 0, isDefault: true }]);
      await screen.findByTestId('exec-credentials-order');
      expect(order()).toEqual(['exec-credential-p1', 'exec-credential-k1']);
      expect(screen.getByTestId('exec-credential-p1').getAttribute('data-now')).toBe('true');
      expect(screen.getByTestId('exec-credential-k1').getAttribute('data-now')).toBe('false');
      // 「지금 씀」은 알약 하나로만 — 줄 바탕을 주황으로 채우지 않는다(designer s415 A).
      expect(screen.getByTestId('exec-credential-p1').className).not.toContain('bg-accent-surface');
      expect(screen.getByTestId('exec-credential-p1').textContent).toContain('지금 씀');
      expect(screen.queryByTestId('exec-credential-default-badge')).toBeNull();
      expect(screen.queryByRole('radio')).toBeNull();
      // 목록에 넣은 줄은 아래 「더할 수 있는 자격」에 다시 나오지 않는다.
      expect(screen.getAllByTestId('exec-credential-p1')).toHaveLength(1);
      expect(screen.getByTestId('exec-credential-add-local-1')).toBeTruthy();
    });

    it('↓ 는 줄 전부를 새 순서로 보낸다, 맨 위 ↑·맨 아래 ↓ 는 꺼져 있다', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }]);
      const down = await screen.findByTestId('exec-credential-down-p1');
      expect((screen.getByTestId('exec-credential-up-p1') as HTMLButtonElement).disabled).toBe(true);
      expect((screen.getByTestId('exec-credential-down-k1') as HTMLButtonElement).disabled).toBe(true);
      fireEvent.click(down);
      await waitFor(() => expect(api.setAgentExecCredentialOrder).toHaveBeenCalledWith('a1', ['k1', 'p1']));
    });

    it('못 쓰는 1번 줄은 「지금 씀」이 아니다 — 못 씀으로 남고 뺄 수 있다', async () => {
      const api = setup([{ ...DEAD, position: 0, isDefault: true }, { ...P1, position: 1 }]);
      const row = await screen.findByTestId('exec-credential-k2');
      expect(row.getAttribute('data-now')).toBe('false');
      expect(row.textContent).toContain('쓸 수 없음');
      expect(screen.getByTestId('exec-credential-p1').getAttribute('data-now')).toBe('false');
      fireEvent.click(screen.getByTestId('exec-credential-remove-k2'));
      await waitFor(() => expect(api.disallowAgentExecCredential).toHaveBeenCalledWith('a1', 'k2'));
    });

    it('옛 서버(position 없음)면 순서 길을 부르지 않는다 — 기본 줄이 맨 앞, 「맨 위로」는 기본 정하기다', async () => {
      const api = setup([{ ...K1, isDefault: false }, { ...P1, isDefault: true }]);
      await screen.findByTestId('exec-credentials-order');
      expect(order()).toEqual(['exec-credential-p1', 'exec-credential-k1']);
      expect(screen.queryByTestId('exec-credential-up-k1')).toBeNull();
      fireEvent.click(screen.getByTestId('exec-credential-top-k1'));
      await waitFor(() => expect(api.setAgentExecCredentialDefault).toHaveBeenCalledWith('a1', 'k1'));
      expect(api.setAgentExecCredentialOrder).not.toHaveBeenCalled();
    });

    it('옛 서버에서 기본이 없는 목록이면 첫 줄에 「기본」·「지금 씀」을 붙이지 않는다(R6)', async () => {
      setup([{ ...K1, isDefault: false }, { ...P1, isDefault: false }]);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByTestId('exec-credential-default-badge')).toBeNull();
      expect(screen.getByTestId('exec-credential-k1').getAttribute('data-now')).toBe('false');
      // 기본이 없으니 두 줄 모두 「맨 위로」(= 기본 정하기)가 선다.
      expect(screen.getByTestId('exec-credential-top-k1')).toBeTruthy();
      expect(screen.getByTestId('exec-credential-top-p1')).toBeTruthy();
    });

    it('순서 저장이 400 이면 「목록이 바뀌었다」고 적고 다시 읽는다, 그 밖의 실패는 소유자 문구다(R6)', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }], {
        setAgentExecCredentialOrder: vi.fn(async () => { throw new ApiError(400, 'bad_order', 'bad_order'); }),
      });
      fireEvent.click(await screen.findByTestId('exec-credential-down-p1'));
      await screen.findByTestId('exec-credentials-stale');
      expect(screen.queryByTestId('exec-credentials-save-failed')).toBeNull();
      expect((api.agentExecCredentials as ReturnType<typeof vi.fn>).mock.calls.length).toBeGreaterThanOrEqual(2);
      fireEvent.click(screen.getByTestId('exec-credential-remove-k1'));
      await waitFor(() => expect(api.disallowAgentExecCredential).toHaveBeenCalled());
    });

    it('단계(X7): 서버가 단계를 답하면 줄마다 고르개가 서고, 바꾸면 줄 전부의 단계를 보낸다', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }, { ...LOCAL, position: 2 }], {
        agentExecCredentialTiers: vi.fn(async () => new Map([['p1', 1], ['k1', 1], ['local-1', 2]])),
        setAgentExecCredentialTiers: vi.fn(async () => undefined),
      });
      const sel = await screen.findByTestId('exec-credential-tier-local-1') as HTMLSelectElement;
      expect(screen.getByTestId('exec-credentials-tier-desc').textContent).toContain('다음 단계');
      expect(sel.value).toBe('2');
      expect((screen.getByTestId('exec-credential-tier-k1') as HTMLSelectElement).value).toBe('1');
      // 같은 단계에 여러 줄을 둘 수 있다 — 로컬도 1단계로.
      fireEvent.change(sel, { target: { value: '1' } });
      await waitFor(() => expect(api.setAgentExecCredentialTiers).toHaveBeenCalledWith('a1', [
        { credentialId: 'p1', tier: 1 }, { credentialId: 'k1', tier: 1 }, { credentialId: 'local-1', tier: 1 },
      ]));
    });

    it('단계(X7): 단계 답에 없는 줄은 맨 뒤(100)로 보고, 400 이면 「목록이 바뀌었다」고 적는다', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }], {
        agentExecCredentialTiers: vi.fn(async () => new Map([['p1', 1]])),
        setAgentExecCredentialTiers: vi.fn(async () => { throw new ApiError(400, 'invalid_request', 'tiers: invalid'); }),
      });
      const sel = await screen.findByTestId('exec-credential-tier-k1') as HTMLSelectElement;
      expect(sel.value).toBe('100');
      expect(sel.textContent).toContain('맨 뒤 단계');
      fireEvent.change(sel, { target: { value: '2' } });
      await waitFor(() => expect(api.setAgentExecCredentialTiers).toHaveBeenCalledWith('a1', [
        { credentialId: 'p1', tier: 1 }, { credentialId: 'k1', tier: 2 },
      ]));
      await screen.findByTestId('exec-credentials-stale');
    });

    it('단계(X7): 단계 고르기가 꺼진 서버(답 없음)면 단계 칸을 그리지 않는다', async () => {
      setup([{ ...P1, position: 0, isDefault: true }, { ...K1, position: 1 }]);
      await screen.findByTestId('exec-credentials-order');
      expect(screen.queryByTestId('exec-credential-tier-p1')).toBeNull();
      expect(screen.queryByTestId('exec-credentials-tier-desc')).toBeNull();
    });

    it('단계(X7): 소유자가 아니면 고르개 없이 「n단계」만 적는다', async () => {
      const api = fakeApi({
        execCredentials: vi.fn(async () => [K1, P1, LOCAL]),
        agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [{ ...P1, position: 0, isDefault: true }, { ...LOCAL, position: 1 }] })),
        agentExecCredentialTiers: vi.fn(async () => new Map([['p1', 1], ['local-1', 2]])),
      } as never);
      setController(new Controller(api));
      render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit={false} />);
      const tag = await screen.findByTestId('exec-credential-tier-local-1');
      expect(tag.tagName).toBe('SPAN');
      expect(tag.textContent).toBe('2단계');
      expect(screen.queryByRole('combobox')).toBeNull();
    });

    it('tierChoices: 1부터 줄 수(최소 3)까지, 그 밖의 지금 값도 넣는다', () => {
      expect(tierChoices(1, [1])).toEqual([1, 2, 3]);
      expect(tierChoices(4, [2, 100])).toEqual([1, 2, 3, 4, 100]);
    });

    it('안 넣은 줄은 「추가」로 넣는다, 하네스가 안 맞으면 꺼져 있다', async () => {
      const api = setup([{ ...P1, position: 0, isDefault: true }], {
        execCredentials: vi.fn(async () => [K1, cred('r1', 'key', { harnesses: ['codex'] }), P1, LOCAL]),
      });
      fireEvent.click(await screen.findByTestId('exec-credential-add-k1'));
      await waitFor(() => expect(api.allowAgentExecCredential).toHaveBeenCalledWith('a1', 'k1'));
      expect((screen.getByTestId('exec-credential-add-r1') as HTMLButtonElement).disabled).toBe(true);
    });
  });
});

describe('AgentExecCredentials 풀 줄 이름 바꾸기(N14e)', () => {
  const POOL = cred('p1', 'pool', { name: 'claude-code pool a1b2c3', operatorId: 'op-mine', poolName: 'team' });
  const OTHER = cred('p2', 'pool', { name: 'claude-code pool d4e5f6', operatorId: 'op-other', poolName: 'lab' });
  const op = (id: string, ownerAccountId: string) => ({ id, ownerAccountId, name: id, createdAt: '', lastSeenAt: null, revokedAt: null, online: true });
  beforeEach(() => useActiveStore.getState().set({ me: { id: 'me' } as never }));
  afterEach(() => useActiveStore.getState().set({ me: null as never }));
  const setup = (over: Record<string, unknown> = {}) => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [POOL, OTHER, LOCAL]),
      agentExecCredentials: vi.fn(async () => ({ configured: false, credentials: [] })),
      operators: vi.fn(async () => [op('op-mine', 'me'), op('op-other', 'admin-sees-it')]),
      ...over,
    } as never);
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit={false} />);
    return api;
  };

  it('연필은 내가 주인인 오퍼레이터의 풀 줄에만 선다 — poolName 이 보여도(관리자) 남의 것에는 없다', async () => {
    setup();
    await screen.findByTestId('exec-credential-rename-p1');
    expect(screen.queryByTestId('exec-credential-rename-p2')).toBeNull();
  });

  it('Enter 로 저장하고 앞뒤 공백을 깎는다, 안내 문구가 보인다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId('exec-credential-rename-p1'));
    const input = screen.getByTestId('exec-credential-rename-input-p1');
    expect(screen.getByText(/채널 멤버에게 보인다/)).toBeTruthy();
    fireEvent.change(input, { target: { value: '  회사 풀 ' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => expect(api.renameExecCredential).toHaveBeenCalledWith('p1', '회사 풀'));
  });

  it('Esc·빈 값은 요청 없이 닫는다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId('exec-credential-rename-p1'));
    fireEvent.keyDown(screen.getByTestId('exec-credential-rename-input-p1'), { key: 'Escape' });
    fireEvent.click(screen.getByTestId('exec-credential-rename-p1'));
    const input = screen.getByTestId('exec-credential-rename-input-p1');
    fireEvent.change(input, { target: { value: '   ' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(api.renameExecCredential).not.toHaveBeenCalled();
    expect(screen.getByTestId('exec-credential-rename-p1')).toBeTruthy();
  });

  it('409 면 같은 이름이 있다고 알리고 친 글자를 그대로 둔다', async () => {
    setup({ renameExecCredential: vi.fn(async () => { throw new ApiError(409, 'conflict', 'conflict'); }) });
    fireEvent.click(await screen.findByTestId('exec-credential-rename-p1'));
    const input = screen.getByTestId('exec-credential-rename-input-p1') as HTMLInputElement;
    fireEvent.change(input, { target: { value: 'dup' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect((await screen.findByTestId('exec-credential-rename-error-p1')).textContent).toContain('같은 이름');
    expect(input.value).toBe('dup');
    // 오류일 때 테두리는 accent 가 아니라 danger 다(s317).
    expect(input.className).toContain('border-danger');
    expect(input.className).not.toContain('border-accent');
  });

  it('오퍼레이터 목록을 못 읽으면 연필만 빠지고 자격 칸은 선다', async () => {
    setup({ operators: vi.fn(async () => { throw new Error('nope'); }) });
    await screen.findByTestId('exec-credential-p1');
    expect(screen.queryByTestId('exec-credential-rename-p1')).toBeNull();
  });
});


describe('ThreadCredentialChips', () => {
  it('허용된 줄만 고르개에 서고, 고르면 PUT 한다', async () => {
    const api = fakeApi({
      threadAgentCredentials: vi.fn(async () => []),
      threadAgentCredentialOptions: vi.fn(async () => [{ id: 'k1', name: 'team key', kind: 'key', isDefault: true }]),
    });
    setController(new Controller(api));
    render(<Chips agents={[{ id: 'a1', handle: 'helper' }]} />);
    fireEvent.click(await screen.findByTestId('thread-credential-chip-a1'));
    fireEvent.click(await screen.findByRole('radio'));
    fireEvent.click(screen.getByText('적용'));
    await waitFor(() => expect(api.setThreadAgentCredential).toHaveBeenCalledWith('c1', 'r1', 'a1', 'k1'));
    // 바꾼 뒤 다시 읽는다 — 고정 표지가 바로 선다.
    await waitFor(() => expect(api.threadAgentCredentials).toHaveBeenCalledTimes(2));
  });

  it('고르개는 Esc 와 바깥 누르기로 닫히고, Esc 면 칩으로 초점이 돌아온다', async () => {
    const api = fakeApi({
      threadAgentCredentials: vi.fn(async () => []),
      threadAgentCredentialOptions: vi.fn(async () => [{ id: 'k1', name: 'team key', kind: 'key', isDefault: true }]),
    });
    setController(new Controller(api));
    render(<Chips agents={[{ id: 'a1', handle: 'helper' }]} />);
    const chip = await screen.findByTestId('thread-credential-chip-a1');
    fireEvent.click(chip);
    fireEvent.keyDown(await screen.findByTestId('thread-credential-picker-a1'), { key: 'Escape' });
    expect(screen.queryByTestId('thread-credential-picker-a1')).toBeNull();
    expect(document.activeElement).toBe(chip);
    fireEvent.click(chip);
    const picker = await screen.findByTestId('thread-credential-picker-a1');
    fireEvent.mouseDown(picker);
    expect(screen.queryByTestId('thread-credential-picker-a1')).not.toBeNull();
    fireEvent.mouseDown(document.body);
    expect(screen.queryByTestId('thread-credential-picker-a1')).toBeNull();
    expect(api.setThreadAgentCredential).not.toHaveBeenCalled();
  });

  it('읽지 못하면(옛 서버) 아무것도 그리지 않는다', async () => {
    const api = fakeApi();
    setController(new Controller(api));
    const { container } = render(<Chips agents={[{ id: 'a1', handle: 'helper' }]} />);
    await waitFor(() => expect(api.threadAgentCredentials).toHaveBeenCalled());
    expect(container.textContent).toBe('');
  });
});

describe('system.credFailover', () => {
  const line = (key: string): MessageRow => ({
    kind: 'system', body: 'server body',
    meta: { accountId: 'a1', credFailover: { kind: 'cred.failover', reason: 'quota', agentId: 'a1', from: { name: 'work sub', kind: 'pool' }, to: { name: 'team key', kind: 'key' } },
      i18n: { key, args: { agentId: 'a1', from: 'work sub', to: 'team key' } } },
  } as unknown as MessageRow);
  const accounts = { a1: { handle: 'helper' } };
  it('넘긴 턴을 앱 언어로 적고 기록 줄로 그린다', () => {
    const ko = translator('ko');
    const en = translator('en');
    expect(systemText(line('system.credFailover.quota'), accounts, ko)).toBe('helper: 「work sub」 사용 한도 도달 → 이 턴은 「team key」(으)로 실행');
    expect(systemText(line('system.credFailover.keyCap'), accounts, ko)).toBe('helper: 「work sub」 키 예산 상한 도달 → 이 턴은 「team key」(으)로 실행');
    expect(systemText(line('system.credFailover.quota'), accounts, en)).toBe('helper: “work sub” hit its usage limit → this turn runs on “team key”');
    expect(systemText(line('system.credFailover.keyCap'), accounts, en)).toBe('helper: “work sub” hit its key budget cap → this turn runs on “team key”');
    expect(systemLineShape(line('system.credFailover.quota'))).toBe('record');
  });
});

describe('system.threadCredential', () => {
  const line = (key: string): MessageRow => ({
    kind: 'system', body: 'server body',
    meta: { accountId: 'u1', threadAgentCredential: { agentId: 'a1', credentialId: 'k1', byKind: 'human' },
      i18n: { key, args: { accountId: 'u1', agentId: 'a1', value: 'team key' } } },
  } as unknown as MessageRow);
  const accounts = { u1: { handle: 'mira' }, a1: { handle: 'helper' } };
  it('정함·바꿈을 앱 언어로 적고 기록 줄로 그린다', () => {
    const ko = translator('ko');
    const en = translator('en');
    expect(systemText(line('system.threadCredential.set'), accounts, ko)).toContain('helper 의 자격을 「team key」(으)로 정했다');
    expect(systemText(line('system.threadCredential.changed'), accounts, en)).toContain('changed helper\'s credential');
    expect(systemLineShape(line('system.threadCredential.set'))).toBe('record');
  });
});
