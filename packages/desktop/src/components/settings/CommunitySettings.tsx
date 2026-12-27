import { useRef, useState } from 'react';
import { useStore } from 'zustand';
import { useAgo, useT } from '../../i18n/useT';
import type { ApiClient } from '../../lib/api';
import { serverVersionLine } from '../../lib/serverVersionLine';
import { createNotifier } from '../../lib/notify';
import { sessionStore } from '../../lib/session';
import {
  communityLabel, useCommunityRegistry, type CommunityEntry,
} from '../../state/communities';
import {
  removeCommunity, setCommunityLabel, startCommunitySession, switchCommunity,
} from '../../state/controller';
import { ConnectScreen } from '../../screens/ConnectScreen';
import { ConfirmDialog } from '../ConfirmDialog';
import { initialOf } from '../CommunitySwitcher';
import { Menu } from '../Menu';
import { useReconnect } from '../useReconnect';
import { useResponseTime } from '../useResponseTime';
import { Button, SettingsPage } from './primitives';
import { Mark, SettingBox, Tag } from './rows';
import { useReturnFocus } from './useReturnFocus';

/**
 * 커뮤니티 목록·추가·제거·이름(#165 결정 6).
 *
 * **이 저장소에서 처음으로 쓰기가 있는 설정 패널이다.** 그래서 입력·검증·저장 중 표시·실패
 * 문구를 여기 한 곳에 모으고, 확인 단계는 이미 있는 모양(`Sidebar` 의 채널 삭제, `MessageItem`
 * 의 '정말 삭제')을 따른 확인창(`ConfirmDialog`)이다 — `window.confirm` 은 Tauri 웹뷰에서 막힐 수
 * 있어 이 저장소가 쓰지 않는다.
 *
 * **낙관적 갱신을 하지 않는다.** 추가는 로그인 왕복 + WS 연결이고 실패가 흔하다. 먼저 목록에
 * 넣고 나중에 지우면, 실패한 커뮤니티가 잠깐 정상으로 보였다가 이유 없이 사라진다.
 */
