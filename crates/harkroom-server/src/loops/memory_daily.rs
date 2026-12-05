//! 매일 기억 정리(기본 기능) — 에이전트마다 하루 한 번 정리 회차를 넣는다. 자동화·소유자 승인이 없고 채팅에 글을 쓰지 않는다.
//!
//! - 시각은 워크스페이스 설정(`workspace_profile.memory_cleanup_*`). 그 시각부터 [`SPREAD_SECS`] 안에서 에이전트마다 흩는다.
//! - 넣기는 설정 시각 뒤 [`PRODUCE_SECS`] 안에만 한다(서버가 잠깐 내려가 있어도 그날을 잃지 않는다). (에이전트, 종류, 날짜) 유일 키라 하루 한 번이다.
//! - 꺼져 있던 에이전트: 회차가 24시간 동안 대기한다. 그 사이 접속하면 한 번 집는다. 넘기면 닫히고 다음 날 것이 선다 — 쌓이지 않는다.
//! - 건너뛰기: 정리 신호가 없고, 지난 정리 뒤 쓴(새로 만들거나 고친) 기억이 [`DAILY_WRITES`]개보다 적으면 넣지 않는다.
//!   쓴 것이 하나라도 있고 지난 정리가 [`DAILY_STALE_DAYS`]일 넘었으면 넣는다 — 적게 쓰는 에이전트도 한 주에 한 번은 본다.
//!   이 오래됨 조건은 살아 있는 기억(core 제외)이 [`DAILY_STALE_MIN_ITEMS`]개 이상일 때만 건다.
//!   기준은 「끝난 정리」 뒤라 건너뛴 날의 쓰기는 다음 날로 쌓인다(잃지 않는다).
//!   쓴 기억은 지금 살아 있는 것만 센다 — 보관하면 `updated_at` 이 보관 시각이 되므로, 한 번도 정리하지 않은 계정(기준
//!   `-infinity`)에서는 예전에 만들고 바로 보관한 기억까지 쓰기로 셈해져 할 일 없는 회차가 떴다.
//! - 다른 백그라운드(증류·구조 정리)의 전역 스위치·하루 상한은 보지 않는다.
use sqlx::PgPool;
use std::collections::HashSet;

/// 이 시간 안에서 에이전트마다 흩는다.
pub const SPREAD_SECS: i32 = 2 * 60 * 60;
/// 설정 시각 뒤 이 시간 안에만 새로 넣는다.
pub const PRODUCE_SECS: i32 = 4 * 60 * 60;
pub const LARGE_CHARS: i32 = 5000;
pub const UNDESCRIBED: i32 = 5;
/// 이름 판정(pgvector 없는 테넌트) — 짝 수 문턱.
pub const SIMILAR_PAIRS: usize = 10;
/// 본문 임베딩 판정(pgvector 테넌트) — `memory_new_nearest`(228) 의 코사인 유사도 문턱. 분석(12-04, 근사): 새 기억의 최고
/// 유사도 중앙값 0.665·p90 0.768, 합친 쌍 중앙값 0.645·최대 0.8 미만. 유사도만으로는 「같은 것」과 「같은 영역」이 갈리지 않아
/// 문턱을 분포의 꼬리(새 기억의 약 6%)에 둔다 — 정리 회차 한 번이 약 12만 토큰이라 오탐을 줄이는 쪽을 고른다.
pub const NEAR_SIMILARITY: f32 = 0.8;
/// 지난 정리 뒤 [`NEAR_SIMILARITY`] 넘는 새 짝(둘 다 살아 있음)이 이만큼이면 띄운다. 짝 하나도 합칠 거리가 분명하다.
pub const NEAR_PAIRS: i64 = 1;
/// 「daily」 까닭의 문턱 — 지난 정리 뒤 쓴 기억(core 빼고, slug 하나는 한 번) 수. 분석(12-04): 회차 65%(54/83)가
/// 아무것도 안 고치고 끝났다(회차당 약 12만 토큰) — 쓰기 한 번으로도 뜨던 까닭이 대부분이었다. 합치기·요약 채우기는
/// 새 기억이 여럿 쌓여야 할 거리가 생긴다.
pub const DAILY_WRITES: i32 = 5;
/// 쓴 것이 [`DAILY_WRITES`] 보다 적어도 지난 정리가 이만큼 지났으면 넣는다.
pub const DAILY_STALE_DAYS: i32 = 7;
/// [`DAILY_STALE_DAYS`] 조건은 살아 있는 기억(core·보관 제외)이 이만큼 이상인 에이전트에만 건다. 분석(12-05 회차):
/// 기억이 몇 개뿐인 에이전트는 합치거나 줄일 거리가 없어 회차가 아무것도 안 고치고 끝났다. 그런 에이전트도
/// [`DAILY_WRITES`] 개를 쓰거나 다른 신호(긴 기억·깨진 링크·비슷한 짝)가 있으면 그대로 뜬다.
pub const DAILY_STALE_MIN_ITEMS: i32 = 4;
const NAME_SIMILARITY: f64 = 0.6;

