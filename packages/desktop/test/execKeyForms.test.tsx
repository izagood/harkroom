// RT3 — 실행 줄 「API 키 한 칸 넣기」·「설정 고치기」·키 줄 빼기 확인(시안 부록 K v3).
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { AgentExecCredentials } from '../src/components/settings/AgentExecCredentials';
import { AddExecKeyForm, keyTail, providersFor, customUrlOk } from '../src/components/settings/ExecKeyForms';
import { ApiError, type ExecCredentialRow, type SecretView } from '../src/lib/api';
import { fakeApi } from './helpers/fakeApi';

const cred = (id: string, kind: ExecCredentialRow['kind'], over: Partial<ExecCredentialRow> = {}): ExecCredentialRow => ({
  id, name: id, kind, harnesses: kind === 'local' ? [] : ['claude-code'], keyLinkId: null, operatorId: null, poolName: null, usable: true, ...over,
});
const LOCAL = cred('local-1', 'local', { name: 'local', position: 0, isDefault: true });
const ENTERED = cred('k1', 'key', { name: 'API key · Anthropic', keyLinkId: 'l1', position: 1 });
const LEGACY = cred('k2', 'key', { name: 'gateway', keyLinkId: 'l2', position: 2 });
const secret = (id: string, name: string, execEntered: boolean): SecretView => ({
  id, name, kind: 'text', filename: null, description: '', ownerAccountId: 'u1', expiresAt: null,
  createdAt: '2026-12-01T00:00:00Z', updatedAt: '2026-12-01T00:00:00Z', version: 1, sizeBytes: 10, grantCount: 1, execEntered,
});
const KEY = 'sk-test-0000000000000000a1f3';

function setup(over: Record<string, unknown> = {}, allowed: ExecCredentialRow[] = [LOCAL, ENTERED, LEGACY], harness = 'claude-code', admin = true) {
  const api = fakeApi({
    execCredentials: vi.fn(async () => allowed),
    agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: allowed })),
    execKeyLinks: vi.fn(async () => [{ id: 'l1', name: 'a', secretId: 's1' }, { id: 'l2', name: 'b', secretId: 's2' }]),
    listSecrets: vi.fn(async () => ({ enabled: true, secrets: [secret('s1', 'agent API key', true), secret('s2', 'gateway-key', false)] })),
    ...over,
  } as never);
  setController(new Controller(api));
  const devices = { assignedOperatorId: null, operators: null, isAdmin: admin, myId: undefined };
  render(<AgentExecCredentials agentId="a1" harness={harness} canEdit devices={devices} />);
  return api;
}

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => {
  usePrefsStore.getState().setLocale('system');
  cleanup();
  setController(null as unknown as Controller);
});

