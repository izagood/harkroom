import { useState, useEffect, useRef } from 'react';
import { ApiClient, ApiError } from '../lib/api';
import { errorText, signInErrorText } from '../lib/errorText';
import { GateClient, gateErrorText, gateProgressText, looksLikeWorkspaceAddress, pendingWorkspace,
  type PendingWorkspace } from '../lib/gate';
import { Logo } from '../components/Logo';
import { RecoveryKeyStep } from '../components/RecoveryKeyStep';
import { ConnectUpdateBanner } from '../components/ConnectUpdateBanner';
import { lastWorkspaceUrlStorage } from '../lib/prefs';
import { serverAddressReason, type AddressReason } from '../lib/serverAddress';
import { PASSWORD_MAX_LENGTH } from '@harkroom/shared';
import { JoinWithInviteForm } from '../components/JoinWithInviteForm';
import { ForgotPasswordGuide, ResetWithCodeForm } from '../components/PasswordReset';
import { useT } from '../i18n/useT';
import { communityLabel, useCommunityRegistry } from '../state/communities';
import { initialOf } from '../components/CommunitySwitcher';

/** 로그인이 성공했을 때 위로 올려 보내는 것. 두 모드가 같은 값을 다른 곳으로 보낸다. */
/** `loginId` 는 사람이 로그인 칸에 넣은 값이다 — handle 과 다를 수 있어 따로 올린다(다시 로그인 패널이 쓴다). */
type Credentials = (baseUrl: string, token: string, accountId: string, handle: string, loginId: string) => void | Promise<void>;

/**
 * 이 화면이 서는 두 자리(#165).
 *
 * - `initial`: 세션이 없다. 성공하면 `App` 이 `phase` 를 `ready` 로 옮긴다(오늘의 동작).
 * - `add`: **이미 다른 커뮤니티에 들어와 있다.** 성공은 레지스트리 등록이고, `phase` 는
 *   손대지 않는다 — `phase` 를 `connect` 로 되돌리면 다른 커뮤니티들의 라이브 연결이 화면과
 *   함께 사라진다(이 이슈가 푸는 문제 그 자체다).
 *
 * 판별 유니온으로 둔 이유: 콜백 둘을 옵셔널로 두면 배선을 잊은 자리에서도 폼이 그려지고
 * 로그인이 성공한 뒤 **아무 일도 일어나지 않는다**(docs/design.md §4 의 '눌러도 아무 일이
 * 없는 버튼'). 타입이 그 조합을 아예 만들지 못하게 한다.
 */
export type ConnectScreenProps =
  | { mode?: 'initial'; onConnected: Credentials; initialError?: string | null }
  | {
    mode: 'add'; onAdded: Credentials; onCancel(): void; initialError?: string | null;
    /**
     * 겹창이 무엇으로 열렸나. `create` 는 설정 › Communities 의 「커뮤니티 만들기」다 — 최초 진입의
     * 만들기 흐름을 **그대로** 쓰고, 성공은 다른 추가와 같이 `onAdded` 로 올라간다. 주지 않으면
     * 로그인(`signin`)으로 연다(오늘의 「커뮤니티 추가」).
     */
    start?: 'signin' | 'create';
    /**
     * 겹창을 닫으면 잃는 것이 있는 동안 참이다 — 지금은 **복구 키 단계**다. 그 키는 다시 볼 수
     * 없으므로(R1) 겹창 쪽이 바깥 클릭·Esc 로 닫지 않게 이 신호를 받는다.
     */
    onHoldOpen?(hold: boolean): void;
  };

