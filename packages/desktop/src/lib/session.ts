/**
 * 세션 보관. 데스크탑 앱에서는 **OS 키체인**(macOS Keychain / Windows Credential Manager /
 * Linux Secret Service)에 넣고, 그것이 없는 환경(브라우저 개발·테스트)에서는 `localStorage`로
 * 물러난다.
 *
 * 왜 비동기인가: 키체인 접근은 Tauri IPC 뒤에 있어 필연적으로 비동기다. `localStorage`가
 * 동기라서 이 표면도 동기였지만, 키체인을 지원하려면 여기서 한 번 바꾸는 것이 호출부마다
 * 우회로를 만드는 것보다 낫다.
 *
 * 한계를 분명히 적는다: **폴백 경로의 토큰은 평문이다.** 브라우저 개발에서는 그것을 받아들이고
 * (배포되는 표면이 아니다), 배포되는 데스크탑 앱에서는 키체인을 쓴다.
 *
 * ## 저장 구조 (#164)
 *
 * - 단일 세션(`murmur.session`)에서 N개 커뮤니티 지원(`harkroom.sessions`)으로 변경.
 * - 키: 커뮤니티 구분은 계정 id다. URL(baseUrl)이 아니다 — 같은 서버가 localhost와 LAN IP 등 여러 URL 로 닿을 수 있어 URL 로 키를 두면 같은 커뮤니티가 목록에 두 번 나타난다.
 * - accountId는 서버 DB의 UUID라 어느 URL로 접근해도 동일하고, 다른 서버와는 다르다.
 */
import { useActiveStore } from '../state/communities';
import { nowT } from '../i18n/useT';
import { desktopOs } from './platform';
import type { MessageKey } from '../i18n';

export interface StoredCommunity {
  accountId: string;
  baseUrl: string;
  token: string;
  handle: string;
  /**
   * 이 기기에서 붙인 표시 이름(#165). **명시적 `null` 이 "붙이지 않았다"** 다 —
   * 그때 화면은 호스트명으로 떨어진다(`state/communities.ts::communityLabel`).
   *
   * 왜 `prefs.ts` 가 아니라 여기인가: 커뮤니티 목록의 영속 사본이 이 파일 하나뿐이고
   * 그 키가 계정 id 다. 이름만 다른 저장소에 두면 목록이 두 벌이 되어, 커뮤니티를 빼도
   * 이름이 남는 고아가 생긴다. 키체인에 넣는 것이 과한 것도 아니다 — 어차피 같은 항목
   * 하나에 함께 실린다. **서버에 보내지 않는다.**
   */
  label: string | null;
  /**
   * 로그인 칸에 넣은 ID. handle 과 다를 수 있다 — 세션이 끝났을 때 「다시 로그인」 패널이 고정 글자로 채운다.
   * 이 칸 전의 보관본에는 없다(그때 패널은 칸을 연다). 비밀이 아니지만 같은 항목에 함께 실린다.
   */
  loginId?: string | null;
}

export interface StoredSessions {
  active: string | null;
  communities: StoredCommunity[];
}

const KEY = 'harkroom.sessions';
const LEGACY_KEY = 'murmur.session';

/**
 * 키체인 쓰기가 실패했을 때 사람 앞에 세우는 문구(#212).
 *
 * 두 가지를 **다** 말해야 한다: 저장이 안 됐다는 것과, 지금은 계속 쓸 수 있지만 앱을 다시
 * 켜면 다시 로그인해야 한다는 것. 앞만 말하면 사람은 무엇이 걸린 일인지 모르고, 뒤를 빼면
 * 다음 기동의 로그아웃이 여전히 이유 없는 로그아웃으로 남는다 — 이 이슈가 고치려는 것이 그것이다.
 *
 * 문구는 영어다(저장소 관례 — UI 문자열은 영어, 주석은 한국어).
 */
const SAVE_FAILED_NOTICE: MessageKey = 'notice.sessionSaveFailed';
const SAVE_FAILED_NOTICE_LINUX: MessageKey = 'notice.sessionSaveFailedLinux';

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

function tauriInvoke(): Invoke | null {
  const internals = (globalThis as { __TAURI_INTERNALS__?: { invoke?: Invoke } }).__TAURI_INTERNALS__;
  return typeof internals?.invoke === 'function' ? internals.invoke : null;
}

/**
 * 저장본을 읽을 때 **없는 키를 채운다**(#165). `label` 이 나중에 생긴 필드라, 예전에
 * 저장된 항목은 `undefined` 로 올라온다 — 그것을 그대로 흘리면 `label: string | null` 이라는
 * 타입이 거짓이 되고, "이름 없음" 과 "필드 없음" 이 코드 안에서 갈린다.
 */
