#!/usr/bin/env bash
# Rust 서버의 DB 시험(`tests/<이름>.rs`, `HARKROOM_TEST_DATABASE_URL` 이 있을 때만 도는 것)을 **TS 없이** 돈다.
#
# 예전에는 `packages/server/test/rustFrontDb.test.ts` 가 testcontainers 로 Postgres 를 띄우고 TS 마이그레이션으로 틀(template) DB 를
# 만든 뒤 시험마다 새 DB 와 좁은 쓰기 역할을 넘겼다. TS 백엔드를 지우면서 그 일을 이 스크립트가 맡는다:
#   1. 틀 DB 에 Rust 마이그레이션 실행기(`HARKROOM_RUST_MIGRATE=only`)를 돌린다.
#   2. 시험마다 틀에서 새 DB 를 만들고, 쓰기 풀을 쓰는 시험에는 그 루프의 `*_PRIVILEGES` 만 가진 역할을 만들어 넘긴다
#      (운영 GRANT 표가 모자라면 여기서 빨개진다 — 아래 표는 옛 TS 시험의 표를 그대로 옮겼다).
#   3. DB 가 없어 건너뛴 것을 통과로 읽지 않는다 — 건너뛴 표지가 있거나 통과 수가 0 이면 실패다.
#
# 쓰는 env: `PGADMIN_URL`(슈퍼유저 접속, 데이터베이스 이름은 `postgres`) · `SERVER_BIN`(harkroom-server-rs 바이너리) ·
# `CARGO_ARGS`(선택, `cargo test` 에 더 넘길 것). 인자로 시험 이름을 주면 그것만 돈다.
set -euo pipefail

: "${PGADMIN_URL:?PGADMIN_URL 이 없다}"
: "${SERVER_BIN:?SERVER_BIN 이 없다}"
here="$(cd "$(dirname "$0")/.." && pwd)"
TEMPLATE=harkroom_tpl

url_for() { # url_for <db> [user]
  python3 - "$PGADMIN_URL" "$1" "${2:-}" <<'PY'
import sys, urllib.parse as u
base, db, user = sys.argv[1], sys.argv[2], sys.argv[3]
p = u.urlsplit(base)
netloc = p.netloc
if user:
    host = netloc.split('@', 1)[1]
    netloc = f'{user}:{user}@{host}'
print(u.urlunsplit((p.scheme, netloc, '/' + db, p.query, p.fragment)))
PY
}
admin() { psql "$PGADMIN_URL" -v ON_ERROR_STOP=1 -qAt -c "$1"; }

OPERATOR_GRANTS=(
  'insert, update on operator'
  'insert, delete on operator_upgrade'
  'usage on sequence operator_upgrade_id_seq'
  'insert, update on operator_gh_report'
  'select, insert, update, delete on agent_assignment'
  'select, insert, update on agent_config'
  'update on secret_grant'
  'insert on audit_log'
  'select, insert, update, delete on relay_hub'
  'select, insert, update, delete on agent_session_live'
  'select, insert, update on agent_presence'
  'select, insert, update, delete on operator_capability'
  'update (notified_at) on team_delegation'
  'update (outcome, closed_at) on team_delegation_item'
  'update (canceled_at, canceled_by_message_id) on agent_wake'
  'update (meta) on message'
  'insert on inbox'
  'insert on event_outbox'
  'usage on sequence event_outbox_id_seq'
)
WAKE_GRANTS=(
  'update (fired_at) on agent_wake'
  'insert on inbox'
  'update (meta) on message'
  'insert on event_outbox'
  'usage on sequence event_outbox_id_seq'
)
RETENTION_GRANTS=('delete on idempotency_key' 'delete on session')
OUTBOX_PRUNE_GRANTS=('delete on event_outbox')
MEMORY_EMBED_GRANTS=('select, insert, delete on agent_memory_chunk')
# 「또 적음」 지표 — 조각 권한 + 검수 표(`REDUP_TABLE_*`). 판 표 읽기는 pg_read_all_data 로 이미 있다.
MEMORY_REDUP_GRANTS=('select, insert, delete on agent_memory_chunk' 'insert, delete on memory_new_nearest' 'usage on sequence memory_new_nearest_id_seq')
MEASURE_GRANTS=('insert on measure_event')
# 끝의 수열 권한은 단독 쓰기(`write_alone`, WAKE_ALONE_SEQUENCES)만 쓴다 — inbox PK 수열에서 `wire_id` 를 뽑는다.
WAKE_WRITE_GRANTS=('select, insert, update on wake' 'select on work' 'update (read_at) on inbox' 'usage on sequence inbox_id_seq')
WAKE_ONLY_GRANTS=('select, insert, update on wake' 'update (read_at, stale_notified_at) on inbox')
# E3-4 쓰기 중단: 옮긴 inbox 줄을 지우고(delete), 되채움은 inbox 에 넣는다(insert). 같이 쓰기가 읽는 표(account·message·work). 시험이 흉내 내는 위임 바꿔 적기는 inbox 의 reason·team_id 를 고친다.
WAKE_ONLY_ON_GRANTS=('select, insert, update on wake' 'select, insert, delete on inbox' 'update (read_at, stale_notified_at, reason, team_id) on inbox'
  'select on account' 'select on message' 'select on work')
