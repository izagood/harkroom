//! 아직 안 알린 소식 — 맡긴 일의 끝(`report_news`) 가운데 처음 요청한 스레드에 아직 알리지 않은 것을 넘긴 에이전트에게 건넨다. 스위치는
//! 완료 보고의 새 칸과 같은 `HARKROOM_REPORT_FIELDS`([`super::report_fields::on`], 기본 꺼짐)다.
//!
//! - 건네는 길 둘: 턴 프롬프트의 작업 사실 줄([`super::turn_context_facts`])과, 글을 올린 답의 `untoldNews`([`after`]) — 턴 도중에 생긴 소식은
//!   뒤엣것으로 안다. 글은 거절하지 않는다. 알렸다고 적는 길은 글의 `news` 칸과 도구 `news.told`([`answer_told`])다.
//! - 싣는 것은 끝 글로 쓸 소식뿐이다: 브랜치까지 맞는 위임의 PR 이 머지됐거나 쓸 수 있게 된 것 · PR 이 없거나 모두 머지
//!   없이 닫힌 일의 보고와 실패.
//! - 작업 스레드와 처음 요청한 스레드 양쪽에서 보인다. 넘긴 일이 다시 넘긴 일의 소식도 맨 처음 넘긴 에이전트가 본다.
//! - 서버가 이미 대신 쓴 소식([`super::report_post`])은 뺀다.
//! - 번호·종류·대상·링크만 싣고 글 본문은 옮기지 않는다. 두 스레드의 채널을 **지금** 볼 수 있을 때만 싣는다.
//! - 「알렸다」는 적은 글이 지금도 있고, 넘긴 쪽이 썼고, 처음 요청한 스레드에 있을 때만 친다([`TOLD_OK`]). 요청한 사람에게 닿았다는 뜻은 아니다.
//!   이 기록과 `origin_*` 은 허락·머지의 근거가 아니다.
use super::mcp::disposal::merge;
use super::mcp::{respond, tool_error};
use super::msg_read::{is_uuid, visible_sql};
use super::turn_principal::{Side, filter_work_facts};
use crate::auth::Account;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::OnceLock;

/// 한 번에 건네는 소식 수.
pub const MAX: usize = 5;

/// `team_delegation d` 의 일을 넘긴 계정들 — 그 위임의 넘긴 쪽과, 같은 요청 안에서 위로 거슬러 간 위임들의 넘긴 쪽.
macro_rules! leads {
    () => {
        "(with recursive up as (select d.lead_account_id as who, d.parent_delegation_id as parent, 0 as n \
            union all select q.lead_account_id, q.parent_delegation_id, up.n + 1 from up join team_delegation q on q.id = up.parent \
             where q.origin_root_id = d.origin_root_id and up.n < 16) select who from up)"
    };
}

/// 글 `$m` 이 소식 `n`(위임 `d`)을 알릴 수 있는 글인가: 지워지지 않았고, 처음 요청한 스레드의 사람 칸에 선 보통 글이고, 그 일을 넘긴 에이전트가
/// 그 일을 넘긴 뒤에 썼다. 작업 칸의 글·진행 줄·대기 줄은 요청한 사람에게 보이는 답이 아니다. PR 소식이면 서버가 알아챈 때보다 30분 넘게 앞선
/// 글도 아니다 — 30분은 서버가 늦게 알아챈 만큼을 봐주는 것이다.
macro_rules! tells {
    ($m:literal) => {
        concat!(
            $m,
            ".deleted_at is null and ",
            $m,
            ".thread_root_id = d.origin_root_id and ",
            $m,
            ".kind = 'user' and ",
            $m,
            ".lane = 'human' and ",
            $m,
            ".created_at >= d.created_at and (n.kind not in ('pr_merged', 'pr_usable') or ",
            $m,
            ".created_at >= n.created_at - interval '30 minutes') and ",
            $m,
            ".author_id in ",
            leads!()
        )
    };
}

/// 소식 `n`(위임 `d`)을 알렸다고 적은 글이 지금도 유효한가.
macro_rules! told_ok {
    () => {
        concat!(
            "exists (select 1 from message t where t.id = n.told_message_id and ",
            tells!("t"),
            ")"
        )
    };
}
pub(crate) const TOLD_OK: &str = told_ok!();

/// 소식에 알린 글을 적는다 — `$1` 글쓴이 · `$2` 소식들 · `$3` 글. 알릴 수 있는 글([`tells`])이고 먼저 적힌 유효한 글이 없을 때만. 여러 줄을 늘
/// id 순서로 잠근다 — 두 글이 같은 소식을 다른 순서로 적어도 교착하지 않게.
pub(crate) const TELL_SQL: &str = concat!(
    "with mine as (select n.id from report_news n join team_delegation d on d.id = n.delegation_id join message m on m.id = $3::uuid \
        where n.id = any($2::uuid[]) and m.author_id = $1::uuid and ",
    tells!("m"),
    " and not ",
    told_ok!(),
    " order by n.id for update of n) \
     update report_news n set told_message_id = $3::uuid, told_at = now() from mine, team_delegation d \
      where n.id = mine.id and d.id = n.delegation_id and not ",
    told_ok!(),
    " returning n.id::text"
);

