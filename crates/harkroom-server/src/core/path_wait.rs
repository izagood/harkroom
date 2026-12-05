//! F1e-2 그림자 — 스레드 임대를 잡을 때 「경로가 겹쳐 순서를 기다렸을 것」을 **기록만** 한다. 아무것도 막지 않는다.
//!
//! - **판정**([`JUDGE_SQL`] → [`verdict`]): 그 에이전트가 그 스레드에서 맡은 열린 의무(`outcome is null`)마다, 같은 스레드에
//!   **먼저 세워진** 다른 담당의 열린 의무와 경로([`super::delegation_paths`])가 겹치는지 본다. 열린 의무가 **모두** 겹치면
//!   「기다렸을 것」([`Verdict::WouldBlock`]), 일부만 겹치면 [`Verdict::Partial`](지나갔을 것 — 근삿값이 얼마나 거친지 보는 수),
//!   하나도 안 겹치면 적지 않는다. 경로를 안 적은 의무는 겹치지 않는다 — 경로를 적은 위임끼리만의 일이다.
//! - **읽는 곳은 위임 행이다.** 작업 행(`work.paths`)은 커밋 뒤 따로 적히는 사본이라 읽지 않는다.
//! - **윗줄은 세지 않는다**: 그 의무를 넘긴 쪽이 같은 스레드에서 맡고 있는 열린 의무(와 그 의무를 넘긴 쪽의 것 — 위로 끝까지)는
//!   「먼저 선 의무」가 아니다. 넘긴 쪽은 이 의무의 결말을 기다리는 중이라, 그것까지 세면 위와 아래가 서로를 기다린다.
//!   그래서 걸리는 것은 **곁가지끼리**(같은 넘긴 쪽의 다른 조각·다른 줄기의 의무)뿐이다. 윗줄은 위임 행만으로 따라간다
//!   (넘긴 쪽 → 그 계정이 담당인 먼저 선 열린 의무 → 그 넘긴 쪽 …). 작업 행의 부모 칸은 읽지 않는다(아래).
//! - **교착 없음**: 세운 시각(같으면 id) 순서 한 줄이고 윗줄을 빼므로 서로를 기다리는 고리가 생기지 않는다.
//! - **근삿값이다**: 임대는 (에이전트, 스레드) 단위라 그 턴이 어느 의무로 떴는지 가르지 못한다. 잡기와 하트비트도 같은 답
//!   (`Held`)이라 가르지 못한다 — 그래서 (에이전트, 스레드)마다 [`NOTE_EVERY`] 에 한 번만 읽고, 수를 셀 때는 막은 위임 id
//!   (`ref_id`)로 묶어 본다.
//! - 스위치 `HARKROOM_PATH_WAIT`(`shadow`·`on` 이면 켬, 없으면 꺼짐 — **`on` 도 지금은 기록만 한다**). 읽기 권한
//!   ([`PATH_WAIT_PRIVILEGES`])이 없으면 켜지지 않는다.
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 측정 종류 — `ref_id` 는 가장 먼저 막은 위임 id, `value` 는 그 에이전트의 그 스레드 열린 의무 수,
/// `detail.waiting` 은 그중 겹친 수, `detail.verdict` 는 `would_block`·`partial`.
pub const KIND_PATH_WAIT: &str = "path.wait_shadow";
/// 같은 (에이전트, 스레드)를 다시 읽는 간격.
pub const NOTE_EVERY: Duration = Duration::from_secs(60);
const NOTED_MAX: usize = 4096;

/// 판정이 읽는 권한(쓰기 풀의 역할). `team_delegation.paths` 줄은 마이그레이션 212 가 안 깔린 DB 를 거른다.
pub const PATH_WAIT_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("team_delegation.paths", "SELECT"),
    ("team_delegation_item", "SELECT"),
];

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 기동 때 스위치가 켜져 있고 권한이 다 있으면 켠다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 스위치(순수) — `shadow`·`on`(대소문자·앞뒤 공백 무시)만 켠다. 둘 다 기록만 한다.
pub fn parse_switch(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("shadow" | "on")
    )
}

pub fn switch_from_env() -> bool {
    parse_switch(crate::env_once::get(&crate::env_once::PATH_WAIT))
}

