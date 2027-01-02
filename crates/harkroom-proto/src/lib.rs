//! TS 와 Rust 가 함께 쓰는 프로세스 경계의 모양(S1, Rust 전환). 아직 어디에도 연결하지 않는다.
//!
//! | 경계 | 정본(TS) | 이 crate |
//! |---|---|---|
//! | P1 러너 ↔ 오퍼레이터 링크 | `packages/shared/src/runnerLink.ts` | [`p1`] |
//! | P2 오퍼레이터 ↔ 서버 WS | `packages/shared/src/operatorProtocol.ts` | [`p2`] |
//! | P3 앱(Tauri) ↔ 오퍼레이터 소켓 | `packages/shared/src/daemonProtocol.ts` | [`p3`] — 봉투만. 요청별 payload 는 S2 앞에서 |
//! | P4 `harkroom-operator merge` 한 줄 출력 | operator `main.ts::mergeMain`·`turnMerge.ts` | [`p4`] |
//! | P5 로컬 공유 파일 | `operatorRoots.ts` | `harkroom-roots` crate |
//!
//! 경계 모양 말고 하나 더: [`tool_rules`] — 승인 규칙 판정(shared `toolRules.ts`). 오퍼레이터와 러너가 같은 판정을 써야 해서 여기 둔다.
//!
//! ## 어긋남을 잡는 법
//! 타입을 생성하지 않는다(서버 ↔ UI 만 S5.1 에서 ts-rs). 대신 TS 시험 `packages/shared/test/protoGolden.test.ts` 가
//! TS 타입 검사를 통과한 표본을 `golden/proto.json` 에 쓰고, 이 crate 의 시험이 그것을 **파싱 → 다시 직렬화 = 원본**으로 본다.
//! 필드 이름·enum 값·있고 없음이 하나라도 다르면 빨갛다.
//!
//! 깊은 도메인 객체(세션 보기·능력·상태 보고 등)는 아직 [`serde_json::Value`] 로 둔다 — 지금의 Tauri 클라이언트처럼
//! 이 경계는 그것을 해석하지 않고 넘긴다. 그 객체를 해석하는 Rust 코드가 생길 때 그 자리에서 타입을 붙인다.

pub use serde_json::Value;

pub mod command_line;
pub mod direct_net;
pub mod exec_key_env;
pub mod exec_key_env_secret;
pub mod exec_key_models;
pub mod failure_cause;
pub mod hard_to_undo;
pub mod judge;
pub mod log_line;
pub mod protected_names;
pub mod readonly_command;
pub mod shell_scan;
pub mod tool_rules;
pub mod version_line;

/// `null` 이 올 수도 있는 **선택** 필드(`x?: T | null`)를 왕복에서 지키는 꼴 — 없음(`None`)과 `null`(`Some(None)`)을 가른다.
pub mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }

    pub fn serialize<T: Serialize, S: Serializer>(
        v: &Option<Option<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match v {
            Some(inner) => inner.serialize(s),
            None => s.serialize_none(),
        }
    }
}

/// 한 값만 받는 문자열 표지(`type: 'hello'` 같은 것)를 만든다.
macro_rules! literal {
    ($name:ident, $lit:literal) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub struct $name;
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str($lit)
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = String::deserialize(d)?;
                if v == $lit {
                    Ok($name)
                } else {
                    Err(serde::de::Error::custom(format!(
                        "expected {:?}, got {v:?}",
                        $lit
                    )))
                }
            }
        }
    };
}

/// P1 — 러너 ↔ 오퍼레이터 링크(유닉스 소켓, 줄마다 JSON 하나). 러너는 서버를 모르고 이 링크로만 말한다.
pub mod p1 {
    use super::Value;
    use serde::{Deserialize, Serialize};

    pub const RUNNER_LINK_PROTOCOL_VERSION: u32 = 1;

    literal!(HelloTag, "hello");
    literal!(RunnerRole, "runner");

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum RunnerLinkKind {
        Relay,
        Bridge,
        Hook,
        Wrapper,
    }

