#!/usr/bin/env node
// Rust 빌드 캐시 키에 쓸 해시를 만든다 — `Cargo.lock` 에서 **앱 자신의 버전 한 줄만 빼고** 센다.
//
//   node .github/scripts/cargo-lock-key.mjs <Cargo.lock>...        # 64자 해시 한 줄
//
// 릴리스는 머지마다 `packages/desktop/src-tauri/Cargo.lock` 의 `harkroom-desktop` 버전을 올린다. `hashFiles` 로
// lock 을 통째로 세면 외부 의존이 그대로인데도 릴리스마다 키가 바뀌어 캐시가 거의 맞지 않는다.
//
// - 빼는 것은 `source` 가 없는 `harkroom-desktop` 패키지의 `version` 값뿐이다. 그 밖의 한 글자라도 다르면 키가 다르다.
// - `rustc -vV` 도 센다. 캐시는 키마다 한 번만 저장되므로, 러너의 rustc 가 올랐는데 키가 그대로면 매번 전부
//   다시 컴파일하면서 새로 저장하지도 못한다. 전에는 릴리스마다 키가 바뀌어 드러나지 않던 일이다.
// - 앱 버전이 든 실행 파일은 cargo 가 다시 만든다(패키지 버전이 그 크레이트의 지문에 든다). 버전이 이름에 박힌
//   번들 파일은 아무도 지우지 않으므로 `ci.yml`·`release.yml` 이 캐시를 되돌린 뒤 `target/release/bundle` 을 비운다.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync, realpathSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const APP = 'harkroom-desktop';

/** lock 글에서 앱 자신의 버전 값을 지운다. CRLF 체크아웃(Windows)도 같은 글로 만든다. */
export function withoutAppVersion(lock) {
  return lock
    .replace(/\r\n/g, '\n')
    .split(/^(?=\[\[package\]\]$)/m)
    .map((block) =>
      block.includes(`\nname = "${APP}"\n`) && !/^source = /m.test(block)
        ? block.replace(/^version = ".*"$/m, 'version = "-"')
        : block,
    )
    .join('');
}

/** `locks` 는 `[경로, 내용]` 목록이다. 경로와 길이를 함께 세어 파일 경계가 섞이지 않게 한다. */
export function cacheKey(rustc, locks) {
  const h = createHash('sha256');
  for (const [name, text] of [['rustc', rustc], ...locks.map(([p, t]) => [p, withoutAppVersion(t)])]) {
    h.update(`${name}\0${Buffer.byteLength(text)}\0${text}\0`);
  }
  return h.digest('hex');
}

// 심볼릭 링크가 낀 경로로 불러도 돈다 — 견주지 못해 말없이 끝나면 키가 빈 값이 된다.
if (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  const paths = process.argv.slice(2);
  if (paths.length === 0) {
    console.error('쓰는 법: cargo-lock-key.mjs <Cargo.lock>...');
    process.exit(2);
  }
  const rustc = execFileSync('rustc', ['-vV'], { encoding: 'utf8' }).replace(/\r\n/g, '\n');
  console.log(cacheKey(rustc, paths.map((p) => [p, readFileSync(p, 'utf8')])));
}
