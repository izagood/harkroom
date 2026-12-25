import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import type { SavedMessageRow } from '@harkroom/shared';
import { useActiveStore, useCommunityRegistry } from './communities';
import { getController } from './controller';
import { useT } from '../i18n/useT';
import { errorText } from '../lib/errorText';

/**
 * 저장한 글 목록의 상태(#219). **두 칸이 함께 본다** — 사이드바의 목록(`SavedMessages`)과 본문의
 * 읽기 칸(`SavedReader`). 한쪽에서 끝냄으로 옮기거나 저장을 풀면 다른 쪽도 같은 렌더에 바뀐다.
 *
 * 목록은 스토어가 아니라 여기 산다: 탭 하나의 행만 들고 있어서 전역에 두면 다른 화면이 그것을
 * 「저장한 것 전부」로 읽는다(`AppState.savedIds` 주석).
 */
export type SavedTab = 'open' | 'done';
type LoadState = { kind: 'loading' } | { kind: 'ready' } | { kind: 'error'; message: string };
/** 되돌려진 옮기기. `to` 는 가려던 탭이다. */
export interface MoveFailure { to: SavedTab; reason: string }

export interface SavedList {
  entries: SavedMessageRow[];
  load: LoadState;
  tab: SavedTab;
  setTab: (tab: SavedTab) => void;
  retry: () => void;
  /** 탭마다의 수. 요약을 아직 못 받았으면 `null` — 모르는 수를 0 으로 적지 않는다. */
  counts: Record<SavedTab, number> | null;
  /** 저장한 글이 하나도 없다고 **확인됐나** — 탭 대신 모으는 법을 보인다. 칸을 연 뒤 줄이 한 번이라도 섰으면 아니다. */
  nothing: boolean;
  /** 읽기 칸에 선 글. 고른 것이 목록에서 빠지면 그 자리의 다음 글이 선다. */
  selected: SavedMessageRow | null;
  select: (messageId: string) => void;
  toggle: (row: SavedMessageRow) => void;
  failures: Readonly<Record<string, MoveFailure>>;
  /** 저장 풀기. 실패하면 까닭을 던진다 — 누른 자리(읽기 칸)가 보인다. */
  unsave: (row: SavedMessageRow) => Promise<void>;
}

const Ctx = createContext<SavedList | null>(null);

export function useSavedList(): SavedList {
  const v = useContext(Ctx);
  if (!v) throw new Error('useSavedList outside SavedListProvider');
  return v;
}

/**
 * 서버에 보내 놓고 아직 답을 못 받은 옮기기 하나. 행은 이미 화면에서 옮겨져 있다.
 * `community` 는 누른 때의 활성 커뮤니티다 — 커뮤니티를 바꿔도 이 표가 살아남으므로, 다른
 * 커뮤니티의 목록에 끼우지 않으려고 적어 둔다.
 */
interface PendingMove { row: SavedMessageRow; to: SavedTab; community: string }

/**
 * 서버에서 받은 한 탭의 목록에 아직 끝나지 않은 옮기기를 겹친다. 목록을 받는 사이에 서버가
 * 그 옮기기를 반영했는지 모르므로, 떠나는 행은 빼고 들어오는 행은 없을 때만 맨 앞에 끼운다.
 */
function overlayPending(rows: SavedMessageRow[], tab: SavedTab, community: string, pending: ReadonlyMap<string, PendingMove>): SavedMessageRow[] {
  if (pending.size === 0) return rows;
  const out = rows.filter((r) => { const p = pending.get(r.messageId); return !p || p.community !== community || p.to === tab; });
  for (const p of pending.values()) {
    if (p.community === community && p.to === tab && !out.some((r) => r.messageId === p.row.messageId)) out.unshift({ ...p.row, state: tab });
  }
  return out;
}

const NO_FAILURES: Readonly<Record<string, MoveFailure>> = {};

