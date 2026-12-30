//! 실행 자격 줄의 **한도 표지**(`exec_credential_limit`) — 갈래와 적기.
//!
//! 표지는 「기다리면 풀리는」 것 둘이다 — 구독 사용 한도([`Limit::Quota`])와, 그 기기에서 키 줄의 모델 서버에 닿지 못함
//! ([`Limit::Unreachable`]). 옛 서버가 적은 `key_cap`(키 하루 상한, 없앰)은 읽지 않는다. 읽는 쪽은 단계
//! 고르기([`super::cred_tier`])이고, 표지가 선 줄을 건너뛴다. 그래서 **단계 고르기가 `on` 이고** 표지 쓰기 권한이 있을 때만 적는다
//! ([`marks_on`]) — 읽을 곳이 없는 서버에는 표지가 쌓이지 않는다.

/// 한도의 갈래 — `exec_credential_limit.reason` 의 값.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// 구독 사용 한도.
    Quota,
    /// 그 기기에서 키 줄의 모델 서버에 닿지 못함 — 한도는 아니지만 기다리면(또는 다른 기기에서) 풀린다. 기기마다 선다.
    Unreachable,
}

impl Limit {
    pub fn tag(self) -> &'static str {
        match self {
            Limit::Quota => "quota",
            Limit::Unreachable => "unreachable",
        }
    }

    /// 표의 글자 → 갈래. 모르는 글자는 `None` 이다 — 부르는 쪽은 그것을 「표지 없음」으로 읽지 않는다.
    pub fn from_tag(s: &str) -> Option<Self> {
        match s {
            "quota" => Some(Limit::Quota),
            "unreachable" => Some(Limit::Unreachable),
            _ => None,
        }
    }
}

/// 표지 적기가 쓰는 권한. 하나라도 없으면 `main.rs` 가 적기를 켜지 않는다(단계 고르기는 그대로 돈다).
pub const LIMIT_MARK_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_credential_limit", "SELECT"),
    ("exec_credential_limit", "INSERT"),
    ("exec_credential_limit", "UPDATE"),
];

static MARKS: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// 표지 적기를 켠다(프로세스에 한 번) — `main.rs` 가 [`LIMIT_MARK_PRIVILEGES`] 를 본 뒤 부른다.
pub fn enable_marks() {
    let _ = MARKS.set(());
}

/// 표지를 적나 — 권한이 있고 단계 고르기가 `on` 일 때만.
pub fn marks_on() -> bool {
    MARKS.get().is_some() && super::cred_tier::mode() == Some(super::cred_tier::Mode::On)
}

// ---------------------------------------------------------------------------------------------
// 구독 한도 알림 — 오퍼레이터가 「이 턴이 쓴 풀 줄이 한도에 닿았다」고 알린다(`POST /agent/exec-combo/credential/limit`)
// ---------------------------------------------------------------------------------------------

/// 한도 알림이 더 쓰는 권한 — 임대에 적힌 자격 줄(`secret_turn_lease.credential_id`, 마이그레이션 217)을 읽는다.
/// 그 칸은 표시용이라 운영 GRANT 가 없을 수 있다 — 없으면 키 상한 표지는 그대로 적고 한도 알림만 적지 않는다(`marked: false`).
/// 표지 적기는 [`LIMIT_MARK_PRIVILEGES`] 의 INSERT·UPDATE 다. DELETE 는 쓰지 않는다.
pub const LIMIT_REPORT_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.operator_id", "SELECT"),
    ("secret_turn_lease.credential_id", "SELECT"),
    ("exec_credential", "SELECT"),
    ("credential_presence", "SELECT"),
];

/// 한도에 닿은 때를 그 임대 줄에도 적는 권한(마이그레이션 323). 없으면 알림은 표지만 적고, 다시 주기 판정은 표지의 시각을 본다.
pub const LEASE_LIMIT_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.limit_noted_at", "SELECT"),
    ("secret_turn_lease.limit_noted_at", "UPDATE"),
];

/// 그 임대(`$1`)가 한도에 닿은 때 — 살아 있는 임대에만, 처음 한 번만. 표지를 적은 트랜잭션에서만 부른다([`report_quota`]).
pub const NOTE_LEASE_LIMIT_SQL: &str = "update secret_turn_lease set limit_noted_at = now() \
      where id = $1::uuid and ended_at is null and limit_noted_at is null";

static LEASE_LIMIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// 임대 줄에 적기를 켠다(프로세스에 한 번) — `main.rs` 가 [`LEASE_LIMIT_PRIVILEGES`] 를 본 뒤 부른다.
pub fn enable_lease_limit() {
    let _ = LEASE_LIMIT.set(());
}

