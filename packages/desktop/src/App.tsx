import { useEffect, useRef, useState, type ReactElement } from 'react';
import { AppWindowsHost } from './components/AppWindowsHost';
import { TrayHost } from './components/TrayHost';
import { forgetSavedAppWindows } from './lib/appWindows';
import { createNotifier } from './lib/notify';
import { sessionStore, type StoredCommunity, type StoredSessions } from './lib/session';
import { useColorMode } from './lib/useColorMode';
import { useZoom } from './lib/useZoom';
import { useNotificationOpen } from './lib/useNotificationOpen';
import { useDockBadge } from './lib/useDockBadge';
import { useFileDropGuard } from './lib/useFileDropGuard';
import { getActiveEntry, useCommunityRegistry } from './state/communities';
import {
  getController, isCredentialRejection, openNotificationTarget, restoreCommunitySession, startCommunitySession,
  type Controller, type RestoreHandle,
} from './state/controller';
import { ConnectScreen } from './screens/ConnectScreen';
import { Workspace } from './components/Workspace';
import type { ReloginDone } from './components/ReloginPanel';
import { SettingsScreen } from './screens/SettingsScreen';
import { WindowDragStrip } from './components/WindowDragStrip';
import { markBoot } from './lib/bootTimings';
import { BootNotice, type BootWait } from './components/BootNotice';
import { guardedLeave } from './components/settings/pendingEdits';
import type { SectionId } from './components/settings/sections';
import { nowT } from './i18n/useT';
import { startIdleUpdate } from './lib/idleUpdate';
import { forgetPlaces, lastChannelScope } from './lib/prefs';

/**
 * #166: 세션을 레지스트리를 거쳐 띄운다. `active: true` 는 "화면이 이 커뮤니티를 본다" 는
 * 뜻이고, 그 커뮤니티의 스토어·컨트롤러 인스턴스가 활성 엔트리에 꽂힌다. 두 번째 커뮤니티를
 * 붙이는 경로(`active: false`)는 여기가 아니라 `CommunitySettings` 의 추가 흐름이다(#165) —
 * 그 흐름은 `phase` 를 건드리지 않는다.
 */
async function startSession(
  community: StoredCommunity,
  onSessionLost: (message: string, accountId: string) => void,
  /** 이 칸에 세운다(다시 로그인). 주지 않으면 지금 활성 칸이다. */
  slotId?: string,
): Promise<Controller> {
  const entry = await startCommunitySession({
    baseUrl: community.baseUrl,
    token: community.token,
    accountId: community.accountId,
    label: community.label,
    loginId: community.loginId ?? null,
    active: true,
    slotId,
    notifier: createNotifier(),
    onSessionLost: (message: string, accountId: string) => onSessionLost(message, accountId),
  });
  return entry.controller!;
}

/**
 * 보관본의 **나머지** 커뮤니티를 레지스트리에 되살린다. 활성 커뮤니티가 선 뒤에 부른다 —
 * 화면이 이것들을 기다리지 않게 한다(각자 뒤에서 붙고, 못 붙으면 끊김 타일로 서서 재시도한다).
 *
 * 이것이 없을 때는 앱을 다시 켤 때마다 비활성 커뮤니티가 레일에서 사라졌다. 키체인에는
 * 남아 있었는데 기동이 활성 하나만 띄웠기 때문이다(2026-09-29).
 *
 * 서버가 토큰을 거절한 것만 보관본에서 뺀다 — 그 판단은 `restoreCommunitySession` 이 한다.
 */
function restoreOthers(
  stored: StoredSessions,
  activeAccountId: string,
  onSessionLost: (message: string, accountId: string) => void,
): RestoreHandle[] {
  return stored.communities
    // 계정 id 가 빈 항목은 옛 단일 세션(`murmur.session`)을 옮긴 것이고, 그것은 활성 하나뿐이다.
    .filter((c) => c.accountId && c.accountId !== activeAccountId)
    .map((c) => restoreCommunitySession({
      baseUrl: c.baseUrl,
      token: c.token,
      accountId: c.accountId,
      label: c.label,
      loginId: c.loginId ?? null,
      notifier: createNotifier(),
      onSessionLost,
      onCredentialRejected: (accountId) => { void sessionStore.remove(accountId); },
    }));
}

