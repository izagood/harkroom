// s363 R6 — 기기 API 키 설정을 자격 목록으로 옮기는 띠.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import { usePrefsStore } from '../src/state/prefsStore';
import { Controller, setController } from '../src/state/controller';
import { ExecLaneMoveBand, laneRowName } from '../src/components/settings/ExecLaneMoveBand';
import type { ProviderLaneState } from '../src/lib/useProviderLane';
import { ApiError, type ExecCredentialRow } from '../src/lib/api';
import { fakeApi } from './helpers/fakeApi';

const BASE = 'https://gw.example.com/anthropic';
const laneState = (over: Partial<ProviderLaneState> = {}): ProviderLaneState => ({
  available: true, present: true, lane: { baseUrl: BASE, secretName: 'lane-key' }, status: null,
  pending: false, pendingSince: null,
  secrets: [{ id: 's1', name: 'lane-key', expiresAt: null, granted: true, suspended: false, channelLimited: false, unreadable: false }],
  secretsError: null, error: null, reload: vi.fn(), save: vi.fn(async () => {}), ...over,
});
const keyRow = (id: string, keyLinkId: string, harnesses = ['claude-code']): ExecCredentialRow => ({
  id, name: id, kind: 'key', harnesses, keyLinkId, operatorId: null, poolName: null, usable: true,
});

beforeEach(() => usePrefsStore.getState().setLocale('ko'));
afterEach(() => {
  usePrefsStore.getState().setLocale('system');
  cleanup();
  setController(null as unknown as Controller);
});

