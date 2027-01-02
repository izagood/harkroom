#!/usr/bin/env node
// updater 서명(`<파일>.sig`)을 `tauri.conf.json` 의 공개키로 검증한다 — 앱이 업데이트를 받을 때 하는 확인과 같다.
//
//   node verify-updater-sig.mjs <파일> [tauri.conf.json]
//
// 서명하는 도구(Tauri CLI)는 키가 공개키와 짝이 아니어도 서명을 만든다. 그 판은 이미 깔린 앱이 모두 거절하므로
// 릴리즈에 올리기 전에 여기서 멈춘다. 의존 없이 node 만으로 돈다.
import { createHash, createPublicKey, verify } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { basename, join } from 'node:path';

const [file, conf = join(import.meta.dirname, '../src-tauri/tauri.conf.json')] = process.argv.slice(2);

const b64 = (s) => Buffer.from(s ?? '', 'base64');
function check(ok, why) {
  if (ok) return;
  console.error(`::error::updater 서명이 맞지 않다(${basename(file)}): ${why}`);
  process.exit(1);
}

// 공개키: base64(주석 줄, base64("Ed" + 키 id 8 + 공개키 32))
const pub = b64(b64(JSON.parse(readFileSync(conf, 'utf8')).plugins.updater.pubkey).toString().split('\n')[1]);
check(pub.length === 42 && pub.toString('latin1', 0, 2) === 'Ed', '공개키를 읽지 못했다');
const key = createPublicKey({
  key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), pub.subarray(10)]),
  format: 'der',
  type: 'spki',
});

// 서명: base64(주석 줄, base64("ED" + 키 id 8 + 서명 64), 「trusted comment: …」, base64(서명 + 그 주석의 서명 64))
const [, sigLine, commentLine, globalLine] = b64(readFileSync(`${file}.sig`, 'utf8')).toString().split('\n');
const sig = b64(sigLine);
check(sig.length === 74 && sig.toString('latin1', 0, 2) === 'ED', '서명을 읽지 못했다');
check(sig.subarray(2, 10).equals(pub.subarray(2, 10)), '다른 키로 서명했다');
const digest = createHash('blake2b512').update(readFileSync(file)).digest();
check(verify(null, digest, key, sig.subarray(10)), '파일의 서명이 아니다');

const comment = commentLine?.replace(/^trusted comment: /, '') ?? '';
const signed = Buffer.concat([sig.subarray(10), Buffer.from(comment)]);
check(verify(null, signed, key, b64(globalLine)), '주석의 서명이 아니다');
check(comment.split('\t').includes(`file:${basename(file)}`), `다른 파일의 서명이다 — ${comment}`);

console.log(`ok  ${basename(file)} 의 updater 서명이 공개키로 검증된다`);