const normalize = (parsed: StoredSessions): StoredSessions => ({
  active: parsed.active ?? null,
  communities: dedupeByAccount(parsed.communities.map((c) => ({ ...c, label: c.label ?? null }))),
});

/**
 * 같은 계정 id 가 둘 적힌 보관본을 하나로 접는다. 설정의 추가 흐름이 보관본을 `push` 만 하던
 * 때, 기동이 떨어뜨린 커뮤니티를 다시 붙이면 같은 계정이 두 번 적혔다. 둘 다 띄우면 같은
 * 커뮤니티에 WS 가 둘 붙는다.
 *
 * **뒤의 것이 이긴다** — 나중에 적힌 쪽이 새로 받은 토큰이다. 이름은 뒤의 것에 없으면 앞의
 * 것을 살린다(추가 흐름은 이름을 `null` 로 적었다). 자리는 처음 나온 곳을 지킨다.
 * 계정 id 가 빈 항목(옛 단일 세션을 옮긴 것)은 접지 않는다 — 무엇과 같은지 알 수 없다.
 */
function dedupeByAccount(communities: StoredCommunity[]): StoredCommunity[] {
  const out: StoredCommunity[] = [];
  const at = new Map<string, number>();
  for (const c of communities) {
    const i = c.accountId ? at.get(c.accountId) : undefined;
    if (i === undefined) {
      if (c.accountId) at.set(c.accountId, out.length);
      out.push(c);
    } else {
      out[i] = { ...c, label: c.label ?? out[i]!.label };
    }
  }
  return out;
}

const readPlain = (): StoredSessions | null => {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as StoredSessions;
    return parsed.communities && Array.isArray(parsed.communities) ? normalize(parsed) : null;
  } catch { return null; }
};

const writePlain = (s: StoredSessions): void => {
  try { localStorage.setItem(KEY, JSON.stringify(s)); } catch { /* 저장 불가 환경 허용 */ }
};

const clearPlain = (): void => {
  try { localStorage.removeItem(KEY); } catch { /* noop */ }
};

const parse = (raw: unknown): StoredSessions | null => {
  if (typeof raw !== 'string' || !raw) return null;
  try {
    const parsed = JSON.parse(raw) as StoredSessions;
    return parsed.communities && Array.isArray(parsed.communities) ? normalize(parsed) : null;
  } catch { return null; }
};

