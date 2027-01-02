//! API 키 연결(전용 제공사 경로)의 오퍼레이터 몫 — TS 옛 Node 오퍼레이터(P3 에서 지움)의 `src/providerLaneMount.ts` 이식(op-lane).
//!
//! 두 가지를 relay 가로채기 사슬에서 로컬로 답한다. 둘 다 서버에는 길이 없다(`forward::LOCAL_ONLY`).
//!
//! 1. **lane 턴 자리 막기**([`gate`], TS `createLaneTurnGate`, security ⓒ) — 러너의 API 키 연결 모드가 지금 설정과 다르면
//!    새 턴 자리(`POST /agent/turn-slots`)를 409 `lane_pending` 으로 막는다. 설정을 막 바꾼 뒤 옛 러너가 풀 계정으로 새 턴을
//!    세우는 틈을 닫는다. 자리 **놓기**(`/release`)는 막지 않는다. 판정 재료([`LanePorts`])가 배선되지 않았으면 **막는다**
//!    (security 67974 a). 사슬에서 `turn_slots` **앞**에 선다.
//! 2. **lane 마운트**([`mount`], TS `createProviderLaneMount`) — 러너가 PTY 직전에 `POST /agent/provider-lane/mount {cause}` 를
//!    보내면, 그 에이전트의 로컬 설정(`operator.json`)을 **매번** 읽어 비밀 이름을 고르고 그 턴의 임대로 비밀을 임대 폴더에
//!    0600 으로 쓴다(`turn_secrets::mount_for`). 답은 `{lane: {baseUrl, path}}` — 값은 응답에 싣지 않는다.
//!    - relay 에서만(브릿지·hook·wrapper 는 403 — 브릿지는 하네스가 띄운 것이라 모델이 고를 수 있다).
//!    - 요청 본문은 `cause` 하나만 읽는다. base URL·비밀 이름은 로컬 설정에서만 온다(security ⓓ).
//!    - 그 턴 스레드에 **실행 조합 줄**이 있으면(J2c) 로컬 설정보다 먼저다: 그 턴 임대만 서버에 보내 주소와 값을 받는다
//!      (`turn_secrets::mount_combo`). 조합이 있는데 쓸 수 없으면 실패다 — 로컬 설정의 키로 대신 돌리지 않는다.
//!    - 설정이 없거나 틀리면 `{lane: null}`(200). 러너는 lane 으로 떴는데 이 답이면 턴을 멈춘다.
//!    - 실패는 코드만: 임대 없음 409 `no_lease`, 그 밖 502 `<code>`. 로그에 이름·주소·값을 찍지 않는다.
//!    - 사슬에서 `turn_secrets` **앞**에 선다(TS run.ts 순서).
use crate::assignments::ComboWant;
use crate::local_agents::ProviderLane;
use crate::turn_secrets::ComboMount;
use crate::turn_slots::TURN_SLOTS_PATH;
use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

/// TS `PROVIDER_LANE_MOUNT_PATH`.
pub const PROVIDER_LANE_MOUNT_PATH: &str = "/agent/provider-lane/mount";
/// TS `CAUSE_MAX`.
const CAUSE_MAX: usize = 128;

/// 판정 재료 — serve 가 배정 조정기·로컬 설정에 잇는다.
pub trait LanePorts: Send + Sync {
    /// 그 러너의 모드가 그 에이전트의 지금 설정과 다른가(TS `reconciler.laneMismatch`).
    fn mismatch(&self, runner_id: &str, agent_id: &str) -> bool;
    /// 그 턴 스레드의 조합이 바라는 모드와 러너 모드를 견준다(J2c 「다」) — 막아야 하면 true. 다르면 조정기가 다음 기동
    /// 모드를 적고 러너를 다시 띄운다. 기본은 조합 줄이 없을 때만 [`Self::mismatch`] 로 답하고 그 밖은 막는다.
    fn combo_gate(&self, runner_id: &str, agent_id: &str, want: &ComboWant) -> bool {
        match want {
            ComboWant::Local => self.mismatch(runner_id, agent_id),
            _ => true,
        }
    }
    /// 그 계정 풀 이름이 이 기기 설정에서 계정으로 풀리는가(security J1). 모르면 false — 서버가 준 이름을 그냥 받지 않는다.
    /// `harness` 는 기동 답이 실은 고른 줄의 하네스(서버 이름, H4) — 없으면 배정된 에이전트 정의의 하네스로 본다.
    fn pool_known(&self, _agent_id: &str, _harness: Option<&str>, _name: &str) -> bool {
        false
    }
    /// 러너가 relay 로 알린 제 모드(`providerLane.mode`, TS `noteRunnerLane`).
    fn note_mode(&self, runner_id: &str, on: bool);
    /// 그 에이전트의 로컬 lane 설정 — 부를 때마다 `operator.json` 에서 읽는다. 없거나 틀리면 None.
    fn lane_of(&self, agent_id: &str) -> Option<ProviderLane>;
    /// 이 기기에서 모델 서버(`base_url`)까지 연결이 열리나. 실물은 [`crate::model_reach::reachable`]. 기본은 보지 않음(닿는다).
    fn model_reachable(&self, _base_url: &str, _env: &[(String, String)]) -> bool {
        true
    }
}

fn answer(req: &RunnerLinkRequest, status: u16, body: Value) -> RunnerLinkResponse {
    let id = match req {
        RunnerLinkRequest::HttpForward { id, .. } => id.clone(),
        _ => String::new(),
    };
    RunnerLinkResponse::HttpResponse {
        id,
        status,
        body: body.to_string(),
    }
}

fn refuse(req: &RunnerLinkRequest, status: u16, code: &str) -> RunnerLinkResponse {
    answer(req, status, json!({"error": {"code": code}}))
}

/// POST 이고 경로(쿼리 앞)가 `want` 인가.
fn is_post_to(req: &RunnerLinkRequest, want: &str) -> bool {
    matches!(req, RunnerLinkRequest::HttpForward { method, path, .. }
        if method == "POST" && path.split('?').next() == Some(want))
}

/// 같은 러너는 한 번만 적는 막기 기록(TS `logged`).
#[derive(Default)]
pub struct GateLog(Mutex<HashSet<String>>);

impl GateLog {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// 서버 조합 기동 답 길(J2c 「가」 — `GET /agent/exec-combo?threadRootId=`).
pub const COMBO_KIND_PATH: &str = "/agent/exec-combo";
/// 대화형 터미널 턴이 띄우기 전에 그 스레드의 계정 풀을 묻는 길(CR5) — 오퍼레이터가 직접 답한다([`turn_pool_reply`]).
pub const TURN_POOL_PATH: &str = "/agent/turn-pool";

/// 턴 칸 열쇠(`<채널 id>/<스레드 뿌리 id | _root>[#<작업 id>]`, 러너 `thread_key`·`work_turn_key`)에서 스레드 id 를 꺼낸다 — **uuid 꼴일 때만**.
/// 이 값은 러너가 적은 것이라 서버 물음의 질의로만 쓴다(비밀을 고르지 않는다 — 답은 그 에이전트의 조합 종류뿐이다).
pub fn thread_of_slot(req: &RunnerLinkRequest) -> Option<String> {
    let RunnerLinkRequest::HttpForward { body, .. } = req else {
        return None;
    };
    let v: Value = serde_json::from_str(body.as_deref()?).ok()?;
    let key = v.get("key")?.as_str()?;
    // P2a C: 작업 턴 키 `<채널>/<뿌리>#<작업>` — 작업을 먼저 떼야 스레드 고정 자격(pin)으로 묻는다.
    let key = key.split_once('#').map_or(key, |(t, _)| t);
    let id = key.rsplit('/').next()?;
    let b = id.as_bytes();
    let ok = b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        });
    ok.then(|| id.to_ascii_lowercase())
}

