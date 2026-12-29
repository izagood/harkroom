import { useState, useRef, useEffect, useCallback, useMemo, type ReactNode } from 'react';
import { isStoppedStatus, type AccountView, type ChannelRow, type DmView, type InboxTodayOpenItem, type MessageRow } from '@harkroom/shared';
import { displayBody } from '../lib/mention';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { openWindow, popOutChannel } from '../lib/windowActions';
import { useLocale, useT } from '../i18n/useT';
import type { MessageKey } from '../i18n';
import { stampLabel } from '../lib/day';
import { highlightParts, searchExcerpt } from '../lib/highlight';
import { errorText } from '../lib/errorText';
import { threadTitle, useThreadRoots } from '../lib/agentTurns';
import { useElsewhereOnce } from '../lib/elsewhereStates';
import { overriddenBy } from '../lib/elsewhereWork';
import { effectiveThreadTitle } from '../lib/threadTitle';
import { MY_TURN_GROUPS, refreshMyTurn, useMyTurn } from '../lib/myTurn';
import { recentPlacesStorage, type RecentPlace } from '../lib/prefs';
import { Identity } from './Identity';
import { permitTitleKey } from './MyTurnPermit';
import { SearchGlyph } from './SidebarFind';

/**
 * 찾기 창 하나(대화 쪽 11판). **빈칸이면 빠른 이동, 낱말을 넣으면 찾기**다.
 *
 * - 빈칸: 답을 기다리는 곳 → 최근에 간 곳.
 * - 낱말: 채널 → 사람과 에이전트 → 글. 앞의 둘은 스토어에서 바로, 글은 서버(`/search`)에서 온다.
 *
 * 여는 길이 범위를 정한다: ⌘K·사이드바 줄은 `'all'`, 채널 머리 버튼은 `'channel'`, ⌘F 는 스레드가 열려
 * 있으면 `'thread'` 아니면 `'channel'`. 좁힌 범위에서는 글만 찾는다 — 이름은 그 안에 없다.
 */
export type SearchScope = 'all' | 'channel' | 'thread';

interface Props {
  open: boolean;
  onClose: () => void;
  initialScope?: SearchScope;
  /** 채널 디렉터리(정렬·보관 묶음)로 가는 길. */
  onOpenChannelDirectory: () => void;
}

/** 이름으로 걸린 것은 이만큼만 세운다 — 글 결과가 화면 밖으로 밀리지 않게. */
const NAME_LIMIT = 8;
/** 최근에 간 곳을 보이는 수. */
const RECENT_LIMIT = 6;
const DEBOUNCE_MS = 300;

/** 화살표로 고를 수 있는 한 줄. */
interface Row {
  key: string;
  testId: string;
  icon: ReactNode;
  title: ReactNode;
  /** 제목 옆 작은 글자(글의 채널·시각). */
  meta?: ReactNode;
  detail?: ReactNode;
  open: () => void;
  /** ⌘Enter. 새 창이 없는 것(사람)은 비운다 — 그때는 그냥 연다. */
  openInWindow?: () => void;
}

interface Group { key: string; title: string; rows: Row[]; after?: ReactNode }

const WAITING_KEY = {
  permission: 'search.palette.waitingPermission',
  ask: 'search.palette.waitingAsk',
  blocked: 'search.palette.waitingBlocked',
} as const satisfies Record<(typeof MY_TURN_GROUPS)[number], MessageKey>;

const THREAD_STATE_KEY = {
  received: 'threadStatus.label.received',
  running: 'threadStatus.label.running',
  waiting: 'threadStatus.label.waiting',
  'my-turn': 'threadStatus.label.myTurn',
  stuck: 'threadStatus.label.stuck',
  done: 'threadStatus.label.done',
} as const;

const NO_PLACES: RecentPlace[] = [];
/** 빈 배열 리터럴을 매 렌더 새로 만들지 않는다. */
const NO_TEAMS_FALLBACK: never[] = [];

export function SearchPalette(props: Props) {
  // 닫혀 있으면 안쪽을 아예 세우지 않는다 — 열 때마다 새로 서므로 지난 낱말·범위·결과가 남지 않는다.
  return props.open ? <OpenPalette {...props} /> : null;
}