pub fn lease_limit_enabled() -> bool {
    LEASE_LIMIT.get().is_some()
}

/// 알림이 세울 수 있는 표지의 가장 긴 길이 — 표의 검사(`until <= noted_at + 25h`)보다 짧다.
pub const QUOTA_MAX_MS: i64 = 24 * 60 * 60 * 1000;

/// 알린 「풀리는 때」 → 적을 때(순수). 지금이거나 지난 때는 `None`(부르는 쪽이 400), 24시간 뒤보다 늦으면 24시간 뒤로 자른다.
pub fn quota_until(now_ms: i64, until_ms: i64) -> Option<i64> {
    (until_ms > now_ms).then(|| until_ms.min(now_ms.saturating_add(QUOTA_MAX_MS)))
}

/// 그 임대(`$1`)가 **실제로 받은** 자격 줄 — 풀 줄이고 그 임대의 기기에 그 풀이 있을 때만(`credential_presence`). 풀 줄 하나를 여러
/// 기기가 같이 쓰므로 줄의 `operator_id`(첫 기기)로 가리지 않는다. 줄 id 는 서버가 임대에서 읽는다
/// (부르는 쪽은 줄을 고르지 못한다). 키·로컬 줄, 자격이 안 적힌 임대는 줄이 없다.
const LEASE_POOL_ROW: &str = "from secret_turn_lease l          join exec_credential c on c.id = l.credential_id         where l.id = $1::uuid and c.kind = 'pool'           and exists (select 1 from credential_presence p where p.credential_id = c.id and p.operator_id = l.operator_id)";

/// H12-A — 그 임대(`$1`)가 실제로 받은 **로컬** 줄: 기기 없는 로컬(옛 로컬, 여러 기기·에이전트가 같이 쓰는 줄 하나)이거나
/// 그 임대 기기의 기기 로그인 줄일 때만. 표지는 늘 **임대의 기기**(`l.operator_id`)로 적는다 — 공유 줄이라도 다른 기기의 로컬은
/// 막지 않는다(L1 [`super::exec_line_status::limit_hits`]). 풀·키 줄, 자격이 안 적힌 임대는 줄이 없다.
const LEASE_LOCAL_ROW: &str = "from secret_turn_lease l          join exec_credential c on c.id = l.credential_id         where l.id = $1::uuid and c.kind = 'local' and l.operator_id is not null           and (c.operator_id is null or c.operator_id = l.operator_id)";

/// 표지 쓰기의 공통 끝 — 더 늦게 풀리는 표지가 이미 있으면 그 때와 까닭을 둔다.
///
/// `auth`(로그인 없음)는 알린 에이전트에만 걸리고 한도는 그 줄을 쓰는 모두에 걸린다. 한 칸을 같이 쓰므로 서로 지우지 않게 한도가 이긴다 —
/// 한도는 `auth` 를 늘 덮고, 살아 있는 한도는 `auth` 가 덮지 않는다([`mark_login_missing_sql`]).
const MARK_QUOTA_UPSERT: &str = "on conflict (credential_id, operator_id) do update            set reason = case when t.reason <> 'auth' and t.until > excluded.until then t.reason else excluded.reason end,                until = case when t.reason = 'auth' then excluded.until else greatest(t.until, excluded.until) end,                noted_at = now()";

/// 구독 한도 표지 — `$1` 임대 · `$2` 풀리는 때(ms) · `$3` 러너가 그 턴에 실제로 쓴 풀 이름. 이름은 **대조만** 한다 —
/// 임대에 적힌 줄의 풀 이름과 다르면(기동 답과 임대 발급 사이에 표지가 바뀌어 줄이 어긋났다) 적지 않는다. 이름으로 줄을 고르지 않는다.
/// 적은 때는 서버 시각이고, 풀리는 때는 DB 시각으로 다시 본다
/// (지난 때면 적지 않고, 24시간 뒤보다 늦으면 자른다). 더 늦게 풀리는 표지가 이미 있으면 그 때와 까닭을 둔다.
pub fn mark_quota_sql() -> String {
    format!(
        "insert into exec_credential_limit as t (credential_id, operator_id, reason, until, noted_at)          select c.id, l.operator_id, 'quota', least(to_timestamp($2::bigint / 1000.0), now() + interval '24 hours'), now()            {LEASE_POOL_ROW} and c.pool_name = $3 and to_timestamp($2::bigint / 1000.0) > now()          {MARK_QUOTA_UPSERT}"
    )
}

