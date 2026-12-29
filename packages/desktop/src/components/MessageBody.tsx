import { Fragment, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useT } from '../i18n/useT';
import type { Translate } from '../i18n';
import { useActiveStore } from '../state/communities';
import { selectAccountNames } from '../lib/accountNames';
import { NO_TEAMS } from '../state/appStore';
import { splitMentions } from '../lib/mention';
import { splitLinks, type LinkTarget, type BodyPart } from '../lib/link';
import { planRefRoots } from '../lib/planRef';
import { PlanRefChip } from './PlanRefChip';
import { MessageRefCard, MessageRefChip, RefHostContext, singleMessageLinkId, withAttachmentUuids } from './RefChips';
import { extractPreviewUrls, mentionTargetKey, renderMentions } from '@harkroom/shared';
import { splitCode } from '../lib/code';
import { parseBlocks, type Align, type Block, type Emphasis, type Inline } from '../lib/markdown';
import { getExternalOpener } from '../lib/openExternal';
import { copyText } from '../lib/clipboard';
import { copyWithChipHrefs } from '../lib/chipCopy';
import { accountOpen } from '../lib/accountOpen';
import { getController } from '../state/controller';
import { LinkPreview } from './LinkPreview';
import { MentionCard, type MentionCardTarget } from './MentionCard';
import type { SectionId } from './settings/sections';
import { useWindowView } from '../state/windowView';

/**
 * 본문을 그리면서 멘션만 강조한다. 존재하는 handle 만 칠한다 — 오타를 멘션처럼 보여 주면
 * 사용자는 알림이 갔다고 착각한다.
 *
 * 그 위에 링크 인식을 얹는다(#214). 링크가 되는 것은 `classifyLink` 가 허용한 것뿐이고,
 * 나머지 스킴은 막히는 것이 아니라 **애초에 누를 것이 생기지 않는다**.
 *
 * 그 앞에 코드가 온다(#216). 코드가 먼저 나뉘므로 코드 안의 URL 과 @handle 은 링크도
 * 멘션도 되지 않는다 — 별도 예외 처리가 아니라 순서에서 따라오는 결과다.
 *
 * 코드와 멘션 사이에 마크다운 구조가 들어간다(#216). 제목·목록·인용·강조는 `lib/markdown`
 * 이 **구조체**로 읽어 오고 여기서는 그것을 엘리먼트로만 바꾼다 — 이 파일에
 * `dangerouslySetInnerHTML` 이 없는 것이 계약이다. 마크다운이 코드 뒤·멘션 앞에 오는
 * 덕분에 "코드 블록 안의 `**` 는 굵어지지 않고, 굵은 글씨 안의 `@handle` 은 멘션으로
 * 남는다" 가 예외 처리 없이 따라온다.
 *
 * 길다고 접지 않는다. 접기는 한때 있었지만(#217) 실제로는 거의 모든 메시지가 문턱을
 * 넘어 늘 "Show more" 가 달렸고, 읽으려면 매번 눌러야 했다 — 스크롤 한 번으로 끝날 일에
 * 클릭을 더한 셈이라 걷어냈다. 본문은 언제나 통째로 보인다.
 */

/**
 * 코드 블록 하나. **복사 버튼이 붙는 자리다**(#724).
 *
 * 여기까지 오는 것은 여러 줄 명령이다. 버튼이 없으면 남은 길은 드래그로 긁는 것뿐이고,
 * 세 줄짜리 `kubectl` 을 마우스로 정확히 집는 일은 매번 실패한다 — 위아래 줄을 물거나
 * 마지막 개행을 빠뜨린다. 그래서 이 버튼은 **꾸밈이 아니라 유일하게 정확한 복사 수단**이다.
 *
 * ## 버튼은 늘 보인다
 *
 * `MessageItem` 의 툴바처럼 hover 로 숨기지 않는다. 툴바는 "이 메시지에 무언가 할 수
 * 있다"는 것을 이미 아는 사람이 찾아가는 것이지만, 이 버튼은 **있는 줄 몰라서 드래그하고
 * 있던 사람**을 위한 것이다. 숨기면 고친 것이 없다.
 *
 * ## 헤더는 언어가 없어도 그린다
 *
 * 전에는 `lang` 이 있을 때만 헤더가 있었다. 버튼이 그 줄에 살아야 하므로 이제 늘 그린다 —
 * 버튼을 `<pre>` 위에 겹쳐 띄우는 길도 있었지만, 그 자리는 **가로 스크롤하는 내용 위**라서
 * 긴 명령의 첫 줄을 가린다. 언어가 없으면 왼쪽이 비고 버튼만 오른쪽에 선다.
 *
 * ## 복사한 것은 화면이 아니라 원문이다
 *
 * `block.code` 는 파서가 펜스에서 떼어 온 그대로다(`lib/markdown`). 렌더된 노드에서
 * 글자를 긁으면 줄바꿈·여백이 브라우저 판정에 따라 달라지므로, 붙여넣은 명령이 실행되지
 * 않는 일이 생긴다.
 */
