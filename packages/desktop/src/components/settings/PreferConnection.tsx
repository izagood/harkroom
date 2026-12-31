/**
 * 「선호 연결」 — 에이전트가 먼저 쓸 연결의 종류(정하지 않음 · 구독 · API 키)와, 그 결과인 「실제로 쓰는 순서」(시안 v1).
 *
 * 고르면 바로 저장한다. 고칠 수 없는 사람에게는 지금 값만 글로 보인다. 고른 종류의 연결이 하나도 없어도 고를 수 있고,
 * 그때는 주황 칸이 지금 무엇으로 일하는지 말한다.
 */
import type { ReactNode } from 'react';
import type { CredentialPreferenceKind } from '../../lib/api';
import type { UseStep } from '../../lib/prefOrder';
import { useT } from '../../i18n/useT';
import { ChoiceSeg } from './rows';

export function PreferConnection({ value, steps, nameOf, canEdit, busy, failure, onPick, onAddKey }: {
  value: CredentialPreferenceKind | null;
  steps: readonly UseStep[];
  nameOf: (id: string) => string;
  canEdit: boolean;
  busy: boolean;
  /** 저장하지 못한 까닭 — 고르는 칸 바로 아래에 선다. */
  failure: ReactNode;
  onPick: (kind: CredentialPreferenceKind | null) => void;
  onAddKey: () => void;
}) {
  const t = useT();
  const kindText = (k: CredentialPreferenceKind) => t(k === 'api_key' ? 'prefKind.api_key' : 'prefKind.subscription');
  const missing = value !== null && !steps.some((s) => s.kind === value);
  const options = [
    { value: 'none' as const, label: t('preferConn.none') },
    { value: 'subscription' as const, label: kindText('subscription') },
    { value: 'api_key' as const, label: kindText('api_key') },
  ];
  return (
    <div data-testid="prefer-connection" className="space-y-2 pb-3">
      <h3 className="text-body font-semibold text-fg-muted">{t('preferConn.title')}</h3>
      {canEdit ? (
        <div className="text-body">
          <ChoiceSeg label={t('preferConn.title')} value={value ?? 'none'} options={options} disabled={busy}
            onChange={(v) => { const next = v === 'none' ? null : v; if (next !== value) onPick(next); }} />
        </div>
      ) : <p data-testid="prefer-connection-value" className="text-body text-fg">{value === null ? t('preferConn.none') : kindText(value)}</p>}
      {failure}
      <p className="text-meta text-fg-muted">{value === null ? t('preferConn.noneHint') : t(value === 'api_key' ? 'preferConn.hint.api_key' : 'preferConn.hint.subscription')}</p>
      {missing && (
        <div role="note" data-testid="prefer-connection-missing" className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-row border border-dashed border-warning bg-warning-surface px-3 py-2">
          <div className="min-w-0 flex-1 basis-64">
            <p className="text-body font-semibold text-warning">! {t(value === 'api_key' ? 'preferConn.missing.api_key' : 'preferConn.missing.subscription')}</p>
            <p className="text-meta text-fg">
              {steps.length > 0 && `${t(value === 'api_key' ? 'preferConn.missing.now.api_key' : 'preferConn.missing.now.subscription')} `}
              {t(value === 'api_key' ? 'preferConn.missing.next.api_key' : 'preferConn.missing.next.subscription')}
            </p>
          </div>
          {canEdit && value === 'api_key' && (
            <button type="button" data-testid="prefer-connection-add-key" disabled={busy} onClick={onAddKey}
              className="inline-flex rounded-row border border-border-strong bg-surface-raised px-3 py-1 text-body font-medium text-fg hover:bg-surface-hover disabled:opacity-50">
              {t('preferConn.missing.addKey')}
            </button>
          )}
        </div>
      )}
      {steps.length > 0 && (
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 text-meta text-fg">
          <span className="text-fg-muted">{t('preferConn.order')}</span>
          <ol data-testid="prefer-connection-order" aria-label={t('preferConn.order')} className="contents">
            {steps.map((s, i) => (
              <li key={s.ids[0]} className="inline-flex max-w-full items-center gap-2">
                {i > 0 && <span aria-hidden="true" className="text-fg-muted">→</span>}
                <span className={`inline-flex min-w-0 items-center gap-1.5 rounded-row border px-2 py-0.5 ${s.preferred ? 'border-state-active bg-state-active-surface' : 'border-border bg-surface-raised'}`}>
                  <b>{i + 1}</b>
                  <span className="shrink-0 whitespace-nowrap font-semibold">{s.preferred ? '★ ' : ''}{kindText(s.kind)}</span>
                  <span className="min-w-0 text-fg-muted [overflow-wrap:anywhere]">{s.ids.map(nameOf).join(' · ')}</span>
                </span>
              </li>
            ))}
          </ol>
        </div>
      )}
    </div>
  );
}
