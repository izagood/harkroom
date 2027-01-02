import { useCallback, useEffect, useId, useRef, useState, type ReactNode, type RefObject } from 'react';
import type { AccountView } from '@harkroom/shared';
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { ApiError, type ExecKeyRow, type SecretAccessView, type SecretGrantView, type SecretView } from '../../lib/api';
import type { OperatorView } from '@harkroom/shared';
import { useLocale, useT } from '../../i18n/useT';
import { ConfirmDialog } from '../ConfirmDialog';
import { Menu, type MenuItem } from '../Menu';
import { Overlay } from '../Overlay';
import { keyTitle, keyTitles } from './ConnectionKeys';
import { Button, Field, SettingsPage, TextInput } from './primitives';
import { Chevron, ChoiceSeg, EmptyBox, LoadError, Mark, RowActions, RowNote, SettingRow, Skeleton, Tag } from './rows';
import { SecretAgentPicker } from './SecretAgentPicker';
import { Identity } from '../Identity';
import { useNames } from './accountNames';
import { downloadSecretFile, RevealPanel, RevealToast, UnlockBar, UnlockDialog, useRevealSupported, type Ticket, type UnlockState } from './SecretReveal';
import { errorText } from '../../lib/errorText';
import type { SectionId } from './sections';

/**
 * 설정 › 나 › **비밀과 API**(설정 10판) — 에이전트에게 이름으로 건네는 비밀을 넣고, 누가 받는지 고치고, 쓴 기록을 본다.
 *
 * 지키는 것:
 * - **값은 소유자만, 잠금을 푼 뒤에만 다시 본다**(114, `SecretReveal.tsx`). 그 밖의 응답에는 값·해시가 없다.
 *   넣기·바꾸기가 끝나면 입력 상태를 바로 비운다.
 * - **판정은 전부 서버다.** 부여는 소유자만, 지우기·거두기는 소유자나 admin — 화면은 버튼을 숨기는
 *   편의만 하고 거절은 서버 말을 사람 말로 옮긴다(`AgentGrantsSection` 머리 주석과 같은 이유).
 * - 지우기는 **발급처의 키 폐기가 아니다** — 확인창이 그렇게 말한다.
 * - 「AI 연결」에서 넣은 키(`execEntered`)는 따로 묶는다. 값 바꾸기·주기·거두기는 그 화면의 일이고 여기서는 보고 지우기만 한다.
 */

type Expiry = 'none' | '30d' | '90d' | 'date';
/** 줄 위에 여는 것(값 보기·값 바꾸기·만료 바꾸기). 펼침 탭(받는 에이전트·접근 기록)과는 따로 연다. */
type Panel = { id: string; kind: 'reveal' | 'replace' | 'expiry' } | null;
/** 목록 거르기 — `keys` 는 「AI 연결」에서 넣은 키 묶음이다. */
type Filter = 'expired' | 'agent' | 'unused' | 'keys';
/** 처음에 보이는 줄 수. 나머지는 [n개 더 보기]. */
const FIRST = 20;
/** 만료가 이만큼 안으로 들어오면 경고색(designer 시안 v1 #3). */
const SOON_MS = 14 * 86_400_000;

const DAY = 86_400_000;
const NAME_RE = /^[a-z0-9][a-z0-9_-]{0,63}$/;
const MAX_BYTES = 64 * 1024;

function expiryIso(e: Expiry, date: string): string | null {
  if (e === 'none') return null;
  if (e === 'date') return date ? new Date(`${date}T23:59:59`).toISOString() : null;
  return new Date(Date.now() + (e === '30d' ? 30 : 90) * DAY).toISOString();
}

