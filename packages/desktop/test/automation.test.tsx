/**
 * 자동화(064) 데스크탑 회귀선 — 자동으로 올라간 글은 **만든 사람 이름 그대로** 서고,
 * 자동이라는 사실은 이름줄의 ⚡ 칩 하나가 말한다. 사람이 친 글에는 칩이 없다.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, act, cleanup, fireEvent, waitFor } from '@testing-library/react';
import type { AutomationRunView, AutomationView } from '@harkroom/shared';
import { ApiError } from '../src/lib/api';
import { getController, setController, type Controller } from '../src/state/controller';
import { AutomationsSettings } from '../src/components/settings/AutomationsSettings';
import { useActiveStore as useAppStore } from '../src/state/communities';
import { usePrefsStore } from '../src/state/prefsStore';
import { MessageItem } from '../src/components/MessageItem';
import { translator } from '../src/i18n';
import { describeTrigger, leadingHandle, readAutomationMeta, withLeadingHandle } from '../src/lib/automation';
import { acc, msg } from './helpers/fakeApi';

beforeEach(() => {
  usePrefsStore.getState().setLocale('ko');
  useAppStore.getState().reset();
  useAppStore.getState().set({ me: acc('u1', 'alice'), accounts: { u1: acc('u1', 'alice') } });
});
afterEach(() => {
  cleanup();
  usePrefsStore.getState().setLocale('system');
});

describe('자동화 메시지 칩', () => {
  it('meta.automation 이 있으면 작성자 이름 옆에 ⚡ 칩과 자동화 이름 hover 가 선다', () => {
    render(<MessageItem message={msg('m1', 'c1', 1, '@assistant 정리', 'u1', {
      meta: { automation: { id: 'a1', name: '회사일 정리', trigger: 'schedule', runId: 'r1' } },
    })} />);
    expect(screen.getByTestId('author-name').textContent).toBe('alice');
    const chip = screen.getByTestId('automation-chip');
    expect(chip.getAttribute('title')).toContain('회사일 정리');
  });

  it('에이전트가 돌린 회차(082)면 칩 hover 가 실행한 에이전트를 말한다 — 작성자는 그대로 소유자', () => {
    useAppStore.getState().set({ accounts: { u1: acc('u1', 'alice'), g1: acc('g1', 'task_manager', 'agent') } });
    render(<MessageItem message={msg('m3', 'c1', 3, '주간 보고', 'u1', {
      meta: { automation: { id: 'a1', name: '주간 보고', trigger: 'manual', runId: 'r1', initiatedBy: 'g1' } },
    })} />);
    expect(screen.getByTestId('author-name').textContent).toBe('alice');
    const title = screen.getByTestId('automation-chip').getAttribute('title') ?? '';
    expect(title).toContain('@task_manager');
    expect(title).toContain('주간 보고');
  });

  it('사람이 친 글에는 칩이 없다', () => {
    render(<MessageItem message={msg('m2', 'c1', 2, '그냥 말', 'u1', { meta: {} })} />);
    expect(screen.queryByTestId('automation-chip')).toBeNull();
  });
});

describe('자동화 글 알약(시안 v2)', () => {
  const autoMsg = () => msg('m4', 'c1', 4, '오늘 회차 요약을 정리해 줘\n절차 1. 찾는다', 'u1', {
    meta: { automation: { id: 'a1', name: '주간 보고', trigger: 'schedule', runId: 'r1' } },
  });

  it('기본은 접힘 — 「⚡ 이름 ›」 한 줄만 서고 본문은 안 보인다(상태 글자 없음)', () => {
    render(<MessageItem message={autoMsg()} />);
    const toggle = screen.getByTestId('automation-pill-toggle');
    expect(toggle.textContent).toBe('⚡주간 보고›');
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(screen.queryByTestId('automation-pill-body')).toBeNull();
    expect(screen.queryByText(/오늘 회차 요약/)).toBeNull();
    expect(screen.getByTestId('automation-chip')).toBeTruthy();
  });

  it('누르면 같은 본문이 그 자리에 펼쳐지고, 다시 누르면 접힌다', () => {
    render(<MessageItem message={autoMsg()} />);
    fireEvent.click(screen.getByTestId('automation-pill-toggle'));
    expect(screen.getByTestId('automation-pill-body').textContent).toContain('오늘 회차 요약을 정리해 줘');
    expect(screen.getByTestId('automation-pill-toggle').getAttribute('aria-expanded')).toBe('true');
    fireEvent.click(screen.getByTestId('automation-pill-toggle'));
    expect(screen.queryByTestId('automation-pill-body')).toBeNull();
  });

  it('본문이 비면 알약을 그리지 않는다(칩은 남는다)', () => {
    render(<MessageItem message={msg('m6', 'c1', 6, '', 'u1', {
      meta: { automation: { id: 'a1', name: '주간 보고', trigger: 'schedule', runId: 'r1' } },
    })} />);
    expect(screen.queryByTestId('automation-pill')).toBeNull();
    expect(screen.queryByTestId('automation-pill-toggle')).toBeNull();
    expect(screen.getByTestId('automation-chip')).toBeTruthy();
  });

  it('사람이 친 글은 알약 없이 본문 그대로', () => {
    render(<MessageItem message={msg('m5', 'c1', 5, '그냥 말', 'u1', { meta: {} })} />);
    expect(screen.queryByTestId('automation-pill')).toBeNull();
    expect(screen.getByText('그냥 말')).toBeTruthy();
  });
});

describe('lib/automation', () => {
  it('readAutomationMeta — 모양이 어긋나면 null', () => {
    expect(readAutomationMeta({ automation: { id: 1 } })).toBeNull();
    expect(readAutomationMeta({})).toBeNull();
  });

  it('readAutomationMeta — initiatedBy 는 문자열일 때만 싣는다(옛 서버 글에는 없다)', () => {
    const base = { id: 'a1', name: 'n', trigger: 'manual', runId: 'r1' };
    expect(readAutomationMeta({ automation: { ...base, initiatedBy: 'g1' } })?.initiatedBy).toBe('g1');
    expect(readAutomationMeta({ automation: base })).not.toHaveProperty('initiatedBy');
    expect(readAutomationMeta({ automation: { ...base, initiatedBy: 7 } })).not.toHaveProperty('initiatedBy');
  });

  it('describeTrigger — 매주 월 09:00 (Asia/Seoul)', () => {
    const t = translator('ko');
    const s = describeTrigger({ kind: 'schedule', freq: 'weekly', weekdays: [1], time: '09:00', tz: 'Asia/Seoul' }, 'ko', t);
    expect(s).toBe('매주 월 09:00 (서울 시간)');
  });

  it('describeTrigger — 이 기기와 같은 시간대면 이름을 빼고, 다르면 남긴다', () => {
    const t = translator('ko');
    const tr = { kind: 'schedule', freq: 'daily', time: '09:00', tz: 'Asia/Seoul' } as const;
    expect(describeTrigger(tr, 'ko', t, 'Asia/Seoul')).toBe('매일 09:00');
    expect(describeTrigger(tr, 'ko', t, 'Europe/Berlin')).toBe('매일 09:00 (서울 시간)');
  });

  it('describeTrigger — GitHub 어댑터 추가 트리거', () => {
    const t = translator('ko');
    const s = describeTrigger({
      kind: 'github', repo: 'izagood/harkroom', event: 'push', branch: 'main',
      paths: ['packages/agent/src/adapters/*.ts'], change: 'added',
    }, 'ko', t);
    expect(s).toBe(`izagood/harkroom · ${t('automations.event.push')} · main · packages/agent/src/adapters/*.ts (${t('automations.change.added')})`);
  });
});

describe('설정 › Automations 실행 이력의 실행자(082)', () => {
  const automation: AutomationView = {
    id: 'a1', ownerId: 'u1', channelId: 'c1', name: '주간 보고', body: 'x',
    trigger: { kind: 'schedule', freq: 'weekly', weekdays: [1], time: '09:00', tz: 'Asia/Seoul' },
    enabled: true, nextAt: null, pausedReason: null, consecutiveFailures: 0, ingressEnabledAt: null,
    debounceSec: null, proposedBy: null, approvedAt: '2026-10-01T00:00:00.000Z',
    createdAt: '2026-10-01T00:00:00.000Z', updatedAt: '2026-10-01T00:00:00.000Z',
  } as AutomationView;
  const run = (id: string, extra: Partial<AutomationRunView>): AutomationRunView => ({
    id, automationId: 'a1', eventKey: `manual:${id}`, triggerKind: 'manual', status: 'sent',
    messageId: null, error: null, createdAt: '2026-10-01T06:00:00.000Z', finishedAt: null, ...extra,
  });

  it('에이전트가 돌린 회차에만 "@에이전트 가 실행" 이 서고, 시킨 메시지 링크가 hover 에 있다', async () => {
    useAppStore.getState().set({ accounts: { u1: acc('u1', 'alice'), g1: acc('g1', 'task_manager', 'agent') } });
    setController({
      api: {
        listAutomations: vi.fn(async () => [automation]),
        getAutomation: vi.fn(async () => ({
          automation,
          runs: [
            run('r1', { initiatedBy: 'g1', causeMessageId: 'm9' }),
            run('r2', { initiatedBy: null }),
            run('r3', {}),
          ],
        })),
      },
    } as unknown as Controller);
    render(<AutomationsSettings />);
    fireEvent.click(await screen.findByTestId('automation-toggle-details'));
    await waitFor(() => expect(screen.getByTestId('automation-runs')).toBeTruthy());
    const marks = screen.getAllByTestId('automation-run-initiator');
    expect(marks).toHaveLength(1);
    expect(marks[0]!.textContent).toContain('@task_manager');
    expect(marks[0]!.getAttribute('title')).toContain('harkroom://message/m9');
  });
});

describe('설정 › Automations 목록 — 최신이 위, 기본 접힘', () => {
  const make = (id: string, name: string, createdAt: string, body: string): AutomationView => ({
    id, ownerId: 'u1', channelId: 'c1', name, body,
    trigger: { kind: 'schedule', freq: 'daily', time: '09:00', tz: 'Asia/Seoul' },
    enabled: true, nextAt: null, pausedReason: null, consecutiveFailures: 0, ingressEnabledAt: null,
    debounceSec: null, proposedBy: null, approvedAt: createdAt, createdAt, updatedAt: createdAt,
  } as AutomationView);

  it('서버가 오래된 것부터 줘도 만든 시각 내림차순으로 선다', async () => {
    useAppStore.getState().set({ accounts: { u1: acc('u1', 'alice') } });
    setController({
      api: {
        listAutomations: vi.fn(async () => [
          make('a1', '첫째', '2026-09-01T00:00:00.000Z', 'b1'),
          make('a3', '셋째', '2026-10-01T00:00:00.000Z', 'b3'),
          make('a2', '둘째', '2026-09-15T00:00:00.000Z', 'b2'),
        ]),
      },
    } as unknown as Controller);
    render(<AutomationsSettings />);
    await waitFor(() => expect(screen.getAllByTestId('automation-row')).toHaveLength(3));
    expect(screen.getAllByTestId('automation-name').map((r) => r.textContent))
      .toEqual(['셋째', '둘째', '첫째']);
  });

  it('줄은 접힌 채 이름·토글·일정만 보이고, 누르면 본문이 펼쳐진다', async () => {
    useAppStore.getState().set({ accounts: { u1: acc('u1', 'alice') } });
    setController({
      api: { listAutomations: vi.fn(async () => [make('a1', '주간 보고', '2026-10-01T00:00:00.000Z', '본문-비밀')]) },
    } as unknown as Controller);
    render(<AutomationsSettings />);
    const toggle = await screen.findByTestId('automation-toggle-details');
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(screen.getByTestId('automation-enabled')).toBeTruthy();
    expect(screen.getByTestId('automation-summary').textContent).toContain('09:00');
    expect(screen.queryByText('본문-비밀')).toBeNull();

    fireEvent.click(toggle);
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByText('본문-비밀')).toBeTruthy();

    fireEvent.click(toggle);
    expect(screen.queryByText('본문-비밀')).toBeNull();
  });
});

describe('설정 › 자동화 — 고치기와 부르는 키', () => {
  const hook = {
    id: 'a1', ownerId: 'u1', channelId: 'c1', name: '배포 알림', body: '본문', trigger: { kind: 'webhook' },
    enabled: true, nextAt: null, pausedReason: null, consecutiveFailures: 0, ingressEnabledAt: '2026-10-01T00:00:00.000Z',
    debounceSec: null, proposedBy: null, approvedAt: '2026-10-01T00:00:00.000Z',
    createdAt: '2026-10-01T00:00:00.000Z', updatedAt: '2026-10-01T00:00:00.000Z',
  } as AutomationView;

  it('고치기를 누르면 고치는 칸으로 옮겨 가고 이름 칸에 커서가 선다', async () => {
    const scrolled: Element[] = [];
    Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this); };
    try {
      setController({ api: { listAutomations: vi.fn(async () => [hook]) } } as unknown as Controller);
      render(<AutomationsSettings />);
      fireEvent.click(await screen.findByTestId('automation-more'));
      fireEvent.click(screen.getByRole('menuitem', { name: translator('ko')('automations.row.edit') }));
      const form = screen.getByTestId('automation-form');
      await waitFor(() => expect(scrolled).toContain(form));
      expect(document.activeElement).toBe(form.querySelector('input'));
      expect((document.activeElement as HTMLInputElement).value).toBe('배포 알림');
    } finally { delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView; }
  });

  it('복사한 뒤 키를 다시 받으면 「복사했다」가 풀린다 — 클립보드에는 못 쓰는 앞 키가 있다', async () => {
    const writeText = vi.fn(async (_: string) => undefined);
    vi.stubGlobal('navigator', Object.assign(Object.create(navigator), { clipboard: { writeText } }));
    try {
      let n = 0;
      setController({ api: {
        baseUrl: 'https://c.example.com', listAutomations: vi.fn(async () => [hook]),
        getAutomation: vi.fn(async () => ({ automation: hook, runs: [] })),
        issueAutomationIngress: vi.fn(async () => ({ key: `key-${n += 1}`, genericPath: '/hooks/a1', githubPath: null })),
      } } as unknown as Controller);
      const t = translator('ko');
      render(<AutomationsSettings />);
      fireEvent.click(await screen.findByTestId('automation-toggle-details'));
      const reissue = () => fireEvent.click(screen.getByRole('button', { name: t('automations.ingress.reissue') }));
      reissue();
      await waitFor(() => expect(screen.getByTestId('automation-ingress-key').textContent).toContain('key-1'));
      fireEvent.click(screen.getByRole('button', { name: t('automations.ingress.copy') }));
      expect(await screen.findByRole('button', { name: t('automations.ingress.copied') })).toBeTruthy();
      reissue();
      await waitFor(() => expect(screen.getByTestId('automation-ingress-key').textContent).toContain('key-2'));
      expect(screen.getByRole('button', { name: t('automations.ingress.copy') })).toBeTruthy();
      expect(screen.queryByRole('button', { name: t('automations.ingress.copied') })).toBeNull();
    } finally { vi.unstubAllGlobals(); }
  });
});

/** 승인 전에는 아무것도 돌지 않는다 — 제안 줄에는 켜기·돌리기가 없고, 승인 단추만 승인 요청을 보낸다. */
describe('설정 › 자동화 — 승인을 기다리는 제안', () => {
  const proposal = {
    id: 'p1', ownerId: 'u1', channelId: 'c1', name: '릴리스 알림', body: '제안-본문',
    trigger: { kind: 'schedule', freq: 'daily', time: '09:00', tz: 'Asia/Seoul' },
    enabled: false, nextAt: null, pausedReason: null, consecutiveFailures: 0, ingressEnabledAt: null,
    debounceSec: null, proposedBy: 'g1', approvedAt: null,
    createdAt: '2026-10-01T00:00:00.000Z', updatedAt: '2026-10-01T00:00:00.000Z',
  } as AutomationView;
  const setup = () => {
    const api = {
      listAutomations: vi.fn(async () => [proposal]), approveAutomation: vi.fn(async () => proposal),
      deleteAutomation: vi.fn(async () => undefined), updateAutomation: vi.fn(), runAutomation: vi.fn(),
    };
    useAppStore.getState().set({ accounts: { u1: acc('u1', 'alice'), g1: acc('g1', 'helper', 'agent') } });
    setController({ api } as unknown as Controller);
    render(<AutomationsSettings />);
    return api;
  };

  it('내 자동화와 따로 서고, 켜기·돌리기 없이 누가 제안했는지 보인다', async () => {
    setup();
    expect((await screen.findByTestId('automation-proposals')).textContent).toContain('@helper');
    expect(screen.queryByTestId('automations-mine')).toBeNull();
    expect(screen.queryByTestId('automation-enabled')).toBeNull();
    expect(screen.queryByTestId('automation-more')).toBeNull();
  });

  it('내용 보기는 승인하지 않고, 승인 단추만 그 제안을 승인한다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByTestId('automation-toggle-details'));
    expect(screen.getByText('제안-본문')).toBeTruthy();
    expect(api.approveAutomation).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: translator('ko')('automations.proposal.approve') }));
    await waitFor(() => expect(api.approveAutomation).toHaveBeenCalledWith('p1'));
  });

  it('실패는 누른 줄 안에 선다 — 목록 맨 위면 긴 목록에서 화면 밖이다', async () => {
    const api = setup();
    api.approveAutomation.mockRejectedValueOnce(new Error('승인하지 못한 까닭'));
    fireEvent.click(await screen.findByRole('button', { name: translator('ko')('automations.proposal.approve') }));
    const note = await screen.findByRole('alert');
    expect(note.textContent).toBe('승인하지 못한 까닭');
    expect(screen.getByTestId('automation-row').contains(note)).toBe(true);
    // 서버가 코드만 주면 코드를 그대로 보이지 않는다.
    api.approveAutomation.mockRejectedValueOnce(new ApiError(403, 'some_code', 'some_code'));
    fireEvent.click(screen.getByRole('button', { name: translator('ko')('automations.proposal.approve') }));
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe(translator('ko')('automations.proposal.approveFailed')));
  });

  it('삭제는 확인을 누른 뒤에만 나간다', async () => {
    const api = setup();
    fireEvent.click(await screen.findByRole('button', { name: '삭제' }));
    expect(api.deleteAutomation).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '삭제 확인' }));
    await waitFor(() => expect(api.deleteAutomation).toHaveBeenCalledWith('p1'));
  });
});

