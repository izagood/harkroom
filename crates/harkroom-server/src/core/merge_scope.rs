//! MG3 — 범위 줄(「이 범위 안 머지」 사전 허락)의 카드·쓰기·회수.
//!
//! 자동 진행이 켜진 스레드에서 계획 관리자가 카드를 청하고, **에이전트 소유자**가 사람 세션으로 누르면 그 스레드 위임장에
//! `mandate_line`(cap `merge`, `via = 'scope'`) 한 줄이 선다. 자동 진행이 꺼지면 같은 tx 에서 회수한다.
//!
//! 이 판에서 줄은 **머지를 열지 않는다** — 머지 판정의 후보에서 `via = 'scope'` 를 뺀다([`super::mandate_line_match`]).
//! 켬 갈래(게이트·횟수 예약·포크 PR 과 base 확인)는 뒤 PR 몫이다.
//!
//! 줄에 고정하는 것([`Limits`]): 스레드 · 에이전트(줄의 `agent_ids`) · 기한(길어도 [`MAX_DAYS`]일) · 횟수(단계 수 × 2, 상한
//! [`MAX_USES`]) · 필요한 게이트 · 자동 진행 회차(켠 시각) · base 브랜치. `ciOverride` 는 싣지 않는다.
use serde_json::{Value, json};

// 스위치는 검토 판정 기록과 같은 값이다(`review_verdict::SWITCH_ENV`). `off`(기본)면 카드가 서지 않고 회수도 돌지 않는다.
// 기동 때 한 번 읽는다 — 값을 바꾸면 서버를 다시 띄워야 한다.
/// 범위 카드를 받는 저장소 owner 목록(쉼표). 비었거나 꼴이 틀리면 아무 저장소도 받지 않는다(허용 방식만).
pub const OWNERS_ENV: &str = "HARKROOM_MERGE_SCOPE_OWNERS";
/// 줄의 `via`.
pub const VIA: &str = "scope";
/// 기한 상한(일).
pub const MAX_DAYS: i64 = 7;
/// 횟수 상한.
pub const MAX_USES: i64 = 40;
/// 기본 게이트 — 서버 검토 기록의 게이트 이름.
pub const DEFAULT_GATES: &[&str] = &["security"];

pub use super::review_verdict::{Mode, mode, parse_mode};

/// 허용 owner 목록. 한 칸이라도 꼴이 틀리면 통째로 빈다(덜 여는 쪽).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Owners(Vec<String>);

fn owner_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=100).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|&c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
}

impl Owners {
    pub fn parse(v: Option<&str>) -> Owners {
        let Some(v) = v.map(str::trim).filter(|s| !s.is_empty()) else {
            return Owners::default();
        };
        let mut out = Vec::new();
        for part in v.split(',') {
            let o = part.trim().to_ascii_lowercase();
            if !owner_ok(&o) {
                return Owners::default();
            }
            if !out.contains(&o) {
                out.push(o);
            }
        }
        Owners(out)
    }

    /// 지금 값 — DB(`workspace_profile.merge_scope_owners`, ⑤-a) 가 있으면 그것, 없으면 env.
    pub fn from_env() -> Owners {
        let snap = super::workspace_limits::snapshot();
        Owners::parse(super::workspace_limits::text_or_env(
            snap.ws.merge_scope_owners.as_deref(),
            crate::env_once::get(&crate::env_once::MERGE_SCOPE_OWNERS),
        ))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `scope` 는 [`exact_scope`] 가 돌려준 `repo:owner/name`.
    pub fn allows(&self, scope: &str) -> bool {
        scope
            .strip_prefix("repo:")
            .and_then(|s| s.split_once('/'))
            .is_some_and(|(owner, _)| self.0.iter().any(|o| o == owner))
    }
}

/// 저장소 하나의 정확한 이름만 — `repo:owner/name`. 조직 전체(`owner/*`)·별표·빈 칸은 받지 않는다.
pub fn exact_scope(repo: &str) -> Option<String> {
    if repo.contains('*') {
        return None;
    }
    super::merge_approval_peek::repo_scope(repo)
}

/// 횟수 = 범위 단계 수 × 2, 1 이상 [`MAX_USES`] 이하. 범위가 비었으면 줄을 세우지 않는다(`None`).
pub fn uses_for(steps: usize) -> Option<i64> {
    if steps == 0 {
        return None;
    }
    Some((steps as i64).saturating_mul(2).min(MAX_USES))
}

/// 줄의 `limits` 에 고정하는 값.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits<'a> {
    /// 기한 ISO — 켠 시각 + [`MAX_DAYS`]일을 넘지 않는다(DB 가 계산해 넘긴다).
    pub until: &'a str,
    pub uses: i64,
    /// 스레드 머리 글 id — 임대의 스레드가 다르면 맞지 않는 줄이다.
    pub thread: &'a str,
    /// 자동 진행 회차 — 켠 시각 ISO. 다시 켠 자동 진행은 다른 회차다.
    pub auto_at: &'a str,
    /// 끝점(단계·그룹 id) — 감사 표시용.
    pub auto_until: &'a str,
    pub gates: &'a [&'a str],
    /// 머지 대상 브랜치. 다르면 맞지 않는 줄이다.
    pub base: &'a str,
}

impl Limits<'_> {
    /// 저장 꼴. `ciOverride`·`pr`·`head` 는 없다.
    pub fn json(&self) -> Value {
        json!({
            "until": self.until, "uses": self.uses, "thread": self.thread,
            "autoAt": self.auto_at, "autoUntil": self.auto_until,
            "gates": self.gates, "base": self.base, "scope": true,
        })
    }
}

