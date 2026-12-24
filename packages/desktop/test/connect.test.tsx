import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup } from '@testing-library/react';
import { ConnectScreen } from '../src/screens/ConnectScreen';
import { READ_TIMEOUT_MS } from '../src/lib/api';

/** 서버 원문이 아니라 앱 언어의 문장이 선다 — ID 와 비밀번호 중 어느 쪽인지는 가르지 않는다. */
const WRONG = /^(Wrong login ID or password\.|로그인 ID 또는 비밀번호가 틀렸다\.)$/;

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  // 성공한 로그인은 주소를 남긴다 — 다음 테스트의 기본값으로 새지 않게 비운다.
  localStorage.clear();
});

describe('ConnectScreen', () => {
  it('logs in and reports baseUrl+token', async () => {
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      if (String(url).endsWith('/auth/login')) {
        return new Response(JSON.stringify({ token: 'tok-9' }), { status: 200 });
      }
      if (String(url).endsWith('/auth/me')) {
        return new Response(JSON.stringify({ id: 'acct_123', handle: 'admin', displayName: 'Admin', kind: 'human', isAdmin: false, disabled: false }), { status: 200 });
      }
      return new Response(JSON.stringify({}), { status: 200 });
    }));
    const onConnected = vi.fn();
    render(<ConnectScreen onConnected={onConnected} />);
    fireEvent.change(screen.getByLabelText('Login ID'), { target: { value: 'admin' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'pw123456' } });
    fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    await waitFor(() => expect(onConnected).toHaveBeenCalledWith('http://localhost:3400', 'tok-9', 'acct_123', 'admin', 'admin'));
  });

  it('shows server error message on failure', async () => {
    vi.stubGlobal('fetch', vi.fn(async () =>
      new Response(JSON.stringify({ error: { code: 'invalid_credentials', message: 'wrong handle or password' } }), { status: 401 })));
    render(<ConnectScreen onConnected={vi.fn()} />);
    fireEvent.change(screen.getByLabelText('Login ID'), { target: { value: 'x1' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'bad-bad-1' } });
    fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    await waitFor(() => expect(screen.getByText(WRONG)).toBeTruthy());
  });

  /**
   * security n3 — `/auth/me` 가 읽기 시한을 넘기면 빈 오류 칸이 아니라 「닿지 않는다」 문구다.
   * 이 화면은 `err instanceof ApiError ? err.message : <닿지 않는다>` 로 가른다 — 시한 실패가
   * `ApiError` 면 빈 글이 선다.
   */
  it('/auth/me 가 시한을 넘기면 「서버에 닿지 않는다」고 말한다', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      vi.stubGlobal('fetch', vi.fn((url: string, init?: RequestInit) => {
        if (String(url).endsWith('/auth/login')) return Promise.resolve(new Response(JSON.stringify({ token: 'tok-t' }), { status: 200 }));
        return new Promise<Response>((_res, rej) => {
          init?.signal?.addEventListener('abort', () => rej(new DOMException('aborted', 'AbortError')));
        });
      }));
      render(<ConnectScreen onConnected={vi.fn()} />);
      fireEvent.change(screen.getByLabelText('Login ID'), { target: { value: 'admin' } });
      fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'pw123456' } });
      fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
      await vi.advanceTimersByTimeAsync(READ_TIMEOUT_MS + 10);
      await waitFor(() => expect(screen.getByText('Could not reach the server')).toBeTruthy());
    } finally {
      vi.useRealTimers();
    }
  });

  it('bootstrap mode creates admin then logs in', async () => {
    const calls: string[] = [];
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      calls.push(String(url));
      if (String(url).endsWith('/bootstrap')) return new Response(JSON.stringify({ id: 'u1' }), { status: 201 });
      if (String(url).endsWith('/auth/login')) return new Response(JSON.stringify({ token: 'tok-b' }), { status: 200 });
      if (String(url).endsWith('/auth/me')) {
        return new Response(JSON.stringify({ id: 'acct_456', handle: 'admin', displayName: 'Admin', kind: 'human', isAdmin: true, disabled: false }), { status: 200 });
      }
      return new Response(JSON.stringify({}), { status: 200 });
    }));
    const onConnected = vi.fn();
    render(<ConnectScreen onConnected={onConnected} />);
    fireEvent.click(screen.getByText('First run? Create the admin account'));
    fireEvent.change(screen.getByLabelText('Handle (@)'), { target: { value: 'admin' } });
    fireEvent.change(screen.getByLabelText('Display name'), { target: { value: 'Admin' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'pw123456' } });
    fireEvent.click(screen.getByRole('button', { name: 'Create account' }));
    await waitFor(() => expect(onConnected).toHaveBeenCalledWith('http://localhost:3400', 'tok-b', 'acct_456', 'admin', ''));
    expect(calls[0]).toContain('/bootstrap');
  });

  it('displays initialError if provided', async () => {
    vi.stubGlobal('fetch', vi.fn(async () =>
      new Response(JSON.stringify({ token: 'tok-9' }), { status: 200 })));
    render(<ConnectScreen onConnected={vi.fn()} initialError="Signed in, but starting the session failed. Please try again." />);
    expect(screen.getByText('Signed in, but starting the session failed. Please try again.')).toBeTruthy();
  });

  // #120: 서버에 `POST /auth/register` 가 있는데 데스크탑에 화면이 없어서, admin 이 초대
  // 토큰을 발급해도 받는 사람이 이 앱에서 가입할 수 없었다.
  it('초대 토큰으로 가입한 뒤 곧바로 로그인된다', async () => {
    const calls: string[] = [];
    const bodies: string[] = [];
    vi.stubGlobal('fetch', vi.fn(async (url: unknown, init?: RequestInit) => {
      calls.push(String(url));
      bodies.push(String(init?.body ?? ''));
      if (String(url).endsWith('/auth/register')) return new Response(JSON.stringify({ id: 'u9' }), { status: 201 });
      return new Response(JSON.stringify({ token: 'murs_new' }), { status: 200 });
    }));
    const onConnected = vi.fn();
    render(<ConnectScreen onConnected={onConnected} />);

    fireEvent.click(screen.getByRole('button', { name: /Have an invite token/ }));
    fireEvent.change(screen.getByLabelText('Handle (@)'), { target: { value: 'newbie' } });
    fireEvent.change(screen.getByLabelText('Display name'), { target: { value: 'Newbie' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'pw123456' } });
    fireEvent.change(screen.getByLabelText('Invite token'), { target: { value: 'muri_abc' } });
    fireEvent.click(screen.getByRole('button', { name: 'Join with invite' }));

    await waitFor(() => expect(onConnected).toHaveBeenCalled());
    expect(calls[0]).toContain('/auth/register');
    expect(bodies[0]).toContain('muri_abc');
    // 계정 생성 라우트는 세션을 주지 않는다 — 이어서 로그인해야 한다.
    expect(calls[1]).toContain('/auth/login');
  });

  // `invalid_invite`(400)는 사용자가 토큰을 다시 받아야 풀리는 것이라, 뭉개면 막힌 것처럼 보인다.
  it('이미 쓴 토큰이면 서버 오류를 사용자에게 보여준다', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(
      JSON.stringify({ error: { code: 'invalid_invite', message: 'invite invalid or used' } }),
      { status: 400 },
    )));
    render(<ConnectScreen onConnected={vi.fn()} />);

    fireEvent.click(screen.getByRole('button', { name: /Have an invite token/ }));
    fireEvent.change(screen.getByLabelText('Handle (@)'), { target: { value: 'newbie' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'pw123456' } });
    fireEvent.change(screen.getByLabelText('Invite token'), { target: { value: 'muri_used' } });
    fireEvent.click(screen.getByRole('button', { name: 'Join with invite' }));

    expect(await screen.findByText(/invite token is wrong or already used|초대 토큰이 틀렸거나/)).toBeTruthy();
  });

  it('초대 토큰이 비면 제출되지 않는다', () => {
    render(<ConnectScreen onConnected={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: /Have an invite token/ }));
    const submit = screen.getByRole('button', { name: 'Join with invite' }) as HTMLButtonElement;
    expect(submit.disabled).toBe(true);
  });

  // 세 경우는 서로 다른 폼이다 — 부트스트랩은 "첫 사람", 가입은 "초대받은 사람"이다.
  it('로그인 모드에는 초대 토큰 칸이 없다', () => {
    render(<ConnectScreen onConnected={vi.fn()} />);
    expect(screen.queryByLabelText('Invite token')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /First run/ }));
    expect(screen.queryByLabelText('Invite token')).toBeNull();
    expect(screen.getByLabelText('Display name')).toBeTruthy();
  });
  // #246: login 200 직후 `/auth/me` 가 401 이라 앱에 들어갈 수 없었다. 원인은 `api.login()`
  // 이 토큰을 **반환만** 하고 클라이언트에 싣지 않는데 이어서 같은 클라이언트로 `me()` 를
  // 부른 것이다(#164 가 커뮤니티 키로 쓸 accountId 를 알려고 이 호출을 더했다).
  //
  // 위의 기존 테스트들이 이 회귀를 못 잡은 이유: 스텁이 **authorization 헤더를 보지 않고**
  // `/auth/me` 에 늘 200 을 준다. 실서버는 인증 없으면 401 이다. 그래서 이 테스트는
  // 헤더를 실제로 단언한다 — 그것이 이 회귀의 유일한 관측 지점이다.
  it('로그인 응답의 토큰을 실어 /auth/me 를 부른다 (#246)', async () => {
    const seen: { url: string; auth: string | null }[] = [];
    vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
      const auth = (init?.headers as Record<string, string> | undefined)?.authorization ?? null;
      seen.push({ url: String(url), auth });
      if (String(url).endsWith('/auth/login')) {
        return new Response(JSON.stringify({ token: 'tok-246' }), { status: 200 });
      }
      if (String(url).endsWith('/auth/me')) {
        if (auth !== 'Bearer tok-246') {
          return new Response(
            JSON.stringify({ error: { code: 'unauthorized', message: 'unauthorized' } }),
            { status: 401 },
          );
        }
        return new Response(
          JSON.stringify({ id: 'acct_246', handle: 'admin', displayName: 'Admin', kind: 'human', isAdmin: true, disabled: false }),
          { status: 200 },
        );
      }
      return new Response(JSON.stringify({}), { status: 200 });
    }));
    const onConnected = vi.fn();
    render(<ConnectScreen onConnected={onConnected} />);
    fireEvent.change(screen.getByLabelText('Login ID'), { target: { value: 'admin' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'pw123456' } });
    fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    await waitFor(() =>
      expect(onConnected).toHaveBeenCalledWith('http://localhost:3400', 'tok-246', 'acct_246', 'admin', 'admin'));
    expect(seen.find((s) => s.url.endsWith('/auth/me'))?.auth).toBe('Bearer tok-246');
  });
  describe('remembers the last workspace URL', () => {
    const okFetch = () => vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      if (String(url).endsWith('/auth/login')) return new Response(JSON.stringify({ token: 'tok-u' }), { status: 200 });
      if (String(url).endsWith('/auth/me')) {
        return new Response(JSON.stringify({ id: 'acct_u', handle: 'me', displayName: 'Me', kind: 'human', isAdmin: false, disabled: false }), { status: 200 });
      }
      return new Response(JSON.stringify({}), { status: 200 });
    }));
    const urlField = () => screen.getByLabelText('Server URL') as HTMLInputElement;
    const signIn = (url: string) => {
      fireEvent.change(urlField(), { target: { value: url } });
      fireEvent.change(screen.getByLabelText('Login ID'), { target: { value: 'me' } });
      fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'pw123456' } });
      fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    };

    it('falls back to localhost when this device never signed in', () => {
      render(<ConnectScreen onConnected={vi.fn()} />);
      expect(urlField().value).toBe('http://localhost:3400');
    });

    it('prefills the URL of the last successful sign-in', async () => {
      okFetch();
      const onConnected = vi.fn();
      render(<ConnectScreen onConnected={onConnected} />);
      signIn('https://team.example.com/');
      await waitFor(() => expect(onConnected).toHaveBeenCalled());
      cleanup();
      render(<ConnectScreen onConnected={vi.fn()} />);
      // 끝 슬래시는 ApiClient 가 떼어 낸 모양으로 남는다.
      expect(urlField().value).toBe('https://team.example.com');
    });

    it('does not remember a URL whose sign-in failed', async () => {
      vi.stubGlobal('fetch', vi.fn(async () =>
        new Response(JSON.stringify({ error: { code: 'invalid_credentials', message: 'wrong handle or password' } }), { status: 401 })));
      render(<ConnectScreen onConnected={vi.fn()} />);
      signIn('https://typo.example.com');
      await waitFor(() => expect(screen.getByText(WRONG)).toBeTruthy());
      cleanup();
      render(<ConnectScreen onConnected={vi.fn()} />);
      expect(urlField().value).toBe('http://localhost:3400');
    });
  });
});
