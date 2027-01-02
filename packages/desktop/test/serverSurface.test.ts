// **앱이 새 서버 표면에 기대면, 그 PR 에서 호환 하한을 정해야 한다** — 잊을 수 없게.
//
// `MIN_SERVER_VERSION`(shared/src/compat.ts)은 손으로 올린다. 자동으로 따라 오르면 "늘 켜진
// 경고"가 되기 때문이다(#756). 그런데 그 규칙에 장치가 없어서 하한이 #756 뒤로 한 번도 안
// 올랐다 — 그 사이 앱은 `POST /accounts/agents/:id/restart`(v0.3.14) 같은 표면에 새로
// 기댔고, 서버 v0.3.9 앞에서 [재시작]이 404 로 죽는데도 화면은 "요구 버전은 넘는다"고 말했다.
//
// 이 파일은 판단을 대신하지 않는다. **판단할 순간을 PR 로 끌어온다:**
//   1. `api.ts` 가 부르는 표면은 전부 `serverSurface.json` 에 있다 — 새 표면이면 빨개진다.
//      그 자리에서 `since`(그 라우트가 **서버에** 처음 들어간 릴리스)를 적는다.
//   2. 하한은 `since` 의 최댓값보다 낮을 수 없다 — 적어 놓고 안 올리면 빨개진다.
//   3. 더는 안 부르는 표면은 json 에서도 지운다 — 남으면 하한을 근거 없이 붙잡는다.
//
// **서버 데이터로만 드러나는 표면**(`serverSurfaceGated.json`): 앱이 그 라우트를 부르는 자리가 **새 서버만 싣는 값**이 있을 때만
// 그려지면(예: 권한 카드의 `meta.permissionRequest.once` → [이번 한 번 머지] → `approve-once`), 옛 서버 앞에서는 부를 길 자체가
// 없다 — 하한을 올릴 근거가 아니다. 그런 표면은 여기 적고 `since` 를 남기되 하한 판정(2)에서는 뺀다. 목록·모양 판정(1·3)은 같다.
// 부르는 자리가 서버 값 없이도 그려지면 이 파일에 넣지 마라 — 그건 그냥 새 표면이다.
// 예외 하나: **없으면 스스로 물러나는 읽기**(`GET /threads/:p/turns` — 404 면 다시 묻지 않고 옛 판정으로 그린다, `threadTurns.ts`).
// 옛 서버 앞에서도 화면이 같은 뜻으로 서므로 하한을 올릴 근거가 아니다. 물러나는 길은 시험으로 못 박아 둔다(`threadTurns.test.tsx`).
// `GET /threads/:p/work`(작업 서랍)도 같다 — 404 면 다시 묻지 않고 서랍 맨 위에 한 줄로 말한 뒤 턴·카드·예약으로 그린다(`threadPanelProgress.test.tsx`).
// `GET /threads/:p/progress`(다른 스레드에서 하는 일)도 같다 — 404 면 다시 묻지 않고 줄을 세우지 않는다(`elsewhereLines.test.tsx`).
// `GET /channels/:p/progress`(목록의 상태)도 같다 — 404 면 다시 묻지 않고 목록은 옛 상태를 그린다(`channelElsewhere.test.tsx`).
// `/exec/credentials…`·`…/agent-credentials…`(CR7 쓸 자격)도 같다 — 읽기가 실패하면 자격 칸은 「불러오지 못했다」 한 줄, 스레드 자격 칩은 안 그리고, 쓰기는 읽은 뒤에만 부른다(`execCredentials.test.tsx`).
// `…/exec/agents/:p/keys`·`…/keys/:p/value`(RT3 키 한 칸 넣기·바꾸기)도 같다 — 단추는 자격 목록을 읽은 뒤에만 서고, 옛 서버의 404·405 는 「서버가 이 기능을 아직 모른다」 한 줄로 끝난다(`execKeyForms.test.tsx`).
// `PUT·DELETE /threads/:p/title`(스레드 제목 고치기)도 같다 — 옛 서버의 404·405 는 입력칸 옆 「서버가 이 기능을 아직 몰라요」 한 줄로 끝나고 보이는 제목은 규칙 제목 그대로다(`ThreadTitleLine.tsx`).
// `…/allowed-operators` 셋(MO6 추가로 돌릴 기기)도 같다 — 읽기가 404·403·`mode` 없음이면 절을 그리지 않고, 더하기·빼기는 읽기가 `mode: 'on'` 을 준 뒤에만 부른다(`ExtraDevicesSection.test.tsx`).
// `…/harnesses`(X5a 하네스 집합 읽기)도 같다 — 옛 서버 앞(404)에서도 화면이 같은 뜻으로 선다.
// `…/threads/:p/results`(s132 D 결과물 탭)도 같다 — 404 면 다시 묻지 않고 「서버 업데이트가 필요하다」 한 줄로 물러난다(`threadResults.test.tsx`).
// `POST /messages/previews`·`POST /attachments/meta`(P2 앱 안 링크 칩)도 같다 — 404 면 그 세션은 다시 묻지 않고 지금처럼 맨 링크로 그린다(`refChips.test.tsx`).
// `/threads/:p/continuation` 셋(C8 스레드 이어 가기)도 같다 — 읽기가 실패하면 [이어 가기] 버튼·띠를 그리지 않고, 잇기·풀기는 읽은 뒤에만 부른다(`threadContinuation.test.tsx`).
// `…/memory-cleanup` 넷도 같다 — 읽기가 404 면 카드를 그리지 않고, 고치기는 읽은 뒤에만 부른다(`memoryCleanupSettings.test.tsx`).
// `/shared-instructions…`(공통 지시문)도 같다 — 읽기가 404 면 「서버 업데이트가 필요하다」 한 줄로 물러나고, 나머지는 읽은 뒤에만 부른다(`sharedInstructions.test.tsx`).
// `…/permission-requests/:p/work`(어느 일에 더하는 카드인지)도 같다 — 새 서버가 표지를 단 카드에서만 묻고, 실패하면 이름과 더하기 버튼을 그리지 않는다(`mandateLineCard.test.tsx`).
// `/exec/keys…` 여섯(한곳에서 다루는 API 키)도 같다 — 읽기가 404 면 에이전트를 골라 넣는 옛 길로 물러나고, 나머지는 읽기가 답한 뒤에만 부른다(`execKeysSection.test.tsx`).
// `…/agents/:p/devices`(그 키를 쓸 기기 고르기)도 같다 — 줄 상태가 `keyDevices` 를 실을 때만 버튼이 선다(`keyDevicesForm.test.tsx`).
// `/exec/keys/:p/settings` 둘(넣은 키의 설정 고치기)도 같다 — 읽기가 404 면 폼은 키 값만 바꾸는 옛 길로 물러나고, 고치기는 읽기가 답한 뒤에만
// 부른다(`connectionKeys.test.tsx`).
// `PUT /exec/keys/:p/models`(등록하며 받은 모델 목록 적기)도 같다 — 404 면 `false` 로 물러나고 목록은 다음 턴에 온다(`keyModelsFetch.test.ts`).
// `…/credential-preference` 둘(선호 연결)도 같다 — 읽기가 404·409·403 이면 칸을 그리지 않고, 쓰기는 읽은 뒤에만 부른다(`preferConnection.test.tsx`).
// `PUT /inbox/today/seen`(「내 차례」 카드별 봤음)도 같다 — 새로 온 카드가 화면에 머물 때만 부르고, 옛 서버의 400·404 면 그 세션은 다시 보내지 않는다(`myTurn.test.tsx`).
// `…/use-grants` 다섯(사용 허용)도 같다 — 읽기가 404 면 옛 「누가 부를 수 있나」로 서고, 나머지는 읽은 뒤에만 부른다(`useGrants.test.tsx`).
// `GET /secret-grants/mine`·`…/paused-grants`(비밀 허락 정지 카드)도 같다 — 앞의 것은 새 서버가 세운 카드에서만 부르고(설정의 확인 창은 실패하면 칸 이름만 보인다),
// 뒤의 것은 404 면 지금 실패 카드 그대로다(`grantPause.test.tsx`).
// `DELETE …/grants/by-id/:p` 는 새 서버만 싣는 칸(`principal`·`hidden`)이 있는 줄에서만 부른다.
// `/agent-roles/:p` 셋(에이전트의 역할)도 같다 — 읽기가 404 면 절을 그리지 않고, 나머지는 읽은 뒤에만 부른다(`agentRole.test.tsx`).
// `/mcp-logins…` 다섯(서버가 맡는 MCP 로그인)도 같다 — 읽기가 404 면 기기마다 로그인하는 지금 화면으로 서고, 나머지는 읽은 뒤에만 부른다
// (`mcpServerLogin.test.tsx`).
// `/automations/:p/edits/:p…` 둘(수정 제안 승인·거절)도 같다 — 새 서버만 싣는 `edits` 의 줄에서만 부른다(`automation.test.tsx`).
// `/setting-approvals/:p` 둘(설정 변경의 승인 카드)은 새 서버만 세우는 카드(`permissionRequest.kind: 'setting'`)에서만 부른다.
// `/setting-delegates`·`/setting-changes…` 여섯(설정 변경 화면)도 같다 — 읽기가 404 면 목차에 줄을 세우지 않고, 나머지는 그 화면에서만 부른다
// (`settingChanges.test.tsx`).
// `/exec/credentials/:p/account-side`(회사·개인 표시)도 같다 — `/setting-delegates` 가 켜졌다고 답한 서버에서만 표시를 그리고 부른다(`accountSide.test.tsx`).
// `/accounts/me/provider-usage…` 셋과 `/operators/:p/usage-upload`(내 모든 기기의 AI 사용량)도 같다 — 읽기가 404 이거나 답에 `needsNotice` 가 없으면 앞 화면
// 그대로 서고, 나머지는 읽기가 답한 뒤에만 부른다(`allUsageScreen.test.tsx`).
// `/accounts/me/key-usage`(API 키 사용량)도 같다 — 읽기가 404 면 키 줄이 앞 모습 그대로 선다(`keyUsageScreen.test.tsx`).
// `/exec/agents/:p/device` 둘과 `/device-lines…` 셋(도는 기기 고르기)도 같다 — 읽기가 403·404·409 면 지금 화면 그대로 서고, 나머지는 읽은 뒤에만
// 부른다(`devicePick.test.tsx`).
// `/skills/:p/confirm`·`/restore`(에이전트가 바로 쓴 스킬의 확인)도 같다 — 새 서버만 싣는 `unconfirmedAt` 이 있는 줄에서만 부른다(`skillConfirm.test.tsx`).
//
// **아직 서버에 없는 표면**은 `serverSurfaceGated.json` 에 가짜 번호 대신 `"unreleased"` 로 적는다. 서버 소스에 그 라우트가 들어오는 순간
// 빨개진다 — 그 PR 에서 실제 번호로 바꾼다. 릴리스가 나온 뒤가 아니라 들어올 때 잡는 까닭: 릴리스 뒤에 잡으면 그 PR 과 상관없는 main 과
// 모든 PR 이 함께 빨개진다. `serverSurface.json` 에는 못 쓴다(하한을 정할 수 없다).
//
// **못 잡는 것:** 있던 라우트에 필드를 더하는 것(#797 `PATCH /channels/:id` 의 `name` —
// 낡은 서버는 zod strip 으로 조용한 200 을 준다). 그건 여전히 PR 작성자 몫이다.
import { describe, expect, it } from 'vitest';
import { readFileSync, readdirSync } from 'node:fs';
import * as path from 'node:path';
import { MIN_SERVER_VERSION, compareRelease } from '@harkroom/shared';
import { extractServerRoutes, extractServerSurface } from './serverSurface';

