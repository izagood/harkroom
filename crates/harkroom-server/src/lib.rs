//! harkroom 서버의 Rust 앞단(S5.1a, Rust 전환). 아직 운영에 배포하지 않는다.
//!
//! 라우트를 하나씩 Rust 로 옮기는 동안(strangler) 이 프로세스가 HTTP 를 먼저 받는다. 지금은 **모든 HTTP 요청을 TS 서버로
//! 그대로 넘긴다** — 옮긴 라우트가 생기면 그 경로만 여기서 답한다. WebSocket 경로(`/ws` 등)는 Ingress 가 처음부터 TS 로 보내므로
//! 여기로 오는 업그레이드 요청은 거절한다.
pub mod api;
pub mod auth;
pub mod avcs_http;
pub mod claim_seed;
pub mod core;
pub mod cors;
pub mod db_trace;
pub mod direct;
pub mod directory;
pub mod embed;
pub mod embed_metrics;
pub mod env_once;
pub mod health;
pub mod http_metrics;
pub mod inbox_today;
pub mod lists;
pub mod loops;
pub mod lossy;
pub mod mem_chunk;
pub mod memory_redup_metrics;
pub mod memory_search_metrics;
pub mod migrate;
pub mod password;
pub mod perm;
pub mod proxy;
pub mod push;
pub mod rate_limit;
pub mod route_table;
pub mod routes;
pub mod schema;
// 비밀 값 열기(S5.3) — 아직 어디에도 붙이지 않는다. 붙이는 PR(C5e-2·MCP 본문 거절)에서 이 allow 를 지운다.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod secrets;
pub mod trust_proxy;
pub mod write;
pub mod writes_groups;
pub mod writes_misc;
pub mod writes_moderation;
pub mod writes_settings;
pub mod writes_teams;