export function CommunitySettings({ onCommunitiesEmpty, onLeave }: {
  /**
   * 마지막 커뮤니티를 뺐다 — 그때는 정말 세션이 없으므로 `App` 이 `phase` 를 `connect` 로
   * 돌린다. **옵셔널이 아니다**: 기본값을 여기서 공급하면 배선을 잊은 화면에서 마지막
   * 커뮤니티를 뺀 사람이 아무것도 없는 워크스페이스에 갇힌다.
   */
  onCommunitiesEmpty(): void;
  /** 설정을 닫고 앱으로 — 「다시 로그인」 칸은 앱 본문에 선다(`ReloginPanel`). */
  onLeave(): void;
}) {
  const t = useT();
  const entries = useCommunityRegistry((r) => r.entries);
  const activeId = useCommunityRegistry((r) => r.activeId);

  /**
   * 겹창이 무엇으로 열렸나 — `add` 는 다른 서버에 로그인, `create` 는 새 커뮤니티 만들기. 둘 다 같은
   * `ConnectScreen` 겹창이고 성공도 같은 `handleAdded` 로 온다. 다른 것은 끝에 그리로 옮겨 가느냐다.
   */
  const [overlay, setOverlay] = useState<'add' | 'create' | null>(null);
  const addOpen = overlay !== null;
  /** 복구 키 단계 — 바깥 클릭·Esc 로 겹창을 닫지 않는다(그 키는 다시 볼 수 없다). */
  const [holdOpen, setHoldOpen] = useState(false);
  const closeOverlay = (): void => { if (!holdOpen) setOverlay(null); };
  const [addError, setAddError] = useState<string | null>(null);
  // 이름 편집·제거 확인은 **한 번에 하나씩만** 연다. 여럿을 동시에 열면 어느 커뮤니티를
  // 고치고 있는지가 화면에서 사라진다(`Sidebar` 의 멤버 패널과 같은 규칙).
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [labelDraft, setLabelDraft] = useState('');
  const [renameError, setRenameError] = useState<string | null>(null);
  const [removingId, setRemovingId] = useState<string | null>(null);
  const [removeError, setRemoveError] = useState<string | null>(null);
  /** 저장 중인 커뮤니티 id. 왕복이 있는 조작은 눌린 뒤 무엇이 도는지 보여야 한다. */
  const [busyId, setBusyId] = useState<string | null>(null);

  const message = (err: unknown, fallback: string): string =>
    err instanceof Error && err.message ? err.message : fallback;

  const startRename = (entry: CommunityEntry): void => {
    setRenamingId(entry.id);
    // 저장된 이름이 없으면 **빈 칸으로 시작한다** — 호스트명을 미리 채우면 사람이 아무것도
    // 고치지 않고 저장했을 때 그 호스트명이 고정 이름으로 굳는다(기본값이 사라진다).
    setLabelDraft(entry.label ?? '');
    setRenameError(null);
  };

  const saveRename = async (entry: CommunityEntry): Promise<void> => {
    setBusyId(entry.id);
    setRenameError(null);
    try {
      await setCommunityLabel(entry.id, labelDraft);
      setRenamingId(null);
    } catch (err) {
      setRenameError(message(err, t('community.manage.renameFailed')));
    } finally {
      setBusyId(null);
    }
  };

  const confirmRemove = async (entry: CommunityEntry): Promise<void> => {
    setBusyId(entry.id);
    setRemoveError(null);
    try {
      const { empty } = await removeCommunity(entry.id);
      setRemovingId(null);
      if (empty) onCommunitiesEmpty();
    } catch (err) {
      setRemoveError(message(err, t('community.manage.removeFailed')));
    } finally {
      setBusyId(null);
    }
  };

  /**
   * 추가 성공. **`phase` 를 건드리지 않는다** — `active: false` 로 띄우므로 보고 있는
   * 커뮤니티도 바뀌지 않는다(추가는 전환이 아니다). 보관본의 `active` 도 그대로 둔다.
   *
   * **만들기는 다르다** — 방금 만든 커뮤니티에는 그 사람밖에 없고, 만든 사람이 다음에 할 일은
   * 그 안에서 채널을 열고 사람을 부르는 것이다. 그래서 보관까지 끝낸 뒤 그리로 전환한다.
   * 전환은 `switchCommunity` 하나다 — 다른 커뮤니티들의 세션은 그대로 살아 있다.
   *
   * 순서가 중요하다: 세션을 **먼저** 띄우고 그 다음에 보관한다. 거꾸로 하면 로그인이
   * 실패한 커뮤니티의 토큰이 키체인에 남는다.
   */
  const handleAdded = async (
    baseUrl: string, token: string, accountId: string, handle: string, loginId: string,
  ): Promise<void> => {
    setAddError(null);
    // 같은 계정을 두 번 등록하면 목록에 같은 커뮤니티가 둘이 서고 WS 도 둘이 붙는다.
    // 조용히 지나가지 않고 말한다 — 사용자는 자기가 무엇을 눌렀는지 알아야 한다.
    if (entries.some((e) => e.accountId === accountId)) {
      setAddError(t('community.manage.alreadyAdded'));
      return;
    }
    const switchTo = overlay === 'create';
    let entry: CommunityEntry;
    try {
      entry = await startCommunitySession({
        baseUrl, token, accountId, label: null, loginId, active: false, notifier: createNotifier(),
      });
    } catch (err) {
      setAddError(message(err, t('community.manage.sessionFailed')));
      return;
    }
    const stored = (await sessionStore.load()) ?? { active: null, communities: [] };
    // 계정 id 로 **덮어쓴다.** 위의 중복 검사는 레지스트리만 본다 — 보관본에는 있는데
    // 레지스트리에 없는 커뮤니티(기동 복원 전의 앱이 떨어뜨린 것)를 다시 붙이면 `push` 는
    // 같은 계정을 둘 적는다. 사람이 붙인 이름은 살린다.
    const existing = stored.communities.findIndex((c) => c.accountId === accountId);
    if (existing >= 0) {
      stored.communities[existing] = { accountId, baseUrl, token, handle, loginId, label: stored.communities[existing]!.label };
    } else {
      stored.communities.push({ accountId, baseUrl, token, handle, loginId, label: null });
    }
    await sessionStore.save(stored);
    // 보관한 **뒤에** 옮긴다 — `switchCommunity` 는 보관본의 `active` 를 이 계정으로 고쳐 적는데,
    // 보관본에 아직 없는 계정을 활성으로 적으면 다음 기동이 그것을 못 찾는다.
    if (switchTo) await switchCommunity(entry.id);
    setOverlay(null);
  };

  const removing = entries.find((e) => e.id === removingId) ?? null;

  return (
    <SettingsPage
      section="communities"
      description={t('settings.desc.communities')}
      layout="page"
      action={(
        <div className="relative">
          <Menu
            placement="bottom"
            className="right-0"
            items={[
              { label: t('community.manage.addTitle'), detail: t('community.manage.addNote'), onSelect: () => { setOverlay('add'); setAddError(null); } },
              { label: t('community.manage.create'), detail: t('community.manage.createNote'), onSelect: () => { setOverlay('create'); setAddError(null); } },
            ]}
            renderTrigger={(p) => (
              <button {...p} type="button" data-testid="community-add-menu"
                className="rounded-row border border-fg bg-fg px-3 py-1.5 font-medium text-surface hover:opacity-90">
                + {t('community.manage.add')}
              </button>
            )}
          />
        </div>
      )}
    >
      <SettingBox hint={entries.length === 1 ? t('community.manage.onlyOne') : undefined}>
        {entries.map((entry) => (
          <CommunityRow
            key={entry.id}
            entry={entry}
            active={entry.id === activeId}
            busy={busyId === entry.id}
            renaming={renamingId === entry.id}
            labelDraft={labelDraft}
            renameError={renamingId === entry.id ? renameError : null}
            onStartRename={() => startRename(entry)}
            onLabelDraft={setLabelDraft}
            onSaveRename={() => void saveRename(entry)}
            onCancelRename={() => { setRenamingId(null); setRenameError(null); }}
            onSwitch={() => { void switchCommunity(entry.id); }}
            onRelogin={() => { void switchCommunity(entry.id).then(onLeave, () => undefined); }}
            onStartRemove={() => { setRemovingId(entry.id); setRemoveError(null); }}
          />
        ))}
      </SettingBox>
      {/* 겹창이 열려 있는 동안은 여기 적지 않는다 — 겹창이 이 자리를 덮는다. 그때의 자리는 겹창 안이다. */}
      {addError && !addOpen && <p role="alert" className="text-danger">{addError}</p>}

      {/* **확인 전에는 아무 일도 일어나지 않는다.** 이 기기의 목록에서만 빼는 일이지만, 다시 넣으려면 로그인해야 한다. */}
      {removing && (
        <ConfirmDialog
          title={t('community.manage.removeTitle', { label: communityLabel(removing) })}
          detailKind="note"
          detail={(
            <>
              {/* 이름이 없는 두 계정이 같은 서버에 있으면 제목이 똑같다 — 주소와 로그인 ID 로 가른다. */}
              <span data-testid="community-remove-target" className="mb-1 block font-medium text-fg">
                {[shownAddress(removing.baseUrl), removing.loginId].filter(Boolean).join(' · ')}
              </span>
              {t('community.manage.removeConfirm')}
            </>
          )}
          confirmLabel={busyId === removing.id ? t('community.manage.removing') : t('community.manage.removeFromDevice')}
          cancelLabel={t('community.manage.keep')}
          danger
          busy={busyId === removing.id}
          error={removeError}
          onConfirm={() => void confirmRemove(removing)}
          onCancel={() => { if (busyId !== removing.id) { setRemovingId(null); setRemoveError(null); } }}
        />
      )}

      {/* 접속 화면을 **겹창 안에서** 재사용한다(#165 결정 3). `phase` 를 `connect` 로
          되돌려 같은 화면을 띄우면 다른 커뮤니티들의 라이브 연결이 화면과 함께 사라진다 —
          `phase` 는 세션 상태이지 뷰가 아니다(docs/design.md §설정). */}
      {addOpen && (
        <div
          className="fixed inset-0 z-40 flex items-start justify-center overflow-y-auto bg-black/60 p-8"
          onClick={closeOverlay}
        >
          <div
            role="dialog"
            aria-label={overlay === 'create' ? t('community.manage.create') : t('community.manage.add')}
            onClick={(e) => e.stopPropagation()}
            onKeyDown={(e) => { if (e.key === 'Escape') closeOverlay(); }}
          >
            <ConnectScreen
              mode="add"
              start={overlay === 'create' ? 'create' : 'signin'}
              onAdded={handleAdded}
              onCancel={() => setOverlay(null)}
              onHoldOpen={setHoldOpen}
            />
            {/* 추가가 **폼 밖에서** 막힌 경우(이미 이 기기에 있는 커뮤니티, 세션 시작 실패)를
                겹창 안에서 말한다. 폼 안의 오류(로그인 실패)는 `ConnectScreen` 이 자기가
                적는다 — 두 오류의 자리가 다른 것은 원인이 다르기 때문이다. */}
            {addError && (
              <p role="alert" className="mt-2 rounded-row bg-surface-raised px-4 py-2 text-danger">{addError}</p>
            )}
          </div>
        </div>
      )}
    </SettingsPage>
  );
}

