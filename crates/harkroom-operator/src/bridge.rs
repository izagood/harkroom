//! s21b-2 배선 — 러너 링크·릴레이 다중화기·서버 전달을 한 커뮤니티의 서버 링크에 잇는다(TS `community.ts` 의
//! `onRunnerFrame`·`forward`). `serve::spawn_server_link` 가 만든다.
//!
//! 순환: 다중화기는 러너 링크로 보내야 하고 러너 링크의 핸들러는 다중화기로 넘겨야 한다. 다중화기 쪽 바깥은
//! 러너 링크를 `OnceLock<Weak<_>>` 로 늦게 받는다 — 강한 참조 고리를 만들지 않는다.
use crate::forward::{ForwardTarget, Transport, forward, strip_link_only_fields};
use crate::local_terminal::{LocalTerminalDeps, LocalTerminalHub};
use crate::model_relay::RelayMode;
use crate::provider_lane_mount::{GateLog, LanePorts};
use crate::relay_mux::{RelayMux, RelayMuxDeps};
use crate::runner_link::{RunnerLinkHandler, RunnerLinkServer};
use crate::server_link::ServerLink;
use crate::turn_command::CommandStep;
use crate::turn_keys::TurnKeyLedger;
use crate::turn_leases::{LeaseCall, TurnLeases};
use crate::turn_peek::TurnPeek;
use crate::turn_slots::TurnSlots;
use crate::work_claims::WorkClaimsHandle;
use crate::workspace_cleanup::owners::CleanupOwners;
use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use harkroom_proto::p2::OperatorToServerFrame;
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 서버 채널로 보내는 쪽 — 시험은 가짜를 준다.
pub trait ServerSend: Send + Sync {
    fn send(&self, frame: &OperatorToServerFrame) -> bool;
}

impl ServerSend for ServerLink {
    fn send(&self, frame: &OperatorToServerFrame) -> bool {
        ServerLink::send(self, frame)
    }
}

/// 다중화기의 바깥: 러너 링크(늦게 받음)와 서버 링크.
pub struct MuxDeps {
    runner_link: Arc<OnceLock<Weak<RunnerLinkServer>>>,
    server: Arc<dyn ServerSend>,
}

impl MuxDeps {
    fn link(&self) -> Option<Arc<RunnerLinkServer>> {
        self.runner_link.get().and_then(Weak::upgrade)
    }
}

impl RelayMuxDeps for MuxDeps {
    fn send_to_runner(&self, runner_id: &str, frame: &Value) -> bool {
        self.link().is_some_and(|l| l.send(runner_id, frame))
    }
    fn is_linked(&self, runner_id: &str) -> bool {
        self.link().is_some_and(|l| l.is_linked(runner_id))
    }
    fn send_to_server(&self, frame: &OperatorToServerFrame) -> bool {
        self.server.send(frame)
    }
    fn log(&self, line: &str) {
        eprintln!("{line}");
    }
}

/// 로컬 터미널 허브의 바깥(TS run.ts `createLocalTerminalHub`) — 러너 링크(늦게 받음)와 서버 링크.
pub struct HubDeps {
    runner_link: Arc<OnceLock<Weak<RunnerLinkServer>>>,
    server: Arc<dyn ServerSend>,
}

impl LocalTerminalDeps for HubDeps {
    fn send_to_runner(&self, runner_id: &str, frame: &Value) -> bool {
        self.runner_link
            .get()
            .and_then(Weak::upgrade)
            .is_some_and(|l| l.send(runner_id, frame))
    }
    /// 입력 바이트 수를 서버 감사에 올린다 — 경로와 상관없이 서버 detach 감사가 같은 값을 남긴다.
    /// 링크가 그 러너의 에이전트를 모르면(끊김·남의 러너) 버린다(TS `agentOf` 가 없으면 return).
    /// 이 프로세스는 커뮤니티 하나이고 링크는 이 커뮤니티가 기대한 러너만 받으므로 `agent_of` 가 곧 `knowsAgent` 다.
    fn report_input(&self, runner_id: &str, session_id: &str, r#gen: i64, bytes: i64) {
        let known = self
            .runner_link
            .get()
            .and_then(Weak::upgrade)
            .and_then(|l| l.agent_of(runner_id))
            .is_some();
        if !known {
            return;
        }
        self.server.send(&OperatorToServerFrame::LocalInput {
            runner_id: runner_id.to_string(),
            session_id: session_id.to_string(),
            r#gen,
            bytes,
        });
    }
    fn log(&self, line: &str) {
        eprintln!("{line}");
    }
}

/// 러너 링크의 콜백 — 프레임은 다중화기로, 요청은 서버로.
pub struct LinkHandler {
    mux: Arc<RelayMux>,
    /// 같은 머신의 터미널 직결(s21c-4) — 러너 프레임을 서버로 올리는 것과 **따로** 본다.
    hub: Arc<LocalTerminalHub>,
    transport: Arc<dyn Transport>,
    base_url: String,
    token: crate::op_token::SharedToken,
    /// 턴 열쇠 장부(s21b-3a) — 맡기기·끝내기는 여기서 답하고 서버로 넘기지 않는다.
    turn_keys: Arc<Mutex<TurnKeyLedger>>,
    /// 동시 턴 상한(s21b-3a) — 프로세스 하나에 하나(`TurnSlots::process`).
    slots: Arc<Mutex<TurnSlots>>,
    /// 턴 임대 장부(s21b-3b) — relay 의 `secret.lease*` 통지로 채운다. 이 커뮤니티의 러너만 쓴다.
    leases: Arc<Mutex<TurnLeases>>,
    /// 턴 도중 새 글(s21b-3b) — hook 소켓의 `thread.peek`.
    peek: Arc<TurnPeek>,
    /// 비밀 마운트 루트(s21b-3c-2, `<커뮤니티 뿌리>/turn-secrets`). 없으면 비밀 도구는 `no_lease` 로 닫힌다.
    secrets: Option<crate::turn_secrets::SecretsRoot>,
    /// 머지 손잡이·`pr.status`(s21b-3d-1). 같은 `PrGate`(= 같은 `first_seen`)를 나눠 쓴다. 없으면 서버로 넘어가 `operator_required`.
    merge: Option<MergeHandlers>,
    /// 러너가 「인박스를 놓았다」(`runner.pollStopped`)를 러너 표에 넘기는 자리(s21c-2c-2b). serve 가 건다.
    poll_stopped: Arc<OnceLock<PollStoppedHook>>,
    /// 작업 폴더 청소의 주인 장부(s21c5-4) — relay 의 정리 보고를 받는다. serve 가 건다.
    cleanup_owners: Arc<OnceLock<Arc<CleanupOwners>>>,
    /// MCP 서버가 토큰을 거절했다는 러너 보고(`mcp.authRejected`)를 OAuth 쪽에 넘기는 자리. serve 가 건다.
    mcp_rejected: Arc<OnceLock<McpRejectedHook>>,
    /// 서버가 맡은 MCP 로그인의 턴 토큰. serve 가 건다.
    turn_mcp: Arc<OnceLock<Arc<crate::turn_mcp_tokens::TurnMcpTokens>>>,
    /// API 키 연결(op-lane) 판정 재료 — serve 가 배정 조정기·로컬 설정에 건다. 비어 있으면 새 턴 자리를 막는다.
    lane: Arc<OnceLock<Arc<dyn LanePorts>>>,
    /// 잡기 장부(I2d) — 턴 칸 답에 쥔 줄의 작업 id 를 싣고, 칸을 놓으면 턴이 끝났다고 적는다. serve 가 건다(없으면 아무 일도 없다).
    work_claims: Arc<OnceLock<WorkClaimsHandle>>,
    /// lane 막기 로그(러너당 한 번).
    lane_gate_log: GateLog,
    /// 모델 중계(R1a)의 상태 — 기본은 꺼짐.
    relay: RelayMode,
}

/// (agent id, **링크 세션의 인증된** runner id, holding, done).
pub type PollStoppedHook = Box<dyn Fn(&str, &str, &[i64], &[i64]) + Send + Sync>;

/// `mcp.authRejected` 한 통 — `agent_id` 는 **링크 세션의 인증된** 값이다(러너가 적은 값이 아니다).
#[derive(Debug, Clone, PartialEq)]
pub struct McpRejected {
    pub agent_id: String,
    pub servers: Vec<String>,
    pub turn_started_at_ms: f64,
}

/// 링크를 읽는 스레드에서 불린다 — 기다리지 않아야 한다.
pub type McpRejectedHook = Box<dyn Fn(McpRejected) + Send + Sync>;

/// 한 통에서 볼 이름의 상한. 러너가 실제로 쓰는 원격 MCP 는 몇 개뿐이다.
const MAX_REJECTED_PER_NOTICE: usize = 16;

/// MCP 이름의 최대 길이 — 서버와 `local_mcp::read_mcp_name` 의 규칙([a-z0-9-] 1~32자). 넘는 이름은 켤 수 없다.
const MAX_MCP_NAME: usize = 32;

/// `runner.pollStopped` 의 숫자 목록. 꼴은 링크가 이미 걸렀다(`is_runner_link_notice`) — 여기서는 정수만 남긴다.
fn notice_ids(notice: &Value, key: &str) -> Vec<i64> {
    notice
        .get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

/// TS run.ts 의 `createTurnMerge`·`createTurnPrStatus` 한 벌 — 「처음 본 시각」 Map 은 하나다.
#[derive(Clone)]
pub struct MergeHandlers {
    pub merge: crate::turn_merge::TurnMerge,
    pub pr_status: crate::turn_pr_status::TurnPrStatus,
    /// 외부 API 래퍼 `api.call`(s21b-3d-2, TS turnApi). 받은 토큰 캐시를 들고 있어 한 벌만 둔다.
    pub api: crate::turn_api::TurnApi,
    /// gh 계정 보고(D1)의 장부 — 머지 길이 서버로 보내는 `/agent/merge-checks`·`/agent/merge-results` 에서만 채운다.
    pub gh_ledger: Arc<crate::gh_report::GhLedger>,
}

impl MergeHandlers {
    /// 실제 gh·시계로 만든다. `gh_user_for` 는 `operator.json` 의 `merge`(`pick_merge_gh_user`).
    pub fn system(gh_path: String, home: String, gh_user_for: crate::pr_gate::GhUserFor) -> Self {
        let exec = crate::local_merge::default_exec();
        let gh_exec = Arc::clone(&exec);
        let path = gh_path.clone();
        let gate = crate::pr_gate::PrGate {
            gh: Arc::new(move |args: &[String], env: &[(String, String)]| {
                gh_exec(&path, args, env)
            }),
            now: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0)
            }),
            first_seen: Arc::new(Mutex::new(std::collections::HashMap::new())),
            sleep: Arc::new(crate::pr_gate::thread_sleep),
        };
        let tokens = crate::pr_gate::GhTokens {
            exec,
            gh_path,
            home: home.clone(),
            gh_user_for,
        };
        MergeHandlers {
            merge: crate::turn_merge::TurnMerge {
                gate: gate.clone(),
                tokens: tokens.clone(),
                home: home.clone(),
            },
            pr_status: crate::turn_pr_status::TurnPrStatus { gate, tokens, home },
            api: crate::turn_api::TurnApi::system(),
            gh_ledger: Arc::default(),
        }
    }
}

/// 임대 끝내기·늘리기를 별도 스레드에서 보낼 때 들고 가는 것.
#[derive(Clone)]
struct LeaseIo {
    transport: Arc<dyn Transport>,
    base_url: String,
    token: crate::op_token::SharedToken,
    leases: Arc<Mutex<TurnLeases>>,
    /// 밀려난 턴을 접으라고 러너에게 알리는 길(V10c).
    mux: Arc<RelayMux>,
}

/// 서버 `turn_lease_routes::SUPERSEDED_CODE` 와 같은 글자 — 그 임대는 다른 오퍼레이터에게 다시 주기로 끝났다.
const LEASE_SUPERSEDED_CODE: &str = "lease_superseded";
/// 러너에 보내는 통지 종류(V10c) — 러너 `link::LEASE_SUPERSEDED_FRAME` 과 같은 글자. 옛 러너는 모르는 프레임이라 버린다.
const LEASE_SUPERSEDED_FRAME: &str = "lease.superseded";

/// 늘리기 거절이 「밀려남」인가(순수) — 404 이고 코드가 그 글자일 때만. 만료·옛 서버의 404 는 아니다.
fn lease_superseded(status: u16, body: &str) -> bool {
    status == 404
        && serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| {
                v.pointer("/error/code")
                    .and_then(Value::as_str)
                    .map(|c| c == LEASE_SUPERSEDED_CODE)
            })
            .unwrap_or(false)
}

impl LinkHandler {
    fn drop_secret_dirs(&self, lease_ids: &[String]) {
        // 임시 열쇠부터 죽인다(R1a) — 중계가 꺼져 있으면 아무 일도 없다.
        self.relay.revoke_leases(lease_ids);
        if let Some(root) = &self.secrets {
            for id in lease_ids {
                root.drop_lease(id);
            }
        }
    }

    /// 그 임대가 아직 장부에 살아 있는가.
    fn lease_alive(&self, runner_id: &str, agent_id: &str, cause: &str, lease_id: &str) -> bool {
        lock(&self.leases)
            .lookup_for(runner_id, agent_id, Some(cause))
            .is_some_and(|l| l.lease_id == lease_id)
    }

    fn clone_for_io(&self) -> LeaseIo {
        LeaseIo {
            transport: Arc::clone(&self.transport),
            base_url: self.base_url.clone(),
            token: self.token.clone(),
            leases: Arc::clone(&self.leases),
            mux: Arc::clone(&self.mux),
        }
    }
}

/// 임대 끝내기를 다시 보내는 시간 상한 — 서버 임대 TTL(35분)을 조금 넘긴다. 그 뒤로는 서버의 늦은 판정(만료)이 줍는다.
const END_RETRY_BUDGET: std::time::Duration = std::time::Duration::from_secs(36 * 60);

/// 다시 보낼 만한 끝내기 실패인가 — 전송 실패(서버에 안 닿음)·408·429·5xx. 4xx(404 포함)는 서버의 판정이라 다시 보내지 않는다.
fn end_retryable(r: &Result<u16, String>) -> bool {
    match r {
        Err(_) => true,
        Ok(s) => *s == 0 || *s == 408 || *s == 429 || *s >= 500,
    }
}

/// 끝내기를 서버가 받을 때까지(또는 `budget` 을 다 쓸 때까지) 보낸다. 간격은 5초부터 두 배씩 60초까지.
/// 돌려주는 값은 마지막 응답 상태(끝까지 전송 실패면 `None`). `retrying(n, 상태)` 는 다시 보내기 전에 불린다.
fn end_until_accepted(
    mut send: impl FnMut() -> Result<u16, String>,
    mut sleep: impl FnMut(std::time::Duration),
    budget: std::time::Duration,
    mut retrying: impl FnMut(u32, String),
) -> Option<u16> {
    let mut waited = std::time::Duration::ZERO;
    let mut delay = std::time::Duration::from_secs(5);
    let mut n = 0u32;
    loop {
        let r = send();
        if !end_retryable(&r) || waited + delay > budget {
            return r.ok();
        }
        n += 1;
        retrying(n, r.map_or_else(|e| e, |s| s.to_string()));
        sleep(delay);
        waited += delay;
        delay = (delay * 2).min(std::time::Duration::from_secs(60));
    }
}

