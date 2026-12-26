/** 견줄 칸 수의 상한. 넘으면 가운데 달라진 덩어리를 통째로 새 줄로 본다 — 화면이 멈추는 것보다 넓게 짚는 편이 낫다. */
const MAX_CELLS = 1_000_000;

/** `after` 에 새로 들어온 줄 번호(0부터)와 `before` 에서 빠진 줄 수. 가장 긴 공통 줄로 견준다. */
export function addedLines(before: string, after: string): { added: Set<number>; removed: number } {
  const a = before.split('\n');
  const b = after.split('\n');
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head += 1;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail += 1;
  const x = a.slice(head, a.length - tail);
  const y = b.slice(head, b.length - tail);
  const added = new Set(y.map((_, i) => head + i));
  if (x.length * y.length > MAX_CELLS) return { added, removed: x.length };
  const len = Array.from({ length: x.length + 1 }, () => new Uint32Array(y.length + 1));
  for (let i = x.length - 1; i >= 0; i -= 1) {
    for (let j = y.length - 1; j >= 0; j -= 1) {
      len[i]![j] = x[i] === y[j] ? len[i + 1]![j + 1]! + 1 : Math.max(len[i + 1]![j]!, len[i]![j + 1]!);
    }
  }
  let i = 0;
  let j = 0;
  while (i < x.length && j < y.length) {
    if (x[i] === y[j]) { added.delete(head + j); i += 1; j += 1; }
    else if (len[i + 1]![j]! >= len[i]![j + 1]!) i += 1;
    else j += 1;
  }
  return { added, removed: x.length - len[0]![0]! };
}
