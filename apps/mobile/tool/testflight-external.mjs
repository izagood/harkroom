#!/usr/bin/env node
// 방금 올린 빌드를 TestFlight **외부** 테스트 그룹에 붙이고 베타 앱 심사(Beta App Review)에 낸다.
//
// `mobile-v*` 태그 실행(`.github/workflows/testflight.yml`)에서만 부른다. main 머지는 지금처럼
// 내부 그룹까지만 간다 — 바깥 사람에게 나가는 판은 사람이 태그로 이름을 붙인 판뿐이다.
//
// **정식 출시 심사(App Store 제출)는 하지 않는다.** 이 스크립트가 부르는 API 는 TestFlight 쪽
// (betaGroups·betaAppReviewSubmissions·betaBuildLocalizations)뿐이다. 정식 제출은 사람이
// App Store Connect 에서 손으로 한다(출시 결정 D4: 수동 출시 + 7일 단계적 출시).
//
// 비밀값은 인자로 받지 않고(프로세스 목록·셸 기록에 남는다) 환경 변수와 키 **파일 경로**로만 받는다.
// 로그에는 값이 아니라 단계와 HTTP 상태만 남긴다 — 오류 본문은 요청 정보를 되비칠 수 있어 싣지 않는다.
//
// 사용법:
//   ASC_KEY_ID=... ASC_ISSUER_ID=... ASC_PRIVATE_KEY_PATH=... ASC_APP_ID=... \
//   BUILD_NUMBER=123 EXTERNAL_GROUP='그룹 이름' [WHAT_TO_TEST='...'] [WHAT_TO_TEST_LOCALE=en-US] \
//     node apps/mobile/tool/testflight-external.mjs
//   TAG=mobile-v1.0.0 node apps/mobile/tool/testflight-external.mjs check-tag   # 빌드 전 판 맞춰 보기
//
// 끝 코드: 0 성공 · 1 API 실패 · 2 인자 없음 · 3 외부 그룹 없음 · 4 빌드 처리 실패 · 5 처리 대기 시간 초과

import { createSign } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

/**
 * 이름이 정확히 같은 **외부** 그룹 하나를 고른다. 내부 그룹은 고르지 않는다 — 내부 그룹에 붙이면
 * 베타 심사 없이 바로 나가므로 이 길의 뜻(외부 배포)과 다르다. 없으면 null.
 */
export function pickExternalGroup(groups, name) {
  const matches = (groups ?? []).filter(
    (g) => g?.attributes?.name === name && g?.attributes?.isInternalGroup === false,
  );
  return matches.length === 1 ? matches[0] : null;
}

/** 빌드 처리 상태를 셋으로 줄인다: ready(붙일 수 있음) · wait(아직 처리 중·목록에 없음) · failed. */
export function buildState(build) {
  const state = build?.attributes?.processingState;
  if (state === 'VALID') return 'ready';
  if (state === 'FAILED' || state === 'INVALID') return 'failed';
  return 'wait';
}

/**
 * 태그 `mobile-v<판>` 의 판이 pubspec 의 `version:`(빌드 번호 `+N` 앞)과 같은가.
 * 다르면 이름과 다른 판이 바깥에 나간다 — 빌드 전에 멈춘다.
 */
export function tagMatchesVersion(tag, pubspecVersion) {
  const m = /^mobile-v(\d+\.\d+\.\d+)$/.exec(tag ?? '');
  if (!m) return false;
  return m[1] === String(pubspecVersion ?? '').split('+')[0].trim();
}

/**
 * 베타 심사 제출을 해석한다. 이미 낸 빌드면 다시 내지 않는다 — 다시 돌리기가 깨지지 않게.
 * 409 를 "이미 냄"으로 읽지 않는다: 테스트 정보가 빠졌을 때도 409 가 와서 그것을 성공으로 덮게 된다.
 */
export function submissionOutcome(alreadySubmitted, status) {
  if (alreadySubmitted) return 'already';
  return status === 201 ? 'submitted' : 'error';
}

// 시험이 import 할 때는 아래를 돌리지 않는다.
const isMain = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isMain) await main();

