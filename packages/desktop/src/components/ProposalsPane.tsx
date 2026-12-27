import { useEffect, useRef, useState, type ReactNode } from 'react';
import type { CollabFileChange, CollabOp, CollabProposal, CollabRepoView } from '@harkroom/shared';
import { useActiveStore } from '../state/communities';
import { getController, type Controller } from '../state/controller';
import { sessionNumber } from '../lib/sessionEnd';
import {
  conflictPath, conflictPeers, conflictReason, countFor, decisionOutcome, isSoloDecision, keyTail, matchesFilter, missingCheck,
  opBlockedByRule, opKind, proposalChecks, proposalFiles, proposalKind, useCollabProposals, useCollabSession, validTime,
  type CollabFilter, type OpKind, type ProposalKind,
} from '../lib/collabProposals';
import { monthDayLabel, stampLabel, timeLabel } from '../lib/day';
import { useLocale, useT } from '../i18n/useT';
import type { MessageKey } from '../i18n';
import { Identity } from './Identity';
import { ActionButton } from './ui/ActionButton';
import { WarnGlyph } from './ui/glyphs';
import { EmptyState, ErrorState, LoadingState } from './ui/PaneState';

/**
 * 「변경 제안」 본문 화면(대화 쪽 시안 11판) — 목록과 자세히 보기. 자리는 「내 차례」와 같다: 채널 자리를 잠시 빌린다.
 *
 * **보기만 한다.** 승인·거부 단추를 두지 않는다. 줄 순서는 서버가 정한 것(막는 것이 위)을 그대로 쓴다.
 *
 * 제목·경로·검사 이름·까닭은 저장소 밖의 누구나 적을 수 있는 글이라 **글자로만** 그린다(마크다운·링크로 풀지 않는다).
 * 「통과」도 올린 쪽의 말이다 — 확인된 것처럼 색을 주지 않고 누가 올렸는지 함께 적는다.
 */

const KIND: Record<ProposalKind, { mark: string; tone: string }> = {
  need: { mark: '●', tone: 'border-accent bg-accent-surface text-accent-text' },
  rule: { mark: '⊠', tone: 'border-2 border-accent text-accent-text' },
  review: { mark: '◇', tone: 'border-dashed border-border-strong text-fg-muted' },
  open: { mark: '○', tone: 'border-state-active text-state-active' },
  accepted: { mark: '✓', tone: 'border-state-active bg-state-active-surface text-state-active' },
  rejected: { mark: '⊘', tone: 'border-border-strong bg-surface-sunken text-fg-muted' },
  unknown: { mark: '?', tone: 'border-dashed border-border-strong text-fg-muted' },
};
const OP: Record<OpKind, { mark: string; label: MessageKey }> = {
  accepted: { mark: '✓', label: 'collab.kind.accepted' },
  need: { mark: '●', label: 'collab.kind.need' },
  review: { mark: '◇', label: 'collab.kind.review' },
  rule: { mark: '⊠', label: 'collab.kind.rule' },
  waiting: { mark: '○', label: 'collab.op.waiting' },
  validating: { mark: '◐', label: 'collab.op.validating' },
  rejected: { mark: '⊘', label: 'collab.kind.rejected' },
  superseded: { mark: '↷', label: 'collab.op.superseded' },
  unknown: { mark: '?', label: 'collab.kind.unknown' },
};
const CHECK: Record<string, MessageKey> = {
  parse: 'collab.check.parse', typecheck: 'collab.check.typecheck', lint: 'collab.check.lint', unit_test: 'collab.check.unit_test',
  integration_test: 'collab.check.integration_test', benchmark: 'collab.check.benchmark', security_scan: 'collab.check.security_scan',
  api_compat: 'collab.check.api_compat',
};
const RESULT: Record<string, { mark: string; label: MessageKey; tone: string }> = {
  pass: { mark: '✓', label: 'collab.result.pass', tone: 'text-fg-muted' },
  fail: { mark: '✗', label: 'collab.result.fail', tone: 'text-accent-text' },
  partial: { mark: '◐', label: 'collab.result.partial', tone: 'text-accent-text' },
  not_run: { mark: '○', label: 'collab.result.not_run', tone: 'text-fg-muted' },
};
/** 서버가 준 낱말로 표를 찾는다. `constructor` 같은 낱말이 표 밖의 것을 집지 않게 자기 칸만 본다. */
const own = <T,>(table: Record<string, T>, key: string): T | undefined => (Object.hasOwn(table, key) ? table[key] : undefined);
const FILE: Record<CollabFileChange['change'], { mark: string; label: MessageKey; tone: string }> = {
  put: { mark: '＋', label: 'collab.file.put', tone: 'text-state-active' },
  edit: { mark: '±', label: 'collab.file.edit', tone: 'text-fg-muted' },
  delete: { mark: '－', label: 'collab.file.delete', tone: 'text-accent-text' },
  rename: { mark: '→', label: 'collab.file.rename', tone: 'text-fg-muted' },
};
const LINK = 'rounded-row text-sub text-state-active hover:underline';
type Actors = Record<string, string>;

