import { useEffect, useRef, type ReactNode } from 'react';
import { Overlay } from './Overlay';

/**
 * 되돌릴 수 없는 조작을 한 번 더 묻는 자리.
 *
 * ## 왜 인라인 확인이 아니라 겹창인가
 *
 * 메시지 삭제 확인은 원래 **호버 툴바 안**에서 'Really delete' / 'Keep' 두 버튼이
 * 이모지 버튼들 옆에 끼어드는 방식이었다. 세 가지가 동시에 무너진다:
 *
 * 1. **툴바가 자기 폭을 바꾼다.** 확인 버튼이 들어오면서 아이콘들이 왼쪽으로 밀려,
 *    방금 누른 `⋯` 자리에 다른 것이 와 있다. 커서 아래에서 버튼이 갈리는 배치다.
 * 2. **무엇을 지우는지 화면이 말하지 않는다.** 툴바는 행 우상단에 떠 있어서 본문과
 *    묶여 보이지 않는다 — 목록을 훑다가 두 번째로 누른 사람은 자기가 어느 메시지에
 *    확인을 준 것인지 모른다.
 * 3. **호버로 사라진다.** 툴바 자체가 `opacity-0 group-hover:opacity-100` 이라,
 *    확인을 띄워 놓고 커서가 행 밖으로 나가면 질문이 조용히 없어진다. 되돌릴 수 없는
 *    조작의 확인 단계가 마우스 위치에 달려 있으면 안 된다.
 *
 * 겹창은 셋을 한꺼번에 없앤다: 툴바를 건드리지 않고, 대상을 본문째 보여 주고,
 * 스크림이 다른 조작을 막아 커서를 어디로 옮기든 질문이 남는다.
 *
 * ## 기본 손가락은 '취소' 다
 *
 * 열리자마자 포커스는 **취소**로 간다. 되돌릴 수 없는 쪽에 포커스를 두면, 확인창을
 * 띄운 줄 모르고 Enter 를 친 사람이 그대로 지우게 된다 — 확인 단계를 둔 이유를
 * 확인창이 스스로 무너뜨리는 셈이다. Esc·바깥 클릭도 취소다(`Overlay` 가 맡는다).
 */
