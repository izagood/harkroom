/**
 * 투영이 꺼졌다는 띠가 "설정 열기" 를 내밀 때, **그 문 뒤에 그 사실이 있어야 한다**.
 *
 * 사용자가 실제로 겪은 것(실측 2026-09-07): 띠의 `설정 열기` 를 눌렀는데 설정 화면이
 * 비어 있었다. 원인은 두 개였다 — ① 배너가 섹션 대신 `MouseEvent` 를 흘렸다
 * ② 고쳐도 **투영을 말하는 설정 자리가 아예 없었다**. ②를 그대로 두면 문은 열리지만
 * 그 방은 투영에 대해 한 마디도 하지 않는다(docs/design.md §4: 배선을 잊은 문은
 * 아무 일도 없는 항목이 된다).
 *
 * 이 화면이 그 자리인 이유: 투영은 서버가 avcs 를 향해 돌리고 모든 멤버의 Collab 이 읽는
 * **워크스페이스 전체의 바깥 연결**이다 — 그래서 설정 › 워크스페이스 › 연동이다(UX ⑥b-4,
 * 전에는 이 기기 묶음의 `Connection`).
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, cleanup, fireEvent, waitFor, within } from '@testing-library/react';
import type { ApiConnectorView as ConnectorView, ProjectionStatus } from '@harkroom/shared';
import { useActiveStore } from '../src/state/communities';
import { setController, type Controller } from '../src/state/controller';
import { IntegrationsSettings } from '../src/components/settings/IntegrationsSettings';
import { acc } from './helpers/fakeApi';
import { usePrefsStore } from '../src/state/prefsStore';

const status = (over: Partial<ProjectionStatus>): ProjectionStatus => ({
  state: 'ok', configured: true, repo: 'izagood/harkroom', lastLogIndex: 0,
  lastPolledAt: Date.now(), lastAdvancedAt: null, lastError: null, ...over,
});

const readConfig = async () => ({ url: null, source: 'none', appUrl: null, envUrl: null });
const listSecrets = vi.fn();
const listConnectors = vi.fn();
const connector = (over: Partial<ConnectorView>): ConnectorView => ({
  id: 'k1', name: 'weather', ownerAccountId: 'u1', baseUrl: 'https://api.example.com', authKind: 'none', authHeader: null, secretId: null,
  methods: ['GET'], grantCount: 0, ...over,
} as ConnectorView);

beforeEach(() => {
  localStorage.clear();
  useActiveStore.getState().reset();
  useActiveStore.getState().set({ me: acc('u1', 'boss', 'human', true) });
  listSecrets.mockReset().mockResolvedValue({ enabled: true, secrets: [] });
  listConnectors.mockReset().mockResolvedValue([]);
  // **언어를 고정한다**(`#619` 후속으로 `N분 전` 이 앱 언어를 따른다). 이 파일이 재는 것은
  // 이 행이 사정을 말하는가이지 그 문구의 언어가 아니다.
  usePrefsStore.getState().setLocale('ko');
  setController({ api: { baseUrl: 'http://localhost:3400' }, mcpServers: async () => [], listSecrets, listConnectors, projectionConfig: readConfig } as unknown as Controller);
});
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
});

const row = () => screen.getByTestId('projection-row').textContent ?? '';
const box = () => screen.getByTestId('projection-row').closest('section')!.textContent ?? '';

describe('외부 도구의 변경 제안 연결(avcs)', () => {
  it('외부 도구 페이지에 도구 · API 연결 · 변경 제안 연결이 이 순서로 선다', async () => {
    useActiveStore.getState().set({ projectionStatus: status({ state: 'ok' }) });
    render(<IntegrationsSettings />);
    expect(screen.getByRole('heading', { name: '외부 도구' })).toBeTruthy();
    await screen.findByRole('heading', { name: /^API 연결/ });
    const names = screen.getAllByRole('heading', { level: 3 }).map((h) => h.textContent ?? '');
    expect(names[0]).toContain('에이전트가 쓰는 도구 (MCP)');
    expect(names[1]).toContain('API 연결');
    expect(names[2]).toContain('변경 제안 연결 (avcs)');
  });

  it('관리자가 아니면 정상일 때 이 칸이 없고, 고장이면 까닭만 보인다 — 주소는 묻지도 않는다', () => {
    const projectionConfig = vi.fn();
    setController({ api: { baseUrl: 'http://localhost:3400' }, mcpServers: async () => [], listSecrets, listConnectors, projectionConfig } as unknown as Controller);
    useActiveStore.getState().set({ me: acc('u2', 'dev'), projectionStatus: status({ state: 'ok' }) });
    const { unmount } = render(<IntegrationsSettings />);
    expect(screen.queryByTestId('projection-row')).toBeNull();
    unmount();
    // 화면 위쪽 띠의 [설정 열기] 는 멤버에게도 서므로, 고장일 때 이 방이 비면 안 된다.
    useActiveStore.getState().set({ projectionStatus: status({ state: 'stalled', lastPolledAt: Date.now() - 10 * 60_000 }) });
    render(<IntegrationsSettings />);
    expect(box()).toContain('10분 전부터');
    expect(box()).toContain('관리자만 고친다');
    expect(projectionConfig).not.toHaveBeenCalled();
  });

  it('꺼져 있으면 무엇을 켜야 하는지 적는다', () => {
    useActiveStore.getState().set({ projectionStatus: status({ state: 'unconfigured', configured: false, repo: null }) });
    render(<IntegrationsSettings />);
    // 띠와 같은 판정이지만 **말은 상태 한 마디**다(designer ②-a) — 설명은 띠와 Collab 카드가 한다.
    expect(row()).toContain('꺼짐');
  });

  /** 정상과 고장이 같은 말이면 이 행은 아무것도 알려 주지 않는다. */
  it('돌고 있으면 그렇다고 말한다 — 저장소 이름은 싣지 않는다', () => {
    useActiveStore.getState().set({ projectionStatus: status({ state: 'ok' }) });
    render(<IntegrationsSettings />);
    expect(row()).toContain('연결됨');
    expect(box()).not.toContain('izagood/harkroom');
  });

  it('멈췄으면 언제부터인지 말한다', () => {
    useActiveStore.getState().set({
      projectionStatus: status({ state: 'stalled', lastPolledAt: Date.now() - 10 * 60_000 }),
    });
    render(<IntegrationsSettings />);
    expect(box()).toContain('10분 전부터');
  });

  /** 못 읽은 것을 "꺼졌다"로 부르면 화면이 없는 사실을 주장한다. */
  it('상태를 못 읽었으면 그렇게 말한다', () => {
    useActiveStore.getState().set({ projectionStatusError: 'boom' });
    render(<IntegrationsSettings />);
    expect(box()).toContain('읽지 못했다');
  });
});