describe('키 한 칸 넣기(K1)', () => {
  it('공급자는 하네스에 맞는 것만, 끝 4자리는 긴 값에서만 보인다', () => {
    expect(providersFor('claude-code').map((p) => p.id)).toEqual(['anthropic']);
    expect(providersFor('codex').map((p) => p.id)).toEqual(['openai']);
    expect(providersFor('gemini')).toEqual([]);
    expect(keyTail(KEY)).toBe('a1f3');
    expect(keyTail('short')).toBe('');
  });

  it('H7 — 줄 하네스 서버면 모든 공급자를 보이고, 돌 하네스를 골라 함께 보낸다', async () => {
    const api = fakeApi({ enterAgentExecKey: vi.fn(async () => ({ id: 'new' })) });
    setController(new Controller(api));
    const done = vi.fn();
    render(<AddExecKeyForm agentId="a1" harness="claude-code" anyHarness lineNumber={2} unset={false} onDone={done} />);
    const provider = screen.getByLabelText('공급자') as HTMLSelectElement;
    expect(Array.from(provider.options).map((o) => o.value)).toEqual(['anthropic', 'openai']);
    // Anthropic 이면 에이전트 하네스(claude-code)가 기본이다.
    expect((screen.getByTestId('exec-key-run-harness') as HTMLSelectElement).value).toBe('claude-code');
    // 에이전트 하네스와 같으면 「하네스가 더해진다」 경고는 없다(designer #3050 n4).
    expect(screen.queryByTestId('exec-key-run-harness-new')).toBeNull();
    fireEvent.change(provider, { target: { value: 'openai' } });
    const run = screen.getByTestId('exec-key-run-harness') as HTMLSelectElement;
    expect(run.value).toBe('codex');
    expect(screen.getByTestId('exec-key-run-harness-new').className).toContain('text-warning');
    fireEvent.change(screen.getByLabelText('키'), { target: { value: KEY } });
    fireEvent.click(screen.getByText('넣기'));
    await waitFor(() => expect(api.enterAgentExecKey).toHaveBeenCalledWith('a1', 'openai', KEY, 'codex', undefined));
  });

  it('공급자·키만 묻고 한 번에 넣는다 — 칸은 가려지고, 넣은 뒤 완료 줄이 서고 목록을 다시 읽는다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    const form = screen.getByTestId('exec-key-add');
    // 공급자가 하나면 고르개가 아니라 글자다. 이름·키 연결·비밀을 묻는 칸은 없다.
    expect(form.querySelector('select')).toBeNull();
    expect(form.textContent).toContain('Anthropic');
    expect(form.querySelectorAll('input')).toHaveLength(1);
    const input = screen.getByLabelText('키') as HTMLInputElement;
    expect(input.type).toBe('password');
    expect(input.autocomplete).toBe('off');
    // 넣으면 설 줄 번호를 미리 말한다(지금 3줄 → 4번).
    expect(screen.getByTestId('exec-key-preview').textContent).toContain('연결 목록의 4번(맨 끝)');
    fireEvent.change(input, { target: { value: `  ${KEY}\n` } });
    expect(screen.getByTestId('exec-key-masked').textContent).toContain('•••• a1f3');
    fireEvent.click(screen.getByText('넣기'));
    await waitFor(() => expect(api.enterAgentExecKey).toHaveBeenCalledWith('a1', 'anthropic', KEY, undefined, undefined));
    expect((await screen.findByTestId('exec-key-note')).textContent).toContain('API 키를 넣었다');
    expect(screen.queryByTestId('exec-key-add')).toBeNull();
    expect((api.agentExecCredentials as ReturnType<typeof vi.fn>).mock.calls.length).toBeGreaterThanOrEqual(2);
    // 값은 화면 어디에도 남지 않는다.
    expect(document.body.innerHTML).not.toContain(KEY);
  });

  it('실패하면 「아무것도 바뀌지 않았다」와 까닭을 적고 칸을 비운다 — 서버 문장·값은 싣지 않는다', async () => {
    const api = setup({ enterAgentExecKey: vi.fn(async () => { throw new ApiError(409, 'too_many_keys', 'this agent already has the maximum'); }) });
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    fireEvent.change(screen.getByLabelText('키'), { target: { value: KEY } });
    fireEvent.click(screen.getByText('넣기'));
    const alert = await screen.findByTestId('exec-key-failed');
    expect(alert.textContent).toBe('넣지 못했다 — 아무것도 바뀌지 않았다 (이 에이전트에 넣을 수 있는 키가 꽉 찼다) — 키를 다시 붙여 넣는다');
    expect((screen.getByLabelText('키') as HTMLInputElement).value).toBe('');
    expect(document.body.innerHTML).not.toContain(KEY);
    expect(api.enterAgentExecKey).toHaveBeenCalledTimes(1);
  });

  it('칸이 열리면 키 칸에 포커스가 가고 칸이 화면 안으로 들어온다 — 여는 단추가 목록 아래(기기 더하기)에 있어도 같다', async () => {
    const scrolled = vi.fn();
    const proto = HTMLElement.prototype as { scrollIntoView?: unknown };
    const before = proto.scrollIntoView;
    proto.scrollIntoView = function (this: HTMLElement, arg: unknown) { scrolled(this.dataset.testid, arg); };
    try {
      setup();
      // 머리의 「+ API 키」와 기기 더하기의 「+ API 키 더하기」는 같은 칸을 연다(같은 상태) — 칸이 설 때 포커스를 잡는다.
      fireEvent.click(await screen.findByTestId('exec-key-add-open'));
      expect(document.activeElement).toBe(screen.getByLabelText('키'));
      expect(scrolled).toHaveBeenCalledWith('exec-key-add', { block: 'nearest' });
      fireEvent.click(screen.getByText('취소'));
      fireEvent.click(screen.getByTestId('exec-key-replace-open-k1'));
      const input = await screen.findByLabelText('새 키');
      await waitFor(() => expect(document.activeElement).toBe(input));
      expect(scrolled).toHaveBeenCalledWith('key-edit-k1', { block: 'nearest' });
    } finally {
      proto.scrollIntoView = before;
    }
  });

  it('칸이 이미 열린 채 여는 단추를 또 누르면(again 이 바뀜) 다시 포커스·스크롤한다', () => {
    const scrolled = vi.fn();
    const proto = HTMLElement.prototype as { scrollIntoView?: unknown };
    const before = proto.scrollIntoView;
    proto.scrollIntoView = function (this: HTMLElement, arg: unknown) { scrolled(this.dataset.testid, arg); };
    try {
      setController(new Controller(fakeApi({} as never)));
      const form = (again: number) => <AddExecKeyForm agentId="a1" harness="claude-code" lineNumber={2} unset={false} again={again} onDone={() => {}} />;
      const { rerender } = render(form(1));
      expect(scrolled).toHaveBeenCalledTimes(1);
      (document.activeElement as HTMLElement).blur();
      // 같은 값으로 다시 그리면 아무 일도 없다 — 타자 중에 포커스를 뺏지 않는다.
      rerender(form(1));
      expect(scrolled).toHaveBeenCalledTimes(1);
      rerender(form(2));
      expect(scrolled).toHaveBeenCalledTimes(2);
      expect(document.activeElement).toBe(screen.getByLabelText('키'));
    } finally {
      proto.scrollIntoView = before;
    }
  });

  it('공급자가 하나면 label 이 아니라 글자다 — 빈 연결을 만들지 않는다', async () => {
    setup();
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    const form = screen.getByTestId('exec-key-add');
    expect(screen.getByTestId('exec-key-provider-only').textContent).toBe('Anthropic');
    expect([...form.querySelectorAll('label')].map((l) => l.getAttribute('for'))).toEqual(['exec-key-value']);
    expect(form.querySelector('#exec-key-provider')).toBeNull();
  });

  it('Esc 는 취소다 — 넣기·바꾸기 칸 모두, 서버는 부르지 않는다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    fireEvent.change(screen.getByLabelText('키'), { target: { value: KEY } });
    fireEvent.keyDown(screen.getByLabelText('키'), { key: 'Escape' });
    expect(screen.queryByTestId('exec-key-add')).toBeNull();
    fireEvent.click(screen.getByTestId('exec-key-replace-open-k1'));
    fireEvent.keyDown(await screen.findByLabelText('새 키'), { key: 'Escape' });
    expect(screen.queryByTestId('key-edit-k1')).toBeNull();
    expect(api.enterAgentExecKey).not.toHaveBeenCalled();
    expect(api.replaceAgentExecKey).not.toHaveBeenCalled();
    expect(document.body.innerHTML).not.toContain(KEY);
  });

  it('넣은 뒤 새 줄을 강조하고 화면 안으로 들인다 — 다른 칸을 열면 강조가 걷힌다', async () => {
    const scrolled = vi.fn();
    const proto = HTMLElement.prototype as { scrollIntoView?: unknown };
    const before = proto.scrollIntoView;
    proto.scrollIntoView = function (this: HTMLElement, arg: unknown) { scrolled(this.dataset.testid, arg); };
    try {
      const rows = [LOCAL, ENTERED];
      const made = cred('k9', 'key', { name: 'API key · Anthropic 2', keyLinkId: 'l9', position: 2 });
      setup({
        execCredentials: vi.fn(async () => [...rows]),
        agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [...rows] })),
        enterAgentExecKey: vi.fn(async () => { rows.push(made); return { id: 'k9' }; }),
      });
      fireEvent.click(await screen.findByTestId('exec-key-add-open'));
      fireEvent.change(screen.getByLabelText('키'), { target: { value: KEY } });
      fireEvent.click(screen.getByText('넣기'));
      const line = await screen.findByTestId('exec-credential-k9');
      expect(line.getAttribute('data-fresh')).toBe('true');
      expect(screen.getByTestId('exec-credential-k1').getAttribute('data-fresh')).toBeNull();
      await waitFor(() => expect(scrolled).toHaveBeenCalledWith('exec-credential-k9', { block: 'nearest' }));
      fireEvent.click(screen.getByTestId('exec-key-replace-open-k1'));
      expect(screen.getByTestId('exec-credential-k9').getAttribute('data-fresh')).toBeNull();
    } finally {
      proto.scrollIntoView = before;
    }
  });

  it('옛 서버(길 없음)면 「서버가 이 기능을 아직 모른다」로 끝난다', async () => {
    setup({ enterAgentExecKey: vi.fn(async () => { throw new ApiError(404, 'not_found', 'not found'); }) });
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    fireEvent.change(screen.getByLabelText('키'), { target: { value: KEY } });
    fireEvent.click(screen.getByText('넣기'));
    expect((await screen.findByTestId('exec-key-failed')).textContent).toContain('서버가 이 기능을 아직 모른다');
  });

  it('하네스에 맞는 공급자가 없으면 넣기 단추 없이 그렇다고 적는다', async () => {
    setup({}, [LOCAL], 'gemini');
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    expect(screen.getByTestId('exec-key-no-provider').textContent).toContain('gemini');
    expect(screen.queryByText('넣기')).toBeNull();
  });

  it('고칠 수 없는 사람에게는 「+ API 키」가 서지 않는다', async () => {
    const api = fakeApi({
      execCredentials: vi.fn(async () => [LOCAL]),
      agentExecCredentials: vi.fn(async () => ({ configured: true, credentials: [LOCAL] })),
    } as never);
    setController(new Controller(api));
    render(<AgentExecCredentials agentId="a1" harness="claude-code" canEdit={false} />);
    await screen.findByTestId('exec-credentials-order');
    expect(screen.queryByTestId('exec-key-add-open')).toBeNull();
  });
});

