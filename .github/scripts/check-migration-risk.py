#!/usr/bin/env python3
"""새 마이그레이션 파일이 운영 DB 를 오래 잠글 꼴인지 정적으로 본다(migration-risk).

두 가지로 부른다.
  check-migration-risk.py --base <sha> --head <sha>   base..head 에서 **새로 더한**
      crates/harkroom-server/migrations/*.sql 만 본다(CI). 새 파일이 없으면 통과한다.
  check-migration-risk.py <파일>...                    준 파일을 본다(픽스처 시험·전체 훑기).

걸리면 실패(exit 1)한다. 이 검사는 「사람이 보고 OK 해야 하는 마이그」를 골라내는 문이다 —
걸렸다고 틀린 마이그라는 뜻이 아니다. PR 본문 「데이터 마이그」 칸을 채우고 사람의 OK 를 받아
그 PR·그 head 한 번만 머지한다(머지 래퍼의 CI 실패 카드, docs/agent-merge.md · docs/migrations.md).

규칙(큰 표 = BIG_TABLES. 같은 파일에서 create table 한 표는 비어 있으니 큰 표로 보지 않는다):
  R1 큰 표 DML — update / delete from / insert into … select 가 큰 표를 고친다.
     함수 본문($$…$$) 안의 DML 은 정의일 뿐이라 보지 않는다. 다만 do 블록, 그리고 같은 파일이
     정의하고 바로 부르는 함수(select f(); perform f();)의 DML 은 지금 도는 것으로 본다.
  R2 not valid 없는 FK — 큰 표에 alter table … add [constraint …] foreign key 를 not valid 없이 더한다
     (붙는 표를 잠근 채 통째로 훑는다). create table 의 references 는 not valid 를 쓸 수 없어 따로
     막지 않지만, 큰 표를 가리키는 FK 를 만드는 파일이 R1 에도 걸리면 함께 알린다 — 그 잠금은 tx 끝까지 간다.
  R3 concurrently 없는 인덱스 — 큰 표에 create index 를 concurrently 없이 한다(쓰기를 막는다).
  R4 set not null — 큰 표 칼럼에 set not null 을 한다(ACCESS EXCLUSIVE 로 통째로 훑는다).
  R5 statement-timeout 머리줄 — `-- migrate: statement-timeout=…` 로 실행기 기본 시한을 늘린다.
"""
import os
import re
import subprocess
import sys

MIG_DIR = "crates/harkroom-server/migrations/"

# 운영에서 줄이 많이 쌓이는 표 — 글·반응·스레드 통계·감사·인박스·이벤트 기록류.
# 새로 큰 표가 생기면 여기에 더한다.
BIG_TABLES = {
    "message", "message_reaction", "message_report", "message_pin", "attachment", "link_preview",
    "thread_stat", "thread_participant", "audit_log", "event_outbox",
    "inbox", "inbox_thread_state", "channel_read",
    "agent_memory_revision", "agent_memory_chunk",
    "memory_read_event", "memory_recall_event", "measure_event",
    "work_event", "secret_access_log", "push_job",
}

IDENT = r'(?:"?[a-z_][a-z0-9_]*"?\.)?"?([a-z_][a-z0-9_]*)"?'
TIMEOUT_HEAD = re.compile(r"^\s*--\s*migrate:\s*statement-timeout\s*=", re.I)


def lex(sql):
    """주석을 지우고 문장으로 나눈다. 돌려주는 것: [(시작 줄, 바깥 글, [$$ 본문…])].
    바깥 글에서는 문자열 안을 비우고 $$ 본문은 자리표시 `$$` 로 남긴다."""
    out, i, n, line = [], 0, len(sql), 1
    outer, bodies, start = [], [], None

    def mark():
        nonlocal start
        if start is None:
            start = line

    while i < n:
        c = sql[i]
        if c == "\n":
            line += 1
            outer.append(" ")
            i += 1
        elif sql.startswith("--", i):
            j = sql.find("\n", i)
            i = n if j < 0 else j
        elif sql.startswith("/*", i):
            j = sql.find("*/", i + 2)
            j = n if j < 0 else j + 2
            line += sql.count("\n", i, j)
            i = j
        elif c == "'":
            mark()
            j = i + 1
            while j < n:
                if sql[j] == "'" and sql.startswith("''", j):
                    j += 2
                elif sql[j] == "'":
                    break
                else:
                    j += 1
            line += sql.count("\n", i, j)
            outer.append("''")
            i = j + 1
        elif c == "$" and re.match(r"\$[a-z_]*\$", sql[i:], re.I):
            mark()
            tag = re.match(r"\$[a-z_]*\$", sql[i:], re.I).group(0)
            j = sql.find(tag, i + len(tag))
            j = n if j < 0 else j
            bodies.append(sql[i + len(tag):j])
            line += sql.count("\n", i, j)
            outer.append(" $$ ")
            i = j + len(tag)
        elif c == ";":
            text = " ".join("".join(outer).split())
            if text:
                out.append((start or line, text, bodies))
            outer, bodies, start = [], [], None
            i += 1
        else:
            if not c.isspace():
                mark()
            outer.append(c)
            i += 1
    text = " ".join("".join(outer).split())
    if text:
        out.append((start or line, text, bodies))
    return out