    /// 연결 첫 줄. `secret`(러너 코어·옛 브릿지)과 `turnKey`(턴 열쇠) 중 정확히 하나를 싣는다 — 그 검사는 받는 쪽(`checkRunnerHello`) 몫이다.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct RunnerHello {
        #[serde(rename = "type")]
        pub ty: HelloTag,
        pub version: u32,
        pub role: RunnerRole,
        pub runner_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub secret: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub turn_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub kind: Option<RunnerLinkKind>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "type")]
    pub enum RunnerLinkRequest {
        #[serde(rename = "mcp.request", rename_all = "camelCase")]
        McpRequest {
            id: String,
            payload: Value,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            cause: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            cwd: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            turn_id: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            command_files: Option<String>,
        },
        #[serde(rename = "http.forward", rename_all = "camelCase")]
        HttpForward {
            id: String,
            method: String,
            path: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            body: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            body_base64: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            content_type: Option<String>,
        },
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "type")]
    pub enum RunnerLinkResponse {
        /// 서버가 돌려준 JSON-RPC 메시지들. 알림(202)이면 빈 배열.
        #[serde(rename = "mcp.response")]
        McpResponse { id: String, messages: Vec<Value> },
        #[serde(rename = "mcp.error")]
        McpError {
            id: String,
            status: u16,
            message: String,
        },
        #[serde(rename = "http.response")]
        HttpResponse {
            id: String,
            status: u16,
            body: String,
        },
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "type")]
    pub enum RunnerLinkNotice {
        #[serde(rename = "runner.pollStopped")]
        PollStopped {
            holding: Vec<i64>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            done: Option<Vec<i64>>,
        },
        #[serde(rename = "mcp.authRejected", rename_all = "camelCase")]
        McpAuthRejected {
            servers: Vec<String>,
            turn_started_at_ms: i64,
        },
        #[serde(rename = "secret.lease", rename_all = "camelCase")]
        SecretLease {
            cause: String,
            lease_id: String,
            token: String,
            expires_at: String,
            /// 서버가 정리 회차 임대로 판정했다(R2b). 옛 러너는 싣지 않는다 — 없으면 거짓.
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            bg_round: bool,
        },
        #[serde(rename = "secret.leaseEnded", rename_all = "camelCase")]
        SecretLeaseEnded {
            cause: String,
            /// N2 — 그 턴 동안 작업 폴더(커밋 head·고친 파일 목록)가 달라졌는가. 옛 러너·모름이면 싣지 않는다.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            workdir_changed: Option<bool>,
            /// 물러나는 러너가 재시도를 기다리던 부름을 되돌렸다. 옛 러너는 싣지 않는다 — 없으면 거짓(보통 끝).
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            handed_back: bool,
        },
        #[serde(rename = "secret.leaseHeartbeat")]
        SecretLeaseHeartbeat { cause: String },
        /// `code` 는 `PROVIDER_LANE_FAILURE_CODES` 중 하나다(목록은 골든 `constants` 와 같은지 시험이 본다).
        #[serde(rename = "providerLane.result")]
        ProviderLaneResult {
            ok: bool,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            code: Option<String>,
        },
        #[serde(rename = "providerLane.mode")]
        ProviderLaneMode { on: bool },
        #[serde(rename = "providerLane.turn")]
        ProviderLaneTurn { ok: bool },
    }

    pub const RUNNER_LINK_NOTICE_TYPES: [&str; 8] = [
        "runner.pollStopped",
        "mcp.authRejected",
        "secret.lease",
        "secret.leaseEnded",
        "secret.leaseHeartbeat",
        "providerLane.result",
        "providerLane.mode",
        "providerLane.turn",
    ];

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "type")]
    pub enum OperatorToRunnerNotice {
        #[serde(rename = "handover.released")]
        HandoverReleased,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum RejectReason {
        UnknownRunner,
        TooManySockets,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "type")]
    pub enum RunnerLinkRejected {
        #[serde(rename = "link.rejected")]
        LinkRejected { reason: RejectReason },
    }

    /// `PROVIDER_LANE_FAILURE_CODES`(정본 `providerLane.ts`). 목록 파일은 골든과 같은 순서이고, 같은지 시험이 본다.
    pub const PROVIDER_LANE_FAILURE_CODES: &[&str] = &include!("provider_lane_failure_codes.in");
}

/// P2 — 오퍼레이터 ↔ 서버 WS 프레임.
pub mod p2 {
    use super::Value;
    use serde::{Deserialize, Serialize};