/// 「가」 답(상태·본문)을 바라는 모드로 읽는다. 그 길이 없는 서버(404)는 조합 없음이다. 거절·틀린 꼴은 코드 하나.
pub fn parse_combo_kind(status: u16, body: &str) -> Result<ComboWant, String> {
    if status == 404 {
        return Ok(ComboWant::Local);
    }
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if status != 200 {
        let code = v
            .pointer("/error/code")
            .and_then(Value::as_str)
            .unwrap_or("unavailable");
        return Err(mount_failure_code(code));
    }
    match v.get("kind").and_then(Value::as_str) {
        Some("none") => Ok(ComboWant::Local),
        Some("key") => Ok(ComboWant::Key),
        Some("pool") => match v.get("accountPool").and_then(Value::as_str) {
            // 이름 꼴은 계정 풀 이름 문법 그대로 — 이 값이 턴 칸 답으로 러너에 간다.
            Some(n) if harkroom_accounts::is_account_name(n) => Ok(ComboWant::Pool(n.to_string())),
            _ => Err("combo_bad_answer".into()),
        },
        _ => Err("combo_bad_answer".into()),
    }
}

/// 기동 답의 `harness`(H4) — 고른 줄의 하네스. 계정 풀이 있는 하네스 글자(고정 표 `account_harness_of_server`)만 받는다 —
/// 풀 이름을 그 하네스의 풀로 보고 러너에 그 글자를 넘기므로, 표에 없는 글자는 없는 것으로 본다(옛 서버·키 줄의 다른 하네스는
/// 러너가 임대에서 받는다). 200 이 아니면 없음.
pub fn parse_combo_harness(status: u16, body: &str) -> Option<String> {
    if status != 200 {
        return None;
    }
    let v: Value = serde_json::from_str(body).ok()?;
    let h = v.get("harness")?.as_str()?;
    harkroom_accounts::account_harness_of_server(h).map(|_| h.to_string())
}

/// 스레드 id → 그 스레드 조합의 모드와 고른 줄의 하네스(H4, 기동 답).
pub type ComboOf<'a> = dyn Fn(Option<&str>) -> Result<(ComboWant, Option<String>), String> + 'a;

/// 문지기 판정 — 막거나(`Block`), 지나간다(`Pass`). 풀 조합으로 지나가면 그 풀 이름을 들고 간다(CR5): 턴 칸 답(200)에
/// `accountPool` 로 실어 러너가 **그 턴에** 그 풀을 쓴다. 조합 줄 없음·키 조합·문지기가 안 보는 요청은 `None` 이다.
pub enum Gate {
    Pass {
        account_pool: Option<String>,
        /// 그 풀·키 줄의 하네스(서버 이름, H4) — 기동 답이 실었을 때만. 턴 칸 답·터미널 풀 답에 `harness` 로 싣는다.
        harness: Option<String>,
        /// 그 스레드의 조합이 키 조합이다(대화형 물음의 답에만 쓴다).
        key: bool,
    },
    Block(RunnerLinkResponse),
}

/// 턴 칸 답에 그 턴의 계정 풀 이름을 싣는다(CR5) — **200 이고 본문이 JSON 객체일 때만** 맨 위 `accountPool` 글자 하나를
/// 더한다(다른 칸은 그대로). 그 밖의 답은 건드리지 않는다. 이름은 [`parse_combo_kind`] 가 꼴을 거르고 문지기가 이 기기의
/// 풀인지 확인한 것만 온다.
pub fn with_account_pool(
    resp: RunnerLinkResponse,
    account_pool: Option<&str>,
) -> RunnerLinkResponse {
    with_turn_pick(resp, account_pool, None)
}

/// [`with_account_pool`] 에 그 줄의 하네스(H4)를 더한다 — 하네스는 풀 이름이 실릴 때만 싣는다(키 조합 칸 답은 러너가 임대에서
/// 하네스를 받는다). 러너는 이 하네스로 명령을 지어 임대 하네스와 어긋나 다시 짓는 일이 대부분 사라진다.
pub fn with_turn_pick(
    resp: RunnerLinkResponse,
    account_pool: Option<&str>,
    harness: Option<&str>,
) -> RunnerLinkResponse {
    let Some(name) = account_pool else {
        return resp;
    };
    match resp {
        RunnerLinkResponse::HttpResponse {
            id,
            status: 200,
            body,
        } => {
            let body = match serde_json::from_str::<Value>(&body) {
                Ok(Value::Object(mut o)) => {
                    o.insert("accountPool".into(), Value::String(name.to_string()));
                    if let Some(h) = harness {
                        o.insert("harness".into(), Value::String(h.to_string()));
                    }
                    Value::Object(o).to_string()
                }
                _ => body,
            };
            RunnerLinkResponse::HttpResponse {
                id,
                status: 200,
                body,
            }
        }
        other => other,
    }
}

/// 대화형 터미널 턴의 계정 풀 물음(CR5, `POST /agent/turn-pool {key}`)에 답한다 — 서버로 넘기지 않는다. 터미널 턴은 턴 칸을
/// 잡지 않아 칸 답으로 풀을 받지 못한다. 그래서 **같은 문지기**([`gate_step`])를 지난 뒤 그 스레드 조합의 종류와 풀 이름만
/// 돌려준다(칸은 세지 않는다). 막힌 물음은 문지기가 이미 409 로 답했다. relay 가 아니면 403.
pub fn turn_pool_reply(
    req: &RunnerLinkRequest,
    from: RunnerLinkKind,
    account_pool: Option<&str>,
    key: bool,
    harness: Option<&str>,
) -> Option<RunnerLinkResponse> {
    if !is_post_to(req, TURN_POOL_PATH) {
        return None;
    }
    if from != RunnerLinkKind::Relay {
        return Some(refuse(req, 403, "forbidden"));
    }
    let mut body = match (account_pool, key) {
        (Some(name), _) => json!({"kind": "pool", "accountPool": name}),
        (None, true) => json!({"kind": "key"}),
        (None, false) => json!({"kind": "local"}),
    };
    // H4 — 대화형 턴도 그 줄의 하네스로 뜬다(풀·키 조합일 때만, 기동 답이 실었을 때만).
    if let (Some(h), Some(o)) = (
        harness.filter(|_| account_pool.is_some() || key),
        body.as_object_mut(),
    ) {
        o.insert("harness".into(), json!(h));
    }
    Some(answer(req, 200, body))
}

/// [`gate_step`] 의 막는 답만(시험용 — 지나가면 `None`).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn gate(
    runner_id: &str,
    agent_id: &str,
    req: &RunnerLinkRequest,
    from: RunnerLinkKind,
    ports: Option<&dyn LanePorts>,
    combo_of: &dyn Fn(Option<&str>) -> Result<ComboWant, String>,
    logged: &GateLog,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    let combo_of = |t: Option<&str>| combo_of(t).map(|w| (w, None));
    match gate_step(
        runner_id, agent_id, req, from, ports, &combo_of, logged, log,
    ) {
        Gate::Block(r) => Some(r),
        Gate::Pass { .. } => None,
    }
}

/// lane 턴 자리 막기(TS `laneTurnGate.maybeBlock`). relay 의 `POST /agent/turn-slots` 만 본다.
///
/// `combo_of(스레드 id)` 는 그 턴 스레드의 조합 종류를 서버에 **매번** 묻는다(J2c 「다」, 기억하지 않는다). 못 물었거나
/// 거절이면 그 턴을 세우지 않는다(409, 코드만). 풀 조합의 이름이 이 기기 설정에 없으면 막고 러너를 다시 띄우지 않는다(J1).
/// 풀 조합이 지나가면 그 이름을 [`Gate::Pass`] 에 싣는다 — 부르는 쪽이 턴 칸 답에 얹는다([`with_account_pool`]).
#[allow(clippy::too_many_arguments)]
pub fn gate_step(
    runner_id: &str,
    agent_id: &str,
    req: &RunnerLinkRequest,
    from: RunnerLinkKind,
    ports: Option<&dyn LanePorts>,
    combo_of: &ComboOf<'_>,
    logged: &GateLog,
    log: &dyn Fn(&str),
) -> Gate {
    if from != RunnerLinkKind::Relay
        || !(is_post_to(req, TURN_SLOTS_PATH) || is_post_to(req, TURN_POOL_PATH))
    {
        return Gate::Pass {
            harness: None,
            account_pool: None,
            key: false,
        };
    }
    // 판정 재료가 없으면 막는다(security 67974 a) — 모드를 모르는 채로 자리를 내주지 않는다.
    let Some(ports) = ports else {
        return Gate::Block(block(req, runner_id, agent_id, "lane_pending", logged, log));
    };
    let (want, harness) = match combo_of(thread_of_slot(req).as_deref()) {
        Ok((ComboWant::Pool(name), h)) if !ports.pool_known(agent_id, h.as_deref(), &name) => {
            (Err("combo_pool_unknown".to_string()), None)
        }
        Ok((w, h)) => (Ok(w), h),
        Err(e) => (Err(e), None),
    };
    let code = match want {
        Ok(want) if !ports.combo_gate(runner_id, agent_id, &want) => {
            logged.lock().remove(runner_id);
            // 풀 조합이면 그 이름을 턴 칸 답에 실을 수 있게 들고 간다 — 로그에는 찍지 않는다.
            let key = want == ComboWant::Key;
            let account_pool = match want {
                ComboWant::Pool(name) => Some(name),
                _ => None,
            };
            return Gate::Pass {
                account_pool,
                key,
                harness,
            };
        }
        Ok(_) => "lane_pending".to_string(),
        Err(raw) => mount_failure_code(&raw),
    };
    Gate::Block(block(req, runner_id, agent_id, &code, logged, log))
}

