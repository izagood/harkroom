//! harkroom 오퍼레이터의 Rust 판(S2, Rust 전환). **A1 은 `merge` 래퍼의 클라이언트 쪽과 P5 파일 잠금만** 옮긴다 —
//! 옮겨 온 원본은 옛 Node 오퍼레이터(P3 에서 지움)의 `src/main.ts::mergeMain`·`callOperatorTool`, `turnMerge.ts::parseMergeArgs`, `fileLock.ts` 다.
//! A2 는 앱 ↔ 오퍼레이터 소켓 서버(P3)의 문지기와 `ping`·`listRunners` 를 옮긴다(`socket`·`endpoint`·`serve`).
//! A3b 는 러너 표(`spawnRunner`·`killRunner`·`runnerExit` 이벤트, `runners`)와 `operators.json` 색인 읽기(`index`)를 옮긴다.
//! A5a 는 로컬 설정의 에이전트 항목(`operatorAgent*` 4개, `local_agents`)을 옮긴다.
//! A5b 는 머지 래퍼의 gh 계정(`operatorMerge*` 3개, `local_merge`)을 옮긴다.
//! A5c 는 이 머신의 MCP 정의(`operatorMcp*` 4개, `local_mcp`)를 옮긴다.
//! A5d 는 원격 MCP 의 OAuth(`operatorMcpAuth*` 3개와 목록의 `auth` 칸, `mcp_oauth`)를 옮긴다. refresh·토큰 굽기는 러너 쪽(s21)이다.
//! 아직 앱에 실리지 않는다(번들·스위치는 A4).
//!
//! `merge` 는 에이전트 지시문·허용 규칙(`Bash(…harkroom-operator merge:*)`)이 **이름·인자·한 줄 JSON 출력·종료 코드**에
//! 기대는 경계(P4)다. 그래서 TS 와 같은 입력에 **바이트까지 같은** 출력을 내야 한다 — `tests/merge_golden.rs` 가
//! TS 가 실제로 낸 출력(`golden/merge.json`)과 비교한다.
//! 파일 잠금(P5)은 전환 동안 Node·Rust 오퍼레이터가 **같은 잠금 파일**을 번갈아 잡도록 맞췄다(Node 판은 P3 에서 지웠다).
/// 이 crate 의 `eprintln!` — 모든 로그 줄 앞에 시각(UTC)과, 걸려 있으면 세션 표지를 붙인다(`harkroom_proto::log_line`).
/// 줄 본문은 그대로다. 모듈 선언보다 **앞에** 둬야 아래 모듈 전부에 걸린다.
macro_rules! eprintln {
    ($($arg:tt)*) => {
        ::std::eprintln!(
            "{}{}",
            ::harkroom_proto::log_line::head(),
            ::std::format_args!($($arg)*)
        )
    };
}

pub mod account_cli;
pub mod adopt;
pub mod agent_cli;
pub mod api_cli;
pub mod assignments;
pub mod auto_update;
pub mod bridge;
pub mod callback_page;
pub mod chrome_host;
pub mod claude_accounts;
pub mod claude_login;
pub mod claude_terminal;
pub mod claude_usage_poller;
pub mod codex_accounts;
pub mod codex_code_mode;
pub mod codex_hook;
pub mod codex_login;
pub mod codex_permission;
pub mod community;
pub mod connect_addr;
pub mod device_capacity;
pub mod device_pressure;
pub mod direct_cli;
pub mod direct_link;
pub mod doctor;
pub mod endpoint;
pub mod file_lock;
pub mod forward;
pub mod gh_read;
pub mod gh_report;
pub mod git_credential_cli;
pub mod grok_install;
pub mod harness_models;
pub mod harnesses;
pub mod hello;
pub mod hook_cli;
pub mod hook_run;
pub mod index;
pub mod key_models;
pub mod link_state;
pub mod local_agents;
pub mod local_mcp;
pub mod local_merge;
pub mod local_register;
pub mod local_terminal;
pub mod mcp_bridge;
pub mod mcp_config;
pub mod mcp_login_move;
pub mod mcp_oauth;
pub mod mcp_status;
pub mod mcp_token_push;
pub mod merge;
pub mod model_reach;
pub mod model_relay;
pub mod op_token;
pub mod open_files;
pub mod pr_diff_id;
pub mod pr_gate;
pub mod pr_usable;
pub mod pr_watch_poller;
pub mod provider_lane_mount;
pub mod provider_usage;
pub mod push;
pub mod register_cli;
pub mod relay_mux;
pub mod relay_report;
pub mod relay_rules;
pub mod relay_usage;
pub mod retiring;
pub mod runner_ledger;
pub mod runner_link;
pub mod runner_log;
pub mod runner_pick;
pub mod runner_pool;
pub mod runners;
pub mod sandbox;
pub mod serve;
pub mod server_link;
pub mod socket;
pub mod status_beat;
pub mod switches;
pub mod tool_rules;
pub mod turn_api;
pub mod turn_bg_round;
pub mod turn_command;
pub mod turn_command_look;
pub mod turn_gh_read;
pub mod turn_git_credential;
pub mod turn_git_pushed;
pub mod turn_keys;
pub mod turn_leases;
pub mod turn_mcp_tokens;
pub mod turn_merge;
pub mod turn_mix;
pub mod turn_peek;
pub mod turn_pr_status;
pub mod turn_repo_fetch;
pub mod turn_review_record;
pub mod turn_secrets;
pub mod turn_slot_ledger;
pub mod turn_slots;
pub mod turn_tool_hide;
pub mod turn_uploads;
pub mod update;
pub mod usage_meter;
pub mod usage_upload;
pub mod wake_forward;
pub mod wipe;
pub mod work_claims;
pub mod workspace_cleanup;
pub mod ws_dialer;

/// 시험 전용: 러너 시험의 fork 와, 소켓을 bind 했다 닫아 「잔해」를 만드는 시험이 겹치지 않게 한다.
/// fork 와 exec 사이에 자식이 그 듣는 fd 를 잠깐 물려받으면 잔해가 「살아 있음」으로 보인다(로컬 1/9 재현).
#[cfg(all(test, unix))]
pub(crate) static FORK_GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(all(test, unix))]
pub(crate) fn fork_guard() -> std::sync::MutexGuard<'static, ()> {
    FORK_GUARD.lock().unwrap_or_else(|p| p.into_inner())
}
