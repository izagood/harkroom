//! 턴 임대 장부 — TS 옛 Node 오퍼레이터(P3 에서 지움)의 `src/turnSecrets.ts` 의 장부 절반(`noteLease`·`lookup`·`leaseEnded`·
//! `leaseHeartbeat`·`sweepExpired`) 이식(s21b-3b).
//!
//! 러너는 멘션을 집으며 서버에서 턴 임대를 받고(`POST /agent/turn-leases`), relay 소켓으로
//! `secret.lease{cause, leaseId, token, expiresAt}` 통지를 맡긴다. 오퍼레이터의 턴 도구(thread.peek·명령 허락·
//! api·머지·비밀)는 **이 장부에 임대가 있을 때만** 일한다 — 임대가 곧 「이 턴은 사람 글로 시작됐고 아직 살아 있다」는
//! 서버 증명이다.
//!
//! - 키는 `(runner_id, cause)` 다. runner_id 는 링크 인증이 정한 값이라 다른 러너의 하네스는 이 임대를 못 쓴다.
//! - 통지는 relay 소켓에서 온 것만 받는다(러너 링크가 통지를 relay 에서만 넘긴다).
//! - 이 장부는 I/O 를 하지 않는다. 끝내기·늘리기에 서버로 보낼 것을 [`LeaseCall`] 로 돌려주고, 부르는 쪽(bridge)이
//!   장부 잠금을 놓은 뒤 보낸다 — 서버가 느려도 다른 러너의 조회가 막히지 않게.
//! - 비밀 마운트 폴더 지우기는 부르는 쪽(bridge)이 [`crate::turn_secrets::SecretsRoot`] 로 한다 — `note` 가 뺀 임대 id·`ended` 의 임대 id.

use std::collections::HashMap;

/// 턴 도구가 쓰는 임대(TS `MergeLease`). 토큰은 Debug 에 찍지 않는다.
#[derive(Clone, PartialEq, Eq)]
pub struct TurnLease {
    pub lease_id: String,
    pub token: String,
    pub agent_id: String,
}

impl std::fmt::Debug for TurnLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnLease")
            .field("lease_id", &self.lease_id)
            .field("token", &"<redacted>")
            .field("agent_id", &self.agent_id)
            .finish()
    }
}

#[derive(Clone)]
struct Entry {
    lease: TurnLease,
    expires_at_ms: u64,
    /// 이 임대를 처음 받은 때(이 프로세스의 시계). 늘리거나 다시 통지받아도 그대로다.
    since_ms: u64,
    /// 서버가 정리 회차 임대로 판정했다(R2b, `secret.lease` 통지의 `bgRound`).
    bg_round: bool,
}

/// 장부가 서버에 보내 달라고 돌려주는 요청. 본문에 토큰이 있다 — 찍지 않는다.
#[derive(Clone, PartialEq, Eq)]
pub struct LeaseCall {
    pub agent_id: String,
    pub lease_id: String,
    pub path: String,
    pub body: String,
}

impl std::fmt::Debug for LeaseCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeaseCall")
            .field("agent_id", &self.agent_id)
            .field("path", &self.path)
            .field("body", &"<redacted>")
            .finish()
    }
}

fn call(lease: &TurnLease, verb: &str) -> LeaseCall {
    LeaseCall {
        agent_id: lease.agent_id.clone(),
        lease_id: lease.lease_id.clone(),
        path: format!(
            "/agent/turn-leases/{}/{verb}",
            encode_component(&lease.lease_id)
        ),
        body: serde_json::json!({ "token": lease.token }).to_string(),
    }
}

/// `encodeURIComponent` 과 같은 집합(영숫자와 `-_.!~*'()` 만 그대로).
pub fn encode_component(s: &str) -> String {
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

/// ISO 8601(`2026-11-11T02:31:41.123Z`·`…+09:00`) → 유닉스 ms. JS `Date.parse` 가 서버의 `toISOString()` 을 읽는 범위만.
pub fn parse_iso_ms(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = s.get(r)?;
        if t.bytes().all(|c| c.is_ascii_digit()) {
            t.parse().ok()
        } else {
            None
        }
    };
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, se) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 59 {
        return None;
    }
    let mut i = 19;
    let mut ms = 0i64;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let frac = &s[start..i];
        if frac.is_empty() {
            return None;
        }
        let three: String = frac.chars().chain("000".chars()).take(3).collect();
        ms = three.parse().ok()?;
    }
    let offset_min = match &s[i..] {
        "Z" | "z" => 0,
        tz if tz.len() == 6
            && matches!(tz.as_bytes()[0], b'+' | b'-')
            && tz.as_bytes()[3] == b':' =>
        {
            let oh = num(i + 1..i + 3)?;
            let om = num(i + 4..i + 6)?;
            let v = oh * 60 + om;
            if tz.starts_with('-') { -v } else { v }
        }
        _ => return None,
    };
    // 그레고리력 날짜 → 일수(Howard Hinnant days_from_civil).
    let yy = if mo <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + h * 3600 + mi * 60 + se - offset_min * 60;
    let total = secs.checked_mul(1000)?.checked_add(ms)?;
    u64::try_from(total).ok()
}