function CodeBlock({ code, lang }: { code: string; lang: string | null }) {
  const t = useT();
  const preRef = useRef<HTMLPreElement>(null);
  const [copied, setCopied] = useState(false);
  // 되돌리는 타이머는 반드시 걷어 낸다. 메시지 목록은 스크롤하며 계속 마운트/언마운트
  // 되므로, 남겨 두면 사라진 컴포넌트에 `setState` 하는 경고가 목록을 스크롤할 때마다 뜬다.
  useEffect(() => {
    if (!copied) return;
    const id = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(id);
  }, [copied]);

  const copy = async () => {
    const outcome = await copyText(code, preRef.current);
    if (outcome === 'copied') {
      setCopied(true);
      return;
    }
    // 실패는 눈에 보이게 남긴다(`lib/clipboard` 머리말). 코드는 이미 화면에 그려져 있고
    // `copyText` 가 선택까지 해 두었으므로, 실패 문구가 할 말은 **다음에 할 일**이다.
    useActiveStore.getState().pushNotice(
      outcome === 'selected' ? t('message.code.copyFailedSelected') : t('message.code.copyFailedManual'),
    );
  };

  return (
    // 코드는 접히지 않는다 — 줄바꿈된 명령줄은 그대로 복사해도 실행되지 않는다.
    // 대신 가로로 스크롤한다.
    <div className="my-2 overflow-hidden rounded-row border border-border last:mb-0">
      <div className="flex items-center gap-2 border-b border-border bg-surface-sunken px-2 py-0.5">
        {/* 언어는 **표시만** 한다. 문법 강조기를 들이면 의존성과 공격 표면이 같이 커진다. */}
        {lang && (
          <span data-testid="code-lang" className="font-mono text-[0.75em] text-fg-subtle">
            {lang}
          </span>
        )}
        <button
          type="button"
          data-testid="code-copy"
          onClick={() => void copy()}
          // `aria-label` 을 따로 두는 이유: 글자는 눌린 뒤 `복사됨` 으로 바뀌는데, 그것만
          // 읽히면 스크린리더 사용자에게는 버튼 이름이 상태에 따라 달라지는 셈이 된다.
          aria-label={t('message.code.copy')}
          className="ml-auto rounded-sm px-1 py-0.5 text-[0.75em] text-fg-subtle hover:bg-surface-raised hover:text-fg"
        >
          {copied ? t('message.code.copied') : t('message.code.copy')}
        </button>
      </div>
      <pre
        ref={preRef}
        data-testid="code-block"
        data-lang={lang ?? ''}
        className="overflow-x-auto bg-surface px-2 py-1 font-mono text-[0.9em] text-fg"
      >
        <code>{code}</code>
      </pre>
    </div>
  );
}

/**
 * 링크를 누르면 어디로 가는가. `harkroom://` 는 OS 를 거치지 않고 앱 안에서 이동한다 —
 * harkroom 를 모르는 OS 로 보내면 아무 일도 일어나지 않는다.
 *
 * 여는 데 실패하면 반드시 사람에게 보인다. 조용히 삼키면 사람은 앱이 멈춘 것으로 본다.
 * (`openMessage` 는 자기 실패를 스스로 알린다 — 사유마다 다음에 할 일이 다르기 때문이다.)
 */
async function followLink(target: LinkTarget, t: Translate, openMessage: (messageId: string) => Promise<void>): Promise<void> {
  if (target.kind === 'message') {
    // 누른 창이 간다(`WindowView.openMessage`) — 새 창의 링크가 메인을 옮기지 않는다.
    await openMessage(target.messageId);
    return;
  }
  try {
    await getExternalOpener().open(target.href);
  } catch {
    useActiveStore.getState().pushNotice(
      t('chat.openLinkFailed', { href: target.href }),
    );
  }
}