export function ConnectScreen(props: ConnectScreenProps) {
  const t = useT();
  const { initialError = null } = props;
  const adding = props.mode === 'add';
  /** 설정에서 「커뮤니티 만들기」로 연 겹창. 만들기가 이 겹창의 처음이자 끝이다. */
  const createOnly = props.mode === 'add' && props.start === 'create';
  /**
   * 이 기기에서 세션이 끝난 커뮤니티들(designer 시안 ④ d5). 전부 끝났을 때만 이 화면으로 온다 — 하나라도 살아 있으면
   * 레일이 남은 다시 로그인 패널이 선다. 첫 실행 화면과 달리 「어디에 다시 들어갈지」를 줄로 먼저 보여 준다.
   * `add` 겹창은 이미 들어와 있는 사람의 것이라 쓰지 않는다.
   */
  const saved = useCommunityRegistry((r) => r.entries).filter((e) => e.signedOut && e.baseUrl && !adding);
  const [pickedId, setPickedId] = useState<string | null>(() => saved[0]?.id ?? null);
  /** 저장된 커뮤니티가 있을 때 첫 실행 링크 셋(초대·관리자 만들기·호스티드)은 이 한 줄 뒤에 접혀 있다. */
  const [showNew, setShowNew] = useState(false);
  const passwordRef = useRef<HTMLInputElement>(null);
  const addressRef = useRef<HTMLInputElement>(null);
  /** 로그인을 눌렀을 때 주소 칸이 못 쓰는 주소였던 까닭. 그 칸을 고치면 지운다. */
  const [addressProblem, setAddressProblem] = useState<AddressReason | null>(null);
  /** 저장된 줄 하나를 고른다 — 주소·ID 를 채운다. 누른 것이면 비밀번호로 포커스를 옮긴다(방향키는 줄에 남긴다). */
  const pickSaved = (id: string, toPassword: boolean) => {
    const e = saved.find((x) => x.id === id);
    if (!e || busy) return;
    setAddressProblem(null);
    setPickedId(id); setBaseUrl(e.baseUrl); setLoginId(e.loginId ?? ''); setError(null);
    if (toPassword) passwordRef.current?.focus();
  };
  const onSavedKey = (ev: React.KeyboardEvent<HTMLDivElement>) => {
    const step = ev.key === 'ArrowDown' || ev.key === 'ArrowRight' ? 1 : ev.key === 'ArrowUp' || ev.key === 'ArrowLeft' ? -1 : 0;
    if (!step || !saved.length) return;
    ev.preventDefault();
    const at = Math.max(0, saved.findIndex((x) => x.id === pickedId));
    const next = saved[(at + step + saved.length) % saved.length]!;
    pickSaved(next.id, false);
    ev.currentTarget.querySelector<HTMLButtonElement>(`[data-saved-id="${next.id}"]`)?.focus();
  };
  // 직전에 로그인에 성공한 주소로 채운다. 한 번도 없으면 self-host 기본값(localhost)이다.
  // 세션이 끝난 커뮤니티가 있으면 그 첫 줄의 주소·로그인 ID 로 채운다.
  const [baseUrl, setBaseUrl] = useState(() => saved[0]?.baseUrl ?? lastWorkspaceUrlStorage.load());
  const [loginId, setLoginId] = useState(() => saved[0]?.loginId ?? '');
  const [handle, setHandle] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [password, setPassword] = useState('');
  /**
   * 이 화면이 다루는 세 경우(#120). 불리언 하나로는 표현되지 않는다:
   * - `signin`: 이미 계정이 있다 (`add` 모드에서 기본이자 사실상 유일한 시작점이다)
   * - `bootstrap`: **첫 사람**. 사람 계정이 이미 있으면 서버가 409 로 막는다
   * - `register`: **초대받은 사람**. 칸별 조건·거절은 `JoinWithInviteForm` 이 맡는다
   *
   * 서버에 "지금 부트스트랩이 가능한가"를 묻는 표면이 없어서(`POST /bootstrap` 을 실제로
   * 불러 봐야 409 를 안다) 사용자가 고르게 둔다 — 추측해서 잘못된 폼을 보여주면 그게 더 나쁘다.
   */
  const [authMode, setAuthMode] = useState<'signin' | 'bootstrap' | 'register' | 'create'>(
    createOnly ? 'create' : 'signin',
  );
  const [error, setError] = useState<string | null>(initialError ?? null);
  /**
   * 비밀번호 되찾기(스레드 a6017542). `authMode` 와 따로 둔다 — 로그인 폼 위에 덮는 두 단계(안내 → 코드)일 뿐이라
   * 로그인 제출·버튼 규칙을 건드리지 않는다. 안내 단계는 서버를 부르지 않는다(R2).
   */
  const [recover, setRecover] = useState<null | 'guide' | 'code'>(null);
  const [busy, setBusy] = useState(false);

  /**
   * `create` 가 쓰는 것들. gate 주소는 **사용자가 적는다** — 이 저장소는 self-host 제품이고
   * 호스팅 서비스의 주소는 그 배포 하나의 사정이라 제품 코드가 알 이유가 없다.
   */
  const [gateUrl, setGateUrl] = useState('');
  const gateRef = useRef<HTMLInputElement>(null);
  /** 만들기를 눌렀을 때 서비스 주소가 못 쓰는 주소였나. 그 칸을 고치면 지운다. */
  const [gateProblem, setGateProblem] = useState(false);
  const [wsName, setWsName] = useState('');
  const [inviteCode, setInviteCode] = useState('');
  const [email, setEmail] = useState('');
  /** 만들어지는 중인 것. 이 값이 있으면 화면은 진행/클레임 쪽으로 넘어간다. */
  const [pending, setPending] = useState<PendingWorkspace | null>(null);
  const [progress, setProgress] = useState<string | null>(null);
  /** 클레임할 수 있게 됐는가. 폴링이 `ready` 를 본 뒤에만 참이다. */
  const [claimable, setClaimable] = useState(false);
  const pollTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  /**
   * 생성 응답에 실려 온 복구 키. **이 상태에만** 있다 — 보관본(`pendingWorkspace`)에 넣지 않으므로 앱을
   * 닫으면 사라진다(그것이 "한 번만"이다). 사람이 저장했다고 확인하면 비운다.
   */
  const [recoveryKey, setRecoveryKey] = useState<string | null>(null);

  useEffect(() => {
    if (initialError) setError(initialError);
  }, [initialError]);

  /**
   * 앱을 닫았다 열어도 **만들다 만 것을 이어받는다**. 로그인으로 연 `add` 겹창에서는 하지
   * 않는다 — 다른 서버에 로그인하러 온 사람에게 만들던 것을 들이밀지 않는다. 「커뮤니티 만들기」로
   * 연 겹창은 이어받는다: 기다리다 겹창을 닫은 사람이 다시 열면 그 자리로 돌아와야 한다.
   *
   * 이것이 없으면 기다리는 동안 앱을 닫은 사람은 `claimToken` 을 잃고, 그 토큰은 다시 볼
   * 수 없으므로 워크스페이스가 **만들어졌는데 아무도 가져갈 수 없는** 상태가 된다.
   */
  useEffect(() => {
    if (adding && !createOnly) return;
    const saved = pendingWorkspace.read();
    if (saved) { setPending(saved); setAuthMode('create'); }
  }, [adding, createOnly]);

  /**
   * 복구 키 단계 동안 겹창을 붙잡는다(`onHoldOpen`). 키를 싣는 **같은 자리에서** 부른다 — effect 로
   * 따라가게 두면 키가 그려진 뒤 한 프레임 동안 겹창이 아직 안 붙잡혀 있어, 그 사이 바깥 클릭이
   * 키를 날린다(시험이 부하에서 실제로 잡았다). 화면이 사라질 때는 놓는다.
   */
  const onHoldOpen = props.mode === 'add' ? props.onHoldOpen : undefined;
  const showRecoveryKey = (key: string | null): void => {
    setRecoveryKey(key);
    onHoldOpen?.(key !== null);
  };
  useEffect(() => () => onHoldOpen?.(false), [onHoldOpen]);

  /** 화면이 사라질 때 폴링을 멈춘다 — 안 멈추면 언마운트 뒤에도 setState 가 돈다. */
  useEffect(() => () => { if (pollTimer.current) clearTimeout(pollTimer.current); }, []);

  /**
   * 작업이 끝날 때까지 물어본다.
   *
   * **`waiting_ready` 가 오래 가는 것은 정상이다** — 만들어지기까지 사람이 한 번 승인해야
   * 하기 때문이다. 그래서 여기서 스스로 타임아웃을 두지 않는다: 화면이 먼저 포기하면
   * 아직 살아 있는 작업을 실패로 보여 주게 되고, 그 판정은 gate 쪽에 이미 있다.
   */
  const poll = async (p: PendingWorkspace) => {
    try {
      const job = await new GateClient(p.gateUrl).job(p.jobId);
      setProgress(gateProgressText(job, t));
      if (job.status === 'ready') { setClaimable(true); return; }
      if (job.status === 'failed') {
        // **진행 줄은 비운다.** 같은 문장을 진행과 오류 두 자리에 두면 화면에 두 번 뜨고,
        // 읽는 사람은 서로 다른 두 사실이라고 읽는다.
        setProgress(null);
        setError(gateProgressText(job, t));
        return;
      }
      pollTimer.current = setTimeout(() => { void poll(p); }, 5000);
    } catch (err) {
      // 폴링 실패로 **보관본을 지우지 않는다.** 네트워크가 잠깐 끊긴 것과 작업이 죽은 것을
      // 여기서 구분할 수 없고, 지우면 클레임 토큰이 함께 사라진다.
      setProgress(err instanceof ApiError ? errorText(err, t) : t('connect.gate.unreachableShort'));
      pollTimer.current = setTimeout(() => { void poll(p); }, 15000);
    }
  };

  useEffect(() => {
    if (pending && !claimable) void poll(pending);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pending?.jobId]);

  /** 워크스페이스를 만들어 달라고 한다. 성공하면 **곧바로 보관**한다. */
  const createWorkspace = async () => {
    setError(null);
    // 빈 칸이면 단추가 꺼져 있다 — 여기서 걸리는 것은 `https://` 를 뺀 주소다.
    const badAddress = serverAddressReason(gateUrl) !== null;
    setGateProblem(badAddress);
    if (badAddress) { gateRef.current?.focus(); return; }
    setBusy(true);
    try {
      const res = await new GateClient(gateUrl.trim()).create({
        name: wsName.trim(), inviteCode: inviteCode.trim(), email: email.trim(),
      });
      const p: PendingWorkspace = {
        gateUrl: gateUrl.trim().replace(/\/$/, ''), jobId: res.jobId,
        claimToken: res.claimToken, url: res.url, name: res.name,
      };
      // **응답을 화면에 그리기 전에 적는다.** 클레임 토큰은 이 응답에만 있고, 여기서
      // 앱이 죽으면 그 워크스페이스는 영영 가져갈 수 없다.
      pendingWorkspace.write(p);
      if (res.recoveryKey) showRecoveryKey(res.recoveryKey);
      setPending(p);
      setProgress(t('connect.gate.committed'));
    } catch (err) {
      setError(gateErrorText(err, t));
    } finally {
      setBusy(false);
    }
  };

  /**
   * 받아 둔 토큰으로 첫 관리자를 만든다. **사용자는 토큰을 보지도 옮겨 적지도 않는다** —
   * 손으로 옮기게 하면 그 한 번의 실수가 워크스페이스를 못 쓰게 만든다.
   */
  const claimWorkspace = async () => {
    if (!pending) return;
    setBusy(true);
    setError(null);
    try {
      const api = new ApiClient(pending.url);
      await api.claim(pending.claimToken, loginId, handle, displayName || handle, password);
      const { token } = await api.login(loginId, password);
      api.setToken(token);
      const me = await api.me();
      // 클레임이 끝나야 지운다 — 실패하면 토큰이 남아 있어야 다시 시도할 수 있다.
      pendingWorkspace.clear();
      lastWorkspaceUrlStorage.save(api.baseUrl);
      if (props.mode === 'add') await props.onAdded(api.baseUrl, token, me.id, me.handle, loginId);
      else await props.onConnected(api.baseUrl, token, me.id, me.handle, loginId);
    } catch (err) {
      setError(signInErrorText(err, t));
    } finally {
      setBusy(false);
    }
  };

  /** 만들던 것을 버린다. 보관본까지 지워야 다음 기동에 되살아나지 않는다. */
  const discardPending = () => {
    if (pollTimer.current) clearTimeout(pollTimer.current);
    pendingWorkspace.clear();
    setPending(null); setClaimable(false); setProgress(null); setError(null); showRecoveryKey(null);
  };

  const submit = async () => {
    setError(null);
    const reason = serverAddressReason(baseUrl);
    setAddressProblem(reason);
    if (reason) { addressRef.current?.focus(); return; }
    setBusy(true);
    try {
      const api = new ApiClient(baseUrl.trim());
      if (authMode === 'bootstrap') await api.bootstrap(loginId, handle, displayName || handle, password);
      // 계정 생성 라우트는 세션을 주지 않는다(`{ id }` 만) — 만든 자격증명으로 이어서
      // 로그인한다. 그래서 가입 성공이 곧 로그인 상태가 된다.
      const { token } = await api.login(loginId, password);
      // 토큰을 **여기서** 클라이언트에 싣는다. `login()` 은 토큰을 돌려주기만 하므로,
      // 싣지 않고 `me()` 를 부르면 authorization 헤더가 없어 401 이 된다(#246 — login 은
      // 200 인데 그 직후 /auth/me 가 401 이라 아무도 앱에 들어갈 수 없었다).
      api.setToken(token);
      const me = await api.me();
      // `me()` 까지 통과한 뒤에만 적는다 — 실패한 주소가 다음 기동의 기본값이 되면 안 된다.
      lastWorkspaceUrlStorage.save(api.baseUrl);
      // 성공을 **어디로** 올려 보내는가가 두 모드의 유일한 차이다. `add` 는 `onAdded` 로
      // 가고 `onConnected`(= `phase` 를 옮기는 초기 흐름)를 부르지 않는다.
      if (props.mode === 'add') await props.onAdded(api.baseUrl, token, me.id, me.handle, loginId);
      else await props.onConnected(api.baseUrl, token, me.id, me.handle, loginId);
    } catch (err) {
      setError(signInErrorText(err, t));
    } finally {
      setBusy(false);
    }
  };

  const field = 'w-full rounded-row border border-border bg-field px-3 py-2 text-fg placeholder-fg-subtle read-only:bg-surface-sunken read-only:text-fg-muted';
  /**
   * 새 비밀번호를 **정하는** 자리(첫 관리자·호스팅 클레임)에서 서버 상한을 넘었는가. 칸에 maxLength 를
   * 걸면 붙여 넣은 값이 말없이 잘리므로 문구로 알리고 제출을 막는다. 로그인은 정해 둔 것을 대는 자리라 보지 않는다.
   */
  const passwordTooLong = authMode !== 'signin' && password.length > PASSWORD_MAX_LENGTH;
  /** 코드로 비밀번호를 바꾼 뒤나 초대로 가입한 뒤의 로그인 — `submit` 의 뒷부분과 같은 길(토큰 싣기 → me → 주소 적기 → 올려 보내기). */
  const signedInWith = async (api: ApiClient, token: string, asLoginId: string) => {
    api.setToken(token);
    const me = await api.me();
    lastWorkspaceUrlStorage.save(api.baseUrl);
    if (props.mode === 'add') await props.onAdded(api.baseUrl, token, me.id, me.handle, asLoginId);
    else await props.onConnected(api.baseUrl, token, me.id, me.handle, asLoginId);
  };
  // `add` 는 겹창 안에서 그려진다 — 화면 전체를 차지하는 껍데기는 겹창이 이미 갖고 있고,
  // 여기서 창 높이(`h-full`)를 또 두면 모달 안에 빈 화면 하나가 더 생긴다.
  //
  // #342: `initial` 쪽도 창 높이를 스스로 잡지 않고 `h-full` 이다. 이제 `App` 이 창 손잡이 띠와
  // 함께 감싸므로, 여기서 화면 **전체** 높이를 다시 잡으면 띠 높이만큼 넘쳐 세로 스크롤이
  // 생긴다. 남은 높이를 채우는 것으로 충분하다.
  const shell = adding
    ? 'flex items-center justify-center'
    : 'flex h-full items-center justify-center bg-surface-sunken';
  if (recover) {
    return (
      <div className={shell}>
        <div className="w-80 space-y-3 rounded-card bg-surface-raised p-6 shadow-float">
          <p className="truncate font-mono text-meta text-fg-subtle">{baseUrl}</p>
          {recover === 'guide'
            ? <ForgotPasswordGuide onHaveCode={() => setRecover('code')} onBack={() => setRecover(null)} />
            : <ResetWithCodeForm baseUrl={baseUrl} initialLoginId={loginId} onSignedIn={(api, token) => signedInWith(api, token, loginId)} onBack={() => setRecover('guide')} />}
          {props.mode === 'add' && (
            <button type="button" className="w-full rounded-row border border-border py-1.5 text-meta font-medium hover:bg-surface" onClick={props.onCancel}>
              {t('connect.cancel')}
            </button>
          )}
        </div>
      </div>
    );
  }
  if (authMode === 'register') {
    // 칸마다 설명이 붙어 창보다 길 수 있다 — 첫 실행 화면은 여기서, 겹창은 겹창이 스크롤한다.
    return (
      <div className={adding ? 'flex justify-center' : 'flex h-full overflow-y-auto bg-surface-sunken p-4'}>
        <JoinWithInviteForm
          initialBaseUrl={baseUrl}
          initialLoginId={loginId}
          onSignedIn={signedInWith}
          onBack={() => { setAuthMode('signin'); setError(null); }}
          onCancel={props.mode === 'add' ? props.onCancel : undefined}
        />
      </div>
    );
  }
  return (
    <div className={shell}>
      <form
        className="w-80 space-y-3 rounded-card bg-surface-raised p-6 shadow-float"
        onSubmit={(e) => {
          e.preventDefault();
          // `create` 는 두 단계다 — 만들기, 그리고 준비되면 클레임.
          if (authMode === 'create') {
            // 복구 키 단계에서는 Enter 로 아무것도 하지 않는다 — 저장했다는 확인은 그 단계의 버튼만 받는다.
            if (recoveryKey) return;
            void (pending ? claimWorkspace() : createWorkspace());
            return;
          }
          void submit();
        }}
      >
        <div className="flex flex-col items-center gap-1 text-fg">
          <Logo size={48} decorative />
          {/* 제목이 이 화면이 무엇을 하는 중인지 말한다. `add` 에서 'murmur' 라고만 적으면
              이미 harkroom 안에 있는 사람에게 아무것도 알려 주지 않는다. */}
          {/* **화면 제목단 17px.** 18px(`text-lg`)이었고 4단 중 아무것도 아니었다. 이 자리는
              화면 하나가 무엇을 하는 중인지 말하는 유일한 줄이라 맨 윗단이 맞다 —
              `SettingsPage` 의 제목과 같은 단이다(그 파일에 근거를 적어 뒀다). */}
          <h1 className="text-title font-semibold">
            {authMode === 'create' ? t('connect.title.create') : adding ? t('connect.title.add') : saved.length > 0 ? t('relogin.connect.title') : 'Harkroom'}
          </h1>
          {saved.length > 0 && authMode === 'signin' && (
            <p className="text-center text-meta text-fg-muted">{t('relogin.connect.body')}</p>
          )}
        </div>
        {/* 로그인 **전**에도 업데이트할 수 있어야 한다(실측 2026-09-07): 서버에 못 붙는
            버전이면 업데이트가 필요한데, 업데이트가 로그인 뒤에만 있으면 빠져나갈 길이 없다.

            `add` 는 겹창이고 그 사람은 이미 들어와 있다 — Settings 가 열려 있으므로 이
            배너가 푸는 고리가 없다. 겹창에 업데이트 안내를 겹쳐 놓지 않는다. */}
        {!adding && <ConnectUpdateBanner />}
        {/* 입력 라벨은 **아랫단 11px**, 입력칸 자체는 본문단 13px(`field` 에 크기가 없어
            앱 기본값을 물려받는다). 라벨이 값보다 작은 것이 이 저장소의 라벨·값 짝이다
            (`settings/primitives.tsx` 의 `FIELD_LABEL`·`FIELD_BOX` 가 같은 짝이다).
            아래 '초대 토큰 있나' 같은 곁길 버튼도 같은 아랫단이다 — 폼을 채우는 사람이
            읽는 것은 라벨과 오류 한 줄이고, 그 오류만 본문단으로 올렸다. */}
        {/* `create` 는 **서버 주소를 묻지 않는다** — 그 주소는 아직 존재하지 않고, gate 가
            만들어 준 뒤에야 정해진다. 대신 만들어 달라고 할 곳(gate)을 묻는다. */}
        {authMode === 'create' ? (
          pending && recoveryKey ? (
            /* 진행·클레임으로 넘어가기 **전에** 복구 키를 받게 한다. 폴링은 뒤에서 계속 돈다. */
            <RecoveryKeyStep recoveryKey={recoveryKey} communityName={pending.name} onDone={() => showRecoveryKey(null)} />
          ) : pending ? (
            <>
              {/* 만들어지는 중이거나, 준비돼 클레임을 기다리는 자리. */}
              <div className="rounded-row border border-border bg-field px-3 py-2">
                <p className="text-meta text-fg-subtle">{t('connect.create.community')}</p>
                <p className="text-fg">{pending.url}</p>
              </div>
              {progress && <p className="break-keep text-meta text-fg-subtle">{progress}</p>}
              {claimable ? (
                <>
                  {/* 준비됐다. 이제 첫 관리자를 만든다 — **토큰은 화면이 들고 있다.** */}
                  <p className="break-keep text-meta text-fg-subtle">{t('connect.create.readyNote')}</p>
                  <label className="block text-meta font-medium">
                    {t('connect.field.loginId')}
                    <input className={field} readOnly={busy} value={loginId} onChange={(e) => setLoginId(e.target.value)} />
                  </label>
                  <label className="block text-meta font-medium">
                    {t('connect.field.handle')}
                    <input className={field} readOnly={busy} value={handle} onChange={(e) => setHandle(e.target.value)} />
                  </label>
                  <label className="block text-meta font-medium">
                    {t('connect.field.displayName')}
                    <input className={field} readOnly={busy} value={displayName} onChange={(e) => setDisplayName(e.target.value)} />
                  </label>
                  <label className="block text-meta font-medium">
                    {t('connect.field.password')}
                    <input className={field} readOnly={busy} type="password" value={password} onChange={(e) => setPassword(e.target.value)} />
                  </label>
                </>
              ) : (
                /* **기다림이 길 수 있다**(승인이 필요하다). 그래서 "닫아도 된다"를 말해 준다 —
                   말하지 않으면 사람은 창을 붙잡고 있거나, 닫고 나서 잃었다고 생각한다. */
                <p className="break-keep text-meta text-fg-subtle">{t('connect.create.waitNote')}</p>
              )}
            </>
          ) : (
            <>
              {/* **이 칸은 만들 워크스페이스의 주소가 아니다.** "Workspace service URL" 이라고만
                  적었더니 사람이 `https://<이름>.harkroom.com` 을 넣었다(2026-09-29) — 그 주소는
                  아직 없어서 닿지 않는다. 라벨을 바꾸고, 무엇이 아닌지를 칸 밑에 적는다.
                  설명은 라벨 **밖**에 둔다(`aria-describedby`) — 라벨 안에 넣으면 접근성 이름이
                  설명까지 삼킨다. */}
              <div>
                <label className="block text-meta font-medium">
                  {t('connect.field.gateUrl')}
                  <input
                    ref={gateRef}
                    className={field}
                    readOnly={busy}
                    value={gateUrl}
                    onChange={(e) => { setGateUrl(e.target.value); setGateProblem(false); }}
                    placeholder="https://gate.…"
                    aria-invalid={gateProblem}
                    aria-describedby="gate-url-problem gate-url-hint"
                  />
                </label>
                <p id="gate-url-problem" role="alert" className={gateProblem ? 'mt-1 break-keep text-meta text-danger' : undefined}>
                  {gateProblem && <><span aria-hidden="true">✗ </span>{t('connect.address.scheme')}</>}
                </p>
                <p id="gate-url-hint" className="mt-1 break-keep text-meta text-fg-subtle">
                  {looksLikeWorkspaceAddress(gateUrl, wsName)
                    ? t('connect.field.gateUrlLooksLikeCommunity')
                    : t('connect.field.gateUrlHint')}
                </p>
              </div>
              <label className="block text-meta font-medium">
                {t('connect.field.communityName')}
                <input className={field} readOnly={busy} value={wsName} onChange={(e) => setWsName(e.target.value)} placeholder="my-team" />
              </label>
              <label className="block text-meta font-medium">
                {t('connect.field.inviteCode')}
                <input className={field} readOnly={busy} value={inviteCode} onChange={(e) => setInviteCode(e.target.value)} />
              </label>
              {/* 이메일은 **복구 경로**다. 계정에는 이메일이 없으므로(설계상) 비밀번호를
                  잃었을 때 본인 확인에 쓸 것이 이것뿐이다. */}
              <label className="block text-meta font-medium">
                {t('connect.field.email')}
                <input className={field} readOnly={busy} type="email" value={email} onChange={(e) => setEmail(e.target.value)} />
              </label>
            </>
          )
        ) : (
        <>
        {saved.length > 0 && authMode === 'signin' && (
          /* 라디오 묶음 — Tab 으로는 고른 줄 하나에만 들어오고 방향키로 옮긴다(roving tabindex, designer n3).
             고르면 주소·ID 가 채워지고 포커스는 비밀번호로 간다. 고른 줄은 테두리 색에 ✓ 를 더한다. */
          <div className="space-y-1" role="radiogroup" aria-label={t('relogin.connect.saved')} onKeyDown={onSavedKey}>
            {saved.map((e) => (
              <button
                key={e.id}
                type="button"
                role="radio"
                aria-checked={pickedId === e.id}
                tabIndex={pickedId === e.id ? 0 : -1}
                data-testid={`connect-saved-${e.id}`}
                data-saved-id={e.id}
                onClick={() => pickSaved(e.id, true)}
                className={`flex w-full items-center gap-2 rounded-row border px-2 py-1.5 text-left ${pickedId === e.id ? 'border-accent' : 'border-border'} bg-surface hover:bg-surface-hover`}
              >
                <span aria-hidden="true" className="flex h-5 w-5 shrink-0 items-center justify-center rounded-card bg-surface-sunken text-meta font-semibold text-fg-muted">
                  {initialOf(communityLabel(e))}
                </span>
                <span className="min-w-0 flex-1">
                  <span className="block truncate font-semibold text-fg">{communityLabel(e)}</span>
                  <span className="block truncate text-meta text-fg-subtle">{hostOfUrl(e.baseUrl)}</span>
                </span>
                {pickedId === e.id && <span aria-hidden="true" data-testid="connect-saved-check" className="shrink-0 text-accent">✓</span>}
              </button>
            ))}
          </div>
        )}
        <div>
          <label className="block text-meta font-medium">
            {t('connect.field.serverUrl')}
            <input
              ref={addressRef}
              className={field}
              readOnly={busy}
              value={baseUrl}
              onChange={(e) => { setBaseUrl(e.target.value); setAddressProblem(null); }}
              aria-invalid={addressProblem !== null}
              aria-describedby="connect-address-problem"
            />
          </label>
          {/* 라벨 밖에 둔다 — 안에 두면 칸의 이름이 까닭까지 삼킨다. */}
          <p id="connect-address-problem" role="alert" className={addressProblem ? 'mt-1 break-keep text-meta text-danger' : undefined}>
            {addressProblem && <><span aria-hidden="true">✗ </span>{t(addressProblem === 'empty' ? 'connect.join.baseUrl.empty' : 'connect.address.scheme')}</>}
          </p>
        </div>
        {authMode === 'signin' ? (
          <label className="block text-meta font-medium">
            {t('connect.field.loginId')}
            <input className={field} readOnly={busy} value={loginId} onChange={(e) => setLoginId(e.target.value)} />
          </label>
        ) : (
          <>
            <label className="block text-meta font-medium">
              {t('connect.field.loginId')}
              <input className={field} readOnly={busy} value={loginId} onChange={(e) => setLoginId(e.target.value)} />
            </label>
            <label className="block text-meta font-medium">
              {t('connect.field.handle')}
              <input className={field} readOnly={busy} value={handle} onChange={(e) => setHandle(e.target.value)} />
            </label>
            <label className="block text-meta font-medium">
              {t('connect.field.displayName')}
              <input className={field} readOnly={busy} value={displayName} onChange={(e) => setDisplayName(e.target.value)} />
            </label>
          </>
        )}
        {/* 링크는 비밀번호 라벨 오른쪽(시안 ①) — 아래 「다른 길」 목록에 넣으면 초대·관리자 만들기 사이에 묻힌다.
            **label 밖에 둔다**(designer #1410 s1): label 안 input 앞에 버튼이 있으면 label 이 그 버튼에 붙어, 「비밀번호」를
            누르면 되찾기가 열리고 칸은 이름을 잃는다. DOM 에서는 칸 **뒤**에 두고 자리만 라벨 줄 오른쪽으로 올린다 —
            Tab 이 ID → 비밀번호 → 잊었다면 → 로그인 순으로 간다. 로그인에서만 보인다. 실패해도 자리·오류 문구는 그대로다. */}
        <div className="relative">
          <label className="block text-meta font-medium">
            {t('connect.field.password')}
            <input ref={passwordRef} className={field} readOnly={busy} type="password" value={password} onChange={(e) => setPassword(e.target.value)} data-testid="connect-password" />
          </label>
          {authMode === 'signin' && (
            <button type="button" data-testid="connect-forgot" className="absolute right-0 top-0 text-meta font-normal text-accent hover:underline"
              onClick={() => { setError(null); setRecover('guide'); }}>
              {t('connect.alt.forgot')}
            </button>
          )}
        </div>
        </>
        )}
        {passwordTooLong && (
          <p className="break-keep text-danger" data-testid="connect-password-too-long">
            {t('connect.passwordTooLong', { max: String(PASSWORD_MAX_LENGTH) })}
          </p>
        )}
        {/* 오류는 본문단이다 — 로그인이 막힌 사람에게 이 한 줄이 유일한 단서다. */}
        {/* 세션이 끝났다는 안내는 위 설명 줄이 중립으로 이미 말한다 — 같은 말을 빨강으로 겹치지 않는다(시안 ④ 1-4). */}
        {error && !(saved.length > 0 && error === initialError) && <p className="break-keep text-danger">{error}</p>}
        {!recoveryKey && (
        <button
          type="submit"
          disabled={
            busy
            // 서버 상한을 넘은 새 비밀번호는 보내지 않는다 — 서버의 400 원문이 그대로 뜬다.
            || passwordTooLong
            // 만들기도 같다: 네 칸이 다 있어야 gate 가 받는다.
            || (authMode === 'create' && !pending
              && (gateUrl.trim() === '' || wsName.trim() === '' || inviteCode.trim() === '' || email.trim() === ''))
            // 준비되기 전에는 누를 것이 없다 — 기다리는 중에 버튼만 살아 있으면 눌러 보게 된다.
            || (authMode === 'create' && pending !== null && !claimable)
          }
          className="w-full rounded-row bg-accent py-2 font-medium text-fg-on-strong disabled:opacity-50"
        >
          {authMode === 'create'
            ? (pending ? (claimable ? t('connect.submit.createAdmin') : t('connect.submit.waiting')) : t('connect.submit.createCommunity'))
            : authMode === 'signin' ? t('connect.submit.signIn') : t('connect.submit.createAccount')}
        </button>
        )}
        {authMode === 'signin' && saved.length > 0 && !showNew ? (
          <button
            type="button"
            data-testid="connect-show-new"
            className="w-full text-meta text-fg-subtle underline"
            onClick={() => setShowNew(true)}
          >
            {t('relogin.connect.new')}
          </button>
        ) : authMode === 'signin' ? (
          <div className="space-y-1">
            <button
              type="button"
              className="w-full text-meta text-fg-subtle underline"
              onClick={() => setAuthMode('register')}
            >
              {t('connect.alt.join')}
            </button>
            {/* 부트스트랩은 `add` 에서 **감춘다**(#165 결정 3). 이미 서버가 있는 사람이 새
                서버의 첫 관리자 계정을 만드는 것은 "커뮤니티를 하나 더 붙인다" 와 다른 일이고,
                여기서 내주면 그 일을 이 폼 안에서 하도록 권하는 셈이 된다. */}
            {!adding && (
              <button
                type="button"
                className="w-full text-meta text-fg-subtle underline"
                onClick={() => setAuthMode('bootstrap')}
              >
                {t('connect.alt.bootstrap')}
              </button>
            )}
            {/* 부트스트랩과 **다른 일**이다: 저쪽은 이미 있는 서버의 첫 계정이고, 이쪽은
                서버 자체를 만들어 달라고 하는 것이다. `add` 에서 감추는 이유는 부트스트랩과
                같다(#165 결정 3) — 커뮤니티를 하나 더 붙이는 자리에서 권할 일이 아니다. */}
            {!adding && (
              <button
                type="button"
                className="w-full text-meta text-fg-subtle underline"
                onClick={() => setAuthMode('create')}
              >
                {t('connect.alt.create')}
              </button>
            )}
          </div>
        ) : authMode === 'create' ? (
          // 복구 키 단계에서는 빠져나가는 길이 Continue 하나다 — 여기서 버리면 다시 볼 수 없는 키가
          // 클레임 보관본과 함께 사라진다(designer F1). 겹창의 Cancel 도 같은 이유로 숨긴다(아래).
          // 「커뮤니티 만들기」 겹창에는 돌아갈 로그인이 없다 — 빈 폼에서 나가는 길은 Cancel 이다.
          recoveryKey || (createOnly && !pending) ? null : (
          <button
            type="button"
            className="w-full text-meta text-fg-subtle underline"
            onClick={() => {
              // 만들던 것이 있으면 **그것까지 버린다.** 보관본만 남겨 두고 화면을 벗어나면
              // 다음 기동에 되살아나 사용자가 버린 것이 돌아온다.
              if (pending) discardPending();
              // 만들기로 연 겹창은 버린 뒤 빈 만들기 폼으로 돌아간다 — 로그인 폼은 그 겹창의 일이 아니다.
              setAuthMode(createOnly ? 'create' : 'signin'); setError(null);
            }}
          >
            {pending ? (createOnly ? t('connect.alt.discardRestart') : t('connect.alt.discard')) : t('connect.alt.back')}
          </button>
          )
        ) : (
          <button
            type="button"
            className="w-full text-meta text-fg-subtle underline"
            onClick={() => { setAuthMode('signin'); setError(null); }}
          >
            {t('connect.alt.back')}
          </button>
        )}
        {props.mode === 'add' && !recoveryKey && (
          <button
            type="button"
            className="w-full rounded-row border border-border py-1.5 text-meta font-medium hover:bg-surface"
            onClick={props.onCancel}
          >
            {t('connect.cancel')}
          </button>
        )}
      </form>
    </div>
  );
}

function hostOfUrl(baseUrl: string): string {
  try { return new URL(baseUrl).host || baseUrl; } catch { return baseUrl; }
}