# E3-5: 깨움 같이 쓰기가 늘 켜지고 실패가 부른 쪽으로 올라간다 — inbox 줄을 넣는 루프(wake·permission_expire)도 같은 권한이 있어야 한다.
WAKE_GRANTS+=("${WAKE_ONLY_ON_GRANTS[@]}")
# 같이 쓰기 시험(wake_write·wake_source)도 옮긴 inbox 줄을 지우는 같은 문장을 탄다.
WAKE_WRITE_GRANTS+=("${WAKE_ONLY_ON_GRANTS[@]}")
# 위임 결말로 팀장을 깨우는 오퍼레이터 쓰기(turn_settle 등)도 같은 같이 쓰기 문장을 탄다.
OPERATOR_GRANTS+=("${WAKE_ONLY_ON_GRANTS[@]}")
DEVICE_ALLOW_GRANTS=('select, insert, delete on agent_operator_allow')
CLAIM_SEED_GRANTS=('select (token_hash), insert (token_hash) on claim_token')
PUSH_GRANTS=(
  'insert, update, delete on push_job'
  'delete on push_device'
  'update (last_ok_at, last_error) on push_device'
  'insert, delete on push_thread_sound'
  'update (sounded_at) on push_thread_sound'
)
MANDATE_IDLE_GRANTS=(
  'update (ended_at, end_reason) on mandate'
  'update (revoked_at) on mandate_line'
  'update (meta) on message'
  'insert on audit_log'
  'insert on event_outbox'
  'usage on sequence event_outbox_id_seq'
)
BG_GRANTS=('update (status, error, finished_at) on bg_job')
BG_PRODUCE_GRANTS=('insert (account_id, kind, day, input) on bg_job')
MEMORY_DAILY_GRANTS=('insert (account_id, kind, day, input, not_before) on bg_job')
BG_WRITE_GRANTS=(
  'update (writes) on bg_job'
  'insert on bg_job_change'
  'usage on sequence bg_job_change_id_seq'
)
TURN_LEASE_GRANTS=(
  'insert on secret_turn_lease'
  'update (ended_at, expires_at, last_renewed_at) on secret_turn_lease'
  'insert on audit_log'
  'insert on mandate'
  'update (last_activity_at) on mandate'
)
PERMISSION_EXPIRE_GRANTS=(
  'update (status, decided_at) on permission_request'
  'update (meta) on message'
  'insert on inbox'
  'insert on audit_log'
  'insert on event_outbox'
  'usage on sequence event_outbox_id_seq'
  "${WAKE_ONLY_ON_GRANTS[@]}"
)
DELEGATION_DEADLINE_GRANTS=(
  'update (notified_at) on team_delegation'
  'update (outcome, closed_at, closed_reason, update_pending_message_id, update_pending_at, update_count) on team_delegation_item'
  'update (canceled_at, canceled_by_message_id) on agent_wake'
  'update (meta) on message'
  'insert, delete on inbox'
  'update (reason) on inbox'
  'insert on event_outbox'
  'usage on sequence event_outbox_id_seq'
  "${WAKE_ONLY_ON_GRANTS[@]}"
)
HOOK_DEBOUNCE_GRANTS=(
  'update (enabled, next_at, paused_reason, updated_at) on automation'
  'insert (automation_id, event_key, trigger_kind, payload, not_before, initiated_by, cause_message_id) on automation_run'
  'update (payload) on automation_run'
)
THREAD_STATUS_GRANTS=(
  'insert, delete on message_reaction'
  'insert, update, delete on thread_status'
  'insert on event_outbox'
  'usage on sequence event_outbox_id_seq'
)
WORK_CLAIM_GRANTS=(
  'insert, update on work_claim'
  'update on work'
)
TURN_CAP_GRANTS=(
  'insert, update, delete on agent_thread_claim'
)
# PX5 조각 판정(`core/piece_verdict.rs` PIECE_VERDICT_PRIVILEGES) — 판정 한 줄 넣기·재시도 뒤 고치기. 읽기(work·team_delegation)는 기본 select.
PIECE_VERDICT_GRANTS=(
  'select, insert, update on work_verdict'
)
WORK_GRANTS=(
  'insert, update on work'
  'insert on work_event'
  'usage on sequence work_event_id_seq'
)

