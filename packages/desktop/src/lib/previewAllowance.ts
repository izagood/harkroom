/**
 * 미리보기 iframe 의 첫 로드를 Tauri 내비게이션 훅에 **한 번** 허용해 둔다(#1069 A′, 소유자 결정 1c3401f3).
 *
 * wry 는 하위 프레임의 이동까지 앱의 외부 링크 훅(`src-tauri/src/external_link.rs`)으로 보낸다. 그대로 두면
 * iframe 의 `https://<서버>/preview/<토큰>` 이 "앱 밖"으로 판정돼 **토큰 URL 이 시스템 브라우저로 나가고 패널은
 * 빈다.** 그래서 src 를 넣기 **전에** 그 URL 하나를 Rust 쪽 `allow_preview_once` 에 쥐여 준다(90초, 한 번).
 *
 * Tauri 밖(웹·vitest)에는 그 훅도 없으므로 아무것도 하지 않는다. Tauri 안에서 실패하면 **던진다** — 호출부는
 * src 를 넣지 않아야 한다(넣으면 훅이 그 URL 을 브라우저로 넘긴다).
 */
interface TauriInternals { invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> }

export async function allowPreviewOnce(url: string): Promise<void> {
  const invoke = (globalThis as unknown as { __TAURI_INTERNALS__?: TauriInternals }).__TAURI_INTERNALS__?.invoke;
  if (typeof invoke !== 'function') return;
  await invoke('allow_preview_once', { url });
}

/**
 * 허용 칸을 **한 줄로** 쓰게 하는 통행증(V2 security A, 12-03).
 *
 * Rust `PreviewAllowance` 는 앱 전역에 칸이 **하나**다 — 새로 쥐면 앞의 것을 버린다. 글 안 뷰어 여럿과 옆 패널
 * `ArtifactPreview` 가 한꺼번에 allow 를 부르면 뒤의 것이 앞의 칸을 덮고, 앞 프레임의 첫 이동은 `is_stale_preview`
 * 로 막혀 빈 칸이 된다. 칸 구조를 넓히지 않고(그것은 security 가 다시 봐야 한다) **앞단에서** allow → src → 첫
 * `load` 까지를 한 번에 하나만 지나게 한다.
 *
 * - `passPreview(url)` 은 줄에 선다. 차례가 오면 `allowPreviewOnce(url)` 을 부르고 `allowed` 를 푼다.
 * - 호출부는 `allowed` 뒤에 src 를 넣고, 그 iframe 의 **첫 `load`** 에서 `release()` 를 부른다. 프레임이 내려가거나
 *   다시 불러오면 그때도 `release()` 한다(여러 번 불러도 된다).
 * - `load` 가 오지 않아도 {@link PREVIEW_PASS_HOLD_MS} 뒤에는 저절로 풀린다 — 한 프레임이 줄 전체를 막지 않게.
 * - 차례가 오기 전에 `release()` 하면 줄에서 빠지고 allow 를 부르지 않는다(`allowed` 는 `PreviewPassCancelled` 로 진다).
 * - allow 가 실패하면 곧바로 풀고 `allowed` 가 그 오류로 진다 — 호출부는 src 를 넣지 않는다.
 */
export const PREVIEW_PASS_HOLD_MS = 8_000;

export class PreviewPassCancelled extends Error {
  constructor() { super('preview pass released before its turn'); }
}

export interface PreviewPass {
  allowed: Promise<void>;
  release: () => void;
}

type Waiter = { start: () => void; cancel: () => void };
let holding = false;
const line: Waiter[] = [];

function next(): void {
  holding = false;
  const w = line.shift();
  if (w) { holding = true; w.start(); }
}

export function passPreview(url: string): PreviewPass {
  let state: 'waiting' | 'holding' | 'done' = 'waiting';
  let timer: ReturnType<typeof setTimeout> | null = null;
  let resolve!: () => void;
  let reject!: (e: unknown) => void;
  const allowed = new Promise<void>((res, rej) => { resolve = res; reject = rej; });
  // 부르는 쪽이 받지 않아도 처리되지 않은 거부로 남지 않게.
  allowed.catch(() => {});

  const finish = () => {
    if (state !== 'holding') return;
    state = 'done';
    if (timer) clearTimeout(timer);
    next();
  };
  const waiter: Waiter = {
    start: () => {
      state = 'holding';
      timer = setTimeout(finish, PREVIEW_PASS_HOLD_MS);
      allowPreviewOnce(url).then(resolve, (e: unknown) => { reject(e); finish(); });
    },
    cancel: () => { state = 'done'; reject(new PreviewPassCancelled()); },
  };
  const release = () => {
    if (state === 'waiting') {
      const at = line.indexOf(waiter);
      if (at >= 0) line.splice(at, 1);
      waiter.cancel();
      return;
    }
    finish();
  };

  if (holding) line.push(waiter);
  else { holding = true; waiter.start(); }
  return { allowed, release };
}

/** 시험용 — 줄 상태. */
export function previewPassState(): { holding: boolean; waiting: number } {
  return { holding, waiting: line.length };
}

/** 시험용 — 줄을 비운다. */
export function resetPreviewPasses(): void {
  holding = false;
  line.length = 0;
}
