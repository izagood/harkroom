/**
 * **굴리기가 멈춘 뒤 화면 쪽과 웹 쪽 스크롤 위치를 다시 맞춘다.**
 *
 * macOS 웹뷰는 스크롤 위치를 둘 들고 있다. 화면 쪽(UI 프로세스)이 그리고, 웹 쪽(`scrollTop`)이 호버와 클릭을
 * 판정한다. 사람이 굴리는 도중에 앱이 `scrollTop` 을 쓰면 「여기로 옮겨라」와 「사람이 여기까지 굴렸다」가
 * 엇갈려 서로 상대 값을 받아들이고 끝난다. 다시 맞추는 절차가 없어서, 보이는 줄과 눌리는 줄이 다른 채로 남는다.
 *
 * 굴리는 중의 쓰기(읽던 자리 유지·바닥 따라가기)는 막지 않는다. 겹쳤다는 것만 적어 두고, 멈춘 직후 웹 쪽 값을
 * 1px 옮겨 화면 쪽이 그 값을 새로 받게 한다. 같은 값을 다시 쓰면 바뀐 것이 없어 전해지지 않는다. 옮긴 1px 은
 * 되돌리지 않는다(바닥만 예외) — 곧바로 되쓰면 두 쓰기가 한 번에 전해져 「바뀐 것 없음」이 될 수 있다.
 *
 * 멈출 때마다 두 위치의 차이도 남긴다(`scrollSyncProbe.ts`). 그 읽기가 없거나 실패해도 맞추기는 그대로 돈다.
 */
import { nativeScrollProbe, type ScrollProbe } from './scrollSyncProbe';

/** `scrollTop` 을 쓰는 곳. 진단 기록에는 이 이름만 남는다(Rust `scroll_sync.rs` 의 `Writer` 와 같은 값). */
export type ScrollWriter = 'restoreAnchor' | 'scrollToBottom' | 'virtualizer' | 'holdTopRow';
/** 스크롤 칸(Rust `Pane` 과 같은 값). */
export type ScrollPane = 'channel' | 'thread';

/** 마지막 손짓 뒤 이만큼 조용하면 멈춘 것으로 본다. 쓰기와 손짓이 이보다 가까우면 겹친 것으로 본다. */
export const SCROLL_IDLE_MS = 150;
/** 화면 쪽 값을 읽느라 맞추기를 미루는 상한. 넘으면 기다리지 않고 맞춘다. */
export const PROBE_WAIT_MS = 100;
/** 바닥으로 되돌리기까지 두는 틈. 앞의 1px 이 화면 쪽에 전해진 뒤여야 한다. */
const END_RETURN_MS = 250;
/** 두 위치가 이만큼 다르면 어긋난 것이다. 그 아래는 배율과 소수점 버림에서 나온다. */
const MISMATCH_PX = 2;
/** 맞춘 뒤 화면 쪽이 새 값을 받을 때까지 두고 다시 읽는다. */
const AFTER_MS = 120;

interface Watch {
  note(writer: ScrollWriter): void;
  /** 맞추기가 쓴 뒤 두 프레임 안이고 자리가 아직 그대로인가. 그사이 사람이 옮긴 것은 가리지 않는다. */
  nudging(): boolean;
}
const watches = new WeakMap<Element, Watch>();

/** 앱이 이 상자의 스크롤 위치를 **방금 썼다.** 지켜보지 않는 상자면 아무것도 하지 않는다. */
export function noteScrollWrite(el: Element | null, writer: ScrollWriter): void {
  if (el) watches.get(el)?.note(writer);
}

/** 지금 오는 스크롤 이벤트가 맞추기의 1px 때문인가. 「사람이 위로 올렸다」로 읽지 않으려고 묻는다. */
export function isResyncing(el: Element): boolean {
  return watches.get(el)?.nudging() ?? false;
}

