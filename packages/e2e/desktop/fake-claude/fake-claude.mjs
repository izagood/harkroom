#!/usr/bin/env node
// 시험 전용 가짜 `claude` — 데스크톱 설치본 E2E(s8 Linux, 뒤에 s17 Windows)에서 실제 Claude 없이 러너 턴 하나를 돌린다.
//
// 제품 코드는 이 파일을 모른다. CI 가 이 폴더의 `claude` 심을 오퍼레이터의 로그인 PATH 에 올려 둘 때만 쓰인다.
// 설치본(deb·AppImage·NSIS)에는 들어가지 않는다.
//
// 러너가 claude 에 기대는 것만 흉내 낸다(근거는 crates/ 의 줄):
// - `--version` → 한 줄(lane_version.rs). `auth status` → 로그인됨 JSON. `-p …`(사용량 조회 등) → 한 줄 찍고 0.
// - 턴: `--mcp-config <파일>` 의 `mcpServers.harkroom`(stdio, `harkroom-operator mcp-bridge`)을 띄워
//   initialize → notifications/initialized → tools/list 를 먼저 한다. 다리가 tools/list 에 답하면서
//   HARKROOM_MCP_READY_FILE 을 만들고, 러너는 그것을 본 뒤 프롬프트를 넣는다(turn_markers.rs).
// - 준비 화면 `❯` + U+00A0(adapter.rs CLAUDE_READY). 관문 정규식(pty.rs DEFAULT_GATE_PATTERN)에 걸릴 글자는 찍지 않는다.
// - 프롬프트는 괄호 붙여넣기(ESC[200~ … ESC[201~) 뒤 따로 오는 `\r` 로 들어온다(pty_turn.rs).
// - 받으면 기록(<CLAUDE_CONFIG_DIR 또는 ~/.claude>/projects/<폴더>/<세션>.jsonl)에 user 줄을 쓰고(전달 확인,
//   harness_errors.rs), 프롬프트 머리의 `channelId:`·`threadRootId:` 로 message.post 를 부른다(prompt_turn.rs).
// - 글이 선 **뒤에만** assistant end_turn + system turn_duration 줄을 쓴다 — 먼저 쓰면 러너가 「끝났는데 말 안 함」으로 거둔다.
//   그다음 러너의 SIGTERM 을 기다린다(turn_end.rs). 실패하면 end_turn 을 쓰지 않고 1 로 끝낸다.
// - 프롬프트에 HOLD_MARK 가 있으면 글을 쓰지 않고 계속 도는 척한다 — 사람이 멈출 때까지(SIGTERM) 산다.
//
// 진단 기록은 `<설정 폴더>/fake-claude.log` 에 남는다(CI 아티팩트로 올린다). 프롬프트 본문은 길이만 적는다.
import { spawn } from 'node:child_process';
import { appendFileSync, mkdirSync, readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

export const VERSION_LINE = '2.1.999 (Claude Code)';
export const READY_GLYPH = '❯ ';
export const REPLY_MARK = 'e2e-fake-claude ok';
export const HOLD_MARK = 'e2e-hold-turn';
const PASTE_START = '\x1b[200~';
const PASTE_END = '\x1b[201~';
const MCP_TIMEOUT_MS = 30_000;

const argv = process.argv.slice(2);
const configDir = process.env.CLAUDE_CONFIG_DIR || join(homedir(), '.claude');
const logFile = join(configDir, 'fake-claude.log');

function log(line) {
  try {
    mkdirSync(configDir, { recursive: true });
    appendFileSync(logFile, `${new Date().toISOString()} [${process.pid}] ${line}\n`);
  } catch {
    // 기록을 못 남겨도 턴은 이어 간다.
  }
}

/** `--x v` 와 `--x=v` 둘 다 받는다. 없으면 undefined. */
export function flagValue(args, ...names) {
  for (let i = 0; i < args.length; i += 1) {
    for (const n of names) {
      if (args[i] === n) return args[i + 1];
      if (args[i].startsWith(`${n}=`)) return args[i].slice(n.length + 1);
    }
  }
  return undefined;
}

/** 프롬프트 머리에서 글을 세울 곳을 읽는다. 최상위면 threadRootId 는 없다. */
export function parseTarget(prompt) {
  const uuid = '[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}';
  const ch = prompt.match(new RegExp(`^channelId:\\s*(${uuid})\\s*$`, 'm'));
  const th = prompt.match(new RegExp(`^threadRootId:\\s*(${uuid})\\s*$`, 'm'));
  return { channelId: ch?.[1], threadRootId: th?.[1] };
}

/** claude 가 쓰는 프로젝트 폴더 이름 꼴(경로 구분자 → `-`). 러너는 projects/ 아래 아무 폴더나 찾는다. */
function projectDirName(cwd) {
  return cwd.replace(/[^A-Za-z0-9]/g, '-');
}

function transcriptWriter(sessionId) {
  if (!sessionId || /[\\/\0]/.test(sessionId) || sessionId === '..') return () => {};
  const dir = join(configDir, 'projects', projectDirName(process.cwd()));
  const file = join(dir, `${sessionId}.jsonl`);
  return (record) => {
    try {
      mkdirSync(dir, { recursive: true });
      appendFileSync(file, `${JSON.stringify({ ...record, sessionId, timestamp: new Date().toISOString() })}\n`);
    } catch (e) {
      log(`transcript write failed: ${e.message}`);
    }
  };
}

/** stdio MCP 클라이언트(줄 단위 JSON-RPC). */
function startMcp(entry) {
  const child = spawn(entry.command, entry.args ?? [], {
    env: { ...process.env, ...(entry.env ?? {}) },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  const pending = new Map();
  let nextId = 1;
  let buf = '';
  child.stdout.setEncoding('utf8');
  child.stdout.on('data', (chunk) => {
    buf += chunk;
    let nl;
    while ((nl = buf.indexOf('\n')) >= 0) {
      const line = buf.slice(0, nl).trim();
      buf = buf.slice(nl + 1);
      if (!line) continue;
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        log(`mcp: not json (${line.length} bytes)`);
        continue;
      }
      const p = msg.id != null ? pending.get(msg.id) : undefined;
      if (p) {
        pending.delete(msg.id);
        clearTimeout(p.timer);
        if (msg.error) p.reject(new Error(`mcp error ${msg.error.code}: ${msg.error.message}`));
        else p.resolve(msg.result);
      }
    }
  });
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', (d) => log(`mcp stderr: ${String(d).trim().slice(0, 500)}`));
  child.on('exit', (code, sig) => {
    log(`mcp bridge exited code=${code} sig=${sig}`);
    for (const p of pending.values()) p.reject(new Error('mcp bridge exited'));
    pending.clear();
  });
  child.on('error', (e) => log(`mcp spawn error: ${e.message}`));
  const send = (obj) => child.stdin.write(`${JSON.stringify(obj)}\n`);
  return {
    child,
    notify: (method, params) => send({ jsonrpc: '2.0', method, ...(params ? { params } : {}) }),
    request: (method, params) =>
      new Promise((resolve, reject) => {
        const id = nextId++;
        const timer = setTimeout(() => {
          pending.delete(id);
          reject(new Error(`mcp ${method} timed out`));
        }, MCP_TIMEOUT_MS);
        pending.set(id, { resolve, reject, timer });
        send({ jsonrpc: '2.0', id, method, ...(params ? { params } : {}) });
      }),
  };
}

function loadHarkroomServer(path) {
  if (!path) return undefined;
  try {
    return JSON.parse(readFileSync(path, 'utf8'))?.mcpServers?.harkroom;
  } catch (e) {
    log(`mcp config unreadable: ${e.message}`);
    return undefined;
  }
}

async function runTurn() {
  const sessionId = flagValue(argv, '--session-id', '-r', '--resume');
  const writeRecord = transcriptWriter(sessionId);
  const entry = loadHarkroomServer(flagValue(argv, '--mcp-config'));
  log(`turn start session=${sessionId ?? '-'} mcp=${entry ? 'harkroom' : 'none'} cwd=${process.cwd()}`);

  let mcp;
  if (entry?.command) {
    mcp = startMcp(entry);
    try {
      await mcp.request('initialize', {
        protocolVersion: '2025-11-25',
        capabilities: {},
        clientInfo: { name: 'fake-claude', version: '0' },
      });
      mcp.notify('notifications/initialized');
      const tools = await mcp.request('tools/list');
      log(`mcp ready: ${tools?.tools?.length ?? 0} tools`);
    } catch (e) {
      log(`mcp handshake failed: ${e.message}`);
    }
  }

  let shuttingDown = false;
  const shutdown = (code) => {
    if (shuttingDown) return;
    shuttingDown = true;
    log(`exit ${code}`);
    try {
      if (process.stdin.isTTY) process.stdin.setRawMode(false);
    } catch {}
    mcp?.child.stdin.end();
    mcp?.child.kill('SIGTERM');
    process.exit(code);
  };
  process.on('SIGTERM', () => shutdown(0));
  process.on('SIGHUP', () => shutdown(0));

  process.stdout.write(`\r\n fake claude (e2e)\r\n\r\n${READY_GLYPH}`);

  if (process.stdin.isTTY) process.stdin.setRawMode(true);
  process.stdin.setEncoding('utf8');
  let raw = '';
  let pasted;
  let handled = false;
  process.stdin.on('data', async (chunk) => {
    if (handled) return;
    // Ctrl+C·Ctrl+D 는 끝낸다(사람이 터미널에서 직접 띄웠을 때).
    if (chunk === '\x03' || chunk === '\x04') return shutdown(130);
    raw += chunk;
    if (pasted === undefined) {
      const s = raw.indexOf(PASTE_START);
      const e = s >= 0 ? raw.indexOf(PASTE_END, s) : -1;
      if (e < 0) return;
      pasted = raw.slice(s + PASTE_START.length, e);
      raw = raw.slice(e + PASTE_END.length);
      // 붙여넣기가 들어왔다는 화면(진짜 claude 의 `[Pasted text #1]` 은 unsent 정규식에 걸리므로 다른 글자로).
      process.stdout.write(`(${pasted.length} chars)`);
    }
    if (!raw.includes('\r') && !raw.includes('\n')) return;
    handled = true;
    process.stdout.write('\r\n\r\n working…\r\n');
    await handlePrompt(pasted, mcp, writeRecord).then(
      () => process.stdout.write(` done — waiting for the runner\r\n\r\n${READY_GLYPH}`),
      (e) => {
        log(`turn failed: ${e.message}`);
        process.stdout.write(` failed: ${e.message}\r\n`);
        shutdown(1);
      },
    );
  });
}

async function handlePrompt(prompt, mcp, writeRecord) {
  log(`prompt received: ${prompt.length} chars`);
  writeRecord({ type: 'user', message: { role: 'user', content: prompt } });
  const { channelId, threadRootId } = parseTarget(prompt);
  if (!channelId) throw new Error('no channelId line in prompt');
  if (!mcp) throw new Error('no harkroom MCP server in --mcp-config');
  if (prompt.includes(HOLD_MARK)) {
    log('hold: waiting to be stopped');
    await new Promise(() => {});
  }
  const turnId = process.env.HARKROOM_TURN_ID ?? '-';
  const result = await mcp.request('tools/call', {
    name: 'message.post',
    arguments: {
      channelId,
      ...(threadRootId ? { threadRootId } : {}),
      body: `${REPLY_MARK} (turn ${turnId})`,
    },
  });
  if (result?.isError) {
    throw new Error(`message.post isError: ${String(result.content?.[0]?.text ?? '').slice(0, 300)}`);
  }
  log(`message.post ok channel=${channelId} thread=${threadRootId ?? '-'}`);
  writeRecord({
    type: 'assistant',
    message: { role: 'assistant', stop_reason: 'end_turn', content: [{ type: 'text', text: REPLY_MARK }] },
  });
  writeRecord({ type: 'system', subtype: 'turn_duration', pendingBackgroundAgentCount: 0 });
}

async function main() {
  if (argv.includes('--version') || argv.includes('-v')) {
    process.stdout.write(`${VERSION_LINE}\n`);
    return;
  }
  if (argv[0] === 'auth' && argv[1] === 'status') {
    process.stdout.write(`${JSON.stringify({ loggedIn: true, authMethod: 'fake', apiProvider: 'firstParty' })}\n`);
    return;
  }
  if (argv[0] === 'auth') {
    log(`unsupported: auth ${argv[1] ?? ''}`);
    process.stderr.write('fake claude: login is not supported\n');
    process.exitCode = 1;
    return;
  }
  if (argv.includes('-p') || argv.includes('--print')) {
    log('print mode');
    process.stdout.write('fake claude: print mode is not simulated\n');
    return;
  }
  await runTurn();
}

// 심(`claude`)이 이 파일 경로로 node 를 띄울 때만 돈다. 시험이 import 할 때는 돌지 않는다.
if (/fake-claude\.mjs$/.test(process.argv[1] ?? '')) {
  main().catch((e) => {
    log(`fatal: ${e.stack ?? e.message}`);
    process.exit(1);
  });
}
