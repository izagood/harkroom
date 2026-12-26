import { useLayoutEffect, useMemo, useRef, useState, useEffect, useId, type ReactNode } from 'react';
import { useHostDocument, viewOf } from '../lib/hostDocument';
import { MAX_MESSAGE_BODY_CHARS, messagePermalink, parseMessagePermalink, type ScheduledMessageView } from '@harkroom/shared';
import type { AgentModelPick, AttachmentRow } from '@harkroom/shared';
import { getActiveStore, useActiveStore, useCommunityRegistry, type AppStore } from '../state/communities';
import { NO_TEAMS } from '../state/appStore';
import { getController } from '../state/controller';
import { ApiError } from '../lib/api';
import { errorText } from '../lib/errorText';
import {
  MentionSuggestList, mentionMatches, rankWithChannelFirst, asAccountCandidates, asGroupCandidates,
  asTeamCandidates, MAX_SUGGESTIONS, MAX_GROUP_SUGGESTIONS, type Candidate,
} from './MentionSuggest';
import { PendingAttachmentTile } from './Attachments';
import {
  discardUploads, retryUpload, returnUploads, startUploads, takeUploads, uploadPercent, waitForUploads,
  UploadFailedError,
} from '../lib/attachmentUploads';
import {
  mentionQueryAt, applyMention, withStickyMentions, keepMentioned, bodyRecipients,
  stickyKeyOf, stickyNameOf, bodyAsHandles,
  type MentionQuery,
} from '../lib/mention';
import { sentHistory, stepHistory, type HistoryWalk } from '../lib/inputHistory';
import { composerToolbarStorage, undoSendStorage } from '../lib/prefs';
import { announceScheduledChange, useScheduledChange } from '../lib/scheduledChange';
// 붙여넣기가 누구를 부르는지 · 인용으로 바꾸는 방법. 판정은 서버가 쓰는 것과 같은
// 함수 하나(`mentionedHandles`)에 얹혀 있다 — 그 파일의 주석이 근거다.
import { callsInText, quoteText, MANY_CALLS } from '../lib/pasteCalls';
// 입력 중인 코드에 면을 깔고(겹판), ⌘E 로 감싸거나 벗긴다. 무엇이 코드인지는 보낸 뒤
// 메시지를 그리는 것과 **같은 함수**(`splitCode`)가 정한다 — 그 파일의 주석이 근거다.
import { continueList, formatShortcut, inFence, toggleFence, toggleInline, toggleLinePrefix, type FormatEdit } from '../lib/mdFormat';
import { ComposerToolbar, type FormatKind } from './ComposerToolbar';
import { focusKind, recordEnter, type EnterRoute, type SendOutcome } from '../lib/enterTrace';
import { QUICK_REACTIONS } from './Reactions';
import { COMPOSER_BOX, ComposerEditor, type ActiveFormats, type ComposerKeyEvent, type ComposerPasteEvent, type ComposerTextBox } from './ComposerEditor';
import { toggleCode } from '../lib/codeMarks';
// 하이퍼링크를 **쓰는** 쪽(⌘K · 고른 글 위에 주소 붙여넣기). 그리는 쪽은 #216 부터 있었다 —
// 무엇이 링크 문법인지는 렌더러가 쓰는 함수(`linkAt`)가 정한다. 그 파일의 주석이 근거다.
import { toggleLink, linkFromPaste, applyPastedLink, type PastedLink } from '../lib/linkMarks';
// 파일 드래그의 판정은 창 전체 안전망(`useFileDropGuard`)과 **같은 함수**를 쓴다.
import { isFileDrag } from '../lib/fileDrag';
import { ConfirmDialog } from './ConfirmDialog';
import type { Translate } from '../i18n';
import { useLocale, useT } from '../i18n/useT';
import { dateTimeText, numberText } from '../lib/localeText';
import { scheduleFailText, scheduleTimeText } from '../lib/scheduleText';
import { AgentModelChip } from './AgentModelChip';
import { formatModelValue, isModelShortcut, picksToSend, setByAgentHandle, threadRowFor, type ModelValue } from '../lib/threadModels';

/**
 * 남은 글자를 세어 보이기 시작하는 지점 — 상한의 9할이다.
 *
 * 항상 보이게 두지 않는 이유: 평소 대화는 한두 줄이고, 그때 `7,912자 남음` 은 아무에게도
 * 필요 없는 숫자가 컴포저에 상주하는 것이다. 사람이 상한을 알아야 하는 순간은 상한이 손에
 * 잡힐 때뿐이고, 9할이면 남은 800자로 문장을 마무리할지 나눌지 판단할 여유가 있다.
 */
const BODY_COUNT_FROM = Math.floor(MAX_MESSAGE_BODY_CHARS * 0.9);

/**
 * 고정이 없는 자리가 읽는 빈 목록. **모듈 상수인 것이 요점이다** — 읽는 자리에서 `?? []`
 * 를 적으면 렌더마다 새 배열이 나고, 그것을 의존에 둔 `useMemo` 가 매 렌더 다시 돈다
 * (`appStore.ts::NO_TEAMS` 와 같은 근거).
 */
const NO_STICKY: string[] = [];
const NO_PICKS: Record<string, ModelValue> = {};

/**
 * 이만큼 긴 글을 붙여넣으면 **파일로 넘길 길을 제안한다.**
 *
 * 상한(`MAX_MESSAGE_BODY_CHARS`)이 아니라 그보다 훨씬 앞인 이유: 상한은 서버가 받아 주는
 * 한계이고, 이 수는 **대화가 읽히는 한계**다. 코드 파일이나 로그를 통째로 붙여넣으면
 * 상한 안이어도(2천~8천자) 그 한 통이 채널을 몇 화면 밀어내서, 그 앞뒤의 대화가 스크롤
 * 밖으로 사라진다 — 붙여넣은 사람이 잃는 것이 아니라 **읽는 사람이** 잃는다.
 *
 * 2,000자로 잡은 근거: 이 앱의 메시지 한 통은 대략 60자에 한 줄이고(`messageWidth`),
 * 2,000자면 30줄 남짓이라 노트북 화면 하나를 그 한 통이 채운다. 그보다 짧으면 대화가
 * 밀린다고 말하기 어렵고, 더 길게 잡으면 이미 밀린 뒤에 제안하는 셈이 된다.
 *
 * **막지 않는다 — 제안만 한다.** 붙여넣은 글은 그대로 초안에 들어가고, 파일로 옮기는 것은
 * 사람이 버튼을 누를 때만 일어난다(붙여넣기의 규칙: `onPaste` 주석).
 */
const PASTE_AS_FILE_CHARS = 2_000;

/**
 * '입력 중' 갱신 간격. 글자마다 소켓으로 보내면 한 문장에 수십 번 오간다. 서버의 만료
 * 창(6초)보다 넉넉히 짧게만 갱신하면 한 번 놓쳐도 표시가 끊기지 않는다.
 */
const TYPING_THROTTLE_MS = 3_000;


/**
 * 서버가 거절한 까닭은 공통 번역(`lib/errorText`)을 거치고, 서버의 답이 아닌 실패(끊김 등)는 기본 문구로 떨어뜨린다 —
 * 날 `Failed to fetch` 를 입력칸 위에 세우지 않는다.
 */
function failureText(err: unknown, t: Translate, fallback: string, what = fallback): string {
  return err instanceof ApiError ? errorText(err, t, what) : fallback;
}

/**
 * 클립보드에서 온 파일에 이름을 붙인다.
 *
 * 스크린샷을 붙여넣으면 OS 는 이름 없는 바이트만 준다 — 웹뷰에 따라 전부 `image.png` 하나로
 * 고정되기도 한다. 그대로 올리면 채널 파일 목록(#232)이 `image.png` 열 개가 되어 **어느 것이
 * 어느 것인지 구분할 수 없다.** 올린 순간의 시각을 이름에 박아 그 구분을 되살린다.
 *
 * 시각은 **로컬 시각**이다. UTC 를 박으면 방금 붙여넣은 사람이 자기 시계와 다른 숫자를 보고
 * 그 파일이 자기 것인지부터 의심한다 — 이름의 쓸모는 사람이 알아보는 데 있다.
 */
/**
 * 붙여넣은 **글**을 첨부 파일로 만든다(코드 전체·로그 전체를 넘기는 길).
 *
 * `.txt` 로 고정한다. 내용을 보고 `.ts`·`.py` 를 맞혀 붙이는 쪽이 친절해 보이지만, 맞히기가
 * 틀리는 순간 파일 이름이 **내용에 대한 거짓말**이 된다. 그리고 확장자를 바꿔도 얻는 것이
 * 없다: 미리보기 화이트리스트는 이미지뿐이고(`Attachments.tsx::PREVIEWABLE`), 받는 사람은
 * 어느 확장자든 내려받아 자기 편집기로 연다.
 *
 * 이름에 시각을 박는 것은 스크린샷과 같은 이유다 — 한 채널에 `pasted.txt` 가 열 개면
 * 파일 목록(#232)에서 어느 것이 어느 것인지 구분할 수 없다.
 */
export function pastedTextFile(text: string, at: Date): File {
  const p2 = (n: number) => String(n).padStart(2, '0');
  const stamp = `${at.getFullYear()}${p2(at.getMonth() + 1)}${p2(at.getDate())}`
    + `-${p2(at.getHours())}${p2(at.getMinutes())}${p2(at.getSeconds())}`;
  // `text/plain;charset=utf-8` 로 담는다 — 한글이 든 글을 charset 없이 올리면 받는 쪽
  // 브라우저가 제 기본 인코딩으로 읽어 깨진다.
  return new File([text], `pasted-${stamp}.txt`, { type: 'text/plain;charset=utf-8' });
}

export function nameClipboardFile(file: File, at: Date, seq = 0): File {
  // 사람이 진짜 파일을 복사해 붙여넣은 경우다 — 그 이름이 시각보다 언제나 낫다.
  if (file.name && file.name !== 'image.png') return file;
  const ext = file.type.split('/')[1]?.replace(/[^a-z0-9]/gi, '') || 'png';
  const p2 = (n: number) => String(n).padStart(2, '0');
  const stamp = `${at.getFullYear()}${p2(at.getMonth() + 1)}${p2(at.getDate())}`
    + `-${p2(at.getHours())}${p2(at.getMinutes())}${p2(at.getSeconds())}`;
  // 한 번에 여러 장을 붙여넣으면 초까지 같다. 순번이 없으면 이름이 통째로 겹쳐서
  // 목록에서 서로를 가린다 — 첫 장만 이름을 그대로 두고 나머지에 번호를 붙인다.
  const tail = seq > 0 ? `-${seq + 1}` : '';
  return new File([file], `screenshot-${stamp}${tail}.${ext}`, { type: file.type });
}

interface Props {
  /**
   * 실패를 reject 로 알리면 초안을 되돌린다 — 쓴 글이 조용히 사라지지 않게.
   * 두 번째 인자는 이미 업로드된 첨부의 id 들이다(업로드는 파일을 고른 순간 끝나 있다).
   */
  onSend: (body: string, attachmentIds: string[], agentModels?: AgentModelPick[]) => void | Promise<unknown>;
  /**
   * 보내기를 **누른 순간** 부른다(보냄 취소 창이 끝나 실제로 나가기 전). 이번 글에만 딸린 선택(스레드의 「…에도 올리기」)을
   * 끄는 자리다 — `onSend` 는 창이 끝난 뒤에 불려서, 그 사이 친 다음 글까지 같은 선택으로 나간다.
   */
  onSubmitted?: () => void;
  placeholder?: string;
  rows?: number;
  autoFocus?: boolean;
  /** 값이 바뀌면 작성칸에 포커스를 준다(계획판 💬). */
  focusRequest?: number;
  /**
   * 고정 멘션을 담아 두는 대화의 이름. 채널을 옮기면 부르던 상대도 달라진다 —
   * 앞 채널의 에이전트를 끌고 가면 엉뚱한 곳에서 깨어난다.
   */
  scopeKey?: string;
  /**
   * 예약 발송(#222)이 글을 올릴 채널. **"이 작성창이 채널에 직접 올린다"**는 뜻이다 —
   * 없으면 예약 표면을 아예 그리지 않는다(눌러도 아무 일이 없는 죽은 버튼이 되므로).
   *
   * 답글 칸은 `reply` 를 **함께** 넘긴다. 채널만 넘기면 예약한 답글이 채널 본문으로 나가 스레드에서 사라진다.
   */
  channelId?: string;
  /**
   * 이 칸이 스레드의 답글 칸이다 — 예약하면 그 스레드의 답글로 올라가고, 목록에는 이 스레드의 예약만 선다.
   * 「채널에도 올리기」는 예약에 싣지 않는다(서버가 받지 않는다). 예약 창이 그 사실을 말한다.
   */
  reply?: {
    threadRootId: string;
    /** 예약 창에 적는 스레드 제목. 모르면 「이 스레드」로만 말한다. */
    title?: string | null;
    /** 보낼 본문을 마지막에 고친다 — 계획 단계를 묻는 중이면 그 링크가 예약한 글에도 붙어야 한다. */
    bodyFor?: (typed: string) => string;
    onScheduled?: () => void;
  };
  /**
   * 자동 멘션(#173)을 찾을 채널. 채널이 자동으로 멘션하는 에이전트를 스토어에서 찾는 열쇠다.
   *
   * `scopeKey` 와 다른 값인 이유: 스레드의 scopeKey 는 `thread:<rootId>` 지만 자동 멘션은
   * 채널의 사실이라 스레드 안에서도 그 채널의 것을 봐야 한다. 없으면 자동 멘션은 없다.
   */
  autoMentionChannelId?: string;
  /**
   * 상자 안, 본문 아래·동작줄 위에 서는 줄(입력창 개편 P3). 스레드의 「# 채널에도 올리기」가 여기 선다 —
   * 상자 밖 위에 두면 보내는 글에 딸린 선택인지 패널의 설정인지 갈리지 않는다.
   */
  belowText?: ReactNode;
}

/**
 * 보낼 예정이지만 **아직 서버로 나가지 않은** 메시지(#223).
 *
 * 왜 서버 지연이 아니라 클라이언트 보류인가 — 멘션 알림은 `postMessage` 트랜잭션 **안에서**
 * 즉시 `insertInbox` 한다. 즉시 삽입을 그대로 두고 창만 UI 에 얹으면 "알림은 이미 갔는데
 * 되돌렸다는 표시만 뜨는" 거짓 안전감이 된다. 그렇다고 삽입을 미룰 수도 없다: 이 서버에는
 * 스케줄러도 지연 작업 장치도 없고, 그것을 세우는 일은 #222(예약 발송)와 같은 기반이 필요한
 * 별개의 작업이다.
 *
 * 그래서 **클라이언트가 아예 보내지 않는다.** 되돌리면 서버도, 알림도, 에이전트도 이 메시지를
 * 본 적이 없다 — 되돌리기가 정직해진다. 이슈가 걱정한 "롱폴이 즉시 반환된다"도 서버 지연
 * 방식에서만 생기는 문제라 여기서는 아예 발생하지 않는다.
 */
interface HeldMessage {
  /** 서버로 갈 본문 — 고정 멘션까지 붙은 최종형이다. */
  body: string;
  /** 사람이 직접 친 것. 되돌리면 **이것만** 입력창으로 돌아간다(접두사까지 되돌리면 다음 전송에서 두 번 붙는다). */
  typed: string;
  /**
   * 붙인 첨부의 `localId`(`lib/attachmentUploads.ts`). **올리는 중인 것일 수 있다** — 글은
   * 첨부를 기다리지 않고 작성창을 비우고, 내보낼 때(`dispatch`) 다 올라가기를 기다린다.
   */
  attachments: string[];
  /** 이 글을 쓴 자리. 실패해서 되돌릴 때 **쓴 자리로** 돌려놓기 위해 들고 있는다. */
  scope: string;
  /**
   * 보낼 자리를 든 함수. **타이머가 터질 때의 `onSend` prop 을 쓰면 안 된다** — 컴포저
   * 인스턴스는 채널 전환에도 살아 있어서(ChannelPane 이 같은 자리에 렌더한다) 그때의 prop 은
   * 이미 새 채널을 가리킨다. 그러면 A 에서 쓴 것이 B 로 나간다 — #184 가 닫은 결함이다.
   */
  send: Props['onSend'];
  /**
   * 쓴 커뮤니티와 그 스토어. 글이 첨부를 기다리는 사이에 커뮤니티를 옮기면 활성 스토어는 남의
   * 것이다 — 실패한 글을 되돌릴 자리도, 로그아웃으로 사라졌는지 볼 자리도 **쓴 쪽**이어야 한다.
   */
  communityId: string;
  store: AppStore;
  /** "부를 상대" 칩으로 고른 모델(079). 이 글과 함께 간다 — 되돌리면 버린다(다시 고른다). */
  agentModels: AgentModelPick[];
}