/** 이 기기 시간대의 날짜(`<input type="date">` 값). 만료는 그날 끝(23:59:59)으로 저장하므로 날짜로 돌려 읽는다. */
function localDay(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

/** 파일을 base64 로. 64KB 상한은 서버도 잰다 — 여기서는 보내기 전에 사람에게 먼저 말한다. */
async function fileToBase64(f: File): Promise<string> {
  const buf = new Uint8Array(await f.arrayBuffer());
  let bin = '';
  for (let i = 0; i < buf.length; i += 0x8000) bin += String.fromCharCode(...buf.subarray(i, i + 0x8000));
  return btoa(bin);
}

export function SecretsSettings({ targetId, onOpenAgent, onOpenSection }: { targetId?: string; onOpenAgent?: (agentId: string) => void; onOpenSection?: (id: SectionId) => void } = {}) {
  const t = useT();
  const locale = useLocale();
  const me = useActiveStore((s) => s.me);
  const [state, setState] = useState<{ enabled: boolean; secrets: SecretView[] } | 'loading' | 'error'>('loading');
  const keysHead = useId();
  const [adding, setAdding] = useState(false);
  const [panel, setPanel] = useState<Panel>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [logOf, setLogOf] = useState<{ id: string; title: string } | null>(null);
  const [helpOn, setHelpOn] = useState(false);
  const [filter, setFilter] = useState<Filter | null>(null);
  const [query, setQuery] = useState('');
  const [showAll, setShowAll] = useState(false);
  const [deleting, setDeleting] = useState<SecretView | null>(null);
  const [busy, setBusy] = useState(false);
  /** 실패는 누른 자리에 세운다 — `id` 는 그 비밀, 넣기 창이면 null. */
  const [error, setErrorAt] = useState<{ id: string | null; text: string } | null>(null);
  const setError = (e: null) => setErrorAt(e);

  // ─── 소유자 보기(114): 보관소 단위 잠금 해제 ───
  const revealSupported = useRevealSupported();
  const [unlock, setUnlock] = useState<UnlockState>({ until: null, autoLocked: false });
  const [unlockAsk, setUnlockAsk] = useState<{ thenId: string | null } | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const untilRef = useRef<number | null>(null);
  untilRef.current = unlock.until;
  const onUntil = useCallback((iso: string) => setUnlock({ until: Date.parse(iso), autoLocked: false }), []);
  /** 잠금 세대(security n1) — 잠글 때마다 오르고, 그 앞에서 시작한 요청의 결과는 버린다. */
  const gen = useRef(0);
  const ticket = useCallback((): Ticket => {
    const g = gen.current;
    return { live: () => g === gen.current, until: (iso) => { if (g === gen.current) onUntil(iso); } };
  }, [onUntil]);
  /**
   * 잠그기 — 화면부터 잠그고 서버 창은 기다리지 않고 끝낸다(멱등).
   * `user`·`auto` 는 DELETE 를 보낸다(n2: 시계가 서버보다 빠르면 서버 창이 더 열려 있을 수 있다).
   * `server` 는 서버가 이미 403 으로 잠겼다고 말한 경우라 보내지 않는다.
   */
  const lock = useCallback((why: 'user' | 'auto' | 'server' = 'user') => {
    gen.current += 1;
    const wasOpen = untilRef.current !== null;
    setUnlock({ until: null, autoLocked: why !== 'user' });
    setPanel((p) => (p?.kind === 'reveal' ? null : p));
    if (wasOpen && why !== 'server') void getController().lockSecrets().catch(() => {});
  }, []);
  // 서버가 준 끝 시각이 지나면 잠긴 것으로 그리고 열린 값 패널을 닫는다(머리줄은 aria-live 로 한 번 알린다).
  useEffect(() => {
    if (unlock.until === null) return;
    const timer = setTimeout(() => lock('auto'), Math.max(0, unlock.until - Date.now()));
    return () => clearTimeout(timer);
  }, [unlock.until, lock]);
  // 앱을 숨기면 잠근다. 설정을 닫으면(언마운트) 서버 창도 끝낸다.
  useEffect(() => {
    const onVis = () => { if (document.hidden && untilRef.current !== null) lock(); };
    document.addEventListener('visibilitychange', onVis);
    return () => {
      document.removeEventListener('visibilitychange', onVis);
      if (untilRef.current !== null) void getController().lockSecrets().catch(() => {});
    };
  }, [lock]);

  /** 「AI 연결」의 키 줄 — 이름과 쓰는 에이전트를 그 화면과 똑같이 적으려고 읽는다. 못 읽었거나 그 길이 없는 서버면 빈 목록. */
  const [keyRows, setKeyRows] = useState<ExecKeyRow[]>([]);
  /** 키 목록을 읽다 실패했다(그 길이 없는 옛 서버와 가른다). 그동안 내 키는 지우지 못한다 — 비밀만 지워지고 연결 줄이 남는다. */
  const [keysFailed, setKeysFailed] = useState(false);
  const seq = useRef(0);
  const load = useCallback(async () => {
    const mine = ++seq.current;
    try {
      const next = await getController().listSecrets();
      let keys: ExecKeyRow[] | null = null;
      let failed = false;
      if (next.secrets.some((s) => s.execEntered === true)) {
        // 403 은 키를 둘 수 없는 사람이다 — 다시 읽어도 같으니 실패로 세지 않는다.
        try { keys = await getController().api.execKeys(); } catch (e) { failed = !(e instanceof ApiError && e.status === 403); }
      }
      if (mine !== seq.current) return;
      setKeyRows(keys ?? []);
      setKeysFailed(failed);
      setState(next);
    } catch { if (mine === seq.current) setState('error'); }
  }, []);
  useEffect(() => { void load(); return () => { seq.current += 1; }; }, [load]);

  /**
   * 알림 줄 [비밀 보기](designer n3)가 넘긴 비밀 id — 목록이 오면 그 줄로 스크롤하고 잠깐 강조한다. 한 targetId 에 한 번만
   * (`AgentsSettings` 와 같은 이유: 목록은 다시 읽을 때마다 새 배열이다). 없는 id(지워졌거나 남의 것)면 아무것도 안 한다.
   */
  const [flash, setFlash] = useState<string | null>(null);
  /** 방금 넣은 비밀 — 목록이 오면 그 줄로 간다. 다시 읽기가 실패했으면 [다시 시도]로 목록이 설 때 간다. */
  const [added, setAdded] = useState<string | null>(null);
  const focusOnFlash = useRef(false);
  const jumpedFor = useRef<string | null>(null);
  const rowRefs = useRef(new Map<string, HTMLElement>());
  /** 거르기·접힌 줄에 가려 있을 수 있다 — 다 펼친 뒤(다음 그리기) 스크롤한다. */
  const showRow = useCallback((id: string) => { setFilter(null); setQuery(''); setShowAll(true); setFlash(id); }, []);
  useEffect(() => {
    if (!targetId || jumpedFor.current === targetId || typeof state !== 'object') return;
    jumpedFor.current = targetId;
    if (!state.secrets.some((s) => s.id === targetId)) return;
    showRow(targetId);
  }, [targetId, state, showRow]);
  useEffect(() => {
    if (!added || typeof state !== 'object') return;
    setAdded(null);
    if (!state.secrets.some((s) => s.id === added)) return;
    focusOnFlash.current = true;
    showRow(added);
  }, [added, state, showRow]);
  // 강조 끄기는 따로 건다 — 위 효과는 목록을 다시 읽을 때마다 다시 돌아 그 정리가 타이머를 지우면 강조가 남는다.
  useEffect(() => {
    if (!flash) return;
    const row = rowRefs.current.get(flash);
    row?.scrollIntoView?.({ block: 'center' });
    // 넣기 창이 닫히며 연 버튼으로 돌려준 포커스를 새 줄로 옮긴다.
    if (focusOnFlash.current) { focusOnFlash.current = false; row?.querySelector('button')?.focus({ preventScroll: true }); }
    const timer = setTimeout(() => setFlash(null), 2000);
    return () => clearTimeout(timer);
  }, [flash]);

  /** 키 줄에서 못 찾은 키(옛 서버·남의 키)를 쓰는 에이전트 — 부여에서 읽는다. 못 읽은 것은 null — 「없다」고 적지 않는다. */
  const nameOf = useNames();
  const [holders, setHolders] = useState<Record<string, string[] | null>>({});
  const strayIds = typeof state === 'object'
    ? state.secrets.filter((s) => s.execEntered === true && !keyRows.some((k) => k.secretId === s.id)).map((s) => s.id).join(',') : '';
  useEffect(() => {
    if (!strayIds) { setHolders({}); return; }
    let live = true;
    const ids = strayIds.split(',');
    void Promise.all(ids.map((id) => Promise.resolve().then(() => getController().listSecretGrants(id)).then((g) => g.map((x) => x.agentId), () => null))).then((found) => {
      if (live) setHolders(Object.fromEntries(ids.map((id, i) => [id, found[i]!])));
    });
    return () => { live = false; };
  }, [strayIds]);

  /** 누른 것이 사라지는 자리에서 포커스를 옮길 곳 — 줄의 단추(`more`·`expand`)나 목록. 그 자리가 서고 바쁨이 풀린 그리기에서 옮긴다. */
  const focusNext = useRef<{ id: string; part: 'more' | 'expand' } | 'list' | null>(null);
  const listRef = useRef<HTMLElement>(null);
  const [, nudge] = useState(0);
  useEffect(() => {
    const to = focusNext.current;
    if (!to || busy) return;
    // 줄이 거르기에서 빠졌으면 목록으로 옮긴다 — 예약을 남기면 나중에 줄이 다시 보일 때 포커스가 튄다.
    const el = (to === 'list' ? null : rowRefs.current.get(to.id)?.querySelector<HTMLElement>(`[data-testid^="secret-${to.part}-"]`)) ?? listRef.current;
    // 목록이 아직 그려지지 않았으면 기다린다.
    if (!el) return;
    focusNext.current = null;
    el.focus();
  });
  const closeForm = (id: string) => { focusNext.current = { id, part: 'more' }; setPanel(null); };

  const explain = useExplain();
  const run = async (id: string | null, fn: () => Promise<void>): Promise<boolean> => {
    setBusy(true); setError(null);
    try { await fn(); await load(); return true; } catch (e) { setErrorAt({ id, text: explain(e) }); return false; } finally { setBusy(false); }
  };

  const secrets = typeof state === 'object' ? state.secrets : [];
  const enabled = typeof state === 'object' && state.enabled;
  const date = (iso: string) => new Date(iso).toLocaleDateString(locale);
  const isExpired = (s: SecretView) => s.expiresAt !== null && Date.parse(s.expiresAt) <= Date.now();
  const connNames = (s: SecretView) => (s.connections ?? []).map((c) => keyTitle({ ...c, name: c.name ?? s.name }, t));

  const plain = secrets.filter((s) => s.execEntered !== true);
  const entered = secrets.filter((s) => s.execEntered === true);
  const is: Record<Exclude<Filter, 'keys'>, (s: SecretView) => boolean> = {
    expired: isExpired,
    agent: (s) => !!s.valueSetByAgentId,
    unused: (s) => s.grantCount === 0 && !s.connections?.length,
  };
  const chips = ([
    ['expired', plain.filter(is.expired).length], ['agent', plain.filter(is.agent).length],
    ['unused', plain.filter(is.unused).length], ['keys', entered.length],
  ] as [Filter, number][]).filter(([, n]) => n > 0);
  // 거르던 묶음이 비면(마지막 하나를 지웠으면) 전체로 돌아간다.
  const only = filter !== null && chips.some(([id]) => id === filter) ? filter : null;

  const titles = keyTitles(keyRows, t);
  /** 「AI 연결」의 키 한 줄에 적을 것. 그 화면의 목록에서 찾으면 이름까지 같게 적는다. */
  const keyInfo = (s: SecretView): { title: string; here: boolean; users: string[]; known: boolean; loading: boolean } => {
    const i = keyRows.findIndex((k) => k.secretId === s.id);
    const ids = i >= 0 ? keyRows[i]!.agentIds : holders[s.id];
    return { title: i >= 0 ? titles[i]! : s.name, here: i >= 0, known: ids !== null, loading: ids === undefined, users: (ids ?? []).map(nameOf).sort((a, b) => a.localeCompare(b)) };
  };
  const q = query.trim().toLowerCase();
  const hit = (...text: (string | null)[]) => !q || text.some((x) => x?.toLowerCase().includes(q));
  const shownPlain = only === 'keys' ? [] : plain
    .filter((s) => (only === null || is[only](s)) && hit(s.name, s.description, s.filename))
    // 손볼 것(만료됨)이 맨 위. 나머지는 서버가 준 이름순 그대로다.
    .sort((a, b) => Number(isExpired(b)) - Number(isExpired(a)));
  const shownKeys = only !== null && only !== 'keys' ? [] : entered.filter((s) => { const k = keyInfo(s); return hit(k.title, s.name, ...k.users); });
  const visible = showAll || q ? shownPlain : shownPlain.slice(0, FIRST);
  // 값을 연 줄이 목록에서 빠지면(찾기·거르기·읽기 실패) 값 칸도 닫는다 — 열어 두면 줄이 돌아올 때 새로 생기며
  // 가린 값을 누르지 않았는데 다시 받아 보인다.
  const revealGone = panel?.kind === 'reveal' && !visible.some((s) => s.id === panel.id);
  useEffect(() => { if (revealGone) setPanel((p) => (p?.kind === 'reveal' ? null : p)); }, [revealGone]);

  const deleteDetail = (s: SecretView): string => {
    if (s.execEntered === true) {
      const { users } = keyInfo(s);
      return users.length > 0 ? t('secrets.deleteKeyUsed', { names: users.join(', ') }) : t('secrets.deleteKey');
    }
    const conns = connNames(s);
    return [
      s.grantCount > 0 ? t('secrets.deleteUsedBy', { n: String(s.grantCount) }) : null,
      conns.length > 0 ? t('secrets.deleteConns', { names: conns.join(', ') }) : null,
      t('secrets.deleteDetail'),
    ].filter(Boolean).join(' ');
  };
  /** 연결 줄을 찾지 못한 채로는 내 키를 지우지 않는다. */
  const keyLocked = (s: SecretView): boolean => keysFailed && s.execEntered === true && s.ownerAccountId === me?.id;
  const rowRef = (id: string) => (el: HTMLElement | null) => { if (el) rowRefs.current.set(id, el); else rowRefs.current.delete(id); };
  const errorOf = (id: string) => (error?.id === id ? <RowNote testId="secrets-error">{error.text}</RowNote> : null);
  /** 넣기 창에 적은 것이 있나 — 있으면 바깥을 눌러도 닫지 않는다(Esc·[취소]는 닫는다). */
  const addDirty = useRef(false);
  const openAdd = () => { setError(null); setAdding(true); };
  const locked = unlock.until === null;

  /** [값 보기]·[내려받기] — 잠겨 있으면 확인 창 하나(풀리면 이 줄을 바로 연다), 풀려 있으면 바로. */
  const reveal = (s: SecretView) => {
    setError(null);
    if (locked) { setUnlockAsk({ thenId: s.id }); return; }
    if (s.kind === 'file') {
      const tk = ticket();
      void downloadSecretFile(s, tk).then(
        (ok) => { if (ok) setToast(t('secrets.downloaded', { name: s.filename ?? s.name })); },
        (e) => {
          if (!tk.live()) return;
          if (e instanceof ApiError && e.status === 403) { lock('server'); setUnlockAsk({ thenId: s.id }); } else setErrorAt({ id: s.id, text: explain(e) });
        },
      );
      return;
    }
    setPanel(panel?.id === s.id && panel.kind === 'reveal' ? null : { id: s.id, kind: 'reveal' });
  };

  const secretRow = (s: SecretView): ReactNode => {
    const expired = isExpired(s);
    const soon = !expired && s.expiresAt !== null && Date.parse(s.expiresAt) - Date.now() <= SOON_MS;
    const mine = s.ownerAccountId === me?.id;
    const shown = panel?.id === s.id ? panel.kind : null;
    const isOpen = open === s.id;
    const toggle = () => { setError(null); setOpen(isOpen ? null : s.id); };
    const bodyId = `secret-body-${s.id}`;
    const conns = connNames(s);
    const menu: MenuItem[] = [
      ...(mine && enabled ? [{ label: t('secrets.replace'), onSelect: () => { setError(null); setPanel({ id: s.id, kind: 'replace' }); } }] : []),
      // 만료는 메타라 보관소 키 없이도 고친다 — 소유자만(서버도 소유자 아니면 404).
      ...(mine ? [{ label: t('secrets.changeExpiry'), onSelect: () => { setError(null); setPanel({ id: s.id, kind: 'expiry' }); } }] : []),
      { label: t('secrets.access'), onSelect: () => setLogOf({ id: s.id, title: s.name }) },
      { label: t('secrets.deleteMenu'), onSelect: () => setDeleting(s), tone: 'danger', separatorBefore: true },
    ];
    const sub = [s.filename, s.description].filter(Boolean).join(' · ');
    return (
      <li key={s.id} ref={rowRef(s.id)} data-testid={`secret-${s.name}`} data-flash={flash === s.id || undefined}
        className={`px-3.5 py-3 transition-colors first:rounded-t-card last:rounded-b-card ${flash === s.id ? 'bg-state-active-surface' : ''}`}>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
          <div className="flex min-w-0 flex-[1_1_260px] items-start gap-2">
            <Chevron open={isOpen} label={t('secrets.expandAria', { name: s.name })} onToggle={toggle} controls={bodyId} testId={`secret-expand-${s.name}`} />
            <div className="min-w-0 flex-1 cursor-pointer" onClick={toggle}>
              <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
                <span className="min-w-0 font-medium text-fg [overflow-wrap:anywhere]">{s.name}</span>
                {s.kind === 'file' && <Tag>{t('secrets.kindFile')}</Tag>}
                <AgentMadeBadge secret={s} />
              </div>
              {sub && <div className={`text-meta text-fg-muted ${isOpen ? 'break-keep [overflow-wrap:anywhere]' : 'truncate'}`}>{sub}</div>}
            </div>
          </div>
          <div className="w-44 max-w-full text-meta text-fg-muted">
            <div data-testid={`secret-used-${s.name}`}>
              {s.grantCount > 0 ? t('secrets.usedByShort', { n: String(s.grantCount) }) : conns.length > 0 ? t('secrets.usedByConnection') : t('secrets.unused')}
            </div>
            <div data-testid={`secret-expiry-${s.name}`} data-soon={soon || undefined}>
              {expired ? <Mark kind="off">{t('secrets.expired', { when: date(s.expiresAt!) })}</Mark>
                : soon ? <Mark kind="attention">{t('secrets.until', { when: date(s.expiresAt!) })}</Mark>
                  : s.expiresAt ? t('secrets.until', { when: date(s.expiresAt) }) : t('secrets.noExpiry')}
            </div>
          </div>
          <div className="ml-auto flex min-w-[min(9rem,100%)] items-center justify-end gap-2 [&_button]:whitespace-nowrap">
            {mine && enabled && revealSupported && (
              <Button onClick={() => reveal(s)} disabled={busy} ariaLabel={t(s.kind === 'file' ? 'secrets.downloadAria' : 'secrets.revealAria', { name: s.name })}>
                {s.kind === 'file' ? t('secrets.download') : t('secrets.reveal')}
              </Button>
            )}
            {/* Menu 는 가장 가까운 positioned 조상에 붙는다 — 여기 relative 가 없으면 페이지 끝으로 날아간다. */}
            <span className="relative">
              <Menu placement="bottom" className="right-0" items={menu} renderTrigger={(p) => (
                <button type="button" {...p} aria-label={t('secrets.moreAria', { name: s.name })} data-testid={`secret-more-${s.name}`} disabled={busy}
                  className="rounded-row border border-border bg-surface-raised px-2.5 py-1.5 text-body text-fg hover:bg-surface-hover disabled:opacity-50">⋯</button>
              )} />
            </span>
          </div>
        </div>
        {(shown || isOpen || error?.id === s.id) && (
          <div id={bodyId} className="mt-3 space-y-3 sm:pl-8">
            {shown === 'reveal' && (
              <RevealPanel secret={s} ticket={ticket} onClose={() => setPanel(null)} onToast={setToast}
                onLocked={() => { lock('server'); setUnlockAsk({ thenId: s.id }); }} />
            )}
            {shown === 'replace' && (
              <ReplaceForm secret={s} busy={busy} onCancel={() => closeForm(s.id)}
                onSubmit={async (body) => { if (await run(s.id, async () => { await getController().replaceSecretValue(s.id, body); })) { closeForm(s.id); setToast(t('secrets.replaced', { name: s.name })); } }} />
            )}
            {shown === 'expiry' && (
              <ExpiryForm secret={s} busy={busy} onCancel={() => closeForm(s.id)}
                onSubmit={async (expiresAt) => { if (await run(s.id, async () => { await getController().patchSecret(s.id, { expiresAt }); })) closeForm(s.id); }} />
            )}
            {error?.id === s.id && <RowNote testId="secrets-error">{error.text}{shown === 'replace' && ` ${t('secrets.valueCleared')}`}</RowNote>}
            {isOpen && (
              <div>
                {conns.length > 0 && <p className="mb-2 break-keep text-meta text-fg-muted" data-testid="secret-connections">{t('secrets.connections', { names: conns.join(', ') })}</p>}
                {s.valueSetByAgentId && <p className="mb-2 break-keep text-meta text-fg-muted">{t('secrets.valueByAgentTitle', { name: nameOf(s.valueSetByAgentId) })}</p>}
                <div className="flex flex-wrap items-center gap-x-2 text-fg">
                  <b className="font-semibold">{t('secrets.tabGrants', { n: String(s.grantCount) })}</b>
                  <span aria-hidden="true">·</span>
                  <button type="button" className="underline hover:no-underline" aria-label={t('secrets.accessTitle', { name: s.name })}
                    onClick={() => setLogOf({ id: s.id, title: s.name })}>{t('secrets.access')}</button>
                </div>
                <GrantsPanel secret={s} canGrant={mine && !expired} expiredMine={mine && expired} onChanged={load} onOpenAgent={onOpenAgent} />
              </div>
            )}
          </div>
        )}
      </li>
    );
  };

  const keyRow = (s: SecretView): ReactNode => {
    const { title, here, users, known, loading } = keyInfo(s);
    const mine = s.ownerAccountId === me?.id;
    const agentId = holders[s.id]?.[0];
    return (
      <div key={s.id} ref={rowRef(s.id)} data-flash={flash === s.id || undefined} className={flash === s.id ? 'bg-state-active-surface' : ''}>
        <SettingRow testId={`secret-${s.name}`} label={title} below={errorOf(s.id) ?? undefined}
          note={<><span data-testid={`secret-users-${s.name}`}>{users.length > 0 ? t('aiKeys.usedBy', { names: users.join(', ') }) : t(loading ? 'secrets.keyUsersLoading' : known ? 'aiKeys.unused' : 'secrets.keyUsersUnknown')}</span>
            {!mine && <> · {t('secrets.keyOwner', { name: nameOf(s.ownerAccountId) })}</>}</>}>
          <RowActions>
          {here && onOpenSection && <Button ariaLabel={`${title} — ${t('secrets.openConnections')}`} onClick={() => onOpenSection('claude-accounts')}>{t('secrets.openConnections')}</Button>}
          {/* 한곳에서 다루는 길이 없는 서버 — 그 키는 에이전트 설정에서 고친다. */}
          {!here && mine && agentId && onOpenAgent && <Button ariaLabel={`${title} — ${t('secrets.openAgentSettings')}`} onClick={() => onOpenAgent(`${agentId}#run`)}>{t('secrets.openAgentSettings')}</Button>}
          <Button ariaLabel={`${title} — ${t('secrets.access')}`} onClick={() => setLogOf({ id: s.id, title })}>{t('secrets.access')}</Button>
          <Button variant="danger" disabled={busy || keyLocked(s)} ariaLabel={t('secrets.deleteLineAria', { name: title })} onClick={() => setDeleting(s)}>{t('secrets.delete')}</Button>
          </RowActions>
        </SettingRow>
      </div>
    );
  };

  return (
    <SettingsPage section="secrets" layout="page"
      description={<>{t('secrets.description')}{' '}<HelpToggle on={helpOn} onToggle={() => setHelpOn(!helpOn)} /></>}
      action={enabled && secrets.length > 0 ? <Button variant="solid" onClick={openAdd} disabled={busy}>{t('secrets.add')}</Button> : undefined}>
      {helpOn && <SecretsHelp />}
      {state === 'loading' && <Skeleton label={t('secrets.loading')} rows={4} />}
      {state === 'error' && <LoadError testId="secrets-load-error" title={t('secrets.listFailed')} note={added ? t('secrets.addedListFailed') : t('secrets.listFailedNote')} onRetry={() => { focusNext.current = 'list'; setState('loading'); void load(); }} />}
      {typeof state === 'object' && !state.enabled && (
        <p className="mb-4 break-keep rounded-card border border-border bg-surface-sunken px-3.5 py-3 text-fg" data-testid="secrets-disabled"><Mark kind="attention">{t('secrets.disabled')}</Mark></p>
      )}

      {typeof state === 'object' && (
        <section ref={listRef} tabIndex={-1} aria-label={t('secrets.list')} className="outline-none" data-testid="secrets">
          {revealSupported && state.enabled && plain.some((x) => x.ownerAccountId === me?.id) && (
            <UnlockBar unlock={unlock} onLock={() => lock()} onUnlock={() => { setError(null); setUnlockAsk({ thenId: null }); }} />
          )}
          {secrets.length > 0 && (
            <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} aria-label={t('secrets.find')} placeholder={t('secrets.find')} data-testid="secrets-find"
              className="mb-3 w-full min-h-9 rounded-row border border-border-strong bg-field px-3 py-1.5 text-body text-fg placeholder:text-fg-subtle" />
          )}
          {chips.length > 0 && (
            <div role="group" aria-label={t('secrets.filter')} className="mb-4 flex flex-wrap gap-2">
              {([[null, secrets.length], ...chips] as [Filter | null, number][]).map(([id, n]) => (
                <button key={id ?? 'all'} type="button" aria-pressed={only === id} data-testid={`secret-filter-${id ?? 'all'}`} onClick={() => setFilter(id)}
                  className={`rounded-full border px-3 py-1 text-meta ${only === id ? 'border-state-active bg-state-active-surface font-semibold text-state-active' : 'border-border text-fg-muted hover:bg-surface-hover'}`}>
                  {only === id && <span aria-hidden="true">✓ </span>}{t(`secrets.filter.${id ?? 'all'}`)} {n}
                </button>
              ))}
            </div>
          )}

          {secrets.length === 0 && (
            <EmptyBox testId="secrets-none" title={t('secrets.none')} note={t('secrets.noneNote')}>
              {state.enabled && <Button variant="solid" onClick={openAdd}>{t('secrets.add')}</Button>}
            </EmptyBox>
          )}
          {secrets.length > 0 && visible.length + shownKeys.length === 0 && <p role="status" className="mb-6 text-fg-muted" data-testid="secrets-no-match">{t('secrets.noMatch')}</p>}
          {visible.length > 0 && (
            <div className="mb-6 rounded-card border border-border bg-surface-raised">
              <ul className="divide-y divide-border" data-testid="secrets-list">{visible.map(secretRow)}</ul>
              {visible.length < shownPlain.length && (
                <button type="button" data-testid="secrets-more" onClick={() => { focusNext.current = { id: shownPlain[visible.length]!.id, part: 'expand' }; setShowAll(true); }}
                  className="w-full rounded-b-card border-t border-border px-3.5 py-2.5 font-medium text-fg hover:bg-surface-hover">{t('secrets.showMore', { n: String(shownPlain.length - visible.length) })}</button>
              )}
            </div>
          )}
          {shownKeys.length > 0 && (
            <section className="mb-6" aria-labelledby={keysHead} data-testid="secret-keys">
              <h3 id={keysHead} className="text-body font-semibold text-fg">{t('secrets.keysHeading')} <span className="font-normal text-fg-muted">{shownKeys.length}</span></h3>
              <p className="mb-2 mt-0.5 break-keep text-meta text-fg-muted">{t('secrets.keysNote')}</p>
              {keysFailed && <LoadError testId="secret-keys-error" title={t('aiKeys.loadFailed')} note={t('secrets.keysFailedNote')} onRetry={() => void load()} />}
              <div className="divide-y divide-border rounded-card border border-border bg-surface-raised">{shownKeys.map(keyRow)}</div>
            </section>
          )}
        </section>
      )}

      {adding && (
        <Overlay label={t('secrets.addTitle')} onClose={() => { if (!busy) setAdding(false); }} onOutside={() => { if (!busy && !addDirty.current) setAdding(false); }} align="center" className="w-[min(560px,calc(100vw-32px))]">
          <div className="max-h-[calc(100vh-64px)] overflow-y-auto p-5">
            <h2 className="mb-4 text-title font-semibold text-fg">{t('secrets.addTitle')}</h2>
            <CreateForm busy={busy} dirty={addDirty} error={error?.id === null ? error.text : null} onCancel={() => setAdding(false)}
              onSubmit={async (body) => { let id = ''; if (await run(null, async () => { id = (await getController().createSecret(body)).id; })) { setAdding(false); setAdded(id); } }} />
          </div>
        </Overlay>
      )}

      {unlockAsk && (
        <UnlockDialog
          thenName={unlockAsk.thenId ? (secrets.find((x) => x.id === unlockAsk.thenId)?.name ?? null) : null}
          onCancel={() => setUnlockAsk(null)}
          onDone={(until) => {
            const thenId = unlockAsk.thenId;
            setUnlockAsk(null);
            onUntil(until);
            const target = thenId ? secrets.find((x) => x.id === thenId) : undefined;
            if (target?.kind === 'text') setPanel({ id: target.id, kind: 'reveal' });
            else if (target?.kind === 'file') {
              const tk = ticket();
              void downloadSecretFile(target, tk).then(
                (ok) => { if (ok) setToast(t('secrets.downloaded', { name: target.filename ?? target.name })); },
                (e) => { if (tk.live()) setErrorAt({ id: target.id, text: explain(e) }); },
              );
            }
          }}
        />
      )}
      {toast && <RevealToast text={toast} onDone={() => setToast(null)} />}

      {/* API 연결은 「외부 도구」로 옮겼다(설정 10판). 여기 있던 것을 찾는 사람에게 갈 곳만 말한다. */}
      {onOpenSection && (
        <p className="mt-8 text-meta text-fg-muted" data-testid="connectors-moved">
          {t('connectors.moved')}{' '}
          <button type="button" className="font-medium text-fg underline" onClick={() => onOpenSection('integrations')}>{t('connectors.movedOpen')}</button>
        </p>
      )}

      {deleting && (
        <ConfirmDialog
          title={t('secrets.deleteTitle', { name: deleting.execEntered === true ? keyInfo(deleting).title : deleting.name })}
          detail={deleteDetail(deleting)}
          detailKind="note"
          confirmLabel={t('secrets.delete')}
          cancelLabel={t('secrets.keep')}
          danger
          busy={busy}
          onCancel={() => setDeleting(null)}
          onConfirm={() => {
            const s = deleting;
            // 「AI 연결」의 키는 그 화면의 지우기와 같은 길로 — 비밀만 지우면 값 없는 연결 줄이 남는다.
            const key = keyRows.find((k) => k.secretId === s.id);
            setDeleting(null);
            if (keyLocked(s)) return;
            if (panel?.id === s.id) setPanel(null);
            if (open === s.id) setOpen(null);
            void run(s.id, () => (key ? getController().api.deleteExecKey(key.id) : getController().deleteSecret(s.id)))
              .then((ok) => { if (ok) { focusNext.current = 'list'; nudge((n) => n + 1); } });
          }}
        />
      )}
      {logOf && (
        <Overlay label={t('secrets.accessTitle', { name: logOf.title })} onClose={() => setLogOf(null)} align="center" className="w-[min(720px,calc(100vw-32px))]">
          <div className="flex max-h-[min(640px,calc(100vh-64px))] flex-col p-5" data-testid="secret-access-dialog">
            <h2 className="text-title font-semibold text-fg [overflow-wrap:anywhere]">{t('secrets.accessTitle', { name: logOf.title })}</h2>
            <p className="mt-1 break-keep text-meta text-fg-muted">{t('secrets.accessIntro')}</p>
            <div className="mt-3 min-h-0 flex-1 overflow-auto"><AccessPanel secretId={logOf.id} /></div>
            <div className="mt-4 flex justify-end"><Button variant="solid" onClick={() => setLogOf(null)}>{t('secrets.close')}</Button></div>
          </div>
        </Overlay>
      )}
    </SettingsPage>
  );
}

