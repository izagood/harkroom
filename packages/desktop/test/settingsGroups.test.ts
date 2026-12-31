import { describe, it, expect, vi, afterEach } from 'vitest';

/**
 * 설정 목차는 **"누구에게 적용되나"** 다섯 묶음이다(설정 10판). 묶음 이름이 곧 범위라, 줄 하나가
 * 엉뚱한 묶음에 서면 그 약속이 깨진다 — 전에는 이 기기 설정(연결)이 `개인` 에, 워크스페이스
 * 전체(초대)와 이 기기(업데이트)가 `앱` 에 섞여 있었다(designer L2).
 */
afterEach(() => { vi.unstubAllEnvs(); vi.resetModules(); });

describe('설정 목차 다섯 묶음 (설정 10판)', () => {
  it('나 · 이 앱 · 에이전트 · 실행 환경 · 커뮤니티 순서이고, 줄마다 정해진 묶음에 선다', async () => {
    const { SETTINGS_GROUPS } = await import('../src/components/settings/sections');
    const byGroup = Object.fromEntries(SETTINGS_GROUPS.map((g) => [g.id, g.items.map((i) => i.id)]));
    expect(SETTINGS_GROUPS.map((g) => g.id)).toEqual(['me', 'app', 'agents', 'runtime', 'workspace']);
    expect(byGroup.me).toEqual(['profile', 'secrets']);
    expect(byGroup.app).toEqual(['notifications', 'appearance', 'communities', 'updates']);
    expect(byGroup.runtime).toEqual(['operators', 'claude-accounts']);
    expect(byGroup.workspace).toEqual(['workspace', 'invite', 'integrations']);
    expect(byGroup.agents!.filter((id) => id !== 'gallery'))
      .toEqual(['agents', 'shared-instructions', 'skills', 'automations', 'setting-changes']);
  });

  /** 예전 자리로 바로 가던 링크 — 합쳐진 화면의 맞는 탭이 열려야 한다. */
  it('옛 자리는 합쳐진 화면의 맞는 탭으로 열린다', async () => {
    const { sectionFrom, isSectionId } = await import('../src/components/settings/sections');
    expect(sectionFrom('handle-groups')).toEqual({ section: 'invite', tab: 'groups' });
    expect(sectionFrom('invite')).toEqual({ section: 'invite' });
    expect(sectionFrom('integrations')).toEqual({ section: 'integrations' });
    expect(sectionFrom('workspace-cleanup')).toEqual({ section: 'operators', tab: 'cleanup' });
    expect(isSectionId('handle-groups')).toBe(false);
    // 객체의 물려받은 이름이 자리로 읽히지 않는다.
    expect(sectionFrom('constructor')).toEqual(sectionFrom(undefined));
  });

  /** 한 줄이 두 묶음에 서거나 빠지면 그 페이지로 가는 길이 둘이거나 없다. */
  it('줄은 한 번씩만 선다', async () => {
    const { SETTINGS_GROUPS } = await import('../src/components/settings/sections');
    const ids = SETTINGS_GROUPS.flatMap((g) => g.items.map((i) => i.id));
    expect(new Set(ids).size).toBe(ids.length);
  });

  /** 개발자용 갤러리는 배포 빌드의 목차에 서지 않는다(designer L1). 화면 자체는 남는다. */
  it('배포 빌드에서는 Component gallery 가 목차에 없고, 개발 빌드에서는 맨 끝에 선다', async () => {
    vi.stubEnv('DEV', false);
    vi.resetModules();
    const prod = await import('../src/components/settings/sections');
    expect(prod.SETTINGS_GROUPS.flatMap((g) => g.items.map((i) => i.id))).not.toContain('gallery');
    expect(prod.isSectionId('gallery')).toBe(false);

    vi.unstubAllEnvs();
    vi.resetModules();
    const dev = await import('../src/components/settings/sections');
    const agents = dev.SETTINGS_GROUPS.find((g) => g.id === 'agents')!;
    expect(agents.items[agents.items.length - 1]!.id).toBe('gallery');
  });
});