def strip_strings(s):
    return re.sub(r"'(?:[^']|'')*'", "''", s)


def dml_targets(text, big):
    """text 가 고치는 큰 표 이름들(update / delete from / insert into … select).
    insert … select 는 읽는 쪽(from·join)에도 큰 표가 있을 때만 센다 — 작은 표 몇 줄을 큰 표에
    옮겨 적는 것(감사 줄 몇 개 남기기)은 이관이 아니다."""
    t = " ".join(strip_strings(text).lower().split())
    hits = set()
    for m in re.finditer(r"\bupdate\s+(?:only\s+)?" + IDENT, t):
        hits.add(m.group(1))
    for m in re.finditer(r"\bdelete\s+from\s+(?:only\s+)?" + IDENT, t):
        hits.add(m.group(1))
    reads_big = any(big(r) for r in re.findall(r"\b(?:from|join)\s+(?:only\s+)?" + IDENT, t))
    if reads_big:
        for m in re.finditer(r"\binsert\s+into\s+" + IDENT + r"[^;]*?\bselect\b", t):
            hits.add(m.group(1))
    return {h for h in hits if big(h)}


def check_text(sql):
    """[(줄, 규칙, 설명)]."""
    finds = []
    for no, raw in enumerate(sql.splitlines(), 1):
        if TIMEOUT_HEAD.match(raw):
            finds.append((no, "R5", "statement-timeout 머리줄로 실행기 기본 시한을 늘린다 — 오래 도는 마이그다"))
    stmts = lex(sql)
    created = set()
    for _, text, _ in stmts:
        m = re.match(r"create\s+(?:unlogged\s+)?table\s+(?:if\s+not\s+exists\s+)?" + IDENT, text.lower())
        if m:
            created.add(m.group(1))
    big = lambda t: t in BIG_TABLES and t not in created  # noqa: E731

    risky_fns = {}
    for _, text, bodies in stmts:
        m = re.match(r"create\s+(?:or\s+replace\s+)?function\s+" + IDENT, text.lower())
        if m:
            hit = sorted(t for b in bodies for t in dml_targets(b, big))
            if hit:
                risky_fns[m.group(1)] = hit

    dml_lines, fk_big_lines = [], []
    for ln, text, bodies in stmts:
        low = text.lower()
        # R1 — 바깥 글, do 블록, 같은 파일 함수 부르기
        targets = dml_targets(low, big)
        if re.match(r"do\b", low):
            targets |= {t for b in bodies for t in dml_targets(b, big)}
        for fn, hit in risky_fns.items():
            if not low.startswith("create") and re.search(r"\b(?:select|perform)\b[^;]*\b" + fn + r"\s*\(", low):
                finds.append((ln, "R1", f"같은 파일의 함수 {fn}() 를 바로 불러 큰 표({', '.join(hit)})를 고친다"))
                dml_lines.append(ln)
        for t in sorted(targets):
            finds.append((ln, "R1", f"큰 표 {t} 를 고치는 DML"))
            dml_lines.append(ln)
        # R2
        m = re.match(r"alter\s+table\s+(?:if\s+exists\s+)?(?:only\s+)?" + IDENT, low)
        # 새 칼럼에 붙인 FK(add column … references)는 빼고 센다 — 칼럼이 비어(null) 있어 훑어도 볼 값이 없고,
        # 그 잠금은 add column 이 어차피 잠깐 잡는 것과 같다. 있는 값을 확인하는 add constraint / add foreign key 만 본다.
        if m and big(m.group(1)) and "not valid" not in low and re.search(
            r"\badd\s+(?:constraint\s+\S+\s+)?foreign\s+key\b", low
        ):
            finds.append((ln, "R2", f"{m.group(1)} 에 not valid 없이 FK 를 더한다 — 잠근 채 통째로 훑는다"))
        m2 = re.match(r"create\s+(?:unlogged\s+)?table\b", low)
        if m2 and any(big(r) for r in re.findall(r"\breferences\s+" + IDENT, low)):
            fk_big_lines.append(ln)
        # R3
        m = re.match(r"create\s+(?:unique\s+)?index\s+(?!concurrently\b)[^;]*?\bon\s+(?:only\s+)?" + IDENT, low)
        if m and big(m.group(1)):
            finds.append((ln, "R3", f"큰 표 {m.group(1)} 에 concurrently 없이 인덱스를 만든다 — 그동안 쓰기가 막힌다"))
        # R4
        m = re.match(r"alter\s+table\s+(?:if\s+exists\s+)?(?:only\s+)?" + IDENT, low)
        if m and re.search(r"\bset\s+not\s+null\b", low) and big(m.group(1)):
            finds.append((ln, "R4", f"큰 표 {m.group(1)} 에 set not null — ACCESS EXCLUSIVE 로 통째로 훑는다"))
    if dml_lines:
        for ln in fk_big_lines:
            finds.append((ln, "R2", "큰 표를 가리키는 FK 를 만든다 — 같은 파일의 큰 표 DML 이 끝날 때까지 그 표 쓰기가 막힌다"))
    return sorted(set(finds))