describe('같은 실패가 되풀이될 때', () => {
  const C1 = '11111111-1111-4111-8111-111111111111';
  const C2 = '22222222-2222-4222-8222-222222222222';
  const setup = (failureTrigger: boolean) => {
    const createAutomation = vi.fn(async (_input: unknown) => ({}));
    useAppStore.getState().set({
      accounts: { u1: acc('u1', 'alice'), g1: acc('g1', 'fixer', 'agent') },
      channels: [{ id: C1, name: 'task', kind: 'standard' }, { id: C2, name: 'dev', kind: 'standard' }] as never,
    });
    setController({ api: { baseUrl: 'https://c.example.com', failureTrigger, listAutomations: vi.fn(async () => []), createAutomation } } as unknown as Controller);
    render(<AutomationsSettings />);
    return createAutomation;
  };

  it('서버가 받지 않으면 고르는 칸이 없다', async () => {
    setup(false);
    fireEvent.click(await screen.findByText(/새 자동화|\+ /));
    expect(screen.queryByText('같은 실패가 되풀이될 때')).toBeNull();
  });

  it('채널과 부를 에이전트를 고르면 그 둘만 담아 저장한다', async () => {
    const create = setup(true);
    fireEvent.click(await screen.findByText(/새 자동화|\+ /));
    fireEvent.click(await screen.findByText('같은 실패가 되풀이될 때'));
    fireEvent.change(screen.getByLabelText('이름'), { target: { value: '실패 살피기' } });
    fireEvent.change(document.querySelector('textarea')!, { target: { value: '원인을 찾아 줘' } });
    const save = screen.getByText('만들기').closest('button')!;
    fireEvent.click(screen.getByText('#dev', { selector: '[data-testid="automation-watch"]' }));
    expect(save.disabled).toBe(true); // 부를 에이전트가 없으면 저장할 수 없다
    fireEvent.change(screen.getByLabelText('부를 에이전트'), { target: { value: 'fixer' } });
    expect(save.disabled).toBe(false);
    fireEvent.click(save);
    await waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]![0]).toMatchObject({
      body: '@fixer 원인을 찾아 줘', trigger: { kind: 'failure', channelIds: [C2] }, debounceSec: null,
    });
  });

  const saved = (channelIds: string[]) => ({
    id: 'f1', ownerId: 'u1', name: '실패 살피기', channelId: C1, body: '@fixer 봐 줘', trigger: { kind: 'failure', channelIds },
    enabled: true, nextAt: null, debounceSec: null, approvedAt: '2026-12-01T00:00:00Z', proposedBy: null, ingressEnabledAt: null, lastRun: null,
    createdAt: '2026-12-01T00:00:00Z', updatedAt: '2026-12-01T00:00:00Z',
  });
  const show = (api: object) => {
    setup(true);
    cleanup();
    setController({ api: {
      baseUrl: 'https://c.example.com', failureTrigger: true, listAutomations: vi.fn(async () => [saved([C2])]), getAutomation: vi.fn(async () => ({ runs: [] })), ...api,
    } } as unknown as Controller);
    render(<AutomationsSettings />);
  };
  const edit = async () => {
    fireEvent.click(await screen.findByTestId('automation-more'));
    fireEvent.click(screen.getByText('고치기'));
  };

  it('서버가 세기만 하면 부르지 않는다고 먼저 적는다', async () => {
    show({});
    await edit();
    expect(screen.getByText('지금은 세기만 하고 부르지 않는다.')).toBeTruthy();
    cleanup();
    show({ failureTriggerCalls: true });
    await edit();
    expect(screen.getByText(/1시간에 3번/)).toBeTruthy();
    expect(screen.queryByText('지금은 세기만 하고 부르지 않는다.')).toBeNull();
  });

  it('이미 고른 채널이 맨 앞이고, 누르는 동안 자리가 그대로이며, 고른 수가 보인다', async () => {
    show({});
    await edit();
    const order = () => screen.getAllByTestId('automation-watch').map((b) => b.textContent!.replace('✓ ', ''));
    expect(order()).toEqual(['#dev', '#task']);
    expect(screen.getByText(/20개 중 1개 고름/)).toBeTruthy();
    fireEvent.click(screen.getByText('#task', { selector: '[data-testid="automation-watch"]' }));
    fireEvent.click(screen.getAllByTestId('automation-watch')[0]!);
    fireEvent.click(screen.getByText('#dev', { selector: '[data-testid="automation-watch"]' }));
    expect(order()).toEqual(['#dev', '#task']);
    expect(screen.getByText(/20개 중 2개 고름/)).toBeTruthy();
    expect(document.querySelector('textarea')!.placeholder).toBe('원인을 찾아 고칠 방법을 알려 줘');
  });

  it('펼친 칸에 지켜볼 채널 이름이 보인다', async () => {
    show({});
    fireEvent.click(await screen.findByTestId('automation-toggle-details'));
    expect(screen.getByTestId('automation-watched').textContent).toContain('지켜볼 채널#dev');
  });

  it('서버가 세기만 하면 펼친 칸에도 적고, 부르기 시작하면 적지 않는다', async () => {
    show({});
    fireEvent.click(await screen.findByTestId('automation-toggle-details'));
    expect(screen.getByTestId('automation-count-only').textContent).toBe('지금은 세기만 하고 부르지 않는다.');
    cleanup();
    show({ failureTriggerCalls: true });
    fireEvent.click(await screen.findByTestId('automation-toggle-details'));
    expect(screen.getByTestId('automation-watched').textContent).toBe('지켜볼 채널#dev');
    expect(screen.queryByTestId('automation-count-only')).toBeNull();
  });

  it('서버가 세지 않거나 자동화가 꺼져 있으면 「세기만」을 적지 않는다', async () => {
    for (const api of [
      { failureTrigger: false },
      { listAutomations: vi.fn(async () => [{ ...saved([C2]), enabled: false }]) },
    ]) {
      show(api);
      fireEvent.click(await screen.findByTestId('automation-toggle-details'));
      expect(screen.getByTestId('automation-watched').textContent).toBe('지켜볼 채널#dev');
      cleanup();
    }
  });

  it('제안 줄은 펼치지 않아도 지켜볼 채널 이름을 승인 버튼보다 먼저 보인다', async () => {
    const proposal = { ...saved([C2, C1]), enabled: false, approvedAt: null, proposedBy: 'g1' };
    show({ listAutomations: vi.fn(async () => [proposal]) });
    const row = await screen.findByTestId('automation-proposals');
    expect(row.textContent).toContain('같은 실패가 되풀이될 때');
    expect(screen.queryByTestId('automation-details')).toBeNull();
    const watched = screen.getByTestId('automation-watched');
    expect(watched.textContent).toBe('지켜볼 채널#dev, #task');
    expect(watched.compareDocumentPosition(screen.getByRole('button', { name: '승인' })) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('제안 줄의 안내는 세기만 하는 서버에서만 「세기만 한다」고 적는다', async () => {
    const proposal = { ...saved([C2]), enabled: false, approvedAt: null, proposedBy: 'g1' };
    const plain = '승인하기 전에는 아무것도 돌지 않는다. 승인하면 내 이름으로 글이 나간다.';
    const counting = '승인하기 전에는 아무것도 돌지 않는다. 승인해도 지금은 실패를 세기만 한다. 서버에서 부르기를 켜면 그때부터 내 이름으로 글이 나간다.';
    for (const [api, text] of [
      [{}, counting],
      [{ failureTriggerCalls: true }, plain],
      [{ failureTrigger: false }, plain],
      [{ listAutomations: vi.fn(async () => [{ ...proposal, trigger: { kind: 'schedule', cron: '0 9 * * 1', tz: 'Asia/Seoul' } }]) }, plain],
    ] as const) {
      show({ listAutomations: vi.fn(async () => [proposal]), ...api });
      await waitFor(() => expect(screen.getByTestId('automation-proposal-note').textContent).toBe(text));
      cleanup();
    }
  });

  it('승인이 거절되면 까닭을 앱 언어로 적는다', async () => {
    const proposal = { ...saved([C2]), enabled: false, approvedAt: null, proposedBy: 'g1' };
    for (const [status, code, text] of [
      [403, 'watch_channel_hidden', '지켜볼 채널 가운데 볼 수 없는 채널이 있다.'],
      [409, 'failure_trigger_off', '이 서버는 되풀이된 실패를 세지 않는다.'],
    ] as const) {
      show({ listAutomations: vi.fn(async () => [proposal]), approveAutomation: vi.fn(async () => { throw new ApiError(status, code, 'raw english'); }) });
      fireEvent.click(await screen.findByRole('button', { name: '승인' }));
      expect((await screen.findByRole('alert')).textContent).toBe(text);
      cleanup();
    }
  });

  it('비공개·보관된 채널은 이름 옆에 글자로 적고, 목록에 없는 채널만 볼 수 없는 채널이다', async () => {
    const proposal = { ...saved([C1, C2, 'gone']), enabled: false, approvedAt: null, proposedBy: 'g1' };
    show({ listAutomations: vi.fn(async () => [proposal]) });
    act(() => useAppStore.setState({ channels: [
      { id: C1, name: 'ops', kind: 'standard', visibility: 'private', archivedAt: null },
      { id: C2, name: 'old', kind: 'standard', visibility: 'public', archivedAt: '2026-12-01T00:00:00Z' },
    ] as never }));
    await waitFor(() => expect(screen.getByTestId('automation-watched').textContent).toBe('지켜볼 채널🔒ops (비공개), #old (보관됨), (볼 수 없는 채널)'));
    expect(screen.getByTestId('automation-summary').textContent).toContain('→ 🔒ops (비공개)');
  });

  const change = (over: object) => ({
    id: 'e1', automationId: 'f1', proposedBy: 'g1', name: null, body: null, channelId: null, trigger: null, debounceSec: null, createdAt: '2026-12-02T00:00:00Z', ...over,
  });

  it('수정 제안은 바뀌는 칸만 지금 값과 바꿀 값으로 보이고, 본 제안 번호로 승인한다', async () => {
    const approveAutomationEdit = vi.fn(async () => ({}));
    const hook = { ...saved([]), trigger: { kind: 'webhook' }, enabled: false, ingressEnabledAt: '2026-12-01T00:00:00Z' };
    show({
      listAutomations: vi.fn(async () => [hook]), approveAutomationEdit,
      automationEdits: [change({ trigger: { kind: 'failure', channelIds: [C1, C2] }, body: '@fixer 원인을 찾아 줘' })],
    });
    const row = await screen.findByTestId('automation-edit');
    expect(screen.getByTestId('automation-change-watch').textContent).toBe('지켜볼 채널지금없음바꿀 값#task, #dev');
    expect(screen.getByTestId('automation-change-body').textContent).toBe('본문지금@fixer 봐 줘바꿀 값@fixer 원인을 찾아 줘');
    expect(screen.queryByTestId('automation-change-name')).toBeNull();
    expect(screen.queryByTestId('automation-change-target')).toBeNull();
    expect(screen.getByTestId('automation-edit-off')).toBeTruthy();
    expect(screen.getByTestId('automation-edit-key')).toBeTruthy();
    expect(row.textContent).toContain('지금은 세기만 하고 부르지 않는다.');
    // 바뀌는 내용이 [승인]보다 먼저 온다.
    const ok = screen.getByRole('button', { name: '승인' });
    expect(screen.getByTestId('automation-change-body').compareDocumentPosition(ok) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    fireEvent.click(ok);
    await waitFor(() => expect(approveAutomationEdit).toHaveBeenCalledWith('f1', 'e1'));
  });

  it('거절은 제안만 거둔다', async () => {
    const declineAutomationEdit = vi.fn(async () => {});
    show({ declineAutomationEdit, automationEdits: [change({ name: '새 이름' })] });
    fireEvent.click(await screen.findByRole('button', { name: '거절' }));
    await waitFor(() => expect(declineAutomationEdit).toHaveBeenCalledWith('f1', 'e1'));
  });

  it('본 뒤에 제안이 바뀌었으면 까닭을 적고 새 내용을 보인다', async () => {
    const api = {
      baseUrl: 'https://c.example.com', failureTrigger: true, automationEdits: [change({ name: '첫 이름' })],
      listAutomations: vi.fn(async () => [saved([C2])]),
      approveAutomationEdit: vi.fn(async () => { getController().api.automationEdits = next as never; throw new ApiError(409, 'edit_changed', 'raw english'); }),
    };
    let next = [change({ id: 'e2', name: '둘째 이름' })];
    show(api);
    fireEvent.click(await screen.findByRole('button', { name: '승인' }));
    await waitFor(() => expect(screen.getByTestId('automation-edit').textContent).toContain('둘째 이름'));
    expect(screen.getByRole('alert').textContent).toContain('그 사이 제안이 바뀌었거나 이미 처리됐다.');
    // 제안이 아예 사라졌으면 까닭은 그 자동화의 줄에 남는다.
    next = [];
    fireEvent.click(screen.getByRole('button', { name: '승인' }));
    await waitFor(() => expect(screen.queryByTestId('automation-edit')).toBeNull());
    expect(screen.getByRole('alert').textContent).toContain('이미 처리됐다.');
  });

  it('수정 제안을 모르는 서버에서는 줄이 서지 않는다', async () => {
    show({});
    await screen.findByTestId('automation-row');
    expect(screen.queryByTestId('automation-proposals')).toBeNull();
  });

  it('부를 에이전트를 바꾸면 맨 앞 이름만 바뀐다', () => {
    expect(withLeadingHandle('@fixer 봐 줘 @alice', 'debug')).toBe('@debug 봐 줘 @alice');
    expect(withLeadingHandle('봐 줘', 'debug')).toBe('@debug 봐 줘');
    expect(leadingHandle('봐 줘 @fixer')).toBe('');
  });
});
