import { createContext, useContext, useState, type KeyboardEvent } from 'react';
import type { A2uiComponent } from '@harkroom/shared/a2ui';
import { useT } from '../i18n/useT';
import { selectAccountNames } from '../lib/accountNames';
import { checkedAtLabel, entryOf, readUiState, type UiCheckEntry, type UiCheckEvent } from '../lib/uiChecklist';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';

/**
 * 에이전트 그림 Checklist(카탈로그 v5) — 항목 줄 전체가 체크 칸이다(role="checkbox", Space·Enter).
 *
 * - 메시지에 `uiState` 칸이 없으면 읽기 전용(칸 비활성, 조용한 안내 한 줄). 있으면(빈 객체라도) 누를 수 있다.
 * - 누르면 바로 바꿔 보이고(낙관), 서버가 거절하면 되돌린 뒤 까닭을 한 줄로 말한다. 404 는 서버가 이 기능을
 *   모른다는 뜻이라 그 뒤로 이 체크리스트를 읽기 전용으로 둔다.
 * - 체크한 사람은 계정 디렉터리에서 이름으로 바꾼다. 모르는 id 는 날 id 대신 「알 수 없는 사용자」.
 */

export interface ChecklistDeps {
  uiCheck(messageId: string, body: { componentId: string; itemId: string; checked: boolean }): Promise<Omit<UiCheckEvent, 'messageId'>>;
  /** 성공한 체크를 스토어(같은 글의 다른 자리)에도 얹는다. */
  apply(ev: UiCheckEvent): void;
}

export function defaultChecklistDeps(): ChecklistDeps {
  return {
    uiCheck: (id, body) => getController().api.uiCheck(id, body),
    apply: (ev) => useActiveStore.getState().applyUiCheck(ev),
  };
}

/** A2uiPicture 가 라이브러리 surface 너머로 글을 건네는 자리. */
export const ChecklistHost = createContext<{ message: object | null; deps?: ChecklistDeps }>({ message: null });

interface Item {
  id: string;
  label: string;
}

function itemsOf(node: A2uiComponent): Item[] {
  const raw = (node as unknown as { items?: unknown }).items;
  if (!Array.isArray(raw)) return [];
  const out: Item[] = [];
  for (const it of raw) {
    if (it && typeof it === 'object' && typeof (it as Item).id === 'string' && typeof (it as Item).label === 'string') {
      out.push({ id: (it as Item).id, label: (it as Item).label });
    }
  }
  return out;
}

type Local = UiCheckEntry & { pending: boolean };
type Problem = 'forbidden' | 'rateLimited' | 'failed';

function statusOf(e: unknown): number | null {
  const s = e && typeof e === 'object' ? (e as { status?: unknown }).status : undefined;
  return typeof s === 'number' ? s : null;
}

