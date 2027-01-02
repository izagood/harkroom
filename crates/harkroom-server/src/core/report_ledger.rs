//! 처음 요청한 스레드와 보고 장부(마이그레이션 307) — 스위치 `HARKROOM_REPORT_LEDGER`(기본 꺼짐). **적기만** 한다: 깨움·보고처·글은 이 기록을
//! 읽지 않는다.
//!
//! - 처음 요청한 스레드([`opened`]): 위임 행을 만든 바로 뒤, 같은 트랜잭션의 저장점 안에서 정해 적는다. 순서는
//!   ① 원인 글이 내가 넘기거나 받은 위임 글이면 그 위임에서 복사 → ② 원인 글이 사람이 쓴 글이면 그 스레드와 그 사람 →
//!   ③ 이 턴의 임대에 적힌 위임([`super::delegation_thread`])에서 복사 → ④ 이 턴의 권한용 일([`super::wake_origin`])의 뿌리, 곧 사람이 처음
//!   시킨 글의 스레드와 그 사람(`origin_via` 는 `work`) → ⑤ 작업 스레드를 대신 적고 까닭([`Miss`])을 남긴다.
//!   앞 위임이 처음 스레드를 모르면 그 값을 복사하기 전에 ④ 를 먼저 본다 — 한 번 끊긴 사슬이 거기서 다시 이어진다.
//!   ④ 는 그 일의 담당이 나일 때만 쓴다. 일은 정확히 아는 때만 적히므로(예약·카드 답·PR 소식·위임의 결말) 짐작이 섞이지 않는다.
//!   보고처([`super::call_report_to`])와 달리 앞 위임의 값을 그대로 복사하므로 몇 번을 넘겨도 처음 값이 남는다.
//! - 대신 적은 값을 복사하면 까닭은 [`Miss::Inherited`] 다 — 까닭이 빈 줄만 「찾았다」로 센다.
//! - 자동화 글은 승인한 사람의 글로 서므로 ② 로 잡힌다.
//! - 의무(`report_duty`)는 위임마다 하나, 소식(`report_news`)은 위임의 결말마다 하나다. 의무를 닫는 길은 모두
//!   [`super::turn_settle`] 의 `sync_open` 을 지나므로 소식은 거기서만 적는다([`settled`]). 켜기 전에 선 위임은 의무가 없어 소식도 적지 않는다.
//! - 실패는 저장점까지만 되돌리고 로그 한 줄(오류 종류만)로 삼킨다. 위임과 닫기는 그대로 된다.
use sqlx::{Connection, PgConnection};
use std::sync::atomic::{AtomicBool, Ordering};

/// 이 기록이 쓰는 권한(글 쓰기 풀). 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("team_delegation.origin_channel_id", "UPDATE"),
    ("team_delegation.origin_root_id", "UPDATE"),
    ("team_delegation.origin_requester_id", "UPDATE"),
    ("team_delegation.origin_via", "UPDATE"),
    ("team_delegation.origin_miss", "UPDATE"),
    ("team_delegation_item", "SELECT"),
    ("message", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("wake", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("secret_turn_lease.delegation_id", "SELECT"),
    ("report_duty", "SELECT"),
    ("report_duty", "INSERT"),
    ("report_duty.settled_at", "UPDATE"),
    ("report_news", "SELECT"),
    ("report_news", "INSERT"),
    ("report_news.next_delegation_id", "UPDATE"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 지금 적는가 — 권한이 있고 스위치가 `on` 일 때만.
pub fn on() -> bool {
    READY.load(Ordering::Relaxed) && super::switches::read(&super::switches::REPORT_LEDGER) == "on"
}

/// 처음 요청한 스레드를 모르는 까닭(`team_delegation.origin_miss`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Miss {
    /// 이 턴의 원인 글을 모른다.
    NoCause,
    /// 원인 글의 행이 없다.
    CauseGone,
    /// 이 턴의 살아 있는 임대가 없다.
    NoLease,
    /// 원인 글의 깨움에 위임이 여럿이라 임대의 위임 id 가 비었다.
    ManyDelegations,
    /// 예약 줄로 깬 턴인데 임대에 위임 id 가 없다.
    WakeLine,
    /// 카드(답·닫힘)로 깬 턴인데 임대에 위임 id 가 없다.
    Card,
    /// 그 밖의 글(에이전트의 글·서버 줄)로 깬 턴인데 임대에 위임 id 가 없다.
    OtherPost,
    /// 임대의 위임이 내가 넘기거나 받은 것이 아니다.
    NotMine,
    /// 앞 위임을 찾았지만 거기에 적힌 값이 없다(켜기 전에 선 위임 · 기록 실패).
    ParentUnrecorded,
    /// 앞 위임이 대신 적은 값을 복사했다.
    Inherited,
}

impl Miss {
    pub const fn as_str(self) -> &'static str {
        match self {
            Miss::NoCause => "no_cause",
            Miss::CauseGone => "cause_gone",
            Miss::NoLease => "no_lease",
            Miss::ManyDelegations => "many_delegations",
            Miss::WakeLine => "wake_line",
            Miss::Card => "card",
            Miss::OtherPost => "other_post",
            Miss::NotMine => "not_mine",
            Miss::ParentUnrecorded => "parent_unrecorded",
            Miss::Inherited => "inherited",
        }
    }
}

/// 위임 행에 적을 값.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    channel: String,
    root: String,
    requester: Option<String>,
    via: &'static str,
    miss: Option<Miss>,
}