/// `$1` 에이전트, `$2` 스레드 뿌리. 돌려주는 것: (열린 의무 수, 그중 앞선 의무와 겹친 수, 가장 먼저 걸린 의무를 막은 위임 id).
/// 막는 후보에서 윗줄을 뺀다 — `up` 은 그 의무(`m`)를 넘긴 계정에서 시작해, 그 계정이 담당인 먼저 선 열린 의무의 넘긴 계정으로
/// 거슬러 오른 계정 모음이다(`union` 이라 같은 계정을 다시 밟지 않아 끝난다). 그 계정들이 담당인 의무는 막는 것으로 세지 않는다.
/// 겹침은 마디 단위 앞머리 겹침이다 — [`super::delegation_paths::overlaps`] 와 같은 뜻(시험이 맞춘다). `like` 는 `_` 가 와일드카드라 쓰지 않는다.
pub const JUDGE_SQL: &str = "select count(*)::int8, \
            count(x.blocker)::int8, \
            (array_agg(x.blocker order by x.created_at, x.id) filter (where x.blocker is not null))[1] \
       from ( \
         select m.id, m.created_at, \
                (select p.id::text \
                   from team_delegation p join team_delegation_item pi on pi.delegation_id = p.id \
                  where p.thread_root_id = m.thread_root_id and p.id <> m.id \
                    and pi.outcome is null and pi.delegate_account_id <> $1::uuid \
                    and (p.created_at, p.id) < (m.created_at, m.id) \
                    and not exists ( \
                          with recursive up(acc) as ( \
                            select m.lead_account_id \
                            union \
                            select q.lead_account_id \
                              from up join team_delegation_item qi \
                                     on qi.delegate_account_id = up.acc and qi.outcome is null \
                                   join team_delegation q on q.id = qi.delegation_id \
                             where q.thread_root_id = m.thread_root_id \
                               and (q.created_at, q.id) < (m.created_at, m.id)) \
                          select 1 from up where up.acc = pi.delegate_account_id) \
                    and exists ( \
                          select 1 from unnest(p.paths) as a(v), unnest(m.paths) as b(v) \
                           where a.v = b.v or starts_with(a.v, b.v || '/') or starts_with(b.v, a.v || '/')) \
                  order by p.created_at, p.id limit 1) as blocker \
           from team_delegation m join team_delegation_item mi on mi.delegation_id = m.id \
          where m.thread_root_id = $2::uuid and mi.delegate_account_id = $1::uuid and mi.outcome is null \
       ) x";

/// 읽은 수.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    /// 그 에이전트가 그 스레드에서 맡은 열린 의무 수.
    pub open: i64,
    /// 그중 먼저 세워진 다른 담당의 열린 의무와 경로가 겹친 수.
    pub waiting: i64,
    /// 가장 먼저 걸린 의무를 막은 위임 id.
    pub blocker: Option<String>,
}

/// 판정.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 겹치는 것이 없다(또는 열린 의무가 없다) — 적지 않는다.
    Clear,
    /// 일부만 겹친다 — 지나갔을 것이다.
    Partial,
    /// 열린 의무가 모두 겹친다 — 기다렸을 것이다.
    WouldBlock,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Clear => "clear",
            Verdict::Partial => "partial",
            Verdict::WouldBlock => "would_block",
        }
    }
}

/// 판정(순수).
pub fn verdict(open: i64, waiting: i64) -> Verdict {
    if open <= 0 || waiting <= 0 {
        Verdict::Clear
    } else if waiting >= open {
        Verdict::WouldBlock
    } else {
        Verdict::Partial
    }
}

/// [`JUDGE_SQL`] 을 읽는다.
pub async fn judge(pool: &PgPool, agent: &str, root: &str) -> sqlx::Result<Judged> {
    let (open, waiting, blocker): (i64, i64, Option<String>) = sqlx::query_as(JUDGE_SQL)
        .bind(agent)
        .bind(root)
        .fetch_one(pool)
        .await?;
    Ok(Judged {
        open,
        waiting,
        blocker,
    })
}

/// 측정 줄 — 적을 것이 없으면 없음.
pub fn event(j: &Judged, agent: &str, channel: &str, root: &str) -> Option<super::measure::Event> {
    let v = verdict(j.open, j.waiting);
    if v == Verdict::Clear {
        return None;
    }
    Some(super::measure::Event {
        kind: KIND_PATH_WAIT,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(root.to_owned()),
        ref_id: j.blocker.clone(),
        value: Some(j.open),
        detail: Some(json!({ "verdict": v.as_str(), "waiting": j.waiting })),
    })
}

type Key = (String, String);
static NOTED: Mutex<Option<HashMap<Key, Instant>>> = Mutex::new(None);

