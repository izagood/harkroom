import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup } from '@testing-library/react';
import { ConnectScreen } from '../src/screens/ConnectScreen';
import { joinFieldReason } from '../src/components/JoinWithInviteForm';

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.clear();
});

const LABEL = {
  invite: 'Invite code', loginId: 'Login ID', handle: 'Handle (@)', displayName: 'Display name', password: 'Password',
};
const box = (k: keyof typeof LABEL) => screen.getByLabelText(LABEL[k]) as HTMLInputElement;
const type = (k: keyof typeof LABEL, value: string) => fireEvent.change(box(k), { target: { value } });
const join = () => fireEvent.click(screen.getByRole('button', { name: 'Join' }));
/** 그 칸에 이어진 까닭(`aria-describedby`)의 글. */
const problem = (k: keyof typeof LABEL) =>
  document.getElementById(box(k).getAttribute('aria-describedby')!.split(' ')[0]!)!.textContent;

function open(onConnected = vi.fn()) {
  render(<ConnectScreen onConnected={onConnected} />);
  fireEvent.click(screen.getByRole('button', { name: /Have an invite code\? Join/ }));
  return onConnected;
}
function fill() {
  type('invite', ' hrki_abc ');
  type('loginId', 'New-Person');
  type('handle', 'newbie');
  type('password', 'pw123456');
}
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });
const reject = (code: string, status = 400) => json({ error: { code, message: `raw ${code}` } }, status);

/** 가입 답만 바꿔 끼우는 서버. */
function server(register: () => Response, login: () => Response = () => json({ token: 'tok-j' })) {
  const calls: { path: string; body: Record<string, unknown> }[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: unknown, init?: RequestInit) => {
    const path = new URL(String(url)).pathname;
    calls.push({ path, body: init?.body ? JSON.parse(String(init.body)) as Record<string, unknown> : {} });
    if (path === '/auth/register') return register();
    if (path === '/auth/login') return login();
    if (path === '/auth/me') {
      return json({ id: 'acct_n', handle: 'newbie', displayName: 'newbie', kind: 'human', isAdmin: false, disabled: false });
    }
    return json({});
  }));
  return calls;
}

