//! I2b 잡기 프레임 — 오퍼레이터 연결 위에서 `work.claim`·`work.renew`·`work.release` 를 받아 [`super::work_claim`] 을 부르고
//! `work.claimed`·`work.renewed` 로 답한다. 놓기에는 답이 없다(놓친 놓기는 임대가 끝나며 풀린다).
//!
//! - **`operator_id` 는 인증된 연결의 것만 쓴다.** 허브가 프레임과 함께 넘기는 값(소켓을 연 등록의 id)이고, 프레임 안의 어떤 칸도
//!   오퍼레이터를 가리키는 데 읽지 않는다.
//! - **횟수(`attempts`)는 손대지 않는다.** 잡을 때 DB 가 준 값을 그대로 돌려주고, 갱신·놓기는 오퍼레이터가 보낸 값을 그대로 넘긴다 —
//!   맞는지는 문장이 본다(펜싱).
//! - `work.pull`(I2d)은 좁히지 않고 빈 칸 수만큼 잡아 `work.pulled` 로 답한다. 스위치(`HARKROOM_WORK_PULL`)나 권한이 없으면
//!   `work_pull_disabled` — 오퍼레이터는 pull 만 그만두고 깨움으로 좁힌 잡기는 그대로 한다.
//! - 좁히기(`agents`·`threadRootId`)는 후보를 줄이기만 한다. 자격은 잡는 문장이 판정한다.
//! - **이 처리기는 `work.state` 를 바꾸지 않고, `work_claim` 을 권한·순서 판정에 읽지 않는다.** 잡은 줄은 기록이다
//!   ([`super::work_claim`] 머리말).
//! - 쓰기 역할에 권한([`WORK_CLAIM_PRIVILEGES`])이 없으면 DB 에 닿지 않고
//!   `work_claim_disabled` 로 답한다 — 오퍼레이터는 그 답을 보고 지금 길(깨움으로 러너를 빌림)로 물러난다.
//!   이 프레임을 모르는 옛 서버는 프레임을 버리므로 답이 없다(오퍼레이터가 기한으로 안다).
//! - 프레임은 온 순서대로 하나씩 처리한다. 구독이 밀려 프레임을 놓치면 답이 없다 — 잡기·갱신은 오퍼레이터가 기한으로 알고,
//!   놓기는 임대 만료가 대신한다.
use super::operator_hub::OperatorHub;
use super::work_claim::{
    self, Claimed, Held, IDS_MAX, Refusal, ReleaseReason, WORK_CLAIM_PRIVILEGES,
};
use serde_json::{Map, Value, json};
use sqlx::PgPool;

/// 요청 id 길이 상한(바이트). 답에 그대로 돌려주는 값이라 짧게 받는다.
pub const REQUEST_ID_MAX: usize = 64;
/// DB 가 실패했을 때 답에 싣는 글자. 까닭은 싣지 않는다.
pub const UNAVAILABLE: &str = "unavailable";

/// `work.claim` 본문.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimRequest {
    pub slot_generation: i64,
    pub lease_secs: Option<i32>,
    pub agents: Option<Vec<String>>,
    pub thread_root_id: Option<String>,
}

/// `work.pull` 본문(I2d).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub slot_generation: i64,
    pub max: usize,
    pub lease_secs: Option<i32>,
    pub agents: Option<Vec<String>>,
}

/// `work.renew` 본문.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewRequest {
    pub lease_secs: Option<i32>,
    pub held: Vec<Held>,
}

/// 요청 id — 1~[`REQUEST_ID_MAX`] 바이트의 보이는 ASCII. 아니면 답할 곳이 없으므로 프레임을 버린다.
pub fn request_id(frame: &Map<String, Value>) -> Option<&str> {
    let id = frame.get("requestId")?.as_str()?;
    ((1..=REQUEST_ID_MAX).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic()))
        .then_some(id)
}