const API_TS = path.resolve(__dirname, '../src/lib/api.ts');
const surface = JSON.parse(
  readFileSync(path.resolve(__dirname, 'serverSurface.json'), 'utf8'),
) as Record<string, string>;
const gated = JSON.parse(
  readFileSync(path.resolve(__dirname, 'serverSurfaceGated.json'), 'utf8'),
) as Record<string, string>;
const listed: Record<string, string> = { ...surface, ...gated };
const called = extractServerSurface(readFileSync(API_TS, 'utf8'));

const UNRELEASED = 'unreleased';
const SERVER_SRC = path.resolve(__dirname, '../../../crates/harkroom-server/src');
const served = new Set(
  readdirSync(SERVER_SRC, { recursive: true, encoding: 'utf8' })
    .filter((f) => f.endsWith('.rs'))
    .flatMap((f) => extractServerRoutes(readFileSync(path.join(SERVER_SRC, f), 'utf8'))),
);
/** 릴리스가 올리는 판(`sync-version.mjs`) — 지금 나와 있는 마지막 번호이거나, 이 커밋으로 나갈 번호다. */
const treeVersion = (JSON.parse(
  readFileSync(path.resolve(__dirname, '../src-tauri/tauri.conf.json'), 'utf8'),
) as { version: string }).version;
const nextVersion = treeVersion.replace(/\d+$/, (n) => String(Number(n) + 1));

