/**
 * 에이전트 권한 요청(스레드 f61af808) — Claude Code allow 규칙 하나를 재는 판정. 서버가 요청·승인 때 쓰고, 데스크톱 카드·설정
 * 화면이 같은 결과로 경고 띠를 그린다(그래서 Node 의존 없이 shared 에 둔다).
 *
 * 원칙: **분류기를 끄지 않고 allow 를 정확히 더한다**(D4). 받는 모양은 셋뿐이다.
 * - `Bash(<명령 접두>:*)` — 고정 낱말이 둘 이상인 접두(`kubectl:*` 처럼 낱말 하나면 그 도구 전부가 열린다)
 * - `Bash(<명령 전체>)` — 정확히 그 명령
 * - `mcp__<server>__<tool>` — MCP 도구 하나
 *
 * 거절(`ok:false`)은 서버가 요청 단계에서 받지 않는다. 경고(`warnings`)는 받되 카드에 빨간 띠로 보인다 — `kubectl exec` 처럼
 * 실행형이지만 일에 꼭 필요한 것을 막지 않기 위해서다(D4).
 */

export type ToolRuleRefusal =
  | 'empty' | 'too_long' | 'unsupported_tool' | 'wildcard' | 'too_broad' | 'shell_syntax'
  | 'dangerous_flag' | 'interpreter' | 'operator_wrapper' | 'merge_bypass' | 'bad_chars' | 'gh_api_write'
  /** 정확한 명령만(H②, security n1): 첫 낱말이 `NAME=값` — `LD_PRELOAD=`·`PATH=` 로 명령의 뜻을 바꾼다. */
  | 'env_prefix'
  /** 정확한 명령만(H③a, security C1~C4). */
  | 'path_head' | 'relative_path' | 'glued_flag' | 'needs_kubeconfig'
  /** 정확한 명령만(H③a, security F2): 머리·하위 명령 허용 목록, helm 차트는 oci + --version 만. */
  | 'unsupported_head' | 'unsupported_subcommand' | 'unsupported_flag' | 'chart_not_pinned';

export type ToolRuleWarning = 'executes_in_workload' | 'mutates_remote' | 'runs_arbitrary' | 'short_prefix'
  /** 정확한 명령만(H②, security F1): 파일을 읽어 그 내용대로 움직인다 — 승인은 글자에 묶이고 파일 내용은 범위 밖이다. */
  | 'reads_file'
  /** 머리가 `gh` 다 — 러너가 도는 맥의 gh 로그인 계정으로 돈다(하네스와 상관없이, 시안 H4). */
  | 'uses_github_account'
  /** 아는 읽기 꼴도 아는 위험 꼴도 아니다 — 무엇을 하는지 판정하지 못했다(위험 판정 3층화, 소유자 결정 2026-10-30). 만료 30일 상한. */
  | 'unclassified';

/** 카드가 경고를 그리는 순서 — 위험한 것부터(designer H4 시안). 목록 밖 값은 그리지 않는다. */
export const TOOL_RULE_WARNING_ORDER: readonly ToolRuleWarning[] = [
  'runs_arbitrary', 'executes_in_workload', 'mutates_remote', 'unclassified', 'reads_file', 'short_prefix', 'uses_github_account',
];

/** 서버가 카드 본문(옛 앱이 읽는 글)에 쓰는 경고 머리 낱말(ko). 새 앱은 meta `bodyWarningLine` 과 같은 줄을 감추고 문장으로 그린다. */
export const TOOL_RULE_WARNING_HEAD_KO: Readonly<Record<ToolRuleWarning, string>> = {
  runs_arbitrary: '무엇이든 돌릴 수 있다',
  executes_in_workload: '돌고 있는 서버 안에서 실행한다',
  mutates_remote: '원격 상태를 바꾼다',
  unclassified: '무엇을 하는지 판정하지 못했다',
  reads_file: '파일을 읽는다',
  short_prefix: '접두가 짧다',
  uses_github_account: 'GitHub 계정으로 돈다',
};

/**
 * 이 경고가 붙은 규칙은 설정 화면에서도 만료를 30일 안으로만 준다(소유자 결정 2026-10-30 — 명령 허용 줄 시안 v1 결정 1).
 * 「무엇이든 돌릴 수 있다」·「원격 상태를 바꾼다」·「돌고 있는 서버 안에서 실행한다」(소유자 결정 같은 날 — 실질이 「무엇이든」에 가깝다)는
 * 잊힌 채 남으면 가장 비싸다. 서버(`grantRoutes`)와 화면이 같은 목록을 본다.
 */
export const TOOL_RULE_EXPIRY_CAPPED_WARNINGS: readonly ToolRuleWarning[] = ['runs_arbitrary', 'executes_in_workload', 'mutates_remote', 'unclassified'];
/** 설정 화면 tool.allow 의 만료 상한(위 경고가 붙은 규칙). 화면이 고른 순간과 서버에 닿는 순간의 차이로 거절되지 않게 1분 여유. */
export const TOOL_RULE_CAPPED_EXPIRY_MS = 30 * 86_400_000 + 60_000;
export function toolRuleExpiryCapped(warnings: readonly ToolRuleWarning[]): boolean {
  return warnings.some((w) => TOOL_RULE_EXPIRY_CAPPED_WARNINGS.includes(w));
}

/** 알려진 경고만, 그리는 순서대로 · 같은 것은 하나로. */
export function orderToolRuleWarnings(warnings: readonly unknown[]): ToolRuleWarning[] {
  const set = new Set(warnings);
  return TOOL_RULE_WARNING_ORDER.filter((w) => set.has(w));
}

