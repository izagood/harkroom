import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { skillGroupOf, type SkillGroupId, type SkillUsageView, type WorkspaceSkillView } from '@harkroom/shared';

/** `GET /skills` 의 한 줄 — 서버 081 부터 사용 기록이 같이 온다(옛 서버는 없다). */
type SkillRow = WorkspaceSkillView & Partial<SkillUsageView>;
import { getController } from '../../state/controller';
import { useActiveStore } from '../../state/communities';
import { Button, SettingsPage } from './primitives';
import { SkillBody } from './SkillBody';
import { WhoUses, needsConfirm, useSettingDelegates } from './SkillConfirm';
import { LineDiff, diffCount, useAccountName } from './settingChangeParts';
import { ConfirmBand, EmptyBox, LoadError, Mark, RowNote, Skeleton, Tag } from './rows';
import { errorText } from '../../lib/errorText';
import { useAgo, useLocale, useT } from '../../i18n/useT';
import { ApiError } from '../../lib/api';
import { dateTimeText } from '../../lib/localeText';
import type { MessageKey, Translate } from '../../i18n';

/**
 * 워크스페이스 스킬 승인 화면(#311). `#140` 이 만든 라우트·모델 위에 얹는다.
 *
 * **왜 승인 게이트가 화면을 갖는가:** 승인하면 이 본문이 **모든 에이전트의 스킬
 * 디렉터리에 `SKILL.md` 로 깔린다**(러너의 `mentionTurn.ts::syncSkills`) — 하네스는
 * 그 파일을 필요할 때 읽는다. 그래서 이 화면이 하는 일은 목록을 예쁘게 그리는 것이
 * 아니라, 승인하는 사람이 **실제로 깔릴 바이트를 눈으로 보게** 하는 것이다.
 *
 * **문구가 "시스템 프롬프트에 들어간다"였다가 바뀌었다.** 실제로 프롬프트에 상주하는
 * 것은 스킬의 이름·설명뿐이고 본문은 하네스가 필요할 때 읽는다. 승인하는 사람이 "본문
 * 전체가 언제나 모두의 프롬프트에 들어간다"고 읽으면 승인 판단이 실제보다 무거워지고,
 * 확인 문구가 한 번 사실과 어긋나면 다음 문구도 읽히지 않는다(아래 거부·비활성 문구를
 * 둘로 가른 것과 같은 이유다).
 *
 * `AgentsSettings.tsx` 는 건드리지 않는다 — 레이아웃만 다른 별개의 절이다.
 */

/** 서버의 세 묶음에, 쓰는 중이지만 사람의 확인을 기다리는 것을 따로 세운다(관리자에게만). */
type GroupId = SkillGroupId | 'confirm';

/** 묶음의 이름. 상수로 문구를 굳히지 않는다 — 언어를 바꾸면 함께 바뀌어야 한다. */
const GROUPS: { id: GroupId; title: MessageKey }[] = [
  { id: 'confirm', title: 'skills.group.confirm' },
  { id: 'pending', title: 'skills.group.pending' },
  { id: 'approved', title: 'skills.group.approved' },
  { id: 'disabled', title: 'skills.group.disabled' },
];

/**
 * 승인 확인 문구. **"모든 에이전트"가 들어 있어야 한다** — 승인이 무엇을 하는 일인지
 * 그 한 줄이 전부다. `window.confirm` 은 쓰지 않는다: Tauri 웹뷰에서 막힐 수 있고,
 * 이 저장소의 선례(`HandleGroupsSettings` 의 삭제 확인, `AgentsSettings` 의 '정말 지운다')가
 * 모두 화면 안 인라인 확인이다.
 */
export const approveConfirmText = (t: Translate) => t('skills.confirm.approve');

