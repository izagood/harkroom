import { useEffect, useState } from 'react';
import { useActiveStore } from '../../state/communities';
import { useLocale, useT } from '../../i18n/useT';
import { loadLineSecrets, type LineSecret } from '../../lib/lineSecrets';

/**
 * 권한 탭 「실행 줄에서 만든 비밀」 묶음(재설계 AG7, designer 시안 v3 8절).
 *
 * 실행 탭의 「키 넣기」는 비밀을 만들어 이 에이전트에게 저절로 준다. 그 부여를 권한 탭에서 **보이게만** 한다 —
 * 여기서 거두면 실행 줄이 막히므로 바꾸기·빼기는 실행 탭에서 줄과 함께 한다([실행 탭에서 보기]).
 * 줄이 하나도 없거나 읽지 못하면(옛 서버·권한 없음) 묶음을 그리지 않는다 — 모르는 것을 「없음」으로 쓰지 않는다.
 */
export function AgentLineSecrets({ agentId, onOpenRun }: { agentId: string; onOpenRun(): void }) {
  const t = useT();
  const locale = useLocale();
  const channels = useActiveStore((s) => s.channels);
  const [rows, setRows] = useState<LineSecret[]>([]);

  useEffect(() => {
    let live = true;
    setRows([]);
    void Promise.resolve()
      .then(() => loadLineSecrets(agentId))
      .then((r) => { if (live) setRows(r); })
      .catch(() => { if (live) setRows([]); });
    return () => { live = false; };
  }, [agentId]);

  if (rows.length === 0) return null;
  return (
    <section className="mt-6" data-testid="agent-line-secrets">
      <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
        <h3 className="text-body font-semibold text-fg">{t('agents.lineSecrets.heading')}</h3>
        <span className="text-meta text-fg-subtle">{t('agents.lineSecrets.note')}</span>
      </div>
      <ul className="mt-2 space-y-1">
        {rows.map(({ secret, grants, position }) => {
          const paused = grants.find((g) => g.suspendedAt);
          const expired = secret.expiresAt !== null && Date.parse(secret.expiresAt) <= Date.now();
          const blocked = expired || (!!paused && grants.every((g) => g.suspendedAt));
          const scope = grants.some((g) => g.channelId === null)
            ? t('secrets.allChannels')
            : grants.map((g) => `#${channels.find((c) => c.id === g.channelId)?.name ?? (g.channelId as string).slice(0, 8)}`).join(' ');
          const meta = [
            t('agents.lineSecrets.added', { when: new Date(secret.createdAt).toLocaleDateString(locale) }),
            position === null ? null : t('agents.lineSecrets.line', { n: String(position + 1) }),
            scope,
          ].filter(Boolean).join(' · ');
          return (
            <li key={secret.id} data-testid={`agent-line-secret-${secret.name}`}
              className={`flex flex-wrap items-start gap-x-3 gap-y-1 rounded-row border px-3 py-2 text-meta ${blocked ? 'border-danger-border bg-danger-surface' : 'border-border'}`}>
              {position !== null && (
                <span aria-hidden className="mt-0.5 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full border border-border font-semibold text-fg-muted">{position + 1}</span>
              )}
              {/* 기본 폭이 있어야 좁을 때 버튼이 아랫줄로 내려간다 — 없으면 이름이 먼저 잘린다. */}
              <span className="min-w-0 grow basis-48">
                <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5">
                  <span className="min-w-0 truncate font-mono font-semibold text-fg" title={secret.name}>{secret.name}</span>
                  <span className="shrink-0 rounded border border-border px-1 text-fg-muted">{t('agents.lineSecrets.kind')}</span>
                  {expired && <span className="shrink-0 rounded bg-danger-surface px-1 text-danger" data-testid="agent-line-secret-expired">{t('agents.lineSecrets.expired')}</span>}
                  {!expired && paused && <span className="shrink-0 rounded bg-warning-surface px-1 text-warning" data-testid="agent-line-secret-paused">{t('agents.lineSecrets.paused')}</span>}
                </span>
                <span className="block text-fg-subtle">{meta}</span>
              </span>
              <button type="button" className="shrink-0 whitespace-nowrap text-link hover:underline" onClick={onOpenRun}
                aria-label={t('agents.lineSecrets.openRunAria', { name: secret.name })}>
                {blocked ? t('agents.lineSecrets.fixInRun') : t('agents.lineSecrets.openRun')} →
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