/// 이 (에이전트, 스레드)를 지금 읽을 차례인가 — [`NOTE_EVERY`] 에 한 번. 표가 차면 비운다. 잠금이 깨졌으면 읽지 않는다.
fn due(key: Key, now: Instant) -> bool {
    let Ok(mut g) = NOTED.lock() else {
        return false;
    };
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(at) = map.get(&key)
        && now.duration_since(*at) < NOTE_EVERY
    {
        return false;
    }
    if map.len() >= NOTED_MAX {
        map.clear();
    }
    map.insert(key, now);
    true
}

/// 스레드 임대가 **잡힌 뒤** 부른다 — 요청 밖에서 읽고 측정 줄만 남긴다. 돌려주는 것이 없어 응답을 바꿀 길이 없다.
/// 꺼져 있으면 아무것도 하지 않는다.
pub fn note(agent: &str, channel: &str, root: &str) {
    let Some(pool) = POOL.get() else {
        return;
    };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if !due((agent.to_owned(), root.to_owned()), Instant::now()) {
        return;
    }
    let (agent, channel, root) = (agent.to_owned(), channel.to_owned(), root.to_owned());
    rt.spawn(async move {
        match judge(pool, &agent, &root).await {
            Ok(j) => {
                if let Some(e) = event(&j, &agent, &channel, &root) {
                    super::measure::record(e);
                }
            }
            Err(err) => eprintln!(
                "front: path wait shadow read failed: {}",
                err.as_database_error().map_or("io", |_| "db")
            ),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_reads_shadow_and_on_only() {
        for on in ["shadow", "on", " Shadow ", "ON"] {
            assert!(parse_switch(Some(on)), "{on}");
        }
        for off in ["", "off", "1", "true", "block"] {
            assert!(!parse_switch(Some(off)), "{off}");
        }
        assert!(!parse_switch(None));
    }

    #[test]
    fn verdict_blocks_only_when_every_open_obligation_overlaps() {
        assert_eq!(verdict(0, 0), Verdict::Clear);
        assert_eq!(verdict(2, 0), Verdict::Clear);
        assert_eq!(verdict(2, 1), Verdict::Partial);
        assert_eq!(verdict(2, 2), Verdict::WouldBlock);
        assert_eq!(verdict(1, 1), Verdict::WouldBlock);
        // 열린 의무가 없는데 겹친 수가 있는 일은 없지만, 있어도 막지 않는 쪽이다.
        assert_eq!(verdict(0, 3), Verdict::Clear);
    }

    #[test]
    fn event_is_written_only_for_overlap() {
        let j = |open, waiting| Judged {
            open,
            waiting,
            blocker: (waiting > 0).then(|| "b".to_owned()),
        };
        assert!(event(&j(1, 0), "a", "c", "r").is_none());
        let e = event(&j(2, 2), "a", "c", "r").unwrap();
        assert_eq!(e.kind, KIND_PATH_WAIT);
        assert_eq!(e.ref_id.as_deref(), Some("b"));
        assert_eq!(e.value, Some(2));
        assert_eq!(e.detail.unwrap()["verdict"], "would_block");
        let e = event(&j(3, 1), "a", "c", "r").unwrap();
        assert_eq!(e.detail.unwrap()["verdict"], "partial");
    }

    #[test]
    fn due_once_per_key_within_the_window() {
        let now = Instant::now();
        let k = || ("pw-agent".to_owned(), "pw-root".to_owned());
        assert!(due(k(), now));
        assert!(!due(k(), now + Duration::from_secs(1)));
        assert!(due(k(), now + NOTE_EVERY));
        assert!(due(("pw-agent".to_owned(), "pw-other".to_owned()), now));
    }

    #[test]
    fn sql_never_uses_like_and_reads_the_delegation_row() {
        assert!(!JUDGE_SQL.contains(" like "));
        assert!(JUDGE_SQL.contains("starts_with(a.v, b.v || '/')"));
        assert!(JUDGE_SQL.contains("unnest(p.paths)"));
        assert!(!JUDGE_SQL.contains("from work"));
        assert!(JUDGE_SQL.contains("pi.delegate_account_id <> $1::uuid"));
        // 윗줄(넘긴 쪽이 맡은 의무)은 막는 후보가 아니다 — 위임 행만으로 거슬러 오른다.
        assert!(JUDGE_SQL.contains("select m.lead_account_id"));
        assert!(JUDGE_SQL.contains("up.acc = pi.delegate_account_id"));
    }
}
