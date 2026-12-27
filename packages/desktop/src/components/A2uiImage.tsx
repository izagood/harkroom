import { useEffect, useState, type CSSProperties } from 'react';
import { A2UI_IMAGE_SIZES, type A2uiImageFit, type A2uiImageVariant } from '@harkroom/shared/a2ui';
import { acquireAttachmentUrl, peekAttachmentUrl } from '../lib/attachmentUrlCache';

/**
 * 카탈로그 v8 Image — A2UI 기본 카탈로그 Image 에서 `url` 대신 **첨부 id** 만 받는다.
 *
 * - 바이트는 기존 첨부 받기 길(`fetchAttachment` → objectURL, `attachmentUrlCache`)로만 받는다. 외부 URL·`data:`
 *   는 칸이 없어 올 수 없고, 서버는 저장 때 같은 채널의 그림 첨부인지 봤다.
 * - variant 마다 고정 상자(`A2UI_IMAGE_SIZES`, 폭·높이 px, 칸보다 넓으면 칸 폭) — 그림이 오기 전(sunken 바탕)과 뒤가 같다.
 * - `description` 은 대체 글(`alt`)이다. 받기에 실패하면 깨진 그림 대신 같은 상자에 대체 글을 보인다.
 */
export const A2UI_IMAGE_OBJECT_FIT: Record<A2uiImageFit, CSSProperties['objectFit']> = {
  contain: 'contain',
  cover: 'cover',
  fill: 'fill',
  none: 'none',
  scaleDown: 'scale-down',
};

export function imageSizeOf(variant: unknown) {
  return A2UI_IMAGE_SIZES[(typeof variant === 'string' && Object.hasOwn(A2UI_IMAGE_SIZES, variant) ? variant : 'mediumFeature') as A2uiImageVariant];
}

function useImageUrl(id: string): { url: string | null; failed: boolean } {
  const [state, setState] = useState<{ id: string; url: string | null; failed: boolean }>(() => ({ id, url: peekAttachmentUrl(id), failed: false }));
  useEffect(() => {
    let alive = true;
    const cached = peekAttachmentUrl(id);
    setState((s) => (s.id === id && s.url === cached && !s.failed ? s : { id, url: cached, failed: false }));
    let lease: ReturnType<typeof acquireAttachmentUrl>;
    try {
      lease = acquireAttachmentUrl(id);
    } catch {
      // 연결이 아직 없는 자리(미리보기·시험) — 그리기를 멈추지 않고 대체 글 상자로.
      setState({ id, url: null, failed: true });
      return;
    }
    lease.promise
      .then((url) => {
        if (alive) setState((s) => (s.id === id && s.url === url ? s : { id, url, failed: false }));
      })
      .catch(() => {
        if (alive) setState({ id, url: null, failed: true });
      });
    return () => {
      alive = false;
      lease.release();
    };
  }, [id]);
  if (state.id !== id) return { url: peekAttachmentUrl(id), failed: false };
  return { url: state.url, failed: state.failed };
}

export function A2uiImage({ node }: { node: { id?: string; attachmentId?: unknown; description?: unknown; fit?: unknown; variant?: unknown } }) {
  const attachmentId = typeof node.attachmentId === 'string' ? node.attachmentId : '';
  const description = typeof node.description === 'string' ? node.description : '';
  const size = imageSizeOf(node.variant);
  const fit = A2UI_IMAGE_OBJECT_FIT[(typeof node.fit === 'string' && Object.hasOwn(A2UI_IMAGE_OBJECT_FIT, node.fit) ? node.fit : 'fill') as A2uiImageFit];
  const { url, failed } = useImageUrl(attachmentId);
  const box: CSSProperties = {
    // 폭·높이 모두 px 고정이고 칸보다 넓으면 칸 폭으로 줄인다 — 그림 비율을 따라 넓어지지 않는다(받기 전·뒤 같은 상자).
    height: size.height,
    width: size.width,
    maxWidth: '100%',
  };
  const shape = size.round ? 'rounded-full' : 'rounded-[6px]';
  return (
    <div
      data-a2ui="Image"
      data-variant={typeof node.variant === 'string' ? node.variant : 'mediumFeature'}
      data-testid={`a2ui-image-${node.id ?? ''}`}
      style={box}
      className={`shrink-0 overflow-hidden bg-surface-sunken ${shape}`}
    >
      {url ? (
        <img src={url} alt={description} draggable={false} className="block h-full w-full" style={{ objectFit: fit }} />
      ) : failed ? (
        <div role="img" aria-label={description} className="flex h-full w-full items-center justify-center overflow-hidden p-1 text-center text-meta text-fg-subtle">
          {size.height >= 60 ? <span className="line-clamp-3">{description}</span> : null}
        </div>
      ) : (
        <div role="img" aria-label={description} aria-busy="true" className="h-full w-full" />
      )}
    </div>
  );
}