const readLegacyPlain = (): { baseUrl: string; token: string } | null => {
  try {
    const raw = localStorage.getItem(LEGACY_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as { baseUrl: string; token: string };
    return parsed.baseUrl && parsed.token ? parsed : null;
  } catch { return null; }
};

/**
 * `load()` 가 **지금 키체인을 두드리고 있다**고 알리는 자리(`#460`).
 *
 * ## 왜 필요한가 — 화면이 사유를 지어내지 않으려면 사실이 필요하다
 *
 * 실측(2026-09-05): 키체인 승인 대기가 **36분** 이어지는 동안 화면은 `Connecting…` 한 줄
 * 이었다. 그 문구는 두 가지로 틀렸다 — 서버에 접속하고 있지 않았고(아직 세션도 못 읽었다),
 * 사람이 무엇을 해야 하는지 말하지 않았다(시스템 대화상자가 떠 있었다).
 *
 * `#450` 이 고친 것은 **앱이 멎는 것**이고, 이 신호가 고치는 것은 **말하지 않는 것**이다.
 * 둘은 다른 문제다.
 *
 * ## 왜 타이머가 아니라 콜백인가 — **재는 대상이 다르다**
 *
 * 화면 쪽에서 "부팅이 오래 걸리면 키체인이겠지"로 추측할 수도 있다. **그것이 사유를
 * 지어내는 것이다.** 폴백 경로(`localStorage`)는 키체인을 아예 안 두드리고, 그때 느린
 * 것은 다른 사정이다. 이 콜백은 `invoke('secret_get')` 을 **부르기 직전에만** 불린다 —
 * 즉 화면이 아는 것은 추측이 아니라 관측이다.
 *
 * 언제 **말할지**(몇 초 뒤부터 문구를 세울지)는 화면의 판단이고 여기 있지 않다.
 * 이 층은 사실만 올린다(`#431` 의 "판단하지 않는다. 관측을 노출한다"와 같은 선).
 */
export type KeychainWaitObserver = () => void;

export const sessionStore = {
  async load(onKeychainWait?: KeychainWaitObserver): Promise<StoredSessions | null> {
    const invoke = tauriInvoke();
    if (!invoke) {
      const newFormat = readPlain();
      if (newFormat) return newFormat;
      const legacy = readLegacyPlain();
      if (!legacy) return null;
      const migrated: StoredSessions = {
        active: null,
        communities: [{ accountId: '', baseUrl: legacy.baseUrl, token: legacy.token, handle: '', label: null }],
      };
      writePlain(migrated);
      localStorage.removeItem(LEGACY_KEY);
      return migrated;
    }
    try {
      // **두드리기 직전에 알린다.** 이 한 줄이 화면이 "키체인을 기다린다"고 말할 수 있는
      // 유일한 근거다 — 폴백 경로는 여기 오지 않으므로 그쪽에서는 그 문구가 안 선다.
      onKeychainWait?.();
      const fromKeychain = parse(await invoke('secret_get', { key: KEY }));
      if (fromKeychain) return fromKeychain;
      const legacy = readLegacyPlain();
      if (!legacy) return null;
      const migrated: StoredSessions = {
        active: null,
        communities: [{ accountId: '', baseUrl: legacy.baseUrl, token: legacy.token, handle: '', label: null }],
      };
      await invoke('secret_set', { key: KEY, value: JSON.stringify(migrated) });
      localStorage.removeItem(LEGACY_KEY);
      return migrated;
    } catch {
      return readPlain();
    }
  },

  async save(s: StoredSessions): Promise<void> {
    const invoke = tauriInvoke();
    if (!invoke) { writePlain(s); return; }
    try {
      await invoke('secret_set', { key: KEY, value: JSON.stringify(s) });
      localStorage.removeItem(LEGACY_KEY);
    } catch {
      // 평문으로 **내려가지 않는다**(#212). 키체인을 쓰겠다고 해놓고 조용히 평문이 되는 것이
      // 더 나쁘다 — 그 결정은 유지한다. 고칠 것은 아무에게도 알리지 않는 것 하나였다:
      // 세션이 어디에도 없는데 화면은 로그인 상태라, 사람은 다음 기동에 로그아웃되고 이유를
      // 알 방법이 없었다.
      //
      // 알림을 호출부에 맡기지 않고 여기서 세우는 이유: save() 를 부르는 자리가 여럿이고
      // (로그인 직후의 App, remove()), 한 곳이 확인을 빼먹으면 이 조용한 삼킴이 그대로
      // 돌아온다. 실패한 자리에서 알리면 빼먹을 수가 없다.
      //
      // 재시도는 넣지 않는다 — 키체인 잠김은 사람이 풀어야 하는 것이고, 조용한 재시도는
      // 실패를 다시 숨긴다. 이번 실행은 메모리의 세션으로 계속된다(로그인을 막지 않는다).
      // Linux 는 OS 키체인이 아니라 Secret Service(D-Bus) 다 — 없거나 잠긴 데스크톱이 흔하고 고칠 길도 달라 문구를 가른다(L1a).
      useActiveStore.getState().pushNotice(nowT()(desktopOs() === 'linux' ? SAVE_FAILED_NOTICE_LINUX : SAVE_FAILED_NOTICE));
    }
  },

  /**
   * **커뮤니티 하나만** 목록에서 뺀다(#164). 세션 하나가 죽었다고 나머지 커뮤니티의
   * 토큰까지 지우면, 이 이슈가 고치려던 것("셋 중 하나가 죽었는데 전부 잃는다")의
   * 데이터 버전이 된다.
   *
   * 지운 것이 활성이었으면 `active` 를 비운다 — 다음 기동이 첫 커뮤니티로 떨어진다.
   */
  async remove(accountId: string): Promise<void> {
    const current = await this.load();
    if (!current) return;
    const communities = current.communities.filter((c) => c.accountId !== accountId);
    if (!communities.length) return this.clear();
    await this.save({
      active: current.active === accountId ? null : current.active,
      communities,
    });
  },

  /**
   * 이 커뮤니티의 표시 이름을 보관본에 적는다(#165). `null` 은 "지운다" 다.
   *
   * 모르는 계정 id 면 **조용히 지나가지 않고 던진다** — 이름을 붙였는데 다음 기동에 사라지는
   * 것은 사용자가 원인을 볼 수 없는 실패다.
   */
  async setLabel(accountId: string, label: string | null): Promise<void> {
    const current = await this.load();
    if (!current) throw new Error('보관된 세션이 없다');
    const hit = current.communities.find((c) => c.accountId === accountId);
    if (!hit) throw new Error(`보관되지 않은 커뮤니티다: ${accountId}`);
    await this.save({
      ...current,
      communities: current.communities.map((c) => (c.accountId === accountId ? { ...c, label } : c)),
    });
  },

  /** 전부 지운다 — 마지막 커뮤니티가 사라졌거나 사용자가 명시적으로 로그아웃했을 때다. */
  async clear(): Promise<void> {
    const invoke = tauriInvoke();
    if (!invoke) { clearPlain(); localStorage.removeItem(LEGACY_KEY); return; }
    try {
      await invoke('secret_delete', { key: KEY });
      localStorage.removeItem(LEGACY_KEY);
    } catch { /* 지울 수 없으면 다음 기동에 다시 시도된다 */ }
  },
};