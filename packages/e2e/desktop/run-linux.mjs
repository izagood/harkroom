// Ubuntu 데스크톱 E2E(s8) 시나리오 — run-linux.sh 가 keyring·tauri-driver 를 띄운 뒤 부른다.
//
//   1. 새 서버에 owner(e2e-keeper)를 /bootstrap 으로 만들고, 앱을 쓸 사람(e2e-user)을 초대해 admin 으로 둔다
//      (비밀번호는 회차 난수 — 비밀 없음).
//   2. **설치된 앱**을 tauri-driver 로 띄워 로그인 화면에 서버·아이디·비밀번호를 넣고 로그인한다.
//   3. 앱이 오퍼레이터를 띄워 자동 등록할 때까지(GET /operators online) 기다린다.
//   4. claude-code 에이전트를 만들고, 이 기기 오퍼레이터의 로컬 목록에 넣고(`harkroom-operator agent add` —
//      HTTP 길이 없다), 그 오퍼레이터에 배정한다.
//   5. general 채널에 @에이전트 글을 올리고, 가짜 claude 가 그 스레드에 세운 답글(REPLY_MARK)을 기다린다.
//   6. 에이전트를 e2e-keeper 에게 넘기고 e2e-user 를 member 로 내린 뒤, e2e-user 가 끝나지 않는 일을 시킨다. 앱에서 그 스레드의
//      「내가 시킨 일」 [멈추기]를 눌러 진짜 러너의 턴이 멈추고 줄이 「멈췄다」가 되는지 본다.
//   단계마다 화면을 E2E_OUT/NN-이름.png 로 남긴다(CI 아티팩트). 실패해도 마지막 화면·오퍼레이터 로그를 남긴다.
import { execFileSync } from 'node:child_process';
import { randomBytes, createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { HOLD_MARK, REPLY_MARK } from './fake-claude/fake-claude.mjs';
import { WebDriver } from './webdriver.mjs';

const server = process.env.E2E_SERVER.replace(/\/$/, '');
const app = process.env.E2E_APP;
const out = process.env.E2E_OUT;
const operatorBin = process.env.E2E_OPERATOR ?? '/usr/bin/harkroom-operator';
const driverUrl = process.env.E2E_WEBDRIVER ?? 'http://127.0.0.1:4444';
mkdirSync(out, { recursive: true });

/** 목록 응답은 배열이거나 `{<key>: [...]}` 다 — 둘 다 받는다. */
const listOf = (r, key) => (Array.isArray(r) ? r : (r?.[key] ?? []));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log(new Date().toISOString(), ...a);

async function call(method, path, body, token) {
  const res = await fetch(`${server}${path}`, {
    method,
    headers: {
      ...(body === undefined ? {} : { 'content-type': 'application/json' }),
      ...(token ? { authorization: `Bearer ${token}` } : {}),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  if (!res.ok) {
    const err = new Error(`${method} ${path} → ${res.status} ${text.slice(0, 300)}`);
    err.status = res.status;
    err.body = text;
    throw err;
  }
  return text ? JSON.parse(text) : null;
}

async function until(what, fn, timeoutMs, everyMs = 1000) {
  const end = Date.now() + timeoutMs;
  let last;
  for (;;) {
    try {
      const v = await fn();
      if (v) return v;
    } catch (e) { last = e; }
    if (Date.now() > end) throw new Error(`${timeoutMs}ms 안에 ${what} 못 함${last ? `: ${last.message}` : ''}`);
    await sleep(everyMs);
  }
}

const wd = new WebDriver(driverUrl);
let shot = 0;
async function capture(name) {
  if (!wd.sessionId) return;
  try {
    shot += 1;
    const file = join(out, `${String(shot).padStart(2, '0')}-${name}.png`);
    writeFileSync(file, await wd.screenshot());
    log('캡처', file);
  } catch (e) { log('캡처 실패', name, e.message); }
}

/**
 * 로그인 칸 셋(서버·아이디·비밀번호)을 페이지 안에서 찾아 채운다.
 * React 제어 입력은 value 만 바꾸면 상태가 안 바뀐다 — 원래 setter 로 넣고 input 이벤트를 쏜다.
 * 원소 참조를 인자로 넘기지 않는다: WebKitWebDriver 는 execute 가 돌려준 원소를 다음 execute 인자로
 * 되살리지 못해(HTMLInputElement setter 오류) 첫 CI 가 여기서 멈췄다.
 */
const FILL_LOGIN = `
  const [serverUrl, loginId, password] = arguments;
  const visible = Array.from(document.querySelectorAll('form input')).filter((i) => i.offsetParent !== null);
  const texts = visible.filter((i) => i.type !== 'password');
  const pw = visible.find((i) => i.type === 'password');
  if (texts.length < 2 || !pw) return { ok: false, texts: texts.length, pw: !!pw };
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  const put = (el, v) => { setter.call(el, v); el.dispatchEvent(new Event('input', { bubbles: true })); };
  put(texts[0], serverUrl);
  put(texts[1], loginId);
  put(pw, password);
  return { ok: true, server: texts[0].value, login: texts[1].value, pwLen: pw.value.length };`;

const SUBMIT_LOGIN = `
  const btn = Array.from(document.querySelectorAll('form button[type=submit]')).find((b) => b.offsetParent !== null);
  if (!btn) return { ok: false, reason: 'no submit button' };
  if (btn.disabled) return { ok: false, reason: 'submit disabled' };
  btn.click();
  return { ok: true };`;

const HAS_PASSWORD_INPUT = `return !!Array.from(document.querySelectorAll('input[type=password]')).find((i) => i.offsetParent !== null);`;

/** `text` 가 든 글 줄에서 답글 요약 버튼을 눌러 스레드를 연다. */
const OPEN_THREAD = `
  const [text] = arguments;
  const summary = /답글 \\d+개|\\d+ repl/;
  const bodies = Array.from(document.querySelectorAll('[data-testid="message-body-column"]')).filter((e) => e.textContent.includes(text));
  for (const b of bodies) {
    const btn = Array.from(b.querySelectorAll('button')).find((x) => summary.test(x.getAttribute('aria-label') ?? x.textContent));
    if (btn) { btn.click(); return true; }
  }
  return false;`;

/** 그 에이전트의 「내가 시킨 일」 줄 상태(없으면 null). */
const REQUESTED_PHASE = `
  return document.querySelector('[data-testid="requested-turn-' + arguments[0] + '"]')?.getAttribute('data-phase') ?? null;`;

/** 사이드바에서 그 채널을 연다 — 첫 로그인에는 마지막 채널이 없어 앱이 채널을 고르지 않은 채 선다. */
const OPEN_CHANNEL = `
  const el = document.querySelector('[data-channel-row="' + arguments[0] + '"]');
  if (!el) return false;
  el.click();
  return true;`;

const CLICK_TESTID = `
  const el = document.querySelector('[data-testid="' + arguments[0] + '"]');
  if (!el) return false;
  el.click();
  return true;`;

function collectOperatorLogs() {
  const root = join(homedir(), '.harkroom-agent', 'c');
  if (!existsSync(root)) return;
  const dest = join(out, 'operator');
  mkdirSync(dest, { recursive: true });
  for (const c of readdirSync(root)) {
    const dir = join(root, c, 'operator');
    if (!existsSync(dir)) continue;
    for (const f of readdirSync(dir)) {
      if (/\.(log|jsonl)$/.test(f)) copyFileSync(join(dir, f), join(dest, `${c}-${f}`));
    }
  }
  // 가짜 claude 의 진단 기록(fake-claude.mjs 머리말 약속)도 함께 올린다.
  const fake = join(homedir(), '.claude', 'fake-claude.log');
  if (existsSync(fake)) copyFileSync(fake, join(dest, 'fake-claude.log'));
}

/** 러너 기록에서 이 턴(채널/뿌리)의 「턴 종료」 줄을 찾는다. 없으면 null, 있으면 exitCode 문자열. */
function turnExit(channelId, rootId) {
  const root = join(homedir(), '.harkroom-agent', 'c');
  if (!existsSync(root)) return null;
  const re = new RegExp(`${channelId}/${rootId}: 턴 종료 \\(경과=\\d+ms, exitCode=([^)]*\\)?)\\)`);
  for (const c of readdirSync(root)) {
    const dir = join(root, c, 'operator');
    if (!existsSync(dir)) continue;
    for (const f of readdirSync(dir)) {
      if (!/^runner-.*\.log$/.test(f)) continue;
      const m = readFileSync(join(dir, f), 'utf8').match(re);
      if (m) return m[1];
    }
  }
  return null;
}

async function main() {
  // 1. 서버·owner
  await until('서버 /healthz', async () => (await fetch(`${server}/healthz`)).ok, 120_000);
  const password = randomBytes(18).toString('base64url');
  const keeperLogin = 'e2e-keeper';
  await call('POST', '/bootstrap', { handle: keeperLogin, loginId: keeperLogin, displayName: 'E2E Keeper', password });
  const keeper = await call('POST', '/auth/login', { loginId: keeperLogin, password });
  const keeperId = (await call('GET', '/auth/me', undefined, keeper.token)).id;
  const loginId = 'e2e-user';
  const invite = await call('POST', '/invites', {}, keeper.token);
  const user = await call('POST', '/auth/register', {
    inviteToken: invite.token, handle: loginId, loginId, displayName: 'E2E User', password,
  });
  await call('PUT', `/accounts/${user.id}/role`, { role: 'admin' }, keeper.token);
  const { token } = await call('POST', '/auth/login', { loginId, password });
  log('계정 시드 끝');

  // 2. 설치된 앱으로 로그인
  await wd.start(app);
  // 기다림도 원소 id 없이 본다 — 이 드라이버의 find 응답 모양을 믿지 않는다.
  await until('로그인 화면', async () => !!(await wd.exec(HAS_PASSWORD_INPUT)), 60_000, 500);
  await capture('connect');
  const filled = await wd.exec(FILL_LOGIN, [server, loginId, password]);
  if (!filled?.ok || filled.server !== server || filled.login !== loginId || filled.pwLen !== password.length) {
    throw new Error(`로그인 칸을 못 채움: ${JSON.stringify({ ...filled, pwLen: undefined })}`);
  }
  await capture('connect-filled');
  // 제출도 원소 참조 없이 페이지 안에서 한다(FILL_LOGIN 과 같은 까닭).
  const submitted = await wd.exec(SUBMIT_LOGIN);
  if (!submitted?.ok) throw new Error(`로그인 제출 실패: ${JSON.stringify(submitted)}`);
  await until('로그인 화면 벗어남', async () => !(await wd.exec(HAS_PASSWORD_INPUT)), 60_000, 500);
  await sleep(2000);
  await capture('signed-in');
  log('앱 로그인 끝');

  // 3. 오퍼레이터 자동 등록
  const operator = await until('오퍼레이터 등록·온라인', async () => {
    const operators = listOf(await call('GET', '/operators', undefined, token), 'operators');
    // 앱이 띄운 오퍼만 본다 — s17 재사용 때 다른 오퍼가 섞여도 안 헷갈리게.
    return operators.find((o) => o.online && o.name === 'Harkroom desktop');
  }, 120_000, 2000);
  log('오퍼레이터 온라인', operator.id);

  // 4. 에이전트 만들기 → 로컬 목록 → 배정
  const handle = 'e2e-bot';
  const agent = await call('POST', '/accounts/agents', { handle, displayName: 'E2E bot', harness: 'claude-code' }, token);
  const agentId = agent.id ?? agent.account?.id;
  if (!agentId) throw new Error(`에이전트 id 없음: ${JSON.stringify(agent).slice(0, 300)}`);
  log('에이전트', agentId);
  execFileSync(operatorBin, ['agent', 'add', agentId, '--base-url', server], { stdio: 'inherit' });
  await until('에이전트 배정', async () => {
    try {
      await call('PUT', `/accounts/agents/${agentId}/assignment`, { operatorId: operator.id }, token);
      return true;
    } catch (e) {
      if (e.status === 409 && /not_capable/.test(e.body ?? '')) return false;
      throw e;
    }
  }, 30_000, 500);
  log('배정 끝');

  // 5. 부르고 답 기다리기
  const channels = listOf(await call('GET', '/channels', undefined, token), 'channels');
  const general = channels.find((c) => c.name === 'general') ?? channels[0];
  if (!general) throw new Error('채널이 없다');
  const posted = await call('POST', `/channels/${general.id}/messages`, { body: `@${handle} e2e ping` }, token);
  const root = posted.id ?? posted.message?.id;
  log('부름', general.id, root);
  await capture('mentioned');
  const reply = await until('가짜 claude 답글', async () => {
    const r = await call('GET', `/channels/${general.id}/messages?thread=${root}`, undefined, token);
    const list = listOf(r, 'messages');
    return list.find((m) => m.authorId === agentId && String(m.body).includes(REPLY_MARK));
  }, 180_000, 2000);
  log('답글', reply.id);
  // 답글만으로는 모자란다 — 러너가 그 턴을 정상 종료(exitCode=0)로 거뒀는지도 본다.
  const exit = await until('러너 턴 종료 줄', async () => turnExit(general.id, root), 60_000, 1000);
  if (exit !== '0') throw new Error(`러너 턴이 정상 종료가 아니다: exitCode=${exit}`);
  log('턴 종료 exitCode=0');
  await sleep(1500);
  await capture('replied');

  // 6. 남의 에이전트에게 시킨 일을 앱에서 멈춘다
  await call('PATCH', `/accounts/agents/${agentId}`, { ownerAccountId: keeperId }, token);
  await call('PUT', `/accounts/${user.id}/role`, { role: 'member' }, keeper.token);
  const longJob = 'e2e long job';
  const head = await call('POST', `/channels/${general.id}/messages`, { body: longJob }, token);
  const headId = head.id ?? head.message?.id;
  await call('POST', `/channels/${general.id}/messages`, { body: `@${handle} ${HOLD_MARK}`, threadRootId: headId }, token);
  const mineHere = async () => listOf(await call('GET', '/agent-sessions?scope=visible', undefined, token), 'sessions')
    .filter((s) => s.agentAccountId === agentId && s.threadRootId === headId);
  const running = await until('멈출 수 있는 내 턴', async () => (await mineHere()).find((s) => s.requested && s.canStop && s.sessionId), 120_000);
  if (running.owned) throw new Error('남의 에이전트 줄에 owned 가 실렸다');
  await until('채널 열기', () => wd.exec(OPEN_CHANNEL, [general.id]), 30_000);
  await until('스레드 열기', () => wd.exec(OPEN_THREAD, [longJob]), 30_000);
  const phase = () => wd.exec(REQUESTED_PHASE, [agentId]);
  await until('「내가 시킨 일」 줄', async () => (await phase()) === 'working', 45_000, 500);
  await capture('requested-working');
  if (!(await wd.exec(CLICK_TESTID, [`requested-turn-stop-${agentId}`]))) throw new Error('[멈추기]가 없다');
  await until('확인 창', () => wd.exec(`return !!document.querySelector('[data-testid="confirm-ok"]');`), 10_000, 250);
  await capture('requested-confirm');
  await wd.exec(CLICK_TESTID, ['confirm-ok']);
  // 「멈췄다」는 5초만 선다 — 자주 본다.
  await until('「멈췄다」', async () => (await phase()) === 'stopped', 60_000, 200);
  await capture('requested-stopped');
  if ((await mineHere()).length !== 0) throw new Error('멈췄다고 했는데 턴이 목록에 남아 있다');
  // 가짜 claude 는 종료 신호에 0 으로 끝난다 — 그래도 「답 없음」이 아니라 「멈췄습니다」 글과 「멈춤」 상태여야 한다.
  const note = await until('멈춘 뒤 글', async () => {
    const r = await call('GET', `/channels/${general.id}/messages?thread=${headId}`, undefined, token);
    return listOf(r, 'messages').find((m) => m.authorId === agentId && m.meta?.kind === 'failure');
  }, 60_000, 1000);
  if (note.meta.failure?.code !== 'canceled' || !String(note.body).includes('멈췄습니다')) {
    throw new Error(`멈춘 뒤 글이 「멈췄습니다」가 아니다: code=${note.meta.failure?.code} body=${note.body}`);
  }
  await until('「멈춤」 상태 칩', () => wd.exec(`return !!document.querySelector('[data-testid="thread-state"][data-state="stopped"]');`), 30_000, 500);
  await capture('stopped-status');
  log('시킨 일 멈추기 끝');
  writeFileSync(join(out, 'result.json'), JSON.stringify({
    ok: true,
    operatorId: operator.id,
    agentId,
    channelId: general.id,
    rootId: root,
    replyId: reply.id,
    stoppedRootId: headId,
    serverHash: createHash('sha256').update(server).digest('hex').slice(0, 8),
  }, null, 2));
}

let code = 0;
try {
  await main();
  log('E2E 통과');
} catch (e) {
  code = 1;
  console.error('::error::', e.message);
  await capture('failed');
} finally {
  collectOperatorLogs();
  await wd.quit().catch(() => {});
}
process.exit(code);
