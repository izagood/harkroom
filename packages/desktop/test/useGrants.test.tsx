/**
 * 「사용 허용」(시안 v4 1~5·7·8번). 무엇을 보고 무엇을 거둘 수 있는지는 서버가 정한다 — 여기서 재는 것은 화면이 받은 값을 그대로
 * 그리는가, 거둘 때 보여 준 앞날을 그대로 돌려보내는가, 길이 없는 서버에서 옛 화면이 서는가다.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import type { AgentView, ChannelRow, GrantRow, UseAfterRow, UseGrantList, UseGrantView, UseItems, UseLevel } from '@harkroom/shared';
import { UseGrantsSection } from '../src/components/settings/UseGrantsSection';
import { ToolAllowList } from '../src/components/settings/ToolAllowGrants';
import { growthOf, grownRows, levelChange, useFailureOf, useUseGrants } from '../src/lib/useGrants';
import { ApiError } from '../src/lib/api';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const OWNER = 'owner-1';
const agent = { ...(acc('agent-1', 'writer', 'agent', false, { ownerAccountId: OWNER }) as unknown as AgentView) };
const NONE: UseItems = { secrets: [], apis: [], memory: false, mcp: [] };
const level = (stage: 1 | 2 | 3, over: Partial<UseItems> = {}, expiresAt: string | null = null): UseLevel => ({ stage, items: { ...NONE, ...over }, expiresAt });
const LATER = '2099-01-20T00:00:00Z';
const row = (over: Partial<UseAfterRow> = {}): UseAfterRow => ({ key: 'all', place: { kind: 'all' }, before: level(2), after: null, why: { kind: 'none' }, ...over });
const grant = (over: Partial<UseGrantView> = {}): UseGrantView => ({
  id: 'g-1', rev: 'r1', subject: { kind: 'person', id: 'u-2' }, place: { kind: 'all' }, stage: 2, items: NONE, expiresAt: null, expired: false,
  grantedBy: OWNER, grantedAt: '2026-01-05T00:00:00Z', belowGroupId: null, after: { kind: 'known', rows: [row()] }, revoke: 'allowed', ...over,
});
const HOLDS: UseItems = { secrets: [{ id: 's-1', name: 'team-key' }], apis: [{ id: 'a-1', name: 'Notion' }], memory: true, mcp: ['github'] };
const byGroup = { kind: 'group', groupId: 'grp-1' } as const;

function setup(over: Record<string, unknown> = {}) {
  const c = {
    listUseGrants: vi.fn(), previewUseGrant: vi.fn(async () => ({ lowers: null, stops: 0 })),
    createUseGrant: vi.fn(async () => ({ outcome: 'saved', grant: grant(), stopping: { count: 0, unreachable: [] } })),
    updateUseGrant: vi.fn(async () => ({ outcome: 'saved', grant: grant(), stopping: { count: 0, unreachable: [] } })),
    revokeUseGrant: vi.fn(async () => ({ outcome: 'revoked', after: { kind: 'known', rows: [] }, stopping: { count: 0, unreachable: [] } })),
    refreshAccounts: vi.fn(async () => {}), ...over,
  };
  setController(c as unknown as Controller);
  return c;
}
const reload = vi.fn(async () => {});
function show(grants: UseGrantView[], over: Partial<UseGrantList> = {}) {
  const list: UseGrantList = { viewer: 'owner', grants, ...(over.viewer === 'admin' ? {} : { holds: HOLDS }), ...over };
  return render(<UseGrantsSection agent={agent} state={{ kind: 'ready', list }} reload={reload} />);
}
const openRevoke = () => { fireEvent.click(screen.getByRole('button', { name: /허용 거두기$/ })); return screen.getByTestId('use-revoke'); };
const marks = (el: HTMLElement) => [...el.querySelectorAll('[data-change]')].map((x) => `${x.getAttribute('data-change')}:${x.getAttribute('data-mark')}`);

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  reload.mockClear();
  useActiveStore.getState().reset();
  useActiveStore.getState().set({
    me: acc(OWNER, 'alice'),
    accounts: { [OWNER]: acc(OWNER, 'alice'), 'u-2': acc('u-2', 'bob'), 'agent-1': acc('agent-1', 'writer', 'agent') },
    groups: [{ id: 'grp-1', handle: 'design', memberCount: 12 }],
    channels: [{ id: 'c-1', name: 'release', kind: 'standard', archivedAt: null } as unknown as ChannelRow],
  } as never);
});
afterEach(() => { usePrefsStore.getState().setLocale('system'); cleanup(); vi.useRealTimers(); });

describe('목록을 읽는 길', () => {
  const read = (err: unknown, told: boolean) => { setup({ listUseGrants: vi.fn(async () => { throw err; }) }); return renderHook(() => useUseGrants('agent-1', told)); };
  it('404 면 옛 화면이다', async () => {
    const { result } = read(new ApiError(404, 'not_found', ''), true);
    await waitFor(() => expect(result.current.state.kind).toBe('off'));
  });
  it('줄 수 있다고 알린 적 없는 서버의 실패는 옛 화면, 알린 서버의 실패는 오류다', async () => {
    const quiet = read(new Error('net'), false);
    await act(async () => {});
    expect(quiet.result.current.state).toEqual({ kind: 'off' });
    const told = read(new Error('net'), true);
    await waitFor(() => expect(told.result.current.state.kind).toBe('error'));
  });
  it('쓰기 실패는 안 바뀜과 모름을 가른다', () => {
    expect(useFailureOf(new ApiError(503, 'busy', ''))).toBe('busy');
    expect(useFailureOf(new ApiError(502, 'bad_gateway', ''))).toBe('unsure');
    expect(useFailureOf(new ApiError(403, 'forbidden', ''))).toBe('failed');
  });
});

describe('견주기', () => {
  it('항목은 수가 아니라 하나하나 견준다', () => {
    const c = levelChange(level(2, { mcp: ['figma'] }), level(2, { mcp: ['github'] }));
    expect([c.stage, c.items, c.expiry]).toEqual(['same', 'up', 'same']);
    expect(c.gained.mcp).toEqual(['github']);
  });
  it('단계·항목·기한을 따로 견준다', () => {
    const g = growthOf([row({ before: level(3, {}, LATER), after: level(2, { mcp: ['notes'] }) })]);
    expect(g).toMatchObject({ rises: null, revives: null, expiry: 'none', top: 2 });
    expect(g.items.mcp).toEqual(['notes']);
  });
  it('서버가 준 판정을 먼저 따른다', () => {
    expect(growthOf([row({ after: level(2), gains: { items: { ...NONE, mcp: ['notes'] } } })]).items.mcp).toEqual(['notes']);
  });
  it('다시 물을 때는 달라진 자리만 보인다', () => {
    const seen = { kind: 'known' as const, rows: [row({ after: level(2) }), row({ key: 'c', after: level(1) })] };
    const now = { kind: 'known' as const, rows: [row({ after: level(1) }), row({ key: 'c', after: level(1, { mcp: ['x'] }) })] };
    expect(grownRows(seen, now).map((x) => x.row.key)).toEqual(['c']);
  });
});

describe('목록', () => {
  it('허용이 없으면 「나만」, 못 읽었으면 「나만」이라고 하지 않는다', () => {
    show([]);
    expect(screen.getByTestId('use-only-me').textContent).toContain('나만 쓸 수 있다');
    cleanup();
    render(<UseGrantsSection agent={agent} state={{ kind: 'error' }} reload={reload} />);
    expect(screen.queryByTestId('use-only-me')).toBeNull();
    expect(screen.getByTestId('use-error').textContent).toContain('허용이 없다는 뜻이 아니다');
  });
  it('관리자에게는 주기와 고치기가 없다', () => {
    show([grant()], { viewer: 'admin' });
    expect(screen.queryByTestId('use-add')).toBeNull();
    expect(screen.queryByRole('button', { name: /고치기/ })).toBeNull();
    expect(screen.getByRole('button', { name: 'bob의 허용 거두기' })).toBeTruthy();
  });
  it('볼 수 없는 채널은 이름 대신 「볼 수 없는 채널」이다', () => {
    show([grant({ place: { kind: 'hidden' } })]);
    expect(screen.getByTestId('use-row-g-1').textContent).toContain('볼 수 없는 채널에서만');
  });
  it('책임자만 거둘 수 있는 줄은 까닭을 단계·항목·기한 차례로 모두 적는다', () => {
    const after = level(2, { mcp: ['notes'], secrets: [{ id: 's', name: 'deploy-key', paused: true }] });
    show([grant({ stage: 1, expiresAt: LATER, revoke: 'owner_only', after: { kind: 'known', rows: [row({ before: level(1, {}, LATER), after, why: byGroup })] } })], { viewer: 'admin' });
    expect(within(screen.getByTestId('use-lock-why-g-1')).getAllByRole('listitem').map((x) => x.textContent))
      .toEqual(['거두면 2단계로 오른다', 'MCP notes 가 켜진다', '비밀 deploy-key 가 켜진다 (정지가 풀리면)', '만료가 없어진다']);
    expect(screen.queryByRole('button', { name: /거두기/ })).toBeNull();
    fireEvent.click(screen.getByTestId('use-locked-g-1'));
    expect(marks(screen.getByTestId('use-locked-why-g-1'))).toEqual(['stage:up', 'items:up', 'expiry:up']);
  });
  it('만료된 줄은 기한을 빼고, 그룹 줄은 「일부 멤버에게」로 적는다', () => {
    const rows = [row({ before: null, after: level(2, { mcp: ['notes'] }), why: byGroup, gains: { stage: true, expiry: true } })];
    show([grant({ expired: true, expiresAt: '2026-01-08T00:00:00Z', revoke: 'owner_only', after: { kind: 'known', rows } }),
      grant({ id: 'g-2', subject: { kind: 'group', id: 'grp-1' }, revoke: 'owner_only', after: { kind: 'known', rows: [row({ after: level(1, { mcp: ['github'] }) })] } })], { viewer: 'admin' });
    expect(screen.getByTestId('use-lock-why-g-1').textContent).not.toContain('만료');
    expect(screen.getByTestId('use-expired-g-1').textContent).toContain('거두면 → 2단계 작업 · 그룹 @design의 허용이 다시 쓰인다');
    expect(screen.getByTestId('use-lock-why-g-2').textContent).toBe('거두면 일부 멤버에게 MCP github 가 켜진다');
  });
});

describe('거두기', () => {
  it('보여 준 단계·항목·기한을 그대로 돌려보낸다', async () => {
    const c = setup();
    const after = level(2, { mcp: ['notes'] });
    show([grant({ stage: 3, expiresAt: LATER, after: { kind: 'known', rows: [row({ before: level(3, {}, LATER), after, why: byGroup })] } })]);
    const box = openRevoke();
    expect(within(box).getByTestId('use-revoke-head').textContent).toContain('2단계가 남고, 항목과 기한이 늘어난다');
    expect(marks(box)).toEqual(['stage:down', 'items:up', 'expiry:up']);
    const go = within(box).getByTestId('use-revoke-do');
    expect(go.textContent).toBe('거두고 MCP 켜기');
    fireEvent.click(go);
    await waitFor(() => expect(c.revokeUseGrant).toHaveBeenCalledWith('agent-1', 'g-1', [{ key: 'all', after }]));
    expect((await screen.findByTestId('use-done')).textContent).toContain('bob의 허용을 거뒀다');
  });
  it('단추 글은 앞날에 맞추고, 남는 것이 없으면 머리글 없이 「거두기」다', () => {
    setup();
    show([grant({ after: { kind: 'known', rows: [row({ before: level(2, {}, LATER), after: level(2) })] } })]);
    expect(within(openRevoke()).getByTestId('use-revoke-do').textContent).toBe('거두고 만료 없애기');
    cleanup();
    show([grant()]);
    const box = openRevoke();
    expect(within(box).queryByTestId('use-revoke-head')).toBeNull();
    expect(within(box).getByTestId('use-revoke-do').textContent).toBe('거두기');
  });
  it('서버가 다시 물으라고 하면 새 앞날을 보이고, 새로 본 것을 보낸다', async () => {
    const now = { kind: 'known', rows: [row({ after: level(2, { mcp: ['notes', 'github'] }) })] };
    const c = setup({ revokeUseGrant: vi.fn().mockResolvedValueOnce({ outcome: 'more_remains', after: now }).mockResolvedValue({ outcome: 'gone' }) });
    show([grant({ after: { kind: 'known', rows: [row({ after: level(2, { mcp: ['notes'] }) })] } })]);
    const box = openRevoke();
    fireEvent.click(within(box).getByTestId('use-revoke-do'));
    expect(marks(await within(box).findByTestId('use-changed'))).toEqual(['stage:same', 'items:up', 'expiry:same']);
    const again = within(box).getByTestId('use-revoke-do') as HTMLButtonElement;
    expect(again.textContent).toContain('더 켜져도 거두기');
    expect(again.disabled).toBe(true);
    await waitFor(() => expect(again.disabled).toBe(false), { timeout: 2000 });
    fireEvent.click(again);
    await waitFor(() => expect(c.revokeUseGrant).toHaveBeenLastCalledWith('agent-1', 'g-1', [{ key: 'all', after: now.rows[0]!.after }]));
  });
  it('서버가 거절하면 까닭을 보이고 거두기 단추를 없앤다', async () => {
    setup({ revokeUseGrant: vi.fn(async () => ({ outcome: 'owner_only', after: { kind: 'known', rows: [row({ after: level(2, { mcp: ['github'] }), why: byGroup })] } })) });
    show([grant()], { viewer: 'admin' });
    const box = openRevoke();
    fireEvent.click(within(box).getByTestId('use-revoke-do'));
    await waitFor(() => expect(box.textContent).toContain('지금 거두면 MCP github 가 켜진다'));
    expect(within(box).queryByTestId('use-revoke-do')).toBeNull();
    fireEvent.click(within(box).getByText('닫기'));
    expect(reload).toHaveBeenCalled();
  });
  it('무엇이 남는지 모르면 [모른 채 거두기]는 책임자에게만 있다', async () => {
    const c = setup();
    show([grant({ after: { kind: 'unknown' } })], { viewer: 'admin' });
    expect(within(openRevoke()).queryByTestId('use-revoke-blind')).toBeNull();
    cleanup();
    show([grant({ after: { kind: 'unknown' } })]);
    fireEvent.click(within(openRevoke()).getByTestId('use-revoke-blind'));
    await waitFor(() => expect(c.revokeUseGrant).toHaveBeenCalledWith('agent-1', 'g-1', null));
  });
  it('실패하면 창이 남고 아직 쓸 수 있다고 말한다', async () => {
    setup({ revokeUseGrant: vi.fn(async () => { throw new ApiError(503, 'busy', ''); }) });
    show([grant()]);
    const box = openRevoke();
    fireEvent.click(within(box).getByTestId('use-revoke-do'));
    expect((await within(box).findByTestId('use-revoke-failed')).textContent).toContain('지금도 쓸 수 있다');
  });
});

describe('허용 주기', () => {
  const add = () => { fireEvent.click(screen.getByTestId('use-add')); return screen.getByTestId('use-form'); };
  const save = () => screen.getByTestId('use-form-save') as HTMLButtonElement;
  const pickGroup3 = (f: HTMLElement) => {
    fireEvent.click(within(f).getByText('그룹'));
    fireEvent.change(within(f).getByLabelText('그룹을 고른다…'), { target: { value: 'grp-1' } });
    fireEvent.click(within(f).getByTestId('use-stage-3'));
  };
  it('고치기를 누르면 폼 머리로 옮겨 가고, 열린 채 다시 눌러도 고른 것을 둔 채 옮겨 간다', () => {
    const scroll = vi.fn();
    const proto = Element.prototype as { scrollIntoView?: unknown };
    const had = proto.scrollIntoView;
    proto.scrollIntoView = scroll;
    try {
      setup();
      show([grant()]);
      const edit = screen.getByRole('button', { name: /고치기/ });
      fireEvent.click(edit);
      const form = screen.getByTestId('use-form');
      expect(document.activeElement).toBe(within(form).getByRole('heading', { level: 4 }));
      edit.focus();
      fireEvent.click(edit);
      expect(screen.getByTestId('use-form')).toBe(form);
      expect(document.activeElement).toBe(within(form).getByRole('heading', { level: 4 }));
      expect(scroll).toHaveBeenCalledTimes(2);
    } finally { proto.scrollIntoView = had; }
  });
  it('취소하면 폼을 연 단추로 초점과 화면이 돌아온다', () => {
    const scrolled: Element[] = [];
    const proto = Element.prototype as { scrollIntoView?: unknown };
    const had = proto.scrollIntoView;
    proto.scrollIntoView = function (this: Element) { scrolled.push(this); };
    try {
      setup();
      show([grant(), grant({ id: 'g-2', subject: { kind: 'group', id: 'grp-1' } })]);
      const cancel = () => fireEvent.click(within(screen.getByTestId('use-form')).getByRole('button', { name: '취소' }));
      const second = within(screen.getByTestId('use-row-g-2')).getByRole('button', { name: /고치기/ });
      for (const opener of [second, second, screen.getByTestId('use-add')]) {
        fireEvent.click(opener);
        cancel();
        expect(screen.queryByTestId('use-form')).toBeNull();
        expect(document.activeElement).toBe(opener);
        expect(scrolled.at(-1)).toBe(opener);
      }
    } finally { proto.scrollIntoView = had; }
  });
  it('새로 줄 때 항목은 모두 꺼져 있고, 고른 것만 보낸다', async () => {
    const c = setup();
    show([]);
    const f = add();
    expect(within(f).getAllByRole('checkbox').every((x) => x.getAttribute('aria-checked') === 'false')).toBe(true);
    fireEvent.change(within(f).getByLabelText('사람을 고른다…'), { target: { value: 'u-2' } });
    fireEvent.click(within(f).getByText('MCP github'));
    expect(within(f).getByTestId('use-mcp-token')).toBeTruthy();
    fireEvent.click(save());
    await waitFor(() => expect(c.createUseGrant).toHaveBeenCalledWith('agent-1', {
      subject: { kind: 'person', id: 'u-2' }, place: { kind: 'all' }, stage: 1, items: { secretIds: [], apiIds: [], memory: false, mcp: ['github'] }, expiresAt: null,
    }));
  });
  it('넓은 대상은 1단계만 되고 항목이 딸려 가지 않는다', async () => {
    const c = setup();
    show([]);
    const f = add();
    fireEvent.click(within(f).getByTestId('use-stage-2'));
    fireEvent.click(within(f).getByText('MCP github'));
    fireEvent.click(within(f).getByText('누구나'));
    expect((within(f).getByTestId('use-stage-2') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(save());
    await waitFor(() => expect(c.createUseGrant).toHaveBeenCalledWith('agent-1', expect.objectContaining({ subject: { kind: 'anyone', id: null }, stage: 1, items: { secretIds: [], apiIds: [], memory: false, mcp: [] } })));
  });
  it('그룹을 고르면 사람 수가 보이고 확인 둘을 눌러야 준다', async () => {
    setup();
    show([]);
    const f = add();
    pickGroup3(f);
    await waitFor(() => expect(screen.getByTestId('use-headcount').textContent).toBe('지금 12명명단은 관리자에게 확인한다. 여기서는 이름을 볼 수 없다.'));
    fireEvent.click(within(f).getByLabelText('내 컴퓨터 계정만큼 믿는다는 뜻임을 확인했다'));
    expect(save().disabled).toBe(true);
    fireEvent.click(within(f).getByLabelText(/지금 12명과 나중에 들어올 사람 모두에게/));
    expect(save().disabled).toBe(false);
    expect(save().textContent).toBe('그룹에 3단계 주기');
  });
  it('사람 수가 뜨자마자 누른 확인도 지워지지 않는다', async () => {
    setup();
    show([]);
    const f = add();
    const trust = () => within(f).getByLabelText('내 컴퓨터 계정만큼 믿는다는 뜻임을 확인했다');
    // 화면이 바뀐 바로 그때 누른다 — 뒤늦게 도는 효과가 있으면 이 누름을 지운다.
    let pressed = false;
    const seen = new MutationObserver(() => {
      if (pressed || !screen.queryByTestId('use-headcount')?.textContent?.startsWith('지금 12명')) return;
      pressed = true;
      fireEvent.click(trust());
    });
    seen.observe(f, { childList: true, subtree: true, characterData: true });
    try {
      pickGroup3(f);
      await waitFor(() => expect(pressed).toBe(true));
      fireEvent.click(within(f).getByLabelText(/지금 12명과 나중에 들어올 사람 모두에게/));
      await waitFor(() => expect(save().disabled).toBe(false));
    } finally { seen.disconnect(); }
  });
  it('사람 수를 못 읽으면 0명으로 적지 않고 주기를 잠근다', async () => {
    setup({ refreshAccounts: vi.fn(async () => { throw new Error('net'); }) });
    show([]);
    const f = add();
    pickGroup3(f);
    await screen.findByTestId('use-headcount-unknown');
    expect(f.textContent).not.toContain('0명');
    fireEvent.click(within(f).getByLabelText('내 컴퓨터 계정만큼 믿는다는 뜻임을 확인했다'));
    expect(save().disabled).toBe(true);
  });
  it('만료된 줄을 다시 줄 때는 셋을 모두 골라야 한다', async () => {
    const c = setup();
    show([grant({ expired: true, expiresAt: '2026-01-08T00:00:00Z', items: { ...NONE, mcp: ['github'] } })]);
    fireEvent.click(screen.getByText('다시 주기'));
    const f = screen.getByTestId('use-form');
    expect(save().disabled).toBe(true);
    fireEvent.click(within(f).getByTestId('use-stage-1'));
    fireEvent.click(within(f).getByText('만료 없음'));
    expect(save().disabled).toBe(true);
    fireEvent.click(within(f).getByText('항목 없이 준다'));
    fireEvent.click(save());
    await waitFor(() => expect(c.updateUseGrant).toHaveBeenCalledWith('agent-1', 'g-1', expect.objectContaining({ rev: 'r1', stage: 1, expiresAt: null, items: { secretIds: [], apiIds: [], memory: false, mcp: [] } })));
  });
});

describe('7일 허가', () => {
  const tool = (over: Partial<GrantRow>): GrantRow => ({ accountId: 'agent-1', capability: 'tool.allow', scope: 'tool:c-1:Bash(make build)', grantedBy: OWNER, grantedAt: '2026-01-07T00:00:00Z', expiresAt: LATER, allowAgentCause: false, ...over });
  it('누구의 일에 통하나를 적고, 칸을 안 주는 서버에서는 아무것도 더하지 않는다', () => {
    const list = { canGrant: true, canRevoke: true, off: false, onRenew: vi.fn(), onRevoke: vi.fn() };
    render(<ToolAllowList {...list} rows={[tool({ id: 't-1', principal: { accountId: OWNER } }), tool({ id: 't-2', principal: { accountId: 'u-2' } }), tool({ id: 't-3', principal: { accountId: null } })]} />);
    expect(['t-1', 't-2', 't-3'].map((id) => screen.getByTestId(`tool-allow-for-${id}`).getAttribute('data-whose'))).toEqual(['mine', 'other', 'unknown']);
    cleanup();
    render(<ToolAllowList {...list} rows={[tool({ id: 't-1' })]} />);
    expect(screen.queryByTestId('tool-allow-for-t-1')).toBeNull();
  });
  it('시킨 사람은 있는데 id 가 없는 줄에는 거두기가 없고, 시킨 사람을 안 주는 서버의 줄에는 그대로 있다', () => {
    const list = { canGrant: true, canRevoke: true, off: false, onRenew: vi.fn(), onRevoke: vi.fn() };
    render(<ToolAllowList {...list} rows={[tool({ principal: { accountId: 'u-2' } })]} />);
    expect(screen.queryByRole('button', { name: /거두기/ })).toBeNull();
    cleanup();
    render(<ToolAllowList {...list} rows={[tool({})]} />);
    expect(screen.getByRole('button', { name: /거두기/ })).toBeTruthy();
  });
  it('가려진 줄은 기한과 거두기만 있고, 기한이 가까운 것부터 맨 아래에 선다', () => {
    const onRevoke = vi.fn();
    const hide = (id: string, expiresAt: string) => tool({ id, hidden: true, scope: '', grantedBy: '', grantedAt: '', expiresAt });
    const rows = [hide('h-2', '2099-03-01T00:00:00Z'), hide('h-1', '2099-02-01T00:00:00Z'), tool({ id: 't-1' })];
    render(<ToolAllowList canGrant canRevoke off={false} onRenew={vi.fn()} onRevoke={onRevoke} rows={rows} />);
    const items = within(screen.getByTestId('agent-tool-allows')).getAllByRole('listitem');
    expect(items.slice(1).map((x) => x.getAttribute('data-testid'))).toEqual(['agent-tool-allow-hidden-h-1', 'agent-tool-allow-hidden-h-2']);
    expect(items[1]!.textContent).toMatch(/^볼 수 없는 채널의 명령/);
    fireEvent.click(within(items[1]!).getByRole('button'));
    expect(onRevoke).toHaveBeenCalledWith(rows[1]);
  });
});