describe('ExecLaneMoveBand', () => {
  it('붙은 stdio MCP 가 있으면 키를 읽을 수 있다고 알리고 [권한 탭에서 떼기]를 둔다', () => {
    setController(new Controller(fakeApi({})));
    const onOpenPermissions = vi.fn();
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={laneState()} canEdit onMoved={() => {}} stdioServers={['local-files']} onOpenPermissions={onOpenPermissions} />);
    expect(screen.getByTestId('exec-lane-stdio-warn').textContent).toContain('local-files');
    fireEvent.click(screen.getByRole('button', { name: '권한 탭에서 떼기' }));
    expect(onOpenPermissions).toHaveBeenCalled();
  });

  it('로컬로 도는 동안(목록 미설정·1번이 로컬 줄)은 본문이 말하고 「지금 씀」은 달지 않는다(P4)', () => {
    setController(new Controller(fakeApi({})));
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={laneState()} canEdit onMoved={() => {}} use="runs" />);
    expect(screen.queryByTestId('exec-lane-in-use')).toBeNull();
    expect(screen.getByTestId('exec-lane-body').textContent).toContain('지금은 이 기기에서만 이 설정으로 일한다');
  });

  it('1번이 키 줄·풀 줄이면 쓰이지 않는다고 적는다 — 「지금 씀」·stdio 경고 없음(s363 R6c)', () => {
    setController(new Controller(fakeApi({})));
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={laneState()} canEdit onMoved={() => {}} use="idle" stdioServers={['local-files']} />);
    expect(screen.queryByTestId('exec-lane-in-use')).toBeNull();
    expect(screen.getByTestId('exec-lane-body').textContent).toContain('지금은 쓰이지 않는다');
    expect(screen.getByTestId('exec-lane-band').textContent).toContain('목록 끝에 넣고');
    expect(screen.queryByTestId('exec-lane-stdio-warn')).toBeNull();
  });

  it('로컬 줄이 1번이 아니어도 목록에 남아 있으면 stdio 경고를 그대로 세운다 — 그 줄을 쓰던 스레드는 이 설정으로 일한다', () => {
    setController(new Controller(fakeApi({})));
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={laneState()} canEdit onMoved={() => {}} use="pinned" stdioServers={['local-files']} />);
    expect(screen.queryByTestId('exec-lane-in-use')).toBeNull();
    const body = screen.getByTestId('exec-lane-body').textContent ?? '';
    expect(body).toContain('새 스레드에는 쓰이지 않는다');
    expect(body).toContain('계속 이 설정으로 일한다');
    expect(screen.getByTestId('exec-lane-band').textContent).toContain('목록 끝에 넣고');
    expect(screen.getByTestId('exec-lane-stdio-warn').textContent).toContain('local-files');
  });

  it('설정했는데 빈 목록(막힘)이면 1번을 말하지 않는다 — 옮긴 줄이 1번이 된다고 적는다', () => {
    setController(new Controller(fakeApi({})));
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={laneState()} canEdit onMoved={() => {}} use="blocked" stdioServers={['local-files']} />);
    expect(screen.queryByTestId('exec-lane-in-use')).toBeNull();
    const text = screen.getByTestId('exec-lane-band').textContent ?? '';
    expect(text).toContain('일을 시작하지 못한다');
    expect(text).toContain('목록 1번에 두고');
    expect(text).not.toContain('1번이 먼저다');
    expect(text).not.toContain('목록 끝에');
    expect(screen.queryByTestId('exec-lane-stdio-warn')).toBeNull();
  });

  it('목록을 아직 모르면 「지금 씀」도 「쓰이지 않는다」도 말하지 않는다', () => {
    setController(new Controller(fakeApi({})));
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={laneState()} canEdit onMoved={() => {}} />);
    expect(screen.queryByTestId('exec-lane-in-use')).toBeNull();
    const body = screen.getByTestId('exec-lane-body').textContent ?? '';
    expect(body).not.toContain('쓰이지 않는다');
    expect(body).not.toContain('이 설정으로 일한다');
    expect(body).toContain(BASE);
  });

  it('옮기기: 1번이 키 줄·풀 줄이면 목록 끝에 넣기만 하고 기본을 바꾸지 않는다(s363 R6c)', async () => {
    const order: string[] = [];
    const pool: ExecCredentialRow = { id: 'p1', name: 'work', kind: 'pool', harnesses: ['claude-code'], keyLinkId: null, operatorId: 'o1', poolName: 'work', usable: true, position: 0, isDefault: true };
    const api = fakeApi({
      execKeyLinks: vi.fn(async () => []),
      createExecKeyLink: vi.fn(async () => ({ id: 'l1' })),
      execCredentials: vi.fn(async () => []),
      createExecKeyCredential: vi.fn(async () => ({ id: 'c1' })),
      agentExecCredentials: vi.fn(async () => { order.push('read'); return { configured: true, credentials: [pool] }; }),
      allowAgentExecCredential: vi.fn(async () => { order.push('allow'); }),
      setAgentExecCredentialDefault: vi.fn(async () => { order.push('default'); }),
    } as never);
    setController(new Controller(api));
    const lane = laneState({ save: vi.fn(async () => { order.push('clear'); }) });
    const onMoved = vi.fn();
    // 화면이 「지금 씀」이라 알고 있어도(active) 옮길 때 다시 읽은 목록이 순서를 정한다.
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={lane} canEdit onMoved={onMoved} use="runs" />);
    fireEvent.click(screen.getByTestId('exec-lane-move'));
    await waitFor(() => expect(onMoved).toHaveBeenCalled());
    expect(api.allowAgentExecCredential).toHaveBeenCalledWith('a1', 'c1');
    expect(api.setAgentExecCredentialDefault).not.toHaveBeenCalled();
    expect(order).toEqual(['read', 'allow', 'clear']);
  });

  it('옮기기: 1번이 로컬 줄이거나 설정했는데 빈 목록이면 맨 위에 둔다', async () => {
    const local: ExecCredentialRow = { id: 'loc', name: 'local', kind: 'local', harnesses: [], keyLinkId: null, operatorId: null, poolName: null, usable: true, position: 0, isDefault: true };
    for (const credentials of [[local], []]) {
      const api = fakeApi({
        execKeyLinks: vi.fn(async () => []),
        createExecKeyLink: vi.fn(async () => ({ id: 'l1' })),
        execCredentials: vi.fn(async () => []),
        createExecKeyCredential: vi.fn(async () => ({ id: 'c1' })),
        agentExecCredentials: vi.fn(async () => ({ configured: true, credentials })),
        allowAgentExecCredential: vi.fn(async () => {}),
        setAgentExecCredentialDefault: vi.fn(async () => {}),
      } as never);
      setController(new Controller(api));
      const onMoved = vi.fn();
      render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={laneState()} canEdit onMoved={onMoved} />);
      fireEvent.click(screen.getByTestId('exec-lane-move'));
      await waitFor(() => expect(onMoved).toHaveBeenCalled());
      expect(api.setAgentExecCredentialDefault).toHaveBeenCalledWith('a1', 'c1');
      cleanup();
    }
  });

  it('기기 설정이 없으면 서지 않는다', () => {
    setController(new Controller(fakeApi({})));
    const { container } = render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={laneState({ lane: null })} canEdit onMoved={() => {}} />);
    expect(container.firstChild).toBeNull();
  });

  it('옮기기(목록 미설정): 같은 비밀 id·같은 주소로 키 연결과 키 줄을 만들고 맨 위에 둔 뒤에야 기기 설정을 지운다', async () => {
    const order: string[] = [];
    const api = fakeApi({
      execKeyLinks: vi.fn(async () => []),
      createExecKeyLink: vi.fn(async () => { order.push('link'); return { id: 'l1' }; }),
      execCredentials: vi.fn(async () => []),
      createExecKeyCredential: vi.fn(async () => { order.push('cred'); return { id: 'c1' }; }),
      agentExecCredentials: vi.fn(async () => ({ configured: false, credentials: [] })),
      allowAgentExecCredential: vi.fn(async () => { order.push('allow'); }),
      setAgentExecCredentialDefault: vi.fn(async () => { order.push('default'); }),
    });
    setController(new Controller(api));
    const lane = laneState({ save: vi.fn(async () => { order.push('clear'); }) });
    const onMoved = vi.fn();
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={lane} canEdit onMoved={onMoved} />);
    expect(screen.getByTestId('exec-lane-band').textContent).toContain(BASE);
    fireEvent.click(screen.getByTestId('exec-lane-move'));
    await waitFor(() => expect(onMoved).toHaveBeenCalled());
    const name = laneRowName('lane-key', BASE);
    expect(name).toBe('lane-key · gw.example.com');
    expect(api.createExecKeyLink).toHaveBeenCalledWith(name, BASE, 's1');
    expect(api.createExecKeyCredential).toHaveBeenCalledWith(name, 'l1', ['claude-code']);
    expect(api.allowAgentExecCredential).toHaveBeenCalledWith('a1', 'c1');
    expect(api.setAgentExecCredentialDefault).toHaveBeenCalledWith('a1', 'c1');
    expect(lane.save).toHaveBeenCalledWith(null);
    expect(order).toEqual(['link', 'cred', 'allow', 'default', 'clear']);
  });

  it('같은 연결·같은 줄이 이미 있으면 새로 만들지 않고 그것을 쓴다', async () => {
    const api = fakeApi({
      execKeyLinks: vi.fn(async () => [{ id: 'l9', name: 'gw', baseUrl: BASE, secretId: 's1' }]),
      createExecKeyLink: vi.fn(),
      execCredentials: vi.fn(async () => [keyRow('other', 'l9', ['opencode']), keyRow('c9', 'l9')]),
      createExecKeyCredential: vi.fn(),
      agentExecCredentials: vi.fn(async () => ({ configured: false, credentials: [] })),
      allowAgentExecCredential: vi.fn(async () => {}),
      setAgentExecCredentialDefault: vi.fn(async () => {}),
    });
    setController(new Controller(api));
    const onMoved = vi.fn();
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={laneState()} canEdit onMoved={onMoved} />);
    fireEvent.click(screen.getByTestId('exec-lane-move'));
    await waitFor(() => expect(onMoved).toHaveBeenCalled());
    expect(api.createExecKeyLink).not.toHaveBeenCalled();
    expect(api.createExecKeyCredential).not.toHaveBeenCalled();
    expect(api.allowAgentExecCredential).toHaveBeenCalledWith('a1', 'c9');
  });

  it('앞 단계가 실패하면 기기 설정을 지우지 않고 까닭을 적는다', async () => {
    const api = fakeApi({
      execKeyLinks: vi.fn(async () => []),
      createExecKeyLink: vi.fn(async () => { throw new ApiError(403, 'forbidden', 'forbidden'); }),
    });
    setController(new Controller(api));
    const lane = laneState();
    const onMoved = vi.fn();
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={lane} canEdit onMoved={onMoved} />);
    fireEvent.click(screen.getByTestId('exec-lane-move'));
    const err = await screen.findByTestId('exec-lane-error');
    expect(err.textContent).toContain('그 비밀의 주인인 책임자·관리자만');
    expect(err.textContent).toContain('이 기기의 설정은 그대로다');
    expect(lane.save).not.toHaveBeenCalled();
    expect(onMoved).not.toHaveBeenCalled();
  });

  it('허락된 내 비밀에 그 이름이 없으면 서버를 부르지 않는다', async () => {
    const api = fakeApi({ execKeyLinks: vi.fn(async () => []) });
    setController(new Controller(api));
    const lane = laneState({ secrets: [] });
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={lane} canEdit onMoved={() => {}} />);
    fireEvent.click(screen.getByTestId('exec-lane-move'));
    expect((await screen.findByTestId('exec-lane-error')).textContent).toContain('lane-key');
    expect(api.execKeyLinks).not.toHaveBeenCalled();
    expect(lane.save).not.toHaveBeenCalled();
  });

  it('소유자가 아니면 옮기기 버튼이 없고, 「이 기기 설정만 지우기」는 확인 뒤에 지운다', async () => {
    setController(new Controller(fakeApi({})));
    const lane = laneState();
    const onMoved = vi.fn();
    render(<ExecLaneMoveBand agentId="a1" harness="claude-code" lane={lane} canEdit={false} onMoved={onMoved} />);
    expect(screen.queryByTestId('exec-lane-move')).toBeNull();
    expect(screen.getByTestId('exec-lane-owner-only')).toBeTruthy();
    fireEvent.click(screen.getByTestId('exec-lane-clear'));
    expect(lane.save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('exec-lane-clear-go'));
    await waitFor(() => expect(lane.save).toHaveBeenCalledWith(null));
    await waitFor(() => expect(onMoved).toHaveBeenCalled());
  });
});
