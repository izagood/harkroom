/**
 * 에이전트 상세 머리의 ⋯ 메뉴와 사용 중지·삭제 확인 창(에이전트 설정 시안 v7).
 *
 * 되돌릴 수 없는 조작은 탭 안에 늘 펼쳐 두지 않고 메뉴에서 연다. 확인 단계는 그대로다 —
 * 사용 중지는 한 번 더 묻고, 삭제는 이름을 그대로 적어야 눌린다.
 */
import { useState } from 'react';
import { useT } from '../../i18n/useT';
import { ConfirmDialog } from '../ConfirmDialog';
import { Menu, type MenuItem } from '../Menu';
import { Overlay } from '../Overlay';
import { useDisableStopsWork } from './AgentStateView';
import { Button } from './primitives';

export function AgentMoreActions({ handle, disabled, canRestart, busy, error, onRestart, onPhoto, onDisable, onDelete }: {
  handle: string;
  /** 이미 사용 중지한 에이전트면 「사용 중지」를 다시 권하지 않는다. */
  disabled: boolean;
  canRestart: boolean;
  busy: boolean;
  error: string | null;
  onRestart: () => void;
  onPhoto: () => void;
  /** 성공하면 true. 실패하면 창을 닫지 않고 까닭을 창 안에 보인다. */
  onDisable: () => Promise<boolean>;
  onDelete: () => Promise<boolean>;
}) {
  const t = useT();
  const disableStops = useDisableStopsWork();
  const [asking, setAsking] = useState<'disable' | 'delete' | null>(null);
  const [typed, setTyped] = useState('');
  /** 창을 열기 전에 난 오류를 이 창의 실패로 읽지 않게, 누른 뒤의 것만 보인다. */
  const [tried, setTried] = useState(false);
  const open = (what: 'disable' | 'delete') => { setTyped(''); setTried(false); setAsking(what); };
  const close = () => { if (!busy) setAsking(null); };
  const run = async (act: () => Promise<boolean>) => {
    setTried(true);
    if (await act()) setAsking(null);
  };

  const items: MenuItem[] = [
    ...(canRestart ? [{ label: t('agents.restart.label'), onSelect: onRestart, disabled: busy }] : []),
    { label: t('agents.more.photo'), onSelect: onPhoto },
    ...(disabled ? [] : [{ label: t('agents.disable.open'), onSelect: () => open('disable'), separatorBefore: true }]),
    { label: t('agents.delete.open'), onSelect: () => open('delete'), tone: 'danger' as const, separatorBefore: disabled },
  ];
  const shownError = tried && !busy ? error : null;

  return (
    <div className="relative">
      <Menu
        placement="bottom"
        className="right-0"
        items={items}
        renderTrigger={(p) => (
          <button {...p} type="button" data-testid="agent-more" aria-label={t('agents.more.label')}
            className="rounded-row border border-border px-2 py-1 text-meta font-medium text-fg hover:bg-surface-hover">
            ⋯
          </button>
        )}
      />
      {asking === 'disable' && (
        <ConfirmDialog
          title={t('agents.disable.title', { handle })}
          detailKind="note"
          detail={t(disableStops ? 'agents.disable.warning' : 'agents.disable.warningOld')}
          confirmLabel={t('agents.disable.confirm')}
          cancelLabel={t('agents.disable.cancel')}
          danger
          busy={busy}
          error={shownError}
          onConfirm={() => void run(onDisable)}
          onCancel={close}
        />
      )}
      {asking === 'delete' && (
        <Overlay label={t('agents.delete.title', { handle })} onClose={close} align="center" className="w-[26rem]">
          <form
            data-testid="agent-delete-dialog"
            className="flex flex-col gap-3 break-keep p-4 text-body [overflow-wrap:anywhere]"
            onSubmit={(e) => { e.preventDefault(); if (typed === handle && !busy) void run(onDelete); }}
          >
            <p className="text-name font-medium text-fg">{t('agents.delete.title', { handle })}</p>
            <p className="font-medium text-danger">✗ {t('agents.delete.irreversible')}</p>
            <p className="text-fg-muted">{t('agents.delete.warning')}</p>
            <label className="text-meta text-fg-muted">
              {t('agents.delete.confirmPrompt', { handle })}
              <input
                data-testid="agent-delete-confirm-input"
                className="mt-1 w-full rounded-row border border-border bg-surface px-2 py-1 text-body text-fg"
                value={typed}
                autoComplete="off"
                onChange={(e) => setTyped(e.target.value)}
              />
            </label>
            {shownError && <p role="alert" className="text-danger">{shownError}</p>}
            <div className="flex justify-end gap-2">
              <Button disabled={busy} onClick={close}>{t('agents.delete.cancel')}</Button>
              <button
                type="submit"
                data-testid="agent-delete-confirm"
                className="rounded-row border border-danger-border bg-danger-surface px-3 py-1 font-medium text-danger hover:bg-danger-surface-strong disabled:opacity-50"
                disabled={busy || typed !== handle}
              >
                {t('agents.delete.confirm')}
              </button>
            </div>
          </form>
        </Overlay>
      )}
    </div>
  );
}