export type ToolRuleVerdict =
  | { ok: true; rule: string; kind: 'bash_prefix' | 'bash_exact' | 'mcp_tool'; warnings: ToolRuleWarning[] }
  | { ok: false; code: ToolRuleRefusal };

export const TOOL_RULE_MAX_CHARS = 300;

/** 첫 낱말이 이것이면 그 뒤에 무엇이든 돌릴 수 있다 — 셸·인터프리터·남의 명령을 대신 돌리는 것. */
const INTERPRETERS = new Set([
  'sh', 'bash', 'zsh', 'fish', 'dash', 'ksh', 'csh', 'tcsh', 'env', 'sudo', 'su', 'doas', 'xargs', 'eval', 'exec',
  'command', 'builtin', 'nohup', 'time', 'timeout', 'nice', 'watch', 'script', 'osascript', 'open',
  'python', 'python3', 'node', 'deno', 'bun', 'ruby', 'perl', 'php', 'lua', 'npx', 'pnpx', 'bunx', 'uvx',
  // security F2: 남의 명령을 감싸 돌리는 것들.
  'caffeinate', 'stdbuf', 'unbuffer', 'chroot', 'setsid', 'flock', 'busybox', 'strace', 'ltrace', 'gdb', 'lldb', 'expect',
  'ionice', 'taskset', 'pkexec', 'runuser', 'systemd-run', 'launchctl', 'arch', 'chronic', 'doppler', 'op',
  // 셸이 앞붙임으로 읽는 낱말 — 뒤가 실제 명령이다.
  'noglob', 'nocorrect', 'coproc', '-', 'xcrun',
]);

/** 규칙 본문에 허락하는 글자. 쉼표는 없다 — `--allowedTools` 가 쉼표로 규칙을 가를 수 있다(F1). */
const BODY_CHARS = /^[A-Za-z0-9 _./@=:+%-]+$/;

/** 버전이 붙은 인터프리터(`python3.12`·`node22`·`pwsh7`)와 셸(F2). */
const INTERPRETER_VERSIONED = /^(python|node|ruby|perl|php|lua|luajit|pwsh|powershell|bash|zsh|ksh|tclsh|wish|irb|jshell|R|Rscript)[\d.]*$/i;

/** gh 하위 명령의 고정 낱말(옵션과 그 값을 건너뛴 것). */
function positionals(words: readonly string[]): string[] {
  const out: string[] = [];
  for (let i = 1; i < words.length; i++) {
    const w = words[i]!;
    if (w.startsWith('-')) {
      if (!w.includes('=') && /^-[A-Za-z]$|^--[a-z-]+$/.test(w) && i + 1 < words.length && !words[i + 1]!.startsWith('-')) i++;
      continue;
    }
    out.push(w);
  }
  return out;
}

/** `gh api` 의 쓰기 옵션. 값을 받는 다른 짧은 옵션의 값은 보지 않는다. Rust `GH_WRITE_FLAG` 와 같은 식이다. */
const GH_WRITE_FLAG = /^--(method|field|raw-field|input)|^-[^-=qHtp]*[XfF]/;

function ghApiWrites(words: readonly string[], pos: readonly string[]): boolean {
  return words.some((w) => GH_WRITE_FLAG.test(w)) || pos.some((w) => w.toLowerCase() === 'graphql');
}

/**
 * gh 는 머지 deny(`gh pr merge:*` 접두)를 옆으로 도는 길이 많다(security F3) — `gh -R o/r pr merge`, `gh api …/merge -X PUT`,
 * `gh api graphql`(mergePullRequest), `-XPUT` 붙여 쓰기. 그래서 gh 는 따로 좁게 본다:
 * - `merge` 낱말은 어디에 있든 거절. `alias`·`extension` 도(머지를 다른 이름으로 감쌀 수 있다).
 * - `gh api` 는 접두 규칙을 받지 않고, 정확 규칙도 메서드·필드·입력·graphql 이 있으면 거절(읽기 GET 한 줄만).
 * - 그 밖의 gh 접두 규칙은 하위 명령 **두 단계**(`gh pr view`)를 고정해야 받는다.
 */
function checkGh(words: readonly string[], prefix: boolean): ToolRuleRefusal | null {
  if (words.some((w) => /merge/i.test(w))) return 'merge_bypass';
  const pos = positionals(words);
  if (pos[0] === 'alias' || pos[0] === 'extension' || pos[0] === 'ext') return 'merge_bypass';
  // `gh repo sync` 는 대상의 기본 브랜치를 source 로 덮는다(`--force` 면 hard reset) — main 에 넣는 것과 같다(security F5).
  if (pos[0] === 'repo' && pos[1] === 'sync') return 'merge_bypass';
  if (pos[0] === 'api') {
    if (prefix) return 'gh_api_write';
    return ghApiWrites(words, pos) ? 'gh_api_write' : null;
  }
  if (prefix && pos.length < 2) return 'too_broad';
  return null;
}

/** `git push` 뒤에 둘 수 있는 옵션 — 값을 따로 받지 않는 것만. */
const PUSH_FLAGS = new Set([
  '-u', '--set-upstream', '-f', '--force', '--force-with-lease', '-n', '--dry-run', '-v', '--verbose', '-q', '--quiet',
  '-d', '--delete', '--tags', '--follow-tags', '--atomic', '--no-verify', '--porcelain', '--progress',
]);

/**
 * `git push` 로 main 에 바로 넣는 길(security F4) — 에이전트 토큰은 repo 스코프라 main 에 push 하면 머지와 같다. 그래서:
 * - `git push` **접두 규칙은 거절**(뒤에 무엇이든 붙는다).
 * - 정확 규칙은 원격과 refspec 을 **명시**해야 받는다(`git push origin` 만이면 현재 브랜치 — main 일 수 있다).
 * - refspec 에 `main`·`master`·`HEAD`(콜론 꼴 포함)·`refs/heads/`·지우기(`:x`)·`--all`·`--mirror` 가 있으면 거절.
 */