/// 원인 글 `$1` — 채널, 스레드 머리, 글쓴이, 글 종류, 사람이 썼나, 카드인가.
const CAUSE_SQL: &str = "select m.channel_id::text, coalesce(m.thread_root_id, m.id)::text, m.author_id::text, m.kind, \
            coalesce(a.kind = 'human', false), coalesce(m.meta ? 'ask', false) \
       from message m left join account a on a.id = m.author_id where m.id = $1::uuid";

/// 앞 위임에서 복사할 칸 — `$1` 나. 내가 넘겼거나 받은 위임만 본다.
macro_rules! parent_sql {
    ($which:literal) => {
        concat!(
            "select d.origin_channel_id::text, d.origin_root_id::text, d.origin_requester_id::text, d.origin_miss \
               from team_delegation d \
              where (d.lead_account_id = $1::uuid or exists (select 1 from team_delegation_item i \
                        where i.delegation_id = d.id and i.delegate_account_id = $1::uuid)) and ",
            $which
        )
    };
}

/// `$2` 는 위임 글 id.
const PARENT_BY_MESSAGE_SQL: &str =
    parent_sql!("d.message_id = $2::uuid order by d.created_at, d.id limit 1");
/// `$2` 는 위임 id.
const PARENT_BY_ID_SQL: &str = parent_sql!("d.id = $2::uuid");

/// 에이전트 `$1` 이 원인 글 `$2` 로 받은 턴의 살아 있는 임대 — 적힌 위임 id 와, 그 글의 깨움에 찍힌 서로 다른 위임 수.
const LEASE_SQL: &str = "select l.delegation_id::text, (select count(distinct w.delegation_id) from wake w \
              where w.account_id = $1::uuid and w.message_id = $2::uuid) \
       from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and l.ended_at is null and l.expires_at > now()";

const WRITE_ORIGIN_SQL: &str = "update team_delegation set origin_channel_id = $2::uuid, origin_root_id = $3::uuid, \
            origin_requester_id = $4::uuid, origin_via = $5, origin_miss = $6 where id = $1::uuid";

/// 위임 `$1` 들의 끝난 담당마다 소식 한 줄. `$2` 는 넘긴 쪽이 멈춰서 닫혔는가. 담당의 글로 끝난 뒤 넘긴 쪽이 「받음」으로 닫은 것은
/// 새 소식이 아니다(`closed_by_message_id` 가 남아 있다). 멈춤은 담당마다 한 번만 적는다.
const NEWS_SQL: &str = "insert into report_news (delegation_id, kind, subject, message_id) \
     select x.delegation_id, x.kind, x.subject, x.message_id \
       from (select i.delegation_id, i.delegate_account_id::text as subject, i.closed_by_message_id as message_id, \
                    case i.outcome when 'reported' then 'reported' when 'done' then 'reported' \
                      when 'failed' then 'failed' when 'timeout' then 'timeout' \
                      when 'canceled' then case when $2 then 'lead_stopped' else 'stopped' end \
                      when 'closed' then case i.closed_reason when 'superseded' then 'superseded' \
                        when 'idle' then 'expired' when 'max_age' then 'expired' \
                        when 'delegator_close' then case when i.closed_by_message_id is null then 'lead_closed' end end \
                    end as kind \
               from team_delegation_item i join report_duty r on r.delegation_id = i.delegation_id \
              where i.delegation_id = any($1::uuid[])) x \
      where x.kind is not null \
        and not (x.kind in ('stopped', 'lead_stopped') and exists (select 1 from report_news n \
               where n.delegation_id = x.delegation_id and n.subject = x.subject and n.kind in ('stopped', 'lead_stopped'))) \
     on conflict on constraint report_news_once do nothing";