# R5 그림 버튼 누름(`core/ui_action.rs` UI_ACTION_PRIVILEGES) — 시스템 줄·누름 행·inbox·깨움 행.
UI_ACTION_GRANTS=(
  'update on session'
  'insert on message'
  'insert on idempotency_key'
  'update (principal_account_id, mandate_id) on message'
  'insert on message_ui_action'
  'insert on inbox'
  'select, insert, update on wake'
  'insert on event_outbox'
  'usage on sequence event_outbox_id_seq'
  # E3-5: 같이 쓰기가 늘 켜지고 옮긴 에이전트 inbox 줄을 지운다 — 깨움 같이 쓰기 권한.
  "${WAKE_ONLY_ON_GRANTS[@]}"
)

# 체크 목록 ✓(`core/ui_check.rs` UI_CHECK_PRIVILEGES) — ✓ 행·알림 행 + 깨움 줄(누름 줄과 같은 권한).
UI_CHECK_GRANTS=(
  'update on session'
  'insert on message'
  'insert on idempotency_key'
  'update (principal_account_id, mandate_id) on message'
  'select, insert, update on message_ui_check'
  'select, insert on message_ui_check_notify'
  'insert on inbox'
  'select, insert, update on wake'
  'insert on event_outbox'
  'usage on sequence event_outbox_id_seq'
  # E3-5: 같이 쓰기가 늘 켜지고 옮긴 에이전트 inbox 줄을 지운다 — 깨움 같이 쓰기 권한.
  "${WAKE_ONLY_ON_GRANTS[@]}"
)

# MCP `grant.delegate`(`core/mcp/grant_delegate.rs` GRANT_DELEGATE_PRIVILEGES) — 거절 감사 줄·대기 위임 upsert·`grant.changed`.
GRANT_DELEGATE_GRANTS=(
  'insert on audit_log'
  'select, insert, update on account_grant'
  'insert on event_outbox'
  'usage on sequence event_outbox_id_seq'
)

# 턴 끝 판정은 임대를 내고 끝내며(`turn_lease`) 작업 판을 쓴다(`work`).
TURN_END_JUDGE_GRANTS=("${TURN_LEASE_GRANTS[@]}" "${WORK_GRANTS[@]}")

