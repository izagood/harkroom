#!/usr/bin/env bash
# Rust 서버의 DB 시험(`tests/<이름>.rs`, `HARKROOM_TEST_DATABASE_URL` 이 있을 때만 도는 것)을 **TS 없이** 돈다.
#
#   1. 틀 DB 에 Rust 마이그레이션 실행기(`HARKROOM_RUST_MIGRATE=only`)를 돌린다.
#   2. cargo-nextest 로 시험을 **하나마다 프로세스 하나**로 돌린다. 시험마다 틀에서 새 DB 와 쓰기 역할을 만드는 일은
#      `db-test-runner.sh`(nextest 의 대상 실행기)가 한다 — 같은 파일의 시험끼리도 DB·GRANT·연결 한도·프로세스 전역 상태
#      (`OnceLock` 풀·tokio 런타임)를 나눠 쓰지 않는다. 예전엔 파일 하나에 DB 하나를 주고 `cargo test` 가 그 안의 시험을
#      스레드로 나란히 돌려 이웃 시험끼리 경합했다.
#   3. DB 가 없어 건너뛴 것을 통과로 읽지 않는다 — 실행기가 건너뛴 표지를 실패로 바꾸고, 고른 시험이 0개면 nextest 가 실패한다.
#
# 시험 목록·GRANT 표는 `db-test-grants.sh`, 시험별 env 는 `.config/nextest.toml` 에 있다.
# 쓰는 env: `PGADMIN_URL`(슈퍼유저 접속, `postgres://u:p@host:port/postgres` 꼴) · `SERVER_BIN`(harkroom-server 바이너리) ·
# `NEXTEST_ARGS`(선택, `cargo nextest run` 에 더 넘길 것 — 예: `--test-threads 4`). 인자로 시험 파일 이름을 주면 그것만 돈다.
set -euo pipefail

: "${PGADMIN_URL:?PGADMIN_URL 이 없다}"
: "${SERVER_BIN:?SERVER_BIN 이 없다}"
here="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=db-test-grants.sh
. "$here/scripts/db-test-grants.sh"
TEMPLATE=harkroom_tpl
base="${PGADMIN_URL%/*}"
admin() { psql "$PGADMIN_URL" -v ON_ERROR_STOP=1 -qAt -c "$1"; }

# 새 DB 시험 파일을 만들고 위 목록에 안 넣으면 CI 는 그 시험을 조용히 건너뛴 채 초록이 된다 — 여기서 막는다.
# (주석이 아닌 줄에서 `HARKROOM_TEST_DATABASE_URL` 을 읽는 `tests/*.rs` 는 TESTS 나 NOT_LISTED 에 있어야 한다.)
# `grep -q` 를 쓰지 않는다 — 먼저 끝나면 앞 grep 이 SIGPIPE 로 죽고, pipefail 이 그것을 「없다」로 읽는다.
reads_test_db() { grep -v '^[[:space:]]*//' "$1" | grep 'HARKROOM_TEST_DATABASE_URL' >/dev/null; }
crates="$(dirname "$here")"
unlisted=()
for f in "$here"/tests/*.rs; do
  n="$(basename "$f" .rs)"
  reads_test_db "$f" || continue
  case " ${TESTS[*]} ${NOT_LISTED[*]} " in *" $n "*) ;; *) unlisted+=("$n") ;; esac
done
if [ "${#unlisted[@]}" -gt 0 ]; then
  echo "::error::DB 시험인데 scripts/db-test-grants.sh 의 TESTS 에 없다: ${unlisted[*]}"
  exit 1
fi
# 위 목록이 못 보는 자리(이 crate 의 `src`·`tests/` 아래 폴더, 다른 crate 전부)에 DB 시험이 생겨도 같은 까닭으로 막는다. 아래에서 따로 도는
# `harkroom-bus/tests/publish.rs` 만 뺀다.
elsewhere=()
while IFS= read -r f; do
  case "$f" in "$here"/tests/*/*) ;; "$here"/tests/*.rs | */harkroom-bus/tests/publish.rs) continue ;; esac
  if reads_test_db "$f"; then elsewhere+=("${f#"$crates"/}"); fi
done < <(find "$crates" -name target -prune -o -name '*.rs' -print)
if [ "${#elsewhere[@]}" -gt 0 ]; then
  echo "::error::이 스크립트가 돌지 않는 자리에 DB 시험이 있다(여기서 돌게 더하라): ${elsewhere[*]}"
  exit 1
fi

all=1
if [ "$#" -gt 0 ]; then TESTS=("$@"); all=0; fi

# 1. 틀 DB — Rust 마이그레이션 실행기로 한 번만 만든다.
admin "drop database if exists $TEMPLATE"
admin "create database $TEMPLATE"
HARKROOM_RUST_MIGRATE=only DATABASE_MIGRATE_URL="$base/$TEMPLATE" DATABASE_URL="$base/$TEMPLATE" "$SERVER_BIN"

# nextest 는 시험 프로세스마다 `CARGO_TARGET_<호스트>_RUNNER` 를 앞에 붙인다 — 여기서만 실행기를 건다.
host="$(rustc -vV | sed -n 's/^host: //p')"
runner_var="CARGO_TARGET_$(tr 'a-z-' 'A-Z_' <<<"$host")_RUNNER"
filter=""
for name in "${TESTS[@]}"; do filter+="${filter:+ | }binary(=$name)"; done

fail=()
echo "::group::cargo nextest (시험 파일 ${#TESTS[@]}개)"
set +e
# shellcheck disable=SC2086 # NEXTEST_ARGS 는 낱말로 쪼개 넘긴다.
env "$runner_var=$here/scripts/db-test-runner.sh" DB_TEST_TEMPLATE="$TEMPLATE" PGADMIN_URL="$PGADMIN_URL" \
  cargo nextest run --manifest-path "$here/Cargo.toml" --locked --profile db ${NEXTEST_ARGS:-} -E "$filter"
code=$?
set -e
echo "::endgroup::"
if [ "$code" -ne 0 ]; then fail+=("nextest(exit $code)"); fi

# 2. 이벤트 버스 crate 의 DB 시험(`crates/harkroom-bus/tests/publish.rs` — 쓰는 쪽 계약). 시험이 자기 schema 를 만들어 쓰므로
#    빈 DB 하나면 된다. 이 시험은 DB 가 없으면 표지 없이 돌아오므로 통과 수로 본다. 이름을 골라 돌릴 때는 건너뛴다.
if [ "$all" -eq 1 ]; then
  db=t_bus_publish
  admin "drop database if exists $db"
  admin "create database $db"
  echo "::group::harkroom-bus tests/publish.rs"
  set +e
  out="$(HARKROOM_TEST_DATABASE_URL="$base/$db" cargo test --manifest-path "$here/../harkroom-bus/Cargo.toml" --locked --test publish -- --nocapture 2>&1)"
  code=$?
  set -e
  echo "$out"
  echo "::endgroup::"
  if [ "$code" -ne 0 ]; then
    fail+=("harkroom-bus/publish(exit $code)")
  elif ! grep -Eq 'test result: ok\. [1-9][0-9]* passed' <<<"$out"; then
    fail+=("harkroom-bus/publish(0 passed)")
  fi
fi

if [ "${#fail[@]}" -gt 0 ]; then
  echo "::error::Rust DB 시험 실패: ${fail[*]}"
  exit 1
fi
if [ "$all" -eq 1 ]; then echo "Rust DB 시험 ${#TESTS[@]}개 + harkroom-bus publish 통과"; else echo "Rust DB 시험 ${#TESTS[@]}개 통과"; fi