pub const MEMORY_DAILY_PRIVILEGES: &[(&str, &str)] = &[
    ("bg_job.account_id", "INSERT"),
    ("bg_job.kind", "INSERT"),
    ("bg_job.day", "INSERT"),
    ("bg_job.input", "INSERT"),
    ("bg_job.not_before", "INSERT"),
    ("workspace_profile.id", "SELECT"),
    ("workspace_profile.memory_cleanup_on", "SELECT"),
    ("workspace_profile.memory_cleanup_time", "SELECT"),
    ("workspace_profile.memory_cleanup_tz", "SELECT"),
];

/// 지금 열린 회차 — (현지 날짜, 시작 시각). 켜져 있지 않거나 넣을 시간이 아니면 없다.
/// 시각이 자정을 걸치면 어제 날짜의 회차를 이어 넣는다. 모르는 시간대면 오류라 설정에서 거른다.
const SLOT_SQL: &str = "with w as (select memory_cleanup_time as t, memory_cleanup_tz as tz from workspace_profile where id and memory_cleanup_on), \
     d as (select w.*, ((now() at time zone tz)::date - g) as day from w, generate_series(0, 1) g), \
     s as (select day, ((day + t) at time zone tz) as at from d) \
     select day::text, extract(epoch from at)::float8 from s \
      where now() >= at and now() < at + make_interval(secs => $1) order by at desc limit 1";

/// 계정마다 지난 정리 뒤 새로 생긴 가까운 짝 수 — 둘 다 보관 안 됨. 검수 표(228)는 새 기억이 처음 임베딩될 때 한 줄씩 생긴다.
const NEAR_SQL: &str = "select n.account_id::text, count(distinct (n.slug, n.nearest_slug))::bigint \
     from memory_new_nearest n \
     join agent_memory a on a.account_id = n.account_id and a.slug = n.slug and a.archived_at is null \
     join agent_memory b on b.account_id = n.account_id and b.slug = n.nearest_slug and b.archived_at is null \
     where n.similarity >= $1 \
       and n.created_at > coalesce((select max(j.finished_at) from bg_job j \
            where j.account_id = n.account_id and j.kind = 'cleanup' and j.status = 'done'), '-infinity'::timestamptz) \
     group by n.account_id";

/// 비슷한 짝 판정 — 조각 표(pgvector)가 있으면 본문 임베딩, 없으면 이름.
#[derive(Debug, Clone, Default)]
pub enum Similar {
    /// 계정 id → 지난 정리 뒤 가까운 짝 수.
    Embedding(std::collections::HashMap<String, i64>),
    #[default]
    Names,
}