describe('설정 고치기', () => {
  it('「넣기」로 만든 줄에만 선다 — 설정 길이 없는 서버에서는 같은 줄의 키만 바꾼다', async () => {
    const api = setup();
    await screen.findByTestId('exec-credentials-order');
    expect(screen.queryByTestId('exec-key-replace-open-k2')).toBeNull();
    expect(screen.queryByTestId(`exec-key-replace-open-${LOCAL.id}`)).toBeNull();
    fireEvent.click(screen.getByTestId('exec-key-replace-open-k1'));
    const input = await screen.findByLabelText('새 키');
    fireEvent.change(input, { target: { value: 'has space' } });
    expect((screen.getByTestId('key-edit-save') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(input, { target: { value: KEY } });
    fireEvent.click(screen.getByTestId('key-edit-save'));
    await waitFor(() => expect(api.replaceAgentExecKey).toHaveBeenCalledWith('a1', 'k1', KEY));
    expect((await screen.findByTestId('exec-key-note')).textContent).toContain('다음 턴부터');
    expect(screen.queryByTestId('key-edit-k1')).toBeNull();
    expect(document.body.innerHTML).not.toContain(KEY);
  });

  it('설정 길이 있으면 그 길로 고치고, 거절되면 바뀐 것이 없다고 적는다', async () => {
    const editExecKey = vi.fn(async () => { throw new ApiError(403, 'forbidden', 'forbidden'); });
    const api = setup({ execKeySettings: vi.fn(async () => ({ provider: 'anthropic', custom: false, baseUrl: 'https://api.anthropic.com', model: null, envNames: [] })), editExecKey });
    fireEvent.click(await screen.findByTestId('exec-key-replace-open-k1'));
    fireEvent.change(await screen.findByLabelText('새 키 (선택)'), { target: { value: KEY } });
    fireEvent.click(screen.getByTestId('key-edit-save'));
    expect((await screen.findByTestId('key-edit-failed')).textContent).toContain('바뀐 것은 없다 (내가 넣은 키만');
    expect(editExecKey).toHaveBeenCalledWith('k1', { value: KEY });
    expect(api.replaceAgentExecKey).not.toHaveBeenCalled();
  });

  it('키 연결을 못 읽는 주인(모름)에게도 단추는 선다 — 옛 줄이면 서버가 거절한다', async () => {
    setup({ execKeyLinks: vi.fn(async () => { throw new ApiError(403, 'forbidden', 'forbidden'); }) });
    await screen.findByTestId('exec-credentials-order');
    expect(screen.getByTestId('exec-key-replace-open-k1')).toBeTruthy();
    expect(screen.getByTestId('exec-key-replace-open-k2')).toBeTruthy();
  });
});

describe('키 줄 빼기 확인(K6)', () => {
  it('「넣기」 줄은 「키도 함께 지워진다」를 묻고, 취소하면 아무것도 안 부른다', async () => {
    const api = setup({
      agentExecLines: vi.fn(async () => ({
        configured: true, harness: 'claude-code', deviceGate: true, devices: [],
        lines: [{ id: 'k1', kind: 'key', position: 1, isDefault: false, devices: [], humanPins: 2 }],
      })),
    });
    fireEvent.click(await screen.findByTestId('exec-credential-remove-k1'));
    const dialog = await screen.findByRole('dialog');
    expect(dialog.textContent).toContain('2번 연결(API key · Anthropic)을 뺄까?');
    expect(dialog.textContent).toContain('이 연결의 키도 함께 지워진다');
    expect(dialog.textContent).toContain('사람이 고른 스레드 2개');
    fireEvent.click(screen.getByText('취소'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(api.disallowAgentExecCredential).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('exec-credential-remove-k1'));
    fireEvent.click(await screen.findByText('키와 함께 빼기'));
    await waitFor(() => expect(api.disallowAgentExecCredential).toHaveBeenCalledWith('a1', 'k1'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  });

  it('옛 키 연결 줄은 「비밀은 남는다」를 묻는다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId('exec-credential-remove-k2'));
    const dialog = await screen.findByRole('dialog');
    expect(dialog.textContent).toContain('이 연결의 비밀(gateway-key)은 남는다');
    expect(dialog.textContent).not.toContain('함께 지워진다');
    fireEvent.click(screen.getByText('빼기'));
    await waitFor(() => expect(api.disallowAgentExecCredential).toHaveBeenCalledWith('a1', 'k2'));
  });

  it('로컬·풀 줄은 묻지 않고 목록에서만 뺀다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId(`exec-credential-remove-${LOCAL.id}`));
    await waitFor(() => expect(api.disallowAgentExecCredential).toHaveBeenCalledWith('a1', LOCAL.id));
    expect(screen.queryByRole('dialog')).toBeNull();
  });
});

describe('커스텀 키(직접 주소·모델·추가 env)', () => {
  it('주소는 https 만, 로그인 이름·질의·조각 없이', () => {
    expect(customUrlOk('https://gateway.example.com')).toBe(true);
    expect(customUrlOk('http://gateway.example.com')).toBe(false);
    expect(customUrlOk('nope')).toBe(false);
    for (const tail of ['?a=1', '#x']) expect(customUrlOk(`https://gateway.example.com/${tail}`)).toBe(false);
    expect(customUrlOk('https://user@gateway.example.com')).toBe(false);
  });

  it('claude-code 는 「커스텀」으로 주소·모델·추가 env 를 함께 넣는다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    expect(screen.getByTestId('exec-key-official-hint')).toBeTruthy();
    fireEvent.click(screen.getByTestId('exec-key-mode-custom'));
    expect(screen.getByTestId('exec-key-custom')).toBeTruthy();
    fireEvent.change(screen.getByLabelText('주소'), { target: { value: 'https://gateway.example.com' } });
    fireEvent.change(screen.getByLabelText('모델 (선택)'), { target: { value: ' vendor/m-1 ' } });
    fireEvent.change(screen.getByLabelText('추가 설정 (선택)'), { target: { value: 'MAX_THINKING_TOKENS=16000\nbad line' } });
    fireEvent.change(screen.getByLabelText('키'), { target: { value: KEY } });
    expect(screen.getByTestId('exec-key-env-hint').textContent).toContain('2번째 줄');
    expect((screen.getByText('넣기') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText('추가 설정 (선택)'), { target: { value: 'MAX_THINKING_TOKENS=16000' } });
    fireEvent.click(screen.getByText('넣기'));
    await waitFor(() => expect(api.enterAgentExecKey).toHaveBeenCalledWith('a1', {
      baseUrl: 'https://gateway.example.com', model: 'vendor/m-1', env: { MAX_THINKING_TOKENS: '16000' },
    }, KEY, undefined, undefined));
  });

  it('칸에 넣은 값은 본문 글자색, 안내(placeholder)만 흐리게 — 라벨의 흐린 색을 물려받지 않는다', async () => {
    setup();
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    fireEvent.click(screen.getByTestId('exec-key-mode-custom'));
    for (const label of ['주소', '모델 (선택)', '추가 설정 (선택)', '키']) {
      const cls = screen.getByLabelText(label).className.split(/\s+/);
      expect(cls).toContain('text-fg');
      expect(cls).toContain('placeholder:text-fg-subtle');
    }
  });

  it('받지 않는 추가 설정은 보내지 않고 줄·이름·고칠 곳을 말하며, 키 칸은 그대로 둔다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    fireEvent.click(screen.getByTestId('exec-key-mode-custom'));
    fireEvent.change(screen.getByLabelText('주소'), { target: { value: 'https://gateway.example.com' } });
    fireEvent.change(screen.getByLabelText('키'), { target: { value: KEY } });
    fireEvent.change(screen.getByLabelText('추가 설정 (선택)'), { target: { value: 'CLAUDE_CONFIG_DIR=/x' } });
    expect(screen.getByTestId('exec-key-env-hint').textContent).toMatch(/1번째 줄: CLAUDE_CONFIG_DIR.*하크룸이/);
    fireEvent.submit(screen.getByTestId('exec-key-add'));
    expect(api.enterAgentExecKey).not.toHaveBeenCalled();
    expect((screen.getByLabelText('키') as HTMLInputElement).value).toBe(KEY);
  });

  it('공식과 커스텀을 바꾸면 적어 둔 키를 비우고, 틀린 칸마다 ✗ 로 말한다', async () => {
    setup();
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    fireEvent.change(screen.getByLabelText('키'), { target: { value: KEY } });
    fireEvent.click(screen.getByTestId('exec-key-mode-custom'));
    expect((screen.getByLabelText('키') as HTMLInputElement).value).toBe('');
    fireEvent.change(screen.getByLabelText('주소'), { target: { value: 'http://gateway.example.com' } });
    fireEvent.change(screen.getByLabelText('모델 (선택)'), { target: { value: 'two words' } });
    fireEvent.change(screen.getByLabelText('키'), { target: { value: 'two words' } });
    for (const re of [/https:\/\/ 주소를 넣는다/, /모델은 영문·숫자로/, /키 안에 빈칸/]) expect(screen.getByText(re).textContent).toContain('✗');
  });

  it('커스텀 거절(403)은 관리자 제한으로 말한다', async () => {
    setup({ enterAgentExecKey: vi.fn(async () => { throw new ApiError(403, 'forbidden', 'forbidden'); }) });
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    fireEvent.click(screen.getByTestId('exec-key-mode-custom'));
    fireEvent.change(screen.getByLabelText('주소'), { target: { value: 'https://gateway.example.com' } });
    fireEvent.change(screen.getByLabelText('키'), { target: { value: KEY } });
    fireEvent.click(screen.getByText('넣기'));
    expect((await screen.findByTestId('exec-key-failed')).textContent).toContain('관리자만');
  });

  it('관리자가 아니면 [커스텀]을 막고 까닭을 미리 보인다 — 다 채운 뒤 403 으로 막히지 않게(designer #2941)', async () => {
    setup({}, undefined, 'claude-code', false);
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    const btn = screen.getByTestId('exec-key-mode-custom') as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
    expect(screen.getByTestId('exec-key-custom-locked').textContent).toContain('관리자만');
    fireEvent.click(btn);
    expect(screen.queryByTestId('exec-key-custom')).toBeNull();
  });

  it('고르기 단추는 실행 단추(넣기)와 모양이 다르다 — 눌린 쪽은 aria-pressed 와 테두리 강조', async () => {
    setup();
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    const on = screen.getByTestId('exec-key-mode-official');
    expect(on.getAttribute('aria-pressed')).toBe('true');
    expect(on.className).toContain('bg-state-active-surface');
    expect(on.className).not.toContain(' bg-fg ');
    expect(screen.queryByTestId('exec-key-custom-locked')).toBeNull();
  });

  it('codex 처럼 아직 턴에 붙이지 않는 하네스에는 「커스텀」이 없다', async () => {
    setup({}, [LOCAL], 'codex');
    fireEvent.click(await screen.findByTestId('exec-key-add-open'));
    expect(screen.queryByTestId('exec-key-mode-custom')).toBeNull();
  });
});
