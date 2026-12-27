import type { AccountView } from '@harkroom/shared';
import { useActiveStore } from '../../state/communities';

/** 계정 id → 화면에 적을 이름. 표시 이름은 겹칠 수 있다 — 키나 비밀을 줄 상대가 누구인지 갈리게, 겹칠 때만 @handle 을 붙인다. */
export function useNames(): (id: string) => string {
  const accounts = useActiveStore((s) => s.accounts);
  const shown = (a: AccountView) => a.displayName || a.handle;
  const count = new Map<string, number>();
  for (const a of Object.values(accounts)) count.set(shown(a), (count.get(shown(a)) ?? 0) + 1);
  return (id) => {
    const a = accounts[id];
    if (!a) return id.slice(0, 8);
    return count.get(shown(a))! > 1 ? `${shown(a)} (@${a.handle})` : shown(a);
  };
}