function hostOf(baseUrl: string): string {
  try { return new URL(baseUrl).host || baseUrl; } catch { return baseUrl; }
}

export default function App() {
  useColorMode();
  useZoom();
  /**
   * 독 아이콘의 미읽음 표시. `useNotificationOpen` 과 같은 이유로 **여기**다 — 미읽음은
   * 부팅·접속·설정 화면에서도 늘고 줄어들고, `ready` 안쪽에 두면 그동안 배지가 굳는다.
   */
  useDockBadge();
  /**
   * 컴포저 밖에 떨어진 파일이 앱을 갈아치우지 못하게 막는다. `useDockBadge` 와 같은 이유로
   * **여기**다 — 손이 빗나가는 것은 접속·설정 화면에서도 마찬가지이고, `ready` 안쪽에 두면
   * 그동안 창이 무방비다.
   */
  useFileDropGuard();
  // 쓰지 않을 때 자동 업데이트. 마지막으로 손댄 때는 모든 화면에서 재야 해서 여기다.
  useEffect(startIdleUpdate, []);
  const [phase, setPhase] = useState<'boot' | 'connect' | 'ready'>('boot');
  // 설정은 세션 상태(phase)가 아니라 뷰다 — 그래서 별도 상태로 둔다.
  const [connectError, setConnectError] = useState<string | null>(null);
  // #279: `targetId` 는 "설정을 이 대상이 선택된 상태로" 라는 뜻이다. 디렉터리는 여기에
  // 두지 않는다 — `Workspace` 가 자기 안에서 열고 닫는 겹창이고, 여기에 상태를 또 두면
  // 같은 사실이 두 곳에 생긴다(초판이 그렇게 두고 한쪽을 읽지 않았다).
  const [settings, setSettings] = useState<{ section?: SectionId; targetId?: string } | null>(null);
  /**
   * OS 알림을 누르면 그 대화로 간다(#542). `phase` 분기보다 **위**에 있는 것이 요점이다 —
   * 알림은 부팅 중에도 오고, 리스너를 `ready` 안쪽에 두면 그때 누른 것이 사라진다.
   *
   * 무엇을 여는지는 `openNotificationTarget` 이 정한다(커뮤니티 전환 → 메시지 열기).
   * 여기서 그 순서를 다시 쓰지 않는다 — 링크 클릭(#178)과 갈릴 자리를 만들지 않는다.
   *
   * **설정은 닫는다.** 사람은 그 메시지를 보려고 누른 것이다. 설정이 열린 채 커뮤니티만 바뀌면
   * 메시지는 안 보이고, 설정은 말없이 다른 커뮤니티의 값이 된다 — 그 상태에서 에이전트 사진을
   * 저장해 남의 서버로 간 일이 있었다(2026-10-02).
   *
   * 저장 안 한 것이 있으면 「← 뒤로」와 같은 확인을 먼저 거친다(`guardedLeave`). 커뮤니티 전환도 그 안에 둔다 —
   * 전환만 먼저 하면 설정 본문이 새로 떠서 초안이 묻지도 않고 사라진다.
   */
  useNotificationOpen((target) => {
    guardedLeave(() => {
      setSettings(null);
      void openNotificationTarget(target);
    });
  });
  /**
   * 부팅이 **무엇을 기다리는가**(`#460`). `unknown` 이 기본이고, 그 자리에서 사유를
   * 지어내지 않는다 — `keychain` 은 `sessionStore.load` 가 실제로 키체인을 두드렸을 때만
   * 온다(그 콜백이 유일한 근거다). 그리고 `load` 가 끝나면 **되돌린다**: 대기가 끝났는데
   * 문구가 남아 있으면 그것도 거짓말이고, 사람은 다음 화면을 기다리며 또 헤맨다.
   */
  const [bootWait, setBootWait] = useState<BootWait>('unknown');
  /** 뒤에서 되살리는 비활성 커뮤니티들. 앱이 내려갈 때 재시도 타이머를 끈다. */
  const restores = useRef<RestoreHandle[]>([]);

  // 세션이 실행 중에 죽는 경로(다른 기기에서 로그아웃·PAT 폐기·세션 만료)를 부팅 실패와
  // 같은 표면으로 보낸다. 이것이 없으면 사이드바 빨간 점과 영구 재연결만 보이고 이유를
  // 알 수 없다.
  //
  // #164: 다만 **활성 커뮤니티일 때만** 화면을 바꾼다. 커뮤니티 셋 중 하나의 PAT 가
  // 폐기됐을 때 나머지 둘이 멀쩡한데 앱 전체가 로그인 화면으로 가는 것은 오답이다.
  // 활성이 아닌 것은 보관소에서 빠지고(controller 가 그 커뮤니티만 지운다) 화면은 그대로다 —
  // 그것이 화면에 보이는 자리는 전환기 레일의 타일 상태 표시다(#165).
  //
  // #165: 활성 커뮤니티의 계정 id 를 **레지스트리에서 읽는다**. 예전에는 App 의 지역
  // state 였는데, 이 콜백은 `useEffect([])` 안에서 한 번 넘겨지므로 첫 렌더의 값(null)에
  // 잡혀 있었고, 전환기가 활성을 바꾸면 그 낡음이 그대로 오답이 된다. 같은 사실을 두 곳에
  // 두지 않는 것이 이 저장소의 규칙이기도 하다.
  const handleSessionLost = (message: string, accountId: string) => {
    // 그 커뮤니티의 「로그인 필요」 표시는 팩토리가 이미 세웠다(`signedOutThen`). 여기서 정하는 것은
    // **전체 로그인 화면으로 갈지**뿐이다: 살아 있는 다른 커뮤니티가 있으면 가지 않는다 — 레일을 남기고
    // 그 자리에 다시 로그인 패널을 띄운다(designer 시안 ④ B). 예전에는 활성 하나가 만료되면 레일까지
    // 사라져 살아 있던 다른 커뮤니티로 갈 길이 없었다(2026-10-27).
    const { entries } = useCommunityRegistry.getState();
    const othersAlive = entries.some((e) => e.accountId && e.accountId !== accountId && !e.signedOut);
    if (accountId === getActiveEntry().accountId && !othersAlive) {
      setConnectError(message);
      setPhase('connect');
    }
  };

  /**
   * 다시 로그인 패널이 성공했다 — 보관본에 적고 **패널의 그 칸**(`entryId`)에 세션을 다시 세운다(`claimEntry` 가
   * 표시를 걷는다).
   *
   * 「지금 활성」이 아니라 그 칸인 이유(security F1): 로그인·키체인을 기다리는 사이 사람이 다른 커뮤니티로 옮길 수
   * 있다. 그때 활성 칸에 세우면 살아 있던 그 커뮤니티의 컨트롤러가 멈추고, 만료됐던 계정이 남의 이름표를 달고 선다.
   * 그래서 칸·이름표는 패널이 넘긴 엔트리의 것만 쓰고, 활성이 바뀌었으면 보관본의 `active` 도 건드리지 않는다.
   */
  const handleRelogin: ReloginDone = async ({ entryId, baseUrl, token, accountId, handle, loginId }) => {
    const entry = useCommunityRegistry.getState().entries.find((e) => e.id === entryId);
    // 기다리는 사이 그 커뮤니티를 이 기기에서 뺐다 — 세울 칸이 없다. 사람이 한 일이므로 조용히 끝낸다.
    if (!entry) return;
    const stored = (await sessionStore.load()) ?? { active: null, communities: [] };
    const existing = stored.communities.findIndex((c) => c.accountId === accountId);
    const record: StoredCommunity = { accountId, baseUrl, token, handle, loginId, label: entry.label };
    if (existing >= 0) stored.communities[existing] = { ...record, label: stored.communities[existing]!.label ?? entry.label };
    else stored.communities.push(record);
    if (useCommunityRegistry.getState().activeId === entryId) stored.active = accountId;
    await sessionStore.save(stored);
    await startSession(stored.communities.find((c) => c.accountId === accountId)!, handleSessionLost, entryId);
  };

  useEffect(() => {
    let cancelled = false;
    let startedController: Controller | null = null;

    void (async () => {
      // 키체인 접근은 IPC 뒤라 비동기다(lib/session.ts). 부팅 화면이 그 사이를 덮는데,
      // **그 화면이 무엇을 덮고 있는지 말하지 않는 것**이 `#460` 이다(실측 36분).
      // 콜백은 `secret_get` 을 부르기 직전에 온다 — 폴백(`localStorage`) 경로에서는 안 온다.
      markBoot('keychain:start');
      const stored = await sessionStore.load(() => {
        if (cancelled) return;
        setBootWait('keychain');
      });
      markBoot('keychain:done');
      // **대기가 끝났으면 되돌린다.** 아래 `cancelled` 문지기보다 앞이다: 여기를 지나면
      // 키체인은 이미 답했고, 그 뒤에도 문구가 서 있으면 사람은 없는 대화상자를 찾는다.
      setBootWait('unknown');
      // 개발 모드의 StrictMode 는 effect 를 한 번 정리한 뒤 다시 실행한다. 첫 실행의 IPC가
      // 늦게 끝났다면 여기서 멈춰야 두 번째 세션을 다시 교체하지 않는다.
      if (cancelled) return;
      if (!stored || !stored.communities.length) {
        setPhase('connect');
        return;
      }

      const active = stored.active
        ? stored.communities.find((c) => c.accountId === stored.active) ?? stored.communities[0]
        : stored.communities[0];

      if (!active) {
        setPhase('connect');
        return;
      }

      try {
        startedController = await startSession(active, handleSessionLost);
        if (cancelled) {
          startedController.stop();
          return;
        }
        markBoot('ready');
        setPhase('ready');
        restores.current.push(...restoreOthers(stored, active.accountId, handleSessionLost));
      } catch (err) {
        if (cancelled) return;
        // **활성 하나가 못 붙었다고 보관본 전체를 지우지 않는다.** 예전에는 여기서 `clear()`
        // 했다 — 서버가 잠깐 내려가 있기만 해도 다른 커뮤니티의 토큰까지 모두 잃었다(#164 가
        // 막으려던 바로 그것). 서버가 토큰을 거절했을 때만 **그 커뮤니티 하나**를 뺀다.
        if (isCredentialRejection(err)) {
          await sessionStore.remove(active.accountId);
          forgetPlaces(lastChannelScope(active.baseUrl, active.accountId));
          if (cancelled) return;
          setConnectError(nowT()('notice.savedSessionExpired'));
        } else {
          setConnectError(nowT()('notice.savedSessionUnreachable', { host: hostOf(active.baseUrl) }));
        }
        setPhase('connect');
      }
    })();

    return () => {
      cancelled = true;
      startedController?.stop();
      for (const r of restores.current.splice(0)) r.cancel();
    };
  }, []);

  /**
   * #342: `Workspace` 에 닿기 전의 두 화면(`boot`·`connect`)에는 창 손잡이가 없었다.
   * `#270` 이 OS 타이틀바를 없앤 것은 창 전역인데 손잡이는 `Workspace` 안에만 달렸기 때문이다.
   * 두 화면을 같은 띠로 감싸 이 갈래가 늘어나도 손잡이가 따라오게 한다.
   */
  /*
   * 글자 크기는 `Workspace`·`SettingsScreen` 과 **같은 본문단 13px** 이다.
   *
   * 여기에는 크기가 없었고, 그러면 이 두 화면(`boot`·`connect`)만 브라우저 기본값
   * **16px** 로 그려진다 — 앱의 다른 화면은 14px(`Workspace` 의 `text-sm`)이었으니
   * 로그인 화면이 혼자 한 단 크게 서 있었다. 실측으로 발견한 세 번째 뿌리다.
   * 셋을 같은 값으로 맞추면 화면을 넘어가도 본문이 같은 크기로 남는다.
   */
  /**
   * 맥이 아닌 OS 의 트레이(L1a-2). 종료 요청을 듣는 자리라 **모든 화면**(부팅·접속·설정·작업)에 둔다 —
   * `Workspace` 안에만 두면 설정 화면·로그아웃 뒤 트레이 [종료]·Ctrl+Q 가 먹지 않았다(#3049 security).
   * 상태 줄을 누르면 러너 상태(설정 › 에이전트)를 연다 — 작업 화면이 없는 부팅·접속 화면에서는 창만 연다.
   */
  const trayHost = (
    <TrayHost onOpenRunners={() => { if (phase === 'ready') setSettings({ section: 'agents' }); }} />
  );
  const withDragStrip = (screen: ReactElement) => (
    <div className="flex h-full flex-col bg-surface-sunken text-body">
      {trayHost}
      <WindowDragStrip />
      {/* 띠가 세로를 먹은 만큼 화면이 넘치지 않도록 나머지를 준다. */}
      <div className="min-h-0 flex-1">{screen}</div>
    </div>
  );

  if (phase === 'boot') return withDragStrip(<BootNotice wait={bootWait} />);
  if (phase === 'connect') {
    return withDragStrip(
      <ConnectScreen
        initialError={connectError}
        onConnected={async (baseUrl, token, accountId, handle, loginId) => {
          const stored = (await sessionStore.load()) ?? { active: null, communities: [] };
          const existing = stored.communities.findIndex((c) => c.accountId === accountId);
          if (existing >= 0) {
            // 이름은 **살려 둔다**(#165). 재로그인이 사람이 붙인 꼬리표를 지우면, 이름을
            // 붙인 이유(같은 화면의 서버 둘을 구분한다)가 로그인 한 번에 사라진다.
            stored.communities[existing] = { accountId, baseUrl, token, handle, loginId, label: stored.communities[existing]!.label };
          } else {
            stored.communities.push({ accountId, baseUrl, token, handle, loginId, label: null });
          }
          stored.active = accountId;
          await sessionStore.save(stored);
          // 세션이 끝난 커뮤니티 줄(시안 ④ d5)에서 다시 들어왔다 — 그 엔트리가 이미 레지스트리에 있으면 그것을
          // 활성으로 돌린 뒤 세운다. 안 그러면 `claimActive` 가 **다른** 엔트리 자리를 덮어 같은 계정이 둘 선다.
          {
            const reg = useCommunityRegistry.getState();
            const hit = reg.entries.find((e) => e.accountId === accountId);
            if (hit && hit.id !== reg.activeId) reg.setActive(hit.id);
          }
          try {
            await startSession(stored.communities.find((c) => c.accountId === accountId)!, handleSessionLost);
            setPhase('ready');
            // 기동 때 활성 커뮤니티가 못 붙어 이 화면으로 왔다면, 나머지는 아직 레지스트리에
            // 없다. 이미 붙어 있는 것은 `restoreCommunitySession` 이 건너뛴다.
            restores.current.push(...restoreOthers(stored, accountId, handleSessionLost));
          } catch {
            // 세션을 조용히 지우고 로그인 화면만 띄우면 사용자에겐 이유 없는 로그아웃이 된다.
            // #164: **방금 붙은 커뮤니티만** 뺀다 — clear() 는 다른 커뮤니티의 토큰까지 지운다.
            await sessionStore.remove(accountId);
            setConnectError('Signed in, but starting the session failed. Please try again.');
            setPhase('connect');
          }
        }}
      />,
    );
  }
  const signOut = () => {
    forgetSavedAppWindows(useCommunityRegistry.getState().activeId);
    getController().logout();
    setSettings(null);
    setPhase('connect');
  };

  /**
   * 채널·스레드 새 창의 포털(`AppWindowsHost`)은 **설정 화면과 작업 화면에 걸쳐** 한 자리에 둔다 — 조각의 둘째
   * 자식이라 둘 사이를 오가도 내려가지 않는다(설정을 연다고 새 창이 닫히면 안 된다). 접속 화면으로 가면 내려가며
   * 창을 모두 닫는다(security L1).
   */
  if (settings) {
    return (
      <>
      <SettingsScreen
        initialSection={settings.section}
        targetId={settings.targetId}
        onBack={() => setSettings(null)}
        onSignOut={signOut}
        // #165: 마지막 커뮤니티를 뺐다 — 그때는 정말 세션이 없으므로 접속 화면으로 돌아간다.
        // 커뮤니티 제거가 이 경로 말고는 `phase` 를 건드리지 않는다.
        onCommunitiesEmpty={() => { setSettings(null); setPhase('connect'); }}
      />
      <AppWindowsHost />
      {trayHost}
      </>
    );
  }
  return (
    <>
    <Workspace
      onRelogin={handleRelogin}
      onLogout={() => { forgetSavedAppWindows(useCommunityRegistry.getState().activeId); setPhase('connect'); }}
      onOpenSettings={(section, targetId) => setSettings({ section, targetId })}
    />
    <AppWindowsHost />
    {trayHost}
    </>
  );
}