/** 상자를 지켜본다. 돌려준 함수로 뗀다. */
export function watchScrollResync(el: HTMLElement, pane: ScrollPane, probe: ScrollProbe | null = nativeScrollProbe(el)): () => void {
  const view = el.ownerDocument.defaultView ?? window;
  let userAt = -Infinity;
  let writeAt = -Infinity;
  /** 우리가 마지막으로 만든 위치. 이 값의 스크롤 이벤트는 사람이 낸 것이 아니다. */
  let ownTop: number | null = null;
  let lastWriter: ScrollWriter | null = null;
  let dirty = false;
  let scrolled = false;
  /**
   * 마지막 쓰기가 바닥 따라가기였고 그 뒤로 사람이 위로 굴리지 않았는가. 그러면 맞출 자리는 바닥이다 — 엇갈린
   * 웹 쪽 값은 새 글만큼 위라, 거기에 맞추면 바닥을 보던 화면이 위로 튄다.
   */
  let followEnd = false;
  /** 이번 굴리기에 아래로 굴린 손짓이 있었는가. */
  let wheeledDown = false;
  let lastTop = el.scrollTop;
  let nudgeOpen = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let closed = false;
  /** 손짓·쓰기마다 오른다. 기다리는 동안 바뀌었으면 그 결과는 낡은 것이다. */
  let epoch = 0;

  const arm = () => {
    if (timer !== null) clearTimeout(timer);
    timer = setTimeout(() => { timer = null; void settle(); }, SCROLL_IDLE_MS);
  };

  const onUser = (e?: Event) => {
    const deltaY = (e as WheelEvent | undefined)?.deltaY ?? 0;
    if (deltaY < 0) followEnd = false;
    if (deltaY > 0) wheeledDown = true;
    const now = performance.now();
    userAt = now;
    epoch += 1;
    scrolled = true;
    // 쓰기가 먼저이고 손짓이 바로 뒤여도 엇갈린다.
    if (now - writeAt < SCROLL_IDLE_MS) dirty = true;
    arm();
  };
  const atOwn = () => ownTop !== null && Math.abs(el.scrollTop - ownTop) < 1;
  const onScroll = () => {
    const up = el.scrollTop < lastTop;
    lastTop = el.scrollTop;
    if (atOwn()) return;
    // 스크롤 막대·키보드로 올렸다. 아래로 굴리던 중에 줄어든 것은 엇갈린 값이라 사람의 뜻이 아니다.
    if (up && !wheeledDown) followEnd = false;
    // `wheel` 없이 움직이는 길(스크롤 막대·키보드)도 사람의 굴리기다.
    onUser();
  };

  const watch: Watch = {
    nudging: () => nudgeOpen && atOwn(),
    note(writer) {
      const now = performance.now();
      writeAt = now;
      epoch += 1;
      ownTop = el.scrollTop;
      lastTop = ownTop;
      lastWriter = writer;
      followEnd = writer === 'scrollToBottom';
      // 아직 멈춤을 처리하지 않았으면(`scrolled`) 시각과 상관없이 겹친 것이다 — 화면 코드가 오래 바쁘면 굴리기와
      // 쓰기 사이가 `SCROLL_IDLE_MS` 를 넘고, 그사이 화면 쪽은 계속 굴러간다.
      if (scrolled || now - userAt < SCROLL_IDLE_MS) dirty = true;
      if (dirty) arm();
    },
  };

  /** 화면 쪽 위치. 못 읽거나 늦으면 null — 맞추기를 붙잡지 않는다. */
  const readUi = async (): Promise<number | null> => {
    if (!probe) return null;
    let late: ReturnType<typeof setTimeout> | undefined;
    try {
      return await Promise.race([
        probe.read(el),
        new Promise<null>((r) => { late = setTimeout(() => r(null), PROBE_WAIT_MS); }),
      ]);
    } catch {
      return null;
    } finally {
      clearTimeout(late);
    }
  };

  const settle = async () => {
    if (closed || !scrolled) return;
    const at = epoch;
    const web = el.scrollTop;
    const ui = await readUi();
    // 읽는 사이 다시 굴리거나 썼다 — 그쪽이 세운 타이머가 이어받는다(`dirty` 는 그대로 남는다).
    if (closed || epoch !== at) return;
    // 겹침을 놓쳤어도 화면 쪽 값이 실제로 다르면 맞춘다(읽을 수 있는 앱에서만).
    const wrote = dirty || (ui !== null && Math.abs(ui - web) >= MISMATCH_PX);
    const writer = lastWriter;
    const toEnd = followEnd;
    dirty = false;
    scrolled = false;
    wheeledDown = false;
    lastWriter = null;
    followEnd = false;
    if (!wrote) {
      if (ui !== null) probe?.log({ pane, writer, resynced: false, webBefore: web, uiBefore: ui, webAfter: null, uiAfter: null });
      return;
    }
    await nudge(web, at, toEnd);
    if (!probe || ui === null) return;
    await new Promise((r) => setTimeout(r, AFTER_MS));
    const still = !closed && epoch === at;
    const webAfter = el.scrollTop;
    const uiAfter = still ? await readUi() : null;
    const valid = still && epoch === at && uiAfter !== null;
    probe.log({ pane, writer, resynced: true, webBefore: web, uiBefore: ui, webAfter: valid ? webAfter : null, uiAfter: valid ? uiAfter : null });
  };

  /** 다음 스크롤 이벤트까지(두 프레임) 맞추기로 표시하고 쓴다. */
  const writeOwn = (to: number) => new Promise<void>((done) => {
    nudgeOpen = true;
    el.scrollTop = to;
    ownTop = el.scrollTop;
    writeAt = performance.now();
    view.requestAnimationFrame(() => view.requestAnimationFrame(() => { nudgeOpen = false; done(); }));
  });

  const nudge = async (web: number, at: number, toEnd: boolean) => {
    const atEnd = web >= el.scrollHeight - el.clientHeight - 1;
    if (toEnd && !atEnd) {
      // 이 이벤트는 가리지 않는다 — 화면이 「바닥에 있다」를 다시 읽어 바닥 추종을 이어 가야 한다.
      el.scrollTop = el.scrollHeight;
      ownTop = el.scrollTop;
      writeAt = performance.now();
      return;
    }
    // **위로** 옮긴다. `scrollTop` 은 소수점을 버린 값이라, 배율이 100% 아래면 +1 이 원래 자리와 같은 점으로
    // 잘려 쓰지 않은 것이 된다(배율 90% 실측: +1 은 34/45 남음, −1 은 0/22). 맨 위에서만 아래로 간다.
    await writeOwn(web > 0 ? web - 1 : 2);
    if (!atEnd) return;
    // 바닥은 1px 도 남기지 않는다. 그사이 사람이나 앱이 움직였으면 그 자리가 맞다.
    await new Promise((r) => setTimeout(r, END_RETURN_MS));
    if (!closed && epoch === at) await writeOwn(web);
  };

  el.addEventListener('wheel', onUser, { passive: true });
  el.addEventListener('scroll', onScroll, { passive: true });
  watches.set(el, watch);
  return () => {
    closed = true;
    if (timer !== null) clearTimeout(timer);
    el.removeEventListener('wheel', onUser);
    el.removeEventListener('scroll', onScroll);
    if (watches.get(el) === watch) watches.delete(el);
  };
}