async function main() {
  // `check-tag`: 빌드 전에 태그 판과 pubspec 판을 맞춰 본다(ASC 에 닿지 않는다). 태그 이름은 TAG 환경 변수로 받는다.
  if (process.argv[2] === 'check-tag') {
    const pubspec = readFileSync(new URL('../pubspec.yaml', import.meta.url), 'utf8');
    const version = /^version:\s*(\S+)/m.exec(pubspec)?.[1];
    if (!tagMatchesVersion(process.env.TAG, version)) {
      console.error(`태그(mobile-v<판>)와 pubspec 판이 다르다 — pubspec version: ${version ?? '없음'}`);
      process.exit(2);
    }
    console.log(`태그 판 = pubspec 판 (${version})`);
    return;
  }
  const need = ['ASC_APP_ID', 'ASC_KEY_ID', 'ASC_ISSUER_ID', 'ASC_PRIVATE_KEY_PATH', 'BUILD_NUMBER', 'EXTERNAL_GROUP'];
  const missing = need.filter((n) => !process.env[n]);
  if (missing.length) {
    console.error(`필요한 환경 변수가 없다: ${missing.join(' ')}`);
    process.exit(2);
  }
  const { ASC_APP_ID: appId, ASC_KEY_ID: keyId, ASC_ISSUER_ID: issuerId, ASC_PRIVATE_KEY_PATH: keyPath } = process.env;
  const buildNumber = process.env.BUILD_NUMBER;
  const groupName = process.env.EXTERNAL_GROUP;
  const whatToTest = (process.env.WHAT_TO_TEST ?? '').trim();
  const locale = process.env.WHAT_TO_TEST_LOCALE || 'en-US';
  const waitMinutes = Number.parseInt(process.env.PROCESSING_WAIT_MINUTES ?? '40', 10);

  const b64url = (buf) => Buffer.from(buf).toString('base64url').replace(/=+$/, '');
  // 토큰은 10분짜리라 처리 대기 동안 만료된다 — 요청마다 새로 만든다.
  function token() {
    const now = Math.floor(Date.now() / 1000);
    const header = b64url(JSON.stringify({ alg: 'ES256', kid: keyId, typ: 'JWT' }));
    const payload = b64url(JSON.stringify({ iss: issuerId, iat: now, exp: now + 600, aud: 'appstoreconnect-v1' }));
    const signer = createSign('SHA256');
    signer.update(`${header}.${payload}`);
    const signature = signer.sign({ key: readFileSync(keyPath, 'utf8'), dsaEncoding: 'ieee-p1363' });
    return `${header}.${payload}.${b64url(signature)}`;
  }
  async function asc(method, path, body) {
    const response = await fetch(`https://api.appstoreconnect.apple.com${path}`, {
      method,
      headers: { Authorization: `Bearer ${token()}`, ...(body ? { 'Content-Type': 'application/json' } : {}) },
      body: body ? JSON.stringify(body) : undefined,
    });
    const json = response.status === 204 ? null : await response.json().catch(() => null);
    return { status: response.status, json };
  }
  function fail(step, status, code = 1) {
    console.error(`${step} 실패: HTTP ${status}`);
    process.exit(code);
  }

  // 1. 그룹부터 찾는다 — 없으면 빌드 처리를 40분 기다릴 이유가 없다.
  const groupQuery = new URLSearchParams({ 'filter[app]': appId, 'filter[name]': groupName, limit: '50' });
  const groups = await asc('GET', `/v1/betaGroups?${groupQuery}`);
  if (groups.status !== 200) fail('외부 그룹 조회', groups.status);
  const group = pickExternalGroup(groups.json?.data, groupName);
  if (!group) {
    console.error(`App Store Connect 에 이름이 정확히 같은 외부 테스트 그룹이 하나 있어야 한다(설정값 TESTFLIGHT_EXTERNAL_GROUP).`);
    process.exit(3);
  }
  console.log('외부 그룹 찾음');

  // 2. 빌드 처리가 끝나기를 기다린다. 막 올린 빌드는 한동안 목록에 없다(next-build-number.mjs 참고).
  const buildQuery = new URLSearchParams({ 'filter[app]': appId, 'filter[version]': buildNumber, limit: '5' });
  const deadline = Date.now() + waitMinutes * 60_000;
  let build = null;
  for (;;) {
    const r = await asc('GET', `/v1/builds?${buildQuery}`);
    if (r.status !== 200) fail('빌드 조회', r.status);
    build = (r.json?.data ?? [])[0] ?? null;
    const state = buildState(build);
    if (state === 'ready') break;
    if (state === 'failed') {
      console.error(`빌드 ${buildNumber} 처리 실패(App Store Connect 가 거부했다 — 메일·ASC 화면을 본다)`);
      process.exit(4);
    }
    if (Date.now() > deadline) {
      console.error(`빌드 ${buildNumber} 처리가 ${waitMinutes}분 안에 끝나지 않았다 — 처리가 끝난 뒤 ASC 에서 그룹에 손으로 붙이거나 이 실행을 다시 돌린다`);
      process.exit(5);
    }
    console.log(`빌드 ${buildNumber} 처리 기다림(${build ? build.attributes.processingState : '목록에 아직 없음'})`);
    await new Promise((resolve) => setTimeout(resolve, 30_000));
  }
  console.log(`빌드 ${buildNumber} 처리 끝`);

  // 3. "테스트할 내용"(빌드별 문구). 외부 심사에 쓰인다. 비어 있으면 건드리지 않는다.
  if (whatToTest) {
    const locs = await asc('GET', `/v1/builds/${build.id}/betaBuildLocalizations`);
    if (locs.status !== 200) fail('테스트할 내용 조회', locs.status);
    const existing = (locs.json?.data ?? []).find((l) => l.attributes?.locale === locale);
    const r = existing
      ? await asc('PATCH', `/v1/betaBuildLocalizations/${existing.id}`, {
          data: { type: 'betaBuildLocalizations', id: existing.id, attributes: { whatsNew: whatToTest } },
        })
      : await asc('POST', '/v1/betaBuildLocalizations', {
          data: {
            type: 'betaBuildLocalizations',
            attributes: { locale, whatsNew: whatToTest },
            relationships: { build: { data: { type: 'builds', id: build.id } } },
          },
        });
    if (r.status !== 200 && r.status !== 201) fail('테스트할 내용 쓰기', r.status);
    console.log(`테스트할 내용 씀(${locale})`);
  }

  // 4. 그룹에 붙인다. 이미 붙어 있어도 204 다.
  const add = await asc('POST', `/v1/betaGroups/${group.id}/relationships/builds`, {
    data: [{ type: 'builds', id: build.id }],
  });
  if (add.status !== 204) fail('외부 그룹에 빌드 붙이기', add.status);
  console.log('외부 그룹에 붙임');

  // 5. 베타 앱 심사에 낸다(외부 그룹은 이것을 통과해야 테스터에게 보인다). 정식 출시 심사가 아니다.
  const prior = await asc('GET', `/v1/builds/${build.id}/betaAppReviewSubmission`);
  if (prior.status !== 200) fail('베타 앱 심사 제출 조회', prior.status);
  const alreadySubmitted = Boolean(prior.json?.data);
  const sub = alreadySubmitted
    ? { status: 0 }
    : await asc('POST', '/v1/betaAppReviewSubmissions', {
        data: { type: 'betaAppReviewSubmissions', relationships: { build: { data: { type: 'builds', id: build.id } } } },
      });
  const outcome = submissionOutcome(alreadySubmitted, sub.status);
  // 409 가 흔한 까닭: 앱의 베타 테스트 정보(피드백 메일·심사 연락처·로그인 계정)가 ASC 에 비어 있다.
  if (outcome === 'error') fail('베타 앱 심사 제출(409 면 ASC 의 TestFlight 테스트 정보부터 채운다)', sub.status);
  console.log(outcome === 'submitted' ? '베타 앱 심사에 냄' : '베타 앱 심사에 이미 낸 빌드');
}
