# shellcheck shell=bash
# DB 시험의 목록과 시험 파일 → 쓰기 역할 GRANT 표. `db-tests.sh`(목록·틀 DB)와 `db-test-runner.sh`(시험마다 DB·역할)가 같이 읽는다.
# 쓰기 풀을 쓰는 시험은 아래 표의 권한만 가진 역할로 돈다 — 운영 GRANT 표가 모자라면 여기서 빨개진다(옛 TS 시험의 표를 옮긴 것).

OPERATOR_GRANTS=(
  'insert, update on operator'
  'select, insert on agent_exec_credential_device'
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
# 기기 키(286) — `operator_device_key::DEVICE_KEY_PRIVILEGES`.
OPERATOR_DEVICE_KEY_GRANTS=("${OPERATOR_GRANTS[@]}"
  'select, insert, update, delete on operator_device_key'
  'select, insert, update, delete on operator_device_challenge'
)
# 구독 사용량(340) — `provider_usage::PRIVILEGES`. 폐기 길 셋(기기 삭제·교체·계정 삭제)도 이 역할로 돈다.
PROVIDER_USAGE_GRANTS=("${OPERATOR_GRANTS[@]}"
  'select, insert, update, delete on provider_usage'
  'select, insert on provider_usage_notice'
)
# API 키 사용량(345) — `key_usage::PRIVILEGES`. 측정 줄은 읽는 칸만 준다(적기는 시험이 서버의 길로 한다).
KEY_USAGE_GRANTS=("${OPERATOR_GRANTS[@]}"
  'select, insert, update, delete on key_usage, key_usage_day'
  'select, insert, delete on key_usage_seen'
  'select, update on key_usage_cursor'
  'select (id, kind, account_id, detail, created_at), insert on measure_event'
  'update (deleted_at) on account'
)
# 폰 기기 키(297) — `session_device_key::SESSION_KEY_PRIVILEGES`. 세션을 끝내는 라우트도 함께 본다.
SESSION_DEVICE_KEY_GRANTS=("${OPERATOR_DEVICE_KEY_GRANTS[@]}"
  'select, insert, update, delete on session_device_key'
  'select, insert, update, delete on session_device_challenge'
  'delete on session'
  'update (password_hash) on account'
)
WAKE_GRANTS=(
  'update (fired_at) on agent_wake'
  'insert on inbox'
  'update (meta) on message'
  'insert on event_outbox'
  'usage on sequence event_outbox_id_seq'
)
RETENTION_GRANTS=('delete on idempotency_key' 'delete on session')
# 검색 표 작업·복사 도구 — `message_search::{PRIVILEGES, COPY_PRIVILEGES}`. 대기줄 INSERT 는 일부러 없다(트리거가 넣는다).
# message 의 두 줄은 이 역할로 글을 쓰고 고쳐도 새 표 권한이 필요 없는지 보는 데 쓴다.
MESSAGE_SEARCH_GRANTS=('select, insert, update, delete on message_search' 'select, update, delete on message_search_queue'
  'select, insert, update on message_search_copy' 'insert, update (body) on message')
OUTBOX_PRUNE_GRANTS=('delete on event_outbox')
MEMORY_EMBED_GRANTS=('select, insert, delete on agent_memory_chunk')
# 「또 적음」 지표 — 조각 권한 + 검수 표(`REDUP_TABLE_*`). 판 표 읽기는 pg_read_all_data 로 이미 있다.
MEMORY_REDUP_GRANTS=('select, insert, delete on agent_memory_chunk' 'insert, delete on memory_new_nearest' 'usage on sequence memory_new_nearest_id_seq')
# 기억 쓰기 — `mem_writes::MEMORY_WRITE_PRIVILEGES` · `mem_body::MEMORY_BODY_PRIVILEGES` · 「언제」 칸(192) · 화면의 고침이 남기는 감사.
MEMORY_GUARD_GRANTS=('insert, delete on agent_memory'
  'update (value, description, kind, flagged_at, flag_reason, when_hint, archived_at, updated_at, read_count, last_read_at) on agent_memory'
  'insert, delete on agent_memory_revision' 'usage on sequence agent_memory_revision_id_seq' 'insert on audit_log')
MEASURE_GRANTS=('insert on measure_event')
# EC5 결정 장부 — `thread_decision::THREAD_DECISION_PRIVILEGES`.
THREAD_DECISION_GRANTS=('select, insert, update on thread_decision')
# 요지판 — `thread_fact::THREAD_FACT_PRIVILEGES`.
THREAD_FACT_GRANTS=('select, insert, update on thread_fact' 'select, insert, delete on thread_continuation')
# 스레드 자동 제목 — `thread_title::THREAD_TITLE_PRIVILEGES`(+ 이벤트 수열).
THREAD_TITLE_GRANTS=('select, insert, update on thread_title' 'insert on event_outbox' 'usage on sequence event_outbox_id_seq')
# 가입 표면 — `core::auth_signup::AUTH_SIGNUP_PRIVILEGES`(칸 단위 그대로).
AUTH_SIGNUP_GRANTS=('select (id, kind), insert (handle, login_id, display_name, kind, is_admin, role, password_hash) on account'
  'select (id), insert (name, topic, kind, repo, visibility, created_by) on channel' 'select (handle) on handle_group'
  'select (token_hash, used_by, revoked_at, expires_at), update (used_by) on invite'
  'select (token_hash, used_at), update (used_at, used_by) on claim_token'
  'insert (action, actor_id, actor_handle, target, ip, detail) on audit_log')
# 공통 지시문 — `shared_instructions::SHARED_INSTRUCTIONS_PRIVILEGES`.
SHARED_INSTRUCTIONS_GRANTS=('select, insert on shared_instructions_revision'
  'update (body, redacted_at, redacted_by) on shared_instructions_revision' 'insert on audit_log'
  'insert, update on agent_config' 'update (suspended_at, suspend_reason) on secret_grant')
# 정의를 고칠 때의 허락 남기기 — `agent_create::AGENT_PATCH_PRIVILEGES` · `shared_instructions_apply::APPLY_PRIVILEGES` ·
# `secret_grant_give::SECRET_GRANT_GIVE_PRIVILEGES` · `grant_keep::KEEP_PRIVILEGES` · 공통 지시문의 새 판(읽기는 역할의 읽기 권한으로 본다).
GRANT_KEEP_GRANTS=('update (display_name) on account' 'insert, update on agent_config' 'insert, delete on agent_mcp_server'
  'insert on secret_grant' 'update (operator_id, granted_by, granted_at, suspended_at, suspend_reason) on secret_grant'
  'insert on audit_log' 'insert on shared_instructions_revision')
# 정지 알림 — `grant_pause::PAUSE_NOTICE_PRIVILEGES` · `decide_owner_notice::OWNER_NOTICE_PRIVILEGES` · `msg_post::MESSAGE_POST_PRIVILEGES`,
# 그리고 「쓰는 차례」에 줄 넣기(`exec_credential`).
GRANT_PAUSE_GRANTS=("${GRANT_KEEP_GRANTS[@]}"
  'insert, update on message' 'insert on idempotency_key' 'insert on inbox' 'insert, update on push_job' 'insert on event_outbox'
  'usage on sequence event_outbox_id_seq' 'insert, update on link_preview' 'update (message_id, attached_at) on attachment'
  'update (hidden_at) on channel_pref' 'insert, update on mandate' 'update (fired_at, canceled_at, canceled_by_message_id) on agent_wake'
  'update (last_activity_at, update_pending_message_id, update_pending_at) on team_delegation_item'
  'insert, update on invoke_reply_grant' 'insert (kind, topic) on channel' 'insert on channel_member'
  'insert, update, delete on agent_exec_credential' 'insert on agent_exec_credential_set'
  'update (disabled_at) on account' 'update (revoked_at) on pat')
# 기기마다의 러너 버전(292) — `runner_device::RUNNER_DEVICE_PRIVILEGES`.
RUNNER_DEVICE_GRANTS=('select, insert, update on agent_runner_device')
# X5a 하네스 집합 쓰기 — `for update of c` 가 agent_config UPDATE 칸 하나를 요구한다(시험 끝의 첫 하네스 바꾸기도 이 칸).
# X5b — 하네스를 더하면 비밀 부여 정지(에이전트 PATCH 와 같은 칸). 키 넣기 예외 길(K3)은 secret 세 칸을 읽는다.
AGENT_HARNESS_GRANTS=('select, insert, delete on agent_harness' 'update (harness) on agent_config'
  'select (agent_id, secret_id, suspended_at), update (suspended_at, suspend_reason) on secret_grant'
  'select (id, exec_entered, owner_account_id) on secret')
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
# 멈춘 턴의 일에 취소를 적는 권한(285) — `wake_origin::MARK_WORK_PRIVILEGES`.
CANCEL_REQUESTER_GRANTS=("${OPERATOR_GRANTS[@]}" 'update (canceled_at, canceled_by_account_id, canceled_via) on auth_work'
  'delete on pr_watch_work' 'delete, update (delegation_id) on pr_watch_subscriber') # `requester_wakes::WATCH_CLOSE_PRIVILEGES`
DEVICE_ALLOW_GRANTS=('select, insert, delete on agent_operator_allow')
# AG4 기기+줄 한 tx — 허용 표 + 실행 자격 길이 쓰는 표(`EXEC_CREDENTIAL_PRIVILEGES` 중 넣기·빼기가 쓰는 것). 읽기는 pg_read_all_data.
DEVICE_LINES_GRANTS=('select, insert, delete on agent_operator_allow' 'insert, update, delete on agent_exec_credential' 'insert on agent_exec_credential_set')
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
# 정리 회차 재시도(마이그 320) — 집기·닫기·sweep·회차 쓰기 역할. 재시도 줄은 트리거가 넣으므로 bg_job INSERT 가 없다.
BG_RETRY_GRANTS=("${BG_GRANTS[@]}" "${BG_WRITE_GRANTS[@]}"
  'update (claimed_at, summary, tokens, duration_ms) on bg_job'
  'update (archived_at, archived_by_run) on thread_note'
)
TURN_LEASE_GRANTS=(
  'insert on secret_turn_lease'
  'update (ended_at, expires_at, last_renewed_at) on secret_turn_lease'
  'insert on audit_log'
  'insert on mandate'
  'update (last_activity_at) on mandate'
  'update (model_rejects) on wake'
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
  'update (outcome, closed_at, closed_reason, update_pending_message_id, update_pending_at, update_count, closed_lease_id) on team_delegation_item'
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
# 기기를 넘겨받은 턴의 1회 승인 — `command_match::MATCH_PRIVILEGES`·`command_request_state::STATE_PRIVILEGES` 의 쓰기 칸.
LEASE_HANDED_GRANTS=('update (use_count, used_at, bound_cwd) on command_grant'
  'update (origin_lease_id) on permission_request' 'insert on audit_log')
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
# V9a 작업별 비용 합산(`core/work_cost.rs` WORK_COST_WRITE_PRIVILEGES) — 장부·합계 표. 원본 표 읽기는 기본 select.
WORK_COST_GRANTS=("${WORK_GRANTS[@]}" 'insert, update on work_cost_turn' 'insert, update on work_cost')
# CL-9 N5 — 글을 일에 붙이기(`core/message_work.rs` WORK_ID_WRITE_PRIVILEGES) + 위임 작업 행(WORK_GRANTS)을 글 쓰기 tx 에서.
# 글 쓰기 자체는 아래 줄들(부름이 쓰는 표)이 덮는다.
MESSAGE_WORK_ID_GRANTS=("${WORK_GRANTS[@]}" 'insert (work_id) on message')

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

# 사용 허용 정리(`core/use_grant_revoke.rs` USE_GRANT_REVOKE_PRIVILEGES).
USE_GRANT_REVOKE_GRANTS=(
  'select, update (secret_ids, api_connector_ids, mcp_servers, updated_at, revoked_at, revoked_by) on agent_use_grant'
)

# 사용 허용 쓰기(`core/use_grant_write.rs`) — 정리 권한에 더해. `account_grant` 의 update 는 거둘 부여를 잠그는 데 쓴다.
USE_GRANT_WRITE_GRANTS=("${USE_GRANT_REVOKE_GRANTS[@]}"
  'insert, update (stage, memory, expires_at, granted_by) on agent_use_grant'
  'update (suspended_at) on account_grant'
)

# 깨움의 출처·일 잇기(280): 깨움 쓰기 + 임대 내기 + 예약 넣기.
# 권한용 일 장부(281) — `wake_origin::AUTH_WORK_PRIVILEGES`.
WAKE_ORIGIN_GRANTS=("${TURN_LEASE_GRANTS[@]}" "${WAKE_ONLY_ON_GRANTS[@]}" 'insert on agent_wake'
  'select, insert on auth_work' 'select, insert on auth_work_card'
  'update (canceled_at, canceled_by_account_id, canceled_via) on auth_work'
  'select, insert, update (auth_work_id, armed_at) on pr_watch_work' 'update (auth_work_id) on agent_wake'
  'update (meta) on message'
  'insert on event_outbox' 'usage on sequence event_outbox_id_seq')

# 턴 끝 판정은 임대를 내고 끝내며(`turn_lease`) 작업 판을 쓴다(`work`).
TURN_END_JUDGE_GRANTS=("${TURN_LEASE_GRANTS[@]}" "${WORK_GRANTS[@]}")
# 회사/개인 표시(325, `account_side::PRIVILEGES`) — 자격 길의 나머지 권한은 읽기다.
ACCOUNT_SIDE_GRANTS=('update (account_side) on exec_credential' 'insert on audit_log' 'insert on credential_presence' 'insert on secret_version')

# 턴이 쓸 연결 고르기(마이그 336): 에이전트의 다음 턴 지정·사람이 정한 선호 종류. 운영 쓰기 역할에도 이 두 표의 권한이 있어야 켜진다.
DEVICE_PICK_GRANTS=('insert, update, delete on agent_device_pref' 'insert, update, delete on turn_device_pick' 'insert on audit_log' 'update (canceled_at) on agent_wake' 'update (meta) on message')
RUN_PICK_GRANTS=('insert, update, delete on turn_run_pick' 'insert, update, delete on agent_credential_pref' 'insert on audit_log')

# 정리 회차를 보통 턴으로(마이그 233): 임대를 내고 끝내는 역할·글 쓰는 역할·sweep 역할이 bg_job 에 새 GRANT 없이 회차를 옮기는지 본다.
BG_ROUND_GRANTS=("${BG_GRANTS[@]}" "${TURN_LEASE_GRANTS[@]}" 'insert on message')

# 사람이 기기에서 지운 풀을 거두는 길(`operator_pools::POOL_FORGET_PRIVILEGES`). `for update` 는 이름 칸의 UPDATE 로 된다.
REMOVED_POOL_GRANTS=(
  "delete, update (name) on exec_credential"
  "delete on credential_presence"
  "update on agent_exec_credential"
)

# 설정을 바꿔도 되는 에이전트의 지정·판정·기록(324, `setting_delegate::PRIVILEGES`).
SETTING_DELEGATE_GRANTS=(
  'select, insert, update (revoked_at, revoked_by) on setting_delegate'
  'select, insert on setting_change'
  'insert on audit_log'
)

# 에이전트의 역할(342, `agent_role::PRIVILEGES`).
AGENT_ROLE_GRANTS=(
  'select, insert, update (closed_at, closed_by, close_reason) on agent_role'
  'insert on audit_log'
)

# 시험 → 쓰기 역할 표(없으면 쓰기 풀 없이 돈다).
grants_for() {
  case "$1" in
    operator|relay_live|turn_settle|turn_cancel) echo OPERATOR_GRANTS ;;
    cancel_requester) echo CANCEL_REQUESTER_GRANTS ;;
    credential_presence_report) echo REMOVED_POOL_GRANTS ;;
    account_side) echo ACCOUNT_SIDE_GRANTS ;;
    device_pick) echo DEVICE_PICK_GRANTS ;;
    run_pick) echo RUN_PICK_GRANTS ;;
    operator_device_key|direct_entrance) echo OPERATOR_DEVICE_KEY_GRANTS ;;
    provider_usage) echo PROVIDER_USAGE_GRANTS ;;
    key_usage) echo KEY_USAGE_GRANTS ;;
    session_device_key) echo SESSION_DEVICE_KEY_GRANTS ;;
    wake) echo WAKE_GRANTS ;;
    retention) echo RETENTION_GRANTS ;;
    mandate_idle) echo MANDATE_IDLE_GRANTS ;;
    permission_expire) echo PERMISSION_EXPIRE_GRANTS ;;
    bg) echo BG_GRANTS ;;
    bg_produce) echo BG_PRODUCE_GRANTS ;;
    bg_write) echo BG_WRITE_GRANTS ;;
    bg_retry) echo BG_RETRY_GRANTS ;;
    memory_daily) echo MEMORY_DAILY_GRANTS ;;
    outbox_prune) echo OUTBOX_PRUNE_GRANTS ;;
    message_search) echo MESSAGE_SEARCH_GRANTS ;;
    memory_embed) echo MEMORY_EMBED_GRANTS ;;
    memory_redup) echo MEMORY_REDUP_GRANTS ;;
    memory_guard) echo MEMORY_GUARD_GRANTS ;;
    measure) echo MEASURE_GRANTS ;;
    thread_decision_db) echo THREAD_DECISION_GRANTS ;;
    disposal_db) echo THREAD_DECISION_GRANTS ;;
    thread_fact_db) echo THREAD_FACT_GRANTS ;;
    thread_title_db) echo THREAD_TITLE_GRANTS ;;
    shared_instructions | shared_instructions_apply) echo SHARED_INSTRUCTIONS_GRANTS ;;
    grant_keep) echo GRANT_KEEP_GRANTS ;;
    grant_pause) echo GRANT_PAUSE_GRANTS ;;
    agent_harness) echo AGENT_HARNESS_GRANTS ;;
    runner_device) echo RUNNER_DEVICE_GRANTS ;;
    work_route) echo WORK_GRANTS ;;
    objective) echo WORK_GRANTS ;;
    piece_verdict) echo PIECE_VERDICT_GRANTS ;;
    wake_write) echo WAKE_WRITE_GRANTS ;;
    wake_origin) echo WAKE_ORIGIN_GRANTS ;;
    wake_source) echo WAKE_WRITE_GRANTS ;;
    wake_only) echo WAKE_ONLY_GRANTS ;;
    wake_only_on) echo WAKE_ONLY_ON_GRANTS ;;
    device_allow) echo DEVICE_ALLOW_GRANTS ;;
    device_lines) echo DEVICE_LINES_GRANTS ;;
    push_loop) echo PUSH_GRANTS ;;
    turn_lease) echo TURN_LEASE_GRANTS ;;
    lease_handed | approval_use | command_judge) echo LEASE_HANDED_GRANTS ;;
    delegation_deadline) echo DELEGATION_DEADLINE_GRANTS ;;
    claim_seed) echo CLAIM_SEED_GRANTS ;;
    auth_signup) echo AUTH_SIGNUP_GRANTS ;;
    hook_debounce) echo HOOK_DEBOUNCE_GRANTS ;;
    thread_status) echo THREAD_STATUS_GRANTS ;;
    work) echo WORK_COST_GRANTS ;;
    work_shadow) echo WORK_GRANTS ;;
    message_work_id) echo MESSAGE_WORK_ID_GRANTS ;;
    work_claim) echo WORK_CLAIM_GRANTS ;;
    stale) echo WAKE_ONLY_GRANTS ;;
    turn_cap) echo TURN_CAP_GRANTS ;;
    ui_action) echo UI_ACTION_GRANTS ;;
    ui_check) echo UI_CHECK_GRANTS ;;
    grant_delegate_daily_cap) echo GRANT_DELEGATE_GRANTS ;;
    turn_end_judge | late_judge | light_work) echo TURN_END_JUDGE_GRANTS ;;
    use_grant_revoke) echo USE_GRANT_REVOKE_GRANTS ;;
    use_grant_write) echo USE_GRANT_WRITE_GRANTS ;;
    bg_round) echo BG_ROUND_GRANTS ;;
    agent_role) echo AGENT_ROLE_GRANTS ;;
    setting_delegate) echo SETTING_DELEGATE_GRANTS ;;
    *) echo '' ;;
  esac
}