/// (계정, core 길이, 활성 수, journal 수, 긴 것 수, 요약 없는 것 수, 지난 정리 뒤 쓴 기억 수, 지난 정리가 오래됐나, slug 들,
/// core 뺀 활성 수).
type Candidate = (String, i32, i32, i32, i32, i32, i32, bool, Vec<String>, i32);

const CANDIDATES_SQL: &str = "select a.id::text, \
       coalesce((select char_length(value) from agent_memory where account_id = a.id and slug = 'core'), 0)::int, \
       m.active, m.journals, m.large, m.undescribed, \
       (select count(*) from (select x.slug from agent_memory x where x.account_id = a.id and x.slug <> 'core' \
            and x.archived_at is null and x.updated_at > l.at \
          union select r.slug from agent_memory_revision r where r.account_id = a.id and r.slug <> 'core' and r.replaced_at > l.at \
            and exists (select 1 from agent_memory y where y.account_id = a.id and y.slug = r.slug and y.archived_at is null)) w)::int as writes, \
       l.at < now() - make_interval(days => $3) as stale, \
       m.slugs, m.items \
     from account a \
     join agent_config ac on ac.account_id = a.id and ac.harness = $1 and ac.memory_cleanup_on \
     cross join lateral (select coalesce((select max(j.finished_at) from bg_job j \
            where j.account_id = a.id and j.kind = 'cleanup' and j.status = 'done'), '-infinity'::timestamptz) as at) l \
     cross join lateral (select \
            count(*)::int as active, \
            (count(*) filter (where kind = 'journal'))::int as journals, \
            (count(*) filter (where slug <> 'core' and kind <> 'journal' and char_length(value) > $2))::int as large, \
            (count(*) filter (where slug <> 'core' and kind <> 'journal' and coalesce(description, '') = ''))::int as undescribed, \
            coalesce(array_agg(slug order by slug) filter (where slug <> 'core' and kind <> 'journal'), '{}') as slugs, \
            (count(*) filter (where slug <> 'core'))::int as items \
          from agent_memory where account_id = a.id and archived_at is null) m \
     where a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null and m.active > 0";

const INSERT_SQL: &str = "insert into bg_job (account_id, kind, day, input, not_before) \
     values ($1::text::uuid, 'cleanup', $2::text::date, $3::jsonb, \
       to_timestamp($4) + make_interval(secs => ((hashtextextended($1::text || $2::text, 0) & 2147483647) % $5)::float8)) \
     on conflict (account_id, kind, day) do nothing";

/// 러너 `similar_pairs` 와 같은 이름 판정.
fn similar_pairs(slugs: &[String]) -> usize {
    let toks: Vec<HashSet<&str>> = slugs
        .iter()
        .map(|s| {
            s.strip_prefix("mem/")
                .unwrap_or(s)
                .split(['/', '_', '-'])
                .filter(|t| t.encode_utf16().count() > 1 && !t.bytes().all(|b| b.is_ascii_digit()))
                .collect()
        })
        .collect();
    let mut n = 0;
    for (i, a) in toks.iter().enumerate() {
        for b in &toks[i + 1..] {
            let inter = a.intersection(b).count();
            let union = a.len() + b.len() - inter;
            #[allow(clippy::cast_precision_loss)]
            if inter > 0 && inter as f64 / union as f64 >= NAME_SIMILARITY {
                n += 1;
            }
        }
    }
    n
}