impl LeaseIo {
    /// 에이전트 자격으로 JSON POST 한 번 — 상태만 돌려준다. 다시 보내지 않는다.
    fn post(&self, agent_id: &str, path: &str, body: String) -> Result<u16, String> {
        let url = format!("{}{path}", self.base_url.trim_end_matches('/'));
        let headers = vec![
            (
                "authorization".to_string(),
                format!("Bearer {}", self.token.get()),
            ),
            (
                crate::forward::AGENT_HEADER.to_string(),
                agent_id.to_string(),
            ),
            ("content-type".to_string(), "application/json".to_string()),
        ];
        self.transport
            .send("POST", &url, &headers, Some(body.into_bytes()))
            .map(|r| r.status)
    }

    /// 서버가 준 MCP 토큰이 거절됐다고 알린다. 다시 보내지 않는다 — 다음 턴이 다시 알린다.
    fn report_mcp_rejected(&self, agent_id: &str, body: String) {
        match self.post(agent_id, crate::turn_mcp_tokens::REJECTED_PATH, body) {
            Ok(s) if s < 300 => {}
            Ok(s) => eprintln!("turn-mcp: 거절 보고 응답 {s}"),
            Err(_) => eprintln!("turn-mcp: 거절 보고를 보내지 못했다"),
        }
    }