    /// 풀 하나의 크기(X2) — 계정 수와 로그인 흔적이 있는 계정 수. 이름·경로는 없다.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct AccountPoolSize {
        pub accounts: u32,
        pub usable: u32,
    }

    /// 하네스 → 풀 이름 → 크기(X2).
    pub type AccountPoolSizes =
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, AccountPoolSize>>;

    /// 한도 하나의 값. `usedPercent` 는 0~100(서버가 자른다), 초기화 시각은 모르면 비운다.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct UsageReportWindow {
        pub used_percent: serde_json::Number,
        pub resets_at_ms: Option<i64>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct UsageReportModel {
        pub label: String,
        pub window: UsageReportWindow,
    }

    /// 풀 안의 계정 하나. 토큰·원래 계정 id·경로는 싣지 않는다.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct UsageReportAccount {
        /// 그 기기의 풀 안에서 이 계정의 자리(`[A-Za-z0-9._-]{1,64}`).
        pub account: String,
        /// 화면에 보일 이름 — 팀 이름, 없으면 메일.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub label: Option<String>,
        /// 같은 구독인지 견줄 값(소문자 hex 16~64자). 서버가 한 번 더 섞어 저장한다. 만들 수 없으면 싣지 않는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub same_as: Option<String>,
        /// 값을 읽은 때. 한 번도 못 읽었으면 비운다. 7일은 이때부터 센다.
        pub read_at_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub session: Option<UsageReportWindow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub weekly: Option<UsageReportWindow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub model_weekly: Option<Vec<UsageReportModel>>,
        /// 마지막 재기가 실패한 까닭(`signed_out`·`rate_limited`·`timeout`·`network`·`unsupported`·`other`). 성공했으면 없다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub error: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct UsageReportPool {
        pub harness: String,
        pub pool: String,
        /// 이 풀의 계정을 **끝까지 읽었다**. 참일 때만 서버가 목록에 없는 계정을 지운다.
        pub complete: bool,
        pub accounts: Vec<UsageReportAccount>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct RunnerAnnounce {
        pub agent_id: String,
        pub runner_id: String,
        pub pid: i64,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum CredentialScope {
        Personal,
        Community,
        None,
    }

    /// 서버가 오퍼레이터에 맡기는 에이전트 정의.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct AgentDefinition {
        pub agent_id: String,
        pub handle: String,
        pub harness: String,
        pub instructions: String,
        pub model: Option<String>,
        pub effort: Option<String>,
        pub mention_permission: String,
        pub working_dir_default: Option<String>,
        pub credential_scope: CredentialScope,
        pub owner_account_id: Option<String>,
        pub mcp_servers: Vec<String>,
        /// MO5 — 배정 없이 허용 표로만 이 기기에 온 정의(추가 기기)면 `true`: 러너를 상주시키지 않고 깨움 때만 빌린다(풀).
        /// 옛 서버는 안 실으므로 기본 `false`, 옛 오퍼레이터는 모르는 칸이라 버린다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pub runner_pool: bool,
        /// 이 기기의 주인이 이 에이전트의 실행 줄에 넣은 **계정 풀**(하네스·이름) 가운데 이 기기에 있는 것. 오퍼레이터는 로컬 설정에
        /// 없는 에이전트를 이것과 자기가 아는 것(기기 주인·이 기기의 풀)으로 다시 재서 자동으로 받는다 — 서버 말만으로는 받지 않는다.
        /// 옛 서버는 안 실으므로 기본 빈 목록(= 자동으로 받지 않음), 옛 오퍼레이터는 모르는 칸이라 버린다.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub line_pools: Vec<LinePool>,
    }

    /// 계정 풀 하나 — 서버 하네스 이름과 풀 이름만.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct LinePool {
        pub harness: String,
        pub name: String,
    }

    /// `protocol: 1` 만 받는 표지.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(try_from = "u32", into = "u32")]
    pub struct ProtocolOne;
    impl TryFrom<u32> for ProtocolOne {
        type Error = String;
        fn try_from(v: u32) -> Result<Self, Self::Error> {
            if v == 1 {
                Ok(ProtocolOne)
            } else {
                Err(format!("operator protocol {v}"))
            }
        }
    }
    impl From<ProtocolOne> for u32 {
        fn from(_: ProtocolOne) -> u32 {
            1
        }
    }

    /// 쥔 임대 하나(I2b) — 작업과, 그 작업을 잡을 때 받은 횟수.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct WorkHeld {
        pub work_id: String,
        pub attempts: i32,
    }

    /// 잡은 작업 하나(I2b, `work.claimed.work`). `attempts` 가 그 임대의 이름이다 — 갱신·놓기에 그대로 돌려보낸다.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct WorkClaimedItem {
        pub work_id: String,
        pub agent_id: String,
        pub channel_id: String,
        pub thread_root_id: String,
        pub root_id: String,
        pub attempts: i32,
        pub lease_expires_at: String,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "type")]
    pub enum OperatorToServerFrame {
        #[serde(rename = "hello")]
        Hello {
            protocol: ProtocolOne,
            capabilities: Value,
            runners: Vec<RunnerAnnounce>,
            sessions: Vec<Value>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            version: Option<String>,
            /// 기기 표지(H1) — 서버는 적어 두기만 한다. 옛 오퍼레이터는 싣지 않고, 옛 서버는 모르는 칸을 버린다.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            platform: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            arch: Option<String>,
            #[serde(
                default,
                rename = "installKind",
                skip_serializing_if = "Option::is_none"
            )]
            install_kind: Option<String>,
            #[serde(
                default,
                rename = "updateChannel",
                skip_serializing_if = "Option::is_none"
            )]
            update_channel: Option<String>,
            /// `wake` 프레임을 받을 줄 안다(E2a). 싣지 않으면 서버는 그 프레임을 보내지 않는다 — 옛 오퍼레이터는 싣지 않는다.
            #[serde(
                default,
                rename = "wakeFrames",
                skip_serializing_if = "Option::is_none"
            )]
            wake_frames: Option<bool>,
            /// 잡기 프레임(`work.claim`·`work.renew`·`work.release`)을 보낼 줄 안다(I2b). 서버는 이 칸으로 무엇도 판정하지 않는다 — 알림일 뿐이다.
            #[serde(default, rename = "workClaim", skip_serializing_if = "Option::is_none")]
            work_claim: Option<bool>,
            /// `work.nudge` 프레임을 받을 줄 안다(X4b). 싣지 않으면 서버는 그 프레임을 보내지 않는다 — 옛 오퍼레이터는 싣지 않는다.
            #[serde(default, rename = "workNudge", skip_serializing_if = "Option::is_none")]
            work_nudge: Option<bool>,
            /// 구독 사용량(`usage.report`)을 올릴 줄 알고 `usage.upload` 를 받을 줄 안다. 싣지 않으면 서버는 그 프레임을 보내지 않는다.
            #[serde(
                default,
                rename = "usageReport",
                skip_serializing_if = "Option::is_none"
            )]
            usage_report: Option<bool>,
            /// 새로고침(`usage.refresh`)을 받을 줄 안다. 싣지 않으면 서버는 그 프레임을 보내지 않는다.
            #[serde(
                default,
                rename = "usageRefresh",
                skip_serializing_if = "Option::is_none"
            )]
            usage_refresh: Option<bool>,
            /// 이 오퍼레이터가 깨움으로 러너를 빌려 띄우는 풀 에이전트들(`runnerPool: true`). 서버는 이 에이전트를 러너가 내려가
            /// 있어도 부를 수 있는 대상으로 본다. 비었으면 싣지 않는다 — 옛 서버는 모르는 칸을 버린다.
            #[serde(
                default,
                rename = "poolAgents",
                skip_serializing_if = "Option::is_none"
            )]
            pool_agents: Option<Vec<String>>,
            /// 이 기기에 있는 계정 풀 **이름만**, 서버 하네스 이름(`claude-code`·`codex`)마다(CR4). 계정 이름·경로·로그인 상태는
            /// 싣지 않는다. 옛 오퍼레이터는 싣지 않고, 옛 서버는 모르는 칸을 버린다.
            #[serde(
                default,
                rename = "accountPools",
                skip_serializing_if = "Option::is_none"
            )]
            account_pools: Option<std::collections::BTreeMap<String, Vec<String>>>,
            /// 풀마다의 크기(X2) — 하네스 → 풀 이름 → 계정 수·로그인 흔적 있는 계정 수. 이름은 `accountPools` 에 있는 것만 싣는다.
            /// 서버는 이 수를 그대로 믿지 않고 자른다. 옛 오퍼레이터는 싣지 않고, 옛 서버는 모르는 칸을 버린다.
            /// `Box` 는 이 프레임만 커지지 않게 하려는 것이고 JSON 모양은 같다.
            #[serde(
                default,
                rename = "accountPoolSizes",
                skip_serializing_if = "Option::is_none"
            )]
            account_pool_sizes: Option<Box<AccountPoolSizes>>,
            /// `accountPools` 를 **끝까지 읽은** 하네스(서버 하네스 이름). 여기 든 하네스에서만 「목록에 없음」이 「이 기기에 없음」이다.
            /// 못 읽었거나 상한에서 잘린 하네스는 싣지 않는다 — 빠진 이름은 모르는 것이다. 옛 오퍼레이터는 칸 자체를 싣지 않는다.
            #[serde(
                default,
                rename = "accountPoolsComplete",
                skip_serializing_if = "Option::is_none"
            )]
            account_pools_complete: Option<Vec<String>>,
            /// **사람이 이 기기에서 지운** 풀 이름(서버 하네스 이름마다). `accountPools` 에서 빠진 것과 다르다 — 빠진 것은 잠시 못 읽은
            /// 것일 수 있어 서버가 아무것도 지우지 않지만, 여기 든 풀은 이 기기의 「있음」을 거두고 다른 기기에도 없으면 에이전트
            /// 할당까지 지운다. 옛 오퍼레이터는 싣지 않고, 옛 서버는 모르는 칸을 버린다. `Box` 는 `accountPoolSizes` 와 같은 까닭이다.
            #[serde(
                default,
                rename = "accountPoolsRemoved",
                skip_serializing_if = "Option::is_none"
            )]
            account_pools_removed: Option<Box<std::collections::BTreeMap<String, Vec<String>>>>,
            /// 이 기기의 러너가 **턴마다 풀 계정을 바꿔 가며** 돌릴 줄 아는 하네스(서버 하네스 이름, C1b). 서버는 여기 든 하네스의
            /// 풀 줄만 이 기기에 「있음」으로 친다(C2) — 옛 러너는 codex 풀을 받아도 `active.json` 계정 하나로만 돈다.
            /// 옛 오퍼레이터는 싣지 않고(= claude-code 만), 옛 서버는 모르는 칸을 버린다.
            #[serde(
                default,
                rename = "poolHarnesses",
                skip_serializing_if = "Option::is_none"
            )]
            pool_harnesses: Option<Vec<String>>,
        },
        #[serde(rename = "runner.started", rename_all = "camelCase")]
        RunnerStarted {
            agent_id: String,
            runner_id: String,
            /// 이 기기에 정의가 없어 빼고 띄운 MCP 서버 이름들. 없으면 싣지 않는다 — 옛 서버는 모르는 칸을 버린다.
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            missing_mcp: Vec<String>,
        },
        #[serde(rename = "runner.exited", rename_all = "camelCase")]
        RunnerExited {
            runner_id: String,
            code: Option<i64>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            reason: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            agent_id: Option<String>,
        },
        /// 풀 에이전트의 러너가 할 일을 마치고 반납됐다 — 깨움이 오면 다시 띄운다. 옛 서버는 모르는 프레임을 버린다.
        #[serde(rename = "runner.parked", rename_all = "camelCase")]
        RunnerParked { agent_id: String },
        #[serde(rename = "capabilities")]
        Capabilities { capabilities: Value },
        #[serde(rename = "status")]
        Status {
            status: Value,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                with = "super::double_option"
            )]
            machine: Option<Option<Value>>,
        },
        #[serde(rename = "upgrade.progress")]
        UpgradeProgress {
            stage: Value,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                with = "super::double_option"
            )]
            from: Option<Option<Value>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                with = "super::double_option"
            )]
            to: Option<Option<Value>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                with = "super::double_option"
            )]
            error: Option<Option<Value>>,
        },
        #[serde(rename = "gh.report")]
        GhReport { report: Value },
        #[serde(rename = "gh.lines.result", rename_all = "camelCase")]
        GhLinesResult {
            request_id: Value,
            ok: Value,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                with = "super::double_option"
            )]
            code: Option<Option<Value>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                with = "super::double_option"
            )]
            previous: Option<Option<Value>>,
        },
        /// `wake` 를 받았다는 답(E2a, 그림자) — 서버는 그 깨움 행을 `delivered` 로만 적는다.
        #[serde(rename = "wake.ack", rename_all = "camelCase")]
        WakeAck { wake_id: String },
        /// 판에서 작업 하나를 잡는다(I2b). 누가 잡는지는 연결이 말한다 — 오퍼레이터를 가리키는 칸은 없다.
        /// `agents`·`threadRootId` 는 후보를 좁히기만 한다. 답은 `work.claimed`. 모르는 옛 서버는 버린다(답 없음).
        #[serde(rename = "work.claim", rename_all = "camelCase")]
        WorkClaim {
            request_id: String,
            slot_generation: i64,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            lease_secs: Option<i32>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            agents: Option<Vec<String>>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            thread_root_id: Option<String>,
        },
        /// 좁히지 않고 판에서 잡는다(I2d pull) — 빈 칸 수(`max`)만큼, 할 일이 있는 작업을 앞에서부터. `agents` 는 후보를 좁히기만 한다.
        /// 답은 `work.pulled`. 모르는 옛 서버는 버린다(답 없음).
        #[serde(rename = "work.pull", rename_all = "camelCase")]
        WorkPull {
            request_id: String,
            slot_generation: i64,
            max: u32,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            lease_secs: Option<i32>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            agents: Option<Vec<String>>,
        },
        /// 붙어 있는 동안 계정 풀 **이름**이 바뀌면 다시 올린다(CR4) — 모양은 hello 의 `accountPools` 와 같다. 답은 없다.
        /// 모르는 옛 서버는 버린다.
        #[serde(rename = "account.pools", rename_all = "camelCase")]
        AccountPools {
            account_pools: std::collections::BTreeMap<String, Vec<String>>,
            /// hello 의 `accountPoolSizes` 와 같다(X2). 옛 오퍼레이터는 싣지 않는다.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            account_pool_sizes: Option<AccountPoolSizes>,
            /// hello 의 `accountPoolsComplete` 와 같다. 옛 오퍼레이터는 싣지 않는다.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            account_pools_complete: Option<Vec<String>>,
            /// hello 의 `accountPoolsRemoved` 와 같다. 옛 오퍼레이터는 싣지 않는다.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            account_pools_removed: Option<std::collections::BTreeMap<String, Vec<String>>>,
        },
        /// 이 기기의 구독 사용량 — 언제나 그때의 **전체 모습**이다(서버는 기기마다 마지막 것 하나만 10초에 한 번 본다).
        /// `enabled: false` 는 「이 기기에서 껐다」이고 서버가 이 기기의 값을 모두 지운다(그때 `pools` 는 비운다).
        /// 프레임 64KB, 풀 16개, 풀마다 계정 32개, 계정마다 모델별 한도 8개까지. 답은 없다. 모르는 옛 서버는 버린다.
        #[serde(rename = "usage.report", rename_all = "camelCase")]
        UsageReport {
            enabled: bool,
            pools: Vec<UsageReportPool>,
            /// 이 보고가 답하는 새로고침의 번호(`usage.refresh` 의 `n`). 스스로 올리는 보고에는 없다.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            refreshed: Option<i64>,
        },
        /// 쥔 임대를 묶어서 민다(I2b). `held` 의 횟수는 잡을 때 받은 값 그대로다. 답은 `work.renewed`.
        #[serde(rename = "work.renew", rename_all = "camelCase")]
        WorkRenew {
            request_id: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            lease_secs: Option<i32>,
            held: Vec<WorkHeld>,
        },
        /// 쥔 임대 하나를 놓는다(I2b). `reason` 은 `done`·`failed`·`released`. 답은 없다.
        #[serde(rename = "work.release", rename_all = "camelCase")]
        WorkRelease {
            work_id: String,
            attempts: i32,
            reason: String,
        },
        #[serde(rename = "runner.announce", rename_all = "camelCase")]
        RunnerAnnounce {
            runner_id: String,
            sessions: Vec<Value>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            caps: Option<Vec<Value>>,
        },
        #[serde(rename = "session.started", rename_all = "camelCase")]
        SessionStarted { runner_id: String, session: Value },
        #[serde(rename = "session.updated", rename_all = "camelCase")]
        SessionUpdated { runner_id: String, session: Value },
        #[serde(rename = "session.ended", rename_all = "camelCase")]
        SessionEnded {
            runner_id: String,
            session_id: String,
        },
        /// `bytes` 는 base64 다(중계 구간은 디코드하지 않는다).
        #[serde(rename = "pty.output", rename_all = "camelCase")]
        PtyOutput {
            runner_id: String,
            session_id: String,
            bytes: String,
        },
        #[serde(rename = "pty.replay", rename_all = "camelCase")]
        PtyReplay {
            runner_id: String,
            session_id: String,
            bytes: String,
        },
        #[serde(rename = "interactive.opened", rename_all = "camelCase")]
        InteractiveOpened {
            runner_id: String,
            request_id: String,
            session_id: String,
            created: bool,
        },
        #[serde(rename = "interactive.error", rename_all = "camelCase")]
        InteractiveError {
            runner_id: String,
            request_id: String,
            message: String,
        },
        /// 러너가 `session.cancel` 을 받았는지(F1). `reached` = 러너가 그 세션의 도는 프로세스에 종료 신호를 보냈다.
        #[serde(rename = "session.cancel.ack", rename_all = "camelCase")]
        SessionCancelAck {
            runner_id: String,
            session_id: String,
            reached: bool,
        },
        #[serde(rename = "attention.required", rename_all = "camelCase")]
        AttentionRequired {
            runner_id: String,
            session_id: String,
            screen: String,
            /// 막힌 계정의 풀 순번(칩 ③). 계정 이름은 싣지 않는다(#1039).
            #[serde(default, skip_serializing_if = "Option::is_none")]
            claude_pool_rank: Option<u32>,
            /// 풀 안 계정 순번. `Some(None)` = 기본 로그인(null), `None` = 모른다(생략).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                with = "super::double_option"
            )]
            claude_account_rank: Option<Option<u32>>,
        },
        #[serde(rename = "local.input", rename_all = "camelCase")]
        LocalInput {
            runner_id: String,
            session_id: String,
            r#gen: i64,
            bytes: i64,
        },
    }

    /// 정본의 `OPERATOR_TYPES`.
    pub const OPERATOR_TO_SERVER_TYPES: [&str; 27] = [
        "hello",
        "capabilities",
        "runner.started",
        "runner.exited",
        "runner.parked",
        "runner.announce",
        "session.started",
        "session.updated",
        "session.ended",
        "pty.output",
        "pty.replay",
        "interactive.opened",
        "interactive.error",
        "session.cancel.ack",
        "attention.required",
        "status",
        "upgrade.progress",
        "local.input",
        "gh.report",
        "gh.lines.result",
        "wake.ack",
        "work.claim",
        "work.renew",
        "work.release",
        "work.pull",
        "account.pools",
        "usage.report",
    ];

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "type")]
    pub enum ServerToOperatorFrame {
        #[serde(rename = "assign", rename_all = "camelCase")]
        Assign {
            agent_id: String,
            definition: AgentDefinition,
        },
        #[serde(rename = "unassign", rename_all = "camelCase")]
        Unassign { agent_id: String, drain: bool },
        /// hello 뒤 배정 재전송 묶음의 끝 — `agent_ids` 는 그 묶음에 보낸 에이전트 전부(「남길 것」으로만 쓴다).
        #[serde(rename = "assign.synced", rename_all = "camelCase")]
        AssignSynced { agent_ids: Vec<String> },
        #[serde(rename = "agent.restart", rename_all = "camelCase")]
        AgentRestart { agent_id: String },
        #[serde(rename = "runner.kill", rename_all = "camelCase")]
        RunnerKill { runner_id: String },
        #[serde(rename = "pty.replay.request", rename_all = "camelCase")]
        PtyReplayRequest {
            runner_id: String,
            session_id: String,
        },
        #[serde(rename = "pty.input", rename_all = "camelCase")]
        PtyInput {
            runner_id: String,
            session_id: String,
            bytes: String,
        },
        #[serde(rename = "pty.resize", rename_all = "camelCase")]
        PtyResize {
            runner_id: String,
            session_id: String,
            cols: u16,
            rows: u16,
        },
        #[serde(rename = "viewer.count", rename_all = "camelCase")]
        ViewerCount {
            runner_id: String,
            session_id: String,
            count: i64,
        },
        #[serde(rename = "session.cancel", rename_all = "camelCase")]
        SessionCancel {
            runner_id: String,
            session_id: String,
            by_handle: String,
        },
        #[serde(rename = "interactive.open", rename_all = "camelCase")]
        InteractiveOpen {
            runner_id: String,
            request_id: String,
            channel_id: String,
            thread_root_id: String,
            opened_by_handle: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            cols: Option<u16>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            rows: Option<u16>,
        },
        #[serde(rename = "local.writer", rename_all = "camelCase")]
        LocalWriter {
            runner_id: String,
            session_id: String,
            writer_key: Option<String>,
            r#gen: i64,
        },
        #[serde(rename = "local.view", rename_all = "camelCase")]
        LocalView {
            runner_id: String,
            session_id: String,
            view_key: String,
            granted: bool,
        },
        #[serde(rename = "gh.lines.set", rename_all = "camelCase")]
        GhLinesSet {
            request_id: String,
            scope: String,
            gh_user: Option<String>,
        },
        /// 깨움 한 건(E2a, 그림자) — `wake` 표(181)의 행 하나. hello 에 `wakeFrames: true` 를 실은 오퍼레이터에게만 간다.
        /// 받은 쪽은 턴을 열지 않는다: 적어 두고 `wake.ack` 만 답한다. 글 내용은 싣지 않는다(id 뿐).
        #[serde(rename = "wake", rename_all = "camelCase")]
        Wake {
            wake_id: String,
            agent_id: String,
            message_id: String,
            channel_id: String,
            thread_root_id: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            work_id: Option<String>,
            reason: String,
        },
        /// `work.claim` 의 답(I2b) — 잡았으면 `work`, 잡을 것이 없으면 둘 다 없음, 하지 않았으면 `error`
        /// (`work_claim_disabled`·`invalid_request`·`unavailable`). `work_claim_disabled` 면 오퍼레이터는 옛 길로 물러난다.
        #[serde(rename = "work.claimed", rename_all = "camelCase")]
        WorkClaimed {
            request_id: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            work: Option<WorkClaimedItem>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            error: Option<String>,
        },
        /// `work.pull` 의 답(I2d) — 잡은 작업들(없으면 빈 목록). 하지 않았으면 `error`
        /// (`work_pull_disabled`·`work_claim_disabled`·`invalid_request`·`unavailable`)와 빈 목록.
        #[serde(rename = "work.pulled", rename_all = "camelCase")]
        WorkPulled {
            request_id: String,
            works: Vec<WorkClaimedItem>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            error: Option<String>,
        },
        /// 반납 알림(X4b) — 그 에이전트의 자격 줄 하나가 풀렸다(임대가 끝났다). **에이전트 id 만** 싣는다(자격 이름·줄 id 없음).
        /// 받은 쪽은 pull 주기를 기다리지 않고 곧 `work.pull` 을 묻는다 — 잡을지는 서버가 그때 다시 판정한다(알림일 뿐이다).
        /// hello 에 `workNudge: true` 를 실은 오퍼레이터에게만 간다.
        #[serde(rename = "work.nudge", rename_all = "camelCase")]
        WorkNudge { agent_id: String },
        /// 이 기기의 「사용량 올리기」가 켜져 있나 — hello 뒤와 바뀔 때. 꺼져 있으면 올리지 않는다(올려도 서버가 받지 않는다).
        /// hello 에 `usageReport: true` 를 실은 오퍼레이터에게만 간다.
        #[serde(rename = "usage.upload", rename_all = "camelCase")]
        UsageUpload { enabled: bool },
        /// 주인이 새로고침을 눌렀다 — 다시 재고 `refreshed: n` 을 실은 `usage.report` 로 답한다. **번호만** 싣는다(계정·경로·명령 없음).
        /// 올리기를 끈 기기는 재지 않는다. hello 에 `usageRefresh: true` 를 실은 오퍼레이터에게만 간다.
        #[serde(rename = "usage.refresh", rename_all = "camelCase")]
        UsageRefresh { n: i64 },
        /// `work.renew` 의 답(I2b) — 실제로 갱신된 작업 id(빠진 것은 잃은 줄)와 적용된 임대 길이.
        #[serde(rename = "work.renewed", rename_all = "camelCase")]
        WorkRenewed {
            request_id: String,
            work_ids: Vec<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            lease_secs: Option<i32>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            error: Option<String>,
        },
    }

    /// 정본의 `SERVER_TYPES`.
    pub const SERVER_TO_OPERATOR_TYPES: [&str; 21] = [
        "assign",
        "unassign",
        "assign.synced",
        "agent.restart",
        "runner.kill",
        "pty.replay.request",
        "pty.input",
        "pty.resize",
        "viewer.count",
        "session.cancel",
        "interactive.open",
        "local.writer",
        "local.view",
        "gh.lines.set",
        "wake",
        "work.claimed",
        "work.renewed",
        "work.pulled",
        "work.nudge",
        "usage.upload",
        "usage.refresh",
    ];
}

