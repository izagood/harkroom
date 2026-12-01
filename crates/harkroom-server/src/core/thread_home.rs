//! 스레드 집 규칙과 오퍼레이터 최소 판 — **그림자**(판정만 적고 막지 않는다).
//!
//! 에이전트 하나를 기기 여러 대에서 돌릴 때 정할 것 둘을 스레드 임대(`POST /agent/thread-claims`)를 잡는 자리에서 잰다.
//!
//! - **스레드 집**: 그 스레드의 마지막 턴 임대가 돈 기기(`secret_turn_lease.operator_id`)가 집이다. 집이 붙어 있고
//!   (마지막으로 본 때가 [`HOME_AWAY_SECS`] 안) 허용 표(`agent_operator_allow`)에 있으면 다른 기기의 잡기는 「막았을 것」
//!   (`would_block`)이고, 집이 떠났거나 허용에서 빠졌으면 「넘겨받음」(`takeover`)이다. 같은 기기·집 없는 스레드는 적지 않는다.
//! - **최소 판**: [`MIN_VERSION_ENV`] 값보다 낮은 판(또는 판을 모르는) 오퍼레이터의 잡기를 적는다.
//! - 판정은 잡기가 **끝난 뒤** 요청 밖에서 돈다 — 잡기 응답은 그대로이고, 판정이 실패해도 로그 한 줄뿐이다.
//!   같은 (에이전트, 스레드)·같은 오퍼레이터는 [`NOTE_EVERY`] 에 한 번만 본다(하트비트마다 읽지 않는다).
//! - 읽기만 한다([`THREAD_HOME_PRIVILEGES`]). 권한이 모자라면 `main.rs` 가 켜지 않는다.
//! - 스위치 [`SWITCH_ENV`]: 없으면 꺼짐 · `shadow` 는 적는다 · `on` 은 아직 막지 않고 `shadow` 로 읽는다.
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const SWITCH_ENV: &str = "HARKROOM_THREAD_HOME";
pub const MIN_VERSION_ENV: &str = "HARKROOM_MIN_OPERATOR_VERSION";
/// 집 기기를 이만큼 못 봤으면 떠난 것으로 본다.
pub const HOME_AWAY_SECS: i32 = 60;
/// 같은 열쇠를 다시 보기까지의 간격.
pub const NOTE_EVERY: Duration = Duration::from_secs(60);
const NOTED_MAX: usize = 4096;

/// 측정 종류 — 스레드 집 판정(`detail.verdict`: `would_block` | `takeover`).
pub const KIND_THREAD_HOME: &str = "thread.home_shadow";
/// 측정 종류 — 최소 판 아래 오퍼레이터의 잡기(`detail.reason`: `below` | `unknown`).
pub const KIND_OPERATOR_OUTDATED: &str = "operator.outdated_shadow";

/// 이 판정이 읽는 것 — 쓰기는 없다(측정 줄은 `measure` 가 자기 권한으로 쓴다).
pub const THREAD_HOME_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease", "SELECT"),
    ("operator", "SELECT"),
    ("agent_operator_allow", "SELECT"),
];

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 켠다(프로세스에 한 번).
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 스위치 글자 → 스레드 집 판정을 적는가(순수).
pub fn parse_switch(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("shadow" | "on")
    )
}

pub fn switch_from_env() -> bool {
    parse_switch(crate::env_once::get(&crate::env_once::THREAD_HOME))
}