/**
 * 본문 링크 하나. **눌린 것이 보여야 한다**(스레드 ae5505cc) — 앱 안 링크(`harkroom://message`)는
 * 대상 조회·채널 열기·스레드 조회를 거쳐 1초 넘게 걸릴 수 있는데, 그 사이 화면에 아무 변화가
 * 없어 사람은 눌린 줄 모르고 다시 눌렀다. 그래서 두 가지를 보인다:
 *  - 누르는 순간(`active:`) 바탕을 깐다 — 마우스를 떼기 전부터 "잡혔다"가 보인다.
 *  - 이동이 끝날 때까지 `aria-busy` 와 흐린 글자·진행 커서를 둔다. 그 사이 다시 눌러도
 *    한 번만 간다 — 같은 조회를 두 번 띄우면 늦게 끝난 쪽이 강조를 덮는다.
 * 바깥 링크는 OS 로 넘기는 순간 끝나므로 진행 표시는 앱 안 링크에만 실질적으로 보인다.
 */
function BodyLink({ label, href, target, t, chip = true }: { label: string; href: string; target: LinkTarget; t: Translate; chip?: boolean }) {
  const [busy, setBusy] = useState(false);
  const view = useWindowView();
  const busyRef = useRef(false);
  const alive = useRef(true);
  useEffect(() => () => { alive.current = false; }, []);
  const activate = () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    void followLink(target, t, view.openMessage).finally(() => {
      busyRef.current = false;
      // 이동하면서 이 줄이 화면에서 내려갔을 수 있다 — 내려간 컴포넌트에는 쓰지 않는다.
      if (alive.current) setBusy(false);
    });
  };
  const plain = (
    <a
      // href 를 두는 이유: 마우스를 올리면 어디로 가는지 보이고 키보드로도 잡힌다.
      // 실제 이동은 우리가 한다 — 웹뷰가 스스로 따라가면 앱이 그 페이지로 바뀐다.
      href={href}
      rel="noreferrer noopener"
      data-testid="body-link"
      data-link-kind={target.kind}
      aria-busy={busy || undefined}
      className={`rounded-sm text-link underline underline-offset-2 hover:decoration-2 active:bg-surface-hover ${busy ? 'cursor-progress bg-surface-hover opacity-70' : ''}`}
      onClick={(e) => {
        e.preventDefault();
        activate();
      }}
    >
      {label}
    </a>
  );
  // 앱 안 글 링크는 칩으로 그린다(P2). 옛 서버(404)면 칩이 `plain` 을 그대로 돌려준다. 가는 곳은 같다.
  if (target.kind === 'message' && chip) {
    return <MessageRefChip messageId={target.messageId} href={href} fallback={plain} onActivate={activate} busy={busy} />;
  }
  return plain;
}

/** 글 아래 카드 — 누르면 칩과 같은 곳(원문)으로 간다. 이동은 `followLink` 하나로. */
function RefCardLink({ messageId, t }: { messageId: string; t: Translate }) {
  const view = useWindowView();
  const busy = useRef(false);
  return (
    <MessageRefCard
      messageId={messageId}
      onActivate={() => {
        if (busy.current) return;
        busy.current = true;
        void followLink({ kind: 'message', messageId }, t, view.openMessage).finally(() => { busy.current = false; });
      }}
    />
  );
}

/**
 * 멘션을 눌렀을 때 갈 곳(#279). 두 신호를 **옵셔널**로 두는 이유와 그 위험을 함께 적는다:
 * 이 컴포넌트는 채널 문서 패널처럼 이동이 없는 자리에서도 쓰이고, 단위 테스트가 본문만
 * 띄우기도 한다. 대신 옵셔널이 **조용히 죽은 버튼을 만드는 것**은 막는다 — 신호가 없으면
 * 버튼을 아예 그리지 않는다(아래 `openable`). 배선이 끊긴 채로 눌러도 아무 일이 없는
 * 컨트롤을 남기는 것이 옵셔널의 진짜 위험이고, 실제로 이 브랜치의 초판이 그랬다:
 * `Workspace` 가 `ChannelPane` 에 두 신호를 넘기지 않아 앱에서 모든 멘션이 죽은 버튼이었다.
 * 그 배선은 `test/mentionClick.test.tsx` 가 `Workspace` 를 통째로 띄워 지킨다.
 */
interface MentionOpeners {
  onOpenProfile?: (accountId: string) => void;
  onOpenSettings?: (section?: SectionId, targetId?: string) => void;
}

