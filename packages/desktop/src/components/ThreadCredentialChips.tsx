/**
 * 스레드 머리의 자격 칩(CR7, designer 시안 v1 D · 결정 5) — 모델 칩 옆에 에이전트마다 따로 선다.
 *
 * - 지정이 없으면 「기본」, 있으면 자격 줄 이름 + 고정 표지. 누르면 그 에이전트에게 **허용된 줄만** 고르개에 선다.
 * - 바꾸기는 `PUT …/agent-credentials/{agentId}` 하나다(풀 길은 없다). 이미 고정된 스레드에서 바꾸면 앞 대화까지 새 연결로
 *   간다 — 고르개가 그 경고를 먼저 보인다. 바뀐 사실은 서버가 시스템 줄로 남긴다.
 * - 옛 서버(길 없음)나 읽기 실패면 아무것도 그리지 않는다.
 */
import { useEffect, useRef, useState } from 'react';
import { getController } from '../state/controller';
import type { ThreadAgentCredentialRow, ThreadCredentialOption } from '../lib/api';
import { useT } from '../i18n/useT';
import { useHostDocument } from '../lib/hostDocument';

/**
 * 이 스레드의 자격 고정 줄을 읽는다. `null` 은 모름(아직 못 받음·옛 서버·읽기 실패)이다.
 * 머리의 접힌 칩과 칩 줄이 **같은 값**을 봐야 해서 패널이 한 번 읽어 둘에 나눠 준다 — 고정이 하나라도
 * 있으면 줄을 펴 둔다(모델 지정과 같은 규칙, CR7 후속 s213).
 */
export function useThreadCredentialRows(channelId: string | null, rootId: string | null, refreshKey: number): {
  rows: ThreadAgentCredentialRow[] | null; reload: () => void;
} {
  const [rows, setRows] = useState<ThreadAgentCredentialRow[] | null>(null);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    if (!channelId || !rootId) { setRows(null); return; }
    let live = true;
    (async () => {
      try {
        const got = await getController().api.threadAgentCredentials(channelId, rootId);
        if (live) setRows(got);
      } catch {
        if (live) setRows(null);
      }
    })();
    return () => { live = false; };
  }, [channelId, rootId, refreshKey, tick]);
  return { rows, reload: () => setTick((n) => n + 1) };
}

export function ThreadCredentialChips({ channelId, rootId, agents, rows, onChanged }: {
  channelId: string; rootId: string; agents: readonly { id: string; handle: string }[];
  rows: readonly ThreadAgentCredentialRow[] | null; onChanged: () => void;
}) {
  const t = useT();
  if (rows === null || agents.length === 0) return null;
  return (
    <>
      <span className="ml-1.5 text-meta text-fg-muted">{t('threadCred.rowLabel')}</span>
      {agents.map((a) => (
        <CredentialChip key={a.id} channelId={channelId} rootId={rootId} agentId={a.id} handle={a.handle}
          row={rows.find((r) => r.agentId === a.id) ?? null} onChanged={onChanged} />
      ))}
    </>
  );
}

