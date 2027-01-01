/** 설정 › 실행 기기 — 샌드박스 없이 도는 일이 섞인 기기. 재는 것: 그리는 때와 안 그리는 때, 순서, 펼친 칸의 글. */
import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { render, screen, cleanup, fireEvent } from '@testing-library/react';
import type { OperatorView } from '@harkroom/shared';
import { SandboxMixDetail, SandboxMixNote } from '../src/components/settings/SandboxMixNote';
import { DevicesSettings } from '../src/components/settings/DevicesSettings';
import { sandboxMix } from '../src/lib/sandboxMix';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { usePrefsStore } from '../src/state/prefsStore';
import { acc } from './helpers/fakeApi';

const op = (mixedTurns?: unknown, online = true) => ({
  online, status: { turns: { running: 1, max: 3 }, ...(mixedTurns === undefined ? {} : { mixedTurns }) } as OperatorView['status'],
});

describe('sandboxMix', () => {
  it('섞임과 모름만 그린다', () => {
    expect(sandboxMix(op(true))).toBe('mixed');
    expect(sandboxMix(op(null))).toBe('unknown');
    expect(sandboxMix(op(false))).toBeNull();
  });
  it('칸이 없는 옛 앱, 끊긴 기기, 박동 전에는 그리지 않는다', () => {
    expect(sandboxMix(op())).toBeNull();
    expect(sandboxMix(op(true, false))).toBeNull();
    expect(sandboxMix(op(null, false))).toBeNull();
    expect(sandboxMix({ online: true, status: null })).toBeNull();
  });
});

describe('SandboxMixNote', () => {
  beforeEach(() => usePrefsStore.getState().setLocale('ko'));
  afterEach(() => { cleanup(); usePrefsStore.getState().setLocale('system'); });

  it('섞임은 할 것 없음까지 한 줄, 모름은 ?', () => {
    render(<><SandboxMixNote testId="m" mix="mixed" /><SandboxMixNote testId="u" mix="unknown" /></>);
    expect(screen.getByTestId('m').textContent).toBe('샌드박스 없이 도는 일도 있다 · 할 것 없음');
    expect(screen.getByTestId('m').querySelector('svg')).not.toBeNull();
    expect(screen.getByTestId('u').textContent).toBe('?샌드박스 없이 도는 일이 있는지 알 수 없다');
  });
  it('펼친 칸 — 모르면 무엇을 세는지는 적지 않는다', () => {
    render(<><SandboxMixDetail testId="m" head="" mix="mixed" /><SandboxMixDetail testId="u" head="" mix="unknown" /></>);
    expect(screen.getByTestId('m').textContent).toContain('다른 커뮤니티의 일도 센다.');
    expect(screen.getByTestId('u').textContent).toBe('샌드박스이 컴퓨터에 남긴 기록을 읽지 못했다. 일은 그대로 돈다.샌드박스는 에이전트가 자기 작업 폴더 밖을 고치지 못하게 막는다.');
  });
  it('영어', () => {
    usePrefsStore.getState().setLocale('en');
    render(<SandboxMixNote testId="m" mix="mixed" />);
    expect(screen.getByTestId('m').textContent).toBe('Some work runs without the sandbox · Nothing to do');
  });

  it('기기 줄에서는 기다리는 중 아래, 펼친 칸에서는 맨 위', async () => {
    useAppStore.getState().reset();
    useAppStore.getState().set({ me: acc('u1', 'alice') });
    const device = {
      id: 'op-1', name: 'box', ownerAccountId: 'u1', createdAt: '2026-09-21T00:00:00Z', lastSeenAt: null, revokedAt: null, online: true, version: null,
      status: { turns: { running: 3, max: 3 }, waitReasons: ['cpu'], mixedTurns: true },
    };
    const none = async () => [];
    setController({
      operators: async () => [device], listAgents: none, operatorCapabilities: async () => ({ agentIds: [], harnesses: {} }),
      api: { baseUrl: 'https://example.com', execCredentials: none },
    } as unknown as Controller);
    render(<DevicesSettings />);
    const note = await screen.findByTestId('device-sandbox-op-1');
    expect(screen.getByTestId('device-wait-op-1').nextElementSibling).toBe(note);
    fireEvent.click(screen.getByTestId('device-toggle-op-1'));
    expect(screen.getByTestId('device-detail-op-1').firstElementChild).toBe(screen.getByTestId('device-sandbox-detail-op-1'));
  });
});