/** 세션이 바뀌면 화면을 새로 세운다 — 고른 제안과 거르개가 다른 커뮤니티로 넘어가지 않게. */
export function ProposalsPane({ onOpenConnection }: { onOpenConnection: () => void }) {
  const session = useCollabSession();
  return <Pane key={session ? sessionNumber(session) : 'none'} session={session} onOpenConnection={onOpenConnection} />;
}

function Pane({ session, onOpenConnection }: { session: Controller | null; onOpenConnection: () => void }) {
  const t = useT();
  const locale = useLocale();
  const { snapshot, refresh } = useCollabProposals(session);
  const isAdmin = useActiveStore((s) => s.me?.isAdmin ?? false);
  const [filter, setFilter] = useState<CollabFilter>('open');
  const [picked, setPicked] = useState<{ repo: string; oid: string } | null>(null);
  /** 자세히 보기에서 돌아왔을 때 포커스를 되돌릴 줄. */
  const [returnTo, setReturnTo] = useState<string | null>(null);
  /** 겹친 상대에서 건너온 제안 — 누른 단추가 사라지므로 새 제목이 포커스를 받는다. */
  const [jumpedTo, setJumpedTo] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);
  const root = useRef<HTMLElement>(null);
  /** [다시 시도]를 눌렀고 아직 포커스를 옮기지 않았다. */
  const retried = useRef(false);

  const view = snapshot.kind === 'known' ? snapshot.view : null;
  const repos = view?.repos ?? [];
  const actors = view?.actors ?? {};
  const connected = view !== null && (view.configured ?? view.baseUrl !== null);
  const repo = picked && repos.find((r) => r.repo === picked.repo);
  const proposal = repo && repo.proposals.find((p) => p.intentOid === picked.oid);
  const checked = snapshot.kind === 'known' ? t('collab.checkedAt', { time: timeLabel(snapshot.checkedAt, locale) }) : null;

  const failed = snapshot.kind === 'unknown' || (snapshot.kind === 'known' && !!snapshot.failed);
  const retry = async () => {
    retried.current = true;
    setRetrying(true);
    await refresh();
    setRetrying(false);
  };
  // 성공하면 누른 버튼이 사라진다 — 갈 곳을 잃은 포커스를 화면(또는 제안)의 제목으로 옮긴다. 그사이 딴 데로 갔으면 두고 본다.
  useEffect(() => {
    if (!retried.current || retrying) return;
    retried.current = false;
    const doc = root.current?.ownerDocument;
    if (!failed && doc && (!doc.activeElement || doc.activeElement === doc.body)) root.current?.querySelector('h1')?.focus();
  }, [retrying, failed]);
  const retryButton = <ActionButton size="sm" busy={retrying} onClick={() => void retry()}>{t('collab.retry')}</ActionButton>;

  let body: ReactNode;
  if (snapshot.kind === 'checking') body = <LoadingState label={t('collab.loading')} />;
  else if (snapshot.kind === 'unknown') {
    body = <ErrorState frame="box" testId="collab-unknown" title={t('collab.loadFailed')} action={retryButton} raw={{ label: t('collab.raw'), text: snapshot.reason }} />;
  } else if (!connected) {
    // 「제안이 없다」와 「보고 있는 서버가 없다」는 다른 말이다.
    body = (
      <div data-testid="collab-no-server" className="rounded-card border border-border bg-surface-raised px-4 py-4">
        <h2 className="text-body font-semibold">{t('collab.off.title')}</h2>
        <p className="mt-1 text-sub text-fg-muted">{t('collab.off.body')}</p>
        <div className="mt-3">
          {isAdmin
            ? <ActionButton variant="solid" data-testid="collab-open-connection" onClick={onOpenConnection}>{t('collab.off.open')}</ActionButton>
            : <p className="text-sub text-fg-muted">{t('collab.off.member')}</p>}
        </div>
      </div>
    );
  } else if (repos.length > 0 && repos.every((r) => r.error)) {
    body = <ErrorState frame="box" testId="collab-unreachable" title={t('collab.unreachable')} detail={t('collab.unreachableNote')} action={retryButton} />;
  } else if (repo && proposal) {
    body = (
      <Detail
        key={proposal.intentOid} repo={repo} proposal={proposal} actors={actors}
        focusTitle={jumpedTo === proposal.intentOid}
        onOpen={(oid) => { setJumpedTo(oid); setPicked({ repo: repo.repo, oid }); }}
      />
    );
  } else {
    const nothing = repos.every((r) => !r.error && !r.proposals.some((p) => matchesFilter(p, filter)));
    body = (
      <>
        <div className="flex flex-wrap gap-1.5" role="group" aria-label={t('collab.filter.label')}>
          {(['open', 'done', 'all'] as const).map((f) => (
            <button
              key={f} type="button" data-testid={`collab-filter-${f}`} aria-pressed={filter === f} onClick={() => setFilter(f)}
              className={`rounded-full border px-3 py-1 text-sub ${filter === f ? 'border-state-active bg-state-active-surface font-semibold text-fg' : 'border-border-strong text-fg-muted hover:bg-surface-hover'}`}
            >
              {t(`collab.filter.${f}`, { count: countFor(repos, f) })}
            </button>
          ))}
        </div>
        {nothing
          ? <EmptyState testId="collab-empty" title={t(`collab.empty.${filter}`)} detail={t('collab.empty.hint')} />
          : repos.map((r) => (
            <RepoCard
              key={r.repo} repo={r} filter={filter} actors={actors} checked={checked} focusOid={returnTo} onFocused={() => setReturnTo(null)}
              onOpen={(oid) => setPicked({ repo: r.repo, oid })}
            />
          ))}
      </>
    );
  }

  const inDetail = !!proposal && connected;
  return (
    <main ref={root} data-testid="proposals-pane" className="flex min-w-0 flex-1 flex-col bg-surface">
      <header className="flex min-h-[47px] items-center gap-2 border-b border-border px-5 py-2">
        {inDetail
          ? <button type="button" autoFocus data-testid="collab-back" className={`${LINK} shrink-0`} onClick={() => { setReturnTo(picked!.oid); setJumpedTo(null); setPicked(null); }}>‹ {t('collab.title')}</button>
          : <h1 tabIndex={-1} className="shrink-0 text-name font-semibold outline-none">{t('collab.title')}</h1>}
        {/* 새로 받지 못했다는 말은 머리에 둔다 — 읽던 내용을 밀지 않고, 내려 읽는 중에도 보인다. */}
        {snapshot.kind === 'known' && snapshot.failed ? (
          <div role="status" data-testid="collab-stale" title={snapshot.failed} className="-my-1 ml-auto flex min-w-0 items-center gap-2 text-meta">
            <span className="shrink-0 text-warning"><WarnGlyph /></span>
            <span className="min-w-0 break-keep leading-tight">{t('collab.stale', { time: timeLabel(snapshot.checkedAt, locale) })}</span>
            {retryButton}
          </div>
        ) : inDetail && <span className="ml-auto shrink-0 text-meta text-fg-muted">{checked}</span>}
      </header>
      {/* 화면이 바뀌면 맨 위에서 시작한다 — 목록의 스크롤 자리를 물려받으면 제목이 가려진 채 열린다. */}
      <div key={inDetail ? picked!.oid : 'list'} className="min-h-0 flex-1 overflow-y-auto px-5 py-3.5">
        <div className="max-w-[960px]">
          {body}
        </div>
      </div>
    </main>
  );
}

