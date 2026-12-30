import { MIN_SERVER_VERSION, serverCompat, type ServerVersion } from '@harkroom/shared';
import type { Translate } from '../i18n';

/**
 * **커뮤니티 한 줄에 서는 서버 버전의 문제**(#693). 문제가 없으면 `null` 이고 아무것도 적지 않는다.
 *
 * 평소의 버전·기동 시각·빌드 번호는 보이지 않는다(소유자 결정 2026-12-24, 설정 시안 5판). 사람이 답해야 할
 * 질문은 "몇 판인가"가 아니라 **"이 서버에서 이 앱이 도는가"** 이고, 그 답은 `MIN_SERVER_VERSION` 이 안다.
 * 서버가 너무 낡았다고 줄마다 말하는 자리는 여기뿐이라 이것까지 빼지는 않는다.
 *
 * 두 사정을 뭉개지 않는다(`docs/design.md` §4): 호환 하한보다 낮은 것은 **고장(danger)**, 버전을 말하지 않는
 * 옛 판은 맞는지 모르는 것이라 **주의(warning)** 다. 아직 못 받은 것과 견줄 수 없는 모양(자체 빌드)은
 * 문제라고 부르지 않는다.
 */
export interface ServerVersionProblem {
  /** 회귀선이 사정을 구별해 물을 수 있도록 사정마다 다르다. */
  testid: 'server-version-legacy' | 'server-version-incompatible';
  text: string;
  tone: 'danger' | 'warning';
  /** 할 일. */
  detail: string;
}

export function serverVersionProblem(server: ServerVersion | null, t: Translate): ServerVersionProblem | null {
  if (server === null) return null;
  if (server.version === null) {
    return {
      testid: 'server-version-legacy', tone: 'warning',
      text: t('community.version.legacy'), detail: t('community.version.legacyDetail'),
    };
  }
  if (serverCompat(server.version) !== 'too-old') return null;
  return {
    testid: 'server-version-incompatible', tone: 'danger',
    text: t('community.version.incompatible', { version: server.version }),
    detail: t('community.version.incompatibleDetail', { minVersion: MIN_SERVER_VERSION }),
  };
}
