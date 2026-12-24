import { describe, expect, it } from 'vitest';
import { ApiError } from '../src/lib/api';
import { errorText, signInErrorText } from '../src/lib/errorText';
import { RequestFailure } from '../src/lib/api';
import { translator } from '../src/i18n';

/**
 * 서버 오류를 앱 언어로(i18n P5 ②b, security C7). 아는 code 는 사전, 모르는 code 는 서버 원문 그대로.
 */
const tEn = translator('en');
const tKo = translator('ko');

describe('errorText', () => {
  it('뜻이 code 하나로 정해지는 오류는 고른 언어의 사전 문장이다', () => {
    const e = new ApiError(409, 'handle_taken', 'an account with this handle already exists');
    expect(errorText(e, tEn)).toBe('That handle is already taken.');
    expect(errorText(e, tKo)).toBe('이미 누가 쓰는 이름이다.');
  });

  it('모르는 code·자리마다 뜻이 다른 code 는 서버 원문을 그대로 보인다 — 「무엇이」 를 잃지 않는다', () => {
    expect(errorText(new ApiError(404, 'not_found', 'no such channel'), tKo)).toBe('no such channel');
    expect(errorText(new ApiError(400, 'brand_new_code', '새 오류'), tEn)).toBe('새 오류');
  });

  it('code 모양이 이상하거나 프로토타입 이름이면 사전을 찾지 않는다(C7)', () => {
    for (const code of ['__proto__', 'constructor', 'toString', 'Has-Caps', 'a.b', '']) {
      expect(errorText(new ApiError(400, code, 'raw'), tEn), code).toBe('raw');
    }
  });

  it('글이 없는 오류는 넘긴 대체 문구, 없으면 일반 문장', () => {
    expect(errorText(undefined, tEn, 'Could not save')).toBe('Could not save');
    expect(errorText({}, tKo)).toBe('요청이 처리되지 않았다.');
    expect(errorText(new Error('boom'), tEn)).toBe('boom');
  });
});

describe('errorText — 답 못 받은 실패', () => {
  it('시한 초과는 날 영어 대신 사전의 일반 문장', () => {
    expect(errorText(new RequestFailure('timeout', 'request timed out'), tEn)).toBe('The request did not go through.');
  });
  it('닿지 못한 실패는 지금처럼 원래 글자', () => {
    expect(errorText(new RequestFailure('unreachable', 'Load failed'), tEn)).toBe('Load failed');
  });
});

describe('errorText — 서버가 까닭을 숨긴 실패', () => {
  const internal = new ApiError(500, 'internal', 'internal error');
  it('원문 대신 무엇이 안 됐는지와 서버 문제라는 사실을 말한다', () => {
    expect(errorText(internal, tKo, '예약 목록을 불러오지 못했다')).toBe('예약 목록을 불러오지 못했다 — 서버에서 문제가 생겼다. 잠시 뒤 다시 해 봐라.');
    expect(errorText(internal, tKo)).toBe('서버에서 문제가 생겼다. 잠시 뒤 다시 해 봐라.');
    expect(errorText(internal, tEn)).not.toMatch(/internal/i);
  });
  it('본문 없는 5xx 도 같다 — 4xx 는 원문을 지킨다', () => {
    expect(errorText(new ApiError(502, 'unknown', 'HTTP 502'), tKo)).not.toContain('HTTP');
    expect(errorText(new ApiError(418, 'unknown', 'HTTP 418'), tKo)).toBe('HTTP 418');
  });
});

describe('signInErrorText', () => {
  it('닿지 못함 · 자격 틀림 · 서버 실패를 서로 다른 말로 가른다', () => {
    expect(signInErrorText(new TypeError('Failed to fetch'), tKo)).toBe('서버에 닿지 못했다');
    expect(signInErrorText(new ApiError(401, 'invalid_credentials', 'wrong login ID or password'), tKo)).toBe('로그인 ID 또는 비밀번호가 틀렸다.');
    expect(signInErrorText(new ApiError(500, 'internal', 'internal error'), tKo)).toContain('서버에서 문제가 생겼다');
  });
});
