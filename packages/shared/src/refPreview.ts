// 앱 안 링크(글·첨부) 미리보기 요약 — 서버 `POST /messages/previews`·`POST /attachments/meta` 의 계약.
// 본문의 `harkroom://message/<id>` 링크와 첨부 id 를 칩·카드로 그릴 때 앱이 한 번에 묻는다.
//
// state 가 `ok` 가 아니면 서버는 `id`·`state` 말고 아무 칸도 싣지 않는다. 볼 수 없는 채널의 글·첨부는
// 지웠든 아니든 언제나 `locked` 다(지움 여부도 새지 않는다). 이 서버에 없는 id(다른 커뮤니티의 글 포함)는 `missing`.
// 옛 서버는 이 경로가 404 다 — 앱은 그때 지금처럼 맨 링크를 보여 준다.

/** 한 번에 물을 수 있는 id 수(서버 `ref_previews::MAX_IDS`). */
export const REF_PREVIEW_MAX_IDS = 50;
/** `ok` 줄의 `excerpt` 최대 글자 수(서버 `ref_previews::EXCERPT_CHARS`). */
export const REF_PREVIEW_EXCERPT_CHARS = 120;

export const REF_PREVIEW_STATES = ['ok', 'locked', 'deleted', 'missing'] as const;
export type RefPreviewState = (typeof REF_PREVIEW_STATES)[number];

/** `ok` 가 아닌 줄 — id 와 state 뿐이다. */
export interface RefPreviewHidden {
  id: string;
  state: Exclude<RefPreviewState, 'ok'>;
}

export interface MessagePreviewOk {
  id: string;
  state: 'ok';
  channelId: string;
  threadRootId: string | null;
  authorId: string;
  /** ISO 8601(UTC, `Z`). */
  createdAt: string;
  kind: string;
  /** 본문 앞 120자(원문 그대로 — 멘션 토큰·마크다운이 든다). */
  excerpt: string;
  attachmentCount: number;
}
export type MessagePreview = MessagePreviewOk | RefPreviewHidden;

/** `POST /messages/previews` 요청·응답. 응답은 요청 순서대로, 같은 id 는 한 번. */
export interface MessagePreviewsRequest {
  ids: string[];
}
export interface MessagePreviewsResponse {
  previews: MessagePreview[];
}

export interface AttachmentMetaOk {
  id: string;
  state: 'ok';
  filename: string;
  contentType: string;
  sizeBytes: number;
  /** 아직 글에 안 붙은 내 업로드면 null. */
  messageId: string | null;
}
export type AttachmentMeta = AttachmentMetaOk | RefPreviewHidden;

/** `POST /attachments/meta` 요청·응답. */
export interface AttachmentMetaRequest {
  ids: string[];
}
export interface AttachmentMetaResponse {
  attachments: AttachmentMeta[];
}
