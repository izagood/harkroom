// 가짜 claude(desktop/fake-claude) 가 러너와의 약속을 지키는지 — 진짜 다리 대신 흉내 다리(줄 단위 JSON-RPC)로 본다.
// 실제 러너·오퍼레이터와 붙여 보는 것은 CI 의 데스크톱 E2E 잡이다.
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const FAKE = fileURLToPath(new URL('../desktop/fake-claude/fake-claude.mjs', import.meta.url));
const CH = '11111111-2222-4333-8444-555555555555';
const TH = '66666666-7777-4888-9999-aaaaaaaaaaaa';
const SESSION = 'bbbbbbbb-cccc-4ddd-8eee-ffffffffffff';

// 흉내 다리: 받은 요청을 calls.jsonl 에 적고, tools/list 에 답할 때 준비 파일을 만든다(mcp_bridge.rs 와 같은 때).
const MOCK_BRIDGE = `
const fs = require('node:fs');
const calls = process.env.MOCK_CALLS;
let buf = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (c) => {
  buf += c;
  let i;
  while ((i = buf.indexOf('\\n')) >= 0) {
    const line = buf.slice(0, i); buf = buf.slice(i + 1);
    if (!line.trim()) continue;
    const m = JSON.parse(line);
    fs.appendFileSync(calls, JSON.stringify({ method: m.method, params: m.params, key: process.env.HARKROOM_TURN_BRIDGE_KEY }) + '\\n');
    if (m.id == null) continue;
    let result = {};
    if (m.method === 'tools/list') { fs.writeFileSync(process.env.HARKROOM_MCP_READY_FILE, ''); result = { tools: [{ name: 'message.post' }] }; }
    if (m.method === 'tools/call') result = process.env.MOCK_POST_ERROR
      ? { isError: true, content: [{ type: 'text', text: 'denied' }] }
      : { content: [{ type: 'text', text: JSON.stringify({ message: { seq: 7 } }) }] };
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: m.id, result }) + '\\n');
  }
});
`;

function setup(extraEnv: Record<string, string> = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'fake-claude-'));
  const bridge = join(dir, 'bridge.cjs');
  writeFileSync(bridge, MOCK_BRIDGE);
  const mcpConfig = join(dir, 'mcp.json');
  writeFileSync(
    mcpConfig,
    JSON.stringify({
      mcpServers: {
        harkroom: { type: 'stdio', command: process.execPath, args: [bridge], env: { HARKROOM_TURN_BRIDGE_KEY: 'k1' } },
        avcs: { type: 'stdio', command: 'avcs-does-not-exist', args: ['mcp'] },
      },
    }),
  );
  const env = {
    PATH: process.env.PATH ?? '',
    HOME: dir,
    CLAUDE_CONFIG_DIR: join(dir, 'cfg'),
    HARKROOM_MCP_READY_FILE: join(dir, 'mcp-ready'),
    HARKROOM_TURN_ID: 'turn-1',
    MOCK_CALLS: join(dir, 'calls.jsonl'),
    ...extraEnv,
  };
  return { dir, mcpConfig, env };
}

function runCli(args: string[], env: NodeJS.ProcessEnv) {
  return new Promise<{ code: number | null; out: string }>((resolve) => {
    const p = spawn(process.execPath, [FAKE, ...args], { env, stdio: ['ignore', 'pipe', 'pipe'] });
    let out = '';
    p.stdout.on('data', (d) => (out += d));
    p.on('exit', (code) => resolve({ code, out }));
  });
}

async function until(cond: () => boolean, ms = 10_000) {
  const end = Date.now() + ms;
  while (!cond()) {
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 50));
  }
}

// 다른 프로세스가 쓰는 중일 수 있는 줄 단위 JSON 파일을 읽는다 — 줄바꿈까지 써진 줄만 본다.
// 막 만들어진 빈 파일은 [] 이고, 끝까지 써진 줄이 깨졌으면 그대로 던진다.
function readJsonl(file: string) {
  return readFileSync(file, 'utf8').split('\n').slice(0, -1).map((l) => JSON.parse(l));
}

function transcript(cfg: string): Array<Record<string, unknown>> {
  const projects = join(cfg, 'projects');
  if (!existsSync(projects)) return [];
  for (const d of readdirSync(projects)) {
    const f = join(projects, d, `${SESSION}.jsonl`);
    if (existsSync(f)) return readJsonl(f);
  }
  return [];
}

function startTurn(extraEnv: Record<string, string> = {}) {
  const s = setup(extraEnv);
  const args = ['--session-id', SESSION, '--permission-mode', 'auto', '--allowedTools', 'a', 'b',
    '--settings', '{"hooks":{}}', '--no-chrome', '--mcp-config', s.mcpConfig, '--strict-mcp-config'];
  const p = spawn(process.execPath, [FAKE, ...args], { env: s.env, cwd: s.dir, stdio: ['pipe', 'pipe', 'pipe'] });
  let screen = '';
  p.stdout.on('data', (d) => (screen += d));
  const exited = new Promise<number | null>((r) => p.on('exit', (code) => r(code)));
  return { ...s, p, exited, screen: () => screen };
}

const PROMPT = `channelId: ${CH}\nthreadRootId: ${TH}\n지금 시각: 2026-12-11\n\n안녕`;