/// 오퍼레이터 소켓(`GET /operator`)을 열어 주는 답에 서버가 싣는 기능 표시. 값이 `1` 이면 내려간 풀 러너를 `wake` 프레임으로 띄우고,
/// 쉬는 풀 에이전트도 부를 수 있는 서버다. 없으면 오퍼레이터는 모르는 서버로 본다.
pub const POOL_WAKE_HEADER: &str = "x-harkroom-pool-wake";

/// P3 — 앱(Tauri) ↔ 오퍼레이터 소켓의 봉투(NDJSON — 줄마다 JSON 하나, 한 줄 상한 [`p3::MAX_LINE_BYTES`]).
pub mod p3 {
    use super::Value;
    use serde::{Deserialize, Serialize};

    pub const DAEMON_PROTOCOL_VERSION: u32 = 1;
    pub const MAX_LINE_BYTES: usize = 1024 * 1024;

    literal!(HelloTag, "hello");
    literal!(AppRole, "app");
    literal!(EventTag, "event");

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct HelloMessage {
        #[serde(rename = "type")]
        pub ty: HelloTag,
        pub version: u32,
        pub token: String,
        pub role: AppRole,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct DaemonIdentity {
        pub pid: i64,
        pub started_at_ms: i64,
        pub launch_nonce: String,
        pub entry_path: String,
        pub app_version: String,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "kebab-case")]
    pub enum DaemonErrorCode {
        LineTooLong,
        InvalidJson,
        VersionMismatch,
        Unauthorized,
        NotAuthenticated,
        UnknownRequest,
        BadPayload,
        NoSuchRunner,
        Retiring,
        Internal,
    }