/// `$1` 이 `$2` 스레드에서 볼 소식 — 두 주 안의 위임만, 오래된 것부터 `$3` 개.
fn untold_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "with recursive tree as ( \
                select d.id as top, d.id, d.origin_root_id as origin, 0 as n from team_delegation d \
                 where d.lead_account_id = $1::uuid and (d.thread_root_id = $2::uuid or d.origin_root_id = $2::uuid) \
                   and d.created_at > now() - interval '14 days' and d.origin_requester_id is not null \
                   and d.origin_root_id is not null and d.origin_channel_id is not null \
                union all \
                select t.top, c.id, t.origin, t.n + 1 from tree t join team_delegation c on c.parent_delegation_id = t.id \
                 where c.origin_root_id = t.origin and t.n < 16), \
              own as ({owner}) \
             select n.id::text, n.kind, n.subject, n.message_id::text, d.message_id::text, d.origin_root_id::text, \
                    d.origin_channel_id::text, d.channel_id::text \
               from report_news n join team_delegation d on d.id = n.delegation_id \
              where d.id in (select id from tree) and not {TOLD_OK} \
                and not exists (select 1 from report_post_news x join report_post y on y.id = x.post_id \
                       where x.news_id = n.id and y.outcome = 'posted') \
                and ((n.kind in ('pr_merged', 'pr_usable') and exists (select 1 from own o \
                        where o.id = d.id and substr(o.scope, 6) || '#' || o.number = n.subject)) \
                  or (n.kind in ('reported', 'failed') \
                      and not exists (select 1 from team_delegation q where q.id = d.parent_delegation_id and q.origin_root_id = d.origin_root_id) \
                      and not exists (select 1 from tree t join delegation_pr p on p.delegation_id = t.id and p.state <> 'closed' where t.top = d.id))) \
              order by n.created_at, n.id limit $3",
            owner = super::delegation_stuck::MERGED_OWNER_SQL,
        )
    })
}

type Row = (
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    String,
);

/// 이 스레드에서 `me` 에게 보일 안 알린 소식. `messageId` 는 그 위임 글이다 — 누가 시킨 일인지 가르는 칸([`filter_work_facts`]).
pub async fn read(pool: &PgPool, me: &str, root: &str) -> sqlx::Result<Value> {
    let rows: Vec<Row> = sqlx::query_as(untold_sql())
        .bind(me)
        .bind(root)
        .bind(MAX as i64 * 4)
        .fetch_all(pool)
        .await?;
    let mut sees: HashMap<String, bool> = HashMap::new();
    let mut out = Vec::new();
    for (id, kind, subject, report, delegation, origin, origin_channel, work_channel) in rows {
        let mut visible = true;
        for channel in [origin_channel, work_channel] {
            let ok = match sees.get(&channel) {
                Some(ok) => *ok,
                None => {
                    let v: Option<bool> = sqlx::query_scalar(visible_sql())
                        .bind(me)
                        .bind(&channel)
                        .fetch_optional(pool)
                        .await?;
                    sees.insert(channel, v == Some(true));
                    v == Some(true)
                }
            };
            visible &= ok;
        }
        if visible {
            out.push(
                json!({ "id": id, "kind": kind, "subject": subject, "reportId": report,
                             "messageId": delegation, "originRootId": origin }),
            );
        }
    }
    Ok(Value::Array(out))
}

fn is_refusal(resp: &str) -> bool {
    serde_json::from_str::<Value>(resp)
        .ok()
        .and_then(|v| {
            v.pointer("/content/0/text")
                .and_then(Value::as_str)
                .and_then(|t| serde_json::from_str::<Value>(t).ok())
        })
        .is_none_or(|v| v.get("error").is_some())
}

/// 글이 선 뒤의 답에 아직 안 알린 소식을 `untoldNews` 로 더한다. 거절 답·꺼짐·읽기 실패면 받은 그대로다.
pub async fn after(
    pool: &PgPool,
    me: &Account,
    root: Option<&str>,
    side: &Side,
    resp: String,
) -> String {
    let Some(root) = root.filter(|_| me.kind == "agent" && super::report_fields::on()) else {
        return resp;
    };
    if is_refusal(&resp) {
        return resp;
    }
    let rows = match read(pool, &me.id, root).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("untold news: skipped ({})", crate::db_trace::kind(&e));
            return resp;
        }
    };
    let kept = filter_work_facts(pool, &me.id, side, json!({ "untoldNews": rows })).await;
    let list: Vec<Value> = kept
        .as_ref()
        .and_then(|f| f["untoldNews"].as_array())
        .into_iter()
        .flatten()
        .take(MAX)
        .map(|r| json!({ "id": r["id"], "kind": r["kind"], "subject": r["subject"], "originRootId": r["originRootId"] }))
        .collect();
    if list.is_empty() {
        return resp;
    }
    merge(
        resp,
        Map::from_iter([("untoldNews".into(), Value::Array(list))]),
    )
}

/// 도구 `news.told` — 이미 올린 내 글 하나에 소식 번호를 붙인다. 답의 `told` 는 적힌 번호뿐이다. 남의 소식·없는 번호·다른 스레드의 글은
/// 까닭을 가리지 않고 빠진다. 꺼져 있으면 `None`(모르는 도구와 같다).
pub async fn answer_told(pool: &PgPool, me: &Account, args: &Value) -> Option<String> {
    if !super::report_fields::on() {
        return None;
    }
    let bad = |code: &str, m: &str| Some(tool_error(code, m).to_string());
    if me.kind != "agent" {
        return bad("agent_only", "news.told is for agents");
    }
    let message = args
        .get("messageId")
        .and_then(Value::as_str)
        .filter(|s| is_uuid(s));
    let news = super::report_fields::news_arg(args).filter(|n| !n.is_empty());
    let (Some(message), Some(news)) = (message, news) else {
        return bad(
            "bad_request",
            "messageId must be a uuid and news 1 to 20 uuids",
        );
    };
    let told: Vec<String> = match sqlx::query_scalar(TELL_SQL)
        .bind(&me.id)
        .bind(&news)
        .bind(message)
        .fetch_all(pool)
        .await
    {
        Ok(t) => t,
        Err(_) => return bad("internal", "the write failed; it was not retried"),
    };
    Some(respond::text_result(&json!({ "told": told }).to_string()))
}