const SETTLED_SQL: &str = "update report_duty r set settled_at = now() \
      where r.delegation_id = any($1::uuid[]) and r.settled_at is null \
        and not exists (select 1 from team_delegation_item i where i.delegation_id = r.delegation_id and i.outcome is null)";

const NEXT_SQL: &str = "update report_news set next_delegation_id = $2::uuid \
      where delegation_id = any($1::uuid[]) and kind = 'superseded' and subject = lower($3)";

type Copied = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// 찾은 앞 위임의 값을 옮긴다. 적힌 값이 없으면 까닭만.
fn copied(row: Copied, via: &'static str) -> Result<Origin, Miss> {
    let (Some(channel), Some(root), requester, miss) = row else {
        return Err(Miss::ParentUnrecorded);
    };
    Ok(Origin {
        channel,
        root,
        requester,
        via,
        miss: miss.map(|_| Miss::Inherited),
    })
}

/// 임대에 위임 id 가 없을 때의 까닭.
fn unlinked(wake_delegations: i64, kind: &str, card: bool) -> Miss {
    if wake_delegations > 1 {
        Miss::ManyDelegations
    } else if kind == "wake" {
        Miss::WakeLine
    } else if card {
        Miss::Card
    } else {
        Miss::OtherPost
    }
}

/// 처음 요청한 스레드를 찾는다. 원인 글과 앞 위임으로 못 찾으면 이 턴의 일 `work` 의 뿌리에서 찾는다. 그래도 못 찾으면 까닭.
async fn find(
    conn: &mut PgConnection,
    me: &str,
    cause: Option<&str>,
    work: Option<&str>,
) -> Result<Result<Origin, Miss>, sqlx::Error> {
    let got = by_cause(&mut *conn, me, cause).await?;
    if matches!(&got, Ok(o) if o.miss.is_none()) {
        return Ok(got);
    }
    let Some(work) = work else {
        return Ok(got);
    };
    Ok(
        match super::wake_origin::first_thread(conn, me, work).await {
            Some((channel, root, requester)) => Ok(Origin {
                channel,
                root,
                requester: Some(requester),
                via: "work",
                miss: None,
            }),
            None => got,
        },
    )
}

/// 원인 글과 앞 위임으로만 찾는다.
async fn by_cause(
    conn: &mut PgConnection,
    me: &str,
    cause: Option<&str>,
) -> Result<Result<Origin, Miss>, sqlx::Error> {
    let Some(cause) = cause.filter(|c| super::msg_read::is_uuid(c)) else {
        return Ok(Err(Miss::NoCause));
    };
    let parent: Option<Copied> = sqlx::query_as(PARENT_BY_MESSAGE_SQL)
        .bind(me)
        .bind(cause)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(p) = parent {
        return Ok(copied(p, "delegation"));
    }
    let row: Option<(String, String, Option<String>, String, bool, bool)> =
        sqlx::query_as(CAUSE_SQL)
            .bind(cause)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((channel, root, author, kind, human, card)) = row else {
        return Ok(Err(Miss::CauseGone));
    };
    // 서버 줄(`system`)의 글쓴이는 그 줄을 일으킨 계정일 뿐이라 사람이어도 요청으로 보지 않는다.
    if human && kind == "user" {
        return Ok(Ok(Origin {
            channel,
            root,
            requester: author,
            via: "human",
            miss: None,
        }));
    }
    let lease: Option<(Option<String>, i64)> = sqlx::query_as(LEASE_SQL)
        .bind(me)
        .bind(cause)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((delegation, stamped)) = lease else {
        return Ok(Err(Miss::NoLease));
    };
    let Some(delegation) = delegation else {
        return Ok(Err(unlinked(stamped, &kind, card)));
    };
    let parent: Option<Copied> = sqlx::query_as(PARENT_BY_ID_SQL)
        .bind(me)
        .bind(&delegation)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(match parent {
        Some(p) => copied(p, "lease"),
        None => Err(Miss::NotMine),
    })
}

