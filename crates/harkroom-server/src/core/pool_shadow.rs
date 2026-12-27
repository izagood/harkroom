//! 기기가 「끝까지 읽었다」고 한 풀 목록에서 **지금 없음이 될** 풀 줄을 세기만 한다(그림자 — 아무것도 바꾸지 않는다).
//!
//! 풀 보고 일꾼([`super::operator_pools`])은 올라온 풀의 있음 줄(`credential_presence`)을 세우기만 하고, 보고에서 빠진 풀의 줄은
//! 그대로 둔다. 빠진 풀을 「이 기기에 지금 없음」으로 보려면 정말 없는 것과 읽지 못한 것을 갈라야 한다. 오퍼레이터는 목록을 끝까지
//! 읽은 하네스를 `accountPoolsComplete` 에 싣는다. 여기서는 그 칸으로 갈라 수만 적는다.
//!
//! - **쓰지 않는다.** 읽기 한 번([`PRESENT_SQL`])과 로그 한 줄뿐이다.
//! - 「지금 없음이 될 것」은 그 하네스가 끝까지 읽혔고 목록에 이름이 없을 때만이다. 빈 목록도 끝까지 읽었으면 전부 없음이다.
//! - 다음은 **모름**이다: 옛 오퍼레이터(칸 없음), 끝까지 읽지 못한 하네스, 서버가 이름을 하나라도 거른 목록(모양이 틀림·상한 넘음),
//!   그 기기가 턴에 풀을 돌리지 못하는 하네스.
//! - 풀 보고 일꾼은 [`REREPORT_MIN_GAP`] 안의 다시 올림을 버린다. 여기서는 버리지 않고 마지막 것을 들고 있다가 간격이 지나면 본다 —
//!   버리면 방금 빠진 풀을 다음 hello 까지 못 본다.
//! - 로그에는 기기 id 와 수만 적는다. 풀 이름은 적지 않는다. 앞에 적은 수와 같으면 다시 적지 않는다.
use super::agent_exec_credential::POOL_ANSWER_HARNESSES;
use super::exec_credential::pool_name_ok;
use super::operator_hub::OperatorHub;
use super::operator_pools::{
    MAX_POOL_HARNESSES, MAX_REPORTED_POOLS, REREPORT_MIN_GAP, is_pool_report, remember_caps,
    reported_pool_harnesses, turn_pool_harnesses,
};
use serde_json::{Map, Value};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use tokio::sync::broadcast;
use tokio::time::Instant;

/// 이 일꾼이 읽는 표 — 풀 보고 일꾼이 이미 쓰는 것이다(새 GRANT 없음).
pub const SHADOW_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_credential", "SELECT"),
    ("credential_presence", "SELECT"),
];

/// 기기별로 들고 있는 표의 상한 — 넘으면 비운다(기록이 줄 뿐이다).
const MAX_TRACKED: usize = 4096;

/// 그 기기에 지금 「있음」인 풀 줄의 (하네스, 풀 이름). `$1` = 오퍼레이터.
pub const PRESENT_SQL: &str = "select c.pool_harness, c.pool_name from credential_presence p \
       join exec_credential c on c.id = p.credential_id and c.kind = 'pool' \
      where p.operator_id = $1::uuid and c.pool_harness is not null and c.pool_name is not null \
      limit 1024";

/// 보고 하나에서 끝까지 읽힌 것만 — 하네스 → 그 기기에 있는 풀 이름. 여기 없는 하네스는 모름이다.
pub type Known = HashMap<&'static str, HashSet<String>>;

/// 견준 수. 이름은 싣지 않는다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    /// 보고에도 있는 줄.
    pub present: usize,
    /// 끝까지 읽은 목록에 없는 줄 — 「지금 없음」이 될 것.
    pub would_be_absent: usize,
    /// 목록을 믿을 수 없어 그대로 둘 줄.
    pub kept_unknown: usize,
}