/// `0.5.188`·`v0.5.188-rc1` → `[0, 5, 188]`. 세 칸이 아니거나 숫자가 아니면 `None`.
pub fn parse_version(raw: &str) -> Option<[u64; 3]> {
    let core = raw.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let mut out = [0u64; 3];
    for slot in &mut out {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = p.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// 최소 판 — 값이 없거나 못 읽으면 `None`(판정 꺼짐).
pub fn min_version_from_env() -> Option<[u64; 3]> {
    crate::env_once::get(&crate::env_once::MIN_OPERATOR_VERSION).and_then(parse_version)
}

/// 최소 판 판정(순수). `Some("below")` = 낮다, `Some("unknown")` = 판이 없거나 못 읽는다, `None` = 괜찮다.
pub fn outdated(version: Option<&str>, min: [u64; 3]) -> Option<&'static str> {
    match version.and_then(parse_version) {
        None => Some("unknown"),
        Some(v) if v < min => Some("below"),
        Some(_) => None,
    }
}

/// 스레드 집 판정.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Home {
    /// 그 스레드에 돈 턴이 없다.
    None,
    /// 묻는 기기가 집이다.
    Same,
    /// 집이 붙어 있고 허용돼 있다 — 켜면 409 `thread_home` 이 될 잡기다.
    WouldBlock,
    /// 집이 떠났다(`home_away`) 또는 허용에서 빠졌다(`home_not_allowed`) — 넘겨받는다.
    Takeover(&'static str),
}

/// 판정(순수). `home` 은 (집 기기, 붙어 있나, 허용돼 있나).
pub fn home_verdict(operator: &str, home: Option<(&str, bool, bool)>) -> Home {
    match home {
        None => Home::None,
        Some((id, _, _)) if id == operator => Home::Same,
        Some((_, _, false)) => Home::Takeover("home_not_allowed"),
        Some((_, false, true)) => Home::Takeover("home_away"),
        Some((_, true, true)) => Home::WouldBlock,
    }
}

/// 묻는 오퍼레이터의 판과, 그 스레드의 마지막 턴 임대 기기(집)·그 기기가 붙어 있는지·허용돼 있는지. 오퍼레이터가 없으면 0줄.
pub const JUDGE_SQL: &str = "select o.version, h.home, h.live, h.allowed \
       from operator o \
       left join lateral ( \
         select l.operator_id::text as home, \
                (ho.revoked_at is null and ho.last_seen_at is not null \
                 and ho.last_seen_at > now() - make_interval(secs => $5::int)) as live, \
                exists (select 1 from agent_operator_allow al \
                         where al.agent_id = l.agent_id and al.operator_id = l.operator_id) as allowed \
           from secret_turn_lease l join operator ho on ho.id = l.operator_id \
          where l.agent_id = $1::uuid and l.channel_id = $2::uuid and l.thread_root_id = $3::uuid \
          order by l.created_at desc limit 1 \
       ) h on true \
      where o.id = $4::uuid";

/// 한 번의 판정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub version: Option<String>,
    pub home_operator: Option<String>,
    pub home: Home,
}

/// 읽고 판정한다 — 쓰지 않는다.
pub async fn judge(
    pool: &PgPool,
    agent: &str,
    channel: &str,
    root: &str,
    operator: &str,
) -> sqlx::Result<Option<Judged>> {
    type Row = (Option<String>, Option<String>, Option<bool>, Option<bool>);
    let row: Option<Row> = sqlx::query_as(JUDGE_SQL)
        .bind(agent)
        .bind(channel)
        .bind(root)
        .bind(operator)
        .bind(HOME_AWAY_SECS)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(version, home_operator, live, allowed)| {
        let home = home_verdict(
            operator,
            home_operator
                .as_deref()
                .map(|h| (h, live.unwrap_or(false), allowed.unwrap_or(false))),
        );
        Judged {
            version,
            home_operator,
            home,
        }
    }))
}

/// (에이전트, 스레드, 오퍼레이터).
type Key = (String, String, String);
static NOTED: Mutex<Option<HashMap<Key, Instant>>> = Mutex::new(None);

fn due(key: Key, now: Instant) -> bool {
    let Ok(mut g) = NOTED.lock() else {
        return false;
    };
    let map = g.get_or_insert_with(HashMap::new);
    if map
        .get(&key)
        .is_some_and(|at| now.duration_since(*at) < NOTE_EVERY)
    {
        return false;
    }
    if map.len() >= NOTED_MAX {
        map.clear();
    }
    map.insert(key, now);
    true
}

/// 판정 → 적을 측정 줄(순수). 스레드 집은 `home_on` 일 때, 최소 판은 `min` 이 있을 때만.
pub fn events(
    j: &Judged,
    (agent, channel, root, operator): (&str, &str, &str, &str),
    home_on: bool,
    min: Option<[u64; 3]>,
) -> Vec<super::measure::Event> {
    let event = |kind, detail| super::measure::Event {
        kind,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(root.to_owned()),
        ref_id: Some(operator.to_owned()),
        value: None,
        detail: Some(detail),
    };
    let mut out = vec![];
    if home_on {
        let verdict = match j.home {
            Home::WouldBlock => Some(("would_block", "home_live")),
            Home::Takeover(why) => Some(("takeover", why)),
            Home::None | Home::Same => None,
        };
        if let Some((verdict, reason)) = verdict {
            out.push(event(
                KIND_THREAD_HOME,
                json!({ "verdict": verdict, "reason": reason, "homeOperatorId": j.home_operator }),
            ));
        }
    }
    if let Some(min) = min
        && let Some(reason) = outdated(j.version.as_deref(), min)
    {
        out.push(event(
            KIND_OPERATOR_OUTDATED,
            json!({
                "reason": reason,
                "version": j.version,
                "min": format!("{}.{}.{}", min[0], min[1], min[2]),
            }),
        ));
    }
    out
}

