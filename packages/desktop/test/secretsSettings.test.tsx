/**
 * 설정 › 나 › 비밀과 API — 비밀 절(외부 API 권한 C안 P1). 판정은 전부 서버다. 여기서 재는 것:
 * 목록이 응답을 앉히는가, 넣기가 서버 몸체 그대로 가고 **값이 화면에 다시 나오지 않는가**, 설명 거절이 사람 말로
 * 보이는가, 지우기·거두기가 확인창을 거치는가, 소유자가 아니면 [주기] 가 없는가, 보관소가 꺼진 서버를 말하는가.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react';
import { SecretsSettings } from '../src/components/settings/SecretsSettings';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { ApiError, type SecretView } from '../src/lib/api';
import { acc } from './helpers/fakeApi';

const ME = 'owner-1';
const secret = (name: string, over: Partial<SecretView> = {}): SecretView => ({
  id: `id-${name}`, name, kind: 'text', filename: null, description: '', ownerAccountId: ME,
  expiresAt: null, createdAt: '2026-10-01T00:00:00Z', updatedAt: '2026-10-01T00:00:00Z', version: 1, sizeBytes: 10, grantCount: 0, ...over,
});

function setup(over: Partial<Record<string, unknown>> = {}, initial: SecretView[] = [secret('api-token', { description: 'API token', grantCount: 1 })], enabled = true) {
  let rows = initial;
  const c = {
    listSecrets: vi.fn(async () => ({ enabled, secrets: rows })),
    createSecret: vi.fn(async (b: { name: string }) => { const s = secret(b.name); rows = [...rows, s]; return s; }),
    replaceSecretValue: vi.fn(async () => rows[0]),
    patchSecret: vi.fn(async (): Promise<unknown> => rows[0]),
    deleteSecret: vi.fn(async (id: string) => { rows = rows.filter((s) => s.id !== id); }),
    listSecretGrants: vi.fn(async () => [{ id: 'g1', agentId: 'agent-1', channelId: null, operatorId: 'op-1', grantedBy: ME, grantedAt: '2026-10-02T00:00:00Z', suspendedAt: null, suspendReason: null }]),
    putSecretGrant: vi.fn(async () => undefined),
    deleteSecretGrant: vi.fn(async () => undefined),
    reapproveSecretGrant: vi.fn(async (): Promise<unknown> => ({ grantId: 'g1', operatorId: null })),
    listSecretAccess: vi.fn(async () => []),
    ...over,
  };
  setController(c as unknown as Controller);
  return c;
}

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  useActiveStore.getState().set({
    me: acc(ME, 'owner'),
    accounts: { [ME]: acc(ME, 'owner'), 'agent-1': acc('agent-1', 'alpha', 'agent', false, { ownerAccountId: ME }), 'agent-2': acc('agent-2', 'beta', 'agent', false, { ownerAccountId: 'other-1' }), 'other-1': acc('other-1', 'carol'), 'agent-3': acc('agent-3', 'gamma', 'agent', false, { ownerAccountId: ME }) },
  });
});
afterEach(() => { usePrefsStore.getState().setLocale('system'); cleanup(); });

/** 줄을 펼친다(받는 에이전트 탭이 먼저 열린다 — designer 시안 v1 D2). */
async function expand(name: string) {
  fireEvent.click(await screen.findByTestId(`secret-expand-${name}`));
}
/** ⋯ 메뉴에서 항목을 고른다(값 바꾸기·접근 기록·지우기… — D1). */
async function menu(name: string, item: string) {
  fireEvent.click(await screen.findByTestId(`secret-more-${name}`));
  fireEvent.click(await screen.findByRole('menuitem', { name: item }));
}

/** 「+ 에이전트 추가」 팝오버에서 handle 로 고른다(OS select 대신 — designer 시안 v1 #1). */
function pickAgent(handle: string) {
  if (!screen.queryByTestId('secret-agent-picker')) fireEvent.click(screen.getByTestId('secret-agent-add'));
  fireEvent.click(screen.getByTestId(`secret-agent-option-${handle}`));
}

