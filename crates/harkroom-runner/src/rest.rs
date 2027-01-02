//! `HarkroomAgentClient`(`packages/agent/src/harkroom.ts`)의 **REST 절반** — 링크의 `http.forward` 로 가는 호출들과
//! 턴 열쇠(`turnKeys.ts`). MCP 절반(`call()`·`inbox.poll`·`message.*`)은 다음 조각이다.
//!
//! 서버는 여기 없다: 인증(오퍼레이터 토큰 + `X-Harkroom-Agent`)은 오퍼레이터가 붙인다 — 그래서 PAT 도 URL 도 없다.
//!
//! 정본과 다른 점(일부러):
//! - 링크가 끊기면 정본 `RelayClient.request` 는 status 0 응답을 주거나 던진다. 여기 `LinkClient::request` 는 **언제나
//!   status 0 응답**이다 — 정본에서 `catch` 로 갈리던 자리는 status 0 으로 같은 결말이 나게 했다(각 메서드 주석).
//! - `mergeGrants`·`mergeApprovals` 의 같은 GET 합치기(inflight)는 없다. 대신 `merge_grant_info()` 한 번으로 둘을 받는다.
//! - 서버가 준 모양을 `as T` 로 믿지 않는다 — 목록 칸이 모양이 틀리면 정본의 거름(빈 목록·null)과 같은 쪽으로 간다.

use harkroom_proto::p1::RunnerLinkResponse;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::link::{LinkClient, LinkRequest};

/// 임대 발급 요청에 싣는 이 러너의 턴 능력 표지(선택 칸 `caps`). `objective` — 시스템 프롬프트가 끝 선언
/// (`message.post` 의 `objective`·`objective.set`)을 가르친다. 서버는 이 표지가 있는 턴만 「선언을 아는 턴」으로 볼 수 있다.
pub const TURN_CAPS: [&str; 1] = ["objective"];
pub const TURN_KEYS_PATH: &str = "/agent/turn-keys";
pub const TURN_KEYS_END_PATH: &str = "/agent/turn-keys/end";
/// 오퍼레이터 장부에 그 부름의 임대가 만료됐는지 묻는 길 — `turn_leases::STATE_PATH` 와 같은 글자다.
pub const LEASE_STATE_PATH: &str = "/agent/turn-lease-state";
pub const PROVIDER_LANE_MOUNT_PATH: &str = "/agent/provider-lane/mount";
/// 서버가 맡은 MCP 로그인의 턴 토큰 — 오퍼레이터가 직접 답한다.
pub const TURN_MCP_PATH: &str = "/agent/turn-mcp";
/// 오퍼레이터 `provider_lane_mount::MODEL_UNREACHABLE_PATH` 와 같은 글자다.
pub const MODEL_UNREACHABLE_PATH: &str = "/agent/model-unreachable";
/// 오퍼레이터 `provider_lane_mount::LOGIN_MISSING_PATH` 와 같은 글자다.
pub const LOGIN_MISSING_PATH: &str = "/agent/login-missing";
pub const CLEANUP_REPORT_PATH: &str = "/agent/cleanup-report";
/// 풀 한도 알림 길(R4) — 오퍼레이터가 가로채 그 턴 임대로 서버의 같은 길에 알린다(러너에게는 임대가 없다).
pub const COMBO_CREDENTIAL_LIMIT_PATH: &str = "/agent/exec-combo/credential/limit";

/// 이 클라이언트가 링크에서 쓰는 표면. `LinkClient` 가 그대로 맞는다 — 시험은 가짜를 준다.
pub trait RunnerLink: Send + Sync {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse;
}

impl RunnerLink for LinkClient {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        LinkClient::request(self, req)
    }
}

/// 러너 링크를 공유 소유로 쓰는 손님(`AgentClients<Arc<LinkClient>>`).
impl RunnerLink for std::sync::Arc<LinkClient> {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        LinkClient::request(self, req)
    }
}

/// 러너 링크를 빌려 쓰는 손님(`AgentClients<&LinkClient>`) — 같은 링크 하나를 MCP·REST·오퍼레이터 알림이 함께 쓴다.
impl RunnerLink for &LinkClient {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        LinkClient::request(self, req)
    }
}

/// `http.forward` 의 답. **`Debug` 는 본문 길이만 보인다** — 본문에 토큰(턴 임대·lane 마운트)이 들 수 있다(security, B3a-2 낮음).
#[derive(Clone, PartialEq, Eq)]
pub struct HttpReply {
    pub status: u16,
    pub body: String,
}

impl std::fmt::Debug for HttpReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpReply")
            .field("status", &self.status)
            .field("body", &format_args!("<{} bytes>", self.body.len()))
            .finish()
    }
}

/// 정본 `harkroomError` — `status` 는 `isCredentialFailure` 가 읽는다(401·403 이면 harkroom 자격 실패).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarkroomError {
    pub message: String,
    pub status: Option<u16>,
}

impl HarkroomError {
    pub(crate) fn new(message: String, status: Option<u16>) -> Self {
        Self { message, status }
    }
    /// 정본 `isCredentialFailure` 의 harkroom 갈래: status 로만 판정한다(문구를 보지 않는다).
    pub fn is_credential(&self) -> bool {
        matches!(self.status, Some(401) | Some(403))
    }
}

impl std::fmt::Display for HarkroomError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HarkroomError {}

/// JS `encodeURIComponent` 와 같은 꼴(남기는 글자: 영숫자와 `-_.!~*'()`).
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// 턴 열쇠 — 하네스 아래에 주는 좁은 턴 자격(정본 `turnKeys.ts`). **`Debug` 는 값을 가린다**(security K3).
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct TurnKeys {
    pub bridge: String,
    pub shell: String,
}

impl std::fmt::Debug for TurnKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnKeys")
            .field("bridge", &"<redacted>")
            .field("shell", &"<redacted>")
            .finish()
    }
}

/// 32바이트 OS 난수 둘(hex 64자).
pub fn issue_turn_keys() -> TurnKeys {
    // 턴 키는 비밀이다 — OS 난수를 못 얻으면 약한 키로 넘어가지 않고 멈춘다.
    fn hex32() -> String {
        harkroom_os::rand::hex(32).expect("OS 난수")
    }
    TurnKeys {
        bridge: hex32(),
        shell: hex32(),
    }
}

/// 열쇠 값을 기록·로그 가림 목록에 넣을 때 쓴다.
pub fn turn_key_values(keys: Option<&TurnKeys>) -> Vec<String> {
    keys.map(|k| vec![k.bridge.clone(), k.shell.clone()])
        .unwrap_or_default()
}

/// 맡긴 턴 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTurn {
    pub turn_id: String,
    pub cause: Option<String>,
    pub keys: TurnKeys,
    /// 이 턴이 도는 작업 폴더. 오퍼레이터가 하네스의 말 대신 이것을 믿는다. 모르면 싣지 않는다.
    pub workspace: Option<String>,
    /// 셸 명령이 샌드박스에서 도는 턴. 오퍼레이터가 이 턴에 git 자격을 주지 않는다.
    pub boxed: bool,
}

/// 맡기지 못했다 — 그 턴은 띄우지 않는다. 문장에 열쇠 값을 싣지 않는다. `status: None` 은 링크(끊김).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnKeyRegisterError {
    pub status: Option<u16>,
}

impl std::fmt::Display for TurnKeyRegisterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = self
            .status
            .map(|s| s.to_string())
            .unwrap_or_else(|| "link".into());
        write!(
            f,
            "턴 자격을 오퍼레이터에 맡기지 못했다({s}) — 오퍼레이터가 이 판을 모르면 앱을 업데이트하라"
        )
    }
}

impl std::error::Error for TurnKeyRegisterError {}

/// 턴 임대(비밀 보관소). **`Debug` 는 토큰을 가린다.**
#[derive(Clone, PartialEq, Eq)]
pub struct TurnLease {
    pub id: String,
    pub token: String,
    pub expires_at: String,
    /// 서버가 이 임대를 정리 회차 임대로 판정했다(R2b, 발급 답의 `bgRound`). 오퍼레이터가 서버를 거치지 않는 도구(git 자격 등)를
    /// 먼저 거절하는 데 쓴다. 옛 서버는 칸이 없어 거짓이다.
    pub bg_round: bool,
    /// N2 — 서버가 이 턴의 작업 폴더 지문을 바란다(발급 답의 `workdirMark`, 서버 스위치가 켜졌을 때만 온다). 칸이 없으면(옛 서버·
    /// 스위치 꺼짐) 거짓이고 러너는 지문을 뜨지 않는다 — 작업 폴더에서 git 을 부르지 않는다.
    pub workdir_mark: bool,
    /// X5c — 서버가 (하네스, 자격)으로 고른 하네스(X5b `lease.harness`, `CRED_TIER` on ∧ 권한일 때만). 옛 서버·off 는 칸이
    /// 없어 `None` 이고 러너는 정의 하네스로 돈다. 이 러너가 모르는 이름도 `None`(로그 한 줄) — 서버는 러너가 아는 하네스만 받는다.
    pub harness: Option<crate::adapter::AgentHarness>,
    /// H6(H0 D5) — 서버가 그 턴 하네스에 맞춰 고른 모델·effort(H3 `lease.model`·`lease.effort`: 키 줄 → 같은 하네스 스레드 고정 →
    /// 하네스별 기본 → 기본 하네스면 에이전트 설정). 칸이 없으면(옛 서버·값 없음) `None` 이고 러너는 지금처럼 스레드 지정 → 정의로
    /// 돈다. 모양이 틀린 값은 argv 로 가지 않게 `None`(로그 한 줄).
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl std::fmt::Debug for TurnLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnLease")
            .field("id", &self.id)
            .field("token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .field("bg_round", &self.bg_round)
            .field("workdir_mark", &self.workdir_mark)
            .field("harness", &self.harness)
            .field("model", &self.model)
            .field("effort", &self.effort)
            .finish()
    }
}

/// H6 — 임대 답의 모델·effort 한 축. 이 값은 argv 로 가므로 스레드 지정과 같은 모양 검사를 한 겹 더 한다(`-` 시작은 다른
/// 플래그가 된다). 틀리면 버리고 그 축은 지금 길(스레드 지정 → 정의)로 돈다.
fn lease_axis(v: Option<String>, what: &str, cause: &str, log: &dyn Fn(&str)) -> Option<String> {
    let v = v.filter(|s| !s.is_empty())?;
    if crate::thread_model::safe_axis(Some(&v)) {
        Some(v)
    } else {
        log(&format!(
            "[secretLeases] 임대 {what} 값의 모양이 틀려 쓰지 않는다 cause={cause}"
        ));
        None
    }
}

