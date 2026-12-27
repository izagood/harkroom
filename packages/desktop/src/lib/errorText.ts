import { ApiError, RequestFailure } from './api';
import { en } from '../i18n/en';
import { detectLocale, isLocale, translator, type MessageKey, type Translate } from '../i18n';
import { usePrefsStore } from '../state/prefsStore';

/**
 * 서버 오류를 **앱 언어로** 적는다(i18n P5 ②b, 소유자 결정 D5-A, security C7).
 *
 * 서버 오류는 이미 `{ error: { code, message } }` 꼴이다(`ApiError.code`). 뜻이 code 하나로 정해지는
 * 오류(이름이 이미 있다·보관된 채널·너무 잦다·비밀번호가 틀렸다 …)는 사전 `apiError.<code>` 로 옮긴다.
 * **모르는 code 는 서버 원문을 그대로** 보인다 — P1 의 `reason: 'notRestarted'` 와 같은 꼴이다(아는 실패는
 * 사전, 모르는 원문은 그대로). `not_found`·`forbidden`·`bad_request` 처럼 자리마다 뜻이 다른 code 는 사전에
 * 넣지 않는다 — 일반 문장으로 덮으면 서버가 말한 「무엇이」 가 사라진다.
 *
 * - code 는 `[a-z0-9_]` 만 받는다(C7) — 그 밖이면 사전을 찾지 않는다.
 * - 사전 조회는 `Object.hasOwn` 이다 — `apiError.constructor` 같은 키로 프로토타입을 타지 않는다.
 * - 결과는 화면이 **React 텍스트로** 넣는다(지금 `err.message` 를 넣던 자리 그대로).
 *
 * @param fallback 오류에 글이 없을 때(Error 가 아닌 값 등) 쓸 말. 없으면 `apiError.generic`.
 */
export function errorText(err: unknown, t: Translate, fallback?: string): string {
  // 서버가 까닭을 숨긴 실패 — 원문이 `internal error`·`HTTP 502` 뿐이라 보여도 읽을 것이 없다. 무엇이 안 됐는지는 부른 쪽이 안다.
  if (err instanceof ApiError && (err.code === 'internal' || (err.code === 'unknown' && err.status >= 500))) {
    return fallback ? t('apiError.internalWith', { what: fallback }) : t('apiError.internal');
  }
  if (err instanceof ApiError && /^[a-z0-9_]{1,64}$/.test(err.code)) {
    const key = `apiError.${err.code}`;
    if (Object.hasOwn(en, key)) return t(key as MessageKey);
  }
  // 시한 초과는 날 영어(`request timed out`)를 보이지 않고 사전의 일반 문장으로 — 갈래별 문구는 A3 몫.
  if (err instanceof RequestFailure && err.kind === 'timeout') return t('apiError.generic');
  const raw = err instanceof Error ? err.message : typeof err === 'string' ? err : '';
  // 문장 없이 코드만 온 거절(`forbidden`)은 읽을 것이 없다 — 부른 쪽이 준 말이 있으면 그것으로 적는다.
  if (fallback && err instanceof ApiError && raw === err.code) return fallback;
  if (raw) return raw;
  return fallback ?? t('apiError.generic');
}

/**
 * 로그인·가입·클레임 화면의 실패. 답을 못 받았으면 「서버에 닿지 않는다」이고, 자격이 틀린 것은 ID 와 비밀번호 중
 * 어느 쪽인지 서버가 가르지 않으므로 여기서도 가르지 않는다(`apiError.invalid_credentials` 는 비밀번호만 묻는 자리의 말이다).
 */
export function signInErrorText(err: unknown, t: Translate): string {
  if (!(err instanceof ApiError)) return t('connect.serverUnreachable');
  if (err.code === 'invalid_credentials') return t('connect.wrongCredentials');
  return errorText(err, t);
}

/** React 밖(lib·훅 밖 함수)에서 지금 언어로. `useLocale` 과 같은 규약이다. #1305 의 `nowT()` 가 들어오면 그것으로 바꾼다. */
export function errorTextNow(err: unknown, fallback?: string): string {
  const pref = usePrefsStore.getState().locale;
  return errorText(err, translator(isLocale(pref) ? pref : detectLocale()), fallback);
}
