/**
 * 「머지·API·명령 권한」 절의 명령 허용 줄(시안 v1 결정 1~8). 판정은 서버가 다시 한다 — 여기서 재는 것은 폼이 shared
 * `validateToolRule` 로 틀린 줄을 줄 번호로 짚는가, 채널×규칙마다 `tool:<채널>:<규칙>` 으로 PUT 하는가, 위험 규칙은 「없음」을
 * 끄는가, 목록이 카드 7일 줄·상한 밖 위험 줄을 표시하고 [30일로] 가 같은 scope 로 다시 PUT 하는가다.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import type { AgentView, ChannelRow, GrantRow } from '@harkroom/shared';
import { AgentGrantsSection } from '../src/components/settings/AgentGrantsSection';
import { WarnBadges } from '../src/components/settings/ToolAllowGrants';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const ME_ID = 'owner-1';
const CH = '22222222-2222-4222-8222-222222222222';
const CH2 = '33333333-3333-4333-8333-333333333333';
const agent = (): AgentView => ({
  ...(acc('agent-1', 'alpha', 'agent', false, { ownerAccountId: ME_ID }) as unknown as AgentView),
  instructions: '', harness: 'claude-code', model: null, effort: null, workingDir: null,
  mentionPermission: 'auto', runnerVersion: null, stopRequestedAt: null, stopAckedAt: null,
  lastTurnAt: null, assignment: null, invokeScope: 'owner', credentialScope: 'none', invokers: [], delegates: [], mcpServers: [],
});
const tool = (rule: string, over: Partial<GrantRow> = {}): GrantRow => ({
  accountId: 'agent-1', capability: 'tool.allow', scope: `tool:${CH}:${rule}`, grantedBy: ME_ID, grantedAt: '2026-10-02T00:00:00Z', expiresAt: null, allowAgentCause: false, ...over,
});
const READ_RULE = 'Bash(gh pr list -R izagood/harkroom --state open:*)';
/** 「원격 상태를 바꾼다」 경고가 붙는 규칙 — 만료 상한 대상. */
const RISKY_RULE = 'Bash(kubectl --kubeconfig /etc/k/ops.yaml --context ops delete pod:*)';

function setup(rows: GrantRow[] = []) {
  const c = {
    listGrants: vi.fn(async () => rows),
    listConnectors: vi.fn(async () => []),
    putGrant: vi.fn(async () => rows),
    deleteGrant: vi.fn(async () => {}),
    deleteGrantById: vi.fn(async () => {}),
    loadChannelMembers: vi.fn(async () => [{ accountId: 'agent-1' }]),
  };
  setController(c as unknown as Controller);
  return c;
}

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  const ch = (id: string, name: string) => ({ id, name, kind: 'standard', archivedAt: null }) as unknown as ChannelRow;
  useActiveStore.getState().set({
    me: acc(ME_ID, 'owner'),
    accounts: { [ME_ID]: acc(ME_ID, 'owner'), 'agent-1': acc('agent-1', 'alpha', 'agent') },
    channels: [ch(CH, 'dev'), ch(CH2, 'ops')],
  } as never);
});
afterEach(() => { usePrefsStore.getState().setLocale('system'); cleanup(); vi.useRealTimers(); });

async function openForm() {
  fireEvent.click(await screen.findByText('+ 권한 주기'));
  fireEvent.click(screen.getByRole('radio', { name: '명령 허용' }));
  return screen.findByTestId('agent-tool-allow-add');
}

