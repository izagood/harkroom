import { useEffect, useRef, useState } from 'react';
import { useActiveStore } from '../state/communities';
import { getController } from '../state/controller';
import { MessageBody } from './MessageBody';
import { ApiError } from '../lib/api';
import type { ChannelDoc } from '@harkroom/shared';
import type { SectionId } from './settings/sections';
import { useLocale, useT } from '../i18n/useT';
import { dateTimeText } from '../lib/localeText';
import { errorText } from '../lib/errorText';
import { monthDayLabel } from '../lib/day';
import { ActionButton } from './ui/ActionButton';
import { EmptyState, ErrorState, LoadingState } from './ui/PaneState';
import { WarnGlyph } from './ui/glyphs';

interface ChannelDocPanelProps {
  channelId: string;
  /** 문서 본문의 멘션을 눌렀을 때 갈 곳(#279). `MessageBody` 로 그대로 넘긴다. */
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
}

/** 서버가 준 시각을 `expectedUpdatedAt`(epoch ms) 로. 아직 아무도 안 썼으면 null 이다. */
function expectationOf(doc: ChannelDoc | undefined | null): number | null {
  return doc?.updatedAt ? new Date(doc.updatedAt).getTime() : null;
}

/**
 * 채널 문서 패널(#188). 읽기 모드가 기본이고 편집으로 전환한다.
 *
 * 이 컴포넌트가 지켜야 하는 것 세 가지:
 *
 * 1. **조회 실패를 빈 문서로 보여주지 않는다.** 실패는 오류로 뜬다 — 못 읽은 문서를
 *    "비어 있다"로 보여 주면 사람이 그 위에 저장해서 남의 문서를 지운다.
 * 2. **409 는 사람에게 보이고, 편집 내용은 사라지지 않는다.** 낙관적 동시성이 막으려던 것은
 *    조용한 손실이다. 남의 것을 덮어쓰지 않으려고 내 것을 조용히 버리면 손실의 주체만
 *    바뀐다. 그래서 내 편집은 편집칸에 그대로 두고 서버의 현재 본문을 **나란히** 보여
 *    준다. 다시 누르는 저장은 "봤고 내 것으로 간다"는 뜻이라 그때는 통과한다.
 * 3. **편집 중에 스토어가 편집칸을 덮지 않는다.** 초안은 편집 모드로 들어갈 때 한 번만
 *    스토어에서 뜬다. 스토어를 `useEffect` 의존성으로 걸어 매번 맞추면 문서가 갱신되는
 *    순간 타이핑 중인 내용이 날아간다.
 */