function RepoCard({ repo, filter, actors, checked, focusOid, onFocused, onOpen }: {
  repo: CollabRepoView; filter: CollabFilter; actors: Actors; checked: string | null; focusOid: string | null; onFocused: () => void; onOpen: (oid: string) => void;
}) {
  const t = useT();
  const shown = repo.proposals.filter((p) => matchesFilter(p, filter));
  const note = (text: string, testId?: string) => <p data-testid={testId} className="border-t border-border px-4 py-2.5 text-sub text-fg-muted">{text}</p>;
  return (
    <section data-testid={`collab-repo-${repo.repo}`} aria-label={repo.repo} className="mt-3.5 overflow-hidden rounded-card border border-border bg-surface-raised">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 bg-surface-sunken px-4 py-2">
        <h2 className="min-w-0 text-sub font-semibold [overflow-wrap:anywhere]">{repo.repo}</h2>
        <ChannelLinks channelIds={repo.channelIds} />
        <span className="ml-auto text-meta text-fg-muted">{repo.error ? `! ${t('collab.repoUnread')}` : checked}</span>
      </div>
      {repo.error
        ? note(t('collab.repoUnreadNote'), `collab-repo-error-${repo.repo}`)
        : (
          <>
            {!repo.reducedAt && shown.length > 0 && note(t('collab.noStates'), `collab-no-states-${repo.repo}`)}
            {shown.length === 0 && note(t('collab.noMatch'))}
            {shown.map((p) => <Row key={p.intentOid} repo={repo} proposal={p} actors={actors} focus={p.intentOid === focusOid} onFocused={onFocused} onOpen={() => onOpen(p.intentOid)} />)}
          </>
        )}
    </section>
  );
}