/**
 * 머리 설명은 한 줄(SettingsPage description), 나머지는 「어떻게 지켜지나」를 눌러야 펼친다(designer 시안 v1 #5).
 * 패널마다 붙어 있던 설명 문단(grantsNote)도 여기로 모였다.
 */
function HelpToggle({ on, onToggle }: { on: boolean; onToggle(): void }) {
  const t = useT();
  // 설명 문장 끝에 붙는다(designer n8) — 따로 줄을 차지하면 위아래 여백만 커진다.
  return (
    <button type="button" aria-expanded={on} data-testid="secrets-help-toggle"
      className="text-fg-muted underline decoration-dotted underline-offset-2 hover:text-fg"
      onClick={onToggle}>{t('secrets.helpToggle')}</button>
  );
}

function SecretsHelp() {
  const t = useT();
  return (
    <ul className="mb-4 list-disc space-y-0.5 break-keep rounded-card bg-surface-sunken py-2.5 pl-8 pr-3.5 text-meta text-fg-muted" data-testid="secrets-help">
      <li>{t('secrets.help1')}</li>
      <li>{t('secrets.help2')}</li>
      <li>{t('secrets.help3')}</li>
    </ul>
  );
}

/** 서버 거절 코드 → 사람 말. 값은 되비추지 않는다(서버 메시지에도 값은 없다). */
function useExplain() {
  const t = useT();
  return (err: unknown): string => {
    if (err instanceof ApiError) {
      switch (err.code) {
        case 'name_taken': return t('secrets.errNameTaken');
        case 'secret_in_description': return t('secrets.errInDescription');
        case 'bad_value': return t('secrets.errBadValue');
        case 'secret_store_disabled': return t('secrets.disabled');
        case 'owner_only': return t('secrets.errOwnerOnly');
        case 'not_own_agent': return t('secrets.errNotOwnAgent');
        case 'secret_expired': return t('secrets.errExpired');
        case 'not_assigned': return t('secrets.errNotAssigned');
        case 'operator_not_allowed': return t('secrets.errDevice');
        default: break;
      }
      if (err.status === 403) return t('secrets.errForbidden');
    }
    return t('secrets.errFailed', { reason: errorText(err, t) });
  };
}

