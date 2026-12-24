/**
 * 설정 > **제공업체 계정**(2026-09-28). 하네스마다 **탭 하나**다(실행 자격 화면 개선 P4, 2026-12-10) — 오퍼레이터 하네스
 * 등록부(`accountsHarnesses`)의 줄마다 같은 풀 UI(`HarnessAccountsSection`, 풀은 하네스와 상관없이 같은 `PoolCard`), 그 뒤에
 * 등록부에 없는 OpenCode(표시만 — 등록부가 그 하네스를 주면 풀 탭이 대신한다). 서버에서 꺼 둔 하네스는 등록부가 줘도 탭을 세우지 않는다. 앞판은 하네스 칸이 세로·격자로 섞여 쌓여 하네스마다 모양이 달라 보였다.
 *
 * 한 화면에 모은 이유: 계정은 "이 기기에서 어느 로그인으로 에이전트를 돌리나"라는 **한 질문**
 * 이고, 하네스마다 설정 항목을 따로 두면 사람은 codex 계정을 claude 화면 옆에서 찾지 못한다.
 * 섹션 id 는 `claude-accounts` 그대로다 — 저장된 마지막 섹션·딴 화면의 배선이 그 값을 들고 있다.
 */
import { useEffect, useState, type KeyboardEvent } from 'react';

import { useT } from '../../i18n/useT';
import { FALLBACK_HARNESSES, hasHarnessAccountsSurface, listHarnesses, type HarnessSpec } from '../../lib/harnessAccounts';
import { HarnessAccountsSection } from './ClaudeAccountsSettings';
import { harnessOpen, useExtraHarnesses } from '../../lib/extraHarnesses';
import { harnessName } from './ExecKeyForms';
import { OpenCodeAccountsCard } from './ProviderInfoCards';
import { SettingsPage } from './primitives';

/** 표시만 하는 탭. 등록부에 같은 하네스가 있으면 세우지 않는다 — 옛 오퍼레이터는 opencode 를 등록부로 주지 않는다. */
const INFO_TABS = [
  { id: 'opencode', label: 'OpenCode', Card: OpenCodeAccountsCard },
] as const;

export function ProviderAccountsSettings({ onOpenAgent }: { onOpenAgent?: (agentId: string) => void } = {}) {
  const t = useT();
  // 등록부는 오퍼레이터가 정본이다(K2). 답이 오기 전·옛 오퍼레이터면 H11a 전과 같은 두 탭(claude·codex)을 그린다.
  const [registry, setHarnesses] = useState<readonly HarnessSpec[]>(FALLBACK_HARNESSES);
  useEffect(() => {
    if (!hasHarnessAccountsSurface()) return;
    let dead = false;
    void listHarnesses().then((rows) => { if (!dead) setHarnesses(rows); });
    return () => { dead = true; };
  }, []);
  const extraOn = useExtraHarnesses();
  const harnesses = registry.filter((h) => harnessOpen(h.runnerHarness, extraOn));
  const infoTabs = INFO_TABS.filter((x) => harnessOpen(x.id, extraOn) && !harnesses.some((h) => h.harness === x.id));
  const tabs: { id: string; label: string }[] = [
    ...harnesses.map((h) => ({ id: h.harness, label: harnessName(h.runnerHarness) })),
    ...infoTabs.map(({ id, label }) => ({ id, label })),
  ];
  const [picked, setPicked] = useState<string | null>(null);
  // 고른 탭이 등록부에서 사라졌으면(옛 오퍼레이터로 돌아감) 첫 탭으로 간다.
  const tab = picked && tabs.some((x) => x.id === picked) ? picked : tabs[0]!.id;
  const spec = harnesses.find((h) => h.harness === tab);
  const InfoCard = infoTabs.find((x) => x.id === tab)?.Card;
  const onKey = (e: KeyboardEvent<HTMLButtonElement>, i: number) => {
    const step = e.key === 'ArrowRight' ? 1 : e.key === 'ArrowLeft' ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    const next = tabs[(i + step + tabs.length) % tabs.length]!;
    setPicked(next.id);
    document.getElementById(`provider-tab-${next.id}`)?.focus();
  };
  return (
    <SettingsPage section="claude-accounts" description={t('providerAccounts.page.subtitle')} layout="list">
      <div role="tablist" aria-label={t('providerAccounts.tabs.aria')} className="mb-6 flex flex-wrap border-b border-border">
        {tabs.map((x, i) => (
          <button
            key={x.id}
            type="button"
            role="tab"
            id={`provider-tab-${x.id}`}
            aria-selected={tab === x.id}
            aria-controls="provider-tab-panel"
            tabIndex={tab === x.id ? 0 : -1}
            data-testid={`provider-tab-${x.id}`}
            onClick={() => setPicked(x.id)}
            onKeyDown={(e) => onKey(e, i)}
            className={`border-b-2 px-3 py-2 ${tab === x.id ? 'border-fg font-semibold text-fg' : 'border-transparent text-fg-muted hover:text-fg'}`}
          >
            {x.label}
          </button>
        ))}
      </div>
      <div role="tabpanel" id="provider-tab-panel" aria-labelledby={`provider-tab-${tab}`} data-testid="provider-tab-panel">
        {spec && <HarnessAccountsSection key={spec.harness} spec={spec} embedded onOpenAgent={onOpenAgent} />}
        {InfoCard && <InfoCard />}
      </div>
    </SettingsPage>
  );
}