/** 저장소가 연결된 채널로 간다. 여럿이면 고르게 한다 — 첫 채널로 보내면 그 제안을 이야기한 곳이 아닐 수 있다. */
function ChannelLinks({ channelIds }: { channelIds: string[] }) {
  const t = useT();
  const channels = useActiveStore((s) => s.channels);
  const [open, setOpen] = useState(false);
  const targets = channels.filter((c) => c.name && channelIds.includes(c.id));
  const go = (id: string) => void getController().openChannel(id);
  if (targets.length === 0) return null;
  if (targets.length === 1) {
    return <button type="button" className={LINK} onClick={() => go(targets[0]!.id)}>{t('collab.goChannel', { name: targets[0]!.name ?? '' })}</button>;
  }
  return (
    <>
      <button type="button" className={LINK} aria-expanded={open} onClick={() => setOpen((v) => !v)}>
        {t('collab.goChannels', { count: targets.length })} <span aria-hidden="true">{open ? '⌃' : '⌄'}</span>
      </button>
      {open && (
        <span role="group" aria-label={t('collab.whichChannel')} className="flex flex-wrap items-center gap-1.5 text-sub text-fg-muted">
          {t('collab.whichChannel')}
          {targets.map((c) => (
            <button key={c.id} type="button" className="rounded-full border border-border-strong px-2.5 py-0.5 hover:bg-surface-hover" onClick={() => go(c.id)}>#{c.name}</button>
          ))}
        </span>
      )}
    </>
  );
}