/// H12-A — 로컬 줄의 구독 한도 표지(`$1` 임대 · `$2` 풀리는 때 ms). 러너가 서버 풀 없이(기기 로그인으로) 돈 턴의 알림이다.
/// (줄, 임대 기기)에 적는다 — 풀리는 때 다루기는 [`mark_quota_sql`] 과 같다.
pub fn mark_local_quota_sql() -> String {
    format!(
        "insert into exec_credential_limit as t (credential_id, operator_id, reason, until, noted_at)          select c.id, l.operator_id, 'quota', least(to_timestamp($2::bigint / 1000.0), now() + interval '24 hours'), now()            {LEASE_LOCAL_ROW} and to_timestamp($2::bigint / 1000.0) > now()          {MARK_QUOTA_UPSERT}"
    )
}

/// 로그인이 없는 기기의 로그인 줄을 빼 두는 시간(분). 짧게 둔다 — 그동안 턴은 다음 줄(요금이 드는 키일 수 있다)로 가고, 사람이
/// 로그인하면 곧 돌아와야 한다.
pub const LOGIN_MISSING_MINUTES: i64 = 15;

/// 로그인 없음 표지 — `$1` 임대 하나만 받는다. 줄은 [`mark_local_quota_sql`] 과 같이 임대에서 읽고(로컬 줄만), 표지는 임대의 기기에만
/// 선다. 까닭은 `auth`(마이그레이션 238 이 받는 값)이고 풀리는 때는 서버가 정한다. 살아 있는 다른 표지가 있으면 그것을 둔다 — 그 표지로도
/// 다음 턴은 이 줄을 건너뛴다. 이 표지는 **알린 에이전트와 하네스**에만 걸리므로([`super::cred_tier`]) 임대에 때를 적을 수 있는 살아 있는
/// 임대에만 선다.
pub fn mark_login_missing_sql() -> String {
    format!(
        "insert into exec_credential_limit as t (credential_id, operator_id, reason, until, noted_at) \
         select c.id, l.operator_id, 'auth', now() + interval '{LOGIN_MISSING_MINUTES} minutes', now() \
           {LEASE_LOCAL_ROW} and l.ended_at is null \
         on conflict (credential_id, operator_id) do update \
           set reason = case when t.reason <> 'auth' and t.until > now() then t.reason else excluded.reason end, \
               until = case when t.reason <> 'auth' and t.until > now() then t.until else excluded.until end, \
               noted_at = now()"
    )
}

/// 로그인 없음 표지가 더 쓰는 권한 — 고르기가 「누가 알렸나」를 임대에서 읽는다. [`LEASE_LIMIT_PRIVILEGES`] 도 있어야 한다. 하나라도
/// 없으면 표지를 적지도 읽지도 않는다 — 넘어가지 않고 까닭을 적은 실패로 끝난다.
pub const LOGIN_MISSING_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.operator_id", "SELECT"),
    ("secret_turn_lease.credential_id", "SELECT"),
    ("secret_turn_lease.harness", "SELECT"),
];

static LOGIN_MISSING: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// 로그인 없음 표지를 켠다(프로세스에 한 번) — `main.rs` 가 [`LOGIN_MISSING_PRIVILEGES`] 를 본 뒤 부른다.
pub fn enable_login_missing() {
    let _ = LOGIN_MISSING.set(());
}

/// 로그인 없음 표지를 적고 읽나 — 임대에 알린 때를 적을 수 있을 때만.
pub fn login_missing_on() -> bool {
    LOGIN_MISSING.get().is_some() && lease_limit_enabled()
}

/// 알림이 가리키는 줄 갈래 — 러너가 그 턴에 무엇으로 돌았나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RanOn<'a> {
    /// 서버가 고른 계정 풀(이름은 임대 줄의 풀 이름과 **대조만** 한다).
    Pool(&'a str),
    /// 서버 풀 없이 기기 로그인으로(H12-A) — 임대 줄이 로컬일 때만 적는다.
    Local,
    /// 기기 로그인으로 띄웠는데 로그인이 없었다 — 임대 줄이 로컬일 때만 적는다. `until_ms` 는 보지 않는다.
    NoLogin,
}

static LIMIT_REPORT: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// 한도 알림을 켠다(프로세스에 한 번) — `main.rs` 가 [`LIMIT_REPORT_PRIVILEGES`] 를 본 뒤 부른다.
pub fn enable_limit_report() {
    let _ = LIMIT_REPORT.set(());
}

pub fn limit_report_enabled() -> bool {
    LIMIT_REPORT.get().is_some()
}