/// 409 로 막고, 같은 러너·같은 코드는 한 번만 적는다. 로그에는 에이전트 id 와 코드만 — 주소·풀 이름은 찍지 않는다.
fn block(
    req: &RunnerLinkRequest,
    runner_id: &str,
    agent_id: &str,
    code: &str,
    logged: &GateLog,
    log: &dyn Fn(&str),
) -> RunnerLinkResponse {
    if logged.lock().insert(runner_id.to_string()) {
        // 러너를 다시 띄워 풀리는 것은 `lane_pending` 뿐이다.
        let why = match code {
            "lane_pending" => {
                "러너 모드가 설정·실행 조합과 다르거나 아직 판정하지 못했다. 러너가 다시 뜨면 풀린다"
            }
            "unavailable" => "서버에 실행 자격을 묻지 못했다. 다음 요청 때 다시 묻는다",
            _ => {
                "이 기기에서 쓸 실행 자격이 없다. 에이전트의 구독·키 설정을 고쳐야 풀린다(러너를 다시 띄워도 그대로다)"
            }
        };
        log(&format!(
            "실행 자격: agent={agent_id} 새 턴을 막는다({code}) — {why}"
        ));
    }
    refuse(req, 409, code)
}

/// lane 마운트(TS `providerLaneMount.maybeHandle`). `mount_for(cause, secret_name)` 은 그 턴 임대로 비밀을 써 경로를 돌려준다.
pub fn mount(
    agent_id: &str,
    req: &RunnerLinkRequest,
    from: RunnerLinkKind,
    combo_for: &dyn Fn(&str) -> Result<ComboMount, String>,
    lane_of: &dyn Fn() -> Option<ProviderLane>,
    mount_for: &dyn Fn(&str, &str) -> Result<PathBuf, String>,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    mount_rebased(
        agent_id,
        req,
        from,
        combo_for,
        lane_of,
        mount_for,
        &|u| u.to_string(),
        log,
    )
}

/// [`mount`] 와 같되 답의 주소를 `rebase` 로 한 번 바꾼다 — 모델 중계(R1a)가 켜져 값이 임시 열쇠로 바뀐 턴은 주소도 이 기기의
/// 중계 주소여야 한다. `rebase` 는 마운트가 **성공한 뒤** 한 번 불린다. 그대로 돌려주면 [`mount`] 와 같은 답이다.
#[allow(clippy::too_many_arguments)]
pub fn mount_rebased(
    agent_id: &str,
    req: &RunnerLinkRequest,
    from: RunnerLinkKind,
    combo_for: &dyn Fn(&str) -> Result<ComboMount, String>,
    lane_of: &dyn Fn() -> Option<ProviderLane>,
    mount_for: &dyn Fn(&str, &str) -> Result<PathBuf, String>,
    rebase: &dyn Fn(&str) -> String,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    if !is_post_to(req, PROVIDER_LANE_MOUNT_PATH) {
        return None;
    }
    if from != RunnerLinkKind::Relay {
        return Some(refuse(req, 403, "forbidden"));
    }
    let RunnerLinkRequest::HttpForward { body, .. } = req else {
        return None;
    };
    let cause = body
        .as_deref()
        .and_then(|b| serde_json::from_str::<Value>(b).ok())
        .and_then(|v| v.get("cause").and_then(Value::as_str).map(str::to_string))
        .filter(|c| !c.is_empty() && c.chars().count() <= CAUSE_MAX);
    let Some(cause) = cause else {
        return Some(refuse(req, 400, "bad_request"));
    };
    let failed = |raw: &str| {
        // 형식 밖 코드(서버가 낸 긴 글·경로 등)는 `unavailable` 로 접는다 — 로그·응답에 원문을 싣지 않는다.
        let code = mount_failure_code(raw);
        // 거절 코드는 비밀이 아니다 — 러너가 실패 통지에 싣는다. 이름·주소는 찍지 않는다.
        log(&format!(
            "provider-lane: agent={agent_id} 비밀을 못 꺼냈다 — {code}"
        ));
        let status = if code == "no_lease" { 409 } else { 502 };
        Some(refuse(req, status, &code))
    };
    // 그 턴의 실행 조합을 먼저 본다(J2c 「나」) — 주소·비밀은 서버가 그 턴 임대에서 고른다. 조합 줄이 없을 때만 로컬 설정 길이다.
    // 조합이 있는데 쓸 수 없으면(거절·서버 안 닿음·풀 조합) 로컬 설정의 키로 대신 돌리지 않는다.
    match combo_for(&cause) {
        Ok(ComboMount::Key {
            base_url,
            path,
            model,
            env,
            command,
        }) => {
            // 커스텀 줄의 모델·추가 env 는 있을 때만 싣는다. 추가 env 에는 비밀이 들 수 있다 — 로그에 찍지 않는다.
            let to = rebase(&base_url);
            // 중계로 도는 턴은 주소·열쇠가 중계의 것이어야 한다. 추가 env 가 그 둘을 덮으면 중계를 지나치므로 띄우지 않는다.
            if to != base_url && env.overrides_connection() {
                return failed("relay_unavailable");
            }
            let mut lane = json!({"baseUrl": to, "path": path.to_string_lossy()});
            if let Some(m) = model {
                lane["model"] = json!(m);
            }
            if !env.is_empty() {
                lane["env"] = env.to_json();
            }
            if !command.is_default() {
                lane["command"] = command.to_json();
            }
            return Some(answer(req, 200, json!({ "lane": lane })));
        }
        Ok(ComboMount::None) => {}
        // 임대가 없으면(만료 포함) 조합을 물을 수 없다 — 로컬 설정이 없어도 「설정 없음」(`{lane: null}`)으로 바꿔 말하지 않는다.
        Err(raw) => return failed(&raw),
    }
    let Some(lane) = lane_of() else {
        return Some(answer(req, 200, json!({"lane": null})));
    };
    match mount_for(&cause, &lane.secret_name) {
        Ok(path) => Some(answer(
            req,
            200,
            json!({"lane": {"baseUrl": rebase(&lane.base_url), "path": path.to_string_lossy()}}),
        )),
        Err(raw) => failed(&raw),
    }
}

/// 한도 알림을 서버로 넘기는 함수 — (cause, untilMs, 풀 이름 · 없으면 로컬) → `Ok(marked)` 또는 접힌 코드.
pub type LimitReportFn<'a> = dyn Fn(&str, i64, Option<&str>) -> Result<bool, String> + 'a;

