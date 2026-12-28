// Linux 앱을 묶고 서명을 확인하는 스크립트들을 가짜 도구와 임시 키로 돌려 본다.
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { spawnSync } from 'node:child_process';
import { createHash, generateKeyPairSync, sign, type KeyObject } from 'node:crypto';
import { mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const scripts = join(import.meta.dirname, '../scripts');

let dir: string;
beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'linux-bundle-'));
});
afterEach(() => rmSync(dir, { recursive: true, force: true }));

// Windows 에는 이 스크립트를 돌릴 일이 없다.
describe.skipIf(process.platform === 'win32')('linux-bundle.sh', () => {
  const runtime = Buffer.alloc(4096, 'r');

  /** `body` 를 돌리는 묶기. 받아 둔 runtime 은 `runtime` 이고, 만든 AppImage 는 `appimage` 다. */
  function run(body: string, appimage: Buffer | null = Buffer.concat([runtime, Buffer.from('app')])) {
    mkdirSync(join(dir, 'tauri'));
    mkdirSync(join(dir, 'bundle/appimage'), { recursive: true });
    writeFileSync(join(dir, 'tauri/runtime-x86_64'), runtime);
    if (appimage) writeFileSync(join(dir, 'bundle/appimage/a.AppImage'), appimage);
    const r = spawnSync('bash', [join(scripts, 'linux-bundle.sh'), join(dir, 'bundle'), 'bash', '-c', body], {
      encoding: 'utf8',
      env: { ...process.env, XDG_CACHE_HOME: dir },
    });
    return { status: r.status, out: r.stdout };
  }

  it('받아 둔 runtime 을 넘기고, digest 자리만 다른 AppImage 를 받아들인다', () => {
    const app = Buffer.concat([runtime, Buffer.from('app')]);
    app.fill('d', 100, 116);
    const r = run('echo "runtime=$LDAI_RUNTIME_FILE"', app);
    expect(r.out).toContain(`runtime=${join(dir, 'tauri/runtime-x86_64')}`);
    expect(r.status).toBe(0);
  });

  it('묶기가 실패하면 그 종료 코드로 끝난다', () => {
    expect(run('exit 7').status).toBe(7);
  });

  it('묶였어도 도구를 새로 받았으면 실패한다', () => {
    const r = run('echo " Downloading https://example.com/linuxdeploy-x86_64.AppImage"');
    expect(r.status).toBe(1);
    expect(r.out).toContain('::error::');
  });

  it.each([
    ['다른 runtime 이 들어갔으면', Buffer.alloc(5000, 'x')],
    ['AppImage 가 없으면', null],
  ])('%s 실패한다', (_, appimage) => {
    const r = run('true', appimage);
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
    const r = spawnSync('bash', [join(scripts, 'linux-bundle-tools.sh')], {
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

describe('verify-updater-sig.mjs', () => {
  const id = Buffer.from('keyid-01');
  const pair = () => generateKeyPairSync('ed25519');
  const lines = (...l: string[]) => Buffer.from(`${l.join('\n')}\n`).toString('base64');

  /** minisign 꼴로 서명해 두고 검증을 돌린다. `name` 은 서명에 적는 파일 이름, `content` 는 검증할 때의 내용. */
  function verify(signer: KeyObject, pub: KeyObject, { name = 'a.AppImage', content = 'app' } = {}) {
    const raw = pub.export({ format: 'der', type: 'spki' }).subarray(-32);
    const pubkey = lines('untrusted comment: k', Buffer.concat([Buffer.from('Ed'), id, raw]).toString('base64'));
    writeFileSync(join(dir, 'conf.json'), JSON.stringify({ plugins: { updater: { pubkey } } }));
    const sig = sign(null, createHash('blake2b512').update('app').digest(), signer);
    const comment = `timestamp:1\tfile:${name}`;
    writeFileSync(join(dir, 'a.AppImage'), content);
    writeFileSync(
      join(dir, 'a.AppImage.sig'),
      lines(
        'untrusted comment: s',
        Buffer.concat([Buffer.from('ED'), id, sig]).toString('base64'),
        `trusted comment: ${comment}`,
        sign(null, Buffer.concat([sig, Buffer.from(comment)]), signer).toString('base64'),
      ),
    );
    const args = [join(scripts, 'verify-updater-sig.mjs'), join(dir, 'a.AppImage'), join(dir, 'conf.json')];
    return spawnSync(process.execPath, args, { encoding: 'utf8' }).status;
  }

  it('짝이 맞는 서명만 받아들인다', () => {
    const k = pair();
    expect(verify(k.privateKey, k.publicKey)).toBe(0);
    expect(verify(k.privateKey, k.publicKey, { content: 'other' })).toBe(1);
    expect(verify(k.privateKey, k.publicKey, { name: 'b.AppImage' })).toBe(1);
    expect(verify(k.privateKey, pair().publicKey)).toBe(1);
  });
});