/// 구독 한도 알림을 받는다 — 그 임대가 받은 풀(또는 로컬, H12-A) 줄에 표지를 적었으면 `true`.
///
/// 표지 적기([`marks_on`])나 알림([`limit_report_enabled`])이 꺼져 있으면 아무것도 하지 않는다. [`RanOn::Pool`] 이면 임대에 자격이
/// 안 적혔거나 그 줄이 풀이 아니거나, 그 줄의 풀 이름이(러너가 그 턴에 실제로 쓴 풀)과 다르면 적지 않는다. [`RanOn::Local`] 이면
/// 그 줄이 로컬(기기 없는 로컬 또는 그 임대 기기의 로그인 줄)일 때만 (줄, 임대 기기)에 적는다.
///
/// 표지를 적었으면 같은 트랜잭션에서 그 임대 줄에도 때를 적는다([`NOTE_LEASE_LIMIT_SQL`]) — 표지는 이웃 턴의 한도가 덮지만 임대 줄은
/// 제 것만 남는다. 표지가 안 섰으면(줄이 어긋난 알림) 임대 줄에도 적지 않는다.
///
/// `until_ms` 는 [`quota_until`] 을 지난 값이어야 한다.
pub async fn report_quota(
    pool: &sqlx::PgPool,
    lease_id: &str,
    ran_on: RanOn<'_>,
    until_ms: i64,
) -> sqlx::Result<bool> {
    if !limit_report_enabled() || !marks_on() {
        return Ok(false);
    }
    if ran_on == RanOn::NoLogin && !login_missing_on() {
        return Ok(false);
    }
    let mut tx = pool.begin().await?;
    let done = match ran_on {
        RanOn::NoLogin => {
            sqlx::query(sqlx::AssertSqlSafe(mark_login_missing_sql()))
                .bind(lease_id)
                .execute(&mut *tx)
                .await?
        }
        RanOn::Pool(name) => {
            sqlx::query(sqlx::AssertSqlSafe(mark_quota_sql()))
                .bind(lease_id)
                .bind(until_ms)
                .bind(name)
                .execute(&mut *tx)
                .await?
        }
        RanOn::Local => {
            sqlx::query(sqlx::AssertSqlSafe(mark_local_quota_sql()))
                .bind(lease_id)
                .bind(until_ms)
                .execute(&mut *tx)
                .await?
        }
    };
    let marked = done.rows_affected() > 0;
    if marked && lease_limit_enabled() {
        sqlx::query(NOTE_LEASE_LIMIT_SQL)
            .bind(lease_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(marked)
}

/// 「닿지 못함」 표지가 서는 시간 — 다른 기기가 그 부름을 받거나 다음 단계로 넘어가기에 넉넉하고, 끊김이 풀리면 곧 돌아온다.
pub const UNREACHABLE_SECS: i32 = 600;

/// 그 임대(`$1`)가 실제로 받은 **키** 줄을 그 임대의 기기에서만 잠시(`$2` 초) 비켜 둔다. 줄·기기는 서버가 임대에서 읽는다 —
/// 부르는 쪽은 고르지 못한다. 풀·로컬 줄, 자격이 안 적힌 임대면 적지 않는다.
pub const MARK_UNREACHABLE_SQL: &str = "insert into exec_credential_limit as t (credential_id, operator_id, reason, until, noted_at) \
       select c.id, l.operator_id, 'unreachable', now() + make_interval(secs => $2::int), now() \
         from secret_turn_lease l join exec_credential c on c.id = l.credential_id \
        where l.id = $1::uuid and c.kind = 'key' and l.operator_id is not null \
       on conflict (credential_id, operator_id) do update \
         set reason = case when t.until > excluded.until then t.reason else excluded.reason end, \
             until = greatest(t.until, excluded.until), \
             noted_at = now()";

/// 「이 기기에서 모델 서버에 닿지 못했다」는 알림을 받는다 — 그 임대의 키 줄에 표지를 적었으면 `true`. 켜는 조건과 임대 줄에 때를
/// 적는 것은 [`report_quota`] 와 같다(그래야 끝난 임대 뒤 새 임대 하나를 준다).
pub async fn report_unreachable(pool: &sqlx::PgPool, lease_id: &str) -> sqlx::Result<bool> {
    if !limit_report_enabled() || !marks_on() {
        return Ok(false);
    }
    let mut tx = pool.begin().await?;
    let marked = sqlx::query(MARK_UNREACHABLE_SQL)
        .bind(lease_id)
        .bind(UNREACHABLE_SECS)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    if marked && lease_limit_enabled() {
        sqlx::query(NOTE_LEASE_LIMIT_SQL)
            .bind(lease_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(marked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_tags_round_trip_and_unknown_is_none() {
        for l in [Limit::Quota, Limit::Unreachable] {
            assert_eq!(Limit::from_tag(l.tag()), Some(l));
        }
        assert_eq!(Limit::from_tag("key_cap"), None);
        assert_eq!(Limit::from_tag("auth"), None);
        assert_eq!(Limit::from_tag(""), None);
    }

    #[test]
    fn reported_until_must_be_ahead_and_is_cut_at_a_day() {
        let now = 1_800_000_000_000_i64;
        assert_eq!(quota_until(now, now), None);
        assert_eq!(quota_until(now, now - 1), None);
        assert_eq!(quota_until(now, 0), None);
        assert_eq!(quota_until(now, i64::MIN), None);
        assert_eq!(quota_until(now, now + 1), Some(now + 1));
        assert_eq!(
            quota_until(now, now + QUOTA_MAX_MS),
            Some(now + QUOTA_MAX_MS)
        );
        assert_eq!(
            quota_until(now, now + QUOTA_MAX_MS + 1),
            Some(now + QUOTA_MAX_MS)
        );
        assert_eq!(quota_until(now, i64::MAX), Some(now + QUOTA_MAX_MS));
    }

    #[test]
    fn quota_mark_names_its_row_from_the_lease_only() {
        let sql = mark_quota_sql();
        // 줄은 임대에서 읽는다 — 풀 줄이고 그 임대의 기기에 그 풀이 있을 때만이다(줄에 적힌 첫 기기로 가리지 않는다).
        assert!(sql.contains("join exec_credential c on c.id = l.credential_id"));
        assert!(sql.contains("l.id = $1::uuid and c.kind = 'pool'"));
        assert!(sql.contains(
            "from credential_presence p where p.credential_id = c.id and p.operator_id = l.operator_id"
        ));
        assert!(!sql.contains("c.operator_id"));
        // 러너가 쓴 풀 이름은 대조만 한다 — 줄을 고르는 조건(`l.credential_id`)은 그대로다.
        assert!(sql.contains("and c.pool_name = $3 and to_timestamp("));
        assert!(!sql.contains("$4"));
        assert!(sql.contains("select c.id, l.operator_id, 'quota', least("));
        // 표지는 (자격, 기기) 단위다(X1) — 임대의 기기를 적는다.
        assert!(sql.contains("on conflict (credential_id, operator_id)"));
        assert!(sql.contains("now() + interval '24 hours'), now()"));
        assert!(sql.contains("to_timestamp($2::bigint / 1000.0) > now()"));
        assert!(sql.contains("else greatest(t.until, excluded.until) end"));
        assert!(sql.contains("noted_at = now()"));
        assert!(!sql.to_ascii_lowercase().contains("delete"));
        assert!(
            LIMIT_REPORT_PRIVILEGES
                .iter()
                .chain(LIMIT_MARK_PRIVILEGES)
                .all(|(_, p)| ["SELECT", "INSERT", "UPDATE"].contains(p))
        );
    }

    #[test]
    fn login_missing_mark_takes_only_the_lease_and_is_short() {
        let sql = mark_login_missing_sql();
        assert!(sql.contains("l.id = $1::uuid and c.kind = 'local' and l.operator_id is not null"));
        assert!(
            sql.contains(
                "select c.id, l.operator_id, 'auth', now() + interval '15 minutes', now()"
            )
        );
        assert!(!sql.contains("$2"));
        assert!(sql.contains("and l.ended_at is null"));
    }

    #[test]
    fn local_quota_mark_is_per_lease_device_and_names_its_row_from_the_lease_only() {
        let sql = mark_local_quota_sql();
        // H12-A — 로컬 줄만: 기기 없는 로컬(공유 줄) 또는 그 임대 기기의 로그인 줄. 묶는 값은 임대와 때 둘뿐이다.
        assert!(sql.contains("join exec_credential c on c.id = l.credential_id"));
        assert!(sql.contains("l.id = $1::uuid and c.kind = 'local' and l.operator_id is not null"));
        assert!(sql.contains("(c.operator_id is null or c.operator_id = l.operator_id)"));
        assert!(!sql.contains("$3"));
        // 표지는 늘 임대의 기기에 선다 — 공유 줄이라도 다른 기기의 로컬을 막지 않는다(L1).
        assert!(sql.contains("select c.id, l.operator_id, 'quota', least("));
        assert!(sql.contains("on conflict (credential_id, operator_id)"));
        assert!(sql.contains("to_timestamp($2::bigint / 1000.0) > now()"));
        assert!(sql.contains("else greatest(t.until, excluded.until) end"));
        assert!(!sql.contains("c.kind = 'pool'"));
        assert!(!sql.to_ascii_lowercase().contains("delete"));
    }
}