/** 값 칸 — 텍스트는 가린 입력, 파일은 고르기. 상위가 받는 것은 서버 몸체 그대로다. */
function ValueInput({ kind, value, onValue, onFile, disabled }: {
  kind: 'text' | 'file'; value: string; onValue(v: string): void; onFile(f: File | null): void; disabled?: boolean;
}) {
  const t = useT();
  if (kind === 'text') {
    return (
      <input
        type="password"
        // `off` 는 password 칸에서 엔진이 무시한다 — 비밀번호 관리자의 저장·채우기 제안을 줄이는 값은 이것이다.
        autoComplete="new-password"
        spellCheck={false}
        aria-label={t('secrets.value')}
        className="w-full rounded border border-border bg-field px-3 py-2 font-mono text-fg"
        value={value}
        disabled={disabled}
        onChange={(e) => onValue(e.target.value)}
      />
    );
  }
  return (
    <input
      type="file"
      aria-label={t('secrets.file')}
      className="text-meta text-fg"
      disabled={disabled}
      onChange={(e) => onFile(e.target.files?.[0] ?? null)}
    />
  );
}

type CreateBody = Parameters<ReturnType<typeof getController>['createSecret']>[0];

function CreateForm({ busy, dirty, error, onSubmit, onCancel }: { busy: boolean; dirty: RefObject<boolean>; error: string | null; onSubmit(b: CreateBody): Promise<void>; onCancel(): void }) {
  const t = useT();
  const [name, setName] = useState('');
  const [kind, setKind] = useState<'text' | 'file'>('text');
  const [value, setValue] = useState('');
  const [file, setFile] = useState<File | null>(null);
  const [description, setDescription] = useState('');
  const [expiry, setExpiry] = useState<Expiry>('90d');
  const [date, setDate] = useState('');

  useEffect(() => { dirty.current = name !== '' || value !== '' || file !== null || description !== ''; return () => { dirty.current = false; }; }, [dirty, name, value, file, description]);

  const nameBad = name !== '' && !NAME_RE.test(name);
  const tooBig = kind === 'file' ? (file?.size ?? 0) > MAX_BYTES : new TextEncoder().encode(value).length > MAX_BYTES;
  const hasValue = kind === 'file' ? file !== null : value !== '';
  const ready = NAME_RE.test(name) && hasValue && !tooBig && !(expiry === 'date' && !date);

  const submit = async () => {
    const body: CreateBody = {
      name, kind, description: description.trim(), expiresAt: expiryIso(expiry, date),
      ...(kind === 'text' ? { value } : { valueBase64: await fileToBase64(file as File), filename: (file as File).name }),
    };
    // 보낸 순간 값은 이 화면에서 지운다 — 실패해도 다시 붙여 넣게 한다(값을 상태에 오래 두지 않는다).
    setValue(''); setFile(null);
    await onSubmit(body);
  };

  return (
    <form className="space-y-4" data-testid="secret-create" onSubmit={(e) => { e.preventDefault(); if (!busy && ready) void submit(); }}>
      <Field label={t('secrets.name')} hint={nameBad ? t('secrets.nameBad') : t('secrets.nameHint')} tone={nameBad ? 'warning' : 'muted'}>
        <TextInput value={name} onChange={(v) => setName(v.trim())} placeholder="api-token" disabled={busy} />
      </Field>
      <div>
        <span className="mb-1 block font-medium text-fg">{t('secrets.kind')}</span>
        <ChoiceSeg label={t('secrets.kind')} value={kind} onChange={(v) => { setKind(v as 'text' | 'file'); setValue(''); setFile(null); }}
          options={[{ value: 'text', label: t('secrets.kindText') }, { value: 'file', label: t('secrets.kindFile') }]} />
      </div>
      <Field label={kind === 'text' ? t('secrets.value') : t('secrets.file')} hint={tooBig ? t('secrets.tooBig') : kind === 'text' ? `${t('secrets.valueHint')} ${t('secrets.multilineHint')}` : t('secrets.fileHint')} tone={tooBig ? 'warning' : 'muted'}>
        <ValueInput kind={kind} value={value} onValue={setValue} onFile={setFile} disabled={busy} />
      </Field>
      <Field label={t('secrets.descriptionLabel')} hint={t('secrets.descriptionHint')}>
        <TextInput value={description} onChange={setDescription} disabled={busy} />
      </Field>
      <div>
        <span className="mb-1 block font-medium text-fg">{t('secrets.expiry')}</span>
        <ChoiceSeg label={t('secrets.expiry')} value={expiry} onChange={(v) => setExpiry(v as Expiry)} options={[
          { value: 'none', label: t('secrets.expiryNone') }, { value: '30d', label: t('secrets.expiry30d') },
          { value: '90d', label: t('secrets.expiry90d') }, { value: 'date', label: t('secrets.expiryDate') },
        ]} />
        {expiry === 'date' && (
          <input type="date" aria-label={t('secrets.expiryDate')} className="mt-1 rounded border border-border bg-field px-2 py-1 text-meta text-fg"
            value={date} onChange={(e) => setDate(e.target.value)} disabled={busy} />
        )}
      </div>
      {error && <RowNote testId="secrets-error">{error} {!hasValue && t('secrets.valueCleared')}</RowNote>}
      <div className="flex justify-end gap-2">
        <Button onClick={onCancel} disabled={busy}>{t('secrets.cancel')}</Button>
        <Button type="submit" variant="solid" disabled={busy || !ready} ariaBusy={busy}>{t('secrets.confirmAdd')}</Button>
      </div>
    </form>
  );
}

