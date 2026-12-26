/** 파일 탭의 종류 — 그림·문서·자료. */
export const FILE_KINDS = ['image', 'doc', 'data'] as const;
export type FileKind = (typeof FILE_KINDS)[number];

const DOC_EXT = /\.(pdf|docx?|pptx?|key|pages|hwpx?|odt|odp|rtf|md|markdown|txt|html?)$/i;
const IMAGE_EXT = /\.(png|jpe?g|gif|webp|svg|heic|avif|bmp)$/i;
const DOC_TYPE = /^(application\/(pdf|msword|rtf|vnd\.(ms-powerpoint|openxmlformats-officedocument\.(wordprocessingml|presentationml).*|oasis\.opendocument\.(text|presentation)))|text\/(plain|markdown|html|rtf))/i;

/**
 * 사람이 읽는 글이면 문서, 그림이면 그림, 나머지(표·로그·압축·코드·영상)는 자료다.
 * 이름의 확장자를 먼저 본다 — `.csv`·`.log` 도 `text/plain` 으로 올라오는 일이 흔하다.
 */
export function fileKind(f: { filename: string; contentType: string }): FileKind {
  if (IMAGE_EXT.test(f.filename)) return 'image';
  if (DOC_EXT.test(f.filename)) return 'doc';
  if (/\.[a-z0-9]{1,8}$/i.test(f.filename)) return f.contentType.startsWith('image/') ? 'image' : 'data';
  if (f.contentType.startsWith('image/')) return 'image';
  return DOC_TYPE.test(f.contentType) ? 'doc' : 'data';
}
