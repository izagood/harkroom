import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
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
  /** 화면을 연 뒤 판이 바뀌었고, 새 글이 아직 화면에 보인 적이 없다. 켜는 저장은 보인 뒤에만 된다. */
  unseen: boolean;
}

/**
 * 고른 에이전트가 공통 지시문을 받는가. 서버가 이 칸을 모르거나(`sharedInstructions` 가 없다) 아직 켜지 않았거나 읽지 못하면
 * null 이고, 그때 화면은 아무것도 그리지 않는다 — 지시문 칸은 전과 같다.
 */
export function useSharedReceive(agent: AgentView | null): {
  shared: SharedReceive | null; reload: () => void; adopt: (current: SharedRevision) => void; markSeen: (revision: number) => void;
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
      if (!live) return;
      setState((s) => {
        if (!view.writable || !row) return null;
        const before = s?.agentId === id ? s.shared : null;
        const unseen = before !== null && (before.unseen || before.view.current.revision !== view.current.revision);
        return { agentId: id, shared: { view, row, unseen } };
      });
    })().catch(() => { if (live) setState(null); });
    return () => { live = false; };
  }, [id, turn]);
  const reload = useCallback(() => setTurn((n) => n + 1), []);
  const adopt = useCallback((current: SharedRevision) => {
    setState((s) => (s ? { ...s, shared: { ...s.shared, unseen: true, view: { ...s.shared.view, current } } } : s));
  }, []);
  const markSeen = useCallback((revision: number) => {
    setState((s) => (s && s.shared.unseen && s.shared.view.current.revision === revision
      ? { ...s, shared: { ...s.shared, unseen: false } } : s));
  }, []);
  return { shared: state && state.agentId === id ? state.shared : null, reload, adopt, markSeen };
}

/** 글이 스크롤되는 칸의 보이는 높이. 창이 더 낮으면 창 높이다. */
function paneHeight(el: Element): number {
  for (let p = el.parentElement; p; p = p.parentElement) {
    if (/^(auto|scroll)$/.test(getComputedStyle(p).overflowY)) return Math.min(p.clientHeight, window.innerHeight);
  }
  return window.innerHeight;
}

/**
 * 새 글을 봤다고 칠 만큼 보였는가: 글의 절반, 또는 몇 줄(80px). 칸이 낮아 80px 이 들어올 수 없으면 칸의 80% 를 채운 때다.
 * 그때도 두 줄(40px)은 보여야 한다 — 칸이 그보다 낮으면 창을 키워야 풀린다.
 */
function shownEnough(e: IntersectionObserverEntry): boolean {
  if (!e.isIntersecting) return false;
  const height = e.intersectionRect.height;
  return e.intersectionRatio >= 0.5 || height >= 80 || (height >= 40 && height >= paneHeight(e.target) * 0.8);
}
/** 2% 마다 알린다. 성기면 기준을 넘고도 다음 눈금에 닿지 않아 잠긴 채로 남는다. */
const SHOWN_STEPS = Array.from({ length: 26 }, (_, i) => i / 50);

/**
 * 지시문 칸 위의 「공통 지시문 받기」. 스위치는 **초안**이다 — 지시문과 같은 저장 단추로 한 요청에 간다.
 * 함께 실리는 글은 여기서 읽기만 한다. 에이전트 지시문 칸에는 섞지 않는다.
 */
export function SharedReceiveBox({ agent, shared, value, onChange, definitionChanged, onCounting, onNewer, visible, onSeen, reveal, onOpenShared }: {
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
  /** 이 상자가 있는 탭이 열려 있고 묻는 창에 가리지 않았는가. */
  visible: boolean;
  /** 바뀐 판의 글이 실제로 화면에 들어왔다. */
  onSeen: (revision: number) => void;
  /** 늘어날 때마다 글을 펴고 이 상자로 옮겨 간다(저장 바의 「새 글 보기」). */
  reveal: number;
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
  const boxRef = useRef<HTMLElement>(null);
  const textRef = useRef<HTMLDivElement>(null);
  const revealed = useRef(reveal);
  const [scrolling, setScrolling] = useState(false);
  const { revision, body } = view.current;

  // 켜면 이 에이전트에게는 전부 새 글이다 — 펼쳐서 보인 채로 저장하게 한다. 그 사이 판이 바뀌면 접어 뒀어도 새 글을 다시 편다.
  useLayoutEffect(() => { setOpen(changed && on); }, [changed, on, revision, agent.id]);
  useEffect(() => {
    if (reveal === revealed.current) return;
    revealed.current = reveal;
    setOpen(true);
    setScrolling(true);
  }, [reveal]);
  // 글이 펴진 뒤에 옮긴다. 상자 머리가 아니라 **글**로 간다 — 낮은 창에서 머리만 보이면 잠금이 풀리지 않는다.
  useEffect(() => {
    if (!scrolling) return;
    setScrolling(false);
    (body === '' ? boxRef.current : textRef.current)?.scrollIntoView?.({ block: 'center' });
  }, [scrolling, body]);
  // 새 글이 **화면에 들어온 때**에만 봤다고 친다. 다른 탭·스크롤 밖·접힌 채·묻는 창 뒤는 본 것이 아니다.
  // 빈 글로 바뀌었으면 펼칠 글이 없으니 「아직 쓴 글이 없습니다」가 있는 상자를 본다.
  const watching = shared.unseen && visible && on && (open || body === '');
  useEffect(() => {
    const el = body === '' ? boxRef.current : textRef.current;
    if (!watching || !el) return;
    if (typeof IntersectionObserver === 'undefined') { onSeen(revision); return; }
    const io = new IntersectionObserver((entries) => {
      if (entries.some(shownEnough)) onSeen(revision);
    }, { threshold: SHOWN_STEPS });
    io.observe(el);
    return () => io.disconnect();
  }, [watching, revision, body, onSeen]);
  useEffect(() => { setNewer(null); }, [changed, on, agent.id]);
  // 세는 사이든 저장이 409 로 거절된 때든, 보고 있던 판이 바뀌면 같은 자리에서 말한다.
  const shownRevision = useRef(revision);
  useEffect(() => {
    if (shownRevision.current === revision) return;
    shownRevision.current = revision;
    setNewer(revision);
  }, [revision]);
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
        if (current && current.revision !== revision) onNewer(current);
        else setPreviewFailed(true);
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
    <section ref={boxRef} data-testid="shared-receive" className="divide-y divide-border rounded-row border border-border">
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
          <div id={textId} ref={textRef}>{open && body !== '' && <SharedText testId="shared-receive-body" body={body} />}</div>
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
