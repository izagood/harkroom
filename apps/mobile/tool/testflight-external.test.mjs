// node --test apps/mobile/tool/testflight-external.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { buildState, pickExternalGroup, submissionOutcome, tagMatchesVersion } from './testflight-external.mjs';

const group = (id, name, isInternalGroup) => ({ id, attributes: { name, isInternalGroup } });

test('이름이 같은 외부 그룹만 고른다 — 같은 이름의 내부 그룹은 고르지 않는다', () => {
  const groups = [group('i', 'Beta', true), group('e', 'Beta', false), group('x', 'Beta 2', false)];
  assert.equal(pickExternalGroup(groups, 'Beta')?.id, 'e');
});

test('그룹이 없거나 이름이 겹치면 고르지 않는다', () => {
  assert.equal(pickExternalGroup([], 'Beta'), null);
  assert.equal(pickExternalGroup(undefined, 'Beta'), null);
  assert.equal(pickExternalGroup([group('i', 'Beta', true)], 'Beta'), null);
  assert.equal(pickExternalGroup([group('a', 'Beta', false), group('b', 'Beta', false)], 'Beta'), null);
  // 부분 일치·대소문자 차이는 다른 그룹이다.
  assert.equal(pickExternalGroup([group('a', 'beta', false)], 'Beta'), null);
});

test('빌드 처리 상태', () => {
  assert.equal(buildState(null), 'wait');
  assert.equal(buildState({ attributes: { processingState: 'PROCESSING' } }), 'wait');
  assert.equal(buildState({ attributes: { processingState: 'VALID' } }), 'ready');
  assert.equal(buildState({ attributes: { processingState: 'FAILED' } }), 'failed');
  assert.equal(buildState({ attributes: { processingState: 'INVALID' } }), 'failed');
});

test('태그 판과 pubspec 판이 같아야 한다', () => {
  assert.equal(tagMatchesVersion('mobile-v1.0.0', '1.0.0+1'), true);
  assert.equal(tagMatchesVersion('mobile-v1.0.0', '1.0.0'), true);
  assert.equal(tagMatchesVersion('mobile-v1.0.1', '1.0.0+1'), false);
  assert.equal(tagMatchesVersion('mobile-v1.0', '1.0.0+1'), false);
  assert.equal(tagMatchesVersion('mobile-v1.0.0-rc1', '1.0.0+1'), false);
  assert.equal(tagMatchesVersion('v1.0.0', '1.0.0+1'), false);
  assert.equal(tagMatchesVersion(undefined, '1.0.0'), false);
});

test('베타 심사 제출: 이미 낸 빌드는 다시 내지 않고, 409 는 성공으로 덮지 않는다', () => {
  assert.equal(submissionOutcome(true, 0), 'already');
  assert.equal(submissionOutcome(false, 201), 'submitted');
  assert.equal(submissionOutcome(false, 409), 'error');
  assert.equal(submissionOutcome(false, 403), 'error');
});