function checkGitPush(words: readonly string[], prefix: boolean): ToolRuleRefusal | null {
  if (!positionals(words).includes('push')) return null;
  if (prefix) return 'merge_bypass';
  // push 뒤의 옵션은 아래 목록의 글자 그대로만 받는다 — 모두 값을 따로 받지 않아서 원격·refspec 자리를 그대로 셀 수 있다.
  if (words.slice(words.indexOf('push') + 1).some((w) => w.startsWith('-') && !PUSH_FLAGS.has(w) && !w.startsWith('--force-with-lease='))) return 'merge_bypass';
  // 남는 첫 낱말이 원격, 그 뒤가 refspec.
  const after = words.slice(words.indexOf('push') + 1).filter((w) => !w.startsWith('-'));
  const refs = after.slice(1);
  if (refs.length === 0) return 'merge_bypass';
  const protectedRef = /(^|[:+])(main|master|head)$|refs\/heads\/|^:/i;
  // `@` 는 HEAD 의 다른 이름이다(security F4a) — `@`·`@:x` 모두 현재 브랜치(main 일 수 있다)를 민다.
  // refspec 의 각 쪽은 앞머리(`heads/`)와 마지막 조각까지 본다.
  const protectedPart = (part: string): boolean => {
    const p = part.replace(/^\++/, '').toLowerCase();
    if (p === '') return true;
    return /^(main|master|head)$/.test(p) || p.startsWith('heads/') || /^(main|master|head)$/.test(p.split('/').pop()!);
  };
  return refs.some((r) => r.includes('@') || protectedRef.test(r) || r.split(':').some(protectedPart)) ? 'merge_bypass' : null;
}

/** git 의 전역 옵션 가운데 값을 띄어 받는 것 — 하위 명령 자리를 찾을 때 그 값을 건너뛴다. */
const GIT_VALUE_OPTS = new Set(['-C', '-c', '--git-dir', '--work-tree', '--namespace', '--super-prefix', '--config-env', '--attr-source', '--shallow-file']);

/** git 의 전역 옵션 가운데 값을 받지 않는 것. 접두 규칙은 여기와 `GIT_VALUE_OPTS`(`=` 꼴 포함)에 있는 옵션만 앞에 둘 수 있다. */
const GIT_FLAG_OPTS = new Set([
  '-p', '-P', '--paginate', '--no-pager', '--no-replace-objects', '--bare', '--literal-pathspecs', '--glob-pathspecs',
  '--noglob-pathspecs', '--icase-pathspecs', '--no-optional-locks', '--no-lazy-fetch', '--no-advice',
]);

function gitGlobalOptKnown(w: string): boolean {
  if (GIT_VALUE_OPTS.has(w) || GIT_FLAG_OPTS.has(w)) return true;
  const eq = w.indexOf('=');
  return eq > 0 && w.startsWith('--') && GIT_VALUE_OPTS.has(w.slice(0, eq));
}

/** 정확 규칙으로만 받는 git 하위 명령. */
const GIT_EXACT_ONLY = new Set(['subtree', 'submodule', 'bisect', 'for-each-repo', 'filter-branch', 'lfs', 'svn']);

/** git 하위 명령의 자리(없으면 -1). */
function gitSubcommandAt(words: readonly string[]): number {
  for (let i = 1; i < words.length; i++) {
    const w = words[i]!;
    if (!w.startsWith('-')) return i;
    if (GIT_VALUE_OPTS.has(w)) i++;
  }
  return -1;
}

/**
 * git 규칙의 꼴. push 판정은 `checkGitPush` 한 곳에 두고, 여기서는 그 앞을 맞춘다:
 * - 접두 규칙은 하위 명령 자리를 고정해야 받고, 그 앞에는 아는 전역 옵션만 둘 수 있다. `GIT_EXACT_ONLY` 의 접두는 받지 않는다.
 * - 하위 명령이 `push` 면 그 자리부터 `checkGitPush` 에 넘긴다. 하위 명령 뒤의 `push` 낱말은 받지 않는다.
 * - 원격에 직접 쓰는 저수준 명령과 별칭 설정은 받지 않는다.
 */
function checkGit(words: readonly string[], prefix: boolean): ToolRuleRefusal | null {
  const lower = words.map((w) => w.toLowerCase());
  if (lower.slice(1).some((w) => w === 'send-pack' || w === 'http-push')) return 'merge_bypass';
  const at = gitSubcommandAt(words);
  const globals = lower.slice(1, at < 0 ? lower.length : at);
  if (globals.some((w) => /(^|=)alias\./.test(w))) return 'merge_bypass';
  if (at >= 0 && lower[at] === 'config' && lower.slice(at + 1).some((w) => w.startsWith('alias.'))) return 'merge_bypass';
  if (prefix) {
    if (at < 0) return 'too_broad';
    for (let i = 1; i < at; i++) {
      if (words[i]!.startsWith('-') && !gitGlobalOptKnown(words[i]!)) return 'too_broad';
    }
    if (GIT_EXACT_ONLY.has(lower[at]!)) return 'merge_bypass';
  }
  if (at < 0) return null;
  if (lower[at] === 'push') {
    // push 앞에는 설정을 바꾸는 전역 옵션을 두지 않는다.
    if (words.slice(1, at).some((w) => w === '-c' || w === '--config-env' || w.startsWith('--config-env='))) return 'merge_bypass';
    return checkGitPush(['git', 'push', ...words.slice(at + 1)], prefix);
  }
  return lower.indexOf('push', at + 1) >= 0 ? 'merge_bypass' : null;
}