export function ConfirmDialog({
  title, detail, detailKind = 'preview', confirmLabel, cancelLabel = 'Cancel', danger = false, solid = false, busy = false, confirmDisabled = false, error = null, onConfirm, onCancel,
  extraLabel, onExtra,
}: {
  /** 무엇을 묻는지. `role="dialog"` 의 접근성 이름으로도 쓰인다. */
  title: string;
  /** 대상을 알아보게 하는 본문. 문자열이면 그대로, 노드면 그대로 그린다. */
  detail?: ReactNode;
  /**
   * `detail` 이 무엇인가. `preview`(기본)는 **대상 미리보기**라 상자 안에 담는다(지울 메시지 본문
   * 같은 것). `note` 는 **무엇을 잃는지 한 줄 설명**이라 상자 없이 글로 둔다 — 설명을 상자에
   * 담으면 입력창처럼 보인다(designer ④c-a). `fit` 은 긴 목록이 든 설명이다 — 창이 넘치면 설명 안에서
   * 줄어들 칸(목록)이 먼저 줄고, 제목과 버튼은 늘 보인다.
   */
  detailKind?: 'preview' | 'note' | 'fit';
  confirmLabel: string;
  cancelLabel?: string;
  /** 되돌릴 수 없는 조작인가. 확인 버튼의 색만 바꾼다 — 배치는 같다. */
  danger?: boolean;
  /** 확인 버튼을 검정으로 — 설정 10판으로 옮긴 화면의 주 버튼 색이다. */
  solid?: boolean;
  /**
   * 확인한 조작이 도는 중인가. 도는 동안은 두 버튼을 막고 Esc·바깥 클릭도 무시한다 —
   * 확인을 연타하면 같은 삭제가 두 번 가고, 도중에 창이 닫히면 실패를 말할 자리가 없다.
   */
  busy?: boolean;
  /** 확인만 잠근다 — 보여 줄 것을 아직 다 읽지 못했을 때. 취소는 된다. */
  confirmDisabled?: boolean;
  /**
   * 확인한 조작이 실패한 까닭. 있으면 **창 안에** 그린다. 창을 닫고 화면 다른 곳에 띄우면
   * 사람은 무엇이 실패했는지를 다시 찾아야 한다 — 그래서 실패하면 창을 닫지 않는 것이
   * 부르는 쪽의 약속이다.
   */
  error?: string | null;
  onConfirm: () => void;
  onCancel: () => void;
  /**
   * 셋째 길(있을 때만). 확인 버튼 **왼쪽**의 주 동작 버튼으로 선다 — 예: 저장 안 한 변경이 있을 때
   * [버리고 나가기] 옆의 [저장하고 나가기]. 확인이 위험 조작(`danger`)일 때 쓴다.
   */
  extraLabel?: string;
  onExtra?: () => void;
}) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => { cancelRef.current?.focus(); }, []);

  return (
    <Overlay label={title} onClose={busy ? noop : onCancel} align="center" className="w-[22rem]">
      {/* 한국어는 낱말 단위로만 접는다(`break-keep`) — 「삭 / 제할까?」처럼 낱말 가운데서 끊기지 않게.
          공백 없는 긴 글(호스트명·경로)은 그래도 상자 안에서 접힌다(`overflow-wrap:anywhere`). */}
      <div className="flex min-h-0 flex-col gap-3 break-keep p-4 [overflow-wrap:anywhere]">
        {/* 겹창 제목은 이름줄단 15px — 화면 제목단(17px)은 화면 하나를 여는 자리에만 준다
            (`Composer` 의 예약 겹창과 같은 규칙). */}
        <p className="text-balance text-name font-medium text-fg">{title}</p>
        {/* 대상 미리보기. 넘치면 잘린다 — 확인창은 메시지를 읽는 자리가 아니라
            "이것 맞나"를 알아보는 자리다. */}
        {detail !== undefined && detailKind === 'preview' && (
          <div className="max-h-24 overflow-hidden rounded-row border border-border bg-surface-sunken px-2 py-1.5 text-fg-muted">
            {detail}
          </div>
        )}
        {detail !== undefined && detailKind === 'note' && <p className="text-fg-muted">{detail}</p>}
        {/* 목록이 가장 작아지고도 넘칠 만큼 낮은 창에서만 설명 전체가 스크롤된다. */}
        {detail !== undefined && detailKind === 'fit' && <div className="flex min-h-0 flex-col overflow-y-auto text-fg-muted">{detail}</div>}
        {error && <p role="alert" data-testid="confirm-error" className="text-danger">{error}</p>}
        <div className="flex justify-end gap-2">
          <button
            ref={cancelRef}
            disabled={busy}
            /* 시험이 버튼을 **글자로 집지 않게** 이름을 준다 — 로케일 기본값이 바뀌면
               글자로 집은 줄이 이유 없이 빨개진다(사전 이관이 세운 규율). */
            data-testid="confirm-cancel"
            className="rounded-row px-3 py-1 text-fg-muted hover:bg-surface-sunken disabled:opacity-50"
            onClick={onCancel}
          >
            {cancelLabel}
          </button>
          {extraLabel && onExtra && (
            <button
              data-testid="confirm-extra"
              disabled={busy}
              /* 확인 버튼이 danger 면 셋째 버튼이 주 동작(주황)이고, 아니면 확인 버튼이 이미 주 동작이라
                 셋째는 보조 모양으로 선다 — 한 창에 주황 주 버튼이 둘 서지 않게. */
              className={danger
                ? 'rounded-row bg-accent px-3 py-1 font-medium text-fg-on-strong hover:bg-accent-hover disabled:opacity-50'
                : 'rounded-row border border-border px-3 py-1 text-fg hover:bg-surface-sunken disabled:opacity-50'}
              onClick={onExtra}
            >
              {extraLabel}
            </button>
          )}
          <button
            data-testid="confirm-ok"
            disabled={busy || confirmDisabled}
            aria-busy={busy || undefined}
            className={`${danger
              ? 'rounded-row border border-danger-border bg-danger-surface px-3 py-1 font-medium text-danger hover:bg-danger-surface-strong'
              : solid ? 'rounded-row border border-fg bg-fg px-3 py-1 font-medium text-surface hover:opacity-90'
                : 'rounded-row bg-accent px-3 py-1 font-medium text-fg-on-strong hover:bg-accent-hover'} disabled:opacity-50`}
            onClick={onConfirm}
          >
            {confirmLabel}
          </button>
        </div>
      </div>
    </Overlay>
  );
}

function noop(): void {}
