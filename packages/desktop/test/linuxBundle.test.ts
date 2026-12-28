// `scripts/linux-bundle.sh` — 내려받기 실패만 다시 하고, 다른 실패는 가리지 않는지 가짜 묶기 명령으로 본다.
// `scripts/linux-bundle-tools.sh` — 못 받거나 내용이 다르면 도구 폴더에 두지 않는지 가짜 git 으로 본다.
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const script = join(import.meta.dirname, '../scripts/linux-bundle.sh');
const GET = ' Downloading https://raw.example.com/linuxdeploy-plugin-gtk.sh';
const failed = (why: string) => `failed to bundle project: \`${why}\``;

let dir: string;
beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'linux-bundle-'));
});
afterEach(() => rmSync(dir, { recursive: true, force: true }));

/** 차례로 `outs` 를 찍고 실패하다가, 다 쓰면 성공하는 묶기. 부를 때마다 실행 파일을 적어 두고 더럽힌다. */
function run(outs: string[], always = false, done = 'bundled') {
  const app = join(dir, 'app');
  const fake = join(dir, 'fake.sh');
  writeFileSync(app, 'clean');
  outs.forEach((o, i) => writeFileSync(join(dir, `out${i}`), `${o}\n`));
  writeFileSync(
    fake,
    `cd "${dir}"
n=$(cat seen 2>/dev/null | wc -l | tr -d ' ')
cat app >> seen; echo >> seen
printf dirty > app
${always ? 'n=0' : ''}
if [ -f "out$n" ]; then cat "out$n" >&2; exit 7; fi
echo '${done}'
`,
  );
  const r = spawnSync('bash', [script, app, 'bash', fake], {
    encoding: 'utf8',
    env: { ...process.env, LINUX_BUNDLE_WAITS: '0 0 0' },
  });
  return { status: r.status, out: r.stdout, seen: readFileSync(join(dir, 'seen'), 'utf8').trim().split('\n') };
}

// Windows 에는 이 스크립트를 돌릴 일이 없다.
describe.skipIf(process.platform === 'win32')('linux-bundle.sh', () => {
  it('내려받기가 잠깐 실패하면 처음 실행 파일로 되돌려 다시 묶는다', () => {
    const r = run([`${GET}\n${failed('http status: 503')}`, `${GET}\n${failed('io: Connection reset by peer')}`]);
    expect(r.status).toBe(0);
    expect(r.seen).toEqual(['clean', 'clean', 'clean']);
    expect(r.out.match(/::warning::/g)).toHaveLength(2);
  });

  it('계속 실패하면 묶기의 종료 코드로 끝난다', () => {
    const r = run([`${GET}\n${failed('http status: 503')}`], true);
    expect(r.status).toBe(7);
    expect(r.seen).toHaveLength(4);
    expect(r.out).toContain('::error::');
  });

  it.each([
    ['없는 파일', `${GET}\n${failed('http status: 404')}`],
    ['받은 뒤의 실패', `${GET}\n    Bundling a.AppImage\n${failed('failed to run linuxdeploy')}`],
    ['내려받기가 아닌 연결 오류', `    Bundling a.AppImage\n${failed('connection refused')}`],
    ['묶기 오류가 아닌 실패', `${GET}\nerror: connection timeout`],
  ])('%s 은 다시 하지 않는다', (_, out) => {
    const r = run([out]);
    expect(r.status).toBe(7);
    expect(r.seen).toHaveLength(1);
    expect(r.out).not.toContain('::warning::');
  });

  it('묶였어도 미리 받아 둔 플러그인을 새로 받았으면 실패한다', () => {
    const r = run([], false, GET);
    expect(r.status).toBe(1);
    expect(r.out).toContain('::error::');
  });
});

describe.skipIf(process.platform === 'win32')('linux-bundle-tools.sh', () => {
  /** `fetches` 번째 받기부터 성공하고 `show` 가 엉뚱한 내용을 주는 git. */
  function tools(fetches: number) {
    const bin = join(dir, 'bin');
    mkdirSync(bin);
    writeFileSync(
      join(bin, 'git'),
      `#!/bin/sh
case "$*" in
  *fetch*) echo x >> "${dir}/fetched"; [ "$(wc -l < "${dir}/fetched")" -ge ${fetches} ] ;;
  *show*) echo changed ;;
esac
`,
      { mode: 0o755 },
    );
    const r = spawnSync('bash', [join(import.meta.dirname, '../scripts/linux-bundle-tools.sh')], {
      encoding: 'utf8',
      env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, XDG_CACHE_HOME: dir, LINUX_BUNDLE_WAITS: '0 0' },
    });
    return { status: r.status, out: r.stdout, put: readdirSync(join(dir, 'tauri')) };
  }

  it('잠깐 못 받으면 다시 받고, sha256 이 다르면 두지 않고 실패한다', () => {
    const r = tools(2);
    expect(r.out.match(/::warning::/g)).toHaveLength(1);
    expect(r.out).toContain('sha256');
    expect(r).toMatchObject({ status: 1, put: [] });
  });

  it('계속 못 받으면 실패한다', () => {
    const r = tools(99);
    expect(r.out.match(/::warning::/g)).toHaveLength(2);
    expect(r).toMatchObject({ status: 1, put: [] });
  });
});