function Row({ repo, proposal: p, actors, focus, onFocused, onOpen }: {
  repo: CollabRepoView; proposal: CollabProposal; actors: Actors; focus: boolean; onFocused: () => void; onOpen: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const kind = proposalKind(p);
  const at = validTime(p.createdAt);
  const blocked = kind === 'rule' ? p.ops.find(opBlockedByRule) : undefined;
  // 한 번만 되돌린다 — 남겨 두면 목록이 다시 설 때마다 이 줄이 포커스를 뺏는다.
  useEffect(() => { if (focus) onFocused(); }, [focus, onFocused]);
  return (
    <div data-testid={`collab-row-${p.intentOid}`} data-kind={kind} className="relative flex flex-wrap items-start gap-x-3.5 gap-y-2 border-t border-border px-4 py-2.5 hover:bg-surface-hover">
      <div className="min-w-0 flex-[1_1_300px]">
        {/* 줄 전체가 눌린다 — 단추의 `after` 가 줄을 덮는다. */}
        <button type="button" autoFocus={focus} onClick={onOpen} className="text-left text-body font-semibold [overflow-wrap:anywhere] after:absolute after:inset-0">{p.title}</button>
        <div className="mt-1 flex flex-wrap items-center gap-x-2.5 gap-y-1 text-meta text-fg-muted">
          <Who actorKey={p.ownerKeyId} actors={actors} role="by" />
          <span>{t('collab.ops', { count: p.ops.length })}</span>
          {at && <span title={stampLabel(at, locale)}>{monthDayLabel(at, locale)}</span>}
          <Effects proposal={p} />
        </div>
        {p.conflicts.map((c) => <ConflictNote key={c.id} repo={repo} proposal={p} conflict={c} />)}
        {blocked && <Callout label={t('collab.blockedWhy')}><BlockedReason reason={blocked.blockedReason ?? ''} /></Callout>}
        {kind === 'review' && <Callout label={t('collab.review')}>{t('collab.reviewNote')}</Callout>}
        {kind === 'unknown' && repo.reducedAt && <p className="mt-1.5 text-sub text-fg-muted">{t('collab.unknownState')}</p>}
      </div>
      <KindChip kind={kind} />
      <span aria-hidden="true" className="text-name leading-tight text-fg-subtle">›</span>
    </div>
  );
}

function Detail({ repo, proposal: p, actors, focusTitle, onOpen }: {
  repo: CollabRepoView; proposal: CollabProposal; actors: Actors; focusTitle: boolean; onOpen: (oid: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const kind = proposalKind(p);
  const at = validTime(p.createdAt);
  const titleRef = useRef<HTMLHeadingElement>(null);
  useEffect(() => { if (focusTitle) titleRef.current?.focus(); }, [focusTitle]);
  const { checks, ordered } = proposalChecks(p);
  const files = proposalFiles(p);
  const repeated = new Set(checks.map((c) => c.kind)).size < checks.length;
  const notice = kind === 'review' ? t('collab.reviewNote') : kind !== 'unknown' ? null : t(repo.reducedAt ? 'collab.unknownState' : 'collab.noStates');
  const undecided: MessageKey = kind === 'rejected' ? 'collab.decision.rejectedNoRecord'
    : kind === 'accepted' ? 'collab.decision.acceptedNoRecord'
      : kind === 'unknown' ? 'collab.decision.unknown'
        : kind === 'rule' ? 'collab.decision.rule' : 'collab.decision.none';

  return (
    <article data-testid="collab-detail" data-kind={kind}>
      <div className="flex flex-wrap items-center gap-2"><KindChip kind={kind} /><Effects proposal={p} /></div>
      <h1 ref={titleRef} tabIndex={-1} className="mt-2 text-title font-semibold leading-snug outline-none [overflow-wrap:anywhere]">{p.title}</h1>
      <div className="mt-1 flex flex-wrap items-center gap-x-2.5 gap-y-1 text-sub text-fg-muted">
        <Who actorKey={p.ownerKeyId} actors={actors} role="by" />
        {at && <span>{t('collab.submittedAt', { time: stampLabel(at, locale) })}</span>}
        <span className="[overflow-wrap:anywhere]">{repo.repo}</span>
        <ChannelLinks channelIds={repo.channelIds} />
      </div>
      {notice && <p className="mt-3 rounded-row bg-surface-sunken px-3 py-2 text-sub text-fg-muted">{notice}</p>}

      <Section title={t(p.conflicts.length > 0 && p.conflicts.every(isSoloDecision) ? 'collab.toDecide' : 'collab.conflict')}>
        {p.conflicts.length === 0 && <Muted>{t(kind === 'unknown' ? 'collab.conflictUnknown' : 'collab.noConflict')}</Muted>}
        {p.conflicts.map((c) => <ConflictNote key={c.id} repo={repo} proposal={p} conflict={c} onOpen={onOpen} />)}
      </Section>

      <Section title={t('collab.section.decision')}>
        {p.decisions.length === 0 && <Muted>{t(undecided)}</Muted>}
        {p.decisions.map((d) => {
          const outcome = decisionOutcome(p, d);
          const when = validTime(d.decidedAt);
          return (
            <div key={d.oid} className="px-4 py-2.5">
              <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-meta text-fg-muted">
                <Who actorKey={d.decidedByKeyId} actors={actors} role="decidedBy" />
                {outcome && <span>{t(outcome === 'mixed' ? 'collab.decision.mixed' : `collab.kind.${outcome}`)}</span>}
                {when && <span>{stampLabel(when, locale)}</span>}
              </div>
              <p className={`mt-1.5 whitespace-pre-line text-sub [overflow-wrap:anywhere] ${d.reason ? '' : 'text-fg-muted'}`}>{d.reason || t('collab.decision.noReason')}</p>
            </div>
          );
        })}
      </Section>

      <Section title={t('collab.section.checks')} hint={t('collab.section.checksScope')}>
        {checks.length === 0 && <Muted>{t('collab.checks.none')}</Muted>}
        {checks.map((c) => {
          const result = own(RESULT, c.result);
          return (
            <div key={c.oid} data-testid="collab-check" className="flex flex-wrap items-baseline gap-x-2 gap-y-1 px-4 py-2.5 text-sub">
              <span className={`w-[84px] shrink-0 font-semibold ${result?.tone ?? 'text-fg-muted'}`}>
                <span aria-hidden="true">{result?.mark ?? '?'}</span> {result ? t(result.label) : c.result ? <Code>{c.result}</Code> : t('collab.result.unknown')}
              </span>
              <span className="min-w-0 flex-[1_1_200px] [overflow-wrap:anywhere]"><CheckName kind={c.kind} /></span>
              <span className="inline-flex flex-wrap items-center gap-x-2.5 text-meta text-fg-muted">
                <Who actorKey={c.actorKeyId} actors={actors} role="checkedBy" />
                {c.at && <span>{stampLabel(c.at, locale)}</span>}
              </span>
            </div>
          );
        })}
        {checks.length > 0 && <Muted small>{t('collab.checks.selfReported')}{ordered && repeated && ` ${t('collab.checks.order')}`}</Muted>}
      </Section>

      <Section title={t('collab.ops', { count: p.ops.length })}>
        {p.ops.map((o) => <OpRow key={o.oid} op={o} />)}
      </Section>

      <Section title={files?.length ? t('collab.section.filesCount', { count: files.length }) : t('collab.section.files')}>
        {!files?.length && <Muted>{t(files ? 'collab.files.none' : 'collab.files.absent')}</Muted>}
        {files?.map((f) => {
          const change = own(FILE, f.change);
          return (
            <div key={`${f.change} ${f.fromPath} ${f.path}`} data-testid="collab-file" className="flex items-baseline gap-3 px-4 py-2.5">
              <span className={`w-[84px] shrink-0 text-sub font-semibold ${change?.tone ?? 'text-fg-muted'}`}>
                <span aria-hidden="true">{change?.mark ?? '?'}</span> {change ? t(change.label) : <Code>{f.change}</Code>}
              </span>
              <Code>{f.fromPath ? `${f.fromPath} → ${f.path}` : f.path}</Code>
            </div>
          );
        })}
      </Section>
      <p className="mb-2 mt-4 text-meta text-fg-muted">{t('collab.readOnly')}</p>
    </article>
  );
}

function OpRow({ op }: { op: CollabOp }) {
  const t = useT();
  const kind = opKind(op);
  return (
    <div data-testid={`collab-op-${op.oid}`} data-kind={kind} className="flex flex-wrap items-start gap-x-3.5 gap-y-1 px-4 py-2.5">
      <div className="min-w-0 flex-[1_1_300px] [overflow-wrap:anywhere]">
        <div className="text-sub font-medium">{op.purpose}</div>
        {kind === 'rule' && (
          <div className="mt-0.5 text-meta text-fg-muted">
            {t('collab.blockedWhy')}: <BlockedReason reason={op.blockedReason ?? ''} />
            {missingCheck(op.blockedReason ?? '') && ` ${t('collab.blocked.selfReported')}`}
          </div>
        )}
      </div>
      <span className={`shrink-0 text-sub font-semibold ${kind === 'need' || kind === 'rule' ? 'text-accent-text' : 'text-fg-muted'}`}>
        <span aria-hidden="true">{OP[kind].mark}</span> {t(OP[kind].label)}
      </span>
    </div>
  );
}

/** 충돌 한 건. `onOpen` 이 있으면 자세히 보기다 — 상대로 가는 단추와 경로·까닭이 더 선다. */
function ConflictNote({ repo, proposal, conflict: c, onOpen }: {
  repo: CollabRepoView; proposal: CollabProposal; conflict: CollabProposal['conflicts'][number]; onOpen?: (oid: string) => void;
}) {
  const t = useT();
  const solo = isSoloDecision(c);
  const peers = solo ? [] : conflictPeers(repo, proposal, c);
  const why = conflictReason(c.reason);
  const reason = why.kind === 'overlap' ? t('collab.why.overlap', { count: why.count })
    : why.kind !== 'raw' ? t(`collab.why.${why.kind}`)
      : onOpen ? <>{t('collab.why.raw')} <Code>{why.text}</Code></> : t('collab.why.person');
  const where = <><Code>{conflictPath(c.key)}</Code> · {reason}</>;
  return (
    <Callout label={onOpen ? null : t(solo ? 'collab.toDecide' : 'collab.conflict')} flush={!!onOpen} testId={`collab-conflict-${c.id}`}>
      {peers.map((o) => (
        <span key={o.intentOid} className="block">
          {onOpen
            ? <><button type="button" className="text-left font-semibold hover:underline" onClick={() => onOpen(o.intentOid)}>{t('collab.quoted', { title: o.title })}</button>{t('collab.peerAfter')}</>
            : t('collab.peer', { title: o.title })}
        </span>
      ))}
      {(onOpen || peers.length === 0) && <span className="block">{where}</span>}
      {onOpen && peers.length === 0 && <span className="block text-meta text-fg-muted">{t(solo ? 'collab.solo' : 'collab.noPeer')}</span>}
    </Callout>
  );
}

function BlockedReason({ reason }: { reason: string }) {
  const t = useT();
  const missing = missingCheck(reason);
  if (!missing) return <>{t('collab.why.raw')} <Code>{reason}</Code></>;
  const label = own(CHECK, missing.check);
  const result = own(RESULT, missing.result);
  return (
    <>
      {t('collab.blocked.missing', {
        check: label ? t(label) : missing.check.startsWith('custom:') ? t('collab.check.custom', { name: missing.check.slice(7) }) : missing.check,
        result: result ? t(result.label) : missing.result,
      })}
    </>
  );
}

function CheckName({ kind }: { kind: string }) {
  const t = useT();
  const label = own(CHECK, kind);
  if (label) return <>{t(label)}</>;
  return kind.startsWith('custom:') ? <>{t('collab.check.custom', { name: '' })}<Code>{kind.slice(7)}</Code></> : <Code>{kind}</Code>;
}

/** 낸·정한·올린 쪽. 하크룸 계정이면 얼굴과 이름, 이어지지 않는 키면 끝자리만 적는다. */
function Who({ actorKey, actors, role }: { actorKey: string | null; actors: Actors; role: 'by' | 'decidedBy' | 'checkedBy' }) {
  const t = useT();
  const accountId = actorKey ? own(actors, actorKey) : undefined;
  const account = useActiveStore((s) => (accountId ? s.accounts[accountId] : undefined));
  if (accountId) {
    const name = account?.handle ?? t('collab.by.noName');
    return (
      <span className="inline-flex min-w-0 items-center gap-1.5">
        <span aria-hidden="true" className="inline-flex"><Identity account={account} variant="avatar" /></span>
        <span className="[overflow-wrap:anywhere]">{role === 'checkedBy' ? t('collab.checkedBy.name', { who: name }) : name}</span>
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1.5" title={actorKey ? t('collab.by.externalHint') : undefined}>
      <span aria-hidden="true" className="inline-grid size-5 shrink-0 place-items-center rounded-avatar border border-dashed border-border-strong">{actorKey ? '↗' : '?'}</span>
      {actorKey ? t(`collab.${role}.external`, { tail: keyTail(actorKey) }) : t(`collab.${role}.none`)}
    </span>
  );
}

function KindChip({ kind }: { kind: ProposalKind }) {
  const t = useT();
  const { mark, tone } = KIND[kind];
  return (
    <span className={`inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-full border px-2.5 py-px text-meta font-semibold ${tone}`}>
      <span aria-hidden="true">{mark}</span>{t(`collab.kind.${kind}`)}
    </span>
  );
}

/** 파급은 **선언된 것만** — 선언하지 않은 것은 「파급 없음」이 아니다. */
function Effects({ proposal: { effects } }: { proposal: CollabProposal }) {
  const t = useT();
  const tag = (key: MessageKey) => <span className="whitespace-nowrap rounded-row bg-warning-surface px-1.5 text-meta font-semibold text-warning">△ {t(key)}</span>;
  return <>{effects?.changesBehavior && tag('collab.effects.behavior')}{effects?.breaksPublicApi && tag('collab.effects.api')}</>;
}

function Callout({ label, flush = false, testId, children }: { label: string | null; flush?: boolean; testId?: string; children: ReactNode }) {
  return (
    <div data-testid={testId} className={`flex gap-2 bg-warning-surface text-sub ${flush ? 'px-4 py-2.5' : 'mt-1.5 rounded-row px-2.5 py-1.5'}`}>
      {label && <b className="shrink-0 whitespace-nowrap font-semibold text-warning">{label}</b>}
      <div className="min-w-0 [overflow-wrap:anywhere]">{children}</div>
    </div>
  );
}

function Section({ title, hint, children }: { title: string; hint?: string; children: ReactNode }) {
  return (
    <section className="mt-4">
      <h2 className="mb-1.5 text-sub font-semibold">{title}{hint && <span className="ml-1.5 text-meta font-normal text-fg-muted">{hint}</span>}</h2>
      <div className="divide-y divide-border overflow-hidden rounded-card border border-border bg-surface-raised">{children}</div>
    </section>
  );
}

const Muted = ({ small = false, children }: { small?: boolean; children: ReactNode }) => (
  <p className={`px-4 text-fg-muted ${small ? 'py-2 text-meta' : 'py-2.5 text-sub'}`}>{children}</p>
);
const Code = ({ children }: { children: string }) => <code className="min-w-0 font-mono text-meta [overflow-wrap:anywhere]">{children}</code>;