describe('서버 표면 ↔ 호환 하한', () => {
  it('뽑기가 실제로 무언가를 뽑는다 (정규식이 조용히 0 개가 되지 않게)', () => {
    expect(called.length).toBeGreaterThan(50);
    expect(called).toContain('GET /healthz');
    expect(called).toContain('POST /accounts/agents/:p/restart');
  });

  it('api.ts 가 부르는 표면은 전부 serverSurface.json 에 있다', () => {
    const missing = called.filter((e) => !(e in listed));
    expect(
      missing,
      '새 서버 표면이다. test/serverSurface.json 에 "그 라우트가 서버에 들어간 릴리스"를 since 로 적고,\n'
      + '그 값이 MIN_SERVER_VERSION 보다 높으면 packages/shared/src/compat.ts 의 하한과 표를 함께 올려라.',
    ).toEqual([]);
  });

  it('json 에만 남은 표면은 없다', () => {
    const stale = Object.keys(listed).filter((e) => !called.includes(e));
    expect(stale, '더는 부르지 않는 표면이다 — serverSurface.json 에서 지워라').toEqual([]);
  });

  it('since 는 전부 X.Y.Z 다(아직 서버에 없는 gated 표면만 "unreleased")', () => {
    const bad = Object.entries(listed)
      .filter(([e, v]) => compareRelease(v, v) === null && !(gated[e] === UNRELEASED && v === UNRELEASED));
    expect(bad).toEqual([]);
    expect(Object.entries(surface).filter(([, v]) => v === UNRELEASED)).toEqual([]);
  });

  it('since 는 다음 릴리스보다 높지 않다 (0.5.999 같은 가짜 번호를 막는다)', () => {
    const fake = Object.entries(listed).filter(([, v]) => (compareRelease(v, nextVersion) ?? 0) > 0);
    expect(fake, `아직 나오지 않은 번호다(다음은 ${nextVersion}) — 서버에 없는 표면이면 "unreleased" 로 적어라`).toEqual([]);
  });

  it('이미 나온 gated 표면은 서버 소스에 있다 (라우트 뽑기가 조용히 비지 않게)', () => {
    const released = Object.entries(gated).filter(([, v]) => v !== UNRELEASED).map(([e]) => e);
    expect(released.length).toBeGreaterThan(50);
    expect(
      released.filter((e) => !served.has(e)),
      '서버 소스에서 이 라우트를 못 찾았다 — 선언 모양이 바뀌었으면 extractServerRoutes 를, 서버에서 빠졌으면 앱의 호출을 고쳐라',
    ).toEqual([]);
  });

  it('서버에 들어온 표면은 "unreleased" 로 남지 않는다', () => {
    const landed = Object.entries(gated).filter(([e, v]) => v === UNRELEASED && served.has(e)).map(([e]) => e);
    expect(
      landed,
      `서버에 이 라우트가 있다 — serverSurfaceGated.json 의 "unreleased" 를 처음 들어간 릴리스로 바꿔라(이 PR 이 더했으면 다음 번호 ${nextVersion})`,
    ).toEqual([]);
  });

  it('서버 데이터로만 드러나는 표면은 일반 표에 겹치지 않는다', () => {
    expect(Object.keys(gated).filter((e) => e in surface)).toEqual([]);
  });

  it('MIN_SERVER_VERSION 은 since 의 최댓값보다 낮지 않다(서버 데이터로만 드러나는 표면은 뺀다)', () => {
    const [top, needs] = Object.entries(surface)
      .map(([e, v]) => [v, e] as const)
      .reduce((a, b) => (compareRelease(b[0], a[0])! > 0 ? b : a));
    expect(
      compareRelease(MIN_SERVER_VERSION, top)! >= 0,
      `${needs} 는 서버 v${top} 이상이 있어야 돈다 — MIN_SERVER_VERSION(${MIN_SERVER_VERSION})을 올려라`,
    ).toBe(true);
  });
});
