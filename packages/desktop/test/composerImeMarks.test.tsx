import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { EditorView } from '@codemirror/view';
import { ComposerEditor } from '../src/components/ComposerEditor';

/*
  조합(한글 입력기) 중에도 숨긴 기호·옅은 표시가 글을 따라 움직인다.

  옛 판은 조합 중 갱신에서 장식을 그대로 두었다 — 옛 글의 자리에 남은 숨김이 그 앞에 친 글자 수만큼 어긋나
  엉뚱한 글자를 숨기고(「프로젝트」→「프젝트」), `[`·`]` 같은 기호가 드러났다. 한글은 쉬지 않고 조합 중이라
  다시 짜기가 오지 않아 그 상태가 남았고, 화면과 글이 어긋난 채 입력기가 DOM 을 고치면서 글자가 빠지거나
  음절이 두 번 들어갔다.

  jsdom 에는 입력기가 없으므로 CodeMirror 의 조합 표시(`inputState.composing`)를 직접 세워 그 갈래를 탄다.
*/

const viewOf = (): EditorView => EditorView.findFromDOM(document.querySelector('.cm-content') as HTMLElement)!;
const setComposing = (view: EditorView, on: boolean) => {
  (view as unknown as { inputState: { composing: number } }).inputState.composing = on ? 1 : -1;
};
const shown = () => [...document.querySelectorAll('.cm-line')].map((l) => l.textContent).join('\n');

/** 조합 중에 `at` 이 가리키는 자리(매번 다시 찾는다)에 음절을 하나씩 넣는다 — 2벌식이 음절마다 바꿔 넣는 것과 같다. */
const composeAt = (view: EditorView, at: () => number, syllables: string[]) => {
  setComposing(view, true);
  for (const s of syllables) view.dispatch({ changes: { from: at(), insert: s } });
};

afterEach(() => cleanup());

describe('조합 중에도 기호 숨김이 글을 따라간다', () => {
  it('링크 앞에 한글을 치는 동안 숨김이 엉뚱한 글자로 옮겨 가지 않는다', () => {
    render(<ComposerEditor value={'열어\n[링크 시연] 재시험'} onChange={() => {}} />);
    const view = viewOf();
    view.dispatch({ selection: { anchor: view.state.doc.length } });
    expect(shown()).toBe('열어\n링크 시연 재시험');

    composeAt(view, () => view.state.doc.toString().indexOf('['), ['AB ', '문', '서', '를']);

    expect(view.state.doc.toString()).toBe('열어\nAB 문서를[링크 시연] 재시험');
    // 옛 판: 「열어\nB 문서를링크 시연] 재시험」 — A·`[` 가 숨고 `]` 가 드러났다.
    expect(shown()).toBe('열어\nAB 문서를링크 시연 재시험');
  });

  it('목록 줄 앞에 한글을 쳐도 옅은 목록 기호는 `- ` 에 남는다', () => {
    render(<ComposerEditor value={'알아서\n- 브라우저로 열어'} onChange={() => {}} />);
    const view = viewOf();
    view.dispatch({ selection: { anchor: view.state.doc.length } });

    composeAt(view, () => view.state.doc.toString().indexOf('\n'), [' 에', '이', '전', '트']);

    expect(view.state.doc.toString()).toBe('알아서 에이전트\n- 브라우저로 열어');
    expect([...document.querySelectorAll('.cm-md-mark')].map((el) => el.textContent)).toEqual(['-']);
  });

  it('굵게 앞에 한글을 쳐도 숨긴 `**` 가 글자를 먹지 않는다', () => {
    render(<ComposerEditor value={'끝 **굵게** 뒤'} onChange={() => {}} />);
    const view = viewOf();
    view.dispatch({ selection: { anchor: view.state.doc.length } });

    composeAt(view, () => 0, ['케', '스']);

    expect(shown()).toBe('스케끝 굵게 뒤');
  });

  it('조합이 끝난 첫 갱신에서 다시 짠다 — 조합 중 미룬 숨김·보임 판정이 남지 않는다', () => {
    render(<ComposerEditor value={'앞 뒤'} onChange={() => {}} />);
    const view = viewOf();
    view.dispatch({ selection: { anchor: view.state.doc.length } });

    // 조합 중 `**가**` 를 이뤄도 그동안은 다시 짜지 않는다(입력기 둘레 DOM 을 건드리지 않는다).
    setComposing(view, true);
    view.dispatch({ changes: { from: 0, insert: '**가** ' } });
    expect(shown()).toBe('**가** 앞 뒤');

    // 조합이 끝난 뒤의 첫 갱신(글·커서 변화가 없어도)에서 커서 밖 기호가 숨는다.
    setComposing(view, false);
    view.dispatch({});
    expect(shown()).toBe('가 앞 뒤');
  });
});
