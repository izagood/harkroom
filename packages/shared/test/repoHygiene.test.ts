import { describe, it, expect } from 'vitest';
import { readFileSync, existsSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const ROOT = join(import.meta.dirname, '../../..');

/**
 * 코드가 사는 최상위 디렉터리들.
 *
 * **왜 둘인가:** `apps/` 가 생겼다(`apps/mobile` — Flutter 모바일 클라이언트). pnpm 워크스페이스
 * 밖이라 `pnpm -r test` 도 `pnpm -r typecheck` 도 거기를 보지 않는다. 그러면 이 파일의
 * 회귀선이 **저장소 전체에 대해 도는 유일한 검사**가 되는데, 훑는 곳이 `packages/` 하나면
 * `apps/` 의 위반은 **조용히 초록으로 지나간다.**
 *
 * 나중에 나머지 패키지도 `apps/` 로 옮겨 갈 예정이라(계획은 보류 중) 그때도 이 상수 하나만
 * 맞으면 된다 — 훑을 곳을 한 자리에 모아 두는 이유다.
 */
const CODE_ROOTS = ['apps', 'packages'] as const;

function getRoot(): string {
  return ROOT;
}

describe('repo hygiene', () => {
  describe('LICENSE', () => {
    it('exists at root', () => {
      const licensePath = join(getRoot(), 'LICENSE');
      expect(existsSync(licensePath), 'LICENSE file should exist at repository root').toBe(true);
    });

    it('contains Apache License 2.0', () => {
      const licensePath = join(getRoot(), 'LICENSE');
      const content = readFileSync(licensePath, 'utf-8');
      expect(content, 'LICENSE should contain "Apache License"').toContain('Apache License');
      expect(content, 'LICENSE should contain "Version 2.0"').toContain('Version 2.0');
    });

    it('contains copyright notice', () => {
      const licensePath = join(getRoot(), 'LICENSE');
      const content = readFileSync(licensePath, 'utf-8');
      expect(content, 'LICENSE should contain copyright notice').toContain('Copyright 2026 izagood');
    });
  });

  describe('HANDOFF file removal', () => {
    it('HANDOFF-issue-fixes.md does not exist', () => {
      const handoffPath = join(getRoot(), 'HANDOFF-issue-fixes.md');
      expect(existsSync(handoffPath), 'HANDOFF-issue-fixes.md should be deleted').toBe(false);
    });
  });

  describe('README', () => {
    it('headings contain no Korean', () => {
      const readmePath = join(getRoot(), 'README.md');
      const content = readFileSync(readmePath, 'utf-8');
      // /g \ub97c \ubd99\uc774\uba74 test() \uac00 lastIndex \ub97c \ub4e4\uace0 \ub2e4\ub140 \ub450 \ubc88\uc9f8 \ud55c\uae00 \uc81c\ubaa9\uc744 \ub193\uce5c\ub2e4 \u2014 \ubd99\uc774\uc9c0 \ub9c8\ub77c.
      const koreanRegex = /[\uac00-\ud7af\u1100-\u11ff\u3130-\u318f]/;
      const lines = content.split('\n');
      const headingLines = lines.filter(line => /^#{1,6}\s/.test(line));
      const koreanInHeadings = headingLines.filter(line => koreanRegex.test(line));
      expect(
        koreanInHeadings.length,
        `README headings should not contain Korean. Found in: ${koreanInHeadings.join(', ')}`
      ).toBe(0);
    });
  });

  /**
   * **실제 사람의 계정·인프라 정보가 저장소에 남지 않는다** (2026-09-08).
   *
   * 무엇이 있었나: 계정 풀 기능을 만들면서 실측 결과를 설계 문서에 적었고, 그 안에 개발
   * 머신의 **실제 이메일과 조직 이름**이 들어갔다(`docs/specs/2026-09-08-...` 두 줄).
   * PR 본문에도 같은 값이 실렸다. 사용자가 그것을 발견해 지적했다.
   *
   * 왜 회귀선이 필요한가: 그 실수는 **악의 없이, 정확히 좋은 의도에서** 났다 — "실측을
   * 적어라"는 이 저장소의 규율이 값을 그대로 붙이게 만든다. 규율은 유지하고, 값만 못
   * 들어오게 막는 자리가 여기다.
   *
   * 판정은 **도메인**으로 한다. 이름·핸들은 저장소 전체에 정당하게 등장하고(작성자, 브랜치,
   * 커밋, 픽스처의 `handle`) 그것을 금지하면 이 테스트가 자기 근거 때문에 빨개진다. 반면
   * 이메일 도메인과 호스트는 코드·문서에 실제 값으로 있을 이유가 없다.
   *
   * **금지가 아니라 허용으로 센다** (2026-09-08, 두 번째). 사내 주소 한 줄이 설계 문서에
   * 남아 초록으로 통과했다. 첫 수습은 그 호스트를 금지 목록에 적는 것이었는데, 그러자
   * **이 파일이 유출본이 됐다** — 공개 저장소에서 "감출 값 목록"만큼 잘 읽히는 자리가
   * 없다. 사용자가 그것을 지적했다.
   *
   * 그래서 방향을 뒤집었다: 문서·소스에 나오는 **모든** URL 호스트와 이메일 도메인을 모아
   * **예약·예시 도메인과 공개 문서 링크만 통과**시킨다. 이 방향이면 (1) 감출 값을 여기
   * 적지 않아도 되고, (2) 아직 새지 않은 주소까지 걸린다 — 금지 목록은 이미 샌 것만 막는다.
   *
   * 되돌려 RED: 아무 문서에 실제 이메일 한 줄이나 사내 주소 한 줄을 넣으면 빨개진다.
   */
  describe('실제 계정·인프라 정보가 없다', () => {
    /**
     * 통과시키는 도메인. 여기 없는 호스트·이메일 도메인이 나오면 빨개진다.
     * 새 공개 도메인은 **여기 한 줄 추가**로만 들어온다(리뷰에 그대로 드러난다).
     */
    const 허용도메인 = [
      /^localhost$/i,
      /\.localhost$/i,
      /^example\.(?:com|net|org)$/i,
      /\.example\.(?:com|net|org)$/i,
      /\.example$/i, // RFC 2606 예약
      /^api(?:\.sandbox)?\.push\.apple\.com$/i, // APNs 운영 주소(services/push/apns.ts). Apple 이 공개한 고정 호스트다
      /\.invalid$/i,
      /\.internal$/i, // ICANN 이 사설용으로 예약한 TLD
      /\.[a-z0-9-]*test$/i, // `.test` 와 `avcs.status-test` 처럼 회귀선이 만든 도메인
      // URL 파서·멘션 회귀선이 쓰는 짧은 픽스처 도메인(사람의 것이 아니다).
      /^(?:fizz|[a-z])\.(?:com|io)$/i,
      // 공개 문서·표준 링크.
      /^(?:www\.)?(?:github|nodejs|npmjs|claude|w3)\.(?:com|org)$/i,
      /^schema\.tauri\.app$/i,
      // 선언형 그림 답(메시지 `ui` 칸, `shared/a2ui/`) — A2UI 스펙과 JSON Schema 메타스키마의 공개 식별자다.
      /^(?:a2ui|json-schema)\.org$/i,
      // MCP 프리셋(`desktop/src/lib/mcpPresets.ts`) — 공식 Claude 플러그인이 쓰는 공개 엔드포인트.
      /^mcp\.(?:slack|atlassian)\.com$/i,
      // 서버가 맡는 MCP 로그인의 공급자 주소 표(`crates/harkroom-server/src/core/mcp_login_provider.rs`) — 공개 메타데이터의 주소다.
      /^(?:slack|auth\.atlassian)\.com$/i,
      /^developers\.openai\.com$/i,
      // `codex login` 이 찍는 OAuth 인증 페이지와 id_token 클레임 네임스페이스(2026-09-28,
      // `operator/src/codexAccounts.ts`). 둘 다 공개 주소다.
      /^(?:auth|api)\.openai\.com$/i,
      // 공급자 사용량 API(2026-09-28, `operator/src/providerUsage.ts`) — claude·codex CLI 가 부르는 1st-party 경로다.
      /^api\.anthropic\.com$/i,
      /^chatgpt\.com$/i,
      // Cursor 공급자 대시보드 — 설정 › 제공업체 계정의 Cursor 카드 링크(표시만).
      /^cursor\.com$/i,
      /^opencode\.ai$/i, // opencode 설정 파일이 가리키는 공개 스키마 URL
      /^x\.ai$/i, // xAI grok CLI 공식 설치 안내
      /^(?:app\.)?kilo\.ai$/i, // Kilo Code CLI 의 공개 설정 스키마 URL·설치 안내(installHint)
      /^engineering\.block\.xyz$/i,
      // Apple 1st-party: App Store Connect API(빌드 번호 조회)·WWDR 중간 인증서·개발자 문서
      // (2026-10-01, `apps/mobile/tool/` 와 TestFlight 안내).
      /^(?:(?:api\.)?appstoreconnect|developer|www)\.apple\.com$/i,
      // 미리보기(아티팩트) CSP 의 외부 리소스 허용목록(2026-10-02, `server/src/services/artifactPreview.ts`).
      // 공개 CDN·폰트 호스트다 — 이 목록을 넓히는 것은 격리면을 넓히는 것이라 리뷰에 드러나야 한다.
      /^(?:cdnjs\.cloudflare\.com|cdn\.jsdelivr\.net|fonts\.googleapis\.com|fonts\.gstatic\.com)$/i,
    ];

    /** 도메인이 아닌 것들. IP 리터럴은 SSRF 회귀선이 10진·16진 표기까지 쓴다. */
    const 도메인아님 = [
      /^\d{1,3}(?:\.\d{1,3}){3}$/,
      /^\d+$/,
      /^0x[0-9a-f]+$/i,
      /^\[[0-9a-f:.]+\]$/i,
      /[<>{}$]/, // `<host>`·`${base}`·`{{host}}` 자리표시자
      // 호스트 자리가 비었거나 줄인 것: 문서의 `http://...`, 정규식 리터럴 `https?:\/\/\S+`.
      /^\.*$/,
      // 한글이 섞인 호스트는 문서가 뜻으로 쓴 자리표시자다(`http://되돌아간-그-avcs-서버`).
      /[^\x00-\x7f]/,
      // 짧은 단일 레이블(`x`·`app`·`user`)은 픽스처다. 하이픈이 붙은 긴 단일 레이블은
      // 사내 머신 이름의 모양이라 여기서 통과시키지 않는다.
      /^[a-z0-9]{1,5}$/i,
    ];

    // 대괄호 IPv6(`http://[::1]/`)를 먼저 잡는다 — `]` 를 빼고 세면 `[::` 에서 잘린다.
    const URL호스트 = /\bhttps?:\/\/(\[[^\]\s]*\](?::\d*)?|[^\s/?#'"`)\]},\\]*)/gi;
    /**
     * 도메인은 영숫자로 시작해야 한다 — `operator@.service.template` 처럼 `@` 바로 뒤가 점인
     * systemd 템플릿 유닛 이름은 주소가 아니다.
     */
    const 이메일 = /\b[A-Za-z0-9._%+-]+@([A-Za-z0-9][A-Za-z0-9.-]*\.[A-Za-z]{2,})\b/g;
    /**
     * 조직 이름은 도메인이 아니어서 허용 목록으로 셀 수 없다. 대신 **실측값의 모양**만
     * 본다: `org=Foo-Bar` 처럼 대문자 합성어가 값 자리에 오면 걸린다(첫 사고가 그 모양이다).
     * 픽스처는 `orgName: 'Corp'` 처럼 한 단어를 쓰므로 통과한다.
     */
    const 조직이름실측 = /\borg(?:Name)?['"]?\s*[=:]\s*['"]?[A-Z][a-z]+-[A-Z][a-z]+/;

    /** `icons/128x128@2x.png` 같은 파일 이름이 이메일 모양으로 잡힌다. */
    const 파일이름 = /\.(?:png|jpe?g|svg|webp|gif|ico|css|html|json|md|tsx?)$/i;

    /** `user:pass@host:3400` 에서 호스트만 남긴다. */
    function 호스트만(raw: string): string {
      const 인증뒤 = raw.slice(raw.lastIndexOf('@') + 1);
      return 인증뒤.replace(/:\d*$/, '').replace(/\.$/, '');
    }

    function 통과(도메인: string): boolean {
      return 도메인아님.some((re) => re.test(도메인)) || 허용도메인.some((re) => re.test(도메인));
    }

    function 걸리는주소(text: string): string[] {
      const out: string[] = [];
      for (const m of text.matchAll(URL호스트)) {
        const host = 호스트만(m[1] ?? '');
        if (!통과(host)) out.push(host);
      }
      for (const m of text.matchAll(이메일)) {
        if (파일이름.test(m[0])) continue;
        if (!통과(m[1] ?? '')) out.push(m[0]);
      }
      const org = 조직이름실측.exec(text);
      if (org) out.push(org[0]);
      return out;
    }

    /**
     * **이 파일 자신은 제외한다.** 위 허용 목록과 아래 자기 검사가 여기 살아 있어야 하고,
     * 그러지 않으면 이 회귀선이 자기 근거 때문에 빨개진다.
     *
     * 이제 이 면제가 감추는 것은 **합성된 예시 주소**뿐이다(`acme-corp.net`). 실제 사내
     * 주소를 여기 적을 이유가 사라졌다 — 그것이 허용 방향으로 뒤집은 이유다.
     */
    const 자기자신 = join(getRoot(), 'packages/shared/test/repoHygiene.test.ts');

    function 소스와문서(): string[] {
      const out: string[] = [];
      const walk = (dir: string): void => {
        if (!existsSync(dir)) return;
        for (const e of readdirSync(dir, { withFileTypes: true })) {
          const full = join(dir, e.name);
          if (e.isDirectory()) {
            if (['node_modules', 'dist', 'target', '.git'].includes(e.name)) continue;
            walk(full);
          } else if (/\.(ts|tsx|rs|md|json)$/.test(e.name)) {
            out.push(full);
          }
        }
      };
      for (const root of CODE_ROOTS) walk(join(getRoot(), root));
      walk(join(getRoot(), 'docs'));
      out.push(join(getRoot(), 'README.md'));
      return out;
    }

    it('소스·문서의 호스트·이메일 도메인이 모두 허용 목록 안에 있다', () => {
      const 걸린것: string[] = [];
      for (const file of 소스와문서()) {
        if (file === 자기자신) continue;
        const rel = file.slice(getRoot().length + 1);
        for (const 주소 of 걸리는주소(readFileSync(file, 'utf-8'))) {
          걸린것.push(`${rel}: ${주소}`);
        }
      }
      expect(
        걸린것,
        '허용하지 않은 주소가 저장소에 있다. 공개 도메인이면 `허용도메인` 에 한 줄 더하고,' +
          ' 사내 주소·개인 계정이면 `<host>`·`example.com` 으로 바꾼다:\n' +
          걸린것.join('\n')
      ).toEqual([]);
    });

    it('이 회귀선이 실제로 잡는다 — 예시·자리표시자는 통과하고 실제 모양은 걸린다', () => {
      // 예약·예시 도메인과 자리표시자.
      expect(통과('example.com')).toBe(true);
      expect(통과('app.example')).toBe(true);
      expect(통과('localhost')).toBe(true);
      expect(통과('127.0.0.1')).toBe(true);
      expect(통과('<host>')).toBe(true);
      expect(통과('personal.example')).toBe(true);
      // 사내 주소의 **모양** — 값은 여기 적지 않는다. `acme-corp` 는 합성한 이름이다.
      expect(통과('build-box.vm.dc.acme-corp.net')).toBe(false);
      expect(통과('gateway.acme-corp.net')).toBe(false);
      expect(통과('acme-corp.net')).toBe(false);
      // 사람의 계정 도메인.
      expect(통과('mail-provider.net')).toBe(false);

      // 문서 한 줄에서 실제로 뽑아낸다(포트·자리표시자·파일 이름을 가른다).
      expect(걸리는주소('실측: `http://build-box.vm.dc.acme-corp.net:3400` 의 Projection'))
        .toEqual(['build-box.vm.dc.acme-corp.net']);
      expect(걸리는주소('예시: `http://<host>:3400`, `http://localhost:3400`')).toEqual([]);
      expect(걸리는주소('연락은 me@fizz.com, you@example.com 으로')).toEqual([]);
      expect(걸리는주소('작성자 someone@mail-provider.net')).toEqual(['someone@mail-provider.net']);
      expect(걸리는주소('"icons/128x128@2x.png"')).toEqual([]);
      // systemd 템플릿 유닛 이름(`@` 뒤가 점)은 주소가 아니다.
      expect(걸리는주소('ops/operator@.service.template, harkroom-operator@.service')).toEqual([]);
      // 조직 이름은 모양으로 본다 — 픽스처의 한 단어는 통과하고 합성어 실측값은 걸린다.
      expect(걸리는주소("orgName: 'Corp'")).toEqual([]);
      expect(걸리는주소('실측: `org=Acme-Lychee` 로 확인했다')).toEqual(['org=Acme-Lychee']);
    });
  });

  /**
   * 홈 디렉터리 경로에 사람 이름이 실리지 않는다(security P3, 2026-10-21). 실측 화면·로그를 픽스처로 떠 오면
   * `/Users/<로그인 이름>/…` 이나 claude 의 프로젝트 폴더 이름(`-Users-<이름>-…`)이 같이 딸려 온다.
   * 이름은 막을 목록이 아니라 **통과시킬 예시 이름**의 허용 목록으로 본다 — 막을 이름을 여기 적으면 그것이 곧 공개다.
   * 새 예시 이름이 필요하면 이 목록에 한 줄 더한다(리뷰에 드러난다).
   */
  describe('홈 경로에 실제 사람 이름이 없다', () => {
    const 예시이름 = new Set(['u', 'x', 'me', 'you', 'alice', 'alice2', 'bob', 'someone', 'secret', 'user', 'example', 'runner']);
    // `/Users/<이름>`·`/home/<이름>`·claude 프로젝트 폴더 `-Users-<이름>-`. `<이름>`·`${…}` 자리표시자는 이름이 아니다.
    const 홈경로 = /(?:\/Users\/|\/home\/|-Users-)([A-Za-z0-9_]+)/g;
    const 자기자신 = join(getRoot(), 'packages/shared/test/repoHygiene.test.ts');

    function 훑을파일(): string[] {
      const out: string[] = [];
      const walk = (dir: string): void => {
        if (!existsSync(dir)) return;
        for (const e of readdirSync(dir, { withFileTypes: true })) {
          const full = join(dir, e.name);
          if (e.isDirectory()) {
            if (['node_modules', 'dist', 'target', '.git', 'build', '.dart_tool', 'Pods'].includes(e.name)) continue;
            walk(full);
          } else if (/\.(ts|tsx|rs|md|json|txt|dart|sh|ya?ml|toml|swift|plist)$/.test(e.name)) {
            out.push(full);
          }
        }
      };
      for (const root of CODE_ROOTS) walk(join(getRoot(), root));
      walk(join(getRoot(), 'docs'));
      walk(join(getRoot(), 'ops'));
      out.push(join(getRoot(), 'README.md'));
      return out;
    }

    function 걸리는이름(text: string): string[] {
      return [...text.matchAll(홈경로)].map((m) => m[1]!).filter((name) => !예시이름.has(name));
    }

    it('소스·픽스처·문서의 홈 경로 이름이 모두 예시 이름이다', () => {
      const 걸린것: string[] = [];
      for (const file of 훑을파일()) {
        if (file === 자기자신) continue;
        const 이름들 = 걸리는이름(readFileSync(file, 'utf-8'));
        // 이름 자체는 찍지 않는다 — 파일 자리와 개수만. 실패 기록(CI 로그)도 공개다.
        if (이름들.length) 걸린것.push(`${file.slice(getRoot().length + 1)}: 예시 아닌 이름 ${이름들.length}곳`);
      }
      expect(
        걸린것,
        '홈 경로에 예시가 아닌 이름이 있다. `/Users/alice/…` 처럼 예시 이름으로 바꾼다(정말 예시면 `예시이름` 에 더한다):\n'
          + 걸린것.join('\n'),
      ).toEqual([]);
    });

    it('이 회귀선이 실제로 잡는다 — 예시는 통과하고 다른 이름은 걸린다', () => {
      expect(걸리는이름('/Users/alice/.harkroom-agent · -Users-alice--harkroom · /Users/x/wt · /home/u/x')).toEqual([]);
      // 합성한 이름이다 — 실제 누구의 것도 아니다.
      expect(걸리는이름('/Users/zed-q/x')).toEqual(['zed']);
      expect(걸리는이름('/…/-Users-quill-orca-workspaces')).toEqual(['quill']);
    });
  });

  describe('README environment variables table', () => {

    // 툴체인이 주는 변수는 README 의 harkroom 설정 표에 적을 것이 아니다.
    //
    // `USER` 가 여기 있는 이유(2026-09-08): daemon 이 macOS Keychain 항목을 찾을 때
    // 계정명으로 쓴다(`claude` 가 그 이름으로 저장한다 — 실측). `HOME`·`SHELL` 과 같은
    // 부류로 **OS 가 주는 값이고 harkroom 가 설정하는 값이 아니다** — 표에 적으면 사람이
    // 그것을 우리가 읽는 설정 손잡이로 읽는다.
    // `DEV` 는 Vite 가 빌드 때 굽는 `import.meta.env.DEV` 다(desktop 설정 목차가 개발 빌드에서만
    // Component gallery 를 보인다, UX ⑥a). 사람이 정하는 환경변수가 아니라 README 표에 둘 값이 아니다.
    const TOOLCHAIN_VARS = new Set(['NODE_ENV', 'CI', 'PATH', 'HOME', 'TERM', 'SHELL', 'USER', 'DEV']);

    function collectSourceFiles(dir: string, out: string[]): void {
      if (!existsSync(dir)) return;
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const full = join(dir, entry.name);
        if (entry.isDirectory()) {
          if (entry.name === 'node_modules' || entry.name === 'dist') continue;
          collectSourceFiles(full, out);
        } else if (entry.name.endsWith('.ts') || entry.name.endsWith('.tsx')) {
          out.push(full);
        }
      }
    }

    function collectRustFiles(dir: string, out: string[]): void {
      if (!existsSync(dir)) return;
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const full = join(dir, entry.name);
        if (entry.isDirectory()) collectRustFiles(full, out);
        else if (entry.name.endsWith('.rs')) out.push(full);
      }
    }

    // `config.ts` 만 보면 옛 러너의 `version.ts` 에서 읽던 `AGENT_VERSION` 처럼
    // 다른 파일에서 읽는 변수가 표에서 빠져도 초록으로 지나간다. 그래서 각 패키지의
    // src 와 scripts 디렉터리 전체를 훑는다(test 디렉터리는 제외).
    function extractEnvVars(roots: readonly string[]): string[] {
      const envVars = new Set<string>();
      const files: string[] = [];
      for (const root of roots) {
        const dir = join(getRoot(), root);
        if (!existsSync(dir)) continue;
        for (const entry of readdirSync(dir, { withFileTypes: true })) {
          if (!entry.isDirectory()) continue;
          collectSourceFiles(join(dir, entry.name, 'src'), files);
          collectSourceFiles(join(dir, entry.name, 'scripts'), files);
        }
      }
      for (const file of files) {
        const content = readFileSync(file, 'utf-8');
        for (const match of content.matchAll(/\benv\.([A-Z_][A-Z0-9_]*)/g)) {
          if (match[1] && !TOOLCHAIN_VARS.has(match[1])) envVars.add(match[1]);
        }
      }
      // 서버는 Rust 다(TS 서버는 지웠다, 11-21). 서버가 `std::env::var("X")`·`var_os("X")` 로 읽는 이름도 표에 있어야 한다.
      const rust: string[] = [];
      collectRustFiles(join(getRoot(), 'crates/harkroom-server/src'), rust);
      for (const file of rust) {
        const content = readFileSync(file, 'utf-8');
        for (const match of content.matchAll(/\benv::var(?:_os)?\("([A-Z_][A-Z0-9_]*)"\)/g)) {
          if (match[1] && !TOOLCHAIN_VARS.has(match[1])) envVars.add(match[1]);
        }
      }
      return Array.from(envVars).sort();
    }

    it('covers every env var read anywhere under packages/*/src, packages/*/scripts and the Rust server', () => {
      const readmePath = join(getRoot(), 'README.md');
      const readmeContent = readFileSync(readmePath, 'utf-8');

      const configEnvVars = extractEnvVars(CODE_ROOTS);
      // 추출기 자체가 비면 이 회귀선은 아무것도 지키지 못한다 — 최소 개수를 못 박는다.
      expect(configEnvVars.length).toBeGreaterThan(5);

      const missing = [];
      for (const envVar of configEnvVars) {
        const pattern = new RegExp(`\`${envVar}\``);
        if (!pattern.test(readmeContent)) {
          missing.push(envVar);
        }
      }

      expect(
        missing.length,
        `README should document all env vars read from process.env. Missing: ${missing.join(', ')}`
      ).toBe(0);
    });
  });
});