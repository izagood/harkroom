import { useCallback, useEffect, useId, useLayoutEffect, useState } from 'react';
import type { AgentView } from '@harkroom/shared';
import {
  canSwitchReceive, conflictOf, type SharedInstructionsView, type SharedPreview, type SharedReceiver, type SharedRevision,
} from '../../lib/sharedInstructions';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { useLocale, useT } from '../../i18n/useT';
import { Switch } from './primitives';
import { FoldChevron, GrantImpact, Notice, SharedText } from './sharedInstructionsParts';

export interface SharedReceive {
  view: SharedInstructionsView;
  row: SharedReceiver;
}

/**
 * 고른 에이전트가 공통 지시문을 받는가. 서버가 이 칸을 모르거나(`sharedInstructions` 가 없다) 아직 켜지 않았거나 읽지 못하면
 * null 이고, 그때 화면은 아무것도 그리지 않는다 — 지시문 칸은 전과 같다.
 */
export function useSharedReceive(agent: AgentView | null): {
  shared: SharedReceive | null; reload: () => void; adopt: (current: SharedRevision) => void;
} {
  const [state, setState] = useState<{ agentId: string; shared: SharedReceive } | null>(null);
  const [turn, setTurn] = useState(0);
  const id = agent && agent.sharedInstructions !== undefined ? agent.id : null;
  useEffect(() => {
    if (id === null) return;
    let live = true;
    void (async () => {
      const c = getController();
      const [view, list] = await Promise.all([c.sharedInstructions(), c.sharedInstructionsReceivers()]);
      const row = list.agents.find((r) => r.agentId === id);
      if (live) setState(view.writable && row ? { agentId: id, shared: { view, row } } : null);
    })().catch(() => { if (live) setState(null); });
    return () => { live = false; };
  }, [id, turn]);
  const reload = useCallback(() => setTurn((n) => n + 1), []);
  const adopt = useCallback((current: SharedRevision) => {
    setState((s) => (s ? { ...s, shared: { ...s.shared, view: { ...s.shared.view, current } } } : s));
  }, []);
  return { shared: state && state.agentId === id ? state.shared : null, reload, adopt };
}

/**
 * 지시문 칸 위의 「공통 지시문 받기」. 스위치는 **초안**이다 — 지시문과 같은 저장 단추로 한 요청에 간다.
 * 함께 실리는 글은 여기서 읽기만 한다. 에이전트 지시문 칸에는 섞지 않는다.
 */
