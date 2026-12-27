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

  it('https:// 없이 넣은 주소는 보내지 않고 그 칸에서 알려 준다 — 고치면 사라진다', () => {
    const fetchSpy = vi.fn();
    vi.stubGlobal('fetch', fetchSpy);
    render(<ConnectScreen onConnected={vi.fn()} />);
    const address = screen.getByLabelText('Server URL') as HTMLInputElement;
    fireEvent.change(address, { target: { value: 'community.example.com' } });
    fireEvent.change(screen.getByLabelText('Login ID'), { target: { value: 'kim' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'pw123456' } });
    fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(screen.getByText(/Enter the full address/)).toBeTruthy();
    expect(address.getAttribute('aria-invalid')).toBe('true');
    expect(document.activeElement).toBe(address);
    fireEvent.change(address, { target: { value: 'https://community.example.com' } });
    expect(screen.queryByText(/Enter the full address/)).toBeNull();
  });

  it('로그인 답을 기다리는 동안 칸을 잠근다', async () => {
    vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>(() => {})));
    const { container } = render(<ConnectScreen onConnected={vi.fn()} />);
    fireEvent.change(screen.getByLabelText('Login ID'), { target: { value: 'kim' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'pw123456' } });
    fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    await waitFor(() => expect([...container.querySelectorAll('input')].map((i) => i.readOnly)).toEqual([true, true, true]));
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

  // 세 경우는 서로 다른 폼이다 — 부트스트랩은 "첫 사람", 가입은 "초대받은 사람"이다(가입은 `joinWithInvite.test.tsx`).
  it('로그인·첫 관리자 모드에는 초대 코드 칸이 없다', () => {
    render(<ConnectScreen onConnected={vi.fn()} />);
    expect(screen.queryByLabelText('Invite code')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /First run/ }));
    expect(screen.queryByLabelText('Invite code')).toBeNull();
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
