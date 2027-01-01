/**
 * 설정 › 실행 기기의 「지운 기기」 — 지운 내 기기가 받았던 서버 로그인 토큰이 취소됐는지 도구마다 한 줄로 말한다.
 * 토큰을 받은 적이 없는 도구는 줄이 없고, 줄이 하나도 없으면 칸도 없다. 모두 끝나고 하루가 지나면 서버가 뺀다.
 */
import { useEffect, useRef, useState } from 'react';
import { useT } from '../../i18n/useT';
import { isServerLoginTool, tokenRevokeState, type McpLoginsView, type ServerLoginTool } from '../../lib/mcpServerLogin';
import { DisconnectLogin, useUntilLabel } from './McpServerLogin';
import { Button } from './primitives';
import { SettingBox, SettingRow } from './rows';

export function RemovedDevices({ view, justRemoved, onShown, onChanged }: {
  view: McpLoginsView | null;
  /** 방금 지운 기기 — 그 줄이 서면 이 칸으로 내린다. */
  justRemoved: string | null;
  onShown(): void;
  onChanged(): void;
}) {
  const t = useT();
  const untilLabel = useUntilLabel();
  const box = useRef<HTMLDivElement>(null);
  const [asking, setAsking] = useState<ServerLoginTool | null>(null);
  const removed = view?.removed ?? [];
  const arrived = justRemoved !== null && removed.some((d) => d.operatorId === justRemoved);
  useEffect(() => {
    if (!arrived) return;
    box.current?.scrollIntoView?.({ block: 'nearest' });
    onShown();
  }, [arrived, onShown]);
  if (!view || removed.length === 0) return null;

  return (
    <div ref={box} data-testid="removed-devices">
      <SettingBox title={t('devices.removed')}>
        {removed.flatMap((d) => d.tools.map((x) => {
          const tool = x.provider;
          const state = tokenRevokeState(x);
          const login = view.logins.some((l) => l.provider === tool);
          const until = untilLabel(x.until);
          const text = {
            waiting: { mark: null, tone: 'text-fg-muted', label: t('devices.removed.revoking'), note: null },
            done: { mark: '✓', tone: 'text-fg', label: t('devices.removed.revoked'), note: null },
            expired: { mark: '✓', tone: 'text-fg', label: t('devices.removed.expired'), note: t('devices.removed.expiredNote') },
            failing: {
              mark: '✕', tone: 'text-danger', label: t('mcpLogin.revokeFailed'),
              note: t(x.loginEnded && !login ? 'devices.removed.failedEnded' : 'devices.removed.failed', { tool, until }),
            },
          }[state];
          return (
            <SettingRow key={`${d.operatorId}-${tool}`} testId={`removed-${d.operatorId}-${tool}`}
              label={<>{d.name} <span className="font-normal text-fg-muted">· {tool}</span></>}
              note={<>
                <span className={text.tone}>{text.mark && <span aria-hidden="true" className="font-semibold">{text.mark} </span>}{text.label}</span>
                {text.note && <span className="block">{text.note}</span>}
              </>}>
              {state === 'failing' && !x.loginEnded && login && isServerLoginTool(tool) && (
                <Button testId={`removed-disconnect-${d.operatorId}-${tool}`} onClick={() => setAsking(tool)}>{t('devices.removed.disconnect', { tool })}</Button>
              )}
            </SettingRow>
          );
        }))}
      </SettingBox>
      {asking && (
        <DisconnectLogin tool={asking} until={view.logins.find((l) => l.provider === asking)?.until} onClose={() => setAsking(null)} onDone={onChanged} />
      )}
    </div>
  );
}
