/** 사람이 적은 서버 주소가 왜 못 쓰는 것인지. 맞으면 `null`. */
export type AddressReason = 'empty' | 'scheme';

/**
 * `community.example.com` 처럼 앞을 빼고 넣으면 요청이 그 서버가 아니라 앱 자신에게 가서 「서버에 닿지 못했다」만
 * 남는다 — 무엇을 고칠지 알 수 없으므로 보내기 전에 가른다. `http://` 도 받는다: 이 컴퓨터나 집 안의 서버가 쓴다.
 */
export function serverAddressReason(value: string): AddressReason | null {
  const text = value.trim();
  if (!text) return 'empty';
  return /^https?:\/\/[^/\s]/i.test(text) && URL.canParse(text) ? null : 'scheme';
}
