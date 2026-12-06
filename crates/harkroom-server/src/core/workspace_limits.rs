//! env 정리 ⑤-a — 서버 env 로만 정하던 워크스페이스 값을 DB(`workspace_profile`·`agent_config`, 237)에서 읽는다.
//!
//! 읽는 순서는 **DB → env → 코드 기본값**이다. DB 칸이 null 이면 지금처럼 env 를 읽으므로, 마이그를 깔아도 운영 동작은
//! 바뀌지 않는다. 관리자가 값을 적은 뒤 매니페스트의 env 를 지운다.
//!
//! 꼴 판정은 원래 자리의 파서가 정본이다(`review_verdict::Gates::parse`·`merge_scope::Owners::parse`) — DB 글자도 같은
//! 파서를 지난다. 숫자 칸은 마이그의 check 가 범위를 막고, 여기서는 범위 밖이면 없는 값으로 본다(두 번 막는다).
//!
//! 권한이 모자라면([`WORKSPACE_LIMITS_PRIVILEGES`]) DB 를 읽지 않고 env 로 머문다 — 칸 GRANT 가 늦게 깔려도 기동이 깨지지 않는다.
use sqlx::PgPool;

/// 읽기 풀이 쓰는 칸 권한.
pub const WORKSPACE_LIMITS_PRIVILEGES: &[(&str, &str)] = &[
    ("workspace_profile.review_gates", "SELECT"),
    ("workspace_profile.merge_scope_owners", "SELECT"),
    ("workspace_profile.key_daily_token_cap", "SELECT"),
    ("workspace_profile.root_turn_cap", "SELECT"),
    ("workspace_profile.background_daily_max", "SELECT"),
];

/// 백그라운드 하루 합의 기본값 — `bg_produce::daily_max(None)` 과 같다.
pub const BACKGROUND_DAILY_DEFAULT: i64 = 50;

/// `workspace_profile` 의 새 칸 원문(null 은 None).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    pub review_gates: Option<String>,
    pub merge_scope_owners: Option<String>,
    pub key_daily_token_cap: Option<i64>,
    pub root_turn_cap: Option<i64>,
    pub background_daily_max: Option<i64>,
}

/// 한 행을 읽는다. 행이 없으면(077 이 늘 하나 넣는다) 빈 값.
pub async fn load(pool: &PgPool) -> sqlx::Result<Row> {
    let r: Option<(Option<String>, Option<String>, Option<i64>, Option<i32>, Option<i32>)> =
        sqlx::query_as(
            "select review_gates, merge_scope_owners, key_daily_token_cap, root_turn_cap, background_daily_max \
             from workspace_profile where id",
        )
        .fetch_optional(pool)
        .await?;
    Ok(r.map(|(g, o, k, rt, bg)| Row {
        review_gates: g,
        merge_scope_owners: o,
        key_daily_token_cap: k,
        root_turn_cap: rt.map(i64::from),
        background_daily_max: bg.map(i64::from),
    })
    .unwrap_or_default())
}

/// 글자 칸: DB 값이 있으면(빈 문자열 아님) 그것, 아니면 env(순수).
pub fn text_or_env<'a>(db: Option<&'a str>, env: Option<&'a str>) -> Option<&'a str> {
    db.filter(|s| !s.trim().is_empty()).or(env)
}

/// 숫자 칸: DB 값이 범위 안이면 그것, 아니면 env 를 그 칸의 파서로(순수).
pub fn num_or_env(
    db: Option<i64>,
    range: std::ops::RangeInclusive<i64>,
    env: Option<&str>,
    parse_env: impl Fn(Option<&str>) -> Option<i64>,
) -> Option<i64> {
    match db {
        Some(n) if range.contains(&n) => Some(n),
        _ => parse_env(env),
    }
}

/// 백그라운드 하루 합: DB(0..=1000, 0 은 끔) → env(`bg_produce::daily_max` 규칙 — 빈 글자 = 0) → 기본 50(순수).
/// DB 칸의 null 은 「기본」이다 — env 빈 글자의 0(끔)과 다르다.
pub fn background_daily_max(db: Option<i64>, env: Option<&str>) -> i64 {
    match db {
        Some(n) if (0..=1000).contains(&n) => n,
        _ if env.is_some() => crate::loops::bg_produce::daily_max(env),
        _ => BACKGROUND_DAILY_DEFAULT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_text_wins_blank_falls_back() {
        assert_eq!(text_or_env(Some("a"), Some("b")), Some("a"));
        assert_eq!(text_or_env(Some("  "), Some("b")), Some("b"));
        assert_eq!(text_or_env(None, Some("b")), Some("b"));
        assert_eq!(text_or_env(None, None), None);
    }

    #[test]
    fn db_number_in_range_wins() {
        let p = crate::core::root_budget::parse_turn_cap;
        assert_eq!(num_or_env(Some(30), 1..=10_000, Some("5"), p), Some(30));
        assert_eq!(num_or_env(Some(0), 1..=10_000, Some("5"), p), Some(5));
        assert_eq!(num_or_env(None, 1..=10_000, Some("5"), p), Some(5));
        assert_eq!(num_or_env(None, 1..=10_000, None, p), None);
    }

    #[test]
    fn background_null_is_default_not_off() {
        assert_eq!(background_daily_max(None, None), 50);
        assert_eq!(background_daily_max(Some(0), Some("80")), 0);
        assert_eq!(background_daily_max(Some(7), None), 7);
        assert_eq!(background_daily_max(None, Some("80")), 80);
        assert_eq!(background_daily_max(Some(5000), None), 50);
    }
}