describe('명령 허용 줄', () => {
  it('규칙 여러 줄 × 채널 여러 개를 30일(기본)로 PUT 한다', async () => {
    const c = setup();
    render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
    await openForm();
    fireEvent.change(screen.getByLabelText('규칙(한 줄에 하나)'), { target: { value: `${READ_RULE}\n\nBash(gh pr view -R izagood/harkroom:*)` } });
    fireEvent.click(await screen.findByTestId(`tool-allow-chip-${CH}`));
    fireEvent.click(screen.getByTestId(`tool-allow-chip-${CH2}`));
    fireEvent.click(screen.getByText('주기'));
    await waitFor(() => expect(c.putGrant).toHaveBeenCalledTimes(4));
    const scopes = c.putGrant.mock.calls.map((a) => (a as unknown as [string, { scope: string; expiresAt: string }])[1]);
    expect(scopes.map((b) => b.scope)).toContain(`tool:${CH2}:${READ_RULE}`);
    const days = (Date.parse(scopes[0]!.expiresAt) - Date.now()) / 86_400_000;
    expect(days).toBeGreaterThan(29.9);
    expect(days).toBeLessThan(30.01);
  });

  it('틀린 줄은 줄 번호와 사람 말로 짚고 [주기] 를 끈다', async () => {
    setup();
    render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
    await openForm();
    fireEvent.change(screen.getByLabelText('규칙(한 줄에 하나)'), { target: { value: `${READ_RULE}\nBash(ls; rm -rf x)` } });
    fireEvent.click(await screen.findByTestId(`tool-allow-chip-${CH}`));
    expect(screen.getByTestId('tool-allow-bad').textContent).toContain('2번째 줄');
    expect((screen.getByText('주기') as HTMLButtonElement).disabled).toBe(true);
  });

  it('위험 경고 규칙은 「없음」을 끄고, 읽기 규칙의 「없음」은 경고 + 확인 대화를 거친다', async () => {
    const c = setup();
    render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
    await openForm();
    const box = screen.getByLabelText('규칙(한 줄에 하나)');
    fireEvent.change(box, { target: { value: RISKY_RULE } });
    const none = () => screen.getByRole('radio', { name: '없음' }) as HTMLInputElement;
    expect(screen.getByTestId('tool-allow-capped')).toBeTruthy();
    expect(none().disabled).toBe(true);
    fireEvent.change(box, { target: { value: READ_RULE } });
    fireEvent.click(await screen.findByTestId(`tool-allow-chip-${CH}`));
    expect(none().disabled).toBe(false);
    fireEvent.click(none());
    expect(screen.getByTestId('tool-allow-none-warning')).toBeTruthy();
    fireEvent.click(screen.getByText('만료 없이 주기…'));
    expect(c.putGrant).not.toHaveBeenCalled();
    const dialogButtons = await screen.findAllByText('만료 없이 주기…');
    fireEvent.click(dialogButtons[dialogButtons.length - 1]!);
    await waitFor(() => expect(c.putGrant).toHaveBeenCalledWith('agent-1', { capability: 'tool.allow', scope: `tool:${CH}:${READ_RULE}`, expiresAt: null }));
  });

  it('카드 7일 줄에는 「카드로」 뱃지와 [30일로] — 같은 scope 로 30일 다시 PUT', async () => {
    const at = new Date(Date.now() - 86_400_000);
    const row = tool(READ_RULE, { grantedAt: at.toISOString(), expiresAt: new Date(at.getTime() + 7 * 86_400_000).toISOString() });
    const c = setup([row]);
    render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
    await screen.findByTestId(`agent-tool-allow-${READ_RULE}`);
    expect(screen.getByTestId(`tool-allow-card-${READ_RULE}`).textContent).toBe('카드로');
    expect(screen.getByTestId('agent-grants').textContent).toContain('#dev');
    fireEvent.click(screen.getByText('30일로'));
    await waitFor(() => expect(c.putGrant).toHaveBeenCalledWith('agent-1', expect.objectContaining({ capability: 'tool.allow', scope: row.scope })));
  });

  it('버튼 수가 달라도 줄마다 칸이 같다 — 칸 폭은 목록이 정하고 줄은 그대로 물려받는다', async () => {
    setup([
      tool(READ_RULE, { expiresAt: new Date(Date.now() + 7 * 86_400_000).toISOString(), grantedAt: new Date().toISOString() }),
      tool('Bash(gh pr view -R izagood/harkroom:*)', { expiresAt: new Date(Date.now() + 30 * 86_400_000).toISOString(), grantedAt: new Date().toISOString() }),
    ]);
    render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
    const list = await screen.findByTestId('agent-tool-allows');
    expect(list.className).toContain('sm:grid-cols-[');
    const rows = [...list.children];
    expect(rows.map((r) => within(r as HTMLElement).getAllByRole('button').length)).toEqual([2, 1]);
    for (const r of rows) {
      expect(r.className.split(/\s+/)).toEqual(expect.arrayContaining(['col-span-full', 'grid-cols-subgrid']));
      expect(r.className).not.toContain('grid-cols-[');
    }
    expect(screen.getByText('카드로').className.split(/\s+/)).toEqual(expect.arrayContaining(['inline-block', 'whitespace-nowrap']));
  });

  it('만료 없이 남은 위험 규칙 줄은 경고를 띄우고 [30일로] 를 준다(security 지적 2)', async () => {
    setup([tool(READ_RULE), tool(RISKY_RULE)]);
    render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
    await screen.findByTestId(`agent-tool-allow-${RISKY_RULE}`);
    expect(screen.queryByTestId(`tool-allow-uncapped-${READ_RULE}`)).toBeNull();
    expect(screen.getByTestId(`tool-allow-uncapped-${RISKY_RULE}`)).toBeTruthy();
    expect(screen.getByLabelText(`${RISKY_RULE} 을 오늘부터 30일로`)).toBeTruthy();
  });

  it('[30일로] 는 카드 줄·7일 안으로 남은 줄에만 — 설정에서 30일로 준 줄은 하루 지나도 달지 않는다 · 만료 없음·남은 날은 주황', async () => {
    const DAY = 86_400_000;
    const OTHER = 'Bash(gh pr view -R izagood/harkroom:*)';
    const SOON = 'Bash(gh pr checks -R izagood/harkroom:*)';
    setup([
      tool(READ_RULE),
      tool(OTHER, { grantedAt: new Date(Date.now() - 2 * DAY).toISOString(), expiresAt: new Date(Date.now() + 28 * DAY).toISOString() }),
      tool(SOON, { grantedAt: new Date(Date.now() - 27 * DAY).toISOString(), expiresAt: new Date(Date.now() + 3 * DAY - 60_000).toISOString() }),
    ]);
    render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
    await screen.findByTestId(`agent-tool-allow-${SOON}`);
    expect(screen.queryByLabelText(`${OTHER} 을 오늘부터 30일로`)).toBeNull();
    expect(screen.queryByLabelText(`${READ_RULE} 을 오늘부터 30일로`)).toBeNull();
    expect(screen.queryByTestId(`tool-allow-soon-${OTHER}`)).toBeNull();
    expect(screen.getByLabelText(`${SOON} 을 오늘부터 30일로`)).toBeTruthy();
    const soon = screen.getByTestId(`tool-allow-soon-${SOON}`);
    expect(soon.className).toContain('text-warning');
    expect(soon.textContent).toContain('3일 남음');
    expect(screen.getByTestId(`tool-allow-no-expiry-${READ_RULE}`).className).toContain('text-warning');
  });

  it('판정 모름(unclassified) 뱃지는 주황으로 — 아는 위험(빨강)과 갈린다', () => {
    render(<WarnBadges warnings={['unclassified', 'mutates_remote']} />);
    const unc = screen.getByTestId('tool-allow-warn-unclassified');
    expect(unc.textContent).toBe('무엇을 하는지 판정하지 못했다');
    expect(unc.className).toContain('text-warning');
    expect(screen.getByTestId('tool-allow-warn-mutates_remote').className).toContain('text-danger');
  });

  it('안내 띠에서 왔으면(openToolAllow) 명령 허용 폼이 연 채로 선다', async () => {
    setup();
    const opened = vi.fn();
    render(<AgentGrantsSection agent={agent()} canGrant canRevoke openToolAllow onToolAllowOpened={opened} />);
    expect(await screen.findByTestId('agent-tool-allow-add')).toBeTruthy();
    expect(opened).toHaveBeenCalled();
  });

  it('명령 허용 줄만 있어도 절은 접히지 않는다', async () => {
    setup([tool(READ_RULE)]);
    render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
    await screen.findByTestId(`agent-tool-allow-${READ_RULE}`);
    expect(screen.getByTestId('agent-grants').textContent).not.toContain('준 권한 없음');
  });

  describe('저장소와 위치', () => {
    const soon = () => ({ grantedAt: new Date().toISOString(), expiresAt: new Date(Date.now() + 7 * 86_400_000).toISOString() });
    const MAKE = 'Bash(make test)';
    const at = (id: string, repo: string, repoPath: string, over: Partial<GrantRow> = {}) => tool(MAKE, { ...soon(), id, repo, repoPath, placeState: 'bound', ...over });
    const free = (rule: string, id: string, placeState: GrantRow['placeState'], over: Partial<GrantRow> = {}) => tool(rule, { ...soon(), id, repo: '', repoPath: '', placeState, ...over });
    const show = async (rows: GrantRow[]) => {
      const c = setup(rows);
      render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
      await screen.findByTestId('agent-tool-allows');
      return c;
    };
    const revoke = (n: number) => fireEvent.click(within(screen.getByTestId('agent-tool-allows')).getAllByText('거두기')[n]!);

    it('같은 명령의 두 폴더가 갈려 보이고, 브랜치 줄은 목록 위에 한 번만 선다', async () => {
      await show([at('g1', 'acme/web', 'packages/api'), at('g2', 'acme/web', '.')]);
      expect(screen.getAllByTestId('grant-place-path').map((e) => e.textContent)).toEqual(['packages/api', '저장소의 맨 위 폴더']);
      expect(screen.getAllByTestId('tool-allow-branches')).toHaveLength(1);
      expect(screen.queryByText('30일로')).toBeNull();
    });

    it('위치 없이 준 줄은 상태를 적고 [30일로] 가 없다 — 위치를 따지지 않는 줄은 그대로다', async () => {
      await show([free('Bash(npm run lint)', 'g1', 'anywhere'), free('Bash(npm run:*)', 'g2', 'closed'), free('Bash(gh pr view:*)', 'g3', 'none')]);
      expect(screen.getAllByTestId('tool-allow-place-state').map((e) => e.textContent)).toEqual([
        '⚠ 위치 제한 없음 — 위치를 적기 전에 준 허락이라 폴더를 가리지 않는다',
        '✗ 더는 통하지 않는다 — 위치 없이 넓게 준 허락이다. 필요하면 새 카드에서 다시 허락한다',
      ]);
      expect(screen.getByTestId('agent-tool-allow-Bash(npm run:*)').textContent).not.toContain('일 남음');
      expect(screen.getAllByText('30일로')).toHaveLength(1);
      expect(screen.queryByTestId('tool-allow-branches')).toBeNull();
    });

    it('위치가 적혔는데 통하지 않는 줄은 위치와 함께 그렇다고 적는다', async () => {
      await show([at('g1', 'acme/web', 'packages/api', { placeState: 'closed' })]);
      expect(screen.getByTestId('grant-place-path').textContent).toBe('packages/api');
      expect(screen.getByTestId('tool-allow-place-state').textContent).toContain('✗ 지금은 통하지 않는다');
    });

    it('만료된 줄에는 상태를 적지 않고 위치만 남긴다', async () => {
      const old = { grantedAt: '2026-01-01T00:00:00Z', expiresAt: '2026-01-08T00:00:00Z' };
      setup([at('g1', 'acme/web', 'packages/api', old), free('Bash(npm run lint)', 'g2', 'anywhere', old)]);
      render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
      fireEvent.click(await screen.findByText('보기'));
      expect(screen.getAllByTestId('grant-place')).toHaveLength(1);
      expect(screen.queryByTestId('tool-allow-place-state')).toBeNull();
      expect(screen.queryByText('다시 30일')).toBeNull();
    });

    it('그 줄 하나만 id 로 거두고, 어느 폴더인지와 남는 허락을 확인 창에 적는다', async () => {
      const c = await show([at('g1', 'acme/web', 'packages/api'), free(MAKE, 'g2', 'anywhere')]);
      revoke(0);
      const dialog = screen.getByRole('dialog');
      expect(within(dialog).getByTestId('grant-place').textContent).toContain('packages/api');
      expect(dialog.textContent).toContain('이 폴더의 허락만 거둔다');
      expect(within(dialog).getByTestId('tool-revoke-remains').textContent).toContain('위치 제한 없는 허락이 따로 남는다');
      fireEvent.click(screen.getByTestId('confirm-ok'));
      await waitFor(() => expect(c.deleteGrantById).toHaveBeenCalledWith('agent-1', 'g1'));
      expect(c.deleteGrant).not.toHaveBeenCalled();
    });

    it('위치 없는 줄도 같은 명령의 줄이 더 있으면 id 로 거둔다 — 혼자면 옛 길이다', async () => {
      const c = await show([free(MAKE, 'g1', 'anywhere'), at('g2', 'acme/web', '.'), free('Bash(npm run lint)', 'g3', 'anywhere')]);
      revoke(0);
      expect(screen.getByRole('dialog').textContent).toContain('폴더를 정해 준 같은 명령은 남는다');
      fireEvent.click(screen.getByTestId('confirm-ok'));
      await waitFor(() => expect(c.deleteGrantById).toHaveBeenCalledWith('agent-1', 'g1'));
      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
      revoke(2);
      fireEvent.click(screen.getByTestId('confirm-ok'));
      await waitFor(() => expect(c.deleteGrant).toHaveBeenCalledWith('agent-1', 'tool.allow', `tool:${CH}:Bash(npm run lint)`));
    });

    it('id 로 거두지 못하면 모든 폴더를 지우는 길로 넘어가지 않는다', async () => {
      const c = await show([at('g1', 'acme/web', 'packages/api')]);
      c.deleteGrantById.mockRejectedValue(Object.assign(new Error('x'), { status: 404 }));
      revoke(0);
      fireEvent.click(screen.getByTestId('confirm-ok'));
      await waitFor(() => expect(c.deleteGrantById).toHaveBeenCalled());
      expect(c.deleteGrant).not.toHaveBeenCalled();
    });
  });

  describe('만료된 기록', () => {
    const past = (scope: string): GrantRow => ({
      accountId: 'agent-1', capability: 'tool.allow', scope, grantedBy: ME_ID, grantedAt: '2026-01-01T00:00:00Z', expiresAt: '2026-01-08T00:00:00Z', allowAgentCause: false,
    });
    const rows = () => [past(`tool:${CH}:${READ_RULE}`), { ...past(`tool:${CH2}:${READ_RULE}`), expiresAt: null }];

    it('접어 두고, 지우면 한 번에 지우는 길을 부른다', async () => {
      const c = { ...setup(rows()), clearExpiredToolGrants: vi.fn(async () => ({ removed: 1 })) };
      setController(c as unknown as Controller);
      render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
      expect((await screen.findByTestId('tool-allow-expired')).textContent).toContain('만료된 허락 1개');
      expect(screen.getAllByTestId(`agent-tool-allow-${READ_RULE}`)).toHaveLength(1);
      fireEvent.click(screen.getByText('보기'));
      expect(screen.getAllByTestId(`agent-tool-allow-${READ_RULE}`)).toHaveLength(2);
      fireEvent.click(screen.getByText('만료된 기록 지우기'));
      await waitFor(() => expect(c.clearExpiredToolGrants).toHaveBeenCalledWith('agent-1'));
      expect(c.deleteGrant).not.toHaveBeenCalled();
      expect(screen.queryByTestId('tool-allow-expired-kept')).toBeNull();
    });

    it('옛 서버(404)면 만료된 지 하루 넘은 줄만 하나씩 지운다 — 방금 만료됐거나 살아 있는 허락은 건드리지 않는다', async () => {
      const c = { ...setup([...rows(), { ...past(`tool:${CH2}:${READ_RULE}`), expiresAt: new Date(Date.now() - 3_600_000).toISOString() }]), clearExpiredToolGrants: vi.fn(async () => { throw Object.assign(new Error('x'), { status: 404 }); }) };
      setController(c as unknown as Controller);
      render(<AgentGrantsSection agent={agent()} canGrant canRevoke />);
      fireEvent.click(await screen.findByText('만료된 기록 지우기'));
      await waitFor(() => expect(c.deleteGrant).toHaveBeenCalledTimes(1));
      expect(c.deleteGrant).toHaveBeenCalledWith('agent-1', 'tool.allow', `tool:${CH}:${READ_RULE}`);
      expect((await screen.findByTestId('tool-allow-expired-kept')).textContent).toContain('만료된 지 하루가 안 된 1개는 남겼다');
      // 하나를 직접 거두면 그 수는 틀린 말이 된다 — 안내를 지운다.
      fireEvent.click(screen.getByText('보기'));
      const row = within(screen.getByTestId('tool-allow-expired')).getAllByTestId(`agent-tool-allow-${READ_RULE}`)[0]!;
      fireEvent.click(within(row).getByText('거두기'));
      fireEvent.click(screen.getByTestId('confirm-ok'));
      await waitFor(() => expect(c.deleteGrant).toHaveBeenCalledTimes(2));
      await waitFor(() => expect(screen.queryByTestId('tool-allow-expired-kept')).toBeNull());
      expect(screen.getByTestId('tool-allow-expired')).toBeTruthy();
    });
  });
});