export function MessageBody({
  body,
  messageId,
  createdAt,
  refIds,
  onOpenProfile,
  onOpenSettings,
}: {
  body: string;
  messageId: string;
  /** 이 글의 시각 — 링크 칩의 「↑ 위 글」은 링크한 글이 이보다 앞일 때만 붙는다. 모르면 붙이지 않는다. */
  createdAt?: string;
  /**
   * 본문이 이름으로 **지칭만 한** 계정 id 들(`meta.mentionRefs`). 서버가 알림을 만들면서
   * 함께 적어 준 값이고, 화면은 그것을 **다시 판정하지 않는다** — `mentionChainCapped` 와
   * 같은 규율이다(`MessageItem` 의 같은 자리 주석). 본문 글자로 다시 가르면 서버가 실제로
   * 부른 곳과 화면이 부른 것처럼 그리는 곳이 갈라진다.
   */
  refIds?: readonly string[];
} & MentionOpeners) {
  const t = useT();
  // 이름 쪽만 구독한다 — 상태·아바타 이벤트에 행마다 다시 그려지지 않도록(`lib/accountNames`).
  const accounts = useActiveStore(selectAccountNames);
  const groups = useActiveStore((s) => s.groups);
  // 목록을 못 받은 서버에서는 빈 목록이 사실이다 — 판단의 근거는 `Composer` 의 같은
  // 자리 주석과 하나다(그 서버는 `@팀` 을 펼치지 않으므로 칠할 이름이 없다).
  const teams = useActiveStore((s) => s.teams) ?? NO_TEAMS;
  const me = useActiveStore((s) => s.me);
  const myHandle = me?.handle?.toLowerCase() ?? null;
  // `accountOpen` 은 순수 함수라 스토어를 모른다 — 지금 보고 있는 사람을 값으로 준다.
  const viewer = useMemo(() => ({ id: me?.id ?? null, isAdmin: me?.isAdmin === true }), [me?.id, me?.isAdmin]);
  // 코드 → 마크다운 구조 순서로 읽는다(#216). 이 순서가 곧 규칙이다 — `lib/markdown` 참고.
  const blocks = useMemo(() => parseBlocks(splitCode(body)), [body]);
  const handles = useMemo(() => Object.values(accounts).map((a) => a.handle), [accounts]);
  /**
   * 토큰 → **지금의** 이름. 계정은 id 가 그대로 키이고, 집합·팀은 `group:<id>`·`team:<id>` 다
   * (#845, `shared` 의 `mentionTargetKey`). 한 지도에 셋을 담는 이유: `renderMentions` 는
   * 토큰에서 잡은 글자로 한 번만 조회하므로, 종류마다 지도를 두면 그 함수가 종류를 알아야 한다.
   *
   * 집합·팀을 빼면 이 파일 머리의 경계가 그대로 깨진다 — 본문에 `<@team:uuid>` 라는 뜻 없는
   * 글자가 그려지고, 읽는 사람은 그 발화가 누구를 불렀는지 모른다.
   */
  const accountsMap = useMemo(() => {
    const map = new Map<string, string>();
    for (const a of Object.values(accounts)) {
      map.set(a.id, a.handle);
    }
    for (const g of groups) map.set(mentionTargetKey('group', g.id), g.handle);
    for (const t of teams) map.set(mentionTargetKey('team', t.id), t.name);
    return map;
  }, [accounts, groups, teams]);
  /**
   * `splitMentions` 이 "여럿을 부르는 이름" 으로 칠할 목록 — 집합과 팀(#172)을 함께 준다.
   *
   * 팀을 빼면 이 파일 머리의 경계가 깨진다: *"강조되지 않은 것이 몰래 알림을 보낸다"*.
   * 서버는 `@release` 를 팀으로 펼쳐 다섯을 깨우는데(`services/messages.ts`) 화면은
   * 평범한 글자로 그리고, 그러면 읽는 사람은 그 발화가 아무도 부르지 않았다고 읽는다.
   */
  const groupHandles = useMemo(
    () => [...groups.map((g) => g.handle), ...teams.map((t) => t.name)],
    [groups, teams],
  );
  // 미리보기 대상 URL(#215). **서버와 같은 함수**를 쓴다 — 각자 정규식을 두면 서버가
  // 저장한 키와 여기서 조회하는 키가 갈라져 카드가 영원히 404 다(초판이 그랬다: 여기는
  // 후행 문장부호를 떼지 않아 `…/b.` 로 조회했다).
  const urls = useMemo(() => extractPreviewUrls(body), [body]);
  /**
   * 지칭된 handle 들. id 로 받아 **여기서** handle 로 바꾼다 — 서버가 handle 이 아니라 id 를
   * 싣는 이유가 이것이다(그 사이 이름이 바뀌어도 본문의 칩과 같은 값으로 맞춰진다).
   */
  const refHandles = useMemo(() => {
    const out = new Set<string>();
    for (const id of refIds ?? []) {
      const handle = accountsMap.get(id);
      if (handle) out.add(handle.toLowerCase());
    }
    return out;
  }, [refIds, accountsMap]);
  /**
   * 이름 → 여럿을 부르는 대상(팀·집합). 호버 카드(`MentionCard`)가 누구를 부르는지 보여
   * 주려면 칩의 글자에서 id 를 되찾아야 한다. 팀 이름과 집합 handle 은 같은 네임스페이스라
   * (`AgentTeamRow.name` 주석) 한 지도에 담아도 겹치지 않는다.
   */
  const multiByHandle = useMemo(() => {
    const map = new Map<string, MentionCardTarget>();
    for (const g of groups) map.set(g.handle.toLowerCase(), { kind: 'group', group: g });
    for (const tm of teams) map.set(tm.name.toLowerCase(), { kind: 'team', team: tm });
    return map;
  }, [groups, teams]);
  // handle → 계정. 멘션마다 `Object.values(...).find` 를 돌면 본문 하나에 계정 수 × 멘션 수다.
  const byHandle = useMemo(
    () => new Map(Object.values(accounts).map((a) => [a.handle.toLowerCase(), a])),
    [accounts],
  );

  /**
   * 누를 수 있는 링크. 맨 URL(#214)과 `[글자](주소)`(#216)가 **같은 여기 하나**를 지난다 —
   * 이동 경로가 신뢰 경계라서(외부 셸로 나가는 자리다) 두 벌로 두면 한쪽만 고쳐진다.
   */
  const planRoots = useMemo(() => planRefRoots(body), [body]);
  const anchor = (label: string, href: string, target: LinkTarget, key: string) => (
    <BodyLink key={key} label={label} href={href} target={target} t={t} chip={label === href} />
  );

  /** 코드가 아닌 구간만 멘션·링크 조각으로 나눠 그린다. */
  const renderPart = (p: BodyPart, key: string) => {
    if (p.kind === 'text') return <span key={key}>{withAttachmentUuids(p.text)}</span>;
    if (p.kind === 'link') return anchor(p.text, p.text, p.target, key);
    if (p.kind === 'planRef') return planRoots.has(p.ref.rootId) ? <PlanRefChip key={key} planRef={p.ref} copyText={p.text} /> : <span key={key}>{p.text}</span>;
    const isGroup = (p as { isGroup?: boolean }).isGroup === true;
    // 지칭은 **자기 멘션보다 먼저 본다.** 나를 지칭했을 뿐인 이름에 주의색을 칠하면 내
    // 차례가 아닌데 내 차례처럼 보인다 — 이 변경이 없애려는 바로 그 거짓말이다.
    const isRef = !isGroup && refHandles.has(p.handle);
    const isSelf = !isRef && p.handle === myHandle;
    const account = byHandle.get(p.handle);

    // 어디로 가는가(#279). `null` 이면 누를 것이 없다.
    //
    // 계정이 없는 멘션(`@channel`)과 집합(#230)은 **갈 곳이 없다.** 디렉터리는 계정의 표라서
    // 집합의 행이 없고, 없는 계정으로 열면 아무 행도 강조되지 않는다. 강조되지 않는
    // 오타(`@없는이름`)가 애초에 여기 오지 않는 것과 같은 이유다: 누를 수 있게 만들면
    // "여기에 뭔가 있다" 는 거짓을 말하게 된다.
    //
    // 에이전트를 어디로 보낼지(admin·소유자면 설정, 그 외는 프로필)와 접근 가능한 이름은
    // **`lib/accountOpen` 한 곳**에서 나온다. 여기 인라인으로 있던 것을 옮긴 이유는 그
    // 파일 머리에 적었다 — 이름줄·아바타(`MessageItem`)가 같은 곳으로 가야 해서, 그대로
    // 두면 같은 조건문이 두 벌이 된다.
    const open = isGroup ? null : accountOpen(account, viewer, { onOpenProfile, onOpenSettings }, t);
    const target = open?.run ?? null;
    const accessibleName = open?.label;

    /**
     * **멘션 칩은 배경과 굵기로 구별한다 — 색이 아니다**(#488 B2).
     *
     * 문서: *"본문에 여러 번 나오는 것은 색이 아니라 옅은 배경으로 구별한다."*
     * 남을 부른 멘션까지 강조색을 쓰면 한 화면에 강조가 열 개씩 서고, 그러면 정작
     * **나를 막는 말**에 색을 칠해도 눈에 띄지 않는다(규칙 04).
     *
     * 나를 부른 것은 그대로 주의색을 받는다 — 그것은 실제로 내 차례를 만든다.
     * 집합은 다른 색(teal)으로 구분한다.
     */
    const className = `rounded-sm px-0.5 font-medium ${
      isGroup
        ? 'bg-teal-50 text-teal-700'
        : isRef
          // **지칭에는 배경이 없다.** 옅은 배경이 곧 "부른 이름"이라는 표시이므로, 부르지
          // 않은 이름에 그것을 칠하면 화면이 없던 호출을 있다고 말한다(design.md §4).
          // 이름인 것은 여전히 보여야 하니 굵기는 남기고, 눌러서 프로필로 가는 것도 그대로다.
          ? 'text-fg'
          : isSelf
            ? 'bg-warning-surface-strong text-warning'
            : 'bg-surface-sunken text-fg'
    }`;
    // 표시는 한 곳에서 나온다 — 누를 수 있는 것과 없는 것을 따로 그리면 색·배지가 갈라진다.
    const shared = {
      'data-testid': `mention-${p.handle}`,
      'data-self': String(isSelf),
      'data-group': String(isGroup),
      // 부른 것인가. 회귀선은 색이 아니라 이 값을 본다 — 색은 디자인이 바꾸는 것이고
      // "불렀는가"는 바뀌면 안 되는 사실이다.
      'data-call': String(!isRef),
      className,
    };

    // 갈 곳이 없으면 **버튼이 아니다.** 눌러도 아무 일이 없는 컨트롤은 없는 것보다 나쁘다.
    if (!target) {
      const multi = isGroup ? multiByHandle.get(p.handle) : undefined;
      // 팀·집합은 누를 곳이 없지만 **누구를 부르는지**는 있다 — 올리면 명단을 보여 준다.
      if (multi) {
        return (
          <MentionCard key={key} target={multi}>
            <span {...shared}>{p.text}</span>
          </MentionCard>
        );
      }
      return <span key={key} {...shared}>{p.text}</span>;
    }

    return (
      <button
        key={key}
        type="button"
        {...shared}
        className={`${className} cursor-pointer`}
        aria-label={accessibleName}
        onClick={target}
      >
        {p.text}
      </button>
    );
  };

  /**
   * 강조를 겉에 씌운다. `<strong>`·`<em>`·`<s>` 는 **의미가 있는 태그**다 — 굵기만 필요하면
   * `font-bold` 로 끝나지만 그러면 스크린리더에 아무것도 전달되지 않는다. 세 축이 독립이라
   * 중첩(`**굵고 _기울고_**`)이 그대로 태그 중첩으로 나온다.
   */
  const withEmphasis = (node: ReactNode, e: Partial<Emphasis>, key: string): ReactNode => {
    let out = node;
    // 글자를 옅게 + 줄 1.5px(#1428 designer f1) — 한글은 줄이 ㅗ·ㅜ 가로획과 겹쳐 1px 이면 보통 글처럼 읽힌다. 입력창·모바일과 같은 값.
    if (e.strike) out = <s data-testid="md-strike" className="text-fg-muted decoration-[1.5px]">{out}</s>;
    if (e.em) out = <em data-testid="md-em">{out}</em>;
    if (e.strong) out = <strong className="font-semibold" data-testid="md-strong">{out}</strong>;
    return <Fragment key={key}>{out}</Fragment>;
  };

  /** 인라인 코드. 코드 블록과 같은 배경을 쓴다 — "이건 그대로 복사할 것" 이라는 같은 신호다. */
  const codeSpan = (code: string, key: string, struck = false) => (
    <code
      key={key}
      data-testid="inline-code"
      className={`rounded-sm bg-surface-sunken px-1 py-0.5 font-mono text-[0.9em] ${struck ? '' : 'text-fg'}`}
    >
      {code}
    </code>
  );

  /**
   * 인용 안의 글자. 토큰만 지금 handle 로 바꾸고 그 밖은 손대지 않는다.
   *
   * `accountsMap` 이 비었으면 그대로 둔다 — `splitMentions` 이 같은 조건에서 같은 선택을
   * 한다(#271). 여기만 다르게 굴면, 계정을 아직 못 받은 화면에서 인용은 `@알 수 없음`,
   * 인용 밖은 `<@id>` 로 갈라진다.
   */
  const quotedText = (text: string): string =>
    accountsMap.size > 0 ? renderMentions(text, accountsMap) : text;

  /**
   * 마크다운이 읽은 조각 하나. **글자 조각만** 멘션·링크 인식을 한 번 더 지난다 —
   * 코드와 `[글자](주소)` 는 이미 확정된 것이라 다시 나누면 안 된다.
   */
  const renderInline = (span: Inline, key: string, quoted = false): ReactNode => {
    if (span.kind === 'code') return withEmphasis(codeSpan(span.code, `${key}-c`, span.strike), span, key);
    if (span.kind === 'link') {
      return withEmphasis(anchor(span.text, span.href, span.target, `${key}-a`), span, key);
    }
    // 인용 안에서는 멘션을 칠하지 않는다(#592). 서버가 인용 줄의 `@handle` 을 부르지
    // 않으므로, 여기서 칠하면 화면이 "불렀다" 고 거짓말을 한다 — 이 파일이 코드 구간에서
    // 이미 피하고 있는 그 거짓말이다. 링크는 인용 안에서도 링크다(부르는 것이 아니다).
    //
    // 다만 `<@id>` 토큰은 **읽어 준다**(#271). 인용이 끄는 것은 "부르는 것" 하나이고,
    // 토큰 해석까지 같이 끄면 옮겨 적은 말 자체가 깨진다 — 정본이 `<@id>` 이므로 앞
    // 메시지 본문을 그대로 인용하면 날 uuid 가 화면에 드러난다(에이전트가 저장된 본문을
    // 옮겨 적을 때 실제로 그렇게 된다). 읽되 칠하지 않는 것이 인용의 규칙이다.
    const parts = quoted
      ? splitLinks([{ kind: 'text', text: quotedText(span.text) }])
      : splitLinks(splitMentions(span.text, handles, groupHandles, accountsMap));
    return withEmphasis(parts.map((p, j) => renderPart(p, `${key}-${j}`)), span, key);
  };

  const renderSpans = (spans: Inline[], key: string, quoted = false) =>
    spans.map((s, i) => renderInline(s, `${key}-${i}`, quoted));

  /**
   * 블록 하나. 간격을 `space-y` 가 아니라 블록마다의 `mb-*`/`last:mb-0` 으로 주는 이유:
   * 제목은 **위쪽** 간격이 더 필요하고(다음 절이 시작한다는 신호다) 컨테이너 하나의
   * 균일 간격으로는 그 차이를 낼 수 없다.
   */
  const renderBlock = (block: Block, key: string): ReactNode => {
    switch (block.kind) {
      case 'heading': {
        // 실제 `<h1>` 을 쓰지 않는다. 메시지는 대화 목록 **안**에 있어서 문서 개요의
        // 자리를 주장하면 안 되고, 한 채널에 `<h1>` 이 스무 개 서면 개요가 거짓이 된다.
        // 대신 `role=heading` + `aria-level` 로 **상대적** 깊이만 말한다.
        const size = block.level <= 1 ? 'text-[1.15em]' : block.level === 2 ? 'text-[1.05em]' : 'text-[1em]';
        return (
          <div
            key={key}
            role="heading"
            aria-level={Math.min(6, block.level + 2)}
            data-testid="md-heading"
            data-level={block.level}
            className={`mt-3 mb-1 font-semibold text-fg first:mt-0 ${size}`}
          >
            {renderSpans(block.spans, key)}
          </div>
        );
      }
      case 'quote':
        return (
          <blockquote
            key={key}
            data-testid="md-quote"
            className="mb-2 border-l-2 border-border pl-2 text-fg-muted last:mb-0"
          >
            {renderSpans(block.spans, key, true)}
          </blockquote>
        );
      case 'rule':
        return <hr key={key} data-testid="md-rule" className="my-2.5 border-border" />;
      case 'list': {
        const Tag = block.ordered ? 'ol' : 'ul';
        return (
          <Tag
            key={key}
            data-testid="md-list"
            data-ordered={String(block.ordered)}
            // `list-outside` + 왼쪽 여백: 감긴 둘째 줄이 글머리표 아래로 흘러들지 않는다.
            start={block.ordered ? block.start : undefined}
            className={`mb-2 ml-5 list-outside last:mb-0 ${block.ordered ? 'list-decimal' : 'list-disc'}`}
          >
            {block.items.map((item, i) => (
              <li key={i} data-testid="md-list-item" className="my-0.5">
                {renderSpans(item.spans, `${key}-${i}`)}
                {item.children.map((c, j) => renderBlock(c, `${key}-${i}-${j}`))}
              </li>
            ))}
          </Tag>
        );
      }
      case 'table': {
        // 정렬은 구분줄이 말한 것만 따른다. `null` 은 왼쪽이다 — 칸 내용을 보고 숫자면
        // 오른쪽으로 미루는 추측을 하지 않는다(`lib/markdown` 의 `Align` 참고).
        const cell = (a: Align) =>
          a === 'center' ? 'text-center' : a === 'right' ? 'text-right' : 'text-left';
        return (
          // 넓은 표는 **가로로 스크롤한다.** 대화 폭에 맞추려고 열을 접으면 같은 열이
          // 행마다 다른 자리에 서고, 그때 표는 표가 아니게 된다. 코드 블록과 같은 선택이다.
          <div key={key} className="my-2 overflow-x-auto last:mb-0">
            <table
              data-testid="md-table"
              data-cols={String(block.align.length)}
              className="min-w-full border-collapse text-[0.95em]"
            >
              <thead>
                <tr>
                  {block.head.map((c, ci) => (
                    <th
                      key={ci}
                      // `scope` 를 두는 이유: 스크린리더가 각 칸을 읽을 때 어느 열인지
                      // 함께 말해 준다. 굵게만 칠하면 그 연결이 전달되지 않는다.
                      scope="col"
                      className={`border border-border bg-surface-sunken px-2 py-1 font-semibold whitespace-normal ${cell(block.align[ci] ?? null)}`}
                    >
                      {renderSpans(c, `${key}-h-${ci}`)}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {block.rows.map((row, ri) => (
                  <tr key={ri} data-testid="md-table-row">
                    {row.map((c, ci) => (
                      <td
                        key={ci}
                        // 칸 안에서는 `pre-wrap` 을 끈다. 칸은 이미 앞뒤 여백을 떼고 왔고,
                        // 여기서 여백을 그대로 지키면 표 폭이 글자 수가 아니라 사람이 칸을
                        // 맞추려고 넣은 공백으로 결정된다.
                        className={`border border-border px-2 py-1 align-top whitespace-normal ${cell(block.align[ci] ?? null)}`}
                      >
                        {renderSpans(c, `${key}-${ri}-${ci}`)}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
      }
      case 'code':
        return <CodeBlock key={key} code={block.code} lang={block.lang} />;
      default:
        return (
          <p key={key} data-testid="md-paragraph" className="mb-2 last:mb-0">
            {renderSpans(block.spans, key)}
          </p>
        );
    }
  };

  const bodyContent = (
    // `whitespace-pre-wrap` 은 여기 그대로 둔다 — 문단 안의 한 줄바꿈은 마크다운에서는
    // 사라지는 것이 표준이지만, 채팅에서 줄을 나눠 쓴 사람은 **그렇게 보이기를 기대한다.**
    // 문법을 따르느라 사람이 쓴 줄바꿈을 지우면 렌더링이 내용을 바꾼 것이 된다.
    <div className="whitespace-pre-wrap break-words" data-testid="message-body" onCopy={copyWithChipHrefs}>
      {blocks.map((b, i) => renderBlock(b, String(i)))}
    </div>
  );

  const linkPreviews = urls.map((url) => <LinkPreview key={url} url={url} />);
  // 글 링크가 정확히 한 글이면 글 아래 카드(B, 시안 규칙 6). 🔒·🗑·⛓ 이면 카드가 스스로 그리지 않는다.
  const cardId = useMemo(() => singleMessageLinkId(body), [body]);
  const host = useMemo(() => ({ createdAt: createdAt ?? null }), [createdAt]);

  return (
    <RefHostContext.Provider value={host}>
      {bodyContent}
      {cardId && cardId !== messageId.toLowerCase() && <RefCardLink messageId={cardId} t={t} />}
      {linkPreviews}
    </RefHostContext.Provider>
  );
}