/// 러너가 재시도 전에 그 부름의 임대가 만료됐는지 묻는 길(relay 만). 러너 `rest.rs` 의 `LEASE_STATE_PATH` 와 같은 글자다.
pub const STATE_PATH: &str = "/agent/turn-lease-state";

/// [`STATE_PATH`] 의 답 — `{"expired": bool}` 뿐이다(임대 id·토큰·시각을 싣지 않는다). 이 길이 아니면 `None`.
pub fn state_reply(
    leases: &std::sync::Mutex<TurnLeases>,
    runner_id: &str,
    agent_id: &str,
    req: &harkroom_proto::p1::RunnerLinkRequest,
    kind: harkroom_proto::p1::RunnerLinkKind,
) -> Option<harkroom_proto::p1::RunnerLinkResponse> {
    use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
    let RunnerLinkRequest::HttpForward {
        id,
        method,
        path,
        body,
        ..
    } = req
    else {
        return None;
    };
    if method != "POST" || path != STATE_PATH {
        return None;
    }
    let cause = body
        .as_deref()
        .and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok())
        .and_then(|v| v.get("cause").and_then(|c| c.as_str()).map(str::to_string))
        .filter(|c| !c.is_empty());
    let (status, out) = match cause {
        _ if kind != RunnerLinkKind::Relay => {
            (403, serde_json::json!({"error": {"code": "forbidden"}}))
        }
        None => (400, serde_json::json!({"error": {"code": "bad_request"}})),
        Some(c) => {
            let l = leases.lock().unwrap_or_else(|p| p.into_inner());
            (
                200,
                serde_json::json!({"expired": l.is_expired(runner_id, agent_id, &c)}),
            )
        }
    };
    Some(RunnerLinkResponse::HttpResponse {
        id: id.clone(),
        status,
        body: out.to_string(),
    })
}

/// 만료로 빠진 임대를 「밀려남」 물음에 쓰려고 들고 있는 시간. 러너가 끝 통지 없이 죽으면 이 뒤에 잊는다.
const EXPIRED_KEEP_MS: u64 = 24 * 3600 * 1000;

pub struct TurnLeases {
    /// `(runner_id, cause)` → 임대.
    leases: HashMap<(String, String), Entry>,
    /// 끝 통지 없이 만료로 빠진 임대(V10c) — 그 러너가 아직 박동하면 서버에 한 번 더 물어 「밀려남」을 듣는 데만 쓴다
    /// ([`Self::heartbeat`]). 턴 도구의 판정([`Self::lookup`])은 보지 않는다.
    expired: HashMap<(String, String), Entry>,
    now: Box<dyn Fn() -> u64 + Send>,
}

impl TurnLeases {
    pub fn new(now: impl Fn() -> u64 + Send + 'static) -> Self {
        Self {
            leases: HashMap::new(),
            expired: HashMap::new(),
            now: Box::new(now),
        }
    }

