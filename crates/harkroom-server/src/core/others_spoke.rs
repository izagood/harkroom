//! 턴이 도는 사이 그 스레드에 **시킨 사람 아닌 사람**의 글이 섰는지 턴 끝에 적는다 — 기록만 한다(소유자 결정 2026-12-27).
//!
//! - 자리: 턴 끝 판정 뒤([`super::turn_end_judge`] 의 `follow`). 그 판정이 돌지 않은 턴(끝내기 없이 만료 · 줄이 넘침)은 여기에도 없다.
//! - 측정 [`KIND_OTHERS_SPOKE`] 한 줄: `value` 는 글 수, `ref_id` 는 임대 id, `detail` 은 [`Seen::detail`]. 글이 없으면 적지 않는다 —
//!   분모는 같은 자리의 `turn.judged` 다.
//! - 시킨 사람은 권한용 일의 뿌리를 시킨 사람, 없으면 계산해 둔 시킨 사람([`super::principal_shadow`])이다. 둘 다 없으면 사람의 글을 모두 세고
//!   `asker` 를 `unknown` 으로 적는다.
//! - 창은 임대가 선 뒤부터 끝날 때까지다. 같은 원인으로 다시 받은 임대는 앞 임대가 끝난 때부터 세어, 글 하나를 두 번 세지 않는다.
//! - 지운 글도 센다(턴이 읽었을 수 있다). 카드의 답은 글이 아니라 세지 않는다.
//! - 임대가 서기 전에 선 글과, 앞서 선 글을 도는 사이 고친 것은 세지 않는다 — 줄이 없다고 끼어든 글이 없었다는 증거는 아니다.
//! - 본문·이름은 싣지 않는다 — id 와 수뿐이다. 실패는 로그 한 줄(오류 종류만)로 삼킨다.
use super::turn_end_judge::Judged;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};

pub const KIND_OTHERS_SPOKE: &str = "turn.others_spoke";

/// 한 줄에 싣는 글 id 수 상한 — 수(`value`)는 상한 없이 센다.
pub const IDS_MAX: i32 = 20;

/// 읽는 권한 — 전부 SELECT 다. 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("secret_turn_lease.auth_work_id", "SELECT"),
    ("secret_turn_lease.shadow_principal_id", "SELECT"),
    ("auth_work.id", "SELECT"),
    ("auth_work.requester_account_id", "SELECT"),
    ("message", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
];

static ON: AtomicBool = AtomicBool::new(false);

/// 기록을 켠다 — [`PRIVILEGES`] 를 확인한 뒤 부른다.
pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

/// 끝난 임대 `$1`(에이전트 `$2` 의 것)의 창에 선 다른 사람의 글 — 시킨 사람을 찾은 길, 글 수, 글쓴이 수, 앞선 글 id `$3` 개까지.
/// 임대가 없거나 남의 것이거나 아직 안 끝났으면 0줄.
pub const SQL: &str = "with t as (\
       select l.thread_root_id, coalesce(k.requester_account_id, l.shadow_principal_id) as asked, \
              case when k.requester_account_id is not null then 'work' \
                   when l.shadow_principal_id is not null then 'asker' else 'unknown' end as via, \
              coalesce((select max(p.ended_at) from secret_turn_lease p \
                         where p.agent_id = l.agent_id and p.cause_message_id = l.cause_message_id \
                           and p.id <> l.id and p.created_at < l.created_at), l.created_at) as since, \
              least(l.ended_at, l.expires_at) as until \
         from secret_turn_lease l left join auth_work k on k.id = l.auth_work_id \
        where l.id = $1::uuid and l.agent_id = $2::uuid and (l.ended_at is not null or l.expires_at <= now())) \
     select t.via, count(o.id)::int8, count(distinct o.author_id)::int8, \
            coalesce((array_agg(o.id::text order by o.seq) filter (where o.id is not null))[1:$3::int], '{}') \
       from t left join lateral (\
              select m.id, m.author_id, m.seq from message m join account a on a.id = m.author_id and a.kind = 'human' \
               where m.thread_root_id = t.thread_root_id and m.kind = 'user' \
                 and m.author_id is distinct from t.asked and m.created_at > t.since and m.created_at <= t.until) o on true \
      group by t.via";

/// 턴 하나에서 읽은 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// 시킨 사람을 찾은 길 — `work`(일의 뿌리) · `asker`(임대에 계산해 둔 값) · `unknown`(모름).
    pub asker: String,
    pub posts: i64,
    pub authors: i64,
    pub ids: Vec<String>,
}

impl Seen {
    pub fn detail(&self) -> Value {
        json!({ "asker": self.asker, "authors": self.authors, "messageIds": self.ids })
    }
}

pub async fn read(pool: &PgPool, lease: &str, agent: &str) -> sqlx::Result<Option<Seen>> {
    let row: Option<(String, i64, i64, Vec<String>)> = sqlx::query_as(SQL)
        .bind(lease)
        .bind(agent)
        .bind(IDS_MAX)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(asker, posts, authors, ids)| Seen {
        asker,
        posts,
        authors,
        ids,
    }))
}

/// 턴 끝 판정 뒤에 부른다. `late` 가 `resync` 면 이미 적은 턴을 다시 판정한 것이라 적지 않는다.
pub async fn after_judged(
    pool: &PgPool,
    agent: &str,
    lease: &str,
    j: &Judged,
    late: Option<&'static str>,
) {
    if !ON.load(Ordering::Relaxed) || late == Some("resync") {
        return;
    }
    let seen = match read(pool, lease, agent).await {
        Ok(Some(s)) if s.posts > 0 => s,
        Ok(_) => return,
        Err(e) => {
            eprintln!("others spoke: skipped ({})", crate::db_trace::kind(&e));
            return;
        }
    };
    super::measure::record(super::measure::Event {
        kind: KIND_OTHERS_SPOKE,
        account_id: Some(agent.to_owned()),
        channel_id: Some(j.channel_id.clone()),
        thread_root_id: Some(j.thread_root_id.clone()),
        ref_id: Some(lease.to_owned()),
        value: Some(seen.posts),
        detail: Some(seen.detail()),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reads_and_carries_no_body() {
        assert!(PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
        assert!(!SQL.contains("for update") && !SQL.contains("body"));
        let d = Seen {
            asker: "work".into(),
            posts: 1,
            authors: 1,
            ids: vec!["m".into()],
        }
        .detail();
        let mut keys: Vec<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["asker", "authors", "messageIds"]);
    }
}