/// 정리를 띄울 까닭 — 비면 그날은 띄우지 않는다.
fn reasons(c: &Candidate, similar: &Similar) -> Vec<&'static str> {
    let (_, core, active, journals, large, undescribed, writes, stale, slugs, items) = c;
    // 앞 세 신호는 옛 정리 생산자와 같은 판정.
    let mut r = super::bg_produce::cleanup_reasons(*core, *active, *journals, true);
    if *large > 0 {
        r.push("large_items");
    }
    if *undescribed >= UNDESCRIBED {
        r.push("undescribed_items");
    }
    let near = match similar {
        Similar::Embedding(m) => m.get(&c.0).copied().unwrap_or(0) >= NEAR_PAIRS,
        Similar::Names => similar_pairs(slugs) >= SIMILAR_PAIRS,
    };
    if near {
        r.push("similar_pairs");
    }
    // 다른 신호가 있으면 그것만으로 띄운다 — 「daily」 는 다른 까닭이 없을 때 쓴 기억이 쌓였는지만 본다.
    // 오래됨 조건은 기억이 적은 에이전트에 걸지 않는다 — 한 번도 정리하지 않은 계정은 늘 오래됨이고 쓴 기억이 전부라서,
    // 공통 기억 하나가 여러 에이전트에 쓰이면 몇 개뿐인 에이전트까지 모두 뜬다.
    if *writes >= DAILY_WRITES || (*writes > 0 && *stale && *items >= DAILY_STALE_MIN_ITEMS) {
        r.push("daily");
    }
    r
}

/// 한 번 — 넣은 회차 수.
pub async fn produce(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let Some((day, at)): Option<(String, f64)> = sqlx::query_as(SLOT_SQL)
        .bind(f64::from(PRODUCE_SECS))
        .fetch_optional(pool)
        .await?
    else {
        return Ok(0);
    };
    produce_for(pool, &day, at).await
}

/// [`produce`] 의 뒤 절반 — 정해진 날짜·시각으로 넣는다(시험이 시각을 고정한다).
pub async fn produce_for(pool: &PgPool, day: &str, at_epoch: f64) -> Result<u64, sqlx::Error> {
    let rows: Vec<Candidate> = sqlx::query_as(CANDIDATES_SQL)
        .bind(super::bg_produce::BG_HARNESS)
        .bind(LARGE_CHARS)
        .bind(DAILY_STALE_DAYS)
        .fetch_all(pool)
        .await?;
    let similar = similar_mode(pool).await;
    let mut n = 0;
    for c in &rows {
        let r = reasons(c, &similar);
        if r.is_empty() {
            continue;
        }
        n += sqlx::query(INSERT_SQL)
            .bind(&c.0)
            .bind(day)
            .bind(serde_json::json!({ "reasons": r }).to_string())
            .bind(at_epoch)
            .bind(i64::from(SPREAD_SECS))
            .execute(pool)
            .await?
            .rows_affected();
    }
    Ok(n)
}

/// 조각 표가 있으면 임베딩 판정. 표가 있는데 검수 표를 못 읽으면(권한·질의 오류) 이름으로 돌아간다 — 신호 하나 때문에
/// 그날 회차 전체를 잃지 않는다.
async fn similar_mode(pool: &PgPool) -> Similar {
    if !matches!(super::memory_embed::table_exists(pool).await, Ok(true)) {
        return Similar::Names;
    }
    match sqlx::query_as::<_, (String, i64)>(NEAR_SQL)
        .bind(NEAR_SIMILARITY)
        .fetch_all(pool)
        .await
    {
        Ok(rows) => Similar::Embedding(rows.into_iter().collect()),
        Err(e) => {
            eprintln!("loop memory.daily: near pairs unavailable, using names: {e}");
            Similar::Names
        }
    }
}