/** 메뉴에서 연 칸 — 서면 첫 조작으로 포커스를 옮긴다. 메뉴의 단추에 남으면 열린 줄 모른다. */
function useFocusFirst(selector: string) {
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => { root.current?.querySelector<HTMLElement>(selector)?.focus(); }, [selector]);
  return root;
}

function ReplaceForm({ secret, busy, onSubmit, onCancel }: {
  secret: SecretView; busy: boolean; onSubmit(b: { value?: string; valueBase64?: string }): Promise<void>; onCancel(): void;
}) {
  const t = useT();
  const [value, setValue] = useState('');
  const [file, setFile] = useState<File | null>(null);
  const root = useFocusFirst('input');
  const tooBig = secret.kind === 'file' ? (file?.size ?? 0) > MAX_BYTES : new TextEncoder().encode(value).length > MAX_BYTES;
  const ready = (secret.kind === 'file' ? file !== null : value !== '') && !tooBig;
  const submit = async () => {
    const body = secret.kind === 'text' ? { value } : { valueBase64: await fileToBase64(file as File) };
    setValue(''); setFile(null);
    await onSubmit(body);
  };
  return (
    <div ref={root} className="space-y-3 rounded-row bg-surface-sunken px-3 py-2.5" data-testid="secret-replace">
      <Field label={t('secrets.newValue')} hint={tooBig ? t('secrets.tooBig') : secret.kind === 'text' ? `${t('secrets.replaceHint')} ${t('secrets.multilineHint')}` : t('secrets.replaceHint')} tone={tooBig ? 'warning' : 'muted'}>
        <ValueInput kind={secret.kind} value={value} onValue={setValue} onFile={setFile} disabled={busy} />
      </Field>
      <div className="flex justify-end gap-2">
        <Button onClick={onCancel} disabled={busy}>{t('secrets.cancel')}</Button>
        <Button variant="solid" onClick={() => void submit()} disabled={busy || !ready}>{t('secrets.confirmReplace')}</Button>
      </div>
    </div>
  );
}

/**
 * 만료 바꾸기 — 늘리기·줄이기·만료 없음. 만든 때와 같은 고르개를 쓰되 지금 값에서 시작한다(만료 없음이면 「없음」,
 * 있으면 그 날짜). 30·90일은 오늘부터 센다. 지난 날짜는 고르지 못한다 — 바로 끊으려면 지우기가 있다.
 * 만료는 읽을 때마다 서버가 재므로 늘리면 다음 턴부터 다시 받는다(부여를 다시 허락할 필요 없음).
 */
function ExpiryForm({ secret, busy, onSubmit, onCancel }: {
  secret: SecretView; busy: boolean; onSubmit(expiresAt: string | null): Promise<void>; onCancel(): void;
}) {
  const t = useT();
  const currentMs = secret.expiresAt === null ? null : Date.parse(secret.expiresAt);
  const expired = currentMs !== null && currentMs <= Date.now();
  const today = localDay(Date.now());
  const root = useFocusFirst('[role="radio"][aria-checked="true"]');
  const [expiry, setExpiry] = useState<Expiry>(currentMs === null ? 'none' : 'date');
  // 이미 지났으면 날짜 칸을 비워 둔다 — 지난 날짜를 그대로 저장하는 일이 없게.
  const [date, setDate] = useState(currentMs === null || expired ? '' : localDay(currentMs));
  const next = expiryIso(expiry, date);
  const unchanged = expiry === 'none' ? currentMs === null
    : expiry === 'date' && currentMs !== null && date === localDay(currentMs);
  const ready = !(expiry === 'date' && (!date || date < today)) && !unchanged;
  return (
    <div ref={root} className="space-y-3 rounded-row bg-surface-sunken px-3 py-2.5" data-testid="secret-expiry-form">
      <div>
        <span className="mb-1 block font-medium text-fg">{t('secrets.expiry')}</span>
        <ChoiceSeg label={t('secrets.expiry')} value={expiry} onChange={(v) => setExpiry(v as Expiry)} options={[
          { value: 'none', label: t('secrets.expiryNone') }, { value: '30d', label: t('secrets.expiry30d') },
          { value: '90d', label: t('secrets.expiry90d') }, { value: 'date', label: t('secrets.expiryDate') },
        ]} />
        {expiry === 'date' && (
          <input type="date" aria-label={t('secrets.expiryDate')} className="mt-1 rounded border border-border bg-field px-2 py-1 text-meta text-fg"
            value={date} min={today} onChange={(e) => setDate(e.target.value)} disabled={busy} data-testid="secret-expiry-date" />
        )}
        <p className="mt-1 text-meta text-fg-subtle">{t(expired ? 'secrets.changeExpiryHintExpired' : 'secrets.changeExpiryHint')}</p>
      </div>
      <div className="flex justify-end gap-2">
        <Button onClick={onCancel} disabled={busy}>{t('secrets.cancel')}</Button>
        <Button variant="solid" onClick={() => void onSubmit(next)} disabled={busy || !ready}>{t('secrets.confirmExpiry')}</Button>
      </div>
    </div>
  );
}

/** 파일로 받을 에이전트(`secret.mount`). 부여는 소유자만 — 서버 owner_only 와 같다. */
/**
 * 에이전트가 만든 비밀의 배지(security L2). 지금 값을 에이전트가 정했으면 「값을 @x 가 정함」(보통 표지 — 경고는 다른 에이전트에게
 * 줄 때 나온다), 사람이 값을 바꿨으면 「@x 가 만듦」만. 사람이 만든 비밀·옛 서버(칸 없음)는 아무것도 그리지 않는다.
 */
export function AgentMadeBadge({ secret }: { secret: Pick<SecretView, 'createdByAgentId' | 'valueSetByAgentId'> }) {
  const t = useT();
  const nameOf = useNames();
  if (secret.valueSetByAgentId) {
    return (
      <span data-testid="secret-value-by-agent" title={t('secrets.valueByAgentTitle', { name: nameOf(secret.valueSetByAgentId) })}>
        <Tag wrap>{t('secrets.valueByAgent')}</Tag>
      </span>
    );
  }
  if (secret.createdByAgentId) {
    return <span data-testid="secret-by-agent"><Tag wrap>{t('secrets.byAgent', { name: nameOf(secret.createdByAgentId) })}</Tag></span>;
  }
  return null;
}

/** 한국어 주격 조사 — 받침이 있으면 「이」, 없으면 「가」(「지시문이」·「작업 디렉터리가」). 한글이 아니면 「가」. */
function josa(word: string): string {
  const c = word.charCodeAt(word.length - 1);
  return c >= 0xac00 && c <= 0xd7a3 && (c - 0xac00) % 28 !== 0 ? '이' : '가';
}

/** 바뀐 칸 이름을 사람 말로. 모르는 칸은 이름 그대로 둔다. */
function fieldLabel(t: ReturnType<typeof useT>, f: string): string {
  const key = `secrets.field.${f}`;
  const v = t(key as Parameters<typeof t>[0]);
  return v === key ? f : v;
}

/**
 * 정지 사유를 사람 말로(designer 시안 v1 ②). 바뀐 칸은 둘까지 잇고 셋부터는 「지시문 외 2개」. 바뀐 칸 기록이 없는 줄
 * (#1499 앞에 멈춘 줄)은 「에이전트 설정이 바뀜」. 모르는 사유는 원문 그대로.
 */