/// 서버 `turn_lease_routes::TIER_WAIT_CODE` 와 같은 글자.
pub const TIER_WAIT_CODE: &str = "credential_tier_wait";
/// 서버 `turn_lease_routes::HELD_ELSEWHERE_FIELD` 와 같은 글자.
pub const HELD_ELSEWHERE_FIELD: &str = "heldElsewhere";
/// 서버 `turn_lease_routes::QUIET_WAIT_FIELD` 와 같은 글자.
pub const QUIET_WAIT_FIELD: &str = "quietWait";

/// 서버 `turn_lease_routes::CALL_TOO_OLD_FIELD` 와 같은 글자.
pub const CALL_TOO_OLD_FIELD: &str = "callTooOld";
/// 이어진 모델 거절 횟수를 적는 길(서버 `turn_lease_routes::model_rejects`).
pub const MODEL_REJECTS_PATH: &str = "/agent/model-rejects";

/// `issueTurnLease` 의 결말.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseOutcome {
    Lease(TurnLease),
    /// 409 `lease_used` — 앞 러너가 이미 받아 갔다. 호출부가 기다렸다 다시 묻는다.
    LeaseUsed,
    /// 409 `lease_used` + `heldElsewhere`(V10c) — 다른 기기가 **지금** 이 부름의 턴을 돌리고 있다. 실패 없이 기다린다.
    HeldElsewhere,
    /// 409 `credential_tier_wait` + `quietWait` — 이 기기에서는 그 자격 단계를 못 쓴다. 판에서 다른 기기가 잡거나 줄이 풀릴
    /// 때까지 실패 글 없이 길게 기다린다(8분 상한을 타지 않는다).
    TierWait,
    /// 0·5xx — 임대가 생겼는지조차 모른다(거절이 아니다).
    Unreachable,
    /// 403 `not_invoked` + `callTooOld` — 부름이 너무 오래돼 서버가 주지 않는다. [`LeaseOutcome::None`] 처럼 비밀 없이 돌고, 까닭만 안다.
    TooOld,
    /// 거절(403 not_invoked·404 보관소 꺼짐 등) — 비밀 없이 돈다.
    None,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApiGrantInfo {
    pub connectors: Vec<String>,
    pub delegatable: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolRuleSets {
    pub rules: Vec<String>,
    /// 합을 안 주는 옛 서버·끊김은 `None` — 부르는 쪽은 규칙 파일을 쓰지 않는다.
    pub reach: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeApproval {
    pub repo: String,
    pub number: i64,
    pub channel_id: String,
    pub thread_root_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeGrantInfo {
    pub repos: Vec<String>,
    pub approvals: Vec<MergeApproval>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimOutcome {
    Held,
    Taken,
    Unsupported,
    /// 409 `operator_outdated` — 이 기기의 오퍼레이터가 서버의 최소 판보다 낮아 새 스레드를 못 잡는다.
    /// 남이 쥔 것(`Taken`)이 아니다: 쥔 임대를 잃은 것으로 읽지 않는다.
    Outdated,
}

/// P2a C — 임대 본문에 더 싣는 작업 칸. 둘 다 `None` 이면 본문에 아무 칸도 더하지 않는다(스위치 꺼짐 = 옛 본문).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClaimScope<'a> {
    /// 서버가 돌려준 작업 — 하트비트·놓기에 그대로 되싣는다. 러너가 지어내지 않는다.
    pub work_id: Option<&'a str>,
    /// 그 턴을 띄운 글 — 작업을 아직 모르는 첫 잡기에서 서버가 이것으로 작업을 정한다.
    pub cause_message_id: Option<&'a str>,
}

impl ClaimScope<'_> {
    fn put(&self, body: &mut Value) {
        if let Some(w) = self.work_id.filter(|w| !w.is_empty()) {
            body["workId"] = json!(w);
        }
        if let Some(c) = self.cause_message_id.filter(|c| !c.is_empty()) {
            body["causeMessageId"] = json!(c);
        }
    }
}

/// 임대 200 본문의 `workId` — uuid 꼴이 아니거나(빈 값 포함) `null`·없으면 `None`(스레드 전체).
/// 서버도 uuid 로 검사해 돌려주지만, 이 값이 세션 키·작업 폴더 해시에 들어가므로 한 겹 더 막는다.
pub fn parse_claim_work(body: &str) -> Option<String> {
    serde_json::from_str::<Value>(body)
        .ok()?
        .get("workId")?
        .as_str()
        .filter(|w| is_uuid_shape(w))
        .map(str::to_owned)
}

fn is_uuid_shape(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// 오퍼레이터가 판에서 잡아 쥔 줄(I2d) — 턴 임대 발급에 실어 서버가 그 줄에 턴을 적게 한다(기록).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotWork {
    pub work_id: String,
    pub attempts: i64,
}

/// 턴 칸 답(200) 본문의 `work{workId,attempts}`. 없거나 모양이 다르면 `None`(옛 오퍼레이터 · 쥔 줄 없음).
fn parse_slot_work(body: &str) -> Option<SlotWork> {
    let v: Value = serde_json::from_str(body).ok()?;
    let w = v.get("work")?;
    let work_id = w.get("workId")?.as_str()?;
    let attempts = w.get("attempts")?.as_i64()?;
    (!work_id.is_empty() && work_id.len() <= 64 && attempts >= 0).then(|| SlotWork {
        work_id: work_id.to_string(),
        attempts,
    })
}

/// 턴 칸 답(200) 본문의 `accountPool`. 없으면 `Ok(None)`, 계정 이름 꼴이면 `Ok(Some)`, 그 밖(글이 아니거나 꼴이 다르다)은 `Err` —
/// 오퍼레이터가 정한 풀을 읽지 못한 채 다른 계정으로 돌리지 않는다.
fn parse_slot_pool(body: &str) -> Result<Option<String>, ()> {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return Ok(None);
    };
    match v.get("accountPool") {
        None => Ok(None),
        Some(Value::String(s)) if harkroom_accounts::is_account_name(s) => Ok(Some(s.clone())),
        Some(_) => Err(()),
    }
}

/// 턴 칸·터미널 풀 답(200) 본문의 `harness`(H4) — 오퍼레이터가 풀 이름과 같이 실은 그 줄의 하네스. 러너가 아는 하네스 글자만
/// 받고, 없거나 모르는 글자면 `None` 이다(그 턴은 정의 하네스로 짓고 임대 하네스가 오면 그때 다시 짓는다 — 지금 그대로).
fn parse_pick_harness(body: &str) -> Option<crate::adapter::AgentHarness> {
    let v: Value = serde_json::from_str(body).ok()?;
    v.get("accountPool")?.as_str()?;
    crate::adapter::AgentHarness::parse(v.get("harness")?.as_str()?)
}

/// 대화형 터미널 턴이 띄우기 전에 물은 그 스레드의 계정 풀(CR5, [`HarkroomRestClient::terminal_turn_pool`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalPool {
    /// 조합이 없다(또는 이 물음을 모르는 옛 오퍼레이터 — 그쪽은 조합 풀을 기동 env 에 싣는다). 기동 때 축으로 돈다.
    Boot,
    /// 그 스레드에 정해진 풀 — 그 풀 계정으로만 돈다.
    Pool(String),
    /// 띄우지 않는다. 코드는 고정 글자다(풀 이름·서버 글을 싣지 않는다).
    Refused(&'static str),
}

/// 터미널 풀 물음의 답을 읽는다. 200 `kind: local` → 기동 축, `pool` + 계정 이름 꼴 → 그 풀, `key` → 거절(터미널 턴은 키 값을
/// 받는 길이 없다). 404 는 이 물음을 모르는 옛 오퍼레이터다. 409 는 문지기의 거절 코드, 그 밖(끊김·틀린 꼴)은 확인 못 함 — 둘 다 띄우지 않는다.
fn parse_terminal_pool(status: u16, body: &str) -> TerminalPool {
    match status {
        200 => {
            let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            match (v.get("kind").and_then(Value::as_str), v.get("accountPool")) {
                (Some("local"), None) => TerminalPool::Boot,
                (Some("pool"), Some(Value::String(s))) if harkroom_accounts::is_account_name(s) => {
                    TerminalPool::Pool(s.clone())
                }
                (Some("key"), None) => TerminalPool::Refused("combo_key_terminal"),
                _ => TerminalPool::Refused("combo_bad_answer"),
            }
        }
        404 => TerminalPool::Boot,
        409 => TerminalPool::Refused(slot_refusal_code(body).unwrap_or("lane_pending")),
        _ => TerminalPool::Refused("unavailable"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotOutcome {
    Granted,
    Full,
    /// 오퍼레이터가 그 스레드의 실행 조합을 거절했다 — 다시 물어도 같은 답이다. 코드는 [`SLOT_REFUSAL_CODES`] 중 하나.
    Refused(&'static str),
    Unsupported,
}

/// 턴 자리 409 본문에서 「다시 물어도 같은 답」으로 읽는 거절 코드의 고정 목록. 이 밖(`lane_pending`·`unavailable`·
/// 코드 없음·모르는 글)은 꽉 참으로 읽어 조용히 다시 묻는다 — 본문의 글을 그대로 흘리지 않는다.
pub const SLOT_REFUSAL_CODES: &[&str] = &[
    "combo_pool_unknown",
    "combo_not_allowed",
    "combo_unusable",
    "combo_thread_mismatch",
    "combo_mode_mismatch",
    "combo_bad_url",
    "combo_bad_answer",
    // 자격 줄(CR2) — 키의 부여가 없거나 그 채널 것이 아니거나, 설정한 자격이 비었다. 다시 물어도 같은 답이다.
    "not_granted",
    "wrong_channel",
    "credential_blocked",
];

/// 스레드 임대 409 본문의 코드가 정확히 `operator_outdated` 인가. 본문이 없거나 못 읽으면 아니다(= 남이 쥠).
fn claim_refused_outdated(body: &str) -> bool {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/code")
                .and_then(Value::as_str)
                .map(|c| c == "operator_outdated")
        })
        .unwrap_or(false)
}

/// 409 본문(`{"error":{"code":…}}`)의 코드가 고정 목록에 있으면 그 목록의 값을 돌려준다.
fn slot_refusal_code(body: &str) -> Option<&'static str> {
    let v: Value = serde_json::from_str(body).ok()?;
    let raw = v.pointer("/error/code")?.as_str()?;
    SLOT_REFUSAL_CODES.iter().copied().find(|c| *c == raw)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedSkill {
    pub slug: String,
    pub body: String,
}

fn strings(v: Option<&Value>) -> Option<Vec<String>> {
    v.and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect()
    })
}

/// 연결 이름 꼴 `^[a-z0-9][a-z0-9_-]{0,63}$`.
fn is_connector_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

/// 서버 오류 코드 꼴 `^[a-z_]{1,40}$`.
fn is_error_code(s: &str) -> bool {
    !s.is_empty() && s.len() <= 40 && s.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
}

pub struct HarkroomRestClient<L: RunnerLink> {
    link: L,
    /// 지금 도는 턴의 열쇠 — 오퍼레이터가 바뀌면 다시 맡긴다(`re_register_turn_keys`). 디스크에 쓰지 않는다.
    open_turn_keys: Mutex<BTreeMap<String, OpenTurn>>,
    /// 턴 칸을 받을 때 오퍼레이터가 넘긴 쥔 줄(스레드 키 → 작업 id · 횟수, I2d). 칸을 놓으면 지운다. 디스크에 쓰지 않는다.
    slot_work: Mutex<BTreeMap<String, SlotWork>>,
    /// 턴 칸을 받을 때 오퍼레이터가 넘긴 그 턴의 계정 풀(스레드 키 → 풀 이름, CR5). 칸을 놓으면 지운다. 디스크·로그에 쓰지 않는다.
    slot_pool: Mutex<BTreeMap<String, String>>,
    /// 그 풀과 같이 실려 온 줄 하네스(스레드 키 → 하네스, H4). 칸을 놓으면 지운다.
    slot_harness: Mutex<BTreeMap<String, crate::adapter::AgentHarness>>,
}

impl<L: RunnerLink> HarkroomRestClient<L> {
    pub fn new(link: L) -> Self {
        Self {
            link,
            open_turn_keys: Mutex::new(BTreeMap::new()),
            slot_work: Mutex::new(BTreeMap::new()),
            slot_pool: Mutex::new(BTreeMap::new()),
            slot_harness: Mutex::new(BTreeMap::new()),
        }
    }

    /// `http.forward` 한 번. `body` 가 있으면 JSON 으로 싣는다.
    pub fn forward(&self, method: &str, path: &str, body: Option<&Value>) -> HttpReply {
        let req = LinkRequest::Http {
            method: method.to_string(),
            path: path.to_string(),
            body: body.map(|b| b.to_string()),
            content_type: body.map(|_| "application/json".to_string()),
        };
        match self.link.request(req) {
            RunnerLinkResponse::HttpResponse { status, body, .. } => HttpReply { status, body },
            // http.forward 에 MCP 답이 오는 일은 없다 — 확인하지 못한 것으로 친다.
            RunnerLinkResponse::McpResponse { .. } | RunnerLinkResponse::McpError { .. } => {
                HttpReply {
                    status: 0,
                    body: "unexpected mcp response".into(),
                }
            }
        }
    }

    /// 정본 `rest<T>`: 2xx 가 아니면 status 를 실어 실패. 빈 본문은 `Null`.
    fn rest(
        &self,
        method: &str,
        path: &str,
        what: &str,
        body: Option<&Value>,
    ) -> Result<Value, HarkroomError> {
        let res = self.forward(method, path, body);
        if !(200..300).contains(&res.status) {
            let tail = if res.status == 0 {
                format!(" ({})", res.body)
            } else {
                String::new()
            };
            return Err(HarkroomError::new(
                format!("{what} 실패: {}{tail}", res.status),
                (res.status != 0).then_some(res.status),
            ));
        }
        if res.body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&res.body)
            .map_err(|e| HarkroomError::new(format!("{what}: JSON 이 아니다 ({e})"), None))
    }

    /// 서버가 들고 있는 자기 정의(`GET /agent/config`). 모양(`AgentView`)은 그대로 넘긴다.
    pub fn definition(&self) -> Result<Value, HarkroomError> {
        self.rest("GET", "/agent/config", "agent/config", None)
    }

    /// 이 스레드에서 쓸 모델·effort. 실패는 던진다 — 물러날지는 호출자가 정한다.
    pub fn thread_model(&self, message_id: &str) -> Result<Value, HarkroomError> {
        self.rest(
            "GET",
            &format!(
                "/agent/thread-model?messageId={}",
                encode_uri_component(message_id)
            ),
            "agent/thread-model",
            None,
        )
    }

    /// 턴 임대. 거절 사유를 한 줄 남긴다(원인 글 id·상태·짧은 코드만 — 토큰·비밀 이름 없음).
    pub fn issue_turn_lease(
        &self,
        cause_message_id: &str,
        log: &dyn Fn(&str),
        claim_holder: Option<&str>,
        work: Option<&SlotWork>,
        harness: Option<crate::adapter::AgentHarness>,
    ) -> LeaseOutcome {
        // LP1 — 이 러너의 프롬프트가 끝 선언을 가르친다는 표지. 모르는 옛 서버는 버린다.
        let mut body = json!({ "causeMessageId": cause_message_id, "caps": TURN_CAPS });
        // TC0b — 이 턴이 돌 하네스(측정 `turn.harness`). 토큰을 못 읽은 턴·하네스가 돌기 전에 끝난 턴도 임대마다 남는다.
        // 모르는 옛 서버는 버린다.
        if let Some(h) = harness {
            body["harness"] = json!(h.as_str());
        }
        if let Some(h) = claim_holder.filter(|h| !h.is_empty()) {
            body["claimHolder"] = json!(h);
        }
        // I2d — 오퍼레이터가 쥔 줄을 넘겼으면 싣는다. 모르는 옛 서버는 버린다.
        if let Some(w) = work {
            body["work"] = json!({ "workId": w.work_id, "attempts": w.attempts });
        }
        let res = self.forward("POST", "/agent/turn-leases", Some(&body));
        if res.status != 200 || res.body.is_empty() {
            let answer = serde_json::from_str::<Value>(&res.body).unwrap_or_default();
            let code = answer
                .pointer("/error/code")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|c| is_error_code(c))
                .unwrap_or_else(|| "unknown".into());
            log(&format!(
                "[secretLeases] 임대 발급 거절 cause={cause_message_id} status={} code={code}",
                res.status
            ));
            // `credential_tier_wait`(서버 X4a·security C2): 단계 고르기가 기다림을 냈다 — 임대가 없다. 비밀 없이 돌면
            // 「바쁘면 기다림」이 깨지므로 `lease_used` 와 같이 조용히 미뤘다 다시 묻는다(상한이면 시작하지 않고 실패로 알린다).
            // 서버가 `quietWait` 를 참으로 실었으면(스위치가 켜진 서버) 8분 상한 대신 긴 기다림 길로 간다 — 칸이 없거나 참이
            // 아니면 옛 길 그대로다.
            if res.status == 409
                && code == TIER_WAIT_CODE
                && answer.get(QUIET_WAIT_FIELD) == Some(&Value::Bool(true))
            {
                return LeaseOutcome::TierWait;
            }
            if res.status == 409
                && code == "lease_used"
                && answer.get(HELD_ELSEWHERE_FIELD) == Some(&Value::Bool(true))
            {
                return LeaseOutcome::HeldElsewhere;
            }
            if res.status == 409 && (code == "lease_used" || code == TIER_WAIT_CODE) {
                return LeaseOutcome::LeaseUsed;
            }
            return if res.status == 0 || res.status >= 500 {
                LeaseOutcome::Unreachable
            } else if res.status == 403
                && code == "not_invoked"
                && answer.get(CALL_TOO_OLD_FIELD) == Some(&Value::Bool(true))
            {
                LeaseOutcome::TooOld
            } else {
                LeaseOutcome::None
            };
        }
        let lease = serde_json::from_str::<Value>(&res.body)
            .ok()
            .and_then(|v| v.get("lease").cloned());
        let s = |k: &str| {
            lease
                .as_ref()
                .and_then(|l| l.get(k))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        match (s("id"), s("token"), s("expiresAt")) {
            (Some(id), Some(token), Some(expires_at)) => {
                let raw_harness = s("harness");
                let harness = raw_harness.as_deref().and_then(|h| {
                    let parsed = crate::adapter::AgentHarness::parse(h);
                    if parsed.is_none() {
                        log(&format!(
                            "[secretLeases] 임대 하네스를 모른다 cause={cause_message_id} — 정의 하네스로 돈다(모델·effort 도 버린다)"
                        ));
                    }
                    parsed
                });
                // security n1(#3044) — 서버는 그 하네스에 맞춰 모델을 골랐다. 하네스 글자는 왔는데 모르는 이름이면 정의 하네스로
                // 도니, 다른 하네스의 모델·effort 가 정의 하네스 argv 에 섞이지 않게 두 축도 버린다(칸이 없을 때는 그대로 읽는다).
                let foreign = raw_harness.is_some() && harness.is_none();
                LeaseOutcome::Lease(TurnLease {
                    id,
                    token,
                    expires_at,
                    bg_round: lease
                        .as_ref()
                        .and_then(|l| l.get("bgRound"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    workdir_mark: lease
                        .as_ref()
                        .and_then(|l| l.get("workdirMark"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    harness,
                    model: (!foreign)
                        .then(|| lease_axis(s("model"), "model", cause_message_id, log))
                        .flatten(),
                    effort: (!foreign)
                        .then(|| lease_axis(s("effort"), "effort", cause_message_id, log))
                        .flatten(),
                })
            }
            _ => LeaseOutcome::None,
        }
    }

    /// 이 부름에서 모델 거절이 이어졌는지를 서버에 적고 이어진 횟수를 받는다. 옛 서버(404)·안 닿음·모르는 답은 `None` —
    /// 부르는 쪽이 러너 안의 수로 센다.
    pub fn note_model_reject(&self, cause_message_id: &str, rejected: bool) -> Option<u32> {
        let body = json!({ "causeMessageId": cause_message_id, "rejected": rejected });
        let res = self.forward("POST", MODEL_REJECTS_PATH, Some(&body));
        if res.status != 200 {
            return None;
        }
        serde_json::from_str::<Value>(&res.body)
            .ok()?
            .get("count")?
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
    }

    /// 쓸 수 있는 API 연결과 다시 줄 수 있는 연결. 옛 서버·실패는 빈 목록(fail-closed).
    pub fn api_grant_info(&self) -> ApiGrantInfo {
        let names = |v: Option<&Value>| {
            strings(v)
                .unwrap_or_default()
                .into_iter()
                .filter(|s| is_connector_name(s))
                .collect::<Vec<_>>()
        };
        match self.rest("GET", "/agent/api-grants", "api-grants", None) {
            Ok(r) => ApiGrantInfo {
                connectors: names(r.get("connectors")),
                delegatable: names(r.get("delegatable")),
            },
            Err(_) => ApiGrantInfo::default(),
        }
    }

    pub fn api_grants(&self) -> Vec<String> {
        self.api_grant_info().connectors
    }

    /// 비밀을 만들 수 있는가. 옛 서버·실패는 false.
    pub fn secret_create_granted(&self) -> bool {
        self.rest("GET", "/agent/secret-create", "secret-create", None)
            .map(|r| r.get("granted") == Some(&Value::Bool(true)))
            .unwrap_or(false)
    }

    /// 이 채널의 allow 규칙과 모든 채널 규칙의 합(`reach`). 끊김·옛 서버는 `rules: []`·`reach: None`.
    pub fn tool_rule_sets(&self, channel_id: &str, cause_message_id: Option<&str>) -> ToolRuleSets {
        let cause = cause_message_id
            .filter(|c| !c.is_empty())
            .map(|c| format!("&cause={}", encode_uri_component(c)))
            .unwrap_or_default();
        let path = format!(
            "/agent/tool-allows?channelId={}{cause}",
            encode_uri_component(channel_id)
        );
        match self.rest("GET", &path, "tool-allows", None) {
            Ok(r) => ToolRuleSets {
                rules: strings(r.get("rules")).unwrap_or_default(),
                reach: strings(r.get("reach")),
            },
            Err(_) => ToolRuleSets::default(),
        }
    }

    pub fn tool_allows(&self, channel_id: &str) -> Vec<String> {
        self.tool_rule_sets(channel_id, None).rules
    }

    /// `/agent/merge-grants` 한 번 — 머지해도 되는 저장소와 아직 안 쓴 1회 승인. 실패는 빈 목록(fail-closed).
    pub fn merge_grant_info(&self) -> MergeGrantInfo {
        let Ok(r) = self.rest("GET", "/agent/merge-grants", "merge-grants", None) else {
            return MergeGrantInfo::default();
        };
        let approvals = r
            .get("approvals")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        let s = |k: &str| x.get(k).and_then(Value::as_str).map(str::to_string);
                        Some(MergeApproval {
                            repo: s("repo")?,
                            number: x.get("number").and_then(Value::as_i64)?,
                            channel_id: s("channelId")?,
                            thread_root_id: s("threadRootId")?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        MergeGrantInfo {
            repos: strings(r.get("repos")).unwrap_or_default(),
            approvals,
        }
    }

    /// 스레드 임대. 200 잡음 · 409 남이 쥠(본문 코드가 `operator_outdated` 면 판이 낮아 거절) · 404 옛 서버.
    /// 그 밖(끊김·5xx)은 실패 — 띄울지는 호출자(fail-closed).
    pub fn claim_thread(
        &self,
        channel_id: &str,
        thread_root_id: &str,
        holder: &str,
        ttl_sec: u64,
    ) -> Result<ClaimOutcome, HarkroomError> {
        self.claim_thread_scoped(
            channel_id,
            thread_root_id,
            holder,
            ttl_sec,
            ClaimScope::default(),
        )
        .map(|(o, _)| o)
    }

    /// P2a C — 작업 칸 임대. `scope` 가 비면 본문이 [`Self::claim_thread`] 와 한 글자도 다르지 않다.
    /// 200 이면 서버가 정한 작업(`workId`, 비었거나 `null` 이면 `None` = 스레드 전체)을 같이 돌려준다.
    pub fn claim_thread_scoped(
        &self,
        channel_id: &str,
        thread_root_id: &str,
        holder: &str,
        ttl_sec: u64,
        scope: ClaimScope<'_>,
    ) -> Result<(ClaimOutcome, Option<String>), HarkroomError> {
        let mut body = json!({ "channelId": channel_id, "threadRootId": thread_root_id, "holder": holder, "ttlSec": ttl_sec });
        scope.put(&mut body);
        let res = self.forward("POST", "/agent/thread-claims", Some(&body));
        match res.status {
            200 => Ok((ClaimOutcome::Held, parse_claim_work(&res.body))),
            409 if claim_refused_outdated(&res.body) => Ok((ClaimOutcome::Outdated, None)),
            409 => Ok((ClaimOutcome::Taken, None)),
            404 => Ok((ClaimOutcome::Unsupported, None)),
            0 => Err(HarkroomError::new(
                format!("agent/thread-claims 실패: 0 ({})", res.body),
                None,
            )),
            s => Err(HarkroomError::new(
                format!("agent/thread-claims 실패: {s}"),
                Some(s),
            )),
        }
    }

    /// 404 는 옛 서버 — 놓을 것이 처음부터 없었다.
    pub fn release_thread(
        &self,
        channel_id: &str,
        thread_root_id: &str,
        holder: &str,
    ) -> Result<(), HarkroomError> {
        self.release_thread_scoped(channel_id, thread_root_id, holder, None)
    }

    /// P2a C — 작업 칸 놓기. `work_id` 가 `None` 이면 본문이 [`Self::release_thread`] 와 같다.
    pub fn release_thread_scoped(
        &self,
        channel_id: &str,
        thread_root_id: &str,
        holder: &str,
        work_id: Option<&str>,
    ) -> Result<(), HarkroomError> {
        let mut body =
            json!({ "channelId": channel_id, "threadRootId": thread_root_id, "holder": holder });
        ClaimScope {
            work_id,
            cause_message_id: None,
        }
        .put(&mut body);
        let res = self.forward("POST", "/agent/thread-claims/release", Some(&body));
        if !(200..300).contains(&res.status) && res.status != 404 {
            return Err(HarkroomError::new(
                format!("agent/thread-claims/release 실패: {}", res.status),
                (res.status != 0).then_some(res.status),
            ));
        }
        Ok(())
    }

    /// 동시 턴 자리(오퍼레이터가 직접 답한다). 200 받음 · 409 꽉 참(고정 목록의 거절 코드가 실리면 거절) · 그 밖(옛 오퍼레이터 404·끊김 0)은 띄운다(fail-open).
    pub fn acquire_turn_slot(&self, key: &str, keep_free: Option<u32>) -> SlotOutcome {
        let mut body = json!({ "key": key });
        if let Some(k) = keep_free.filter(|k| *k > 0) {
            body["keepFree"] = json!(k);
        }
        let res = self.forward("POST", "/agent/turn-slots", Some(&body));
        match res.status {
            200 => {
                let pool = match parse_slot_pool(&res.body) {
                    Ok(p) => p,
                    Err(()) => {
                        // 풀 이름을 읽지 못했다 — 받은 칸을 돌려주고 거절로 닫는다(다른 계정으로 돌리지 않는다).
                        self.release_turn_slot(key);
                        return SlotOutcome::Refused("combo_bad_answer");
                    }
                };
                {
                    let mut hs = self.slot_harness.lock().unwrap_or_else(|p| p.into_inner());
                    match parse_pick_harness(&res.body).filter(|_| pool.is_some()) {
                        Some(h) => {
                            hs.insert(key.to_string(), h);
                        }
                        None => {
                            hs.remove(key);
                        }
                    }
                }
                {
                    let mut pools = self.slot_pool.lock().unwrap_or_else(|p| p.into_inner());
                    match pool {
                        Some(p) => {
                            pools.insert(key.to_string(), p);
                        }
                        None => {
                            pools.remove(key);
                        }
                    }
                }
                let mut held = self.slot_work.lock().unwrap_or_else(|p| p.into_inner());
                match parse_slot_work(&res.body) {
                    Some(w) => {
                        held.insert(key.to_string(), w);
                    }
                    None => {
                        held.remove(key);
                    }
                }
                SlotOutcome::Granted
            }
            409 => match slot_refusal_code(&res.body) {
                Some(code) => SlotOutcome::Refused(code),
                None => SlotOutcome::Full,
            },
            _ => SlotOutcome::Unsupported,
        }
    }

    /// 대화형 터미널 턴의 계정 풀을 오퍼레이터에 묻는다(CR5) — 턴 칸과 같은 문지기를 지나지만 칸은 잡지 않는다.
    pub fn terminal_turn_pool(&self, key: &str) -> TerminalPool {
        self.terminal_turn_pick(key).0
    }

    /// [`Self::terminal_turn_pool`] 에 그 풀 줄의 하네스(H4)를 같이 돌려준다 — 풀로 지나간 답에만 있다. 대화형 턴도 그 하네스로 뜬다.
    pub fn terminal_turn_pick(
        &self,
        key: &str,
    ) -> (TerminalPool, Option<crate::adapter::AgentHarness>) {
        let res = self.forward("POST", "/agent/turn-pool", Some(&json!({ "key": key })));
        let pool = parse_terminal_pool(res.status, &res.body);
        let harness = match &pool {
            TerminalPool::Pool(_) if res.status == 200 => parse_pick_harness(&res.body),
            _ => None,
        };
        (pool, harness)
    }

    /// 그 스레드 키의 턴 칸을 받을 때 넘겨받은 쥔 줄(I2d). 없으면 `None`.
    pub fn slot_work(&self, key: &str) -> Option<SlotWork> {
        self.slot_work
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
            .cloned()
    }

    /// 그 스레드 키의 턴 칸에 실려 온 계정 풀(CR5). 없으면 `None` — 그 턴은 기동 때 값으로 돈다.
    pub fn slot_pool(&self, key: &str) -> Option<String> {
        self.slot_pool
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
            .cloned()
    }

    /// 그 스레드 키의 턴 칸에 풀과 같이 실려 온 줄 하네스(H4). 없으면 `None` — 그 턴은 정의 하네스(또는 임대 하네스)로 짓는다.
    pub fn slot_harness(&self, key: &str) -> Option<crate::adapter::AgentHarness> {
        self.slot_harness
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
            .copied()
    }

    /// 실패는 삼킨다 — 러너가 죽으면 오퍼레이터가 링크 끊김으로 돌려받는다.
    pub fn release_turn_slot(&self, key: &str) {
        self.slot_harness
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(key);
        self.slot_pool
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(key);
        self.slot_work
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(key);
        self.forward(
            "POST",
            "/agent/turn-slots/release",
            Some(&json!({ "key": key })),
        );
    }

    /// 전용 제공사 경로의 턴 마운트(오퍼레이터가 직접 답한다). 판정은 호출자 몫 — 링크 끊김은 status 0 으로 돌아간다
    /// (정본은 던진다 — 어느 쪽이든 lane 턴은 비밀 없이 띄우지 않는다).
    pub fn mount_provider_lane(&self, cause: &str) -> HttpReply {
        self.forward(
            "POST",
            PROVIDER_LANE_MOUNT_PATH,
            Some(&json!({ "cause": cause })),
        )
    }

    /// 이 턴에 쓸 서버 MCP 토큰을 묻는다(답에는 값이 아니라 경로만 있다). 못 받아도 턴은 뜬다.
    pub fn turn_mcp(&self, cause: &str) -> HttpReply {
        self.forward("POST", TURN_MCP_PATH, Some(&json!({ "cause": cause })))
    }

    /// 받아 둔 이 부름의 턴 임대가 만료됐나 — 늘린 만료 시각은 오퍼레이터 장부만 안다. 옛 오퍼레이터·끊김이면 거짓(지금 길 그대로).
    pub fn lease_expired(&self, cause: &str) -> bool {
        let r = self.forward("POST", LEASE_STATE_PATH, Some(&json!({ "cause": cause })));
        r.status == 200
            && serde_json::from_str::<Value>(&r.body)
                .is_ok_and(|v| v.get("expired") == Some(&Value::Bool(true)))
    }

    /// 풀 한도 알림(R4) — 이 턴(`cause`)이 쓴 풀 `pool` 이 `until_ms`(epoch ms)까지 전부 한도임을 한 번 알린다. 다시 시도하지 않는다.
    /// `pool` 은 이 턴이 실제로 쓴 풀 이름([`Self::slot_pool`])이다 — 서버가 임대에 적힌 줄과 대조한다.
    /// 답은 그대로 돌려준다(`status == 0` 은 링크 끊김) — 부른 쪽이 로그 한 줄로 끝낸다.
    /// `pool` 이 없으면 로컬(기기 로그인으로 돈 턴, H12-A)로 알린다 — 몸은 `pool` 대신 `local: true`.
    pub fn report_pool_limit(&self, cause: &str, until_ms: i64, pool: Option<&str>) -> HttpReply {
        let body = match pool {
            Some(pool) => json!({ "cause": cause, "untilMs": until_ms, "pool": pool }),
            None => json!({ "cause": cause, "untilMs": until_ms, "local": true }),
        };
        self.forward("POST", COMBO_CREDENTIAL_LIMIT_PATH, Some(&body))
    }

    /// 이 기기에서 모델 서버에 닿지 못했다고 오퍼레이터를 거쳐 서버에 알린다. 서버가 적었을 때만 참이다.
    pub fn report_model_unreachable(&self, cause: &str) -> bool {
        self.report_marked(MODEL_UNREACHABLE_PATH, cause)
    }

    /// 이 기기에 하네스 로그인이 없다고 오퍼레이터를 거쳐 서버에 알린다. 서버가 적었을 때만 참이다.
    pub fn report_login_missing(&self, cause: &str) -> bool {
        self.report_marked(LOGIN_MISSING_PATH, cause)
    }

    fn report_marked(&self, path: &str, cause: &str) -> bool {
        let r = self.forward("POST", path, Some(&json!({ "cause": cause })));
        r.status == 200
            && serde_json::from_str::<Value>(&r.body)
                .is_ok_and(|v| v.get("marked") == Some(&Value::Bool(true)))
    }

    fn post_turn_keys(&self, turn: &OpenTurn) -> Result<(), TurnKeyRegisterError> {
        let mut body = json!({ "turnId": turn.turn_id, "cause": turn.cause, "keys": turn.keys });
        if let Some(w) = &turn.workspace {
            body["workspace"] = json!(w);
        }
        if turn.boxed {
            body["boxed"] = json!(true);
        }
        let r = self.forward("POST", TURN_KEYS_PATH, Some(&body));
        // 표시를 모르는 오퍼레이터는 그 말을 되풀이하지 않는다 — 그런 턴은 띄우지 않는다.
        let heard = || serde_json::from_str::<Value>(&r.body).is_ok_and(|v| v["boxed"] == true);
        match r.status {
            200 if turn.boxed && !heard() => {
                let _ = self.end_turn_keys(&turn.turn_id);
                Err(TurnKeyRegisterError { status: Some(200) })
            }
            200 => Ok(()),
            0 => Err(TurnKeyRegisterError { status: None }),
            s => Err(TurnKeyRegisterError { status: Some(s) }),
        }
    }

    /// 턴 열쇠를 오퍼레이터에 맡긴다. 200 이 아니면 실패 — 그 턴은 띄우지 않는다.
    pub fn register_turn_keys(&self, turn: OpenTurn) -> Result<(), TurnKeyRegisterError> {
        self.post_turn_keys(&turn)?;
        self.open_turn_keys
            .lock()
            .unwrap()
            .insert(turn.turn_id.clone(), turn);
        Ok(())
    }

    /// 턴 열쇠를 거둔다. 장부에서는 늘 지우고(다시 맡기기에서 빠진다), 오퍼레이터 답이 200 이 아니면 `Err` 로 돌려준다 —
    /// 턴 끝 정리가 실패로 셀 수 있게(#2014 security nit a). 모르는 턴이면 오퍼레이터는 지울 것 없이 200 이다.
    pub fn end_turn_keys(&self, turn_id: &str) -> Result<(), TurnKeyRegisterError> {
        self.open_turn_keys
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(turn_id);
        match self
            .forward(
                "POST",
                TURN_KEYS_END_PATH,
                Some(&json!({ "turnId": turn_id })),
            )
            .status
        {
            200 => Ok(()),
            0 => Err(TurnKeyRegisterError { status: None }),
            s => Err(TurnKeyRegisterError { status: Some(s) }),
        }
    }

    /// 열린 턴의 열쇠를 다시 맡긴다 — 링크가 열릴 때마다 부른다(오퍼레이터가 바뀌면 장부가 비어 있다). 실패는 세기만 한다.
    pub fn re_register_turn_keys(&self) -> (usize, usize) {
        let snapshot: Vec<OpenTurn> = self
            .open_turn_keys
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect();
        let (mut ok, mut failed) = (0, 0);
        for turn in snapshot {
            // 기다리는 사이 끝난 턴을 되살리지 않는다.
            if !self
                .open_turn_keys
                .lock()
                .unwrap()
                .contains_key(&turn.turn_id)
            {
                continue;
            }
            match self.post_turn_keys(&turn) {
                Ok(()) => ok += 1,
                Err(_) => failed += 1,
            }
        }
        (ok, failed)
    }

    /// 작업 폴더 정리 보고(오퍼레이터가 직접 답한다). 답은 지울 스레드들(`deleteThreads`). 옛 오퍼레이터·링크 오류는 `None`.
    pub fn report_cleanup(&self, report: &Value) -> Option<Vec<Value>> {
        let res = self.forward("POST", CLEANUP_REPORT_PATH, Some(report));
        match res.status {
            204 => Some(Vec::new()),
            200 => {
                let body: Value = serde_json::from_str(&res.body).ok()?;
                Some(
                    body.get("deleteThreads")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                )
            }
            _ => None,
        }
    }

    /// 턴을 마쳤다(본문 없음 — 시각은 서버가 찍는다). 실패는 던진다 — 삼킬지는 호출자 몫.
    pub fn report_activity(&self) -> Result<(), HarkroomError> {
        self.report_activity_with(None)
    }

    /// 턴을 마쳤다 + 선택 본문(PX0 턴 토큰, `turn_tokens::activity_body`). `None` 이면 [`report_activity`] 와 글자까지 같다.
    /// 옛 서버는 본문을 읽지 않고 버린다.
    pub fn report_activity_with(&self, body: Option<&Value>) -> Result<(), HarkroomError> {
        self.rest("POST", "/agent/activity", "agent/activity", body)
            .map(|_| ())
    }

    /// 워크스페이스 전체 계정 목록(`AccountView` 그대로).
    pub fn accounts(&self) -> Result<Vec<Value>, HarkroomError> {
        let body = self.rest("GET", "/accounts", "accounts", None)?;
        body.get("accounts")
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| HarkroomError::new("accounts: accounts 목록이 없다".into(), None))
    }

    /// 승인된 스킬. 실패를 던진다 — 빈 목록으로 뭉개면 호출자가 있는 스킬을 '사라진 것'으로 지운다.
    /// 같은 까닭으로 모양이 틀린 줄이 하나라도 있으면 통째로 실패다.
    pub fn list_approved_skills(&self) -> Result<Vec<ApprovedSkill>, HarkroomError> {
        let body = self.rest("GET", "/skills?state=approved", "skills", None)?;
        let bad = || HarkroomError::new("skills: 목록 모양이 다르다".into(), None);
        body.as_array()
            .ok_or_else(bad)?
            .iter()
            .map(|x| {
                let s = |k: &str| x.get(k).and_then(Value::as_str).map(str::to_string);
                match (s("slug"), s("body")) {
                    (Some(slug), Some(body)) => Ok(ApprovedSkill { slug, body }),
                    _ => Err(bad()),
                }
            })
            .collect()
    }

    /// 이번 턴에 부른 스킬을 보고한다. 실패는 던진다.
    pub fn record_skill_use(&self, slugs: &[String]) -> Result<(), HarkroomError> {
        self.rest(
            "POST",
            "/skills/usage",
            "skills/usage",
            Some(&json!({ "slugs": slugs })),
        )
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct Fake {
        seen: Mutex<Vec<(String, String, Option<Value>)>>,
        replies: Mutex<VecDeque<(u16, String)>>,
    }

    impl Fake {
        fn with(replies: &[(u16, &str)]) -> Self {
            let f = Fake::default();
            *f.replies.lock().unwrap() = replies.iter().map(|(s, b)| (*s, b.to_string())).collect();
            f
        }
    }

    impl RunnerLink for &Fake {
        fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
            let LinkRequest::Http {
                method,
                path,
                body,
                content_type,
            } = req
            else {
                panic!("mcp")
            };
            assert_eq!(content_type.is_some(), body.is_some());
            let body = body.map(|b| serde_json::from_str(&b).unwrap());
            self.seen.lock().unwrap().push((method, path, body));
            let (status, body) = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or((0, "operator link down".into()));
            RunnerLinkResponse::HttpResponse {
                id: "x".into(),
                status,
                body,
            }
        }
    }

    fn last(f: &Fake) -> (String, String, Option<Value>) {
        f.seen.lock().unwrap().last().cloned().unwrap()
    }

    #[test]
    fn encode_matches_js() {
        assert_eq!(encode_uri_component("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(encode_uri_component("-_.!~*'()"), "-_.!~*'()");
    }

    #[test]
    fn http_reply_debug_hides_body() {
        let r = HttpReply {
            status: 200,
            body: r#"{"token":"secret-value"}"#.into(),
        };
        let d = format!("{r:?}");
        assert!(!d.contains("secret-value"), "{d}");
        assert!(d.contains("24 bytes") && d.contains("200"), "{d}");
    }

    #[test]
    fn rest_errors_carry_status() {
        let f = Fake::with(&[(401, "no"), (204, "")]);
        let c = HarkroomRestClient::new(&f);
        let e = c.definition().unwrap_err();
        assert_eq!(e.message, "agent/config 실패: 401");
        assert!(e.is_credential());
        assert_eq!(last(&f).1, "/agent/config");
        c.report_activity().unwrap();
        assert_eq!(last(&f), ("POST".into(), "/agent/activity".into(), None));
        // 링크 없음: status 0 은 status 없는 실패이고 본문을 덧붙인다.
        let e = c.definition().unwrap_err();
        assert_eq!(e.message, "agent/config 실패: 0 (operator link down)");
        assert_eq!(e.status, None);
        assert!(!e.is_credential());
    }

    #[test]
    fn thread_model_and_tool_allows_encode_query() {
        let f = Fake::with(&[
            (200, "{}"),
            (200, r#"{"rules":["Bash(ls)",1],"reach":["a"]}"#),
        ]);
        let c = HarkroomRestClient::new(&f);
        c.thread_model("m 1").unwrap();
        assert_eq!(last(&f).1, "/agent/thread-model?messageId=m%201");
        let r = c.tool_rule_sets("ch", Some("c/1"));
        assert_eq!(last(&f).1, "/agent/tool-allows?channelId=ch&cause=c%2F1");
        assert_eq!(r.rules, vec!["Bash(ls)"]);
        assert_eq!(r.reach, Some(vec!["a".to_string()]));
        // 끊김 → 빈 규칙·reach 없음
        assert_eq!(c.tool_rule_sets("ch", None), ToolRuleSets::default());
    }

    #[test]
    fn tier_wait_defers_like_lease_used() {
        let f = Fake::with(&[(409, r#"{"error":{"code":"credential_tier_wait"}}"#)]);
        let c = HarkroomRestClient::new(&f);
        let log = |_: &str| {};
        assert_eq!(
            c.issue_turn_lease("m1", &log, None, None, None),
            LeaseOutcome::LeaseUsed,
            "단계 기다림은 비밀 없이 돌지 않고 미룬다"
        );
    }

    /// 긴 기다림은 `credential_tier_wait` 에 참이 붙었을 때만이다 — 칸이 없는 옛 서버·다른 코드·글자 "true" 는 옛 길.
    #[test]
    fn tier_wait_is_quiet_only_with_the_field_true() {
        let f = Fake::with(&[
            (
                409,
                r#"{"error":{"code":"credential_tier_wait"},"quietWait":true}"#,
            ),
            (
                409,
                r#"{"error":{"code":"credential_tier_wait"},"quietWait":"true"}"#,
            ),
            (409, r#"{"error":{"code":"lease_used"},"quietWait":true}"#),
        ]);
        let c = HarkroomRestClient::new(&f);
        let log = |_: &str| {};
        let ask = || c.issue_turn_lease("m1", &log, None, None, None);
        assert_eq!(ask(), LeaseOutcome::TierWait);
        assert_eq!(ask(), LeaseOutcome::LeaseUsed);
        assert_eq!(ask(), LeaseOutcome::LeaseUsed);
    }

    /// 「너무 오래됐다」는 `not_invoked` 에 참이 붙었을 때만이다 — 칸이 없는 옛 서버·다른 코드·글자 "true" 는 까닭을 모르는 거절이다.
    #[test]
    fn too_old_only_with_not_invoked_and_true() {
        let f = Fake::with(&[
            (403, r#"{"error":{"code":"not_invoked"},"callTooOld":true}"#),
            (403, r#"{"error":{"code":"not_invoked"}}"#),
            (
                403,
                r#"{"error":{"code":"not_invoked"},"callTooOld":"true"}"#,
            ),
            (403, r#"{"error":{"code":"forbidden"},"callTooOld":true}"#),
        ]);
        let c = HarkroomRestClient::new(&f);
        let log = |_: &str| {};
        let ask = || c.issue_turn_lease("m1", &log, None, None, None);
        assert_eq!(ask(), LeaseOutcome::TooOld);
        assert_eq!(ask(), LeaseOutcome::None);
        assert_eq!(ask(), LeaseOutcome::None);
        assert_eq!(ask(), LeaseOutcome::None);
    }

    #[test]
    fn model_reject_count_comes_from_the_server_or_is_unknown() {
        let f = Fake::with(&[
            (200, r#"{"count":2}"#),
            (404, r#"{"error":{"code":"not_found"}}"#),
            (200, r#"{"count":"3"}"#),
        ]);
        let c = HarkroomRestClient::new(&f);
        assert_eq!(c.note_model_reject("m1", true), Some(2));
        let sent = last(&f);
        assert_eq!(sent.1, MODEL_REJECTS_PATH);
        assert_eq!(
            sent.2,
            Some(json!({ "causeMessageId": "m1", "rejected": true }))
        );
        assert_eq!(c.note_model_reject("m1", true), None, "옛 서버");
        assert_eq!(c.note_model_reject("m1", true), None, "모르는 답");
    }

    /// V10c — 「다른 기기가 지금 돌린다」는 `lease_used` 에 참이 붙었을 때만이다.
    #[test]
    fn held_elsewhere_only_with_lease_used_and_true() {
        let f = Fake::with(&[
            (
                409,
                r#"{"error":{"code":"lease_used"},"heldElsewhere":true}"#,
            ),
            (
                409,
                r#"{"error":{"code":"lease_used"},"heldElsewhere":"true"}"#,
            ),
            (
                409,
                r#"{"error":{"code":"credential_tier_wait"},"heldElsewhere":true}"#,
            ),
        ]);
        let c = HarkroomRestClient::new(&f);
        let log = |_: &str| {};
        let ask = || c.issue_turn_lease("m1", &log, None, None, None);
        assert_eq!(ask(), LeaseOutcome::HeldElsewhere);
        assert_eq!(ask(), LeaseOutcome::LeaseUsed);
        assert_eq!(ask(), LeaseOutcome::LeaseUsed);
    }

    #[test]
    fn turn_lease_outcomes() {
        let f = Fake::with(&[
            (
                200,
                r#"{"lease":{"id":"l1","token":"s3cr3t","expiresAt":"t"}}"#,
            ),
            (409, r#"{"error":{"code":"lease_used"}}"#),
            (503, ""),
            (403, r#"{"error":{"code":"NOT valid!"}}"#),
            (200, r#"{"lease":{"id":"l1"}}"#),
        ]);
        let c = HarkroomRestClient::new(&f);
        let lines = Mutex::new(Vec::<String>::new());
        let log = |l: &str| lines.lock().unwrap().push(l.to_string());
        let LeaseOutcome::Lease(l) = c.issue_turn_lease("m1", &log, Some("h1"), None, None) else {
            panic!()
        };
        assert_eq!(l.token, "s3cr3t");
        assert!(!format!("{l:?}").contains("s3cr3t"));
        assert_eq!(
            last(&f).2,
            Some(json!({"causeMessageId":"m1","caps":["objective"],"claimHolder":"h1"}))
        );
        assert_eq!(
            c.issue_turn_lease("m1", &log, None, None, None),
            LeaseOutcome::LeaseUsed
        );
        assert_eq!(
            last(&f).2,
            Some(json!({"causeMessageId":"m1","caps":["objective"]}))
        );
        assert_eq!(
            c.issue_turn_lease("m1", &log, None, None, None),
            LeaseOutcome::Unreachable
        );
        assert_eq!(
            c.issue_turn_lease("m1", &log, None, None, None),
            LeaseOutcome::None
        );
        assert_eq!(
            c.issue_turn_lease("m1", &log, None, None, None),
            LeaseOutcome::None
        );
        assert_eq!(
            c.issue_turn_lease("m1", &log, None, None, None),
            LeaseOutcome::Unreachable
        ); // 링크 없음
        let lines = lines.lock().unwrap();
        assert_eq!(
            *lines,
            vec![
                "[secretLeases] 임대 발급 거절 cause=m1 status=409 code=lease_used",
                "[secretLeases] 임대 발급 거절 cause=m1 status=503 code=unknown",
                "[secretLeases] 임대 발급 거절 cause=m1 status=403 code=unknown",
                "[secretLeases] 임대 발급 거절 cause=m1 status=0 code=unknown",
            ]
        );
    }

    /// H6: 임대 답의 model·effort 를 읽는다 · 없으면 None(옛 서버) · 모양이 틀리면(`-` 시작 등) 버리고 로그 한 줄(값은 싣지 않음).
    #[test]
    fn turn_lease_reads_model_and_effort() {
        let f = Fake::with(&[
            (
                200,
                r#"{"lease":{"id":"l1","token":"t","expiresAt":"e","harness":"codex","model":"gpt-5","effort":"high"}}"#,
            ),
            (200, r#"{"lease":{"id":"l2","token":"t","expiresAt":"e"}}"#),
            (
                200,
                r#"{"lease":{"id":"l3","token":"t","expiresAt":"e","model":"--yolo","effort":""}}"#,
            ),
            (
                200,
                r#"{"lease":{"id":"l4","token":"t","expiresAt":"e","harness":"mystery","model":"gpt-5","effort":"high"}}"#,
            ),
        ]);
        let c = HarkroomRestClient::new(&f);
        let lines = Mutex::new(Vec::<String>::new());
        let log = |l: &str| lines.lock().unwrap().push(l.to_string());
        let get = |cause: &str| match c.issue_turn_lease(cause, &log, None, None, None) {
            LeaseOutcome::Lease(l) => (l.harness, l.model, l.effort),
            o => panic!("{o:?}"),
        };
        assert_eq!(
            get("m1"),
            (
                Some(crate::adapter::AgentHarness::Codex),
                Some("gpt-5".into()),
                Some("high".into())
            )
        );
        assert_eq!(get("m2"), (None, None, None));
        assert_eq!(get("m3"), (None, None, None));
        // security n1 — 모르는 하네스 글자면 정의 하네스로 돌고, 그 하네스에 맞춘 모델·effort 도 버린다.
        assert_eq!(get("m4"), (None, None, None));
        let lines = lines.lock().unwrap();
        assert_eq!(
            *lines,
            vec![
                "[secretLeases] 임대 model 값의 모양이 틀려 쓰지 않는다 cause=m3",
                "[secretLeases] 임대 하네스를 모른다 cause=m4 — 정의 하네스로 돈다(모델·effort 도 버린다)",
            ]
        );
    }

    #[test]
    fn grants_filter_and_fail_closed() {
        let f = Fake::with(&[
            (
                200,
                r#"{"connectors":["gh","Bad","x_1",3],"delegatable":["gh"]}"#,
            ),
            (200, r#"{"granted":true}"#),
            (
                200,
                r#"{"repos":["o/r"],"approvals":[{"repo":"o/r","number":5,"channelId":"c","threadRootId":"t"},{"repo":"o/r","number":"5"}]}"#,
            ),
        ]);
        let c = HarkroomRestClient::new(&f);
        assert_eq!(
            c.api_grant_info(),
            ApiGrantInfo {
                connectors: vec!["gh".into(), "x_1".into()],
                delegatable: vec!["gh".into()]
            }
        );
        assert!(c.secret_create_granted());
        let m = c.merge_grant_info();
        assert_eq!(m.repos, vec!["o/r"]);
        assert_eq!(m.approvals.len(), 1);
        assert_eq!(m.approvals[0].number, 5);
        // 끊김 — 모두 비거나 false
        assert_eq!(c.api_grants(), Vec::<String>::new());
        assert!(!c.secret_create_granted());
        assert_eq!(c.merge_grant_info(), MergeGrantInfo::default());
    }

    #[test]
    fn slot_work_is_kept_per_key_and_sent_with_the_lease_request() {
        let lease =
            r#"{"leaseId":"l1","token":"example-token","expiresAt":"2026-01-01T00:00:00.000Z"}"#;
        let f = Fake::with(&[
            (
                200,
                r#"{"max":4,"inUse":1,"work":{"workId":"w1","attempts":2}}"#,
            ),
            (200, r#"{"max":4,"inUse":2}"#),
            (
                200,
                r#"{"max":4,"inUse":2,"work":{"workId":"","attempts":1}}"#,
            ),
            (200, lease),
            (204, ""),
            (200, lease),
        ]);
        let c = HarkroomRestClient::new(&f);
        let log = |_: &str| {};
        assert_eq!(c.acquire_turn_slot("c/t1", None), SlotOutcome::Granted);
        assert_eq!(c.acquire_turn_slot("c/t2", None), SlotOutcome::Granted);
        assert_eq!(c.acquire_turn_slot("c/t3", None), SlotOutcome::Granted);
        let w = c.slot_work("c/t1");
        assert_eq!(
            w,
            Some(SlotWork {
                work_id: "w1".into(),
                attempts: 2
            })
        );
        // 쥔 줄이 없는 답 · 모양이 다른 답은 싣지 않는다.
        assert_eq!((c.slot_work("c/t2"), c.slot_work("c/t3")), (None, None));
        c.issue_turn_lease("m1", &log, None, w.as_ref(), None);
        assert_eq!(
            last(&f).2,
            Some(
                json!({"causeMessageId":"m1","caps":["objective"],"work":{"workId":"w1","attempts":2}})
            )
        );
        // 칸을 놓으면 잊는다 — 다음 턴이 옛 줄을 싣지 않는다.
        c.release_turn_slot("c/t1");
        assert_eq!(c.slot_work("c/t1"), None);
        c.issue_turn_lease("m2", &log, None, c.slot_work("c/t1").as_ref(), None);
        assert_eq!(
            last(&f).2,
            Some(json!({"causeMessageId":"m2","caps":["objective"]}))
        );
        // TC0b — 하네스를 알면 싣는다.
        c.issue_turn_lease(
            "m3",
            &log,
            None,
            None,
            Some(crate::adapter::AgentHarness::Codex),
        );
        assert_eq!(
            last(&f).2,
            Some(json!({"causeMessageId":"m3","caps":["objective"],"harness":"codex"}))
        );
    }

    /// 터미널 풀 물음: 풀 이름은 꼴이 맞을 때만 받고, 키 조합·거절·끊김·틀린 꼴은 띄우지 않는다. 옛 오퍼레이터(404)만 기동 축이다.
    #[test]
    fn terminal_pool_answer_is_read_closed() {
        use TerminalPool::*;
        let p = parse_terminal_pool;
        assert_eq!(p(200, r#"{"kind":"local"}"#), Boot);
        assert_eq!(p(404, ""), Boot);
        assert_eq!(
            p(200, r#"{"kind":"pool","accountPool":"team-a"}"#),
            Pool("team-a".into())
        );
        assert_eq!(p(200, r#"{"kind":"key"}"#), Refused("combo_key_terminal"));
        for bad in [
            r#"{"kind":"pool"}"#,
            r#"{"kind":"pool","accountPool":"../x"}"#,
            r#"{"kind":"pool","accountPool":7}"#,
            r#"{"kind":"local","accountPool":"team-a"}"#,
            r#"{"kind":"other"}"#,
            r#"{}"#,
            "not json",
        ] {
            assert_eq!(p(200, bad), Refused("combo_bad_answer"), "{bad}");
        }
        assert_eq!(
            p(409, r#"{"error":{"code":"combo_pool_unknown"}}"#),
            Refused("combo_pool_unknown")
        );
        assert_eq!(
            p(409, r#"{"error":{"code":"x y"}}"#),
            Refused("lane_pending")
        );
        for status in [0, 403, 500, 502] {
            assert_eq!(p(status, ""), Refused("unavailable"), "{status}");
        }
        let f = Fake::with(&[(200, r#"{"kind":"pool","accountPool":"team-a"}"#)]);
        let c = HarkroomRestClient::new(&f);
        assert_eq!(c.terminal_turn_pool("c/t1"), Pool("team-a".into()));
        let sent = last(&f);
        assert_eq!(
            (sent.0.as_str(), sent.1.as_str()),
            ("POST", "/agent/turn-pool")
        );
        assert_eq!(sent.2, Some(json!({"key":"c/t1"})));
    }

    #[test]
    fn slot_pool_is_kept_per_key_and_a_bad_name_refuses_the_grant() {
        let f = Fake::with(&[
            (200, r#"{"max":4,"inUse":1,"accountPool":"team-a"}"#),
            (200, r#"{"max":4,"inUse":2}"#),
            (200, r#"{"max":4,"inUse":3,"accountPool":"../x"}"#),
            (204, ""),
            (200, r#"{"max":4,"inUse":3,"accountPool":7}"#),
            (204, ""),
            (204, ""),
        ]);
        let c = HarkroomRestClient::new(&f);
        assert_eq!(c.acquire_turn_slot("c/t1", None), SlotOutcome::Granted);
        assert_eq!(c.acquire_turn_slot("c/t2", None), SlotOutcome::Granted);
        assert_eq!(c.slot_pool("c/t1").as_deref(), Some("team-a"));
        assert_eq!(c.slot_pool("c/t2"), None);
        // 이름 꼴이 아니거나 글이 아니면 받은 칸을 돌려주고 거절로 닫는다 — 다른 계정으로 돌리지 않는다.
        for key in ["c/t3", "c/t4"] {
            assert_eq!(
                c.acquire_turn_slot(key, None),
                SlotOutcome::Refused("combo_bad_answer")
            );
            assert_eq!(c.slot_pool(key), None);
            let sent = last(&f);
            assert_eq!(sent.1, "/agent/turn-slots/release");
            assert_eq!(sent.2, Some(json!({ "key": key })));
        }
        // 칸을 놓으면 잊는다.
        c.release_turn_slot("c/t1");
        assert_eq!(c.slot_pool("c/t1"), None);
    }

    /// H4: 칸 답의 줄 하네스는 풀과 같이 왔을 때만, 러너가 아는 글자만 기억하고 칸을 놓으면 잊는다.
    #[test]
    fn slot_harness_comes_only_with_a_pool() {
        let f = Fake::with(&[
            (
                200,
                r#"{"max":4,"inUse":1,"accountPool":"cx","harness":"codex"}"#,
            ),
            (200, r#"{"max":4,"inUse":2,"harness":"codex"}"#),
            (
                200,
                r#"{"max":4,"inUse":3,"accountPool":"cx","harness":"--yolo"}"#,
            ),
            (204, ""),
        ]);
        let c = HarkroomRestClient::new(&f);
        assert_eq!(c.acquire_turn_slot("c/t1", None), SlotOutcome::Granted);
        assert_eq!(c.acquire_turn_slot("c/t2", None), SlotOutcome::Granted);
        assert_eq!(c.acquire_turn_slot("c/t3", None), SlotOutcome::Granted);
        assert_eq!(
            c.slot_harness("c/t1"),
            Some(crate::adapter::AgentHarness::Codex)
        );
        assert_eq!(c.slot_harness("c/t2"), None, "풀 없이 온 하네스는 버린다");
        assert_eq!(c.slot_harness("c/t3"), None, "모르는 글자는 버린다");
        assert_eq!(c.slot_pool("c/t3").as_deref(), Some("cx"));
        c.release_turn_slot("c/t1");
        assert_eq!(c.slot_harness("c/t1"), None);
    }

    /// H4: 터미널 풀 답도 풀로 지나갔을 때만 줄 하네스를 낸다.
    #[test]
    fn terminal_pick_carries_the_pool_harness() {
        let f = Fake::with(&[
            (
                200,
                r#"{"kind":"pool","accountPool":"cx","harness":"codex"}"#,
            ),
            (200, r#"{"kind":"local","harness":"codex"}"#),
        ]);
        let c = HarkroomRestClient::new(&f);
        assert_eq!(
            c.terminal_turn_pick("c/t1"),
            (
                TerminalPool::Pool("cx".into()),
                Some(crate::adapter::AgentHarness::Codex)
            )
        );
        assert_eq!(c.terminal_turn_pick("c/t1"), (TerminalPool::Boot, None));
    }

    /// 409 는 본문 코드가 정확히 `operator_outdated` 일 때만 판 거절이다 — 그 밖의 409 는 남이 쥠.
    #[test]
    fn thread_claim_409_splits_outdated_from_taken() {
        let f = Fake::with(&[
            (
                409,
                r#"{"error":{"code":"operator_outdated"},"reason":"below_min","version":"0.5.1","min":"0.5.200"}"#,
            ),
            (409, r#"{"error":{"code":"thread_claimed"}}"#),
            (409, r#"{"error":"operator_outdated"}"#),
            (409, "operator_outdated"),
            (200, r#"{"error":{"code":"operator_outdated"}}"#),
        ]);
        let c = HarkroomRestClient::new(&f);
        let mut got = Vec::new();
        for _ in 0..5 {
            got.push(c.claim_thread("c", "t", "h", 60).unwrap());
        }
        assert_eq!(
            got,
            [
                ClaimOutcome::Outdated,
                ClaimOutcome::Taken,
                ClaimOutcome::Taken,
                ClaimOutcome::Taken,
                ClaimOutcome::Held,
            ]
        );
    }

    #[test]
    fn thread_claim_scope_adds_fields_only_when_given() {
        let f = Fake::with(&[
            (200, r#"{"claimed":true,"expiresAt":"x"}"#),
            (
                200,
                r#"{"claimed":true,"expiresAt":"x","workId":"0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a40"}"#,
            ),
            (200, r#"{"claimed":true,"expiresAt":"x","workId":null}"#),
            (200, ""),
            (200, ""),
        ]);
        let c = HarkroomRestClient::new(&f);
        // 꺼짐(빈 scope) — 옛 본문 그대로.
        assert_eq!(
            c.claim_thread_scoped("c", "t", "h", 60, ClaimScope::default()),
            Ok((ClaimOutcome::Held, None))
        );
        assert_eq!(
            last(&f).2,
            Some(json!({"channelId":"c","threadRootId":"t","holder":"h","ttlSec":60}))
        );
        let cause = ClaimScope {
            work_id: None,
            cause_message_id: Some("m1"),
        };
        assert_eq!(
            c.claim_thread_scoped("c", "t", "h", 60, cause),
            Ok((
                ClaimOutcome::Held,
                Some("0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a40".to_string())
            ))
        );
        assert_eq!(
            last(&f).2,
            Some(
                json!({"channelId":"c","threadRootId":"t","holder":"h","ttlSec":60,"causeMessageId":"m1"})
            )
        );
        let work = ClaimScope {
            work_id: Some("w1"),
            cause_message_id: None,
        };
        assert_eq!(
            c.claim_thread_scoped("c", "t", "h", 60, work),
            Ok((ClaimOutcome::Held, None))
        );
        assert_eq!(
            last(&f).2,
            Some(
                json!({"channelId":"c","threadRootId":"t","holder":"h","ttlSec":60,"workId":"w1"})
            )
        );
        c.release_thread_scoped("c", "t", "h", None).unwrap();
        assert_eq!(
            last(&f).2,
            Some(json!({"channelId":"c","threadRootId":"t","holder":"h"}))
        );
        c.release_thread_scoped("c", "t", "h", Some("w1")).unwrap();
        assert_eq!(
            last(&f).2,
            Some(json!({"channelId":"c","threadRootId":"t","holder":"h","workId":"w1"}))
        );
        assert_eq!(parse_claim_work(r#"{"workId":""}"#), None);
        assert_eq!(parse_claim_work(r#"{"workId":"w1"}"#), None);
        assert_eq!(
            parse_claim_work(r#"{"workId":"../0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a40"}"#),
            None
        );
        assert_eq!(
            parse_claim_work(r#"{"workId":"0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a40"}"#).as_deref(),
            Some("0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a40")
        );
    }

    #[test]
    fn thread_claims_and_slots() {
        let f = Fake::with(&[
            (200, ""),
            (409, ""),
            (404, ""),
            (500, ""),
            (404, ""),
            (500, ""),
            (200, ""),
            (409, ""),
            (404, ""),
        ]);
        let c = HarkroomRestClient::new(&f);
        assert_eq!(c.claim_thread("c", "t", "h", 60), Ok(ClaimOutcome::Held));
        assert_eq!(
            last(&f).2,
            Some(json!({"channelId":"c","threadRootId":"t","holder":"h","ttlSec":60}))
        );
        assert_eq!(c.claim_thread("c", "t", "h", 60), Ok(ClaimOutcome::Taken));
        assert_eq!(
            c.claim_thread("c", "t", "h", 60),
            Ok(ClaimOutcome::Unsupported)
        );
        assert_eq!(
            c.claim_thread("c", "t", "h", 60).unwrap_err().status,
            Some(500)
        );
        c.release_thread("c", "t", "h").unwrap();
        assert!(c.release_thread("c", "t", "h").is_err());
        assert_eq!(c.acquire_turn_slot("k", Some(2)), SlotOutcome::Granted);
        assert_eq!(last(&f).2, Some(json!({"key":"k","keepFree":2})));
        assert_eq!(c.acquire_turn_slot("k", Some(0)), SlotOutcome::Full);
        assert_eq!(last(&f).2, Some(json!({"key":"k"})));
        assert_eq!(c.acquire_turn_slot("k", None), SlotOutcome::Unsupported);
        assert_eq!(c.acquire_turn_slot("k", None), SlotOutcome::Unsupported); // 끊김
        // 끊김은 status 없는 실패
        assert_eq!(c.claim_thread("c", "t", "h", 60).unwrap_err().status, None);
        c.release_turn_slot("k");
        assert_eq!(last(&f).1, "/agent/turn-slots/release");
    }

    #[test]
    fn turn_keys_register_end_reregister() {
        let f = Fake::with(&[(200, ""), (200, ""), (500, ""), (200, ""), (200, "")]);
        let c = HarkroomRestClient::new(&f);
        let keys = issue_turn_keys();
        assert_eq!(keys.bridge.len(), 64);
        assert_ne!(keys.bridge, keys.shell);
        assert!(!format!("{keys:?}").contains(&keys.bridge));
        assert_eq!(turn_key_values(Some(&keys)).len(), 2);
        let t = |id: &str| OpenTurn {
            turn_id: id.into(),
            cause: None,
            keys: keys.clone(),
            workspace: (id == "t2").then(|| "/w/t2".into()),
            boxed: false,
        };
        c.register_turn_keys(t("t1")).unwrap();
        assert_eq!(
            last(&f),
            (
                "POST".into(),
                TURN_KEYS_PATH.into(),
                Some(
                    json!({"turnId":"t1","cause":null,"keys":{"bridge":keys.bridge,"shell":keys.shell}})
                )
            )
        );
        c.register_turn_keys(t("t2")).unwrap();
        let sent = last(&f).2.unwrap();
        assert_eq!(sent["workspace"], "/w/t2");
        let e = c.register_turn_keys(t("t3")).unwrap_err();
        assert_eq!(e.status, Some(500));
        assert!(!e.to_string().contains(&keys.bridge));
        // t3 는 맡기지 못했으니 장부에 없다 → 다시 맡기기는 t1·t2 둘
        assert_eq!(c.re_register_turn_keys(), (2, 0));
        // 링크 끊김 → 거두기 실패로 돌려준다(장부에서는 지운다 — 아래 다시 맡기기는 t2 하나).
        assert_eq!(
            c.end_turn_keys("t1"),
            Err(TurnKeyRegisterError { status: None })
        );
        assert_eq!(
            last(&f),
            (
                "POST".into(),
                TURN_KEYS_END_PATH.into(),
                Some(json!({"turnId":"t1"}))
            )
        );
        // 남은 t2 — 링크 끊김이면 실패로 센다
        assert_eq!(c.re_register_turn_keys(), (0, 1));
        assert_eq!(
            c.register_turn_keys(t("t4")).unwrap_err(),
            TurnKeyRegisterError { status: None }
        );
    }

    #[test]
    fn a_boxed_turn_needs_an_operator_that_knows_it() {
        let f = Fake::with(&[
            (200, r#"{"ok":true,"boxed":true}"#),
            (200, r#"{"ok":true}"#),
            (200, r#"{"ok":true}"#),
        ]);
        let c = HarkroomRestClient::new(&f);
        let turn = |id: &str| OpenTurn {
            turn_id: id.into(),
            cause: None,
            keys: issue_turn_keys(),
            workspace: None,
            boxed: true,
        };
        c.register_turn_keys(turn("t1")).unwrap();
        assert_eq!(last(&f).2.unwrap()["boxed"], true);
        assert!(c.register_turn_keys(turn("t2")).is_err());
        // 맡겼던 열쇠도 거둔다.
        assert_eq!(last(&f).1, TURN_KEYS_END_PATH);
    }

    #[test]
    fn cleanup_lane_skills_accounts() {
        let f = Fake::with(&[
            (204, ""),
            (200, r#"{"deleteThreads":[{"channelId":"c"}]}"#),
            (404, ""),
            (200, "{oops"),
            (202, "{}"),
            (200, r#"{"accounts":[{"id":"a"}]}"#),
            (200, r#"[{"slug":"s","body":"b"}]"#),
            (200, r#"[{"slug":"s"}]"#),
            (200, ""),
        ]);
        let c = HarkroomRestClient::new(&f);
        let rep = json!({"threads":[]});
        assert_eq!(c.report_cleanup(&rep), Some(vec![]));
        assert_eq!(c.report_cleanup(&rep), Some(vec![json!({"channelId":"c"})]));
        assert_eq!(c.report_cleanup(&rep), None);
        assert_eq!(c.report_cleanup(&rep), None);
        assert_eq!(
            c.mount_provider_lane("m1"),
            HttpReply {
                status: 202,
                body: "{}".into()
            }
        );
        assert_eq!(last(&f).1, PROVIDER_LANE_MOUNT_PATH);
        assert_eq!(c.accounts().unwrap(), vec![json!({"id":"a"})]);
        assert_eq!(
            c.list_approved_skills().unwrap(),
            vec![ApprovedSkill {
                slug: "s".into(),
                body: "b".into()
            }]
        );
        assert!(c.list_approved_skills().is_err());
        c.record_skill_use(&["s".into()]).unwrap();
        assert_eq!(
            last(&f),
            (
                "POST".into(),
                "/skills/usage".into(),
                Some(json!({"slugs":["s"]}))
            )
        );
    }

    #[test]
    fn slot_409_code_is_read_only_from_the_fixed_list() {
        for code in SLOT_REFUSAL_CODES {
            let body = json!({"error": {"code": code}}).to_string();
            assert_eq!(slot_refusal_code(&body), Some(*code));
        }
        // 잠깐이면 풀리는 것·코드 없음·모르는 글·주소 꼴은 거절로 읽지 않는다(꽉 참으로 다시 묻는다).
        for body in [
            r#"{"error":{"code":"lane_pending"}}"#,
            r#"{"error":{"code":"unavailable"}}"#,
            r#"{"error":{"code":"rate_limited"}}"#,
            r#"{"error":{"code":"https://gw.example.com/v1"}}"#,
            r#"{"error":{"code":"combo_pool_unknown team-a"}}"#,
            r#"{"error":{"code":"something_new"}}"#,
            r#"{"error":{"code":7}}"#,
            r#"{"max":4,"inUse":4}"#,
            "",
            "not json",
        ] {
            assert_eq!(slot_refusal_code(body), None, "{body}");
        }
    }
}
