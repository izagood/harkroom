/**
 * 에이전트 상세 「실행」 탭 › 기기 API 키 설정을 자격 목록으로 옮기는 띠(s363 R6, designer 2안 #8).
 *
 * - 이 기기의 로컬 설정(`useProviderLane`)에 API 키 설정(주소 + 비밀 이름)이 있을 때만 선다. 서버는 기기 설정을 읽지 못하므로
 *   옮기기는 이 기기의 앱에서 사람이 누를 때만 한다.
 * - **값은 옮기지 않는다.** 같은 비밀(id)과 같은 주소를 가리키는 키 연결·키 줄을 찾거나 만들어 이 에이전트의 목록에 넣고
 *   **마지막에** 기기 설정을 지운다. 앞 단계가 하나라도 실패하면 기기 설정은 그대로다.
 * - **옮겨도 새 스레드가 도는 자격이 바뀌지 않게 한다(s363 R6c).** 기기 설정은 로컬 줄로 돌 때만 쓰인다. 새 스레드가
 *   로컬로 돌면(`runs` — 목록 미설정이거나 1번이 로컬 줄) 옮긴 줄을 맨 위에 둔다(지금까지 이 설정으로 돌았다). 1번이
 *   키 줄·풀 줄이면 목록 끝에 넣고 1번은 건드리지 않는다. 빈 목록(`blocked`)은 밀어낼 1번이 없어 옮긴 줄이 1번이 된다.
 * - 띠의 말은 `ExecLaneUse` 네 갈래를 따른다. 「지금 씀」은 `runs` 뿐이고, 로컬 줄이 1번이 아니어도 목록에 남아 있으면
 *   (`pinned`) 그 줄을 쓰던 스레드는 계속 이 설정으로 돈다 — 그때도 stdio MCP 경고는 그대로 선다.
 * - 옮길 수 없는 사람(그 비밀의 주인이 아님 등)에게도 막다른 길이 없게 「이 기기 설정만 지우기」를 둔다.
 */
import { useState } from 'react';
import { getController } from '../../state/controller';
import { ApiError } from '../../lib/api';
import type { ProviderLaneState } from '../../lib/useProviderLane';
import { useT } from '../../i18n/useT';
import { credentialFitsHarness, execLaneUse, type ExecLaneUse } from './AgentExecCredentials';

/** 서버의 이름 규칙(`label(n, 64)`). */
const NAME_MAX = 64;

/** 키 연결·키 줄의 이름 — 비밀 이름 + 주소의 host. 시스템 줄에 그대로 나오므로 값·경로는 넣지 않는다. */
export function laneRowName(secretName: string, baseUrl: string): string {
  let host = '';
  try { host = new URL(baseUrl).host; } catch { /* 이름에서만 뺀다 */ }
  return (host ? `${secretName} · ${host}` : secretName).slice(0, NAME_MAX);
}

/** 띠 본문·둘째 줄의 문구 키 — 모르면(null) 어느 쪽도 말하지 않는 문구다. */
const BODY_KEY = { runs: 'execCred.lane.body', pinned: 'execCred.lane.bodyPinned', blocked: 'execCred.lane.bodyBlocked', idle: 'execCred.lane.bodyIdle' } as const;
const STAYS_KEY = { runs: 'execCred.lane.valueStays', pinned: 'execCred.lane.valueStaysPinned', blocked: 'execCred.lane.valueStaysBlocked', idle: 'execCred.lane.valueStaysIdle' } as const;