/// 없으면 `Some(None)`, 정수면 `Some(Some(_))`(i32 범위로 자른다 — 임대 범위는 코어가 다시 자른다), 그 밖은 `None`(틀린 모양).
fn lease_of(frame: &Map<String, Value>) -> Option<Option<i32>> {
    match frame.get("leaseSecs") {
        None => Some(None),
        Some(v) => v
            .as_i64()
            .map(|n| Some(n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)),
    }
}

/// `{workId, attempts}` 하나. 모양(uuid·횟수 ≥ 1)은 코어가 본다 — 여기서는 타입만 맞춘다.
fn held_of(v: &Value) -> Option<Held> {
    Some(Held {
        work_id: v.get("workId")?.as_str()?.to_owned(),
        attempts: i32::try_from(v.get("attempts")?.as_i64()?).ok()?,
    })
}

/// `agents` 칸 — 없으면 `Some(None)`, 글자 배열이면 `Some(Some(_))`, 그 밖은 `None`(틀린 모양).
fn agents_of(frame: &Map<String, Value>) -> Option<Option<Vec<String>>> {
    match frame.get("agents") {
        None => Some(None),
        Some(Value::Array(a)) if a.len() <= IDS_MAX => Some(Some(
            a.iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()?,
        )),
        Some(_) => None,
    }
}

/// `work.pull` 을 읽는다 — 틀린 모양이면 `None`. `max` 는 1 이상의 정수(상한은 코어가 자른다).
pub fn parse_pull(frame: &Map<String, Value>) -> Option<PullRequest> {
    let max = frame.get("max")?.as_u64().filter(|n| *n >= 1)?;
    Some(PullRequest {
        slot_generation: frame.get("slotGeneration")?.as_i64()?,
        max: usize::try_from(max).unwrap_or(usize::MAX),
        lease_secs: lease_of(frame)?,
        agents: agents_of(frame)?,
    })
}

/// `work.claim` 을 읽는다 — 틀린 모양이면 `None`.
pub fn parse_claim(frame: &Map<String, Value>) -> Option<ClaimRequest> {
    let agents = agents_of(frame)?;
    let thread_root_id = match frame.get("threadRootId") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return None,
    };
    Some(ClaimRequest {
        slot_generation: frame.get("slotGeneration")?.as_i64()?,
        lease_secs: lease_of(frame)?,
        agents,
        thread_root_id,
    })
}

/// `work.renew` 를 읽는다 — 틀린 모양이면 `None`.
pub fn parse_renew(frame: &Map<String, Value>) -> Option<RenewRequest> {
    let Value::Array(held) = frame.get("held")? else {
        return None;
    };
    if held.len() > IDS_MAX {
        return None;
    }
    Some(RenewRequest {
        lease_secs: lease_of(frame)?,
        held: held.iter().map(held_of).collect::<Option<Vec<_>>>()?,
    })
}

/// `work.release` 를 읽는다 — 틀린 모양·모르는 까닭이면 `None`.
pub fn parse_release(frame: &Map<String, Value>) -> Option<(Held, ReleaseReason)> {
    let held = Held {
        work_id: frame.get("workId")?.as_str()?.to_owned(),
        attempts: i32::try_from(frame.get("attempts")?.as_i64()?).ok()?,
    };
    Some((held, ReleaseReason::parse(frame.get("reason")?.as_str()?)?))
}

fn item(c: &Claimed) -> Value {
    json!({
        "workId": c.work_id, "agentId": c.agent_id, "channelId": c.channel_id,
        "threadRootId": c.thread_root_id, "rootId": c.root_id,
        "attempts": c.attempts, "leaseExpiresAt": c.lease_expires_at,
    })
}

/// pull 의 답 — 잡은 작업들. 하지 않았으면 `error` 와 빈 목록.
pub fn pulled_frame(request_id: &str, outcome: Result<&[Claimed], &str>) -> Value {
    match outcome {
        Ok(works) => json!({
            "type": "work.pulled", "requestId": request_id,
            "works": works.iter().map(item).collect::<Vec<_>>(),
        }),
        Err(code) => json!({
            "type": "work.pulled", "requestId": request_id, "works": [], "error": code,
        }),
    }
}