function OpenPalette({ onClose, initialScope = 'all', onOpenChannelDirectory }: Props) {
  const t = useT();
  const locale = useLocale();
  const [query, setQuery] = useState('');
  const [results, setResults] = useState<MessageRow[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** 결과가 화면에 닿은 마지막 낱말. 지금 낱말과 다르면 아직 「없다」고 말하지 않는다. */
  const [searched, setSearched] = useState<string | null>(null);
  // 여는 순간의 범위만 받는다 — 열려 있는 동안 부모가 바꿔도 사람이 고른 범위를 덮지 않는다(#258).
  const [scope, setScope] = useState<SearchScope>(initialScope);
  const [hasMore, setHasMore] = useState(false);
  const [allChannels, setAllChannels] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const rowRefs = useRef<(HTMLLIElement | null)[]>([]);
  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  /** 마지막으로 보낸 검색의 번호 — 이보다 옛 응답은 버린다. */
  const requestIdRef = useRef(0);

  const me = useActiveStore((s) => s.me);
  const accounts = useActiveStore((s) => s.accounts);
  // 집합·팀 토큰(#845)도 이름으로 되돌린다 — 안 주면 미리보기에 `@알 수 없음` 이 뜬다.
  const groups = useActiveStore((s) => s.groups);
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS_FALLBACK;
  const channels = useActiveStore((s) => s.channels);
  const dms = useActiveStore((s) => s.dms);
  const channelPrefs = useActiveStore((s) => s.channelPrefs);
  const channelMembers = useActiveStore((s) => s.channelMembers);
  const messages = useActiveStore((s) => s.messages);
  const threadPlans = useActiveStore((s) => s.threadPlans);
  const activeChannelId = useActiveStore((s) => s.activeChannelId);
  const activeThreadRootId = useActiveStore((s) => s.threadRootId);

  const q = query.trim();
  const myTurn = useMyTurn(true);
  const [places] = useState<RecentPlace[]>(() => {
    const key = getController().lastChannelScope;
    return key ? recentPlacesStorage.load(key) : NO_PLACES;
  });
  const roots = useThreadRoots(places.map((p) => p.t ?? null));
  const elsewhere = useElsewhereOnce(places.flatMap((p) => (p.t ? [p.c] : [])));

  const dmPeer = useCallback((dm: DmView): AccountView | undefined => {
    const other = dm.memberIds.find((id) => id !== me?.id) ?? me?.id;
    return other ? accounts[other] : undefined;
  }, [accounts, me]);

  /** 대화 이름. 채널은 `#general`, DM 은 상대 이름이다. */
  const placeName = useCallback((channelId: string): string => {
    const channel = channels.find((c) => c.id === channelId);
    if (channel) return channel.name ? `#${channel.name}` : t('search.palette.unnamedChannel');
    const dm = dms.find((d) => d.id === channelId);
    return dm ? nameOf(dmPeer(dm)) ?? 'DM' : t('search.palette.unnamedChannel');
  }, [channels, dms, dmPeer, t]);

  /**
   * 스코프 하나가 **두 인자**로 갈린다. 스레드 스코프에도 채널을 함께 보내는 이유는
   * 서버의 403 판정이 채널 단위이기 때문이다(`/search` 주석).
   */
  const scopeArgs = useCallback((s: SearchScope): { channelId: string | null; threadRootId: string | null } => {
    if (s === 'thread' && activeThreadRootId && activeChannelId) {
      return { channelId: activeChannelId, threadRootId: activeThreadRootId };
    }
    if (s !== 'all' && activeChannelId) return { channelId: activeChannelId, threadRootId: null };
    return { channelId: null, threadRootId: null };
  }, [activeChannelId, activeThreadRootId]);

  /** `offset` 이 0 이면 새 검색(결과를 갈아치운다), 아니면 '더 보기'(뒤에 잇는다). */
  const search = useCallback(async (text: string, s: SearchScope, offset = 0) => {
    if (!text.trim()) return;
    // 가장 최근 요청만 화면에 닿는다. 늦게 온 옛 질의의 응답(또는 시한 초과)이 새 질의의 결과를 덮거나
    // 오류를 띄우면 안 된다.
    const id = ++requestIdRef.current;
    setLoading(true);
    setError(null);
    try {
      const page = await getController().api.search(text, { ...scopeArgs(s), offset });
      if (id !== requestIdRef.current) return;
      setResults((prev) => (offset === 0 ? page.messages : [...prev, ...page.messages]));
      setHasMore(page.hasMore);
      setSearched(text.trim());
    } catch (e) {
      if (id !== requestIdRef.current) return;
      setError(errorText(e, t, t('search.palette.failed')));
      if (offset === 0) { setResults([]); setHasMore(false); }
    } finally {
      if (id === requestIdRef.current) setLoading(false);
    }
  }, [t, scopeArgs]);

  const onType = (value: string): void => {
    setQuery(value);
    setActiveIndex(0);
    if (debounceRef.current) clearTimeout(debounceRef.current);
    if (!value.trim()) {
      // 빈칸으로 돌아왔다 — 오는 중인 답도 버리고 빠른 이동으로 되돌린다.
      requestIdRef.current++;
      setResults([]); setHasMore(false); setError(null); setLoading(false); setSearched(null);
      return;
    }
    debounceRef.current = setTimeout(() => { void search(value, scope); }, DEBOUNCE_MS);
  };

  /** 범위 바꾸기는 디바운스를 건너뛴다 — 타이핑과 달리 한 번의 명시적 동작이다. */
  const chooseScope = (next: SearchScope): void => {
    setScope(next);
    setActiveIndex(0);
    if (debounceRef.current) clearTimeout(debounceRef.current);
    if (q) void search(query, next);
    inputRef.current?.focus();
  };

  useEffect(() => {
    inputRef.current?.focus();
    return () => {
      if (debounceRef.current) clearTimeout(debounceRef.current);
      requestIdRef.current++;
    };
  }, []);

  const goChannel = (id: string): void => { void getController().openChannel(id); };
  // 이동은 `openMessage` 하나에 맡긴다 — 채널 전환·스레드 패널·강조·실패 통지가 전부 그 안에 있다.
  const goMessage = (id: string, prefetched?: MessageRow): void => { void getController().openMessage(id, prefetched); };

  const channelRow = (ch: ChannelRow, tag?: string): Row => ({
    key: `channel:${ch.id}`,
    testId: `search-channel-${ch.id}`,
    icon: <Tile>{ch.visibility === 'private' ? '🔒' : '#'}</Tile>,
    title: ch.name ?? t('search.palette.unnamedChannel'),
    meta: tag,
    detail: ch.topic || undefined,
    open: () => goChannel(ch.id),
    openInWindow: () => { void popOutChannel(ch.id); },
  });

  // ── 빈칸: 빠른 이동 ─────────────────────────────────────────────────────────
  const waitingRows = (items: readonly InboxTodayOpenItem[]): Row[] => {
    const byChannel = new Map<string, InboxTodayOpenItem[]>();
    for (const item of items) byChannel.set(item.channelId, [...(byChannel.get(item.channelId) ?? []), item]);
    return [...byChannel].map(([channelId, list]) => {
      // 급한 종류의 첫 카드로 간다 — 채널만 열면 어느 글이 기다리는지 다시 찾아야 한다.
      const kinds = MY_TURN_GROUPS.filter((kind) => list.some((i) => i.kind === kind));
      const first = list.find((i) => i.kind === kinds[0])!;
      const counts = kinds.map((kind) => t(WAITING_KEY[kind], { count: list.filter((i) => i.kind === kind).length }));
      const dm = dms.find((d) => d.id === channelId);
      return {
        key: `waiting:${channelId}`,
        testId: `search-waiting-${channelId}`,
        icon: dm ? <Face account={dmPeer(dm)} /> : <Tile>#</Tile>,
        title: placeName(channelId).replace(/^#/, ''),
        // 허락은 내부 규칙(`Bash(…)`·`repo:…`) 대신 「누가 무엇을 하려고 한다」로 적는다. 규칙은 카드를 열면 보인다.
        detail: [...counts, first.kind === 'permission'
          ? t(permitTitleKey(first), { who: nameOf(accounts[first.authorId ?? '']) ?? t('myTurn.agentUnknown') })
          : first.question].filter(Boolean).join(' · '),
        open: () => goMessage(first.messageId ?? first.threadRootId),
        openInWindow: () => openWindow({ kind: 'thread', channelId, rootId: first.threadRootId }),
      };
    });
  };

  const recentRows = (): Row[] => places.flatMap((p): Row[] => {
    const channel = channels.find((c) => c.id === p.c);
    const dm = dms.find((d) => d.id === p.c);
    // 볼 수 없게 됐거나 보관한 곳은 세우지 않는다.
    if (!dm && (!channel || channel.archivedAt)) return [];
    if (p.t) {
      const root = roots.get(p.t) ?? messages[p.c]?.find((m) => m.id === p.t);
      // 뿌리 글을 못 받았으면(지워짐·받는 중) 이름을 지어내지 않고 뺀다.
      // 스레드 머리와 같은 순서로 고른다 — 제목을 달아 둔 스레드가 첫 글로 서면 같은 곳인지 못 알아본다.
      const written = messages[p.c]?.find((m) => m.id === p.t)?.threadTitle ?? root?.threadTitle;
      const title = root && effectiveThreadTitle({
        manual: written?.manual, goal: threadPlans[p.t]?.doc.goal, agent: written?.agent, rule: threadTitle(root, accounts, groups, teams),
      })?.text;
      if (!title) return [];
      const own = root.statusReaction?.status;
      // 다른 스레드에 일이 남았으면 「끝남」이라 하지 않는다 — 채널 목록의 칩과 같은 규칙이다.
      const over = own && overriddenBy(own, elsewhere[p.t]);
      const state = over ?? own;
      return [{
        key: `thread:${p.t}`,
        testId: `search-recent-${p.t}`,
        icon: <Tile><ThreadGlyph /></Tile>,
        title,
        detail: [t('search.palette.threadIn', { name: placeName(p.c) }), state && t(!over && isStoppedStatus(root.statusReaction) ? 'threadStatus.label.stopped' : THREAD_STATE_KEY[state])].filter(Boolean).join(' · '),
        open: () => { void getController().openThread(p.t!, { channelId: p.c }); },
        openInWindow: () => openWindow({ kind: 'thread', channelId: p.c, rootId: p.t! }),
      }];
    }
    if (channel) return [{ ...channelRow(channel), testId: `search-recent-${p.c}` }];
    const last = messages[p.c]?.at(-1);
    return [{
      key: `dm:${p.c}`,
      testId: `search-recent-${p.c}`,
      icon: <Face account={dmPeer(dm!)} />,
      title: placeName(p.c),
      detail: ['DM', last && displayBody(last, accounts, groups, teams)].filter(Boolean).join(' · '),
      open: () => goChannel(p.c),
      openInWindow: () => { void popOutChannel(p.c); },
    }];
  }).slice(0, RECENT_LIMIT);

  // ── 낱말: 이름과 글 ─────────────────────────────────────────────────────────
  const lower = q.toLowerCase();
  const named = channels.filter((c) => c.kind === 'standard' && (c.name ?? '').toLowerCase().includes(lower));
  const isPutAway = (c: ChannelRow): boolean => !!c.archivedAt || !!channelPrefs[c.id]?.hiddenAt;
  const tagOf = (c: ChannelRow): string | undefined => {
    if (c.archivedAt) return t('search.palette.tagArchived');
    if (channelPrefs[c.id]?.hiddenAt) return t('search.palette.tagHidden');
    // 멤버 목록은 연 채널만 안다 — 모르는 채널에는 아무 말도 붙이지 않는다.
    const members = channelMembers[c.id];
    return members && me && !members.some((m) => m.accountId === me.id) ? t('search.palette.tagNotJoined') : undefined;
  };
  const people = useMemo(() => Object.values(accounts).filter((a) =>
    a.id !== me?.id && !a.disabled && !a.deleted
    && (a.handle.toLowerCase().includes(lower) || (a.displayName ?? '').toLowerCase().includes(lower)),
  ).slice(0, NAME_LIMIT), [accounts, me, lower]);

  const messageRow = (msg: MessageRow): Row => {
    const author = msg.kind === 'system' ? undefined : accounts[msg.authorId];
    const inThread = !!msg.threadRootId && msg.threadRootId !== msg.id;
    return {
      key: `message:${msg.id}`,
      testId: 'search-result',
      icon: author ? <Face account={author} /> : <Tile>·</Tile>,
      // 시스템 줄은 author 이름 대신 시스템(C안 c4) — 그 사람의 말로 검색 결과에 서지 않게.
      title: msg.kind === 'system' ? t('message.system.author') : nameOf(author) ?? msg.authorId,
      meta: (
        <>
          <span>{placeName(msg.channelId)}</span>
          {inThread && <>{' · '}<span>{t('search.palette.thread')}</span></>}
          {' · '}
          <time dateTime={msg.createdAt} data-testid="search-result-time">{stampLabel(msg.createdAt, locale)}</time>
        </>
      ),
      // 본문은 `displayBody` 를 지난다 — 이 줄도 `MessageBody` 를 지나지 않아 `<@id>` 를 스스로 풀어야 한다.
      detail: <Highlighted text={searchExcerpt(displayBody(msg, accounts, groups, teams), query)} query={query} />,
      open: () => goMessage(msg.id, msg),
      // 답글이면 그 스레드 창, 채널 글이면 그 채널 창(판 3 C1).
      openInWindow: () => {
        if (msg.threadRootId) openWindow({ kind: 'thread', channelId: msg.channelId, rootId: msg.threadRootId });
        else void popOutChannel(msg.channelId);
      },
    };
  };

  const directoryButton = (
    <LinkButton testId="search-channel-directory" onClick={() => { onClose(); onOpenChannelDirectory(); }}>
      {t('search.palette.directory')}
    </LinkButton>
  );

  const sections: Group[] = [];
  const quick = !q && scope === 'all';
  if (quick) {
    const waiting = myTurn.kind === 'known' ? waitingRows(myTurn.open.items) : [];
    if (waiting.length) sections.push({ key: 'waiting', title: `${t('search.palette.waiting')} ${waiting.length}`, rows: waiting });
    const recent = recentRows();
    if (recent.length) sections.push({ key: 'recent', title: `${t('search.palette.recent')} ${recent.length}`, rows: recent });
  } else if (q) {
    if (scope === 'all') {
      // 보관하거나 숨긴 채널만 맞으면 접어 둘 것이 없다 — 접으면 찾은 것이 있는데 「없다」고 말하게 된다.
      const onlyPutAway = named.length > 0 && named.every(isPutAway);
      const expanded = allChannels || onlyPutAway;
      const shown = named.filter((c) => expanded || !isPutAway(c));
      const rows = (expanded ? shown : shown.slice(0, NAME_LIMIT)).map((c) => channelRow(c, tagOf(c)));
      if (named.length) {
        sections.push({
          key: 'channels', title: t('search.palette.channels'), rows,
          after: (
            <div className="flex flex-wrap items-center">
              {!onlyPutAway && (
                <LinkButton testId="search-all-channels" pressed={allChannels} onClick={() => { setAllChannels((v) => !v); setActiveIndex(0); }}>
                  {allChannels ? t('search.palette.myChannels') : t('search.palette.allChannels')}
                </LinkButton>
              )}
              {expanded && directoryButton}
            </div>
          ),
        });
      }
      if (people.length) {
        sections.push({
          key: 'people', title: t('search.palette.people'),
          rows: people.map((a) => ({
            key: `account:${a.id}`,
            testId: `search-account-${a.id}`,
            icon: <Face account={a} />,
            title: nameOf(a),
            detail: `${t(a.kind === 'agent' ? 'sidebar.members.kindAgent' : 'sidebar.members.kindHuman')} · @${a.handle}`,
            open: () => { void getController().startDm(a.id); },
          })),
        });
      }
    }
    if (results.length) {
      sections.push({
        key: 'messages', title: t('search.palette.messages'), rows: results.map(messageRow),
        // 잘렸다는 것을 말하지 않으면 사람은 "없다"로 읽는다.
        after: hasMore && !loading && (
          <LinkButton testId="search-more" onClick={() => void search(query, scope, results.length)}>{t('search.palette.more')}</LinkButton>
        ),
      });
    }
  }

  const rows = sections.flatMap((s) => s.rows);
  const active = Math.min(activeIndex, rows.length - 1);
  const pick = (row: Row, inWindow: boolean): void => {
    if (inWindow && row.openInWindow) row.openInWindow(); else row.open();
    onClose();
  };

  // 최신 렌더의 줄을 읽는 리스너 하나 — 줄이 바뀔 때마다 다시 달지 않는다.
  const onKey = (e: KeyboardEvent): void => {
    // 한글 조합 중의 Enter·Esc·화살표는 입력기의 것이다.
    if (e.isComposing) return;
    if (e.key === 'Escape') { e.preventDefault(); onClose(); return; }
    if ((e.key === 'ArrowDown' || e.key === 'ArrowUp') && rows.length > 0) {
      e.preventDefault();
      const next = (active + (e.key === 'ArrowDown' ? 1 : -1) + rows.length) % rows.length;
      setActiveIndex(next);
      rowRefs.current[next]?.scrollIntoView?.({ block: 'nearest' });
      return;
    }
    if (e.key === 'Enter' && rows[active]) {
      // Tab 으로 버튼(범위·더 보기)에 가 있으면 Enter 는 그 버튼의 것이다.
      if (e.target instanceof Element && e.target.closest('button')) return;
      e.preventDefault();
      // 낱말을 고친 직후에는 앞 낱말의 글이 아직 서 있다 — 새 답이 오기 전에는 그 줄을 열지 않는다.
      if (searched !== q && rows[active].key.startsWith('message:')) return;
      pick(rows[active], e.metaKey || e.ctrlKey);
    }
  };
  const onKeyRef = useRef(onKey);
  useEffect(() => { onKeyRef.current = onKey; });
  useEffect(() => {
    const listener = (e: KeyboardEvent): void => onKeyRef.current(e);
    document.addEventListener('keydown', listener);
    return () => document.removeEventListener('keydown', listener);
  }, []);

  const activeName = activeChannelId ? placeName(activeChannelId) : '';
  const threadRoot = activeThreadRootId && activeChannelId
    ? messages[activeChannelId]?.find((m) => m.id === activeThreadRootId) : undefined;
  const threadName = threadRoot && threadTitle(threadRoot, accounts, groups, teams);
  const pending = !!q && (loading || (searched !== q && !error));
  const nothing = !!q && !pending && !error && rows.length === 0;
  let index = -1;

  return (
    // 모달이라 백드롭이 화면 전체를 덮는다 — 백드롭 자신을 눌렀을 때만 닫는다.
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/50 px-4 pt-24"
      onClick={(e) => { if (e.target === e.currentTarget) onClose(); }}
    >
      <div
        className="flex max-h-[calc(100vh-8rem)] w-full max-w-[680px] flex-col overflow-hidden rounded-card bg-surface-raised shadow-float"
        role="dialog"
        aria-modal="true"
        aria-label={t('search.palette.label')}
      >
        <div className="flex shrink-0 items-center gap-3 border-b border-border px-4 py-3">
          <SearchGlyph />
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => onType(e.target.value)}
            placeholder={scope === 'thread' && activeThreadRootId
              ? t('search.palette.placeholderThread')
              : scope === 'channel' && activeChannelId
                ? t('search.palette.placeholderScoped', { name: clipName(activeName) })
                : t('search.palette.placeholderAll')}
            aria-label={t('search.palette.input')}
            className="min-w-0 flex-1 bg-transparent text-name text-fg placeholder-fg-subtle"
            /* 커서가 자리를 알려 준다. `outline-none` 유틸리티는 전역 `:focus-visible`(index.css)에 져서 인라인으로 막는다. */
            style={{ outline: 'none' }}
          />
          {!q && <kbd aria-hidden="true" className="shrink-0 rounded-sm border border-border px-1.5 font-sans text-meta text-fg-muted">⌘K</kbd>}
          <button type="button" onClick={onClose} className="shrink-0 rounded-row px-1.5 py-0.5 text-link hover:bg-surface-hover">
            {t('search.palette.close')}
          </button>
        </div>

        {/* 빠른 이동에는 범위가 없다 — 낱말을 넣었거나 좁혀서 열었을 때만 선다. 스레드 칸은 스레드가 열려 있을 때만. */}
        {activeChannelId && !quick && (
          <div className="flex shrink-0 flex-wrap items-center gap-1.5 px-4 pt-2.5" role="group" aria-label={t('search.palette.scopeGroup')}>
            {(['all', 'channel', ...(activeThreadRootId ? ['thread' as const] : [])] as SearchScope[]).map((s) => (
              <button
                key={s}
                type="button"
                data-testid={`search-scope-${s}`}
                aria-pressed={scope === s}
                onClick={() => chooseScope(s)}
                className={`max-w-60 truncate rounded-full border px-2.5 py-0.5 text-meta ${
                  scope === s ? 'border-state-active bg-state-active-surface font-semibold text-fg' : 'border-border-strong text-fg-muted hover:bg-surface-hover'
                }`}
              >
                {s === 'all' ? t('search.palette.scopeAll')
                  : s === 'channel' ? t('search.palette.scopeLabel', { name: activeName })
                    : t('search.palette.scopeThread')}
              </button>
            ))}
          </div>
        )}
        {scope === 'thread' && threadName && (
          <p className="shrink-0 truncate px-4 pt-2 text-meta text-fg-muted">{t('search.palette.threadOnly', { title: threadName })}</p>
        )}

        <div className="min-h-0 flex-1 overflow-y-auto p-2">
          <div role="listbox" aria-label={t('search.palette.results')}>
            {sections.map((section) => (
              <div key={section.key} role="group" aria-label={section.title} data-testid={`search-group-${section.key}`} className="pb-1">
                <div aria-hidden="true" className="px-2 pb-0.5 pt-1.5 text-meta font-semibold text-fg-muted">{section.title}</div>
                <ul role="presentation">
                  {section.rows.map((row) => {
                    const i = ++index;
                    return (
                      <li
                        key={row.key}
                        ref={(el) => { rowRefs.current[i] = el; }}
                        role="option"
                        aria-selected={i === active}
                        data-testid={row.testId}
                        onClick={(e) => pick(row, e.metaKey || e.ctrlKey)}
                        className={`flex cursor-pointer items-start gap-2.5 rounded-row border px-2 py-1.5 ${
                          i === active ? 'border-state-active bg-state-active-surface' : 'border-transparent hover:bg-surface-hover'
                        }`}
                      >
                        {row.icon}
                        <span className="min-w-0 flex-1">
                          <span className="flex min-w-0 items-baseline gap-2">
                            <span className="truncate font-semibold text-fg">{row.title}</span>
                            {row.meta && <span className="shrink-0 text-meta text-fg-muted">{row.meta}</span>}
                          </span>
                          {row.detail && <span className="block truncate text-fg-muted">{row.detail}</span>}
                        </span>
                      </li>
                    );
                  })}
                </ul>
                {section.after}
              </div>
            ))}
          </div>

          {quick && myTurn.kind === 'checking' && <Loading label={t('search.palette.waitingLoading')} />}
          {quick && myTurn.kind === 'unknown' && (
            <Failed title={t('search.palette.waitingFailed')} detail={t('search.palette.waitingFailedDetail')} retry={t('search.palette.retry')} onRetry={() => void refreshMyTurn()} />
          )}
          {quick && rows.length === 0 && (myTurn.kind === 'known' || myTurn.kind === 'absent') && (
            <Blank title={t('search.palette.quickEmpty')} detail={t('search.palette.quickEmptyDetail')} />
          )}
          {pending && results.length === 0 && <Loading label={t('search.palette.loading')} />}
          {error && <Failed title={t('search.palette.failed')} detail={error} retry={t('search.palette.retry')} onRetry={() => void search(query, scope)} />}
          {nothing && (
            <Blank title={t('search.palette.empty', { query: q })} detail={scope === 'all' ? t('search.palette.emptyDetail') : null}>
              {scope === 'all'
                ? directoryButton
                : <LinkButton testId="search-widen" onClick={() => chooseScope('all')}>{t('search.palette.widen')}</LinkButton>}
            </Blank>
          )}
        </div>

        {/* 단축키 안내 띠 — 한 번 배우면 안 읽는 자리라 아랫단 글자다. */}
        <div className="flex shrink-0 flex-wrap gap-x-4 border-t border-border px-4 py-2 text-meta text-fg-muted">
          <span>{t('search.palette.hintMove')}</span>
          <span>{t('search.palette.hintOpen')}</span>
          {q && <span>{t('search.palette.hintWindow')}</span>}
          <span>{t('search.palette.hintClose')}</span>
          {quick && <span>{t('search.palette.hintType')}</span>}
        </div>
      </div>
    </div>
  );
}

/** 안내 글자에 넣을 이름. WebKit 은 포커스된 칸의 안내를 말줄임하지 않고 글자 중간에서 끊는다 — 미리 줄인다. */
function clipName(name: string): string {
  const chars = Array.from(name);
  return chars.length > 14 ? `${chars.slice(0, 13).join('')}…` : name;
}

function nameOf(account: { displayName?: string | null; handle: string } | undefined): string | null {
  return account ? account.displayName || account.handle : null;
}

function Tile({ children }: { children: ReactNode }) {
  return (
    <span aria-hidden="true" className="flex h-7 w-7 shrink-0 items-center justify-center rounded-row bg-surface-sunken text-meta font-semibold text-fg-muted">
      {children}
    </span>
  );
}

function Face({ account }: { account: AccountView | undefined }) {
  return <span aria-hidden="true" className="shrink-0"><Identity account={account} variant="avatar" className="h-7 w-7" /></span>;
}

function ThreadGlyph() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M5 4v9a3 3 0 0 0 3 3h11M15 12l4 4-4 4" />
    </svg>
  );
}