export function SavedListProvider({ active, children }: {
  /** 저장 칸이 열려 있나. 닫힌 동안에는 아무것도 받지 않고, 다시 열면 처음(「할 일」)부터다. */
  active: boolean;
  children: ReactNode;
}) {
  const t = useT();
  const community = useCommunityRegistry((r) => r.activeId);
  const savedChange = useActiveStore((s) => s.savedChange);
  const savedIds = useActiveStore((s) => s.savedIds);
  const savedCount = useActiveStore((s) => s.savedCount);
  const goneIds = useActiveStore((s) => s.goneMessageIds);
  const savedEdit = useActiveStore((s) => s.savedEdit);
  const connected = useActiveStore((s) => s.connected);
  const channels = useActiveStore((s) => s.channels);
  const dms = useActiveStore((s) => s.dms);

  const [entries, setEntries] = useState<SavedMessageRow[]>([]);
  const [load, setLoad] = useState<LoadState>({ kind: 'loading' });
  const [tab, setTab] = useState<SavedTab>('open');
  const [chosen, setChosen] = useState<{ id: string; index: number } | null>(null);
  const [failures, setFailures] = useState(NO_FAILURES);
  const [summaryKnown, setSummaryKnown] = useState(false);
  const [hadRows, setHadRows] = useState(false);
  // [다시 시도] 만 당긴다. 옮기기는 그 행만 움직인다 — 누를 때마다 목록이 깜빡이지 않게.
  const [reloadSeq, setReloadSeq] = useState(0);

  // 답을 기다리는 옮기기. 탭을 바꿔 목록을 새로 받아도 이 표를 겹치므로, 서버가 아직 반영하기
  // 전이라도 옮긴 행이 되살아나거나 사라지지 않는다.
  const pendingRef = useRef(new Map<string, PendingMove>());
  // 답이 왔어도(성공) 그 전에 떠난 목록 읽기는 옛 목록을 가져온다 — 끝난 옮기기는 날아가는
  // 읽기가 다 끝날 때까지 `pendingRef` 에 두고 여기 적어 둔다.
  const settledRef = useRef(new Set<string>());
  const readsInFlightRef = useRef(0);
  // 가장 마지막에 떠난 읽기의 답만 쓴다 — 늦게 돌아온 옛 답(지워지기 전의 본문일 수 있다)이 새 답을 덮지 않는다.
  const fetchSeqRef = useRef(0);
  // 비동기 답이 돌아왔을 때의 지금 값.
  const now = useRef({ tab, community, active, entries, loading: true });
  now.current = { tab, community, active, entries, loading: load.kind === 'loading' };

  /** 지금 탭을 받는다. 조용히 받을 때(`quiet`) 실패하면 있던 목록을 둔다. */
  const fetchList = useCallback((quiet: boolean) => {
    const mySeq = ++fetchSeqRef.current;
    const { tab: shown, community: mine } = now.current;
    readsInFlightRef.current += 1;
    const settle = (): void => {
      readsInFlightRef.current -= 1;
      if (readsInFlightRef.current > 0) return;
      for (const id of settledRef.current) pendingRef.current.delete(id);
      settledRef.current.clear();
    };
    getController().loadSavedMessages(shown).then(
      (rows) => {
        if (mySeq === fetchSeqRef.current) {
          // 받는 사이에 지워진 글은 옛 본문을 달고 올 수 있다 — 이미 아는 삭제를 한 번 더 겹친다.
          const gone = new Set(useActiveStore.getState().goneMessageIds);
          const fresh = rows.map((r) => (gone.has(r.messageId) && !r.deleted ? { ...r, deleted: true, message: null } : r));
          setEntries(overlayPending(fresh, shown, mine, pendingRef.current));
          setLoad({ kind: 'ready' });
        }
        // 겹치기를 **마친 뒤에** 걷는다 — 먼저 걷으면 이 (옛) 목록이 옮긴 행을 되살린다.
        settle();
      },
      (err: unknown) => {
        settle();
        if (mySeq !== fetchSeqRef.current) return;
        const failed: LoadState = { kind: 'error', message: errorText(err, t) };
        // 조용한 읽기가 첫 읽기를 밀어냈으면 화면은 아직 「불러오는 중」이다 — 거기서 멈추지 않게 한다.
        setLoad((l) => (quiet && l.kind !== 'loading' ? l : failed));
      },
    );
    // `t` 는 언어가 바뀔 때만 바뀐다.
  }, [t]);
  const fetchRef = useRef(fetchList);
  fetchRef.current = fetchList;

  // 칸을 열 때·탭·커뮤니티가 바뀔 때 새로 받는다. 앞 목록의 행을 읽기 칸에 남기지 않는다.
  useEffect(() => {
    void reloadSeq;
    fetchSeqRef.current += 1;
    setEntries([]);
    setChosen(null);
    setLoad({ kind: 'loading' });
    if (active) fetchRef.current(false);
  }, [active, tab, community, reloadSeq]);

  useEffect(() => {
    setFailures(NO_FAILURES);
    setHadRows(false);
    if (!active) { setTab('open'); return; }
    let alive = true;
    setSummaryKnown(false);
    // 실패하면 수를 안 적을 뿐이다 — 목록의 실패는 따로 보인다.
    getController().loadSavedSummary().then(() => { if (alive) setSummaryKnown(true); }, () => undefined);
    return () => { alive = false; };
  }, [active, community]);

  /** 화면의 행과 옮기는 중인 행(실패하면 되돌아온다)을 함께 고친다. */
  const patchRows = useCallback((fix: (row: SavedMessageRow) => SavedMessageRow) => {
    setEntries((rows) => rows.map(fix));
    for (const [id, p] of pendingRef.current) pendingRef.current.set(id, { ...p, row: fix(p.row) });
  }, []);
  /** 들고 있거나 받는 중이면 다시 받는다 — 받는 중이던 옛 읽기의 답은 버려진다. */
  const refreshIf = useCallback((mine: (row: SavedMessageRow) => boolean) => {
    if (now.current.active && (now.current.loading || now.current.entries.some(mine))) fetchRef.current(true);
  }, []);

  // 저장 상태가 바뀌었다(툴바, 다른 기기, 서버 이벤트). 아는 만큼 바로 고치고 뒤에서 조용히 다시 받는다.
  const seenChange = useRef({ community, change: savedChange });
  useEffect(() => {
    // 칸을 열 때 이미 있던 변경과, 커뮤니티를 바꿔 다른 스토어의 값이 보이는 것은 변경이 아니다.
    const seen = seenChange.current;
    seenChange.current = { community, change: savedChange };
    if (!active || seen.community !== community || savedChange === null || savedChange === seen.change) return;
    const { messageId, state, row } = savedChange;
    const shown = now.current.tab;
    // 내가 방금 옮긴 것은 이미 옮겨 두었다.
    if (!pendingRef.current.has(messageId)) {
      setEntries((rows) => {
        if (state !== shown) return rows.filter((r) => r.messageId !== messageId);
        if (rows.some((r) => r.messageId === messageId)) return rows.map((r) => (r.messageId === messageId ? { ...r, state } : r));
        return row ? [row, ...rows] : rows;
      });
      if (state === shown && row) setLoad((l) => (l.kind === 'loading' ? l : { kind: 'ready' }));
    }
    fetchRef.current(true);
  }, [active, savedChange, community]);

  // 글이 지워졌다 — 서버 답을 기다리지 않고 본문을 치운다. 그리기 **전에** 치운다(layout effect).
  useLayoutEffect(() => {
    if (goneIds.length === 0) return;
    const gone = new Set(goneIds);
    patchRows((r) => (gone.has(r.messageId) && !r.deleted ? { ...r, deleted: true, message: null } : r));
    refreshIf((r) => gone.has(r.messageId) && !r.deleted);
  }, [goneIds, patchRows, refreshIf]);

  // 볼 수 있는 채널이 바뀌었다. 빠진 채널의 글은 바로 치우고, 다시 들어온 채널의 글은 새로 받는다.
  const seenChannels = useRef<{ community: string; ids: Set<string> } | null>(null);
  useLayoutEffect(() => {
    const ids = new Set([...channels, ...dms].map((c) => c.id));
    const seen = seenChannels.current;
    seenChannels.current = { community, ids };
    if (!seen || seen.community !== community) return;
    const lost = (r: SavedMessageRow): boolean => seen.ids.has(r.channelId) && !ids.has(r.channelId);
    patchRows((r) => (r.message !== null && lost(r) ? { ...r, message: null } : r));
    if ([...seen.ids].some((id) => !ids.has(id)) || [...ids].some((id) => !seen.ids.has(id))) {
      refreshIf((r) => lost(r) || (r.message === null && !r.deleted && ids.has(r.channelId) && !seen.ids.has(r.channelId)));
    }
  }, [channels, dms, community, patchRows, refreshIf]);

  // 저장해 둔 글이 고쳐졌다.
  useEffect(() => {
    if (!savedEdit) return;
    patchRows((r) => (r.messageId === savedEdit.id && r.message !== null ? { ...r, message: savedEdit } : r));
    // 받는 중인 답에는 고치기 전의 본문이 실려 올 수 있다 — 그 답을 버리고 다시 받는다.
    if (now.current.active && readsInFlightRef.current > 0) fetchRef.current(true);
  }, [savedEdit, patchRows]);

  // 끊긴 사이에 지워지거나 못 보게 된 것은 이벤트로 오지 않는다 — 다시 이어지면 새로 받는다.
  const wasConnected = useRef(connected);
  useEffect(() => {
    const back = connected && !wasConnected.current;
    wasConnected.current = connected;
    if (back && now.current.active) fetchRef.current(true);
  }, [connected]);

  // 고른 글이 정해지지 않았거나 목록에서 빠졌으면 같은 자리의 글로 옮겨 **붙여 둔다** — 붙이지 않으면
  // 위에 새 줄이 끼일 때마다 읽던 글이 바뀐다.
  const found = chosen === null ? -1 : entries.findIndex((r) => r.messageId === chosen.id);
  const at = found >= 0 ? found : Math.min(chosen?.index ?? 0, entries.length - 1);
  const selected = entries[at] ?? null;
  const selectedId = selected?.messageId ?? null;
  useEffect(() => {
    if (selectedId !== null) setChosen((c) => (c?.id === selectedId && c.index === at ? c : { id: selectedId, index: at }));
  }, [selectedId, at]);

  useEffect(() => { if (entries.length > 0) setHadRows(true); }, [entries]);

  const select = useCallback((messageId: string) => {
    setChosen({ id: messageId, index: Math.max(0, now.current.entries.findIndex((r) => r.messageId === messageId)) });
  }, []);

  /** 그 행만 이 탭에서 빼고 요청은 뒤에서 보낸다. 실패하면 그 행만 되돌리고 줄 안에서 알린다. */
  const toggle = useCallback((row: SavedMessageRow) => {
    const id = row.messageId;
    if (pendingRef.current.has(id)) return;
    const from = row.state;
    const to: SavedTab = from === 'open' ? 'done' : 'open';
    const index = now.current.entries.findIndex((r) => r.messageId === id);
    const mine = now.current.community;
    pendingRef.current.set(id, { row, to, community: mine });
    setFailures(({ [id]: _done, ...rest }) => rest);
    setEntries((rows) => rows.filter((r) => r.messageId !== id));
    getController().updateSavedMessageState(id, to).then(
      () => {
        if (readsInFlightRef.current === 0) pendingRef.current.delete(id);
        else settledRef.current.add(id);
      },
      (err: unknown) => {
        // 기다리는 사이 지워졌을 수 있다 — 누른 때의 행이 아니라 표의 행을 되돌린다.
        const back = pendingRef.current.get(id)?.row ?? row;
        pendingRef.current.delete(id);
        settledRef.current.delete(id);
        const reason = errorText(err, t);
        const seen = now.current;
        if (seen.active && seen.community === mine) setFailures((f) => ({ ...f, [id]: { to, reason } }));
        if (!seen.active || seen.community !== mine || seen.tab !== from) {
          // 되돌아온 줄이 지금 안 보인다 — 알림으로 말한다.
          useActiveStore.getState().pushNotice(t('saved.moveFailed', { reason }));
          if (seen.active && seen.community === mine) setEntries((rows) => rows.filter((r) => r.messageId !== id));
          return;
        }
        setEntries((rows) => {
          const rest = rows.filter((r) => r.messageId !== id);
          const pos = index < 0 ? 0 : Math.min(index, rest.length);
          return [...rest.slice(0, pos), back, ...rest.slice(pos)];
        });
      },
    );
  }, [t]);

  const unsave = useCallback((row: SavedMessageRow) => getController().unsaveMessage(row.messageId), []);
  const retry = useCallback(() => setReloadSeq((n) => n + 1), []);

  const value = useMemo<SavedList>(() => ({
    entries, load, tab, setTab, retry, selected, select, toggle, failures, unsave,
    nothing: summaryKnown && load.kind === 'ready' && savedIds.length === 0 && entries.length === 0 && !hadRows,
    counts: summaryKnown || savedIds.length > 0 ? { open: savedCount, done: Math.max(0, savedIds.length - savedCount) } : null,
  }), [entries, load, tab, retry, selected, select, toggle, failures, unsave, summaryKnown, hadRows, savedIds, savedCount]);

  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}