export function pausedReason(t: ReturnType<typeof useT>, locale: string, g: Pick<SecretGrantView, 'suspendReason' | 'changedFields'>): string {
  switch (g.suspendReason) {
    case 'definition_changed': {
      const fields = (g.changedFields ?? []).map((f) => fieldLabel(t, f));
      if (fields.length === 0) return t('secrets.pausedDefinition');
      // 둘은 한국어는 「·」, 그 밖은 「 and 」로 잇는다(designer n1).
      const text = fields.length <= 2 ? fields.join(locale === 'ko' ? '·' : ' and ') : t('secrets.pausedFieldsMore', { first: fields[0]!, n: String(fields.length - 1) });
      // 조사는 한국어만 붙인다 — 다른 사전도 같은 자리표시자를 써야 해서(i18n 시험) 빈 값으로 넘긴다.
      return t('secrets.pausedFields', { fields: text, josa: locale === 'ko' ? josa(text) : '' });
    }
    case 'assignment_changed': return t('secrets.pausedAssignment');
    case 'agent_disabled': return t('secrets.pausedDisabled');
    case 'allow_removed': return t('secrets.pausedAllowRemoved');
    default: return g.suspendReason ?? '';
  }
}

function GrantsPanel({ secret, canGrant, expiredMine, onChanged, onOpenAgent }: {
  secret: SecretView; canGrant: boolean; expiredMine: boolean; onChanged(): Promise<void>; onOpenAgent?: (agentId: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const channels = useActiveStore((s) => s.channels);
  const [rows, setRows] = useState<SecretGrantView[] | 'loading' | 'error'>('loading');
  const [agentId, setAgentId] = useState('');
  const [operator, setOperator] = useState<'current' | 'any'>('current');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<SecretGrantView | null>(null);
  // [다시 허락] 확인창. `again` 은 창을 연 사이 또 바뀌어 서버가 409 changed_since·state_changed 를 준 뒤 새 목록으로 다시 연 것.
  const [reapproving, setReapproving] = useState<{ grant: SecretGrantView; again: boolean; error: string | null } | null>(null);
  const [reapproved, setReapproved] = useState<string | null>(null);
  // 다시 허락했더니 서버의 답에 적힌 기기가 허락의 기기와 다른 줄. 주인이 알아야 해서 저절로 사라지지 않는다.
  // `id` 는 옮겨 간 기기다 — 그 뒤 기기를 바꿔 새로 주면 허락의 id 는 그대로라, 목록의 기기와 같을 때만 보인다.
  const [movedTo, setMovedTo] = useState<Record<string, { id: string; name: string | null }>>({});
  const explain = useExplain();

  const load = useCallback(async () => {
    try { setRows(await getController().listSecretGrants(secret.id)); } catch { setRows('error'); }
  }, [secret.id]);
  useEffect(() => { void load(); }, [load]);

  const run = async (fn: () => Promise<void>, why?: (e: unknown) => string | null) => {
    setBusy(true); setError(null);
    try { await fn(); await load(); await onChanged(); } catch (e) { setError(why?.(e) ?? explain(e)); } finally { setBusy(false); }
  };
  const handle = (id: string) => accounts[id]?.handle ?? id.slice(0, 8);
  const nameOf = useNames();
  const me = useActiveStore((s) => s.me);
  const owner = canGrant || expiredMine;
  useEffect(() => {
    if (!reapproved) return;
    const h = setTimeout(() => setReapproved(null), 2000);
    return () => clearTimeout(h);
  }, [reapproved]);

  const reapprove = async (g: SecretGrantView) => {
    setBusy(true);
    setReapproving((r) => r && { ...r, error: null });
    try {
      // 서버가 준 lastChangedAt 을 **가공 없이** 돌려보낸다 — 확인창에 보인 것까지만 승인된다(#1521 n1, security r2).
      const res = await getController().reapproveSecretGrant(secret.id, g.id, g.lastChangedAt ?? null);
      setReapproving(null);
      const movedId = g.operatorId && res.operatorId && res.operatorId !== g.operatorId ? res.operatorId : null;
      if (movedId) {
        // 이름은 나중에 채운다 — 이름을 못 읽어도 「옮겨졌다」는 말은 남아야 한다.
        setMovedTo((m) => ({ ...m, [g.id]: { id: movedId, name: null } }));
        void getController().operators().then((ops) => {
          const name = ops.find((o) => o.id === movedId)?.name;
          if (name) setMovedTo((m) => (m[g.id]?.id === movedId ? { ...m, [g.id]: { id: movedId, name } } : m));
        }).catch(() => undefined);
      } else {
        setMovedTo((m) => { const { [g.id]: _gone, ...rest } = m; return rest; });
        setReapproved(g.id);
      }
      await load(); await onChanged();
    } catch (e) {
      const code = e instanceof ApiError ? e.code : undefined;
      if (code === 'changed_since' || code === 'state_changed' || code === 'not_suspended') {
        // 목록을 다시 읽고, 아직 멈춰 있으면 새 내용으로 확인창을 다시 띄운다. 이미 풀렸으면(not_suspended) 조용히 닫는다.
        let fresh: SecretGrantView[] | null = null;
        try { fresh = await getController().listSecretGrants(secret.id); setRows(fresh); } catch { setRows('error'); }
        const next = fresh?.find((x) => x.id === g.id && x.suspendedAt);
        setReapproving(code !== 'not_suspended' && next ? { grant: next, again: true, error: null } : null);
        void onChanged();
      } else {
        const msg = code === 'secret_expired' ? t('secrets.reapproveErrExpired')
          : code === 'not_assigned' ? t('secrets.reapproveErrNotAssigned', { name: nameOf(g.agentId) })
          : code === 'operator_not_allowed' ? t('secrets.reapproveErrDevice', { name: nameOf(g.agentId) })
          : code === 'agent_disabled' ? t('secrets.reapproveErrDisabled')
          : explain(e);
        setReapproving((r) => r && { ...r, error: msg });
      }
    } finally { setBusy(false); }
  };
  // 비밀은 **내 에이전트**에게만 준다 — 서버도 남의 에이전트는 not_own_agent 로 거절한다(#1135 security M1).
  const agents = Object.values(accounts).filter((a) => a.kind === 'agent').sort((a, b) => a.handle.localeCompare(b.handle));
  const mineAgents = agents.filter((a) => a.ownerAccountId === me?.id);
  const grantedIds = new Set(Array.isArray(rows) ? rows.map((g) => g.agentId) : []);
  const notOwn = (g: SecretGrantView) => !!accounts[g.agentId] && accounts[g.agentId]!.ownerAccountId !== secret.ownerAccountId;
  const agentOff = (g: SecretGrantView) => !!accounts[g.agentId]?.disabled;

  return (
    <div className="mt-2" data-testid="secret-grants">
      {rows === 'loading' && <p className="mt-1 text-meta text-fg-muted">{t('secrets.loading')}</p>}
      {rows === 'error' && <p role="alert" className="mt-1 text-meta text-danger">{t('secrets.listFailed')}</p>}
      {Array.isArray(rows) && rows.length === 0 && <p className="mt-1 text-meta text-fg-subtle">{t('secrets.grantsNone')}</p>}
      {Array.isArray(rows) && rows.length > 0 && (
        <ul className="divide-y divide-border">
          {rows.map((g) => {
            const name = nameOf(g.agentId);
            const canReapprove = !!g.suspendedAt && owner && g.lastChangedAt !== undefined && !notOwn(g);
            return (
              <li key={g.id} className="flex flex-wrap items-center gap-x-3 gap-y-2 py-2.5" data-testid={`secret-grant-${handle(g.agentId)}`}>
                <Identity account={accounts[g.agentId]} className="h-5 w-5 text-[10px]" variant="avatar" />
                <div className="min-w-0 flex-[1_1_220px] break-keep [overflow-wrap:anywhere]">
                  <div className="font-medium text-fg">{name}</div>
                  <div className="text-meta text-fg-muted">
                    <span data-testid="secret-grant-scope">
                      {g.channelId ? `#${channels.find((c) => c.id === g.channelId)?.name ?? g.channelId.slice(0, 8)}` : t('secrets.allChannels')}
                    </span>{' · '}
                    <span data-testid="secret-grant-machine" title={g.operatorId ? t('secrets.boundOperatorTitle', { name }) : t('secrets.anyOperatorWarn')}>
                      {g.operatorId ? t('secrets.boundOperator') : t('secrets.anyOperator')}
                    </span>{' · '}
                    {t('secrets.grantedOn', { when: new Date(g.grantedAt).toLocaleDateString(locale) })}
                  </div>
                  {g.suspendedAt && (
                    <div data-testid="secret-grant-paused" title={t('secrets.pausedAt', { when: new Date(g.suspendedAt).toLocaleString(locale) })}>
                      <Mark kind="attention">{t('secrets.suspended', { reason: pausedReason(t, locale, g) })}</Mark>
                    </div>
                  )}
                  {!g.suspendedAt && reapproved === g.id && <div role="status" data-testid="secret-grant-reapproved"><Mark kind="ok">{t('secrets.reapproved')}</Mark></div>}
                  {!g.suspendedAt && movedTo[g.id] && movedTo[g.id]!.id === g.operatorId && (
                    <div role="alert" data-testid="secret-grant-moved">
                      <Mark kind="attention">{t('secrets.reapprovedMoved', { machine: movedTo[g.id]!.name ?? t('secrets.machineOther') })}</Mark>
                    </div>
                  )}
                  {/* #1156 앞에 생긴 옛 줄: 받는 에이전트의 소유자가 비밀 주인과 다르면 서버가 reveal 을 not_own_agent 로 막는다. */}
                  {notOwn(g) && <div data-testid={`secret-grant-not-own-${handle(g.agentId)}`}><Mark kind="off">{t('secrets.notOwnBlocked')}</Mark></div>}
                  {canReapprove && agentOff(g) && (
                    <div className="text-meta text-fg-muted" data-testid="secret-grant-off-hint">
                      {t('secrets.reapproveDisabledHint')}
                      {onOpenAgent && <> <button type="button" className="font-medium text-fg underline" onClick={() => onOpenAgent(g.agentId)}>{t('secrets.openAgentSettings')}</button></>}
                    </div>
                  )}
                </div>
                <div className="ml-auto flex flex-wrap justify-end gap-2 [&_button]:whitespace-nowrap">
                  {/* [다시 허락]은 소유자만, 그리고 lastChangedAt 을 싣는 서버(#1521)일 때만 — 옛 서버 앞에서는 「본 것만 승인」을
                      지킬 수 없다. 꺼진 에이전트는 서버가 409 를 주므로 끄고 까닭을 줄에 적는다. */}
                  {canReapprove && (
                    <Button variant="solid" disabled={busy || agentOff(g)} ariaLabel={t('secrets.reapproveAria', { name })} testId={`secret-grant-reapprove-${handle(g.agentId)}`}
                      onClick={() => { setError(null); setReapproving({ grant: g, again: false, error: null }); }}>{t('secrets.reapprove')}</Button>
                  )}
                  <Button disabled={busy} ariaLabel={t('secrets.revokeAria', { name })} onClick={() => setRevoking(g)}>{t('secrets.revoke')}</Button>
                </div>
              </li>
            );
          })}
        </ul>
      )}
      {canGrant ? (
        <div className="mt-2">
          {/* 열 때 계정 디렉터리를 다시 읽는다(5초 간격 제한) — 다른 기기·에이전트가 만든 에이전트는 이벤트가 없어 스토어에
              늦게 든다(10-23 「My agents · 0」). 이 앱에서 만든 것은 `createAgent` 가 이미 다시 읽었다. */}
          <SecretAgentPicker candidates={mineAgents} granted={grantedIds} disabled={busy}
            onOpen={() => { void Promise.resolve().then(() => getController().refreshAccounts()).catch(() => undefined); }}
            onPick={(id) => { setAgentId(id); setOperator('current'); setError(null); }} />
          {agentId && (
            <GrantConfirm
              secret={secret}
              agent={accounts[agentId]}
              nameOf={nameOf}
              operator={operator}
              onOperator={setOperator}
              busy={busy}
              onCancel={() => setAgentId('')}
              onGive={() => void run(async () => {
                await getController().putSecretGrant(secret.id, { agentId, channelId: null, operator });
                setAgentId('');
              }, (e) => (accounts[agentId]?.disabled && e instanceof ApiError && e.code === 'operator_not_allowed' ? t('secrets.errDeviceAgentOff') : null))}
            />
          )}
        </div>
      ) : (
        // 내 비밀이 만료돼서 못 주는 것과 남의 비밀이라 못 주는 것은 고칠 길이 다르다(designer n3).
        <p className="mt-2 text-meta text-fg-subtle">{expiredMine ? t('secrets.grantExpiredMine') : t('secrets.grantOwnerOnly')}</p>
      )}
      {error && <p role="alert" className="mt-1 text-meta text-danger" data-testid="secret-grants-error">{error}</p>}
      {reapproving && (
        <ReapproveDialog
          secret={secret}
          grant={reapproving.grant}
          again={reapproving.again}
          error={reapproving.error}
          busy={busy}
          nameOf={nameOf}
          channelName={(id) => channels.find((c) => c.id === id)?.name ?? id.slice(0, 8)}
          onOpenAgent={onOpenAgent}
          onCancel={() => setReapproving(null)}
          onConfirm={() => void reapprove(reapproving.grant)}
        />
      )}
      {revoking && (
        <ConfirmDialog
          title={t('secrets.revokeTitle', { agent: nameOf(revoking.agentId), name: secret.name })}
          detail={t('secrets.revokeDetail')}
          detailKind="note"
          confirmLabel={t('secrets.revoke')}
          cancelLabel={t('secrets.cancel')}
          danger
          busy={busy}
          onCancel={() => setRevoking(null)}
          onConfirm={() => { const g = revoking; setRevoking(null); void run(() => getController().deleteSecretGrant(secret.id, g.id)); }}
        />
      )}
    </div>
  );
}

/**
 * [다시 허락] 확인창(designer 시안 v1 ③). 「바뀐 에이전트를 다시 믿는다」는 판단이라 한 번 멈춰 보여 준다 — 위험 조작이
 * 아니라 주 버튼. 멈춘 뒤 바뀐 칸(이름만 — 지시문 본문 같은 값은 서버도 주지 않는다), 범위 그대로 한 줄, 기기에 묶인 줄이면
 * **어느 기기에 묶여 있는지 이름**. 다시 허락해도 기기는 바뀌지 않는다. 이름은 `GET /operators` 에서 찾고, 못 찾으면
 * 「처음에 준 기기」로 쓴다. 지금 기본 기기가 허락의 기기와 다르면 거기서는 못 받는다고 한 줄 더 말한다.
 */
function ReapproveDialog({ secret, grant, again, error, busy, nameOf, channelName, onOpenAgent, onCancel, onConfirm }: {
  secret: SecretView; grant: SecretGrantView; again: boolean; error: string | null; busy: boolean;
  nameOf(id: string): string; channelName(id: string): string; onOpenAgent?: (agentId: string) => void;
  onCancel(): void; onConfirm(): void;
}) {
  const t = useT();
  const locale = useLocale();
  const [machine, setMachine] = useState<{ op: OperatorView | null; ops: OperatorView[] } | null>(null);
  useEffect(() => {
    if (!grant.operatorId) return;
    let live = true;
    void getController().operators().then((ops) => {
      if (live) setMachine({ op: ops.find((o) => o.id === grant.operatorId) ?? null, ops });
    // 읽기가 실패하면 「…」에 멈추지 말고 「처음에 준 기기」로 떨어진다(security n3) — 이름을 모른다는 것을 숨기지 않는다.
    }).catch(() => { if (live) setMachine({ op: null, ops: [] }); });
    return () => { live = false; };
  }, [grant.operatorId]);
  // 기본 기기는 따로 읽는다 — 이것이 실패해도 허락의 기기 이름은 보여야 한다. 못 읽었거나 배정이 없으면 안내를 뺀다.
  const [defaultId, setDefaultId] = useState<string | null>(null);
  useEffect(() => {
    if (!grant.operatorId) return;
    let live = true;
    void getController().listAgents().then((agents) => {
      if (live) setDefaultId(agents.find((a) => a.id === grant.agentId)?.assignment?.operatorId ?? null);
    }).catch(() => { if (live) setDefaultId(null); });
    return () => { live = false; };
  }, [grant.agentId, grant.operatorId]);
  const fields = grant.changedFields ?? [];
  const channels = grant.channelId ? `#${channelName(grant.channelId)}` : t('secrets.allChannels');
  // 읽는 동안은 「…」 — 「처음에 준 기기」가 먼저 보였다가 이름으로 바뀌지 않게(designer n2). 못 찾으면 그 말로.
  const machineName = machine === null ? '…' : machine.op?.name ?? t('secrets.reapproveMachineUnknown');
  const otherDefault = machine && grant.operatorId && defaultId && defaultId !== grant.operatorId
    ? machine.ops.find((o) => o.id === defaultId)?.name ?? '' : null;
  const [pre, post] = (grant.operatorId
    ? t('secrets.reapproveBind', { channels, machine: '\u0001' })
    : t('secrets.reapproveAny', { channels })).split('\u0001');
  const detail = (
    <div className="flex flex-col gap-2.5 text-meta" data-testid="secret-reapprove-detail">
      {again && <p role="alert" className="text-warning" data-testid="secret-reapprove-again">{t('secrets.reapproveChangedAgain')}</p>}
      <div>
        <div className="mb-1 text-fg-subtle">
          {grant.lastChangedAt ? t('secrets.reapproveChangedAt', { when: new Date(grant.lastChangedAt).toLocaleString(locale) }) : t('secrets.reapproveChanged')}
        </div>
        {fields.length > 0 ? (
          <div className="flex flex-wrap gap-1.5" data-testid="secret-reapprove-fields">
            {fields.map((f) => <span key={f} className="rounded-sm bg-surface-sunken px-1.5 font-semibold text-fg">{fieldLabel(t, f)}</span>)}
          </div>
        ) : (
          <p className="text-fg-muted" data-testid="secret-reapprove-norecord">
            {grant.suspendReason === 'definition_changed' ? t('secrets.reapproveNoRecord') : pausedReason(t, locale, grant)}
          </p>
        )}
      </div>
      <div>
        <div className="mb-1 text-fg-subtle">{t('secrets.reapproveScope')}</div>
        <p className="text-fg" data-testid="secret-reapprove-scope">
          {pre}
          {post !== undefined && (
            <>
              <span className="font-mono font-medium">{machineName}</span>
              {post}
            </>
          )}
        </p>
        {otherDefault !== null && (
          <p className="mt-1 text-fg-muted" data-testid="secret-reapprove-default-differs">{otherDefault ? t('secrets.reapproveDefaultDiffers', { machine: otherDefault }) : t('secrets.reapproveDefaultDiffersUnknown')}</p>
        )}
      </div>
      <p className="rounded-row bg-surface-sunken px-2.5 py-2 text-fg-muted">{t('secrets.reapproveNote')}</p>
      {onOpenAgent && (
        <button type="button" className="self-start text-link hover:underline" data-testid="secret-reapprove-open-agent"
          onClick={() => { onCancel(); onOpenAgent(grant.agentId); }}>{t('secrets.openAgentSettings')} ↗</button>
      )}
    </div>
  );
  return (
    <ConfirmDialog
      title={t('secrets.reapproveTitle', { agent: nameOf(grant.agentId), name: secret.name })}
      detail={detail}
      detailKind="note"
      confirmLabel={t('secrets.reapprove')}
      cancelLabel={t('secrets.cancel')}
      solid
      busy={busy}
      error={error}
      onCancel={onCancel}
      onConfirm={onConfirm}
    />
  );
}

/**
 * 에이전트를 고른 뒤의 **확인 줄**(designer 시안 v1 #1·#4). 고르기 전에는 경고가 없다 — 주황 큰 글이 늘 떠 있으면
 * 아무도 읽지 않는다. 고른 뒤 [주기] 바로 위에서 한 줄 회색으로 말하고 「모든 스레드」만 강조한다.
 * 어느 오퍼레이터든을 고르면 한 줄 덧붙인다. 에이전트가 값을 정한 비밀의 안내(`adoptNote`)·경고(`widenWarn`,
 * security L2)는 그대로 — 그 경고만 주황으로 남는다.
 */
function GrantConfirm({ secret, agent, nameOf, operator, onOperator, busy, onCancel, onGive }: {
  secret: SecretView; agent: AccountView | undefined; nameOf(id: string): string;
  operator: 'current' | 'any'; onOperator(v: 'current' | 'any'): void;
  busy: boolean; onCancel(): void; onGive(): void;
}) {
  const t = useT();
  const agentId = agent?.id ?? '';
  const h = nameOf(agentId);
  // 「모든 스레드」 강조: 문장을 자리표시로 쪼개 그 낱말만 굵게 — 번역마다 낱말 자리가 달라도 된다.
  const [before, after] = t('secrets.allChannelsNote', { name: h, all: '\u0001' }).split('\u0001');
  const valueBy = secret.valueSetByAgentId;
  const radios = useRef<Partial<Record<'current' | 'any', HTMLButtonElement | null>>>({});
  // 고른 뒤 초점은 세그먼트의 골라진 칸으로(designer n1) — [주기] 로 보내면 Enter 한 번에 줘 버린다.
  useEffect(() => { radios.current[operator]?.focus(); }, [agentId]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <div className="mt-2 rounded-row bg-surface-sunken px-3 py-2.5" data-testid="secret-grant-confirm">
      <div className="flex flex-wrap items-center gap-2 text-meta">
        <Identity account={agent} className="h-5 w-5 text-[10px]" variant="avatar" />
        <span className="font-medium text-fg">{t('secrets.grantTo', { name: h })}</span>
        <div role="radiogroup" aria-label={t('secrets.grantOperator')} className="inline-flex max-w-full flex-wrap gap-px overflow-hidden rounded-row border border-border-strong bg-border"
          onKeyDown={(e) => {
            // 라디오 묶음은 ←→ 로 옮기고 Tab 한 번에 빠진다(designer n3) — 고른 칸만 tabIndex 0.
            if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight' && e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
            e.preventDefault();
            const next = operator === 'current' ? 'any' : 'current';
            onOperator(next);
            radios.current[next]?.focus();
          }}>
          {(['current', 'any'] as const).map((v) => (
            <button key={v} ref={(el) => { radios.current[v] = el; }} type="button" role="radio" aria-checked={operator === v} disabled={busy}
              tabIndex={operator === v ? 0 : -1}
              className={`flex-auto px-3 py-1 ${operator === v ? 'bg-state-active-surface font-semibold text-fg ring-2 ring-inset ring-state-active' : 'bg-surface-raised text-fg hover:bg-surface-hover'}`}
              title={v === 'current' ? t('secrets.boundOperatorTitle', { name: h }) : t('secrets.anyOperatorWarn')}
              onClick={() => onOperator(v)}>
              {operator === v && <span aria-hidden="true" className="text-state-active">✓ </span>}
              {v === 'current' ? t('secrets.operatorCurrent') : t('secrets.operatorAny')}
            </button>
          ))}
        </div>
      </div>
      <p className="mt-2 flex gap-1.5 text-meta text-fg-muted" data-testid="secret-grants-all-channels">
        <span aria-hidden="true">⚠</span>
        <span>{before}<strong className="font-medium text-warning">{t('secrets.allChannelsEmph')}</strong>{after}</span>
      </p>
      {operator === 'any' && (
        <p className="mt-1 flex gap-1.5 text-meta text-fg-muted" data-testid="secret-grant-any-warn">
          <span aria-hidden="true">⚠</span><span>{t('secrets.anyOperatorWarn')}</span>
        </p>
      )}
      {/* 에이전트가 값을 정한 비밀(security L2): 그 에이전트는 값을 안다 — 다른 에이전트에게 넓히기 전에 말한다. */}
      {valueBy && (
        <p className="mt-1 text-meta text-fg-subtle" data-testid="secret-adopt-note">{t('secrets.adoptNote', { name: nameOf(valueBy) })}</p>
      )}
      {valueBy && agentId !== valueBy && (
        <p role="alert" className="mt-1 text-meta text-warning" data-testid="secret-widen-warn">{t('secrets.widenWarn', { name: nameOf(valueBy) })}</p>
      )}
      {/* 경고를 다 읽은 뒤에 [주기] — 읽는 순서대로 버튼은 맨 끝(security #1266 n3). */}
      <div className="mt-2 flex justify-end gap-2" data-testid="secret-grant-actions">
        <Button onClick={onCancel} disabled={busy}>{t('secrets.cancel')}</Button>
        <Button variant="solid" onClick={onGive} disabled={busy} ariaBusy={busy}>{t('secrets.grant')}</Button>
      </div>
    </div>
  );
}

/**
 * 접근 기록의 「결과」를 사람 말로(designer n2). 서버 코드를 그대로 두지 않는다 — `api:<연결> <METHOD> <경로>` 는 API 호출로
 * 키를 건넨 줄(P3)이고, 나머지 거절 이유는 아는 것만 옮기고 모르는 것은 코드 그대로 둔다.
 */
function accessText(t: ReturnType<typeof useT>, r: SecretAccessView): string {
  if (r.result === 'granted' && r.action) {
    return r.action === 'copy' ? t('secrets.accessCopied') : r.action === 'download' ? t('secrets.accessDownloaded') : t('secrets.accessViewed');
  }
  if (r.result === 'granted') {
    if (r.reason?.startsWith('api:')) return t('secrets.accessApi', { what: r.reason.slice(4) });
    return t('secrets.accessMounted');
  }
  const known: Record<string, string> = {
    not_granted: t('secrets.why.notGranted'), wrong_channel: t('secrets.why.wrongChannel'), wrong_operator: t('secrets.why.wrongOperator'),
    grant_suspended: t('secrets.why.suspended'), secret_expired: t('secrets.why.expired'), rate_limited: t('secrets.why.rateLimited'),
    lease_invalid: t('secrets.why.lease'), not_own_agent: t('secrets.why.notOwnAgent'), owner_inactive: t('secrets.why.ownerInactive'),
    step_up_required: t('secrets.why.stepUp'),
    operator_not_allowed: t('secrets.why.deviceNotRunning'), device_check_failed: t('secrets.why.deviceUnchecked'), key_device: t('secrets.why.keyDevice'),
    exec_entered: t('secrets.why.execEntered'),
  };
  return t('secrets.accessDenied', { why: (r.reason && known[r.reason]) ?? r.reason ?? '?' });
}

/**
 * 같은 사람·같은 기기·같은 IP 의 **연달아 나온** 「막힘(잠금 해제 안 됨)」 줄을 한 줄로 접는다(designer, #1253 n1 뒤에도
 * 잠긴 채 두드리면 403 마다 한 줄이 남는다). 기록은 그대로이고 화면만 접는다. 목록은 최신이 위다.
 */
export type AccessRowView = SecretAccessView & { count: number; firstAt: string };
export function foldAccessRows(rows: SecretAccessView[]): AccessRowView[] {
  const out: AccessRowView[] = [];
  for (const r of rows) {
    const prev = out[out.length - 1];
    const foldable = r.result === 'denied' && r.reason === 'step_up_required' && !!r.actorAccountId;
    if (foldable && prev && prev.result === 'denied' && prev.reason === 'step_up_required'
      && prev.actorAccountId === r.actorAccountId && (prev.client ?? null) === (r.client ?? null)
      // client 는 앱의 자기 신고라, 검증된 단서인 ip 까지 같아야 접는다(security #1261 n5). 소유자 아니면 ip 는 둘 다 null.
      && (prev.ip ?? null) === (r.ip ?? null)) {
      prev.count += 1; prev.firstAt = r.at;
      continue;
    }
    out.push({ ...r, count: 1, firstAt: r.at });
  }
  return out;
}

function AccessPanel({ secretId }: { secretId: string }) {
  const t = useT();
  const locale = useLocale();
  const nameOf = useNames();
  const channels = useActiveStore((s) => s.channels);
  const meId = useActiveStore((s) => s.me?.id ?? null);
  const [rows, setRows] = useState<SecretAccessView[] | 'loading' | 'error'>('loading');
  /** 누가: 에이전트면 @handle, 사람(소유자 보기)이면 @handle (나). */
  const who = (r: SecretAccessView): string => {
    if (r.agentId) return nameOf(r.agentId);
    if (r.actorAccountId) {
      const h = nameOf(r.actorAccountId);
      return r.actorAccountId === meId ? t('secrets.accessMe', { who: h }) : h;
    }
    return '—';
  };
  useEffect(() => {
    let live = true;
    getController().listSecretAccess(secretId).then((r) => { if (live) setRows(r); }, () => { if (live) setRows('error'); });
    return () => { live = false; };
  }, [secretId]);
  return (
    <div data-testid="secret-access">
      {rows === 'loading' && <p className="text-meta text-fg-muted">{t('secrets.loading')}</p>}
      {rows === 'error' && <p role="alert" className="text-meta text-danger">{t('secrets.listFailed')}</p>}
      {Array.isArray(rows) && rows.length === 0 && <p className="text-meta text-fg-subtle">{t('secrets.accessNone')}</p>}
      {Array.isArray(rows) && rows.length > 0 && (
        <table className="w-full text-left text-meta [&_td]:py-1 [&_th]:pb-1">
          <thead className="text-fg-subtle">
            <tr><th className="pr-3 font-medium">{t('secrets.accessAt')}</th><th className="pr-3 font-medium">{t('secrets.accessWho')}</th><th className="pr-3 font-medium">{t('secrets.accessWhere')}</th><th className="font-medium">{t('secrets.accessResult')}</th></tr>
          </thead>
          <tbody>
            {foldAccessRows(rows).map((r) => (
              <tr key={r.id} className="border-t border-border text-fg" data-testid={r.count > 1 ? 'secret-access-folded' : undefined}>
                <td className="pr-3">
                  {r.count > 1
                    ? `${new Date(r.firstAt).toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' })}–${new Date(r.at).toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' })}`
                    : new Date(r.at).toLocaleString(locale)}
                </td>
                <td className="pr-3">{who(r)}</td>
                <td className="pr-3" title={r.ip ?? undefined}>{r.channelId ? `#${channels.find((c) => c.id === r.channelId)?.name ?? r.channelId.slice(0, 8)}` : (r.client ?? '—')}</td>
                <td>
                  {r.result === 'denied' && r.actorAccountId
                    ? <Mark kind="off">{accessText(t, r)}{r.count > 1 ? ` ×${r.count}` : ''}</Mark>
                    : r.result === 'denied' ? <Mark kind="off" testId="secret-access-denied">{accessText(t, r)}</Mark> : accessText(t, r)}
                  {r.version !== null ? ` · v${r.version}` : ''}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      <p className="mt-1.5 text-meta text-fg-subtle">{t('secrets.accessNote')}</p>
    </div>
  );
}