/** 접두 규칙에 `runs_arbitrary` 경고를 다는 git 하위 명령. */
const GIT_PREFIX_WARN = new Set(['rebase', 'fetch', 'ls-remote', 'clone', 'grep', 'difftool', 'pull', 'archive', 'fetch-pack']);

/** 경고를 다는 git 규칙 — `GIT_PREFIX_WARN` 의 접두 규칙이거나 exec 옵션이 있는 `git rebase` 정확 규칙. */
function gitRunsOther(words: readonly string[], prefix: boolean): boolean {
  const at = gitSubcommandAt(words);
  if (at < 0) return false;
  const sub = words[at]!.toLowerCase();
  if (prefix) return GIT_PREFIX_WARN.has(sub);
  return sub === 'rebase' && words.slice(at + 1).some((w) => w.startsWith('--ex') || /^-(?!-).*x/.test(w));
}

/** 경고(n5): 인자로 임의 명령을 돌릴 수 있는 도구 — 받되 카드에 띠를 단다. */
function runsArbitrary(head: string, sub: string | null, words: readonly string[]): boolean {
  if (['awk', 'gawk', 'sed', 'make', 'just', 'ssh', 'tmux', 'screen', 'rsync', 'parallel', 'vim', 'vi', 'nvim', 'emacs', 'java', 'sqlite3', 'tar'].includes(head)) return true;
  if (head === 'git' && sub === 'config') return true;
  if (head === 'find' && words.some((w) => /^-(exec|execdir|ok|okdir)$/.test(w))) return true;
  if (head === 'find') return true; // 접두 규칙이면 뒤에 -exec 를 붙일 수 있다
  if (head === 'git' && words.includes('-c')) return true;
  if (['uv', 'npm', 'pnpm', 'yarn', 'cargo', 'go', 'poetry', 'pipenv', 'bundle', 'mvn', 'gradle'].includes(head)
    && (sub === 'run' || sub === 'exec' || sub === 'x' || sub === 'dlx' || sub === 'test' || sub === 'install')) return true;
  return false;
}