    pub const DAEMON_ERROR_CODES: [DaemonErrorCode; 10] = [
        DaemonErrorCode::LineTooLong,
        DaemonErrorCode::InvalidJson,
        DaemonErrorCode::VersionMismatch,
        DaemonErrorCode::Unauthorized,
        DaemonErrorCode::NotAuthenticated,
        DaemonErrorCode::UnknownRequest,
        DaemonErrorCode::BadPayload,
        DaemonErrorCode::NoSuchRunner,
        DaemonErrorCode::Retiring,
        DaemonErrorCode::Internal,
    ];

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct DaemonError {
        pub code: DaemonErrorCode,
        pub message: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(untagged)]
    pub enum HelloResult {
        Ok {
            ok: super::True,
            daemon: DaemonIdentity,
        },
        Err {
            ok: super::False,
            error: DaemonError,
        },
    }

    /// `type` 은 [`REQUEST_TYPES`] 중 하나다. 요청별 payload 는 아직 JSON 값이다.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct DaemonRequest {
        pub id: String,
        #[serde(rename = "type")]
        pub ty: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub payload: Option<Value>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct DaemonResponse {
        pub id: String,
        pub ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub error: Option<DaemonError>,
    }

    /// `event` 는 [`EVENT_NAMES`] 중 하나다.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct DaemonEventMessage {
        #[serde(rename = "type")]
        pub ty: EventTag,
        pub event: String,
        pub payload: Value,
    }

    pub const EVENT_NAMES: [&str; 7] = [
        "runnerExit",
        "claudeLoginOutput",
        "codexLoginOutput",
        "terminalOutput",
        "terminalEnded",
        "serverLinkState",
        "localAccess",
    ];

    /// 정본 `REQUEST_TYPES` 의 순서 그대로(목록 파일은 골든에서 옮겼고, 같은지 시험이 본다).
    pub const REQUEST_TYPES: &[&str] = &include!("request_types.in");
}