/// 회수가 쓰는 권한 — homelab GRANT 와 같아야 한다. 스위치를 `shadow`·`on` 으로 올리기 전에 있어야 한다.
pub const REVOKE_PRIVILEGES: &[(&str, &str)] = &[
    ("mandate_line.id", "SELECT"),
    ("mandate_line.via", "SELECT"),
    ("mandate_line.limits", "SELECT"),
    ("mandate_line.revoked_at", "SELECT"),
    ("mandate_line.revoked_at", "UPDATE"),
    ("audit_log", "INSERT"),
];

static REVOKE_CORE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 회수 칸([`REVOKE_PRIVILEGES`])이 다 있는가 — 기동 때 [`crate::core::decide_scope::check_scope_core`] 가 정한다.
/// 거짓이면 줄도 서지 않는다(승인이 같은 값을 본다) — 회수할 것이 없고, 칸 없는 운영에서 자동 진행 끄기를 깨지 않는다.
pub fn revoke_core_on() -> bool {
    REVOKE_CORE.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_revoke_core(on: bool) {
    REVOKE_CORE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// 그 스레드의 살아 있는 범위 줄을 모두 회수한다(부분 색인 `mandate_line_scope_live_idx`).
pub const REVOKE_SQL: &str = "update mandate_line set revoked_at = now() \
      where via = 'scope' and revoked_at is null and limits->>'thread' = $1 returning id::text";
const REVOKE_AUDIT_SQL: &str = "insert into audit_log (action, actor_id, target, detail) \
     values ('mandate.line.revoked', $1::uuid, $2, $3::jsonb)";

/// 자동 진행이 꺼지는 tx 안에서 부른다 — 끄기와 회수가 같이 커밋되거나 같이 되돌아간다. 회수한 줄 수를 돌려준다.
///
/// 스위치가 꺼져 있거나 회수 칸이 없으면 아무것도 하지 않는다(그때는 줄도 서지 않으니 회수할 것이 없고, GRANT 가 없는 운영에서 끄기를 깨지 않는다).
/// 켰다가 끈 뒤 남은 줄은 회차(`autoAt`)가 달라 다시 켠 자동 진행에 맞지 않는다 — 판정이 회차를 견준다(켬 PR).
/// `actor` 는 끈 계정(서버 루프가 껐으면 `None`), `reason` 은 감사에 남는 까닭이다.
pub async fn revoke_for_thread(
    conn: &mut sqlx::PgConnection,
    root: &str,
    actor: Option<&str>,
    reason: &str,
) -> sqlx::Result<usize> {
    if !revoke_armed() {
        return Ok(0);
    }
    revoke_now(conn, root, actor, reason).await
}

/// 회수가 도는가 — 스위치가 `off` 가 아니고 회수 칸이 있다.
pub fn revoke_armed() -> bool {
    mode() != Mode::Off && revoke_core_on()
}

/// [`revoke_for_thread`] 의 몸통 — 스위치를 보지 않는다(시험이 직접 부른다).
pub async fn revoke_now(
    conn: &mut sqlx::PgConnection,
    root: &str,
    actor: Option<&str>,
    reason: &str,
) -> sqlx::Result<usize> {
    let ids: Vec<String> = sqlx::query_scalar(REVOKE_SQL)
        .bind(root)
        .fetch_all(&mut *conn)
        .await?;
    for id in &ids {
        let detail = json!({ "lineId": id, "via": VIA, "thread": root, "reason": reason });
        sqlx::query(REVOKE_AUDIT_SQL)
            .bind(actor)
            .bind(format!("mandate_line:{id}"))
            .bind(detail.to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(ids.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_are_allow_only() {
        assert!(Owners::parse(None).is_empty());
        assert!(Owners::parse(Some("  ")).is_empty());
        let o = Owners::parse(Some("Acme, widgets-co"));
        assert!(o.allows("repo:acme/web"));
        assert!(o.allows("repo:widgets-co/x"));
        assert!(!o.allows("repo:acmee/web"));
        assert!(!o.allows("repo:other/acme"));
        assert!(!o.allows("acme/web"));
        // 한 칸이라도 틀리면 통째로 빈다.
        assert!(Owners::parse(Some("acme,*")).is_empty());
        assert!(Owners::parse(Some("acme,,x")).is_empty());
        assert!(Owners::parse(Some("acme/web")).is_empty());
    }

    #[test]
    fn scope_is_one_exact_repo() {
        assert_eq!(exact_scope(" Acme/Web "), Some("repo:acme/web".into()));
        assert_eq!(exact_scope("acme/*"), None);
        assert_eq!(exact_scope("*/web"), None);
        assert_eq!(exact_scope("acme"), None);
        assert_eq!(exact_scope("acme/web/x"), None);
        assert_eq!(exact_scope("repo:acme/web"), None);
    }

    #[test]
    fn uses_are_capped() {
        assert_eq!(uses_for(0), None);
        assert_eq!(uses_for(1), Some(2));
        assert_eq!(uses_for(19), Some(38));
        assert_eq!(uses_for(20), Some(40));
        assert_eq!(uses_for(1000), Some(40));
    }

    #[test]
    fn limits_never_carry_ci_override() {
        let l = Limits {
            until: "2026-01-08T00:00:00.000Z",
            uses: 4,
            thread: "t",
            auto_at: "2026-01-01T00:00:00.000Z",
            auto_until: "s3",
            gates: DEFAULT_GATES,
            base: "main",
        }
        .json();
        let mut keys: Vec<&str> = l.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "autoAt",
                "autoUntil",
                "base",
                "gates",
                "scope",
                "thread",
                "until",
                "uses"
            ]
        );
    }
}
