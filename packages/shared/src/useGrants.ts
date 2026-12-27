/**
 * 「사용 허용」 — 소유자가 자기 에이전트를 누가 어느 단계까지 쓰게 할지 정한 줄(마이그레이션 268)을 화면과 주고받는 꼴.
 *
 * **무엇을 볼 수 있고 무엇을 거둘 수 있는지는 전부 서버가 정해 싣는다.** 화면은 받은 값을 그대로 그린다 — 여기서 다시 가르거나
 * 받은 이름을 숨기지 않는다. 길이 없거나 기능이 꺼진 서버는 404 로 답하고, 그때 화면은 옛 「누가 부를 수 있나」를 그린다.
 */

export type UseStage = 1 | 2 | 3;
export type UseSubjectKind = 'person' | 'group' | 'channel_members' | 'anyone';

/** 넓은 대상(`channel_members`·`anyone`)에는 `id` 가 없다. */
export interface UseSubject { kind: UseSubjectKind; id: string | null }

/** 허용이 통하는 자리. 보는 사람이 못 보는 채널이면 `hidden` 이고 id 도 이름도 오지 않는다. */
export type UsePlace =
  | { kind: 'all' }
  | { kind: 'channel'; channelId: string }
  | { kind: 'hidden' };

/** 이름표가 붙은 항목. 비밀·연결의 이름은 소유자와 관리자의 답에만 실린다. */
export interface UseItemRef { id: string; name: string; /** 지금은 정지된 비밀. 아니면 칸이 없다. */ paused?: true }
export interface UseItems { secrets: UseItemRef[]; apis: UseItemRef[]; memory: boolean; mcp: string[] }

/** 쓸 수 있는 만큼. `null` 은 「허용 없음」이다. */
export interface UseLevel { stage: UseStage; items: UseItems; expiresAt: string | null }

/** 거둔 뒤의 수준이 어디서 오나. `group` 은 이 에이전트에 허용된 그룹만 온다. */
export type UseWhy =
  | { kind: 'none' }
  | { kind: 'person' }
  | { kind: 'group'; groupId: string }
  | { kind: 'channel_members' }
  | { kind: 'anyone' };

/**
 * 줄 하나를 거뒀을 때 한 자리에서 바뀌는 것. 못 보는 채널은 서버가 한 줄로 묶는다 — 가장 높은 단계, 켜지는 항목 전부, 가장 늦은
 * 기한이고, 채널이 몇인지는 싣지 않는다. 그룹 줄도 누구인지와 몇 명인지는 싣지 않는다.
 */
export interface UseAfterRow {
  /** 서버가 고른 표지. 화면은 뜻을 읽지 않고 그대로 돌려보낸다. */
  key: string;
  place: UsePlace;
  before: UseLevel | null;
  after: UseLevel | null;
  why: UseWhy;
  /** `before` 보다 `after` 가 더 주는 것(서버 판정). 없으면 칸이 없다. */
  gains?: { stage?: true; items?: UseItems; expiry?: true };
}

/** 거두기의 앞날. `unknown` 은 서버가 셈하지 못했다는 뜻이고 「남는 것이 없다」가 아니다. */
export type UseAfter = { kind: 'known'; rows: UseAfterRow[] } | { kind: 'unknown' };

export interface UseGrantView {
  id: string;
  /** 이 줄의 판. 고칠 때 그대로 돌려보낸다. */
  rev: string;
  subject: UseSubject;
  place: UsePlace;
  stage: UseStage;
  items: UseItems;
  expiresAt: string | null;
  /** 만료 판정은 서버 시계로 한다. */
  expired: boolean;
  grantedBy: string | null;
  grantedAt: string;
  /** 이 사람이 든 허용된 그룹 가운데 이 줄보다 더 주는 것. 없으면 `null`. */
  belowGroupId: string | null;
  after: UseAfter;
  /** 지금 보는 사람이 거둘 수 있나. `owner_only` 면 소유자만 거둘 수 있다. */
  revoke: 'allowed' | 'owner_only';
}

export interface UseGrantList {
  viewer: 'owner' | 'admin';
  grants: UseGrantView[];
  /** 이 에이전트가 지금 가진 항목 — 고를 수 있는 전부. 소유자에게만 온다. */
  holds?: UseItems;
  /** 에이전트가 소유자의 구독 계정으로 도나. 소유자에게만 온다. */
  subscription?: boolean;
  /** 바꾸기 전의 호출 범위. 허용이 하나도 없을 때 한 줄로 알린다. */
  former?: { scope: 'community' | 'channel' | 'list'; accountIds: string[]; until: string } | null;
}

/** 고치는 줄의 자리. 못 보는 채널의 줄은 `keep` 이나 `all` 만 된다. */
export type UsePlaceWrite = { kind: 'keep' } | { kind: 'all' } | { kind: 'channel'; channelId: string };

export interface UseGrantWrite {
  subject: UseSubject;
  place: UsePlaceWrite;
  stage: UseStage;
  items: { secretIds: string[]; apiIds: string[]; memory: boolean; mcp: string[] };
  expiresAt: string | null;
}

/** 쓰기 전에 묻는 영향. 쓰지 않는다. */
export interface UseGrantPreview {
  /** 이 줄 때문에 낮아지는 경우 — 지금 그룹으로 받는 수준. */
  lowers: { groupId: string; from: UseLevel } | null;
  /** 줄이면 멈추는, 지금 도는 일의 수. */
  stops: number;
}

/** 거두거나 줄인 뒤 하던 일. `unreachable` 은 멈췄는지 알 수 없는 일이 도는 기기 이름. */
export interface UseStopping { count: number; unreachable: string[] }

export type UseGrantWriteResult =
  | { outcome: 'saved'; grant: UseGrantView; stopping: UseStopping }
  /** 같은 대상·자리의 줄이 이미 있다. */
  | { outcome: 'exists'; grant: UseGrantView }
  /** 그 사이 누가 고쳤다. `null` 이면 거둬졌다. */
  | { outcome: 'changed'; grant: UseGrantView | null }
  /** 에이전트가 이제 갖고 있지 않은 항목이 있다. */
  | { outcome: 'not_held'; missing: { secretIds: string[]; apiIds: string[]; mcp: string[] }; holds: UseItems };

/** 화면이 보여 준 앞날. 「모른 채 거두기」는 `null` 이고 소유자만 된다. */
export type UseSeen = { key: string; after: UseLevel | null }[] | null;

export type UseRevokeResult =
  | { outcome: 'revoked'; after: UseAfter; stopping: UseStopping }
  /** 본 것보다 많이 남는다 — 거두지 않았다. */
  | { outcome: 'more_remains'; after: UseAfter }
  /** 소유자만 거둘 수 있다 — 거두지 않았다. 늘어나는 것은 `after` 의 `gains` 에 있다. */
  | { outcome: 'owner_only'; after: UseAfter }
  /** 앞날을 셈하지 못했다 — 거두지 않았다. */
  | { outcome: 'unknown' }
  | { outcome: 'gone' };

/** 허용받은 사람이 자기 것만 보는 답. 비밀과 연결은 수만 온다. */
export interface MyUse {
  rows: {
    place: UsePlace; stage: UseStage; expiresAt: string | null; expired: boolean;
    counts: { secrets: number; apis: number; memory: boolean; mcp: number };
  }[];
}

export const useItemCount = (i: UseItems): number =>
  i.secrets.length + i.apis.length + i.mcp.length + (i.memory ? 1 : 0);