/// P4 — `harkroom-operator merge <owner/name> <n> --head <sha>` 의 한 줄 JSON 출력. 에이전트 지시문과 허용 규칙이 이 키에 기댄다.
pub mod p4 {
    use super::Value;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct MergeError {
        pub code: String,
        pub message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub denial_id: Option<String>,
    }

    /// 지시문이 읽는 키만 타입으로 둔다. 나머지(`grantedBy`·`queue`·`pr`·`prHeadRefOid`·`raw`…)는 `rest` 에 그대로 남아 왕복한다.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct MergeOutput {
        pub merged: bool,
        /// 프로세스 종료 코드와 같다: 0 성공·1 거절·2 인자/환경 오류.
        pub exit: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub error: Option<MergeError>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub queued: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub already_queued: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub repo: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub number: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub head_sha: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub ignored_checks: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub no_pr_checks: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub note: Option<String>,
        #[serde(flatten)]
        pub rest: serde_json::Map<String, Value>,
    }
}

/// JSON `true` 만 받는 표지.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "bool", into = "bool")]
pub struct True;
impl TryFrom<bool> for True {
    type Error = &'static str;
    fn try_from(v: bool) -> Result<Self, Self::Error> {
        if v { Ok(True) } else { Err("expected true") }
    }
}
impl From<True> for bool {
    fn from(_: True) -> bool {
        true
    }
}