/// 잡기의 답 — 잡았으면 `work`, 잡을 것이 없으면 둘 다 없음, 하지 않았으면 `error`.
pub fn claimed_frame(request_id: &str, outcome: Result<Option<&Claimed>, &str>) -> Value {
    let mut f = json!({"type": "work.claimed", "requestId": request_id});
    match outcome {
        Ok(Some(c)) => {
            f["work"] = item(c);
        }
        Ok(None) => {}
        Err(code) => f["error"] = json!(code),
    }
    f
}

/// 갱신의 답 — 실제로 갱신된 작업 id(빠진 것은 잃은 줄)와 적용한 임대 길이. 하지 않았으면 `error` 와 빈 목록.
pub fn renewed_frame(request_id: &str, outcome: Result<(&[String], i32), &str>) -> Value {
    match outcome {
        Ok((ids, lease)) => json!({
            "type": "work.renewed", "requestId": request_id, "workIds": ids, "leaseSecs": lease,
        }),
        Err(code) => json!({
            "type": "work.renewed", "requestId": request_id, "workIds": [], "error": code,
        }),
    }
}

/// 상한에 걸려 처리하지 않은 프레임의 답([`super::work_frame_cap`]) — 답할 곳(`requestId`)이 없거나 답이 없는 프레임
/// (`work.release`)이면 `None`.
pub fn refused_frame(frame: &Map<String, Value>, code: &str) -> Option<Value> {
    let id = request_id(frame)?;
    match frame.get("type")?.as_str()? {
        "work.pull" => Some(pulled_frame(id, Err(code))),
        "work.claim" => Some(claimed_frame(id, Err(code))),
        "work.renew" => Some(renewed_frame(id, Err(code))),
        _ => None,
    }
}

fn code_of<T>(r: sqlx::Result<Result<T, Refusal>>) -> Result<T, &'static str> {
    match r {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(refusal)) => Err(refusal.code()),
        Err(_) => {
            eprintln!("core: work claim write failed");
            Err(UNAVAILABLE)
        }
    }
}

/// 프레임 하나를 처리한다 — 보낼 답(없으면 `None`). `operator_id` 는 **인증된 연결의 값**이어야 한다. `on` 은 스위치와 권한을
/// 함께 본 값이다. pull 은 꺼진 것으로 친다([`handle_with`]).
pub async fn handle(
    pool: &PgPool,
    on: bool,
    operator_id: &str,
    frame: &Map<String, Value>,
) -> Option<Value> {
    handle_with(pool, on, false, operator_id, frame).await
}

/// [`handle`] 에 pull 켬(`pull` — 잡기가 켜져 있고 pull 스위치·권한까지 있다)을 더한 것.
pub async fn handle_with(
    pool: &PgPool,
    on: bool,
    pull: bool,
    operator_id: &str,
    frame: &Map<String, Value>,
) -> Option<Value> {
    match frame.get("type")?.as_str()? {
        "work.pull" => {
            let id = request_id(frame)?;
            let Some(req) = parse_pull(frame) else {
                return Some(pulled_frame(id, Err(Refusal::BadRequest.code())));
            };
            if !on {
                return Some(pulled_frame(id, Err(Refusal::Disabled.code())));
            }
            let got = code_of(
                work_claim::pull_with(
                    pool,
                    pull,
                    operator_id,
                    req.slot_generation,
                    req.lease_secs,
                    req.agents.as_deref(),
                    req.max,
                )
                .await,
            );
            Some(pulled_frame(
                id,
                got.as_ref().map(Vec::as_slice).map_err(|c| *c),
            ))
        }
        "work.claim" => {
            let id = request_id(frame)?;
            let Some(req) = parse_claim(frame) else {
                return Some(claimed_frame(id, Err(Refusal::BadRequest.code())));
            };
            let got = code_of(
                work_claim::claim_narrowed_with(
                    pool,
                    on,
                    operator_id,
                    req.slot_generation,
                    req.lease_secs,
                    req.agents.as_deref(),
                    req.thread_root_id.as_deref(),
                )
                .await,
            );
            Some(claimed_frame(
                id,
                got.as_ref().map(Option::as_ref).map_err(|c| *c),
            ))
        }
        "work.renew" => {
            let id = request_id(frame)?;
            let Some(req) = parse_renew(frame) else {
                return Some(renewed_frame(id, Err(Refusal::BadRequest.code())));
            };
            let got = code_of(
                work_claim::renew_with(pool, on, operator_id, req.lease_secs, &req.held).await,
            );
            let lease = work_claim::lease_secs(req.lease_secs);
            Some(renewed_frame(
                id,
                got.as_ref()
                    .map(|ids| (ids.as_slice(), lease))
                    .map_err(|c| *c),
            ))
        }
        "work.release" => {
            let (held, reason) = parse_release(frame)?;
            let _ = code_of(work_claim::release_with(pool, on, operator_id, &held, reason).await);
            None
        }
        _ => None,
    }
}