export function ChannelDocPanel({ channelId, onOpenProfile, onOpenSettings }: ChannelDocPanelProps) {
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const doc = useActiveStore((s) => s.channelDocs[channelId]);

  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  /** [다시 시도] 를 누른 수 — 늘면 아래 효과가 다시 받는다. */
  const [attempt, setAttempt] = useState(0);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState('');
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  /** 409 를 받았을 때 서버에 있던 본문. 내 편집과 나란히 보여 주기 위한 것이다. */
  const [theirBody, setTheirBody] = useState<string | null>(null);
  /**
   * 내가 읽은 판. 저장 성공과 409 마다 갱신된다 — 409 뒤에는 서버의 최신 판이 되므로
   * 사람이 두 판을 보고 다시 누른 저장이 또 튕기지 않는다.
   */
  const expectedRef = useRef<number | null>(null);

  // 패널을 열 때마다 다시 받는다. 스토어에 있는 것으로 그리고 넘어가면 지난번에 열었던
  // 판을 보여 주고, 그 낡은 `expectedUpdatedAt` 으로 저장해 곧바로 409 가 난다.
  useEffect(() => {
    let alive = true;
    setLoading(true);
    setLoadError(null);
    getController().loadChannelDoc(channelId)
      .then((fresh) => {
        if (!alive) return;
        expectedRef.current = expectationOf(fresh);
      })
      .catch((err: unknown) => {
        if (!alive) return;
        setLoadError(errorText(err, t, t('channel.doc.unknownError')));
      })
      .finally(() => { if (alive) setLoading(false); });
    return () => { alive = false; };
  }, [channelId, attempt]);

  const startEditing = () => {
    setDraft(doc?.body ?? '');
    setTheirBody(null);
    setSaveError(null);
    setEditing(true);
  };

  const cancelEditing = () => {
    setEditing(false);
    setSaveError(null);
    setTheirBody(null);
  };

  const save = async () => {
    if (saving) return;
    setSaving(true);
    setSaveError(null);
    try {
      const saved = await getController().saveChannelDoc(channelId, draft, expectedRef.current);
      expectedRef.current = expectationOf(saved);
      setTheirBody(null);
      setEditing(false);
    } catch (err) {
      if (err instanceof ApiError && err.status === 409 && err.code === 'doc_stale') {
        const current = (err.payload as { doc?: ChannelDoc } | null)?.doc;
        // 편집칸(`draft`)은 **건드리지 않는다.** 여기서 내 편집을 버리면 이 기능이 막으려던
        // 조용한 손실을 방향만 바꿔 저지르는 것이다.
        setTheirBody(current?.body ?? '');
        expectedRef.current = expectationOf(current);
      } else {
        setSaveError(errorText(err, t, t('channel.doc.saveFailed')));
      }
    } finally {
      setSaving(false);
    }
  };

  const conflict = theirBody !== null && saveError === null;
  const updatedByHandle = doc?.updatedBy ? accounts[doc.updatedBy]?.handle ?? null : null;
  const hasDoc = !!doc?.body;

  return (
    <section aria-label={t('channel.doc.heading')} className="h-full w-full min-w-0 overflow-y-auto bg-surface-raised px-4 py-3">
      {loading && <LoadingState label={t('channel.doc.loading')} />}

      {/* 조회 실패는 오류다 — 빈 문서가 아니다(docs/design.md §4). 못 읽은 문서 위에는 쓰지 못하게 한다. */}
      {!loading && loadError !== null && (
        <ErrorState
          title={t('channel.doc.loadFailed')}
          detail={loadError}
          action={<ActionButton size="sm" onClick={() => setAttempt((n) => n + 1)}>{t('common.retry')}</ActionButton>}
        />
      )}

      {!loading && loadError === null && !editing && !hasDoc && (
        <EmptyState
          title={t('channel.doc.noneYet')}
          detail={t('channel.doc.noneYetDetail')}
          action={<ActionButton variant="solid" onClick={startEditing}>{t('channel.doc.write')}</ActionButton>}
        />
      )}

      {!loading && loadError === null && (editing || hasDoc) && (
        <div className="rounded-card border border-border bg-surface-raised px-5 pb-4 pt-3 [overflow-wrap:anywhere]">
          <div className="flex min-h-[28px] flex-wrap items-center gap-2 text-sub text-fg-muted">
            {/* "누가 언제"는 실제로 저장된 판에만 붙는다 — 아무도 쓰지 않은 문서에 지금 시각을 붙이면 거짓말이다. */}
            {doc?.updatedAt && (
              <span title={dateTimeText(doc.updatedAt, locale)}>
                {t('channel.doc.updated', {
                  who: updatedByHandle ?? t('channel.doc.unknownAuthor'),
                  when: monthDayLabel(doc.updatedAt, locale),
                })}
              </span>
            )}
            {editing
              ? <span className="ml-auto rounded-row border border-border-strong px-2 py-0.5 text-meta">{t('channel.doc.editing')}</span>
              : <span className="ml-auto"><ActionButton size="sm" onClick={startEditing}>{t('channel.doc.edit')}</ActionButton></span>}
          </div>

          {editing && (conflict || saveError !== null) && (
            <div role="alert" className="mt-2.5 flex items-start gap-2.5 rounded-row border border-warning-border bg-warning-surface px-3 py-2">
              <span className="mt-0.5 shrink-0 text-warning"><WarnGlyph /></span>
              <div className="min-w-0">
                <p className="font-semibold text-fg">{t(conflict ? 'channel.doc.conflict' : 'channel.doc.saveFailed')}</p>
                <p className="text-sub text-fg-muted">{t(conflict ? 'channel.doc.conflictDetail' : 'channel.doc.saveFailedDetail')}</p>
                {!conflict && <p className="text-sub text-fg-muted">{saveError}</p>}
              </div>
            </div>
          )}

          {editing ? (
            <textarea
              autoFocus
              aria-label={t('channel.doc.editLabel')}
              className="mt-2.5 block min-h-[14rem] w-full resize-y rounded-row border border-border-strong bg-field px-3 py-2.5 font-mono text-sub leading-relaxed"
              rows={12}
              value={draft}
              // 저장이 도는 동안 친 글자는 그 저장에 실리지 않고 창이 닫히며 사라진다 — 그동안은 잠근다.
              readOnly={saving}
              onChange={(e) => setDraft(e.target.value)}
              placeholder={t('channel.doc.placeholder')}
            />
          ) : (
            <div className="mt-2 text-fg">
              <MessageBody
                body={doc?.body ?? ''}
                messageId={`channel-doc:${channelId}`}
                onOpenProfile={onOpenProfile}
                onOpenSettings={onOpenSettings}
              />
            </div>
          )}

          {/* 409 뒤에만 나온다. 내 글은 위 칸에 그대로 있고 서버의 것은 여기 있다 — 둘을 보고 사람이 정한다. */}
          {editing && theirBody !== null && (
            <section className="mt-2.5 rounded-row border border-dashed border-warning-border px-3 py-2">
              <h3 className="text-sub font-semibold text-warning">{t('channel.doc.theirs')}</h3>
              <pre className="mt-1 whitespace-pre-wrap font-mono text-sub leading-relaxed text-fg [overflow-wrap:anywhere]">
                {theirBody === '' ? t('channel.doc.empty') : theirBody}
              </pre>
            </section>
          )}

          {editing && (
            <div className="mt-3 flex flex-wrap items-center gap-2">
              <span className="mr-auto text-sub text-fg-muted">{t('channel.doc.hint')}</span>
              <ActionButton onClick={cancelEditing} disabled={saving}>{t('channel.doc.cancel')}</ActionButton>
              <ActionButton variant="solid" busy={saving} onClick={() => void save()}>
                {t(saving ? 'channel.doc.saving' : theirBody !== null ? 'channel.doc.overwrite' : saveError !== null ? 'channel.doc.saveAgain' : 'channel.doc.save')}
              </ActionButton>
            </div>
          )}
        </div>
      )}
    </section>
  );
}