/// 보고 → 끝까지 읽힌 하네스의 이름들(순수). `harnesses` = 그 기기가 턴에 풀을 돌리는 하네스.
pub fn known_pools(frame: &Map<String, Value>, harnesses: &[&str]) -> Known {
    let mut out = Known::new();
    let Some(complete) = frame.get("accountPoolsComplete").and_then(Value::as_array) else {
        return out;
    };
    let lists = frame.get("accountPools").and_then(Value::as_object);
    for h in POOL_ANSWER_HARNESSES.iter().copied() {
        let read_to_end = complete
            .iter()
            .take(MAX_POOL_HARNESSES)
            .any(|v| v.as_str() == Some(h));
        if !harnesses.contains(&h) || !read_to_end {
            continue;
        }
        let Some(list) = lists.and_then(|l| l.get(h)).and_then(Value::as_array) else {
            continue;
        };
        if list.len() > MAX_REPORTED_POOLS {
            continue;
        }
        // 이름 하나라도 걸러지면 그 하네스는 모름이다 — 거른 이름이 곧 있음 줄의 그 풀일 수 있다.
        let names: Option<HashSet<String>> = list
            .iter()
            .map(|v| v.as_str().filter(|n| pool_name_ok(n)).map(str::to_owned))
            .collect();
        if let Some(names) = names {
            out.insert(h, names);
        }
    }
    out
}

/// 있음 줄들을 보고와 견준다(순수).
pub fn tally(rows: &[(String, String)], known: &Known) -> Tally {
    let mut t = Tally::default();
    for (harness, name) in rows {
        match known.get(harness.as_str()) {
            None => t.kept_unknown += 1,
            Some(names) if names.contains(name) => t.present += 1,
            Some(_) => t.would_be_absent += 1,
        }
    }
    t
}

/// 그 기기의 있음 줄을 읽어 견준다. 쓰지 않는다.
pub async fn compare(
    pool: &PgPool,
    operator_id: &str,
    known: &Known,
) -> Result<Tally, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(PRESENT_SQL)
        .bind(operator_id)
        .fetch_all(pool)
        .await?;
    Ok(tally(&rows, known))
}

/// 기기마다 볼 차례인 마지막 보고 — 앞에 본 때에서 간격이 지나야 본다.
#[derive(Default)]
struct Waiting {
    pending: HashMap<String, (Instant, Known)>,
    last_run: HashMap<String, Instant>,
}

impl Waiting {
    /// 새 보고가 앞 것을 대신한다. hello 도 같은 간격을 지킨다 — 마지막 것은 남으므로 잃지 않는다.
    fn put(&mut self, operator_id: &str, known: Known, now: Instant) {
        if self.last_run.len() >= MAX_TRACKED {
            self.last_run
                .retain(|_, t| now.saturating_duration_since(*t) < REREPORT_MIN_GAP);
        }
        if self.pending.len() >= MAX_TRACKED && !self.pending.contains_key(operator_id) {
            return;
        }
        let due = self
            .last_run
            .get(operator_id)
            .map_or(now, |t| (*t + REREPORT_MIN_GAP).max(now));
        self.pending.insert(operator_id.to_owned(), (due, known));
    }

    fn next_due(&self) -> Option<Instant> {
        self.pending.values().map(|(due, _)| *due).min()
    }

    /// 볼 때가 된 것 하나를 꺼낸다.
    fn take_due(&mut self, now: Instant) -> Option<(String, Known)> {
        let id = self
            .pending
            .iter()
            .filter(|(_, (due, _))| *due <= now)
            .min_by_key(|(_, (due, _))| *due)
            .map(|(id, _)| id.clone())?;
        let (_, known) = self.pending.remove(&id)?;
        self.last_run.insert(id.clone(), now);
        Some((id, known))
    }
}