/// 일꾼을 띄운다. 쓰기 권한이 모자라면 모든 잡기·갱신에 `work_claim_disabled` 로 답한다.
pub fn spawn(write: PgPool, hub: OperatorHub) {
    // 줄은 여기서 연다 — 아래 준비(권한 확인)가 도는 사이 온 프레임도 줄에서 기다린다.
    let mut frames = hub.work_frames();
    tokio::spawn(async move {
        let on = match crate::write::missing_in(&write, WORK_CLAIM_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("core: work claim off (missing {})", m.join(", "));
                false
            }
            Err(_) => {
                eprintln!("core: work claim off (privilege check failed)");
                false
            }
        };
        // I2d — 좁히지 않은 잡기는 잡기가 켜져 있고, pull 스위치가 켜져 있고, 안 읽힌 글을 읽을 권한이 있을 때만.
        let pull = on
            && work_claim::pull_switch_from_env()
            && match crate::write::missing_in(&write, work_claim::WORK_PULL_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("core: work pull off (missing {})", m.join(", "));
                    false
                }
                Err(_) => {
                    eprintln!("core: work pull off (privilege check failed)");
                    false
                }
            };
        if on {
            eprintln!(
                "core: work claim on (pull {})",
                if pull { "on" } else { "off" }
            );
        }
        // 이 줄에는 허브가 상한으로 가른 `work.*` 만 온다. `operator_id` 는 허브가 그 소켓의 등록에서 꺼낸 값이다
        // (프레임 본문이 아니다). 프레임마다 동시 수를 내려 준다.
        while let Some((operator_id, frame)) = frames.recv().await {
            if let Some(reply) = handle_with(&write, on, pull, &operator_id, &frame).await {
                hub.send(&operator_id, &reply);
            }
            hub.work_frame_done(&operator_id);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::operator_hub::{parse_operator_frame, parse_server_frame};
    use super::*;
    use harkroom_proto::p2;

    const W: &str = "00000000-0000-4000-8000-000000000001";

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn claimed() -> Claimed {
        Claimed {
            work_id: W.into(),
            agent_id: "a".into(),
            channel_id: "c".into(),
            thread_root_id: "t".into(),
            root_id: W.into(),
            attempts: 3,
            lease_expires_at: "2026-01-01T00:00:00.000Z".into(),
        }
    }

    #[test]
    fn request_id_is_short_visible_ascii() {
        assert_eq!(request_id(&obj(json!({"requestId": "r-1"}))), Some("r-1"));
        for bad in [
            json!(""),
            json!("a b"),
            json!("한"),
            json!(1),
            json!("x".repeat(65)),
        ] {
            assert_eq!(request_id(&obj(json!({"requestId": bad}))), None);
        }
        assert_eq!(request_id(&obj(json!({}))), None);
    }

    #[test]
    fn claim_shapes() {
        let full = parse_claim(&obj(json!({
            "slotGeneration": 4, "leaseSecs": 120, "agents": [W], "threadRootId": W,
        })))
        .unwrap();
        assert_eq!(full.slot_generation, 4);
        assert_eq!(full.lease_secs, Some(120));
        assert_eq!(full.agents.as_deref(), Some(&[W.to_string()][..]));
        assert_eq!(full.thread_root_id.as_deref(), Some(W));
        let bare = parse_claim(&obj(json!({"slotGeneration": 0}))).unwrap();
        assert_eq!(
            (bare.lease_secs, bare.agents, bare.thread_root_id),
            (None, None, None)
        );
        // 큰 값은 i32 로 자른다(임대 범위는 코어가 자른다).
        let big = parse_claim(&obj(
            json!({"slotGeneration": 0, "leaseSecs": 9_000_000_000i64}),
        ));
        assert_eq!(big.unwrap().lease_secs, Some(i32::MAX));
        for bad in [
            json!({}),
            json!({"slotGeneration": "1"}),
            json!({"slotGeneration": 1.5}),
            json!({"slotGeneration": 1, "leaseSecs": "90"}),
            json!({"slotGeneration": 1, "agents": W}),
            json!({"slotGeneration": 1, "agents": [1]}),
            json!({"slotGeneration": 1, "agents": vec![W; IDS_MAX + 1]}),
            json!({"slotGeneration": 1, "threadRootId": 7}),
        ] {
            assert_eq!(parse_claim(&obj(bad.clone())), None, "{bad}");
        }
    }

    #[test]
    fn renew_and_release_keep_attempts_as_sent() {
        let r = parse_renew(&obj(json!({"held": [{"workId": W, "attempts": 7}]}))).unwrap();
        assert_eq!(
            r.held,
            [Held {
                work_id: W.into(),
                attempts: 7
            }]
        );
        assert_eq!(parse_renew(&obj(json!({"held": []}))).unwrap().held, []);
        for bad in [
            json!({}),
            json!({"held": {}}),
            json!({"held": [{"workId": W}]}),
            json!({"held": [{"workId": W, "attempts": "1"}]}),
            json!({"held": [{"workId": W, "attempts": 9_000_000_000i64}]}),
            json!({"held": vec![json!({"workId": W, "attempts": 1}); IDS_MAX + 1]}),
        ] {
            assert_eq!(parse_renew(&obj(bad.clone())), None, "{bad}");
        }
        let (held, reason) = parse_release(&obj(
            json!({"workId": W, "attempts": 2, "reason": "failed"}),
        ))
        .unwrap();
        assert_eq!((held.attempts, reason), (2, ReleaseReason::Failed));
        for bad in [
            json!({"workId": W, "attempts": 2}),
            json!({"workId": W, "attempts": 2, "reason": "expired"}),
            json!({"attempts": 2, "reason": "done"}),
        ] {
            assert!(parse_release(&obj(bad)).is_none());
        }
    }

    #[test]
    fn replies_match_proto_and_the_hub_parser() {
        let c = claimed();
        let frames = [
            claimed_frame("r1", Ok(Some(&c))),
            claimed_frame("r1", Ok(None)),
            claimed_frame("r1", Err(Refusal::Disabled.code())),
            renewed_frame("r2", Ok((&[W.to_string()], 90))),
            renewed_frame("r2", Err(Refusal::Disabled.code())),
        ];
        for f in &frames {
            assert!(parse_server_frame(&f.to_string()).is_some(), "{f}");
            let p: p2::ServerToOperatorFrame = serde_json::from_value(f.clone()).unwrap();
            assert_eq!(&serde_json::to_value(&p).unwrap(), f);
        }
        assert_eq!(frames[0]["work"]["attempts"], 3);
        assert_eq!(frames[0]["work"]["leaseExpiresAt"], c.lease_expires_at);
        assert!(frames[1].get("work").is_none() && frames[1].get("error").is_none());
        assert_eq!(frames[2]["error"], "work_claim_disabled");
        assert_eq!(frames[4]["error"], "work_claim_disabled");
    }

    #[test]
    fn pull_shapes_and_reply() {
        let p = parse_pull(&obj(json!({"slotGeneration": 2, "max": 3, "agents": [W]}))).unwrap();
        assert_eq!((p.slot_generation, p.max, p.lease_secs), (2, 3, None));
        assert_eq!(p.agents.as_deref(), Some(&[W.to_string()][..]));
        for bad in [
            json!({"slotGeneration": 2}),
            json!({"slotGeneration": 2, "max": 0}),
            json!({"slotGeneration": 2, "max": -1}),
            json!({"slotGeneration": 2, "max": "3"}),
            json!({"max": 3}),
            json!({"slotGeneration": 2, "max": 3, "agents": W}),
        ] {
            assert_eq!(parse_pull(&obj(bad.clone())), None, "{bad}");
        }
        let c = claimed();
        let frames = [
            pulled_frame("r", Ok(&[c.clone(), c.clone()])),
            pulled_frame("r", Ok(&[])),
            pulled_frame("r", Err(Refusal::PullDisabled.code())),
        ];
        for f in &frames {
            assert!(parse_server_frame(&f.to_string()).is_some(), "{f}");
            let p: p2::ServerToOperatorFrame = serde_json::from_value(f.clone()).unwrap();
            assert_eq!(&serde_json::to_value(&p).unwrap(), f);
        }
        assert_eq!(frames[0]["works"].as_array().unwrap().len(), 2);
        assert_eq!(frames[2]["error"], "work_pull_disabled");
        let ask = json!({"type": "work.pull", "requestId": "r", "slotGeneration": 0, "max": 2});
        assert!(parse_operator_frame(&ask.to_string()).is_some());
        let _: p2::OperatorToServerFrame = serde_json::from_value(ask).unwrap();
        assert!(
            parse_operator_frame(r#"{"type":"work.pull","slotGeneration":0,"max":2}"#).is_none()
        );
    }

    #[test]
    fn hub_parser_wants_the_reply_key() {
        for ok in [
            json!({"type": "work.claim", "requestId": "r", "slotGeneration": 0}),
            json!({"type": "work.renew", "requestId": "r", "held": []}),
            json!({"type": "work.release", "workId": W, "attempts": 1, "reason": "released"}),
        ] {
            assert!(parse_operator_frame(&ok.to_string()).is_some(), "{ok}");
            // 정본 타입으로도 읽힌다.
            let _: p2::OperatorToServerFrame = serde_json::from_value(ok).unwrap();
        }
        for bad in [
            json!({"type": "work.claim", "slotGeneration": 0}),
            json!({"type": "work.renew", "held": []}),
            json!({"type": "work.release", "attempts": 1, "reason": "released"}),
        ] {
            assert!(parse_operator_frame(&bad.to_string()).is_none(), "{bad}");
        }
        assert!(parse_server_frame(r#"{"type":"work.claimed"}"#).is_none());
    }

    #[test]
    fn refused_frames_answer_where_there_is_a_reply() {
        use super::super::work_frame_cap::{BUSY, RATE_LIMITED};
        for (ask, reply) in [
            (
                json!({"type": "work.claim", "requestId": "r", "slotGeneration": 0}),
                "work.claimed",
            ),
            (
                json!({"type": "work.pull", "requestId": "r", "slotGeneration": 0, "max": 1}),
                "work.pulled",
            ),
            (
                json!({"type": "work.renew", "requestId": "r", "held": []}),
                "work.renewed",
            ),
        ] {
            for code in [RATE_LIMITED, BUSY] {
                let f = refused_frame(&obj(ask.clone()), code).unwrap();
                assert_eq!(
                    (f["type"].as_str(), f["error"].as_str()),
                    (Some(reply), Some(code))
                );
                assert_eq!(f["requestId"], "r");
                assert!(parse_server_frame(&f.to_string()).is_some(), "{f}");
                let p: p2::ServerToOperatorFrame = serde_json::from_value(f.clone()).unwrap();
                assert_eq!(serde_json::to_value(&p).unwrap(), f);
            }
        }
        let release =
            obj(json!({"type": "work.release", "workId": W, "attempts": 1, "reason": "done"}));
        assert!(refused_frame(&release, BUSY).is_none());
    }

    /// 일꾼이 처리한 만큼 동시 수가 내려간다 — 상한보다 많이 보내도 나눠 보내면 전부 답을 받는다(DB 에는 닿지 않는다: 권한 확인 실패로 꺼짐).
    #[tokio::test]
    async fn the_worker_gives_back_what_it_handled() {
        use super::super::operator_hub::OpOut;
        use super::super::work_frame_cap::PENDING_MAX;
        // 닿지 않는 DB — 권한 확인이 곧 실패해 일꾼은 꺼진 채(`work_claim_disabled`)로 돈다.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(200))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .unwrap();
        let hub = OperatorHub::new();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let reg = hub.add_operator("op", tx);
        spawn(pool, hub.clone());
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let batch = PENDING_MAX as usize / 2;
        for round in 0..4 {
            for n in 0..batch {
                let ask = json!({"type": "work.claim", "requestId": format!("r{round}-{n}"), "slotGeneration": 0});
                hub.on_operator_message(&reg, &ask.to_string());
            }
            for _ in 0..batch {
                let got = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                    .await
                    .expect("reply")
                    .unwrap();
                let OpOut::Text(t) = got else {
                    panic!("{got:?}")
                };
                let f: Value = serde_json::from_str(&t).unwrap();
                assert_eq!(f["error"], Refusal::Disabled.code(), "{f}");
            }
            // 초당 다시 차는 수 안에서 보낸다.
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    /// 다른 프레임이 구독 줄 크기보다 많이 몰려도 일꾼은 남의 잡기를 놓치지 않는다 — `work.*` 는 일꾼 전용 줄로 온다.
    #[tokio::test]
    async fn a_flood_of_other_frames_does_not_cost_another_operator_its_claim() {
        use super::super::operator_hub::OpOut;
        // 닿지 않는 DB — 권한 확인이 곧 실패해 일꾼은 꺼진 채(`work_claim_disabled`)로 돈다.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(200))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .unwrap();
        let hub = OperatorHub::new();
        let (tx_a, _rx_a) = tokio::sync::mpsc::unbounded_channel();
        let (tx_b, mut rx_b) = tokio::sync::mpsc::unbounded_channel();
        let a = hub.add_operator("a", tx_a);
        let b = hub.add_operator("b", tx_b);
        let mut all = hub.subscribe_frames();
        spawn(pool, hub.clone());
        // 일꾼이 돌기 전에(양보 없이) B 의 잡기 하나, 그 뒤 A 의 다른 프레임 5,000개.
        let ask = json!({"type": "work.claim", "requestId": "mine", "slotGeneration": 0});
        hub.on_operator_message(&b, &ask.to_string());
        for n in 0..5000 {
            let other = json!({"type": "wake.ack", "wakeId": format!("w{n}")});
            hub.on_operator_message(&a, &other.to_string());
        }
        // 구독 줄은 밀렸고, 거기에 `work.*` 는 실리지 않는다.
        assert!(matches!(
            all.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_))
        ));
        while let Ok((_, f)) = all.try_recv() {
            assert_eq!(f["type"], "wake.ack");
        }
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), rx_b.recv())
            .await
            .expect("reply")
            .unwrap();
        let OpOut::Text(t) = got else {
            panic!("{got:?}")
        };
        let f: Value = serde_json::from_str(&t).unwrap();
        assert_eq!(
            (f["type"].as_str(), f["requestId"].as_str()),
            (Some("work.claimed"), Some("mine"))
        );
    }

    #[test]
    fn frames_never_name_the_operator() {
        // 오퍼레이터를 가리키는 칸은 프레임에 없다 — 연결이 곧 신원이다.
        let src = include_str!("work_claim_frames.rs");
        let body = src.split("#[cfg(test)]").next().unwrap();
        assert!(!body.contains("\"operatorId\""));
        assert!(!body.contains("update work "));
    }
}
