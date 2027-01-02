/**
 * 비밀 소유자 보기(114, designer v3) — 판정은 서버다. 여기서 재는 것: 옛 서버에서는 버튼이 없다, 잠겨 있으면 확인 창
 * 하나가 뜨고 풀리면 누른 행이 바로 열린다, 머리줄 시각은 서버 값으로만, 30초 뒤 값이 화면에서 사라진다, 복사는
 * 서버에서 다시 받고 `writeConcealed` 결과에 따라 문구가 갈린다, 429 는 본문 retryAfterSec 로 「n분 뒤」, 잠그기는 DELETE.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor, act, within } from '@testing-library/react';
import { SecretsSettings, foldAccessRows } from '../src/components/settings/SecretsSettings';
import { setController, type Controller } from '../src/state/controller';
import { resetCommunityRegistry, useActiveStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { ApiError, type SecretView } from '../src/lib/api';
import { setConcealedClipboardInvoke } from '../src/lib/concealedClipboard';
import { acc } from './helpers/fakeApi';

const ME = 'owner-1';
const VALUE = 'reveal-test-value-0001';
const secret = (name: string, over: Partial<SecretView> = {}): SecretView => ({
  id: `id-${name}`, name, kind: 'text', filename: null, description: '', ownerAccountId: ME,
  expiresAt: null, createdAt: '2026-10-01T00:00:00Z', updatedAt: '2026-10-01T00:00:00Z', version: 1, sizeBytes: 10, grantCount: 0, ...over,
});
const until = (min: number) => new Date(Date.now() + min * 60_000).toISOString();

function setup(over: Partial<Record<string, unknown>> = {}) {
  const c = {
    listSecrets: vi.fn(async () => ({ enabled: true, secrets: [secret('api-token')] })),
    listSecretAccess: vi.fn(async () => []),
    unlockSecrets: vi.fn(async () => ({ steppedUpUntil: until(15) })),
    lockSecrets: vi.fn(async () => undefined),
    revealSecret: vi.fn(async () => ({ steppedUpUntil: until(15), name: 'api-token', kind: 'text', filename: null, version: 1, value: VALUE })),
    ...over,
  };
  setController(c as unknown as Controller);
  return c;
}
const setServer = (version: string) =>
  useActiveStore.getState().set({ serverVersion: { version } as never });

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  resetCommunityRegistry();
  useActiveStore.getState().reset();
  useActiveStore.getState().set({ me: acc(ME, 'owner'), accounts: { [ME]: acc(ME, 'owner') } });
});
afterEach(() => { usePrefsStore.getState().setLocale('system'); setConcealedClipboardInvoke(null); vi.useRealTimers(); cleanup(); });

describe('비밀 소유자 보기', () => {
  it('옛 서버(0.4.20 아래)에서는 [값 보기]·잠금 해제가 없다', async () => {
    setup(); setServer('0.4.19');
    render(<SecretsSettings />);
    await screen.findByTestId('secret-api-token');
    expect(screen.queryByText(/값 보기/)).toBeNull();
  });

  it('잠긴 채 [값 보기] → 확인 창 하나 → 풀리면 그 행이 바로 열리고 머리줄은 서버 시각', async () => {
    const c = setup(); setServer('0.4.20');
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    expect(screen.getByTestId('secrets-unlock-dialog').textContent).toContain('api-token');
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'pw123456' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    await waitFor(() => expect(screen.getByTestId('secret-reveal-value').textContent).toBe(VALUE));
    expect(c.unlockSecrets).toHaveBeenCalledWith('pw123456');
    expect(c.revealSecret).toHaveBeenCalledWith('id-api-token', expect.objectContaining({ action: 'view' }));
    expect(screen.getByTestId('secrets-unlocked').textContent).toContain('값 보기 열림');
    expect(screen.queryByTestId('secrets-unlock-dialog')).toBeNull();
  });

  it('틀린 비밀번호는 칸 아래 오류, 429 는 본문 retryAfterSec 로 「n분 뒤」 + 비활성', async () => {
    let n = 0;
    setup({ unlockSecrets: vi.fn(async () => {
      n += 1;
      if (n === 1) throw new ApiError(401, 'invalid_credentials', 'wrong');
      throw new ApiError(429, 'rate_limited', 'slow', { error: { code: 'rate_limited', retryAfterSec: 125 } });
    }) });
    setServer('0.4.20');
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'nope' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    expect((await screen.findByTestId('secrets-unlock-error')).textContent).toContain('맞지 않는다');
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    await waitFor(() => expect(screen.getByTestId('secrets-unlock-error').textContent).toContain('3분 뒤'));
    expect((screen.getByTestId('secrets-unlock-password') as HTMLInputElement).disabled).toBe(true);
  });

  it.each([
    ['찾기', () => fireEvent.change(screen.getByTestId('secrets-find'), { target: { value: 'zzz' } }), () => fireEvent.change(screen.getByTestId('secrets-find'), { target: { value: '' } })],
    ['거르기', () => fireEvent.click(screen.getByTestId('secret-filter-expired')), () => fireEvent.click(screen.getByTestId('secret-filter-all'))],
  ])('값을 가린 뒤 %s로 줄이 빠졌다 돌아와도 값을 다시 받지 않는다', async (_, away, back) => {
    const c = setup({ listSecrets: vi.fn(async () => ({ enabled: true, secrets: [secret('api-token'), secret('old', { expiresAt: '2026-01-01T00:00:00Z' })] })) });
    setServer('0.4.20');
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'pw' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    await screen.findByTestId('secret-reveal-value');
    fireEvent.click(screen.getByRole('button', { name: '가리기' }));
    away();
    expect(screen.queryByTestId('secret-api-token')).toBeNull();
    back();
    await screen.findByTestId('secret-api-token');
    await act(async () => {});
    expect(screen.queryByTestId('secret-reveal')).toBeNull();
    expect(document.body.textContent).not.toContain(VALUE);
    expect(c.revealSecret).toHaveBeenCalledTimes(1);
  });

  it('값을 연 채 목록 읽기가 실패했다 돌아와도 값을 다시 받지 않는다', async () => {
    const listSecrets = vi.fn(async () => ({ enabled: true, secrets: [secret('api-token'), secret('b')] }));
    const c = setup({ listSecrets, deleteSecret: vi.fn(async () => undefined) });
    setServer('0.4.20');
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'pw' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    await screen.findByTestId('secret-reveal-value');
    listSecrets.mockRejectedValueOnce(new Error('down'));
    fireEvent.click(screen.getByTestId('secret-more-b'));
    fireEvent.click(await screen.findByRole('menuitem', { name: '지우기…' }));
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '지우기' }));
    fireEvent.click(within(await screen.findByTestId('secrets-load-error')).getByRole('button', { name: '다시 시도' }));
    await screen.findByTestId('secret-api-token');
    await act(async () => {});
    expect(screen.queryByTestId('secret-reveal')).toBeNull();
    expect(c.revealSecret).toHaveBeenCalledTimes(1);
  });

  it('30초가 지나면 값이 화면에서 사라지고 [다시 보기] 한 줄이 남는다', async () => {
    setup(); setServer('0.4.20');
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'pw' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    await screen.findByTestId('secrets-unlocked');
    // 풀리면 누른 줄이 바로 열린다 — 가짜 시계로 다시 열려고 한 번 닫는다.
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    expect(screen.queryByTestId('secret-reveal')).toBeNull();
    vi.useFakeTimers({ shouldAdvanceTime: true });
    fireEvent.click(screen.getByRole('button', { name: 'api-token 값 보기' }));
    await waitFor(() => expect(screen.getByTestId('secret-reveal-value').textContent).toBe(VALUE));
    for (let i = 0; i < 31; i++) await act(async () => { vi.advanceTimersByTime(1000); });
    expect(screen.queryByTestId('secret-reveal-value')).toBeNull();
    expect(document.body.textContent).not.toContain(VALUE);
    expect(screen.getByRole('button', { name: '다시 보기' })).toBeTruthy();
  });

  it('복사는 서버에서 다시 받고, writeConcealed 가 되면 「60초 뒤 비운다」, 안 되면 「비워 주세요」', async () => {
    const c = setup(); setServer('0.4.20');
    const invoke = vi.fn(async () => undefined);
    setConcealedClipboardInvoke(invoke);
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'pw' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    await screen.findByTestId('secrets-unlocked');
    await screen.findByTestId('secret-reveal-value');
    fireEvent.click(screen.getByRole('button', { name: '복사' }));
    await waitFor(() => expect(screen.getByTestId('secrets-toast').textContent).toContain('60초 뒤'));
    expect(c.revealSecret).toHaveBeenCalledWith('id-api-token', expect.objectContaining({ action: 'copy' }));
    expect(invoke).toHaveBeenCalledWith('clipboard_write_concealed', { text: VALUE });
    // macOS 밖: 일반 복사로 물러나고, 실제로 들어갔을 때만 「복사함 · 비워 주세요」(security n3).
    setConcealedClipboardInvoke(async () => { throw new Error('not macOS'); });
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    fireEvent.click(screen.getByRole('button', { name: '복사' }));
    await waitFor(() => expect(screen.getByTestId('secrets-toast').textContent).toContain('비워 달라'));
    expect(writeText).toHaveBeenCalledWith(VALUE);
    // 클립보드가 막혔으면 「복사함」이라고 말하지 않는다.
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: vi.fn(async () => { throw new Error('denied'); }) } });
    fireEvent.click(screen.getByRole('button', { name: '복사' }));
    await waitFor(() => expect(screen.getByTestId('secrets-toast').textContent).not.toContain('복사함'));
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: undefined });
  });

  it('잠근 뒤에 늦게 온 복사 응답은 버린다 — 머리줄이 다시 풀리지 않고 클립보드에도 안 넣는다(n1)', async () => {
    let release: (v: unknown) => void = () => {};
    const c = setup(); setServer('0.4.20');
    const invoke = vi.fn(async () => undefined);
    setConcealedClipboardInvoke(invoke);
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'pw' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    await screen.findByTestId('secrets-unlocked');
    await screen.findByTestId('secret-reveal-value');
    c.revealSecret.mockImplementationOnce(() => new Promise((r) => { release = r; }) as never);
    fireEvent.click(screen.getByRole('button', { name: '복사' }));
    fireEvent.click(screen.getByRole('button', { name: '잠그기' }));
    await act(async () => { release({ steppedUpUntil: until(15), name: 'api-token', kind: 'text', filename: null, version: 1, value: VALUE }); });
    expect(screen.queryByTestId('secrets-unlocked')).toBeNull();
    expect(invoke).not.toHaveBeenCalled();
  });

  it('저절로 잠길 때도 DELETE 를 보낸다(n2)', async () => {
    const short = new Date(Date.now() + 1500).toISOString();
    // 풀리면 누른 줄의 값이 바로 열리고, 그 응답도 서버의 끝 시각을 준다 — 같은 짧은 창으로 맞춘다.
    const c = setup({
      unlockSecrets: vi.fn(async () => ({ steppedUpUntil: short })),
      revealSecret: vi.fn(async () => ({ steppedUpUntil: short, name: 'api-token', kind: 'text', filename: null, version: 1, value: VALUE })),
    });
    setServer('0.4.20');
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'pw' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    await screen.findByTestId('secrets-unlocked');
    await waitFor(() => expect(screen.queryByTestId('secrets-unlocked')).toBeNull(), { timeout: 3000 });
    expect(screen.getByTestId('secrets-autolocked').textContent).toBe('잠금 시간이 끝나 잠갔다.');
    expect(c.lockSecrets).toHaveBeenCalledTimes(1);
  });

  it('60초 미만이면 「잠시 뒤」 — 「0분 뒤」를 만들지 않는다', async () => {
    setup({ unlockSecrets: vi.fn(async () => { throw new ApiError(429, 'rate_limited', 'slow', { error: { retryAfterSec: 30 } }); }) });
    setServer('0.4.20');
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'pw' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    expect((await screen.findByTestId('secrets-unlock-error')).textContent).toContain('잠시 뒤');
  });

  it('접근 기록: 기기 때문에 막힌 까닭을 코드가 아니라 말로 적는다', async () => {
    const row = (id: string, reason: string) => ({
      id, version: null, agentId: 'agent-x', operatorId: null, turnId: null, channelId: null, threadRootId: null,
      result: 'denied', reason, at: '2026-10-09T05:05:00Z', actorAccountId: null, action: null, client: null, ip: null,
    });
    setup({ listSecretAccess: vi.fn(async () => [row('1', 'operator_not_allowed'), row('2', 'device_check_failed'), row('3', 'key_device'), row('4', 'exec_entered')]) });
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByTestId('secret-more-api-token'));
    fireEvent.click(await screen.findByRole('menuitem', { name: '접근 기록' }));
    const said = (await screen.findAllByTestId('secret-access-denied')).map((d) => d.textContent);
    expect(said.map((s) => s!.slice(s!.indexOf('막힘')))).toEqual(['막힘 · 에이전트가 돌 수 없는 기기', '막힘 · 기기를 확인하지 못함', '막힘 · 이 키를 쓸 기기로 고르지 않음', '막힘 · AI 연결에만 쓰는 키']);
  });

  it('접근 기록: 연달아 막힌 줄은 한 줄로 접고, IP 는 있을 때만 title 로', async () => {
    const row = (id: string, at: string, over: Record<string, unknown> = {}) => ({
      id, version: null, agentId: null, operatorId: null, turnId: null, channelId: null, threadRootId: null,
      result: 'denied', reason: 'step_up_required', at, actorAccountId: ME, action: 'view', client: 'Harkroom 0.4.20 · macOS', ip: null, ...over,
    });
    setup({ listSecretAccess: vi.fn(async () => [
      row('5', '2026-10-09T05:10:00Z', { result: 'granted', reason: null, version: 1, ip: '203.0.113.7' }),
      row('4', '2026-10-09T05:05:00Z'), row('3', '2026-10-09T05:04:00Z'), row('2', '2026-10-09T05:02:00Z'),
      row('1', '2026-10-09T05:01:00Z', { actorAccountId: null, agentId: 'agent-x', action: null, reason: 'not_granted', client: null }),
    ]) });
    setServer('0.4.20');
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByTestId('secret-more-api-token'));
    fireEvent.click(await screen.findByRole('menuitem', { name: '접근 기록' }));
    const folded = await screen.findByTestId('secret-access-folded');
    expect(folded.textContent).toContain('×3');
    expect(folded.textContent).toContain('막힘 · 잠금을 풀지 않음');
    expect(screen.getAllByRole('row')).toHaveLength(4);
    // C: 에이전트 막힘 줄도 경고색으로 — 값·해시는 어디에도 없다.
    expect(screen.getByTestId('secret-access-denied').textContent).toContain('막힘');
    expect(document.body.textContent).not.toContain(VALUE);
    const viewed = screen.getAllByRole('row').find((tr) => tr.textContent?.includes('봤음'));
    expect(viewed?.querySelector('[title]')?.getAttribute('title')).toBe('203.0.113.7');
    expect(folded.querySelector('[title]')).toBeNull();
  });

  it('확인 창은 겹창이다 — 이름 있는 dialog, Esc 는 취소(잠금 해제를 부르지 않는다)', async () => {
    const c = setup(); setServer('0.4.20');
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    expect(screen.getByRole('dialog', { name: '값 보기 잠금 풀기' }).getAttribute('aria-modal')).toBe('true');
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByTestId('secrets-unlock-dialog')).toBeNull();
    expect(c.unlockSecrets).not.toHaveBeenCalled();
  });

  it('막힌 줄은 ip 가 다르면 접지 않는다(n5) — client 는 자기 신고라서', () => {
    const row = (id: string, ip: string | null) => ({
      id, version: null, agentId: null, operatorId: null, turnId: null, channelId: null, threadRootId: null,
      result: 'denied', reason: 'step_up_required', at: `2026-10-09T05:0${id}:00Z`, actorAccountId: ME, action: 'view',
      client: 'Harkroom 0.4.20 · macOS', ip,
    }) as never;
    expect(foldAccessRows([row('3', '203.0.113.7'), row('2', '198.51.100.9'), row('1', '198.51.100.9')]).map((r) => r.count)).toEqual([1, 2]);
    expect(foldAccessRows([row('2', null), row('1', null)]).map((r) => r.count)).toEqual([2]);
  });

  it('[잠그기]는 화면부터 잠그고 DELETE 를 부른다 — 열린 값 패널도 닫힌다', async () => {
    const c = setup(); setServer('0.4.20');
    render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'pw' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    await screen.findByTestId('secrets-unlocked');
    await screen.findByTestId('secret-reveal-value');
    fireEvent.click(screen.getByRole('button', { name: '잠그기' }));
    expect(screen.queryByTestId('secrets-unlocked')).toBeNull();
    expect(screen.queryByTestId('secret-reveal')).toBeNull();
    expect(c.lockSecrets).toHaveBeenCalledTimes(1);
  });

  it('설정을 닫으면(언마운트) 열린 창을 서버에서도 끝낸다', async () => {
    const c = setup(); setServer('0.4.20');
    const view = render(<SecretsSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'api-token 값 보기' }));
    fireEvent.change(screen.getByTestId('secrets-unlock-password'), { target: { value: 'pw' } });
    fireEvent.click(screen.getByTestId('secrets-unlock-submit'));
    await screen.findByTestId('secrets-unlocked');
    view.unmount();
    expect(c.lockSecrets).toHaveBeenCalledTimes(1);
  });
});
