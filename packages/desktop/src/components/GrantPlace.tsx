import { Fragment } from 'react';
import type { GrantPlace, GrantRow } from '@harkroom/shared';
import { useT } from '../i18n/useT';
import type { CardSource } from './MandateLineBody';

/**
 * 7일 허락이 통하는 저장소와 위치(designer 시안 v1) — 승인 카드와 허가 목록이 같이 쓴다. 저장소가 아닌 폴더면 `repo` 가 비고 `path` 가
 * 절대 경로다. 경로는 서식을 먹이지 않고 줄이지도 않는다.
 */

function placeOf(repo: unknown, path: unknown): GrantPlace | null {
  return typeof repo === 'string' && typeof path === 'string' && path !== '' ? { repo, path } : null;
}

/** 카드에 적힌 위치. 원본을 볼 수 있는 거울에는 `permissionMirror` 로 같은 칸이 온다. */
export function readPlace(src: CardSource): GrantPlace | null {
  const p = (src.mirror ?? src.request)?.place as { repo?: unknown; path?: unknown } | null | undefined;
  return p && typeof p === 'object' ? placeOf(p.repo, p.path) : null;
}

export function rowPlace(g: GrantRow): GrantPlace | null {
  return placeOf(g.repo ?? '', g.repoPath);
}

/** 「/」 뒤에서만 줄을 바꾸고, 그래도 길면 아무 데서나 접는다. */
function PathText({ value }: { value: string }) {
  const parts = value.split('/');
  return (
    <bdi dir="ltr" className="whitespace-pre-wrap font-mono text-fg [overflow-wrap:anywhere]">
      {parts.map((p, i) => <Fragment key={i}>{p}{i < parts.length - 1 && <>/<wbr /></>}</Fragment>)}
    </bdi>
  );
}

/** 확인 창의 글(`<p>`) 안에도 서므로 `span` 으로만 짠다. */
export function PlaceRows({ place }: { place: GrantPlace }) {
  const t = useT();
  return (
    <span className="mt-0.5 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 text-meta" data-testid="grant-place">
      <span className="text-fg-muted">{t('grantPlace.repo')}</span>
      <span data-testid="grant-place-repo">{place.repo ? <PathText value={place.repo} /> : <b className="font-semibold text-fg">? {t('grantPlace.repoUnknown')}</b>}</span>
      <span className="text-fg-muted">{t('grantPlace.path')}</span>
      <span data-testid="grant-place-path">{place.repo && place.path === '.' ? <span className="text-fg">{t('grantPlace.top')}</span> : <PathText value={place.path} />}</span>
    </span>
  );
}