async fn opened_in(
    conn: &mut PgConnection,
    delegation: &str,
    me: &str,
    cause: Option<&str>,
    work: Option<&str>,
    channel: &str,
    thread: &str,
) -> Result<(), sqlx::Error> {
    let o = find(&mut *conn, me, cause, work)
        .await?
        .unwrap_or_else(|miss| Origin {
            channel: channel.to_owned(),
            root: thread.to_owned(),
            requester: None,
            via: "work_thread",
            miss: Some(miss),
        });
    sqlx::query(WRITE_ORIGIN_SQL)
        .bind(delegation)
        .bind(&o.channel)
        .bind(&o.root)
        .bind(o.requester.as_deref())
        .bind(o.via)
        .bind(o.miss.map(Miss::as_str))
        .execute(&mut *conn)
        .await?;
    sqlx::query("insert into report_duty (delegation_id) values ($1::uuid)")
        .bind(delegation)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn settled_in(
    conn: &mut PgConnection,
    delegations: &[String],
    lead_stopped: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(NEWS_SQL)
        .bind(delegations)
        .bind(lead_stopped)
        .execute(&mut *conn)
        .await?;
    sqlx::query(SETTLED_SQL)
        .bind(delegations)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// 저장점을 맺는다 — 실패했으면 그 안의 것만 되돌리고 로그 한 줄. 값·id 는 남기지 않는다.
pub(crate) async fn finish(
    sp: sqlx::Transaction<'_, sqlx::Postgres>,
    what: &str,
    done: Result<(), sqlx::Error>,
) {
    let ended = match done {
        Ok(()) => sp.commit().await,
        Err(e) => {
            let _ = sp.rollback().await;
            Err(e)
        }
    };
    if let Err(e) = ended {
        eprintln!(
            "report ledger: {what} skipped ({})",
            crate::db_trace::kind(&e)
        );
    }
}

/// 갓 만든 위임 `delegation`(넘긴 쪽 `me`, 작업 스레드 `channel`·`thread`)에 처음 요청한 스레드를 적고 보고 의무를 연다. `cause` 는
/// 오퍼레이터가 확인한 이 턴의 원인 글이고 `work` 는 이 턴의 임대에 적힌 권한용 일이다. 꺼져 있으면 아무 문장도 돌지 않는다.
pub(crate) async fn opened(
    conn: &mut PgConnection,
    delegation: &str,
    me: &str,
    cause: Option<&str>,
    work: Option<&str>,
    channel: &str,
    thread: &str,
) {
    if !on() {
        return;
    }
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("report ledger: open skipped (savepoint)");
        return;
    };
    let done = opened_in(&mut sp, delegation, me, cause, work, channel, thread).await;
    finish(sp, "open", done).await;
}

/// 방금 담당의 의무가 닫혔을 수 있는 위임들의 소식을 적는다. 아직 열린 담당은 건너뛴다. `lead_stopped` 는 넘긴 쪽이 멈춰서 닫혔는가.
pub(crate) async fn settled(conn: &mut PgConnection, delegations: &[String], lead_stopped: bool) {
    if !on() || delegations.is_empty() {
        return;
    }
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("report ledger: news skipped (savepoint)");
        return;
    };
    let done = settled_in(&mut sp, delegations, lead_stopped).await;
    finish(sp, "news", done).await;
}

/// 담당 `delegate` 에게 새로 넘긴 `next` 가 대체한 위임들의 소식에 이어받은 위임을 적는다. [`settled`] 뒤에 부른다.
pub(crate) async fn superseded(
    conn: &mut PgConnection,
    delegations: &[String],
    delegate: &str,
    next: &str,
) {
    if !on() || delegations.is_empty() {
        return;
    }
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("report ledger: supersede skipped (savepoint)");
        return;
    };
    let done = sqlx::query(NEXT_SQL)
        .bind(delegations)
        .bind(next)
        .bind(delegate)
        .execute(&mut *sp)
        .await
        .map(|_| ());
    finish(sp, "supersede", done).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_substitute_is_not_counted_as_found() {
        let row = |miss: Option<&str>| {
            (
                Some("c".to_owned()),
                Some("r".to_owned()),
                None,
                miss.map(str::to_owned),
            )
        };
        assert_eq!(copied(row(None), "lease").unwrap().miss, None);
        for m in ["many_delegations", "inherited"] {
            let o = copied(row(Some(m)), "delegation").unwrap();
            assert_eq!((o.via, o.miss), ("delegation", Some(Miss::Inherited)));
        }
        assert_eq!(
            copied((None, None, None, None), "lease"),
            Err(Miss::ParentUnrecorded)
        );
    }

    #[test]
    fn the_reason_names_what_was_missing() {
        assert_eq!(unlinked(2, "wake", false), Miss::ManyDelegations);
        assert_eq!(unlinked(0, "wake", false), Miss::WakeLine);
        assert_eq!(unlinked(0, "user", true), Miss::Card);
        assert_eq!(unlinked(0, "user", false), Miss::OtherPost);
        assert_eq!(unlinked(1, "system", false), Miss::OtherPost);
    }
}
