// `node --test .github/scripts/cargo-lock-key.test.mjs` — ci.yml 의 `check` 잡이 부른다.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { cacheKey, withoutAppVersion } from './cargo-lock-key.mjs';

// 지어낸 글이 아니라 지금 저장소의 lock 을 쓴다 — cargo 가 lock 모양을 바꿔 버전을 못 찾게 되면 여기서 드러난다.
const path = 'packages/desktop/src-tauri/Cargo.lock';
const lock = readFileSync(new URL(`../../${path}`, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const key = (text, rustc = 'rustc 1.0.0') => cacheKey(rustc, [[path, text]]);
const swap = (re, to) => {
  const out = lock.replace(re, to);
  assert.notEqual(out, lock, `lock 에서 바꿀 자리를 찾지 못했다: ${re}`);
  return out;
};

test('앱 버전만 다르면 키가 같다', () => {
  assert.equal(key(swap(/(name = "harkroom-desktop"\nversion = ")[^"]+/, '$1999.0.0')), key(lock));
});

test('빼는 것은 버전 한 줄뿐이다', () => {
  const before = lock.split('\n');
  const after = withoutAppVersion(lock).split('\n');
  assert.equal(after.length, before.length);
  assert.equal(after.filter((l, i) => l !== before[i]).length, 1);
});

test('외부 의존의 버전·체크섬이 바뀌면 키가 다르다', () => {
  assert.notEqual(key(swap(/(name = "serde"\nversion = ")[^"]+/, '$1999.0.0')), key(lock));
  assert.notEqual(key(swap(/checksum = "[0-9a-f]{64}"/, `checksum = "${'0'.repeat(64)}"`)), key(lock));
});

test('앱의 의존 목록이나 다른 로컬 크레이트의 버전이 바뀌면 키가 다르다', () => {
  const deps = /(name = "harkroom-desktop"\nversion = "[^"]+"\ndependencies = \[\n)/;
  assert.notEqual(key(swap(deps, '$1 "new-dep",\n')), key(lock));
  assert.notEqual(key(swap(/(name = "harkroom-os"\nversion = ")[^"]+/, '$1999.0.0')), key(lock));
});

test('레지스트리에서 온 같은 이름의 패키지는 빼지 않는다', () => {
  const pkg = (v) => `[[package]]\nname = "harkroom-desktop"\nversion = "${v}"\nsource = "registry+x"\n`;
  assert.notEqual(key(pkg('1.0.0')), key(pkg('1.0.1')));
});

test('rustc 가 바뀌면 키가 다르고, 줄바꿈(CRLF)만 다르면 같다', () => {
  assert.notEqual(key(lock, 'rustc 1.0.1'), key(lock));
  assert.equal(key(lock.replace(/\n/g, '\r\n')), key(lock));
});

test('심볼릭 링크가 낀 경로로 불러도 64자 해시를 찍는다', () => {
  const dir = mkdtempSync(join(tmpdir(), 'cargo-lock-key-'));
  try {
    symlinkSync(fileURLToPath(new URL('.', import.meta.url)), join(dir, 'scripts'));
    const lockPath = fileURLToPath(new URL(`../../${path}`, import.meta.url));
    const out = execFileSync(process.execPath, [join(dir, 'scripts', 'cargo-lock-key.mjs'), lockPath], { encoding: 'utf8' });
    assert.match(out, /^[0-9a-f]{64}\n$/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