/// 잡힌 스레드 임대 하나를 본다 — 기다리지 않는다. 꺼져 있거나 오퍼레이터를 거치지 않은 요청이면 아무것도 안 한다.
pub fn note(agent: &str, channel: &str, root: &str, operator: Option<&str>) {
    let (Some(pool), Some(operator)) = (POOL.get(), operator) else {
        return;
    };
    let (home_on, min) = (switch_from_env(), min_version_from_env());
    if !home_on && min.is_none() {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if !due(
        (agent.to_owned(), root.to_owned(), operator.to_owned()),
        Instant::now(),
    ) {
        return;
    }
    let (agent, channel, root, operator) = (
        agent.to_owned(),
        channel.to_owned(),
        root.to_owned(),
        operator.to_owned(),
    );
    rt.spawn(async move {
        match judge(pool, &agent, &channel, &root, &operator).await {
            Ok(Some(j)) => {
                for e in events(&j, (&agent, &channel, &root, &operator), home_on, min) {
                    super::measure::record(e);
                }
            }
            Ok(None) => {}
            Err(err) => eprintln!(
                "front: thread home shadow read failed: {}",
                err.as_database_error().map_or("io", |_| "db")
            ),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_is_off_unless_named() {
        for (raw, want) in [
            (None, false),
            (Some(""), false),
            (Some("off"), false),
            (Some("1"), false),
            (Some(" Shadow "), true),
            (Some("on"), true),
        ] {
            assert_eq!(parse_switch(raw), want, "{raw:?}");
        }
    }

    #[test]
    fn versions_compare_by_number_not_by_text() {
        assert_eq!(parse_version("0.5.188"), Some([0, 5, 188]));
        assert_eq!(parse_version(" v0.5.69-rc1 "), Some([0, 5, 69]));
        assert_eq!(parse_version("1.2.3+build"), Some([1, 2, 3]));
        for bad in [
            "",
            "0.5",
            "0.5.x",
            "0.5.1.2",
            "a.b.c",
            "0..1",
            "0.5.1234567890",
        ] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
        }
        let min = [0, 5, 100];
        assert_eq!(outdated(Some("0.5.99"), min), Some("below"));
        // 글자로 견주면 "0.5.99" > "0.5.100" 이다.
        assert_eq!(outdated(Some("0.5.100"), min), None);
        assert_eq!(outdated(Some("0.6.0"), min), None);
        assert_eq!(outdated(None, min), Some("unknown"));
        assert_eq!(outdated(Some("dev"), min), Some("unknown"));
    }

    #[test]
    fn home_verdict_blocks_only_a_live_allowed_other_device() {
        assert_eq!(home_verdict("b", None), Home::None);
        assert_eq!(home_verdict("a", Some(("a", false, false))), Home::Same);
        assert_eq!(home_verdict("b", Some(("a", true, true))), Home::WouldBlock);
        assert_eq!(
            home_verdict("b", Some(("a", false, true))),
            Home::Takeover("home_away")
        );
        assert_eq!(
            home_verdict("b", Some(("a", true, false))),
            Home::Takeover("home_not_allowed")
        );
    }

    #[test]
    fn events_follow_the_switches() {
        let j = Judged {
            version: Some("0.5.1".into()),
            home_operator: Some("a".into()),
            home: Home::WouldBlock,
        };
        let key = ("agent", "ch", "root", "b");
        assert!(events(&j, key, false, None).is_empty());
        let both = events(&j, key, true, Some([0, 5, 2]));
        assert_eq!(both.len(), 2);
        assert_eq!(both[0].kind, KIND_THREAD_HOME);
        assert_eq!(both[0].detail.as_ref().unwrap()["verdict"], "would_block");
        assert_eq!(both[0].ref_id.as_deref(), Some("b"));
        assert_eq!(both[1].kind, KIND_OPERATOR_OUTDATED);
        assert_eq!(both[1].detail.as_ref().unwrap()["min"], "0.5.2");
        // 같은 기기·새 판이면 적을 것이 없다.
        let same = Judged {
            home: Home::Same,
            ..j
        };
        assert!(events(&same, key, true, Some([0, 5, 1])).is_empty());
    }

    #[test]
    fn judge_sql_only_reads() {
        let low = JUDGE_SQL.to_ascii_lowercase();
        assert!(low.starts_with("select "));
        for w in ["insert ", "update ", "delete "] {
            assert!(!low.contains(w));
        }
        assert!(THREAD_HOME_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
    }

    #[test]
    fn note_without_enable_is_a_no_op() {
        note("a", "c", "r", Some("o"));
        note("a", "c", "r", None);
    }

    #[test]
    fn a_key_is_judged_once_per_interval() {
        let key = || ("th-a".to_owned(), "th-r".to_owned(), "th-o".to_owned());
        let t0 = Instant::now();
        assert!(due(key(), t0));
        assert!(!due(key(), t0 + Duration::from_secs(1)));
        assert!(due(key(), t0 + NOTE_EVERY));
    }
}