describe('readJsonl', () => {
  it('reads only finished lines while the file is still being written', () => {
    const f = join(mkdtempSync(join(tmpdir(), 'fake-claude-')), 'a.jsonl');
    for (const [text, want] of [
      ['', []],
      ['{"a":', []],
      ['{"a":1}\n', [{ a: 1 }]],
      ['{"a":1}\n{"b"', [{ a: 1 }]],
    ] as const) {
      writeFileSync(f, text);
      expect(readJsonl(f)).toEqual(want);
    }
  });

  it('still throws when a finished line is broken JSON', () => {
    const f = join(mkdtempSync(join(tmpdir(), 'fake-claude-')), 'a.jsonl');
    writeFileSync(f, '{"a":\n{"b":1}\n');
    expect(() => readJsonl(f)).toThrow(SyntaxError);
  });
});

describe('fake claude', () => {
  it('answers --version and auth status like a logged-in claude', async () => {
    const { env } = setup();
    expect((await runCli(['--version'], env)).out.trim()).toMatch(/\(Claude Code\)$/);
    const st = await runCli(['auth', 'status'], env);
    expect(st.code).toBe(0);
    expect(JSON.parse(st.out).loggedIn).toBe(true);
  });

  it('runs one turn: MCP ready before the ready screen, posts once, then ends the transcript', async () => {
    const t = startTurn();
    try {
      // 준비 화면(❯ + NBSP)이 뜰 때는 다리가 tools/list 를 이미 받아 준비 파일이 있다.
      await until(() => /[❯›] /.test(t.screen()));
      expect(existsSync(t.env.HARKROOM_MCP_READY_FILE)).toBe(true);
      expect(transcript(t.env.CLAUDE_CONFIG_DIR)).toEqual([]);

      // 러너처럼: 괄호 붙여넣기 → 따로 \r.
      t.p.stdin.write(`\x1b[200~${PROMPT}\x1b[201~`);
      await new Promise((r) => setTimeout(r, 100));
      t.p.stdin.write('\r');

      await until(() => transcript(t.env.CLAUDE_CONFIG_DIR).length === 3);
      const recs = transcript(t.env.CLAUDE_CONFIG_DIR);
      expect(recs.map((r) => r.type)).toEqual(['user', 'assistant', 'system']);
      expect((recs[0]!.message as { content: string }).content).toBe(PROMPT);
      expect((recs[1]!.message as { stop_reason: string }).stop_reason).toBe('end_turn');
      expect(recs[2]).toMatchObject({ subtype: 'turn_duration', pendingBackgroundAgentCount: 0 });
      for (const r of recs) expect(Number.isNaN(Date.parse(String(r.timestamp)))).toBe(false);

      const calls = readJsonl(t.env.MOCK_CALLS);
      expect(calls.map((c) => c.method)).toEqual(['initialize', 'notifications/initialized', 'tools/list', 'tools/call']);
      expect(calls.every((c) => c.key === 'k1')).toBe(true);
      expect(calls[3].params).toEqual({
        name: 'message.post',
        arguments: { channelId: CH, threadRootId: TH, body: 'e2e-fake-claude ok (turn turn-1)' },
      });
      // 관문 정규식에 걸릴 글자를 찍지 않는다(pty.rs DEFAULT_GATE_PATTERN 의 일부).
      expect(t.screen()).not.toMatch(/✔|Do you want to|Press enter|Pasted\s*text/);

      // 러너가 거둘 때까지 살아 있다가 SIGTERM 에 0 으로 끝난다.
      t.p.kill('SIGTERM');
      expect(await t.exited).toBe(0);
    } finally {
      t.p.kill('SIGKILL');
    }
  });

  it('omits threadRootId for a channel top-level prompt', async () => {
    const t = startTurn();
    try {
      await until(() => /❯ /.test(t.screen()));
      t.p.stdin.write(`\x1b[200~channelId: ${CH}\nthreadRootId: 채널 최상위(없음)\n\nhi\x1b[201~\r`);
      await until(() => transcript(t.env.CLAUDE_CONFIG_DIR).length === 3);
      const post = readJsonl(t.env.MOCK_CALLS)[3];
      expect(post.params.arguments).toEqual({ channelId: CH, body: 'e2e-fake-claude ok (turn turn-1)' });
      t.p.kill('SIGTERM');
      expect(await t.exited).toBe(0);
    } finally {
      t.p.kill('SIGKILL');
    }
  });

  it('keeps working without posting when asked to hold, until it is stopped', async () => {
    const t = startTurn();
    try {
      await until(() => /❯\u00a0/.test(t.screen()));
      t.p.stdin.write(`\x1b[200~${PROMPT} e2e-hold-turn\x1b[201~\r`);
      const logFile = join(t.env.CLAUDE_CONFIG_DIR, 'fake-claude.log');
      await until(() => /hold: waiting/.test(readFileSync(logFile, 'utf8')));
      expect(transcript(t.env.CLAUDE_CONFIG_DIR).map((r) => r.type)).toEqual(['user']);
      expect(readFileSync(t.env.MOCK_CALLS, 'utf8')).not.toMatch(/tools\/call/);
      t.p.kill('SIGTERM');
      expect(await t.exited).toBe(0);
    } finally {
      t.p.kill('SIGKILL');
    }
  });

  it('does not write end_turn and exits 1 when message.post fails', async () => {
    const t = startTurn({ MOCK_POST_ERROR: '1' });
    try {
      await until(() => /❯ /.test(t.screen()));
      t.p.stdin.write(`\x1b[200~${PROMPT}\x1b[201~\r`);
      expect(await t.exited).toBe(1);
      expect(transcript(t.env.CLAUDE_CONFIG_DIR).map((r) => r.type)).toEqual(['user']);
      expect(readFileSync(join(t.env.CLAUDE_CONFIG_DIR, 'fake-claude.log'), 'utf8')).toMatch(/message\.post isError/);
    } finally {
      t.p.kill('SIGKILL');
    }
  });
});
