import type { ReactNode } from 'react';
import { useActiveStore } from '../state/communities';
import { setLaneView, useLaneView, type LaneView } from '../lib/laneView';
import type { HeadExceptions } from '../lib/threadHead';
import { useT } from '../i18n/useT';
import type { MessageKey, Translate } from '../i18n';
import { Menu, type MenuItem } from './Menu';
import { ActionButton, IconButton } from './ui/ActionButton';
import { CrossGlyph, DotGlyph, LockGlyph, MoreGlyph, QuestionGlyph, WarnGlyph } from './ui/glyphs';
import { StateChip, type ChipState } from './ui/StateChip';

/** 이 폭까지는 좁은 머리다 — 「상세」가 ⋯ 메뉴로 들어가고 칩이 짧은 낱말을 쓴다. 제목·상태·계획·⋯·✕ 는 어느 폭에서나 남는다. */
export const NARROW_HEAD_MAX = 700;
/** 이 폭까지는 칩에서 이름을 뺀다 — 이름이 길면 제목이 거의 사라진다. */
export const CHIP_NAME_HIDDEN_MAX = 820;

export const CHIP_LABEL: Record<ChipState, MessageKey> = {
  sent: 'thread.chip.sent',
  working: 'thread.chip.working',
  waiting: 'thread.chip.waiting',
  'my-turn': 'thread.chip.myTurn',
  stuck: 'thread.chip.stuck',
  done: 'thread.chip.done',
  stopped: 'thread.chip.stopped',
  unknown: 'thread.chip.unknown',
};

/** 좁은 머리의 칩 낱말. 온전한 말은 도움말에 남는다. */
export const CHIP_LABEL_NARROW: Record<ChipState, MessageKey> = { ...CHIP_LABEL, unknown: 'thread.chip.unknownShort' };

/** 「○○ 답 기다림」을 이름 앞·이름·이름 뒤로 나눈다. 이름이 문장 속 낱말과 겹쳐도 자리를 헷갈리지 않게 빈 자리 표시로 나눈다. */
export function awaitingParts(t: Translate, handle: string): readonly [string, string, string] {
  const [before = '', after = ''] = t('thread.chip.awaiting', { handle: '\n' }).split('\n');
  return [before, handle, after];
}

const VIEWS: readonly { view: LaneView; label: MessageKey; detail: MessageKey }[] = [
  { view: 'chat', label: 'thread.view.chat', detail: 'thread.view.chat.detail' },
  { view: 'all', label: 'thread.view.all', detail: 'thread.view.all.detail' },
  { view: 'results', label: 'thread.view.results', detail: 'thread.view.results.detail' },
];

/**
 * 스레드 머리 한 줄(시안 6판) — 제목 · 상태 · 어디의 스레드인지 · 얼굴 · 상세 · 계획 · ⋯ · ✕.
 * 폭이 줄면 덜 급한 것부터 빠진다: ≤820 채널·글 수와 칩의 이름 → ≤700 「상세」는 메뉴 안으로 → ≤600 얼굴.
 */
export function ThreadHeader({ title, chip, place, under, faces, detail, detailInMenu, plan, menu, onClose }: {
  title: ReactNode;
  chip: { state: ChipState; label: string; hint?: string; /** 이름이 든 말일 때만 — 이름 앞·이름·이름 뒤. */ parts?: readonly [string, string, string] } | null;
  /** 「# 채널 · 답글 n개」. */
  place: string;
  /** 채널 칸이 접혀 어느 채널인지 안 보일 때 제목 아래에 세울 이름. 이때는 `place` 를 되풀이하지 않는다. */
  under?: string | null;
  faces: ReactNode;
  detail: { open: boolean; onToggle: () => void };
  detailInMenu: boolean;
  plan: ReactNode;
  /** 「보이는 글」·「상세」 뒤에 오는 항목들. */
  menu: readonly MenuItem[];
  onClose: () => void;
}) {
  const t = useT();
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const view = useLaneView(meId);
  const items: MenuItem[] = [
    {
      label: t('thread.view.title'),
      heading: true,
      onSelect: () => {},
      options: VIEWS.map((v) => ({
        label: t(v.label), detail: t(v.detail), checked: view === v.view, onSelect: () => setLaneView(meId, v.view),
      })),
    },
    ...(detailInMenu
      ? [{ label: t('thread.detail.title'), detail: t('thread.detail.menuHint'), separatorBefore: true, onSelect: detail.onToggle }]
      : []),
    ...menu,
  ];
  return (
    <header data-testid="thread-header" className="flex h-[52px] shrink-0 items-center gap-2.5 border-b border-border pl-5 pr-3.5 @max-[470px]:gap-1.5 @max-[470px]:pl-3">
      {under ? (
        <div className="flex min-w-[64px] shrink-[99999] flex-col has-[[data-testid=thread-title-edit]]:flex-1">
          {title}
          <span data-testid="thread-under" title={under} className="truncate text-meta text-fg-muted">{under}</span>
        </div>
      ) : title}
      {chip && (
        // 이름이 든 칩(`parts`)은 길어질 수 있다 — 줄의 1/4 을 넘으면 이름이 말줄임한다. 제목이 알아볼 만큼 남고 ✕ 를 밀어내지 않는다.
        // 온전한 이름은 도움말에 남는다. 짧은 칩은 줄지 않는다 — 줄이면 글자가 사라지고 표식만 남는다.
        <span className={`flex ${chip.parts ? 'min-w-32 max-w-1/4' : 'max-w-1/2 shrink-0'}`}><StateChip state={chip.state} label={chip.label} parts={chip.parts} hint={chip.hint} testId="thread-state" /></span>
      )}
      {/* 다 들어가지 않으면 잘린 채 두지 않고 통째로 숨긴다 — 폭이 0 인 첫 조각 뒤에서 둘째 줄로 밀려 상자 밖으로 나간다. */}
      {!under && <span className="flex h-5 min-w-0 flex-1 flex-wrap overflow-hidden text-sub text-fg-muted @max-[820px]:hidden">
        <span aria-hidden="true" className="h-5 w-px" />
        <span data-testid="thread-place" className="h-5 whitespace-nowrap leading-5">{place}</span>
      </span>}
      <div className="ml-auto flex shrink-0 items-center gap-1">
        <span className="mr-1 flex @max-[600px]:hidden">{faces}</span>
        {!detailInMenu && (
          <ActionButton variant="quiet" size="sm" data-testid="thread-detail-toggle" aria-expanded={detail.open} onClick={detail.onToggle}>
            {t('thread.detail.title')}
            <span aria-hidden="true">{detail.open ? '⌃' : '⌄'}</span>
          </ActionButton>
        )}
        {plan}
        <div className="relative">
          <Menu
            placement="bottom"
            className="right-0 w-[272px]"
            items={items}
            renderTrigger={({ ref, onContextMenu: _none, ...props }) => (
              <IconButton {...props} ref={ref} label={t('thread.menu')} data-testid="thread-menu"><MoreGlyph /></IconButton>
            )}
          />
        </div>
        <IconButton label={t('thread.close')} data-testid="thread-close" onClick={onClose}><CrossGlyph size={16} width={1.75} /></IconButton>
      </div>
    </header>
  );
}

