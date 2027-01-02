//! `/operator`(C2a, TS `routes/operatorRoutes.ts` 의 WS 배선) — 오퍼레이터가 outbound 로 거는 소켓.
//!
//! 순서는 TS 와 같다: 오퍼레이터 토큰으로 인증(앞단 인증 층 + `RequireOperator`) → 허브에 등록(같은 오퍼레이터의 앞 소켓은
//! 4409) → `operator.changed` → 프레임마다 허브로. 끊기면 등록을 지우고 다시 `operator.changed`.
//!
//! - ping 30초(직전 ping 에 pong 이 없으면 끊음) — 프록시가 조용히 걷어간 소켓은 close 를 주지 않는다.
//! - `last_seen_at` 은 30초에 한 번만 쓰고, 끊길 때 쓰지 않은 프레임이 있었으면 한 번 더 쓴다(TS `LAST_SEEN_WRITE_MS`).
//!   텍스트 프레임과 pong 을 모두 센다 — 놀고 있어 프레임이 없는 오퍼레이터도 붙어 있는 동안은 고쳐진다.
//! - 토큰 재검증 60초: TS 는 같은 프로세스의 DELETE·계정 삭제가 허브를 직접 불러 끊는다. 코어가 이 프로세스로 오면 TS 쪽
//!   라우트가 이 허브에 닿지 못하므로, 여기서 주기적으로 `revoked_at`·토큰을 다시 보고 4401 로 끊는다(`/ws` 의 재검증과 같은 몫).
//! - 그 주기를 기다리지 않는 길: TS 가 폐기한 뒤 내는 `operator.changed`(계정 삭제 `DELETE /accounts/me` 등)는 outbox 로 이
//!   프로세스의 이벤트 허브에 온다. 그 오퍼레이터가 여기 붙어 있으면 곧바로 `revoked_at` 을 보고 4401 로 끊는다(TS 의 직접
//!   `disconnect` 와 같은 몫, `spawn_revoke_watch`). 조회가 실패하면 끊지 않고 주기 재검증에 맡긴다.
//! - 박동·업그레이드 단계·gh 보고는 `operator_frames` 가 적는다.
//! - hello 의 버전을 `operator.version` 에 적고, 바뀌었으면 `operator.changed`(TS 와 같음).
use super::events::Hub;
use super::operator_hub::{OpOut, OperatorHub};
use super::ws::{WorkerGuard, futures_split};
use crate::auth::RequireOperator;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc};

#[derive(Clone, Copy, Debug)]
pub struct OpTiming {
    pub heartbeat: Duration,
    pub last_seen_write: Duration,
    pub revalidate: Duration,
    /// 소켓 쓰기 시한 — `/ws` 와 같은 env(`HARKROOM_WS_SEND_TIMEOUT_MS`)·기본값(C6-1).
    pub send_timeout: Duration,
    /// 박동을 DB·이벤트로 처리하는 최소 간격(TS `STATUS_MIN_INTERVAL_MS`).
    pub status_min: Duration,
    /// 머지 계정 줄 `gh.lines.set` 의 답을 기다리는 시한(TS `GH_LINES_TIMEOUT_MS`).
    pub gh_lines: Duration,
    /// 능력 스냅숏의 `seen_at` 을 고치는 주기(AC6). TS 는 3배가 넘게 낡은 줄을 「모른다」로 읽는다.
    pub cap_touch: Duration,
}

/// TS 기본값. 시험은 `OpTiming { revalidate: …, ..OpTiming::default() }` 처럼 바꿀 칸만 적는다 — 칸이 늘어도
/// 시험 초기화가 깨지지 않는다(#2337·#2338 이 연달아 들어가 main 시험이 E0063 으로 깨진 일).
impl Default for OpTiming {
    fn default() -> Self {
        Self {
            heartbeat: Duration::from_millis(30_000),
            last_seen_write: Duration::from_millis(30_000),
            revalidate: Duration::from_millis(60_000),
            send_timeout: Duration::from_millis(10_000),
            status_min: Duration::from_millis(10_000),
            gh_lines: Duration::from_millis(10_000),
            cap_touch: Duration::from_millis(60_000),
        }
    }
}

