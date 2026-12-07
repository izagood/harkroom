#!/usr/bin/env bash
# check-migration-risk.py 픽스처 시험 — fail_* 는 걸려야 하고 pass_* 는 통과해야 한다.
# fail_* 는 파일 첫 줄들의 「기대: R…」 에 적은 규칙이 모두 나와야 한다.
set -euo pipefail
cd "$(dirname "$0")"
bad=0
for f in migration-risk-fixtures/*.sql; do
  set +e
  # CI 의 ::error 꼴 대신 「FAIL 파일:줄 R? …」 꼴로 받아 규칙 이름을 본다.
  out=$(GITHUB_ACTIONS= python3 check-migration-risk.py "$f" 2>&1)
  rc=$?
  set -e
  case "$(basename "$f")" in
    fail_*)
      if [ "$rc" != 1 ]; then echo "FAIL $f: 걸려야 하는데 rc=$rc"; bad=1; continue; fi
      for r in $(grep -m1 '기대:' "$f" | grep -oE 'R[0-9]' | sort -u); do
        if ! grep -q " $r " <<<"$out"; then echo "FAIL $f: $r 이 안 나왔다"; echo "$out"; bad=1; fi
      done
      ;;
    pass_*)
      if [ "$rc" != 0 ]; then echo "FAIL $f: 통과해야 하는데 rc=$rc"; echo "$out"; bad=1; fi
      ;;
  esac
done
[ "$bad" = 0 ] && echo "migration-risk 픽스처 시험 통과"
exit "$bad"