# 시험 → 쓰기 역할 표(없으면 쓰기 풀 없이 돈다).
grants_for() {
  case "$1" in
    operator|relay_live|turn_settle|turn_cancel) echo OPERATOR_GRANTS ;;
    wake) echo WAKE_GRANTS ;;
    retention) echo RETENTION_GRANTS ;;
    mandate_idle) echo MANDATE_IDLE_GRANTS ;;
    permission_expire) echo PERMISSION_EXPIRE_GRANTS ;;
    bg) echo BG_GRANTS ;;
    bg_produce) echo BG_PRODUCE_GRANTS ;;
    bg_write) echo BG_WRITE_GRANTS ;;
    memory_daily) echo MEMORY_DAILY_GRANTS ;;
    outbox_prune) echo OUTBOX_PRUNE_GRANTS ;;
    memory_embed) echo MEMORY_EMBED_GRANTS ;;
    memory_redup) echo MEMORY_REDUP_GRANTS ;;
    measure) echo MEASURE_GRANTS ;;
    work_route) echo WORK_GRANTS ;;
    objective) echo WORK_GRANTS ;;
    piece_verdict) echo PIECE_VERDICT_GRANTS ;;
    wake_write) echo WAKE_WRITE_GRANTS ;;
    wake_source) echo WAKE_WRITE_GRANTS ;;
    wake_only) echo WAKE_ONLY_GRANTS ;;
    wake_only_on) echo WAKE_ONLY_ON_GRANTS ;;
    device_allow) echo DEVICE_ALLOW_GRANTS ;;
    push_loop) echo PUSH_GRANTS ;;
    turn_lease) echo TURN_LEASE_GRANTS ;;
    delegation_deadline) echo DELEGATION_DEADLINE_GRANTS ;;
    claim_seed) echo CLAIM_SEED_GRANTS ;;
    hook_debounce) echo HOOK_DEBOUNCE_GRANTS ;;
    thread_status) echo THREAD_STATUS_GRANTS ;;
    work) echo WORK_GRANTS ;;
    work_shadow) echo WORK_GRANTS ;;
    work_claim) echo WORK_CLAIM_GRANTS ;;
    stale) echo WAKE_ONLY_GRANTS ;;
    turn_cap) echo TURN_CAP_GRANTS ;;
    ui_action) echo UI_ACTION_GRANTS ;;
    ui_check) echo UI_CHECK_GRANTS ;;
    grant_delegate_daily_cap) echo GRANT_DELEGATE_GRANTS ;;
    turn_end_judge | late_judge) echo TURN_END_JUDGE_GRANTS ;;
    *) echo '' ;;
  esac
}

TESTS=(auth perm operator loops wake outbox_listener retention mandate_idle permission_expire bg bg_produce bg_write memory_daily outbox_prune memory_embed memory_redup push_loop work_shadow
  turn_lease inbox_list decide_core_db card_state_db card_thread_open_db relay_live turn_settle turn_cancel health scheduled stale migrate delegation_deadline
  ui_action automation_grant claim_seed automation_sweep hook_debounce thread_status thread_plan db_retry deny_accounts invoke_gate deny_channels deny_reset work measure device_allow wake_write
  work_route self_split agent_call_team agent_call_expect delegation_paths delegation_queue self_serve piece_verdict exec_combo exec_credential agent_exec_credential credential_pins implicit_mention_obligation split_collect work_claim
  memory_when memory_recall_event memory_set_similar thread_stat turn_cap scale_explain turn_end_judge wake_source wake_orphan_close wake_redeliver objective objective_loop late_judge memory_hybrid pr_watch_queue ledger_mandate ledger_mandate_merge plan_dispose late_report
  ui_check ui_check_off thread_home root_budget delegation_no_turn_notice review_verdict ask_late_answer path_wait merge_scope text_mention_fanout gate_shadow secret_device root_cascade wake_only wake_only_on key_budget quota_wait cred_failover
  grant_delegate_daily_cap delegation_close_match ui_image_ref ui_media_ref thread_credential_failure account_delete ask_reply_close)

# DB 가 있어야 도는데 위 목록에 **넣지 않은** 시험 — 까닭과 함께 여기 적는다. 셋 다 옛 TS 시험이 픽스처를 깔고 사례를 env
# (`HARKROOM_AUDIENCE_CHANNELS`·`HARKROOM_MENTION_CASES`·`HARKROOM_FANOUT_CASES`)로 넘겨 답을 맞춰 보던 대조 시험이다. 넘겨 주던
# 쪽이 TS 백엔드와 함께 없어져서 지금은 언제나 건너뛴다 — 목록에 넣으면 「건너뜀」으로 빨개진다. 혼자 돌게 고치면 위로 옮긴다.
NOT_LISTED=(audience mention_calls mention_fanout)