export function SharedReceiveBox({ agent, shared, value, onChange, definitionChanged, onCounting, onNewer, onOpenShared }: {
  agent: AgentView; shared: SharedReceive;
  /** 초안의 값. null 은 「아직 안 정함」이고, 그때 실제로 받는지는 서버가 알려 준 `row.receives` 다. */
  value: boolean | null;
  onChange: (next: boolean | null) => void;
  /** 지시문·하네스처럼 비밀 허락을 더 엄격히 멈추는 칸도 함께 바뀌는가. */
  definitionChanged: boolean;
  /** 멈출 비밀 허락을 세는 중인가. 세는 동안에는 저장을 막는다 — 수를 보고 저장하게 한다. */
  onCounting: (counting: boolean) => void;
  /** 세는 사이 새 판이 저장됐다. */
  onNewer: (current: SharedRevision) => void;
  onOpenShared?: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const me = useActiveStore((s) => s.me);
  const { view, row } = shared;
  const original = agent.sharedInstructions ?? null;
  const receives = original ?? row.receives;
  const on = value ?? row.receives;
  const changed = on !== receives;
  const [open, setOpen] = useState(false);
  const [preview, setPreview] = useState<SharedPreview | null>(null);
  const [previewFailed, setPreviewFailed] = useState(false);
  const [newer, setNewer] = useState<number | null>(null);
  const textId = useId();
  const { revision, body } = view.current;

  // 켜면 이 에이전트에게는 전부 새 글이다 — 펼쳐서 보인 채로 저장하게 한다. 그 사이 판이 바뀌면 접어 뒀어도 새 글을 다시 편다.
  useLayoutEffect(() => { setOpen(changed && on); }, [changed, on, revision, agent.id]);
  useEffect(() => { setNewer(null); }, [changed, on, agent.id]);
  useEffect(() => {
    setPreview(null);
    setPreviewFailed(false);
    if (!changed) return;
    let live = true;
    getController().previewSharedInstructions(revision, { receivers: [{ agentId: agent.id, receive: on }] })
      .then((p) => { if (live) setPreview(p); })
      .catch((e: unknown) => {
        if (!live) return;
        const current = conflictOf(e)?.current;
        if (current && current.revision !== revision) {
          setNewer(current.revision);
          onNewer(current);
        } else setPreviewFailed(true);
      });
    return () => { live = false; };
  }, [changed, on, revision, agent.id, onNewer]);
  const counting = changed && preview === null && !previewFailed;
  useLayoutEffect(() => {
    onCounting(counting);
    return () => onCounting(false);
  }, [counting, onCounting]);

  // 저장하지 않은 스위치를 제자리로 돌리는 것은 권한과 상관없이 된다.
  const locked = !changed && !canSwitchReceive(me, agent.ownerAccountId, !on);
  // 남의 에이전트를 끄면 저장한 뒤에는 내가 되켤 수 없다.
  const oneWay = changed && !on && !canSwitchReceive(me, agent.ownerAccountId, true);
  const grants = preview ? preview.grantsKept + preview.grantsSuspended : 0;
  return (
    <section data-testid="shared-receive" className="divide-y divide-border rounded-row border border-border">
      <div className="flex items-center gap-4 px-3 py-2">
        <div className="min-w-0 flex-1">
          <div className="font-medium text-fg">{t('agents.shared.title')}</div>
          <div className="text-meta text-fg-subtle">
            {on ? t('agents.shared.on') : t('agents.shared.off')}
            {locked && ` ${on ? t('agents.shared.lockedOn') : t('agents.shared.lockedOff')}`}
          </div>
        </div>
        <span className="text-meta text-fg-muted">{on ? t('sharedIns.pick.on') : t('sharedIns.pick.off')}</span>
        <Switch
          ariaLabel={t('agents.shared.title')}
          checked={on}
          disabled={locked}
          onChange={(next) => onChange(next === receives ? original : next)}
        />
      </div>
      {on && (
        <div>
          {changed && newer === revision && (
            <p role="status" data-testid="shared-newer" className="px-3 pt-2 text-meta text-warning">! {t('agents.shared.changed', { n: revision })}</p>
          )}
          <div className="flex items-center gap-3 px-3 py-2 text-meta">
            <button
              type="button"
              aria-expanded={open}
              aria-controls={textId}
              className="min-w-0 flex-1 text-left font-medium text-fg"
              onClick={() => setOpen(!open)}
            >
              <FoldChevron open={open} />
              {body === '' ? t('sharedIns.empty.title')
                : t(changed ? 'agents.shared.willSend' : 'agents.shared.sending', { n: revision, length: body.length.toLocaleString(locale) })}
            </button>
            {view.canEdit && onOpenShared && (
              <button type="button" className="text-link underline" onClick={onOpenShared}>{t('agents.shared.edit')}</button>
            )}
          </div>
          <div id={textId}>{open && body !== '' && <SharedText testId="shared-receive-body" body={body} />}</div>
        </div>
      )}
      {changed && (oneWay || counting || previewFailed || grants > 0) && (
        <div className="flex flex-col gap-2 px-3 py-2">
          {oneWay && <p data-testid="shared-one-way" className="text-meta text-warning">! {t('agents.shared.oneWay')}</p>}
          {counting && <p role="status" data-testid="shared-counting" className="text-meta text-fg-muted">{t('agents.shared.counting')}</p>}
          {previewFailed && <p className="text-meta text-warning">! {t('agents.shared.previewFailed')}</p>}
          {preview && (definitionChanged
            ? <Notice tone="warning" testId="shared-strict"><b className="font-semibold">! {t('agents.shared.strict', { count: grants })}</b> {t('agents.shared.strictWhy')}</Notice>
            : <GrantImpact preview={preview} />)}
        </div>
      )}
    </section>
  );
}