export function CredentialChip({ channelId, rootId, agentId, handle, row, onChanged, inPanel = false }: {
  channelId: string; rootId: string; agentId: string; handle: string; row: ThreadAgentCredentialRow | null; onChanged: () => void;
  /** 에이전트 표 패널의 행 안이다 — 이름을 빼고, 고르개를 행 아래 흐름 안에 편다(`AgentModelChip` 의 같은 prop). */
  inPanel?: boolean;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [options, setOptions] = useState<ThreadCredentialOption[] | null>(null);
  const [pick, setPick] = useState('');
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  const value = row === null ? t('threadCred.default') : (row.name ?? t('threadCred.unusable'));
  const pinned = row !== null;
  const wrap = useRef<HTMLSpanElement>(null);
  const chip = useRef<HTMLButtonElement>(null);
  // 새 창 안이면 그 창의 문서를 듣는다(`lib/hostDocument`) — 모델 칩 고르개와 같은 닫는 법이다.
  const hostDoc = useHostDocument();
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => { if (wrap.current && !wrap.current.contains(e.target as Node)) setOpen(false); };
    hostDoc.addEventListener('mousedown', onDown);
    return () => hostDoc.removeEventListener('mousedown', onDown);
  }, [open, hostDoc]);
  const close = () => { setOpen(false); chip.current?.focus(); };

  useEffect(() => {
    if (!open) return;
    let live = true;
    setOptions(null);
    setFailed(false);
    setPick(row?.credentialId ?? '');
    (async () => {
      try {
        const got = await getController().api.threadAgentCredentialOptions(channelId, rootId, agentId);
        if (live) setOptions(got);
      } catch {
        if (live) setOptions([]);
      }
    })();
    return () => { live = false; };
  }, [open, channelId, rootId, agentId, row?.credentialId]);

  const apply = async () => {
    setBusy(true);
    setFailed(false);
    try {
      await getController().api.setThreadAgentCredential(channelId, rootId, agentId, pick);
      setOpen(false);
      onChanged();
    } catch {
      setFailed(true);
    }
    setBusy(false);
  };

  return (
    <span ref={wrap} className={inPanel ? 'contents' : 'relative inline-block'}>
      <button
        ref={chip}
        type="button"
        data-testid={`thread-credential-chip-${agentId}`}
        aria-label={t('threadCred.chipLabel', { handle, value })}
        aria-expanded={open}
        title={pinned ? t('threadCred.pinned') : undefined}
        onClick={() => setOpen((v) => !v)}
        className={`inline-flex items-center gap-1 whitespace-nowrap rounded-row border bg-surface-raised px-1.5 py-0.5 text-meta hover:bg-surface-hover ${pinned ? 'border-border-strong' : 'border-border'} ${inPanel ? 'min-w-[8.5rem]' : ''}`}
      >
        {!inPanel && <><span className="text-fg-muted">@{handle}</span>{' '}</>}{value}
        {pinned && <span className="text-fg-subtle">· {t('threadCred.pinned')}</span>}
      </button>
      {open && (
        <div role="dialog" aria-label={t('threadCred.picker.title', { handle })} data-testid={`thread-credential-picker-${agentId}`}
          onKeyDown={(e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); } }}
          className={inPanel
            ? 'order-last mt-1 w-full basis-full rounded-row border border-border bg-surface p-3'
            : 'absolute left-0 top-full z-30 mt-1 w-80 max-w-[90vw] rounded-row border border-border bg-surface-raised p-3 shadow-lg'}>
          <div className="text-body font-semibold">{t('threadCred.picker.title', { handle })}</div>
          <p className="mb-2 text-meta text-fg-muted">
            {pinned ? t('threadCred.picker.subChange', { name: value }) : t('threadCred.picker.subFirst')}
          </p>
          {pinned && (
            <p role="note" className="mb-2 rounded-row border border-warning-border bg-warning-surface px-2 py-1 text-meta text-warning">
              {t('threadCred.picker.warn')}
            </p>
          )}
          {options !== null && options.length === 0 && <p className="text-meta text-fg-subtle">{t('threadCred.picker.empty')}</p>}
          {(options ?? []).map((o) => (
            <label key={o.id} className={`flex items-start gap-2 rounded-row px-2 py-1.5 text-body hover:bg-surface-hover ${pick === o.id ? 'bg-accent-surface' : ''}`}>
              <input type="radio" className="mt-1 accent-accent" name={`thread-credential-${rootId}-${agentId}`} checked={pick === o.id} onChange={() => setPick(o.id)} />
              <span className="min-w-0">
                {o.isDefault ? `${t('threadCred.picker.agentDefault')} — ` : ''}{o.kind === 'local' ? t('execCred.localName') : o.name}
                <span className="block text-meta text-fg-muted">
                  {o.kind === 'key' ? t('execCred.kind.key') : o.kind === 'pool' ? t('execCred.kind.pool') : t('execCred.kind.local')}
                </span>
              </span>
            </label>
          ))}
          {failed && <p role="alert" className="mt-1 text-meta text-danger">{t('threadCred.picker.failed')}</p>}
          <div className="mt-2 flex justify-end gap-2 border-t border-border pt-2">
            <button type="button" className="rounded-row border border-border-strong px-3 py-1 text-meta" onClick={close}>{t('threadCred.picker.cancel')}</button>
            <button type="button" disabled={busy || pick === '' || pick === row?.credentialId} onClick={() => void apply()}
              className="rounded-row bg-accent px-3 py-1 text-meta font-medium text-fg-on-strong hover:bg-accent-hover disabled:opacity-50">
              {pinned ? t('threadCred.picker.change') : t('threadCred.picker.apply')}
            </button>
          </div>
        </div>
      )}
    </span>
  );
}