/** 셸 문법 — 이 글자가 있으면 규칙 하나가 명령 둘을 덮거나 claude 의 조각 판정과 어긋난다. */
const SHELL_SYNTAX = /[;&|`<>\n\r]|\$\(|\$\{/;

/** (첫 낱말, 하위 명령) — 원격 작업 부하 안에서 임의 명령을 돌린다. */
/** 컨테이너가 원격(`--context`)일 수 있어 상태를 바꾸는 하위 명령. */
const CONTAINER_MUTATE = ['rm', 'rmi', 'kill', 'stop', 'restart', 'start', 'pause', 'unpause', 'update', 'create', 'push', 'prune'];
const COMPOSE_MUTATE = ['up', 'down', 'rm', 'stop', 'restart', 'start', 'kill', 'pause', 'unpause', 'create', 'push', 'build'];
/** swarm 관리 명령 — 클러스터의 서비스·스택을 바꾼다. */
const SWARM_NESTED = {
  stack: { exec: [], mutate: ['deploy', 'up', 'rm', 'remove', 'down'] },
  service: { exec: [], mutate: ['create', 'update', 'scale', 'rollback', 'rm', 'remove'] },
  swarm: { exec: [], mutate: ['init', 'join', 'leave', 'update', 'unlock', 'join-token', 'ca'] },
} as const;

/** 컨테이너·VM 안으로 들어가거나 그 안에 써 넣는 하위 명령. */
const CONTAINER_EXEC = ['exec', 'run', 'cp', 'attach'];
const COMPOSE_EXEC = ['exec', 'run', 'cp', 'attach'];

const EXEC_SUBCOMMANDS: Record<string, readonly string[]> = {
  kubectl: ['exec', 'debug', 'attach', 'cp', 'port-forward', 'proxy', 'run'],
  oc: ['exec', 'debug', 'rsh', 'cp', 'port-forward'],
  docker: CONTAINER_EXEC,
  podman: CONTAINER_EXEC,
  nerdctl: CONTAINER_EXEC,
  'docker-compose': COMPOSE_EXEC,
  'podman-compose': COMPOSE_EXEC,
  ssh: ['*'],
};


/** 두 단계 명령(`docker compose …`) — 첫 하위 명령 뒤의 낱말을 이 표로 본다. */
const NESTED_SUBCOMMANDS: Record<string, Record<string, { exec: readonly string[]; mutate: readonly string[] }>> = {
  docker: { compose: { exec: COMPOSE_EXEC, mutate: COMPOSE_MUTATE }, ...SWARM_NESTED },
  podman: { compose: { exec: COMPOSE_EXEC, mutate: COMPOSE_MUTATE }, machine: { exec: ['ssh'], mutate: [] } },
  nerdctl: { compose: { exec: COMPOSE_EXEC, mutate: COMPOSE_MUTATE } },
  terraform: { state: { exec: [], mutate: ['rm', 'mv', 'push', 'replace-provider'] } },
};

/** (첫 낱말, 하위 명령) — 원격 상태를 바꾼다. */
const MUTATE_SUBCOMMANDS: Record<string, readonly string[]> = {
  kubectl: ['delete', 'apply', 'patch', 'edit', 'replace', 'scale', 'drain', 'cordon', 'uncordon', 'rollout', 'annotate', 'label', 'create', 'set', 'taint', 'autoscale', 'expose'],
  helm: ['install', 'upgrade', 'uninstall', 'rollback', 'delete', 'test'],
  git: ['push'],
  gh: ['api', 'workflow', 'release', 'repo', 'secret', 'variable', 'label', 'issue'],
  terraform: ['apply', 'destroy', 'import', 'taint', 'untaint', 'force-unlock'],
  docker: CONTAINER_MUTATE,
  podman: CONTAINER_MUTATE,
  nerdctl: CONTAINER_MUTATE,
  'docker-compose': COMPOSE_MUTATE,
  'podman-compose': COMPOSE_MUTATE,
  rm: ['*'],
};

/** 첫 낱말 뒤 옵션(`--context X`, `-n Y`, `-R owner/repo`)을 건너뛰고 하위 명령 하나를 찾는다. */
function subcommandOf(words: readonly string[]): string | null {
  for (let i = 1; i < words.length; i++) {
    const w = words[i]!;
    if (w.startsWith('-')) {
      // `--flag=value` 는 한 낱말, `--flag value`·`-n value` 는 다음 낱말까지.
      if (!w.includes('=') && i + 1 < words.length && !words[i + 1]!.startsWith('-')) i++;
      continue;
    }
    return w;
  }
  return null;
}

/** gh 하위 명령의 읽기 동작 — 원격을 바꾸지 않는다. */
const GH_READ_ACTIONS = new Set(['list', 'view', 'status', 'diff', 'checks']);

/**
 * gh 규칙이 원격 상태를 바꾸는가(`mutates_remote`). `MUTATE_SUBCOMMANDS.gh` 는 하위 명령(issue·repo…)까지만 보므로 읽기도 걸렸다
 * (2026-10-25 실물: `gh issue list`·`gh api …/pulls` 카드에 「원격 상태를 바꾼다」). 경고를 **빼는** 쪽이라 좁게 뺀다:
 * - `gh api`: 이 규칙까지 온 것은 쓰기 꼴(`-X`·`-f`·`--input`·graphql)과 접두 규칙이 이미 거절된(`checkGh`) GET 정확 규칙뿐이다 → 바꾸지 않는다.
 *   같은 판정을 여기서도 한 번 더 본다(거절 표가 바뀌어도 경고가 조용히 빠지지 않게).
 * - 그 밖: **정확 규칙**이고 둘째 낱말이 읽기 동작(`GH_READ_ACTIONS`)일 때만 뺀다. 접두 규칙(`gh issue:*`)은 뒤에 무엇이든 붙으니 그대로 둔다.
 */
/**
 * 읽기도 흔한 gh 하위 명령(pr·run)의 쓰기 동작 — 하위 명령 전체를 `MUTATE_SUBCOMMANDS.gh` 에 넣으면 `gh pr list` 같은 읽기 접두에도
 * 경고가 붙는다. 그래서 동작 이름으로 본다. 낱말 전부를 대조한다(값 없는 옵션 뒤에 와도 빠지지 않게, 오탐은 경고 하나 더).
 */
const GH_WRITE_ACTIONS: Record<string, readonly string[]> = {
  pr: ['create', 'comment', 'close', 'edit', 'reopen', 'ready', 'review', 'lock', 'unlock', 'revert', 'update-branch'],
  run: ['rerun', 'cancel', 'delete'],
};

function ghMutates(words: readonly string[], prefix: boolean): boolean {
  const pos = positionals(words);
  const writes = GH_WRITE_ACTIONS[pos[0] ?? ''];
  if (writes) return words.slice(1).some((w) => writes.includes(w));
  if (!hits(MUTATE_SUBCOMMANDS, 'gh', pos[0] ?? null)) return false;
  if (pos[0] === 'api') {
    if (prefix) return true;
    return ghApiWrites(words, pos);
  }
  return prefix || !GH_READ_ACTIONS.has(pos[1] ?? '');
}

function hits(table: Record<string, readonly string[]>, head: string, sub: string | null): boolean {
  const subs = table[head];
  if (!subs) return false;
  return subs.includes('*') || (sub !== null && subs.includes(sub));
}

/** 명령의 앞뒤에서 셸도 버리는 글자만 뗀다. 다른 공백류는 셸이 인자에 넣는다. */
function trimCommand(s: string): string {
  return s.replace(/^[ \t\n]+/, '').replace(/[ \t\n]+$/, '');
}

export function validateToolRule(input: string): ToolRuleVerdict {
  const rule = input.trim();
  if (!rule) return { ok: false, code: 'empty' };
  if (rule.length > TOOL_RULE_MAX_CHARS) return { ok: false, code: 'too_long' };
  if (/--dangerously/i.test(rule)) return { ok: false, code: 'dangerous_flag' };

  if (/^mcp__[a-z0-9_-]+__[a-z0-9_-]+$/i.test(rule)) {
    // 우리 harkroom MCP 는 서버가 도구마다 판정한다 — allow 로 분류기를 건너뛰게 할 이유가 없다(grant.delegate 처럼 러너가 따로 연다).
    if (/^mcp__harkroom__/i.test(rule)) return { ok: false, code: 'unsupported_tool' };
    return { ok: true, rule, kind: 'mcp_tool', warnings: [] };
  }

  const m = /^Bash\((.*)\)$/s.exec(rule);
  if (!m) return { ok: false, code: 'unsupported_tool' };
  let body = trimCommand(m[1]!);
  const prefix = body.endsWith(':*');
  if (prefix) body = trimCommand(body.slice(0, -2));
  if (!body || body === '*') return { ok: false, code: 'too_broad' };
  if (body.includes('*')) return { ok: false, code: 'wildcard' };
  if (SHELL_SYNTAX.test(body)) return { ok: false, code: 'shell_syntax' };
  // 글자 허용 목록(security F1·F2) — 괄호·쉼표(규칙 여럿 끼워 넣기), 따옴표·역슬래시(`"sh"`·`\sh` 로 머리 숨기기),
  // `{}`·`!`·`~`·`$`·`?`·`[]` 은 정상 규칙에 쓸 일이 없다. 막는 쪽이 판정보다 단단하다.
  if (!BODY_CHARS.test(body)) return { ok: false, code: 'bad_chars' };

  const words = body.split(/\s+/);
  const head = words[0]!.split('/').pop()!.toLowerCase();
  if (INTERPRETERS.has(head) || INTERPRETER_VERSIONED.test(head)) return { ok: false, code: 'interpreter' };
  // `git-` 로 시작하는 실행 파일은 받지 않는다.
  if (head.startsWith('git-')) return { ok: false, code: 'merge_bypass' };
  if (/harkroom-operator/i.test(body)) return { ok: false, code: 'operator_wrapper' };
  const sub = subcommandOf(words);
  if (prefix && words.length < 2) return { ok: false, code: 'too_broad' };
  if (head === 'gh') {
    const gh = checkGh(words, prefix);
    if (gh) return { ok: false, code: gh };
  }
  if (head === 'git') {
    const git = checkGit(words, prefix);
    if (git) return { ok: false, code: git };
  }

  const warnings: ToolRuleWarning[] = [];
  // 하위 명령 판정 보강: 위험 표에 있는 명령은 하위 명령 하나를 짐작하지 않는다 — 옵션이 아닌 낱말 **전부**(옵션 값으로 읽힌 것 포함)를
  // 표에 대조해 하나라도 맞으면 경고를 단다. 값 없는 옵션 뒤의 하위 명령을 값으로 잘못 읽어도 경고가 빠지지 않게 하는 막는 쪽이다(오탐은
  // 경고가 하나 더 붙는 것뿐). 두 단계 명령은 첫 하위 명령 자리부터 그 뒤 낱말을 둘째 표에 대조한다.
  // 접두 규칙인데 하위 명령이 정해지지 않으면(둘째 단계 포함) 뒤에 무엇이든 붙을 수 있다 — 두 경고를 다 붙인다.
  // 거절하지 않는 이유: 이미 준 줄이 조용히 사라지지 않게(`toolAllowsFor` 가 지금 판정으로 다시 거른다).
  // gh 는 따로 본다(`checkGh`·`ghMutates` — 하위 명령 두 단계를 고정해야 받는다).
  const risky = head !== 'gh' && (head in EXEC_SUBCOMMANDS || head in MUTATE_SUBCOMMANDS || head in NESTED_SUBCOMMANDS);
  const bare = risky ? words.map((w, i) => ({ w, i })).filter((x) => x.i > 0 && !x.w.startsWith('-')) : [];
  const anyIn = (list: readonly string[] | undefined, from = 0): boolean =>
    !!list && (list.includes('*') || bare.some((x) => x.i >= from && list.includes(x.w)));
  let nestedExec = false;
  let nestedMutate = false;
  let nestedUnpinned = false;
  for (const [key, table] of Object.entries(risky ? NESTED_SUBCOMMANDS[head] ?? {} : {})) {
    const at = bare.find((x) => x.w === key);
    if (!at) continue;
    nestedExec ||= anyIn(table.exec, at.i + 1);
    nestedMutate ||= anyIn(table.mutate, at.i + 1);
    if (prefix && sub === key && subcommandOf(words.slice(at.i)) === null) nestedUnpinned = true;
  }
  const unpinned = prefix && risky && (sub === null || nestedUnpinned);
  if (unpinned || nestedExec || (risky ? anyIn(EXEC_SUBCOMMANDS[head]) : hits(EXEC_SUBCOMMANDS, head, sub))) warnings.push('executes_in_workload');
  if (unpinned || nestedMutate || (head === 'gh' ? ghMutates(words, prefix) : risky ? anyIn(MUTATE_SUBCOMMANDS[head]) : hits(MUTATE_SUBCOMMANDS, head, sub))) warnings.push('mutates_remote');
  if (runsArbitrary(head, sub, words) || (head === 'git' && gitRunsOther(words, prefix))) warnings.push('runs_arbitrary');
  if (prefix && words.length < 3) warnings.push('short_prefix');
  if (head === 'gh') warnings.push('uses_github_account');
  const normalized = `Bash(${words.join(' ')}${prefix ? ':*' : ''})`;
  return { ok: true, rule: normalized, kind: prefix ? 'bash_prefix' : 'bash_exact', warnings };
}

/**
 * `tool.allow` grant 의 scope — `tool:<channelId>:<규칙>`. 채널 id 를 넣는 이유는 D2(요청한 채널에만 적용)이고, 이 하나가
 * PK 의 일부라 같은 규칙도 채널마다 따로 주고 거둔다.
 */
const UUID = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}';
const TOOL_SCOPE_RE = new RegExp(`^tool:(${UUID}):(.+)$`, 's');

export function toolScope(channelId: string, rule: string): string {
  return `tool:${channelId}:${rule}`;
}

export function parseToolScope(scope: string): { channelId: string; rule: string } | null {
  const m = TOOL_SCOPE_RE.exec(scope);
  return m ? { channelId: m[1]!, rule: m[2]! } : null;
}

/** 「정확한 명령」이 읽는 파일 하나(H③a, security C1). `secret` 이면 내용(미리 보기)을 서버로 보내지 않는다. */
export interface CommandFileArg { path: string; flag: string; secret: boolean }

export type ExactCommandVerdict =
  | { ok: true; command: string; warnings: ToolRuleWarning[]; files: CommandFileArg[] }
  | { ok: false; code: ToolRuleRefusal };

/**
 * 「정확한 명령」 승인(kind `command`, 권한 요청 H②·H③, 스레드 8769dbf7)의 판정과 정규형. **승인할 때(서버)·파일 해시를 잴 때(오퍼레이터)·
 * hook 이 맞춰 볼 때 모두 이 함수 하나를 쓴다** — 둘이 다르면 승인한 것과 열리는 것이 어긋난다.
 *
 * - PreToolUse hook 의 allow 는 Bash 호출 문자열 **전체**에 걸린다(실측 T2: `a; b` 의 b 도 돈다). 그래서 셸 문법·따옴표·`$`·괄호가
 *   있는 명령은 아예 받지 않는다 — `validateToolRule` 의 `Bash(<명령 전체>)` 판정과 같은 글자 허용 목록이다.
 * - 정규형은 낱말 사이 공백 하나(따옴표가 없으니 셸에서 공백은 구분자일 뿐이다). `:*` 접두는 받지 않는다 — 접두는 `kind: tool` 이다.
 * - 승인은 글자에 묶이므로 **글자 밖에서 뜻을 바꾸는 것**을 막는다(security F1·C1~C4):
 *   - 첫 낱말 `NAME=값`(env 앞붙임) → `env_prefix`.
 *   - 경로로 부르는 머리(`./deploy.sh`) → `path_head`. 스크립트는 다른 파일·env 를 읽어 해시 하나로 고정되지 않는다(C3).
 *   - 파일 자리(`files`)는 **절대 경로**만(`relative_path`) — cwd 와 상관없게. 붙여 쓴 짧은 플래그(`-fX`·`-f=X`)는 판정이 모호해
 *     `glued_flag`. 파일 내용은 오퍼레이터가 sha256 으로 묶는다(요청·match 양쪽, 서버는 경로 집합이 `files` 와 같은지 본다 — C1).
 *   - kubectl·helm 은 `--kubeconfig <절대경로>` 와 `--context`/`--kube-context` 가 둘 다 있어야 한다(C4) — 없으면 `~/.kube/config`·
 *     `KUBECONFIG` 를 몰래 읽어 해시 묶기를 피한다 → `needs_kubeconfig`.
 */
export function validateExactCommand(input: string): ExactCommandVerdict {
  const command = trimCommand(input);
  if (!command) return { ok: false, code: 'empty' };
  if (command.endsWith(':*')) return { ok: false, code: 'wildcard' };
  const v = validateToolRule(`Bash(${command})`);
  if (!v.ok) return v;
  if (v.kind !== 'bash_exact') return { ok: false, code: 'unsupported_tool' };
  const normalized = v.rule.slice('Bash('.length, -1);
  const words = normalized.split(' ');
  if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(words[0]!)) return { ok: false, code: 'env_prefix' };
  if (words[0]!.includes('/')) return { ok: false, code: 'path_head' };
  const head = words[0]!.toLowerCase();
  // security F2: 파일 자리를 플래그 목록으로만 찾으면 목록 밖에서 읽는 명령(make·npm run·terraform·helm 로컬 차트·kubectl 플러그인)이
  // 해시 없이 지나간다. 그래서 머리·하위 명령을 **허용 목록**으로 둔다 — 처음엔 막혔던 실제 사례인 kubectl·helm 만.
  const shape = checkCommandShape(head, words);
  if (shape) return { ok: false, code: shape };
  const f = commandFileArgs(head, words);
  if ('code' in f) return { ok: false, code: f.code };
  if (head === 'kubectl' || head === 'helm') {
    const ctxFlag = head === 'kubectl' ? '--context' : '--kube-context';
    const has = (flag: string) => words.some((w, i) => (w === flag && i + 1 < words.length && !words[i + 1]!.startsWith('-')) || w.startsWith(`${flag}=`));
    if (!f.files.some((x) => x.flag === '--kubeconfig') || !has(ctxFlag)) return { ok: false, code: 'needs_kubeconfig' };
  }
  const warnings = [...v.warnings];
  if (f.files.length) warnings.push('reads_file');
  return { ok: true, command: normalized, warnings, files: f.files };
}

/** 어느 명령에서든 파일을 읽는 플래그. */
const COMMON_FILE_FLAGS = ['--patch-file', '--env-file', '--from-env-file', '--config', '--kubeconfig'];
/** 자격 파일 — 해시하고(바뀌면 닫힘) 미리 보기는 싣지 않는다(F2). */
const CREDENTIAL_FILE_FLAGS: Record<string, readonly string[]> = {
  kubectl: ['--client-key', '--client-certificate', '--certificate-authority'],
  helm: ['--key-file', '--cert-file', '--ca-file', '--kube-ca-file'],
};

/** kind command 가 받는 머리(F2). 늘릴 때는 그 도구가 cwd·PATH·다른 파일에서 무엇을 읽는지 하나씩 검토한다. */
const EXACT_COMMAND_HEADS = new Set(['kubectl', 'helm']);
/** kubectl 내장 하위 명령 중 받는 것. 플러그인(`kubectl-<이름>` 실행)·`cp`(로컬 파일)·`edit`(편집기)·`proxy`·`config`·`kustomize`·`plugin` 은 없다. */
const KUBECTL_SUBCOMMANDS = new Set([
  'get', 'describe', 'logs', 'events', 'top', 'explain', 'api-resources', 'api-versions', 'version', 'cluster-info', 'auth', 'wait', 'diff',
  'apply', 'create', 'replace', 'patch', 'delete', 'scale', 'rollout', 'label', 'annotate', 'set', 'autoscale', 'expose',
  'cordon', 'uncordon', 'drain', 'taint', 'exec', 'attach', 'port-forward', 'debug', 'run',
]);
/** helm 하위 명령 중 받는 것. 차트를 받는 것(install·upgrade·template)은 `oci://…` + `--version` 만. 플러그인·`repo`·`package`·`push` 는 없다. */
const HELM_SUBCOMMANDS = new Set(['status', 'list', 'ls', 'get', 'history', 'rollback', 'uninstall', 'install', 'upgrade', 'template', 'test']);
const HELM_CHART_SUBCOMMANDS = new Set(['install', 'upgrade', 'template']);
/** helm 에서 실행 파일·다른 출처를 끌어들이는 플래그 — 해시로 고정할 수 없다. */
const HELM_FORBIDDEN_FLAGS = ['--post-renderer', '--post-renderer-args', '--repo', '--plugins'];

function checkCommandShape(head: string, words: readonly string[]): ToolRuleRefusal | null {
  if (!EXACT_COMMAND_HEADS.has(head)) return 'unsupported_head';
  const sub = subcommandOf(words);
  if (head === 'kubectl') {
    if (!sub || !KUBECTL_SUBCOMMANDS.has(sub)) return 'unsupported_subcommand';
    return null;
  }
  // helm
  if (!sub || !HELM_SUBCOMMANDS.has(sub)) return 'unsupported_subcommand';
  if (words.some((w) => HELM_FORBIDDEN_FLAGS.some((f) => w === f || w.startsWith(`${f}=`)))) return 'unsupported_flag';
  if (HELM_CHART_SUBCOMMANDS.has(sub)) {
    // 꼴을 고정한다: `helm … <install|upgrade|template> <릴리스> oci://<차트> … --version <판>`. 로컬 디렉터리·`repo/chart` 는 구분이
    // 안 되니 받지 않는다(F2). 하위 명령 바로 뒤 두 낱말이 릴리스와 oci 차트여야 한다.
    const i = words.indexOf(sub);
    const release = words[i + 1];
    const chart = words[i + 2];
    if (!release || release.startsWith('-') || release.includes('/') || !chart || !/^oci:\/\/[^/]+\/./.test(chart)) return 'chart_not_pinned';
    if (chart.includes('..') || words.filter((w) => w.startsWith('oci://')).length !== 1) return 'chart_not_pinned';
    const hasVersion = words.some((w, j) => (w === '--version' && j + 1 < words.length && !words[j + 1]!.startsWith('-')) || w.startsWith('--version='));
    if (!hasVersion) return 'chart_not_pinned';
  }
  return null;
}
/** 머리별로 더하는 것 — `-f` 는 kubectl·helm 에서만 파일이다(`tail -f`·`rm -f` 는 아니다). */
const HEAD_FILE_FLAGS: Record<string, readonly string[]> = {
  kubectl: ['-f', '--filename', '--kustomize', '-k', '--from-file'],
  helm: ['-f', '--values', '--set-file'],
};
/** 내용에 비밀이 있을 수 있어 미리 보기를 보내지 않는 자리. */
const SECRET_FILE_FLAGS = new Set(['--kubeconfig', '--env-file', '--from-env-file', '--config', ...Object.values(CREDENTIAL_FILE_FLAGS).flat()]);
/** kubectl 에서 `-f` 가 파일이 아닌 하위 명령(`logs -f` 는 따라가기). */
const KUBECTL_F_NOT_FILE = new Set(['logs']);

function commandFileArgs(head: string, words: readonly string[]): { files: CommandFileArg[] } | { code: ToolRuleRefusal } {
  let flags = [...COMMON_FILE_FLAGS, ...(HEAD_FILE_FLAGS[head] ?? []), ...(CREDENTIAL_FILE_FLAGS[head] ?? [])];
  if (head === 'kubectl' && words.slice(1).some((w) => KUBECTL_F_NOT_FILE.has(w))) flags = flags.filter((x) => x !== '-f');
  const shortFlags = flags.filter((x) => /^-[A-Za-z]$/.test(x));
  const files: CommandFileArg[] = [];
  const add = (flag: string, raw: string | undefined): ToolRuleRefusal | null => {
    if (raw === undefined) return 'relative_path';
    // `--set-file name=path`·`--from-file key=path` 는 `=` 뒤가 경로다.
    const path = (flag === '--set-file' || flag === '--from-file') && raw.includes('=') ? raw.slice(raw.indexOf('=') + 1) : raw;
    if (!isCleanAbsolutePath(path)) return 'relative_path';
    files.push({ path, flag, secret: SECRET_FILE_FLAGS.has(flag) });
    return null;
  };
  for (let i = 1; i < words.length; i++) {
    const w = words[i]!;
    let bad: ToolRuleRefusal | null = null;
    if (flags.includes(w)) { bad = add(w, words[i + 1]); i++; }
    else if (w.startsWith('--') && w.includes('=') && flags.includes(w.slice(0, w.indexOf('=')))) bad = add(w.slice(0, w.indexOf('=')), w.slice(w.indexOf('=') + 1));
    else if (shortFlags.some((x) => w.startsWith(x) && w.length > x.length)) bad = 'glued_flag';
    else if (w.startsWith('@')) bad = add('@', w.slice(1));
    if (bad) return { code: bad };
  }
  // 같은 경로가 두 자리에 나오면(`--kubeconfig /x … -f /x`) 하나로 — 어느 쪽이든 비밀 자리면 비밀(미리 보기 없음).
  const byPath = new Map<string, CommandFileArg>();
  for (const f of files) {
    const prev = byPath.get(f.path);
    byPath.set(f.path, prev ? { ...prev, secret: prev.secret || f.secret } : f);
  }
  return { files: [...byPath.values()] };
}

/** `/` 로 시작하고 `.`·`..`·빈 마디·끝 `/` 가 없는 경로 — 오퍼레이터의 `realpath(p) === p` 와 맞물린다(C2). */
function isCleanAbsolutePath(p: string): boolean {
  if (!p.startsWith('/') || p.length < 2 || p.endsWith('/')) return false;
  return p.slice(1).split('/').every((seg) => seg !== '' && seg !== '.' && seg !== '..');
}