/// 10분마다 문지기(`memory.daily`) 아래서.
pub fn spawn(gate: PgPool, pool: PgPool) -> tokio::task::JoinHandle<()> {
    use super::{GateResult, run_gated};
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(600));
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            match run_gated(&gate, "memory.daily", || async {
                let n = produce(&pool).await?;
                if n > 0 {
                    eprintln!("loop memory.daily: queued={n}");
                }
                Ok::<(), sqlx::Error>(())
            })
            .await
            {
                GateResult::Gate(e) => eprintln!("loop memory.daily: gate failed: {e}"),
                GateResult::Sweep(e) => eprintln!("loop memory.daily: produce failed: {e}"),
                _ => {}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reasons_n(c: &Candidate) -> Vec<&'static str> {
        reasons(c, &Similar::Names)
    }

    /// pgvector 테넌트는 이름이 아니라 가까운 짝 수로 판정한다 — 이름이 닮아도 짝이 없으면 안 뜨고, 짝 하나면 뜬다.
    #[test]
    fn embedding_pairs_replace_names() {
        let mut y = c(0, false);
        y.8 = (0..5).map(|i| format!("mem/area/topic-name-{i}")).collect();
        let none = Similar::Embedding(std::collections::HashMap::new());
        assert!(reasons(&y, &none).is_empty());
        let one = Similar::Embedding([("a".to_owned(), NEAR_PAIRS)].into());
        assert_eq!(reasons(&c(0, false), &one), ["similar_pairs"]);
        let other = Similar::Embedding([("b".to_owned(), 3)].into());
        assert!(reasons(&c(0, false), &other).is_empty());
        assert!((NEAR_SIMILARITY - 0.8).abs() < f32::EPSILON);
    }

    fn c(writes: i32, stale: bool) -> Candidate {
        (
            "a".into(),
            0,
            1,
            0,
            0,
            0,
            writes,
            stale,
            vec![],
            DAILY_STALE_MIN_ITEMS,
        )
    }

    #[test]
    fn nothing_to_do_means_no_run() {
        assert!(reasons_n(&c(0, false)).is_empty());
        assert!(reasons_n(&c(0, true)).is_empty());
        // 쓰기 몇 번으로는 띄우지 않는다 — 문턱에 닿거나 지난 정리가 오래됐을 때만.
        assert!(reasons_n(&c(DAILY_WRITES - 1, false)).is_empty());
        assert_eq!(reasons_n(&c(DAILY_WRITES, false)), ["daily"]);
        assert_eq!(reasons_n(&c(1, true)), ["daily"]);
        assert_eq!(DAILY_WRITES, 5);
    }

    /// 기억이 적은 에이전트는 오래됨만으로 뜨지 않는다 — 쓴 기억이 문턱에 닿거나 다른 신호가 있으면 뜬다.
    #[test]
    fn stale_skips_small_agents() {
        let mut x = c(1, true);
        x.9 = DAILY_STALE_MIN_ITEMS - 1;
        assert!(reasons_n(&x).is_empty());
        x.6 = DAILY_WRITES;
        assert_eq!(reasons_n(&x), ["daily"]);
        x.6 = 1;
        x.4 = 1;
        assert_eq!(reasons_n(&x), ["large_items"]);
        assert_eq!(DAILY_STALE_MIN_ITEMS, 4);
    }

    /// 러너 정리 지시문의 「긴 기억」 문턱과 이 신호의 문턱이 같다 — 어긋나면 신호는 뜨는데 회차는 「한도 안」이라 둔다.
    #[test]
    fn large_threshold_matches_runner_prompt() {
        let runner = include_str!("../../../harkroom-runner/src/memory_cache.rs");
        assert!(
            runner.contains(&format!(
                "pub const LARGE_MEMORY_CHARS: u64 = {LARGE_CHARS};"
            )),
            "runner LARGE_MEMORY_CHARS != server LARGE_CHARS"
        );
    }

    #[test]
    fn signals_run_without_writes() {
        let mut x = c(0, false);
        x.4 = 1;
        x.5 = 5;
        assert_eq!(reasons_n(&x), ["large_items", "undescribed_items"]);
        x.5 = 4;
        assert_eq!(reasons_n(&x), ["large_items"]);
        let mut y = c(DAILY_WRITES - 1, false);
        y.8 = (0..5).map(|i| format!("mem/area/topic-name-{i}")).collect();
        assert_eq!(reasons_n(&y), ["similar_pairs"]); // 5개 = 10짝
    }
}