export function Composer({
  onSend, onSubmitted, placeholder, rows = 2, autoFocus, focusRequest, scopeKey = '', channelId, reply, autoMentionChannelId, belowText,
}: Props) {
  // 새 창 안이면 그 창의 문서를 듣는다(`lib/hostDocument`).
  const hostDoc = useHostDocument();
  const t = useT();
  const locale = useLocale();
  const accounts = useActiveStore((s) => s.accounts);
  const groups = useActiveStore((s) => s.groups);
  /**
   * 스토어의 `null` 은 *"목록을 못 받았다"* 다(`appStore.ts::teams`). **후보를 만드는 이
   * 자리에서는 빈 목록이 사실이다** — 그 목록을 안 주는 서버는 `@팀` 을 해석하지도
   * 못하므로(#172 가 디렉터리와 멘션을 한 커밋에 넣었다) 지금 부를 수 있는 팀이 없다.
   * 없는 이름을 후보에 세우면 눌러서 보낸 발화가 아무도 안 깨운다.
   */
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS;
  const myId = useActiveStore((s) => s.me?.id);
  // 끊긴 동안은 **보내기만** 잠근다(A3 시안 ⑤, 소유자 D4). 쓰기는 막지 않는다 — 초안은 자리별로 남는다.
  // 국면(`link`)을 보는 이유는 끊김 띠와 같다: 1~2초 끊김마다 버튼이 깜빡이지 않게.
  const offline = useActiveStore((s) => s.link === 'offline');
  // 채널이 자동으로 멘션하는 에이전트(#173). 키가 없으면 아직 못 받은 것이고 그때는 칩도 접두도 없다.
  const autoRows = useActiveStore((s) => (autoMentionChannelId ? s.channelAutoMentions[autoMentionChannelId] : undefined));
  // `MessageBody` 와 같은 자리에서 읽는다 — 자기 멘션 판정이 두 화면에서 달라지면 안 된다.
  const myHandle = useActiveStore((s) => s.me?.handle?.toLowerCase() ?? null);
  const [query, setQuery] = useState<MentionQuery | null>(null);
  const [active, setActive] = useState(0);
  /**
   * 고정 멘션은 **초안과 같은 자리에 산다**(#706, `appStore.ts::stickyMentions`). 지역
   * state 였을 때는 스레드 패널이 언마운트되는 것만으로 사라졌다 — 다른 채널을 한 번 누르면
   * `threadRootId` 가 `null` 이 되고 패널이 통째로 빠진다(`Workspace.tsx`). 초안은 스토어에
   * 남아 돌아오므로 사람은 글은 그대로인데 칩만 없는 입력창을 보고, 그 상태로 Enter 를 누르면
   * 아무도 깨지 않는다.
   *
   * 저장된 것(raw)과 그리는 것(`sticky`)을 갈라 둔다: 걸러내기는 화면과 접두에만 걸고,
   * **쓰기는 raw 를 기준으로** 한다(`choose`·`drop`·전송). 걸러진 목록으로 되쓰면 계정
   * 목록이 아직 안 온 순간에 보낸 한 줄이 고정을 전부 지운다.
   */
  const stickyRaw = useActiveStore((s) => s.stickyMentions[scopeKey]) ?? NO_STICKY;
  const setSticky = (keys: string[]): void => {
    useActiveStore.getState().setStickyMentions(scopeKey, keys);
  };
  /**
   * 고정 목록은 **키**(계정 id · `group:<id>` · `team:<id>`)로 산다(#848). 이름은 바뀌므로
   * 이름으로 저장하면 이름을 바꾼 상대의 칩이 `known.has(h)` 필터에 걸려 조용히 사라진다.
   *
   * 이 두 함수가 이름과 키 사이의 **유일한 다리**다 — 아래 코드는 전부 이름으로 돌고(칩·
   * 후보 목록·접두 붙이기가 전부 이름을 쓴다), 쓰는 순간에만 키로 바꾼다.
   */
  const toKey = (name: string): string | null => stickyKeyOf(name, accounts, groups, teams);
  const toName = (key: string): string | null => stickyNameOf(key, accounts, groups, teams);
  /**
   * **이번 메시지에서만** 뺀 자동 멘션(#173). 칩의 × 는 설정을 지우지 않는다 — 설정은 admin 의
   * 것이고, 사람이 매번 필요한 것은 "이 한 줄은 에이전트를 부르지 않고 쓰기"다. 보내면 비운다:
   * 다음 메시지에는 다시 나타난다.
   */
  const [skippedAutoByScope, setSkippedAutoByScope] = useState<Record<string, string[]>>({});
  const [picking, setPicking] = useState(false);
  const ref = useRef<ComposerTextBox>(null);
  useEffect(() => {
    if (focusRequest === undefined) return;
    // 초안이 편집기에 들어간 뒤에 준다. 새 창이면 그 창의 프레임이다.
    const view = viewOf(hostDoc);
    const id = view.requestAnimationFrame(() => {
      const box = ref.current;
      if (!box) return;
      box.focus();
      // 채운 받는 이 뒤에서 쓰기 시작한다 — 앞에 놓이면 질문이 멘션 앞으로 들어간다.
      const end = box.value.length;
      box.setSelectionRange(end, end);
    });
    return () => view.cancelAnimationFrame(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- 요청 번호가 바뀔 때만 준다
  }, [focusRequest]);
  const fileRef = useRef<HTMLInputElement>(null);
  // 업로드는 파일을 고른 순간 **시작한다.** 전송 시점에 올리면 Enter 를 누르고 기다려야 하고,
  // 실패했을 때 본문까지 붙잡힌다. 다만 끝나기를 기다리지도 않는다 — 칩은 고른 순간 서고
  // (올리는 중), 그 사이에 보낸 글은 자기 첨부를 기다렸다가 나간다. 상태는 자리별로
  // 스토어에 있다(`PendingUpload` 주석): 채널을 옮겨도 올리던 것이 따라오지 않는다.
  const uploads = useActiveStore((s) => s.uploads);
  const pending = useMemo(
    () => Object.values(uploads).filter((u) => u.scope === scopeKey),
    [uploads, scopeKey],
  );
  const failedUploads = pending.filter((u) => u.status === 'failed');
  const failedUpload = failedUploads[0] ?? null;
  const communityId = useCommunityRegistry((s) => s.activeId);
  // "파일로 옮기기" 의 실패만 여기 남는다 — 그 길은 실패하면 칩을 세우지 않는다(`moveToFile`).
  const [uploadError, setUploadError] = useState<string | null>(null);
  /**
   * 첨부를 기다리며 아직 안 나간 글. 보냄 취소 창이 끝난 뒤에도 첨부가 올라가는 중이면
   * 여기에 선다 — 표시가 없으면 사람은 글이 사라진 줄로 안다.
   */
  const [waiting, setWaitingState] = useState<{ key: number; item: HeldMessage }[]>([]);
  // 창 닫기 처리(`beforeunload`)는 렌더 밖에서 돈다 — 그 자리에서 최신 목록을 보려면 ref 다.
  const waitingRef = useRef(waiting);
  const setWaiting = (fn: (cur: { key: number; item: HeldMessage }[]) => { key: number; item: HeldMessage }[]) => {
    waitingRef.current = fn(waitingRef.current);
    setWaitingState(waitingRef.current);
  };
  const waitSeq = useRef(0);
  const cancelledWaits = useRef(new Set<number>());
  /**
   * 자리별로 **보낸 순서를 지킨다.** 그림을 붙인 글이 올라가기를 기다리는 사이에 친 다음
   * 글이 먼저 나가면, 대화가 뒤집혀 읽힌다.
   */
  const sendChain = useRef<Record<string, Promise<void>>>({});
  const chainBusy = useRef<Record<string, number>>({});
  /**
   * 전송이 실패한 사유. **자리별로 둔다**(`Record<scopeKey, string>`) — 초안 되돌리기가
   * 자리를 지키는 것과 같은 이유다(`dispatch` 주석). 보냄 취소 창이 도는 동안 채널을
   * 옮겼다면 실패는 **글을 쓴 그 채널**의 사실이고, 옮겨 온 채널의 컴포저에 남의 실패
   * 사유가 서면 사람은 방금 자기가 누른 것이 실패한 줄로 읽는다. 되돌아오면 복원된 초안과
   * 사유가 함께 그 자리에 있다.
   */
  const [sendErrorByScope, setSendErrorByScope] = useState<Record<string, string>>({});
  /**
   * 지금 파일이 컴포저 위에 떠 있는가. 놓을 자리를 그리는 데만 쓴다 — 표시가 없으면 사람은
   * 여기가 받는 자리인지 모른 채 손을 놓고, 그 파일은 웹뷰가 열어 앱 화면을 갈아치운다.
   */
  const [dragging, setDragging] = useState(false);
  /**
   * `dragleave` 는 **자식 위로 옮겨갈 때도** 난다. 그 한 번으로 표시를 끄면 컴포저 안에서
   * 손을 움직이는 동안 오버레이가 깜빡인다. 그래서 enter/leave 를 세어 0 이 될 때만 끈다 —
   * 그때가 경계를 실제로 벗어난 순간이다.
   */
  const dragDepth = useRef(0);
  // 마지막으로 '입력 중'을 보낸 시각. 0 이면 지금 입력 중이 아니라는 뜻이다.
  const lastTypingAt = useRef(0);
  // 삽입 후 커서를 옮겨야 한다. React 는 value 만 되돌리므로 DOM 을 직접 만진다.
  const pendingCaret = useRef<number | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  /** 후보 목록(스크롤되는 상자). 키보드로 옮긴 항목을 이 안으로 끌어오는 데만 쓴다. */
  const prevScopeKey = useRef(scopeKey);

  // 대기 중인 메시지. 화면에 그리려면 state 가, 타이머·정리 함수에서 최신 값을 보려면
  // ref 가 필요하다 — 둘은 같은 것을 가리킨다.
  const [held, setHeld] = useState<HeldMessage | null>(null);
  /**
   * 붙여넣은 퍼머링크. **이동 제안을 그리기 위한 것이고, 이동 그 자체는 아니다.**
   * 붙여넣기가 곧 이동이었던 동안(#228) 링크를 인용하거나 이어서 물어보려던 사람은
   * 붙여넣을 때마다 화면이 끌려가서, 링크를 채팅에 남기는 방법이 아예 없었다.
   */
  const [pastedLink, setPastedLink] = useState<string | null>(null);
  /**
   * 고른 글 **위에** 주소를 붙여넣은 것(하이퍼링크 요청, 2026-09-10). 덮어쓴 글을 이름으로
   * 삼아 `[이름](주소)` 로 바꿀 것을 제안한다.
   *
   * **덮어쓴 글을 여기서 들고 있어야 하는 이유**: 붙여넣기의 기본 동작이 이미 그 글을
   * 지웠으므로, 붙여넣은 뒤에는 이름이 될 것이 화면 어디에도 없다. 붙여넣기 직전에
   * 선택 범위에서 읽어 두는 것이 유일한 기회다.
   *
   * 여기서도 `preventDefault` 를 하지 않는다 — 이 파일이 링크·멘션에 대해 세운 규칙
   * (*"붙여넣기는 붙여넣기로 끝난다"*)이 그대로 적용된다. 주소를 그냥 남기려던 사람의
   * 글을 붙여넣기가 조용히 링크로 고쳐 쓰면, 그 사람은 되돌릴 방법을 화면에서 찾지 못한다.
   */
  const [pastedHref, setPastedHref] = useState<PastedLink | null>(null);
  /**
   * 방금 붙여넣은 글이 **부르는 이름들**과 그 원문(2단계). 링크 제안 줄과 같은 모양의
   * 제안 줄을 세우고, 인용으로 바꾸는 버튼이 여기 담긴 원문을 초안에서 찾아 갈아 끼운다.
   *
   * 원문을 함께 드는 이유: 인용은 **붙여넣은 조각에만** 걸려야 한다. 초안 전체를 인용으로
   * 바꾸면 사람이 직접 쓴 문장과 부른 이름까지 인용에 먹혀, 정작 보내려던 호출이 사라진다.
   */
  const [pastedCalls, setPastedCalls] = useState<{ text: string; handles: string[] } | null>(null);
  /**
   * 보내기 전 확인이 필요한 다수 호출(2단계). `null` 이 아니면 겹창이 서 있고, 초안은
   * **그대로 남아 있다** — 취소하면 사람이 이름을 지우고 다시 보낼 수 있어야 한다.
   */
  const [manyCalls, setManyCalls] = useState<string[] | null>(null);
  /**
   * 방금 붙여넣은 **긴 글**. 파일로 넘길 것을 제안하기 위한 것이고, 그 자체로는 아무것도
   * 하지 않는다 — 링크 제안(`pastedLink`)과 같은 규약이다.
   *
   * 글자를 그대로 들고 있는 이유: 파일로 옮길 때 **초안에서 그 부분만** 지워야 하는데,
   * 위치(offset)로 들고 있으면 그 뒤에 한 글자만 쳐도 어긋난다. 글자 자체를 들고 있으면
   * 초안에 아직 있는지도(`draft.includes`) 같은 값으로 판정된다.
   */
  const [pastedText, setPastedText] = useState<string | null>(null);
  /** 파일로 올리는 중. 두 번 누르면 같은 글이 두 개 붙는다. */
  const [movingToFile, setMovingToFile] = useState(false);
  const heldRef = useRef<HeldMessage | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // 예약 발송 상태(#222)
  const [scheduleModalOpen, setScheduleModalOpen] = useState(false);
  // 서식 도구줄(결정 3 — 기본 켬, Aa 로 끄면 이 기기에서 기억).
  const [toolbarOn, setToolbarOn] = useState(() => composerToolbarStorage.load());
  // 커서 자리에 켜진 서식 — 도구줄 단추의 켜짐 표시(시안 「서식 적용 중」). 편집기가 커서·글이 바뀔 때 알려 준다.
  const [activeFormats, setActiveFormats] = useState<ActiveFormats>(() => new Set());
  // 동작줄의 두 작은 메뉴. 한쪽을 열면 다른 쪽은 닫는다 — 둘이 겹쳐 뜨면 Escape 가 어디로 갈지 모른다.
  const [emojiOpen, setEmojiOpen] = useState(false);
  const [sendMenu, setSendMenu] = useState(false);
  const [scheduleDateTime, setScheduleDateTime] = useState('');
  const [scheduleMin, setScheduleMin] = useState('');
  const [scheduledMessages, setScheduledMessages] = useState<ScheduledMessageView[]>([]);
  const [scheduledExpanded, setScheduledExpanded] = useState(false);
  const [scheduleError, setScheduleError] = useState<string | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [isScheduling, setIsScheduling] = useState(false);

  // 초안은 **스코프 키로 스토어에 산다.** 지역 state 로 두면 컴포넌트 인스턴스가 채널
  // 전환에도 유지되기 때문에(ChannelPane 이 같은 자리에 렌더한다) A 에 쓴 글이 B 입력창에
  // 남고 B 로 나간다 — 그게 #184 다. 스토어가 영속까지 책임진다.
  const draft = useActiveStore((s) => s.drafts[scopeKey] ?? '');
  const setDraftLocal = (next: string | ((current: string) => string)): void => {
    const store = useActiveStore.getState();
    const current = store.drafts[scopeKey] ?? '';
    store.setDraft(scopeKey, typeof next === 'function' ? next(current) : next);
  };

  // #142 의 잔여 증상: 스코프가 바뀌면 자동완성 목록을 닫는다. 초안과 달리 **복원하지
  // 않는다** — 채널을 옮긴 직후에 남의 후보 목록이 떠 있으면 안 된다.
  useEffect(() => {
    if (prevScopeKey.current === scopeKey) return;
    prevScopeKey.current = scopeKey;
    // 채널을 옮기는 것도 화면을 떠나는 것이다 — 대기 중인 것을 여기서 내보낸다(#223).
    // 항목이 자기 자리를 들고 있으므로 **옮기기 전 채널로** 나간다.
    flushRef.current();
    setQuery(null);
    setPicking(false);
    setActive(0);
    // 이동 제안은 초안과 달리 **복원하지 않는다** — 옮겨 온 채널의 초안에 없는 링크를
    // 가리키는 버튼이 남으면, 누른 사람은 자기가 방금 붙여넣은 것으로 읽는다.
    setPastedLink(null);
    // 파일 제안도 같다 — 남의 채널에 붙여넣은 글을 이 채널의 첨부로 만들면 안 된다.
    setPastedText(null);
  }, [scopeKey]);

  // 다른 작성칸이 이 채널의 예약을 바꾼 횟수 — 내가 바꾼 것은 세지 않는다(`lib/scheduledChange`).
  const composerId = useId();
  const [scheduledElsewhere, setScheduledElsewhere] = useState(0);
  useEffect(() => useScheduledChange.subscribe((c) => {
    if (c.channelId === channelId && c.by !== composerId) setScheduledElsewhere((n) => n + 1);
  }), [channelId, composerId]);

  // 예약 메시지 목록 조회(#222). 채널이 바뀔 때마다 새로 받는다.
  //
  // 실패를 **빈 배열로 삼키지 않는다**: 조회가 실패한 것과 예약이 하나도 없는 것은
  // 사람에게 같은 화면이면 안 된다 — "예약이 사라졌다"로 읽힌다. 앞 채널의 목록이
  // 남지 않게 비우고, 사유를 줄로 남긴다.
  useEffect(() => {
    if (!channelId) return;
    let alive = true;
    setListError(null);
    Promise.resolve().then(() => getController().api.scheduledMessages(channelId))
      .then((rows) => { if (alive) setScheduledMessages(rows); })
      .catch((err: unknown) => {
        if (!alive) return;
        setScheduledMessages([]);
        setListError(failureText(err, t, t('composer.schedule.listFailed')));
      });
    return () => { alive = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- 채널이 바뀌거나 다른 칸이 예약을 바꿨을 때만 다시 받는다
  }, [channelId, scheduledElsewhere]);

  /**
   * 자동 멘션 handle(#173). 디렉터리에서 그 계정을 다시 확인한다 — 설정된 뒤 비활성화된
   * 에이전트는 붙이지 않는다(깨어나지 못하는 상대를 매 줄에 붙이면 죽은 handle 만 남는다).
   * 고정 멘션이 "계정이 사라지면 빠진다"는 것과 같은 규칙이다.
   */
  const liveAutoRows = useMemo(
    () => (autoRows ?? [])
      .filter((r) => { const a = accounts[r.agentAccountId]; return !!a && !a.disabled && a.id !== myId; }),
    [autoRows, accounts, myId],
  );
  /** 매 줄에 접두가 붙는 에이전트(`always`). 지금까지의 자동 멘션이 이것이다. */
  const autoHandles = useMemo(
    () => liveAutoRows.filter((r) => r.mode === 'always').map((r) => r.handle.toLowerCase()),
    [liveAutoRows],
  );
  /**
   * 접두는 붙지 않지만 **이 채널이 데리고 있는** 에이전트(`available`). 눌러서 부른다 —
   * 누르면 고정 칩이 되고(`choose` 와 같은 자리), 그때부터는 사람이 부른 것과 구분되지
   * 않는다. 그것이 맞다: 부른 것은 사람이다.
   */
  const availableHandles = useMemo(
    () => liveAutoRows.filter((r) => r.mode === 'available').map((r) => r.handle.toLowerCase()),
    [liveAutoRows],
  );
  const matches = useMemo(
    () => mentionMatches(query, { accounts, groups, teams, myId, channelHandles: availableHandles }),
    [accounts, groups, teams, myId, query, availableHandles],
  );

  // 고정 칩이 살아남는 조건 — 없는 이름을 붙이면 멘션이 아니라 그냥 글자다. 팀도
  // 부를 수 있으므로 여기 든다(#172).
  const known = useMemo(
    () => new Set([
      ...Object.values(accounts).filter((a) => a.id !== myId).map((a) => a.handle.toLowerCase()),
      ...groups.map((g) => g.handle.toLowerCase()),
      ...teams.map((t) => t.name.toLowerCase()),
    ]),
    [accounts, groups, teams, myId],
  );

  const skippedAuto = skippedAutoByScope[scopeKey] ?? [];
  /** 이번 메시지에 실제로 붙을 자동 멘션 — 설정에서 이번만 뺀 것을 제하고 남은 것. */
  const autoActive = useMemo(
    () => autoHandles.filter((h) => !skippedAuto.includes(h)),
    [autoHandles, skippedAuto],
  );

  // 계정이 사라지면 고정도 사라진다 — 없는 handle 을 붙이면 멘션이 아니라 그냥 글자다.
  // 자동 멘션인 handle 은 고정에서 뺀다 — 같은 상대에 칩이 둘 서면 × 하나로 어느 쪽이
  // 빠지는지 알 수 없다. 자동 칩이 그 자리를 대신한다.
  const sticky = useMemo(() => {
    const out: string[] = [];
    for (const key of stickyRaw) {
      const name = stickyNameOf(key, accounts, groups, teams);
      // 모르는 키는 뺀다(지워진 계정·팀). 자동 멘션과 겹쳐도 뺀다 — 같은 상대에 칩이 둘
      // 서면 × 하나로 어느 쪽이 빠지는지 알 수 없고, 자동 칩이 그 자리를 대신한다.
      if (name === null || autoHandles.includes(name) || out.includes(name)) continue;
      // `out.includes` 로 한 번 더 거르는 이유(#848): 브라우저에 남은 옛 형식(이름)과 새
      // 키가 **같은 상대를 가리킨 채 함께** 있을 수 있다. 그때 칩이 둘 서면 × 를 눌러도
      // 하나가 남는다 — 사람 눈에는 눌러도 안 지워지는 칩이다.
      out.push(name);
    }
    return out;
  }, [stickyRaw, accounts, groups, teams, autoHandles]);

  /**
   * **서버로 나갈 본문 그 자체** — 자동·고정 멘션 접두까지 붙은 것이다. 길이를 여기서 재는
   * 이유: 접두는 발송 시점에 본문에 들어가므로(`send` 의 `withStickyMentions`), 사람이 친
   * 글자만 세면 화면은 여유가 있다고 보고 서버는 상한을 넘겼다고 거절한다. **같은 함수로
   * 만든 같은 문자열**을 재는 것이 그 어긋남을 없애는 유일한 방법이다.
   */
  /**
   * 지금 눌러서 부를 수 있는 채널 에이전트. 이미 고정된 것은 뺀다 — 눌러도 달라지는 것이
   * 없는 버튼은 눌러 보고서야 그것을 알게 된다.
   */
  const callableChannelAgents = useMemo(
    () => availableHandles.filter((h) => !sticky.includes(h)),
    [availableHandles, sticky],
  );

  const outgoing = useMemo(
    () => withStickyMentions(draft, [...autoActive, ...sticky]),
    [draft, autoActive, sticky],
  );
  const overBy = outgoing.length - MAX_MESSAGE_BODY_CHARS;
  const tooLong = overBy > 0;
  const sendError = sendErrorByScope[scopeKey] ?? null;

  // 아래 두 목록은 `MessageBody` 가 `splitMentions` 에 주는 것과 **같은 인자**다(#278).
  // 자기 계정도 뺀 것이 없다 — 인자가 달라지면 같은 함수를 써도 판정이 갈라진다.
  const allHandles = useMemo(() => Object.values(accounts).map((a) => a.handle), [accounts]);
  /**
   * `splitMentions`·`bodyRecipients` 가 "여럿을 부르는 이름" 으로 볼 목록. **집합과 팀을
   * 한 배열로 준다**(#172).
   *
   * 인자를 하나 더 늘리지 않는 이유: 그 두 함수가 이 목록으로 하는 일은 *"이것은 한 사람이
   * 아니다"* 하나다(`isGroup` → `kind: 'group'`). 팀에도 그 판정이 똑같이 맞으므로 종류를
   * 나눠 넘기면 두 함수가 쓰지 않는 구분을 실어 다니게 되고, `splitMentions` 주석이 경고한
   * "새 인자는 더한다, 끼우지 않는다" 를 지키느라 서명만 길어진다. 종류가 실제로 필요한
   * 곳은 **수를 세는 자리**뿐이고, 거기서는 `calledGroups` 가 두 목록을 따로 받는다.
   */
  const groupHandleList = useMemo(
    () => [...groups.map((g) => g.handle), ...teams.map((t) => t.name)],
    [groups, teams],
  );

  // 지금 본문이 부를 상대(#278). 판정은 `bodyRecipients` 하나에 있고 그것은 `MessageBody`
  // 와 같은 `splitMentions` 를 쓴다 — 여기에 조건을 더하면 그 단일 판정이 깨진다.
  //
  // **고정된 handle 을 빼지 않는다.** 칩은 사람이 명시적으로 고정한 것이고 이 줄은 본문에서
  // 해석된 것이다. 겹칠 때 이 줄에서 지우면 이 줄이 고정 상태에 따라 달라져 "본문 기준" 이
  // 아니게 되고, 칩을 지우는 순간 항목이 갑자기 나타난다.
  const bodyMentionList = useMemo(
    () => bodyRecipients(draft, allHandles, groupHandleList, myHandle),
    [draft, allHandles, groupHandleList, myHandle],
  );

  /** "부를 상대" 의 handle(소문자) → 에이전트 계정 id. 사람·집합이면 null — 모델 칩은 에이전트에만 선다. */
  const agentIdOf = (handle: string): string | null => {
    const lower = handle.toLowerCase();
    const found = Object.values(accounts).find((a) => a.kind === 'agent' && a.handle.toLowerCase() === lower);
    return found?.id ?? null;
  };
  /**
   * 이 자리에서 고른 에이전트별 모델(079). **자리별로 둔다** — 채널을 옮기면 그 채널의 칩이다.
   * 스레드 작성창은 서버의 스레드 지정(`threadAgentModels`)을 이어받아 보여 주고, 여기 값이 있으면
   * 그것이 이긴다.
   */
  const [modelPicksByScope, setModelPicksByScope] = useState<Record<string, Record<string, ModelValue>>>({});
  const modelPicks = modelPicksByScope[scopeKey] ?? NO_PICKS;
  const threadRoot = scopeKey.startsWith('thread:') ? scopeKey.slice('thread:'.length) : null;
  const threadModelRows = useActiveStore((s) => (threadRoot ? s.threadAgentModels[threadRoot] : undefined));
  /** 자동완성으로 방금 부른 에이전트와 그때의 초안 — 초안이 바뀌면 힌트·강조를 거둔다. */
  const [hintFor, setHintFor] = useState<string | null>(null);
  const [hintDraft, setHintDraft] = useState('');
  /** ⌘⇧M 이나 칩 클릭으로 연 고르개의 주인(에이전트 id). */
  const [openModelFor, setOpenModelFor] = useState<string | null>(null);
  const setPick = (agentId: string, v: ModelValue | null) => setModelPicksByScope((prev) => {
    const cur = { ...(prev[scopeKey] ?? {}) };
    if (v) cur[agentId] = v; else delete cur[agentId];
    return { ...prev, [scopeKey]: cur };
  });

  /**
   * handle → 구성원 수. "부를 상대" 줄이 집합 옆에 수를 적는 데 쓴다.
   *
   * 소문자 키로 두는 이유: `bodyRecipients` 는 handle 을 소문자로 낸다(`splitMentions` 이
   * 그렇게 판정한다). 원본 대소문자로 찾으면 `@Release` 를 쓴 사람의 집합에서 수가 사라진다.
   */
  const groupMemberCounts = useMemo(() => {
    // 집합을 먼저 넣고 팀이 **덮지 않게** 한다 — 이름이 겹치면 서버는 집합을 펼치므로
    // (`services/messages.ts` 의 해석 순서) 화면도 집합의 수를 말해야 한다.
    const m = new Map(groups.map((g) => [g.handle.toLowerCase(), g.memberCount]));
    for (const t of teams) {
      const key = t.name.toLowerCase();
      if (!m.has(key)) m.set(key, t.memberCount);
    }
    return m;
  }, [groups, teams]);

  // @ 버튼으로 여는 목록. 첫 줄을 보내기 전에도 상대를 정해 둘 수 있어야 한다.
  // 이미 고정된(또는 채널이 자동으로 부르는) 상대는 뺀다 — 다시 골라도 달라지는 것이 없다.
  const pickable = useMemo((): Candidate[] => {
    const groupsList = groups
      .filter((g) => !sticky.includes(g.handle.toLowerCase()))
      .sort((a, b) => a.handle.localeCompare(b.handle))
      .slice(0, MAX_GROUP_SUGGESTIONS);
    // @ 버튼으로 여는 목록도 팀을 보여야 한다 — 이 목록은 **첫 줄을 보내기 전에** 상대를
    // 정하는 자리이고, 팀이 여기 없으면 그것을 아는 사람만 손으로 칠 수 있다.
    // 겹친 이름과 예약 자리의 규칙은 위 `matches` 와 같은 것 하나다.
    const groupNames = new Set(groups.map((g) => g.handle.toLowerCase()));
    const teamsList = teams
      .filter((t) => !sticky.includes(t.name.toLowerCase()) && !groupNames.has(t.name.toLowerCase()))
      .sort((a, b) => a.name.localeCompare(b.name))
      .slice(0, MAX_GROUP_SUGGESTIONS - groupsList.length);
    const accountsList = Object.values(accounts)
      .filter((a) => a.id !== myId
        && !sticky.includes(a.handle.toLowerCase())
        && !autoHandles.includes(a.handle.toLowerCase()))
      .sort(rankWithChannelFirst(availableHandles))
      .slice(0, MAX_SUGGESTIONS - groupsList.length - teamsList.length);
    return [
      ...asAccountCandidates(accountsList),
      ...asGroupCandidates(groupsList),
      ...asTeamCandidates(teamsList),
    ];
  }, [accounts, groups, teams, myId, sticky, autoHandles, availableHandles]);

  // 두 목록은 한자리에 뜨고 키보드도 하나다 — 동시에 열리면 Enter 가 어디로 갈지 모른다.
  const options = picking ? pickable : matches;
  // 후보가 없으면 목록은 없는 것과 같다 — Enter 를 붙잡아 두면 메시지를 못 보낸다.
  const open = options.length > 0 && (picking || query !== null);

  useLayoutEffect(() => {
    const caret = pendingCaret.current;
    if (caret === null || !ref.current) return;
    pendingCaret.current = null;
    ref.current.setSelectionRange(caret, caret);
  }, [draft]);

  const closeLists = () => {
    setQuery(null);
    setPicking(false);
    setActive(0);
  };

  /**
   * #142: 포커스가 컴포저 **밖**으로 나가면 목록을 닫는다.
   *
   * 그냥 blur 로 닫을 수 없는 이유가 있다 — 아래 세 컨트롤(후보 버튼, 멘션 칩의 ×,
   * `@` 버튼)은 `onMouseDown` 에서 `preventDefault` 를 해서 **일부러 blur 를 막는다**
   * (누르는 동안 textarea 가 blur 되면 커서 자리가 사라진다). 그래서 판정은 "blur 가
   * 났나"가 아니라 **"포커스가 어디로 갔나"** 여야 한다.
   *
   * `relatedTarget` 이 `null` 인 경우도 닫는다. `related &&` 는 널 가드가 아니다 —
   * 창이 포커스를 잃거나 포커스가 body 로 가면 `null` 이고, 그때도 포커스는 컴포저
   * 밖이다.
   */
  const onContainerBlur = (e: React.FocusEvent<HTMLDivElement>) => {
    const related = e.relatedTarget as Node | null;
    if (related && containerRef.current?.contains(related)) return;
    closeLists();
  };

  /**
   * #142: 바깥 클릭으로도 닫는다. 위 blur 경로와 **중복이 아니다** — 포커스를 받지 않는
   * 요소(스크롤 영역, 일반 div)를 클릭하면 포커스가 이동하지 않아 blur 가 아예 발생하지
   * 않는다. 그 구멍을 이 경로가 덮는다. 둘 중 하나만 두면 목록이 남는 경우가 생긴다.
   *
   * `open` 일 때만 붙인다 — 닫혀 있을 때 document 리스너를 들고 있을 이유가 없다.
   * `open` 은 자동완성(`query`)과 `@` 버튼 목록(`picking`) 둘 다를 덮는다.
   */
  useEffect(() => {
    if (!open) return;
    const onMouseDown = (e: MouseEvent): void => {
      const target = e.target as Node | null;
      if (!target) return;
      if (containerRef.current?.contains(target)) return;
      closeLists();
    };
    hostDoc.addEventListener('mousedown', onMouseDown);
    return () => hostDoc.removeEventListener('mousedown', onMouseDown);
  }, [open]);

  /** ☺·⌄ 메뉴도 입력창 밖을 누르면 닫는다 — 자동완성 목록과 같은 경계(`containerRef`)다. */
  useEffect(() => {
    if (!emojiOpen && !sendMenu) return;
    const onMouseDown = (e: MouseEvent): void => {
      const target = e.target as Node | null;
      if (target && containerRef.current?.contains(target)) return;
      setEmojiOpen(false);
      setSendMenu(false);
    };
    hostDoc.addEventListener('mousedown', onMouseDown);
    return () => hostDoc.removeEventListener('mousedown', onMouseDown);
  }, [emojiOpen, sendMenu]);

  /**
   * 입력 상태를 서버에 알린다. 초안이 비면 즉시 멈춤을 보낸다 — 만료를 기다리면 지운 뒤에도
   * 몇 초 동안 '입력 중'으로 남는다.
   */
  const signalTyping = (text: string) => {
    // 입력 중 표시는 없어도 대화가 되는 기능이다. 여기서 실패가 새면 onChange 가 죽고
    // **글을 쓸 수 없게 된다** — 부가 기능이 본 기능을 막는 것은 어떤 경우에도 잘못이다.
    try {
      if (!text.trim()) {
        if (lastTypingAt.current !== 0) {
          lastTypingAt.current = 0;
          getController().notifyTyping(false);
        }
        return;
      }
      const now = Date.now();
      if (now - lastTypingAt.current < TYPING_THROTTLE_MS) return;
      lastTypingAt.current = now;
      getController().notifyTyping(true);
    } catch { /* 표시가 안 되는 것이 입력을 막는 것보다 낫다 */ }
  };

  const recompute = (text: string, caret: number | null) => {
    const nextQuery = caret === null ? null : mentionQueryAt(text, caret);
    if (query === null && nextQuery !== null) {
      // 자동완성이 열리는 순간에만 당겨온다 — 여는 동안 글자마다 부르지 않는다. 폭주 방지는
      // 컨트롤러의 최소 간격 가드가 책임진다(controller.ts::refreshAccounts).
      //
      // `.catch` 가 반드시 필요하다: refreshAccounts 는 실패를 스스로 삼키지 않고 거부된
      // 프로미스를 그대로 돌려준다(컨트롤러 내부 호출부가 전부 `swallow()` 로 감싸는 이유).
      // try/catch 는 동기 예외(컨트롤러 미초기화)만 잡지 비동기 거부는 못 잡는다 — 그것만
      // 두면 디렉터리 조회가 실패할 때마다 unhandled rejection 이 난다.
      try {
        void getController().refreshAccounts().catch(() => {});
      } catch { /* 목록을 못 갱신해도 캐시된 후보로 자동완성은 계속 동작해야 한다 */ }
    }
    setQuery(nextQuery);
    // 글을 쓰기 시작하면 @ 버튼으로 연 목록은 자리를 비켜야 한다.
    setPicking(false);
    setActive(0);
  };

  const pick = (handle: string) => {
    if (!query) return;
    const next = applyMention(draft, query, handle);
    setDraftLocal(next.text);
    pendingCaret.current = next.caret;
    // 에이전트를 확정했으면 그 칩을 잠깐 강조하고 ⌘⇧M 힌트를 세운다 — 다음 글자에 거둔다.
    const agentId = agentIdOf(handle);
    setHintFor(agentId);
    setHintDraft(next.text);
    // 고른 뒤에는 닫는다 — 열린 채로 두면 다음 Enter 가 전송으로 가지 못한다.
    setQuery(null);
    setActive(0);
    ref.current?.focus();
  };

  /** 목록에서 하나 고른다. @ 버튼으로 연 목록은 초안을 건드리지 않고 곧바로 고정한다. */
  const choose = (handle: string) => {
    if (!picking) return pick(handle);
    const picked = handle.toLowerCase();
    const key = toKey(picked);
    if (key !== null && !stickyRaw.includes(key)) setSticky([...stickyRaw, key]);
    setPicking(false);
    setActive(0);
    ref.current?.focus();
  };

  const drop = (handle: string) => {
    // 칩은 **이름**을 준다. 옛 형식이 섞여 있을 수 있으므로 키 비교만으로는 못 지운다 —
    // 지금 그 이름을 가리키는 항목을 전부 뺀다(위 `sticky` 의 중복 제거와 짝이다).
    setSticky(stickyRaw.filter((k) => toName(k) !== handle.toLowerCase()));
    ref.current?.focus();
  };

  /**
   * 채널이 데리고 있는 에이전트를 **이번 발화에** 부른다(마이그레이션 048 `available`).
   *
   * `choose` 가 `@` 버튼 목록에서 하는 것과 **같은 일**이다 — 고정 칩이 된다. 별도의
   * 상태를 만들지 않는 이유: 누른 뒤의 뜻은 "사람이 이 상대를 불렀다"이고, 그것은 이미
   * 고정 칩이 말하는 사실이다. 상태를 하나 더 두면 × 가 무엇을 지우는지가 칩마다 달라진다.
   */
  const callChannelAgent = (handle: string) => {
    const key = toKey(handle);
    if (key !== null && !stickyRaw.includes(key)) setSticky([...stickyRaw, key]);
    ref.current?.focus();
  };

  /** 자동 멘션을 **이번 메시지에서만** 뺀다(#173). 설정은 그대로다 — 보내면 다시 나타난다. */
  const skipAuto = (handle: string) => {
    setSkippedAutoByScope((prev) => ({ ...prev, [scopeKey]: [...skippedAuto, handle] }));
    ref.current?.focus();
  };

  /**
   * 파일을 올려 대기 목록에 붙인다. 📎 로 고르든, 붙여넣든, 끌어다 놓든 **이 함수 하나를**
   * 지난다 — 경로가 셋으로 갈리면 실패 문구도, 대기 칩도, 크기 제한 안내도 셋으로 갈라지고
   * 그중 하나만 고치는 날이 온다.
   */
  const uploadFiles = (files: File[]) => {
    if (!files.length) return;
    setUploadError(null);
    // **기다리지 않는다.** 칩이 곧바로 서고 업로드는 뒤에서 돈다. 실패는 칩과 아래 줄이 말한다
    // — 조용히 사라지면 사용자는 파일이 갔다고 믿는다.
    startUploads(scopeKey, files);
  };

  const pickFiles = (files: FileList | null) => {
    uploadFiles(files ? Array.from(files) : []);
    // 같은 파일을 다시 고를 수 있어야 한다 — value 를 비우지 않으면 change 가 안 난다.
    if (fileRef.current) fileRef.current.value = '';
  };

  const onDragEnter = (e: React.DragEvent<HTMLDivElement>) => {
    if (!isFileDrag(e.dataTransfer)) return;
    dragDepth.current += 1;
    setDragging(true);
  };

  const onDragOver = (e: React.DragEvent<HTMLDivElement>) => {
    if (!isFileDrag(e.dataTransfer)) return;
    // 막지 않으면 웹뷰가 기본 동작으로 **그 파일을 열어** 앱 화면을 통째로 갈아치운다.
    // 그 순간 쓰던 초안도 함께 사라진다.
    e.preventDefault();
    e.dataTransfer.dropEffect = 'copy';
  };

  const onDragLeave = (e: React.DragEvent<HTMLDivElement>) => {
    if (!isFileDrag(e.dataTransfer)) return;
    dragDepth.current = Math.max(0, dragDepth.current - 1);
    if (dragDepth.current === 0) setDragging(false);
  };

  const onDrop = (e: React.DragEvent<HTMLDivElement>) => {
    if (!isFileDrag(e.dataTransfer)) return;
    e.preventDefault();
    // 깊이를 0 으로 되돌린다 — drop 뒤에는 leave 가 오지 않으므로 빼기만으로는 남는다.
    dragDepth.current = 0;
    setDragging(false);
    void uploadFiles(Array.from(e.dataTransfer.files ?? []));
  };

  /** 대기를 끝낸다 — 타이머를 걷고 표시를 지운다. 보낼지 버릴지는 부르는 쪽이 정한다. */
  const clearHold = () => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    heldRef.current = null;
    setHeld(null);
  };

  /** 여기를 지나야만 메시지가 존재하기 시작한다 — 그 전에는 서버도 알림도 이 글을 모른다. */
  const dispatch = (item: HeldMessage) => {
    /*
      첨부가 아직 올라가는 중이면 **여기서 기다린다** — 작성창은 이미 비었으므로 사람은 다음
      글을 쓰고 있다. 기다리는 동안은 대기 줄이 서고([취소]로 거둘 수 있다), 첨부가 하나라도
      실패하면 보내지 않고 초안·첨부를 쓴 자리로 돌려놓는다. 반쯤 붙은 글을 내보내면 사람은
      그림까지 갔다고 믿는다.
    */
    const now = item.store.getState().uploads;
    const needsWait = item.attachments.some((id) => now[id]?.status !== 'done');
    // 기다릴 것이 없으면 **지금 바로** 보낸다(예전과 같다). 앞의 글이 그 자리에서 아직 첨부를
    // 기다리는 중이면 이 글도 줄을 선다 — 순서가 뒤집히지 않게.
    if (!needsWait && !chainBusy.current[item.scope]) {
      void send(item.attachments.map((id) => now[id]!.row!.id));
      return;
    }
    const key = ++waitSeq.current;
    setWaiting((cur) => [...cur, { key, item }]);
    chainBusy.current[item.scope] = (chainBusy.current[item.scope] ?? 0) + 1;
    const prev = sendChain.current[item.scope] ?? Promise.resolve();
    const next = prev.then(() => waitForUploads(item.attachments)).then((rows) => {
      if (cancelledWaits.current.delete(key)) return;
      setWaiting((cur) => cur.filter((w) => w.key !== key));
      // 기다리는 사이에 로그아웃했으면 **보내지 않는다** — 그 세션은 끝났다.
      if (!alive()) return;
      return send(rows.map((r) => r.id));
    }, (err: unknown) => {
      setWaiting((cur) => cur.filter((w) => w.key !== key));
      if (cancelledWaits.current.delete(key)) return;
      if (!alive()) return;
      fail(err);
    }).finally(() => {
      chainBusy.current[item.scope] = (chainBusy.current[item.scope] ?? 1) - 1;
    });
    sendChain.current[item.scope] = next.catch(() => {});

    /**
     * 쓴 커뮤니티가 아직 있고 첨부가 그 스토어에 남아 있는가. 로그아웃(`reset`)은 `uploads` 를
     * 비우고 진행 중인 업로드를 끊는다(`attachmentUploads` 의 구독). 그 뒤에 초안을 되살리면
     * 끝난 세션의 글이 다음 사람의 작성창(영속되는 초안)에 남는다.
     */
    function alive() {
      if (!useCommunityRegistry.getState().entries.some((e) => e.id === item.communityId)) return false;
      const uploads = item.store.getState().uploads;
      return item.attachments.every((id) => id in uploads);
    }

    function send(ids: string[]) {
      return Promise.resolve(item.agentModels.length
      // 고른 모델이 없으면 셋째 인자를 아예 넘기지 않는다 — 부르는 쪽 모양이 지금까지와 같다.
      ? item.send(item.body, ids, item.agentModels)
      : item.send(item.body, ids)).then(() => { discardUploads(item.attachments); }, fail);
    }

    function fail(err: unknown) {
      /**
       * **사유를 말한다.** 여기서 실패를 삼키면 화면에는 아무 일도 일어나지 않은 것으로
       * 보인다 — 초안만 조용히 돌아오므로, 사람은 글이 안 나갔다는 것조차 모른 채 답을
       * 기다린다. 실제로 그랬다: 8000자를 넘긴 본문은 서버가 400 으로 거절하는데 화면은
       * 침묵했다. 길이만의 문제가 아니다(보관된 채널·잘못된 첨부·끊긴 연결이 같은 길로
       * 온다). 사유는 `ApiError.message` 에 서버가 담아 준다.
       */
      setSendErrorByScope((prev) => ({
        ...prev,
        [item.scope]: err instanceof UploadFailedError
          ? t('composer.send.uploadFailed', { filename: err.filename })
          : failureText(err, t, t('composer.send.failed'), t('composer.send.notSent')),
      }));
      // 실패하면 사용자가 친 것만 되돌린다 — 접두사까지 남기면 다음 전송에서 두 번 붙는다.
      // **쓴 자리로** 되돌린다: 대기 중에 채널을 옮겼다면 지금 입력창은 남의 자리다.
      const store = item.store.getState();
      if (!(store.drafts[item.scope] ?? '')) store.setDraft(item.scope, item.typed);
      // 첨부도 **쓴 자리로** 되돌린다 — 첨부가 자리별로 스토어에 있으므로 지금 입력창이 남의
      // 자리여도 섞이지 않는다. 실패한 첨부는 칩에서 [다시]를 누를 수 있다.
      returnUploads(item.scope, item.attachments);
    }
  };

  /** 첨부를 기다리던 글을 거둔다 — 보냄 취소와 같다: 원문과 첨부가 쓴 자리로 돌아온다. */
  const cancelWaiting = (key: number, focus = true) => {
    const entry = waitingRef.current.find((w) => w.key === key);
    if (!entry) return;
    cancelledWaits.current.add(key);
    setWaiting((cur) => cur.filter((w) => w.key !== key));
    const store = entry.item.store.getState();
    if (!(store.drafts[entry.item.scope] ?? '')) store.setDraft(entry.item.scope, entry.item.typed);
    returnUploads(entry.item.scope, entry.item.attachments);
    if (focus) ref.current?.focus();
  };
  const cancelWaitingRef = useRef(cancelWaiting);
  cancelWaitingRef.current = cancelWaiting;

  /**
   * 대기 중인 것을 지금 내보낸다(#223).
   *
   * **사람이 쓴 것을 잃는 것이 가장 나쁘다.** 창이 끝나기 전에 화면을 떠나거나 앱을 닫아도,
   * 되돌린 것이 아니면 반드시 나간다.
   */
  const flush = () => {
    const item = heldRef.current;
    if (!item) return;
    clearHold();
    dispatch(item);
  };

  // 언마운트 정리 함수와 타이머는 **만들어진 시점의** flush 를 붙잡는다. 그때 대기 항목은
  // 아직 없으므로, 실제로 부를 것은 언제나 최신 flush 여야 한다.
  const flushRef = useRef(flush);
  flushRef.current = flush;

  /**
   * 되돌린다 — **서버는 이 메시지를 본 적이 없다.** 알림도, 에이전트도 마찬가지다.
   *
   * 원문을 입력창으로 돌려놓는 것까지가 되돌리기다: 되돌리는 이유는 대개 "이렇게 보내면
   * 안 됐다"이지 "안 보내고 싶다"가 아니라서, 고쳐 다시 보낼 수 있어야 한다. 그 사이에
   * 새로 쓴 글이 있으면 덮지 않는다.
   */
  const undoSend = () => {
    const item = heldRef.current;
    if (!item) return;
    clearHold();
    setDraftLocal((current) => (current ? current : item.typed));
    returnUploads(item.scope, item.attachments);
    ref.current?.focus();
  };

  /**
   * 언마운트·창 닫기에서도 내보낸다(#223). `beforeunload` 뒤에 POST 가 끝나는 것을 보장할
   * 수는 없지만, 시도조차 하지 않고 버리는 것보다 낫다.
   */
  useEffect(() => {
    const onUnload = (e: BeforeUnloadEvent) => {
      flushRef.current();
      /*
        첨부를 기다리던 글은 **보내지 못한 채 닫힌다** — 업로드가 창과 함께 죽는다. 조용히 잃지
        않게 원문을 쓴 자리의 초안으로 되돌린다(초안은 보관소에 남으므로 다시 열면 그 자리에
        있다). 첨부 파일 자체는 남길 수 없다. 브라우저가 닫기를 물어볼 수 있게 경고도 세운다 —
        닫기를 거두면 원문과 첨부 칩이 작성창에 돌아와 있으므로 다시 보내면 된다.
      */
      if (waitingRef.current.length) {
        for (const w of [...waitingRef.current]) cancelWaitingRef.current(w.key, false);
        e.preventDefault();
        e.returnValue = '';
      }
    };
    window.addEventListener('beforeunload', onUnload);
    return () => {
      window.removeEventListener('beforeunload', onUnload);
      flushRef.current();
    };
  }, []);

  /**
   * @param confirmed 다수 호출 확인을 이미 받았는가(겹창의 [보내기]가 참으로 다시 부른다).
   *   **초안을 겹창에 넘기지 않는다** — 여기서 되돌아가도 초안이 그대로라 같은 값이 다시
   *   계산된다. 넘기면 겹창이 뜬 사이의 편집이 무시되어, 화면에 보이는 글과 다른 글이 나간다.
   */
  /** 보내기 판정을 Enter 기록(`lib/enterTrace`)에 남긴다 — 글자 없이 길이만. */
  const traceSend = (outcome: SendOutcome) => recordEnter({
    kind: 'send', outcome, docLen: ref.current?.value.length, draftLen: draft.length, offline, listOpen: open,
  });
  const send = (confirmed = false) => {
    /*
      보낼 글은 **그 순간의 편집기 글**이다(「Enter 두 번」 고침). 입력기가 확정한 마지막 음절은 편집기에 먼저 들어가고, React 의
      `draft` 는 다시 그린 뒤에야 따라온다 — 조합이 끝난 다음 틱에 보내는 길(`ComposerEditor` 의 조합 중 Enter)에서는 그 사이가
      벌어질 수 있다. 편집기가 없으면(그릴 수 없는 환경) `draft` 를 쓴다.
    */
    const current = ref.current?.value ?? draft;
    // 고정 멘션만으로는 보낼 것이 없다 — 빈 Enter 가 '@fizz' 하나만 던지면 사고다.
    // 다만 파일만 보내는 것은 자연스럽다.
    if (!current.trim() && !pending.length) { traceSend('empty'); return; }
    // 끊긴 동안 Enter 는 보내지 않는다 — 나갔다 실패하고 초안을 되돌리는 동안 "나갔나?" 하는 순간이 생긴다.
    // 사유는 작성창 아래 줄이 이미 말하고 있다. 줄 세워 뒀다 붙으면 보내기(outbox)는 하지 않는다 — 몇 분
    // 전 글이 갑자기 나가 에이전트 턴을 띄운다.
    if (offline) { traceSend('offline'); return; }
    // 올리지 못한 첨부를 든 채로는 보내지 않는다 — 보내면 그 글은 기다리다 곧장 실패해 돌아온다.
    // 무엇을 하면 되는지 지금 말한다(칩에 [다시]·[×] 가 있다).
    if (failedUpload) {
      traceSend('failedUpload');
      setSendErrorByScope((prev) => ({
        ...prev, [scopeKey]: t('composer.send.hasFailedUpload', { filename: failedUpload.file.name }),
      }));
      return;
    }
    /**
     * 상한을 넘으면 **왕복하지 않는다.** 버튼은 이미 흐려져 있지만 Enter 는 그 버튼을 지나지
     * 않으므로 이 가드가 없으면 키보드로만 상한을 넘길 수 있다. 사유를 함께 세우는 이유는,
     * 키보드로 누른 사람은 버튼이 왜 흐려졌는지 볼 기회가 없었기 때문이다.
     */
    if (tooLong) {
      traceSend('tooLong');
      setSendErrorByScope((prev) => ({
        ...prev,
        [scopeKey]: t('composer.send.tooLong', {
          over: numberText(overBy, locale), max: numberText(MAX_MESSAGE_BODY_CHARS, locale),
        }),
      }));
      return;
    }
    // 다시 누른 순간 앞의 사유는 지난 일이다 — 남겨 두면 성공한 뒤에도 붉은 줄이 남는다.
    if (sendError) setSendErrorByScope((prev) => ({ ...prev, [scopeKey]: '' }));
    /*
      **끝의 빈 줄·공백은 지운다**(소유자 결정, 10-22 카드 ada56034). 앞과 가운데의 줄·들여쓰기는 그대로 둔다 — 코드 블록이
      끝에 있으면 닫는 펜스 뒤만 지워진다. Shift+Enter 로 일부러 남긴 끝 줄도 함께 사라진다(알고 고른 것이다).
      「비었나」 판정(`draft.trim()`)은 위에서 이미 했으므로 여기서 빈 글이 되는 일은 없다.
    */
    const typed = current.trimEnd();
    /**
     * 접두는 **여기, 발송 시점에** 본문에 들어간다(#173, design.md §4 "접두는 실제 본문에
     * 들어간다"). 서버가 저장 직후 본문에 접두하는 방식은 에이전트가 MCP 로 올린 답에도
     * 접두를 붙여 그 에이전트가 자기 답에 다시 불리는 루프가 된다 — 그래서 사람이 쓰는
     * 이 작성창만 붙이고, 에이전트가 올리는 메시지에는 적용되지 않는다. 그것이 의도다.
     * 서버의 알림 판정은 이 본문을 평범한 멘션으로 읽는다. 이미 본문이 부르고 있는 handle
     * 은 `withStickyMentions` 가 건너뛴다. 자동이 먼저, 고정이 뒤다.
     */
    const body = withStickyMentions(typed, [...autoActive, ...sticky]);
    /*
      **셋 이상을 부르면 한 번 묻는다**(2단계).

      세는 것은 `body` 가 아니라 **사람이 이 줄에 쓴 글(`typed`)** 이다. 자동 멘션(#173)과
      고정 멘션은 사람이 **이미 내린 결정**이다 — 채널이 셋을 자동으로 부르도록 해 둔
      사람에게 매 발화마다 같은 확인을 내면 그 확인은 곧 눈이 감기는 장식이 되고, 그러면
      정작 붙여넣기가 넷을 부르는 날에도 반사적으로 넘긴다. 이 문이 막으려는 것은
      **이 줄에서 새로 생긴 호출**이고, 복사한 본문은 언제나 그쪽에 있다.

      `mentionedHandles` 가 인용 줄·코드 블록을 이미 걷어내므로, 붙여넣기를 인용으로
      바꾼 글은 이 문에 걸리지 않는다 — 두 장치가 같은 판정 위에 서 있다는 뜻이다.
    */
    const calls = callsInText(typed, known);
    if (!confirmed && calls.length >= MANY_CALLS) { traceSend('manyCalls'); setManyCalls(calls); return; }
    setManyCalls(null);
    traceSend('sent');
    onSubmitted?.();
    // 칩을 작성창에서 걷되 업로드는 계속된다 — 이 글이 그것을 기다렸다가 함께 나간다.
    const attachments = takeUploads(scopeKey);
    // 앞의 것이 아직 대기 중이면 **먼저 내보낸다.** 한 번에 하나만 들 수 있으므로 덮으면
    // 앞의 글을 잃고, 사람이 친 순서도 이 편이 지켜진다.
    flush();
    // 초안을 먼저 비우는 이유는 창이 도는 동안에도 다음 글을 쓸 수 있어야 하기 때문이다.
    setDraftLocal('');
    setQuery(null);
    // 보냈으면 입력이 끝났다. 만료를 기다리면 자기 메시지 아래에 '입력 중'이 남는다.
    lastTypingAt.current = 0;
    try { getController().notifyTyping(false); } catch { /* 위와 같은 이유 */ }
    // 이번에 부른 상대는 다음 줄부터 고정이다. 한 번 부른 뒤 매번 @ 를 다시 치게 하면
    // 사용자는 잊어버리고, 잊으면 에이전트는 깨어나지 않는다.
    setSticky(keepMentioned(stickyRaw, typed, known, toKey));
    // 이번만 뺀 자동 멘션은 이 메시지로 끝이다 — 다음 줄에는 다시 붙는다(#173).
    if (skippedAuto.length) setSkippedAutoByScope((prev) => ({ ...prev, [scopeKey]: [] }));

    // `onSend` 를 **지금** 붙잡는다. 타이머가 터질 때 읽으면 그 사이 옮긴 채널을 가리킨다.
    /*
      "부를 상대" 칩으로 고른 모델(결정 1·C). 지금 본문이 부르는 에이전트 것만 싣는다 — 고른 뒤
      본문에서 지운 상대의 값까지 실으면 부르지도 않은 에이전트의 스레드 지정이 바뀐다.
      보냈으면 이 자리의 고른 값은 끝이다(결정 12): 남겨 두면 모르는 사이에 다음 글들이 모두
      고급 모델로 뜬다. 스레드 작성창은 서버에 지정이 남으므로 칩이 그 값을 이어 보여 준다.
    */
    const calledAgents = new Set(bodyMentionList.map((r) => agentIdOf(r.handle)).filter((id): id is string => !!id));
    const calledPicks = Object.fromEntries(Object.entries(modelPicks).filter(([id]) => calledAgents.has(id)));
    /*
      **풀기를 싣는다**(designer 검토 2). 스레드 작성창에서 이어받은 지정을 [스레드 지정 풀기]로
      비웠으면 `{model:null, effort:null}` 이 그 글과 함께 가야 실제로 풀린다 — `picksToSend` 는
      빈 값을 "손대지 않음" 으로 보고 빼므로, 지정이 걸린 상대의 빈 값만 따로 되살린다.
    */
    const clears = Object.entries(calledPicks)
      .filter(([id, v]) => v.model === null && v.effort === null && threadRowFor(threadModelRows, id))
      .map(([agentId]) => ({ agentId, model: null, effort: null }));
    const agentModels = [...picksToSend(calledPicks), ...clears];
    if (Object.keys(modelPicks).length) setModelPicksByScope((prev) => ({ ...prev, [scopeKey]: {} }));
    setOpenModelFor(null);
    const item: HeldMessage = {
      body, typed, attachments, scope: scopeKey, send: onSend, agentModels,
      communityId: useCommunityRegistry.getState().activeId, store: getActiveStore(),
    };
    const windowMs = undoSendStorage.loadWindowMs();
    // 0 이면 창을 끈 것이다 — 예전처럼 누른 즉시 나간다.
    if (windowMs <= 0) {
      dispatch(item);
      return;
    }
    heldRef.current = item;
    setHeld(item);
    timerRef.current = setTimeout(() => { flushRef.current(); }, windowMs);
  };

  /**
   * 붙여넣기는 **붙여넣기로 끝난다.** 퍼머링크 하나만 붙여넣어도 글자가 그대로 초안에
   * 들어가고, 이동은 그 아래 제안 줄의 버튼을 누를 때만 일어난다.
   *
   * 왜 뒤집었나: #228 은 붙여넣기 자체를 이동으로 삼았다. 그래서 "이 스레드 이어서
   * 보자"고 링크를 **채팅에 남기려는** 사람은 붙여넣을 때마다 화면이 끌려가고 글자는
   * 들어가지 않아, 링크를 붙여넣는 것 자체가 불가능했다. 이동은 되지만 인용이 안 되면
   * 링크는 반쪽이다 — 그리고 이동은 명시적인 행동일 때 잃는 것이 없다.
   *
   * 판정은 그대로 `parseMessagePermalink` 다. 그 함수는 **전체 일치만** 링크로 보므로
   * 문장 속에 섞인 링크에는 제안이 서지 않는다 — 그 경우는 애초에 인용이다.
   */
  const onPaste = (e: ComposerPasteEvent) => {
    const text = e.clipboardData.getData('text');
    /**
     * 클립보드에 파일이 들어 있으면 첨부로 올린다 — 스크린샷 붙여넣기가 이 길로 온다.
     *
     * **글자가 함께 있으면 손대지 않는다.** 표·문서·에디터에서 글을 복사하면 많은 앱이 같은
     * 클립보드에 그림 표현(`image/png`)을 함께 싣는다. 파일이 있다는 이유만으로 가로채면
     * 문장을 붙여넣으려던 사람이 난데없이 이미지 첨부를 받고 글은 들어가지 않는다 — 잃는
     * 쪽이 훨씬 크다. 스크린샷 클립보드에는 글자가 없으므로 이 한 줄로 갈린다.
     */
    const files = Array.from(e.clipboardData.files ?? []);
    if (files.length && !text.trim()) {
      // 가로챘으면 기본 동작을 막는다. 애초에 들어갈 글자는 없지만, 웹뷰가 이미지를
      // 제 나름대로 처리하려 드는 것까지 여기서 끊는다.
      e.preventDefault();
      // 시각은 **한 번만** 읽는다. 장마다 다시 읽으면 초 경계를 넘는 순간 한 붙여넣기가
      // 두 시각으로 갈려서, 같이 온 것들이 목록에서 떨어져 보인다.
      const at = new Date();
      void uploadFiles(files.map((f, i) => nameClipboardFile(f, at, i)));
      return;
    }
    /*
      **붙여넣은 글이 누구를 부르는지 알려 준다**(2단계). 여기서도 `preventDefault` 를
      하지 않는다 — 글자는 웹뷰가 그대로 넣고, 인용으로 바꾸는 것은 제안 줄의 버튼을
      누를 때만 일어난다. 이 파일이 링크에 대해 세운 규칙(*"붙여넣기는 붙여넣기로
      끝난다"*)을 멘션에도 같게 적용하는 것이다: 붙여넣기가 사람 글을 조용히 고쳐 쓰면,
      인용이 싫은 사람은 되돌릴 방법을 화면에서 찾지 못한다.

      부를 이름이 없으면 줄을 세우지 않는다 — 평범한 붙여넣기에 매번 줄이 뜨면 그 줄은
      곧 아무도 안 읽는 장식이 된다.
    */
    const calls = callsInText(text, known);
    if (calls.length) setPastedCalls({ text, handles: calls });
    /*
      **고른 글 위에 주소를 붙여넣었으면 링크로 만들 것을 제안한다.** 선택 범위는 지금
      읽어야 한다 — 기본 동작이 곧 그 글을 주소로 갈아 끼우므로, 이 줄 뒤에는 이름이 될
      글자가 남아 있지 않다.

      `linkFromPaste` 가 `null` 이면 줄을 세우지 않는다: 고른 것이 없거나(평범한 붙여넣기다)
      여러 줄이거나(링크 이름은 한 줄이다) 붙여넣은 것이 열리는 주소가 아닌 경우다.
    */
    const el = e.currentTarget;
    const offer = linkFromPaste(
      el.value.slice(el.selectionStart, el.selectionEnd),
      text,
      el.selectionStart,
    );
    if (offer) setPastedHref(offer);
    /**
     * 긴 글은 **파일로 넘길 길을 제안한다**(막지 않는다 — 글자는 그대로 들어간다).
     * 판정을 붙여넣은 조각으로 하는 이유: 초안 전체 길이로 재면 여러 번 나눠 붙여넣거나
     * 길게 쓴 글에도 제안이 서는데, 사람이 직접 쓴 글은 파일로 옮길 대상이 아니다.
     * 옮길 만한 것은 **한 덩어리로 온 것**(코드 파일·로그·문서 전체)이다.
     */
    if (text.length >= PASTE_AS_FILE_CHARS) setPastedText(text);
    const messageId = parseMessagePermalink(text);
    // 링크가 아니면 아무것도 하지 않는다 — 평범한 붙여넣기다.
    if (!messageId) return;
    // **기본 동작을 막지 않는다.** 글자는 웹뷰가 넣고, 우리는 이동할 길만 열어 둔다.
    setPastedLink(messageId);
  };

  /**
   * 붙여넣은 링크로 **실제로** 이동한다. 이 자리를 부르는 것은 제안 줄의 버튼 하나뿐이다 —
   * 이동이 일어나는 지점이 한 곳이어야 "내가 눌렀을 때만 간다"가 화면에서도 참이 된다.
   *
   * 초안은 **그대로 둔다.** 이동은 링크를 소비하는 것이 아니다 — 갔다 와서 그 링크를
   * 인용해 글을 쓸 수도 있고, 지우는 것은 사람이 할 일이다.
   */
  const openPastedLink = (messageId: string): void => {
    let controller: ReturnType<typeof getController> | null = null;
    try { controller = getController(); } catch { /* 아직 없다 — 누를 것도 없었던 셈이다 */ }
    // 제안은 눌린 순간 역할이 끝난다. 이동에 실패해도 다시 세워 두지 않는다 —
    // 사유는 아래에서 줄로 말하고, 남은 링크는 초안에 그대로 있다.
    setPastedLink(null);
    if (!controller) return;
    // 링크가 가리키는 메시지를 못 여는 사유(사라짐·볼 수 없음·연결 실패)는 openMessage 가
    // 스스로 사람 앞에 세운다. 여기서 남는 것은 그보다 뒤에서 터진 경우(채널·스레드를
    // 여는 중 연결이 끊김)뿐이고, 그것도 조용히 삼키면 링크를 누른 사람은 앱이 멈춘 줄 안다.
    void controller.openMessage(messageId).catch(() => {
      useActiveStore.getState().pushNotice(
        t('chat.openMessageFailed'),
      );
    });
  };

  /**
   * 이동 제안을 그릴 것인가. **초안에서 파생한다** — 붙여넣은 링크를 지운 사람에게
   * 제안이 남아 있으면 그 버튼은 초안에 없는 것을 가리킨다.
   */
  const linkOffer = pastedLink && draft.includes(messagePermalink(pastedLink)) ? pastedLink : null;
  /*
    붙여넣은 조각이 **아직 초안에 그대로 있을 때만** 제안한다. 링크 제안(`linkOffer`)이
    같은 판정을 쓰는 이유와 같다: 사람이 지웠거나 고쳐 쓴 뒤에도 줄이 남아 있으면, 그
    줄의 버튼은 찾을 수 없는 글을 인용하려 든다.
  */
  const callOffer = pastedCalls && draft.includes(pastedCalls.text) ? pastedCalls : null;
  /**
   * 링크로 만들 것을 제안할까. **적용해 봐서 판정한다** — `applyPastedLink` 가 `null` 이면
   * 붙여넣은 주소가 초안에 더는 없다는 뜻이고, 그때 이 줄의 버튼은 없는 글을 가리킨다
   * (`linkOffer`·`callOffer` 와 같은 규약이다: 제안은 초안에서 파생한다).
   */
  const hrefOffer = pastedHref && applyPastedLink(draft, pastedHref) ? pastedHref : null;
  /**
   * 붙여넣은 주소를 `[이름](주소)` 로 갈아 끼운다. 커서는 링크 **뒤**로 둔다 — 이름과
   * 주소가 둘 다 채워져 있어 더 채울 빈 자리가 없고, 사람은 대개 이어서 문장을 쓴다.
   */
  const makePastedLink = (offer: PastedLink): void => {
    const next = applyPastedLink(draft, offer);
    setPastedHref(null);
    if (!next) return;
    setDraftLocal(next.text);
    recompute(next.text, next.end);
    // 커서 복원은 렌더 뒤다(⌘E · `quotePastedCalls` 와 같은 이유): 초안을 바꾼 렌더가
    // 끝나기 전에 선택 범위를 주면 옛 글자 수 기준으로 잡혀 자리가 어긋난다.
    requestAnimationFrame(() => {
      const el = ref.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(next.start, next.end);
    });
  };
  /**
   * 붙여넣은 조각을 인용으로 갈아 끼운다. **부르는 것을 멈추는 정본 수단**이다 —
   * 서버가 인용 줄의 `@handle` 을 부르지 않기 때문이고(#592), 그래서 이 버튼은 문구가
   * 아니라 실제 판정을 바꾼다.
   *
   * 커서는 갈아 끼운 조각의 **끝**으로 둔다. 초안 앞쪽이 길어지면 커서가 뒤로 밀려
   * 사람이 이어 쓰던 자리를 잃는다.
   */
  const quotePastedCalls = (offer: { text: string; handles: string[] }): void => {
    const at = draft.indexOf(offer.text);
    if (at < 0) { setPastedCalls(null); return; }
    const quoted = quoteText(offer.text);
    setDraftLocal(draft.slice(0, at) + quoted + draft.slice(at + offer.text.length));
    setPastedCalls(null);
    const caret = at + quoted.length;
    requestAnimationFrame(() => {
      const el = ref.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(caret, caret);
    });
  };

  /**
   * 파일로 옮길 것을 제안할 글. 둘 중 하나다.
   *
   * - **붙여넣은 덩어리** — 아직 초안에 그대로 있을 때만이다(링크 제안과 같은 규칙:
   *   지운 글을 가리키는 버튼이 남아 있으면 안 된다).
   * - **본문 전체** — 상한을 넘긴 경우다. 이때는 붙여넣은 것이 없어도 제안한다: 사람이
   *   여러 번에 걸쳐 넣었거나 직접 쓴 글이 넘긴 것이고, 그 상태에서 사람이 할 수 있는
   *   일이 "직접 줄이기" 하나뿐이면 코드 전체를 전하려던 목적은 어차피 못 이룬다.
   */
  const fileOffer = pastedText && draft.includes(pastedText)
    ? pastedText
    : (tooLong ? draft : null);

  /**
   * 제안을 받아들인다 — 그 글을 `.txt` 첨부로 올리고 **초안에서 뺀다.**
   *
   * **올린 뒤에 뺀다.** 순서를 뒤집으면 업로드가 실패한 순간 사람이 붙여넣은 글이 어디에도
   * 없다 — 클립보드는 이미 다른 것으로 바뀌어 있을 수 있고, 그러면 통째로 잃는다.
   * 그래서 실패하면 초안은 손대지 않고 사유만 남긴다(첨부 실패와 같은 줄이다).
   */
  const moveToFile = async (text: string) => {
    if (movingToFile) return;
    setMovingToFile(true);
    setUploadError(null);
    const file = pastedTextFile(text, new Date());
    const ids = startUploads(scopeKey, [file]);
    try {
      await waitForUploads(ids);
      // 뺀 자리에 공백만 남기지 않는다 — 첨부만 보내는 것은 자연스럽고(서버도 허용한다),
      // 남은 초안이 공백뿐이면 전송 버튼은 첨부를 보고 살아 있다.
      setDraftLocal((current) => current.replace(text, '').trim());
      setPastedText(null);
    } catch {
      // 실패한 칩은 남기지 않는다 — 글이 아직 초안에 있으므로 다시 올리면 같은 글이 두 벌이 된다.
      discardUploads(ids);
      setUploadError(t('composer.attach.uploadFailed', { filename: file.name }));
    } finally {
      setMovingToFile(false);
    }
  };

  /** Enter 가 열쇠 처리기에서 어디로 갔는지 남긴다(`lib/enterTrace`). 글자는 안 적는다. */
  const traceKey = (e: ComposerKeyEvent, route: EnterRoute) => recordEnter({
    kind: 'key', route, key: e.key, code: e.code, shift: e.shiftKey, meta: e.metaKey || e.ctrlKey,
    isComposing: e.isComposing, editorComposing: e.editorComposing,
    docLen: e.currentTarget.value.length, draftLen: draft.length, listOpen: open, offline, focus: focusKind(),
  });
  /** ↑·↓ 입력 기록을 걷는 중이면 그 자리(`lib/inputHistory`). 사람이 글을 고치거나 자리를 옮기면 저절로 끝난다. */
  const historyWalk = useRef<HistoryWalk | null>(null);
  /**
   * ↑ 로 내가 이 채널에 보낸 글을 최근 것부터 꺼내고, ↓ 로 되돌아와 끝에서 쓰던 초안을 되살린다(셸 history).
   *
   * 넘기는 때: 꾸밈 열쇠 없이, 조합 중이 아니고(한글 입력 — 그 ↑ 는 입력기의 것이다), 커서가 첫 줄(↑)·마지막 줄(↓)에 있을 때.
   * 여러 줄 글 안에서는 평소처럼 줄을 옮긴다. 멘션 목록이 열려 있으면 그 목록이 먼저 먹는다(위 `open` 갈래).
   * 범위는 채널이다 — 스레드 입력창도 그 채널의 내 글을 걷는다(`sentHistory` 주석).
   */
  const walkHistory = (e: ComposerKeyEvent): boolean => {
    if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return false;
    if (e.shiftKey || e.metaKey || e.ctrlKey || e.altKey) return false;
    if (e.isComposing || e.editorComposing || e.justComposed) return false;
    const historyChannel = autoMentionChannelId ?? channelId;
    if (!historyChannel) return false;
    const box = e.currentTarget;
    const up = e.key === 'ArrowUp';
    if (!box.caretOnEdgeLine(up ? 'up' : 'down')) return false;
    const s = useActiveStore.getState();
    const entries = sentHistory(s.messages[historyChannel], s.me?.id, (body) => bodyAsHandles(body, s.accounts, s.groups, s.teams ?? NO_TEAMS));
    const step = stepHistory(historyWalk.current, up ? 'older' : 'newer', scopeKey, box.value, entries);
    if (step.kind === 'pass') return false;
    e.preventDefault();
    if (step.kind === 'stay') return true;
    historyWalk.current = step.walk;
    // 커서는 글 끝 — 이어서 ↑ 를 누르면 여러 줄 글은 줄을 거슬러 오르고, 첫 줄에서 다음 기록으로 간다.
    // 새 글이 편집기에 들어간 뒤에 둔다(`pendingCaret` 효과). 글이 같으면 그 효과가 안 돌므로 바로 둔다.
    const end = step.text.length;
    if (step.text === box.value) box.setSelectionRange(end, end);
    else pendingCaret.current = end;
    setDraftLocal(step.text);
    recompute(step.text, end);
    return true;
  };

  const onKeyDown = (e: ComposerKeyEvent) => {
    // ☺·⌄ 메뉴는 누를 때 편집기 포커스를 뺏지 않으므로(고른 범위를 지키려고) Escape 는 메뉴가 아니라
    // 여기로 온다. 메뉴의 onKeyDown 만 믿으면 열린 메뉴가 Escape 로 닫히지 않는다.
    if (e.key === 'Escape' && (emojiOpen || sendMenu)) {
      e.preventDefault();
      setEmojiOpen(false);
      setSendMenu(false);
      return;
    }
    if (open) {
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setActive((i) => (i + 1) % options.length);
        return;
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault();
        setActive((i) => (i - 1 + options.length) % options.length);
        return;
      }
      if (e.key === 'Enter' || e.key === 'Tab') {
        if (e.key === 'Enter') traceKey(e, 'list');
        e.preventDefault();
        // 계정이든 집합이든 본문에 들어가는 것은 `@핸들` 하나다(멘션은 본문 문자열 —
        // docs/design.md). 그래서 고르는 자리에서 둘을 갈라 다룰 것이 없다.
        choose(options[active]!.handle);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        closeLists();
        return;
      }
    }
    if (walkHistory(e)) return;
    /*
      ⌘E / Ctrl+E — 고른 글을 코드로 감싸거나, 이미 코드면 벗긴다.

      **왜 열쇠 하나를 더 두는가**: 백틱을 손으로 치면 커서를 두 번 옮겨야 하고, 그 사이에
      자동완성이 열리거나 커서가 밀리면 짝이 어긋나 백틱 하나만 남는다 — 그때
      `splitCode` 는 코드가 아니라고 판정하므로(닫히지 않은 것은 코드가 아니다) 보낸 뒤에
      백틱이 그대로 보인다. 한 번에 감싸면 그 실패가 성립하지 않는다.

      `e.key === 'e'` 는 **자동완성 목록보다 뒤에 본다** — 목록이 열려 있을 때의 열쇠는
      위에서 이미 처리되고, 여기 오는 것은 글을 쓰는 중의 ⌘E 다.

      커서 복원은 `requestAnimationFrame` 뒤다(`quotePastedCalls` 와 같은 이유): 초안을
      바꾼 렌더가 끝나기 전에 선택 범위를 주면 옛 글자 수 기준으로 잡혀 자리가 어긋난다.
    */
    // ⌘⇧M: 마지막으로 부른 에이전트의 모델 고르개를 연다(결정 13 · 안 1). 부른 에이전트가
    // 없으면 아무것도 하지 않는다 — 고를 대상이 없는 고르개는 열 이유가 없다.
    if (isModelShortcut(e)) {
      const last = [...bodyMentionList].reverse().map((r) => agentIdOf(r.handle)).find((id): id is string => !!id);
      if (last) { e.preventDefault(); setOpenModelFor(last); }
      return;
    }
    /*
      ⌘B·⌘I·⌘⇧X·⌘⇧7/8/9 — 서식 단축키(입력창 개편 P1, 시안 v1 키보드 표). ⌘E·⌘K 와 같은
      길이다: 문자열에 기호를 넣고 빼고(`mdFormat`), 커서는 렌더 뒤에 돌려놓는다.
      `e.code` 로 가린다 — 한글 입력 상태에서는 `e.key` 가 `ㅠ`·`ㅑ` 로 오고, ⇧ 와 함께면
      숫자 열쇠가 `&`·`*`·`(` 로 온다.
    */
    // ⌘⌥C: 코드 블록(시안 키보드 표). `formatShortcut` 은 ⌥ 를 받지 않으므로 따로 본다 — `e.code` 인 이유는 같다.
    if ((e.metaKey || e.ctrlKey) && e.altKey && !e.shiftKey && e.code === 'KeyC') {
      e.preventDefault();
      applyFormat('codeBlock');
      return;
    }
    const fmt = formatShortcut(e);
    if (fmt) {
      e.preventDefault();
      const el = e.currentTarget;
      applyEdit(fmt.kind === 'inline'
        ? toggleInline(el.value, el.selectionStart, el.selectionEnd, fmt.mark)
        : toggleLinePrefix(el.value, el.selectionStart, el.selectionEnd, fmt.line));
      return;
    }
    if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key === 'e') {
      e.preventDefault();
      const el = e.currentTarget;
      const next = toggleCode(el.value, el.selectionStart, el.selectionEnd);
      setDraftLocal(next.text);
      recompute(next.text, next.end);
      requestAnimationFrame(() => {
        const box = ref.current;
        if (!box) return;
        box.focus();
        box.setSelectionRange(next.start, next.end);
      });
      return;
    }
    /*
      ⌘K / Ctrl+K — 고른 글을 링크로 감싸거나, 이미 링크면 벗긴다(하이퍼링크 요청,
      2026-09-10). ⌘E 와 같은 이유로 열쇠를 둔다: `[글자](주소)` 를 손으로 치는 것은
      기호 넷과 커서 이동 세 번이고, 그 사이에 멘션 자동완성이 열리거나 커서가 밀리면
      짝이 어긋나 링크가 아닌 대괄호만 남는다.

      **⌘K 는 브라우저·OS 의 열쇠가 아니다**(⌘L 은 주소창, ⌘K 는 웹앱들이 쓰는 자리다).
      데스크탑 앱의 입력칸이라 우리가 가져도 잃는 것이 없고, 링크에 ⌘K 를 쓰는 것은
      사람들이 이미 다른 앱에서 익힌 자리다.

      여러 줄을 고른 경우 `toggleLink` 는 `null` 이다 — 링크 이름은 개행을 넘지 못한다.
      그때 **조용히 넘기지 않고 사유를 말한다**: 눌렀는데 아무 일도 없으면 사람은 열쇠가
      없는 줄로 알거나 앱이 멈춘 줄로 안다. 초안은 손대지 않는다.
    */
    if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key === 'k') {
      e.preventDefault();
      const el = e.currentTarget;
      const next = toggleLink(el.value, el.selectionStart, el.selectionEnd);
      if (!next) {
        useActiveStore.getState().pushNotice(t('composer.link.oneLine'));
        return;
      }
      setDraftLocal(next.text);
      recompute(next.text, next.end);
      requestAnimationFrame(() => {
        const box = ref.current;
        if (!box) return;
        box.focus();
        box.setSelectionRange(next.start, next.end);
      });
      return;
    }
    if (e.key !== 'Enter') return;
    if (e.isComposing) { traceKey(e, 'composing'); return; }
    // ⌘Enter 는 어디서든 보낸다 — 코드 블록 안에서 Enter 가 줄바꿈이 되므로 보낼 길이 따로 있어야 한다.
    if (e.metaKey || e.ctrlKey) {
      traceKey(e, 'meta-send');
      e.preventDefault();
      send();
      return;
    }
    const el = e.currentTarget;
    if (e.shiftKey) {
      traceKey(e, 'shift');
      // 목록 항목에서 줄을 바꾸면 다음 기호를 이어 준다. 목록이 아니면 편집기가 그냥 줄을 바꾼다.
      const next = el.selectionStart === el.selectionEnd ? continueList(el.value, el.selectionStart) : null;
      if (next) { e.preventDefault(); applyEdit(next); }
      return;
    }
    // 코드 블록 안의 Enter 는 줄바꿈이다 — 보내기면 블록의 첫 줄만 치고 날아간다.
    if (inFence(el.value, el.selectionStart)) { traceKey(e, 'fence'); return; }
    traceKey(e, 'send');
    e.preventDefault();
    send();
  };

  /** 서식 단축키·목록 잇기의 결과를 초안에 넣고, 렌더가 끝난 뒤 선택 범위를 돌려놓는다(⌘E 와 같은 이유). */
  const applyEdit = (next: FormatEdit) => {
    setDraftLocal(next.text);
    recompute(next.text, next.end);
    requestAnimationFrame(() => {
      const box = ref.current;
      if (!box) return;
      box.focus();
      box.setSelectionRange(next.start, next.end);
    });
  };

  /**
   * 도구줄 단추(P2). **단축키와 같은 함수**를 부른다 — 단추와 열쇠가 다른 기호를 넣으면 같은 서식이
   * 두 모양으로 남는다(`ComposerToolbar` 주석). 링크는 ⌘K 와 같이 여러 줄이면 사유를 말한다.
   */
  const applyFormat = (kind: FormatKind) => {
    const el = ref.current;
    if (!el) return;
    const { value, selectionStart: from, selectionEnd: to } = el;
    switch (kind) {
      case 'bold': return applyEdit(toggleInline(value, from, to, '**'));
      case 'italic': return applyEdit(toggleInline(value, from, to, '*'));
      case 'strike': return applyEdit(toggleInline(value, from, to, '~~'));
      case 'ordered':
      case 'bullet':
      case 'quote': return applyEdit(toggleLinePrefix(value, from, to, kind));
      case 'code': return applyEdit(toggleCode(value, from, to));
      case 'codeBlock': return applyEdit(toggleFence(value, from, to));
      case 'link': {
        const next = toggleLink(value, from, to);
        if (!next) {
          useActiveStore.getState().pushNotice(t('composer.link.oneLine'));
          el.focus();
          return;
        }
        return applyEdit(next);
      }
    }
  };

  /** ☺ 로 고른 이모지를 커서 자리에(고른 글이 있으면 그 자리에) 넣는다. */
  const insertAtCaret = (piece: string) => {
    const el = ref.current;
    if (!el) return;
    const { value, selectionStart: from, selectionEnd: to } = el;
    const at = from + piece.length;
    applyEdit({ text: value.slice(0, from) + piece + value.slice(to), start: at, end: at });
  };

  // 예약 발송 핸들러(#222)
  const openScheduleModal = () => {
    if (!channelId) return;
    // 기본값을 **지금**으로 두면 사람이 그대로 눌렀을 때 이미 과거라 서버가 400 을 준다.
    // 10분 뒤로 연다. `datetime-local` 은 지역 시각을 받으므로 오프셋을 빼서 채운다.
    const now = new Date();
    now.setMinutes(now.getMinutes() - now.getTimezoneOffset());
    const min = now.toISOString().slice(0, 16);

    const at = new Date(Date.now() + 10 * 60 * 1000);
    at.setMinutes(at.getMinutes() - at.getTimezoneOffset());
    setScheduleMin(min);
    setScheduleDateTime(at.toISOString().slice(0, 16));
    setScheduleError(null);
    setScheduleModalOpen(true);
  };

  const handleSchedule = async () => {
    if (!channelId || !scheduleDateTime || !draft.trim()) return;
    // 예약 표면(`POST /channels/:id/scheduled`)은 `attachmentIds` 를 받지 않는다. 그런데도
    // 예약하고 `pending` 을 비우면 이미 업로드된 첨부가 **어디에도 안 붙은 채** 사라진다 —
    // 사람은 첨부까지 예약됐다고 믿는다. 그래서 거절하고 이유를 말한다: 첨부는 컴포저에
    // 그대로 남으므로 떼거나 지금 보내는 두 길이 다 열려 있다.
    if (pending.length > 0) {
      setScheduleError(t('composer.schedule.hasAttachments'));
      return;
    }
    const api = getController().api;
    setScheduleError(null);
    setIsScheduling(true);
    try {
      const sendAt = new Date(scheduleDateTime).toISOString();
      if (reply) await api.scheduleMessage(channelId, reply.bodyFor ? reply.bodyFor(draft) : draft, sendAt, reply.threadRootId);
      else await api.scheduleMessage(channelId, draft, sendAt);
    } catch (err: unknown) {
      // 서버가 준 사유(`send_at_in_past`·`send_at_too_far`·`agents_cannot_schedule`)를
      // 그대로 보인다. `ApiError` 는 사유를 `message` 에 들고 오지 `error.message` 가
      // 아니다 — 초판이 그 자리를 잘못 읽어 늘 "예약에 실패했다"만 떴다.
      setScheduleError(failureText(err, t, t('composer.schedule.failed')));
      return;
    } finally {
      setIsScheduling(false);
    }
    setDraftLocal('');
    setScheduleModalOpen(false);
    reply?.onScheduled?.();
    announceScheduledChange(channelId, composerId);
    // 목록 재조회는 **예약이 끝난 뒤의 별개 일**이다. 이것을 위 try 안에 두면 재조회
    // 실패가 `scheduleError` 로 들어가는데 모달은 이미 닫혀 있어 사유가 보이지 않는다 —
    // 예약은 성공했는데 화면에 줄이 안 뜨고 아무 말도 없는 모양이 된다. 예약 줄 쪽
    // (`listError`)에 적는다.
    try {
      setScheduledMessages(await api.scheduledMessages(channelId));
    } catch (err: unknown) {
      setListError(failureText(err, t, t('composer.schedule.listFailed')));
    }
  };

  const handleCancelScheduled = async (id: string) => {
    if (!channelId) return;
    const api = getController().api;
    setListError(null);
    try {
      await api.cancelScheduledMessage(id);
      announceScheduledChange(channelId, composerId);
      setScheduledMessages(await api.scheduledMessages(channelId));
    } catch (err: unknown) {
      // 취소가 실패했는데 줄이 그대로 남으면 "눌렀는데 안 지워진다"만 보인다. 사유를 적는다.
      setListError(failureText(err, t, t('composer.schedule.cancelFailed')));
    }
  };

  // 답글 칸에는 이 스레드의 예약만, 채널 칸에는 답글 예약까지 모두 선다(소유자 결정 2026-12-25).
  const scheduledHere = reply ? scheduledMessages.filter((m) => m.threadRootId === reply.threadRootId) : scheduledMessages;
  const pendingScheduled = scheduledHere.filter(
    (m) => !m.sentMessageId && !m.failedReason && !m.canceledAt,
  );
  const failedScheduled = scheduledHere.filter((m) => m.failedReason);

  const listId = 'mention-suggestions';

  return (
    <div
      ref={containerRef}
      /*
        **포커스·클릭의 경계**다(#142) — 이 안에서 일어난 blur·mousedown 은 자동완성을 닫지
        않는다. 그 경계를 테스트가 집을 이름을 붙여 둔다: 예전에는 `.closest('.relative')`
        로 찾았고, 입력칸이 코드 겹판을 얹으려고 자기 `relative` 상자를 갖게 된 뒤로 그
        선택자는 **더 이상 하나를 가리키지 않는다**(안쪽 상자가 먼저 걸린다).
      */
      data-testid="composer"
      className="relative"
      onBlur={onContainerBlur}
      onDragEnter={onDragEnter}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
    >
      {dragging && (
        <div
          data-testid="drop-zone"
          /* 오버레이는 **이벤트를 받지 않는다**(pointer-events-none). 받으면 손이 이 위로
             들어서는 순간 컨테이너 기준으로 dragleave 가 나면서 표시가 꺼지고, 그 꺼진
             자리에 drop 이 떨어진다 — 보이는 것과 받는 것이 갈린다. */
          className="pointer-events-none absolute inset-0 z-20 flex items-center justify-center rounded-row border-2 border-dashed border-accent bg-accent-surface/90 font-medium text-accent"
        >
          {t('composer.attach.drop')}
        </div>
      )}
      {open && (
        <MentionSuggestList
          id={listId}
          label={picking ? t('chat.mentionsToKeep') : t('chat.mentionSuggestions')}
          options={options}
          active={active}
          onActive={setActive}
          onChoose={choose}
          /* 작성창은 화면 맨 아래에 있으므로 목록은 위로 연다. */
          placement="above"
          /* 스레드에 이 상대의 모델 지정이 있으면 옅게 적는다(결정 13). 부르기 전에
             "이 스레드에서는 opus 로 돈다" 를 알아야 비용을 안다. */
          trailing={(item) => {
            const row = threadRowFor(threadModelRows, item.id);
            const v = row && !row.stale ? formatModelValue(row) : null;
            return v ? (
              <span data-testid="mention-thread-model" className="ml-auto truncate text-meta text-fg-subtle">
                {v} · {t('threadModel.threadSet')}
              </span>
            ) : null;
          }}
        />
      )}
      {/*
        이 채널이 데리고 있는 에이전트(마이그레이션 048 `available`). 칩과 **다른 줄**이다:
        칩은 "이번 글이 갈 곳"이고 이 줄은 "여기서 부를 수 있는 상대"다. 누르면 칩이 되어
        위로 옮겨 간다 — 그 이동이 눌렀다는 사실을 말한다.

        점선 테두리로 그린다. 칠해 두면 이미 부른 것처럼 읽힌다.
      */}
      {callableChannelAgents.length > 0 && (
        <ul
          data-testid="channel-agents"
          aria-label={t('composer.mention.channelAgentsLabel')}
          className="mb-1 flex flex-wrap items-center gap-1 text-meta text-fg-muted"
        >
          <li>{t('composer.mention.channelAgents')}</li>
          {callableChannelAgents.map((h) => (
            <li key={`channel:${h}`}>
              <button
                type="button"
                data-testid="channel-agent"
                data-handle={h}
                title={t('composer.mention.channelAgentTitle')}
                className="rounded-row border border-dashed border-border px-1.5 py-0.5 font-medium text-fg-muted hover:border-accent hover:text-accent"
                // 목록·칩의 버튼과 같은 이유로 blur 를 막는다 — 누른 뒤에도 커서는 글 안에 있어야 한다.
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => callChannelAgent(h)}
              >
                @{h}
              </button>
            </li>
          ))}
        </ul>
      )}
      {/*
        부를 상대(#278). 아무도 없으면 **줄 자체를 그리지 않는다** — 빈 자리를 만들면 사람은
        거기에 무엇이 있었는지를 매번 확인해야 한다.

        위의 고정 칩과 **다른 요소**다. 칩은 사람이 명시적으로 고정한 것이고 이 줄은 본문에서
        해석된 것이라 뜻이 다르다. 한 줄에 섞으면 지울 때 어느 쪽이 사라지는지 알 수 없다.

        항목에 버튼을 달지 않는 것도 그 때문이다: 이 줄의 근거는 본문이므로 여기서 지울 수
        있게 하면 본문과 화면이 어긋난다(또는 우리가 몰래 본문을 고쳐야 한다). 지우려면 본문을
        고친다 — 그것이 이 줄이 말하는 유일한 사실이다.
      */}
      {bodyMentionList.length > 0 && (
        <ul
          data-testid="body-mentions"
          aria-label={t('composer.mention.reachingLabel')}
          className="mb-1 flex flex-wrap items-center gap-1 text-meta text-fg-muted"
        >
          {/* 콜론은 **화면이 붙인다** — 언어마다 갈릴 만한 어순이 여기엔 없고,
              사전에 넣으면 그 문장부호를 번역하는 사람이 지우게 된다. */}
          <li>{t('composer.mention.reaching')}:</li>
          {bodyMentionList.map((r) => (
            <li
              key={r.handle}
              data-handle={r.handle}
              data-kind={r.kind}
              className={`flex items-center gap-0.5 font-medium ${
                r.kind === 'account' ? 'text-fg' : 'text-teal-700'
              }`}
            >
              <span>@{r.handle}</span>
              {(() => {
                const agentId = r.kind === 'account' ? agentIdOf(r.handle) : null;
                if (!agentId) return null;
                const row = threadRowFor(threadModelRows, agentId);
                const own = modelPicks[agentId];
                const inherited = !own && row && !row.stale ? row : null;
                const value = own ?? inherited;
                return (
                  <AgentModelChip
                    agentId={agentId}
                    handle={r.handle}
                    value={value}
                    inherited={inherited !== null}
                    setByAgent={inherited ? setByAgentHandle(inherited, accounts) : null}
                    highlight={hintFor === agentId && draft === hintDraft}
                    mode="composer"
                    placement="above"
                    open={openModelFor === agentId}
                    onOpenChange={(o) => {
                      setOpenModelFor(o ? agentId : null);
                      // 닫으면 포커스는 본문으로 — 키보드만 쓰는 흐름이 끊기지 않게.
                      if (!o) requestAnimationFrame(() => ref.current?.focus());
                    }}
                    onApply={(v) => setPick(agentId, v)}
                    // 이어받은 값이면 "스레드 지정 풀기" — 빈 값을 남겨 보낼 때 실제로 푼다. 아니면 이 글의
                    // 고른 값만 지운다(다시 이어받거나 기본이 된다).
                    onReset={() => setPick(agentId, inherited ? { model: null, effort: null } : null)}
                  />
                );
              })()}
              {/*
                집합·채널 전체는 **사람 하나가 아니라는 것이 보여야 한다** — `@oncall` 이
                사람 이름처럼 보이면 몇 명을 부르는지 모르고 보낸다.

                **구성원 수를 적는다.** 이 자리의 옛 주석은 *"`HandleGroupRow` 에 수가 없고"*
                라고 적었는데 그것은 이제 틀렸다 — #285 가 `memberCount` 를 **옵셔널이 아닌
                필수 필드**로 넣었고 `GET /accounts` 가 계정 목록과 함께 실어 준다. 그 필드의
                주석이 이 자리를 이름으로 지목한다: *"자동완성 후보가 `@release` 를 부르기
                직전에 그것이 한 사람인지 스무 사람인지 보여야 하는 유일한 자리"*.

                정본 문서가 요구하는 것의 **앞 절반**이 이것이다 — *"집합 호출 — 보내기 전엔
                몇 명인지, 보낸 뒤엔 누가 깼는지."* 뒤 절반은 `NotifiedGapRow` 가 맡는다.

                여전히 **명단은 받지 않는다**: `GET /handle-groups/:id` 만 명단을 주고 그
                라우트는 `requireAdmin` 이다(`handleGroupRoutes.ts:61`). 그래서 이름이 아니라
                수만 말한다 — 글자마다 명단을 조회하는 것도 이 줄이 살 값이 아니다.
              */}
              {r.kind === 'group' && (
                <span className="text-fg-subtle">
                  {t('composer.mention.groupCount', { count: groupMemberCounts.get(r.handle) ?? 0 })}
                </span>
              )}
              {r.kind === 'channel' && <span className="text-fg-subtle">{t('composer.mention.channelAll')}</span>}
            </li>
          ))}
          {/* 부른 에이전트가 있으면 고르는 길을 알린다(결정 13 · 안 1). 기본값으로 부를 사람은 손을 멈추지 않는다. */}
          {/* 부른 **직후에만** 고르는 길을 알린다(designer 검토 4) — 다음 글자를 치면 거둔다. 늘 붙어
              있으면 그 줄은 곧 안 읽힌다. 단축키는 칩의 title 에도 있다. */}
          {hintFor && draft === hintDraft && (
            <li data-testid="model-chip-hint" className="text-fg-subtle">{t('threadModel.chipHint')}</li>
          )}
        </ul>
      )}
      {/* 전송 실패 줄이 서 있으면 첨부 실패 줄은 숨긴다 — 같은 실패를 빨간 줄 두 개가 말하게
          된다(designer 검토 C). 파일 이름은 전송 실패 줄이 싣는다. */}
      {(uploadError || failedUpload) && !sendError && (
        <p role="alert" className="mb-1 text-meta text-danger">
          {uploadError ?? (failedUploads.length > 1
            ? t('composer.attach.uploadFailedMany', { count: failedUploads.length })
            : t('composer.attach.uploadFailed', { filename: failedUpload!.file.name }))}
        </p>
      )}
      {/* 전송 실패 사유. `role="alert"` 로 두어 **색을 못 보는 사람에게도** 읽힌다 —
          첨부 실패 줄과 같은 규칙이다. */}
      {sendError && (
        <p role="alert" data-testid="send-error" className="mb-1 text-meta text-danger">{sendError}</p>
      )}

      {callOffer && (
        /* 붙여넣은 글이 부르는 이름을 말하는 줄. 링크 제안 줄과 **같은 자리·같은 모양**이다 —
           둘 다 "컴포저가 지금 무엇을 들고 있는가"를 말하고, 사람은 한 자리를 익혀 둘을 읽는다. */
        <div
          role="status"
          data-testid="pasted-calls"
          className="mb-1 flex items-center gap-2 rounded-row bg-surface-sunken px-2 py-1 text-meta text-fg-muted"
        >
          <span className="min-w-0 flex-1 truncate">
            {t('composer.paste.calls', { handles: callOffer.handles.map((h) => `@${h}`).join(' ') })}
          </span>
          <button
            type="button"
            data-testid="pasted-calls-quote"
            className="rounded-row px-1.5 py-0.5 font-medium text-accent hover:bg-surface-hover"
            // 커서를 지킨다 — 누른 뒤에도 초안을 이어서 쓰는 사람이 있다(링크 줄과 같은 이유).
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => quotePastedCalls(callOffer)}
          >
            {t('composer.paste.quote')}
          </button>
          <button
            type="button"
            data-testid="pasted-calls-dismiss"
            aria-label={t('composer.paste.keep')}
            title={t('composer.paste.keep')}
            className="rounded-sm px-1 text-fg-muted hover:bg-surface-hover"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => setPastedCalls(null)}
          >
            ×
          </button>
        </div>
      )}
      {hrefOffer && (
        /* 붙여넣은 주소를 이름 붙은 링크로 바꿀 것을 말하는 줄. 링크·호출 제안 줄과
           **같은 자리·같은 모양**이다 — 셋 다 "컴포저가 지금 무엇을 들고 있는가"를 말하고,
           사람은 한 자리를 익혀 셋을 읽는다.

           이 줄이 ⌘K 를 가르치는 자리이기도 하다. 열쇠는 눈에 보이지 않지만, 고른 글 위에
           주소를 붙여넣는 것은 사람이 이미 하는 행동이라 여기서 한 번은 마주친다. */
        <div
          role="status"
          data-testid="pasted-href"
          className="mb-1 flex items-center gap-2 rounded-row bg-surface-sunken px-2 py-1 text-meta text-fg-muted"
        >
          <span className="min-w-0 flex-1 truncate">
            {t('composer.link.pastedOver', { label: hrefOffer.label })}
          </span>
          <button
            type="button"
            data-testid="pasted-href-link"
            className="rounded-row px-1.5 py-0.5 font-medium text-accent hover:bg-surface-hover"
            // 커서를 지킨다 — 누른 뒤에도 초안을 이어서 쓰는 사람이 있다(다른 제안 줄과 같다).
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => makePastedLink(hrefOffer)}
          >
            {t('composer.link.make')}
          </button>
          <button
            type="button"
            data-testid="pasted-href-dismiss"
            aria-label={t('composer.paste.keep')}
            title={t('composer.paste.keep')}
            className="rounded-sm px-1 text-fg-muted hover:bg-surface-hover"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => setPastedHref(null)}
          >
            ×
          </button>
        </div>
      )}
      {manyCalls && (
        /* 되돌릴 수 있는 지점에 세운 확인이다 — 보내고 나면 턴은 이미 떴고 그때는 중단밖에
           남지 않는다. `danger` 를 주지 않는 이유: 여럿을 부르는 것은 파괴가 아니라
           **비싼 일**이다. 빨간 버튼은 지우기·종료에 남겨 둔다. */
        <ConfirmDialog
          title={t('composer.paste.confirmTitle', { count: manyCalls.length })}
          detail={t('composer.paste.confirmDetail', { handles: manyCalls.map((h) => `@${h}`).join(' ') })}
          confirmLabel={t('composer.paste.confirmSend')}
          cancelLabel={t('composer.paste.confirmCancel')}
          onConfirm={() => { setManyCalls(null); send(true); }}
          onCancel={() => setManyCalls(null)}
        />
      )}
      {fileOffer && (
        /* 붙여넣기 제안 줄과 **같은 모양**이다(`pasted-link`) — 둘 다 "컴포저가 지금 무엇을
           들고 있는가"를 말하는 줄이라 사람은 한 자리를 익혀 둘을 읽는다. 상한을 넘겨
           전송이 막힌 경우 이 줄이 유일한 출구이므로, 오류 줄(`send-error`) 바로 위에
           서도록 순서를 잡았다. */
        <div
          role="status"
          data-testid="paste-as-file"
          className="mb-1 flex items-center gap-2 rounded-row bg-surface-sunken px-2 py-1 text-meta text-fg-muted"
        >
          <span className="min-w-0 flex-1 truncate">
            {t('composer.paste.long', { chars: numberText(fileOffer.length, locale) })}
          </span>
          <button
            type="button"
            data-testid="paste-as-file-move"
            className="rounded-row px-1.5 py-0.5 font-medium text-accent hover:bg-surface-hover disabled:opacity-40"
            // 커서를 지킨다 — 옮긴 뒤에도 초안을 이어서 쓰는 사람이 있다.
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => void moveToFile(fileOffer)}
            disabled={movingToFile}
          >
            {movingToFile ? t('composer.paste.moving') : t('composer.paste.asFile')}
          </button>
          {/* 제안을 물린다. **상한을 넘긴 본문에는 물릴 자리를 주지 않는다** — 그때 이 줄은
              제안이 아니라 전송이 막힌 이유에 대한 답이고, 지워 두면 사람은 막힌 채로 남는다. */}
          {pastedText !== null && !tooLong && (
            <button
              type="button"
              aria-label={t('chat.dismissLongPaste')}
              className="rounded-sm px-1 text-fg-muted hover:bg-surface-hover"
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => setPastedText(null)}
            >
              ×
            </button>
          )}
        </div>
      )}

      {linkOffer && (
        /* 붙여넣은 링크는 **글자로 남고**, 이 줄이 이동할 길이다. 대기 줄(아래)과 같은
           모양으로 두는 이유: 둘 다 "컴포저가 지금 무엇을 들고 있는가"를 말하는 줄이고,
           사람은 한 자리를 익혀 두 가지를 읽는다. */
        <div
          role="status"
          data-testid="pasted-link"
          className="mb-1 flex items-center gap-2 rounded-row bg-surface-sunken px-2 py-1 text-meta text-fg-muted"
        >
          <span className="min-w-0 flex-1 truncate">{t('composer.link.pasted')}</span>
          <button
            type="button"
            className="rounded-row px-1.5 py-0.5 font-medium text-accent hover:bg-surface-hover"
            // 커서를 지킨다 — 누른 뒤에도 초안을 이어서 쓰는 사람이 있다(@·첨부 버튼과 같은 이유).
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => openPastedLink(linkOffer)}
          >
            {t('composer.link.open')}
          </button>
          <button
            type="button"
            aria-label={t('chat.dismissPastedLink')}
            className="rounded-sm px-1 text-fg-muted hover:bg-surface-hover"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => setPastedLink(null)}
          >
            ×
          </button>
        </div>
      )}

      {waiting.filter((w) => w.item.scope === scopeKey && w.item.communityId === communityId).map(({ key, item }) => {
        const pct = uploadPercent(uploads, item.attachments);
        return (
        /* 첨부를 기다리는 글. 보냄 취소 줄과 **같은 자리·같은 모양**이다 — 둘 다 "아직 안 나간
           내 글" 이다. 몇 개가 올라갔는지 세어 보여야 멈춘 것과 가는 중인 것이 갈린다. */
        <div
          key={key}
          role="status"
          data-testid="waiting-uploads"
          className="mb-1 flex items-center gap-2 rounded-row bg-surface-sunken px-2 py-1 text-meta text-fg-muted"
        >
          <span className="min-w-0 flex-1 truncate">
            {/* 개수가 아니라 **바이트로 잰 %** 다(designer 검토 B) — 큰 그림 한 장이면 `0/1` 이
                끝날 때까지 그대로라 멈춘 것과 가는 중인 것이 갈리지 않는다. */}
            <span className="tabular-nums">
              {pct === null
                ? t('composer.send.waitingUploadsUnknown')
                : t('composer.send.waitingUploads', { pct })}
            </span>{' '}
            {item.typed || t('composer.send.attachmentsOnly', { count: item.attachments.length })}
          </span>
          <button
            type="button"
            // 보냄 취소 줄과 **같은 이름**이다 — 하는 일(원문·첨부가 작성창으로 돌아온다)이 같다.
            aria-label={t('chat.undoSend')}
            className="rounded-row px-1.5 py-0.5 font-medium text-accent hover:bg-surface-hover"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => cancelWaiting(key)}
          >
            {t('composer.send.undo')}
          </button>
        </div>
        );
      })}

      {held && (
        /* 대기 중인 것은 **메시지 목록에 그리지 않는다.** "서버가 받아들인 뒤에만 화면이
           바뀌므로 화면은 언제나 서버와 같다"(Reactions.tsx)는 규칙을 깨면 화면과 서버가
           갈라지고, 되돌렸을 때 목록에서 빼는 경로가 하나 더 생긴다. 그래서 대기 상태는
           컴포저 자리에만 선다. */
        <div
          role="status"
          data-testid="undo-send"
          className="mb-1 flex items-center gap-2 rounded-row bg-surface-sunken px-2 py-1 text-meta text-fg-muted"
        >
          <span className="min-w-0 flex-1 truncate">
            {t('composer.send.sending')}{' '}
            {held.typed || t('composer.send.attachmentsOnly', { count: held.attachments.length })}
          </span>
          <button
            type="button"
            aria-label={t('chat.undoSend')}
            className="rounded-row px-1.5 py-0.5 font-medium text-accent hover:bg-surface-hover"
            // 누른 뒤 원문이 입력창으로 돌아오므로 커서를 지켜야 한다 — @·첨부 버튼과 같은 이유다.
            onMouseDown={(e) => e.preventDefault()}
            onClick={undoSend}
          >
            {t('composer.send.undo')}
          </button>
        </div>
      )}

      {/* 예약 줄(#222). **실패한 것도 세어** 연다 — 대기 중인 것이 하나도 남지 않고
          실패만 있을 때 줄 전체가 사라지면, 작성자는 자기 글이 안 나갔다는 것을 영영
          모른다. 목록 조회·취소가 실패한 경우도 여기서 말한다. */}
      {reply && (pendingScheduled.length > 0 || failedScheduled.length > 0 || listError) && (
        <ScheduledReplies pending={pendingScheduled} failed={failedScheduled} error={listError} onCancel={(id) => void handleCancelScheduled(id)} />
      )}
      {!reply && (pendingScheduled.length > 0 || failedScheduled.length > 0 || listError) && (
        <div className="mb-1 flex flex-col rounded-row bg-accent-surface px-2 py-1 text-meta text-accent">
          {listError && <p role="alert" className="text-danger">{listError}</p>}
          {(pendingScheduled.length > 0 || failedScheduled.length > 0) && (
            <button
              type="button"
              className="flex items-center justify-between text-left"
              aria-expanded={scheduledExpanded}
              onClick={() => setScheduledExpanded(!scheduledExpanded)}
            >
              <span>
                {t('composer.schedule.summary', { count: pendingScheduled.length })}
                {failedScheduled.length > 0
                  && t('composer.schedule.summaryFailed', { count: failedScheduled.length })}
              </span>
              <span aria-hidden="true">{scheduledExpanded ? '▼' : '▶'}</span>
            </button>
          )}
          {scheduledExpanded && (
            <div className="mt-1 flex flex-col gap-1">
              {pendingScheduled.map((m) => (
                <div key={m.id} className="flex items-center justify-between rounded-row bg-surface-raised px-2 py-1 text-fg">
                  {m.threadRootId && <ReplyMark />}
                  <span className="min-w-0 flex-1 truncate">{m.body}</span>
                  <span className="ml-2 shrink-0 text-fg-subtle">{dateTimeText(m.sendAt, locale)}</span>
                  <button
                    type="button"
                    aria-label={t('composer.schedule.cancelOne')}
                    className="ml-2 rounded-sm px-1 text-danger hover:bg-danger-surface-strong"
                    onClick={() => void handleCancelScheduled(m.id)}
                  >
                    ×
                  </button>
                </div>
              ))}
              {failedScheduled.map((m) => (
                <div key={m.id} className="flex items-center justify-between rounded-row bg-danger-surface px-2 py-1 text-danger">
                  {m.threadRootId && <ReplyMark />}
                  <span className="min-w-0 flex-1 truncate">{m.body}</span>
                  {/* 사유는 **글로도** 보여야 한다 — 색만으로 실패를 말하면 색을 못 보는
                      사람에게는 평범한 줄이다. */}
                  {/* 사유는 **서버가 준 것**이다 — 사전은 그것을 감싸는 앞말만 진다. */}
                  <span className="ml-2 shrink-0">
                    {t('composer.schedule.notSent', { reason: scheduleFailText(m.failedReason, t) })}
                  </span>
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {/*
        입력칸과 코드 겹판은 **같은 상자를 겹쳐 쓴다.** 면(`bg-field`)이 입력칸이 아니라
        이 감싸는 칸에 있는 것이 요점이다 — 입력칸은 겹판보다 나중에 그려져 위에 오므로,
        입력칸이 불투명한 면을 들고 있으면 그 아래 코드 면이 통째로 가려진다. 그래서 면은
        아래에, 글자와 테두리는 위에 둔다.
      */}
      {/* 입력창의 선은 `shadow-compose` 가 그린다(A · Paper §7) — 칸의 border 는 자리만 지키고 투명하다.
          둘 다 그리면 1px 선이 두 겹이 된다. */}
      {/* `composer-box`: 포커스 링이 이 바깥 상자에 선다(index.css) — 안쪽 본문 칸에 세우면 상자 안에 상자가 하나 더 생기고
          도구줄·동작줄이 링 밖으로 떨어져 한 입력창으로 읽히지 않는다(#1431 designer 1). */}
      {/* `@container/composer`: 좁은 칸(스레드 패널·분할 칸)에서 동작줄·도구줄이 **이 상자 폭**을 재고 줄어든다 — 창 폭이 아니라
          입력창이 놓인 칸의 폭이 문제라 미디어 쿼리로는 못 잡는다. */}
      <div className="composer-box @container/composer relative flex flex-col rounded-compose bg-field shadow-compose">
        {toolbarOn && <ComposerToolbar onFormat={applyFormat} active={activeFormats} />}
        {(autoActive.length > 0 || sticky.length > 0) && (
          <ul className="flex flex-wrap items-center gap-1 px-3 pt-2" aria-label={t('chat.keptMentions')}>
            {/* 자동 멘션 칩(#173). 고정 칩과 같은 줄을 쓰되 '자동' 배지와 색으로 구분한다 —
                사람이 부른 것과 채널이 부르는 것이 같아 보이면 × 가 무엇을 지우는지 알 수 없다.
                × 는 이번 메시지에서만 뺀다. 설정을 지우는 자리는 채널의 멤버 패널이다. */}
            {autoActive.map((h) => (
              <li
                key={`auto:${h}`}
                data-testid="auto-mention"
                data-handle={h}
                title={t('composer.mention.autoTitle')}
                // 멘션 칩은 **아랫단 11px** — 안의 `자동` 배지가 이미 11px 이라 칩 자체를
                // 본문단으로 두면 칩 하나 안에 두 단이 섰다. 아래 입력칸과 전송·첨부는
                // 본문단이다: 여기서 사람이 읽고 쓰는 것은 글이고, 칩은 그 글이 누구에게
                // 가는지 알려 주는 꼬리표다.
                className="flex items-center gap-1 rounded-row border border-accent bg-accent-surface px-1.5 py-0.5 text-meta font-medium text-accent"
              >
                <span>@{h}</span>
                <span className="rounded-sm bg-accent px-1 text-meta font-normal text-fg-on-strong">{t('composer.mention.autoBadge')}</span>
                <button
                  type="button"
                  aria-label={`Skip @${h} this time`}
                  className="rounded-sm px-0.5 text-accent hover:bg-surface-hover"
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => skipAuto(h)}
                >
                  ×
                </button>
              </li>
            ))}
            {sticky.map((h) => (
              <li
                key={h}
                data-testid="sticky-mention"
                data-handle={h}
                className="flex items-center gap-1 rounded-row bg-surface-sunken px-1.5 py-0.5 text-meta font-medium text-fg"
              >
                <span>@{h}</span>
                <button
                  type="button"
                  aria-label={`Remove @${h}`}
                  className="rounded-sm px-0.5 text-fg-subtle hover:bg-surface-hover"
                  // 목록의 버튼과 같은 이유로 blur 를 막는다 — 지운 뒤에도 커서는 글 안에 있어야 한다.
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => drop(h)}
                >
                  ×
                </button>
              </li>
            ))}
          </ul>
        )}
        <ComposerEditor
          ref={ref}
          historyKey={scopeKey}
          className={`block w-full border-transparent bg-transparent ${COMPOSER_BOX}`}
          rows={rows}
          autoFocus={autoFocus}
          placeholder={placeholder}
          value={draft}
          ariaExpanded={open}
          ariaControls={open ? listId : undefined}
          ariaActiveDescendant={open ? `${listId}-${active}` : undefined}
          onChange={(value, caret) => {
            setDraftLocal(value);
            recompute(value, caret);
            signalTyping(value);
          }}
          // 커서만 움직여도 후보가 달라진다. 목록이 열린 동안의 화살표는 위에서 막으므로
          // 여기서 커서가 튀는 일은 없다.
          onSelect={(value, caret) => recompute(value, caret)}
          onKeyDown={onKeyDown}
          onPaste={onPaste}
          onFormatState={setActiveFormats}
        />
        {pending.length > 0 && (
          /* 붙인 순서대로, 넘치면 줄을 바꾼다. 위·오른쪽 여백은 모서리에 반 걸친 × 자리다.
             본문 **아래**·동작줄 위다(입력창 개편 P3, designer n5) — 쓰는 자리가 위에서 밀려 내려가지 않고, ＋ 단추 바로 위에 붙은 것이 선다. */
          <div className="flex flex-wrap gap-2 px-3 pb-1 pt-2">
            {pending.map((u) => (
              <PendingAttachmentTile
                key={u.localId}
                upload={u}
                onRemove={() => discardUploads([u.localId])}
                onRetry={() => retryUpload(u.localId)}
              />
            ))}
          </div>
        )}

        {/* 시안: 본문 바로 아래·동작줄 위(첨부가 있으면 그 아래). */}
        {belowText && <div className="px-3 pb-1 pt-1">{belowText}</div>}
        {/* 동작줄(입력창 개편 P2): 왼쪽 ＋첨부 · Aa 도구줄 · ☺ · @ │ 오른쪽 글자 수 · 보내기 · ⌄ 예약. */}
        {/* 좁아지면(입력창 폭 < 18rem) 단추 여백을 줄이고 「전송」을 화살표 아이콘으로 접는다. 그래도 모자라는 극단 폭에서는
            오른쪽 묶음이 다음 줄로 내려간다(`flex-wrap` + `ml-auto`) — 어떤 폭에서도 전송이 상자 밖으로 잘리지 않는다. */}
        <div className="flex flex-wrap items-center justify-between gap-y-1 px-2 pb-1.5 @max-[18rem]/composer:px-1.5">
          <div className="flex min-w-0 items-center gap-0.5">
            {/* aria-label 은 **input** 에 붙인다. label 에 붙이면 그 요소 자신의 이름이
                될 뿐 input 과 연결되지 않아 입력이 접근 불가가 된다. */}
            {/* 원형 면: 글자 「+」 하나로는 첨부 입구가 약하다(#1431 designer n3). */}
            <label className="mr-0.5 @max-[18rem]/composer:mr-0 flex h-6 w-6 cursor-pointer items-center justify-center rounded-full bg-surface-sunken text-fg-muted hover:bg-surface-hover hover:text-fg">
              ＋
              <input
                ref={fileRef}
                type="file"
                multiple
                aria-label={t('chat.attachFile')}
                className="hidden"
                onChange={(e) => void pickFiles(e.target.files)}
              />
            </label>
            <button
              type="button"
              aria-label={t('composer.fmt.toggle')}
              aria-pressed={toolbarOn}
              data-testid="composer-toolbar-toggle"
              title={t('composer.fmt.toggle')}
              className={`rounded-row px-2 py-0.5 text-fg-muted hover:bg-surface-sunken @max-[18rem]/composer:px-0.5 ${toolbarOn ? 'bg-surface-hover text-fg' : ''}`}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => setToolbarOn((on) => { composerToolbarStorage.save(!on); return !on; })}
            >
              {t('composer.fmt.toggleGlyph')}
            </button>
            {/* ☺ 빠른 이모지(결정 6 — 1단계는 리액션과 같은 8개). 고른 것은 커서 자리에 들어간다. */}
            <div className="relative">
              <button
                type="button"
                aria-label={t('composer.emoji.open')}
                aria-haspopup="menu"
                aria-expanded={emojiOpen}
                data-testid="composer-emoji"
                className="rounded-row px-2 py-0.5 text-fg-muted hover:bg-surface-sunken @max-[18rem]/composer:px-0.5"
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => { setSendMenu(false); setEmojiOpen((v) => !v); }}
              >
                ☺
              </button>
              {emojiOpen && (
                <div
                  role="menu"
                  aria-label={t('composer.emoji.list')}
                  className="absolute bottom-full left-0 z-30 mb-1 flex gap-0.5 rounded-card bg-surface-raised p-1 shadow-float"
                  onKeyDown={(e) => { if (e.key === 'Escape') { e.preventDefault(); setEmojiOpen(false); ref.current?.focus(); } }}
                >
                  {QUICK_REACTIONS.map((emoji) => (
                    <button
                      key={emoji}
                      type="button"
                      role="menuitem"
                      aria-label={emoji}
                      className="rounded-row px-1 py-0.5 text-body hover:bg-surface-sunken"
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={() => { setEmojiOpen(false); insertAtCaret(emoji); }}
                    >
                      {emoji}
                    </button>
                  ))}
                </div>
              )}
            </div>
            <button
              type="button"
              aria-label={t('chat.addMention')}
              aria-pressed={picking}
              className={`rounded-row px-2 py-0.5 text-fg-muted hover:bg-surface-sunken @max-[18rem]/composer:px-0.5 ${
                picking ? 'bg-surface-hover' : ''
              }`}
              // 누르는 동안 textarea 가 blur 되면 커서 자리가 사라진다.
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => {
                if (picking) return closeLists();
                // 자동완성이 열려 있었다면 자리를 넘겨받는다 — 두 목록이 겹치면 안 된다.
                setQuery(null);
                setPicking(true);
                setActive(0);
              }}
            >
              @
            </button>
          </div>
          <div className="ml-auto flex shrink-0 items-center gap-2">
            {/* 남은 글자. **끝에서만 선다**(`BODY_COUNT_FROM`) — 넘긴 뒤에는 넘긴 양을 말한다.
                `aria-live` 를 안 붙인 이유: 글자마다 바뀌는 값이라 읽어 주면 입력을 덮는다.
                넘겼다는 사실은 위 `role="alert"` 줄이 전한다. */}
            {outgoing.length >= BODY_COUNT_FROM && (
              <span
                data-testid="body-count"
                className={`text-meta ${tooLong ? 'text-danger' : 'text-fg-subtle'}`}
              >
                {tooLong
                  ? t('composer.send.over', { over: numberText(overBy, locale) })
                  : t('composer.send.remaining', { remaining: numberText(-overBy, locale) })}
              </span>
            )}
            {/* 「전송」│⌄ 는 한 덩어리 split 단추다 — 「나중에 보내기…」가 전송에 딸린 동작임이 보인다(#1431 designer 2). */}
            <div className="flex items-stretch">
              <button
                type="button"
                aria-label={t('chat.send')}
                data-testid="composer-send"
                className={`flex items-center bg-accent py-1 font-medium text-fg-on-strong hover:bg-accent-hover disabled:bg-border disabled:text-fg-subtle ${
                  channelId
                    ? 'rounded-l-full pl-3 pr-2.5 @max-[18rem]/composer:pl-2 @max-[18rem]/composer:pr-1.5'
                    : 'rounded-full px-3 @max-[18rem]/composer:px-2'
                }`}
                // 여기는 blur 를 막지 않는다 — 전송에 성공하면 초안이 비므로 커서를 보존할
                // 이유가 없고, 실패하면 사용자가 다시 textarea 를 눌러 이어 쓴다. 반면 위
                // @·첨부 버튼은 누른 뒤에도 같은 자리에 계속 써야 하므로 막는다.
                onMouseDown={(e) => e.preventDefault()}
                /* **인자 없이 부른다.** `onClick={send}` 로 두면 클릭 이벤트가 `confirmed` 자리에
                   들어가 항상 참이 되어, 다수 호출 확인이 조용히 건너뛰어진다. */
                onClick={() => send()}
                // 상한을 넘긴 채로는 누를 수 없다 — 누를 수 있게 두고 실패를 보여 주는 것보다,
                // 애초에 못 누르게 하고 얼마나 넘겼는지 옆에 세우는 것이 고칠 길을 준다.
                disabled={(!draft.trim() && !pending.length) || tooLong || offline}
              >
                {/* 좁은 칸에서는 글자를 숨기고 화살표만 — 이름은 위 aria-label 이 그대로 지킨다. */}
                <span className="@max-[18rem]/composer:hidden">{t('composer.send.submit')}</span>
                <svg aria-hidden="true" data-testid="composer-send-icon" className="hidden @max-[18rem]/composer:block" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M8 13V3M3.5 7.5L8 3l4.5 4.5" />
                </svg>
              </button>
              {/* 예약은 보내기 옆 ⌄ 메뉴다(입력창 개편 결정 5 — 지금까지는 왼쪽 🕐). 채널이 있어야 건다(#222):
                  `channelId` 가 없는 자리(스레드 답장 등 단독 컴포저)에서 그리면 눌러도 아무 일이 없는 죽은 단추가 된다. */}
              {channelId && (
                <div className="relative flex">
                  <button
                    type="button"
                    aria-label={t('composer.send.options')}
                    aria-haspopup="menu"
                    aria-expanded={sendMenu}
                    data-testid="composer-send-options"
                    className="flex h-full items-center rounded-r-full border-l border-fg-on-strong/30 bg-accent pl-1.5 pr-2.5 text-fg-on-strong @max-[18rem]/composer:pl-1 @max-[18rem]/composer:pr-2 hover:bg-accent-hover disabled:border-surface disabled:bg-border disabled:text-fg-subtle"
                    // 빈 입력이면 전송과 같이 흐리다 — 메뉴의 유일한 항목(나중에 보내기)도 본문이 있어야 한다.
                    disabled={!draft.trim() || offline}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => { setEmojiOpen(false); setSendMenu((v) => !v); }}
                  >
                    {/* 글자 「⌄」는 글꼴의 아래쪽에 앉아 2~3px 내려 보였다(designer n4) — 선 아이콘으로 상자 가운데에 세운다. */}
                    <svg aria-hidden="true" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M3 4.5l3 3 3-3" />
                    </svg>
                  </button>
                  {sendMenu && (
                    <div
                      role="menu"
                      className="absolute bottom-full right-0 z-30 mb-1 min-w-40 rounded-card bg-surface-raised p-1 shadow-float"
                      onKeyDown={(e) => { if (e.key === 'Escape') { e.preventDefault(); setSendMenu(false); ref.current?.focus(); } }}
                    >
                      {/* 본문이 비어 있을 때 막는 것은 전송 단추와 같은 이유다 — 서버가 400 으로 돌려보낼 것을 왕복시키지 않는다. */}
                      <button
                        type="button"
                        role="menuitem"
                        aria-label={t('composer.schedule.later')}
                        className="block w-full rounded-row px-2 py-1 text-left hover:bg-surface-sunken disabled:opacity-40"
                        disabled={!draft.trim()}
                        onMouseDown={(e) => e.preventDefault()}
                        onClick={() => { setSendMenu(false); openScheduleModal(); }}
                      >
                        {t('composer.schedule.later')}…
                      </button>
                    </div>
                  )}
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
      {offline && (
        <p role="status" data-testid="composer-offline-hint" className="mt-1 text-meta text-fg-muted">
          {t('composer.send.offline')}
        </p>
      )}
      {scheduleModalOpen && (
        <div className={reply
          ? 'absolute bottom-full right-0 z-30 mb-2 w-80 max-w-full'
          : 'fixed inset-0 z-50 flex items-start justify-center bg-black/30 pt-20'}>
          <div
            role="dialog"
            aria-label={t(reply ? 'composer.schedule.later' : 'composer.schedule.title')}
            onKeyDown={(e) => { if (reply && e.key === 'Escape') { e.stopPropagation(); setScheduleModalOpen(false); ref.current?.focus(); } }}
            className={`${reply ? 'w-full' : 'w-80'} rounded-card bg-surface-raised p-4 shadow-float`}
          >
            {/* 겹창 제목은 **이름줄단 15px** — 화면 제목단(17px)은 화면 하나를 여는 자리
                (설정·로그인)에만 준다. 16px(`text-base`)이었고 4단 밖이었다. */}
            {reply ? <h3 className="mb-2 font-semibold">{t('composer.schedule.later')}</h3>
              : <h3 className="mb-3 text-name font-medium">{t('composer.schedule.title')}</h3>}
            {reply && (
              <p data-testid="schedule-reply-target" className="mb-2 flex gap-1.5 rounded-row border border-border bg-surface-sunken px-2.5 py-1.5 text-sub [overflow-wrap:anywhere]">
                <span aria-hidden="true" className="shrink-0 font-bold text-state-active">↳</span>
                <span>{reply.title ? t('composer.schedule.replyTo', { title: reply.title }) : t('composer.schedule.replyToThis')}</span>
              </p>
            )}
            <input
              type="datetime-local"
              // 답글 창의 Esc 는 이 창 안에 포커스가 있어야 닿는다.
              autoFocus={!!reply}
              aria-label={t('composer.schedule.timeLabel')}
              className="mb-3 w-full rounded-row border border-border bg-field px-3 py-2"
              value={scheduleDateTime}
              min={scheduleMin}
              onChange={(e) => setScheduleDateTime(e.target.value)}
            />
            {reply && <p className="mb-3 text-sub text-fg-muted">{t('composer.schedule.replyNote')}</p>}
            {scheduleError && (
              <p role="alert" className="mb-3 text-danger">{scheduleError}</p>
            )}
            <div className="flex justify-end gap-2">
              <button
                type="button"
                className="rounded-row px-3 py-1 text-fg-muted hover:bg-surface-sunken"
                onClick={() => setScheduleModalOpen(false)}
              >
                {t('composer.schedule.cancel')}
              </button>
              <button
                type="button"
                className="rounded-row bg-fg px-3 py-1 font-medium text-surface hover:opacity-90 disabled:bg-border"
                onClick={handleSchedule}
                disabled={isScheduling || !scheduleDateTime || (scheduleMin !== '' && scheduleDateTime < scheduleMin)}
              >
                {isScheduling ? t('composer.schedule.submitting') : t('composer.schedule.submit')}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

/** 채널의 예약 목록에서 「이 줄은 스레드 답글」이라는 표지. 제목은 서버 값이 나간 뒤에 더한다. */
function ReplyMark() {
  const t = useT();
  return <span data-testid="scheduled-reply-mark" className="mr-1.5 shrink-0 text-fg-muted"><span aria-hidden="true">↳ </span>{t('composer.schedule.replyMark')}</span>;
}

/**
 * 답글 칸 위의 예약 줄(스레드 6판). 접지 않는다 — 이 스레드의 예약은 대개 한두 개라 펼치는 한 번이 군더더기다.
 * 많으면 줄 안에서 굴린다. 실패한 예약은 색만이 아니라 점선 테두리와 낱말로 말한다.
 */
function ScheduledReplies({ pending, failed, error, onCancel }: {
  pending: ScheduledMessageView[]; failed: ScheduledMessageView[]; error: string | null; onCancel: (id: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  return (
    <div data-testid="scheduled-replies" className="mb-1.5 max-h-32 overflow-y-auto px-1 text-sub text-fg-muted">
      {error && <p role="alert" className="text-danger">{error}</p>}
      {pending.length > 0 && <p className="font-semibold text-fg">{t('composer.schedule.replies', { count: pending.length })}</p>}
      {pending.map((m) => (
        <div key={m.id} className="flex items-center gap-2">
          <span className="min-w-0 truncate" title={m.body}>「{m.body}」</span>
          <span className="shrink-0">· {t('composer.schedule.replyAt', { time: scheduleTimeText(m.sendAt, locale) })}</span>
          <button type="button" className="ml-auto shrink-0 rounded-row px-1 text-link hover:underline" onClick={() => onCancel(m.id)}>
            {t('composer.schedule.cancelReply')}
          </button>
        </div>
      ))}
      {failed.map((m) => (
        <div key={m.id} className="mt-1 flex items-center gap-2 rounded-row border border-dashed border-danger px-2 py-0.5">
          <span className="min-w-0 truncate" title={m.body}>「{m.body}」</span>
          <span className="shrink-0 font-semibold text-danger">{t('composer.schedule.notSent', { reason: scheduleFailText(m.failedReason, t) })}</span>
        </div>
      ))}
    </div>
  );
}
