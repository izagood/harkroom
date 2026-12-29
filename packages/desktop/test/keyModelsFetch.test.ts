/** 키를 등록하며 모델 목록 받기 — 이 기기의 오퍼레이터에 청하고, 받은 목록을 서버의 그 키에 적는다. 모르는 상대 앞에서는 물러난다. */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../src/lib/api';
import { setActiveCommunityResolver } from '../src/lib/operatorCommunity';
import { fetchKeyModels } from '../src/lib/operatorLocal';

const g = globalThis as unknown as { __TAURI_INTERNALS__?: unknown };
afterEach(() => { delete g.__TAURI_INTERNALS__; vi.unstubAllGlobals(); setActiveCommunityResolver(() => null); });

const BASE = 'https://gw.example.com';
const tauri = (invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>) => {
  const fn = vi.fn(invoke);
  g.__TAURI_INTERNALS__ = { invoke: fn };
  return fn;
};

describe('fetchKeyModels', () => {
  it('주소와 키를 한 번 넘기고 답을 그대로 준다', async () => {
    const invoke = tauri(async () => ({ models: ['m-1'] }));
    expect(await fetchKeyModels(BASE, 'k')).toEqual({ models: ['m-1'] });
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke.mock.calls[0]![0]).toBe('operator_key_models_fetch');
    expect(invoke.mock.calls[0]![1]).toEqual({ providerUrl: BASE, key: 'k' });
  });

  it('커뮤니티는 활성인 것이나 호출자가 준 것이다 — 제공사 주소가 아니다', async () => {
    setActiveCommunityResolver(() => 'https://active.example.com');
    const invoke = tauri(async () => ({ models: [] }));
    await fetchKeyModels(BASE, 'k');
    expect(invoke.mock.calls[0]![1]).toEqual({ providerUrl: BASE, key: 'k', community: 'https://active.example.com' });
    await fetchKeyModels(BASE, 'k', 'https://bound.example.com');
    expect(invoke.mock.calls[1]![1]).toEqual({ providerUrl: BASE, key: 'k', community: 'https://bound.example.com' });
  });

  it('이 요청을 모르는 오퍼레이터는 unsupported, 다른 실패는 그대로 던진다', async () => {
    tauri(async () => { throw 'daemon 이 `operatorKeyModelsFetch` 를 거절했다 — unknown-request: 모르는 요청이다'; });
    expect(await fetchKeyModels(BASE, 'k')).toEqual({ failed: 'unsupported' });
    tauri(async () => { throw 'daemon 이 `operatorKeyModelsFetch` 를 거절했다 — bad-payload: key'; });
    await expect(fetchKeyModels(BASE, 'k')).rejects.toContain('bad-payload');
  });
});

describe('saveExecKeyModels', () => {
  const answer = (status: number, body: unknown) => {
    const fn = vi.fn(async () => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } }));
    vi.stubGlobal('fetch', fn);
    return fn;
  };
  const save = () => new ApiClient('http://x:3400', 'tok').saveExecKeyModels('k/1', BASE, ['m-1']);

  it('목록과 받은 주소만 보낸다', async () => {
    const fn = answer(200, { ok: true });
    expect(await save()).toBe(true);
    const [url, init] = fn.mock.calls[0]! as unknown as [string, RequestInit];
    expect([init.method, new URL(url).pathname]).toEqual(['PUT', '/exec/keys/k%2F1/models']);
    expect(JSON.parse(String(init.body))).toEqual({ baseUrl: BASE, models: ['m-1'] });
  });

  it('길이 없는 서버면 false, 다른 거절은 던진다', async () => {
    answer(404, { error: { code: 'not_found', message: 'x' } });
    expect(await save()).toBe(false);
    answer(403, { error: { code: 'forbidden', message: 'x' } });
    await expect(save()).rejects.toMatchObject({ status: 403 });
  });
});