/**
 * 「확인할 것」 줄 — 사람이 볼 예외가 있을 때만 선다. 잘 도는 스레드에는 이 줄이 없다.
 * 종류는 색이 아니라 모양과 낱말로 가른다(점·자물쇠·✕·물음표, 막힘과 모름은 점선).
 */
export function ThreadExceptions({ value, stale, planUndisposed, onGo, onDetail, onPlan, onBlocked }: {
  value: HeadExceptions;
  /** 하네스가 바뀌어 듣지 않는 모델 지정 수 — 「상세」에서 다시 고른다. */
  stale: number;
  planUndisposed: number;
  onGo?: () => void;
  onDetail: () => void;
  onPlan: () => void;
  /** 막힌 것이 계획 단계뿐일 때 「막힘 N」이 하는 일. 없으면 누를 수 없는 표지다. */
  onBlocked?: () => void;
}) {
  const t = useT();
  if (!value.asks && !value.permissions && !value.blocked && !value.unknown && !stale && !planUndisposed) return null;
  const box = 'inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap';
  return (
    <div data-testid="thread-exceptions" className="flex flex-wrap items-center gap-x-4 gap-y-1 border-b border-border bg-surface-sunken px-5 py-1.5 text-sub">
      <span className="shrink-0 font-semibold text-fg-muted">{t('thread.check.title')}</span>
      {value.asks > 0 && (
        <span data-testid="thread-check-asks" data-count={value.asks} className={`${box} font-semibold text-state-turn`}>
          <DotGlyph />{t('thread.check.asks', { n: value.asks })}
        </span>
      )}
      {value.permissions > 0 && (
        <span data-testid="thread-check-permissions" data-count={value.permissions} className={`${box} font-semibold text-state-active`}>
          <LockGlyph />{t('thread.check.permissions', { n: value.permissions })}
        </span>
      )}
      {value.blocked > 0 && onBlocked && (
        <button type="button" data-testid="thread-check-blocked" data-count={value.blocked} title={t('plan.button.open')} onClick={onBlocked}
          className={`${box} rounded-row border border-dashed border-danger px-1.5 font-semibold text-danger hover:underline`}>
          <CrossGlyph />{t('thread.check.blocked', { n: value.blocked })}<span aria-hidden="true">›</span>
        </button>
      )}
      {value.blocked > 0 && !onBlocked && (
        <span data-testid="thread-check-blocked" data-count={value.blocked} className={`${box} rounded-row border border-dashed border-danger px-1.5 font-semibold text-danger`}>
          <CrossGlyph />{t('thread.check.blocked', { n: value.blocked })}
        </span>
      )}
      {value.unknown && (
        <span data-testid="thread-check-unknown" className={`${box} rounded-row border border-dashed border-border-strong px-1.5 text-fg-muted`}>
          <QuestionGlyph />{t('thread.chip.unknown')}
        </span>
      )}
      {stale > 0 && (
        <button type="button" data-testid="thread-check-stale" className={`${box} rounded-row text-warning hover:underline`} onClick={onDetail}>
          <WarnGlyph size={14} />{t('thread.check.stale', { n: stale })}
        </button>
      )}
      {planUndisposed > 0 && (
        <button type="button" data-testid="thread-check-plan" className={`${box} rounded-row text-warning hover:underline`} onClick={onPlan}>
          <WarnGlyph size={14} />{t('thread.check.plan', { n: planUndisposed })}
        </button>
      )}
      {onGo && (
        <button type="button" data-testid="thread-check-go" className="ml-auto shrink-0 rounded-row text-link hover:underline" onClick={onGo}>
          {t('thread.check.go')} <span aria-hidden="true">↓</span>
        </button>
      )}
    </div>
  );
}
