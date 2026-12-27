#!/usr/bin/env python3
"""`cargo check --message-format=json` 출력들을 읽어 크레이트별 오류·경고 수를 센다.

Windows 이식(W0)의 측정 도구다. 이식 전에는 오류가 많은 것이 정상이므로 이 스크립트는
**측정이 깨졌을 때만** 실패한다(JSON 이 없음 · cargo 가 오류 없이 비정상 종료). 다만
`--strict` 에 적은 크레이트는 오류가 하나라도 있으면 실패한다 — 이식을 마친 크레이트가
다시 깨지지 않게 하는 회귀선이다.

쓰는 법:
  cargo-check-tally.py [--strict a,b] <이름>=<json 파일>:<cargo 종료 코드> ...

결과는 표준 출력(로그)과 `$GITHUB_STEP_SUMMARY`(있으면)에 같은 Markdown 으로 쓴다.
"""

from __future__ import annotations

import collections
import json
import os
import re
import sys

TOP_SHAPES = 15
# 로그에 펼칠 rendered 오류 수(크레이트마다). 표만으로 못 보는 자리를 찾을 때 쓴다.
RENDER_LIMIT = 300


def shape(message: str) -> str:
    """오류 문구에서 이름·경로·타입처럼 자리마다 다른 부분을 지워 「꼴」만 남긴다."""
    s = re.sub(r"`[^`]*`", "`_`", message)
    s = re.sub(r"\d+", "N", s)
    return s.strip()


def own_package(package_id: str, name: str) -> bool:
    """`package_id` 가 이 크레이트의 것인가 — 경로 의존(proto 등)의 오류를 두 번 세지 않는다."""
    return re.search(rf"(^|[/ #]){re.escape(name)}([# @]|$)", package_id) is not None


def tally(path: str, name: str) -> dict:
    errors = 0
    warnings = 0
    codes: collections.Counter[str] = collections.Counter()
    shapes: collections.Counter[str] = collections.Counter()
    files: collections.Counter[str] = collections.Counter()
    rendered: list[str] = []
    seen = 0
    # `--all-targets` 는 lib 과 lib test 를 따로 컴파일해 같은 오류를 두 번 낸다 — 자리·문구로 한 번만 센다.
    dedup: set[tuple] = set()
    with open(path, encoding="utf-8", errors="replace") as fh:
        for line in fh:
            line = line.strip()
            if not line.startswith("{"):
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            seen += 1
            if obj.get("reason") != "compiler-message":
                continue
            if not own_package(obj.get("package_id", ""), name):
                continue
            msg = obj.get("message") or {}
            level = msg.get("level")
            if level == "warning":
                warnings += 1
                continue
            if level != "error":
                continue
            text = msg.get("message", "")
            # 「aborting due to N previous errors」 같은 요약 줄은 세지 않는다.
            if text.startswith("aborting due to") or text.startswith("could not compile"):
                continue
            primary = next((sp for sp in msg.get("spans") or [] if sp.get("is_primary")), {})
            key = (text, primary.get("file_name"), primary.get("line_start"), primary.get("column_start"))
            if key in dedup:
                continue
            dedup.add(key)
            errors += 1
            if len(rendered) < RENDER_LIMIT:
                rendered.append(msg.get("rendered") or text)
            code = (msg.get("code") or {}).get("code") or "-"
            codes[code] += 1
            shapes[f"{code} {shape(text)}"] += 1
            if primary:
                files[primary.get("file_name", "?")] += 1
    return {
        "errors": errors,
        "warnings": warnings,
        "codes": codes,
        "shapes": shapes,
        "files": files,
        "json_lines": seen,
        "rendered": rendered,
    }


def main(argv: list[str]) -> int:
    # Windows 러너의 파이썬은 표준 출력이 cp1252 라 한글을 못 쓴다.
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8")
        except AttributeError:
            pass
    strict: set[str] = set()
    if len(argv) >= 2 and argv[0] == "--strict":
        strict = {x for x in argv[1].split(",") if x}
        argv = argv[2:]
    if not argv:
        print("사용: cargo-check-tally.py [--strict a,b] 이름=파일:종료코드 ...", file=sys.stderr)
        return 2

    rows = []
    all_shapes: collections.Counter[str] = collections.Counter()
    broken: list[str] = []
    for arg in argv:
        name, rest = arg.split("=", 1)
        path, _, rc = rest.rpartition(":")
        r = tally(path, name)
        r["name"] = name
        r["rc"] = int(rc)
        rows.append(r)
        all_shapes.update(r["shapes"])
        if r["json_lines"] == 0:
            broken.append(f"{name}: cargo JSON 출력이 없다(의존 받기·빌드 스크립트 단계에서 멈췄을 수 있다)")
        elif r["rc"] != 0 and r["errors"] == 0:
            broken.append(f"{name}: cargo 가 {r['rc']} 로 끝났는데 컴파일 오류가 0 이다(빌드 스크립트 실패 등)")

    in_actions = bool(os.environ.get("GITHUB_ACTIONS"))
    for r in rows:
        if not r["rendered"]:
            continue
        print(f"::group::{r['name']} 오류 {r['errors']}개 (앞 {len(r['rendered'])}개)" if in_actions
              else f"--- {r['name']} 오류 {r['errors']}개 ---")
        for item in r["rendered"]:
            print(item.rstrip())
        if in_actions:
            print("::endgroup::")

    out = []
    out.append("## Windows `cargo check` 측정 (x86_64-pc-windows-msvc)\n")
    out.append("| 크레이트 | 오류 | 경고 | 오류 코드 상위 | 오류 많은 파일 상위 |")
    out.append("|---|---:|---:|---|---|")
    for r in rows:
        codes = ", ".join(f"{c}×{n}" for c, n in r["codes"].most_common(5)) or "—"
        files = ", ".join(f"{f}×{n}" for f, n in r["files"].most_common(3)) or "—"
        out.append(f"| {r['name']} | {r['errors']} | {r['warnings']} | {codes} | {files} |")
    total = sum(r["errors"] for r in rows)
    out.append(f"| **합계** | **{total}** | {sum(r['warnings'] for r in rows)} | | |\n")

    out.append(f"### 오류 꼴 상위 {TOP_SHAPES}\n")
    out.append("| 수 | 꼴 (`_`=이름 자리, N=숫자) |")
    out.append("|---:|---|")
    for s, n in all_shapes.most_common(TOP_SHAPES):
        cell = s.replace("|", "\\|")
        out.append(f"| {n} | {cell} |")
    out.append("")
    out.append(
        "의존 크레이트가 먼저 깨지면 그 뒤 크레이트는 컴파일되지 않아 오류가 덜 세진다 — "
        "숫자는 「지금 보이는 것」의 하한이다."
    )

    failed_strict = [r["name"] for r in rows if r["name"] in strict and (r["errors"] or r["rc"])]
    if strict:
        out.append(f"\n엄격 크레이트(오류 0 유지): {', '.join(sorted(strict))}")
    if broken:
        out.append("\n### 측정이 깨졌다\n")
        out.extend(f"- {b}" for b in broken)
    if failed_strict:
        out.append(f"\n### 엄격 크레이트가 깨졌다: {', '.join(failed_strict)}")

    text = "\n".join(out) + "\n"
    print(text)
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as fh:
            fh.write(text)

    return 1 if broken or failed_strict else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