/**
 * 버전 줄의 색. **`ServerVersionLine.tone` 이 정하고 여기서는 고르기만 한다** — 어떤
 * 사정이 무슨 색인지는 판정이고, 그 판정은 회귀선이 재는 자리에 있어야 한다.
 */
const TONE_CLASS: Record<'danger' | 'warning' | 'muted', string> = {
  danger: 'font-medium text-danger',
  warning: 'text-warning',
  muted: 'text-fg-muted',
};

/** 보이는 주소. `https://` 만 뗀다 — `http://` 는 암호화되지 않은 연결이라 그대로 보여야 한다. */
const shownAddress = (baseUrl: string): string => baseUrl.replace(/^https:\/\//, '');

/**
 * 응답 시간 한 줄. 어느 길로 재었는지와 빠르다·느리다는 판정은 적지 않는다(소유자 결정 2026-12-26).
 * 따로 뗀 까닭은 30초마다 바뀌는 값이 줄 전체를 다시 그리지 않게 하려는 것이다.
 */
function ResponseTimeLine({ entryId, api, connected }: { entryId: string; api: ApiClient; connected: boolean }) {
  const t = useT();
  const time = useResponseTime(api, connected);
  return (
    <div className="text-meta text-fg-muted" data-testid={`community-response-time-${entryId}`}>
      {time.state === 'measured' ? t('community.manage.responseTime', { ms: time.ms })
        : time.state === 'measuring' ? t('community.manage.responseTimeMeasuring')
          : time.state === 'failed' ? t('community.manage.responseTimeFailed')
            : t('community.manage.responseTimeUnreachable')}
    </div>
  );
}

/**
 * 커뮤니티 한 줄. 연결 상태는 **자기 스토어에서** 읽는다 — 활성 커뮤니티의 값을 모든 줄에
 * 쓰면 "셋 중 하나가 끊겼다" 가 목록 전체에 대한 거짓말이 된다(#166 이 커뮤니티별
 * `connected` 를 만든 이유).
 */
function CommunityRow(props: {
  entry: CommunityEntry;
  active: boolean;
  busy: boolean;
  renaming: boolean;
  labelDraft: string;
  renameError: string | null;
  onStartRename(): void;
  onLabelDraft(next: string): void;
  onSaveRename(): void;
  onCancelRename(): void;
  onSwitch(): void;
  onRelogin(): void;
  onStartRemove(): void;
}) {
  const { entry, active, busy } = props;
  const connected = useStore(entry.store, (s) => s.connected);
  // **자기 스토어에서** 읽는다 — `connected` 와 같은 이유다(#166). 활성 커뮤니티의 버전을
  // 모든 줄에 쓰면 "셋 중 하나만 낡았다" 가 목록 전체에 대한 거짓말이 된다.
  const serverVersion = useStore(entry.store, (s) => s.serverVersion);
  const iconUrl = useStore(entry.store, (s) => s.workspaceIconUrl);
  const label = communityLabel(entry);
  const { reconnecting, reconnect } = useReconnect(entry.id);
  const moreRef = useRef<HTMLDivElement>(null);
  useReturnFocus(props.renaming, moreRef);
  const t = useT();
  const ago = useAgo();
  const version = serverVersionLine({ server: serverVersion, appVersion: __APP_VERSION__, ago, t });

  /** 기동 시각·커밋은 늘 볼 것이 아니라 버전 글자의 도움말로 둔다. */
  const versionTitle = [
    version.started && t('community.version.started', { ago: version.started }),
    version.commit && t('community.version.commit', { commit: version.commit }),
  ].filter(Boolean).join(' · ');

  return (
    <div className="flex items-start gap-x-2.5 px-3.5 py-3" data-testid={`community-row-${entry.id}`}>
      <span aria-hidden="true" className="flex size-9 shrink-0 items-center justify-center overflow-hidden rounded-card bg-surface-hover font-semibold text-fg">
        {iconUrl ? <img src={iconUrl} alt="" className="h-full w-full object-cover" /> : initialOf(label)}
      </span>
      {/* 그림 옆 전부가 한 칸이다 — 자리가 모자라 내려간 것도 이름과 같은 왼쪽 선에 선다. */}
      <div className="flex min-h-9 min-w-0 flex-1 flex-wrap items-center gap-x-2.5 gap-y-2">
        <div className="min-w-0 flex-[1_1_200px] [overflow-wrap:anywhere]">
          <div className="flex flex-wrap items-center gap-x-2 font-medium text-fg">
            {label}
            {active && <Tag tone="now">{t('community.manage.viewing')}</Tag>}
          </div>
          <div className="text-meta text-fg-muted" data-testid={`community-version-${entry.id}`}>
            {shownAddress(entry.baseUrl) || '—'}
            {' · '}
            {/* 고장은 고장 색, 주의는 주의 색. 한 색이면 "지금 고쳐야 하는 서버"가 "좀 뒤처진 서버" 사이에 묻힌다. */}
            <span className={TONE_CLASS[version.tone]} data-testid={version.testid} title={versionTitle || undefined}>{version.text}</span>
          </div>
          {/* 사정이 있을 때만 선다. 고장일 때는 할 일을 적는 자리라 흐리게 두지 않는다. */}
          {version.detail && (
            <div className={`text-meta ${version.tone === 'danger' ? 'text-danger' : 'text-fg-muted'}`}>{version.detail}</div>
          )}
          {/* 로그인이 끊기면 숨긴다 — 그때 할 일은 「다시 로그인」 하나다. */}
          {!entry.signedOut && entry.controller && (
            <ResponseTimeLine entryId={entry.id} api={entry.controller.api} connected={connected} />
          )}
          {entry.signedOut && <div className="text-meta text-fg-muted">{t('community.manage.signedOutNote')}</div>}
        </div>
        {/* 상태·버튼·[⋯]는 한 묶음이다 — 좁으면 **함께** 내려간다. 하나만 떨어지면 어느 줄의 것인지 흐려진다. */}
        <div data-testid={`community-actions-${entry.id}`} className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-2">
          {/* 로그인이 끊긴 것은 연결 끊김보다 먼저다 — 기다려도 풀리지 않는다. */}
          <Mark testId={`community-state-${entry.id}`} kind={entry.signedOut ? 'attention' : connected ? 'ok' : 'off'}>
            {entry.signedOut ? t('community.manage.signedOut') : connected ? t('connection.connected') : t('community.manage.reconnecting')}
          </Mark>
          {/* 스스로 다시 붙지만 기다리는 간격이 길어질 수 있다 — 서버가 돌아온 것을 아는 사람은 바로 붙인다. */}
          {!entry.signedOut && !connected && (
            <Button testId={`community-retry-${entry.id}`} ariaLabel={t(reconnecting ? 'community.manage.retryingFor' : 'community.manage.retryFor', { label })}
              ariaDisabled={reconnecting} onClick={reconnect}>
              {t(reconnecting ? 'rail.community.reconnecting' : 'community.manage.retry')}
            </Button>
          )}
          {entry.signedOut
            ? <Button variant="solid" onClick={props.onRelogin}>{t('community.manage.relogin')}</Button>
            : !active && <Button onClick={props.onSwitch}>{t('community.manage.switch')}</Button>}
          <div ref={moreRef} className="relative">
            <Menu
              placement="bottom"
              className="right-0"
              items={[
                { label: t('community.manage.rename'), detail: t('community.manage.renameDetail'), onSelect: props.onStartRename },
                { label: t('community.manage.removeOpen'), onSelect: props.onStartRemove, tone: 'danger', separatorBefore: true },
              ]}
              renderTrigger={(p) => (
                <button {...p} type="button" data-testid={`community-more-${entry.id}`} aria-label={t('community.manage.more', { label })}
                  className="rounded-row border border-border px-2.5 py-1.5 font-medium text-fg hover:bg-surface-hover">
                  ⋯
                </button>
              )}
            />
          </div>
        </div>

        {props.renaming && (
          <div className="min-w-0 basis-full">
            <div className="flex flex-wrap items-center gap-2">
              <input
                aria-label={t('community.manage.renameLabel')}
                aria-describedby={`community-name-note-${entry.id}`}
                autoFocus
                className="w-64 max-w-full rounded-row border border-border-strong bg-field px-2.5 py-1.5"
                value={props.labelDraft}
                placeholder={entry.baseUrl || 'community'}
                onChange={(e) => props.onLabelDraft(e.target.value)}
                onKeyDown={(e) => {
                  // 한글을 조합하는 중의 Esc 는 그 글자의 것이다.
                  if (e.key !== 'Escape' || e.nativeEvent.isComposing || busy) return;
                  e.stopPropagation();
                  props.onCancelRename();
                }}
              />
              <Button onClick={props.onCancelRename}>{t('community.manage.cancel')}</Button>
              <Button variant="solid" disabled={busy} onClick={props.onSaveRename}>
                {busy ? t('community.manage.saving') : t('community.manage.save')}
              </Button>
              <span id={`community-name-note-${entry.id}`} className="text-meta text-fg-muted">{t('community.manage.renameNote')}</span>
            </div>
            {props.renameError && <p role="alert" className="mt-1 text-danger">{props.renameError}</p>}
          </div>
        )}
      </div>
    </div>
  );
}