# 새 DB 시험 파일을 만들고 위 목록에 안 넣으면 CI 는 그 시험을 조용히 건너뛴 채 초록이 된다 — 여기서 막는다.
# (주석이 아닌 줄에서 `HARKROOM_TEST_DATABASE_URL` 을 읽는 `tests/*.rs` 는 TESTS 나 NOT_LISTED 에 있어야 한다.)
unlisted=()
for f in "$here"/tests/*.rs; do
  n="$(basename "$f" .rs)"
  grep -v '^[[:space:]]*//' "$f" | grep -q 'HARKROOM_TEST_DATABASE_URL' || continue
  case " ${TESTS[*]} ${NOT_LISTED[*]} " in *" $n "*) ;; *) unlisted+=("$n") ;; esac
done
if [ "${#unlisted[@]}" -gt 0 ]; then
  echo "::error::DB 시험인데 scripts/db-tests.sh 의 TESTS 에 없다: ${unlisted[*]}"
  exit 1
fi

all=1
if [ "$#" -gt 0 ]; then TESTS=("$@"); all=0; fi

# 1. 틀 DB — Rust 마이그레이션 실행기로 한 번만 만든다.
admin "drop database if exists $TEMPLATE"
admin "create database $TEMPLATE"
tpl_url="$(url_for "$TEMPLATE")"
HARKROOM_RUST_MIGRATE=only DATABASE_MIGRATE_URL="$tpl_url" DATABASE_URL="$tpl_url" "$SERVER_BIN"

fail=()
for name in "${TESTS[@]}"; do
  db="t_${name}"
  admin "drop database if exists $db"
  admin "create database $db template $TEMPLATE"
  env_args=(HARKROOM_TEST_DATABASE_URL="$(url_for "$db")")
  # 위임 스위치가 켜진 머지 판정 길을 지나는 시험 — env 는 프로세스에서 한 번 읽히므로 밖에서 넣는다.
  if [ "$name" = ledger_mandate_merge ]; then env_args+=(HARKROOM_MANDATE_ENFORCE=on); fi
  table="$(grants_for "$name")"
  if [ -n "$table" ]; then
    role="rw_${name}"
    admin "drop role if exists $role"
    admin "create role $role login password '$role' nosuperuser nocreatedb nocreaterole nobypassrls connection limit 8"
    admin "grant pg_read_all_data to $role"
    arr="${table}[@]"
    for g in "${!arr}"; do psql "$(url_for "$db")" -v ON_ERROR_STOP=1 -qAt -c "grant $g to $role"; done
    env_args+=(HARKROOM_TEST_WRITE_DATABASE_URL="$(url_for "$db" "$role")")
  fi
  echo "::group::tests/${name}.rs"
  set +e
  out="$(env "${env_args[@]}" cargo test --manifest-path "$here/Cargo.toml" --locked ${CARGO_ARGS:-} --test "$name" -- --nocapture 2>&1)"
  code=$?
  set -e
  echo "$out"
  echo "::endgroup::"
  if [ "$code" -ne 0 ]; then fail+=("$name(exit $code)"); continue; fi
  # DB 가 없어 건너뛴 것을 통과로 읽지 않는다.
  if grep -q 'skip: HARKROOM_TEST_DATABASE_URL unset' <<<"$out"; then fail+=("$name(skipped)"); continue; fi
  if ! grep -Eq 'test result: ok\. [1-9][0-9]* passed' <<<"$out"; then fail+=("$name(0 passed)"); continue; fi
done

# 2. 이벤트 버스 crate 의 DB 시험(`crates/harkroom-bus/tests/publish.rs` — 쓰는 쪽 계약). 시험이 자기 schema 를 만들어 쓰므로
#    빈 DB 하나면 된다. 이 시험은 DB 가 없으면 표지 없이 돌아오므로 통과 수로 본다. 이름을 골라 돌릴 때는 건너뛴다.
if [ "$all" -eq 1 ]; then
  db=t_bus_publish
  admin "drop database if exists $db"
  admin "create database $db"
  echo "::group::harkroom-bus tests/publish.rs"
  set +e
  out="$(HARKROOM_TEST_DATABASE_URL="$(url_for "$db")" cargo test --manifest-path "$here/../harkroom-bus/Cargo.toml" --locked ${CARGO_ARGS:-} --test publish -- --nocapture 2>&1)"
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
