import type { AccountView } from '@harkroom/shared';
import { Identity } from './Identity';

/** DM 상대의 얼굴 — 한 명이면 그 사람, 여럿이면 수, 혼자 쓰는 메모면 나. DM 목록과 DM 머리가 같이 쓴다. */
export function DmAvatar({ peers, accounts, me }: {
  peers: string[]; accounts: Record<string, AccountView>; me: AccountView | null | undefined;
}) {
  if (peers.length > 1) {
    return <span className="grid h-6 w-6 place-items-center rounded-avatar bg-fg-subtle text-meta font-semibold text-fg-on-strong">{peers.length}</span>;
  }
  return <Identity account={peers.length === 0 ? me ?? undefined : accounts[peers[0]!]} className="h-6 w-6" variant="avatar" />;
}