    /// 장부가 돌려준 끝내기·늘리기를 이 커뮤니티 서버로 보낸다(오퍼레이터 자체 전달 — 러너 REST 허용 목록을 거치지 않는다).
    /// 늘리기면 새 만료 시각을 장부에 반영한다. 실패해도 임대는 서버에서 스스로 만료된다.
    fn run_lease_call(&self, runner_id: &str, cause: &str, c: &LeaseCall, renew: bool) {
        let url = format!("{}{}", self.base_url.trim_end_matches('/'), c.path);
        let headers = vec![
            (
                "authorization".to_string(),
                format!("Bearer {}", self.token.get()),
            ),
            (crate::forward::AGENT_HEADER.to_string(), c.agent_id.clone()),
            ("content-type".to_string(), "application/json".to_string()),
        ];
        if !renew {
            // 끝내기는 서버가 받을 때까지 다시 보낸다 — 서버가 잠깐 죽은 사이(503·no healthy upstream) 끝내기를 한 번에 버리면
            // 임대가 35분 만료까지 남고, 그동안 턴 끝 판정(위임 다시 부르기·목적 루프)이 돌지 않는다(서버 13분 장애에 위임자 37분 무소식).
            // 끝내기는 멱등이다 — 이미 끝났거나 만료됐으면 서버가 404 로 답하고 거기서 멈춘다.
            let status = end_until_accepted(
                || {
                    self.transport
                        .send("POST", &url, &headers, Some(c.body.clone().into_bytes()))
                        .map(|r| r.status)
                },
                std::thread::sleep,
                END_RETRY_BUDGET,
                |n, s| {
                    eprintln!(
                        "turn-leases: 임대 {} 끝내기 응답 {s} — 다시 보낸다({n}회째)",
                        c.lease_id
                    )
                },
            );
            if status != Some(204) && status != Some(404) {
                let s = status.map_or_else(|| "응답 없음".to_string(), |s| s.to_string());
                eprintln!(
                    "turn-leases: 임대 {} 끝내기 응답 {s} — 포기한다(만료가 놓는다)",
                    c.lease_id
                );
            }
            return;
        }
        let res = self
            .transport
            .send("POST", &url, &headers, Some(c.body.clone().into_bytes()));
        let Ok(r) = res else { return };
        // 404 = 옛 서버거나 끝났거나 만료 — 늘리지 않는다. 서버가 판정의 정본이다.
        if r.status != 200 {
            // V10c — 다른 기기가 이 턴을 넘겨받았다. 러너가 옛 턴을 접게 한다(임대 id 와 원인만 싣는다 — 토큰은 싣지 않는다).
            // 못 닿았으면 다음 박동이 다시 묻는다.
            if lease_superseded(r.status, &r.body) {
                let sent = self.mux.notify_runner(
                    runner_id,
                    &serde_json::json!({
                        "type": LEASE_SUPERSEDED_FRAME, "cause": cause, "leaseId": c.lease_id,
                    }),
                );
                eprintln!(
                    "turn-leases: 임대 {} 는 다른 기기가 넘겨받았다 — 러너에 접으라고 {}",
                    c.lease_id,
                    if sent { "알렸다" } else { "못 알렸다" }
                );
            } else if r.status != 404 {
                eprintln!("turn-leases: 임대 {} 늘리기 응답 {}", c.lease_id, r.status);
            }
            return;
        }
        let at = serde_json::from_str::<Value>(&r.body).ok().and_then(|v| {
            v.get("expiresAt")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        if let Some(at) = at {
            lock(&self.leases).renewed(runner_id, cause, &c.lease_id, &at);
        }
    }
}

impl LinkHandler {
    /// 에이전트 자격으로 이 커뮤니티 서버에 GET(오퍼레이터 자체 요청 — 러너 REST 허용 목록을 거치지 않는다).
    fn server_get(&self, agent_id: &str, path: &str) -> Result<Value, String> {
        let url = format!("{}{}", self.base_url.trim_end_matches('/'), path);
        let headers = vec![
            (
                "authorization".to_string(),
                format!("Bearer {}", self.token.get()),
            ),
            (
                crate::forward::AGENT_HEADER.to_string(),
                agent_id.to_string(),
            ),
        ];
        let bare = path.split('?').next().unwrap_or_default();
        let r = self.transport.send("GET", &url, &headers, None)?;
        if r.status != 200 {
            return Err(format!("GET {bare} → {}", r.status));
        }
        serde_json::from_str(&r.body).map_err(|e| format!("GET {bare} → {e}"))
    }
}

impl LinkHandler {
    /// 뒤 스레드가 들고 가는, 에이전트 자격으로 이 커뮤니티 서버에 닿는 길(`command.look` 의 표 받기·적기).
    fn look_sender(&self, agent_id: &str) -> crate::turn_command_look::Send1 {
        let transport = Arc::clone(&self.transport);
        let base = self.base_url.trim_end_matches('/').to_string();
        let (token, agent) = (self.token.clone(), agent_id.to_string());
        Arc::new(move |method: &str, path: &str, body: Option<String>| {
            let headers = vec![
                (
                    "authorization".to_string(),
                    format!("Bearer {}", token.get()),
                ),
                (crate::forward::AGENT_HEADER.to_string(), agent.clone()),
                ("content-type".to_string(), "application/json".to_string()),
            ];
            transport
                .send(
                    method,
                    &format!("{base}{path}"),
                    &headers,
                    body.map(String::into_bytes),
                )
                .map(|r| (r.status, r.body))
        })
    }

    /// 그 스레드의 실행 조합 종류를 서버에 묻는다(J2c 「가」) — 에이전트 자격 GET. 스레드 id 는 uuid 꼴로 걸러진 것만 온다.
    /// 주소·머리말은 로그에 찍지 않는다. 안 닿으면 `unavailable`.
    pub(crate) fn combo_kind(
        &self,
        agent_id: &str,
        thread: Option<&str>,
    ) -> Result<crate::assignments::ComboWant, String> {
        self.combo_pick(agent_id, thread).map(|(w, _)| w)
    }

    /// [`Self::combo_kind`] 에 고른 줄의 하네스(H4, 계정 풀 하네스 글자만)를 같이 돌려준다 — 문지기가 그 하네스의 풀로 본다.
    pub(crate) fn combo_pick(
        &self,
        agent_id: &str,
        thread: Option<&str>,
    ) -> Result<(crate::assignments::ComboWant, Option<String>), String> {
        let mut url = format!(
            "{}{}",
            self.base_url.trim_end_matches('/'),
            crate::provider_lane_mount::COMBO_KIND_PATH
        );
        if let Some(t) = thread {
            url.push_str("?threadRootId=");
            url.push_str(t);
        }
        let headers = vec![
            (
                "authorization".to_string(),
                format!("Bearer {}", self.token.get()),
            ),
            (
                crate::forward::AGENT_HEADER.to_string(),
                agent_id.to_string(),
            ),
        ];
        let r = self
            .transport
            .send("GET", &url, &headers, None)
            .map_err(|_| "unavailable".to_string())?;
        Ok((
            crate::provider_lane_mount::parse_combo_kind(r.status, &r.body)?,
            crate::provider_lane_mount::parse_combo_harness(r.status, &r.body),
        ))
    }

    /// 에이전트 자격으로 이 커뮤니티 서버에 JSON POST(오퍼레이터 자체 요청 — `command.check` 의 match).
    fn server_post(
        &self,
        agent_id: &str,
        path: &str,
        body: String,
    ) -> Result<(u16, String), String> {
        self.server_post_bytes(agent_id, path, "application/json", body.into_bytes())
    }

    /// 중계가 센 사용량을 이 서버에 알린다. `all` 이 거짓이면 끝난 임대의 줄만. 못 보낸 것이 있으면 거짓.
    fn report_usage(&self, all: bool) -> bool {
        let Some(relay) = self.relay.running() else {
            return true;
        };
        crate::relay_report::send(&relay, &self.base_url, all, &|agent, body| {
            self.server_post(agent, crate::relay_report::PATH, body)
        })
    }

    /// 에이전트 자격으로 이 커뮤니티 서버에 POST(오퍼레이터 자체 요청 — 러너 REST 허용 목록을 거치지 않는다).
    fn server_post_bytes(
        &self,
        agent_id: &str,
        path: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<(u16, String), String> {
        let url = format!("{}{}", self.base_url.trim_end_matches('/'), path);
        let headers = vec![
            (
                "authorization".to_string(),
                format!("Bearer {}", self.token.get()),
            ),
            (
                crate::forward::AGENT_HEADER.to_string(),
                agent_id.to_string(),
            ),
            ("content-type".to_string(), content_type.to_string()),
        ];
        let r = self.transport.send("POST", &url, &headers, Some(body))?;
        Ok((r.status, r.body))
    }

    /// 서버가 자격 답에 모델 목록을 청했으면 따로 받아 알린다. 턴은 기다리지 않고, 실패도 턴에 알리지 않는다.
    fn fetch_key_models(
        &self,
        agent_id: &str,
        lease: &crate::turn_leases::TurnLease,
        answer: &(u16, String),
    ) {
        let Some(ask) = crate::key_models::Ask::read(answer.0, &answer.1) else {
            return;
        };
        let (io, agent, lease) = (self.clone_for_io(), agent_id.to_string(), lease.clone());
        let _ = std::thread::Builder::new()
            .name("key-models".into())
            .spawn(move || {
                let body = crate::turn_secrets::with_lease(&lease, ask.run());
                if io.post(&agent, crate::key_models::REPORT_PATH, body) != Ok(200) {
                    eprintln!("key-models: 서버에 알리지 못했다");
                }
            });
    }

    /// 서버로 넘긴다. agent_id 는 `expect` 가 적어 둔 값이다(러너의 주장이 아님). `req` 는 이미 링크 전용 칸을 지운 것이다.
    fn forward_to_server(
        &self,
        agent_id: &str,
        req: RunnerLinkRequest,
        kind: RunnerLinkKind,
    ) -> RunnerLinkResponse {
        let target = ForwardTarget {
            base_url: self.base_url.clone(),
            token: self.token.get(),
            agent_id: agent_id.to_string(),
        };
        forward(self.transport.as_ref(), &target, req, kind)
    }
}

impl RunnerLinkHandler for LinkHandler {
    /// relay 통지 — 턴 임대(TS run.ts 의 `secret.lease*`). 서버 요청은 별도 스레드에서 보내 링크 읽기를 막지 않는다.
    fn on_notice(&self, runner_id: &str, agent_id: &str, notice: Value) {
        // 그 러너 자신의 relay 링크가 보낸 것만 여기 온다 — `runner_id` 는 세션의 인증된 id 라 남의 세대 보류를 적을 수 없다.
        if notice.get("type").and_then(Value::as_str) == Some("runner.pollStopped") {
            if let Some(f) = self.poll_stopped.get() {
                f(
                    agent_id,
                    runner_id,
                    &notice_ids(&notice, "holding"),
                    &notice_ids(&notice, "done"),
                );
            }
            return;
        }
        // 하네스가 오퍼레이터가 구운 `Authorization` 을 MCP 서버에 거절당했다. 보고는 신호일 뿐이다 — 판단은
        // `McpOAuth::report_rejected` 가 한다(모르는 이름·옛 토큰·쿨다운은 거기서 버린다). 꼴은 링크가 이미 걸렀다.
        if notice.get("type").and_then(Value::as_str) == Some("mcp.authRejected") {
            if let Some(at) = notice.get("turnStartedAtMs").and_then(Value::as_f64) {
                let mut servers: Vec<String> = Vec::new();
                for s in notice
                    .get("servers")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|s| s.len() <= MAX_MCP_NAME)
                    .take(MAX_REJECTED_PER_NOTICE)
                {
                    if !servers.iter().any(|x| x == s) {
                        servers.push(s.to_string());
                    }
                }
                // 서버가 맡은 로그인의 거절은 토큰 번호로 서버에 알린다. 링크를 읽는 스레드라 여기서 기다리지 않는다.
                let to_server = self
                    .turn_mcp
                    .get()
                    .map(|t| t.split_rejected(agent_id, &mut servers, at))
                    .unwrap_or_default();
                if !to_server.is_empty() {
                    let (io, agent) = (self.clone_for_io(), agent_id.to_string());
                    let _ = std::thread::Builder::new()
                        .name("mcp-token-reject".into())
                        .spawn(move || {
                            for body in to_server {
                                io.report_mcp_rejected(&agent, body);
                            }
                        });
                }
                if let Some(f) = self.mcp_rejected.get()
                    && !servers.is_empty()
                {
                    f(McpRejected {
                        agent_id: agent_id.to_string(),
                        servers,
                        turn_started_at_ms: at,
                    });
                }
            }
            return;
        }
        // 러너가 알린 제 API 키 연결 모드(TS run.ts `providerLane.mode` → `noteRunnerLane`). 꼴은 링크가 이미 걸렀다.
        if notice.get("type").and_then(Value::as_str) == Some("providerLane.mode") {
            if let (Some(p), Some(on)) =
                (self.lane.get(), notice.get("on").and_then(Value::as_bool))
            {
                p.note_mode(runner_id, on);
            }
            return;
        }
        let s = |k: &str| notice.get(k).and_then(Value::as_str).unwrap_or("");
        let cause = s("cause").to_string();
        let (c, renew) = match s("type") {
            "secret.lease" => {
                // R2b — 서버가 발급 답에 실은 정리 회차 표지(러너가 옮김). 없으면 거짓.
                let bg_round = notice
                    .get("bgRound")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let dropped = lock(&self.leases).note_with(
                    runner_id,
                    agent_id,
                    &cause,
                    s("leaseId"),
                    s("token"),
                    s("expiresAt"),
                    bg_round,
                );
                self.drop_secret_dirs(&dropped);
                return;
            }
            "secret.leaseEnded" => {
                // N2 — 러너가 실은 「작업 폴더가 달라졌는가」(참·거짓 글자 그대로일 때만)를 끝내기 본문에 옮긴다.
                let workdir = notice.get("workdirChanged").and_then(Value::as_bool);
                // 되돌리기는 정확히 `true` 일 때만 — 모르는 값은 보통 끝이다.
                let back = notice.get("handedBack") == Some(&Value::Bool(true));
                let c = lock(&self.leases).ended_marked(runner_id, &cause, workdir, back);
                // 값부터 지운다 — 끝내기 응답이 실패해도 임대는 서버에서 35분에 스스로 만료된다(TS `drop`).
                if let Some(c) = &c {
                    self.drop_secret_dirs(std::slice::from_ref(&c.lease_id));
                }
                (c, false)
            }
            "secret.leaseHeartbeat" => (lock(&self.leases).heartbeat(runner_id, &cause), true),
            _ => return,
        };
        let Some(c) = c else { return };
        let me = self.clone_for_io();
        let runner_id = runner_id.to_string();
        let _ = std::thread::Builder::new()
            .name("turn-lease-call".into())
            .spawn(move || me.run_lease_call(&runner_id, &cause, &c, renew));
    }

    fn on_frame(&self, runner_id: &str, _agent_id: &str, frame: Value) {
        // 허브가 먼저 본다(TS run.ts onFrame 순서). 서버 경로는 그대로다.
        self.hub.on_runner_frame(runner_id, &frame);
        // 감사 바이트(`local.input`)는 오퍼레이터 허브만 올린다 — 러너의 주장은 버린다(TS community.ts).
        if frame.get("type").and_then(Value::as_str) == Some("local.input") {
            eprintln!(
                "러너가 올린 local.input 을 버린다: runner={runner_id} — 감사 바이트는 오퍼레이터 허브만 올린다"
            );
            return;
        }
        self.mux.on_runner_frame(runner_id, frame);
    }

    fn on_request(
        &self,
        runner_id: &str,
        agent_id: &str,
        req: RunnerLinkRequest,
        kind: RunnerLinkKind,
    ) -> Option<RunnerLinkResponse> {
        // 링크에서 온 「오퍼레이터만 채우는 칸」(commandFiles)은 어떤 처리보다 먼저 지운다(TS run.ts `stripLinkOnlyFields`, security 사전 2).
        let req = strip_link_only_fields(req);
        // 가로채기 — TS run.ts 의 순서(turnKeys → turnPeek → turnCommand → turnSlots). 서버로 나가지 않는다.
        if let Some(r) = lock(&self.turn_keys).maybe_handle(runner_id, &req, kind) {
            return Some(r);
        }
        // 재시도 전 임대 만료 물음 — 이 장부의 답이라 서버로 나가지 않는다.
        if let Some(r) =
            crate::turn_leases::state_reply(&self.leases, runner_id, agent_id, &req, kind)
        {
            return Some(r);
        }
        // `thread.peek` 은 hook 소켓 가드보다 먼저(TS run.ts 순서: turnKeys → turnPeek → turnCommand).
        let cause = match &req {
            RunnerLinkRequest::McpRequest { cause, .. } => cause.clone(),
            _ => None,
        };
        let (lease, bg_round) = {
            let l = lock(&self.leases);
            (
                l.lookup_for(runner_id, agent_id, cause.as_deref()),
                l.bg_round_for(runner_id, agent_id, cause.as_deref()),
            )
        };
        // R2b — 정리 회차 임대면 자격·쓰기 도구(git.credential·비밀·머지·pr.status·review.record·api.call)를 여기서 먼저
        // 거절한다. git.credential 은 서버를 거치지 않으므로 이 겹이 그 길의 경계다.
        if let Some(r) = crate::turn_bg_round::maybe_refuse(&req, bg_round, &|l| eprintln!("{l}")) {
            return Some(r);
        }
        let boxed = matches!(&req, RunnerLinkRequest::McpRequest { turn_id: Some(t), .. }
            if lock(&self.turn_keys).boxed(runner_id, t));
        if let Some(r) = crate::turn_git_credential::refuse_boxed(&req, boxed) {
            return Some(r);
        }
        // R3 — 턴 브릿지(하네스의 MCP)에서는 `inbox.poll` 을 감춘다: 불러도 여기서 거절하고, 도구 목록 답에서도 뺀다.
        // 러너 코어의 폴은 relay 링크라 걸리지 않는다. 거절은 relay 밖의 모든 링크(bridge·hook·wrapper)에 건다.
        if let Some(r) = crate::turn_tool_hide::maybe_refuse(&req, kind, &|l| eprintln!("{l}")) {
            return Some(r);
        }
        let strip_list = crate::turn_tool_hide::is_bridge_list(&req, kind);
        let get = |a: &str, p: &str| self.server_get(a, p);
        if let Some(r) = self.peek.maybe_handle(
            runner_id,
            agent_id,
            &req,
            kind,
            lease.as_ref(),
            &get,
            &|l| eprintln!("{l}"),
        ) {
            return Some(r);
        }
        // 되돌리기 어려운 명령의 기록 — 적기만 한다. 아래 「정확한 명령」의 답과 서로 모른다.
        let since = lock(&self.leases)
            .since_for(runner_id, agent_id, cause.as_deref())
            .map(|ms| std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms));
        let workspace = match &req {
            RunnerLinkRequest::McpRequest {
                turn_id: Some(t), ..
            } => lock(&self.turn_keys)
                .workspace(runner_id, t)
                .map(str::to_owned),
            _ => None,
        };
        if let Some(r) = crate::turn_command_look::maybe_handle(
            crate::turn_command_look::Looks::process(),
            &req,
            kind,
            &crate::turn_command_look::Turn {
                agent_id,
                lease: lease.as_ref(),
                workspace: workspace.as_deref(),
                since,
                server: &self.base_url,
            },
            &|repo| {
                self.merge.as_ref().is_some_and(|m| {
                    (m.pr_status.tokens.gh_user_for)(repo)
                        .is_some_and(|(_, scope)| crate::local_merge::is_merge_scope(&scope))
                })
            },
            &|| self.look_sender(agent_id),
        ) {
            return Some(r);
        }
        // 「정확한 명령」(TS turnCommand) — hook 소켓 가드·`command.check`·`permission.request`(kind=command) 파일 재기.
        let post = |a: &str, p: &str, body: String| self.server_post(a, p, body);
        let req = match crate::turn_command::maybe_handle(
            req,
            kind,
            agent_id,
            lease.as_ref(),
            &post,
            &|l| eprintln!("{l}"),
        ) {
            CommandStep::Reply(r) => return Some(r),
            CommandStep::Forward(r) => return Some(self.forward_to_server(agent_id, r, kind)),
            CommandStep::Pass(r) => r,
        };
        // lane 턴 자리 막기(TS run.ts 순서: turnCommand → laneTurnGate → turnSlots, security ⓒ·67974 a).
        let lane = self.lane.get().map(Arc::as_ref);
        let (account_pool, key_combo, pick_harness) = match crate::provider_lane_mount::gate_step(
            runner_id,
            agent_id,
            &req,
            kind,
            lane,
            &|thread| self.combo_pick(agent_id, thread),
            &self.lane_gate_log,
            &|l| eprintln!("{l}"),
        ) {
            crate::provider_lane_mount::Gate::Block(r) => return Some(r),
            crate::provider_lane_mount::Gate::Pass {
                account_pool,
                key,
                harness,
            } => (account_pool, key, harness),
        };
        // 대화형 터미널 턴의 풀 물음(CR5) — 문지기를 지난 답만 돌려준다. 칸은 세지 않는다.
        if let Some(r) = crate::provider_lane_mount::turn_pool_reply(
            &req,
            kind,
            account_pool.as_deref(),
            key_combo,
            pick_harness.as_deref(),
        ) {
            crate::turn_mix::note(&req, &r);
            return Some(r);
        }
        // 칸 잠금은 이 문장에서 놓는다 — 장부는 그 뒤에 잠근다(두 잠금을 겹쳐 쥐지 않는다).
        let slot_answer = lock(&self.slots).maybe_handle(runner_id, &req, kind);
        if let Some(r) = slot_answer {
            crate::turn_mix::note(&req, &r);
            // 풀 조합으로 지나온 턴이면 그 풀 이름을 칸 답(200)에 싣는다(CR5) — 러너는 이 턴에 그 풀을 쓴다.
            let r = crate::provider_lane_mount::with_turn_pick(
                r,
                account_pool.as_deref(),
                pick_harness.as_deref(),
            );
            return Some(match self.work_claims.get() {
                Some(claims) => crate::work_claims::on_slot_answer(claims, agent_id, &req, r),
                None => r,
            });
        }
        // lane 마운트(TS run.ts 순서: turnSlots → providerLaneMount → turnSecrets). 설정은 부를 때마다 operator.json 에서 읽는다.
        let lane_of = || lane.and_then(|p| p.lane_of(agent_id));
        let swapped = std::cell::Cell::new(false);
        // 값을 임시 열쇠로 바꾼 중계 — 주소도 이것의 것으로 바꾼다.
        let through = std::cell::RefCell::new(None);
        // 조합 물음이 고른 (임대, 중계 상태) — 뒤의 로컬 설정 줄은 다시 읽지 않고 이것을 따른다.
        let chosen = std::cell::RefCell::new(None::<(String, RelayMode)>);
        let lane_mount = |cause: &str, name: &str| -> Result<std::path::PathBuf, String> {
            let lease = lock(&self.leases).lookup_for(runner_id, agent_id, Some(cause));
            let (Some(lease), Some(root)) = (lease, self.secrets.as_ref()) else {
                return Err("no_lease".into());
            };
            // 켰는데 못 띄웠으면 값을 청하지 않고 닫는다.
            let mode = match chosen.borrow().as_ref() {
                Some((id, _)) if *id != lease.lease_id => return Err("no_lease".into()),
                Some((_, mode)) => mode.clone(),
                None => self.relay.for_lease(Some(&lease.lease_id)),
            };
            if matches!(mode, RelayMode::Failed) {
                return Err("relay_unavailable".into());
            }
            let alive = || self.lease_alive(runner_id, agent_id, cause, &lease.lease_id);
            // 중계가 켜졌으면(R1a) 서버가 준 진짜 값은 중계의 메모리로 가고, 임대 폴더에는 임시 열쇠가 쓰인다.
            let post = |p: &str, body: String| {
                let r = self.server_post(agent_id, p, body)?;
                let up = |_: &Value| lane_of().map(|l| l.base_url);
                *through.borrow_mut() = mode.relay().cloned();
                Ok(crate::model_relay::relay_answer(
                    &mode,
                    &swapped,
                    &lease.lease_id,
                    r,
                    &up,
                    &alive,
                ))
            };
            let path =
                crate::turn_secrets::mount_for(&lease, root, &post, &|l| eprintln!("{l}"), name)?;
            match lane_of() {
                Some(l) => reach_or_unmount(lane, &l.base_url, &[], path),
                None => Ok(path),
            }
        };
        // 그 턴의 실행 조합(J2c 「나」) — 임대만 서버에 보낸다. 주소·비밀은 서버가 임대의 스레드에서 고른다.
        let combo_mount = |cause: &str| -> Result<crate::turn_secrets::ComboMount, String> {
            let lease = lock(&self.leases).lookup_for(runner_id, agent_id, Some(cause));
            let (Some(lease), Some(root)) = (lease, self.secrets.as_ref()) else {
                return Err("no_lease".into());
            };
            let alive = || self.lease_alive(runner_id, agent_id, cause, &lease.lease_id);
            let post = |p: &str, body: String| {
                let r = self.server_post(agent_id, p, body)?;
                let up = |v: &Value| {
                    v.get("baseUrl")
                        .and_then(Value::as_str)
                        .and_then(crate::turn_secrets::combo_base_url_ok)
                };
                // 서버가 「이 임대는 중계로만」이라 했으면 여기서 적는다 — 이 답의 값부터, 뒤의 로컬 설정 줄까지 그 상태로 간다.
                let (asked, mode) = self.relay.for_answer(&lease.lease_id, r.0, &r.1);
                if asked && !alive() {
                    *chosen.borrow_mut() = Some((lease.lease_id.clone(), RelayMode::Failed));
                    self.relay
                        .revoke_leases(std::slice::from_ref(&lease.lease_id));
                    return Ok((409, crate::model_relay::LEASE_GONE_BODY.to_string()));
                }
                self.fetch_key_models(agent_id, &lease, &r);
                *chosen.borrow_mut() = Some((lease.lease_id.clone(), mode.clone()));
                *through.borrow_mut() = mode.relay().cloned();
                let grant = asked
                    .then(|| crate::model_relay::Grant::read(&r.1))
                    .flatten();
                let answer = crate::model_relay::relay_answer(
                    &mode,
                    &swapped,
                    &lease.lease_id,
                    r,
                    &up,
                    &alive,
                );
                // 러너가 열쇠를 받기 전이다 — 첫 요청부터 남은 양을 본다.
                if let (Some(g), Some(relay)) = (grant, mode.relay()) {
                    let to = crate::relay_usage::To {
                        server: self.base_url.clone(),
                        agent_id: agent_id.to_string(),
                    };
                    relay.granted(&lease.lease_id, &g, to);
                }
                Ok(answer)
            };
            use crate::turn_secrets::ComboMount;
            match crate::turn_secrets::mount_combo(&lease, root, &post, &|l| eprintln!("{l}"))? {
                ComboMount::Key {
                    base_url,
                    path,
                    model,
                    env,
                } => {
                    let path = reach_or_unmount(lane, &base_url, &env, path)?;
                    Ok(ComboMount::Key {
                        base_url,
                        path,
                        model,
                        env,
                    })
                }
                none => Ok(none),
            }
        };
        // 값이 임시 열쇠로 바뀐 턴만 주소도 중계 주소로 바꾼다. 꺼져 있으면 `mount` 와 같은 답이다.
        let rebase = |u: &str| match through.borrow().as_ref().filter(|_| swapped.get()) {
            Some(r) => r.local_base(u).unwrap_or_else(|| u.to_string()),
            None => u.to_string(),
        };
        if let Some(r) = crate::provider_lane_mount::mount_rebased(
            agent_id,
            &req,
            kind,
            &combo_mount,
            &lane_of,
            &lane_mount,
            &rebase,
            &|l| eprintln!("{l}"),
        ) {
            return Some(r);
        }
        // 풀 한도 알림(R4) — 그 턴 임대로 서버에 한 번 알린다. 최선 노력이라 실패는 로그 한 줄과 코드 답뿐이다.
        let limit_report =
            |cause: &str, until_ms: i64, pool: Option<&str>| -> Result<bool, String> {
                let Some(lease) = lock(&self.leases).lookup_for(runner_id, agent_id, Some(cause))
                else {
                    return Err("no_lease".into());
                };
                let post = |p: &str, body: String| self.server_post(agent_id, p, body);
                crate::turn_secrets::report_combo_limit(&lease, &post, until_ms, pool)
            };
        if let Some(r) =
            crate::provider_lane_mount::limit_report(agent_id, &req, kind, &limit_report, &|l| {
                eprintln!("{l}")
            })
        {
            return Some(r);
        }
        let unreachable = |cause: &str| -> Result<bool, String> {
            let Some(lease) = lock(&self.leases).lookup_for(runner_id, agent_id, Some(cause))
            else {
                return Err("no_lease".into());
            };
            let post = |p: &str, body: String| self.server_post(agent_id, p, body);
            crate::turn_secrets::report_unreachable(&lease, &post)
        };
        if let Some(r) = crate::provider_lane_mount::unreachable_report(
            agent_id,
            &req,
            kind,
            &unreachable,
            &|l| eprintln!("{l}"),
        ) {
            return Some(r);
        }
        let login_missing = |cause: &str| -> Result<bool, String> {
            let Some(lease) = lock(&self.leases).lookup_for(runner_id, agent_id, Some(cause))
            else {
                return Err("no_lease".into());
            };
            let post = |p: &str, body: String| self.server_post(agent_id, p, body);
            crate::turn_secrets::report_login_missing(&lease, &post)
        };
        if let Some(r) = crate::provider_lane_mount::login_missing_report(
            agent_id,
            &req,
            kind,
            &login_missing,
            &|l| eprintln!("{l}"),
        ) {
            return Some(r);
        }
        // 서버가 맡은 MCP 로그인의 턴 토큰 — 값은 임대 폴더로만 나간다.
        if let Some(t) = self.turn_mcp.get() {
            let lease_of =
                |cause: &str| lock(&self.leases).lookup_for(runner_id, agent_id, Some(cause));
            let post = |p: &str, body: String| self.server_post(agent_id, p, body);
            if let Some(r) = t.maybe_handle(
                agent_id,
                &req,
                kind,
                &self.base_url,
                &lease_of,
                self.secrets.as_ref(),
                &post,
            ) {
                return Some(r);
            }
        }
        // 비밀 도구(TS turnSecrets — run.ts 순서: turnSlots → providerLaneMount → turnSecrets). 값은 임대 폴더로만 나간다.
        // 중계가 켜졌으면 줄에 쓰는 비밀은 이 길로 꺼내지 않는다.
        let secret_post = |p: &str, body: String| {
            let lease_id = lease.as_ref().map(|l| l.lease_id.as_str());
            let mode = self.relay.for_lease(lease_id);
            let lane_name = (!mode.is_off())
                .then(|| lane_of().map(|l| l.secret_name))
                .flatten();
            crate::model_relay::guarded_reveal(
                &mode,
                lease_id,
                lane_name.as_deref(),
                p,
                body,
                &|p, body| self.server_post(agent_id, p, body),
            )
        };
        if let Some(r) = crate::turn_secrets::maybe_handle(
            &req,
            lease.as_ref(),
            self.secrets.as_ref(),
            &secret_post,
            &|| crate::runners::new_incarnation_id().unwrap_or_else(|_| "0".into()),
            &|l| eprintln!("{l}"),
        ) {
            return Some(r);
        }
        // 머지·PR 상태(TS run.ts 순서: turnSecrets → turnMerge → turnPrStatus). gh 를 부르니 runner_link 의 요청 스레드에서 돈다.
        if let Some(m) = &self.merge {
            let post = |p: &str, body: String| self.server_post(agent_id, p, body);
            let log = |l: &str| eprintln!("{l}");
            // 턴 셸의 git 자격 — 머지와 같은 줄(`merge.byScope`)의 계정. 셸 열쇠 연결에만 답하고 서버로 나가지 않는다.
            if let Some(r) = crate::turn_git_credential::maybe_handle(
                &m.pr_status.tokens,
                agent_id,
                &req,
                kind,
                lease.as_ref(),
                &log,
            ) {
                return Some(r);
            }
            // 머지 길만 장부에 적는다(TS run.ts `noteGhUse`) — `pr.status`·`api.call` 은 적지 않는다.
            let merge_post = |p: &str, body: String| {
                m.gh_ledger.note_merge_post(p, &body);
                self.server_post(agent_id, p, body)
            };
            if let Some(r) = m
                .merge
                .maybe_handle(agent_id, &req, lease.as_ref(), &merge_post, &log)
            {
                return Some(r);
            }
            if let Some(r) = m
                .pr_status
                .maybe_handle(agent_id, &req, lease.as_ref(), &post, &log)
            {
                return Some(r);
            }
            // 검토 판정 적기 — `pr.status` 와 같은 gh 길로 head·diffId·base 를 읽어 서버에 적는다.
            if let Some(r) = crate::turn_review_record::maybe_handle(
                &m.pr_status,
                agent_id,
                &req,
                lease.as_ref(),
                &post,
                &log,
            ) {
                return Some(r);
            }
            // push 래퍼의 보고 — 셸 열쇠 연결에만 답한다.
            if let Some(r) = crate::turn_git_pushed::maybe_handle(
                &m.pr_status,
                agent_id,
                &req,
                kind,
                lease.as_ref(),
                &post,
                &log,
            ) {
                return Some(r);
            }
            // 외부 API(TS run.ts 순서: turnPrStatus → turnApi). 키는 이 프로세스 메모리에만 잠깐 있다.
            if let Some(r) = m
                .api
                .maybe_handle(agent_id, &req, lease.as_ref(), &post, &log)
            {
                return Some(r);
            }
        }
        // 머지 손잡이가 없는 오퍼레이터에서도 `git.credential`·`git.pushed` 는 서버로 넘기지 않는다(위 블록이 받지 못한 경우).
        if let Some(r) = crate::turn_git_credential::refuse_unavailable(&req) {
            return Some(r);
        }
        if let Some(r) = crate::turn_git_pushed::refuse_unavailable(&req) {
            return Some(r);
        }
        // 작업 폴더 정리 보고(TS run.ts: turnApi 다음, turnUploads 앞). relay 에서만 받는다 — 판정은 owners 가 한다.
        if let Some(r) = self
            .cleanup_owners
            .get()
            .and_then(|o| o.maybe_handle(runner_id, agent_id, &req, kind))
        {
            return Some(r);
        }
        // `attachment.upload`(TS turnUploads — run.ts 가로채기의 맨 끝). 경로 판정·읽기·`/uploads` 올리기는 오퍼레이터가 한다.
        let upload = |p: &str, ct: &str, b: Vec<u8>| self.server_post_bytes(agent_id, p, ct, b);
        if let Some(r) = crate::turn_uploads::maybe_handle(
            agent_id,
            &req,
            crate::turn_uploads::UPLOAD_MAX_BYTES,
            &upload,
            &|| crate::runners::new_incarnation_id().unwrap_or_else(|_| "0".into()),
            &|l| eprintln!("{l}"),
        ) {
            return Some(r);
        }
        let resp = self.forward_to_server(agent_id, req, kind);
        Some(if strip_list {
            crate::turn_tool_hide::strip_list(resp)
        } else {
            resp
        })
    }

    fn on_close(&self, runner_id: &str) {
        eprintln!("러너 링크가 끊겼다: runner={runner_id}");
        lock(&self.slots).release_runner(runner_id);
        if let Some(o) = self.cleanup_owners.get() {
            o.release_runner(runner_id);
        }
        // 그 러너 세션의 구독자에게 끝을 알리고 잊는다.
        self.hub.forget_runner(runner_id);
    }

    /// relay 가 다시 붙었다 — 끊긴 사이 사라진 놓기 요청 때문에 상한이 조용히 줄지 않게 돌려받는다(security #1127 L1).
    fn on_relay_attach(&self, runner_id: &str) {
        lock(&self.slots).release_runner(runner_id);
        if let Some(o) = self.cleanup_owners.get() {
            o.release_runner(runner_id);
        }
    }

    fn log(&self, line: &str) {
        eprintln!("{line}");
    }
}

/// 스레드 없는 실행 조합 물음(CR5, agent id → 바라는 모드) — 빌려 띄우는 러너의 기동 모드를 정할 때 배정 조정기가 부른다.
pub type ComboBoot =
    Arc<dyn Fn(&str) -> Result<crate::assignments::ComboWant, String> + Send + Sync>;

/// 배선 한 벌. `runner_link` 는 소켓 서버(`ServerState::set_runner_link`)에, `mux` 는 서버 링크 콜백에 건다.
pub struct Bridge {
    pub mux: Arc<RelayMux>,
    pub runner_link: Arc<RunnerLinkServer>,
    /// `runner.pollStopped` 를 받을 자리 — serve 가 러너 표(`RunnerTable::note_poll_stopped`)를 건다.
    pub poll_stopped: Arc<OnceLock<PollStoppedHook>>,
    /// 작업 폴더 청소의 주인 장부를 걸 자리(s21c5-4) — serve 가 건다.
    pub cleanup_owners: Arc<OnceLock<Arc<CleanupOwners>>>,
    /// `mcp.authRejected` 를 받을 자리 — serve 가 `mcp_token_push` 를 건다.
    pub mcp_rejected: Arc<OnceLock<McpRejectedHook>>,
    /// 턴 토큰을 걸 자리 — serve 가 배정이 선 뒤 건다.
    pub turn_mcp: Arc<OnceLock<Arc<crate::turn_mcp_tokens::TurnMcpTokens>>>,
    /// 로컬 터미널 허브 — 소켓 서버(앱 구독)와 서버 프레임(`local.view`·`local.writer`)이 같은 것을 쓴다.
    pub hub: Arc<LocalTerminalHub>,
    /// API 키 연결 판정 재료를 걸 자리(op-lane) — serve 가 배정 조정기를 세운 뒤 건다. 걸기 전에는 새 턴 자리를 막는다.
    pub lane: Arc<OnceLock<Arc<dyn LanePorts>>>,
    /// 잡기 장부를 걸 자리(I2d) — serve 가 건다.
    pub work_claims: Arc<OnceLock<WorkClaimsHandle>>,
    /// 문지기와 **같은 길**(`GET /agent/exec-combo`)로 스레드 없이 묻는다(CR5). 브릿지가 사라졌으면 `unavailable`.
    pub combo_boot: ComboBoot,
}

/// 서버가 내린 로컬 직결 키를 허브에 넣는다(TS community.ts `applyLocal`). `local.view`·`local.writer` 가 아니면 false.
/// **이 커뮤니티의 세션일 때만** 받는다 — 한 서버가 다른 서버의 세션 id 로 키를 내려 남의 화면을 여는 길을 막는다:
/// 그 세션을 가진 러너가 프레임의 `runnerId` 와 같고, 그 러너의 에이전트를(인증된 링크 기준) 이 커뮤니티가 알아야 한다.
pub fn apply_local_frame(
    hub: &LocalTerminalHub,
    agent_of: &dyn Fn(&str) -> Option<String>,
    knows_agent: &dyn Fn(&str) -> bool,
    frame: &harkroom_proto::p2::ServerToOperatorFrame,
) -> bool {
    use harkroom_proto::p2::ServerToOperatorFrame as S;
    let (ty, runner_id, session_id) = match frame {
        S::LocalView {
            runner_id,
            session_id,
            ..
        } => ("local.view", runner_id, session_id),
        S::LocalWriter {
            runner_id,
            session_id,
            ..
        } => ("local.writer", runner_id, session_id),
        _ => return false,
    };
    let owned = hub.owner_of(session_id).as_deref() == Some(runner_id.as_str());
    let known = agent_of(runner_id).is_some_and(|a| knows_agent(&a));
    if !owned || !known {
        eprintln!(
            "로컬 직결 키를 버린다: {ty} session={session_id} — 이 커뮤니티의 이 러너 세션이 아니다"
        );
        return true;
    }
    match frame {
        S::LocalView {
            session_id,
            view_key,
            granted,
            ..
        } => {
            if *granted {
                hub.grant_view(session_id, view_key);
            } else {
                hub.revoke_view(session_id, view_key);
            }
        }
        S::LocalWriter {
            session_id,
            writer_key,
            r#gen,
            ..
        } => hub.grant_writer(session_id, writer_key.as_deref(), Some(*r#gen)),
        _ => {}
    }
    true
}

/// 만료 쓸기 주기(TS `turnSecrets` 의 1분 타이머와 같다).
pub const LEASE_SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// 만료된 임대를 장부에서 빼고 그 비밀 마운트 폴더를 지운다. 장부가 사라지면(`Weak`) 스레드도 끝난다.
/// 이것이 없으면 만료 임대의 폴더는 다음 임대 통지·오퍼레이터 재기동 때까지 남는다.
pub fn sweep_expired_secrets(
    leases: &Mutex<TurnLeases>,
    root: &crate::turn_secrets::SecretsRoot,
    relay: &RelayMode,
) -> usize {
    let gone = lock(leases).sweep_expired();
    relay.revoke_leases(&gone);
    for id in &gone {
        root.drop_lease(id);
    }
    gone.len()
}

/// 키를 마운트했어도 이 기기에서 모델 서버에 닿지 못하면 키 파일을 지우고 막는다 — 띄우지 않을 턴에 키를 남기지 않는다.
fn reach_or_unmount(
    lane: Option<&dyn LanePorts>,
    base_url: &str,
    env: &[(String, String)],
    path: std::path::PathBuf,
) -> Result<std::path::PathBuf, String> {
    if lane.is_none_or(|p| p.model_reachable(base_url, env)) {
        return Ok(path);
    }
    if let Err(e) = std::fs::remove_file(&path) {
        eprintln!(
            "provider-lane: 닿지 못해 키 파일을 지우다 실패 — {:?}",
            e.kind()
        );
    }
    Err(crate::model_reach::CODE.into())
}

fn spawn_lease_sweeper(
    leases: Weak<Mutex<TurnLeases>>,
    root: crate::turn_secrets::SecretsRoot,
    relay: RelayMode,
    every: std::time::Duration,
) {
    let _ = std::thread::Builder::new()
        .name("lease-sweeper".into())
        .spawn(move || {
            loop {
                std::thread::sleep(every);
                let Some(l) = leases.upgrade() else { return };
                let n = sweep_expired_secrets(&l, &root, &relay);
                if n > 0 {
                    eprintln!("turn-secrets: 만료 임대 {n}개의 마운트 폴더를 지웠다");
                }
            }
        });
}

/// 중계의 사용량 알리기 — 바뀐 것은 [`crate::relay_report::EVERY`] 마다, 끝난 임대의 것은 다음 물음 때. 못 보냈으면 다음 차례까지 쉰다.
fn spawn_usage_reporter(handler: Weak<LinkHandler>) {
    let _ = std::thread::Builder::new()
        .name("relay-usage".into())
        .spawn(move || {
            let mut last = std::time::Instant::now();
            let mut ok = true;
            loop {
                std::thread::sleep(crate::relay_report::TICK);
                let Some(h) = handler.upgrade() else { return };
                let all = last.elapsed() >= crate::relay_report::EVERY;
                if all || ok {
                    ok = h.report_usage(all);
                }
                if all {
                    last = std::time::Instant::now();
                }
            }
        });
}

// 배선 한 벌의 재료를 serve 한 곳에서만 넘긴다 — 묶음 구조체로 감싸도 읽기가 나아지지 않는다.
#[allow(clippy::too_many_arguments)]
pub fn build_bridge(
    server: Arc<dyn ServerSend>,
    transport: Arc<dyn Transport>,
    base_url: String,
    token: crate::op_token::SharedToken,
    turn_keys: Arc<Mutex<TurnKeyLedger>>,
    slots: Arc<Mutex<TurnSlots>>,
    secrets: Option<crate::turn_secrets::SecretsRoot>,
    merge: Option<MergeHandlers>,
) -> Bridge {
    let slot: Arc<OnceLock<Weak<RunnerLinkServer>>> = Arc::new(OnceLock::new());
    let hub = LocalTerminalHub::new(Box::new(HubDeps {
        runner_link: Arc::clone(&slot),
        server: Arc::clone(&server),
    }));
    let mux = Arc::new(
        RelayMux::new(Box::new(MuxDeps {
            runner_link: Arc::clone(&slot),
            server,
        }))
        .with_extra_caps(&["local-terminal"]),
    );
    let poll_stopped: Arc<OnceLock<PollStoppedHook>> = Arc::new(OnceLock::new());
    let cleanup_owners: Arc<OnceLock<Arc<CleanupOwners>>> = Arc::new(OnceLock::new());
    let mcp_rejected: Arc<OnceLock<McpRejectedHook>> = Arc::new(OnceLock::new());
    let turn_mcp: Arc<OnceLock<Arc<crate::turn_mcp_tokens::TurnMcpTokens>>> =
        Arc::new(OnceLock::new());
    let lane: Arc<OnceLock<Arc<dyn LanePorts>>> = Arc::new(OnceLock::new());
    let work_claims: Arc<OnceLock<WorkClaimsHandle>> = Arc::new(OnceLock::new());
    let leases = Arc::new(Mutex::new(TurnLeases::system()));
    let relay = crate::model_relay::process();
    let reports = secrets.is_some();
    if let Some(root) = secrets.clone() {
        spawn_lease_sweeper(
            Arc::downgrade(&leases),
            root,
            relay.clone(),
            LEASE_SWEEP_EVERY,
        );
    }
    let handler = Arc::new(LinkHandler {
        mux: Arc::clone(&mux),
        hub: Arc::clone(&hub),
        transport,
        base_url,
        token,
        turn_keys: Arc::clone(&turn_keys),
        slots,
        leases,
        peek: Arc::new(TurnPeek::system()),
        secrets,
        merge,
        poll_stopped: Arc::clone(&poll_stopped),
        cleanup_owners: Arc::clone(&cleanup_owners),
        mcp_rejected: Arc::clone(&mcp_rejected),
        turn_mcp: Arc::clone(&turn_mcp),
        lane: Arc::clone(&lane),
        work_claims: Arc::clone(&work_claims),
        lane_gate_log: GateLog::default(),
        relay,
    });
    if reports {
        spawn_usage_reporter(Arc::downgrade(&handler));
    }
    // 약한 참조로 쥔다 — 조정기(deps)가 브릿지를 붙들어 고리를 만들지 않게.
    let boot_handler = Arc::downgrade(&handler);
    let combo_boot: ComboBoot = Arc::new(move |agent_id: &str| {
        boot_handler
            .upgrade()
            .ok_or_else(|| "unavailable".to_string())?
            .combo_kind(agent_id, None)
    });
    // 턴 열쇠 장부(s21b-3a) — 하네스의 bridge·hook·wrapper 소켓이 맡긴 열쇠로 붙는다.
    let runner_link = RunnerLinkServer::new(handler, Some(turn_keys));
    let _ = slot.set(Arc::downgrade(&runner_link));
    Bridge {
        mux,
        runner_link,
        poll_stopped,
        cleanup_owners,
        mcp_rejected,
        turn_mcp,
        hub,
        lane,
        work_claims,
        combo_boot,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lease_end_retries_through_an_outage_until_the_server_answers() {
        // 12-04: 서버가 13분 503 이던 사이 끝내기를 한 번에 버려 임대가 35분 만료까지 남았다.
        let mut answers = vec![
            Ok(503),
            Err("connect refused".to_string()),
            Ok(502),
            Ok(204),
        ]
        .into_iter();
        let mut slept = Vec::new();
        let mut tries = Vec::new();
        let got = super::end_until_accepted(
            || answers.next().unwrap(),
            |d| slept.push(d.as_secs()),
            super::END_RETRY_BUDGET,
            |n, s| tries.push((n, s)),
        );
        assert_eq!(got, Some(204));
        assert_eq!(slept, vec![5, 10, 20]);
        assert_eq!(tries.len(), 3);
        assert_eq!(tries[1].1, "connect refused");
    }

    #[test]
    fn lease_end_stops_at_the_server_verdict_and_at_the_budget() {
        // 404(이미 끝남·만료)·400 은 서버 판정 — 다시 보내지 않는다.
        for s in [204u16, 404, 400, 403] {
            let mut calls = 0;
            let got = super::end_until_accepted(
                || {
                    calls += 1;
                    Ok(s)
                },
                |_| panic!("판정에는 기다리지 않는다"),
                super::END_RETRY_BUDGET,
                |_, _| {},
            );
            assert_eq!((got, calls), (Some(s), 1));
        }
        // 서버가 끝내 안 돌아오면 상한에서 멈춘다 — 간격은 60초에서 멈추고 합은 상한을 넘지 않는다.
        let mut slept = std::time::Duration::ZERO;
        let mut max = 0;
        let got = super::end_until_accepted(
            || Ok(503),
            |d| {
                slept += d;
                max = max.max(d.as_secs());
            },
            super::END_RETRY_BUDGET,
            |_, _| {},
        );
        assert_eq!(got, Some(503));
        assert!(slept <= super::END_RETRY_BUDGET);
        assert!(slept + std::time::Duration::from_secs(60) > super::END_RETRY_BUDGET);
        assert_eq!(max, 60);
    }

    use super::*;
    use crate::forward::HttpReply;
    use serde_json::json;

    /// 모드가 설정과 맞는 판정 재료 — 기존 시험은 lane 막기에 걸리지 않는다.
    struct InSync;
    impl LanePorts for InSync {
        fn mismatch(&self, _: &str, _: &str) -> bool {
            false
        }
        fn note_mode(&self, _: &str, _: bool) {}
        fn lane_of(&self, _: &str) -> Option<crate::local_agents::ProviderLane> {
            None
        }
    }
    fn lane_in_sync() -> Arc<OnceLock<Arc<dyn LanePorts>>> {
        let l: Arc<OnceLock<Arc<dyn LanePorts>>> = Arc::new(OnceLock::new());
        let _ = l.set(Arc::new(InSync));
        l
    }

    #[derive(Default)]
    struct FakeServer(Mutex<Vec<Value>>);
    impl ServerSend for FakeServer {
        fn send(&self, frame: &OperatorToServerFrame) -> bool {
            self.0
                .lock()
                .unwrap()
                .push(serde_json::to_value(frame).unwrap());
            true
        }
    }

    type Call = (String, String, Vec<(String, String)>);
    #[derive(Default)]
    struct FakeTransport(Mutex<Vec<Call>>);
    impl Transport for FakeTransport {
        fn send(
            &self,
            method: &str,
            url: &str,
            headers: &[(String, String)],
            _body: Option<Vec<u8>>,
        ) -> Result<HttpReply, String> {
            self.0
                .lock()
                .unwrap()
                .push((method.into(), url.into(), headers.to_vec()));
            // 문지기의 조합 물음(J2c 「가」)에는 조합 줄 없음으로 답한다.
            let body = if url.contains(crate::provider_lane_mount::COMBO_KIND_PATH) {
                r#"{"comboId":null,"kind":"none","accountPool":null}"#
            } else {
                r#"{"jsonrpc":"2.0","id":1,"result":{}}"#
            };
            Ok(HttpReply {
                status: 200,
                content_type: "application/json".into(),
                body: body.into(),
            })
        }
    }

    fn bridge() -> (Arc<FakeServer>, Arc<FakeTransport>, Bridge) {
        let srv = Arc::new(FakeServer::default());
        let tr = Arc::new(FakeTransport::default());
        let b = build_bridge(
            srv.clone(),
            tr.clone(),
            "https://h.example".into(),
            "op-token".into(),
            Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            Arc::new(Mutex::new(TurnSlots::new(Some(1), || 0, |_| {}))),
            None,
            None,
        );
        (srv, tr, b)
    }

    #[test]
    fn runner_local_input_is_dropped_and_other_frames_reach_server() {
        let (srv, _tr, b) = bridge();
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: Arc::new(FakeTransport::default()),
            base_url: String::new(),
            token: String::new().into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(Some(1), || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: lane_in_sync(),
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        h.on_frame(
            "r1",
            "a1",
            json!({"type":"local.input","sessionId":"s","gen":1,"bytes":2}),
        );
        assert!(
            srv.0.lock().unwrap().is_empty(),
            "러너의 local.input 은 서버로 안 간다"
        );
        h.on_frame("r1", "a1", json!({"type":"session.ended","sessionId":"s"}));
        let sent = srv.0.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["runnerId"], "r1");
    }

    #[test]
    fn hook_link_answers_only_peek_and_command_check_never_forwards() {
        let (_srv, tr, b) = bridge();
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: tr.clone(),
            base_url: "https://h.example".into(),
            token: "op-token".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(None, || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: lane_in_sync(),
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        let call = |name: &str| -> RunnerLinkRequest {
            serde_json::from_value(json!({"type":"mcp.request","id":"q","cause":"c1",
                "payload":{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}}}))
            .unwrap()
        };
        let v = |r: Option<RunnerLinkResponse>| serde_json::to_value(r.unwrap()).unwrap();
        // 임대가 없으니 peek 은 서버에 묻지 않고 빈 목록.
        let r = v(h.on_request("r1", "a1", call("thread.peek"), RunnerLinkKind::Hook));
        assert_eq!(
            r["messages"][0]["result"]["content"][0]["text"],
            r#"{"posts":[]}"#
        );
        let r = v(h.on_request("r1", "a1", call("command.check"), RunnerLinkKind::Hook));
        assert_eq!(
            r["messages"][0]["result"]["content"][0]["text"],
            r#"{"allow":false}"#
        );
        let r = v(h.on_request("r1", "a1", call("message.post"), RunnerLinkKind::Hook));
        assert_eq!(r["type"], "mcp.error");
        assert_eq!(r["status"], 403);
        let rest: RunnerLinkRequest = serde_json::from_value(
            json!({"type":"http.forward","id":"h","method":"GET","path":"/accounts"}),
        )
        .unwrap();
        let r = v(h.on_request("r1", "a1", rest, RunnerLinkKind::Hook));
        assert_eq!(r["status"], 403);
        // 브릿지에서 부른 thread.peek 은 hook_only.
        let r = v(h.on_request("r1", "a1", call("thread.peek"), RunnerLinkKind::Bridge));
        assert!(
            r["messages"][0]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("hook_only")
        );
        assert!(
            tr.0.lock().unwrap().is_empty(),
            "hook 소켓 요청은 서버로 안 나간다"
        );
    }

    #[test]
    fn request_forwards_as_expected_agent_with_operator_token() {
        let (_srv, tr, b) = bridge();
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: tr.clone(),
            base_url: "https://h.example".into(),
            token: "op-token".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(None, || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: lane_in_sync(),
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        let req: RunnerLinkRequest = serde_json::from_value(json!({
            "type":"mcp.request","id":"q1","payload":{"jsonrpc":"2.0","id":1,"method":"x"}
        }))
        .unwrap();
        let res = h
            .on_request("r1", "agent-x", req, RunnerLinkKind::Relay)
            .expect("배선돼 있으면 답이 있다");
        let v = serde_json::to_value(&res).unwrap();
        assert_eq!(v["id"], "q1");
        let calls = tr.0.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].1.starts_with("https://h.example/"));
        let hdr = |k: &str| {
            calls[0]
                .2
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(k))
                .map(|(_, v)| v.clone())
        };
        assert_eq!(hdr("authorization").as_deref(), Some("Bearer op-token"));
        assert!(
            calls[0].2.iter().any(|(_, v)| v == "agent-x"),
            "에이전트 id 는 expect 가 적은 값으로 실린다: {:?}",
            calls[0].2
        );
    }

    // 뒤쪽 command.check 는 `/` 경로 파일을 잰다 — Windows 경로는 판정에서 거절된다(turn_command 의 windows 시험).
    #[cfg(unix)]
    #[test]
    fn forged_command_files_are_stripped_and_command_check_goes_to_match_with_lease() {
        let (_srv, tr, b) = bridge();
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: tr.clone(),
            base_url: "https://h.example".into(),
            token: "op-token".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(None, || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: lane_in_sync(),
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        // 링크가 미리 채운 commandFiles 는 서버 머리에 실리지 않는다(사전 2).
        let req: RunnerLinkRequest = serde_json::from_value(json!({
            "type":"mcp.request","id":"q1","cause":"c1","commandFiles":"Zm9yZ2Vk",
            "payload":{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"message.post","arguments":{}}}
        }))
        .unwrap();
        h.on_request("r1", "a1", req, RunnerLinkKind::Bridge)
            .unwrap();
        {
            let calls = tr.0.lock().unwrap();
            assert!(calls[0].1.ends_with("/mcp"));
            assert!(
                !calls[0]
                    .2
                    .iter()
                    .any(|(n, _)| n == crate::forward::COMMAND_FILES_HEADER)
            );
        }
        // 임대가 있으면 hook 의 command.check 가 match 로 간다(오퍼레이터 자체 요청, 그 에이전트 자격).
        let dir = std::env::temp_dir().join(format!("brcc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let k = std::fs::canonicalize(&dir).unwrap().join("k");
        std::fs::write(&k, "x").unwrap();
        lock(&h.leases).note("r1", "a1", "c1", "L1", "T1", "2099-01-01T00:00:00.000Z");
        let cmd = format!("kubectl --kubeconfig {} --context rc get pods", k.display());
        let req: RunnerLinkRequest = serde_json::from_value(json!({
            "type":"mcp.request","id":"q2","cause":"c1",
            "payload":{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"command.check","arguments":{"command":cmd}}}
        }))
        .unwrap();
        h.on_request("r1", "a1", req, RunnerLinkKind::Hook).unwrap();
        let calls = tr.0.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].0, "POST");
        assert_eq!(calls[1].1, "https://h.example/agent/command-grants/match");
        assert!(calls[1].2.iter().any(|(_, v)| v == "a1"));
    }

    #[test]
    fn mux_sees_runner_link_without_strong_cycle() {
        let (_srv, _tr, b) = bridge();
        let input = harkroom_proto::p2::ServerToOperatorFrame::PtyInput {
            runner_id: "r9".into(),
            session_id: "s".into(),
            bytes: "eA==".into(),
        };
        assert!(!b.mux.on_server_frame(&input), "붙지 않은 러너로는 안 간다");
        let weak = Arc::downgrade(&b.runner_link);
        drop(b);
        assert!(weak.upgrade().is_none(), "러너 링크가 고리로 새지 않는다");
    }

    fn fwd(path: &str, body: Value) -> RunnerLinkRequest {
        RunnerLinkRequest::HttpForward {
            id: "q".into(),
            method: "POST".into(),
            path: path.into(),
            body: Some(body.to_string()),
            body_base64: None,
            content_type: Some("application/json".into()),
        }
    }

    fn status_of(r: Option<RunnerLinkResponse>) -> u16 {
        match r.expect("answered") {
            RunnerLinkResponse::HttpResponse { status, .. } => status,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn turn_keys_and_slots_are_answered_locally_not_forwarded() {
        let tr = Arc::new(FakeTransport::default());
        let (_srv, _tr0, b) = bridge();
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: tr.clone(),
            base_url: "https://h.example".into(),
            token: "t".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(Some(1), || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: lane_in_sync(),
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        let keys = json!({"turnId":"t1","keys":{"bridge":"a".repeat(64),"shell":"b".repeat(64)}});
        assert_eq!(
            status_of(h.on_request(
                "r1",
                "a1",
                fwd("/agent/turn-keys", keys),
                RunnerLinkKind::Relay
            )),
            200
        );
        assert_eq!(
            status_of(h.on_request(
                "r1",
                "a1",
                fwd("/agent/turn-slots", json!({"key":"k1"})),
                RunnerLinkKind::Relay
            )),
            200
        );
        assert_eq!(
            status_of(h.on_request(
                "r2",
                "a2",
                fwd("/agent/turn-slots", json!({"key":"k1"})),
                RunnerLinkKind::Relay
            )),
            409
        );
        // 하네스 소켓은 자리를 못 잡는다.
        assert_eq!(
            status_of(h.on_request(
                "r1",
                "a1",
                fwd("/agent/turn-slots", json!({"key":"k2"})),
                RunnerLinkKind::Bridge
            )),
            403
        );
        // 서버에는 문지기의 조합 물음(J2c 「가」, relay 의 턴 칸마다 한 번)만 나갔다 — 턴 열쇠·칸 자체는 안 나간다.
        assert!(
            tr.0.lock()
                .unwrap()
                .iter()
                .all(|(m, u, _)| m == "GET" && u.starts_with("https://h.example/agent/exec-combo")),
            "nothing but the combo question reached the server"
        );
        // relay 가 다시 붙으면 그 러너의 자리를 돌려받는다.
        h.on_relay_attach("r1");
        assert_eq!(
            status_of(h.on_request(
                "r2",
                "a2",
                fwd("/agent/turn-slots", json!({"key":"k1"})),
                RunnerLinkKind::Relay
            )),
            200
        );
        // 끊기면 돌려받는다.
        h.on_close("r2");
        assert_eq!(lock(&h.slots).in_use(), 0);
        // 나머지는 그대로 서버로 넘긴다.
        h.on_request(
            "r1",
            "a1",
            fwd("/agent/activity", json!({})),
            RunnerLinkKind::Relay,
        );
        // 조합 물음(GET)을 빼면 넘어간 것은 이 하나다.
        let forwarded =
            tr.0.lock()
                .unwrap()
                .iter()
                .filter(|(m, _, _)| m != "GET")
                .count();
        assert_eq!(forwarded, 1);
    }

    /// security #1906 ③ — `runner.pollStopped` 은 링크 세션의 인증된 runner id 로만 러너 표에 간다. 서버로는 안 간다.
    /// 러너의 `mcp.authRejected` 는 세션의 에이전트 id 로 OAuth 쪽에 간다 — 서버로는 나가지 않는다.
    #[test]
    fn mcp_auth_rejected_reaches_the_hook_with_the_session_agent() {
        let (srv, tr, b) = bridge();
        let got: Arc<Mutex<Vec<McpRejected>>> = Arc::default();
        let g = Arc::clone(&got);
        let _ = b
            .mcp_rejected
            .set(Box::new(move |r| g.lock().unwrap().push(r)));
        let h = b.runner_link.handler();
        let many: Vec<String> = (0..40).map(|i| format!("m{i}")).collect();
        // 이름 규칙(32자)을 넘는 것은 대기열에 싣지 않는다 — 그런 이름만 있으면 부르지도 않는다.
        let long = "x".repeat(33);
        for servers in [json!([long]), json!([long, "s", "s", "t"]), json!(many)] {
            h.on_notice(
                "r1",
                "a1",
                json!({"type":"mcp.authRejected","servers":servers,"turnStartedAtMs":1234,"agentId":"a-other"}),
            );
        }
        let got = got.lock().unwrap();
        assert_eq!(
            got[0],
            McpRejected {
                agent_id: "a1".into(),
                servers: vec!["s".into(), "t".into()],
                turn_started_at_ms: 1234.0,
            }
        );
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].servers.len(), MAX_REJECTED_PER_NOTICE);
        assert!(srv.0.lock().unwrap().is_empty());
        assert!(tr.0.lock().unwrap().is_empty());
    }

    #[test]
    fn poll_stopped_goes_to_runner_table_with_session_runner_id_only() {
        let (srv, tr, b) = bridge();
        type Got = Vec<(String, String, Vec<i64>, Vec<i64>)>;
        let got: Arc<Mutex<Got>> = Arc::default();
        let sink = Arc::clone(&got);
        let hook = Arc::new(OnceLock::new());
        let _ = hook.set(Box::new(move |a: &str, r: &str, h: &[i64], d: &[i64]| {
            sink.lock()
                .unwrap()
                .push((a.into(), r.into(), h.to_vec(), d.to_vec()))
        }) as PollStoppedHook);
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: tr.clone(),
            base_url: String::new(),
            token: String::new().into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(None, || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: hook,
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: lane_in_sync(),
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        // 본문에 다른 runnerId 를 실어도 세션 id(r1)로 간다.
        h.on_notice(
            "r1",
            "a1",
            json!({"type":"runner.pollStopped","holding":[4,5],"done":[6],"runnerId":"r-other"}),
        );
        assert_eq!(
            got.lock().unwrap().clone(),
            vec![("a1".to_string(), "r1".to_string(), vec![4, 5], vec![6])]
        );
        assert!(srv.0.lock().unwrap().is_empty());
        assert!(tr.0.lock().unwrap().is_empty());
    }

    #[test]
    fn lease_notices_fill_ledger_and_end_renew_go_to_server() {
        let tr = Arc::new(FakeTransport::default());
        let (_srv, _tr0, b) = bridge();
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: tr.clone(),
            base_url: "https://h.example/".into(),
            token: "op".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(None, || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: lane_in_sync(),
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        h.on_notice(
            "r1",
            "a1",
            json!({"type":"secret.lease","cause":"c1","leaseId":"L1","token":"tk","expiresAt":"2026-11-11T02:00:00.000Z"}),
        );
        let l = lock(&h.leases)
            .lookup_for("r1", "a1", Some("c1"))
            .expect("임대");
        assert_eq!(l.lease_id, "L1");
        // 늘리기 — 가짜 서버는 expiresAt 이 없는 200 을 준다 → 만료는 그대로.
        let hb = lock(&h.leases).heartbeat("r1", "c1").unwrap();
        h.clone_for_io().run_lease_call("r1", "c1", &hb, true);
        let end = lock(&h.leases).ended("r1", "c1").unwrap();
        h.clone_for_io().run_lease_call("r1", "c1", &end, false);
        let calls = tr.0.lock().unwrap();
        assert_eq!(calls[0].1, "https://h.example/agent/turn-leases/L1/renew");
        assert_eq!(calls[1].1, "https://h.example/agent/turn-leases/L1/end");
        assert!(
            calls[1]
                .2
                .iter()
                .any(|(k, v)| k == "x-harkroom-agent" && v == "a1")
        );
        assert!(lock(&h.leases).is_empty());
        // 모르는 통지·빈 cause 는 장부를 건드리지 않는다.
        h.on_notice(
            "r1",
            "a1",
            json!({"type":"secret.leaseEnded","cause":"nope"}),
        );
        assert_eq!(calls.len(), 2);
    }

    /// V10c — 「밀려남」 답만 러너를 접게 한다. 만료·옛 서버의 404, 다른 상태, 깨진 본문은 아니다.
    #[test]
    fn only_the_superseded_answer_folds_the_runner() {
        let b = r#"{"error":{"code":"lease_superseded","message":"m"}}"#;
        assert!(lease_superseded(404, b));
        assert!(!lease_superseded(409, b) && !lease_superseded(200, b));
        assert!(!lease_superseded(
            404,
            r#"{"error":{"code":"lease_not_found"}}"#
        ));
        assert!(!lease_superseded(404, "lease_superseded") && !lease_superseded(404, ""));
    }

    /// V10c — 늘리기가 「밀려남」이면 그 러너에게만, 임대 id·원인만 실은 통지가 간다(토큰 없음).
    #[test]
    fn superseded_renew_notifies_that_runner_without_the_token() {
        struct Gone;
        impl Transport for Gone {
            fn send(
                &self,
                _m: &str,
                _u: &str,
                _h: &[(String, String)],
                _b: Option<Vec<u8>>,
            ) -> Result<HttpReply, String> {
                Ok(HttpReply {
                    status: 404,
                    content_type: "application/json".into(),
                    body: r#"{"error":{"code":"lease_superseded","message":"m"}}"#.into(),
                })
            }
        }
        #[derive(Default)]
        struct Sent(Arc<Mutex<Vec<(String, Value)>>>);
        impl RelayMuxDeps for Sent {
            fn send_to_runner(&self, r: &str, f: &Value) -> bool {
                self.0.lock().unwrap().push((r.into(), f.clone()));
                true
            }
            fn is_linked(&self, _r: &str) -> bool {
                true
            }
            fn send_to_server(&self, _f: &OperatorToServerFrame) -> bool {
                true
            }
            fn log(&self, _l: &str) {}
        }
        let sent = Arc::new(Mutex::new(Vec::new()));
        let leases = Arc::new(Mutex::new(TurnLeases::new(|| 0)));
        lock(&leases).note("r1", "a1", "c1", "L1", "tk", "2026-11-11T02:00:00.000Z");
        let hb = lock(&leases).heartbeat("r1", "c1").unwrap();
        LeaseIo {
            transport: Arc::new(Gone),
            base_url: "https://h.example".into(),
            token: "op".into(),
            leases,
            mux: Arc::new(RelayMux::new(Box::new(Sent(Arc::clone(&sent))))),
        }
        .run_lease_call("r1", "c1", &hb, true);
        assert_eq!(
            sent.lock().unwrap().clone(),
            vec![(
                "r1".to_string(),
                json!({"type":"lease.superseded","cause":"c1","leaseId":"L1"})
            )]
        );
    }

    /// R2b — 정리 회차 임대(`bgRound`)면 git.credential·비밀·머지 도구를 서버로 내보내기 전에 거절한다. 보통 임대는 그대로.
    #[test]
    fn bg_round_lease_refuses_operator_tools_before_server() {
        let tr = Arc::new(FakeTransport::default());
        let (_srv, _tr0, b) = bridge();
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: tr.clone(),
            base_url: "https://h.example/".into(),
            token: "op".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(None, || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: lane_in_sync(),
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        let tool = |cause: &str, name: &str| RunnerLinkRequest::McpRequest {
            id: "q1".into(),
            payload: json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": name, "arguments": {"host": "github.com", "path": "o/r"}}}),
            cause: Some(cause.into()),
            cwd: None,
            turn_id: None,
            command_files: None,
        };
        let code_of = |r: Option<RunnerLinkResponse>| -> String {
            let Some(RunnerLinkResponse::McpResponse { messages, .. }) = r else {
                panic!("{r:?}");
            };
            let t = messages[0]["result"]["content"][0]["text"]
                .as_str()
                .unwrap();
            let v: Value = serde_json::from_str(t).unwrap();
            v["error"]["code"].as_str().unwrap_or("").to_string()
        };
        h.on_notice(
            "r1",
            "a1",
            json!({"type":"secret.lease","cause":"round","leaseId":"L1","token":"tk","expiresAt":"2099-01-01T00:00:00.000Z","bgRound":true}),
        );
        h.on_notice(
            "r1",
            "a1",
            json!({"type":"secret.lease","cause":"plain","leaseId":"L2","token":"tk","expiresAt":"2099-01-01T00:00:00.000Z"}),
        );
        let wrapper = RunnerLinkKind::Wrapper;
        for name in [
            "git.credential",
            "secret.mount",
            "repo.merge",
            "pr.status",
            "review.record",
        ] {
            assert_eq!(
                code_of(h.on_request("r1", "a1", tool("round", name), wrapper)),
                crate::turn_bg_round::CODE,
                "{name}"
            );
        }
        // 다른 에이전트가 같은 부름 열쇠를 써도 그 임대의 표지를 빌리지 않는다(임대가 없어 각 도구의 답).
        assert_ne!(
            code_of(h.on_request("r1", "a2", tool("round", "git.credential"), wrapper)),
            crate::turn_bg_round::CODE
        );
        // 보통 임대 — 이 오퍼레이터엔 머지 손잡이가 없으니 git.credential 은 원래 답(`unavailable`).
        assert_eq!(
            code_of(h.on_request("r1", "a1", tool("plain", "git.credential"), wrapper)),
            "unavailable"
        );
        // 샌드박스 턴 — 장부에 적힌 턴이면 거절하고, 같은 부름의 다른 턴은 그대로다.
        for (turn, n, boxed) in [("in", 1u8, true), ("out", 3, false)] {
            let body = json!({"turnId": turn, "boxed": boxed,
                "keys": {"bridge": format!("{n:064x}"), "shell": format!("{:064x}", n + 1)}});
            let req = RunnerLinkRequest::HttpForward {
                id: "k".into(),
                method: "POST".into(),
                path: crate::turn_keys::TURN_KEYS_PATH.into(),
                body: Some(body.to_string()),
                body_base64: None,
                content_type: None,
            };
            h.on_request("r1", "a1", req, RunnerLinkKind::Relay);
        }
        for (turn, want) in [
            ("in", crate::turn_git_credential::BOXED_CODE),
            ("out", "unavailable"),
            ("gone", crate::turn_git_credential::BOXED_CODE),
        ] {
            let mut req = tool("plain", "git.credential");
            if let RunnerLinkRequest::McpRequest { turn_id, .. } = &mut req {
                *turn_id = Some(turn.into());
            }
            assert_eq!(code_of(h.on_request("r1", "a1", req, wrapper)), want);
        }
        // 회차 거절은 서버로 나가지 않는다.
        assert!(tr.0.lock().unwrap().is_empty());
    }

    /// 비밀 꺼내기(`/agent/secrets/reveal`)에 값을 주는 가짜 서버.
    #[cfg_attr(windows, allow(dead_code))]
    #[derive(Default)]
    struct RevealTransport(Mutex<Vec<String>>);
    impl Transport for RevealTransport {
        fn send(
            &self,
            _method: &str,
            url: &str,
            _headers: &[(String, String)],
            _body: Option<Vec<u8>>,
        ) -> Result<HttpReply, String> {
            self.0.lock().unwrap().push(url.into());
            let body = if url.ends_with("/agent/secrets/reveal") {
                // "sk-lane-value"
                r#"{"secret":{"id":"sec-1","name":"lane-key","kind":"text","version":1},"valueBase64":"c2stbGFuZS12YWx1ZQ=="}"#
            } else if url.ends_with(crate::turn_secrets::COMBO_CREDENTIAL_PATH)
                || url.contains("/agent/exec-combo?")
                || url.ends_with(crate::provider_lane_mount::COMBO_KIND_PATH)
            {
                // 조합 줄이 없는 스레드 — 로컬 설정 길로 간다.
                r#"{"comboId":null,"kind":"none","accountPool":null}"#
            } else {
                "{}"
            };
            Ok(HttpReply {
                status: 200,
                content_type: "application/json".into(),
                body: body.into(),
            })
        }
    }

    #[cfg_attr(windows, allow(dead_code))]
    struct TestLane {
        mismatch: std::sync::atomic::AtomicBool,
        noted: Mutex<Vec<(String, bool)>>,
        unreachable: std::sync::atomic::AtomicBool,
    }
    impl LanePorts for TestLane {
        fn model_reachable(&self, base_url: &str, _: &[(String, String)]) -> bool {
            assert_eq!(base_url, "https://g.example.com/anthropic");
            !self.unreachable.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn mismatch(&self, _: &str, _: &str) -> bool {
            self.mismatch.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn note_mode(&self, runner_id: &str, on: bool) {
            self.noted.lock().unwrap().push((runner_id.into(), on));
        }
        fn lane_of(&self, _: &str) -> Option<crate::local_agents::ProviderLane> {
            Some(crate::local_agents::ProviderLane {
                base_url: "https://g.example.com/anthropic".into(),
                secret_name: "lane-key".into(),
            })
        }
    }

    #[cfg(unix)]
    /// op-lane: 사슬 순서(막기 → 자리 → 마운트)·값은 임대 폴더 0600 파일로만·턴 끝에 폴더째 지움(security 67974 a·c).
    #[test]
    fn lane_gate_and_mount_run_locally_and_turn_end_drops_the_key_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hk-lane-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tr = Arc::new(RevealTransport::default());
        let (_srv, _tr0, b) = bridge();
        let lane = Arc::new(TestLane {
            mismatch: std::sync::atomic::AtomicBool::new(true),
            noted: Mutex::new(Vec::new()),
            unreachable: std::sync::atomic::AtomicBool::new(false),
        });
        let cell: Arc<OnceLock<Arc<dyn LanePorts>>> = Arc::new(OnceLock::new());
        let _ = cell.set(lane.clone());
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: tr.clone(),
            base_url: "https://h.example".into(),
            token: "op".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(Some(1), || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: Some(crate::turn_secrets::SecretsRoot { root: dir.clone() }),
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: cell,
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        let relay = RunnerLinkKind::Relay;
        // 러너가 알린 모드는 조정기로 간다.
        h.on_notice("r1", "a1", json!({"type":"providerLane.mode","on":true}));
        assert_eq!(*lane.noted.lock().unwrap(), vec![("r1".to_string(), true)]);
        // 모드가 다르면 새 턴 자리는 409 이고 자리를 잡지 않는다(상한 1 이 그대로 남는다).
        let take = fwd("/agent/turn-slots", json!({"key":"k1"}));
        assert_eq!(
            status_of(h.on_request("r1", "a1", take.clone(), relay)),
            409
        );
        lane.mismatch
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(status_of(h.on_request("r1", "a1", take, relay)), 200);
        // 마운트 — 임대가 없으면 409 no_lease, 서버로 넘기지 않는다.
        let m = fwd("/agent/provider-lane/mount", json!({"cause":"c1"}));
        assert_eq!(status_of(h.on_request("r1", "a1", m.clone(), relay)), 409);
        // 브릿지 소켓은 403.
        assert_eq!(
            status_of(h.on_request("r1", "a1", m.clone(), RunnerLinkKind::Bridge)),
            403
        );
        // 임대가 서면 값은 <root>/<lease>/<secret id> 0600 파일로, 응답은 주소·경로뿐.
        h.on_notice(
            "r1",
            "a1",
            json!({"type":"secret.lease","cause":"c1","leaseId":"L1","token":"tk","expiresAt":"2099-01-01T00:00:00.000Z"}),
        );
        let body = match h.on_request("r1", "a1", m, relay) {
            Some(RunnerLinkResponse::HttpResponse {
                status: 200, body, ..
            }) => body,
            other => panic!("{other:?}"),
        };
        assert!(
            !body.contains("sk-lane-value"),
            "값이 응답에 실렸다: {body}"
        );
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["lane"]["baseUrl"], "https://g.example.com/anthropic");
        let path = std::path::PathBuf::from(v["lane"]["path"].as_str().unwrap());
        assert_eq!(path, dir.join("L1").join("sec-1"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "sk-lane-value");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // 남의 에이전트로는 그 임대를 못 쓴다.
        let other = fwd("/agent/provider-lane/mount", json!({"cause":"c1"}));
        assert_eq!(status_of(h.on_request("r1", "a2", other, relay)), 409);
        // 서버에는 조합 물음과 reveal 만 나갔다(마운트 길 자체는 안 나간다). 조합 물음이 먼저다.
        let urls = tr.0.lock().unwrap().clone();
        assert_eq!(
            urls,
            vec![
                // 문지기가 턴 칸마다 조합 종류를 묻는다(열쇠가 uuid 꼴이 아니라 스레드 없이).
                "https://h.example/agent/exec-combo".to_string(),
                "https://h.example/agent/exec-combo".to_string(),
                format!(
                    "https://h.example{}",
                    crate::turn_secrets::COMBO_CREDENTIAL_PATH
                ),
                "https://h.example/agent/secrets/reveal".to_string(),
            ]
        );
        // 이 기기에서 모델 서버에 닿지 못하면 502 이고 키 파일을 남기지 않는다. 답에 주소가 없다.
        lane.unreachable
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let again = fwd("/agent/provider-lane/mount", json!({"cause":"c1"}));
        match h.on_request("r1", "a1", again, relay) {
            Some(RunnerLinkResponse::HttpResponse {
                status: 502, body, ..
            }) => {
                assert!(body.contains("model_unreachable"), "{body}");
                assert!(!body.contains("example.com"), "{body}");
            }
            other => panic!("{other:?}"),
        }
        assert!(!path.exists(), "띄우지 않을 턴의 키 파일이 남았다");
        // 닿지 못함·로그인 없음 알림 — relay 만, 임대가 있는 부름만. 서버가 적었다고 하지 않으면 marked=false 다.
        for path in ["/agent/model-unreachable", "/agent/login-missing"] {
            let tell = |cause: &str| fwd(path, json!({ "cause": cause }));
            assert_eq!(
                status_of(h.on_request("r1", "a1", tell("c1"), RunnerLinkKind::Bridge)),
                403
            );
            assert_eq!(status_of(h.on_request("r1", "a2", tell("c1"), relay)), 409);
            let before = tr.0.lock().unwrap().len();
            match h.on_request("r1", "a1", tell("c1"), relay) {
                Some(RunnerLinkResponse::HttpResponse {
                    status: 200, body, ..
                }) => {
                    let v: Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(v, json!({"ok": true, "marked": false}));
                }
                other => panic!("{other:?}"),
            }
            let urls = tr.0.lock().unwrap().clone();
            assert_eq!(
                urls[before..],
                [format!(
                    "https://h.example{}",
                    crate::turn_secrets::COMBO_CREDENTIAL_LIMIT_PATH
                )]
            );
        }
        // 턴 끝 — 임대 폴더째 지운다.
        h.on_notice("r1", "a1", json!({"type":"secret.leaseEnded","cause":"c1"}));
        assert!(!dir.join("L1").exists(), "턴 끝에 키 파일이 남았다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 조합 물음에 정해 둔 답을 주는 가짜 서버(CR5).
    struct KindTransport(Mutex<&'static str>);
    impl Transport for KindTransport {
        fn send(
            &self,
            _method: &str,
            _url: &str,
            _headers: &[(String, String)],
            _body: Option<Vec<u8>>,
        ) -> Result<HttpReply, String> {
            Ok(HttpReply {
                status: 200,
                content_type: "application/json".into(),
                body: self.0.lock().unwrap().to_string(),
            })
        }
    }

    /// 구독 풀 모드 러너 하나 — `team` 풀만 이 기기가 안다.
    struct SubLane;
    impl LanePorts for SubLane {
        fn mismatch(&self, _: &str, _: &str) -> bool {
            false
        }
        fn combo_gate(&self, _: &str, _: &str, want: &crate::assignments::ComboWant) -> bool {
            *want == crate::assignments::ComboWant::Key
        }
        fn pool_known(&self, _: &str, _: Option<&str>, name: &str) -> bool {
            name == "team"
        }
        fn note_mode(&self, _: &str, _: bool) {}
        fn lane_of(&self, _: &str) -> Option<crate::local_agents::ProviderLane> {
            None
        }
    }

    /// CR5 사슬: 풀 조합 스레드의 턴 칸 답(200)에 `accountPool` 이 실리고, 조합 없음·막힌 답·자리 놓기에는 없다.
    #[test]
    fn pool_combo_turn_slot_answer_carries_account_pool() {
        const THREAD: &str = "0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a40";
        let tr = Arc::new(KindTransport(Mutex::new(
            r#"{"comboId":"c1","kind":"pool","accountPool":"team"}"#,
        )));
        let (_srv, _tr0, b) = bridge();
        let cell: Arc<OnceLock<Arc<dyn LanePorts>>> = Arc::new(OnceLock::new());
        let _ = cell.set(Arc::new(SubLane));
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: tr.clone(),
            base_url: "https://h.example".into(),
            token: "op".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(Some(4), || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: cell,
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        let relay = RunnerLinkKind::Relay;
        let ask = |path: &str| {
            let req = fwd(path, json!({"key": format!("ch/{THREAD}")}));
            match h.on_request("r1", "a1", req, relay) {
                Some(RunnerLinkResponse::HttpResponse { status, body, .. }) => (
                    status,
                    serde_json::from_str::<Value>(&body).unwrap_or(Value::Null),
                ),
                other => panic!("{other:?}"),
            }
        };
        let (status, v) = ask("/agent/turn-slots");
        assert_eq!(status, 200);
        assert_eq!(v["accountPool"], "team");
        // 자리 놓기 답에는 싣지 않는다.
        let (status, v) = ask("/agent/turn-slots/release");
        assert_eq!(status, 204);
        assert!(v.get("accountPool").is_none(), "{v}");
        // 조합 없음 → 칸 없음.
        *tr.0.lock().unwrap() = r#"{"comboId":null,"kind":"none","accountPool":null}"#;
        let (status, v) = ask("/agent/turn-slots");
        assert_eq!(status, 200);
        assert!(v.get("accountPool").is_none(), "{v}");
        // 이 기기가 모르는 풀 → 409 코드만(이름 없음).
        *tr.0.lock().unwrap() = r#"{"comboId":"c2","kind":"pool","accountPool":"stranger"}"#;
        let (status, v) = ask("/agent/turn-slots");
        assert_eq!(status, 409);
        assert_eq!(v, json!({"error": {"code": "combo_pool_unknown"}}));
        // 키 조합 → 구독 풀 러너는 막힌다(칸 없음).
        *tr.0.lock().unwrap() = r#"{"comboId":"c3","kind":"key","accountPool":null}"#;
        let (status, v) = ask("/agent/turn-slots");
        assert_eq!(status, 409);
        assert!(v.get("accountPool").is_none(), "{v}");

        // 대화형 터미널 턴의 풀 물음 — 같은 문지기를 지나고 칸은 잡지 않는다.
        let held = || lock(&h.slots).in_use();
        let before = held();
        let (status, v) = ask("/agent/turn-pool");
        assert_eq!(
            (status, &v),
            (409, &json!({"error": {"code": "lane_pending"}}))
        );
        *tr.0.lock().unwrap() = r#"{"comboId":"c2","kind":"pool","accountPool":"stranger"}"#;
        let (status, v) = ask("/agent/turn-pool");
        assert_eq!(status, 409);
        assert_eq!(v, json!({"error": {"code": "combo_pool_unknown"}}));
        *tr.0.lock().unwrap() = r#"{"comboId":"c1","kind":"pool","accountPool":"team"}"#;
        let (status, v) = ask("/agent/turn-pool");
        assert_eq!(status, 200);
        assert_eq!(v, json!({"kind": "pool", "accountPool": "team"}));
        *tr.0.lock().unwrap() = r#"{"comboId":null,"kind":"none","accountPool":null}"#;
        let (status, v) = ask("/agent/turn-pool");
        assert_eq!((status, v), (200, json!({"kind": "local"})));
        assert_eq!(held(), before, "풀 물음은 턴 칸을 잡지 않는다");
        // relay 가 아닌 소켓의 물음은 답하지 않는다(서버로도 안 나간다).
        let req = fwd("/agent/turn-pool", json!({"key": format!("ch/{THREAD}")}));
        match h.on_request("r1", "a1", req, RunnerLinkKind::Bridge) {
            Some(RunnerLinkResponse::HttpResponse { status, .. }) => assert_eq!(status, 403),
            other => panic!("{other:?}"),
        }
    }

    /// 키 조합 스레드라고 답하는 가짜 서버(J2c 「가」·「나」). 받은 요청을 그대로 적어 둔다.
    #[derive(Default)]
    struct ComboTransport(Mutex<Vec<ComboCall>>);
    /// (메서드, 주소, 머리말, 본문)
    type ComboCall = (String, String, Vec<(String, String)>, String);
    impl Transport for ComboTransport {
        fn send(
            &self,
            method: &str,
            url: &str,
            headers: &[(String, String)],
            body: Option<Vec<u8>>,
        ) -> Result<HttpReply, String> {
            self.0.lock().unwrap().push((
                method.into(),
                url.into(),
                headers.to_vec(),
                String::from_utf8(body.unwrap_or_default()).unwrap(),
            ));
            let body = if url.ends_with(crate::turn_secrets::COMBO_CREDENTIAL_PATH) {
                // "sk-combo-value"
                r#"{"comboId":"c1","kind":"key","baseUrl":"https://combo.example.com/v1","secret":{"id":"sec-9","name":"combo-key","kind":"text","version":1},"valueBase64":"c2stY29tYm8tdmFsdWU="}"#
            } else {
                r#"{"comboId":"c1","kind":"key","accountPool":null}"#
            };
            Ok(HttpReply {
                status: 200,
                content_type: "application/json".into(),
                body: body.into(),
            })
        }
    }

    /// 러너 모드(`lane`)와 조합을 견주는 판정 재료 — 막은 물음을 적어 둔다. 로컬 설정은 없다.
    struct ComboLane {
        lane: std::sync::atomic::AtomicBool,
        blocked: Mutex<Vec<crate::assignments::ComboWant>>,
    }
    impl LanePorts for ComboLane {
        fn mismatch(&self, _: &str, _: &str) -> bool {
            false
        }
        fn combo_gate(&self, _: &str, _: &str, want: &crate::assignments::ComboWant) -> bool {
            let lane = self.lane.load(std::sync::atomic::Ordering::SeqCst);
            let block = match want {
                crate::assignments::ComboWant::Local => false,
                crate::assignments::ComboWant::Key => !lane,
                crate::assignments::ComboWant::Pool(_) => lane,
            };
            if block {
                self.blocked.lock().unwrap().push(want.clone());
            }
            block
        }
        fn note_mode(&self, _: &str, _: bool) {}
        fn lane_of(&self, _: &str) -> Option<crate::local_agents::ProviderLane> {
            None
        }
    }

    /// J2c-2 사슬: 키 조합 스레드의 턴 칸은 구독 풀 러너에게 409(자리 안 잡음)이고, 키 모드 러너는 지나가 그 턴 임대로
    /// 조합 키를 받는다. 서버에는 스레드 id 물음과 임대뿐 — 값은 임대 폴더에만 있고 턴 끝에 지워진다(security N3·N4).
    #[test]
    fn combo_key_thread_blocks_pool_runner_then_mounts_for_key_runner() {
        const THREAD: &str = "0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a40";
        let dir = std::env::temp_dir().join(format!("hk-combo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tr = Arc::new(ComboTransport::default());
        let (_srv, _tr0, b) = bridge();
        let lane = Arc::new(ComboLane {
            lane: std::sync::atomic::AtomicBool::new(false),
            blocked: Mutex::new(Vec::new()),
        });
        let cell: Arc<OnceLock<Arc<dyn LanePorts>>> = Arc::new(OnceLock::new());
        let _ = cell.set(lane.clone());
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: tr.clone(),
            base_url: "https://h.example".into(),
            token: "op".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(Some(1), || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: Some(crate::turn_secrets::SecretsRoot { root: dir.clone() }),
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: cell,
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        let relay = RunnerLinkKind::Relay;
        let take = fwd("/agent/turn-slots", json!({"key": format!("ch/{THREAD}")}));
        // 구독 풀 러너 — 409 lane_pending.
        match h.on_request("r1", "a1", take.clone(), relay) {
            Some(RunnerLinkResponse::HttpResponse {
                status: 409, body, ..
            }) => {
                let v: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(v["error"]["code"], "lane_pending");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            *lane.blocked.lock().unwrap(),
            vec![crate::assignments::ComboWant::Key]
        );
        // 물음은 그 스레드 id 로, 에이전트 자격으로 한 번 나갔다.
        {
            let calls = tr.0.lock().unwrap();
            assert_eq!(calls.len(), 1);
            let (m, u, hd, _) = &calls[0];
            assert_eq!(m, "GET");
            assert_eq!(
                u,
                &format!("https://h.example/agent/exec-combo?threadRootId={THREAD}")
            );
            assert!(
                hd.iter()
                    .any(|(k, v)| k == crate::forward::AGENT_HEADER && v == "a1")
            );
        }
        // 키 모드로 다시 뜬 러너 — 지나간다. 앞 409 가 자리를 잡지 않았으니 상한 1 안에 든다.
        lane.lane.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(status_of(h.on_request("r2", "a1", take, relay)), 200);
        // 그 턴 임대로 조합 키를 받는다 — 로컬 설정이 없어도 된다.
        h.on_notice(
            "r2",
            "a1",
            json!({"type":"secret.lease","cause":"c1","leaseId":"L1","token":"tk","expiresAt":"2099-01-01T00:00:00.000Z"}),
        );
        // 러너가 본문에 끼운 조합·주소·비밀 이름은 읽지 않는다.
        let m = fwd(
            "/agent/provider-lane/mount",
            json!({"cause":"c1","comboId":"evil","baseUrl":"https://evil.example.com","secretName":"other"}),
        );
        let body = match h.on_request("r2", "a1", m.clone(), relay) {
            Some(RunnerLinkResponse::HttpResponse {
                status: 200, body, ..
            }) => body,
            other => panic!("{other:?}"),
        };
        assert!(!body.contains("sk-combo-value"), "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["lane"]["baseUrl"], "https://combo.example.com/v1");
        let path = std::path::PathBuf::from(v["lane"]["path"].as_str().unwrap());
        assert_eq!(path, dir.join("L1").join("sec-9"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "sk-combo-value");
        {
            let calls = tr.0.lock().unwrap();
            let (m, u, _, sent) = calls.last().unwrap();
            assert_eq!(m, "POST");
            assert!(u.ends_with(crate::turn_secrets::COMBO_CREDENTIAL_PATH));
            let sent: Value = serde_json::from_str(sent).unwrap();
            assert_eq!(sent["leaseId"], "L1");
            let keys: Vec<&String> = sent.as_object().unwrap().keys().collect();
            assert!(
                !keys
                    .iter()
                    .any(|k| ["comboId", "baseUrl", "secretName"].contains(&k.as_str())),
                "{keys:?}"
            );
        }
        // 물러난 옛 러너(다른 러너 id)는 그 임대로 경로를 받지 못한다 — 임대가 없어 `no_lease` 다.
        assert_eq!(status_of(h.on_request("r1", "a1", m, relay)), 409);
        // 턴 끝 — 임대 폴더째 지운다.
        h.on_notice("r2", "a1", json!({"type":"secret.leaseEnded","cause":"c1"}));
        assert!(!dir.join("L1").exists(), "턴 끝에 조합 키 파일이 남았다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 재시도 전 만료 물음 — 장부로만 답하고(서버로 안 나감) relay 밖은 거절한다. 답에 임대 id·토큰이 없다.
    #[test]
    fn lease_state_is_answered_from_the_ledger_only() {
        let (_srv, tr, b) = bridge();
        let clock = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let c = Arc::clone(&clock);
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: Arc::new(FakeTransport::default()),
            base_url: "https://h.example".into(),
            token: "op".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(Some(1), || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(move || {
                c.load(std::sync::atomic::Ordering::SeqCst)
            }))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: Arc::new(OnceLock::new()),
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        let ask = |body: Value, kind| match h.on_request(
            "r1",
            "a1",
            fwd(crate::turn_leases::STATE_PATH, body),
            kind,
        ) {
            Some(RunnerLinkResponse::HttpResponse { status, body, .. }) => (status, body),
            other => panic!("{other:?}"),
        };
        let relay = RunnerLinkKind::Relay;
        h.on_notice(
            "r1",
            "a1",
            json!({"type":"secret.lease","cause":"c1","leaseId":"L1","token":"tk","expiresAt":"1970-01-01T01:10:00.000Z"}),
        );
        let live = (200, r#"{"expired":false}"#.to_string());
        assert_eq!(ask(json!({"cause":"c1"}), relay), live);
        assert_eq!(ask(json!({"cause":"nope"}), relay), live);
        clock.store(70 * 60_000, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            ask(json!({"cause":"c1"}), relay),
            (200, r#"{"expired":true}"#.to_string())
        );
        assert_eq!(ask(json!({"cause":""}), relay).0, 400);
        assert_eq!(ask(json!({"cause":"c1"}), RunnerLinkKind::Bridge).0, 403);
        drop(tr);
    }

    /// 판정 재료가 걸리기 전(serve 배선 전)에는 새 턴 자리를 막고, 임대 없는 마운트는 `no_lease` 다.
    #[test]
    fn unwired_lane_blocks_new_slots_fail_closed() {
        let (_srv, _tr, b) = bridge();
        let h = LinkHandler {
            mux: Arc::clone(&b.mux),
            hub: Arc::clone(&b.hub),
            transport: Arc::new(FakeTransport::default()),
            base_url: "https://h.example".into(),
            token: "op".into(),
            turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
            slots: Arc::new(Mutex::new(TurnSlots::new(Some(1), || 0, |_| {}))),
            leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
            secrets: None,
            peek: Arc::new(TurnPeek::new(|| 0)),
            merge: None,
            poll_stopped: Arc::new(OnceLock::new()),
            cleanup_owners: Arc::new(OnceLock::new()),
            mcp_rejected: Arc::new(OnceLock::new()),
            turn_mcp: Arc::new(OnceLock::new()),
            lane: Arc::new(OnceLock::new()),
            work_claims: Arc::new(OnceLock::new()),
            lane_gate_log: GateLog::default(),
            relay: RelayMode::Off,
        };
        let relay = RunnerLinkKind::Relay;
        let take = fwd("/agent/turn-slots", json!({"key":"k1"}));
        assert_eq!(status_of(h.on_request("r1", "a1", take, relay)), 409);
        let m = fwd("/agent/provider-lane/mount", json!({"cause":"c1"}));
        assert_eq!(status_of(h.on_request("r1", "a1", m, relay)), 409);
    }

    #[test]
    fn lease_sweep_drops_expired_mount_dirs_only() {
        let dir = std::env::temp_dir().join(format!("hk-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("L-old")).unwrap();
        std::fs::create_dir_all(dir.join("L-live")).unwrap();
        let root = crate::turn_secrets::SecretsRoot { root: dir.clone() };
        // 둘 다 살아 있을 때 적고, 시계를 앞으로 돌려 하나만 만료되게 한다.
        let clock = Arc::new(std::sync::atomic::AtomicU64::new(1_700_000_000_000));
        let c2 = Arc::clone(&clock);
        let leases = Mutex::new(TurnLeases::new(move || {
            c2.load(std::sync::atomic::Ordering::SeqCst)
        }));
        lock(&leases).note("r1", "a1", "c1", "L-old", "T", "2026-01-01T00:00:00.000Z");
        lock(&leases).note("r1", "a1", "c2", "L-live", "T", "2099-01-01T00:00:00.000Z");
        assert!(lock(&leases).len() == 2);
        clock.store(1_800_000_000_000, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(sweep_expired_secrets(&leases, &root, &RelayMode::Off), 1);
        assert!(
            !dir.join("L-old").exists(),
            "만료 임대의 마운트 폴더는 지운다"
        );
        assert!(dir.join("L-live").exists(), "살아 있는 임대의 폴더는 둔다");
        assert_eq!(lock(&leases).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct NoSub;
    impl crate::local_terminal::LocalTerminalSubscriber for NoSub {
        fn id(&self) -> u64 {
            7
        }
        fn send(&self, _event: &str, _payload: Value) {}
    }

    const VK: &str = "view-key-0123456789abcdef";

    fn hub_with_session(b: &Bridge) {
        b.hub.on_runner_frame(
            "r1",
            &json!({"type":"announce","sessions":[{"sessionId":"s1"}]}),
        );
    }

    fn view(runner: &str, granted: bool) -> harkroom_proto::p2::ServerToOperatorFrame {
        harkroom_proto::p2::ServerToOperatorFrame::LocalView {
            runner_id: runner.into(),
            session_id: "s1".into(),
            view_key: VK.into(),
            granted,
        }
    }

    fn can_view(b: &Bridge) -> bool {
        // 시험 링크에는 러너가 없어 키가 맞으면 `RunnerGone`(재생 요청을 못 내림), 틀리면 `NotViewer` 다.
        let r = b.hub.subscribe(Arc::new(NoSub), "s1", VK);
        b.hub.drop_subscriber(7);
        r != Err(crate::local_terminal::Refusal::NotViewer)
    }

    #[test]
    fn local_view_from_this_community_runner_session_reaches_hub() {
        let (_srv, _tr, b) = bridge();
        hub_with_session(&b);
        let agent_of = |r: &str| (r == "r1").then(|| "a1".to_string());
        let knows = |a: &str| a == "a1";
        assert!(!can_view(&b));
        assert!(apply_local_frame(
            &b.hub,
            &agent_of,
            &knows,
            &view("r1", true)
        ));
        assert!(can_view(&b));
        assert!(apply_local_frame(
            &b.hub,
            &agent_of,
            &knows,
            &view("r1", false)
        ));
        assert!(!can_view(&b));
    }

    #[test]
    fn local_keys_for_other_runner_or_unknown_agent_are_dropped_not_routed() {
        let (_srv, _tr, b) = bridge();
        hub_with_session(&b);
        let agent_of = |r: &str| Some(format!("agent-of-{r}"));
        // 다른 러너를 사칭 — 세션 주인이 r1 이 아니다.
        assert!(apply_local_frame(
            &b.hub,
            &agent_of,
            &|_| true,
            &view("r2", true)
        ));
        assert!(!can_view(&b));
        // 주인은 맞지만 이 커뮤니티가 모르는 에이전트.
        assert!(apply_local_frame(
            &b.hub,
            &agent_of,
            &|_| false,
            &view("r1", true)
        ));
        assert!(!can_view(&b));
        // 링크가 러너를 모른다(인증 안 됨).
        assert!(apply_local_frame(
            &b.hub,
            &|_| None,
            &|_| true,
            &view("r1", true)
        ));
        assert!(!can_view(&b));
        // 다른 프레임은 손대지 않는다.
        let other = harkroom_proto::p2::ServerToOperatorFrame::SessionCancel {
            runner_id: "r1".into(),
            session_id: "s1".into(),
            by_handle: "x".into(),
        };
        assert!(!apply_local_frame(&b.hub, &agent_of, &|_| true, &other));
    }

    #[test]
    fn announce_gets_local_terminal_cap_once_and_runner_claim_is_stripped() {
        let (srv, _tr, b) = bridge();
        b.mux.on_runner_frame(
            "r1",
            json!({"type":"announce","caps":["local-terminal","x"],"sessions":[{"sessionId":"s1","agentId":"a1"}]}),
        );
        let sent = srv.0.lock().unwrap().clone();
        let caps = sent
            .iter()
            .find(|f| f["type"] == "runner.announce")
            .map(|f| f["caps"].clone())
            .expect("announce 가 서버로 가야 한다");
        assert_eq!(caps, json!(["x", "local-terminal"]));
    }

    #[test]
    fn hub_input_report_is_dropped_when_link_does_not_know_runner() {
        let srv = Arc::new(FakeServer::default());
        let deps = HubDeps {
            runner_link: Arc::new(OnceLock::new()),
            server: Arc::clone(&srv) as Arc<dyn ServerSend>,
        };
        deps.report_input("r1", "s1", 1, 5);
        assert!(srv.0.lock().unwrap().is_empty());
    }
}

#[cfg(all(test, unix))]
#[path = "bridge_relay_tests.rs"]
mod relay_tests;
