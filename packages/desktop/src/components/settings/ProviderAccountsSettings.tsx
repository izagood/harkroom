/**
 * 설정 > **제공업체 계정**(2026-09-28). 하네스마다 한 칸이 세로로 쌓인다 — 데몬 하네스 등록부(`accountsHarnesses`)의
 * 줄마다 같은 풀 UI(`HarnessAccountsSection`, H11b 2026-12-09), 그 뒤에 등록부 밖 OpenCode·Cursor(표시만).
 *
 * 한 화면에 모은 이유: 계정은 "이 기기에서 어느 로그인으로 에이전트를 돌리나"라는 **한 질문**
 * 이고, 하네스마다 설정 항목을 따로 두면 사람은 codex 계정을 claude 화면 옆에서 찾지 못한다.
 * 섹션 id 는 `claude-accounts` 그대로다 — 저장된 마지막 섹션·딴 화면의 배선이 그 값을 들고 있다.
 */
import { useEffect, useState } from 'react';

import { useT } from '../../i18n/useT';
import { FALLBACK_HARNESSES, hasHarnessAccountsSurface, listHarnesses, type HarnessSpec } from '../../lib/harnessAccounts';
import { HarnessAccountsSection } from './ClaudeAccountsSettings';
import { CursorAccountsCard, OpenCodeAccountsCard } from './ProviderInfoCards';
import { SettingsPage } from './primitives';

// 통째 문자열로 적는다 — 조각으로 이으면 Tailwind 가 CSS 를 만들지 않는다.
// `ProviderSection` 의 `border-b py-8 first:pt-0 last:border-b-0` 은 칸이 세로로 쌓이는 것을 전제한 규칙이다. 격자 안에서는
// 칸 사이를 격자가 맡는다 — 칸의 세로 여백·밑줄을 끄고(`[&>section]:py-0 border-b-0`), 줄 사이는 `gap-y-8`,
// Claude 칸과의 사이는 그 칸의 밑줄 + 격자 `pt-8` 로 한 번만 선다(designer #1274 수정 1: 2·3단에서 Codex 제목만 솟고,
// 1단에서 Codex 가 Claude 밑줄에 붙고, Cursor 에만 밑줄이 없었다).
const PROVIDER_GRID = 'grid grid-cols-1 items-start gap-x-6 gap-y-8 pt-8 [&>section]:border-b-0 [&>section]:py-0 @min-[1100px]/settings:grid-cols-2 @min-[1700px]/settings:grid-cols-3';

export function ProviderAccountsSettings({ onOpenAgent }: { onOpenAgent?: (agentId: string) => void } = {}) {
  const t = useT();
  // 등록부는 데몬이 정본이다(K2). 답이 오기 전·옛 데몬이면 H11a 전과 같은 두 칸(claude·codex)을 그린다.
  const [harnesses, setHarnesses] = useState<readonly HarnessSpec[]>(FALLBACK_HARNESSES);
  useEffect(() => {
    if (!hasHarnessAccountsSurface()) return;
    let dead = false;
    void listHarnesses().then((rows) => { if (!dead) setHarnesses(rows); });
    return () => { dead = true; };
  }, []);
  const [first, ...rest] = harnesses;
  return (
    <SettingsPage section="claude-accounts" description={t('providerAccounts.page.subtitle')} layout="list">
      {/* 첫 하네스(claude)는 계정끼리 숫자를 견주는 표라 꽉 찬 폭을 쓴다. 나머지 하네스 칸은 넓은 창에서 2·3단으로 선다
          (설정 폭 시안 v1 list) — 같은 풀 UI 지만 계정 몇 줄뿐이라 2200px 로 늘이면 이름과 단추가 멀어진다. */}
      {first && <HarnessAccountsSection key={first.harness} spec={first} embedded onOpenAgent={onOpenAgent} />}
      <div data-testid="provider-accounts-grid" className={PROVIDER_GRID}>
        {rest.map((spec) => (
          <HarnessAccountsSection key={spec.harness} spec={spec} embedded onOpenAgent={onOpenAgent} />
        ))}
        <OpenCodeAccountsCard />
        <CursorAccountsCard />
      </div>
    </SettingsPage>
  );
}
