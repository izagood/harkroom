/**
 * 에이전트 상세 「실행」 탭 › 기기 API 키 설정을 자격 목록으로 옮기는 띠(s363 R6, designer 2안 #8).
 *
 * - 이 기기의 로컬 설정(`useProviderLane`)에 API 키 설정(주소 + 비밀 이름)이 있을 때만 선다. 서버는 기기 설정을 읽지 못하므로
 *   옮기기는 이 기기의 앱에서 사람이 누를 때만 한다.
 * - **값은 옮기지 않는다.** 같은 비밀(id)과 같은 주소를 가리키는 키 연결·키 줄을 찾거나 만들고, 이 에이전트의 목록 맨 위에 둔 뒤
 *   (기기 설정이 지금까지 이기던 것과 같은 결과) **마지막에** 기기 설정을 지운다. 앞 단계가 하나라도 실패하면 기기 설정은 그대로다.
 * - 옮길 수 없는 사람(그 비밀의 주인이 아님 등)에게도 막다른 길이 없게 「이 기기 설정만 지우기」를 둔다.
 */
import { useState } from 'react';
import { getController } from '../../state/controller';
import { ApiError } from '../../lib/api';
import type { ProviderLaneState } from '../../lib/useProviderLane';
import { useT } from '../../i18n/useT';
import { credentialFitsHarness } from './AgentExecCredentials';

/** 서버의 이름 규칙(`label(n, 64)`). */
const NAME_MAX = 64;

/** 키 연결·키 줄의 이름 — 비밀 이름 + 주소의 host. 시스템 줄에 그대로 나오므로 값·경로는 넣지 않는다. */
export function laneRowName(secretName: string, baseUrl: string): string {
  let host = '';
  try { host = new URL(baseUrl).host; } catch { /* 이름에서만 뺀다 */ }
  return (host ? `${secretName} · ${host}` : secretName).slice(0, NAME_MAX);
}

export function ExecLaneMoveBand({ agentId, harness, lane, canEdit, onMoved, stdioServers = [], onOpenPermissions }: {
  agentId: string; harness: string; lane: ProviderLaneState; canEdit: boolean; onMoved: () => void;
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
      await api.allowAgentExecCredential(agentId, credId);
      // 기기 설정은 지금까지 다른 자격보다 먼저였다 — 옮긴 줄을 맨 위(기본)에 둬서 도는 자격이 바뀌지 않게 한다.
      await api.setAgentExecCredentialDefault(agentId, credId);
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
        {/* 기기 설정이 남아 있는 동안은 이것이 실제로 도는 자격이다 — 목록의 「지금 씀」을 여기로 옮겨 단다. */}
        <span data-testid="exec-lane-in-use" className="rounded-row bg-accent px-1.5 text-meta font-semibold text-fg-on-strong">{t('execCred.inUse')}</span>
      </div>
      <p className="break-words text-meta text-fg-muted">
        {t('execCred.lane.body', { baseUrl: cfg.baseUrl, secret: cfg.secretName })}
      </p>
      <p className="text-meta text-fg-subtle">{t('execCred.lane.valueStays')}</p>
      {stdioServers.length > 0 && (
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