describe('외부 도구의 API 연결 — 비밀과 API 에서 옮겨 왔다', () => {
  it('멤버도 자기 연결을 만들고 고칠 수 있다 — 권한은 옮기기 전과 같다', async () => {
    listConnectors.mockResolvedValue([connector({})]);
    useActiveStore.getState().set({ me: acc('u1', 'dev') });
    render(<IntegrationsSettings />);
    const li = await screen.findByTestId('connector-weather');
    expect(within(li).getByRole('button', { name: '고치기' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '+ API 연결 만들기' })).toBeTruthy();
    expect(screen.getByTestId('connectors').textContent).toContain('내가 만든 연결만 보인다');
  });

  it('관리자에게 남의 연결은 만든 사람과 지우기만 있고, 지우기는 한 번 더 묻는다', async () => {
    const deleteConnector = vi.fn(async () => {});
    setController({ api: { baseUrl: 'http://localhost:3400' }, mcpServers: async () => [], listSecrets, listConnectors, projectionConfig: readConfig, deleteConnector } as unknown as Controller);
    listConnectors.mockResolvedValue([connector({ ownerAccountId: 'u2' })]);
    useActiveStore.getState().set({ accounts: { u2: acc('u2', 'alice') } });
    render(<IntegrationsSettings />);
    const li = await screen.findByTestId('connector-weather');
    expect(li.textContent).toContain('alice');
    expect(within(li).queryByRole('button', { name: '고치기' })).toBeNull();
    fireEvent.click(within(li).getByRole('button', { name: /지우기/ }));
    expect(deleteConnector).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('connector-delete-ok'));
    await waitFor(() => expect(deleteConnector).toHaveBeenCalledWith('k1'));
  });

  it('비밀 목록을 못 읽으면 빈 목록 대신 실패를 말하고, 다시 시도하면 선다', async () => {
    listSecrets.mockRejectedValueOnce(new Error('503'));
    render(<IntegrationsSettings />);
    await screen.findByText('API 연결 목록을 읽지 못했다');
    expect(screen.queryByTestId('connectors')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '다시 시도' }));
    expect(await screen.findByTestId('connectors')).toBeTruthy();
  });
});