GUIDE = """
이 마이그는 사람이 보고 OK 해야 한다(docs/migrations.md):
  1. PR 본문 「데이터 마이그」 칸을 채운다 — 대상 표 · 운영 줄 수 · 같은 크기 DB 에서 잰 실제 시간 ·
     tx 크기(나눠 쓰기) · 잠금 범위(무엇이 얼마나 기다리나) · 진행 시각 · 되돌리기
  2. 사람(저장소 소유자)의 OK 를 받는다 — 이 검사는 스스로 풀리지 않는다. 머지 래퍼의 CI 실패 카드
     「이번 한 번 머지」(그 PR·그 head 만)가 그 OK 다(docs/agent-merge.md).
  가능하면 먼저 고쳐서 이 검사를 통과시킨다 — 큰 이관은 마이그 밖 배치로, FK 는 not valid → validate,
  인덱스는 concurrently(-- migrate: no-transaction), not null 은 check not valid → validate → set not null.
"""


def new_files(base, head):
    out = subprocess.run(
        ["git", "diff", "--name-only", "--diff-filter=A", f"{base}...{head}", "--", MIG_DIR],
        check=True, capture_output=True, text=True,
    ).stdout.split()
    return [f for f in out if f.endswith(".sql")]


def read_at(path, rev):
    if rev is None:
        with open(path, encoding="utf-8") as f:
            return f.read()
    return subprocess.run(["git", "show", f"{rev}:{path}"], check=True, capture_output=True, text=True).stdout


def main(argv):
    rev = None
    if argv[:1] == ["--base"]:
        if len(argv) != 4 or argv[2] != "--head":
            print("usage: check-migration-risk.py --base <sha> --head <sha> | <file>...", file=sys.stderr)
            return 2
        base, rev = argv[1], argv[3]
        files = new_files(base, rev)
        if not files:
            print("migration-risk: 새 마이그레이션 파일 없음 — 통과")
            return 0
    else:
        files = argv
        if not files:
            print("usage: check-migration-risk.py --base <sha> --head <sha> | <file>...", file=sys.stderr)
            return 2
    gh = os.environ.get("GITHUB_ACTIONS") == "true"
    bad = 0
    for f in files:
        finds = check_text(read_at(f, rev))
        if not finds:
            print(f"ok   {f}")
            continue
        bad += 1
        for ln, rule, msg in finds:
            if gh:
                print(f"::error file={f},line={ln}::migration-risk {rule}: {msg}")
            else:
                print(f"FAIL {f}:{ln} {rule} {msg}")
    if bad:
        print(f"\nmigration-risk: 위험 꼴 마이그 {bad}개.{GUIDE}")
        return 1
    print("migration-risk: 통과")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