/// 풀 한도 알림(R4, `POST /agent/exec-combo/credential/limit {cause, untilMs, pool | local: true}`) — 러너가 계정 축을 다 돌고도 전부 한도였을 때
/// 한 번 보낸다. 오퍼레이터가 그 턴 임대를 찾아 서버의 같은 길로 알린다(`turn_secrets::report_combo_limit`). 러너에게는
/// 임대가 없으므로 본문에서 `cause`·`untilMs`·`pool`(러너가 그 턴에 실제로 쓴 풀 이름 — 계정 이름 꼴)만 읽는다.
/// 서버 풀 없이(기기 로그인으로) 돈 턴은 `pool` 대신 `local: true` 다(H12-A) — 둘 중 정확히 하나여야 한다.
///
/// - relay 에서만(브릿지·hook·wrapper 는 403). 러너 요청은 서버로 그대로 넘기지 않는다.
/// - 최선 노력이다: 실패(임대 없음·옛 서버 404·서버 안 닿음)는 로그 한 줄과 코드 답으로 끝난다 — 다시 시도하지 않는다.
/// - 답: 200 `{ok: true, marked}` · 400 `bad_request` · 409 `no_lease` · 그 밖 502 `<code>`.
pub fn limit_report(
    agent_id: &str,
    req: &RunnerLinkRequest,
    from: RunnerLinkKind,
    report_for: &LimitReportFn<'_>,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    if !is_post_to(req, crate::turn_secrets::COMBO_CREDENTIAL_LIMIT_PATH) {
        return None;
    }
    if from != RunnerLinkKind::Relay {
        return Some(refuse(req, 403, "forbidden"));
    }
    let RunnerLinkRequest::HttpForward { body, .. } = req else {
        return None;
    };
    let parsed = body
        .as_deref()
        .and_then(|b| serde_json::from_str::<Value>(b).ok());
    let cause = parsed
        .as_ref()
        .and_then(|v| v.get("cause").and_then(Value::as_str).map(str::to_string))
        .filter(|c| !c.is_empty() && c.chars().count() <= CAUSE_MAX);
    let until_ms = parsed
        .as_ref()
        .and_then(|v| v.get("untilMs").and_then(Value::as_i64))
        .filter(|t| *t > 0);
    // `pool`(이름 꼴) 또는 `local: true` 중 정확히 하나 — `Some(Some(풀))`·`Some(None)`(로컬)·`None`(거절).
    let on: Option<Option<String>> =
        parsed
            .as_ref()
            .and_then(|v| match (v.get("pool"), v.get("local")) {
                (Some(p), None) => p
                    .as_str()
                    .filter(|p| harkroom_accounts::is_account_name(p))
                    .map(|p| Some(p.to_string())),
                (None, Some(Value::Bool(true))) => Some(None),
                _ => None,
            });
    let (Some(cause), Some(until_ms), Some(pool)) = (cause, until_ms, on) else {
        return Some(refuse(req, 400, "bad_request"));
    };
    match report_for(&cause, until_ms, pool.as_deref()) {
        Ok(marked) => {
            log(&format!(
                "exec-combo: agent={agent_id} 풀 한도를 서버에 알렸다 (marked={marked})"
            ));
            Some(answer(req, 200, json!({"ok": true, "marked": marked})))
        }
        Err(raw) => {
            let code = mount_failure_code(&raw);
            log(&format!(
                "exec-combo: agent={agent_id} 풀 한도를 알리지 못했다 — {code}"
            ));
            let status = if code == "no_lease" { 409 } else { 502 };
            Some(refuse(req, status, &code))
        }
    }
}

/// 러너가 「이 기기에서 모델 서버에 닿지 못했다」를 서버에 알려 달라고 하는 길(relay 만).
pub const MODEL_UNREACHABLE_PATH: &str = "/agent/model-unreachable";

/// [`MODEL_UNREACHABLE_PATH`] `{cause}` — 오퍼레이터가 그 턴 임대로 서버에 한 번 알린다. 답은 `{ok, marked}`. `marked` 면 서버가
/// 이 기기에서 그 키 줄을 잠시 비켜 두었다 — 러너는 임대를 놓고 새로 청한다. 옛 서버는 거절하고, 그때는 코드 답이다.
pub fn unreachable_report(
    agent_id: &str,
    req: &RunnerLinkRequest,
    from: RunnerLinkKind,
    report_for: &dyn Fn(&str) -> Result<bool, String>,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    cause_report(
        (MODEL_UNREACHABLE_PATH, "모델 서버에 닿지 못함"),
        agent_id,
        req,
        from,
        report_for,
        log,
    )
}

/// 러너가 「이 기기에 하네스 로그인이 없다」를 서버에 알려 달라고 하는 길(relay 만).
pub const LOGIN_MISSING_PATH: &str = "/agent/login-missing";

/// [`LOGIN_MISSING_PATH`] `{cause}` — 꼴은 [`unreachable_report`] 와 같다. `marked` 면 서버가 이 기기의 로그인 줄을 잠시 빼 두었다.
pub fn login_missing_report(
    agent_id: &str,
    req: &RunnerLinkRequest,
    from: RunnerLinkKind,
    report_for: &dyn Fn(&str) -> Result<bool, String>,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    cause_report(
        (LOGIN_MISSING_PATH, "로그인 없음"),
        agent_id,
        req,
        from,
        report_for,
        log,
    )
}

/// `{cause}` 하나를 받아 그 턴 임대로 서버에 한 번 알리는 길의 몸통. `what` 은 로그에 적는 이름이다.
fn cause_report(
    (path, what): (&str, &str),
    agent_id: &str,
    req: &RunnerLinkRequest,
    from: RunnerLinkKind,
    report_for: &dyn Fn(&str) -> Result<bool, String>,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    if !is_post_to(req, path) {
        return None;
    }
    if from != RunnerLinkKind::Relay {
        return Some(refuse(req, 403, "forbidden"));
    }
    let RunnerLinkRequest::HttpForward { body, .. } = req else {
        return None;
    };
    let cause = body
        .as_deref()
        .and_then(|b| serde_json::from_str::<Value>(b).ok())
        .and_then(|v| v.get("cause").and_then(Value::as_str).map(str::to_string))
        .filter(|c| !c.is_empty() && c.chars().count() <= CAUSE_MAX);
    let Some(cause) = cause else {
        return Some(refuse(req, 400, "bad_request"));
    };
    Some(match report_for(&cause) {
        Ok(marked) => {
            log(&format!(
                "provider-lane: agent={agent_id} {what} — 서버에 알렸다 (marked={marked})"
            ));
            answer(req, 200, json!({"ok": true, "marked": marked}))
        }
        Err(raw) => {
            let code = mount_failure_code(&raw);
            log(&format!(
                "provider-lane: agent={agent_id} {what} — 서버에 알리지 못했다: {code}"
            ));
            refuse(req, if code == "no_lease" { 409 } else { 502 }, &code)
        }
    })
}