impl OpTiming {
    /// 기본값([`Default`])에 env 를 덮는다 — 0·모르는 값은 기본값.
    pub fn from_env() -> Self {
        let d = Self::default();
        let ms = |k: &str, d: Duration| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|n| *n > 0)
                .map(Duration::from_millis)
                .unwrap_or(d)
        };
        Self {
            heartbeat: ms("HARKROOM_OPERATOR_HEARTBEAT_MS", d.heartbeat),
            last_seen_write: ms("HARKROOM_OPERATOR_LAST_SEEN_MS", d.last_seen_write),
            revalidate: ms("HARKROOM_OPERATOR_REVALIDATE_MS", d.revalidate),
            send_timeout: ms("HARKROOM_WS_SEND_TIMEOUT_MS", d.send_timeout),
            status_min: ms("HARKROOM_OPERATOR_STATUS_MIN_MS", d.status_min),
            gh_lines: ms("HARKROOM_GH_LINES_TIMEOUT_MS", d.gh_lines),
            cap_touch: ms("HARKROOM_OPERATOR_CAP_TOUCH_MS", d.cap_touch),
        }
    }
}

pub struct OperatorCore {
    /// 읽기 풀(토큰 재검증·목록).
    pub pool: PgPool,
    /// 쓰기 풀(`DATABASE_WRITE_URL`) — operator 표·이력·gh 보고·배정 이동은 모두 이것으로 쓴다. 이 풀에
    /// [`crate::write::OPERATOR_PRIVILEGES`] 가 다 있을 때만 이 코어가 선다(`main.rs`).
    pub write: PgPool,
    /// 감사 `ip` 규칙(TS `req.ip`).
    pub trust: Arc<crate::trust_proxy::TrustProxy>,
    /// 등록 코드(5분, 1회용) — TS `createRegisterCodes`.
    pub codes: super::operator_rest::RegisterCodes,
    pub events: Hub,
    pub hub: OperatorHub,
    pub timing: OpTiming,
    /// 구독 사용량의 서버 키(`HARKROOM_MACHINE_ID_KEY`). 비어 있으면 계정 이름과 비교용 값을 저장하지 않는다.
    pub usage_key: std::sync::OnceLock<[u8; 32]>,
    /// 지금 도는 사용량 새로고침(메모리에만).
    pub usage_refresh: super::provider_usage::refresh::Refreshes,
    workers: Arc<AtomicUsize>,
}