    pub fn system() -> Self {
        Self::new(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
                .unwrap_or(0)
        })
    }

    /// `secret.lease` 통지(TS `noteLease`). 만료 시각을 못 읽으면 버린다. 같은 에이전트·같은 부름의 다른 임대(앞 러너가
    /// 받았고 서버가 다시 주며 끝낸 것)는 장부에서 뺀다 — 서버가 이미 끝냈으므로 끝내기는 보내지 않는다.
    pub fn note(
        &mut self,
        runner_id: &str,
        agent_id: &str,
        cause: &str,
        lease_id: &str,
        token: &str,
        expires_at: &str,
    ) -> Vec<String> {
        self.note_with(
            runner_id, agent_id, cause, lease_id, token, expires_at, false,
        )
    }

    /// [`note`](Self::note) + 정리 회차 표지(R2b). 표지는 서버 발급 답에서 러너가 옮긴 것이다.
    #[allow(clippy::too_many_arguments)]
    pub fn note_with(
        &mut self,
        runner_id: &str,
        agent_id: &str,
        cause: &str,
        lease_id: &str,
        token: &str,
        expires_at: &str,
        bg_round: bool,
    ) -> Vec<String> {
        let Some(expires_at_ms) = parse_iso_ms(expires_at) else {
            return Vec::new();
        };
        // 끝 통지를 못 받은 만료 임대가 쌓이지 않게 여기서 함께 턴다(TS 는 1분 sweep).
        // 뺀 임대 id 를 돌려준다 — 부르는 쪽이 그 비밀 마운트 폴더를 지운다(TS `drop`).
        let mut dropped = self.sweep_expired();
        let replaced = |c: &str, e: &Entry| {
            e.lease.agent_id == agent_id && c == cause && e.lease.lease_id != lease_id
        };
        self.leases.retain(|(_, c), e| {
            let keep = !replaced(c, e);
            if !keep {
                dropped.push(e.lease.lease_id.clone());
            }
            keep
        });
        self.expired.retain(|(_, c), e| !replaced(c, e));
        let key = (runner_id.to_string(), cause.to_string());
        let since_ms = self
            .leases
            .get(&key)
            .filter(|e| e.lease.lease_id == lease_id)
            .map_or_else(|| (self.now)(), |e| e.since_ms);
        self.leases.insert(
            key,
            Entry {
                lease: TurnLease {
                    lease_id: lease_id.to_string(),
                    token: token.to_string(),
                    agent_id: agent_id.to_string(),
                },
                expires_at_ms,
                since_ms,
                bg_round,
            },
        );
        dropped
    }

    /// 그 러너·그 에이전트·그 부름의 살아 있는 임대가 정리 회차 임대인가(R2b). 임대가 없으면 거짓 — 그때는 각 도구가
    /// `no_lease` 로 거절한다.
    pub fn bg_round_for(&self, runner_id: &str, agent_id: &str, cause: Option<&str>) -> bool {
        let Some(c) = cause.filter(|c| !c.is_empty()) else {
            return false;
        };
        self.leases
            .get(&(runner_id.to_string(), c.to_string()))
            .is_some_and(|e| {
                e.bg_round && e.lease.agent_id == agent_id && e.expires_at_ms > (self.now)()
            })
    }

    /// 그 부름의 살아 있는 임대를 처음 받은 때(유닉스 ms).
    pub fn since_for(&self, runner_id: &str, agent_id: &str, cause: Option<&str>) -> Option<u64> {
        let key = (runner_id.to_string(), cause?.to_string());
        self.leases
            .get(&key)
            .filter(|e| e.lease.agent_id == agent_id && e.expires_at_ms > (self.now)())
            .map(|e| e.since_ms)
    }

    /// TS `lookup` — 그 러너·그 부름의 살아 있는 임대. 만료됐으면 없다.
    pub fn lookup(&self, runner_id: &str, cause: &str) -> Option<TurnLease> {
        let e = self
            .leases
            .get(&(runner_id.to_string(), cause.to_string()))?;
        (e.expires_at_ms > (self.now)()).then(|| e.lease.clone())
    }

    /// 턴 도구가 쓰는 판정 — 임대가 있고 **그 에이전트의 것**일 때만(TS `lease.agentId !== agentId` 거절).
    pub fn lookup_for(
        &self,
        runner_id: &str,
        agent_id: &str,
        cause: Option<&str>,
    ) -> Option<TurnLease> {
        let l = self.lookup(runner_id, cause.filter(|c| !c.is_empty())?)?;
        (l.agent_id == agent_id).then_some(l)
    }

    /// 그 러너·그 에이전트·그 부름의 임대가 **만료됐나** — 만료 시각은 늘리기 답을 받는 이 장부만 안다. 러너가 재시도 전에 묻는다.
    /// 끝 통지로 빠졌거나 받은 적이 없으면 거짓이다(만료라고 단정하지 않는다).
    pub fn is_expired(&self, runner_id: &str, agent_id: &str, cause: &str) -> bool {
        let k = (runner_id.to_string(), cause.to_string());
        self.leases
            .get(&k)
            .or_else(|| self.expired.get(&k))
            .is_some_and(|e| e.lease.agent_id == agent_id && e.expires_at_ms <= (self.now)())
    }

    /// `secret.leaseEnded`(TS `leaseEnded`) — 장부에서 빼고 서버에 끝내기를 보내라고 돌려준다.
    pub fn ended(&mut self, runner_id: &str, cause: &str) -> Option<LeaseCall> {
        self.ended_marked(runner_id, cause, None, false)
    }

    /// [`TurnLeases::ended`] 에 러너가 실은 「작업 폴더가 달라졌는가」(N2)를 끝내기 본문에 옮긴 것. `None` 이면 칸을 싣지 않는다
    /// (옛 러너·모름 — 본문은 지금 그대로다). 오퍼레이터는 값을 지어내지 않고 옮기기만 한다.
    pub fn ended_marked(
        &mut self,
        runner_id: &str,
        cause: &str,
        workdir_changed: Option<bool>,
        handed_back: bool,
    ) -> Option<LeaseCall> {
        self.expired
            .remove(&(runner_id.to_string(), cause.to_string()));
        let e = self
            .leases
            .remove(&(runner_id.to_string(), cause.to_string()))?;
        let mut c = call(&e.lease, "end");
        if workdir_changed.is_some() || handed_back {
            let mut body = serde_json::json!({ "token": e.lease.token });
            if let Some(changed) = workdir_changed {
                body["workdirChanged"] = changed.into();
            }
            if handed_back {
                body["handedBack"] = true.into();
            }
            c.body = body.to_string();
        }
        Some(c)
    }

    /// `secret.leaseHeartbeat`(TS `leaseHeartbeat`) — 그 러너의 임대면 늘리기 요청을 돌려준다.
    ///
    /// 만료된 임대도 묻는다(V10c): 기기가 임대 수명보다 오래 잠들었다 깨면 장부에서는 만료지만 러너의 턴은 이어서 돈다. 서버는
    /// 만료된 임대를 늘리지 않고, 다른 기기가 넘겨받았으면 `lease_superseded` 로 답한다 — 그 답이 있어야 옛 턴이 접힌다.
    pub fn heartbeat(&self, runner_id: &str, cause: &str) -> Option<LeaseCall> {
        let k = (runner_id.to_string(), cause.to_string());
        self.leases
            .get(&k)
            .or_else(|| self.expired.get(&k))
            .map(|e| call(&e.lease, "renew"))
    }

    /// 늘리기 응답 반영 — 그 사이 끝 통지가 와서 빠졌거나 다른 임대로 바뀌었으면 고치지 않는다(TS 의 같은 객체 확인).
    pub fn renewed(&mut self, runner_id: &str, cause: &str, lease_id: &str, expires_at: &str) {
        let Some(ms) = parse_iso_ms(expires_at) else {
            return;
        };
        if let Some(e) = self
            .leases
            .get_mut(&(runner_id.to_string(), cause.to_string()))
            && e.lease.lease_id == lease_id
        {
            e.expires_at_ms = ms;
        }
    }

    /// TS `sweepExpired` — 만료돼 장부에서 뺀 임대들의 id(비밀 마운트 폴더를 지우는 데 쓴다).
    pub fn sweep_expired(&mut self) -> Vec<String> {
        let now = (self.now)();
        let mut gone = Vec::new();
        let dead: Vec<(String, String)> = self
            .leases
            .iter()
            .filter(|(_, e)| e.expires_at_ms <= now)
            .map(|(k, _)| k.clone())
            .collect();
        for k in dead {
            if let Some(e) = self.leases.remove(&k) {
                gone.push(e.lease.lease_id.clone());
                self.expired.insert(k, e);
            }
        }
        self.expired
            .retain(|_, e| e.expires_at_ms.saturating_add(EXPIRED_KEEP_MS) > now);
        gone
    }

    pub fn len(&self) -> usize {
        self.leases.len()
    }

    pub fn is_empty(&self) -> bool {
        self.leases.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    const T0: &str = "2026-11-11T02:00:00.000Z";
    const T0_MS: u64 = 1_794_362_400_000;

    fn at(clock: &Arc<AtomicU64>) -> TurnLeases {
        let c = Arc::clone(clock);
        TurnLeases::new(move || c.load(Ordering::SeqCst))
    }

    /// 만료를 묻는 답 — 훑기 전·후 모두 만료이고, 살아 있음·모름·남의 것·끝난 것은 만료가 아니다. 새 임대를 받으면 풀린다.
    #[test]
    fn is_expired_only_for_that_runners_expired_lease() {
        let clock = Arc::new(AtomicU64::new(T0_MS - 1));
        let mut l = at(&clock);
        l.note("r1", "a1", "c1", "L1", "T1", T0);
        assert!(!l.is_expired("r1", "a1", "c1"), "아직 살아 있다");
        clock.store(T0_MS, Ordering::SeqCst);
        assert!(l.is_expired("r1", "a1", "c1"), "훑기 전");
        l.sweep_expired();
        assert!(l.is_expired("r1", "a1", "c1"), "훑은 뒤");
        assert!(!l.is_expired("r2", "a1", "c1"));
        assert!(!l.is_expired("r1", "a2", "c1"));
        assert!(!l.is_expired("r1", "a1", "c2"));
        l.note("r1", "a1", "c1", "L2", "T2", "2026-11-11T03:00:00.000Z");
        assert!(!l.is_expired("r1", "a1", "c1"), "새 임대");
        l.ended("r1", "c1");
        assert!(!l.is_expired("r1", "a1", "c1"), "끝난 것은 만료가 아니다");
    }

    #[test]
    fn parses_iso_like_date_parse() {
        assert_eq!(parse_iso_ms(T0), Some(T0_MS));
        assert_eq!(parse_iso_ms("2026-11-11T02:00:00Z"), Some(T0_MS));
        assert_eq!(
            parse_iso_ms("2026-11-11T11:00:00.5+09:00"),
            Some(T0_MS + 500)
        );
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(
            parse_iso_ms("2024-02-29T00:00:00.000Z"),
            Some(1_709_164_800_000)
        );
        for bad in [
            "",
            "soon",
            "2026-11-11",
            "2026-13-01T00:00:00Z",
            "2026-11-11T02:00:00",
            "2026-11-11T02:00:00.Z",
        ] {
            assert_eq!(parse_iso_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn lease_is_scoped_to_runner_cause_agent_and_expiry() {
        let clock = Arc::new(AtomicU64::new(T0_MS - 60_000));
        let mut l = at(&clock);
        l.note("r1", "a1", "c1", "L1", "tok", T0);
        assert_eq!(l.lookup("r1", "c1").map(|x| x.lease_id), Some("L1".into()));
        assert!(l.lookup("r2", "c1").is_none(), "다른 러너는 못 쓴다");
        assert!(
            l.lookup_for("r1", "a2", Some("c1")).is_none(),
            "다른 에이전트는 못 쓴다"
        );
        assert!(l.lookup_for("r1", "a1", None).is_none());
        assert!(l.lookup_for("r1", "a1", Some("")).is_none());
        assert!(l.lookup_for("r1", "a1", Some("c1")).is_some());
        clock.store(T0_MS, Ordering::SeqCst);
        assert!(l.lookup("r1", "c1").is_none(), "만료 시각에 닫힌다");
        assert_eq!(l.sweep_expired().len(), 1);
        assert!(l.is_empty());
    }

    #[test]
    fn end_body_carries_the_work_folder_mark_only_when_the_runner_sent_one() {
        let clock = Arc::new(AtomicU64::new(0));
        let mut l = at(&clock);
        for (cause, mark, back, body) in [
            (
                "c1",
                Some(true),
                false,
                r#"{"token":"tok","workdirChanged":true}"#,
            ),
            (
                "c2",
                Some(false),
                false,
                r#"{"token":"tok","workdirChanged":false}"#,
            ),
            ("c3", None, false, r#"{"token":"tok"}"#),
            ("c4", None, true, r#"{"token":"tok","handedBack":true}"#),
        ] {
            l.note("r1", "a1", cause, "L1", "tok", T0);
            let end = l.ended_marked("r1", cause, mark, back).expect("끝내기");
            assert_eq!(end.body, body);
            assert_eq!(end.path, "/agent/turn-leases/L1/end");
            assert!(!format!("{end:?}").contains("tok\""), "본문은 찍지 않는다");
        }
        assert!(
            l.ended_marked("r1", "c1", Some(true), false).is_none(),
            "두 번 끝내지 않는다"
        );
    }

    #[test]
    fn bad_expiry_is_dropped_and_old_lease_of_same_call_is_replaced() {
        let clock = Arc::new(AtomicU64::new(0));
        let mut l = at(&clock);
        assert!(l.note("r1", "a1", "c1", "L1", "tok", "later").is_empty());
        assert!(l.is_empty());
        l.note("r1", "a1", "c1", "L1", "tok", T0);
        assert_eq!(
            l.note("r2", "a1", "c1", "L2", "tok2", T0),
            vec!["L1".to_string()],
            "뺀 임대 id 를 돌려준다"
        );
        assert!(l.lookup("r1", "c1").is_none(), "앞 러너의 옛 임대는 빠진다");
        assert_eq!(l.lookup("r2", "c1").map(|x| x.lease_id), Some("L2".into()));
        // 다른 에이전트의 같은 cause 는 건드리지 않는다.
        l.note("r3", "a9", "c1", "L9", "tok9", T0);
        assert_eq!(l.len(), 2);
    }

    #[test]
    fn end_and_renew_calls_carry_token_in_body_only() {
        let clock = Arc::new(AtomicU64::new(0));
        let mut l = at(&clock);
        l.note("r1", "a1", "c1", "L/1", "secret-tok", T0);
        let hb = l.heartbeat("r1", "c1").expect("살아 있으면 늘린다");
        assert_eq!(hb.path, "/agent/turn-leases/L%2F1/renew");
        assert_eq!(hb.body, r#"{"token":"secret-tok"}"#);
        assert!(!format!("{hb:?}").contains("secret-tok"));
        assert!(!format!("{:?}", l.lookup("r1", "c1").unwrap()).contains("secret-tok"));
        l.renewed("r1", "c1", "L/1", "2026-11-11T03:00:00Z");
        clock.store(T0_MS + 1, Ordering::SeqCst);
        assert!(l.lookup("r1", "c1").is_some(), "늘린 만큼 산다");
        l.renewed("r1", "c1", "OTHER", "2099-01-01T00:00:00Z");
        let end = l.ended("r1", "c1").expect("끝내기");
        assert_eq!(end.path, "/agent/turn-leases/L%2F1/end");
        assert_eq!(
            end.body, r#"{"token":"secret-tok"}"#,
            "칸이 없으면 본문은 그대로"
        );
        assert!(l.lookup("r1", "c1").is_none());
        assert!(l.ended("r1", "c1").is_none(), "두 번 끝내지 않는다");
        l.renewed("r1", "c1", "L/1", "2099-01-01T00:00:00Z");
        assert!(l.is_empty(), "끝난 뒤 늘리기 응답이 와도 되살리지 않는다");
        assert!(l.heartbeat("r1", "c1").is_none());
    }

    /// V10c — 만료된 임대는 도구 판정에서는 없지만, 러너가 아직 박동하면 서버에 물을 수 있다. 끝 통지·새 임대·보관 시한이 지운다.
    #[test]
    fn expired_lease_can_still_ask_whether_it_was_superseded() {
        let clock = Arc::new(AtomicU64::new(0));
        let mut l = at(&clock);
        l.note("r1", "a1", "c1", "L1", "t1", T0);
        clock.store(T0_MS + 1, Ordering::SeqCst);
        assert!(l.lookup("r1", "c1").is_none());
        assert_eq!(l.heartbeat("r1", "c1").unwrap().lease_id, "L1", "쓸기 앞");
        assert_eq!(l.sweep_expired(), vec!["L1".to_string()]);
        assert!(l.is_empty() && l.lookup_for("r1", "a1", Some("c1")).is_none());
        assert_eq!(l.heartbeat("r1", "c1").unwrap().lease_id, "L1", "쓸기 뒤");
        assert!(l.heartbeat("r2", "c1").is_none(), "남의 러너는 못 묻는다");
        assert!(l.ended("r1", "c1").is_none());
        assert!(l.heartbeat("r1", "c1").is_none(), "끝 통지가 지운다");

        clock.store(0, Ordering::SeqCst);
        l.note("r1", "a1", "c1", "L1", "t1", T0);
        clock.store(T0_MS + 1, Ordering::SeqCst);
        l.sweep_expired();
        l.note("r2", "a1", "c1", "L2", "t2", "2026-11-11T09:00:00.000Z");
        assert!(l.heartbeat("r1", "c1").is_none(), "새 임대가 지운다");
        clock.store(T0_MS + 8 * 3600 * 1000, Ordering::SeqCst);
        l.sweep_expired();
        assert!(l.heartbeat("r2", "c1").is_some());
        clock.store(T0_MS + 8 * 3600 * 1000 + EXPIRED_KEEP_MS, Ordering::SeqCst);
        l.sweep_expired();
        assert!(l.heartbeat("r2", "c1").is_none(), "보관 시한이 지운다");
    }
}
