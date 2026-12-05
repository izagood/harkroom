import { useEffect, useRef, useState } from 'react';
import { getController } from '../state/controller';
import { useT } from '../i18n/useT';
import type { HoldFailure } from '../lib/askHold';

/**
 * 카드 맨 끝의 「지금은 안 고름(보류)」 줄(s406, 시안 v1 안 B).
 *
 * 선택지와 다른 종류의 조작이라 카드 폭 점선 칸막이 아래 글자 줄로 앉는다. 확인창은 없다 — 보류한 카드는 남고
 * 「그래도 고르기」로 다시 고를 수 있다(뒷말이 그것을 미리 알린다).
 *
 * **이 줄은 「보류됨」을 그리지 않는다.** 누른 뒤의 모습은 서버가 돌려준 글의 `closedReason` 으로 카드가 그린다 —
 * 옛 서버는 까닭을 모르고 「답하지 않기」로 닫으므로, 200 만 보고 보류로 그리면 거짓이 된다.
 */
export function HoldLine({ messageId, channelId, onBusy, className = '' }: {
  messageId: string; channelId: string;
  /** 보내는 동안 선택지·보내기도 같이 막도록 카드에 알린다. */
  onBusy?: (busy: boolean) => void;
  /** 칸막이를 카드 폭으로 늘리는 바깥 여백(카드 틀마다 안쪽 여백이 다르다). */
  className?: string;
}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [fail, setFail] = useState<HoldFailure | null>(null);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const hold = async () => {
    setBusy(true); setFail(null); onBusy?.(true);
    const res = await getController().holdAsk(messageId, channelId);
    if (!alive.current) return;
    setBusy(false); onBusy?.(false);
    setFail(res);
  };
  return (
    <div data-testid="card-hold" className={`border-t border-dashed border-border-strong ${className}`}>
      <div className="flex flex-wrap items-baseline gap-x-1.5 gap-y-0.5 text-meta">
        {busy
          ? <span data-testid="card-hold-busy" role="status" className="text-fg-subtle">{t('cardUi.holdBusy')}</span>
          : (
            <>
              <button
                type="button" data-testid="card-hold-button"
                className="-ml-0.5 rounded-sm px-0.5 py-px text-fg-muted underline decoration-dotted underline-offset-2 hover:bg-surface-hover hover:text-fg"
                onClick={() => { void hold(); }}
              >
                {t('cardUi.hold')}
              </button>
              <span className="text-fg-subtle">· {t('cardUi.holdWhy')}</span>
            </>
          )}
      </div>
      {fail && (
        <p
          data-testid="card-hold-error" data-kind={fail} role={fail === 'network' ? 'alert' : 'status'}
          className={`mt-1 text-meta ${fail === 'network' ? 'text-danger' : 'text-fg-muted'}`}
        >
          {fail === 'network' ? t('cardUi.pressFailed') : `ⓘ ${t(fail === 'not_allowed' ? 'cardUi.holdNotAllowed' : 'cardUi.holdRejected')}`}
        </p>
      )}
    </div>
  );
}