/**
 * 거부·비활성 확인 문구(#325). **한 문구가 아니라 둘인 이유:** 서버에서 둘은 같은 경로지만
 * (`disableSkill` — 미승인을 비활성하면 그것이 거부다) 사람에게 일어나는 일이 다르다.
 * 승인된 스킬을 비활성하면 러너가 다음 턴에 **이미 깔린 파일과 링크를 지운다**. 미승인
 * 스킬은 애초에 실체화된 적이 없으므로 지울 파일이 없다 — 거부에까지 "파일을 삭제한다"고
 * 적으면 일어나지 않는 일을 경고하는 것이고, 확인 문구가 한 번 거짓말하면 다음 문구도
 * 읽히지 않는다.
 */
export const rejectConfirmText = (t: Translate) => t('skills.confirm.reject');
export const disableConfirmText = (t: Translate) => t('skills.confirm.disable');

/** 이전 판으로 돌리지 못한 까닭 — 되돌리기 창과 같은 말로 적는다. */
const RESTORE_REFUSED: Record<string, MessageKey> = {
  secret_in_value: 'settingChanges.undo.secret', no_change: 'settingChanges.undo.noChange', skill_change_unavailable: 'settingChanges.undo.skillOff',
};

export function SkillsSettings({ targetId, onToConfirm }: {
  targetId?: string;
  /** 확인을 기다리는 스킬 수 — 목차의 숫자가 이 화면과 같은 값을 말하게 한다. */
  onToConfirm?(n: number): void;
} = {}) {
  const t = useT();
  const locale = useLocale();
  const ago = useAgo();
  const [skills, setSkills] = useState<SkillRow[] | 'error' | null>(null);
  // 제안 알림에서 왔으면 그 스킬의 본문을 처음부터 펼쳐 둔다 — 승인하러 온 사람이
  // 한 번 더 눌러야 본문을 보게 되면, 그 클릭이 곧 안 보고 승인하는 길이 된다.
  const [expandedSlug, setExpandedSlug] = useState<string | null>(targetId ?? null);
  const [confirmingApprove, setConfirmingApprove] = useState<string | null>(null);
  const [confirmingDisable, setConfirmingDisable] = useState<string | null>(null);
  /** 이전 판으로 돌릴지 묻는 스킬. 그동안 바뀐 줄 대신 돌아갈 내용 전부를 보인다. */
  const [restoring, setRestoring] = useState<string | null>(null);
  /** 접힌 채, 또는 읽는 사이 바뀐 뒤 처음 [확인]을 누른 스킬 — 내용만 보이고, 읽은 뒤 다시 누르게 한다. */
  const [readFirst, setReadFirst] = useState<string | null>(null);
  const [picked, setOnly] = useState<GroupId | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  /** 실패는 누른 줄에 선다. */
  const [error, setError] = useState<{ slug: string; text: string } | null>(null);
  const isAdmin = useActiveStore((s) => s.me?.isAdmin === true);
  const accounts = useActiveStore((s) => s.accounts);
  const nameOf = useAccountName();
  const delegates = useSettingDelegates(isAdmin);
  // `skill.*` 이벤트가 올 때마다 올라가는 세는 수(#311 요구 6). 목록을 다시 읽는 신호다.
  const skillsRevision = useActiveStore((s) => s.skillsRevision);

  /** 이 화면이 펼쳐 보인 본문(slug → 본문). 다시 읽은 목록이 이것과 다르면 사람이 읽은 것이 옛 내용이다. */
  const shownBody = useRef(new Map<string, string>());
  /** 읽은 뒤 내용이 바뀐 스킬 — 새 본문을 펼쳐 두고 바뀌었다고 말한다. 접거나 처리하면 빠진다. */
  const [changed, setChanged] = useState<ReadonlySet<string>>(new Set());
  /**
   * 바뀌기 전에 사람이 읽은 본문 — 어느 줄이 달라졌는지 짚는 데만 쓴다. 바뀜 표시가 남아 있는 동안에는 더 바뀌어도
   * 처음 것을 둔다. 직전 판과 견주면 자리를 비운 사이 먼저 들어온 줄이 읽은 줄처럼 보인다.
   */
  const [before, setBefore] = useState<ReadonlyMap<string, string>>(new Map());
  /** 방금 바뀐 것을 알게 된 스킬 — 화면이 한 번만 그 줄로 옮겨 간다. 다른 소식이 온 때는 읽던 자리에 둔다. */
  const [follow, setFollow] = useState<{ slug: string } | null>(null);
  const followRow = useRef<HTMLDivElement>(null);
  /** 목록을 다시 읽는 중. 화면의 본문이 옛것일 수 있으므로 끝날 때까지 승인을 받지 않는다. */
  const [reading, setReading] = useState(false);
  const readSeq = useRef(0);
  const markChanged = useCallback((slugs: string[]) => {
    if (slugs.length === 0) return;
    // 다시 제안된 것은 승인 대기로 옮겨 간다 — 한 묶음만 보던 중이면 말없이 사라지므로 전체로 되돌린다.
    setOnly(null);
    setChanged((prev) => new Set([...prev, ...slugs]));
    // 열려 있던 확인은 옛 내용을 두고 연 것이다 — 닫아서 새 내용을 읽고 다시 누르게 한다.
    const close = (open: string | null) => (open !== null && slugs.includes(open) ? null : open);
    setConfirmingApprove(close);
    setConfirmingDisable(close);
    setRestoring(close);
    setReadFirst(close);
  }, []);
  const clearChanged = (slug: string) => {
    setChanged((prev) => new Set([...prev].filter((s) => s !== slug)));
    setBefore((prev) => new Map([...prev].filter(([s]) => s !== slug)));
  };

  const reload = useCallback(() => {
    // 읽는 동안 지금 목록을 그대로 둔다 — 비우면 읽던 자리가 맨 위로 돌아간다.
    setSkills((prev) => (Array.isArray(prev) ? prev : null));
    setReading(true);
    // 겹쳐 읽으면 마지막 것만 쓴다 — 늦게 온 앞 답이 새 본문을 옛것으로 되돌리지 않게.
    const seq = (readSeq.current += 1);
    void getController().listSkills()
      .then((next) => {
        if (seq !== readSeq.current) return;
        const moved = next.filter((s) => shownBody.current.has(s.slug) && shownBody.current.get(s.slug) !== s.body);
        const read = moved.map((s) => [s.slug, shownBody.current.get(s.slug)!] as const);
        if (read.length > 0) setBefore((prev) => new Map([...read, ...prev]));
        markChanged(moved.map((s) => s.slug));
        if (moved[0]) setFollow({ slug: moved[0].slug });
        setSkills(next);
      })
      .catch(() => { if (seq === readSeq.current) setSkills('error'); })
      .finally(() => { if (seq === readSeq.current) setReading(false); });
  }, [markChanged]);

  // 승인 확인을 열면 본문도 펼친다 — 서버에 보내는 본문은 화면에 보인 그 본문이어야 한다.
  const isOpen = (slug: string) => expandedSlug === slug || confirmingApprove === slug || restoring === slug || changed.has(slug);
  useLayoutEffect(() => {
    if (!Array.isArray(skills)) return;
    for (const s of skills) if (isOpen(s.slug)) shownBody.current.set(s.slug, s.body);
  });

  // 바뀐 스킬은 승인 대기 맨 위로 옮겨 간다 — 화면도 그 줄로 따라간다. jsdom 에는 scrollIntoView 가 없다.
  useEffect(() => { if (follow) followRow.current?.scrollIntoView?.({ block: 'nearest' }); }, [follow]);

  // 처음 한 번 + `skill.*` 이벤트가 올 때마다. 남이 승인·제안한 것이 열려 있는 화면에
  // 반영되지 않으면, 이미 승인된 것을 또 승인하려다 409 를 보게 된다.
  useEffect(() => { reload(); }, [reload, skillsRevision]);

  const toConfirm = isAdmin && Array.isArray(skills) ? skills.filter(needsConfirm).length : null;
  const tellCount = useRef(onToConfirm);
  tellCount.current = onToConfirm;
  useEffect(() => { if (toConfirm !== null) tellCount.current?.(toConfirm); }, [toConfirm]);

  const run = async (slug: string, action: () => Promise<unknown>, fallback: string) => {
    setError(null);
    setBusy(slug);
    try {
      await action();
      setConfirmingApprove(null);
      setConfirmingDisable(null);
      setRestoring(null);
      setReadFirst(null);
      clearChanged(slug);
      reload();
    } catch (e) {
      // 읽는 사이 다시 제안됐다 — 새 내용을 읽어 와 그 줄에서 바뀌었다고 말한다.
      if (e instanceof ApiError && e.code === 'skill_changed') {
        markChanged([slug]);
        reload();
        return;
      }
      // 다른 관리자가 먼저 확인했다 — 할 일이 끝난 것이라 새 목록만 보인다.
      if (e instanceof ApiError && e.code === 'already_confirmed') {
        reload();
        return;
      }
      const known = e instanceof ApiError && Object.hasOwn(RESTORE_REFUSED, e.code) ? RESTORE_REFUSED[e.code] : undefined;
      setError({ slug, text: known ? t(known) : errorText(e, t, fallback) });
    } finally {
      setBusy(null);
    }
  };

  const rows = Array.isArray(skills) ? skills : [];
  const handleOf = (accountId: string) => { const a = accounts[accountId]; return a && !a.deleted ? a.handle : null; };
  const proposer = (accountId: string) => {
    const handle = handleOf(accountId);
    return handle ? t('skills.proposedBy', { handle }) : t('skills.proposedByGone');
  };
  const groupOf = (s: SkillRow): GroupId => (isAdmin && needsConfirm(s) ? 'confirm' : skillGroupOf(s));
  const byGroup = (id: GroupId) => rows.filter((s) => groupOf(s) === id);
  // 이 기능이 꺼져 있고 확인할 것도 없는 서버에는 거르기 칸을 내지 않는다.
  const groups = GROUPS.filter((g) => g.id !== 'confirm' || byGroup('confirm').length > 0 || (isAdmin && delegates?.enabled === true));
  const only = groups.some((g) => g.id === picked) ? picked : null;
  const shown = groups.filter((g) => (only === null ? byGroup(g.id).length > 0 : g.id === only));

  const row = (skill: SkillRow, group: GroupId) => {
    const open = isOpen(skill.slug);
    const confirming = group === 'confirm';
    const last = typeof skill.confirmedBody === 'string' ? skill.confirmedBody : null;
    const waiting = busy === skill.slug;
    return (
      <div key={skill.slug} ref={follow?.slug === skill.slug ? followRow : undefined} data-testid={`skill-row-${skill.slug}`} className="space-y-2.5 px-3.5 py-3">
        <div className="flex flex-wrap items-center gap-x-3.5 gap-y-2">
          <div className="min-w-0 flex-[1_1_320px] break-keep [overflow-wrap:anywhere]">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
              <span className="font-mono font-medium text-fg">{skill.slug}</span>
              {confirming && <Tag>{t(last === null ? 'skills.toConfirm.new' : 'skills.toConfirm.edited')}</Tag>}
              {group === 'approved' && skill.staleCandidate && (
                <span data-testid={`skill-stale-${skill.slug}`} title={t('skills.usage.staleHint')}
                  className="whitespace-nowrap rounded-sm bg-warning-surface px-1.5 text-meta font-semibold text-warning">
                  {t('skills.usage.stale')}
                </span>
              )}
            </div>
            <div className="text-meta text-fg-muted">
              <span>{confirming
                ? t(last === null ? 'skills.toConfirm.madeBy' : 'skills.toConfirm.editedBy', { who: nameOf(skill.proposedBy) })
                : proposer(skill.proposedBy)}</span>
              {/* 상대 시각으로(UX ④c). 전체 시각은 올려 두면 보인다. */}
              <span title={dateTimeText(skill.proposedAt, locale)}> · {ago(new Date(skill.proposedAt).getTime())}</span>
              {/* 사용 기록(서버 081, D3). 승인된 것만 — 깔려야 쓰인다. 옛 서버는 필드가 없다. */}
              {group === 'approved' && typeof skill.useCount === 'number' && (
                <span data-testid={`skill-usage-${skill.slug}`}> · {skill.lastUsedAt
                  ? t('skills.usage.count', { n: skill.useCount, ago: ago(new Date(skill.lastUsedAt).getTime()) })
                  : t('skills.usage.never')}</span>
              )}
            </div>
            {(group === 'pending' || confirming) && changed.has(skill.slug) && (
              <div data-testid={`skill-changed-${skill.slug}`} role="alert" className="mt-1 flex flex-wrap items-center gap-x-2 text-meta text-fg">
                <Mark kind="attention">{t('skills.changed.label')}</Mark>
                <span>{t(confirming ? 'skills.toConfirm.changed' : isAdmin ? 'skills.changed' : 'skills.changed.reader')}</span>
              </div>
            )}
            {/* 쓰기 검사(서버 080)에 걸린 제안 — 승인 전에 본문을 보라고 남긴 표시. */}
            {skill.flaggedAt && (
              <div data-testid={`skill-flagged-${skill.slug}`} role="note" className="mt-1 flex flex-wrap items-center gap-x-2 text-meta text-fg">
                <Mark kind="attention">{t('skills.flagged.label')}</Mark>
                <span>{t(confirming ? 'skills.toConfirm.flagged' : 'skills.flagged', { reason: skill.flagReason ?? '' })}</span>
              </div>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" aria-expanded={open}
              className="rounded-row border border-border bg-surface-raised px-3 py-1.5 text-body font-medium text-fg hover:bg-surface-hover"
              onClick={() => {
                setExpandedSlug(open ? null : skill.slug);
                if (!open) return;
                clearChanged(skill.slug);
                // 본문을 접은 채로는 승인하지 않는다.
                if (confirmingApprove === skill.slug) setConfirmingApprove(null);
                if (restoring === skill.slug) setRestoring(null);
                if (readFirst === skill.slug) setReadFirst(null);
              }}>
              {open ? t('skills.row.fold') : t('skills.row.unfold')}
            </button>
            {/*
              **컨트롤은 admin 에게만 렌더한다 — 비활성 버튼이 아니라 부재다.** 서버가 `requireAdmin` 으로
              막으므로, 비-admin 에게 눌리는 버튼을 보여 주면 누를 때마다 403 을 받는 죽은 버튼이 된다.
              목록 자체는 `GET /skills` 가 `requireAccount` 라 로그인한 사람 모두가 본다.
              두 확인이 동시에 열리면 어느 쪽을 취소하는지 알 수 없어 하나만 열어 둔다.
            */}
            {confirming && last !== null && (
              <Button testId={`skill-restore-${skill.slug}`} disabled={waiting || reading || restoring === skill.slug}
                onClick={() => { setConfirmingDisable(null); setReadFirst(null); setRestoring(skill.slug); }}>
                {t('skills.toConfirm.restore')}
              </Button>
            )}
            {isAdmin && group !== 'disabled' && (
              <Button variant={group === 'pending' ? 'secondary' : 'danger'} disabled={waiting || confirmingDisable === skill.slug}
                onClick={() => { setConfirmingApprove(null); setRestoring(null); setReadFirst(null); setConfirmingDisable(skill.slug); }}>
                {group === 'pending' ? t('skills.row.reject') : t('skills.row.disable')}
              </Button>
            )}
            {isAdmin && group === 'pending' && (
              <Button variant="solid" disabled={waiting || reading || confirmingApprove === skill.slug}
                onClick={() => { setConfirmingDisable(null); setConfirmingApprove(skill.slug); }}>
                {t('skills.row.approve')}
              </Button>
            )}
            {confirming && restoring !== skill.slug && (
              <Button variant="solid" testId={`skill-confirm-${skill.slug}`} disabled={waiting || reading || confirmingDisable === skill.slug}
                onClick={(e) => {
                  // 더블클릭의 둘째는 읽고 누른 것이 아니다.
                  if (e.detail > 1) return;
                  // 본문을 접은 채로는, 그리고 읽는 사이 바뀐 새 내용은 한 번에 확인하지 않는다.
                  if (!open || (changed.has(skill.slug) && readFirst !== skill.slug)) { setExpandedSlug(skill.slug); setReadFirst(skill.slug); return; }
                  void run(skill.slug, () => getController().confirmSkill(skill.slug, skill.body), t('skills.toConfirm.failed'));
                }}>
                <span aria-hidden="true">✓ </span>{t('skills.toConfirm.confirm')}
              </Button>
            )}
            {!isAdmin && group === 'pending' && <span className="text-meta text-fg-muted">{t('skills.row.waiting')}</span>}
          </div>
        </div>

        {confirming && <WhoUses skill={skill} delegates={delegates} />}
        {confirming && readFirst === skill.slug && <RowNote ok testId={`skill-read-first-${skill.slug}`}>{t('skills.toConfirm.readFirst')}</RowNote>}
        {confirming && last !== null && restoring === skill.slug && (
          <ConfirmBand actions={<>
            <Button disabled={waiting} onClick={() => setRestoring(null)}>{t('skills.confirm.cancel')}</Button>
            <Button variant="solid" testId={`skill-restore-start-${skill.slug}`} disabled={waiting || reading}
              onClick={() => void run(skill.slug, () => getController().restoreSkill(skill.slug, skill.body, last), t('skills.toConfirm.restoreFailed'))}>
              {t('skills.toConfirm.restoreStart')}
            </Button>
          </>}>
            <p>{t('skills.toConfirm.restoreNote')}</p>
          </ConfirmBand>
        )}

        {isAdmin && confirmingApprove === skill.slug && (
          <ConfirmBand actions={<>
            <Button disabled={waiting} onClick={() => setConfirmingApprove(null)}>{t('skills.confirm.cancel')}</Button>
            <Button variant="solid" disabled={waiting || reading}
              onClick={() => void run(skill.slug, () => getController().approveSkill(skill.slug, skill.body), t('skills.row.approveFailed'))}>
              {t('skills.confirm.approveStart')}
            </Button>
          </>}>
            <p>{approveConfirmText(t)}</p>
          </ConfirmBand>
        )}
        {isAdmin && confirmingDisable === skill.slug && (
          <ConfirmBand actions={<>
            <Button disabled={waiting} onClick={() => setConfirmingDisable(null)}>{t('skills.confirm.cancel')}</Button>
            <Button variant="danger" disabled={waiting}
              onClick={() => void run(skill.slug, () => getController().disableSkill(skill.slug),
                group === 'pending' ? t('skills.row.rejectFailed') : t('skills.row.disableFailed'))}>
              {group === 'pending' ? t('skills.row.confirmReject') : t('skills.row.confirmDisable')}
            </Button>
          </>}>
            <p>{group === 'pending' ? rejectConfirmText(t) : disableConfirmText(t)}</p>
          </ConfirmBand>
        )}

        {error?.slug === skill.slug && <RowNote testId={`skill-error-${skill.slug}`}>{error.text}</RowNote>}

        {/*
          **본문은 해석하지 않는다.** 스킬 본문은 이 저장소에서 가장 레버리지가 큰 프롬프트 인젝션
          표면이다(#140 의 결정). 마크다운·HTML 로 그리면 `**굵게**` 는 굵은 글자가 되고 `<script>` 는
          사라져, 승인하는 사람이 보는 것과 에이전트가 읽는 것이 달라진다. `<pre>` 안에 원문 그대로,
          텍스트 노드로만 둔다.
        */}
        {open && (confirming && last !== null
          ? restoring === skill.slug
            ? <SkillBody slug={`${skill.slug}-previous`} body={last} />
            : (
              <div data-testid={`skill-lines-${skill.slug}`}>
                <p className="mb-1.5 text-meta text-fg-muted">{t('skills.toConfirm.diff', { lines: diffCount(last, skill.body, t) })}</p>
                <LineDiff before={last} after={skill.body} label={t('skills.toConfirm.diffLabel', { name: skill.slug })} />
              </div>
            )
          : <SkillBody slug={skill.slug} body={skill.body} before={changed.has(skill.slug) ? before.get(skill.slug) : undefined} />
        )}
      </div>
    );
  };

  const chip = (id: GroupId | null, text: string) => (
    <button key={id ?? 'all'} type="button" aria-pressed={only === id} data-testid={`skill-filter-${id ?? 'all'}`}
      className={`rounded-row border px-3 py-1.5 ${only === id ? 'border-state-active bg-state-active-surface font-semibold text-fg' : 'border-border bg-surface-raised text-fg hover:bg-surface-hover'}`}
      onClick={() => setOnly(id)}>
      {only === id && <span aria-hidden="true" className="text-state-active">✓ </span>}
      {id === 'confirm' && only !== id && byGroup(id).length > 0 && <span aria-hidden="true">! </span>}{text}
    </button>
  );

  return (
    <SettingsPage
      section="skills"
      description={t('skills.group.subtitle')}
      layout="page"
      // 못 읽었을 때는 오류 칸의 [다시 시도]가 같은 일을 한다.
      action={Array.isArray(skills) ? <Button onClick={reload}>{t('skills.list.refresh')}</Button> : undefined}
    >
      {skills === null && <Skeleton label={t('skills.list.loading')} />}
      {skills === 'error' && <LoadError title={t('skills.list.loadFailed')} note={t('skills.list.loadFailedNote')} onRetry={reload} />}
      {/* 그 사이 다른 사람이 지워 줄이 없어졌으면 목록 위에라도 말한다. */}
      {error && Array.isArray(skills) && !rows.some((s) => s.slug === error.slug) && <RowNote className="mb-6">{error.text}</RowNote>}

      {Array.isArray(skills) && rows.length === 0 && <EmptyBox testId="skills-empty" title={t('skills.empty.title')} note={t('skills.empty.note')} />}
      {rows.length > 0 && (
        <>
          <div className="mb-5 flex flex-wrap gap-2">
            {chip(null, `${t('skills.filter.all')} ${rows.length}`)}
            {groups.map((g) => chip(g.id, `${t(g.title)} ${byGroup(g.id).length}`))}
          </div>
          {shown.map((g) => {
            const items = byGroup(g.id);
            return (
              <section key={g.id} data-testid={`skills-group-${g.id}`} className="mb-6">
                <h3 className="mb-2 text-body font-semibold text-fg">{t(g.title)} <span className="font-normal text-fg-muted">{items.length}</span></h3>
                {g.id === 'confirm' && items.length > 0 && <p className="-mt-1 mb-2 break-keep text-meta text-fg-muted">{t(delegates?.delegates.length === 0 ? 'skills.toConfirm.aboutNone' : 'skills.toConfirm.about')}</p>}
                {items.length === 0
                  ? <p className="text-fg-muted">{t('skills.group.none')}</p>
                  : <div className="divide-y divide-border rounded-card border border-border bg-surface-raised">{items.map((s) => row(s, g.id))}</div>}
              </section>
            );
          })}
          <p className="break-keep px-0.5 text-meta text-fg-muted">{t('skills.footnote')}</p>
        </>
      )}
    </SettingsPage>
  );
}