impl OperatorCore {
    pub fn new(
        pool: PgPool,
        write: PgPool,
        trust: Arc<crate::trust_proxy::TrustProxy>,
        events: Hub,
        hub: OperatorHub,
        timing: OpTiming,
    ) -> Arc<Self> {
        let core = Arc::new(Self {
            pool,
            write,
            trust,
            codes: super::operator_rest::RegisterCodes::new(
                super::operator_rest::REGISTER_CODE_TTL,
            ),
            events,
            hub,
            timing,
            usage_key: std::sync::OnceLock::new(),
            usage_refresh: Default::default(),
            workers: Arc::new(AtomicUsize::new(0)),
        });
        spawn_version_writer(core.clone());
        spawn_revoke_watch(core.clone());
        super::operator_capability::spawn(
            core.write.clone(),
            core.hub.clone(),
            core.timing.cap_touch,
        );
        // CR4 — hello 의 계정 풀 이름을 실행 자격 줄로 세운다. 권한이 없으면 조용히 꺼진다.
        super::operator_pools::spawn(core.write.clone(), core.hub.clone());
        // 보고에서 빠진 풀을 「지금 없음」으로 보면 몇 줄이 바뀌는지 세기만 한다 — 줄은 바꾸지 않는다.
        super::pool_shadow::spawn(core.write.clone(), core.hub.clone());
        // C4 — hello·capabilities 의 「깔린 하네스」마다 기기 로그인 줄을 세운다. 권한이 없으면 조용히 꺼진다.
        super::operator_logins::spawn(core.write.clone(), core.hub.clone());
        super::operator_assign::spawn_resync(core.clone());
        // E2a — 깨움 전달(그림자). 권한이 없으면 조용히 꺼진다.
        super::wake_deliver::spawn(
            core.write.clone(),
            core.hub.clone(),
            core.events.clone(),
            super::wake_deliver::WAKE_DELIVER_INTERVAL,
        );
        // X4b — 반납 알림. 권한이 없으면 띄우지 않는다(보내는 것은 단계 고르기가 `on` 일 때만).
        super::release_nudge::spawn(core.write.clone(), core.hub.clone());
        // I2b — 잡기 프레임. 스위치가 꺼져 있으면 `work_claim_disabled` 로만 답한다.
        super::work_claim_frames::spawn(core.write.clone(), core.hub.clone());
        // 서버 키 하나를 둘이 쓴다 — 섞는 글의 머리(용도 이름)가 달라 값이 서로 맞지 않고, 이름을 봉하는 키는 따로 만들어 쓴다.
        let key = super::operator_frames::machine_id_key_from_env(
            std::env::var("HARKROOM_MACHINE_ID_KEY").ok().as_deref(),
        );
        super::operator_frames::spawn(core.clone(), key, timing.status_min);
        // 구독 사용량 받기. 권한이 없으면 조용히 꺼진다.
        if let Some(k) = key {
            let _ = core.usage_key.set(k);
        }
        super::provider_usage::spawn(core.clone());
        core
    }

    /// 아직 살아 있는 소켓 쓰기 일꾼 수 — 시험이 끊긴 소켓이 남지 않는지 본다(`/ws` 의 `live_socket_workers` 와 같은 몫).
    pub fn live_socket_workers(&self) -> usize {
        self.workers.load(Ordering::SeqCst)
    }

    pub(super) fn changed_all(&self, operator_id: &str) {
        self.events.emit(
            json!({ "type": "operator.changed", "operatorId": operator_id, "audience": "all" }),
        );
    }

    fn touch_last_seen(&self, operator_id: &str) {
        let pool = crate::lossy::pool_or(&self.write).clone();
        let id = operator_id.to_owned();
        // 실패해도 흐름을 막지 않는다(TS 와 같음) — 기다리지 않는다.
        tokio::spawn(async move {
            let _ = sqlx::query("update operator set last_seen_at = now() where id = $1::uuid")
                .bind(id)
                .execute(&pool)
                .await;
        });
    }

    /// 토큰이 아직 살아 있나. 조회 오류면 끊지 않는다(DB 가 잠깐 흔들려도 오퍼레이터 전체가 다시 붙지 않게) — 다음 주기에 다시 본다.
    async fn still_valid(&self, operator_id: &str, token_hash: &str) -> bool {
        sqlx::query_scalar::<_, i32>(
            "select 1 from operator where id = $1::uuid and token_hash = $2 and revoked_at is null",
        )
        .bind(operator_id)
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .map(|r| r.is_some())
        .unwrap_or(true)
    }
}

/// 폐기됐나 — 행이 없어도 폐기로 본다. 조회 실패는 None(끊지 않는다).
async fn revoked(pool: &PgPool, operator_id: &str) -> Option<bool> {
    sqlx::query_scalar::<_, bool>("select revoked_at is not null from operator where id = $1::uuid")
        .bind(operator_id)
        .fetch_optional(pool)
        .await
        .ok()
        .map(|r| r.unwrap_or(true))
}