describe('SecretsSettings', () => {
  it('목록: 이름·쓰는 곳·만료를 앉히고 값은 어디에도 없다', async () => {
    setup();
    render(<SecretsSettings />);
    const row = await screen.findByTestId('secret-api-token');
    expect(row.textContent).toContain('api-token');
    expect(row.textContent).toContain('에이전트 1');
    expect(row.textContent).toContain('만료 없음');
  });

  it('만료된 비밀은 표시되고 [주기] 가 없다', async () => {
    setup({}, [secret('old', { expiresAt: '2026-01-01T00:00:00Z' })]);
    render(<SecretsSettings />);
    const row = await screen.findByTestId('secret-old');
    expect(row.textContent).toContain('만료됨');
    await expand('old');
    await screen.findByTestId('secret-grants');
    expect(screen.queryByTestId('secret-agent-add')).toBeNull();
  });

  it('넣기: 서버 몸체 그대로 보내고, 보낸 뒤 값 칸을 비운다', async () => {
    const c = setup({}, []);
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: '+ 비밀 넣기' }));
    const form = screen.getByTestId('secret-create');
    fireEvent.change(within(form).getAllByRole('textbox')[0]!, { target: { value: 'api-token' } });
    const value = within(form).getByLabelText('값') as HTMLInputElement;
    expect(value.type).toBe('password');
    fireEvent.change(value, { target: { value: 's3cr3t-value' } });
    fireEvent.click(within(form).getByRole('radio', { name: '없음' }));
    fireEvent.click(within(form).getByRole('button', { name: '넣기' }));
    await waitFor(() => expect(c.createSecret).toHaveBeenCalledWith({ name: 'api-token', kind: 'text', description: '', expiresAt: null, value: 's3cr3t-value' }));
    await waitFor(() => expect(screen.queryByTestId('secret-create')).toBeNull());
    expect(document.body.textContent).not.toContain('s3cr3t-value');
  });

  it('이름 규칙에 어긋나면 [넣기] 가 꺼진다', async () => {
    setup({}, []);
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: '+ 비밀 넣기' }));
    const form = screen.getByTestId('secret-create');
    fireEvent.change(within(form).getAllByRole('textbox')[0]!, { target: { value: 'Bad.Name' } });
    fireEvent.change(within(form).getByLabelText('값'), { target: { value: 'v' } });
    expect((within(form).getByRole('button', { name: '넣기' }) as HTMLButtonElement).disabled).toBe(true);
  });

  it('설명 거절(secret_in_description)을 사람 말로 옮긴다', async () => {
    setup({ createSecret: vi.fn(async () => { throw new ApiError(400, 'secret_in_description', 'x'); }) }, []);
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: '+ 비밀 넣기' }));
    const form = screen.getByTestId('secret-create');
    fireEvent.change(within(form).getAllByRole('textbox')[0]!, { target: { value: 'k' } });
    fireEvent.change(within(form).getByLabelText('값'), { target: { value: 'v' } });
    fireEvent.click(within(form).getByRole('button', { name: '넣기' }));
    const err = await screen.findByTestId('secrets-error');
    expect(err.textContent).toContain('설명은 에이전트에게 보이니');
    // 보낸 값은 실패해도 지운다 — 왜 비었는지 말한다.
    expect(form.contains(err)).toBe(true);
    expect(err.textContent).toContain('다시 넣어 달라');
  });

  it('지우기는 확인창을 거치고, 쓰는 곳이 있으면 멈춘다고 말한다', async () => {
    const c = setup();
    render(<SecretsSettings />);
    await menu('api-token', '지우기…');
    const dlg = screen.getByRole('dialog');
    expect(dlg.textContent).toContain('다음 턴부터 받지 못한다');
    expect(c.deleteSecret).not.toHaveBeenCalled();
    fireEvent.click(within(dlg).getByRole('button', { name: '지우기' }));
    await waitFor(() => expect(c.deleteSecret).toHaveBeenCalledWith('id-api-token'));
  });

  it('받을 에이전트: 소유자는 주고, 거두기는 확인창을 거친다', async () => {
    const c = setup();
    render(<SecretsSettings />);
    await expand('api-token');
    await screen.findByTestId('secret-grant-alpha');
    pickAgent('gamma');
    fireEvent.click(screen.getByRole('button', { name: '주기' }));
    await waitFor(() => expect(c.putSecretGrant).toHaveBeenCalledWith('id-api-token', { agentId: 'agent-3', channelId: null, operator: 'current' }));
    // C: 받는 에이전트 줄 — 범위 둘(「모든 채널」「줄 때의 기기만」)을 적고, [거두기]는 늘 보인다.
    const grantRow = screen.getByTestId('secret-grant-alpha');
    expect(within(grantRow).getByTestId('secret-grant-scope').textContent).toBe('모든 채널');
    expect(within(grantRow).getByTestId('secret-grant-machine').textContent).toBe('줄 때의 기기만');
    // security C F1: 「줄 때의 기기만」은 읽는 사람의 컴퓨터가 아니라 그 에이전트의 오퍼레이터 — title 로 말한다.
    expect(within(grantRow).getByTestId('secret-grant-machine').getAttribute('title')).toContain('alpha 가 일하던 실행 기기에서만 받는다');
    const revoke = screen.getByRole('button', { name: 'alpha에게서 거두기' });
    fireEvent.click(revoke);
    // 확인창 문구는 그대로다(security C 확인 항목).
    const dlg = screen.getByRole('dialog');
    expect(dlg.textContent).toContain('alpha에게서 api-token 비밀을 거둘까?');
    expect(dlg.textContent).toContain('다음부터 받지 못한다.');
    fireEvent.click(within(dlg).getByRole('button', { name: '거두기' }));
    await waitFor(() => expect(c.deleteSecretGrant).toHaveBeenCalledWith('id-api-token', 'g1'));
  });

  it('#1156 앞의 옛 줄: 받는 에이전트의 소유자가 비밀 주인과 다르면 「소유자가 달라 막힘」 배지', async () => {
    setup({ listSecretGrants: vi.fn(async () => [
      { id: 'g1', agentId: 'agent-1', channelId: null, operatorId: null, grantedBy: ME, grantedAt: '2026-10-02T00:00:00Z', suspendedAt: null, suspendReason: null },
      { id: 'g2', agentId: 'agent-2', channelId: null, operatorId: null, grantedBy: ME, grantedAt: '2026-10-02T00:00:00Z', suspendedAt: null, suspendReason: null },
    ]) });
    render(<SecretsSettings />);
    await expand('api-token');
    await screen.findByTestId('secret-grant-beta');
    expect(screen.getByTestId('secret-grant-not-own-beta').textContent).toContain('주인이 달라 막힘');
    expect(screen.queryByTestId('secret-grant-not-own-alpha')).toBeNull();
  });

  it('부여: 고르기 전엔 경고가 없고, 고른 뒤 확인 줄에 「모든 스레드」 한 줄 — 어느 오퍼레이터든이면 한 줄 더', async () => {
    const c = setup();
    render(<SecretsSettings />);
    await expand('api-token');
    await screen.findByTestId('secret-grant-alpha');
    expect(screen.queryByTestId('secret-grants-all-channels')).toBeNull();
    expect(screen.queryByRole('button', { name: '주기' })).toBeNull();
    pickAgent('gamma');
    const confirm = screen.getByTestId('secret-grant-confirm');
    expect(within(confirm).getByText('gamma에게')).toBeTruthy();
    const note = screen.getByTestId('secret-grants-all-channels');
    // security #1266 n3: 경고가 [주기] 보다 먼저 읽힌다(문서 순서).
    expect(note.compareDocumentPosition(within(confirm).getByRole('button', { name: '주기' })) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(note.textContent).toContain('모든 스레드에서');
    expect(within(note).getByText('모든 스레드').tagName).toBe('STRONG');
    expect(screen.queryByTestId('secret-grant-any-warn')).toBeNull();
    // designer n1: 고른 뒤 초점은 세그먼트의 골라진 칸 — 여는 단추도 [주기]도 아니다.
    const cur = within(confirm).getByRole('radio', { name: '지금 실행 기기만' });
    expect(document.activeElement).toBe(cur);
    expect(cur.tabIndex).toBe(0);
    // designer n3: ←→ 로 옮긴다.
    fireEvent.keyDown(cur, { key: 'ArrowRight' });
    const any = within(confirm).getByRole('radio', { name: '어느 실행 기기든' });
    expect(any.getAttribute('aria-checked')).toBe('true');
    expect(document.activeElement).toBe(any);
    expect(cur.tabIndex).toBe(-1);
    expect(screen.getByTestId('secret-grant-any-warn').textContent).toContain('일하게 될 실행 기기');
    fireEvent.click(within(confirm).getByRole('button', { name: '주기' }));
    await waitFor(() => expect(c.putSecretGrant).toHaveBeenCalledWith('id-api-token', { agentId: 'agent-3', channelId: null, operator: 'any' }));
    // [취소] 는 확인 줄을 닫는다.
    pickAgent('gamma');
    fireEvent.click(within(screen.getByTestId('secret-grant-confirm')).getByRole('button', { name: '취소' }));
    expect(screen.queryByTestId('secret-grant-confirm')).toBeNull();
  });

  // 10-23 「My agents · 0」: 다른 경로(다른 기기·에이전트)에서 만든 에이전트는 이벤트가 없어 스토어에 늦게 든다 —
  // 고르기를 열 때 디렉터리를 다시 읽어 새 에이전트가 후보에 나온다.
  it('고르기를 열면 계정 디렉터리를 다시 읽고, 새로 생긴 내 에이전트가 후보에 나온다', async () => {
    const refreshAccounts = vi.fn(async () => {
      const st = useActiveStore.getState();
      st.set({ accounts: { ...st.accounts, 'agent-new': acc('agent-new', 'watcher', 'agent', false, { ownerAccountId: ME }) } });
    });
    setup({ refreshAccounts });
    render(<SecretsSettings />);
    await expand('api-token');
    await screen.findByTestId('secret-grant-alpha');
    fireEvent.click(screen.getByTestId('secret-agent-add'));
    await waitFor(() => expect(refreshAccounts).toHaveBeenCalled());
    fireEvent.change(screen.getByRole('combobox'), { target: { value: '@watch' } });
    expect(await screen.findByTestId('secret-agent-option-watcher')).toBeTruthy();
  });

  it('고르기 팝오버: 내 에이전트만, 이미 받는 에이전트는 「받는 중」으로 못 고르고, 검색·↑↓·Enter·Esc', async () => {
    setup();
    render(<SecretsSettings />);
    await expand('api-token');
    await screen.findByTestId('secret-grant-alpha');
    const trigger = screen.getByTestId('secret-agent-add');
    expect(trigger.textContent).toBe('+ 에이전트 추가');
    fireEvent.click(trigger);
    const pop = screen.getByTestId('secret-agent-picker');
    const list = within(pop).getByRole('listbox', { name: '내 에이전트' });
    // 남의 에이전트(@beta, 소유자 carol)는 목록에 없다 — 서버도 not_own_agent 로 거절한다.
    expect(list.textContent).not.toContain('beta');
    const alpha = screen.getByTestId('secret-agent-option-alpha');
    expect(alpha.getAttribute('aria-disabled')).toBe('true');
    expect(alpha.textContent).toContain('받는 중');
    fireEvent.click(alpha);
    expect(screen.queryByTestId('secret-grant-confirm')).toBeNull();
    // 첫 고를 수 있는 줄이 활성 — Enter 면 @gamma.
    const input = within(pop).getByRole('combobox', { name: '에이전트 찾기' });
    expect(document.activeElement).toBe(input);
    expect(screen.getByTestId('secret-agent-option-gamma').getAttribute('aria-selected')).toBe('true');
    fireEvent.keyDown(input, { key: 'ArrowUp' });
    expect(screen.getByTestId('secret-agent-option-gamma').getAttribute('aria-selected')).toBe('true');
    // 검색: 맞는 것이 없으면 그렇게 말한다.
    fireEvent.change(input, { target: { value: 'zzz' } });
    expect(pop.textContent).toContain('맞는 에이전트가 없다.');
    fireEvent.change(input, { target: { value: '@gam' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(screen.queryByTestId('secret-agent-picker')).toBeNull();
    expect(within(screen.getByTestId('secret-grant-confirm')).getByText('gamma에게')).toBeTruthy();
    // Esc 는 닫고 초점을 여는 단추로 돌린다.
    fireEvent.click(trigger);
    fireEvent.keyDown(screen.getByRole('combobox', { name: '에이전트 찾기' }), { key: 'Escape' });
    expect(screen.queryByTestId('secret-agent-picker')).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  // 에이전트가 만든 비밀(서버 102, security L2): 값을 정한 에이전트는 값을 안다 — 배지와, 다른 에이전트에게 넓힐 때 경고.
  it('L2: 값을 에이전트가 정했으면 「값을 @x 가 정함」, 사람이 바꿨으면 「@x 가 만듦」, 사람 비밀·옛 서버는 배지 없음', async () => {
    setup({}, [
      secret('made', { createdByAgentId: 'agent-1', valueSetByAgentId: 'agent-1' }),
      secret('adopted', { createdByAgentId: 'agent-1', valueSetByAgentId: null }),
      secret('human', { createdByAgentId: null, valueSetByAgentId: null }),
      secret('legacy'),
    ]);
    render(<SecretsSettings />);
    const made = await screen.findByTestId('secret-made');
    expect(within(made).getByTestId('secret-value-by-agent').textContent).toContain('에이전트가 값을 정함');
    expect(within(screen.getByTestId('secret-adopted')).getByTestId('secret-by-agent').textContent).toBe('alpha 가 만듦');
    expect(within(screen.getByTestId('secret-adopted')).queryByTestId('secret-value-by-agent')).toBeNull();
    for (const n of ['human', 'legacy']) {
      expect(within(screen.getByTestId(`secret-${n}`)).queryByTestId('secret-by-agent')).toBeNull();
      expect(within(screen.getByTestId(`secret-${n}`)).queryByTestId('secret-value-by-agent')).toBeNull();
    }
  });

  it('L2: 값을 정한 에이전트가 아닌 에이전트에게 주려 하면 경고한다 — 그 에이전트 자신에게는 경고하지 않는다', async () => {
    // @alpha 가 아직 받지 않은 비밀 — 받는 중이면 고르기에서 흐리게 막힌다.
    setup({ listSecretGrants: vi.fn(async () => []) }, [secret('made', { createdByAgentId: 'agent-1', valueSetByAgentId: 'agent-1' })]);
    render(<SecretsSettings />);
    await expand('made');
    await screen.findByText('아직 받는 에이전트가 없다.');
    // 고르기 전에는 안내가 없다(designer n2 — 폼 위에 세 줄이 겹치지 않게).
    expect(screen.queryByTestId('secret-adopt-note')).toBeNull();
    expect(screen.queryByTestId('secret-widen-warn')).toBeNull();
    pickAgent('alpha');
    expect(screen.getByTestId('secret-adopt-note').textContent).toContain('alpha 는 이 비밀의 값을 바꿀 수 없다');
    expect(screen.queryByTestId('secret-widen-warn')).toBeNull();
    pickAgent('gamma');
    expect(screen.getByTestId('secret-widen-warn').textContent).toBe('alpha 가 정한 값이라 그 에이전트도 알고 있다. 다른 에이전트에게 주기 전에 [값\u00a0바꾸기]를 권한다.');
  });

  it('n3: targetId 로 열면 그 비밀 줄로 스크롤하고 잠깐 강조한다 — 없는 id 면 아무것도 안 한다', async () => {
    const scroll = vi.fn();
    const orig = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scroll;
    try {
      setup({}, [secret('a'), secret('b')]);
      render(<SecretsSettings targetId="id-b" />);
      const b = await screen.findByTestId('secret-b');
      await waitFor(() => expect(b.getAttribute('data-flash')).toBe('true'));
      // 강조가 그려진 뒤의 효과가 스크롤한다 — 강조만 보고 바로 세면 아직 0번일 수 있다.
      await waitFor(() => expect(scroll).toHaveBeenCalledTimes(1));
      expect(scroll.mock.contexts[0]).toBe(b);
      expect(screen.getByTestId('secret-a').getAttribute('data-flash')).toBeNull();
      cleanup();
      scroll.mockClear();
      setup({}, [secret('a')]);
      render(<SecretsSettings targetId="gone" />);
      await screen.findByTestId('secret-a');
      // 바로 보면 늦게 오는 스크롤을 놓친다 — 효과가 돌 틈을 준 뒤 본다.
      await act(() => new Promise<void>((done) => { setTimeout(done, 50); }));
      expect(scroll).not.toHaveBeenCalled();
      expect(screen.getByTestId('secret-a').getAttribute('data-flash')).toBeNull();
    } finally {
      HTMLElement.prototype.scrollIntoView = orig;
    }
  });

  it('가린 입력은 new-password 로 자동 채우기를 막는다', async () => {
    setup({}, []);
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: '+ 비밀 넣기' }));
    expect(screen.getByLabelText('값').getAttribute('autocomplete')).toBe('new-password');
  });

  it('남의 비밀(admin 이 보는 것)에는 값 바꾸기·주기가 없다', async () => {
    setup({}, [secret('theirs', { ownerAccountId: 'someone' })]);
    render(<SecretsSettings />);
    const row = await screen.findByTestId('secret-theirs');
    fireEvent.click(within(row).getByTestId('secret-more-theirs'));
    expect(screen.queryByRole('menuitem', { name: '값 바꾸기' })).toBeNull();
    expect(screen.queryByRole('menuitem', { name: '만료 바꾸기' })).toBeNull();
    expect(screen.getByRole('menuitem', { name: '접근 기록' })).toBeTruthy();
    fireEvent.keyDown(document, { key: 'Escape' });
    await expand('theirs');
    await screen.findByTestId('secret-grants');
    expect(screen.queryByTestId('secret-agent-add')).toBeNull();
  });

  it('API 연결은 여기에 그리지도 읽지도 않고, 옮긴 자리로 가는 길만 남긴다', async () => {
    const listConnectors = vi.fn(async () => []);
    setup({ listConnectors });
    const open = vi.fn();
    render(<SecretsSettings onOpenSection={open} />);
    fireEvent.click(await screen.findByRole('button', { name: '외부 도구 열기' }));
    expect(open).toHaveBeenCalledWith('integrations');
    expect(screen.queryByTestId('connectors')).toBeNull();
    expect(listConnectors).not.toHaveBeenCalled();
  });

  it('보관소가 꺼진 서버면 그렇게 말하고 넣기가 없다', async () => {
    setup({}, [], false);
    render(<SecretsSettings />);
    await screen.findByTestId('secrets-disabled');
    expect(screen.queryByRole('button', { name: '+ 비밀 넣기' })).toBeNull();
  });
});

/**
 * 다시 허락(스레드 6cc6df67, designer 시안 v1 + security n1·n3). 서버 판정은 서버 시험이 지킨다. 여기서 재는 것:
 * 사유가 사람 말로 보이는가, 확인창이 바뀐 칸·범위·머신 이름을 보이는가, `seenChangedAt` 을 **가공 없이** 보내는가,
 * 창을 연 사이 또 바뀌면(409 changed_since) 목록을 다시 읽고 새 내용으로 창을 다시 띄우는가, 옛 서버·꺼진 에이전트.
 */
describe('정지된 부여 다시 허락', () => {
  const LAST = '2026-10-23T12:02:03.456Z';
  const paused = (over: Record<string, unknown> = {}) => ({
    id: 'g1', agentId: 'agent-1', channelId: null, operatorId: 'op-1', grantedBy: ME, grantedAt: '2026-10-02T00:00:00Z',
    suspendedAt: '2026-10-23T12:00:00Z', suspendReason: 'definition_changed', changedFields: ['instructions', 'workingDir'], lastChangedAt: LAST, ...over,
  });
  const machines = {
    operators: vi.fn(async () => [{ id: 'op-1', name: 'old-mbp' }, { id: 'op-2', name: 'new-mini' }]),
    listAgents: vi.fn(async () => [{ id: 'agent-1', assignment: { agentId: 'agent-1', operatorId: 'op-1' } }]),
  };

  it('사유를 사람 말로 보이고, 확인창에 바뀐 칸·머신 이름을 보인 뒤 lastChangedAt 을 그대로 보낸다', async () => {
    const c = setup({ ...machines, listSecretGrants: vi.fn(async () => [paused()]), reapproveSecretGrant: vi.fn(async () => ({ grantId: 'g1', operatorId: 'op-1' })) });
    render(<SecretsSettings />);
    await expand('api-token');
    expect((await screen.findByTestId('secret-grant-paused')).textContent).toContain('멈춤 · 지시문·작업 폴더가 바뀜');
    fireEvent.click(screen.getByTestId('secret-grant-reapprove-alpha'));
    const dlg = await screen.findByRole('dialog');
    expect(within(dlg).getByTestId('secret-reapprove-fields').textContent).toBe('지시문작업 폴더');
    // 이름에 조사를 붙이지 않는다(designer 1) — 「api-token 을」 같은 틀린 조사가 안 나온다.
    expect(within(dlg).getByText('alpha에게 api-token 비밀을 다시 줄까?')).toBeTruthy();
    await waitFor(() => expect(within(dlg).getByTestId('secret-reapprove-scope').textContent).toBe('모든 채널 · old-mbp에서만'));
    fireEvent.click(within(dlg).getByRole('button', { name: '다시 허락' }));
    await waitFor(() => expect(c.reapproveSecretGrant).toHaveBeenCalledWith('id-api-token', 'g1', LAST));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  });

  it('기본 기기가 바뀌었어도 처음에 준 기기 이름을 보인다', async () => {
    setup({ ...machines, listAgents: vi.fn(async () => [{ id: 'agent-1', assignment: { agentId: 'agent-1', operatorId: 'op-2' } }]),
      listSecretGrants: vi.fn(async () => [paused({ suspendReason: 'assignment_changed', changedFields: [], lastChangedAt: null })]) });
    render(<SecretsSettings />);
    await expand('api-token');
    expect((await screen.findByTestId('secret-grant-paused')).textContent).toContain('멈춤 · 일하는 실행 기기가 바뀜');
    fireEvent.click(screen.getByTestId('secret-grant-reapprove-alpha'));
    const dlg = await screen.findByRole('dialog');
    await waitFor(() => expect(within(dlg).getByTestId('secret-reapprove-scope').textContent).toBe('모든 채널 · old-mbp에서만'));
    expect((await within(dlg).findByTestId('secret-reapprove-default-differs')).textContent)
      .toBe('지금 기본 기기는 new-mini다. 거기서는 이 허락으로 비밀을 받지 못한다. 거기서도 쓰려면 [거두기]를 누르고 다시 준다.');
  });

  it.each([
    ['기본 기기가 그대로면', { listAgents: vi.fn(async () => [{ id: 'agent-1', assignment: { agentId: 'agent-1', operatorId: 'op-1' } }]) }],
    ['배정이 없으면', { listAgents: vi.fn(async () => [{ id: 'agent-1', assignment: null }]) }],
    ['배정을 못 읽으면', { listAgents: vi.fn(async () => { throw new Error('offline'); }) }],
  ])('%s 기본 기기 안내가 없고 허락의 기기 이름은 보인다', async (_label, over) => {
    setup({ ...machines, ...over, listSecretGrants: vi.fn(async () => [paused()]) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    const dlg = await screen.findByRole('dialog');
    await waitFor(() => expect(within(dlg).getByTestId('secret-reapprove-scope').textContent).toBe('모든 채널 · old-mbp에서만'));
    await waitFor(() => expect(over.listAgents).toHaveBeenCalled());
    await act(async () => { await Promise.resolve(); });
    expect(within(dlg).queryByTestId('secret-reapprove-default-differs')).toBeNull();
  });

  it('새 기본 기기의 이름을 못 찾으면 「다른 기기」라고 말한다', async () => {
    setup({ ...machines, listAgents: vi.fn(async () => [{ id: 'agent-1', assignment: { agentId: 'agent-1', operatorId: 'op-9' } }]),
      listSecretGrants: vi.fn(async () => [paused()]) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    const dlg = await screen.findByRole('dialog');
    expect((await within(dlg).findByTestId('secret-reapprove-default-differs')).textContent).toContain('지금 기본 기기는 다른 기기다.');
  });

  it('더한 기기를 빼서 멈춘 줄은 까닭을 코드가 아니라 말로 보인다', async () => {
    setup({ ...machines, listSecretGrants: vi.fn(async () => [paused({ suspendReason: 'allow_removed', changedFields: [] })]) });
    render(<SecretsSettings />);
    await expand('api-token');
    expect((await screen.findByTestId('secret-grant-paused')).textContent).toContain('멈춤 · 그 기기를 뺌');
  });

  it.each([
    ['이름을 알면 이름으로', 'op-2', 'new-mini'],
    ['이름을 모르면 「다른 기기」로', 'op-9', '다른 기기'],
  ])('서버가 다른 기기로 묶었으면 %s 알리고 「다시 허락함」은 보이지 않는다', async (_label, operatorId, shown) => {
    let done = false;
    setup({ ...machines, listSecretGrants: vi.fn(async () => [done ? paused({ suspendedAt: null, suspendReason: null, operatorId }) : paused()]),
      reapproveSecretGrant: vi.fn(async () => { done = true; return { grantId: 'g1', operatorId }; }) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: '다시 허락' }));
    await waitFor(() => expect(screen.getByTestId('secret-grant-moved').textContent).toContain(`이제 ${shown}에서만 받는다`));
    expect(screen.queryByTestId('secret-grant-reapproved')).toBeNull();
  });

  it('같은 기기로 다시 켜졌으면 기기가 바뀌었다는 말이 없다', async () => {
    let done = false;
    setup({ ...machines, listSecretGrants: vi.fn(async () => [done ? paused({ suspendedAt: null, suspendReason: null }) : paused()]),
      reapproveSecretGrant: vi.fn(async () => { done = true; return { grantId: 'g1', operatorId: 'op-1' }; }) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: '다시 허락' }));
    expect(await screen.findByTestId('secret-grant-reapproved')).toBeTruthy();
    expect(screen.queryByTestId('secret-grant-moved')).toBeNull();
  });

  it('머신을 못 읽으면 「…」에 멈추지 않고 「처음에 준 기기」로 보이고, 못 읽었다고 말한 채 잠가 둔다', async () => {
    const c = setup({ operators: vi.fn(async () => { throw new Error('offline'); }), listAgents: vi.fn(async () => []),
      listSecretGrants: vi.fn(async () => [paused()]) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    const dlg = await screen.findByRole('dialog');
    await waitFor(() => expect(within(dlg).getByTestId('secret-reapprove-scope').textContent).toBe('모든 채널 · 처음에 준 기기에서만'));
    expect(within(dlg).getByText('지금 상태를 읽지 못했다. 이 창을 닫고 다시 연다.')).toBeTruthy();
    const ok = within(dlg).getByTestId('confirm-ok') as HTMLButtonElement;
    expect(ok.disabled).toBe(true);
    fireEvent.click(ok);
    expect(c.reapproveSecretGrant).not.toHaveBeenCalled();
  });

  it('허락의 기기가 목록에 없으면 이름을 볼 수 없다고 말하고 잠근다', async () => {
    const c = setup({ ...machines, listSecretGrants: vi.fn(async () => [paused({ operatorId: 'op-9' })]) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    const dlg = await screen.findByRole('dialog');
    await waitFor(() => expect(within(dlg).getByTestId('secret-reapprove-scope').textContent).toBe('모든 채널 · 이름을 볼 수 없는 기기에서만'));
    expect(within(dlg).getByText(/처음에 준 기기가 내 목록에 없어 다시 허락할 수 없다/)).toBeTruthy();
    const ok = within(dlg).getByTestId('confirm-ok') as HTMLButtonElement;
    expect(ok.disabled).toBe(true);
    fireEvent.click(ok);
    expect(c.reapproveSecretGrant).not.toHaveBeenCalled();
  });

  it('허락의 기기에서 돌지 않는다는 거절은 거두고 다시 주라고 말한다', async () => {
    setup({ ...machines, listSecretGrants: vi.fn(async () => [paused()]),
      reapproveSecretGrant: vi.fn(async () => { throw new ApiError(409, 'operator_not_allowed', 'x'); }) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    await waitFor(() => expect((screen.getByTestId('confirm-ok') as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByTestId('confirm-ok'));
    expect(await screen.findByText(/이 비밀을 받은 기기에서 돌지 않는다/)).toBeTruthy();
  });

  /** 처음에는 old-mbp 가 보이고, 누르면 409 뒤 새 목록이 온다. 두 번째 머신 읽기는 시험이 끝낸다. */
  async function changedWhileOpen() {
    const LATER = '2026-10-23T12:30:00.000Z';
    let give: (operatorId: string) => void = () => undefined;
    let giveOps: () => void = () => undefined;
    let fail: () => void = () => undefined;
    const agentOn = (operatorId: string) => [{ id: 'agent-1', assignment: { agentId: 'agent-1', operatorId } }];
    const listAgents = vi.fn().mockResolvedValueOnce(agentOn('op-1'))
      .mockImplementationOnce(() => new Promise((res) => { give = (id) => res(agentOn(id)); }));
    const ops = await machines.operators();
    const operators = vi.fn().mockResolvedValueOnce(ops)
      .mockImplementationOnce(() => new Promise((res, rej) => { giveOps = () => res(ops); fail = () => rej(new Error('offline')); }));
    const c = setup({ ...machines, operators, listAgents,
      listSecretGrants: vi.fn().mockResolvedValueOnce([paused()]).mockResolvedValue([paused({ lastChangedAt: LATER })]),
      reapproveSecretGrant: vi.fn().mockRejectedValueOnce(new ApiError(409, 'changed_since', 'x')).mockResolvedValue({ grantId: 'g1', operatorId: 'op-2' }) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    const ok = () => screen.getByTestId('confirm-ok') as HTMLButtonElement;
    const scope = () => screen.getByTestId('secret-reapprove-scope').textContent;
    await waitFor(() => expect(scope()).toBe('모든 채널 · old-mbp에서만'));
    expect(ok().disabled).toBe(false);
    fireEvent.click(ok());
    await screen.findByTestId('secret-reapprove-again');
    await waitFor(() => expect(listAgents).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(screen.getByRole('button', { name: '취소' })).toHaveProperty('disabled', false));
    return { c, ok, scope, LATER, give: (id: string) => { giveOps(); give(id); }, fail: () => { fail(); give('op-2'); } };
  }

  it('또 바뀐 뒤에는 머신을 다시 읽는다 — 읽는 동안 이름을 비우고 잠그며, 읽은 머신을 보인 뒤에 풀린다', async () => {
    const { c, ok, scope, LATER, give } = await changedWhileOpen();
    expect(scope()).toBe('모든 채널 · …에서만');
    expect(ok().disabled).toBe(true);
    fireEvent.click(ok());
    expect(c.reapproveSecretGrant).toHaveBeenCalledTimes(1);
    give('op-2');
    await waitFor(() => expect(ok().disabled).toBe(false));
    expect(scope()).toBe('모든 채널 · old-mbp에서만');
    fireEvent.click(ok());
    await waitFor(() => expect(c.reapproveSecretGrant).toHaveBeenLastCalledWith('id-api-token', 'g1', LATER));
  });

  it('또 바뀐 뒤 머신을 못 읽으면 앞서 읽은 이름을 보이지 않고 잠근 채로 둔다', async () => {
    const { c, ok, scope, fail } = await changedWhileOpen();
    fail();
    expect(await screen.findByText('지금 상태를 읽지 못했다. 이 창을 닫고 다시 연다.')).toBeTruthy();
    expect(scope()).toBe('모든 채널 · 처음에 준 기기에서만');
    expect(ok().disabled).toBe(true);
    fireEvent.click(ok());
    expect(c.reapproveSecretGrant).toHaveBeenCalledTimes(1);
  });

  it('바뀐 칸 기록이 없는 옛 줄은 「에이전트 설정이 바뀜」·「기록 없음」으로 보이고 null 을 보낸다(n3)', async () => {
    const c = setup({ ...machines, listSecretGrants: vi.fn(async () => [paused({ changedFields: [], lastChangedAt: null, operatorId: null })]), reapproveSecretGrant: vi.fn(async () => ({ grantId: 'g1', operatorId: null })) });
    render(<SecretsSettings />);
    await expand('api-token');
    expect((await screen.findByTestId('secret-grant-paused')).textContent).toContain('멈춤 · 에이전트 설정이 바뀜');
    fireEvent.click(screen.getByTestId('secret-grant-reapprove-alpha'));
    const dlg = await screen.findByRole('dialog');
    expect(within(dlg).getByTestId('secret-reapprove-norecord').textContent).toMatch(/^바뀐 내용의 기록이 없다/);
    expect(within(dlg).getByTestId('secret-reapprove-scope').textContent).toBe('모든 채널 · 어느 실행 기기든');
    fireEvent.click(within(dlg).getByRole('button', { name: '다시 허락' }));
    await waitFor(() => expect(c.reapproveSecretGrant).toHaveBeenCalledWith('id-api-token', 'g1', null));
  });

  it('셋 이상 바뀌었으면 「지시문 외 2개가 바뀜」', async () => {
    setup({ ...machines, listSecretGrants: vi.fn(async () => [paused({ changedFields: ['instructions', 'harness', 'mcpServers'] })]) });
    render(<SecretsSettings />);
    await expand('api-token');
    expect((await screen.findByTestId('secret-grant-paused')).textContent).toContain('멈춤 · 지시문 외 2개가 바뀜');
  });

  it('창을 연 사이 또 바뀌면(409 changed_since) 목록을 다시 읽고 새 내용으로 창을 다시 띄운다', async () => {
    const LATER = '2026-10-23T12:30:00.000Z';
    const list = vi.fn()
      .mockResolvedValueOnce([paused()])
      .mockResolvedValue([paused({ changedFields: ['harness', 'instructions', 'workingDir'], lastChangedAt: LATER })]);
    const reapproveSecretGrant = vi.fn()
      .mockRejectedValueOnce(new ApiError(409, 'changed_since', 'x'))
      .mockResolvedValue({ grantId: 'g1', operatorId: 'op-1' });
    const c = setup({ ...machines, listSecretGrants: list, reapproveSecretGrant });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    await waitFor(() => expect((screen.getByTestId('confirm-ok') as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByTestId('confirm-ok'));
    const again = await screen.findByTestId('secret-reapprove-again');
    expect(again.textContent).toMatch(/또 바뀌었다/);
    const dlg = screen.getByRole('dialog');
    expect(within(dlg).getByTestId('secret-reapprove-fields').textContent).toBe('AI 종류지시문작업 폴더');
    await waitFor(() => expect((screen.getByTestId('confirm-ok') as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(within(dlg).getByRole('button', { name: '다시 허락' }));
    await waitFor(() => expect(c.reapproveSecretGrant).toHaveBeenLastCalledWith('id-api-token', 'g1', LATER));
  });

  it('막히면(not_assigned) 창 안에 사람 말로 보이고 창은 닫지 않는다', async () => {
    setup({ ...machines, listSecretGrants: vi.fn(async () => [paused()]), reapproveSecretGrant: vi.fn(async () => { throw new ApiError(409, 'not_assigned', 'x'); }) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    const dlg = await screen.findByRole('dialog');
    await waitFor(() => expect((within(dlg).getByTestId('confirm-ok') as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(within(dlg).getByRole('button', { name: '다시 허락' }));
    expect(await within(dlg).findByText(/alpha 는 정해진 실행 기기가 없다/)).toBeTruthy();
  });

  it('기본 기기에서 돌지 않는 에이전트에게 주면(operator_not_allowed) 다음에 할 일을 말한다', async () => {
    setup({ putSecretGrant: vi.fn(async () => { throw new ApiError(409, 'operator_not_allowed', 'that operator cannot run this agent'); }) });
    render(<SecretsSettings />);
    await expand('api-token');
    await screen.findByTestId('secret-grant-alpha');
    pickAgent('gamma');
    fireEvent.click(screen.getByRole('button', { name: '주기' }));
    expect(await screen.findByText(/지금 실행 기기에서 돌지 않는다.*「쓰는 차례」/)).toBeTruthy();
    expect(document.body.textContent).not.toContain('that operator');
  });

  it('사용 중지한 에이전트라 거절되면 「쓰는 차례」가 아니라 [다시 쓰기]를 말한다', async () => {
    setup({ putSecretGrant: vi.fn(async () => { throw new ApiError(409, 'operator_not_allowed', 'x'); }) });
    useActiveStore.getState().set({ accounts: { ...useActiveStore.getState().accounts, 'agent-3': acc('agent-3', 'gamma', 'agent', false, { ownerAccountId: ME, disabled: true }) } });
    render(<SecretsSettings />);
    await expand('api-token');
    await screen.findByTestId('secret-grant-alpha');
    pickAgent('gamma');
    fireEvent.click(screen.getByRole('button', { name: '주기' }));
    expect((await screen.findByTestId('secret-grants-error')).textContent).toBe('사용 중지한 에이전트라 주지 못했다. 에이전트 설정에서 [다시 쓰기]를 누른 뒤 준다.');
  });

  it('비밀을 준 기기에서 돌지 않으면(operator_not_allowed) 거두고 다시 주라고 말한다', async () => {
    setup({ ...machines, listSecretGrants: vi.fn(async () => [paused()]), reapproveSecretGrant: vi.fn(async () => { throw new ApiError(409, 'operator_not_allowed', 'x'); }) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    const dlg = await screen.findByRole('dialog');
    fireEvent.click(within(dlg).getByRole('button', { name: '다시 허락' }));
    expect(await within(dlg).findByText(/이 비밀을 받은 기기에서 돌지 않는다/)).toBeTruthy();
  });

  it('그 기기의 로그인이 풀려 거절되면(device_signed_out) 다시 로그인하라고 말한다', async () => {
    setup({ ...machines, listSecretGrants: vi.fn(async () => [paused()]), reapproveSecretGrant: vi.fn(async () => { throw new ApiError(409, 'device_signed_out', 'x'); }) });
    render(<SecretsSettings />);
    await expand('api-token');
    fireEvent.click(await screen.findByTestId('secret-grant-reapprove-alpha'));
    const dlg = await screen.findByRole('dialog');
    await waitFor(() => expect((within(dlg).getByRole('button', { name: '다시 허락' }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(within(dlg).getByRole('button', { name: '다시 허락' }));
    expect((await within(dlg).findByText(/로그인이 풀려 있다/)).textContent).not.toContain('거두기');
  });

  it('lastChangedAt 을 싣지 않는 옛 서버에는 [다시 허락] 이 없다', async () => {
    const old = paused(); delete (old as Record<string, unknown>).lastChangedAt;
    setup({ listSecretGrants: vi.fn(async () => [old]) });
    render(<SecretsSettings />);
    await expand('api-token');
    await screen.findByTestId('secret-grant-paused');
    expect(screen.queryByTestId('secret-grant-reapprove-alpha')).toBeNull();
  });

  it('꺼진 에이전트는 버튼을 끄고 켠 뒤 다시 허락하라고 안내한다', async () => {
    useActiveStore.getState().set({ accounts: { ...useActiveStore.getState().accounts, 'agent-1': acc('agent-1', 'alpha', 'agent', false, { ownerAccountId: ME, disabled: true }) } });
    setup({ listSecretGrants: vi.fn(async () => [paused({ suspendReason: 'agent_disabled', changedFields: [] })]) });
    render(<SecretsSettings />);
    await expand('api-token');
    expect((await screen.findByTestId('secret-grant-reapprove-alpha') as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId('secret-grant-off-hint').textContent).toMatch(/에이전트를 켠 뒤 다시 허락할 수 있다/);
  });
  describe('만료 바꾸기', () => {
    it('만료 없는 비밀은 「없음」에서 시작하고, 그대로면 저장이 꺼져 있다 — 90일을 고르면 그 날짜로 PATCH', async () => {
      const c = setup();
      render(<SecretsSettings />);
      await menu('api-token', '만료 바꾸기');
      const form = await screen.findByTestId('secret-expiry-form');
      const save = within(form).getByRole('button', { name: '저장' }) as HTMLButtonElement;
      expect(save.disabled).toBe(true);
      expect(form.textContent).toContain('30·90일은 오늘부터 센다');
      fireEvent.click(within(form).getByRole('radio', { name: '90일' }));
      expect(save.disabled).toBe(false);
      const before = Date.now();
      fireEvent.click(save);
      await waitFor(() => expect(c.patchSecret).toHaveBeenCalledTimes(1));
      const [id, body] = c.patchSecret.mock.calls[0] as unknown as [string, { expiresAt: string }];
      expect(id).toBe('id-api-token');
      expect(Object.keys(body)).toEqual(['expiresAt']);
      const days = (Date.parse(body.expiresAt) - before) / 86_400_000;
      expect(days).toBeGreaterThan(89.9);
      expect(days).toBeLessThan(90.1);
      await waitFor(() => expect(screen.queryByTestId('secret-expiry-form')).toBeNull());
    });

    it('만료가 있으면 그 날짜에서 시작하고, 「없음」을 고르면 null 로 PATCH', async () => {
      const c = setup({}, [secret('api-token', { expiresAt: '2099-01-13T14:59:59Z' })]);
      render(<SecretsSettings />);
      await menu('api-token', '만료 바꾸기');
      const form = await screen.findByTestId('secret-expiry-form');
      const input = within(form).getByTestId('secret-expiry-date') as HTMLInputElement;
      expect(input.value).toMatch(/^2099-01-1[34]$/);
      const save = within(form).getByRole('button', { name: '저장' }) as HTMLButtonElement;
      expect(save.disabled).toBe(true);
      fireEvent.change(input, { target: { value: '2099-06-30' } });
      expect(save.disabled).toBe(false);
      fireEvent.click(within(form).getByRole('radio', { name: '없음' }));
      fireEvent.click(save);
      await waitFor(() => expect(c.patchSecret).toHaveBeenCalledWith('id-api-token', { expiresAt: null }));
    });

    it('이미 만료됐으면 날짜 칸이 비어 있고 다시 받는다는 안내를 보인다 — 지난 날짜는 저장 못 한다', async () => {
      setup({}, [secret('api-token', { expiresAt: '2020-01-01T00:00:00Z' })]);
      render(<SecretsSettings />);
      await menu('api-token', '만료 바꾸기');
      const form = await screen.findByTestId('secret-expiry-form');
      expect(form.textContent).toContain('만료된 비밀이다');
      const input = within(form).getByTestId('secret-expiry-date') as HTMLInputElement;
      expect(input.value).toBe('');
      const save = within(form).getByRole('button', { name: '저장' }) as HTMLButtonElement;
      expect(save.disabled).toBe(true);
      fireEvent.change(input, { target: { value: '2020-02-01' } });
      expect(save.disabled).toBe(true);
    });

    it('서버가 거절하면 창을 닫지 않고 사람 말로 보인다', async () => {
      setup({ patchSecret: vi.fn(async () => { throw new ApiError(404, 'not_found', 'no such secret'); }) });
      render(<SecretsSettings />);
      await menu('api-token', '만료 바꾸기');
      const form = await screen.findByTestId('secret-expiry-form');
      fireEvent.click(within(form).getByRole('radio', { name: '30일' }));
      fireEvent.click(within(form).getByRole('button', { name: '저장' }));
      await waitFor(() => expect(screen.getByTestId('secret-expiry-form')).toBeTruthy());
      expect((await screen.findByTestId('secrets-error')).textContent).not.toBe('');
    });
  });

  describe('AI 연결이 쓰는 키 — 여기서는 보고 지우기만', () => {
    const entered = (over: Partial<SecretView> = {}) => secret('exec-key-1', { execEntered: true, grantCount: 1, ...over });
    const row = (over: Record<string, unknown> = {}) => ({ id: 'c1', name: 'API key · api.anthropic.com · 1a2b3c4d', baseUrl: 'https://api.anthropic.com', provider: 'anthropic', harnesses: ['claude-code'], kept: true, secretId: 'id-exec-key-1', agentIds: ['agent-1', 'agent-3'], ...over });
    const api = (rows: unknown = [row()]) => ({ execKeys: vi.fn(async () => rows), deleteExecKey: vi.fn(async () => undefined) });

    it('따로 묶어 그 화면과 같은 이름·쓰는 에이전트를 적고, 값 보기·⋯ 없이 [AI 연결 열기]를 둔다', async () => {
      const open = vi.fn();
      setup({ api: api() }, [entered(), secret('api-token')]);
      render(<SecretsSettings onOpenSection={open} />);
      const group = await screen.findByTestId('secret-keys');
      expect(group.textContent).toContain('Anthropic API 키');
      expect(within(group).getByTestId('secret-users-exec-key-1').textContent).toBe('쓰는 에이전트: alpha, gamma');
      expect(screen.queryByTestId('secret-more-exec-key-1')).toBeNull();
      expect(within(group).queryByRole('button', { name: /값 보기|내려받기/ })).toBeNull();
      expect(within(screen.getByTestId('secrets-list')).queryByTestId('secret-exec-key-1')).toBeNull();
      fireEvent.click(within(group).getByRole('button', { name: /AI 연결 열기/ }));
      expect(open).toHaveBeenCalledWith('claude-accounts');
    });

    it('같은 서비스의 키가 둘이면 이름표로 갈라 적는다', async () => {
      setup({ api: api([row(), row({ id: 'c2', name: 'API key · api.anthropic.com · 9f8e7d6c', secretId: 'id-exec-key-2', agentIds: [] })]) },
        [entered(), { ...entered(), id: 'id-exec-key-2', name: 'exec-key-2' }]);
      render(<SecretsSettings />);
      expect((await screen.findByTestId('secret-exec-key-1')).textContent).toContain('Anthropic API 키 · 1a2b3c4d');
      expect(screen.getByTestId('secret-exec-key-2').textContent).toContain('Anthropic API 키 · 9f8e7d6c');
    });

    it('지우기는 누가 못 쓰게 되는지 말하고, 키 줄까지 지우는 길로 간다', async () => {
      const a = api();
      const c = setup({ api: a }, [entered()]);
      render(<SecretsSettings />);
      fireEvent.click(await screen.findByRole('button', { name: 'Anthropic API 키 지우기' }));
      const dialog = await screen.findByRole('dialog');
      expect(dialog.textContent).toContain('alpha, gamma — 이 키로 더 일하지 못한다');
      expect(a.deleteExecKey).not.toHaveBeenCalled();
      fireEvent.click(within(dialog).getByRole('button', { name: '지우기' }));
      await waitFor(() => expect(a.deleteExecKey).toHaveBeenCalledWith('c1'));
      expect(c.deleteSecret).not.toHaveBeenCalled();
    });

    it('한곳에서 다루는 길이 없는 서버: 비밀 이름과 받은 에이전트를 적고 에이전트 설정으로 보낸다', async () => {
      const onOpenAgent = vi.fn();
      const c = setup({ api: api(null) }, [entered()]);
      render(<SecretsSettings onOpenAgent={onOpenAgent} onOpenSection={vi.fn()} />);
      await screen.findByText('쓰는 에이전트: alpha');
      expect(screen.queryByRole('button', { name: /AI 연결 열기/ })).toBeNull();
      fireEvent.click(screen.getByRole('button', { name: /에이전트 설정 열기/ }));
      expect(onOpenAgent).toHaveBeenCalledWith('agent-1#run');
      fireEvent.click(screen.getByRole('button', { name: 'exec-key-1 지우기' }));
      fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: '지우기' }));
      await waitFor(() => expect(c.deleteSecret).toHaveBeenCalledWith('id-exec-key-1'));
    });

    it('쓰는 에이전트를 읽는 동안 「없음」이라고 하지 않는다', async () => {
      setup({ api: api(null), listSecretGrants: vi.fn(() => new Promise(() => {})) }, [entered()]);
      render(<SecretsSettings />);
      expect((await screen.findByTestId('secret-users-exec-key-1')).textContent).toBe('쓰는 에이전트를 읽는 중…');
    });

    it('키 목록을 못 읽어도 비밀 목록은 선다', async () => {
      setup({ api: { execKeys: vi.fn(async () => { throw new Error('down'); }) }, listSecretGrants: vi.fn(async () => { throw new Error('down'); }) }, [entered(), secret('api-token')]);
      render(<SecretsSettings />);
      const line = await screen.findByTestId('secret-exec-key-1');
      // 못 읽은 것을 「없다」고 적지 않는다.
      await waitFor(() => expect(line.textContent).toContain('쓰는 에이전트를 확인하지 못했다'));
      expect(screen.getByTestId('secret-api-token')).toBeTruthy();
    });

    it('키 목록 읽기가 실패한 동안에는 지울 수 없고, 다시 읽으면 연결까지 함께 지운다', async () => {
      const keys = { ...api(), execKeys: vi.fn(async (): Promise<unknown> => { throw new ApiError(500, 'internal', 'internal error'); }) };
      const c = setup({ api: keys }, [entered(), secret('api-token')]);
      render(<SecretsSettings />);
      const failed = await screen.findByTestId('secret-keys-error');
      const del = () => within(screen.getByTestId('secret-exec-key-1')).getByRole('button', { name: /지우기/ }) as HTMLButtonElement;
      expect(del().disabled).toBe(true);
      keys.execKeys.mockImplementation(async () => [row()]);
      fireEvent.click(within(failed).getByRole('button'));
      await waitFor(() => expect(screen.queryByTestId('secret-keys-error')).toBeNull());
      expect(del().disabled).toBe(false);
      fireEvent.click(del());
      fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: '지우기' }));
      await waitFor(() => expect(keys.deleteExecKey).toHaveBeenCalledWith('c1'));
      expect(c.deleteSecret).not.toHaveBeenCalled();
    });

    it('남의 키는 원래 연결을 찾을 수 없으므로 읽기 실패와 상관없이 전처럼 지운다', async () => {
      setup({ api: { execKeys: vi.fn(async () => { throw new Error('down'); }) } }, [entered({ ownerAccountId: 'other-1' })]);
      render(<SecretsSettings />);
      expect((within(await screen.findByTestId('secret-exec-key-1')).getByRole('button', { name: /지우기/ }) as HTMLButtonElement).disabled).toBe(false);
    });
  });
});

describe('거르기와 찾기', () => {
  const PAST = '2026-01-01T00:00:00Z';
  const rows = () => [
    secret('a-plain', { grantCount: 1, description: 'CRM' }), secret('b-old', { grantCount: 1, expiresAt: PAST }),
    secret('c-agent', { grantCount: 1, valueSetByAgentId: 'agent-1' }), secret('d-free'),
    secret('e-conn', { connections: [{ credentialId: 'x', name: null, baseUrl: 'https://api.openai.com', provider: 'openai' }] }),
  ];
  const names = () => [...screen.getByTestId('secrets-list').children].map((el) => el.getAttribute('data-testid'));

  it('만료된 것이 맨 위에 서고, 묶음마다 수를 적으며, AI 연결이 쓰는 비밀은 「받는 에이전트 없음」이 아니다', async () => {
    setup({}, rows());
    render(<SecretsSettings />);
    await screen.findByTestId('secrets-list');
    expect(names()).toEqual(['secret-b-old', 'secret-a-plain', 'secret-c-agent', 'secret-d-free', 'secret-e-conn']);
    expect(screen.getByTestId('secret-filter-all').textContent).toContain('5');
    expect(screen.queryByTestId('secret-filter-keys')).toBeNull();
    fireEvent.click(screen.getByTestId('secret-filter-unused'));
    expect(names()).toEqual(['secret-d-free']);
    fireEvent.click(screen.getByTestId('secret-filter-agent'));
    expect(names()).toEqual(['secret-c-agent']);
    fireEvent.click(screen.getByTestId('secret-filter-all'));
    expect(screen.getByTestId('secret-used-e-conn').textContent).toBe('AI 연결이 쓴다');
    await menu('e-conn', '지우기…');
    expect(screen.getByRole('dialog').textContent).toContain('OpenAI API 키');
  });

  it('거르던 묶음의 마지막 하나를 지우면 전체로 돌아간다', async () => {
    setup({}, rows());
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByTestId('secret-filter-unused'));
    await menu('d-free', '지우기…');
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '지우기' }));
    await waitFor(() => expect(names()).toHaveLength(4));
    expect(screen.getByTestId('secret-filter-all').getAttribute('aria-pressed')).toBe('true');
  });

  it('이름·설명으로 찾고, 없으면 없다고 말한다', async () => {
    setup({}, rows());
    render(<SecretsSettings />);
    fireEvent.change(await screen.findByTestId('secrets-find'), { target: { value: 'crm' } });
    expect(names()).toEqual(['secret-a-plain']);
    fireEvent.change(screen.getByTestId('secrets-find'), { target: { value: 'zzz' } });
    expect(screen.getByTestId('secrets-no-match')).toBeTruthy();
  });

  it('스무 개까지 보이고 [n개 더 보기]로 편다 — 접힌 비밀을 가리켜 열면 펼쳐서 보인다', async () => {
    const many = Array.from({ length: 23 }, (_, i) => secret(`s-${String(i).padStart(2, '0')}`));
    setup({}, many);
    const view = render(<SecretsSettings />);
    await screen.findByTestId('secrets-list');
    expect(names()).toHaveLength(20);
    fireEvent.click(screen.getByText('3개 더 보기'));
    expect(names()).toHaveLength(23);
    view.unmount();
    render(<SecretsSettings targetId="id-s-22" />);
    await waitFor(() => expect(screen.getByTestId('secret-s-22').getAttribute('data-flash')).toBe('true'));
  });

  const add = async (name: string) => {
    fireEvent.click(await screen.findByRole('button', { name: '+ 비밀 넣기' }));
    const form = screen.getByTestId('secret-create');
    fireEvent.change(within(form).getAllByRole('textbox')[0]!, { target: { value: name } });
    fireEvent.change(within(form).getByLabelText('값'), { target: { value: 'v' } });
    fireEvent.click(within(form).getByRole('button', { name: '넣기' }));
  };
  /** 새 줄이 보이고, 강조되고, 포커스가 그 줄에 있다. */
  const landed = async (name: string) => {
    await waitFor(() => expect(screen.getByTestId(`secret-${name}`).getAttribute('data-flash')).toBe('true'));
    expect(screen.queryByTestId('secret-create')).toBeNull();
    // 강조는 렌더에서, 포커스는 그 뒤의 effect 에서 옮겨진다 — 강조가 보인 순간에는 아직 아닐 수 있다.
    await waitFor(() => expect(screen.getByTestId(`secret-${name}`).contains(document.activeElement)).toBe(true));
  };

  it('비밀을 넣으면 접힌 줄·찾기·거르기를 풀고 새 줄을 보여 준다', async () => {
    setup({}, Array.from({ length: 23 }, (_, i) => secret(`s-${String(i).padStart(2, '0')}`, { grantCount: i ? 1 : 0, valueSetByAgentId: i === 1 ? 'agent-1' : null })));
    render(<SecretsSettings />);
    await add('z-folded');
    await landed('z-folded');
    fireEvent.change(screen.getByTestId('secrets-find'), { target: { value: 's-0' } });
    await add('z-found');
    await landed('z-found');
    expect((screen.getByTestId('secrets-find') as HTMLInputElement).value).toBe('');
    fireEvent.click(screen.getByTestId('secret-filter-agent'));
    await add('z-filtered');
    await landed('z-filtered');
    expect(screen.getByTestId('secret-filter-all').getAttribute('aria-pressed')).toBe('true');
  });

  it('넣은 뒤 목록을 못 읽었으면 다시 읽었을 때 새 줄로 간다', async () => {
    const fresh = secret('fresh');
    const listSecrets = vi.fn().mockResolvedValueOnce({ enabled: true, secrets: [secret('a')] }).mockRejectedValueOnce(new Error('down'))
      .mockResolvedValue({ enabled: true, secrets: [secret('a'), fresh] });
    setup({ listSecrets, createSecret: vi.fn(async () => fresh) });
    render(<SecretsSettings />);
    await add('fresh');
    fireEvent.click(within(await screen.findByTestId('secrets-load-error')).getByRole('button', { name: '다시 시도' }));
    await landed('fresh');
  });

  it('목록을 못 읽으면 「없다」고 하지 않고, 다시 시도하면 선다', async () => {
    const listSecrets = vi.fn().mockRejectedValueOnce(new Error('down')).mockResolvedValue({ enabled: true, secrets: [secret('api-token')] });
    setup({ listSecrets });
    render(<SecretsSettings />);
    const box = await screen.findByTestId('secrets-load-error');
    expect(screen.queryByTestId('secrets-none')).toBeNull();
    fireEvent.click(within(box).getByRole('button', { name: '다시 시도' }));
    expect(await screen.findByTestId('secret-api-token')).toBeTruthy();
  });
});

describe('넣기·바꾸기의 결과', () => {
  const openAdd = async () => { fireEvent.click(await screen.findByRole('button', { name: '+ 비밀 넣기' })); return screen.getByTestId('secret-create'); };

  it('적은 것이 있으면 바깥을 눌러도 창이 남고, 비어 있으면 닫힌다', async () => {
    setup();
    render(<SecretsSettings />);
    let form = await openAdd();
    fireEvent.click(screen.getByRole('dialog').parentElement!);
    expect(screen.queryByTestId('secret-create')).toBeNull();
    form = await openAdd();
    fireEvent.change(within(form).getByLabelText('값'), { target: { value: 'v' } });
    fireEvent.click(screen.getByRole('dialog').parentElement!);
    expect(screen.getByTestId('secret-create')).toBeTruthy();
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByTestId('secret-create')).toBeNull();
  });

  it('넣은 뒤 목록만 못 읽었으면 비밀은 넣었다고 말한다', async () => {
    const c = setup();
    render(<SecretsSettings />);
    const form = await openAdd();
    fireEvent.change(within(form).getAllByRole('textbox')[0]!, { target: { value: 'new-one' } });
    fireEvent.change(within(form).getByLabelText('값'), { target: { value: 'v' } });
    c.listSecrets.mockRejectedValueOnce(new Error('down'));
    fireEvent.click(within(form).getByRole('button', { name: '넣기' }));
    await waitFor(() => expect(screen.getByTestId('secrets-load-error').textContent).toContain('비밀은 넣었다'));
  });

  it('값 바꾸기: 실패하면 값을 지웠다고, 되면 바꿨다고 말한다', async () => {
    const c = setup();
    render(<SecretsSettings />);
    await menu('api-token', '값 바꾸기');
    const send = () => {
      const form = screen.getByTestId('secret-replace');
      fireEvent.change(within(form).getByLabelText('값'), { target: { value: 'next' } });
      fireEvent.click(within(form).getByRole('button', { name: '바꾸기' }));
    };
    c.replaceSecretValue.mockRejectedValueOnce(new Error('down'));
    send();
    expect((await screen.findByTestId('secrets-error')).textContent).toContain('값은 화면에서 지웠으니');
    await waitFor(() => expect((within(screen.getByTestId('secret-replace')).getByLabelText('값') as HTMLInputElement).disabled).toBe(false));
    send();
    expect((await screen.findByTestId('secrets-toast')).textContent).toBe('api-token 값을 바꿨다');
  });

  it('누른 것이 사라져도 키보드 포커스가 남는다 — 바꾸기·만료·지우기·다시 시도', async () => {
    const listSecrets = vi.fn().mockRejectedValueOnce(new Error('down')).mockResolvedValue({ enabled: true, secrets: [secret('api-token')] });
    setup({ listSecrets });
    render(<SecretsSettings />);
    fireEvent.click(within(await screen.findByTestId('secrets-load-error')).getByRole('button', { name: '다시 시도' }));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId('secrets')));
    const more = () => screen.getByTestId('secret-more-api-token');
    await menu('api-token', '값 바꾸기');
    const value = within(screen.getByTestId('secret-replace')).getByLabelText('값');
    expect(document.activeElement).toBe(value);
    fireEvent.change(value, { target: { value: 'next' } });
    fireEvent.click(within(screen.getByTestId('secret-replace')).getByRole('button', { name: '바꾸기' }));
    await waitFor(() => expect(document.activeElement).toBe(more()));
    await menu('api-token', '만료 바꾸기');
    expect(screen.getByTestId('secret-expiry-form').contains(document.activeElement)).toBe(true);
    fireEvent.click(within(screen.getByTestId('secret-expiry-form')).getByRole('button', { name: '취소' }));
    expect(document.activeElement).toBe(more());
    listSecrets.mockResolvedValue({ enabled: true, secrets: [] });
    await menu('api-token', '지우기…');
    fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: '지우기' }));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId('secrets')));
  });

  it('고친 뒤 줄이 거르기에서 빠지면 포커스를 목록으로 옮긴다', async () => {
    const PAST = '2026-01-01T00:00:00Z';
    const listSecrets = vi.fn().mockResolvedValue({ enabled: true, secrets: [secret('old', { expiresAt: PAST }), secret('older', { expiresAt: PAST })] });
    setup({ listSecrets });
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByTestId('secret-filter-expired'));
    await menu('old', '만료 바꾸기');
    listSecrets.mockResolvedValue({ enabled: true, secrets: [secret('old'), secret('older', { expiresAt: PAST })] });
    const form = screen.getByTestId('secret-expiry-form');
    fireEvent.click(within(form).getByRole('radio', { name: '90일' }));
    fireEvent.click(within(form).getByRole('button', { name: '저장' }));
    await waitFor(() => expect(screen.queryByTestId('secret-old')).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId('secrets')));
  });

  it('표시 이름이 겹치는 에이전트는 @handle 로 갈라 적는다', async () => {
    const accounts = useActiveStore.getState().accounts;
    useActiveStore.getState().set({ accounts: { ...accounts, 'agent-1': { ...accounts['agent-1']!, displayName: 'Bot' }, 'agent-3': { ...accounts['agent-3']!, displayName: 'Bot' } } });
    setup();
    render(<SecretsSettings />);
    await expand('api-token');
    expect((await screen.findByTestId('secret-grant-alpha')).textContent).toContain('Bot (@alpha)');
  });
});