export function ExecLaneMoveBand({ agentId, harness, lane, canEdit, onMoved, use = null, stdioServers = [], onOpenPermissions }: {
  agentId: string; harness: string; lane: ProviderLaneState; canEdit: boolean; onMoved: () => void;
  /**
   * 이 기기 설정이 쓰이는 정도(목록이 알린 `execLaneUse`). null = 아직 모른다(목록을 못 읽음) — 어느 쪽도 말하지 않는다.
   * 옮길 때의 순서는 이 값이 아니라 그때 다시 읽은 목록으로 정한다.
   */
  use?: ExecLaneUse | null;
  /** 이 에이전트에 붙은 stdio MCP 서버 이름 — 기기 설정으로 도는 동안 키가 그 자식 프로세스에도 넘어간다(걷은 「모델 연결」 칸의 경고를 잇는다). */
  stdioServers?: readonly string[]; onOpenPermissions?: () => void;
}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const cfg = lane.lane;
  if (!lane.available || !lane.present || cfg === null) return null;

  const reason = (e: unknown) => (e instanceof ApiError && e.status === 403
    ? t('execCred.lane.failedForbidden')
    : e instanceof Error ? e.message : String(e));

  const move = async () => {
    setBusy(true);
    setError(null);
    try {
      const secret = (lane.secrets ?? []).find((s) => s.name === cfg.secretName);
      if (!secret) { setError(t('execCred.lane.noSecret', { secret: cfg.secretName })); return; }
      const api = getController().api;
      const name = laneRowName(cfg.secretName, cfg.baseUrl);
      const links = await api.execKeyLinks();
      const linkId = links.find((l) => l.baseUrl === cfg.baseUrl && l.secretId === secret.id)?.id
        ?? (await api.createExecKeyLink(name, cfg.baseUrl, secret.id)).id;
      const rows = await api.execCredentials();
      const credId = rows.find((r) => r.kind === 'key' && r.keyLinkId === linkId && credentialFitsHarness(r, harness))?.id
        ?? (await api.createExecKeyCredential(name, linkId, [harness])).id;
      // 넣기 전에 목록을 다시 읽는다 — 화면이 그린 뒤 다른 창에서 순서가 바뀌었을 수 있다.
      const mine = await api.agentExecCredentials(agentId);
      // 로컬로 돌던 에이전트는 지금까지 이 설정으로 돌았다 — 옮긴 줄을 맨 위(기본)에 둬야 도는 자격이 그대로다.
      // 1번이 키 줄·풀 줄이면 이 설정은 쓰이지 않았다 — 맨 위로 올리면 도는 자격이 바뀌므로 끝에 넣기만 한다.
      // 설정했는데 빈 목록은 밀어낼 1번이 없다 — 옮긴 줄이 1번이 된다.
      const now = execLaneUse(mine.configured, mine.credentials);
      const toTop = now === 'runs' || now === 'blocked';
      await api.allowAgentExecCredential(agentId, credId);
      if (toTop) await api.setAgentExecCredentialDefault(agentId, credId);
      try {
        await lane.save(null);
      } catch (e) {
        setError(t('execCred.lane.clearFailed', { reason: e instanceof Error ? e.message : String(e) }));
        onMoved();
        return;
      }
      lane.reload();
      onMoved();
    } catch (e) {
      setError(t('execCred.lane.failed', { reason: reason(e) }));
    } finally {
      setBusy(false);
    }
  };

  const clear = async () => {
    setBusy(true);
    setError(null);
    try {
      await lane.save(null);
      lane.reload();
      onMoved();
    } catch (e) {
      setError(t('execCred.lane.failed', { reason: reason(e) }));
    } finally {
      setBusy(false);
      setConfirmClear(false);
    }
  };

  const btn = 'min-h-7 rounded-row border border-border-strong px-2.5 py-1 text-meta disabled:opacity-50';
  return (
    <section data-testid="exec-lane-band" className="space-y-2 rounded-row border border-border-strong bg-surface-raised px-4 py-3">
      <div className="flex flex-wrap items-baseline gap-1.5 text-body font-semibold">
        {t('execCred.lane.title')}
        {/* 로컬로 도는 동안은 이것이 실제로 도는 자격이다 — 목록의 「지금 씀」을 여기로 옮겨 단다. */}
        {use === 'runs' && (
          <span data-testid="exec-lane-in-use" className="rounded-row bg-accent px-1.5 text-meta font-semibold text-fg-on-strong">{t('execCred.inUse')}</span>
        )}
      </div>
      <p className="break-words text-meta text-fg-muted" data-testid="exec-lane-body">
        {t(use === null ? 'execCred.lane.bodyUnknown' : BODY_KEY[use], { baseUrl: cfg.baseUrl, secret: cfg.secretName })}
      </p>
      <p className="text-meta text-fg-subtle">{t(use === null ? 'execCred.lane.valueStaysUnknown' : STAYS_KEY[use])}</p>
      {/* 어느 스레드도 이 설정을 쓰지 않을 때만 경고를 뺀다(키 줄로 돌면 목록이 경고한다). 로컬 줄이 목록에 남아 있거나 모르면 경고한다. */}
      {use !== 'idle' && use !== 'blocked' && stdioServers.length > 0 && (
        <p data-testid="exec-lane-stdio-warn" className="rounded-row bg-warning-surface px-3 py-2 text-meta text-warning">
          {t('agents.lane.stdioWarn')}{' '}
          {t('agents.lane.stdioAttached', { n: stdioServers.length, names: stdioServers.join(', ') })}
          {onOpenPermissions && (
            <>{' '}<button type="button" className="underline" onClick={onOpenPermissions}>{t('agents.lane.detachInPermissions')}</button></>
          )}
        </p>
      )}
      {!canEdit && <p data-testid="exec-lane-owner-only" className="text-meta text-fg-subtle">{t('execCred.lane.ownerOnly')}</p>}
      {confirmClear ? (
        <div className="space-y-2" data-testid="exec-lane-clear-confirm">
          <p className="text-meta text-fg-muted">{t('execCred.lane.clearConfirm')}</p>
          <div className="flex flex-wrap gap-2">
            <button type="button" className={`${btn} text-danger`} disabled={busy} data-testid="exec-lane-clear-go" onClick={() => void clear()}>
              {t('execCred.lane.clearGo')}
            </button>
            <button type="button" className={btn} disabled={busy} onClick={() => setConfirmClear(false)}>{t('execCred.lane.cancel')}</button>
          </div>
        </div>
      ) : (
        <div className="flex flex-wrap gap-2">
          {canEdit && (
            <button type="button" className="min-h-7 rounded-row bg-accent px-3 py-1 text-meta font-medium text-fg-on-strong hover:bg-accent-hover disabled:opacity-50" disabled={busy || lane.secrets === null} data-testid="exec-lane-move" onClick={() => void move()}>
              {busy ? t('execCred.lane.moving') : t('execCred.lane.move')}
            </button>
          )}
          <button type="button" className={`${btn} text-fg-muted`} disabled={busy} data-testid="exec-lane-clear" onClick={() => setConfirmClear(true)}>
            {t('execCred.lane.clear')}
          </button>
        </div>
      )}
      {error && <p role="alert" data-testid="exec-lane-error" className="text-meta text-danger">{error}</p>}
    </section>
  );
}