# 한 줄에 이름 하나 — PR 마다 끝에 붙이다 같은 줄에서 부딪히던 것을 막는다. 새 시험은 아무 줄 사이에나 한 줄로 더한다.
TESTS=(
  agent_disable
  agent_activity
  collab_scope
  inbox_today_open
  external_calls
  agent_reply_wake
  external_agent
  auth
  perm
  operator
  operator_device_key
  provider_usage
  key_usage
  session_device_key
  direct_entrance
  external_entry
  loops
  wake
  outbox_listener
  retention
  external_admin
  mandate_idle
  permission_expire
  bg
  bg_produce
  bg_write
  bg_retry
  memory_daily
  lossy
  outbox_prune
  external_flow
  memory_embed
  message_search
  message_search_alert
  message_search_fresh
  message_search_read
  memory_redup
  push_loop
  work_shadow
  turn_lease
  inbox_list
  decide_core_db
  decide_stage
  approval_use
  command_judge
  card_state_db
  no_daily_cap_db
  card_thread_open_db
  turn_context_cards_db
  turn_context_recent_db
  relay_live
  turn_settle
  turn_cancel
  cancel_requester
  terminal_boot
  health
  scheduled
  stale
  migrate
  delegation_deadline
  report_ack
  ui_action
  automation_failure automation_propose_failure
  automation_grant
  claim_seed
  startup_order
  auth_signup
  automation_sweep
  hook_debounce
  thread_status
  thread_plan
  thread_note_work
  thread_decision_db
  thread_results_db
  ref_previews_db
  disposal_db
  thread_fact_db
  thread_title_db
  conversation_values
  db_retry
  db_trace
  db_trace_roles
  deny_accounts
  agent_codex_sandbox
  shared_instructions
  shared_instructions_apply
  invoke_gate
  deny_channels
  deny_reset
  work
  measure
  device_allow
  wake_write
  wake_origin
  auth_work
  work_route
  self_split
  agent_call_team
  agent_call_expect
  delegation_paths
  call_report_to
  report_ledger
  pr_link
  pr_usable
  delegation_stuck
  stalled_work
  failure_call
  failure_repeat
  setting_automation
  setting_card
  agent_role
  setting_delegate
  setting_log
  setting_pool
  setting_revert
  setting_skill
  setting_tool
  extra_setting_leak
  stuck_card
  report_post
  thread_progress
  report_fields
  untold_news
  call_parent
  cancel_down
  report_to_superseded
  delegation_queue
  delegation_same_step
  delegation_thread
  principal_shadow
  assign_principal
  owner_ask
  owner_memory
  principal_read
  turn_principal
  delegation_shadow
  delegation_on
  delegation_close_by_id
  self_serve
  grant_key
  piece_verdict
  exec_combo
  exec_credential
  account_side
  agent_exec_credential
  relay_others
  relay_usage
  credential_pins
  implicit_mention_obligation
  split_collect
  work_claim
  claim_basis
  memory_when
  memory_guard
  memory_recall_event
  memory_set_similar
  thread_stat
  turn_cap
  scale_explain
  turn_end_judge
  light_work
  wake_source
  wake_orphan_close
  wake_redeliver
  wake_hint
  objective
  wait_basis
  objective_loop
  late_judge
  memory_hybrid
  pr_watch_queue
  ledger_mandate
  ledger_mandate_merge
  plan_dispose
  plan_close
  late_report
  ui_check
  ui_check_off
  thread_home
  root_budget
  delegation_no_turn_notice
  review_verdict
  ask_late_answer
  ask_step_wake
  path_wait
  merge_scope
  text_mention_fanout
  audience
  mention_calls
  mention_fanout
  gate_shadow
  gate_read_failure
  secret_device
  root_cascade
  wake_only
  wake_only_on
  quota_wait
  quota_wait_line_only
  quota_wait_backoff
  quota_wait_rate_limit
  stop_record
  cred_limit
  no_key_daily_cap
  cred_tier
  model_pair
  run_resolve
  grant_delegate_daily_cap
  delegation_close_match
  ui_image_ref
  ui_media_ref
  thread_credential_failure
  account_delete
  ask_reply_close
  search_custom_plan
  exec_line_status
  exec_key_enter
  exec_key_central
  exec_key_models
  exec_key_remove
  exec_key_replace
  exec_key_guard
  exec_key_devices
  mcp_login_store
  mcp_login_flow
  mcp_login_hand
  grant_keep
  grant_pause
  bg_round
  bg_round_cred
  device_lines
  unset_local_line
  list_filters_db
  credential_owner_presence
  lease_handed
  lease_pick
  model_options_harness
  cred_one_pick
  device_pick
  run_pick
  threadless_pick
  thread_picks_retired
  turn_lease_quota
  cred_tier_groups
  chat_lane_stamp
  thread_feeds
  message_work_id
  message_no_rewrite
  message_lane_backfill
  message_lane_not_null
  credential_presence_report
  run_device_shadow
  pool_change_push
  mcp_change_push
  device_login_lines
  agent_harness
  runner_device
  switch_value
  switch_trial
  switch_card
  harness_pass
  use_grant_schema
  use_grant_revoke
  use_grant_write
  use_relation
  may_ask
  skill_approve_db
  tx_begin_cancel
  read_gate
)