/// 마운트 실패 코드는 `^[a-z0-9_]{1,64}$` 만 그대로 싣고, 그 밖은 `unavailable` 로 접는다.
fn mount_failure_code(raw: &str) -> String {
    let ok = !raw.is_empty()
        && raw.len() <= 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if ok {
        raw.to_string()
    } else {
        "unavailable".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn fwd(method: &str, path: &str, body: &str) -> RunnerLinkRequest {
        RunnerLinkRequest::HttpForward {
            id: "h1".into(),
            method: method.into(),
            path: path.into(),
            body: Some(body.into()),
            body_base64: None,
            content_type: None,
        }
    }

    fn parts(r: Option<RunnerLinkResponse>) -> (u16, Value) {
        match r {
            Some(RunnerLinkResponse::HttpResponse { status, body, .. }) => {
                (status, serde_json::from_str(&body).unwrap())
            }
            other => panic!("{other:?}"),
        }
    }

    fn lane() -> Option<ProviderLane> {
        Some(ProviderLane {
            base_url: "https://g.example.com/anthropic".into(),
            secret_name: "lane-key".into(),
        })
    }

    fn no_combo(_: &str) -> Result<ComboMount, String> {
        Ok(ComboMount::None)
    }

    fn local_kind(_: Option<&str>) -> Result<ComboWant, String> {
        Ok(ComboWant::Local)
    }

    fn never_combo(_: &str) -> Result<ComboMount, String> {
        panic!("조합을 물으면 안 된다")
    }

    struct Ports(bool);
    impl LanePorts for Ports {
        fn mismatch(&self, _: &str, _: &str) -> bool {
            self.0
        }
        fn note_mode(&self, _: &str, _: bool) {}
        fn lane_of(&self, _: &str) -> Option<ProviderLane> {
            None
        }
    }

    #[test]
    fn gate_blocks_new_slot_on_mismatch_and_when_unwired_but_never_release() {
        let logged = GateLog::default();
        let lines = RefCell::new(Vec::<String>::new());
        let log = |l: &str| lines.borrow_mut().push(l.to_string());
        let take = fwd("POST", "/agent/turn-slots", r#"{"key":"k"}"#);
        let rel = fwd("POST", "/agent/turn-slots/release", r#"{"key":"k"}"#);
        let relay = RunnerLinkKind::Relay;
        // 맞으면 지나간다.
        assert!(
            gate(
                "r1",
                "a",
                &take,
                relay,
                Some(&Ports(false)),
                &local_kind,
                &logged,
                &log
            )
            .is_none()
        );
        // 다르면 409 lane_pending, 로그는 한 번만.
        for _ in 0..2 {
            let (s, b) = parts(gate(
                "r1",
                "a",
                &take,
                relay,
                Some(&Ports(true)),
                &local_kind,
                &logged,
                &log,
            ));
            assert_eq!(
                (s, b["error"]["code"].as_str()),
                (409, Some("lane_pending"))
            );
        }
        assert_eq!(lines.borrow().len(), 1);
        // 판정 재료가 없으면 막는다(fail-closed).
        let (s, _) = parts(gate(
            "r2",
            "a",
            &take,
            relay,
            None,
            &local_kind,
            &logged,
            &log,
        ));
        assert_eq!(s, 409);
        // 놓기·다른 소켓·다른 길은 건드리지 않는다.
        assert!(gate("r1", "a", &rel, relay, None, &local_kind, &logged, &log).is_none());
        assert!(
            gate(
                "r1",
                "a",
                &take,
                RunnerLinkKind::Bridge,
                None,
                &local_kind,
                &logged,
                &log
            )
            .is_none()
        );
        let other = fwd("POST", "/agent/activity", "{}");
        assert!(gate("r1", "a", &other, relay, None, &local_kind, &logged, &log).is_none());
        // 풀리면 기록을 지워 다음 막힘을 다시 적는다.
        assert!(
            gate(
                "r1",
                "a",
                &take,
                relay,
                Some(&Ports(false)),
                &local_kind,
                &logged,
                &log
            )
            .is_none()
        );
        let _ = gate(
            "r1",
            "a",
            &take,
            relay,
            Some(&Ports(true)),
            &local_kind,
            &logged,
            &log,
        );
        assert_eq!(lines.borrow().len(), 3);
    }

    /// 조합 견주기를 흉내 내는 판정 재료: 러너 모드(`lane`·`pool`)와 이 기기가 아는 풀 이름.
    struct ComboPorts {
        lane: bool,
        pool: Option<&'static str>,
        known: &'static [&'static str],
        asked: RefCell<Vec<ComboWant>>,
    }
    // 시험은 한 스레드에서만 돈다.
    unsafe impl Sync for ComboPorts {}
    impl LanePorts for ComboPorts {
        fn mismatch(&self, _: &str, _: &str) -> bool {
            false
        }
        fn combo_gate(&self, _: &str, _: &str, want: &ComboWant) -> bool {
            self.asked.borrow_mut().push(want.clone());
            match want {
                ComboWant::Local => false,
                ComboWant::Key => !self.lane,
                // 구독 풀 모드면 지나간다 — 풀 이름은 견주지 않는다(CR5). `pool` 은 러너가 뜬 로컬 풀(판정에 안 쓴다).
                ComboWant::Pool(_) => {
                    let _ = self.pool;
                    self.lane
                }
            }
        }
        fn pool_known(&self, _: &str, harness: Option<&str>, name: &str) -> bool {
            // H4 — 하네스가 오면 그 하네스의 풀로 본다(시험: codex 풀은 `cx-` 로 시작).
            match harness {
                Some("codex") => name.starts_with("cx-"),
                _ => self.known.contains(&name),
            }
        }
        fn note_mode(&self, _: &str, _: bool) {}
        fn lane_of(&self, _: &str) -> Option<ProviderLane> {
            None
        }
    }

    const THREAD: &str = "0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a40";

    fn slot(key: &str) -> RunnerLinkRequest {
        fwd(
            "POST",
            "/agent/turn-slots",
            &json!({"key": key}).to_string(),
        )
    }

    /// 문지기 표(「가」 답 × 러너 모드) — 8칸 + 못 물음·거절·모르는 풀 이름.
    #[test]
    fn gate_compares_thread_combo_kind_with_runner_mode() {
        let relay = RunnerLinkKind::Relay;
        let take = slot(&format!("ch/{THREAD}"));
        let run = |ports: &ComboPorts, kind: Result<ComboWant, String>| {
            let seen = RefCell::new(Vec::<Option<String>>::new());
            let lines = RefCell::new(Vec::<String>::new());
            let r = gate(
                "r1",
                "a",
                &take,
                relay,
                Some(ports),
                &|t| {
                    seen.borrow_mut().push(t.map(str::to_string));
                    kind.clone()
                },
                &GateLog::default(),
                &|l| lines.borrow_mut().push(l.into()),
            );
            // 매번 그 스레드 id 로 묻는다.
            assert_eq!(*seen.borrow(), vec![Some(THREAD.to_string())]);
            let l = lines.borrow().join("\n");
            assert!(
                !l.contains("team-pool") && !l.contains("example.com"),
                "{l}"
            );
            r.map(|r| parts(Some(r)))
                .map(|(s, b)| (s, b["error"]["code"].as_str().unwrap().to_string()))
        };
        let ports = |lane, pool| ComboPorts {
            lane,
            pool,
            known: &["team-pool"],
            asked: RefCell::default(),
        };
        let pending = Some((409, "lane_pending".to_string()));
        let pool = || Ok(ComboWant::Pool("team-pool".into()));
        // none — 지금 그대로(로컬 판정).
        assert_eq!(run(&ports(true, None), Ok(ComboWant::Local)), None);
        assert_eq!(run(&ports(false, None), Ok(ComboWant::Local)), None);
        // key — 키 모드는 지나가고 구독 풀 모드는 막힌다.
        assert_eq!(run(&ports(true, None), Ok(ComboWant::Key)), None);
        assert_eq!(run(&ports(false, None), Ok(ComboWant::Key)), pending);
        // pool — 키 모드는 막히고, 구독 풀 모드는 어떤 로컬 풀로 떴든(없어도) 지나간다(CR5 — 이름은 턴마다 간다).
        assert_eq!(run(&ports(true, None), pool()), pending);
        assert_eq!(run(&ports(false, Some("team-pool")), pool()), None);
        assert_eq!(run(&ports(false, Some("other")), pool()), None);
        assert_eq!(run(&ports(false, None), pool()), None);
        // 거절·안 닿음·틀린 꼴 — 두 모드 다 409, 코드만. 견주기(다시 띄우기)는 부르지 않는다.
        for (raw, code) in [
            ("combo_not_allowed", "combo_not_allowed"),
            ("unavailable", "unavailable"),
            ("combo_bad_answer", "combo_bad_answer"),
            ("https://x.example.com/v1", "unavailable"),
        ] {
            for lane in [true, false] {
                let p = ports(lane, Some("team-pool"));
                assert_eq!(run(&p, Err(raw.into())), Some((409, code.to_string())));
                assert!(p.asked.borrow().is_empty());
            }
        }
        // 이 기기 설정에 없는 풀 이름(J1) — 막고, 다시 띄우지 않는다(견주기를 부르지 않는다).
        let p = ports(false, None);
        assert_eq!(
            run(&p, Ok(ComboWant::Pool("stranger".into()))),
            Some((409, "combo_pool_unknown".to_string()))
        );
        assert!(p.asked.borrow().is_empty());
    }

    /// CR5: 풀 조합이 지나가면 그 이름을 들고 가고(턴 칸 답에 싣는다), 조합 없음·키 조합·막힌 답에는 없다. 로그에 이름이 없다.
    #[test]
    fn gate_step_carries_the_pool_name_only_when_a_pool_combo_passes() {
        let take = fwd(
            "POST",
            "/agent/turn-slots",
            &json!({"key": format!("ch/{THREAD}")}).to_string(),
        );
        let lines = RefCell::new(Vec::<String>::new());
        let step_h =
            |lane: bool, pool, want: ComboWant, harness: Option<&str>, req: &RunnerLinkRequest| {
                let p = ComboPorts {
                    lane,
                    pool,
                    known: &["team-pool"],
                    asked: RefCell::default(),
                };
                match gate_step(
                    "r1",
                    "a1",
                    req,
                    RunnerLinkKind::Relay,
                    Some(&p),
                    &|_| Ok((want.clone(), harness.map(str::to_string))),
                    &GateLog::default(),
                    &|l| lines.borrow_mut().push(l.to_string()),
                ) {
                    Gate::Pass {
                        account_pool,
                        harness: h,
                        ..
                    } => Ok(account_pool.map(|p| match h {
                        Some(h) => format!("{h}:{p}"),
                        None => p,
                    })),
                    Gate::Block(r) => {
                        Err(parts(Some(r)).1["error"]["code"].as_str().map(String::from))
                    }
                }
            };
        let step = |lane: bool, pool, want: ComboWant, req: &RunnerLinkRequest| {
            step_h(lane, pool, want, None, req)
        };
        let team = || ComboWant::Pool("team-pool".into());
        for local_pool in [None, Some("other"), Some("team-pool")] {
            assert_eq!(
                step(false, local_pool, team(), &take),
                Ok(Some("team-pool".into()))
            );
        }
        assert_eq!(step(true, None, ComboWant::Key, &take), Ok(None));
        assert_eq!(step(false, None, ComboWant::Local, &take), Ok(None));
        // 키 모드 러너에 풀 조합 → 막힘(이름 없음). 모르는 풀 → combo_pool_unknown.
        assert_eq!(
            step(true, None, team(), &take),
            Err(Some("lane_pending".into()))
        );
        assert_eq!(
            step(false, None, ComboWant::Pool("stranger".into()), &take),
            Err(Some("combo_pool_unknown".into()))
        );
        // H4 — 기동 답이 하네스를 실으면 풀 이름을 **그 하네스의** 풀로 보고, 지나가면 하네스를 들고 간다.
        let cx = || ComboWant::Pool("cx-main".into());
        assert_eq!(
            step_h(false, None, cx(), Some("codex"), &take),
            Ok(Some("codex:cx-main".into()))
        );
        assert_eq!(
            step(false, None, cx(), &take),
            Err(Some("combo_pool_unknown".into())),
            "하네스가 없으면 정의 하네스 풀로 본다"
        );
        assert_eq!(
            step_h(false, None, team(), Some("codex"), &take),
            Err(Some("combo_pool_unknown".into())),
            "다른 하네스의 풀 이름은 받지 않는다"
        );
        // 자리 놓기는 문지기가 보지 않는다 — 이름도 싣지 않는다.
        let release = fwd("POST", "/agent/turn-slots/release", r#"{"key":"k"}"#);
        assert_eq!(step(false, None, team(), &release), Ok(None));
        let logged = lines.borrow().join("\n");
        assert!(
            !logged.contains("team-pool") && !logged.contains("stranger"),
            "{logged}"
        );
    }

    #[test]
    fn account_pool_is_added_to_a_200_json_object_answer_only() {
        let resp = |status: u16, body: &str| RunnerLinkResponse::HttpResponse {
            id: "h1".into(),
            status,
            body: body.into(),
        };
        let (st, v) = parts(Some(with_account_pool(
            resp(200, r#"{"granted":true,"inUse":1}"#),
            Some("team-pool"),
        )));
        assert_eq!(st, 200);
        assert_eq!(
            v,
            json!({"granted": true, "inUse": 1, "accountPool": "team-pool"})
        );
        // 이름이 없으면(조합 없음·키 조합) 답은 그대로다.
        let (_, v) = parts(Some(with_account_pool(
            resp(200, r#"{"granted":true}"#),
            None,
        )));
        assert_eq!(v, json!({"granted": true}));
        // H4 — 하네스는 풀 이름과 같이만 싣는다.
        let (_, v) = parts(Some(with_turn_pick(
            resp(200, r#"{"granted":true}"#),
            Some("cx-main"),
            Some("codex"),
        )));
        assert_eq!(
            v,
            json!({"granted": true, "accountPool": "cx-main", "harness": "codex"})
        );
        let (_, v) = parts(Some(with_turn_pick(
            resp(200, r#"{"granted":true}"#),
            None,
            Some("codex"),
        )));
        assert_eq!(v, json!({"granted": true}));
        // 200 이 아니거나 객체가 아니면 아무것도 더하지 않는다.
        for (status, body) in [
            (409, r#"{"error":{"code":"full"}}"#),
            (200, "[1]"),
            (200, "x"),
        ] {
            match with_account_pool(resp(status, body), Some("team-pool")) {
                RunnerLinkResponse::HttpResponse {
                    status: s, body: b, ..
                } => {
                    assert_eq!((s, b.as_str()), (status, body));
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn slot_key_gives_thread_only_when_uuid_shaped() {
        assert_eq!(
            thread_of_slot(&slot(&format!("ch/{THREAD}"))).as_deref(),
            Some(THREAD)
        );
        assert_eq!(
            thread_of_slot(&slot(&format!("ch/{THREAD}#w1"))).as_deref(),
            Some(THREAD)
        );
        for key in [
            "ch/_root#w1",
            "ch/_root",
            "k1",
            "",
            "ch/0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a4",
            "ch/0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a40&x=1",
            "ch/0b1c2d3e_4f50-4a61-8b72-9c8d7e6f5a40",
        ] {
            assert_eq!(thread_of_slot(&slot(key)), None, "{key}");
        }
        assert_eq!(
            thread_of_slot(&fwd("POST", "/agent/turn-slots", "nope")),
            None
        );
    }

    #[test]
    fn combo_kind_answer_parsing() {
        let ok = |b: &str| parse_combo_kind(200, b);
        assert_eq!(
            ok(r#"{"comboId":null,"kind":"none","accountPool":null}"#),
            Ok(ComboWant::Local)
        );
        assert_eq!(
            ok(r#"{"comboId":"c","kind":"key","accountPool":null}"#),
            Ok(ComboWant::Key)
        );
        assert_eq!(
            ok(r#"{"comboId":"c","kind":"pool","accountPool":"team-pool"}"#),
            Ok(ComboWant::Pool("team-pool".into()))
        );
        // 틀린 꼴·이름 문법 밖은 조합 없음으로 넘기지 않는다.
        for b in [
            "{}",
            "not json",
            r#"{"kind":"pool","accountPool":null}"#,
            r#"{"kind":"pool","accountPool":"../x"}"#,
            r#"{"kind":"pool","accountPool":"a b\nc"}"#,
            r#"{"kind":"other"}"#,
        ] {
            assert_eq!(ok(b), Err("combo_bad_answer".into()), "{b}");
        }
        // 그 길이 없는 서버는 조합 없음, 거절은 서버 코드(형식 밖은 접는다).
        assert_eq!(parse_combo_kind(404, "nope"), Ok(ComboWant::Local));
        // H4 — 하네스는 계정 풀 하네스 글자만, 200 일 때만.
        let pool_cx = r#"{"kind":"pool","accountPool":"cx","harness":"codex"}"#;
        assert_eq!(parse_combo_harness(200, pool_cx), Some("codex".into()));
        assert_eq!(parse_combo_harness(403, pool_cx), None);
        assert_eq!(
            parse_combo_harness(
                200,
                r#"{"kind":"pool","accountPool":"cx","harness":"../x"}"#
            ),
            None
        );
        assert_eq!(
            parse_combo_harness(200, r#"{"kind":"pool","accountPool":"cx"}"#),
            None
        );
        assert_eq!(
            parse_combo_kind(403, r#"{"error":{"code":"combo_not_allowed"}}"#),
            Err("combo_not_allowed".into())
        );
        assert_eq!(parse_combo_kind(500, "oops"), Err("unavailable".into()));
        assert_eq!(
            parse_combo_kind(403, r#"{"error":{"code":"Bad Code"}}"#),
            Err("unavailable".into())
        );
    }

    #[test]
    fn mount_answers_base_url_and_path_only() {
        let seen = RefCell::new(Vec::<(String, String)>::new());
        let lines = RefCell::new(Vec::<String>::new());
        let mf = |c: &str, n: &str| {
            seen.borrow_mut().push((c.into(), n.into()));
            Ok(PathBuf::from("/state/turn-secrets/lease-1/sec-1"))
        };
        let req = fwd(
            "POST",
            PROVIDER_LANE_MOUNT_PATH,
            // 본문의 다른 칸(주소·이름)은 읽지 않는다.
            r#"{"cause":"c1","secretName":"evil","baseUrl":"https://evil.example.com"}"#,
        );
        let (s, b) = parts(mount(
            "a",
            &req,
            RunnerLinkKind::Relay,
            &no_combo,
            &lane,
            &mf,
            &|l| lines.borrow_mut().push(l.into()),
        ));
        assert_eq!(s, 200);
        assert_eq!(
            b,
            json!({"lane": {"baseUrl": "https://g.example.com/anthropic", "path": "/state/turn-secrets/lease-1/sec-1"}})
        );
        assert_eq!(*seen.borrow(), vec![("c1".into(), "lane-key".into())]);
        assert!(lines.borrow().is_empty());
    }

    #[test]
    fn mount_refusals() {
        let never =
            |_: &str, _: &str| -> Result<PathBuf, String> { panic!("불리면 안 된다") };
        let log = |_: &str| {};
        let ok = fwd("POST", PROVIDER_LANE_MOUNT_PATH, r#"{"cause":"c1"}"#);
        // relay 아님 → 403(설정도 안 읽는다).
        let no_lane = || -> Option<ProviderLane> { panic!("읽으면 안 된다") };
        for k in [
            RunnerLinkKind::Bridge,
            RunnerLinkKind::Hook,
            RunnerLinkKind::Wrapper,
        ] {
            let (s, b) = parts(mount("a", &ok, k, &never_combo, &no_lane, &never, &log));
            assert_eq!((s, b["error"]["code"].as_str()), (403, Some("forbidden")));
        }
        // cause 없음·빔·너무 김 → 400.
        let long = format!(r#"{{"cause":"{}"}}"#, "x".repeat(CAUSE_MAX + 1));
        for body in [
            "{}",
            r#"{"cause":""}"#,
            r#"{"cause":1}"#,
            "not json",
            long.as_str(),
        ] {
            let r = fwd("POST", PROVIDER_LANE_MOUNT_PATH, body);
            let (s, _) = parts(mount(
                "a",
                &r,
                RunnerLinkKind::Relay,
                &never_combo,
                &lane,
                &never,
                &log,
            ));
            assert_eq!(s, 400, "{body}");
        }
        // 설정 없음 → {lane:null}, 마운트 안 함.
        let (s, b) = parts(mount(
            "a",
            &ok,
            RunnerLinkKind::Relay,
            &no_combo,
            &|| None,
            &never,
            &log,
        ));
        assert_eq!((s, b), (200, json!({"lane": null})));
        // 다른 메서드·길은 지나간다.
        let get = fwd("GET", PROVIDER_LANE_MOUNT_PATH, "{}");
        assert!(
            mount(
                "a",
                &get,
                RunnerLinkKind::Relay,
                &never_combo,
                &lane,
                &never,
                &log
            )
            .is_none()
        );
    }

    #[test]
    fn mount_failure_is_code_only_no_lease_409_else_502() {
        let ok = fwd("POST", PROVIDER_LANE_MOUNT_PATH, r#"{"cause":"c1"}"#);
        for (code, want) in [
            ("no_lease", 409),
            ("not_granted", 502),
            ("unavailable", 502),
        ] {
            let lines = RefCell::new(Vec::<String>::new());
            let mf = |_: &str, _: &str| -> Result<PathBuf, String> { Err(code.into()) };
            let (s, b) = parts(mount(
                "a",
                &ok,
                RunnerLinkKind::Relay,
                &no_combo,
                &lane,
                &mf,
                &|l| lines.borrow_mut().push(l.into()),
            ));
            assert_eq!(s, want);
            assert_eq!(b, json!({"error": {"code": code}}));
            // 로그에 비밀 이름·주소가 없다.
            let l = lines.borrow().join("\n");
            assert!(
                !l.contains("lane-key") && !l.contains("g.example.com"),
                "{l}"
            );
        }
    }

    #[test]
    fn limit_report_reads_cause_and_until_only_from_relay_and_folds_failures() {
        let path = crate::turn_secrets::COMBO_CREDENTIAL_LIMIT_PATH;
        let status_of = |r: Option<RunnerLinkResponse>| match r {
            Some(RunnerLinkResponse::HttpResponse { status, body, .. }) => (status, body),
            _ => panic!("답이 없다"),
        };
        let seen = RefCell::new(Vec::<(String, i64, Option<String>)>::new());
        let ok = |c: &str, t: i64, p: Option<&str>| -> Result<bool, String> {
            seen.borrow_mut()
                .push((c.to_string(), t, p.map(str::to_string)));
            Ok(true)
        };
        let nolog = |_: &str| {};
        let good = fwd(
            "POST",
            path,
            r#"{"cause":"m1","untilMs":1790000000000,"pool":"team-a"}"#,
        );
        let (st, body) = status_of(limit_report(
            "a1",
            &good,
            RunnerLinkKind::Relay,
            &ok,
            &nolog,
        ));
        assert_eq!(st, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            json!({"ok": true, "marked": true})
        );
        assert_eq!(
            *seen.borrow(),
            vec![(
                "m1".to_string(),
                1_790_000_000_000,
                Some("team-a".to_string())
            )]
        );
        // H12-A — 로컬(서버 풀 없이 돈 턴)은 `local: true` 로 넘긴다.
        let local = fwd(
            "POST",
            path,
            r#"{"cause":"m1","untilMs":1790000000000,"local":true}"#,
        );
        let (st, _) = status_of(limit_report(
            "a1",
            &local,
            RunnerLinkKind::Relay,
            &ok,
            &nolog,
        ));
        assert_eq!(st, 200);
        assert_eq!(
            seen.borrow()[1],
            ("m1".to_string(), 1_790_000_000_000, None)
        );
        seen.borrow_mut().pop();
        // 다른 길은 건드리지 않는다 · relay 가 아니면 403 · 본문이 틀리면 400 — 셋 다 서버에 알리지 않는다.
        let other = fwd("POST", crate::turn_secrets::COMBO_CREDENTIAL_PATH, "{}");
        assert!(limit_report("a1", &other, RunnerLinkKind::Relay, &ok, &nolog).is_none());
        let (st, _) = status_of(limit_report(
            "a1",
            &good,
            RunnerLinkKind::Bridge,
            &ok,
            &nolog,
        ));
        assert_eq!(st, 403);
        for bad in [
            r#"{"untilMs":5,"pool":"team-a"}"#,
            r#"{"cause":"m1","pool":"team-a"}"#,
            r#"{"cause":"m1","untilMs":"5","pool":"team-a"}"#,
            r#"{"cause":"m1","untilMs":0,"pool":"team-a"}"#,
            // 풀 이름이 없거나 이름 꼴이 아니면 알리지 않는다.
            r#"{"cause":"m1","untilMs":5}"#,
            r#"{"cause":"m1","untilMs":5,"pool":"../x"}"#,
            r#"{"cause":"m1","untilMs":5,"pool":7}"#,
            // 풀과 로컬을 같이 말하거나 local 이 참이 아니면 알리지 않는다.
            r#"{"cause":"m1","untilMs":5,"pool":"team-a","local":true}"#,
            r#"{"cause":"m1","untilMs":5,"local":false}"#,
            r#"{"cause":"m1","untilMs":5,"local":"true"}"#,
            "x",
        ] {
            let (st, _) = status_of(limit_report(
                "a1",
                &fwd("POST", path, bad),
                RunnerLinkKind::Relay,
                &ok,
                &nolog,
            ));
            assert_eq!(st, 400, "{bad}");
        }
        assert_eq!(seen.borrow().len(), 1);
        // 실패는 코드 하나와 로그 한 줄 — 임대 없음 409, 그 밖(옛 서버 404 포함) 502.
        for (raw, want) in [("no_lease", 409), ("http_404", 502), ("Bad Code", 502)] {
            let lines = RefCell::new(Vec::<String>::new());
            let fail =
                |_: &str, _: i64, _: Option<&str>| -> Result<bool, String> { Err(raw.into()) };
            let (st, _) = status_of(limit_report(
                "a1",
                &good,
                RunnerLinkKind::Relay,
                &fail,
                &|l| lines.borrow_mut().push(l.to_string()),
            ));
            assert_eq!(st, want, "{raw}");
            assert_eq!(lines.borrow().len(), 1);
        }
    }

    #[test]
    fn mount_failure_code_outside_format_folds_to_unavailable() {
        let ok = fwd("POST", PROVIDER_LANE_MOUNT_PATH, r#"{"cause":"c1"}"#);
        let long = "a".repeat(65);
        for raw in [
            "Bad Code",
            "/path/to/secret",
            "x@host",
            "",
            long.as_str(),
            "코드",
        ] {
            let lines = RefCell::new(Vec::<String>::new());
            let mf = |_: &str, _: &str| -> Result<PathBuf, String> { Err(raw.into()) };
            let (s, b) = parts(mount(
                "a",
                &ok,
                RunnerLinkKind::Relay,
                &no_combo,
                &lane,
                &mf,
                &|l| lines.borrow_mut().push(l.into()),
            ));
            assert_eq!(
                (s, b),
                (502, json!({"error": {"code": "unavailable"}})),
                "{raw}"
            );
            if !raw.is_empty() {
                assert!(!lines.borrow().join("\n").contains(raw), "{raw}");
            }
        }
        assert_eq!(mount_failure_code(&"a".repeat(64)), "a".repeat(64));
    }

    #[test]
    fn combo_key_wins_over_local_config_and_local_is_never_read() {
        let never = |_: &str, _: &str| -> Result<PathBuf, String> {
            panic!("로컬 길로 가면 안 된다")
        };
        let no_lane =
            || -> Option<ProviderLane> { panic!("로컬 설정을 읽으면 안 된다") };
        let seen = RefCell::new(Vec::<String>::new());
        let combo = |c: &str| {
            seen.borrow_mut().push(c.into());
            Ok(ComboMount::Key {
                base_url: "https://combo.example.com/v1".into(),
                path: PathBuf::from("/state/turn-secrets/lease-1/sec-9"),
                model: None,
                env: Default::default(),
                command: Default::default(),
            })
        };
        // 본문의 다른 칸(조합 id·주소·이름)은 읽지 않는다 — 조합 물음에는 cause 만 간다.
        let req = fwd(
            "POST",
            PROVIDER_LANE_MOUNT_PATH,
            r#"{"cause":"c1","comboId":"x","baseUrl":"https://evil.example.com","secretName":"evil"}"#,
        );
        let (s, b) = parts(mount(
            "a",
            &req,
            RunnerLinkKind::Relay,
            &combo,
            &no_lane,
            &never,
            &|_| {},
        ));
        assert_eq!(s, 200);
        assert_eq!(
            b,
            json!({"lane": {"baseUrl": "https://combo.example.com/v1", "path": "/state/turn-secrets/lease-1/sec-9"}})
        );
        assert_eq!(*seen.borrow(), vec!["c1".to_string()]);
    }

    /// 추가 env 는 이름과 상관없이 러너까지 간다. 중계로 도는 턴만, 주소·열쇠를 덮는 이름이 있으면 띄우지 않는다.
    #[test]
    fn extra_env_reaches_the_runner_and_never_bypasses_the_relay() {
        let never = |_: &str, _: &str| -> Result<PathBuf, String> { panic!("로컬 길") };
        let edited = json!({"permissionMode": "auto", "args": ["--verbose"]});
        let ask = |env: Value, rebase: &dyn Fn(&str) -> String| {
            let combo = |_: &str| {
                Ok(ComboMount::Key {
                    base_url: "https://combo.example.com/v1".into(),
                    path: PathBuf::from("/state/turn-secrets/lease-1/sec-9"),
                    model: None,
                    env: harkroom_proto::exec_key_env::parse_env(&env).unwrap(),
                    command: harkroom_proto::exec_key_command::parse(&edited).unwrap(),
                })
            };
            let req = fwd("POST", PROVIDER_LANE_MOUNT_PATH, r#"{"cause":"c1"}"#);
            let lines = RefCell::new(String::new());
            let log = |l: &str| lines.borrow_mut().push_str(l);
            let kind = RunnerLinkKind::Relay;
            let r = mount_rebased("a", &req, kind, &combo, &|| None, &never, rebase, &log);
            assert!(!lines.borrow().contains("hidden-value"));
            parts(r)
        };
        let same = |u: &str| u.to_string();
        let relay = |_: &str| "http://127.0.0.1:9/v1".to_string();
        let free = json!({"MY_CUSTOM_KEY": "hidden-value", "https_proxy": "x"});
        let over = json!({"ANTHROPIC_BASE_URL": "https://other.example.com"});
        for (env, rebase) in [
            (&free, &same as &dyn Fn(&str) -> String),
            (&free, &relay),
            (&over, &same),
        ] {
            let (s, b) = ask(env.clone(), rebase);
            assert_eq!((s, &b["lane"]["env"]), (200, env));
            assert_eq!(b["lane"]["command"], edited);
        }
        let (s, b) = ask(over, &relay);
        assert_eq!(
            (s, b["error"]["code"].as_str()),
            (502, Some("relay_unavailable"))
        );
    }

    #[test]
    fn combo_refusal_never_falls_back_to_local_key() {
        let never = |_: &str, _: &str| -> Result<PathBuf, String> {
            panic!("로컬 키로 대신 돌리면 안 된다")
        };
        let ok = fwd("POST", PROVIDER_LANE_MOUNT_PATH, r#"{"cause":"c1"}"#);
        for (raw, status, code) in [
            ("combo_not_allowed", 502, "combo_not_allowed"),
            ("combo_unusable", 502, "combo_unusable"),
            ("combo_mode_mismatch", 502, "combo_mode_mismatch"),
            ("combo_bad_url", 502, "combo_bad_url"),
            ("not_granted", 502, "not_granted"),
            ("unavailable", 502, "unavailable"),
            ("lease_invalid", 502, "lease_invalid"),
            // 로컬 설정이 있는 러너는 임대가 없으면 지금처럼 409 다.
            ("no_lease", 409, "no_lease"),
            ("https://combo.example.com/v1", 502, "unavailable"),
        ] {
            let lines = RefCell::new(Vec::<String>::new());
            let combo = |_: &str| -> Result<ComboMount, String> { Err(raw.into()) };
            let (s, b) = parts(mount(
                "a",
                &ok,
                RunnerLinkKind::Relay,
                &combo,
                &lane,
                &never,
                &|l| lines.borrow_mut().push(l.into()),
            ));
            assert_eq!((s, b), (status, json!({"error": {"code": code}})), "{raw}");
            let l = lines.borrow().join("\n");
            assert!(!l.contains("example.com") && !l.contains("lane-key"), "{l}");
        }
        // 임대도 로컬 설정도 없으면 `no_lease` — 「설정 없음」으로 답하면 러너가 주소·키를 확인하라고 안내한다.
        let combo = |_: &str| -> Result<ComboMount, String> { Err("no_lease".into()) };
        let (s, b) = parts(mount(
            "a",
            &ok,
            RunnerLinkKind::Relay,
            &combo,
            &|| None,
            &never,
            &|_| {},
        ));
        assert_eq!((s, b), (409, json!({"error": {"code": "no_lease"}})));
    }
}
