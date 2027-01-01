#!/usr/bin/env bash
# cargo-nextest 의 대상 실행기(target runner) — nextest 는 시험 하나마다 프로세스를 하나 띄우고, 그 명령 앞에 이 스크립트를 붙인다.
# `db-tests.sh` 가 `CARGO_TARGET_<호스트>_RUNNER` 로 이 스크립트를 넘긴다(그 밖의 `cargo test`·`cargo nextest` 에는 붙지 않는다).
#
# 시험 하나마다:
#   1. 틀 DB(`DB_TEST_TEMPLATE`)에서 새 DB 를 만든다 — 이웃 시험의 행·GRANT·advisory 잠금·연결 한도를 나눠 쓰지 않는다.
#   2. 시험 파일이 쓰기 풀을 쓰면(`grants_for`) 그 표의 권한만 가진 역할을 새로 만들어 `HARKROOM_TEST_WRITE_DATABASE_URL` 로 넘긴다.
#   3. 시험을 돌리고, DB 가 없어 건너뛴 표지가 보이면 실패로 바꾼다.
#   4. DB 와 역할을 지운다.
# 프로세스가 시험마다 따로라, 프로세스 전역 상태(`OnceLock` 풀·tokio 런타임)도 이웃 시험과 섞이지 않는다.
#
# 쓰는 env: `PGADMIN_URL`(슈퍼유저 접속, `postgres://u:p@host:port/postgres` 꼴) · `DB_TEST_TEMPLATE`(틀 DB 이름).
set -euo pipefail

# 목록 뽑기(`--list`)는 DB 없이 그대로 넘긴다.
for a in "$@"; do
  if [ "$a" = --list ]; then exec "$@"; fi
done

: "${PGADMIN_URL:?PGADMIN_URL 이 없다}"
: "${DB_TEST_TEMPLATE:?DB_TEST_TEMPLATE 이 없다}"
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=db-test-grants.sh
. "$here/db-test-grants.sh"

bin="$1"
# 시험 바이너리 이름은 `<시험 파일>-<16자 해시>` 다.
name="$(basename "$bin")"
name="${name%-*}"

base="${PGADMIN_URL%/*}"     # postgres://u:p@host:port
scheme="${base%%://*}"
hostport="${base#*@}"
suffix="$$_${RANDOM}"
db="t_${name:0:40}_${suffix}"
admin() { psql "$PGADMIN_URL" -v ON_ERROR_STOP=1 -qAt "$@" >/dev/null; }

role=""
cleanup() {
  local args=(-c "drop database if exists \"$db\" with (force)")
  if [ -n "$role" ]; then args+=(-c "drop role if exists \"$role\""); fi
  psql "$PGADMIN_URL" -qAt "${args[@]}" >/dev/null 2>&1 || true
}
trap cleanup EXIT

admin -c "create database \"$db\" template \"$DB_TEST_TEMPLATE\""
export HARKROOM_TEST_DATABASE_URL="$base/$db"

table="$(grants_for "$name")"
if [ -n "$table" ]; then
  role="rw_${name:0:40}_${suffix}"
  # 한도는 sqlx 풀 기본 최대(10)보다 크게 둔다 — 그보다 작으면 동시에 쓰는 시험이 가끔 한도에 걸리고, sqlx 는 새 연결만 다시 시도하다 시한에 끝난다.
  # 시험 하나가 최대 22(관리자 풀 10 + 쓰기 12), 넷이 같이 돌아(`.config/nextest.toml`) 88 — Postgres 기본 `max_connections` 100 안이다.
  admin -c "create role \"$role\" login password '$role' nosuperuser nocreatedb nocreaterole nobypassrls connection limit 12" \
    -c "grant pg_read_all_data to \"$role\""
  arr="${table}[@]"
  sql=""
  for g in "${!arr}"; do sql+="grant $g to \"$role\";"; done
  # 표의 GRANT 는 그 DB 안의 표에 거는 것이라 새 DB 에 슈퍼유저로 붙어 한 번에 보낸다.
  psql "$HARKROOM_TEST_DATABASE_URL" -v ON_ERROR_STOP=1 -qAt -c "$sql" >/dev/null
  export HARKROOM_TEST_WRITE_DATABASE_URL="${scheme}://${role}:${role}@${hostport}/${db}"
fi

out="$(mktemp)"
set +e
"$@" 2>&1 | tee "$out"
code="${PIPESTATUS[0]}"
set -e
# DB 가 없어 건너뛴 것을 통과로 읽지 않는다.
if [ "$code" -eq 0 ] && grep -q 'skip: HARKROOM_TEST_DATABASE_URL unset' "$out"; then
  echo "db-test-runner: $name 이 DB 없이 건너뛰었다" >&2
  code=1
fi
rm -f "$out"
exit "$code"