describe('초대 코드로 들어가기', () => {
  it('가입한 뒤 곧바로 로그인된다 — 표시 이름을 비우면 불리는 이름을 보낸다', async () => {
    const calls = server(() => json({ id: 'u9' }, 201));
    const onConnected = open();
    fill();
    join();
    await waitFor(() => expect(onConnected).toHaveBeenCalledWith('http://localhost:3400', 'tok-j', 'acct_n', 'newbie', 'New-Person'));
    expect(calls.map((c) => c.path)).toEqual(['/auth/register', '/auth/login', '/auth/me']);
    expect(calls[0]!.body).toMatchObject({ loginId: 'New-Person', handle: 'newbie', displayName: 'newbie', inviteToken: 'hrki_abc' });
  });

  it('누르기 전에는 틀렸다고 하지 않고, 누르면 보내지 않은 채 칸마다 까닭을 보인다', () => {
    const calls = server(() => json({ id: 'u9' }, 201));
    open();
    type('loginId', 'a b');
    expect(problem('loginId')).toBe('');
    join();
    expect(calls).toEqual([]);
    expect(problem('invite')).toContain('Enter your invite code.');
    expect(problem('loginId')).toContain('Some characters aren’t allowed.');
    expect(problem('handle')).toContain('Enter a handle.');
    expect(problem('displayName')).toBe('');
    expect(problem('password')).toContain('Enter a password.');
    // 까닭은 색이 아니라 ✗ 와 글로 선다. 맨 위의 틀린 칸으로 포커스가 간다.
    expect(problem('invite')).toContain('✗');
    expect(box('invite').getAttribute('aria-invalid')).toBe('true');
    expect(document.activeElement).toBe(box('invite'));
    expect(screen.getByText('Couldn’t join. 4 fields need fixing.')).toBeTruthy();
    // 고치는 대로 까닭이 사라진다.
    type('loginId', 'ab');
    expect(problem('loginId')).toBe('');
    expect(screen.getByText('Couldn’t join. 3 fields need fixing.')).toBeTruthy();
  });

  it.each([
    ['invalid_invite', 'invite', 'It may be wrong, already used, canceled, or expired.'],
    ['login_id_taken', 'loginId', 'This login ID is already taken.'],
    ['handle_taken', 'handle', 'This handle is already taken.'],
  ] as const)('서버가 %s 로 거절하면 그 칸에 까닭이 서고, 고치면 다시 보낼 수 있다', async (code, field, text) => {
    let ok = false;
    server(() => (ok ? json({ id: 'u9' }, 201) : reject(code)));
    const onConnected = open();
    fill();
    join();
    await waitFor(() => expect(problem(field)).toContain(text));
    expect(document.activeElement).toBe(box(field));
    expect(screen.getByText('Couldn’t join. 1 field needs fixing.')).toBeTruthy();
    expect(screen.queryByText(/raw /)).toBeNull();
    ok = true;
    type(field, 'another');
    expect(problem(field)).toBe('');
    join();
    await waitFor(() => expect(onConnected).toHaveBeenCalled());
  });

  it.each([
    ['invalid_invite', 'invite'], ['login_id_taken', 'loginId'], ['handle_taken', 'handle'],
  ] as const)('다른 서버가 %s 로 거절했으면, 주소만 고쳐도 다시 보낸다', async (code, field) => {
    const calls = server(() => reject(code));
    open();
    fill();
    join();
    await waitFor(() => expect(problem(field)).not.toBe(''));
    fireEvent.change(screen.getByLabelText('Community address'), { target: { value: 'http://localhost:3401' } });
    expect(problem(field)).toBe('');
    join();
    await waitFor(() => expect(calls.filter((c) => c.path === '/auth/register')).toHaveLength(2));
  });

  it('https:// 없이 넣은 주소는 보내지 않고 그 칸에서 알려 준다', () => {
    const calls = server(() => json({ id: 'u9' }, 201));
    open();
    fill();
    const address = screen.getByLabelText('Community address');
    fireEvent.change(address, { target: { value: 'community.example.com' } });
    join();
    expect(calls).toEqual([]);
    expect(screen.getByText(/Enter the full address, starting with https:\/\//)).toBeTruthy();
    expect(document.activeElement).toBe(address);
  });

  it('답을 기다리는 동안 칸을 잠그고, 거절되면 푼다', async () => {
    let answer: (r: Response) => void = () => {};
    vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>((r) => { answer = r; })));
    open();
    fill();
    join();
    const boxes = () => [...screen.getByTestId('join-form').querySelectorAll('input')];
    expect(boxes()).toHaveLength(6);
    expect(boxes().every((b) => b.readOnly)).toBe(true);
    answer(reject('invalid_invite'));
    await waitFor(() => expect(boxes().some((b) => b.readOnly)).toBe(false));
    expect(document.activeElement).toBe(box('invite'));
  });

  it('칸을 가리지 않는 실패는 버튼 위 한 줄로 말한다', async () => {
    server(() => reject('internal', 500));
    open();
    fill();
    join();
    expect(await screen.findByText(/Something went wrong on the server/)).toBeTruthy();
    expect(screen.queryByText(/needs fixing/)).toBeNull();
  });

  it('가입은 됐는데 로그인이 끊기면, 다시 눌렀을 때 가입을 되풀이하지 않는다', async () => {
    let down = true;
    const calls = server(() => json({ id: 'u9' }, 201), () => {
      if (down) throw new TypeError('network');
      return json({ token: 'tok-j' });
    });
    const onConnected = open();
    fill();
    join();
    expect(await screen.findByText('Your account was created, but signing in failed. Could not reach the server. Press Join again to sign in.')).toBeTruthy();
    down = false;
    join();
    await waitFor(() => expect(onConnected).toHaveBeenCalled());
    expect(calls.filter((c) => c.path === '/auth/register')).toHaveLength(1);
  });
});

describe('joinFieldReason — 서버 조건과 같다', () => {
  it.each([
    ['loginId', 'a', 'connect.join.tooShort'], ['loginId', 'a'.repeat(33), 'connect.join.tooLong'],
    ['loginId', 'Alice_1', undefined], ['loginId', '하늘', 'connect.join.loginId.chars'],
    ['handle', 'Alice', 'connect.join.handle.chars'], ['handle', 'deleted-x', 'connect.join.handle.reserved'],
    ['handle', 'a-_9', undefined], ['displayName', '', undefined],
    ['displayName', '가'.repeat(64), undefined], ['displayName', '가'.repeat(65), 'connect.join.tooLong'],
    ['password', '1234567', 'connect.join.tooShort'], ['password', 'p'.repeat(128), undefined],
    ['password', 'p'.repeat(129), 'connect.join.tooLong'],
    ['baseUrl', 'community.example.com', 'connect.address.scheme'], ['baseUrl', 'localhost:3400', 'connect.address.scheme'],
    ['baseUrl', 'https://', 'connect.address.scheme'], ['baseUrl', ' ', 'connect.join.baseUrl.empty'],
    ['baseUrl', 'http://localhost:3400', undefined], ['baseUrl', ' https://community.example.com/ ', undefined],
  ] as const)('%s %s', (id, value, key) => {
    expect(joinFieldReason(id, value)?.key).toBe(key);
  });
});