function LinkButton({ testId, pressed, onClick, children }: { testId: string; pressed?: boolean; onClick: () => void; children: ReactNode }) {
  return (
    <button type="button" data-testid={testId} aria-pressed={pressed} onClick={onClick}
      className="rounded-row px-2 py-1 text-left text-meta text-fg-muted hover:bg-surface-hover hover:text-fg">
      {children}
    </button>
  );
}

function Loading({ label }: { label: string }) {
  return (
    <div role="status" data-testid="search-loading" className="flex flex-col gap-2 p-2">
      <span className="text-meta text-fg-subtle">{label}</span>
      {[0, 1].map((i) => <span key={i} aria-hidden="true" className="h-9 animate-pulse rounded-row bg-surface-hover motion-reduce:animate-none" />)}
    </div>
  );
}

function Failed({ title, detail, retry, onRetry }: { title: string; detail: string; retry: string; onRetry: () => void }) {
  return (
    <div role="alert" className="m-2 flex flex-wrap items-center gap-3 rounded-row border border-danger-border bg-danger-surface px-3 py-2">
      <div className="min-w-0 flex-1">
        <p className="font-semibold text-danger"><span aria-hidden="true">! </span>{title}</p>
        <p className="text-meta text-fg-muted [overflow-wrap:anywhere]">{detail}</p>
      </div>
      <button type="button" data-testid="search-retry" onClick={onRetry}
        className="shrink-0 rounded-row border border-border-strong bg-surface-raised px-2.5 py-1 text-meta font-semibold text-fg hover:bg-surface-hover">
        {retry}
      </button>
    </div>
  );
}

function Blank({ title, detail, children }: { title: string; detail: string | null; children?: ReactNode }) {
  return (
    <div data-testid="search-empty" className="flex flex-col items-center gap-1 px-4 py-8 text-center">
      <p className="font-semibold text-fg [overflow-wrap:anywhere]">{title}</p>
      {detail && <p className="text-fg-muted">{detail}</p>}
      {children}
    </div>
  );
}

/** 찾은 낱말을 `<mark>` 로 감싼다. 색만으로 말하지 않게 굵기와 밑줄이 같이 선다. */
function Highlighted({ text, query }: { text: string; query: string }) {
  return (
    <>
      {highlightParts(text, query).map((p, i) =>
        p.hit ? (
          <mark key={i} data-testid="search-hit" className="border-b-2 border-accent bg-accent-surface font-semibold text-fg">
            {p.text}
          </mark>
        ) : (
          <span key={i}>{p.text}</span>
        ),
      )}
    </>
  );
}