/// 붙어 있는 오퍼레이터에 `operator.changed` 가 오면 곧바로 폐기 여부를 본다 — 다른 프로세스(TS)의 폐기를 재검증 주기
/// (`revalidate`, 60초)까지 기다리지 않고 끊는다. 구독이 밀리면(`Lagged`) 놓친 것을 모르므로 붙은 것 전부를 한 번 본다.
fn spawn_revoke_watch(core: Arc<OperatorCore>) {
    let mut rx = core.events.subscribe();
    tokio::spawn(async move {
        loop {
            let ids = match rx.recv().await {
                Ok(e) => {
                    if e.get("type").and_then(Value::as_str) != Some("operator.changed") {
                        continue;
                    }
                    match e.get("operatorId").and_then(Value::as_str) {
                        Some(id) if core.hub.is_online(id) => vec![id.to_owned()],
                        _ => continue,
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => core.hub.online_ids(),
                Err(broadcast::error::RecvError::Closed) => break,
            };
            for id in ids {
                if revoked(&core.pool, &id).await == Some(true) {
                    // 누가 거뒀는지는 이벤트에 없다 — 이름은 멈춤 줄에 적힐 뿐이라 비운다.
                    super::mcp_login_hand::stop_device(&id, "");
                    core.hub.disconnect(&id, 4401, "operator revoked");
                }
            }
        }
    });
}

/// hello 의 버전·기기 표지를 한 문장으로 적는다. 하나라도 바뀌었을 때만 행을 고친다(= `operator.changed` 도 그때만).
pub(crate) const HELLO_WRITE_SQL: &str = "update operator set version = $2, platform = $3, arch = $4, install_kind = $5, update_channel = $6 \
     where id = $1::uuid and (version, platform, arch, install_kind, update_channel) is distinct from ($2, $3, $4, $5, $6) returning id";

/// hello 의 버전을 적는다. 없으면 null 로 덮는다(옛 오퍼레이터로 돌아갔을 때 예전 값이 거짓 기준이 되지 않게).
fn spawn_version_writer(core: Arc<OperatorCore>) {
    let mut frames = core.hub.subscribe_frames();
    tokio::spawn(async move {
        loop {
            let (operator_id, frame) = match frames.recv().await {
                Ok(f) => f,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            };
            if frame.get("type").and_then(Value::as_str) != Some("hello") {
                continue;
            }
            let text = |k: &str| frame.get(k).and_then(Value::as_str).map(str::to_owned);
            let version = text("version");
            // 기기 표지(H1) — 버전과 같이 hello 마다 덮는다(없으면 null: 옛 오퍼레이터로 돌아갔을 때 옛 값이 남지 않게).
            let (platform, arch, install_kind, update_channel) = (
                text("platform"),
                text("arch"),
                text("installKind"),
                text("updateChannel"),
            );
            let core = core.clone();
            tokio::spawn(async move {
                let res = sqlx::query(HELLO_WRITE_SQL)
                    .bind(&operator_id)
                    .bind(version)
                    .bind(platform)
                    .bind(arch)
                    .bind(install_kind)
                    .bind(update_channel)
                    .fetch_optional(&core.write)
                    .await;
                match res {
                    Ok(Some(_)) => core.changed_all(&operator_id),
                    Ok(None) => {}
                    Err(_) => eprintln!("core: operator version write failed"),
                }
            });
        }
    });
}

/// `last_seen_at` 쓰기 간격 — 오퍼레이터가 살아 있다는 표지(텍스트 프레임·pong)마다 묻고, `every` 에 한 번만 쓰라고 답한다.
/// 쓰지 않고 넘긴 표지가 있으면 `unwritten` 에 남겨 끊길 때 한 번 더 쓴다.
#[derive(Default)]
struct SeenGate {
    written_at: Option<Instant>,
    unwritten: bool,
}

impl SeenGate {
    fn mark(&mut self, now: Instant, every: Duration) -> bool {
        let write = self
            .written_at
            .is_none_or(|at| now.duration_since(at) >= every);
        if write {
            self.written_at = Some(now);
        }
        self.unwritten = !write;
        write
    }
}

/// GET `/operator`.
pub async fn upgrade(
    State(core): State<Arc<OperatorCore>>,
    RequireOperator(op, auth): RequireOperator,
    ws: WebSocketUpgrade,
) -> Response {
    let hash = auth.credential_hash.unwrap_or_default();
    let mut r = ws.on_upgrade(crate::direct::carry_socket(move |socket| {
        run(core, socket, op.id, hash)
    }));
    // 오퍼레이터는 이 표시가 있을 때만, 사람이 정하지 않은 에이전트를 풀로 돌린다 — 깨움을 보내지 못하는 서버는 밝히지 않는다.
    if !super::wake_deliver::known_off() {
        r.headers_mut().insert(
            harkroom_proto::POOL_WAKE_HEADER,
            axum::http::HeaderValue::from_static("1"),
        );
    }
    r
}

async fn run(core: Arc<OperatorCore>, socket: WebSocket, operator_id: String, token_hash: String) {
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<OpOut>();
    let reg = core.hub.add_operator(&operator_id, out_tx);
    core.changed_all(&operator_id);

    let (mut sink, mut stream, worker) = futures_split(
        socket,
        core.timing.send_timeout,
        WorkerGuard::new(&core.workers),
    );
    let mut ping = tokio::time::interval(core.timing.heartbeat);
    ping.tick().await;
    let mut revalidate = tokio::time::interval(core.timing.revalidate);
    revalidate.tick().await;
    let mut answered = true;
    let mut seen = SeenGate::default();

    loop {
        tokio::select! {
            out = out_rx.recv() => match out {
                Some(OpOut::Text(t)) => { if !sink.push(Message::Text(t.into())) { break; } }
                Some(OpOut::Close(code, reason)) => { sink.finish(code, reason); break; }
                None => break,
            },
            _ = ping.tick() => {
                if !answered { break; }
                answered = false;
                if !sink.push(Message::Ping(Default::default())) { break; }
            },
            _ = revalidate.tick() => {
                if !core.still_valid(&operator_id, &token_hash).await {
                    sink.close(4401, "operator revoked");
                    break;
                }
            },
            m = stream.recv() => match m {
                Some(Ok(Message::Text(t))) => {
                    if seen.mark(Instant::now(), core.timing.last_seen_write) {
                        core.touch_last_seen(&operator_id);
                    }
                    core.hub.on_operator_message(&reg, t.as_str());
                }
                // pong 도 살아 있다는 표지다 — 놀고 있는 오퍼레이터는 텍스트 프레임을 보내지 않을 수 있다(박동이 없는 옛 판).
                // 이것을 세지 않으면 붙어 있는 기기의 「마지막 접속」이 접속한 시각에 멈춘다.
                Some(Ok(Message::Pong(_))) => {
                    answered = true;
                    if seen.mark(Instant::now(), core.timing.last_seen_write) {
                        core.touch_last_seen(&operator_id);
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                // TS 는 바이너리 프레임도 `String(raw)` 로 읽는다 — 오퍼레이터는 텍스트만 보내므로 그대로 버린다.
                Some(Ok(_)) => {}
            },
        }
    }
    if seen.unwritten {
        core.touch_last_seen(&operator_id);
    }
    core.hub.detach(&reg);
    core.changed_all(&operator_id);
    // `/ws` 와 같이: 닫기 인사를 쓸 시간만 주고 넘으면 부순다.
    drop(sink);
    let mut worker = worker;
    if tokio::time::timeout(core.timing.send_timeout, &mut worker)
        .await
        .is_err()
    {
        worker.abort();
    }
}

/// 오퍼레이터 라우터 — 앞단 라우터에 합친다. 인증은 앞단 인증 층(오퍼레이터 토큰 `hkop_`)이다.
///
/// `/operators*` REST 는 데스크톱이 교차 출처 `fetch`(Bearer)로 부른다(목록·등록 코드·능력·폐기). 그래서 CORS 층을 인증 층
/// **바깥**에 `layer`(메서드 밖)로 건다 — 401·403 에도 머리가 실리고 프리플라이트(OPTIONS)도 이 층이 답한다(#2120 `/ws-ticket` 과 같은 길,
/// 11-14 「Load failed」 장애를 되풀이하지 않게). `/operator` 소켓은 오퍼레이터 프로세스가 붙는 길이라 `/ws` 처럼 CORS 층이 없다.
pub fn router(
    core: Arc<OperatorCore>,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> axum::Router {
    routes(core, auth, cors).router
}

/// [`router`] 와 같은 것에 줄 목록을 곁들인다(앞단 기동 기록 → CI CORS 대조, `route_table.rs`).
pub fn routes(
    core: Arc<OperatorCore>,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use super::operator_device_key as device_key;
    use super::operator_rest as rest;
    use crate::route_table::Table;
    let auth_layer = || axum::middleware::from_fn_with_state(auth.clone(), crate::auth::layer);
    let rest_routes = Table::<Arc<OperatorCore>>::new()
        .get("/operators", rest::list)
        .post("/operators/register-codes", rest::register_code)
        .post("/operators/claim", rest::claim)
        .get("/operators/self", rest::self_view)
        .post(
            "/operators/self/device-key/challenge",
            device_key::challenge,
        )
        .get("/operators/self/device-key", device_key::show)
        .put("/operators/self/device-key", device_key::register)
        .delete("/operators/self/device-key", device_key::remove_self)
        .delete("/operators/{id}/device-key", device_key::remove_by_id)
        .get("/operators/{id}/capabilities", rest::capabilities)
        .get("/operators/{id}/upgrades", rest::upgrades)
        .patch("/operators/{id}", rest::rename)
        .delete("/operators/{id}", rest::revoke)
        .put(
            "/operators/{id}/usage-upload",
            super::provider_usage::set_upload,
        )
        .get("/accounts/me/provider-usage", super::provider_usage::mine)
        .post(
            "/accounts/me/provider-usage/refresh",
            super::provider_usage::refresh::start,
        )
        .put(
            "/accounts/me/provider-usage/notice",
            super::provider_usage::confirm_notice,
        )
        .put(
            "/accounts/agents/{id}/assignment",
            super::operator_assign::put_assignment,
        )
        .delete(
            "/accounts/agents/{id}/assignment",
            super::operator_assign::delete_assignment,
        )
        .get("/accounts/agents", super::operator_stop::list_agents)
        .get("/accounts/me/key-usage", super::key_usage::mine)
        .get("/accounts/agent-states", super::agent_activity::states)
        .get(
            "/accounts/agents/{id}/activity",
            super::agent_activity::activity,
        )
        .post("/accounts/agents/{id}/stop", super::operator_stop::stop)
        .post(
            "/accounts/agents/{id}/stop/undo",
            super::operator_stop::stop_undo,
        )
        .post(
            "/accounts/agents/{id}/restart",
            super::operator_restart::restart,
        )
        .get(
            "/agents/{id}/merge-accounts",
            super::operator_merge_lines::get_accounts,
        )
        .put(
            "/agents/{id}/merge-accounts/lines",
            super::operator_merge_lines::put_line,
        )
        .map(|r| {
            r.route_layer(auth_layer())
                .layer(axum::middleware::from_fn_with_state(
                    cors,
                    crate::cors::layer,
                ))
        });
    let t = Table::<Arc<OperatorCore>>::new()
        .socket("/operator", upgrade)
        .map(|r| r.route_layer(auth_layer()))
        .merge(rest_routes)
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(core),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seen_gate_writes_once_per_interval_and_remembers_the_rest() {
        let every = Duration::from_secs(30);
        let t0 = Instant::now();
        let mut g = SeenGate::default();
        assert!(g.mark(t0, every), "첫 표지는 쓴다");
        assert!(!g.unwritten);
        assert!(!g.mark(t0 + Duration::from_secs(10), every));
        assert!(g.unwritten, "넘긴 표지는 끊길 때 쓴다");
        assert!(g.mark(t0 + Duration::from_secs(30), every));
        assert!(!g.unwritten);
    }
}