/// JSON `false` 만 받는 표지.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "bool", into = "bool")]
pub struct False;
impl TryFrom<bool> for False {
    type Error = &'static str;
    fn try_from(v: bool) -> Result<Self, Self::Error> {
        if v { Err("expected false") } else { Ok(False) }
    }
}
impl From<False> for bool {
    fn from(_: False) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::p2::{OPERATOR_TO_SERVER_TYPES, OperatorToServerFrame};
    use serde_json::json;

    #[test]
    fn account_pools_frame_round_trips() {
        let f = OperatorToServerFrame::AccountPools {
            account_pools: [
                ("claude-code".to_string(), vec!["team".to_string()]),
                ("codex".to_string(), vec![]),
            ]
            .into(),
            account_pool_sizes: None,
            account_pools_complete: None,
            account_pools_removed: None,
        };
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(
            v,
            json!({"type": "account.pools", "accountPools": {"claude-code": ["team"], "codex": []}})
        );
        assert_eq!(
            serde_json::from_value::<OperatorToServerFrame>(v).unwrap(),
            f
        );
        assert!(OPERATOR_TO_SERVER_TYPES.contains(&"account.pools"));
    }

    #[test]
    fn account_pool_sizes_ride_along_and_are_optional() {
        use super::p2::AccountPoolSize;
        let sizes: super::p2::AccountPoolSizes = [(
            "claude-code".to_string(),
            [(
                "team".to_string(),
                AccountPoolSize {
                    accounts: 3,
                    usable: 2,
                },
            )]
            .into(),
        )]
        .into();
        let f = OperatorToServerFrame::AccountPools {
            account_pools: [("claude-code".to_string(), vec!["team".to_string()])].into(),
            account_pool_sizes: Some(sizes),
            account_pools_complete: Some(vec!["claude-code".into()]),
            account_pools_removed: None,
        };
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(
            v["accountPoolSizes"],
            json!({"claude-code": {"team": {"accounts": 3, "usable": 2}}})
        );
        assert_eq!(v["accountPoolsComplete"], json!(["claude-code"]));
        assert_eq!(
            serde_json::from_value::<OperatorToServerFrame>(v).unwrap(),
            f
        );
        // 옛 오퍼레이터의 프레임(크기 없음)도 그대로 읽힌다.
        let old = json!({"type": "account.pools", "accountPools": {"codex": []}});
        assert!(matches!(
            serde_json::from_value::<OperatorToServerFrame>(old).unwrap(),
            OperatorToServerFrame::AccountPools {
                account_pool_sizes: None,
                account_pools_complete: None,
                account_pools_removed: None,
                ..
            }
        ));
    }

    /// 정의가 없어 뺀 MCP 이름은 있을 때만 실린다 — 옛 오퍼레이터의 프레임(칸 없음)도 그대로 읽힌다.
    #[test]
    fn runner_started_names_missing_mcp_only_when_there_is_one() {
        let f = |missing: &[&str]| OperatorToServerFrame::RunnerStarted {
            agent_id: "a".into(),
            runner_id: "r".into(),
            missing_mcp: missing.iter().map(|s| s.to_string()).collect(),
        };
        let old = json!({"type": "runner.started", "agentId": "a", "runnerId": "r"});
        assert_eq!(serde_json::to_value(f(&[])).unwrap(), old);
        assert_eq!(
            serde_json::from_value::<OperatorToServerFrame>(old).unwrap(),
            f(&[])
        );
        let v = serde_json::to_value(f(&["jira", "slack"])).unwrap();
        assert_eq!(v["missingMcp"], json!(["jira", "slack"]));
    }
}