/// 적을지 — 앞에 적은 수와 다를 때만. 처음이고 갈릴 것이 없으면(모두 있음) 적지 않는다.
fn worth_logging(logged: &mut HashMap<String, Tally>, operator_id: &str, t: Tally) -> bool {
    let quiet = t.would_be_absent == 0 && t.kept_unknown == 0;
    let same = match logged.get(operator_id) {
        Some(prev) => *prev == t,
        None => quiet,
    };
    if same {
        return false;
    }
    if logged.len() >= MAX_TRACKED && !logged.contains_key(operator_id) {
        logged.clear();
    }
    logged.insert(operator_id.to_owned(), t);
    true
}

/// 일꾼을 띄운다. 읽기 권한이 없으면 이 기록만 끈다.
pub fn spawn(db: PgPool, hub: OperatorHub) {
    let mut frames = hub.subscribe_frames();
    tokio::spawn(async move {
        match crate::write::missing_in(&db, SHADOW_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {}
            Ok(m) => {
                eprintln!("pool shadow: off (missing {})", m.join(", "));
                return;
            }
            Err(_) => {
                eprintln!("pool shadow: off (privilege check failed)");
                return;
            }
        }
        let mut caps: HashMap<String, Vec<&'static str>> = HashMap::new();
        let mut waiting = Waiting::default();
        let mut logged: HashMap<String, Tally> = HashMap::new();
        loop {
            let due = waiting.next_due();
            tokio::select! {
                got = frames.recv() => {
                    let (operator_id, frame) = match got {
                        Ok(f) => f,
                        // 놓친 프레임에 새 hello 가 있었을 수 있다 — 들고 있던 것을 버리고 다음 보고부터 다시 본다.
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            caps.clear();
                            waiting.pending.clear();
                            continue;
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    };
                    if !is_pool_report(&frame) || !super::msg_read::is_uuid(&operator_id) {
                        continue;
                    }
                    if frame.get("type").and_then(Value::as_str) == Some("hello") {
                        remember_caps(&mut caps, &operator_id, reported_pool_harnesses(&frame));
                    }
                    let harnesses = turn_pool_harnesses(caps.get(&operator_id).map(Vec::as_slice));
                    waiting.put(&operator_id, known_pools(&frame, &harnesses), Instant::now());
                }
                () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                    let Some((operator_id, known)) = waiting.take_due(Instant::now()) else {
                        continue;
                    };
                    match compare(&db, &operator_id, &known).await {
                        Ok(t) => {
                            if worth_logging(&mut logged, &operator_id, t) {
                                eprintln!(
                                    "pool shadow: operator={operator_id} present={} would_be_absent={} kept_unknown={}",
                                    t.present, t.would_be_absent, t.kept_unknown
                                );
                            }
                        }
                        Err(e) => eprintln!("pool shadow: skipped ({})", crate::db_trace::kind(&e)),
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    const BOTH: &[&str] = &["claude-code", "codex"];

    fn frame(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn rows(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(h, n)| ((*h).to_owned(), (*n).to_owned()))
            .collect()
    }

    fn t(present: usize, would_be_absent: usize, kept_unknown: usize) -> Tally {
        Tally {
            present,
            would_be_absent,
            kept_unknown,
        }
    }

    #[test]
    fn only_a_list_read_to_the_end_can_say_absent() {
        let have = rows(&[("claude-code", "a"), ("claude-code", "b"), ("codex", "c")]);
        let f = frame(json!({"type": "account.pools",
            "accountPools": {"claude-code": ["a"], "codex": []},
            "accountPoolsComplete": ["claude-code"]}));
        assert_eq!(tally(&have, &known_pools(&f, BOTH)), t(1, 1, 1));
        // 칸이 없거나 모양이 틀린 옛·깨진 보고는 전부 모름이다.
        for complete in [
            Value::Null,
            json!("claude-code"),
            json!({"codex": true}),
            json!([]),
        ] {
            let f = frame(
                json!({"type": "hello", "accountPools": {"claude-code": ["a"]},
                "accountPoolsComplete": complete}),
            );
            assert_eq!(
                tally(&have, &known_pools(&f, BOTH)),
                t(0, 0, 3),
                "{complete}"
            );
        }
    }

    #[test]
    fn an_empty_list_read_to_the_end_makes_every_row_absent() {
        let have = rows(&[("claude-code", "a"), ("claude-code", "b")]);
        let f = frame(json!({"type": "hello", "accountPools": {"claude-code": []},
            "accountPoolsComplete": ["claude-code"]}));
        assert_eq!(tally(&have, &known_pools(&f, BOTH)), t(0, 2, 0));
        // 끝까지 읽었다고 하면서 목록이 없으면 모름이다.
        for pools in [json!({}), Value::Null, json!({"claude-code": "a"})] {
            let f = frame(json!({"type": "hello", "accountPools": pools,
                "accountPoolsComplete": ["claude-code"]}));
            assert_eq!(tally(&have, &known_pools(&f, BOTH)), t(0, 0, 2));
        }
    }

    #[test]
    fn a_filtered_or_overlong_list_is_unknown() {
        let have = rows(&[("claude-code", "gone")]);
        let many: Vec<String> = (0..=MAX_REPORTED_POOLS).map(|i| format!("p{i}")).collect();
        for list in [json!(["a", "Not Ok"]), json!(["a", 7]), json!(many)] {
            let f = frame(
                json!({"type": "hello", "accountPools": {"claude-code": list},
                "accountPoolsComplete": ["claude-code"]}),
            );
            assert_eq!(tally(&have, &known_pools(&f, BOTH)), t(0, 0, 1));
        }
        let full = &many[..MAX_REPORTED_POOLS];
        let f = frame(
            json!({"type": "hello", "accountPools": {"claude-code": full},
            "accountPoolsComplete": ["claude-code"]}),
        );
        assert_eq!(tally(&have, &known_pools(&f, BOTH)), t(0, 1, 0));
    }

    #[test]
    fn a_harness_the_device_cannot_run_is_unknown() {
        let f = frame(json!({"type": "hello", "accountPools": {"codex": []},
            "accountPoolsComplete": ["codex", "made-up"]}));
        let have = rows(&[("codex", "c")]);
        assert_eq!(tally(&have, &known_pools(&f, &["claude-code"])), t(0, 0, 1));
        assert_eq!(known_pools(&f, BOTH).len(), 1);
    }

    #[test]
    fn a_report_inside_the_gap_waits_and_the_last_one_wins() {
        let known = |n: &str| Known::from([("codex", HashSet::from([n.to_owned()]))]);
        let mut w = Waiting::default();
        let t0 = Instant::now();
        w.put("op", known("one"), t0);
        assert_eq!(w.take_due(t0), Some(("op".to_owned(), known("one"))));
        w.put("op", known("two"), t0 + Duration::from_secs(1));
        w.put("op", known("three"), t0 + Duration::from_secs(2));
        w.put("other", known("x"), t0 + Duration::from_secs(2));
        assert_eq!(
            w.take_due(t0 + Duration::from_secs(3)),
            Some(("other".to_owned(), known("x")))
        );
        assert_eq!(w.take_due(t0 + Duration::from_secs(9)), None);
        assert_eq!(w.next_due(), Some(t0 + REREPORT_MIN_GAP));
        assert_eq!(
            w.take_due(t0 + REREPORT_MIN_GAP),
            Some(("op".to_owned(), known("three")))
        );
        assert_eq!(w.next_due(), None);
    }

    #[test]
    fn the_same_numbers_are_logged_once() {
        let mut logged = HashMap::new();
        assert!(!worth_logging(&mut logged, "op", t(2, 0, 0)));
        assert!(worth_logging(&mut logged, "op", t(1, 1, 0)));
        assert!(!worth_logging(&mut logged, "op", t(1, 1, 0)));
        // 되돌아온 것도 한 번 적는다.
        assert!(worth_logging(&mut logged, "op", t(2, 0, 0)));
        assert!(!worth_logging(&mut logged, "op", t(2, 0, 0)));
    }
}