export function A2uiChecklist({ node, message, deps }: { node: A2uiComponent; message?: object | null; deps?: ChecklistDeps }) {
  const host = useContext(ChecklistHost);
  const msg = message ?? host.message;
  const d = deps ?? host.deps;
  const t = useT();
  const names = useActiveStore(selectAccountNames);
  const meId = useActiveStore((s) => s.me?.id ?? '');
  const [local, setLocal] = useState<Record<string, Local>>({});
  const [gone, setGone] = useState(false);
  const [problem, setProblem] = useState<Problem | null>(null);

  const serverState = readUiState(msg);
  const messageId = msg && typeof (msg as { id?: unknown }).id === 'string' ? (msg as { id: string }).id : '';
  const readOnly = serverState === undefined || gone || !messageId;
  const items = itemsOf(node);
  const title = typeof (node as unknown as { title?: unknown }).title === 'string' ? (node as unknown as { title: string }).title : '';

  /** 보이는 값: 기다리는 낙관 값이 먼저, 그다음 서버 값과 확인된 로컬 값 중 새것. */
  const effective = (itemId: string): (UiCheckEntry & { pending?: boolean }) | undefined => {
    const srv = entryOf(serverState, node.id, itemId);
    const loc = Object.hasOwn(local, itemId) ? local[itemId] : undefined;
    if (!loc) return srv;
    if (loc.pending || !srv) return loc;
    return Date.parse(srv.updatedAt) >= Date.parse(loc.updatedAt) ? srv : loc;
  };

  const nameOf = (id: string): string => {
    const a = id && Object.hasOwn(names, id) ? names[id] : undefined;
    return a?.displayName || a?.handle || t('checklist.unknownActor');
  };

  const toggle = (itemId: string) => {
    if (readOnly) return;
    const cur = effective(itemId);
    if (cur?.pending) return;
    const before = Object.hasOwn(local, itemId) ? local[itemId] : undefined;
    const checked = !cur?.checked;
    setProblem(null);
    setLocal((m) => ({ ...m, [itemId]: { checked, actorId: meId, updatedAt: new Date().toISOString(), pending: true } }));
    const run = d ?? defaultChecklistDeps();
    run.uiCheck(messageId, { componentId: node.id, itemId, checked }).then(
      (r) => {
        const ev: UiCheckEvent = {
          messageId, componentId: node.id, itemId,
          checked: typeof r?.checked === 'boolean' ? r.checked : checked,
          actorId: typeof r?.actorId === 'string' ? r.actorId : meId,
          updatedAt: typeof r?.updatedAt === 'string' ? r.updatedAt : new Date().toISOString(),
        };
        setLocal((m) => ({ ...m, [itemId]: { checked: ev.checked, actorId: ev.actorId, updatedAt: ev.updatedAt, pending: false } }));
        try { run.apply(ev); } catch { /* 스토어에 그 글이 없으면 이 자리의 값만으로 충분하다 */ }
      },
      (e: unknown) => {
        // 되돌린다 — 누르기 전의 로컬 값(없으면 서버 값)으로.
        setLocal((m) => {
          const { [itemId]: _drop, ...rest } = m;
          return before ? { ...rest, [itemId]: before } : rest;
        });
        const s = statusOf(e);
        if (s === 404) { setGone(true); return; }
        setProblem(s === 403 ? 'forbidden' : s === 429 ? 'rateLimited' : 'failed');
      },
    );
  };

  const onKey = (e: KeyboardEvent, itemId: string) => {
    if (e.key === ' ' || e.key === 'Enter') {
      e.preventDefault();
      toggle(itemId);
    }
  };

  const done = items.filter((it) => effective(it.id)?.checked).length;
  const total = items.length;
  const allDone = total > 0 && done === total;
  const yesterday = (time: string) => t('checklist.yesterday', { time });

  return (
    <div data-a2ui="Checklist" data-readonly={readOnly ? 'true' : undefined} className="min-w-0">
      <div className="mb-1.5 flex items-baseline gap-2">
        {title && <span className="min-w-0 flex-1 font-[650] text-fg [overflow-wrap:anywhere]">{title}</span>}
        <span
          data-testid="checklist-progress"
          aria-label={t('checklist.progressLabel', { done, total })}
          className={`ml-auto flex-none text-meta tabular-nums ${allDone ? 'font-semibold text-accent' : 'text-fg-muted'}`}
        >
          {allDone ? `${t('checklist.allDone')} · ` : ''}
          {done}/{total}
        </span>
      </div>
      <div aria-hidden="true" className="mb-2 h-[3px] w-full overflow-hidden rounded-full bg-surface-sunken">
        <div
          data-testid="checklist-bar"
          className="h-full rounded-full bg-accent transition-[width] duration-200"
          style={{ width: total > 0 ? `${(done / total) * 100}%` : '0%' }}
        />
      </div>
      <ul className="m-0 flex list-none flex-col gap-0.5 p-0" aria-label={title || undefined}>
        {items.map((it) => {
          const e = effective(it.id);
          const checked = !!e?.checked;
          const pending = !!e?.pending;
          const when = checked && e && !pending ? checkedAtLabel(e.updatedAt, yesterday) : '';
          return (
            <li key={it.id}>
              <div
                role="checkbox"
                aria-checked={checked}
                aria-disabled={readOnly || undefined}
                aria-busy={pending || undefined}
                tabIndex={readOnly ? -1 : 0}
                data-testid={`checklist-item-${it.id}`}
                data-pending={pending ? 'true' : undefined}
                onClick={() => toggle(it.id)}
                onKeyDown={(ev) => onKey(ev, it.id)}
                className={`flex items-start gap-2 rounded-[6px] px-1.5 py-1 outline-none focus-visible:ring-2 focus-visible:ring-accent ${readOnly ? 'cursor-default' : 'cursor-pointer hover:bg-surface-hover'}`}
              >
                <span
                  aria-hidden="true"
                  className={`mt-[3px] flex h-4 w-4 flex-none items-center justify-center rounded-[4px] border-[1.5px] text-meta leading-none ${checked ? 'border-accent bg-accent text-fg-on-strong' : 'border-border-strong'} ${readOnly ? 'opacity-60' : ''} ${pending ? 'animate-pulse' : ''}`}
                >
                  {checked ? '✓' : ''}
                </span>
                <span className="min-w-0 flex-1">
                  <span className={`block whitespace-pre-wrap [overflow-wrap:anywhere] ${checked ? 'text-fg-muted' : 'text-fg'}`}>{it.label}</span>
                  {pending ? (
                    <span data-testid="checklist-saving" className="block text-meta text-fg-muted">{t('checklist.saving')}</span>
                  ) : checked && e ? (
                    <span data-testid={`checklist-meta-${it.id}`} className="block text-meta text-fg-muted">
                      {[nameOf(e.actorId), when].filter(Boolean).join(' · ')}
                    </span>
                  ) : null}
                </span>
              </div>
            </li>
          );
        })}
      </ul>
      {readOnly && (
        <p data-testid="checklist-readonly" className="mt-1.5 text-meta text-fg-muted">{t('checklist.readOnly')}</p>
      )}
      {!readOnly && problem && (
        <p role="status" data-testid="checklist-problem" className="mt-1.5 text-meta text-fg-muted">ⓘ {t(`checklist.${problem}`)}</p>
      )}
    </div>
  );
}
